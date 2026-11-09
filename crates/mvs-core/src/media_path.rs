//! Media paths in project files (`features/project-model.md` → File format).
//!
//! Paths are stored relative to the project file's folder, always with `/`.
//! Absolute paths are accepted on load and rewritten to relative paths on save
//! when the target is on the same drive.
//!
//! The math here is lexical, on strings, and knows Windows paths on every
//! platform (drive letters, `\`, UNC shares), so it's tested on Linux too.

/// The absolute part of a path.
#[derive(Clone, Debug, PartialEq)]
enum Prefix {
    /// A relative path.
    None,
    /// `/…` or `\…` without a drive.
    Root,
    /// `C:\…`, stored as the uppercase letter.
    Drive(char),
    /// `\\server\share\…`, stored lowercase.
    Unc(String, String),
}

#[derive(Clone, Debug)]
struct Parsed {
    prefix: Prefix,
    parts: Vec<String>,
}

impl Parsed {
    fn parse(path: &str) -> Self {
        let path = path.replace('\\', "/");
        let bytes = path.as_bytes();
        let (prefix, rest) = if let Some(unc) = path.strip_prefix("//") {
            let mut it = unc.splitn(3, '/');
            let server = it.next().unwrap_or_default().to_lowercase();
            let share = it.next().unwrap_or_default().to_lowercase();
            (Prefix::Unc(server, share), it.next().unwrap_or_default())
        } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            (
                Prefix::Drive(char::from(bytes[0].to_ascii_uppercase())),
                &path[2..],
            )
        } else if let Some(rest) = path.strip_prefix('/') {
            (Prefix::Root, rest)
        } else {
            (Prefix::None, path.as_str())
        };
        let mut parts: Vec<String> = Vec::new();
        for part in rest.split('/') {
            match part {
                "" | "." => {}
                ".." => match parts.last() {
                    Some(last) if last != ".." => {
                        parts.pop();
                    }
                    // `..` above the root stays at the root.
                    _ if prefix != Prefix::None => {}
                    _ => parts.push("..".into()),
                },
                _ => parts.push(part.into()),
            }
        }
        Self { prefix, parts }
    }

    fn is_absolute(&self) -> bool {
        self.prefix != Prefix::None
    }

    /// Windows file systems are case-insensitive; others aren't.
    fn case_insensitive(&self) -> bool {
        matches!(self.prefix, Prefix::Drive(_) | Prefix::Unc(..))
    }

    fn to_string_with(&self, parts: &[String]) -> String {
        let joined = parts.join("/");
        match &self.prefix {
            Prefix::None if joined.is_empty() => ".".into(),
            Prefix::None => joined,
            Prefix::Root => format!("/{joined}"),
            Prefix::Drive(d) => format!("{d}:/{joined}"),
            Prefix::Unc(server, share) if joined.is_empty() => format!("//{server}/{share}"),
            Prefix::Unc(server, share) => format!("//{server}/{share}/{joined}"),
        }
    }
}

impl std::fmt::Display for Parsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_string_with(&self.parts))
    }
}

/// Whether a stored path is absolute (`/…`, `C:\…`, `\\server\share\…`).
pub fn is_absolute(path: &str) -> bool {
    Parsed::parse(path).is_absolute()
}

/// `path` relative to the absolute directory `base_dir`, with `/` separators.
/// `None` if either isn't absolute, or they're on different drives or shares.
pub fn relativize(path: &str, base_dir: &str) -> Option<String> {
    let target = Parsed::parse(path);
    let base = Parsed::parse(base_dir);
    if !target.is_absolute() || target.prefix != base.prefix {
        return None;
    }
    let same = |a: &String, b: &String| {
        if target.case_insensitive() {
            a.to_lowercase() == b.to_lowercase()
        } else {
            a == b
        }
    };
    let common = target
        .parts
        .iter()
        .zip(&base.parts)
        .take_while(|(a, b)| same(a, b))
        .count();
    let mut parts = vec!["..".to_string(); base.parts.len() - common];
    parts.extend_from_slice(&target.parts[common..]);
    let relative = Parsed {
        prefix: Prefix::None,
        parts,
    };
    Some(relative.to_string())
}

/// The absolute location of a stored path, given the project folder. Absolute
/// stored paths are returned normalized.
pub fn resolve(base_dir: &str, stored: &str) -> String {
    if is_absolute(stored) {
        Parsed::parse(stored).to_string()
    } else {
        Parsed::parse(&format!("{base_dir}/{stored}")).to_string()
    }
}

