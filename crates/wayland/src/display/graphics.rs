//! Import the engine's Wayland buffers on a private render node. Composite
//! each page and its subsurfaces into a new, linear image. No client buffer
//! or engine-owned descriptor is handed to the desktop.
use super::*;
use anyhow::{Context, ensure};
use mellow_surface::graphics::{ARGB, DmaBuffer, Layout};
use smithay::{
    backend::{
        allocator::{
            Allocator, Buffer, Modifier,
            dmabuf::{AsDmabuf, Dmabuf},
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmNode, NodeType},
        egl::{EGLContext, EGLDisplay},
        renderer::{ImportDma, gles::GlesRenderer},
    },
    delegate_dmabuf,
    utils::DeviceFd,
    wayland::dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, ImportNotifier},
};
use std::{
    fs::OpenOptions,
    os::{fd::OwnedFd, unix::fs::OpenOptionsExt},
    path::Path,
};

pub(super) struct Graphics {
    renderer: GlesRenderer,
    allocator: GbmAllocator<DeviceFd>,
    report_import: bool,
}

impl Scene {
    pub(crate) fn accelerate(&mut self, display: &DisplayHandle, path: &Path) {
        let trace = std::env::var("MELLOW_GRAPHICS_TRACE").as_deref() == Ok("1");
        match Graphics::open(path, trace) {
            Ok((gpu, feedback)) => {
                self.dmabuf
                    .create_global_with_default_feedback::<Self>(display, &feedback);
                self.graphics = Some(Box::new(gpu));
                if trace {
                    eprintln!("Wayland GPU compositor ready");
                }
            }
            Err(error) if trace => eprintln!("Using Wayland shared memory. {error:#}"),
            Err(_) => {}
        }
    }
}

fn render_device(path: &Path) -> Result<(DeviceFd, DrmNode)> {
    ensure!(
        path.to_str()
            .and_then(|s| s.strip_prefix("/dev/dri/renderD"))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
        "Choose a DRM render node for the GPU test."
    );
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let node = DrmNode::from_file(&file)?;
    ensure!(
        node.ty() == NodeType::Render,
        "Choose a DRM render node for the GPU test."
    );
    Ok((DeviceFd::from(OwnedFd::from(file)), node))
}

// Limit the global to the 32-bit RGB layouts used by this compositor.
// The GL driver validates the modifier and plane layout during import.
fn rgb(code: Fourcc) -> bool {
    matches!(
        code,
        Fourcc::Argb8888 | Fourcc::Xrgb8888 | Fourcc::Abgr8888 | Fourcc::Xbgr8888
    )
}

impl Graphics {
    fn open(path: &Path, trace: bool) -> Result<(Self, smithay::wayland::dmabuf::DmabufFeedback)> {
        let (fd, node) = render_device(path)?;
        let device = GbmDevice::new(fd)?;
        // SAFETY: this new GBM device is private to the compositor thread.
        // Smithay owns the associated EGL display until the context is gone.
        let display = unsafe { EGLDisplay::new(device.clone())? };
        let context = EGLContext::new(&display)?;
        // SAFETY: this thread alone uses the context and its EGL resources.
        let renderer = unsafe { GlesRenderer::new(context)? };
        let allocator = GbmAllocator::new(device, GbmBufferFlags::RENDERING);
        let mut gpu = Self {
            renderer,
            allocator,
            report_import: trace,
        };

        // Before advertising anything to GTK, verify both the render target
        // and the desktop's fallback reader, including the channel order.
        let extent = Size::new(192, 144);
        let red = gpu
            .draw(extent, &[], Color32F::new(1., 0., 0., 1.))?
            .readback()?;
        ensure!(
            red.pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 255, 255]),
            "Unexpected color on the test surface."
        );
        let formats = gpu
            .renderer
            .dmabuf_formats()
            .into_iter()
            .filter(|f| rgb(f.code))
            .collect::<Vec<_>>();
        ensure!(!formats.is_empty(), "No compatible graphics formats.");
        let feedback = DmabufFeedbackBuilder::new(node.dev_id(), formats).build()?;
        Ok((gpu, feedback))
    }

    pub(super) fn compose(
        &mut self,
        top: &ToplevelSurface,
        extent: Size,
        time: u32,
    ) -> Result<Option<DmaBuffer>> {
        let surface = top.wl_surface();
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            render_elements_from_surface_tree(
                &mut self.renderer,
                surface,
                (0, 0),
                1.,
                1.,
                Kind::Unspecified,
            );
        let root = with_renderer_surface_state(surface, |state| state.surface_size()).flatten();
        let result = if elements.is_empty() || root != Some(extent.pair().into()) {
            None
        } else {
            Some(self.draw(extent, &elements, Color32F::new(1., 1., 1., 1.))?)
        };
        Scene::presented(surface, time);
        Ok(result)
    }

    fn draw(
        &mut self,
        extent: Size,
        elements: &[WaylandSurfaceRenderElement<GlesRenderer>],
        clear: Color32F,
    ) -> Result<DmaBuffer> {
        let buffer = self.allocator.create_buffer(
            extent.width(),
            extent.height(),
            Fourcc::Argb8888,
            &[Modifier::Linear],
        )?;
        let mut dma = buffer.export()?;
        ensure!(dma.num_planes() == 1 && dma.format().modifier == Modifier::Linear);
        let size = extent.pair().into();
        let damage = [Rectangle::from_size(size)];
        {
            let mut fb = self.renderer.bind(&mut dma)?;
            let mut frame = self.renderer.render(&mut fb, size, Transform::Normal)?;
            frame.clear(clear, &damage)?;
            draw_render_elements(&mut frame, 1., elements, &damage)?;
            frame.finish()?.wait()?;
        }
        let layout = Layout {
            size: extent,
            format: ARGB,
            stride: dma.strides().next().context("Missing graphics stride.")?,
            offset: dma.offsets().next().context("Missing graphics offset.")?,
            modifier: 0,
        };
        let fd = dma
            .handles()
            .next()
            .context("Missing graphics descriptor.")?
            .try_clone_to_owned()?;
        DmaBuffer::new(layout, fd)
    }
}

impl DmabufHandler for Scene {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    fn dmabuf_imported(&mut self, _: &DmabufGlobal, dma: Dmabuf, notifier: ImportNotifier) {
        if let Some(graphics) = &mut self.graphics
            && rgb(dma.format().code)
            && (1..=8192).contains(&dma.width())
            && (1..=8192).contains(&dma.height())
            && graphics.renderer.has_dmabuf_format(dma.format())
            && graphics.renderer.import_dmabuf(&dma, None).is_ok()
        {
            if std::mem::take(&mut graphics.report_import) {
                eprintln!("Wayland client DMA-BUF imported");
            }
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}

delegate_dmabuf!(Scene);
#[test]
fn the_compositor_accepts_only_drm_render_nodes() {
    for path in [
        "/dev/dri/card0",
        "/dev/dri/controlD64",
        "/dev/dri/renderD",
        "/dev/dri/renderD128/../../zero",
        "/dev/null",
        "renderD128",
    ] {
        assert!(render_device(Path::new(path)).is_err(), "{path}");
    }
}
