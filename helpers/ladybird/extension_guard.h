#pragma once

#include <LibWebView/CanonicalDocument.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/ExtensionBackgroundPage.h>
#include <LibWebView/ExtensionRegistry.h>
#include <LibWebView/WebContentPage.h>

namespace {

// LibWebView normally restarts a crashed background page. A site may
// already be waiting for its script requests while the new extension
// starts. Stop the affected profile and require the host to retry.
class ExtensionGuard final : public Weakable<ExtensionGuard> {
public:
    bool start()
    {
        auto addon = extension();
        if (!addon || !addon->background_page())
            return false;
        WebView::ViewImplementation::for_each_view([&](auto& view) {
            if (!addon->background_page()->is_shown_in(view))
                return IterationDecision::Continue;
            m_view_id = view.view_id();
            view.on_web_content_crashed = [weak = make_weak_ptr()](auto) {
                if (weak)
                    weak->stop();
            };
            return IterationDecision::Break;
        });
        if (!m_view_id || !check())
            return false;
        m_timer = Core::Timer::create_repeating(AK::Duration::from_seconds(1), [weak = make_weak_ptr()] {
            if (weak && !weak->check())
                weak->stop();
        });
        m_timer->start();
        return true;
    }

    pid_t pid() const { return m_pid; }

private:
    static RefPtr<WebView::Extension> extension()
    {
        if (!WebView::Application::has_extension_registry())
            return {};
        return WebView::Application::extension_registry().find_by_id("uBlock0@raymondhill.net"sv);
    }

    bool check()
    {
        auto addon = extension();
        auto view = WebView::ViewImplementation::find_view_by_id(m_view_id);
        if (!addon || !view.has_value() || !view->has_traversable()
            || !addon->background_page() || !addon->background_page()->is_shown_in(*view)
            || !addon->has_web_request_listeners("onBeforeRequest"sv))
            return false;
        auto host = view->traversable().active_document().host();
        if (!host || !host->is_open() || (m_pid && view->web_content_pid() != m_pid))
            return false;
        m_pid = view->web_content_pid();
        // Use the same non-scripted ping as LibWebView. A paused
        // extension can still own every listener. Give it three
        // seconds, well before the engine releases waiting requests.
        if (m_pending)
            return ++m_missed < 3;
        m_pending = true;
        host->async_check_responsiveness([weak = make_weak_ptr()](IPC::ReplyOr<void> reply) {
            if (!weak)
                return;
            if (reply.is_error()) {
                weak->stop();
                return;
            }
            weak->m_pending = false;
            weak->m_missed = 0;
        });
        return true;
    }

    void stop()
    {
        Core::EventLoop::current().quit(7);
    }

    pid_t m_pid { 0 };
    u64 m_view_id { 0 };
    RefPtr<Core::Timer> m_timer;
    bool m_pending { false };
    unsigned m_missed { 0 };
};

}
