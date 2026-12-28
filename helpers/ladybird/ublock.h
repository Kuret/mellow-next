#pragma once

#include <LibWebView/ExtensionPopup.h>
#include <LibWebView/ExtensionRegistry.h>
#include <LibWebView/ExtensionTabs.h>
#include "extension_page.h"

namespace {

// Only the offline dashboard fixture installs this verified extension.
// Authorize the real toolbar popup of that add-on, never a renderer URL.
class ToolbarProbe : public Weakable<ToolbarProbe> {
    using Application = WebView::Application;
    static constexpr auto ublock = "uBlock0@raymondhill.net"sv;

public:
    ToolbarProbe(WebView::HeadlessWebView& page, Core::EventLoop& loop, FILE* stream, u32 id)
        : m_page(page)
        , m_loop(loop)
        , m_stream(stream)
        , m_id(id)
    {
    }

    ~ToolbarProbe() { close(false); }

    ExtensionPage* tool() { return m_tool.has_value() ? &*m_tool : nullptr; }

    Optional<u64> panel_id()
    {
        if (m_tool.has_value())
            return m_tool->view().view_id();
        return {};
    }

    bool present()
    {
        if (m_tool.has_value())
            return m_tool->present();
        auto* popup = Application::the().extension_popup_of_tab(m_page.view_id());
        if (!m_checked || !popup || popup->view().url() != m_url)
            return paint(m_page, m_stream, m_id);
        return visit_frame(popup->view(), [this](auto const& image, int width, int height) {
            return paint(m_page, m_stream, m_id, PopupFrame { image, { width, height }, m_bounds });
        }, WebView::ExtensionPopup::minimum_size);
    }

    bool dismiss(bool restore_focus = true)
    {
        m_activation.clear();
        if (!m_open && !m_tool.has_value())
            return true;
        close(restore_focus);
        return present() && protection("Closed"sv, m_enabled);
    }

    // Route all pointer events to the popup as long as it is visible.
    // The press that dismisses it must not activate the document below.
    Optional<bool> intercept(JsonObject const& command)
    {
        auto web = command.get_object("Web"sv);
        if (web.has_value() && (web->get_bool("Focus"sv).has_value() || web->has_string("Blocker"sv)))
            return {};
        auto input = command.get_object("Input"sv);
        if (input.has_value() && input->has_object("Resize"sv))
            return dismiss() ? Optional<bool> {} : false;
        if (m_tool.has_value())
            return m_tool->input(command);
        Optional<bool> down;
        if (web.has_value() && web->has_object("Click"sv)) {
            auto const& click = *web->get_object("Click"sv);
            if (click.get_string("button"sv) != "Left"sv)
                return m_open ? Optional<bool> { refused() } : Optional<bool> {};
            down = click.get_bool("down"sv);
            if (!down.has_value())
                return false;
        }
        if (input.has_value() && input->has_array("Button"sv)) {
            auto const& button = *input->get_array("Button"sv);
            if (button.size() != 2 || button.at(0).get_int() != 0x110 || !button.at(1).is_bool())
                return false;
            down = button.at(1).as_bool();
        }
        if (!m_open) {
            if (down.has_value() && m_captured) {
                m_captured = false;
                if (!*down)
                    return true;
            }
            return {};
        }
        if (down.has_value())
            m_captured = *down;
        auto* popup = Application::the().extension_popup_of_tab(m_page.view_id());
        if (!popup)
            return dismiss();
        auto& view = popup->view();
        if (!m_checked || m_bounds.is_empty() || view.url() != m_url)
            return true;
        if (down.has_value()) {
            auto x = m_pointer.position.x();
            auto y = m_pointer.position.y();
            if (*down && (x < 0 || y < 0 || x >= m_bounds.width() || y >= m_bounds.height()))
                return dismiss();
            if (!*down && m_pointer.buttons == Web::UIEvents::MouseButton::None)
                return true;
            if (!*down)
                m_activation = MonotonicTime::now() + AK::Duration::from_seconds(1);
            return m_pointer.press(view, *down);
        }
        if (input.has_value() && (input->has_array("Motion"sv) || input->has_array("Scroll"sv)))
            return m_pointer.input(view, *input, m_page.device_pixel_ratio(), m_bounds.x());
        if (command.get_string("Web"sv) == "Leave"sv) {
            m_pointer.leave(view);
            return true;
        }
        return refused();
    }

private:
    // The extension closes its own popup when its picker takes over.
    // Wait again if the reported change only resized the popup.
    void watch_popup()
    {
        auto& app = Application::the();
        auto state = app.extension_popup_state_for_testing(m_page);
        app.when_extension_popup_state_changes_for_testing(m_page, move(state), [weak = make_weak_ptr()](String next) {
            if (!weak || !weak->m_open)
                return;
            if (next != "null"sv) {
                weak->watch_popup();
                return;
            }
            // A self-close may precede the extension's tabs.create or
            // windows.create. Only an explicit dismissal cancels it.
            weak->close();
            if (!weak->present() || !weak->protection("Closed"sv, weak->m_enabled))
                weak->m_loop.quit(4);
        });
    }

