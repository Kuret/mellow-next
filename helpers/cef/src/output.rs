//! Never block a CEF callback on a full pipe. Queue one wakeup per active
//! view so video in one split cannot starve navigation in another.
use mellow_surface::{Frame, Packet, ProfileReply, Surface, ViewId, WebEvent};
use std::{
    collections::VecDeque,
    io::{self, BufWriter, Write},
    sync::{Arc, Mutex, mpsc},
    thread,
};

/// The longest private reply, so that its buffer never grows and leaves a
/// copy behind. A header of 32 KiB, two values and the routing fields.
const PRIVATE: usize = 48 << 10;

fn private(packet: &Packet) -> bool {
    matches!(
        packet,
        Packet::Forms(mellow_surface::forms::Event::Values { .. })
    )
}

/// The writer and standard output both keep what they wrote last. Send a
/// login around them, in order, from a buffer that is erased afterwards.
fn around(
    writer: &mut impl Write,
    write: impl FnOnce(&mut Vec<u8>) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    writer.flush()?;
    let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(PRIVATE));
    write(&mut bytes)?;
    #[cfg(unix)]
    let pipe = std::os::fd::AsFd::as_fd(&io::stdout()).try_clone_to_owned()?;
    #[cfg(windows)]
    let pipe = std::os::windows::io::AsHandle::as_handle(&io::stdout()).try_clone_to_owned()?;
    std::fs::File::from(pipe).write_all(&bytes)?;
    Ok(())
}

#[derive(Default)]
struct Pending {
    image: Option<Surface>,
    events: VecDeque<WebEvent>,
    forms: VecDeque<mellow_surface::forms::Event>,
    closed: bool,
}
impl Pending {
    fn empty(&self) -> bool {
        self.events.is_empty() && self.forms.is_empty() && self.image.is_none()
    }
}

enum Ready {
    Data(Arc<Output>),
    Prepared(ViewId),
    Closed(ViewId),
    Refused(ViewId, String),
    Heartbeat,
}

pub(super) struct Writer {
    send: mpsc::Sender<Ready>,
    #[cfg(target_os = "windows")]
    pub(super) frames: Arc<Mutex<mellow_surface::direct3d::Exports>>,
    #[cfg(target_os = "windows")]
    graphics: Arc<super::graphics::Graphics>,
}
impl Writer {
    pub fn start() -> Self {
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut writer = BufWriter::new(io::stdout().lock());
            for ready in receive {
                let reply = match ready {
                    Ready::Heartbeat => {
                        if ProfileReply::heartbeat(&mut writer).is_err() {
                            break;
                        }
                        continue;
                    }
                    Ready::Prepared(id) => ProfileReply {
                        id,
                        packet: Some(Packet::Prepared),
                    },
                    Ready::Refused(id, url) => ProfileReply {
                        id,
                        packet: Some(Packet::Event(WebEvent::Failure {
                            url,
                            code: mellow_surface::RULES_UNUSABLE,
                        })),
                    },
                    Ready::Closed(id) => ProfileReply { id, packet: None },
                    Ready::Data(output) => {
                        let packet = match output.next() {
                            Ok(Some(packet)) => packet,
                            Ok(None) => continue,
                            Err(_) => break,
                        };
                        let Some(id) = output.id else {
                            let sent = match private(&packet) {
                                true => around(&mut writer, |out| packet.write(out)),
                                false => packet.write(&mut writer),
                            };
                            if sent.is_err() {
                                break;
                            }
                            continue;
                        };
                        ProfileReply {
                            id,
                            packet: Some(packet),
                        }
                    }
                };
                let sent = match reply.packet.as_ref().is_some_and(private) {
                    true => around(&mut writer, |out| reply.write(out)),
                    false => reply.write(&mut writer),
                };
                if sent.is_err() {
                    break;
                }
            }
        });
        Self::new(send)
    }

    fn new(send: mpsc::Sender<Ready>) -> Self {
        Self {
            send,
            #[cfg(target_os = "windows")]
            frames: Arc::default(),
            #[cfg(target_os = "windows")]
            graphics: Arc::default(),
        }
    }

    pub fn open(&self, id: Option<ViewId>) -> Arc<Output> {
        Arc::new(Output {
            pending: Mutex::default(),
            id,
            ready: self.send.clone(),
            #[cfg(target_os = "windows")]
            frames: self.frames.clone(),
            #[cfg(target_os = "windows")]
            graphics: self.graphics.clone(),
        })
    }

    pub fn heartbeat(&self) {
        let _ = self.send.send(Ready::Heartbeat);
    }

    pub fn prepared(&self, id: ViewId) {
        let _ = self.send.send(Ready::Prepared(id));
    }

    // Closing a browser discards its pending paints and events. Queue
    // this terminal result independently so it survives until Closed.
    pub fn refused(&self, id: ViewId, url: String) {
        let _ = self.send.send(Ready::Refused(id, url));
    }

    pub fn closed(&self, id: ViewId) {
        let _ = self.send.send(Ready::Closed(id));
    }
}

