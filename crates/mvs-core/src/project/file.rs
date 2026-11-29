//! The `.mvs.json` file format: save, load, versioning and migrations
//! (`features/project-model.md` → File format).

use std::fmt;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use super::{LayerId, Project};
use crate::media_path;

pub const FORMAT: &str = "mvs-project";

/// The schema version this build writes. Bumping it means adding a migration
/// to [`MIGRATIONS`] and a fixture (guardrail #15).
pub const CURRENT_VERSION: u32 = 4;

type Migration = fn(&mut Map<String, Value>) -> Result<(), String>;

/// `MIGRATIONS[i]` turns version `i + 1` into version `i + 2`.
const MIGRATIONS: [Migration; CURRENT_VERSION as usize - 1] = [v1_to_v2, v2_to_v3, v3_to_v4];

/// v2 splits the transform's uniform `scale` into `scale_x` and `scale_y`,
/// linked, and a modulator on `scale` moves to `scale_x`, which Y follows.
fn v1_to_v2(map: &mut Map<String, Value>) -> Result<(), String> {
    const OLD: &str = "compositing.transform.scale";
    let Some(Value::Array(layers)) = map.get_mut("layers") else {
        return Ok(());
    };
    for layer in layers.iter_mut().filter_map(Value::as_object_mut) {
        let transform = layer
            .get_mut("compositing")
            .and_then(Value::as_object_mut)
            .and_then(|c| c.get_mut("transform"))
            .and_then(Value::as_object_mut);
        if let Some(t) = transform
            && let Some(scale) = t.remove("scale")
        {
            t.insert("scale_x".into(), scale.clone());
            t.insert("scale_y".into(), scale);
        }
        let modulation = layer.get_mut("modulation").and_then(Value::as_object_mut);
        if let Some(m) = modulation
            && let Some(modulator) = m.remove(OLD)
        {
            m.insert(format!("{OLD}_x"), modulator);
        }
    }
    Ok(())
}

/// v3 drops each layer's `effects`, a placeholder that was always empty:
/// filters are layers instead (`features/filter-layers.md`).
fn v2_to_v3(map: &mut Map<String, Value>) -> Result<(), String> {
    let Some(Value::Array(layers)) = map.get_mut("layers") else {
        return Ok(());
    };
    for layer in layers.iter_mut().filter_map(Value::as_object_mut) {
        layer.remove("effects");
    }
    Ok(())
}

/// v4 adds user shaders (`features/filter-layers.md` → User shaders): a
/// filter's `source` and the `"shader"` content type. Both are new, so a v3
/// file needs no change; the bump keeps older builds from dropping them.
fn v3_to_v4(_map: &mut Map<String, Value>) -> Result<(), String> {
    Ok(())
}

/// A loaded project, with anything the user should be told about.
#[derive(Debug)]
pub struct Loaded {
    pub project: Project,
    pub warnings: Vec<Warning>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// Fields this version doesn't know, as paths like `layers[0].content.glow`.
    UnknownFields(Vec<String>),
    /// A media file that doesn't exist. The layer renders a placeholder.
    MissingMedia {
        /// `None` for the audio file.
        layer: Option<LayerId>,
        path: String,
    },
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Warning::UnknownFields(fields) => write!(
                f,
                "unknown fields, which saving will drop: {}",
                fields.join(", ")
            ),
            Warning::MissingMedia { layer: None, path } => {
                write!(f, "audio file not found: {path}")
            }
            Warning::MissingMedia {
                layer: Some(id),
                path,
            } => write!(f, "layer {id}: file not found: {path}"),
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    /// Not valid JSON, or the wrong shape.
    Parse(String),
    /// Not an mvs project file at all.
    NotAProject,
    /// Written by a newer version of mvs.
    TooNew {
        version: u32,
    },
    /// Parsed, but breaks an invariant (see [`Project::validate`]).
    Invalid(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "can't read the project file: {e}"),
            LoadError::Parse(e) => write!(f, "the project file is damaged: {e}"),
            LoadError::NotAProject => write!(f, "this isn't an mvs project file"),
            LoadError::TooNew { version } => write!(
                f,
                "this project was saved by a newer version of mvs (file version {version}, \
                 this app reads up to {CURRENT_VERSION}). Update mvs to open it."
            ),
            LoadError::Invalid(e) => write!(f, "the project file has invalid values: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Field order in the file: `format` and `version` first.
#[derive(Serialize)]
struct FileRef<'a> {
    format: &'a str,
    version: u32,
    #[serde(flatten)]
    project: &'a Project,
}

/// The project as `.mvs.json` text: pretty-printed, with a trailing newline.
/// Saving the same project always gives the same bytes.
pub fn to_json(project: &Project) -> String {
    let file = FileRef {
        format: FORMAT,
        version: CURRENT_VERSION,
        project,
    };
    let mut text = serde_json::to_string_pretty(&file).expect("projects always serialize");
    text.push('\n');
    text
}

/// Parses `.mvs.json` text, migrating older versions. Doesn't touch the file
/// system, so it doesn't check for missing media (see [`load_file`]).
pub fn from_json(text: &str) -> Result<Loaded, LoadError> {
    let value: Value = serde_json::from_str(text).map_err(|e| LoadError::Parse(e.to_string()))?;
    let Value::Object(mut map) = value else {
        return Err(LoadError::NotAProject);
    };
    if map.remove("format") != Some(Value::String(FORMAT.into())) {
        return Err(LoadError::NotAProject);
    }
    let version = map
        .remove("version")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v >= 1)
        .ok_or_else(|| LoadError::Parse("missing or invalid \"version\"".into()))?;
    if version > CURRENT_VERSION {
        return Err(LoadError::TooNew { version });
    }
    for migrate in &MIGRATIONS[version as usize - 1..] {
        migrate(&mut map).map_err(LoadError::Parse)?;
    }