    void close(bool restore_focus = true)
    {
        m_open = false;
        if (m_tool.has_value()) {
            m_tool.clear();
            m_page.set_has_system_focus(restore_focus);
        }
        m_pointer = {};
        m_pointer.position = { -1, -1 };
        m_checked = false;
        m_bounds = {};
        Application::the().close_extension_popup(m_page.view_id());
    }

    bool create_tool(WebView::Extension const& addon, Gfx::IntSize bounds)
    {
        m_tool.emplace(m_page, m_id, m_stream);
        if (m_tool->create(addon, bounds, m_loop, [this](StringView tool) { return protection(tool, m_enabled); }))
            return true;
        m_tool.clear();
        return false;
    }

public:
    // The popup closes itself while its background script asks the
    // browser for a tab. Accept one such request after a popup click.
    Optional<WebView::ViewImplementation&> from_popup(Gfx::IntSize bounds)
    {
        if (!m_activation.has_value() || MonotonicTime::now() > m_activation.release_value()
            || m_tool.has_value() || !Application::has_extension_registry())
            return {};
        auto addon = Application::extension_registry().find_by_id(ublock);
        if (!addon)
            return {};
        close();
        if (!create_tool(*addon, bounds))
            return {};
        return m_tool->view();
    }

    bool command(StringView panel, auto const& panes, Gfx::IntSize bounds)
    {
        m_activation.clear();
        if (panel == "Closed"sv) {
            close();
            return present() && protection("Closed"sv, m_enabled);
        }
        auto& app = Application::the();
        if (!Application::has_extension_registry())
            return refused();
        auto addon = Application::extension_registry().find_by_id(ublock);
        if (!addon)
            return refused();

        close();
        if (panel == "Dashboard"sv || panel == "Logger"sv) {
            if (!create_tool(*addon, bounds) || !m_tool->open(panel)) {
                close();
                return refused();
            }
            return true;
        }
        if (panel != "Controls"sv)
            return refused();
        m_expected.clear();
        for (auto const& item : panes) {
            auto const& tab = *item.value->view;
            m_expected.set(tab.view_id(), tab.url().serialize());
        }
        auto owner = m_page.view_id();
        auto url = app.extension_popup_url(m_page, ublock);
        if (url.is_error() || app.open_extension_popup(m_page, ublock).is_error())
            return refused();
        auto* popup = app.extension_popup_of_tab(owner);
        if (!popup || popup->extension_id() != ublock)
            return refused();
        auto& view = popup->view();
        m_open = true;
        m_url = url.value();
        watch_popup();
        view.set_presents_from_cpu_memory(true);
        view.set_device_pixel_ratio_for_testing(view.page(), m_page.device_pixel_ratio());
        view.on_ready_to_paint = [this] {
            if (m_checked && !present())
                m_loop.quit(4);
        };
        view.on_title_change = [this, &view, expected = url.value()](Utf16String const& title) {
            if (view.url() == expected && !check(title))
                m_loop.quit(4);
        };
        popup->set_on_load_for_testing([&view, expected = url.value()](String status) {
            if (!status.is_empty() || view.url() != expected)
                return;
            // Keep the program fixed, inside the extension popup, on the
            // private test network. Compare the returned tabs here in the
            // helper. No tab list leaves the profile, even on failure.
            view.run_javascript(R"js((async () => {
                try {
                    const tabs = (await browser.tabs.query({})).map(({id, url, active}) => ({id, url, active}));
                    for (let n = 0; n < 120; n++) {
                        if (document.querySelector('#hostname span:last-child')?.textContent.trim()) break;
                        await new Promise(resolve => setTimeout(resolve, 25));
                    }
                    const ready = document.querySelector('#hostname span:last-child')?.textContent.trim() === '127.0.0.1';
                    const enabled = !document.body.classList.contains('off');
                    const active = await vAPI.messaging.send('popupPanel', {what: 'getPopupData'});
                    const selected = tabs.find(t => t.active);
                    const correct = !!selected && selected.id === active.tabId && selected.url === active.pageURL;
                    document.title = 'fixture:' + JSON.stringify({tabs, ready, enabled, correct});
                    let last = enabled;
                    new MutationObserver(async () => {
                        const next = !document.body.classList.contains('off');
                        if (next === last) return;
                        last = next;
                        const current = await vAPI.messaging.send('popupPanel', {what: 'getPopupData'});
                        if (last !== next || current.tabId !== active.tabId || current.pageURL !== active.pageURL) return;
                        if (current.isTrustedSite === !next) document.title = next ? 'filter:on' : 'filter:off';
                    }).observe(document.body, { attributes: true, attributeFilter: ['class'] });
                } catch {
                    document.title = 'fixture:{}';
                }
            })())js"_string);
        });
        return true;
    }

