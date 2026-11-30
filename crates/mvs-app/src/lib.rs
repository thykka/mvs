//! The mvs app: the app shell around the preview canvas
//! (`features/preview-playback.md`).
//!
//! The pure parts (tick planning, position readouts, letterboxing) are unit
//! tested; the window itself has no UI tests.

pub mod app;
pub mod dialog;
pub mod export_ui;
pub mod families;
pub mod file_dialog;
pub mod form;
pub mod images;
pub mod inspector;
pub mod key_edit;
pub mod key_rows;
pub mod layer_list;
pub mod media;
pub mod position;
pub mod preview;
pub mod project_view;
pub mod settings;
pub mod settings_ui;
pub mod stats;
pub mod strip;
pub mod tick;
pub mod time_field;
pub mod timeline;
pub mod unsaved;
pub mod videos;
