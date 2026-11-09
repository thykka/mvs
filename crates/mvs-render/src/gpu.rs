//! A wgpu device for headless rendering (export and tests). The app passes
//! the device eframe created instead.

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
}
