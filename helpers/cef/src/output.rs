//! CEF callbacks must never wait for the UI to read a frame. Keep the latest
//! complete image, give navigation events priority and bound the queue.
use mellow_surface::{Frame, Packet, WebEvent};
use std::{
    collections::VecDeque,
    io::{self, BufWriter},
    sync::{Arc, Condvar, Mutex},
    thread,
};

#[derive(Default)]
struct Pending {
    image: Option<Frame>,
    events: VecDeque<WebEvent>,
}

#[derive(Default)]
pub(super) struct Output {
    pending: Mutex<Pending>,
    ready: Condvar,
}
impl Output {
    pub fn writer() -> Arc<Self> {
        let output = Arc::new(Self::default());
        let sender = output.clone();
        thread::spawn(move || {
            let mut writer = BufWriter::new(io::stdout().lock());
            loop {
                let packet = sender.next();
                if packet.write(&mut writer).is_err() {
                    break;
                }
            }
        });
        output
    }
    fn next(&self) -> Packet {
        let mut pending = self.pending.lock().unwrap();
        loop {
            if let Some(event) = pending.events.pop_front() {
                return Packet::Event(event);
            }
            if let Some(frame) = pending.image.take() {
                return Packet::Pixels(frame);
            }
            pending = self.ready.wait(pending).unwrap();
        }
    }
    pub fn frame(&self, image: Frame) {
        self.pending.lock().unwrap().image = Some(image);
        self.ready.notify_one();
    }
    pub fn event(&self, event: WebEvent) -> bool {
        if !event.valid() {
            return true;
        }
        let mut pending = self.pending.lock().unwrap();
        if let Some(last) = pending.events.back_mut()
            && matches!(
                (&*last, &event),
                (WebEvent::Hover(_), WebEvent::Hover(_))
                    | (WebEvent::Cursor(_), WebEvent::Cursor(_))
                    | (WebEvent::Selection(_), WebEvent::Selection(_))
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
        self.ready.notify_one();
        true
    }
}
