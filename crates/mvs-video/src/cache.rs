//! The proxy cache (`features/video-layer.md` → Proxies): proxies live in
//! `%LOCALAPPDATA%/mvs/proxies/` (the user cache folder elsewhere), keyed by
//! a hash of the source's absolute path, size and modification time, so the
//! project folder stays clean and a changed source gets a new proxy.
//!
//! The cap is soft: when a proxy is made, proxies the open project doesn't
//! use are removed, least recently used first, until the cache fits.
//! Proxies the open project uses are never removed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use mvs_core::determinism::StableHasher;

/// The default cap, until app settings make it a setting.
pub const CAP_BYTES: u64 = 20_000_000_000;

pub const EXTENSION: &str = "mvsproxy";

/// The proxy folder, if the platform says where caches go.
pub fn proxy_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    };
    base.map(|b| b.join("mvs").join("proxies"))
}

/// The proxy file name for a source: `<hash>.mvsproxy`.
pub fn proxy_name(absolute: &str, size: u64, modified_ns: u128) -> String {
    let mut h = StableHasher::default();
    h.write(absolute.as_bytes());
    h.write(&[0]);
    h.write(&size.to_le_bytes());
    h.write(&modified_ns.to_le_bytes());
    format!("{:016x}.{EXTENSION}", h.finish())
}

/// The proxy file name for the source file at `file`, from its metadata.
pub fn proxy_name_for(file: &Path) -> Result<String, String> {
    let absolute = std::path::absolute(file).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&absolute).map_err(|e| e.to_string())?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Ok(proxy_name(
        &absolute.to_string_lossy(),
        meta.len(),
        modified,
    ))
}

/// A proxy in the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub bytes: u64,
    /// When it was last used, in any unit that orders.
    pub last_used: u128,
}

/// What enforcing the cap does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trim {
    /// The proxies to remove, least recently used first.
    pub remove: Vec<String>,
    /// Set when the proxies in use alone exceed the cap: their total.
    pub over_cap: Option<u64>,
}

/// Which proxies to remove so the cache fits in `cap`: unused ones, least
/// recently used first, never one in `in_use`.
pub fn trim(entries: &[Entry], in_use: &BTreeSet<String>, cap: u64) -> Trim {
    let mut total: u64 = entries.iter().map(|e| e.bytes).sum();
    let mut unused: Vec<&Entry> = entries
        .iter()
        .filter(|e| !in_use.contains(&e.name))
        .collect();
    unused.sort_by(|a, b| a.last_used.cmp(&b.last_used).then(a.name.cmp(&b.name)));
    let mut remove = Vec::new();
    for e in unused {
        if total <= cap {
            break;
        }
        total -= e.bytes;
        remove.push(e.name.clone());
    }
    let used: u64 = entries
        .iter()
        .filter(|e| in_use.contains(&e.name))
        .map(|e| e.bytes)
        .sum();
    Trim {
        remove,
        over_cap: (used > cap).then_some(used),
    }
}

/// The complete proxies in `dir`.
pub fn list(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<Entry> = read
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let meta = e.metadata().ok()?;
            let ours = Path::new(&name).extension()? == EXTENSION;
            (ours && meta.is_file()).then(|| Entry {
                name,
                bytes: meta.len(),
                last_used: meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos()),
            })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// Enforces the cap in `dir` and returns [`Trim::over_cap`].
pub fn enforce(dir: &Path, in_use: &BTreeSet<String>, cap: u64) -> Option<u64> {
    let t = trim(&list(dir), in_use, cap);
    for name in &t.remove {
        let _ = std::fs::remove_file(dir.join(name));
    }
    t.over_cap
}

/// Marks a proxy as just used, for the least-recently-used order.
// Cache bookkeeping, not rendering: the wall clock is what "recently" means.
#[allow(clippy::disallowed_methods)]
pub fn touch(path: &Path) {
    if let Ok(f) = std::fs::File::options().append(true).open(path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_change_with_the_source() {
        let a = proxy_name("C:/v/a.mp4", 100, 5);
        assert!(a.ends_with(".mvsproxy") && a.len() == 16 + 9, "{a}");
        assert_eq!(a, proxy_name("C:/v/a.mp4", 100, 5), "stable");
        assert_ne!(a, proxy_name("C:/v/b.mp4", 100, 5));
        assert_ne!(a, proxy_name("C:/v/a.mp4", 101, 5));
        assert_ne!(a, proxy_name("C:/v/a.mp4", 100, 6));
    }

    fn entry(name: &str, bytes: u64, last_used: u128) -> Entry {
        Entry {
            name: name.into(),
            bytes,
            last_used,
        }
    }

    #[test]
    fn removes_least_recently_used_proxies_of_other_projects() {
        let entries = [
            entry("old", 40, 1),
            entry("mine", 50, 0),
            entry("newer", 40, 3),
            entry("new", 40, 2),
        ];
        let mine = BTreeSet::from(["mine".to_string()]);
        // 170 bytes, cap 100: drop old (130), then new (90).
        let t = trim(&entries, &mine, 100);
        assert_eq!(t.remove, ["old", "new"]);
        assert_eq!(t.over_cap, None);
        // Under the cap: nothing.
        assert_eq!(trim(&entries, &mine, 500), Trim::default());
    }

    #[test]
    fn proxies_in_use_are_kept_even_over_the_cap() {
        let entries = [entry("a", 60, 0), entry("b", 60, 1), entry("x", 10, 0)];
        let in_use = BTreeSet::from(["a".to_string(), "b".to_string()]);
        let t = trim(&entries, &in_use, 100);
        assert_eq!(t.remove, ["x"]);
        assert_eq!(t.over_cap, Some(120));
    }
}
