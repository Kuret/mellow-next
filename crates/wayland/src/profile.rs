//! A Gecko profile has one private Wayland connection and several independent
//! windows. Only the host chooses which view IDs are allowed to publish.
use super::*;
use mellow_surface::ViewId;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Viewport {
    pub size: Size,
    pub frozen: bool,
    pub focused: bool,
}

pub(crate) type Layout = BTreeMap<ViewId, Viewport>;

#[derive(Default)]
pub(crate) struct Channels {
    pub layout: Mutex<Option<Layout>>,
    pub frames: Mutex<BTreeMap<ViewId, Frame>>,
}

pub struct Profile {
    display: Host,
    channels: Arc<Channels>,
    last: Layout,
}

impl Profile {
    /// The caller gives the same one-use namespace to privileged GTK
    /// windows at launch. This is separate from the control socket secret.
    pub fn attach(directory: &Path, namespace: String) -> Result<Self> {
        ensure!(
            namespace.len() == 48 && namespace.bytes().all(|c| c.is_ascii_alphanumeric()),
            "Invalid window identifier."
        );
        let socket = ListeningSocket::bind_absolute(directory.join("wayland-0"))?;
        let size = Size::new(1280, 720);
        let channels = Arc::new(Channels::default());
        let target = channels.clone();
        let display = Host::start(
            size,
            "profile-wayland".into(),
            Some(thread::current()),
            move |state, receiver| {
                run(
                    socket,
                    size,
                    state,
                    receiver,
                    None,
                    Some((namespace, target)),
                )
            },
        )?;
        Ok(Self {
            display,
            channels,
            last: Layout::new(),
        })
    }

    pub fn update(
        &mut self,
        layout: BTreeMap<ViewId, Viewport>,
    ) -> Result<BTreeMap<ViewId, Frame>> {
        if let Some(reason) = self.display.error() {
            bail!(reason);
        }
        if layout != self.last {
            *self.channels.layout.lock().unwrap() = Some(layout.clone());
            self.last = layout;
            self.display.notify();
        }
        let mut frames = std::mem::take(&mut *self.channels.frames.lock().unwrap());
        frames.retain(|id, frame| {
            self.last
                .get(id)
                .is_some_and(|v| !v.frozen && v.size == frame.size)
        });
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_current_visible_view_receives_a_frame() -> Result<()> {
        let home = tempfile::tempdir()?;
        assert!(Profile::attach(home.path(), "x".repeat(12)).is_err());
        let mut profile = Profile::attach(home.path(), "x".repeat(48))?;
        let size = Size::new(800, 500);
        let id = |n| ViewId::new(n).unwrap();
        for n in 1..=4 {
            profile.channels.frames.lock().unwrap().insert(
                id(n),
                Frame {
                    size,
                    pixels: vec![],
                },
            );
        }
        let visible = Viewport {
            size,
            frozen: false,
            focused: true,
        };
        let frames = profile.update(BTreeMap::from([
            (id(1), visible),
            (
                id(2),
                Viewport {
                    size: Size::new(720, 460),
                    ..visible
                },
            ),
            (
                id(3),
                Viewport {
                    frozen: true,
                    ..visible
                },
            ),
        ]))?;
        assert_eq!(frames.keys().copied().collect::<Vec<_>>(), [id(1)]);
        assert!(profile.update(Layout::new())?.is_empty());
        drop(profile);
        ensure!(!home.path().join("wayland-0").exists());
        Ok(())
    }
}
