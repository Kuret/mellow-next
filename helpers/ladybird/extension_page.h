#pragma once

#include <LibWebView/Extension.h>
#include <LibWebView/ExtensionTabs.h>
#include "keyboard.h"

namespace {

// A privileged page is a separate view in the disposable profile. Its
// address, title, edits and input must never be reported on the web tab.
// The fixture accepts only two pages from the preverified local XPI.
class ExtensionPage {
public:
    using View = WebView::HeadlessWebView;
    ExtensionPage(View& owner, u32 id, FILE* stream)
        : m_owner(owner)
        , m_id(id)
        , m_stream(stream)
    {
    }

    bool create(WebView::Extension const& addon, Gfx::IntSize bounds, Core::EventLoop& loop, Function<bool(StringView)> show)
    {
        auto theme_path = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
        auto theme = Gfx::load_system_theme(theme_path.string());
        auto dashboard = addon.options_url();
        auto logger = URL::Parser::basic_parse("logger-ui.html"sv, addon.base_url());
        if (theme.is_error() || !dashboard.has_value() || !logger.has_value())
            return false;
        m_dashboard = dashboard.release_value();
        m_logger = logger.release_value();
        auto scale = m_owner.device_pixel_ratio();
        auto dimension = [scale](int length) { return static_cast<int>(ceil(length * scale)); };
        Viewport size { { dimension(bounds.width()), dimension(bounds.height()) }, scale };
        auto made = View::try_create(theme.release_value(), size.pixels);
        if (made.is_error())
            return false;
        m_view = made.release_value();
        auto& view = *m_view;
        size.apply(view);
        view.set_presents_from_cpu_memory(true);
        view.set_page_mute_state(Web::HTML::MuteState::Muted);
        view.on_request_permission = [](auto const&, auto respond) {
            respond(Web::Permissions::PromptOutcome::Block);
        };
        view.on_new_web_view = nullptr;
        view.on_web_content_crashed = [&loop](auto) { loop.quit(9); };
        view.on_input_method_state_change = [this] { flush_text(); };
        view.on_url_change = [this, &loop](auto const& url) {
            cancel_text();
            if (url != URL::about_blank() && kind(url).is_empty())
                loop.quit(8);
        };
        view.on_ready_to_paint = [this, &loop] {
            if (!present())
                loop.quit(4);
        };
        view.on_load_finish = [this, &loop, show = move(show)](auto const& url) {
            if (url == URL::about_blank() || url != m_view->url())
                return;
            auto panel = kind(url);
            if (panel.is_empty()) {
                loop.quit(8);
                return;
            }
            m_visible = panel;
            if (!show(panel) || !present())
                loop.quit(4);
        };
        m_owner.set_has_system_focus(false);
        view.set_has_system_focus(true);
        return true;
    }

    View& view() { return *m_view; }

    bool popup() const { return m_popup.has_value(); }

    // The pinned extension's default is a detached request logger. Give
    // it a popup window of its own in the extension's window model. The
    // host presents it in the same local overlay as an ordinary tool.
    Optional<u64> open_popup(URL::URL const& url, Gfx::IntSize bounds)
    {
        auto fragment = String::formatted("?popup=1#_+{}", m_owner.view_id());
        if (fragment.is_error())
            return {};
        auto expected = URL::Parser::basic_parse(fragment.value(), m_logger);
        if (!expected.has_value() || *expected != url)
            return {};
        WebView::WindowReport report;
        report.is_focused = true;
        report.is_popup = true;
        report.current_index = 0;
        report.window_key = 1 + m_view->view_id();
        report.bounds.set_size(bounds);
        report.view_ids.append(m_view->view_id());
        m_logger = expected.release_value();
        m_popup = move(report);
        m_view->load_from_browser_ui(url);
        return m_popup->window_key;
    }

    bool report()
    {
        return !m_popup.has_value() || WebView::ExtensionTabs::window_did_report(*m_popup);
    }

    ~ExtensionPage()
    {
        if (m_popup.has_value()) {
            m_popup->is_closing = true;
            m_popup->is_focused = false;
            report();
        }
    }

