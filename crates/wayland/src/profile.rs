//! A browser profile has one private Wayland display and several independent
//! windows. Only the host chooses which view IDs are allowed to publish.
use super::*;
use mellow_surface::{Surface, ViewId};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Viewport {
    pub size: Size,
    pub frozen: bool,
    pub focused: bool,
    /// Counts every request for a size, even for the one it already has.
    pub resizes: u32,
}

pub(crate) type Layout = BTreeMap<ViewId, Viewport>;

#[derive(Default)]
pub(crate) struct Channels {
    pub render_node: Option<PathBuf>,
    pub pending: Mutex<Updates>,
    pub frames: Mutex<BTreeMap<ViewId, Surface>>,
}

#[derive(Default)]
pub(crate) struct Updates {
    pub layout: Option<Layout>,
    pub events: Vec<(ViewId, Input)>,
    pub flushed: Option<SyncSender<()>>,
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
        Self::attach_with_render_node(directory, namespace, None)
    }

    pub fn attach_with_render_node(
        directory: &Path,
        namespace: String,
        render_node: Option<PathBuf>,
    ) -> Result<Self> {
        ensure!(
            namespace.len() == 48 && namespace.bytes().all(|c| c.is_ascii_alphanumeric()),
            "Invalid window identifier."
        );
        let socket = ListeningSocket::bind_absolute(directory.join("wayland-0"))?;
        let size = Size::new(1280, 720);
        let channels = Arc::new(Channels {
            render_node,
            ..Channels::default()
        });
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
    ) -> Result<BTreeMap<ViewId, Surface>> {
        self.dispatch(layout, Vec::new(), None)
    }

    /// The compositor resolves each event against the latest trusted
    /// viewport. A discarded or hidden target must never donate an event
    /// to another page, even if it is now at exactly the same coordinates.
    /// A single producer can request a signal after these events have
    /// reached the Wayland socket, before switching to a second channel.
    pub fn dispatch(
        &mut self,
        layout: BTreeMap<ViewId, Viewport>,
        events: Vec<(ViewId, Input)>,
        flushed: Option<SyncSender<()>>,
    ) -> Result<BTreeMap<ViewId, Surface>> {
        if let Some(reason) = self.display.error() {
            bail!(reason);
        }
        if layout != self.last || !events.is_empty() || flushed.is_some() {
            let mut pending = self.channels.pending.lock().unwrap();
            ensure!(
                pending.events.len().saturating_add(events.len()) <= 2048,
                "The display stopped accepting input."
            );
            if layout != self.last {
                pending.events.retain(|(id, input)| {
                    layout.get(id).is_some_and(|v| {
                        !v.frozen && (!matches!(input, Input::Key(..)) || v.focused)
                    })
                });
                pending.layout = Some(layout.clone());
                self.last = layout;
            }
            if let Some(signal) = flushed {
                ensure!(pending.flushed.is_none(), "Pending display flush.");
                pending.flushed = Some(signal);
            }
            pending.events.extend(events);
            drop(pending);
            self.display.notify();
        }
        let mut frames = std::mem::take(&mut *self.channels.frames.lock().unwrap());
        frames.retain(|id, frame| {
            self.last
                .get(id)
                .is_some_and(|v| !v.frozen && v.size == frame.size())
        });
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excessive_input_is_refused_without_waiting_for_a_client() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut profile = Profile::attach(home.path(), "x".repeat(48))?;
        let events = vec![(ViewId::MIN, Input::Key(14, true)); 2049];
        assert!(profile.dispatch(Layout::new(), events, None).is_err());
        assert!(profile.update(Layout::new())?.is_empty());
        Ok(())
    }

    #[test]
    fn flush_after_an_already_drained_batch_still_wakes_the_display() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut profile = Profile::attach(home.path(), "x".repeat(48))?;
        for _ in 0..3 {
            let (send, receive) = mpsc::sync_channel(1);
            profile.dispatch(Layout::new(), Vec::new(), Some(send))?;
            receive.recv_timeout(Duration::from_secs(2))?;
        }
        Ok(())
    }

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
                Surface::Pixels(Frame {
                    size,
                    pixels: vec![],
                }),
            );
        }
        let visible = Viewport {
            size,
            frozen: false,
            focused: true,
            resizes: 0,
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
