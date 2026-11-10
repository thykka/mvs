//! Which layers a frame draws, and with what fade (`features/compositor.md` →
//! Frame pipeline, step 2).

use mvs_core::project::{Compositing, Project};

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

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{Content, ImageContent, Layer, LayerId};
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
}
