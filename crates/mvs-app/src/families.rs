//! The installed font families, scanned once on a background thread at
//! startup, so nothing on the UI thread waits for the system's fonts
//! (`features/layer-list-inspector.md` → Text inspector).

use std::sync::mpsc::{Receiver, channel};

use mvs_core::project::DEFAULT_FAMILY;
use mvs_render::text::installed_families;

#[derive(Default)]
pub struct Families {
    scan: Option<Receiver<Vec<String>>>,
    /// Sorted case-insensitively; empty until the scan is done.
    names: Vec<String>,
}

impl Families {
    /// Starts the scan.
    pub fn scan() -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            // The receiver is gone only if the app closed.
            let _ = tx.send(installed_families());
        });
        Self {
            scan: Some(rx),
            names: Vec::new(),
        }
    }

    /// Picks up the scan's result once it's done.
    pub fn poll(&mut self) {
        if let Some(names) = self.scan.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.names = names;
            self.scan = None;
        }
    }

    /// Whether `name` is installed (or bundled), ignoring case. `None` until
    /// the scan is done.
    pub fn contains(&self, name: &str) -> Option<bool> {
        if self.scan.is_some() {
            return None;
        }
        Some(
            self.names
                .binary_search_by(|n| n.to_lowercase().cmp(&name.to_lowercase()))
                .is_ok(),
        )
    }

    /// The scanned names, or `None` while the scan runs.
    pub fn names(&self) -> Option<&[String]> {
        self.scan.is_none().then_some(self.names.as_slice())
    }
}

/// The font dropdown's entries for what's typed in its filter: the bundled
/// family pinned first, then the others, each kept when its name contains
/// every word of the filter, ignoring case.
pub fn matching<'a>(names: &'a [String], filter: &str) -> Vec<&'a str> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let keep = |name: &str| {
        let name = name.to_lowercase();
        words.iter().all(|w| name.contains(w.as_str()))
    };
    let others = names
        .iter()
        .map(String::as_str)
        .filter(|n| !n.eq_ignore_ascii_case(DEFAULT_FAMILY));
    std::iter::once(DEFAULT_FAMILY)
        .chain(others)
        .filter(|n| keep(n))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|&n| n.to_owned()).collect()
    }

    #[test]
    fn the_bundled_family_is_pinned_once() {
        let n = names(&["Arial", "Inter Variable", "Zapfino"]);
        assert_eq!(matching(&n, ""), ["Inter Variable", "Arial", "Zapfino"]);
        // Even before (or without) the scan.
        assert_eq!(matching(&[], ""), ["Inter Variable"]);
    }

    #[test]
    fn the_filter_ignores_case_and_word_order() {
        let n = names(&["Arial", "Arial Black", "DejaVu Sans Mono", "Inter Variable"]);
        assert_eq!(matching(&n, "ARIAL"), ["Arial", "Arial Black"]);
        // A substring anywhere: "ari" is in "Inter Variable" too.
        assert_eq!(matching(&n, "ari")[0], "Inter Variable");
        assert_eq!(matching(&n, "mono sans"), ["DejaVu Sans Mono"]);
        assert_eq!(matching(&n, "  var "), ["Inter Variable"]);
        assert!(matching(&n, "nope").is_empty());
    }
}
