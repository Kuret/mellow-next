//! One WebKit find request at a time. Return can race the first result.
use crate::Output;
use mellow_surface::WebEvent;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use webkit6::{FindController, FindOptions, LoadEvent, WebView, prelude::*};

struct Request {
    text: String,
    forward: bool,
    next: bool,
}
#[derive(Default)]
struct State {
    query: String,
    current: Option<Request>,
    queue: VecDeque<Request>,
    index: u32,
    total: u32,
}

impl State {
    fn pump(&mut self, controller: &FindController) {
        if self.current.is_some() {
            return;
        }
        let Some(mut req) = self.queue.pop_front() else {
            return;
        };
        req.next &= req.text == self.query && self.total > 0;
        if !req.next {
            let mut options = FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND;
            if !req.forward {
                options |= FindOptions::BACKWARDS;
            }
            self.query.clone_from(&req.text);
            self.total = 0;
            self.index = 0;
            controller.search(&req.text, options.bits(), 10000);
        } else if req.forward {
            controller.search_next();
        } else {
            controller.search_previous();
        }
        self.current = Some(req);
    }

    fn result(&mut self, controller: &FindController, out: Output, count: u32) {
        let Some(req) = self.current.take() else {
            return;
        };
        if count == 0 || !req.next {
            self.total = count.min(10000);
            self.index = if self.total == 0 {
                0
            } else if req.forward {
                1
            } else {
                self.total
            };
        } else if req.forward {
            self.index = self.index % self.total + 1;
        } else {
            self.index = if self.index <= 1 {
                self.total
            } else {
                self.index - 1
            };
        }
        out.send(WebEvent::Matches {
            index: self.index,
            total: self.total,
        });
        self.pump(controller);
    }

    fn stop(&mut self, controller: &FindController) {
        if self.current.is_some() || !self.query.is_empty() {
            *self = Self::default();
            controller.search_finish();
        }
    }
}

pub struct Find {
    controller: FindController,
    state: Rc<RefCell<State>>,
}

impl Find {
    pub fn install(web: &WebView, out: Output) -> Option<Self> {
        let controller = web.find_controller()?;
        let state = Rc::new(RefCell::new(State::default()));
        let done = state.clone();
        controller.connect_found_text(move |ctrl, n| done.borrow_mut().result(ctrl, out, n));
        let done = state.clone();
        controller.connect_failed_to_find_text(move |ctrl| done.borrow_mut().result(ctrl, out, 0));
        let pending = state.clone();
        web.connect_load_changed(move |web, stage| {
            if stage == LoadEvent::Started
                && let Some(ctrl) = web.find_controller()
            {
                pending.borrow_mut().stop(&ctrl);
            }
        });
        Some(Self { controller, state })
    }
    pub fn search(&self, text: String, forward: bool, next: bool) {
        let mut state = self.state.borrow_mut();
        if text.is_empty() || text.contains('\0') {
            state.stop(&self.controller);
            return;
        }
        if !next {
            state.queue.clear();
        }
        if state.queue.len() < 128 {
            state.queue.push_back(Request {
                text,
                forward,
                next,
            });
            state.pump(&self.controller);
        }
    }
}