/// Moves a stored path from one project folder to another: resolves it against
/// `from_dir`, then makes it relative to `to_dir`, or absolute if it can't be.
/// With `from_dir == to_dir` this is the "rewrite on save" step.
pub fn rebase(stored: &str, from_dir: &str, to_dir: &str) -> String {
    let absolute = resolve(from_dir, stored);
    relativize(&absolute, to_dir).unwrap_or(absolute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_detection() {
        assert!(is_absolute("/home/me/a.png"));
        assert!(is_absolute(r"C:\music\a.flac"));
        assert!(is_absolute("d:/x"));
        assert!(is_absolute(r"\\nas\media\a.flac"));
        assert!(!is_absolute("audio/a.flac"));
        assert!(!is_absolute(r"..\a.flac"));
    }

    #[test]
    fn relativize_unix() {
        let base = "/home/me/proj";
        assert_eq!(
            relativize("/home/me/proj/audio/a.flac", base).as_deref(),
            Some("audio/a.flac")
        );
        assert_eq!(
            relativize("/home/me/shared/a.png", base).as_deref(),
            Some("../shared/a.png")
        );
        assert_eq!(
            relativize("/a.png", base).as_deref(),
            Some("../../../a.png")
        );
        assert_eq!(
            relativize("/home/me/Proj/a.png", base).as_deref(),
            Some("../Proj/a.png")
        );
        assert_eq!(relativize("relative.png", base), None);
    }

    #[test]
    fn relativize_windows_drives() {
        let base = r"C:\Users\me\Videos\proj";
        assert_eq!(
            relativize(r"C:\Users\me\Videos\proj\img\bg.png", base).as_deref(),
            Some("img/bg.png")
        );
        assert_eq!(
            relativize(r"c:\users\ME\Music\a.flac", base).as_deref(),
            Some("../../Music/a.flac"),
            "drive letters and names compare case-insensitively"
        );
        assert_eq!(relativize(r"D:\Music\a.flac", base), None, "other drive");
        assert_eq!(relativize("/Music/a.flac", base), None, "no drive");
    }

    #[test]
    fn relativize_unc() {
        let base = r"\\nas\media\proj";
        assert_eq!(
            relativize(r"\\NAS\Media\audio\a.flac", base).as_deref(),
            Some("../audio/a.flac")
        );
        assert_eq!(relativize(r"\\nas\other\a.flac", base), None);
    }

    #[test]
    fn dot_dot_is_resolved_lexically() {
        assert_eq!(
            relativize(r"C:\a\b\..\c\.\d.png", r"C:\a\x\..").as_deref(),
            Some("c/d.png")
        );
        assert_eq!(resolve("/p", "../../../x.png"), "/x.png", "clamped at root");
        assert_eq!(resolve("/p/q", "../x.png"), "/p/x.png");
        assert_eq!(resolve(r"C:\p", r"img\..\a.png"), "C:/p/a.png");
    }

    #[test]
    fn resolve_keeps_absolute_paths() {
        assert_eq!(resolve("/p", r"D:\m\a.flac"), "D:/m/a.flac");
        assert_eq!(resolve("/p", r"\\nas\m\a.flac"), "//nas/m/a.flac");
    }

    #[test]
    fn rebase_on_save() {
        // Absolute inside the project folder → relative.
        assert_eq!(rebase(r"C:\p\img\a.png", r"C:\p", r"C:\p"), "img/a.png");
        // Backslashes in a relative path → forward slashes.
        assert_eq!(rebase(r"img\a.png", r"C:\p", r"C:\p"), "img/a.png");
        // Another drive stays absolute.
        assert_eq!(rebase(r"E:\a.png", r"C:\p", r"C:\p"), "E:/a.png");
    }

    #[test]
    fn rebase_on_save_as() {
        assert_eq!(
            rebase("img/a.png", "/old/proj", "/old/proj2"),
            "../proj/img/a.png"
        );
        assert_eq!(
            rebase("img/a.png", r"C:\proj", r"D:\proj"),
            "C:/proj/img/a.png"
        );
    }

    #[test]
    fn moving_the_folder_keeps_relative_paths_valid() {
        // The same stored path resolves inside whichever folder holds the project.
        assert_eq!(resolve(r"C:\proj", "audio/a.flac"), "C:/proj/audio/a.flac");
        assert_eq!(
            resolve(r"E:\backup\proj", "audio/a.flac"),
            "E:/backup/proj/audio/a.flac"
        );
    }
}
