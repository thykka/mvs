//! Guardrail #8: project file round-trip.

use std::fmt::{Debug, Display};

/// Checks that save → load → save gives byte-identical text, that the loaded
/// project equals the original, and that the saved text has a schema version.
/// Returns that version.
pub fn check_save_roundtrip<P, E, S, L>(project: &P, save: S, load: L) -> Result<u32, String>
where
    P: PartialEq + Debug,
    E: Display,
    S: Fn(&P) -> String,
    L: Fn(&str) -> Result<P, E>,
{
    let first = save(project);
    let version = schema_version(&first)
        .ok_or_else(|| format!("saved project has no \"version\" field:\n{first}"))?;
    let loaded = load(&first).map_err(|e| format!("loading the saved project failed: {e}"))?;
    if loaded != *project {
        return Err(format!(
            "loaded project differs from the saved one\nsaved: {project:#?}\nloaded: {loaded:#?}"
        ));
    }
    let second = save(&loaded);
    if second != first {
        return Err(format!(
            "save → load → save changed the file{}",
            first_difference(&first, &second)
        ));
    }
    Ok(version)
}

/// Reads the first `"version": <integer>` field in a JSON text. Enough for
/// project files, whose top-level `version` precedes any nested data.
pub fn schema_version(json: &str) -> Option<u32> {
    let key = "\"version\"";
    let rest = &json[json.find(key)? + key.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn first_difference(a: &str, b: &str) -> String {
    let line = a
        .lines()
        .zip(b.lines())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.lines().count().min(b.lines().count()));
    format!(
        " at line {}\nfirst:  {}\nsecond: {}",
        line + 1,
        a.lines().nth(line).unwrap_or("<end of file>"),
        b.lines().nth(line).unwrap_or("<end of file>"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Toy {
        version: u32,
        name: String,
    }

    fn save(t: &Toy) -> String {
        format!(
            "{{\n  \"version\": {},\n  \"name\": \"{}\"\n}}",
            t.version, t.name
        )
    }

    fn load(text: &str) -> Result<Toy, String> {
        let name = text
            .split("\"name\": \"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .ok_or("no name")?;
        Ok(Toy {
            version: schema_version(text).ok_or("no version")?,
            name: name.into(),
        })
    }

    fn toy() -> Toy {
        Toy {
            version: 3,
            name: "demo".into(),
        }
    }

    #[test]
    fn faithful_format_passes() {
        assert_eq!(check_save_roundtrip(&toy(), save, load), Ok(3));
    }

    #[test]
    fn missing_version_is_caught() {
        let save = |t: &Toy| format!("{{\"name\": \"{}\"}}", t.name);
        let err = check_save_roundtrip(&toy(), save, load).unwrap_err();
        assert!(err.contains("no \"version\""), "{err}");
    }

    #[test]
    fn lossy_load_is_caught() {
        let lossy = |text: &str| {
            load(text).map(|t| Toy {
                name: "x".into(),
                ..t
            })
        };
        let err = check_save_roundtrip(&toy(), save, lossy).unwrap_err();
        assert!(err.contains("differs"), "{err}");
    }

    #[test]
    fn unstable_save_is_caught() {
        // Bug: the first save writes a different layout than later ones.
        let calls = std::cell::Cell::new(0);
        let unstable = |t: &Toy| {
            calls.set(calls.get() + 1);
            let text = save(t);
            if calls.get() == 1 {
                text
            } else {
                text.replace("  ", "    ")
            }
        };
        let err = check_save_roundtrip(&toy(), unstable, load).unwrap_err();
        assert!(err.contains("at line 2"), "{err}");
    }

    #[test]
    fn schema_version_parsing() {
        assert_eq!(schema_version(r#"{"format":"x","version":12}"#), Some(12));
        assert_eq!(schema_version("{ \"version\" :\n 1 }"), Some(1));
        assert_eq!(schema_version(r#"{"version":"1"}"#), None);
        assert_eq!(schema_version(r#"{"name":"v"}"#), None);
    }
}
