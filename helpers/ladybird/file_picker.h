#pragma once

#include <AK/ScopeGuard.h>
#include <LibCore/ElapsedTimer.h>
#include <LibIPC/File.h>
#include <LibIPC/ReplyScope.h>
#include <LibURL/Origin.h>
#include <LibWebCommon/HTML/SelectedFile.h>
#include <fcntl.h>
#include <sys/stat.h>

namespace {

// The isolated test has no native picker. The host can return only the
// names of files it has already copied into this view's numbered slots.
class PickerProbe {
    using Files = Vector<Web::HTML::SelectedFile>;

public:
    PickerProbe(WebView::HeadlessWebView& page, FILE* stream, u32 view, URL::URL const& start)
        : m_page(page)
        , m_stream(stream)
        , m_view(view)
        , m_start(start)
    {
        m_page.on_request_file_picker = [this](auto const&, auto multiple) {
            auto now = m_clock.elapsed_milliseconds();
            bool activated = m_activation.has_value() && now - *m_activation <= 3000;
            m_activation.clear();
            if (!activated || m_hidden || m_page.url() != m_start || m_pending || m_id == NumericLimits<u32>::max()) {
                close({});
                return;
            }
            m_multiple = multiple == Web::HTML::AllowMultipleFiles::Yes;
            m_pending = true;
            m_deadline = now + 180000;
            JsonObject request;
            request.set("id"sv, ++m_id);
            request.set("origin"sv, m_start.origin().serialize());
            request.set("multiple"sv, m_multiple);
            emit("Show"sv, move(request));
        };
        m_page.on_withdraw_file_picker = [this] { finish(false); };
        m_page.on_url_change = [this](auto const& url) {
            if (url == m_start)
                return;
            cancel();
            if (url != URL::about_blank() && url.serialize() != MUST(String::formatted("{}?next", m_start.serialize())))
                Core::EventLoop::current().quit(8);
        };
    }

    ~PickerProbe()
    {
        m_checks.close();
        m_page.on_request_file_picker = nullptr;
        m_page.on_withdraw_file_picker = nullptr;
        m_page.on_url_change = nullptr;
    }

    void activate()
    {
        if (!m_pending && !m_hidden && m_page.url() == m_start)
            m_activation = m_clock.elapsed_milliseconds();
    }

    void hide(bool hidden)
    {
        m_hidden = hidden;
        if (hidden)
            cancel();
    }

    void expire()
    {
        if (m_pending && m_clock.elapsed_milliseconds() >= m_deadline)
            cancel();
    }

    void answer(JsonObject const& reply)
    {
        if (!m_pending || !m_checks.is_empty() || reply.get_u32("id"sv) != m_id)
            return;
        auto names = reply.get_array("names"sv);
        if (!names.has_value() || names->is_empty() || names->size() > (m_multiple ? 16u : 1u)
            || m_hidden || m_page.url() != m_start || m_clock.elapsed_milliseconds() >= m_deadline)
            return cancel();
        // The IPC reply that caused this picker still belongs to the
        // original renderer. Recheck before any files leave this process.
        m_page.page().async_mellow_file_picker_ready(*m_start.port(), m_multiple,
            m_checks.track([this, id = m_id, names = *names](IPC::ReplyOr<bool> ready) {
                if (!m_pending || id != m_id)
                    return;
                if (ready.is_error() || !ready.value() || m_hidden || m_page.url() != m_start || m_clock.elapsed_milliseconds() >= m_deadline)
                    return cancel();
                close(files(names));
            }, AK::Duration::from_seconds(3)));
    }

private:
    Files files(JsonArray const& names) const
    {
        if (names.is_empty())
            return {};
        constexpr int directory = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC;
        int root = ::open("transfers", directory);
        if (root < 0)
            return {};
        ScopeGuard release_root = [&] { ::close(root); };
        auto folder = ByteString::formatted("{}-{}.upload", m_view, m_id);
        int request = openat(root, folder.characters(), directory);
        if (request < 0)
            return {};
        ScopeGuard release_request = [&] { ::close(request); };
        Files result;
        off_t remaining = 256 * 1024 * 1024;
        for (size_t i = 0; i < names.size(); ++i) {
            if (!names[i].is_string())
                return {};
            auto const& name = names[i].as_string();
            auto bytes = name.bytes_as_string_view();
            if (bytes.is_empty() || bytes.length() > 200 || bytes.starts_with('.') || bytes.contains('/') || bytes.contains('\\') || bytes.contains('\0'))
                return {};
            int slot = openat(request, ByteString::number(i).characters(), directory);
            if (slot < 0)
                return {};
            ScopeGuard release_slot = [&] { ::close(slot); };
            int fd = openat(slot, name.to_byte_string().characters(), O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
            if (fd < 0)
                return {};
            auto file = IPC::File::adopt_fd(fd);
            struct stat info {};
            if (fstat(fd, &info) != 0 || !S_ISREG(info.st_mode) || info.st_nlink != 1 || info.st_size < 0 || info.st_size > remaining)
                return {};
            remaining -= info.st_size;
            result.empend(Utf16String::from_utf8(name), move(file));
        }
        return result;
    }

    void emit(StringView kind, JsonObject request)
    {
        JsonObject event;
        event.set(kind, move(request));
        if (!Comparison::emit(m_stream, "Upload"sv, move(event), m_view))
            Core::EventLoop::current().quit(4);
    }

    void cancel()
    {
        m_activation.clear();
        if (m_pending)
            close({});
    }

    void close(Files files)
    {
        bool selected = !files.is_empty();
        m_page.file_picker_closed(move(files));
        finish(selected);
    }

    void finish(bool selected)
    {
        if (!exchange(m_pending, false))
            return;
        m_checks.cancel_all();
        if (selected && !Comparison::emit(m_stream, "Edited"sv, JsonValue {}, m_view))
            Core::EventLoop::current().quit(4);
        JsonObject receipt;
        receipt.set("id"sv, m_id);
        receipt.set("selected"sv, selected);
        emit("Closed"sv, move(receipt));
    }

    WebView::HeadlessWebView& m_page;
    FILE* m_stream;
    IPC::ReplyScope m_checks;
    u32 m_view;
    URL::URL m_start;
    Core::ElapsedTimer m_clock = Core::ElapsedTimer::start_new(Core::TimerType::Precise);
    Optional<i64> m_activation;
    i64 m_deadline { 0 };
    u32 m_id { 0 };
    bool m_pending { false };
    bool m_multiple { false };
    bool m_hidden { false };
};

}
