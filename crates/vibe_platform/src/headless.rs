use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use vibe_input::InputState;
use vibe_render::Renderer;

use crate::{PlatformCallbacks, PlatformConfig};

/// Run the desktop game callbacks without creating a window or GPU surface.
pub fn run_headless(
    config: PlatformConfig,
    mut callbacks: impl PlatformCallbacks,
    mut input: InputState,
) -> Result<()> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .context("headless mode requires a wgpu adapter (hardware or software)")?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .context("create headless GPU device")?;
    let mut renderer =
        Renderer::new_headless(device, queue, config.virtual_width, config.virtual_height);
    let info = adapter.get_info();
    tracing::info!(name = %info.name, backend = ?info.backend, device_type = ?info.device_type,
        "Headless renderer initialized");
    callbacks.on_init(&renderer);

    const STEP: f32 = 1.0 / 60.0;
    let period = Duration::from_secs_f32(STEP);
    loop {
        let deadline = Instant::now() + period;
        callbacks.on_update(STEP, &mut input);
        callbacks.take_rumble_requests();
        if callbacks.on_headless_frame(&renderer) {
            callbacks.on_render(&mut renderer);
            renderer.render(callbacks.clear_color(), &callbacks.get_textures())?;
        }
        input.begin_frame();
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
}
