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

fn semantic(node: &N, focused: bool) -> Stateful<Div> {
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

pub(super) fn document(page: &Page, focused: bool) -> Option<Stateful<Div>> {
    let doc = page.semantics()?;
    Some(
        div()
            .id(("reader", doc.generation as usize))
            .absolute()
            .inset_0()
            .role(Role::RootWebArea)
            .aria_label(page.document.title.clone())
            .children(doc.nodes.iter().map(|node| semantic(node, focused))),
    )
}
