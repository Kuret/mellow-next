#pragma once

#include <LibCore/ElapsedTimer.h>
#include <LibCore/Timer.h>
#include <LibWebView/NavigationLoader.h>

namespace {

// The snapshot test has no save dialog. The supervising Rust process owns
// the only staging directory, the view number and the destination handle.
// Hold the original network response until that exact view answers.
class DownloadProbe {
    using Decision = WebView::MellowDownload::Decision;
    using Status = WebView::FileDownloader::DownloadStatus;

public:
    DownloadProbe(WebView::HeadlessWebView& page, FILE* stream, u32 view, URL::URL start)
        : m_page(page)
        , m_stream(stream)
        , m_view(view)
        , m_start(move(start))
        , m_timer(Core::Timer::create_repeating(AK::Duration::from_milliseconds(25), [this] { poll(); }))
    {
    }

    ~DownloadProbe() { cancel(); }

    void activate()
    {
        if (!m_pending && !m_transfer.has_value() && !m_hidden && m_page.url() == m_start)
            m_activation = now();
    }

    void hide(bool hidden)
    {
        m_hidden = hidden;
        if (hidden) {
            m_activation.clear();
            if (m_pending)
                fail("Expired"sv);
        }
    }

    void offer(URL::URL const& url, ByteString const& name, Optional<u64> bytes, Decision reply)
    {
        bool activated = m_activation.has_value() && now() - *m_activation <= 3000;
        m_activation.clear();
        if (!activated || !eligible() || m_pending || m_transfer.has_value() || !allowed(url)
            || !bytes.has_value() || *bytes > 16 * 1024 * 1024 || m_id == NumericLimits<u32>::max()) {
            (void)reply({});
            if (!Comparison::emit(m_stream, "Refused"sv, JsonValue {}, m_view))
                Core::EventLoop::current().quit(4);
            return;
        }

        m_pending = move(reply);
        m_bytes = *bytes;
        m_deadline = now() + 60000;
        ++m_id;
        JsonObject offer;
        offer.set("url"sv, url.serialize());
        auto suggested = String::from_utf8(name.view());
        offer.set("name"sv, !suggested.is_error() && name.length() <= 255 ? suggested.release_value() : "download"_string);
        offer.set("bytes"sv, m_bytes);
        send("Offer"sv, move(offer));
        m_timer->start();
    }

    void answer(JsonObject const& reply)
    {
        if (reply.get_u32("Cancel"sv) == m_id) {
            cancel();
            return;
        }
        if (!m_pending || reply.get_u32("Accept"sv) != m_id)
            return;
        if (!eligible() || now() >= m_deadline)
            return fail("Expired"sv);

        auto home = Core::Environment::get("HOME"sv);
        if (!home.has_value() || !home->starts_with("/tmp/"sv))
            return fail("Interrupted"sv);
        auto slot = ByteString::formatted("{}-{}.pending", m_view, m_id);
        auto path = LexicalPath::join(*home, "transfers"sv, slot);
        auto start = move(m_pending);
        m_transfer = start(move(path));
        if (!m_transfer.has_value())
            return fail("Interrupted"sv);
        m_deadline = now() + 60000;
        m_received = 0;
        poll();
    }

private:
    i64 now() const { return m_clock.elapsed_milliseconds(); }

    bool eligible() const
    {
        return !m_hidden && m_page.url() == m_start && WebView::Application::the().profile().is_temporary()
            && !Core::Environment::get("MELLOW_FILTER"sv).has_value()
            && Core::Environment::get("MELLOW_DOWNLOAD_FIXTURE"sv) == "1"sv;
    }

    bool allowed(URL::URL const& url) const
    {
        auto path = url.serialize_path();
        return url.scheme() == "http"sv && url.serialized_host() == "127.0.0.1"sv && url.port() == m_start.port()
            && url.username().is_empty() && url.password().is_empty() && !url.query().has_value() && !url.fragment().has_value()
            && (path == "/file-ticket"sv || path == "/long-transfer"sv || path == "/download"sv);
    }

    void cancel()
    {
        m_timer->stop();
        if (m_pending) {
            auto reject = move(m_pending);
            (void)reject({});
        }
        if (m_transfer.has_value()) {
            auto& engine = WebView::Application::the().file_downloader();
            auto id = m_transfer.release_value();
            engine.cancel_download(id);
            engine.remove_inactive_download(id);
        }
    }

    void fail(StringView why)
    {
        cancel();
        JsonObject failed;
        failed.set("reason"sv, why);
        send("Failed"sv, move(failed));
    }

    void poll()
    {
        if (now() >= m_deadline)
            return fail("Expired"sv);
        if (!m_transfer.has_value())
            return;
        auto& engine = WebView::Application::the().file_downloader();
        auto transfer = engine.download(*m_transfer);
        if (!transfer.has_value() || transfer->downloaded_size > m_bytes || transfer->downloaded_size < m_received)
            return fail("Interrupted"sv);
        bool complete = transfer->status == Status::Completed;
        if (complete) {
            if (transfer->downloaded_size != m_bytes)
                return fail("Interrupted"sv);
            m_timer->stop();
            engine.remove_inactive_download(m_transfer.release_value());
        } else {
            if (transfer->status != Status::InProgress)
                return fail("Interrupted"sv);
            if (m_received == transfer->downloaded_size)
                return;
        }
        m_received = transfer->downloaded_size;
        JsonObject progress;
        progress.set("received"sv, m_received);
        send(complete ? "Complete"sv : "Progress"sv, move(progress));
    }

    void send(StringView kind, JsonObject data)
    {
        data.set("id"sv, m_id);
        JsonObject event;
        event.set(kind, move(data));
        if (!Comparison::emit(m_stream, "Download"sv, move(event), m_view))
            Core::EventLoop::current().quit(4);
    }

    WebView::HeadlessWebView& m_page;
    FILE* m_stream;
    u32 m_view;
    URL::URL m_start;
    NonnullRefPtr<Core::Timer> m_timer;
    Core::ElapsedTimer m_clock = Core::ElapsedTimer::start_new(Core::TimerType::Precise);
    Optional<i64> m_activation;
    Decision m_pending;
    Optional<u64> m_transfer;
    i64 m_deadline { 0 };
    u64 m_bytes { 0 };
    u64 m_received { 0 };
    u32 m_id { 0 };
    bool m_hidden { false };
};

}
