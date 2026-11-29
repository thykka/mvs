//! User shader files (`features/filter-layers.md` → User shaders): checking
//! a file with naga before wgpu sees it, with errors on the file's own
//! lines, and [`UserShaders`], which keeps each file's last good version
//! running through hot reloads.
//!
//! A user file is used as a filter (`content.source` on a filter layer) or
//! as a shader layer (`Content::Shader`). Both run the same module: a
//! shader layer's input is transparent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use mvs_core::project::Project;
use wgpu::naga;

use super::FilterDef;
use super::gpu::shader_module;
use crate::pipeline::MediaSource;

/// Parses a user's shader file and validates the whole module (params,
/// prelude, the file and the host's code) with naga. `stem` is the file
/// name without its extension, the default name. An error in the file's
/// code gives its line in the file.
pub fn load(source: &str, stem: &str) -> Result<FilterDef, String> {
    let def = super::parse_user(source, stem)?;
    validate(&def)?;
    Ok(def)
}

/// The file name without its extension, as [`load`] wants it.
pub fn stem(stored_path: &str) -> String {
    Path::new(stored_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The prelude's bindings; a shader can't add its own, since the host's
/// pipeline layout has only these.
const HOST_BINDINGS: &[&str] = &[
    "mvs_globals",
    "params",
    "mvs_mix",
    "mvs_input",
    "mvs_sampler",
    "mvs_audio",
];

/// Validates a parsed definition's whole module with naga.
pub fn validate(def: &FilterDef) -> Result<(), String> {
    let (module_source, start) = shader_module(def);
    let lines = def.shader.matches('\n').count() + 1;
    // A module line → the file's line, for lines of the user's code.
    let file_line = |line: u32| {
        let line = line as usize;
        (start..start + lines)
            .contains(&line)
            .then(|| def.first_line + line - start)
    };
    let report = |message: String, spans: Vec<naga::Span>| {
        let line = spans
            .iter()
            .filter(|s| s.is_defined())
            .find_map(|s| file_line(s.location(&module_source).line_number));
        match line {
            Some(line) => format!("line {line}: {message}"),
            None => message,
        }
    };
    let module = naga::front::wgsl::parse_str(&module_source).map_err(|e| {
        let spans = e.labels().map(|(span, _)| span).collect();
        report(e.message().to_owned(), spans)
    })?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .map_err(|e| {
        // The spans go from the outermost (the function) inwards: the
        // last is the most precise.
        let mut spans: Vec<_> = e.spans().map(|(span, _)| *span).collect();
        spans.reverse();
        report(error_chain(e.as_inner()), spans)
    })?;
    for (handle, var) in module.global_variables.iter() {
        let name = var.name.as_deref().unwrap_or("");
        if var.binding.is_some() && !HOST_BINDINGS.contains(&name) {
            let span = module.global_variables.get_span(handle);
            return Err(report(
                format!("{name}: a shader can't declare bindings of its own"),
                vec![span],
            ));
        }
    }
    if let Some((handle, _)) = module.overrides.iter().next() {
        let span = module.overrides.get_span(handle);
        return Err(report(
            "override declarations aren't supported; use a param".into(),
            vec![span],
        ));
    }
    Ok(())
}

/// An error and its causes, as one line.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        s.push_str(": ");
        s.push_str(&c.to_string());
        cause = c.source();
    }
    s
}

/// The user shader files a project uses, by stored path.
pub fn sources(project: &Project) -> BTreeSet<&str> {
    project
        .layers
        .iter()
        .filter_map(|l| l.content.user_shader())
        .collect()
}

/// A user shader file's state, for the UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShaderStatus {
    /// The version running: the last that compiled. `None` if none has,
    /// and then the layer is a no-op.
    pub running: Option<Arc<FilterDef>>,
    /// Why the file's current version doesn't run: it couldn't be read, or
    /// doesn't compile (with its line).
    pub error: Option<String>,
}

#[derive(Default)]
struct Entry {
    /// The text last checked; `None` while the file can't be read.
    text: Option<Arc<str>>,
    status: ShaderStatus,
}

/// Every user shader file a project uses, checked when its text changes.
/// A version with an error leaves the last good one running.
#[derive(Default)]
pub struct UserShaders {
    entries: BTreeMap<String, Entry>,
    /// Bumped whenever a status changes.
    version: u64,
}

