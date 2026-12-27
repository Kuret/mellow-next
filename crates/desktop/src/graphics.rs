//! Local Wayland Chromium images. CEF's pixmaps never enter this process.
//! The trusted helper sends new, immutable, linear GBM allocations after
//! completing its blit. A GPU import failure keeps the original descriptor
//! available for the same frame's readback, including after device loss.
use anyhow::{Context as _, Result, ensure};
use ash::{ext, khr, vk};
use gpui::ImageId;
use gpui_renderer_wgpu::{
    external::{self, ImageSource, Registration},
    wgpu::{
        self, Device, Queue, Texture,
        hal::{self, api::Vulkan},
        wgt::TextureUses,
    },
};
use mellow_host::graphics::{ARGB, DmaBuffer, Layout};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, Ordering},
};

pub fn install() {
    if std::env::var("MELLOW_ACCELERATED").as_deref() == Ok("shared") {
        external::set_device_factory(open_device);
    }
}

fn open_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Option<(Device, Queue)> {
    if !adapter.features().contains(desc.required_features)
        || !desc.required_limits.check_limits(&adapter.limits())
    {
        return None;
    }
    let raw = {
        // SAFETY: the HAL adapter is borrowed just for this creation. Add
        // only an advertised extension with no feature struct or queue
        // requirements. All of GPUI's feature and limit choices are retained.
        let physical = unsafe { adapter.as_hal::<Vulkan>() }?;
        let caps = physical.physical_device_capabilities();
        if physical.shared_instance().instance_api_version() < vk::API_VERSION_1_1
            || caps.properties().api_version < vk::API_VERSION_1_1
            || !required_extensions()
                .iter()
                .all(|ext| caps.supports_extension(ext))
        {
            return None;
        }
        unsafe {
            physical
                .open_with_callback(
                    desc.required_features,
                    &desc.required_limits,
                    &desc.memory_hints,
                    Some(Box::new(|args| {
                        let foreign = ext::queue_family_foreign::NAME;
                        if !args.extensions.contains(&foreign) {
                            args.extensions.push(foreign);
                        }
                    })),
                )
                .ok()?
        }
    };
    // SAFETY: this is the adapter and exact descriptor used above.
    unsafe { adapter.create_device_from_hal::<Vulkan>(raw, desc) }.ok()
}

fn required_extensions() -> [&'static std::ffi::CStr; 4] {
    [
        ext::external_memory_dma_buf::NAME,
        ext::image_drm_format_modifier::NAME,
        khr::external_memory_fd::NAME,
        ext::queue_family_foreign::NAME,
    ]
}

pub(crate) fn register(id: ImageId, source: DmaBuffer) -> Registration {
    Registration::new(id, Arc::new(Frame(source)))
}

struct Frame(DmaBuffer);

impl ImageSource for Frame {
    fn import(&self, device: &Device, queue: &Queue) -> Result<Texture> {
        static TRACE: OnceLock<bool> = OnceLock::new();
        let trace =
            *TRACE.get_or_init(|| std::env::var("MELLOW_GRAPHICS_TRACE").as_deref() == Ok("1"));
        match self.native(device, queue) {
            Ok(texture) => {
                if trace {
                    static FRAMES: AtomicU64 = AtomicU64::new(0);
                    let count = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
                    if count == 1 || count.is_multiple_of(120) {
                        eprintln!(
                            "Vulkan texture {count} {}x{}",
                            texture.width(),
                            texture.height()
                        );
                    }
                }
                Ok(texture)
            }
            Err(error) => {
                if trace {
                    eprintln!("Chromium readback. {error}");
                }
                self.fallback(device, queue)
            }
        }
    }
}

