//! Native engine semantics are local to the same visible pane as its image.
//! Empty elements let GPUI delegate keyboard focus to a descendant without
//! adding a second pointer or keyboard path into a web document.
use super::*;
use gpui::Toggled;
use mellow_host::{PageNode as N, PageRole as R};

fn role(value: R) -> Role {
    match value {
        R::Text => Role::Label,
        R::Heading => Role::Heading,
        R::Link => Role::Link,
        R::Button => Role::Button,
        R::CheckBox => Role::CheckBox,
        R::Radio => Role::RadioButton,
        R::Switch => Role::Switch,
        R::TextField => Role::TextInput,
        R::Password => Role::PasswordInput,
        R::Search => Role::SearchInput,
        R::Multiline => Role::MultilineTextInput,
        R::ComboBox => Role::ComboBox,
        R::Option => Role::ListBoxOption,
        R::List => Role::List,
        R::ListItem => Role::ListItem,
        R::Image => Role::Image,
        R::Navigation => Role::Navigation,
        R::Main => Role::Main,
        R::Region => Role::Region,
        R::Dialog => Role::Dialog,
        R::Alert => Role::Alert,
        R::Status => Role::Status,
        R::Progress => Role::ProgressIndicator,
        R::Slider => Role::Slider,
        R::Tab => Role::Tab,
        R::MenuItem => Role::MenuItem,
        R::Table => Role::Table,
        R::Row => Role::Row,
        R::Cell => Role::Cell,
        R::ColumnHeader => Role::ColumnHeader,
        R::RowHeader => Role::RowHeader,
        R::Article => Role::Article,
        R::Banner => Role::Banner,
        R::Form => Role::Form,
        R::Footer => Role::ContentInfo,
        R::Complementary => Role::Complementary,
        R::Separator => Role::Splitter,
    }
}

impl Browser {
    fn assist(&mut self, generation: u32, id: u32, activate: bool, w: &mut Window, cx: &mut Cx) {
        if !self.can_read(w) || (self.core.is_protected() && !self.core.protected_input()) {
            return;
        }
        let Some(tab) = self
            .rectangles()
            .into_iter()
            .map(|(tab, _)| tab)
            .find(|tab| {
                let Some(page) = self.pages.get(tab) else {
                    return false;
                };
                page.visible
                    && page.semantics().is_some_and(|doc| {
                        doc.generation == generation
                            && doc.nodes.iter().any(|node| {
                                node.id == id
                                    && if activate {
                                        self.active == *tab && node.can_activate()
                                    } else {
                                        node.can_focus()
                                    }
                            })
                    })
            })
        else {
            return;
        };
        self.focus.focus(w, cx);
        self.selection.clear();
        if self.active != tab {
            self.active = tab.clone();
            self.saved();
        }
        if let Some(page) = self.pages.get_mut(&tab) {
            page.display(
                true,
                true,
                page.bounds,
                self.presentation.resize_scale(self.scale),
            );
            page.action(Web::Assist {
                generation,
                id,
                activate,
            });
        }
        cx.notify();
    }

    pub(super) fn can_read(&self, w: &Window) -> bool {
        w.is_a11y_active()
            && w.is_window_active()
            && self.page_input_allowed()
            && self.typing.is_none()
            && self.linked.is_none()
    }

    /// Menus, Finder and the tab switcher can stay drawn below a layer that
    /// takes their keys. Only a list that still gets them may claim focus.
    pub(super) fn announces_choice(&self) -> bool {
        self.closing.is_none()
            && self.blocker.migration.is_none()
            && self.gate.is_none()
            && self.transfer.is_none()
            && !self.importing
            && !self.sidebar.locked
    }
}

fn semantic(node: &N, focused: bool, generation: u32, cx: &Cx) -> Stateful<Div> {
    let flag = |mask| node.flags & mask != 0;
    let mut child = div()
        .id(("web", node.id as usize))
        .absolute()
        .top_0()
        .left_0()
        .role(role(node.role))
        .when(focused && flag(N::FOCUSED), |el| {
            el.aria_active_descendant()
        })
        .when(!node.label.is_empty(), |el| {
            if node.role == R::Text {
                // AccessKit exposes static label text via its value.
                el.aria_value(node.label.clone())
            } else {
                el.aria_label(node.label.clone())
            }
        })
        .when(node.level != 0, |el| el.aria_level(node.level.into()))
        .when(flag(N::DISABLED), |el| {
            el.a11y_synthetic_children(|tree| tree.parent_node().set_disabled())
        })
        .when(flag(N::EXPANDED | N::COLLAPSED), |el| {
            el.aria_expanded(flag(N::EXPANDED))
        });
    let id = node.id;
    if node.can_focus() {
        let focus = cx.listener(move |this, _: &(), w, cx| {
            this.assist(generation, id, false, w, cx);
        });
        child = child.on_a11y_action(AccessibleAction::Focus, move |_, w, cx| focus(&(), w, cx));
    }
    if focused && node.can_activate() {
        let activate = cx.listener(move |this, _: &(), w, cx| {
            this.assist(generation, id, true, w, cx);
        });
        child = child.on_a11y_action(AccessibleAction::Click, move |_, w, cx| {
            activate(&(), w, cx)
        });
    }
    if matches!(node.role, R::Switch | R::Radio | R::CheckBox) {
        child = child.aria_toggled(if flag(N::MIXED) {
            Toggled::Mixed
        } else {
            flag(N::CHECKED).into()
        });
    }
    if matches!(node.role, R::Tab | R::Option) {
        child = child.aria_selected(flag(N::SELECTED));
    }
    child
}

pub(super) fn document(page: &Page, focused: bool, cx: &Cx) -> Option<Stateful<Div>> {
    let doc = page.semantics()?;
    Some(
        div()
            .id(("reader", doc.generation as usize))
            .absolute()
            .inset_0()
            .role(Role::RootWebArea)
            .aria_label(page.document.title.clone())
            .children(
                doc.nodes
                    .iter()
                    .map(|node| semantic(node, focused, doc.generation, cx)),
            ),
    )
}
