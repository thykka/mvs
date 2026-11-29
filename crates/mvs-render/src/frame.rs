//! Which layers a frame draws, and with what fade (`features/compositor.md` →
//! Frame pipeline, step 2), and how filter layers chain
//! (`features/filter-layers.md` → Scope and chains).

use mvs_core::project::{Compositing, Content, FilterScope, Project};

/// A layer the frame draws, bottom to top.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameLayer {
    /// Index into `project.layers`.
    pub index: usize,
    /// The effective compositing parameters.
    pub compositing: Compositing,
    /// The fade factor at this time, in `(0, 1]`.
    pub fade: f64,
}

impl FrameLayer {
    /// Opacity multiplied by the fade factor.
    pub fn alpha(&self) -> f64 {
        self.compositing.opacity * self.fade
    }
}

/// The enabled layers that show at project time `t`, bottom to top. Layers
/// that would contribute nothing (outside their in/out range, faded out,
/// opacity 0, or scaled to 0) are left out.
pub fn frame_layers(project: &Project, t: f64, project_end: f64) -> Vec<FrameLayer> {
    project
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l.enabled && l.timing.is_visible(t, project_end))
        .map(|(index, l)| FrameLayer {
            index,
            // Already effective: the pipeline evaluates modulators first.
            compositing: l.compositing.clone(),
            fade: l.timing.fade_factor(t, project_end),
        })
        .filter(|f| f.alpha() > 0.0 && !f.compositing.transform.scale().contains(&0.0))
        .collect()
}

/// One step of a frame, bottom to top. Indices are into `project.layers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A layer composited onto the accumulator, after the filters in
    /// `chain` (bottom to top) have filtered it.
    Layer { index: usize, chain: Vec<usize> },
    /// A filter on everything composited so far.
    Below { index: usize },
}

/// What a filter layer filters: whether it acts on everything below, and
/// otherwise the layer at the bottom of its chain. `None` if the layer
/// isn't a filter.
fn filter_target(project: &Project, index: usize) -> Option<Option<usize>> {
    let below = |i: usize| match &project.layers[i].content {
        Content::Filter(f) => Some(f.scope),
        _ => None,
    };
    if below(index)? == FilterScope::Below {
        return Some(None);
    }
    // The nearest layer below that isn't a `"layer"` filter. A `"below"`
    // filter there makes the chain filter the whole frame so far. With none,
    // the filter is at the bottom of the stack: its input is the frame so
    // far, still empty and transparent, as a `"below"` filter's would be.
    let Some(base) = (0..index)
        .rev()
        .find(|&i| below(i) != Some(FilterScope::Layer))
    else {
        return Some(None);
    };
    Some(match below(base) {
        Some(FilterScope::Below) => None,
        _ => Some(base),
    })
}

