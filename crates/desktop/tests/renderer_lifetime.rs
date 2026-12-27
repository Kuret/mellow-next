//! EGL can share the native display with the window even when a Vulkan
//! adapter renders the frames. A worker must not be its last device owner.
#![cfg(target_os = "linux")]

use gpui_renderer_wgpu::{WgpuAtlas, wgpu};
use std::sync::Arc;

#[test]
#[ignore = "requires a Vulkan adapter (software is sufficient)"]
fn closing_an_atlas_waits_for_the_device_poll() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = gpui::block_on(adapter.request_device(&Default::default()))?;
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    for i in 0..96 {
        let atlas = WgpuAtlas::new(
            device.clone(),
            queue.clone(),
            wgpu::TextureFormat::Bgra8Unorm,
        );
        queue.submit([]);
        atlas.schedule_reclaim_poll();
        if i % 2 == 0 {
            std::thread::yield_now();
            atlas.schedule_reclaim_poll();
        }
        // No sleep or additional poll here. The display can disappear as soon
        // as the atlas goes out of scope.
        drop(atlas);
        assert_eq!(Arc::strong_count(&device), 1);
        assert_eq!(Arc::strong_count(&queue), 1);
    }
    Ok(())
}