impl UserShaders {
    /// Checks the files `project` uses whose text `media` has changed, and
    /// drops the ones it no longer uses.
    pub fn sync(&mut self, project: &Project, media: &dyn MediaSource) {
        let wanted = sources(project);
        let before = self.entries.len();
        self.entries
            .retain(|path, _| wanted.contains(path.as_str()));
        if self.entries.len() != before {
            self.version += 1;
        }
        for path in wanted {
            let text = media.shader(path);
            let known = self.entries.get(path);
            let same = known.is_some_and(|e| match (&e.text, &text) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                (None, None) => true,
                _ => false,
            });
            if same {
                continue;
            }
            let entry = self.entries.entry(path.to_owned()).or_default();
            match &text {
                None => entry.status.error = Some("the file couldn't be read".into()),
                Some(t) => match load(t, &stem(path)) {
                    Ok(def) => {
                        entry.status = ShaderStatus {
                            running: Some(Arc::new(def)),
                            error: None,
                        }
                    }
                    Err(e) => entry.status.error = Some(e),
                },
            }
            entry.text = text;
            self.version += 1;
        }
    }

    /// The version of a file that runs.
    pub fn def(&self, stored_path: &str) -> Option<&Arc<FilterDef>> {
        self.entries.get(stored_path)?.status.running.as_ref()
    }

    pub fn status(&self, stored_path: &str) -> Option<&ShaderStatus> {
        self.entries.get(stored_path).map(|e| &e.status)
    }

    /// Changes whenever a file's status does: the preview draws again.
    pub fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{Content, FilterContent, FilterScope, Layer, LayerId, ShaderContent};
    use std::cell::RefCell;

    const GOOD: &str = "/* mvs-filter\n[[params]]\nname = \"gain\"\ntype = \"number\"\ndefault = 1.0\n*/\n\nfn pixel(uv: vec2f) -> vec4f {\n    return sample_input(uv) * params.gain;\n}\n";

    #[test]
    fn a_good_file_loads_named_after_itself() {
        let def = load(GOOD, "gain").unwrap();
        assert_eq!(def.name, "gain");
        assert_eq!(def.first_line, 6);
        assert_eq!(def.params[0].name, "gain");
    }

    /// The line an error gives is the file's, past the manifest and the
    /// host's prepended code.
    #[test]
    fn errors_give_the_files_line() {
        let bad = GOOD.replace("* params.gain;", "* params.gian;");
        let err = load(&bad, "gain").unwrap_err();
        assert!(err.starts_with("line 9: "), "{err}");
        assert!(err.contains("gian"), "{err}");
        // A type error, found by the validator rather than the parser.
        let bad = GOOD.replace("return sample_input(uv) * params.gain;", "\n\nreturn 1u;");
        let err = load(&bad, "gain").unwrap_err();
        assert!(err.starts_with("line 11: "), "{err}");
    }

    #[test]
    fn reserved_names_and_own_bindings_are_errors() {
        let shadow = GOOD.replace("fn pixel", "const t = 1.0;\nfn pixel");
        let err = load(&shadow, "gain").unwrap_err();
        assert_eq!(err, "line 8: redefinition of `t`");
        let binding = GOOD.replace(
            "fn pixel",
            "@group(0) @binding(7) var<uniform> mine: vec4f;\nfn pixel",
        );
        let err = load(&binding, "gain").unwrap_err();
        assert!(err.starts_with("line 8: mine: "), "{err}");
        let over = GOOD.replace("fn pixel", "override k: f32;\nfn pixel");
        assert!(load(&over, "gain").unwrap_err().contains("override"));
    }

    /// The host's own types are prefixed (`MvsAudio`), so a user's plain
    /// type names don't collide with them.
    #[test]
    fn plain_type_names_are_the_users() {
        let own = GOOD.replace(
            "fn pixel",
            "struct Input { a: f32 }\nstruct Tempo { a: f32 }\nstruct Audio { a: f32 }\nfn pixel",
        );
        load(&own, "gain").unwrap();
    }

    #[test]
    fn a_wrong_pixel_signature_is_an_error() {
        let bad = GOOD.replace("-> vec4f", "-> vec3f").replace(
            "return sample_input(uv) * params.gain;",
            "return vec3f(1.0);",
        );
        assert!(load(&bad, "gain").is_err());
    }

    struct Files(RefCell<BTreeMap<String, Arc<str>>>);

    impl MediaSource for Files {
        fn image(&self, _: &str) -> Option<Arc<crate::image_layer::ImageTexture>> {
            None
        }
        fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn shader(&self, stored_path: &str) -> Option<Arc<str>> {
            self.0.borrow().get(stored_path).cloned()
        }
    }

    fn project() -> Project {
        let mut p = Project::default();
        let filter = Content::Filter(FilterContent {
            source: "fx/gain.wgsl".into(),
            scope: FilterScope::Below,
            ..FilterContent::default()
        });
        let shader = Content::Shader(ShaderContent {
            source: "fx/missing.wgsl".into(),
            ..ShaderContent::default()
        });
        p.layers.push(Layer::new(LayerId(1), "f", 1, filter));
        p.layers.push(Layer::new(LayerId(2), "s", 1, shader));
        p
    }

    #[test]
    fn a_broken_save_keeps_the_last_good_version() {
        let files = Files(RefCell::new(BTreeMap::from([(
            "fx/gain.wgsl".to_string(),
            Arc::from(GOOD),
        )])));
        let mut shaders = UserShaders::default();
        let p = project();
        shaders.sync(&p, &files);
        assert_eq!(shaders.def("fx/gain.wgsl").unwrap().name, "gain");
        let missing = shaders.status("fx/missing.wgsl").unwrap();
        assert!(missing.running.is_none() && missing.error.is_some());
        let v = shaders.version();
        shaders.sync(&p, &files);
        assert_eq!(shaders.version(), v, "unchanged text isn't checked again");

        let broken = GOOD.replace("params.gain", "params.nope");
        files
            .0
            .borrow_mut()
            .insert("fx/gain.wgsl".into(), Arc::from(broken));
        shaders.sync(&p, &files);
        let status = shaders.status("fx/gain.wgsl").unwrap();
        assert!(status.error.as_deref().unwrap().contains("nope"));
        assert_eq!(status.running.as_ref().unwrap().name, "gain");
        assert!(shaders.version() > v);

        let renamed = GOOD.replace("/* mvs-filter\n", "/* mvs-filter\nname = \"Gain\"\n");
        files
            .0
            .borrow_mut()
            .insert("fx/gain.wgsl".into(), Arc::from(renamed));
        shaders.sync(&p, &files);
        let status = shaders.status("fx/gain.wgsl").unwrap();
        assert_eq!(status.error, None);
        assert_eq!(status.running.as_ref().unwrap().name, "Gain");

        // Dropped once no layer uses it.
        shaders.sync(&Project::default(), &files);
        assert!(shaders.status("fx/gain.wgsl").is_none());
    }
}
