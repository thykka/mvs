//! GPU rendering for mvs: the compositor (`features/compositor.md`).
//!
//! The pure math (units, color, transforms, which layers a frame draws) lives
//! in modules with no GPU types, so it's unit-tested without a device. The
//! GPU side is [`compositor::Compositor`], with headless devices from
//! [`gpu::Gpu`] and readback in [`readback`].

pub mod color;
pub mod compositor;
pub mod content;
pub mod frame;
pub mod geometry;
pub mod gpu;
pub mod readback;
pub mod units;

pub use compositor::{Compositor, FrameSettings, LayerInput};
pub use units::{PreviewScale, RenderSize};