pub(super) struct Output {
    pub(super) id: Option<ViewId>,
    pending: Mutex<Pending>,
    ready: mpsc::Sender<Ready>,
    #[cfg(target_os = "windows")]
    frames: Arc<Mutex<mellow_surface::direct3d::Exports>>,
    #[cfg(target_os = "windows")]
    pub(super) graphics: Arc<super::graphics::Graphics>,
}
impl Output {
    fn next(self: &Arc<Self>) -> anyhow::Result<Option<Packet>> {
        let mut pending = self.pending.lock().unwrap();
        let event = pending
            .events
            .pop_front()
            .map(Packet::Event)
            .or_else(|| pending.forms.pop_front().map(Packet::Forms));
        let image = if event.is_none() {
            pending.image.take()
        } else {
            None
        };
        if !pending.empty() {
            let _ = self.ready.send(Ready::Data(self.clone()));
        }
        // Never hold the callback lock during a potentially blocking send.
        drop(pending);
        if let Some(event) = event {
            return Ok(Some(event));
        }
        Ok(match image {
            None => None,
            Some(Surface::Pixels(frame)) => Some(Packet::Pixels(frame)),
            #[cfg(target_os = "windows")]
            Some(Surface::Texture(frame)) => {
                anyhow::ensure!(self.id.is_some(), "No graphics route.");
                let result = self.frames.lock().unwrap().offer(frame);
                match result {
                    Ok(offer) => Some(Packet::Direct3D(offer)),
                    Err(image) => Some(Packet::Pixels(image.readback()?)),
                }
            }
            #[cfg(target_os = "linux")]
            Some(Surface::Texture(frame)) => {
                let id = self
                    .id
                    .ok_or_else(|| anyhow::anyhow!("No graphics route."))?;
                frame.send(io::stdin(), id)?;
                Some(Packet::Texture)
            }
        })
    }

    pub fn close(&self) {
        *self.pending.lock().unwrap() = Pending {
            closed: true,
            ..Default::default()
        };
    }

