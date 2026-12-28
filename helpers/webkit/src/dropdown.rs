//! Keep a page's option menu inside that page. A separate xdg_popup
//! would escape the bounds of the surface passed to the desktop.
use std::{cell::RefCell, rc::Rc};
use webkit6::{LoadEvent, OptionMenu, WebView, gdk, glib, gtk, prelude::*};

#[derive(Default, Clone)]
pub struct Dropdown(Rc<RefCell<Option<OptionMenu>>>);

impl Dropdown {
    pub fn install(web: &WebView, layer: &gtk::Overlay) -> Self {
        let state = Self::default();
        let pending = state.clone();
        web.connect_load_changed(move |_, stage| {
            if stage == LoadEvent::Started {
                pending.dismiss();
            }
        });
        let active = state.clone();
        let overlay = layer.downgrade();
        web.connect_show_option_menu(move |web, menu, rect| {
            active.dismiss();
            if let Some(layer) = overlay.upgrade()
                && (1..=65_536).contains(&menu.n_items())
                && web.is_mapped()
            {
                active.open(&layer, web, menu, rect);
            } else {
                menu.close();
            }
            true
        });
        state
    }

    pub fn visible(&self) -> bool {
        self.0.borrow().is_some()
    }

    pub fn dismiss(&self) {
        let current = self.0.borrow().clone();
        if let Some(menu) = current {
            menu.close();
        }
    }

    fn open(
        &self,
        layer: &gtk::Overlay,
        web: &WebView,
        menu: &OptionMenu,
        anchor: &gdk::Rectangle,
    ) {
        let count = menu.n_items();
        let scale = web.zoom_level().clamp(1., 3.);
        let row = (32. * scale).round() as i32;
        let width = anchor.width().max(5 * row).min(layer.width().max(1));
        let height = layer.height().max(1);
        let x = anchor.x().clamp(0, (layer.width() - width).max(0));
        let top = anchor.y().clamp(0, height);
        let bottom = top.saturating_add(anchor.height()).clamp(top, height);
        let desired = row * (count as i32).min(9) + 2;
        let below = height - bottom;
        let h = desired.min(top.max(below)).max(row).min(height);
        let y = if below >= h { bottom } else { (top - h).max(0) };

        let (list, selected) = options(menu, row);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .has_frame(true)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_start(x)
            .margin_top(y)
            .width_request(width)
            .height_request(h)
            .build();
        let block = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let outside = gtk::GestureClick::new();
        outside.set_button(0);
        let active = menu.clone();
        outside.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            active.close();
        });
        block.add_controller(outside);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let active = menu.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(
                key,
                gdk::Key::Escape | gdk::Key::Tab | gdk::Key::ISO_Left_Tab
            ) {
                active.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        scroll.add_controller(keys);

        *self.0.borrow_mut() = Some(menu.clone());
        layer.add_overlay(&block);
        layer.add_overlay(&scroll);
        layer.set_clip_overlay(&scroll, true);
        let current = Rc::downgrade(&self.0);
        let surface = layer.downgrade();
        let focus = web.downgrade();
        let controls = (scroll.downgrade(), block.downgrade());
        menu.connect_close(move |closed| {
            let Some(state) = current.upgrade() else {
                return;
            };
            if state.borrow().as_ref() != Some(closed) {
                return;
            }
            state.borrow_mut().take();
            if let Some(layer) = surface.upgrade() {
                if let Some(scroll) = controls.0.upgrade() {
                    layer.remove_overlay(&scroll);
                }
                if let Some(block) = controls.1.upgrade() {
                    layer.remove_overlay(&block);
                }
                if let Some(web) = focus.upgrade().filter(|w| w.is_mapped()) {
                    web.grab_focus();
                }
            }
        });
        list.grab_focus();
        list.scroll_to(selected, gtk::ListScrollFlags::FOCUS, None);
    }
}

fn enabled(menu: &OptionMenu, index: u32) -> bool {
    menu.item(index)
        .is_some_and(|mut item| !item.is_group_label() && item.is_enabled())
}

// A list view recycles only the visible rows, even for long lists.
// Keep the original menu indices, including group headings.
fn options(menu: &OptionMenu, height: i32) -> (gtk::ListView, u32) {
    let count = menu.n_items();
    let model = gtk::StringList::new(&vec![""; count as usize]);
    let selection = gtk::SingleSelection::new(Some(model));
    let selected = (0..count)
        .find(|&n| menu.item(n).is_some_and(|mut item| item.is_selected()))
        .or_else(|| (0..count).find(|&n| enabled(menu, n)))
        .unwrap_or_default();
    selection.set_selected(selected);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, obj| {
        let row = obj.downcast_ref::<gtk::ListItem>().unwrap();
        let label = gtk::Label::builder()
            .xalign(0.)
            .single_line_mode(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_end(8)
            .height_request(height - 4)
            .build();
        row.set_child(Some(&label));
    });
    let entries = menu.clone();
    factory.connect_bind(move |_, obj| {
        let row = obj.downcast_ref::<gtk::ListItem>().unwrap();
        let label = row.child().unwrap().downcast::<gtk::Label>().unwrap();
        if let Some(mut item) = entries.item(row.position()) {
            let yes = item.is_enabled() && !item.is_group_label();
            label.set_label(item.label().as_deref().unwrap_or_default());
            label.set_margin_start(if item.is_group_child() { 22 } else { 8 });
            label.set_sensitive(yes);
            row.set_focusable(yes);
            row.set_activatable(yes);
            row.set_selectable(yes);
        }
    });
    let list = gtk::ListView::new(Some(selection), Some(factory));
    list.set_single_click_activate(true);
    let active = menu.clone();
    list.connect_activate(move |_, index| {
        if enabled(&active, index) {
            active.activate_item(index);
            active.close();
        }
    });
    (list, selected)
}
