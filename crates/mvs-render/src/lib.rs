//! GPU rendering for mvs: the compositor (`features/compositor.md`).
//!
//! Preview and export render a project through [`pipeline::FramePipeline`].
//!
//! The pure math (units, color, transforms, which layers a frame draws) lives
//! in modules with no GPU types, so it's unit-tested without a device. The
//! GPU side is [`compositor::Compositor`], with headless devices from
//! [`gpu::Gpu`] and readback in [`readback`]. Image layers: decoding and mips
//! in [`image`], fitting in [`fit`], drawing in [`image_layer`]. Text layers: layout and
//! rasterization in [`text`], drawing in [`text_layer`]. Script layers: their
//! workers in [`scripts`], vector-mode drawing in [`vector`], script text's
//! glyph atlas in [`glyphs`]. Filter layers: definitions in [`filter`],
//! which layers a frame draws and how filters chain in [`frame`].

pub mod color;
pub mod compositor;
pub mod content;
pub mod declarations;
pub mod filter;
pub mod fit;
pub mod frame;
pub mod geometry;
pub mod glyphs;
pub mod gpu;
pub mod image_layer;
pub mod pipeline;
pub mod readback;
pub mod scripts;
pub mod text;
pub mod text_layer;
pub mod units;
pub mod vector;

/// Image decoding and mips, shared with script workers.
pub use mvs_script::image;

pub use compositor::{Compositor, FrameItem, FrameSettings, LayerInput};
pub use pipeline::{FramePipeline, MediaSource, Scene};
pub use units::{PreviewScale, RenderSize};