    bool open(StringView panel)
    {
        if (panel == "Dashboard"sv) {
            m_view->load_from_browser_ui(m_dashboard);
            return true;
        }
        if (panel != "Logger"sv)
            return false;
        auto fragment = String::formatted("#_+{}", m_owner.view_id());
        if (fragment.is_error())
            return false;
        auto target = URL::Parser::basic_parse(fragment.value(), m_logger);
        if (!target.has_value())
            return false;
        m_view->load_from_browser_ui(*target);
        return true;
    }

    bool present()
    {
        return !visible() || paint(*m_view, m_stream, m_id);
    }

    Optional<bool> input(JsonObject const& command)
    {
        if (!visible())
            return true;
        auto& view = *m_view;
        if (auto web = command.get_object("Web"sv); web.has_value()) {
            if (web->has_object("Reload"sv))
                return {};
            if (auto key = web->get_object("Key"sv); key.has_value()) {
                auto code = key->get_u32("code"sv);
                if (code == 9u || code == 13u || code == 27u)
                    cancel_text();
                return FormInput::keyboard(view, *key);
            }
            if (auto text = web->get_string("Text"sv); text.has_value() && text->bytes().size() <= 256) {
                flush_text();
                auto const& state = view.input_method_state();
                if (state.is_sensitive || text->is_empty())
                    return true;
                if (state.is_enabled)
                    view.commit_text_from_input_method(Utf16String::from_utf8(*text));
                else if (m_focus_deadline.has_value() && m_pending_text.size() < 8)
                    m_pending_text.append(Utf16String::from_utf8(*text));
                return true;
            }
            if (auto click = web->get_object("Click"sv); click.has_value()) {
                auto down = click->get_bool("down"sv);
                if (click->get_string("button"sv) == "Left"sv && down.has_value()) {
                    if (*down)
                        press();
                    return m_pointer.press(view, *down);
                }
            }
        }
        if (auto input = command.get_object("Input"sv); input.has_value()) {
            if (auto button = input->get_array("Button"sv); button.has_value() && button->size() == 2 && button->at(1).is_bool() && button->at(1).as_bool())
                press();
            if (input->has_array("Motion"sv) || input->has_array("Scroll"sv) || input->has_array("Button"sv))
                return m_pointer.input(view, *input, view.device_pixel_ratio());
        }
        if (command.get_string("Web"sv) == "Leave"sv) {
            m_pointer.leave(view);
            return true;
        }
        return Comparison::emit(m_stream, "Refused"sv, JsonValue {}, m_id);
    }

private:
    // The editor inside the dashboard is an iframe. Its focus change
    // can arrive after the host has already delivered a text commit.
    void press()
    {
        cancel_text();
        if (!m_view->input_method_state().is_enabled)
            m_focus_deadline = MonotonicTime::now() + AK::Duration::from_milliseconds(250);
    }

    void cancel_text()
    {
        m_pending_text.clear();
        m_focus_deadline.clear();
    }

    void flush_text()
    {
        if (!m_focus_deadline.has_value())
            return;
        auto const& state = m_view->input_method_state();
        if (!visible() || state.is_sensitive || MonotonicTime::now() > *m_focus_deadline) {
            cancel_text();
            return;
        }
        if (!state.is_enabled)
            return;
        for (auto const& text : m_pending_text)
            m_view->commit_text_from_input_method(text);
        cancel_text();
    }

    StringView kind(URL::URL const& url) const
    {
        if (url.equals(m_dashboard, URL::ExcludeFragment::Yes))
            return "Dashboard"sv;
        if (url.equals(m_logger, URL::ExcludeFragment::Yes))
            return "Logger"sv;
        return {};
    }

    bool visible() const { return !m_visible.is_empty() && m_visible == kind(m_view->url()); }

    View& m_owner;
    u32 m_id;
    FILE* m_stream;
    URL::URL m_dashboard;
    URL::URL m_logger;
    StringView m_visible;
    Optional<WebView::WindowReport> m_popup;
    Optional<MonotonicTime> m_focus_deadline;
    Vector<Utf16String> m_pending_text;
    Pointer m_pointer;
    OwnPtr<View> m_view;
};

}
