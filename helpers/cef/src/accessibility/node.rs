use super::*;
use mellow_surface::PageRole;

#[derive(Default)]
pub(super) struct Record {
    pub label: String,
    pub role: Option<PageRole>,
    pub flags: u16,
    pub level: u8,
    pub children: Vec<i32>,
    // Name already includes its descendants. Preserve nested links and
    // controls but don't read the same text a second time.
    pub named: bool,
    pub hidden: bool,
}

impl Record {
    pub fn from_cef(node: DictionaryValue) -> Self {
        let mut row = Self::default();
        let kind = string(&node, "role");
        let mut ignored = false;
        let mut editable = false;
        let mut secret = false;
        let mut multiline = false;
        if let Some(states) = list(&node, "state") {
            for i in 0..states.size().min(64) {
                match CefString::from(&states.string(i)).to_string().as_str() {
                    "invisible" => row.hidden = true,
                    "ignored" => ignored = true,
                    "focusable" if int(&node, "id") > 0 => row.flags |= N::FOCUSABLE,
                    "protected" => secret = true,
                    "editable" | "richlyEditable" => editable = true,
                    "multiline" => multiline = true,
                    "collapsed" => row.flags |= N::COLLAPSED,
                    "expanded" => row.flags |= N::EXPANDED,
                    _ => {}
                }
            }
        }
        let attrs = dictionary(&node, "attributes");
        use PageRole::*;
        row.role = match kind.as_str() {
            "textField" | "textFieldWithComboBox" if secret => Some(Password),
            "textField" if multiline => Some(Multiline),
            "textField" | "textFieldWithComboBox" => Some(TextField),
            "searchBox" => Some(Search),
            _ if secret => Some(Password),
            _ if editable => Some(Multiline),
            "staticText" => Some(Text),
            "heading" => Some(Heading),
            "link" | "docBackLink" | "docNoteref" => Some(Link),
            "button" | "toggleButton" | "disclosureTriangle" => Some(Button),
            "checkBox" | "menuItemCheckBox" => Some(CheckBox),
            "switch" => Some(Switch),
            "radioButton" | "menuItemRadio" => Some(Radio),
            "comboBoxSelect" | "comboBoxMenuButton" | "comboBoxGrouping" | "popUpButton" => {
                Some(ComboBox)
            }
            "listBoxOption" | "menuListOption" => Some(Option),
            "list" | "listBox" => Some(List),
            "listItem" => Some(ListItem),
            "image" => Some(Image),
            "navigation" => Some(Navigation),
            "main" => Some(Main),
            "region" | "search" => Some(Region),
            "dialog" | "alertDialog" => Some(Dialog),
            "alert" => Some(Alert),
            "status" => Some(Status),
            "progressIndicator" => Some(Progress),
            "slider" => Some(Slider),
            "tab" => Some(Tab),
            "menuItem" => Some(MenuItem),
            "table" | "grid" => Some(Table),
            "row" => Some(Row),
            "cell" | "gridCell" => Some(Cell),
            "columnHeader" => Some(ColumnHeader),
            "rowHeader" => Some(RowHeader),
            "article" => Some(Article),
            "banner" => Some(Banner),
            "form" => Some(Form),
            "contentInfo" | "footer" => Some(Footer),
            "complementary" => Some(Complementary),
            "splitter" => Some(Separator),
            _ => None,
        };
        if ignored {
            row.role = None;
        }
        if let Some(attrs) = attrs {
            if string(&attrs, "restriction") == "disabled" {
                row.flags |= N::DISABLED;
            }
            if attrs.bool(Some(&CefString::from("selected"))) != 0 {
                row.flags |= N::SELECTED;
            }
            row.flags |= match string(&attrs, "checkedState").as_str() {
                "true" => N::CHECKED,
                "mixed" => N::MIXED,
                _ => 0,
            };
            row.level = int(&attrs, "hierarchicalLevel").clamp(0, 9) as u8;
            if row.role.is_some() && !row.hidden {
                let name = string(&attrs, "name");
                let normalized: String = name
                    .chars()
                    .take(N::MAX_LABEL)
                    .map(|c| {
                        if mellow_surface::unsafe_text(c) {
                            ' '
                        } else {
                            c
                        }
                    })
                    .collect();
                row.label = normalized.trim().to_owned();
                row.label
                    .truncate(row.label.floor_char_boundary(N::MAX_LABEL));
            }
        }
        if row.label.is_empty() && matches!(row.role, Some(Text | Image)) {
            row.role = None;
        }
        row.named = !row.label.is_empty()
            && matches!(
                row.role,
                Some(
                    Link | Button
                        | Heading
                        | Tab
                        | CheckBox
                        | Radio
                        | Switch
                        | MenuItem
                        | Option
                        | RowHeader
                        | ColumnHeader
                        | Cell
                )
            );
        // Never walk a text control's internal subtree. Even an empty
        // accessibility name must not fall back to the control value.
        if !row.hidden
            && !editable
            && !secret
            && !matches!(
                row.role,
                Some(Text | TextField | Password | Search | Multiline)
            )
            && let Some(ids) = list(&node, "child_ids")
        {
            row.children = (0..ids.size().min(CAPACITY)).map(|i| ids.int(i)).collect();
        }
        row
    }
}
