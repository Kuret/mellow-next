//! A surfaceless ES 3 context confined to CEF's UI thread. The CEF GPU
//! process and this client do not share an OpenGL context or texture names.
use anyhow::{Context as _, Result, ensure};
use khronos_egl as egl;
use std::ptr;

const SURFACELESS_MESA: u32 = 0x31DD;

pub(super) struct Context {
    pub api: egl::DynamicInstance,
    pub display: egl::Display,
    pub context: egl::Context,
}

impl Context {
    pub fn new() -> Result<Self> {
        // SAFETY: ask the system EGL loader for its complete 1.5 ABI. MESA's
        // surfaceless platform requires EGL_DEFAULT_DISPLAY and no attributes.
        let api = unsafe {
            egl::DynamicInstance::<egl::EGL1_5>::load_required_from_filename("libEGL.so.1")?
        };
        let display = unsafe {
            api.get_platform_display(SURFACELESS_MESA, ptr::null_mut(), &[egl::ATTRIB_NONE])?
        };
        let version = api.initialize(display)?;
        ensure!(version >= (1, 5), "EGL 1.5 is required.");
        let extensions = api.query_string(Some(display), egl::EXTENSIONS)?.to_str()?;
        for name in [
            "EGL_EXT_image_dma_buf_import",
            "EGL_EXT_image_dma_buf_import_modifiers",
            "EGL_KHR_surfaceless_context",
        ] {
            ensure!(
                extensions.split_ascii_whitespace().any(|e| e == name),
                "Missing {name}."
            );
        }
        let config = api
            .choose_first_config(
                display,
                &[
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_ES3_BIT,
                    egl::NONE,
                ],
            )?
            .context("No OpenGL ES 3 configuration.")?;
        let restore = Binding::bind(&api)?;
        let context = api.create_context(
            display,
            config,
            None,
            &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
        )?;
        drop(restore);
        Ok(Self {
            api,
            display,
            context,
        })
    }

    pub fn enter(&self) -> Result<Current<'_>> {
        let binding = Binding::bind(&self.api)?;
        self.api
            .make_current(self.display, None, None, Some(self.context))?;
        Ok(Current {
            binding,
            display: self.display,
        })
    }

    pub fn function(&self, name: &str) -> Result<extern "system" fn()> {
        self.api
            .get_proc_address(name)
            .with_context(|| format!("Missing {name}."))
    }

    pub fn image(&self, image: egl::Image) -> Image<'_> {
        Image(self, image)
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let _ = self.api.destroy_context(self.display, self.context);
        // eglTerminate would invalidate other users of this process-wide display.
    }
}

pub(super) struct Image<'a>(&'a Context, pub egl::Image);

impl Drop for Image<'_> {
    fn drop(&mut self) {
        let _ = self.0.api.destroy_image(self.0.display, self.1);
    }
}

struct Binding<'a>(&'a egl::DynamicInstance, egl::Enum);
impl<'a> Binding<'a> {
    fn bind(api: &'a egl::DynamicInstance) -> Result<Self> {
        ensure!(
            api.get_current_context().is_none(),
            "CEF is using the current EGL context."
        );
        let old = api.query_api();
        api.bind_api(egl::OPENGL_ES_API)?;
        Ok(Self(api, old))
    }
}
impl Drop for Binding<'_> {
    fn drop(&mut self) {
        let _ = self.0.bind_api(self.1);
    }
}

pub(super) struct Current<'a> {
    binding: Binding<'a>,
    display: egl::Display,
}
impl Drop for Current<'_> {
    fn drop(&mut self) {
        let _ = self.binding.0.make_current(self.display, None, None, None);
    }
}
