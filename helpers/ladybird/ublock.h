#pragma once

#include <LibWebView/ExtensionPopup.h>
#include <LibWebView/ExtensionRegistry.h>
#include <LibWebView/ExtensionTabs.h>

namespace {

// Only the offline dashboard fixture installs this verified extension.
// Authorize the real toolbar popup of that add-on, never a renderer URL.
class ToolbarProbe {
    using Application = WebView::Application;
    using Page = WebView::ViewImplementation;
    static constexpr auto ublock = "uBlock0@raymondhill.net"sv;

public:
    ToolbarProbe(WebView::HeadlessWebView& page, Core::EventLoop& loop, FILE* stream, u32 id)
        : m_page(page)
        , m_loop(loop)
        , m_stream(stream)
        , m_id(id)
    {
    }

    ~ToolbarProbe() { close(); }

    void close()
    {
        Application::the().close_extension_popup(m_page.view_id());
    }

    bool command(StringView panel, auto const& panes)
    {
        if (panel == "Closed"sv) {
            close();
            return protection(false, m_enabled);
        }
        auto& app = Application::the();
        if (panel != "Controls"sv || !Application::has_extension_registry()
            || !Application::extension_registry().find_by_id(ublock))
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
        view.set_presents_from_cpu_memory(true);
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
                } catch {
                    document.title = 'fixture:{}';
                }
            })())js"_string);
        });
        return true;
    }

private:
    bool refused() { return Comparison::emit(m_stream, "Refused"sv, JsonValue {}, m_id); }

    bool protection(bool showing, bool enabled)
    {
        JsonObject event;
        event.set("enabled"sv, enabled);
        event.set("panel"sv, showing ? "Controls"sv : "Closed"sv);
        auto addon = Application::extension_registry().find_by_id(ublock);
        auto state = addon ? addon->action_state(m_page.view_id()) : Optional<WebView::ExtensionActionState> {};
        event.set("badge"sv, state.has_value() ? state->badge_text : String {});
        return Comparison::emit(m_stream, "Protection"sv, move(event), m_id);
    }

    bool check(Utf16String const& title)
    {
        auto status = title.to_well_formed_utf8();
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
        return protection(true, m_enabled);
    }

    Page& m_page;
    Core::EventLoop& m_loop;
    FILE* m_stream;
    u32 m_id;
    bool m_enabled { true };
    HashMap<u64, String> m_expected;
};

}
