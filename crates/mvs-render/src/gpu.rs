//! A wgpu device for headless rendering (export and tests). The app passes
//! the device eframe created instead.

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// A device and its queue.
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_info: wgpu::AdapterInfo,
}

impl Gpu {
    /// Opens the preferred adapter without a window, on the primary backends
    /// (Vulkan, DX12, Metal): GL isn't a target, and Mesa's EGL setup can
    /// crash when threads race on it. `WGPU_BACKEND` and the other wgpu
    /// environment variables can override the choice.
    ///
    /// Tests must use [`Gpu::shared_for_tests`] instead (guardrail #18).
    pub fn headless() -> Result<Self, String> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("mvs headless"),
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU device: {e}"))?;
        Ok(Self {
            device,
            queue,
            adapter_info: adapter.get_info(),
        })
    }

    /// The test process's one device, behind a lock. Tests run on parallel
    /// threads, and software drivers (lavapipe in CI) don't survive threads
    /// creating, using or dropping devices at once (`docs/dev/LESSONS.md`).
    /// Clippy forbids [`Gpu::headless`] elsewhere, so tests can't make their
    /// own (guardrail #18).
    #[allow(clippy::disallowed_methods)]
    pub fn shared_for_tests() -> MutexGuard<'static, Gpu> {
        static GPU: OnceLock<Mutex<Gpu>> = OnceLock::new();
        GPU.get_or_init(|| {
            Mutex::new(
                Gpu::headless()
                    .expect("the GPU tests need an adapter (install mesa-vulkan-drivers on Linux)"),
            )
        })
        .lock()
        // A failed test panics while holding the lock; the device is still fine.
        .unwrap_or_else(PoisonError::into_inner)
    }
}