    pub fn frame(self: &Arc<Self>, image: Frame) {
        self.present(Surface::Pixels(image));
    }
    pub fn present(self: &Arc<Self>, image: Surface) {
        let mut pending = self.pending.lock().unwrap();
        if pending.closed {
            return;
        }
        let idle = pending.empty();
        pending.image = Some(image);
        if idle {
            let _ = self.ready.send(Ready::Data(self.clone()));
        }
    }
    pub fn form(self: &Arc<Self>, event: mellow_surface::forms::Event) {
        let mut pending = self.pending.lock().unwrap();
        if pending.closed || !event.valid() {
            return;
        }
        let idle = pending.empty();
        // A moving field must not fill the queue. Only its last place counts,
        // and it stays behind the report that names the field.
        use mellow_surface::forms::Event::Field;
        if let (Some(last @ Field(_)), Field(_)) = (pending.forms.back_mut(), &event) {
            *last = event;
            return;
        }
        if pending.forms.len() >= 32 {
            return;
        }
        pending.forms.push_back(event);
        if idle {
            let _ = self.ready.send(Ready::Data(self.clone()));
        }
    }
    pub fn event(self: &Arc<Self>, event: WebEvent) -> bool {
        if !event.valid() {
            return true;
        }
        let mut pending = self.pending.lock().unwrap();
        if pending.closed {
            return false;
        }
        let idle = pending.empty();
        if let Some(last) = pending.events.back_mut()
            && matches!(
                (&*last, &event),
                (WebEvent::Hover(_), WebEvent::Hover(_))
                    | (WebEvent::Cursor(_), WebEvent::Cursor(_))
                    | (WebEvent::Selection(_), WebEvent::Selection(_))
                    | (WebEvent::Accessibility(_), WebEvent::Accessibility(_))
                    | (
                        WebEvent::CompositionBounds { .. },
                        WebEvent::CompositionBounds { .. }
                    )
                    | (WebEvent::Title { .. }, WebEvent::Title { .. })
            )
        {
            *last = event;
            return true;
        }
        if pending.events.len() >= 256 {
            return false;
        }
        pending.events.push_back(event);
        !idle || self.ready.send(Ready::Data(self.clone())).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::Size;

    #[test]
    fn only_a_login_goes_around_the_buffered_writer() -> anyhow::Result<()> {
        use mellow_surface::forms::{Event, MAX_VALUE, Reason, Role, Secret};
        let long = || Secret::new(vec![b'x'; MAX_VALUE]);
        let login = Packet::Forms(Event::Values {
            ticket: 1,
            values: vec![(Role::Username, long()?), (Role::CurrentPassword, long()?)],
        });
        assert!(private(&login));
        assert!(!private(&Packet::Forms(Event::Refused {
            ticket: 1,
            reason: Reason::Stale
        })));
        let mut bytes = Vec::with_capacity(PRIVATE);
        login.write(&mut bytes)?;
        assert_eq!(bytes.capacity(), PRIVATE);
        Ok(())
    }

    #[test]
    fn a_moving_field_waits_once_behind_its_report() -> anyhow::Result<()> {
        use mellow_surface::forms::{Capabilities, Document, Event, FieldBox};
        let origin = "https://login.example.test".to_owned();
        let document = Document {
            generation: 1,
            top: 1,
            frame: 1,
            frame_id: 0,
            top_origin: origin.clone(),
            origin,
        };
        let (send, _receive) = mpsc::channel();
        let output = Writer::new(send).open(Some(ViewId::MIN));
        output.form(Event::Forms {
            document: document.clone(),
            revision: 1,
            forms: vec![],
            overflow: false,
        });
        for y in 0..100 {
            output.form(Event::Field(FieldBox {
                document: document.clone(),
                revision: 1,
                field: 2,
                x: 0,
                y,
                width: 240,
                height: 32,
                view_width: 1280,
                view_height: 720,
            }));
        }
        output.form(Event::Capabilities(Capabilities::default()));
        let next = || output.next();
        assert!(matches!(next()?, Some(Packet::Forms(Event::Forms { .. }))));
        assert!(matches!(next()?, Some(Packet::Forms(Event::Field(f))) if f.y == 99));
        assert!(matches!(
            next()?,
            Some(Packet::Forms(Event::Capabilities(_)))
        ));
        assert!(next()?.is_none());
        Ok(())
    }

    #[test]
    fn one_turn_per_view_with_a_single_latest_frame() {
        let (send, receive) = mpsc::channel();
        let output = Writer::new(send);
        let a = output.open(Some(ViewId::MIN));
        let b = output.open(Some(ViewId::MAX));
        for n in 0..=50 {
            a.frame(Frame {
                size: Size::new(160, 120),
                pixels: vec![n; 160 * 120 * 4],
            });
        }
        assert!(a.event(WebEvent::Edited));
        assert!(b.event(WebEvent::Refused));
        let next = || {
            let Ready::Data(view) = receive.try_recv().unwrap() else {
                panic!()
            };
            (view.id.unwrap(), view.next().unwrap())
        };
        assert!(matches!(
            next(),
            (ViewId::MIN, Some(Packet::Event(WebEvent::Edited)))
        ));
        assert!(matches!(
            next(),
            (ViewId::MAX, Some(Packet::Event(WebEvent::Refused)))
        ));
        assert!(matches!(next(), (ViewId::MIN, Some(Packet::Pixels(f))) if f.pixels[0]==50));
        assert!(receive.try_recv().is_err());
        assert!(a.event(WebEvent::Edited));
        a.close();
        assert!(!a.event(WebEvent::Edited));
        assert!(matches!(next(), (ViewId::MIN, None)));
        assert!(receive.try_recv().is_err());
    }
}
