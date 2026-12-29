//! Keep WebKit's own frontend in the inspected tab. Even a narrow pane
//! cannot create a separate GTK window on the shared private display.
use crate::Output;
use mellow_surface::{InspectorCommand as Command, InspectorEvent as Event, WebEvent};
use std::{cell::Cell, rc::Rc, time::Duration};
use webkit6::{Settings, WebInspector, WebView, glib, gtk, prelude::*};

pub struct Inspector {
    out: Output,
    pane: gtk::Paned,
    tools: WebInspector,
    settings: Settings,
    request: Cell<Option<u32>>,
    focused: Cell<bool>,
    presenting: Cell<bool>,
}

impl Inspector {
    pub fn install(
        web: &WebView,
        settings: &Settings,
        page: &gtk::Overlay,
        window: &gtk::Window,
        out: Output,
    ) -> Option<Rc<Self>> {
        let tools = web.inspector()?;
        let pane = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .resize_start_child(true)
            .resize_end_child(false)
            .shrink_start_child(true)
            .shrink_end_child(true)
            .wide_handle(true)
            .start_child(page)
            .build();
        window.set_child(Some(&pane));
        let this = Rc::new(Self {
            out,
            pane,
            tools,
            settings: settings.clone(),
            request: Cell::new(None),
            focused: Cell::new(false),
            presenting: Cell::new(false),
        });
        // WebKit can request a new window instead of an attachment when
        // the pane is narrow. Handle both callbacks before enabling tools.
        let weak = Rc::downgrade(&this);
        let mount = move |_: &WebInspector| {
            if let Some(view) = weak.upgrade() {
                view.mount();
            }
            true
        };
        this.tools.connect_open_window(mount.clone());
        this.tools.connect_attach(mount);
        this.tools.connect_detach(|_| true);
        this.tools.connect_bring_to_front(|_| true);
        let weak = Rc::downgrade(&this);
        this.tools.connect_closed(move |_| {
            if let Some(view) = weak.upgrade() {
                view.retire(Event::Closed);
            }
        });
        let weak = Rc::downgrade(&this);
        web.connect_enter_fullscreen(move |_| {
            if let Some(view) = weak.upgrade() {
                view.present(true);
            }
            false
        });
        let weak = Rc::downgrade(&this);
        web.connect_leave_fullscreen(move |_| {
            if let Some(view) = weak.upgrade() {
                view.present(false);
            }
            false
        });
        Some(this)
    }

    fn emit(&self, id: u32, event: Event) {
        self.out.send(WebEvent::Inspector(id, event));
    }

    fn mount(self: &Rc<Self>) {
        let Some(id) = self.request.get() else { return };
        let Some(widget) = self.tools.web_view() else {
            return;
        };
        if widget.parent().is_some() {
            return;
        }
        let watch = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        watch.connect_contains_focus_notify(move |controller| {
            if let Some(owner) = weak.upgrade()
                && owner.request.get() == Some(id)
            {
                let focused = controller.contains_focus();
                if owner.focused.replace(focused) != focused {
                    owner.emit(id, Event::Focused(focused));
                }
            }
        });
        widget.add_controller(watch);
        let height = self.pane.height();
        self.pane.set_position(height - (height / 2).min(320));
        self.pane.set_end_child(Some(&widget));
        widget.set_visible(!self.presenting.get());
        self.emit(id, Event::Ready);
    }

    // Preserve the console and breakpoints across DOM fullscreen.
    // An invisible end child gives the entire paned widget to the page.
    fn present(&self, active: bool) {
        self.presenting.set(active);
        if let Some(widget) = self.pane.end_child() {
            widget.set_visible(!active);
        }
    }

    pub fn command(self: &Rc<Self>, id: u32, action: Command) {
        match action {
            Command::Open { .. } if self.request.get().is_none() => {
                self.request.set(Some(id));
                self.settings.set_enable_developer_extras(true);
                self.tools.show();
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(Duration::from_secs(8), move || {
                    if let Some(owner) = weak.upgrade()
                        && owner.request.get() == Some(id)
                        && owner.pane.end_child().is_none()
                    {
                        owner.retire(Event::Unavailable);
                        owner.tools.close();
                    }
                });
            }
            Command::Open { .. } if self.request.get() != Some(id) => {
                self.emit(id, Event::Unavailable);
            }
            Command::Close if self.request.get() == Some(id) => self.close(),
            _ => {}
        }
    }

    pub fn focused(&self) -> bool {
        self.focused.get()
    }

    fn retire(&self, event: Event) {
        let Some(id) = self.request.take() else {
            return;
        };
        self.focused.set(false);
        self.pane.set_end_child(gtk::Widget::NONE);
        self.settings.set_enable_developer_extras(false);
        self.emit(id, event);
    }

    pub fn close(&self) {
        if self.request.get().is_some() {
            self.tools.close();
            self.retire(Event::Closed);
        }
    }
}
