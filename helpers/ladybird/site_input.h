#pragma once

#include "composition.h"
#include "keyboard.h"

// Only the static-site launcher owns one of these. A shared comparison
// gesture carries no text. Local key events arrive after the user separates
// the panes, through the same independent input path as the other engines.
class SiteInput {
public:
    SiteInput(WebView::HeadlessWebView& page, FILE* stream)
        : m_page(page)
        , m_stream(stream)
        , m_composition(page)
    {
        m_composition.watch(stream, 0);
    }
    ~SiteInput() { m_page.on_input_method_state_change = nullptr; }

    Optional<bool> handle(JsonObject const& command)
    {
        if (auto action = command.get_string("Web"sv); action.has_value()) {
            if (*action == "CancelComposition"sv)
                m_composition.cancel();
            else if (*action == "FinishComposition"sv)
                m_composition.finish();
            else
                return {};
            return true;
        }
        auto event = command.get_object("Web"sv);
        if (!event.has_value())
            return {};
        auto click = event->get_object("Click"sv);
        if ((click.has_value() && click->get_bool("down"sv).value_or(false)) || !event->get_bool("Focus"sv).value_or(true))
            m_composition.cancel();

        // Leave navigation keys on the linked-input path. The helper
        // does not read any form values or expose a general paste command.
        auto const& state = m_page.input_method_state();
        bool editable = state.is_enabled && !state.is_sensitive;
        if (auto key = event->get_object("Key"sv); key.has_value()) {
            if (Comparison::navigate(m_page, *key))
                return true;
            if (!editable || (key->get_u32("modifiers"sv).value_or(0) & ~2u))
                return true;
            if (!FormInput::keyboard(m_page, *key))
                return refused();
            return !key->get_bool("down"sv).value_or(false) || edited();
        }
        if (auto compose = event->get_object("Compose"sv); compose.has_value())
            return m_composition.compose(*compose, m_stream, 0) || refused();
        if (auto text = event->get_string("CommitComposition"sv); text.has_value())
            return m_composition.commit(*text);
        if (auto text = event->get_string("Text"sv); text.has_value()) {
            if (!editable)
                return true;
            if (text->is_empty() || text->bytes().size() > 4096)
                return refused();
            m_page.commit_text_from_input_method(Utf16String::from_utf8(*text));
            return edited();
        }
        if (auto edit = event->get_string("Edit"sv); edit.has_value() && editable) {
            if (*edit == "SelectAll"sv) {
                m_page.select_all();
                return true;
            }
            if (*edit == "Undo"sv) {
                m_page.undo();
                return edited();
            }
        }
        return {};
    }

private:
    bool edited() const { return Comparison::emit(m_stream, "Edited"sv, JsonValue {}); }
    bool refused() const { return Comparison::emit(m_stream, "Refused"sv, JsonValue {}); }

    WebView::HeadlessWebView& m_page;
    FILE* m_stream;
    MarkedText m_composition;
};