private:
    bool refused() { return Comparison::emit(m_stream, "Refused"sv, JsonValue {}, m_id); }

    bool protection(StringView panel, bool enabled)
    {
        JsonObject event;
        event.set("enabled"sv, enabled);
        event.set("panel"sv, panel);
        auto addon = Application::extension_registry().find_by_id(ublock);
        auto state = addon ? addon->action_state(m_page.view_id()) : Optional<WebView::ExtensionActionState> {};
        event.set("badge"sv, state.has_value() ? state->badge_text : String {});
        return Comparison::emit(m_stream, "Protection"sv, move(event), m_id);
    }

    bool check(Utf16String const& title)
    {
        auto status = title.to_well_formed_utf8();
        if (m_checked && (status == "filter:on"sv || status == "filter:off"sv)) {
            m_enabled = status == "filter:on"sv;
            return protection("Controls"sv, m_enabled);
        }
        if (!status.bytes_as_string_view().starts_with("fixture:"sv))
            return true;
        auto parsed = JsonValue::from_string(status.bytes_as_string_view().substring_view(8));
        if (parsed.is_error() || !parsed.value().is_object())
            return refused();
        auto const& report = parsed.value().as_object();
        auto tabs = report.get_array("tabs"sv);

        if (!tabs.has_value() || !report.get_bool("ready"sv).value_or(false))
            return refused();
        bool found_owner = false;
        for (auto const& entry : tabs->values()) {
            if (!entry.is_object())
                return refused();
            auto const& tab = entry.as_object();
            auto view_id = tab.get_u64("id"sv);
            if (!view_id.has_value())
                return refused();
            auto expected = m_expected.take(*view_id);
            auto url = tab.get_string("url"sv);
            auto active = tab.get_bool("active"sv);
            auto owner = *view_id == m_page.view_id();

            if (!expected.has_value() || !url.has_value() || *url != *expected || !active.has_value() || *active != owner)
                return refused();
            found_owner |= owner;
        }

        if (!m_expected.is_empty() || !found_owner || !report.get_bool("correct"sv).value_or(false))
            return refused();
        m_enabled = report.get_bool("enabled"sv).value_or(false);
        m_checked = true;
        return present() && protection("Controls"sv, m_enabled);
    }

    WebView::HeadlessWebView& m_page;
    Core::EventLoop& m_loop;
    FILE* m_stream;
    u32 m_id;
    bool m_enabled { true };
    bool m_checked { false };
    bool m_open { false };
    bool m_captured { false };
    Optional<MonotonicTime> m_activation;
    Optional<ExtensionPage> m_tool;
    Pointer m_pointer;
    URL::URL m_url;
    Gfx::IntRect m_bounds;
    HashMap<u64, String> m_expected;
};

}