    let input = Value::Object(map);
    let mut project: Project =
        serde_json::from_value(input.clone()).map_err(|e| LoadError::Parse(e.to_string()))?;
    // Hand-written files may leave out the counter.
    let max_id = project.layers.iter().map(|l| l.id.0).max().unwrap_or(0);
    project.next_layer_id = project.next_layer_id.max(max_id + 1);
    project.validate().map_err(LoadError::Invalid)?;

    let known = serde_json::to_value(&project).expect("projects always serialize");
    let mut unknown = Vec::new();
    unknown_fields(&input, &known, "", &mut unknown);
    let mut warnings = Vec::new();
    if !unknown.is_empty() {
        warnings.push(Warning::UnknownFields(unknown));
    }
    Ok(Loaded { project, warnings })
}

/// Paths of object keys in `input` that `known` (the typed project written
/// back out) doesn't have.
fn unknown_fields(input: &Value, known: &Value, path: &str, out: &mut Vec<String>) {
    match (input, known) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                let sub = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match b.get(key) {
                    Some(k) => unknown_fields(value, k, &sub, out),
                    None => out.push(sub),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                unknown_fields(x, y, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// Media paths that don't exist, relative to the project folder.
pub fn missing_media(project: &Project, project_dir: &Path) -> Vec<Warning> {
    let dir = project_dir.to_string_lossy();
    project
        .media_paths()
        .into_iter()
        .filter(|(_, path)| !Path::new(&media_path::resolve(&dir, path)).exists())
        .map(|(layer, path)| Warning::MissingMedia {
            layer,
            path: path.into(),
        })
        .collect()
}

/// Reads a project file. Missing media is a warning, not an error.
pub fn load_file(path: &Path) -> Result<Loaded, LoadError> {
    let text = std::fs::read_to_string(path).map_err(LoadError::Io)?;
    let mut loaded = from_json(&text)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    loaded
        .warnings
        .extend(missing_media(&loaded.project, &absolute(dir)));
    Ok(loaded)
}

/// Writes `project` to `path`, with media paths made relative to the file's
/// folder where possible. `from_dir` is the folder the project's relative
/// paths currently point from (`None` if it's the same folder, or the project
/// was never saved). Returns the project as written: the app keeps that copy.
///
/// The file is written to a temporary name first and then renamed, so a
/// failed save never leaves a half-written project.
pub fn save_file(
    project: &Project,
    path: &Path,
    from_dir: Option<&Path>,
) -> std::io::Result<Project> {
    let to_dir = absolute(path.parent().unwrap_or(Path::new(".")));
    let to = to_dir.to_string_lossy();
    let from = from_dir.map(absolute);
    let from = from.as_deref().map_or(to.clone(), |d| d.to_string_lossy());
    let written = project.with_media_rebased(&from, &to);

    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, to_json(&written))?;
    std::fs::rename(&tmp, path)?;
    Ok(written)
}

fn absolute(dir: &Path) -> std::path::PathBuf {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Content, ImageContent, Layer};

    fn sample() -> Project {
        let mut p = Project::default();
        let id = p.alloc_layer_id();
        let img = ImageContent {
            path: "img/bg.png".into(),
            ..ImageContent::default()
        };
        p.layers.push(Layer::new(id, "bg", 7, Content::Image(img)));
        p
    }

    #[test]
    fn format_and_version_come_first() {
        let text = to_json(&sample());
        assert!(
            text.starts_with(&format!(
                "{{\n  \"format\": \"mvs-project\",\n  \"version\": {CURRENT_VERSION},\n"
            )),
            "{text}"
        );
        assert!(text.contains("\"out\": null"), "{text}");
        assert!(text.ends_with("}\n"));
    }

    #[test]
    fn json_roundtrip() {
        let p = sample();
        let loaded = from_json(&to_json(&p)).unwrap();
        assert_eq!(loaded.project, p);
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn newer_version_is_refused() {
        let current = format!("\"version\": {CURRENT_VERSION}");
        let newer = format!("\"version\": {}", CURRENT_VERSION + 1);
        let text = to_json(&sample()).replace(&current, &newer);
        let err = from_json(&text).unwrap_err();
        assert!(matches!(err, LoadError::TooNew { version } if version == CURRENT_VERSION + 1));
        assert!(err.to_string().contains("newer version"));
    }

    #[test]
    fn v3_drops_effects() {
        let mut text = to_json(&sample())
            .replace(&format!("\"version\": {CURRENT_VERSION}"), "\"version\": 2");
        text = text.replace(
            "\"modulation\": {}",
            "\"effects\": [],\n      \"modulation\": {}",
        );
        assert!(text.contains("\"effects\""), "{text}");
        let loaded = from_json(&text).unwrap();
        assert_eq!(loaded.project, sample());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn a_filter_has_an_id_or_a_source_not_both() {
        use crate::project::{FilterContent, FilterScope};
        let mut p = sample();
        let id = p.alloc_layer_id();
        let filter = FilterContent {
            filter: "blur".into(),
            source: "shaders/warp.wgsl".into(),
            scope: FilterScope::Below,
            ..FilterContent::default()
        };
        p.layers
            .push(Layer::new(id, "f", 1, Content::Filter(filter.clone())));
        let err = from_json(&to_json(&p)).unwrap_err();
        assert!(err.to_string().contains("not both"), "{err}");
        // A user filter stores no `filter` key, and a built-in no `source`.
        let user = FilterContent {
            filter: String::new(),
            ..filter.clone()
        };
        p.layers[1].content = Content::Filter(user);
        let text = to_json(&p);
        assert!(text.contains("\"source\": \"shaders/warp.wgsl\""), "{text}");
        assert!(!text.contains("\"filter\":"), "{text}");
        assert_eq!(from_json(&text).unwrap().project, p);
        let builtin = FilterContent {
            source: String::new(),
            ..filter
        };
        p.layers[1].content = Content::Filter(builtin);
        assert!(!to_json(&p).contains("\"source\""));
    }

    #[test]
    fn other_files_are_refused() {
        assert!(matches!(
            from_json(r#"{"version": 1}"#),
            Err(LoadError::NotAProject)
        ));
        assert!(matches!(from_json("[1]"), Err(LoadError::NotAProject)));
        assert!(matches!(from_json("{"), Err(LoadError::Parse(_))));
        assert!(matches!(
            from_json(r#"{"format": "mvs-project", "version": 0}"#),
            Err(LoadError::Parse(_))
        ));
    }

    #[test]
    fn unknown_fields_are_listed() {
        let text = to_json(&sample())
            .replace("\"fps\": 30,", "\"fps\": 30, \"hdr\": true,")
            .replace("\"fit\":", "\"glow\": 2, \"fit\":");
        let loaded = from_json(&text).unwrap();
        assert_eq!(
            loaded.warnings,
            vec![Warning::UnknownFields(vec![
                "layers[0].content.glow".into(),
                "output.hdr".into(),
            ])]
        );
        assert!(loaded.warnings[0].to_string().contains("saving will drop"));
    }

    #[test]
    fn free_form_maps_are_not_unknown() {
        let mut p = sample();
        p.layers[0].modulation.insert(
            "compositing.opacity".into(),
            crate::modulation::Modulator::default(),
        );
        let loaded = from_json(&to_json(&p)).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn minimal_file_uses_defaults() {
        let loaded = from_json(
            r#"{"format": "mvs-project", "version": 1,
                "layers": [{"id": 4, "content": {"type": "image", "path": "a.png"}}]}"#,
        )
        .unwrap();
        let p = loaded.project;
        assert_eq!(p.output.fps, 30);
        assert_eq!(p.next_layer_id, 5, "counter starts above existing IDs");
        assert!(p.layers[0].enabled);
        assert_eq!(p.layers[0].compositing.opacity, 1.0);
    }

    #[test]
    fn v1_scale_becomes_linked_x_and_y() {
        let loaded = from_json(
            r#"{"format": "mvs-project", "version": 1, "layers": [
                {"id": 1, "content": {"type": "image", "path": "a.png"},
                 "compositing": {"transform": {"scale": -0.5}},
                 "modulation": {"compositing.transform.scale": {}}}]}"#,
        )
        .unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let layer = &loaded.project.layers[0];
        let t = &layer.compositing.transform;
        assert_eq!((t.scale_x, t.scale_y, t.scale_linked), (-0.5, -0.5, true));
        let paths: Vec<_> = layer.modulation.keys().collect();
        assert_eq!(paths, ["compositing.transform.scale_x"]);
    }

    #[test]
    fn invalid_values_are_refused() {
        let text = to_json(&sample()).replace("\"fps\": 30", "\"fps\": 0");
        assert!(matches!(from_json(&text), Err(LoadError::Invalid(_))));
    }
}
