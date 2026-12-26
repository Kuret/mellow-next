//! Local, per-generation host handles used by the desktop lab.
mod pipe;

use anyhow::Result;
pub use mellow_model::Engine;
pub use mellow_surface::{Frame, Input, Size};
use std::path::PathBuf;

pub trait Host: Send {
    fn send(&mut self, input: Input);
    fn take_frame(&self) -> Option<Frame>;
    fn error(&self) -> Option<String>;
    fn frozen(&self) -> bool;
    fn freeze(&self, frozen: bool);
    fn stop(&self);
}

#[cfg(target_os = "linux")]
impl Host for mellow_wayland::Host {
    fn send(&mut self, input: Input) {
        self.send(input)
    }
    fn take_frame(&self) -> Option<Frame> {
        self.take_frame()
    }
    fn error(&self) -> Option<String> {
        self.error()
    }
    fn frozen(&self) -> bool {
        self.frozen()
    }
    fn freeze(&self, frozen: bool) {
        self.freeze(frozen)
    }
    fn stop(&self) {
        self.stop()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Wayland(Engine),
    Offscreen { filtering: bool },
}

pub fn launch(mode: Mode, binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
    match mode {
        #[cfg(target_os = "linux")]
        Mode::Wayland(engine) => Ok(Box::new(mellow_wayland::Host::launch(
            engine, binary, url, size,
        )?)),
        #[cfg(not(target_os = "linux"))]
        Mode::Wayland(_) => anyhow::bail!("Wayland is available only on Linux."),
        Mode::Offscreen { filtering } => {
            Ok(Box::new(pipe::Cef::launch(binary, url, size, filtering)?))
        }
    }
}
