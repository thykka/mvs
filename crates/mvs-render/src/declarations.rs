//! What a layer declares: the params of a script, a built-in or user
//! filter, or a shader layer, from wherever its declarations live
//! (`features/declared-params.md`). Code that treats declared params alike
//! (the inspector, readings, key rows) asks here, with the stored values
//! from `Content::declared_params`, so a new layer type with params is
//! handled everywhere at once.

use std::sync::Arc;

use mvs_core::project::Content;
use mvs_script::decl::{Info, ParamDecl};

use crate::filter::{self, FilterDef, Unit};

/// A layer's declared params, borrowed from their definition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Declarations<'a> {
    /// In declaration order: the inspector's, and the key rows'.
    pub params: &'a [ParamDecl],
    /// Per param, by index; empty for a script, whose params have no unit.
    units: &'a [Unit],
}

impl<'a> Declarations<'a> {
    /// A script's params, which have no units.
    pub fn script(params: &'a [ParamDecl]) -> Self {
        Self { params, units: &[] }
    }

    /// A filter definition's params, with their units.
    pub fn filter(def: &'a FilterDef) -> Self {
        Self {
            params: &def.params,
            units: &def.units,
        }
    }

    /// Each param with its unit.
    pub fn iter(&self) -> impl Iterator<Item = (&'a ParamDecl, Unit)> + use<'a> {
        let units = self.units;
        self.params
            .iter()
            .enumerate()
            .map(move |(i, d)| (d, units.get(i).copied().unwrap_or_default()))
    }
}

/// What `content` declares: a script's from its running version (`script`,
/// `None` until one loads), a built-in filter's from [`filter::find`], and a
/// user filter's or shader layer's from the running version of its file
/// (`user`, by stored path). `None` while nothing is loaded, for an unknown
/// built-in, and for content without declared params.
pub fn of<'a>(
    content: &Content,
    script: Option<&'a Info>,
    user: impl FnOnce(&str) -> Option<&'a Arc<FilterDef>>,
) -> Option<Declarations<'a>> {
    match content {
        Content::Script(_) => script.map(|i| Declarations::script(&i.params)),
        Content::Filter(_) | Content::Shader(_) => {
            running_def(content, user).map(|d| Declarations::filter(d))
        }
        Content::Image(_) | Content::Text(_) | Content::Video(_) => None,
    }
}

/// The definition a filter or shader layer runs: a built-in's, or the
/// running version of a user file (`user`, by stored path). `None` for an
/// unknown built-in, a user file that has never compiled, and other
/// content.
pub fn running_def<'a>(
    content: &Content,
    user: impl FnOnce(&str) -> Option<&'a Arc<FilterDef>>,
) -> Option<&'a Arc<FilterDef>> {
    match content {
        Content::Filter(f) if f.is_user() => user(&f.source),
        Content::Filter(f) => filter::find(&f.filter),
        Content::Shader(s) if !s.source.is_empty() => user(&s.source),
        Content::Shader(_)
        | Content::Script(_)
        | Content::Image(_)
        | Content::Text(_)
        | Content::Video(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{
        FilterContent, ImageContent, ScriptContent, ShaderContent, TextContent, VideoContent,
    };
    use mvs_script::decl::{Meta, OnChange, ParamKind};

    fn number(name: &str) -> ParamDecl {
        ParamDecl {
            name: name.into(),
            kind: ParamKind::Number {
                default: 0.0,
                min: 0.0,
                max: 1.0,
                step: None,
                integer: false,
            },
            on_change: OnChange::Draw,
        }
    }

    fn user_def() -> Arc<FilterDef> {
        Arc::new(
            filter::parse_user(
                "/* mvs-filter\n[[params]]\nname = \"warp\"\ntype = \"number\"\n\
                 unit = \"units\"\ndefault = 0\n*/\nfn pixel(uv: vec2f) -> vec4f { return vec4f(0.0); }\n",
                "warp",
            )
            .unwrap(),
        )
    }

    fn names(d: Option<Declarations>) -> Option<Vec<(String, Unit)>> {
        d.map(|d| d.iter().map(|(p, u)| (p.name.clone(), u)).collect())
    }

    #[test]
    fn a_script_declares_once_loaded() {
        let content = Content::Script(ScriptContent::default());
        assert_eq!(of(&content, None, |_| None), None, "before its first load");
        let info = Info {
            meta: Meta::default(),
            params: vec![number("speed"), number("count")],
        };
        assert_eq!(
            names(of(&content, Some(&info), |_| None)),
            Some(vec![
                ("speed".into(), Unit::None),
                ("count".into(), Unit::None)
            ])
        );
    }

    #[test]
    fn a_builtin_declares_its_manifest() {
        let content = Content::Filter(FilterContent {
            filter: "kaleidoscope".into(),
            ..FilterContent::default()
        });
        let d = of(&content, None, |_| panic!("a built-in isn't a file")).unwrap();
        let def = filter::find("kaleidoscope").unwrap();
        assert_eq!(d, Declarations::filter(def));
        assert_eq!(d.iter().nth(1).unwrap().1, Unit::Degrees);
        let unknown = Content::Filter(FilterContent {
            filter: "no_such_filter".into(),
            ..FilterContent::default()
        });
        assert_eq!(of(&unknown, None, |_| None), None);
    }

    #[test]
    fn user_files_declare_their_running_version() {
        let def = user_def();
        let filter = Content::Filter(FilterContent {
            source: "warp.wgsl".into(),
            ..FilterContent::default()
        });
        let shader = Content::Shader(ShaderContent {
            source: "warp.wgsl".into(),
            ..ShaderContent::default()
        });
        for content in [&filter, &shader] {
            assert_eq!(of(content, None, |_| None), None, "before it compiles");
            let mut asked = None;
            let got = of(content, None, |path| {
                asked = Some(path.to_owned());
                Some(&def)
            });
            assert_eq!(names(got), Some(vec![("warp".into(), Unit::Units)]));
            assert_eq!(asked.as_deref(), Some("warp.wgsl"));
        }
        let no_file = Content::Shader(ShaderContent::default());
        assert_eq!(of(&no_file, None, |_| Some(&def)), None);
    }

    #[test]
    fn other_content_declares_nothing() {
        let info = Info::default();
        let def = user_def();
        for content in [
            Content::Image(ImageContent::default()),
            Content::Text(TextContent::default()),
            Content::Video(VideoContent::default()),
        ] {
            assert_eq!(of(&content, Some(&info), |_| Some(&def)), None);
        }
    }
}
