#pragma once

#include <AK/StringBuilder.h>
#include <AK/Utf8View.h>
#include <LibWebView/AccessibilityTreeManager.h>
#include <LibWebView/CanonicalTraversable.h>

namespace {

// Subscribe only for the lifetime of a visible, uncovered document. Use
// Ladybird's own tree repair, focus handling and numbered delta validation.
// The Rust host receives the same bounded PageSemantics as in Gecko and CEF.
class AccessiblePage {
    using Node = WebView::AccessibilityNodeData;
    using Tree = WebView::AccessibilityTreeManager;

public:
    AccessiblePage(WebView::HeadlessWebView& page, FILE* stream, u32 view)
        : m_page(page)
        , m_stream(stream)
        , m_view(view)
    {
        m_page.on_accessibility_tree_received = [this](u64 sequence, auto const& encoded) {
            if (!m_generation || !m_page.has_traversable())
                return;
            auto tree = encoded.decode();
            if (tree.is_error())
                return unavailable();
            auto document = m_page.traversable().active_document().id();
            if (document != m_document)
                m_rows.clear();
            m_document = document;
            m_tree = make<Tree>();
            strip_values(tree.value());
            m_tree->update_tree(tree.release_value(), sequence);
            publish();
        };
        m_page.on_accessibility_tree_changed = [this](u64 base, u64 sequence, auto const& encoded) {
            if (!m_tree)
                return;
            if (!current())
                return refresh();
            auto delta = encoded.decode();
            if (delta.is_error())
                return refresh();
            strip_values(delta.value().changed_nodes);
            if (!m_tree->apply_delta(delta.value(), base, sequence).has_value())
                return refresh();
            publish();
        };
        m_page.on_accessibility_focus_changed = [this](i64 node) {
            if (current()) {
                m_tree->set_focused_node(node);
                publish();
            }
        };
    }

    ~AccessiblePage()
    {
        m_page.on_accessibility_tree_received = nullptr;
        m_page.on_accessibility_tree_changed = nullptr;
        m_page.on_accessibility_focus_changed = nullptr;
    }

    void hide(bool hidden)
    {
        m_hidden = hidden;
        if (hidden)
            subscribe(0);
    }

    void subscribe(u32 generation)
    {
        clear();
        m_generation = m_hidden ? 0 : generation;
        if (m_generation)
            m_page.request_accessibility_tree();
    }

    void assist(JsonObject const& request)
    {
        if (!current() || request.get_u32("generation"sv) != m_generation)
            return;
        auto id = request.get_u32("id"sv);
        auto activate = request.get_bool("activate"sv);
        if (!id.has_value() || !activate.has_value())
            return;
        for (auto const& entry : m_rows) {
            if (entry.value.id != *id || !entry.value.actionable)
                continue;
            auto* node = m_tree->node(entry.key);
            if (!node || node->is_disabled)
                return;
            if (*activate) {
                if (m_tree->focused_node_id() != entry.key || !can_press(entry.value.role))
                    return;
                m_page.perform_accessibility_action(entry.key, "press"_string);
            } else {
                m_page.perform_accessibility_action(entry.key, "focus"_string);
            }
            return;
        }
    }

private:
    struct Row {
        u32 id;
        StringView role;
        String name;
        bool actionable;
    };

    static void strip_values(Vector<Node>& nodes)
    {
        // Do not retain the text of form controls, selection ranges, link
        // destinations, character offsets or computed styles in our cache.
        for (auto& node : nodes) {
            node.details.clear();
            node.text_style.clear();
            node.text_geometry.clear();
        }
    }

    void clear()
    {
        m_tree = nullptr;
        m_document.clear();
        m_rows.clear();
    }

    bool current() const
    {
        return m_generation && m_tree && m_page.has_traversable() && m_page.traversable().active_document().id() == m_document;
    }

    void unavailable()
    {
        clear();
        send({}, true);
    }

    void refresh()
    {
        unavailable();
        m_page.request_accessibility_tree();
    }

    static StringView role(Node const& node)
    {
        if (node.is_password)
            return "Password"sv;
        if (node.is_multi_line && node.is_editable)
            return "Multiline"sv;
        if (node.role == "searchbox"sv)
            return "Search"sv;
        if (node.role == "combobox"sv)
            return "ComboBox"sv;
        if (node.is_editable || node.role == "textbox"sv)
            return "TextField"sv;
        static constexpr struct {
            StringView source;
            StringView value;
        } roles[] {
            { "text leaf"sv, "Text"sv }, { "heading"sv, "Heading"sv }, { "link"sv, "Link"sv },
            { "button"sv, "Button"sv }, { "checkbox"sv, "CheckBox"sv }, { "radio"sv, "Radio"sv },
            { "switch"sv, "Switch"sv }, { "option"sv, "Option"sv }, { "list"sv, "List"sv },
            { "listitem"sv, "ListItem"sv }, { "img"sv, "Image"sv }, { "image"sv, "Image"sv },
            { "navigation"sv, "Navigation"sv }, { "main"sv, "Main"sv }, { "region"sv, "Region"sv },
            { "dialog"sv, "Dialog"sv }, { "alert"sv, "Alert"sv }, { "status"sv, "Status"sv },
            { "progressbar"sv, "Progress"sv }, { "slider"sv, "Slider"sv }, { "tab"sv, "Tab"sv },
            { "menuitem"sv, "MenuItem"sv }, { "table"sv, "Table"sv }, { "row"sv, "Row"sv },
            { "cell"sv, "Cell"sv }, { "columnheader"sv, "ColumnHeader"sv }, { "rowheader"sv, "RowHeader"sv },
            { "article"sv, "Article"sv }, { "banner"sv, "Banner"sv }, { "form"sv, "Form"sv },
            { "contentinfo"sv, "Footer"sv }, { "complementary"sv, "Complementary"sv }, { "separator"sv, "Separator"sv },
        };
        for (auto const& mapping : roles) {
            if (node.role == mapping.source)
                return mapping.value;
        }
        return {};
    }

