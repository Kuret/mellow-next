#pragma once

// Only the offline profile fixture uses this adapter. The comparison helper
// has no way to inject text into pages. Ladybird owns the marked range and
// chooses the underline and selection within it.
class MarkedText {
public:
    explicit MarkedText(WebView::HeadlessWebView& page)
        : m_page(page)
    {
    }

    void watch(FILE* output, u32 id)
    {
        m_page.on_accessibility_focus_changed = [this](i64 id) { focus(id); };
        m_page.on_accessibility_tree_received = [this](u64, auto const& tree) {
            auto nodes = tree.decode();
            Optional<i64> focused;
            if (!nodes.is_error()) {
                for (auto const& node : nodes.value()) {
                    if (node.is_focused) {
                        focused = node.id;
                        break;
                    }
                }
            }
            focus(focused);
            m_confirmed = true;
        };
        m_page.request_accessibility_tree();
        m_page.on_input_method_state_change = [this, output, id] {
            auto const& state = m_page.input_method_state();
            if (!state.is_enabled || state.is_sensitive) {
                m_active = false;
                return;
            }
            if (!m_active || !state.caret_rect.has_value())
                return;
            auto logical = [scale = m_page.device_pixel_ratio()](auto pixels) {
                return clamp(static_cast<int>(pixels.value() / scale + 0.5), 0, 16383);
            };
            auto const& rect = *state.caret_rect;
            JsonObject anchor;
            anchor.set("x"sv, logical(rect.x()));
            anchor.set("y"sv, logical(rect.y()));
            anchor.set("height"sv, max(1, logical(rect.height())));
            if (!Comparison::emit(output, "CompositionBounds"sv, move(anchor), id))
                Core::EventLoop::current().quit(4);
        };
    }

    void cancel()
    {
        if (m_active) {
            m_active = false;
            m_page.set_marked_text_from_input_method({});
        }
    }

    void finish()
    {
        if (m_active) {
            m_active = false;
            m_page.unmark_text_from_input_method();
        }
    }

    bool compose(JsonObject const& update, FILE* output, u32 id)
    {
        auto initial = update.get_bool("initial"sv);
        auto text = update.get_string("text"sv);
        if (!text.has_value() || !initial.has_value() || text->is_empty() || text->bytes().size() > 4096)
            return false;
        if (*initial) {
            cancel();
            auto const& state = m_page.input_method_state();
            m_active = m_focused.has_value() && state.is_enabled && !state.is_sensitive;
        }
        if (!m_active)
            return true;
        m_page.set_marked_text_from_input_method(Utf16String::from_utf8(*text));
        // Normal focus notifications are coalesced on a timer. The
        // synthetic top-level form is small enough to request the current
        // node ID after the DOM event, before releasing the commit.
        m_confirmed = false;
        m_page.request_accessibility_tree();
        return Comparison::emit(output, "Edited"sv, JsonValue {}, id);
    }

    void settled()
    {
        if (!m_confirmed)
            m_active = false;
    }

    bool commit(StringView text)
    {
        if (text.is_empty() || text.bytes().size() > 4096)
            return false;
        if (m_active) {
            m_active = false;
            m_page.commit_text_from_input_method(Utf16String::from_utf8(text));
        }
        return true;
    }

private:
    void focus(Optional<i64> id)
    {
        if (!id.has_value() || id != m_focused)
            m_active = false;
        m_focused = id;
    }

    WebView::HeadlessWebView& m_page;
    Optional<i64> m_focused;
    bool m_confirmed { false };
    bool m_active { false };
};
