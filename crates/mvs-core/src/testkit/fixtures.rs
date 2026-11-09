//! Guardrail #15: old-version project fixtures.
//!
//! Every schema version has a committed `project_v<N>.mvs.json` that must keep
//! loading through the migrations. Adding a version means adding a fixture.

use std::fmt::Display;
use std::path::Path;

use super::roundtrip::schema_version;

/// Checks that `dir` holds exactly one fixture per schema version `1..=current`,
/// that each fixture's `version` field matches its file name, and that `load`
/// accepts each one. Returns the number of fixtures checked.
pub fn check_fixtures<P, E, L>(dir: &Path, current: u32, load: L) -> Result<u32, String>
where
    E: Display,
    L: Fn(&str) -> Result<P, E>,
{
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut versions = Vec::new();
    let mut errors = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(n) = fixture_version(&path) else {
            continue;
        };
        versions.push(n);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if n == 0 || n > current {
            errors.push(format!(
                "{name}: no schema version {n} (current is {current})"
            ));
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("{name}: {e}"));
                continue;
            }
        };
        if schema_version(&text) != Some(n) {
            errors.push(format!("{name}: its \"version\" field isn't {n}"));
        }
        if let Err(e) = load(&text) {
            errors.push(format!("{name}: failed to load: {e}"));
        }
    }
    for n in 1..=current {
        if !versions.contains(&n) {
            errors.push(format!(
                "missing fixture project_v{n}.mvs.json for schema version {n}"
            ));
        }
    }
    if errors.is_empty() {
        Ok(current)
    } else {
        Err(format!(
            "project fixtures in {}:\n{}",
            dir.display(),
            errors.join("\n")
        ))
    }
}

/// `project_v<N>.mvs.json` → `N`.
fn fixture_version(path: &Path) -> Option<u32> {
    path.file_name()?
        .to_str()?
        .strip_prefix("project_v")?
        .strip_suffix(".mvs.json")?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A scratch directory under `target/`, unique per test.
    fn scratch(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/testkit-fixtures")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    fn load(text: &str) -> Result<(), String> {
        if text.contains("broken") {
            Err("broken".into())
        } else {
            Ok(())
        }
    }

    #[test]
    fn complete_set_passes() {
        let dir = scratch(
            "complete",
            &[
                ("project_v1.mvs.json", r#"{"version": 1}"#),
                ("project_v2.mvs.json", r#"{"version": 2}"#),
                ("README.md", "ignored"),
            ],
        );
        assert_eq!(check_fixtures(&dir, 2, load), Ok(2));
    }

    #[test]
    fn problems_are_all_reported() {
        let dir = scratch(
            "problems",
            &[
                ("project_v1.mvs.json", r#"{"version": 1, "broken": true}"#),
                ("project_v3.mvs.json", r#"{"version": 2}"#),
                ("project_v9.mvs.json", r#"{"version": 9}"#),
            ],
        );
        let err = check_fixtures(&dir, 3, load).unwrap_err();
        assert!(err.contains("project_v1.mvs.json: failed to load"), "{err}");
        assert!(err.contains("missing fixture project_v2"), "{err}");
        assert!(
            err.contains("project_v3.mvs.json: its \"version\""),
            "{err}"
        );
        assert!(
            err.contains("project_v9.mvs.json: no schema version 9"),
            "{err}"
        );
    }
}