fn descriptor(layout: Layout) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("Chromium page"),
        size: wgpu::Extent3d {
            width: layout.size.width(),
            height: layout.size.height(),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

impl Frame {
    fn native(&self, device: &Device, queue: &Queue) -> Result<Texture> {
        let layout = self.0.layout();
        ensure!(
            layout.format == ARGB && layout.modifier == 0,
            "Unsupported native layout."
        );
        let descriptor = descriptor(layout);
        let source = hal::TextureDescriptor {
            label: descriptor.label,
            size: descriptor.size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: descriptor.dimension,
            format: descriptor.format,
            usage: TextureUses::RESOURCE,
            memory_flags: hal::MemoryFlags::empty(),
            texture_binding_view_dimension: None,
            view_formats: vec![],
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let image = {
            // SAFETY: only borrow this device. The layout and FD are from
            // the trusted GBM allocator on the profile's inherited socket.
            // Check support before transferring a duplicate, not our only FD.
            let vk =
                unsafe { device.as_hal::<Vulkan>() }.context("The window is not using Vulkan.")?;
            check_format(&vk, layout)?;
            let fd = self.0.export()?;
            let texture = unsafe {
                vk.texture_from_dmabuf_fd(
                    fd,
                    &source,
                    layout.modifier,
                    layout.stride.into(),
                    layout.offset.into(),
                )
            }
            .map_err(|e| anyhow::anyhow!("Cannot import graphics memory. {e:?}"))?;
            // SAFETY: this fresh encoder and the imported image are on the
            // same device. wgpu retains ownership of the command buffer.
            let acquired = unsafe {
                encoder.as_hal_mut::<Vulkan, _, _>(|raw| {
                    if let Some(raw) = raw {
                        acquire(&vk, raw.raw_handle(), texture.raw_handle());
                        true
                    } else {
                        false
                    }
                })
            };
            if !acquired {
                // SAFETY: no command references this HAL image.
                unsafe {
                    hal::Device::destroy_texture(&*vk, texture);
                }
                anyhow::bail!("Cannot acquire the graphics encoder.");
            }
            texture
        };
        queue.submit([encoder.finish()]);
        // SAFETY: the entire image was initialized by the synchronous
        // helper blit. The preceding submission acquires ownership in
        // SHADER_READ_ONLY_OPTIMAL, matching wgpu's RESOURCE state. All
        // subsequent draws are ordered on this very same wgpu queue.
        let texture = unsafe {
            device.create_texture_from_hal::<Vulkan>(
                image,
                &descriptor,
                TextureUses::RESOURCE,
                true,
            )
        };
        // The raw acquisition command is invisible to wgpu's tracker.
        // Keep the image alive even if its atlas tile is dropped before use.
        let hold = texture.clone();
        queue.on_submitted_work_done(move || drop(hold));
        Ok(texture)
    }

    fn fallback(&self, device: &Device, queue: &Queue) -> Result<Texture> {
        let frame = self.0.readback()?;
        let mut desc = descriptor(self.0.layout());
        desc.usage |= wgpu::TextureUsages::COPY_DST;
        let texture = device.create_texture(&desc);
        queue.write_texture(
            texture.as_image_copy(),
            &frame.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * desc.size.width),
                rows_per_image: None,
            },
            desc.size,
        );
        Ok(texture)
    }
}

fn check_format(device: &hal::vulkan::Device, layout: Layout) -> Result<()> {
    ensure!(
        required_extensions()
            .iter()
            .all(|ext| device.enabled_device_extensions().contains(ext)),
        "Native texture extensions unavailable."
    );
    let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let mut drm = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .drm_format_modifier(layout.modifier);
    let format = vk::PhysicalDeviceImageFormatInfo2::default()
        .ty(vk::ImageType::TYPE_2D)
        .format(vk::Format::B8G8R8A8_UNORM)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::SAMPLED)
        .push_next(&mut external)
        .push_next(&mut drm);
    let mut support = vk::ExternalImageFormatProperties::default();
    let mut result = vk::ImageFormatProperties2::default().push_next(&mut support);
    // SAFETY: the queried physical device belongs to this Vulkan 1.1+
    // instance. All extension structures live until the call returns.
    unsafe {
        device
            .shared_instance()
            .raw_instance()
            .get_physical_device_image_format_properties2(
                device.raw_physical_device(),
                &format,
                &mut result,
            )
    }
    .context("Cannot sample a linear BGRA image.")?;
    let max = result.image_format_properties.max_extent;
    ensure!(
        layout.size.width() <= max.width
            && layout.size.height() <= max.height
            && support
                .external_memory_properties
                .external_memory_features
                .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE),
        "The driver cannot import this image."
    );
    Ok(())
}

/// The GLES client finished writing before transferring the descriptor.
/// There will be no further foreign access to this allocation.
unsafe fn acquire(device: &hal::vulkan::Device, encoder: vk::CommandBuffer, image: vk::Image) {
    let barrier = vk::ImageMemoryBarrier::default()
        .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
        .dst_queue_family_index(device.queue_family_index())
        .old_layout(vk::ImageLayout::GENERAL)
        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .dst_access_mask(vk::AccessFlags::SHADER_READ)
        .image(image)
        .subresource_range(
            vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .level_count(1)
                .layer_count(1),
        );
    // SAFETY: called only with the current open command buffer and a new
    // external image, both owned by this device. No raw handles escape.
    unsafe {
        device.raw_device().cmd_pipeline_barrier(
            encoder,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier],
        );
    }
}
