//! The installed font families, scanned once on a background thread at
//! startup, so nothing on the UI thread waits for the system's fonts
//! (`features/layer-list-inspector.md` → Text inspector).

use std::sync::mpsc::{Receiver, channel};

use mvs_render::text::installed_families;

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
}
