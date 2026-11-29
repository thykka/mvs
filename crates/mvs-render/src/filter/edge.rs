//! The edge modes of the prelude's `sample_edge(uv, mode)`: what a filter
//! samples outside its input. A CPU copy of the shader's math, for tests.
//!
//! A filter's `edge` choice param lists the modes in [`Edge::NAMES`] order,
//! since the shader gets a choice as its index.

/// What lies outside the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Nothing: transparent.
    Transparent,
    /// The edge pixels, repeated.
    Clamp,
    /// The input reflected at its edges, so it tiles without seams.
    Mirror,
    /// The input tiled.
    Repeat,
}

impl Edge {
    /// The modes' names, in the order of their index in the shader.
    pub const NAMES: [&'static str; 4] = ["transparent", "clamp", "mirror", "repeat"];

    /// One texture coordinate (0…1 inside the input) → the coordinate
    /// sampled, or `None` for transparent. As `mvs_edge_coord` in
    /// `prelude.wgsl`.
    pub fn map(self, u: f64) -> Option<f64> {
        match self {
            Edge::Transparent => (0.0..=1.0).contains(&u).then_some(u),
            Edge::Clamp => Some(u.clamp(0.0, 1.0)),
            Edge::Mirror => Some(1.0 - (1.0 - (u - 2.0 * (u * 0.5).floor())).abs()),
            Edge::Repeat => Some(u - u.floor()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_the_input_every_mode_is_the_identity() {
        for edge in [Edge::Transparent, Edge::Clamp, Edge::Mirror, Edge::Repeat] {
            for u in [0.0, 0.25, 0.5, 0.75] {
                assert_eq!(edge.map(u), Some(u), "{edge:?} {u}");
            }
        }
        // Repeat wraps its right edge to its left one.
        assert_eq!(Edge::Mirror.map(1.0), Some(1.0));
        assert_eq!(Edge::Repeat.map(1.0), Some(0.0));
    }

    #[test]
    fn outside_the_input() {
        let map = |edge: Edge, us: [f64; 4]| us.map(|u| edge.map(u));
        let us = [-0.25, 1.25, 1.75, 2.5];
        assert_eq!(map(Edge::Transparent, us), [None; 4]);
        assert_eq!(
            map(Edge::Clamp, us),
            [Some(0.0), Some(1.0), Some(1.0), Some(1.0)]
        );
        assert_eq!(
            map(Edge::Mirror, us),
            [Some(0.25), Some(0.75), Some(0.25), Some(0.5)]
        );
        assert_eq!(
            map(Edge::Repeat, us),
            [Some(0.75), Some(0.25), Some(0.75), Some(0.5)]
        );
    }

    #[test]
    fn mirror_is_continuous() {
        let mut u = -3.0;
        while u < 3.0 {
            let step = Edge::Mirror.map(u + 0.01).unwrap() - Edge::Mirror.map(u).unwrap();
            assert!(step.abs() <= 0.010_001, "{u}");
            u += 0.01;
        }
    }
}
