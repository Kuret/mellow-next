#pragma once

#include <LibWebView/CanonicalSessionHistoryEntry.h>
#include <LibWebView/CanonicalTraversable.h>

namespace {

// Only the address-bar and reader tests accept a new URL. The editor
// can submit its form, while the picker must stay on the original page.
class HistoryProbe {
public:
    using Page = WebView::HeadlessWebView;
    enum class Mode { ProfileTest, StaticSite };
    HistoryProbe(Page& page, Core::EventLoop& loop, FILE* stream, u32 id, URL::URL const& start, Mode mode = Mode::ProfileTest)
        : m_page(page)
        , m_loop(loop)
        , m_stream(stream)
        , m_id(id)
        , m_start(start)
        , m_mode(mode)
    {
        // WebContent records the first trusted edit per document, including
        // a checkbox activated through the accessibility tree.
        m_page.on_mellow_user_edit = [this] {
            if (!Comparison::emit(m_stream, "Edited"sv, JsonValue {}, m_id))
                m_loop.quit(4);
        };
        m_page.on_top_level_navigation_commit = [this] { report(); };
        m_page.on_browser_history_traversal_complete = [this] { report(); };
        m_page.on_loading_state_change = [this](bool) { report(); };
        m_page.on_load_finish = [this](auto const&) { report(); };
        m_page.on_url_change = [this](auto const& url) {
            if (url == URL::about_blank() && (m_mode == Mode::ProfileTest || !m_document.has_value()))
                return;
            if (!allowed(url)) {
                m_loop.quit(8);
                return;
            }
            report();
        };
        m_page.on_title_change = [this](auto const& title) {
            report();
            if (m_url.has_value() && m_page.url() == *m_url && !Comparison::title(m_stream, *m_url, title, m_id))
                m_loop.quit(4);
        };
        if (!Comparison::emit(m_stream, "Version"sv, BROWSER_VERSION ""sv, m_id))
            m_loop.quit(4);
    }

    bool load(StringView address)
    {
        auto url = URL::Parser::basic_parse(address);
        if ((allows_browser_traversal() || m_start.serialize_path() == "/reader"sv) && url.has_value() && allowed(*url) && url->serialize() == address) {
            m_page.load_from_browser_ui(*url);
            return true;
        }
        return Comparison::emit(m_stream, "Refused"sv, JsonValue {}, m_id);
    }

    bool allows_browser_traversal() const { return m_start.serialize_path() == "/corner"sv; }

    bool reload(JsonObject const& request)
    {
        auto fresh = request.get_bool("fresh"sv);
        if (!fresh.has_value() || m_start.serialize_path() == "/editor"sv || !m_share || !m_url.has_value() || m_page.url() != *m_url)
            return Comparison::emit(m_stream, "Refused"sv, JsonValue {}, m_id);
        m_page.reload(*fresh ? WebView::BypassCache::Yes : WebView::BypassCache::No);
        return true;
    }

private:
    bool allowed(URL::URL const& url) const
    {
        if (url.scheme() != "http"sv || url.serialized_host() != "127.0.0.1"sv
            || !url.username().is_empty() || !url.password().is_empty() || !url.port().value_or(0))
            return false;
        // The offline site launcher has no relay. Its one HTTP origin
        // serves a read-only archive, including client-side routes.
        if (m_mode == Mode::StaticSite)
            return url.port() == m_start.port() && url.serialize().bytes().size() <= 2048;
        auto path = url.serialize_path();
        if (m_start.serialize_path() == "/reader"sv)
            return url.port() == m_start.port() && !url.query().has_value() && !url.fragment().has_value()
                && (path == "/reader"sv || path == "/long-reader"sv);
        if (m_start.serialize_path() == "/picker"sv || m_start.serialize_path() == "/write-filter"sv
            || m_start.serialize_path() == "/dynamic"sv || m_start.serialize_path() == "/lookout"sv)
            return url == m_start;
        if (m_start.serialize_path() == "/editor"sv && url.port() == m_start.port()) {
            if (path == "/draft"sv)
                return (url.query() == "step=2"sv && !url.fragment().has_value())
                    || (url.fragment() == "review"sv && !url.query().has_value());
            return !url.query().has_value() && !url.fragment().has_value()
                && (path == "/editor"sv || path == "/compose"sv || path == "/private-form"sv || path == "/private-path"sv);
        }
        return allows_browser_traversal() && !url.query().has_value() && !url.fragment().has_value()
            && (path == "/corner"sv || path == "/second"sv || path == "/stream-page"sv);
    }

    void report()
    {
        // The displayed URL can move ahead of the actual navigation. Use
        // the active entry, including its document identity and resource,
        // never the pending address or a guess based on a URL pattern.
        if (!m_page.has_traversable())
            return;
        auto const& entry = m_page.traversable().active_session_history_entry();
        if (!entry || !entry->document_state->document || !allowed(entry->url) || m_page.url() != entry->url)
            return;
        auto const& state = *entry->document_state;
        auto document = state.document->id();
        bool same_document = m_document == document;
        if (!same_document || m_url != entry->url) {
            if (!same_document)
                m_share = state.resource.has<Empty>();
            else
                m_share &= state.resource.has<Empty>();
            JsonObject address;
            address.set("url"sv, entry->url.serialize());
            address.set("share"sv, m_share);
            address.set("same_document"sv, same_document);
            if (!Comparison::emit(m_stream, "Address"sv, move(address), m_id))
                m_loop.quit(4);
            m_document = document;
            m_url = entry->url;
        }
        JsonObject loading;
        loading.set("running"sv, m_page.is_loading());
        loading.set("back"sv, m_page.can_navigate_back());
        loading.set("forward"sv, m_page.can_navigate_forward());
        if (!Comparison::emit(m_stream, "Loading"sv, move(loading), m_id))
            m_loop.quit(4);
    }

    Page& m_page;
    Core::EventLoop& m_loop;
    FILE* m_stream;
    u32 m_id;
    URL::URL m_start;
    Mode m_mode;
    Optional<URL::URL> m_url;
    Optional<Web::HTML::CrossProcessId> m_document;
    bool m_share { false };
};

}
