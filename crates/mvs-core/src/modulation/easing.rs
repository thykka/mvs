//! The curve stage's easings (`features/modulation.md` → The chain): `linear`
//! plus ten Penner families, each as `_in`, `_out` and `_in_out`.

use std::f64::consts::PI;
use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Sine,
    Quad,
    Cubic,
    Quart,
    Quint,
    Expo,
    Circ,
    Back,
    Elastic,
    Bounce,
}

impl Family {
    pub const ALL: [Family; 10] = [
        Family::Sine,
        Family::Quad,
        Family::Cubic,
        Family::Quart,
        Family::Quint,
        Family::Expo,
        Family::Circ,
        Family::Back,
        Family::Elastic,
        Family::Bounce,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Family::Sine => "sine",
            Family::Quad => "quad",
            Family::Cubic => "cubic",
            Family::Quart => "quart",
            Family::Quint => "quint",
            Family::Expo => "expo",
            Family::Circ => "circ",
            Family::Back => "back",
            Family::Elastic => "elastic",
            Family::Bounce => "bounce",
        }
    }

    /// The `_in` form.
    fn ease_in(self, t: f64) -> f64 {
        match self {
            Family::Sine => 1.0 - (t * PI / 2.0).cos(),
            Family::Quad => t.powi(2),
            Family::Cubic => t.powi(3),
            Family::Quart => t.powi(4),
            Family::Quint => t.powi(5),
            Family::Expo if t <= 0.0 => 0.0,
            Family::Expo => 2f64.powf(10.0 * t - 10.0),
            Family::Circ => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
            Family::Back => {
                let c1 = 1.70158;
                (c1 + 1.0) * t.powi(3) - c1 * t * t
            }
            Family::Elastic if t <= 0.0 => 0.0,
            Family::Elastic if t >= 1.0 => 1.0,
            Family::Elastic => {
                let c4 = 2.0 * PI / 3.0;
                -(2f64.powf(10.0 * t - 10.0)) * ((10.0 * t - 10.75) * c4).sin()
            }
            Family::Bounce => 1.0 - bounce_out(1.0 - t),
        }
    }

    /// The `_out` form: the `_in` form mirrored.
    fn ease_out(self, t: f64) -> f64 {
        match self {
            Family::Bounce => bounce_out(t),
            _ => 1.0 - self.ease_in(1.0 - t),
        }
    }

    /// The `_in_out` form: `_in` over the first half, `_out` over the second.
    fn ease_in_out(self, t: f64) -> f64 {
        match self {
            // Penner's back and elastic in-out use their own constants.
            Family::Back => {
                let c2 = 1.70158 * 1.525;
                if t < 0.5 {
                    (2.0 * t).powi(2) * ((c2 + 1.0) * 2.0 * t - c2) / 2.0
                } else {
                    ((2.0 * t - 2.0).powi(2) * ((c2 + 1.0) * (2.0 * t - 2.0) + c2) + 2.0) / 2.0
                }
            }
            Family::Elastic if t <= 0.0 => 0.0,
            Family::Elastic if t >= 1.0 => 1.0,
            Family::Elastic => {
                let c5 = 2.0 * PI / 4.5;
                let s = ((20.0 * t - 11.125) * c5).sin();
                if t < 0.5 {
                    -(2f64.powf(20.0 * t - 10.0) * s) / 2.0
                } else {
                    2f64.powf(-20.0 * t + 10.0) * s / 2.0 + 1.0
                }
            }
            _ if t < 0.5 => self.ease_in(2.0 * t) / 2.0,
            _ => 0.5 + self.ease_out(2.0 * t - 1.0) / 2.0,
        }
    }
}

fn bounce_out(t: f64) -> f64 {
    let n1 = 7.5625;
    let d1 = 2.75;
    if t < 1.0 / d1 {
        n1 * t * t
    } else if t < 2.0 / d1 {
        let t = t - 1.5 / d1;
        n1 * t * t + 0.75
    } else if t < 2.5 / d1 {
        let t = t - 2.25 / d1;
        n1 * t * t + 0.9375
    } else {
        let t = t - 2.625 / d1;
        n1 * t * t + 0.984375
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    In,
    Out,
    InOut,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::In, Kind::Out, Kind::InOut];

    pub fn suffix(self) -> &'static str {
        match self {
            Kind::In => "in",
            Kind::Out => "out",
            Kind::InOut => "in_out",
        }
    }
}

/// An easing, stored by name (`linear`, `cubic_in_out`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Easing {
    #[default]
    Linear,
    Eased(Family, Kind),
}

impl Easing {
    /// All 31 easings: linear, then each family's in, out and in-out.
    pub fn all() -> Vec<Easing> {
        let eased = Family::ALL
            .into_iter()
            .flat_map(|f| Kind::ALL.into_iter().map(move |k| Easing::Eased(f, k)));
        std::iter::once(Easing::Linear).chain(eased).collect()
    }

    /// Eases `t` in `0..=1`. Back and elastic overshoot `0..=1` on purpose.
    pub fn apply(self, t: f64) -> f64 {
        match self {
            Easing::Linear => t,
            Easing::Eased(f, Kind::In) => f.ease_in(t),
            Easing::Eased(f, Kind::Out) => f.ease_out(t),
            Easing::Eased(f, Kind::InOut) => f.ease_in_out(t),
        }
    }
}

impl fmt::Display for Easing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Easing::Linear => f.write_str("linear"),
            Easing::Eased(family, kind) => write!(f, "{}_{}", family.name(), kind.suffix()),
        }
    }
}

impl From<Easing> for String {
    fn from(e: Easing) -> String {
        e.to_string()
    }
}

impl TryFrom<String> for Easing {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Easing::all()
            .into_iter()
            .find(|e| e.to_string() == name)
            .ok_or_else(|| format!("unknown easing `{name}`"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_31_with_unique_names() {
        let all = Easing::all();
        assert_eq!(all.len(), 31);
        let names: std::collections::BTreeSet<String> = all.iter().map(|e| e.to_string()).collect();
        assert_eq!(names.len(), 31);
        assert!(names.contains("cubic_in_out"));
        assert!(names.contains("linear"));
    }

    #[test]
    fn every_easing_hits_its_endpoints() {
        for e in Easing::all() {
            let (a, b) = (e.apply(0.0), e.apply(1.0));
            assert!(a.abs() < 1e-9, "{e}(0) = {a}");
            assert!((b - 1.0).abs() < 1e-9, "{e}(1) = {b}");
        }
    }

    #[test]
    fn in_out_meets_in_the_middle() {
        for f in Family::ALL {
            let mid = Easing::Eased(f, Kind::InOut).apply(0.5);
            assert!((mid - 0.5).abs() < 1e-9, "{}: {mid}", f.name());
        }
    }

    #[test]
    fn known_values() {
        let quad_out = Easing::Eased(Family::Quad, Kind::Out);
        assert!((quad_out.apply(0.5) - 0.75).abs() < 1e-12);
        let cubic_in = Easing::Eased(Family::Cubic, Kind::In);
        assert!((cubic_in.apply(0.5) - 0.125).abs() < 1e-12);
        // Back overshoots below 0 on the way in.
        assert!(Easing::Eased(Family::Back, Kind::In).apply(0.2) < 0.0);
    }

    #[test]
    fn names_round_trip_through_serde() {
        for e in Easing::all() {
            let json = serde_json::to_value(e).unwrap();
            assert_eq!(serde_json::from_value::<Easing>(json).unwrap(), e);
        }
        assert!(serde_json::from_value::<Easing>("wobble".into()).is_err());
    }
}