    static bool can_press(StringView role)
    {
        return role.is_one_of("Button"sv, "Link"sv, "Radio"sv, "CheckBox"sv, "Switch"sv);
    }

    static bool is_field(StringView role)
    {
        return role.is_one_of("TextField"sv, "Password"sv, "Search"sv, "ComboBox"sv, "Multiline"sv);
    }

    static String label(String const& raw, bool& truncated)
    {
        StringBuilder text;
        for (auto c : Utf8View(raw)) {
            if (text.length() > 1020) {
                truncated = true;
                break;
            }
            if (c < 32 || (c >= 0x7f && c <= 0x9f) || c == 0x61c || c == 0x200e || c == 0x200f
                || (c >= 0x202a && c <= 0x202e) || (c >= 0x2066 && c <= 0x2069))
                c = ' ';
            text.append_code_point(c);
        }
        return text.to_string_without_validation();
    }

    void publish()
    {
        JsonArray nodes;
        bool truncated = false;
        size_t bytes = 0;
        HashMap<i64, Row> rows;
        struct Step {
            i64 id;
            bool named;
        };
        Vector<Step> stack;
        stack.append({ m_tree->root_id(), false });
        while (!stack.is_empty()) {
            auto [key, named] = stack.take_last();
            auto* node = m_tree->node(key);
            if (!node)
                continue;
            auto kind = role(*node);
            // The accessibility name of a field is useful. Its value or
            // the contenteditable text below it must not cross the pipe.
            if (!is_field(kind)) {
                bool labelled = named || (!node->name.is_empty() && (can_press(kind) || kind == "Heading"sv));
                for (auto id : node->child_ids.in_reverse())
                    stack.append({ id, labelled });
            }
            if (kind.is_empty() || (kind == "Text"sv && (named || node->name.is_empty())))
                continue;
            auto focused = m_tree->focused_node_id() == key;
            // Reserve room for a focused control near the end of a long page.
            if (!focused && (nodes.size() >= 383 || bytes + 2048 > 28 * 1024)) {
                truncated = true;
                continue;
            }
            auto name = label(node->name, truncated);
            bytes += name.bytes().size();
            bool focusable = can_press(kind) || is_field(kind) || kind.is_one_of("Slider"sv, "Tab"sv, "MenuItem"sv);
            u32 flags = (focused ? 1 : 0) | (node->is_disabled ? 2 : 0)
                | (node->checked_state == Node::CheckedState::Checked ? 4 : 0)
                | (node->checked_state == Node::CheckedState::Mixed ? 8 : 0)
                | (node->is_selected ? 16 : 0)
                | (node->expanded_state == Node::ExpandedState::Expanded ? 32 : 0)
                | (node->expanded_state == Node::ExpandedState::Collapsed ? 64 : 0)
                | (focusable ? 128 : 0);
            auto it = m_rows.find(key);
            u32 id = 0;
            if (it != m_rows.end() && it->value.role == kind && it->value.name == name) {
                id = it->value.id;
            } else {
                if (m_last_id == NumericLimits<u32>::max())
                    return unavailable();
                id = ++m_last_id;
            }
            rows.set(key, Row { id, kind, name, focusable && !node->is_disabled });
            JsonObject row;
            row.set("id"sv, id);
            row.set("role"sv, kind);
            row.set("label"sv, move(name));
            row.set("flags"sv, flags);
            row.set("level"sv, clamp(node->heading_level, 0, 9));
            if (nodes.append(move(row)).is_error())
                return unavailable();
        }
        m_rows = move(rows);
        send(move(nodes), truncated);
    }

    void send(JsonArray nodes, bool truncated)
    {
        JsonObject doc;
        doc.set("generation"sv, m_generation);
        doc.set("nodes"sv, move(nodes));
        doc.set("truncated"sv, truncated);
        if (!Comparison::emit(m_stream, "Accessibility"sv, move(doc), m_view))
            Core::EventLoop::current().quit(4);
    }

    WebView::HeadlessWebView& m_page;
    FILE* m_stream;
    u32 m_view;
    bool m_hidden { false };
    u32 m_generation { 0 };
    u32 m_last_id { 0 };
    Optional<Web::HTML::CrossProcessId> m_document;
    OwnPtr<Tree> m_tree;
    HashMap<i64, Row> m_rows;
};

}