/// The frame's steps, from the layers it shows ([`frame_layers`]). A
/// filter that isn't shown passes its input through, so it's left out. A
/// chain whose bottom layer isn't shown has nothing to filter. A `"layer"`
/// filter at the bottom of the stack filters the empty frame, so a user
/// filter that draws without its input shows.
pub fn steps(project: &Project, shown: &[FrameLayer]) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    for f in shown {
        let index = f.index;
        match filter_target(project, index) {
            None => steps.push(Step::Layer {
                index,
                chain: Vec::new(),
            }),
            Some(None) => steps.push(Step::Below { index }),
            Some(Some(base)) => {
                // Only `"layer"` filters lie between the base and this
                // filter, and they join the base's step, so it's the last.
                if let Some(Step::Layer { index: i, chain }) = steps.last_mut()
                    && *i == base
                {
                    chain.push(index);
                }
            }
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{FilterContent, ImageContent, Layer, LayerId};
    use mvs_core::time::Timing;

    fn project() -> Project {
        let mut p = Project::default();
        for i in 0..4 {
            let id = p.alloc_layer_id();
            p.layers.push(Layer::new(
                id,
                format!("l{i}"),
                0,
                Content::Image(ImageContent::default()),
            ));
        }
        p
    }

    fn ids(p: &Project, f: &[FrameLayer]) -> Vec<LayerId> {
        f.iter().map(|l| p.layers[l.index].id).collect()
    }

    #[test]
    fn all_layers_bottom_to_top() {
        let p = project();
        let f = frame_layers(&p, 1.0, 10.0);
        assert_eq!(ids(&p, &f), [1, 2, 3, 4].map(LayerId));
        assert!(f.iter().all(|l| l.fade == 1.0 && l.alpha() == 1.0));
    }

    #[test]
    fn skips_disabled_out_of_range_and_invisible_layers() {
        let mut p = project();
        p.layers[0].enabled = false;
        p.layers[1].timing = Timing {
            in_: 2.0,
            out: Some(3.0),
            ..Timing::default()
        };
        p.layers[2].compositing.opacity = 0.0;
        p.layers[3].compositing.transform.scale_x = 0.0;
        assert!(frame_layers(&p, 1.0, 10.0).is_empty());
        assert_eq!(ids(&p, &frame_layers(&p, 2.0, 10.0)), [LayerId(2)]);
        // `out` is exclusive.
        assert!(frame_layers(&p, 3.0, 10.0).is_empty());
    }

    #[test]
    fn opacity_is_multiplied_by_the_fade() {
        let mut p = project();
        p.layers.truncate(1);
        p.layers[0].compositing.opacity = 0.5;
        p.layers[0].timing = Timing {
            in_: 1.0,
            out: None,
            fade_in: 2.0,
            fade_out: 1.0,
        };
        let at = |t| frame_layers(&p, t, 10.0);
        // Fully faded at the in point.
        assert!(at(1.0).is_empty());
        assert_eq!(at(2.0)[0].fade, 0.5);
        assert_eq!(at(2.0)[0].alpha(), 0.25);
        assert_eq!(at(5.0)[0].alpha(), 0.5);
        assert_eq!(at(9.5)[0].fade, 0.5);
    }

    /// Layers from a pattern: `i` image, `L` a `"layer"` filter, `B` a
    /// `"below"` filter, bottom to top.
    fn stack(pattern: &str) -> Project {
        let mut p = Project::default();
        for c in pattern.chars() {
            let id = p.alloc_layer_id();
            let content = match c {
                'i' => Content::Image(ImageContent::default()),
                _ => Content::Filter(FilterContent {
                    filter: "color_adjust".into(),
                    scope: if c == 'B' {
                        FilterScope::Below
                    } else {
                        FilterScope::Layer
                    },
                    ..FilterContent::default()
                }),
            };
            p.layers.push(Layer::new(id, c.to_string(), 0, content));
        }
        p
    }

    fn plan(p: &Project) -> Vec<Step> {
        steps(p, &frame_layers(p, 1.0, 10.0))
    }

    fn layer(index: usize, chain: &[usize]) -> Step {
        Step::Layer {
            index,
            chain: chain.to_vec(),
        }
    }

    #[test]
    fn layer_filters_chain_onto_the_layer_below() {
        assert_eq!(plan(&stack("iLLi")), [layer(0, &[1, 2]), layer(3, &[])]);
        assert_eq!(plan(&stack("iiL")), [layer(0, &[]), layer(1, &[2])]);
    }

    #[test]
    fn below_filters_act_on_the_accumulator() {
        assert_eq!(
            plan(&stack("iiBi")),
            [
                layer(0, &[]),
                layer(1, &[]),
                Step::Below { index: 2 },
                layer(3, &[])
            ]
        );
    }

    #[test]
    fn a_layer_filter_over_a_below_filter_filters_the_frame() {
        assert_eq!(
            plan(&stack("iBL")),
            [
                layer(0, &[]),
                Step::Below { index: 1 },
                Step::Below { index: 2 }
            ]
        );
        // Also when the below filter itself passes through.
        let mut p = stack("iBL");
        p.layers[1].enabled = false;
        assert_eq!(plan(&p), [layer(0, &[]), Step::Below { index: 2 }]);
    }

    #[test]
    fn filters_that_arent_shown_pass_through() {
        let mut p = stack("iLLL");
        p.layers[2].timing = Timing {
            in_: 5.0,
            ..Timing::default()
        };
        p.layers[3].compositing.opacity = 0.0;
        assert_eq!(plan(&p), [layer(0, &[1])]);
    }

    #[test]
    fn a_chain_without_its_layer_filters_nothing() {
        let mut p = stack("iiL");
        p.layers[1].enabled = false;
        assert_eq!(plan(&p), [layer(0, &[])]);
    }

    /// Its input is the empty frame so far, so it runs as a `"below"`
    /// filter would, and the `"layer"` filters above it chain onto it.
    #[test]
    fn a_layer_filter_at_the_bottom_filters_the_empty_frame() {
        assert_eq!(
            plan(&stack("Li")),
            [Step::Below { index: 0 }, layer(1, &[])]
        );
        assert_eq!(
            plan(&stack("LLB")),
            [
                Step::Below { index: 0 },
                Step::Below { index: 1 },
                Step::Below { index: 2 }
            ]
        );
        let mut p = stack("LLi");
        p.layers[0].enabled = false;
        assert_eq!(plan(&p), [Step::Below { index: 1 }, layer(2, &[])]);
    }
}
