//! Reading frames back from the GPU (`features/compositor.md` → Preview scale
//! and readback).
//!
//! Two staging buffers, mapped asynchronously, so the GPU renders frame
//! `n + 1` while frame `n` is read back. Per frame:
//! 1. [`Readback::copy`] records the copy of the output texture (and first
//!    hands back the frame that used the same buffer two frames ago),
//! 2. the caller submits the encoder,
//! 3. [`Readback::submitted`] starts mapping the buffer.
//!
//! [`Readback::finish`] drains the frames still in flight.

use std::sync::mpsc;

/// Bytes per pixel of the output texture (RGBA8).
const BYTES_PER_PIXEL: u32 = 4;

/// Row stride of a copy: `width × 4`, padded to wgpu's 256-byte alignment.
pub fn padded_row_bytes(width: u32) -> u32 {
    (width * BYTES_PER_PIXEL).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// A frame's pixels: tightly packed RGBA8 rows, top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The caller's tag, usually the frame number.
    pub tag: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

struct InFlight {
    tag: u64,
    width: u32,
    height: u32,
    submission: Option<wgpu::SubmissionIndex>,
    mapped: Option<mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

struct Slot {
    buffer: Option<wgpu::Buffer>,
    frame: Option<InFlight>,
}

pub struct Readback {
    slots: [Slot; 2],
    /// The slot the next [`Readback::copy`] uses.
    next: usize,
    /// The slot the last copy used, waiting for [`Readback::submitted`].
    recorded: Option<usize>,
}

impl Default for Readback {
    fn default() -> Self {
        Self::new()
    }
}

impl Readback {
    pub fn new() -> Self {
        Self {
            slots: [0, 1].map(|_| Slot {
                buffer: None,
                frame: None,
            }),
            next: 0,
            recorded: None,
        }
    }

    /// Records a copy of `texture` (RGBA8) into the next staging buffer. If
    /// that buffer still holds an earlier frame, waits for it and returns it.
    pub fn copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        tag: u64,
    ) -> Result<Option<Frame>, String> {
        let i = self.next;
        let done = self.take(device, i)?;
        let (width, height) = (texture.width(), texture.height());
        let stride = padded_row_bytes(width);
        let size = u64::from(stride) * u64::from(height);
        let slot = &mut self.slots[i];
        if slot.buffer.as_ref().is_none_or(|b| b.size() != size) {
            slot.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }));
        }
        let Some(buffer) = &slot.buffer else {
            return Err("readback buffer missing".into());
        };
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        slot.frame = Some(InFlight {
            tag,
            width,
            height,
            submission: None,
            mapped: None,
        });
        self.recorded = Some(i);
        self.next = 1 - i;
        Ok(done)
    }

    /// Call after submitting the encoder passed to [`Readback::copy`].
    pub fn submitted(&mut self, submission: wgpu::SubmissionIndex) {
        let Some(i) = self.recorded.take() else {
            return;
        };
        let slot = &mut self.slots[i];
        let (Some(buffer), Some(frame)) = (&slot.buffer, &mut slot.frame) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            // The receiver only disappears if the frame was dropped.
            let _ = tx.send(r);
        });
        frame.submission = Some(submission);
        frame.mapped = Some(rx);
    }

    /// Waits for the frames still in flight and returns them, oldest first.
    pub fn finish(&mut self, device: &wgpu::Device) -> Result<Vec<Frame>, String> {
        let mut out = Vec::new();
        for i in [self.next, 1 - self.next] {
            if let Some(f) = self.take(device, i)? {
                out.push(f);
            }
        }
        Ok(out)
    }

    fn take(&mut self, device: &wgpu::Device, i: usize) -> Result<Option<Frame>, String> {
        let slot = &mut self.slots[i];
        let Some(frame) = slot.frame.take() else {
            return Ok(None);
        };
        let (Some(buffer), Some(submission), Some(mapped)) =
            (&slot.buffer, frame.submission, frame.mapped)
        else {
            return Err("a readback copy was recorded but never submitted".into());
        };
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .map_err(|e| format!("waiting for the GPU: {e}"))?;
        mapped
            .recv()
            .map_err(|e| format!("readback mapping: {e}"))?
            .map_err(|e| format!("readback mapping: {e}"))?;
        let stride = padded_row_bytes(frame.width) as usize;
        let row = (frame.width * BYTES_PER_PIXEL) as usize;
        let mut pixels = Vec::with_capacity(row * frame.height as usize);
        {
            let data = buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("readback mapping: {e}"))?;
            for y in 0..frame.height as usize {
                pixels.extend_from_slice(&data[y * stride..y * stride + row]);
            }
        }
        buffer.unmap();
        Ok(Some(Frame {
            tag: frame.tag,
            width: frame.width,
            height: frame.height,
            pixels,
        }))
    }
}

/// Copies `texture` (RGBA8) to the CPU and waits for it: for tests and one-off
/// stills. Export uses [`Readback`] directly to overlap frames.
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Frame, String> {
    let mut readback = Readback::new();
    let mut encoder = device.create_command_encoder(&Default::default());
    readback.copy(device, &mut encoder, texture, 0)?;
    readback.submitted(queue.submit([encoder.finish()]));
    readback
        .finish(device)?
        .pop()
        .ok_or_else(|| "no frame read back".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_padded_to_256_bytes() {
        assert_eq!(padded_row_bytes(64), 256);
        assert_eq!(padded_row_bytes(65), 512);
        assert_eq!(padded_row_bytes(160), 768);
        assert_eq!(padded_row_bytes(1920), 7680);
    }
}
