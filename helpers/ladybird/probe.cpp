// An out-of-process LibWebView experiment. Mellow's engine and comparison
// tests run this binary in a network namespace containing just loopback.
#include "view.h"
#include <AK/LexicalPath.h>
#include <LibCore/Notifier.h>
#include <LibCore/System.h>
#include <LibCore/Timer.h>
#include <LibGfx/SystemTheme.h>
#include <LibMain/Main.h>
#include <LibURL/Parser.h>
#include <LibWebView/Extension.h>
#include <LibWebView/Settings.h>
#include <LibWebView/Utilities.h>
#include <cerrno>
#include <csignal>
#include <fcntl.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <unistd.h>

namespace {

// The alpha still has individual setters. The newer settings service
// takes the same JSON change that the native preferences page uses.
bool install_test_rules(auto& settings)
{
    auto rules = "/ads/*$script,xmlhttprequest,domain=127.0.0.1\n127.0.0.1##.ad-banner\n"_string;
    if constexpr (requires { settings.set_custom_content_blocker_filters(rules); }) {
        settings.set_custom_content_blocker_filters(rules);
    } else {
        JsonObject blocker;
        blocker.set("customFilters"sv, rules);
        JsonObject changes;
        changes.set("contentBlockers"sv, move(blocker));
        settings.apply_changes(changes.serialized());
    }
    return settings.custom_content_blocker_filters() == rules;
}

// The launcher mounts only the checksum-verified Mozilla package and
// the synthetic test site. A second run can exercise existing rules
// without writing anything through the dashboard.
enum class FixtureRules { Install, ReadOnly };

ErrorOr<void> configure_ublock(ProbeApp& app, Core::EventLoop& loop, StringView theme, FixtureRules action)
{
#ifdef MELLOW_PRIOR_UBLOCK
    constexpr auto version = "1.78.0"sv;
#else
    constexpr auto version = "1.78.2"sv;
#endif
    // The verified archive keeps its installation path on upgrade.
    auto result = app.load_extension("/mellow-fixture/ublock.xpi"sv);
    if (result.is_error()) {
        warnln("uBlock Origin: {}", result.error());
        return Error::from_string_literal("Ladybird could not load the expected uBlock Origin package.");
    }
    auto addon = result.release_value();
    warnln("{} {} (MV{})", addon->id(), addon->version(), addon->manifest_version());
    if (addon->id() != "uBlock0@raymondhill.net"sv || addon->version() != version || addon->manifest_version() != 2)
        return Error::from_string_literal("Ladybird could not load the expected uBlock Origin package.");
    bool expired = false;
    auto limit = Core::Timer::create_single_shot(AK::Duration::from_seconds(12), [&] { expired = true; });
    limit->start();
    loop.spin_until([&] { return expired || addon->has_web_request_listeners("onBeforeRequest"sv); });
    if (expired)
        return Error::from_string_literal("uBlock Origin did not start listening for requests.");
    warnln("uBlock Origin registered its request listener");
    // Only the dashboard test writes filters. On a cold restart, exercise
    // the very first page once the extension has registered its listener.
    if (action == FixtureRules::ReadOnly)
        return { };
    auto settings_page = addon->options_url();
    if (!settings_page.has_value())
        return Error::from_string_literal("uBlock Origin has no options page.");
    size_t loaded = 0;
    bool sent = false;
    bool failed = false;
    auto options = TRY(WebView::HeadlessWebView::try_create(TRY(Gfx::load_system_theme(theme)), { 900, 600 }));
    options->on_load_finish = [&](auto const&) { ++loaded; };
    loop.spin_until([&] { return expired || loaded != 0; });
    if (expired)
        return Error::from_string_literal("The extension view did not start.");
    options->load_from_browser_ui(*settings_page);
    loop.spin_until([&] { return expired || loaded >= 2; });
    if (expired || !options->url().equals(*settings_page, URL::ExcludeFragment::Yes))
        return Error::from_string_literal("The extension view did not open the uBlock Origin dashboard.");
    options->on_title_change = [&](Utf16String const& status) {
        sent |= status == "filters-installed"sv;
        failed |= status == "filters-failed"sv;
    };
    // Only the verified extension's own options page receives this
    // fixed test program. It uses the same controls as the dashboard.
    options->run_javascript(R"js((async () => {
        try {
            const send = (what, options) => vAPI.messaging.send('dashboard', {what, ...options});
            const rules = '/ads/*$script,xmlhttprequest,domain=127.0.0.1\n127.0.0.1##.ad-banner\n/lighting-sample.js$script,domain=127.0.0.1\n127.0.0.1##.lighting-sample\n127.0.0.1##+js(set-constant, mellowFilterMarker, true)\n';
            const installed = await send('writeUserFilters', {content:rules, enabled:true, trusted:false});
            if (!installed || installed.error) throw Error();
            await send('reloadAllFilters');
            const result = await send('readUserFilters');
            if (!result.enabled || result.content.trim() !== rules.trim()) throw Error();
            document.title = 'filters-installed';
        } catch {
            document.title = 'filters-failed';
        }
    })())js"_string);
    loop.spin_until([&] { return expired || sent || failed; });
    if (!sent)
        return Error::from_string_literal("The uBlock Origin dashboard did not confirm the test filters.");
    options->on_title_change = nullptr;
    // Finish unloading the dashboard before closing its renderer. The
    // options page can still be waiting for extension API replies.
    bool unloaded = false;
    options->on_load_finish = [&](auto const& url) { unloaded = url == URL::about_blank(); };
    options->load_from_browser_ui(URL::about_blank());
    loop.spin_until([&] { return expired || unloaded; });
    options->on_load_finish = nullptr;
    if (!unloaded)
        return Error::from_string_literal("The uBlock Origin dashboard did not close.");
    warnln("uBlock Origin saved the fixture rules");
    return { };
}

bool loopback_only()
{
    ifaddrs* interfaces = nullptr;
    if (getifaddrs(&interfaces) < 0)
        return false;
    bool local = false;
    for (auto* entry = interfaces; entry; entry = entry->ifa_next) {
        if (!(entry->ifa_flags & IFF_LOOPBACK)) {
            local = false;
            break;
        }
        local |= (entry->ifa_flags & IFF_UP) != 0;
    }
    freeifaddrs(interfaces);
    return local;
}

struct PopupFrame {
    Gfx::Bitmap const& bitmap;
    Gfx::IntSize extent;
    Gfx::IntRect& displayed;
};

bool paint(WebView::HeadlessWebView const& view, FILE* output, u32 view_id = 0, Optional<PopupFrame> popup = {})
{
    return visit_frame(view, [&](auto const& image, int width, int height) {
        if (view_id && fwrite(&view_id, sizeof(view_id), 1, output) != 1)
            return false;
        u32 dimensions[] = { static_cast<u32>(width), static_cast<u32>(height) };
        if (fwrite("MLW1", 1, 4, output) != 4 || fwrite(dimensions, sizeof(u32), 2, output) != 2)
            return false;
        // The native toolbar popup has its own bounds and stride. Paint
        // only its displayed area, clipped to the top right of the page.
        if (popup.has_value()) {
            auto span = min(width, popup->extent.width());
            popup->displayed = { width - span, 0, span, min(height, popup->extent.height()) };
        }
        for (int y = 0; y < height; ++y) {
            size_t prefix = popup.has_value() && y < popup->displayed.height() ? popup->displayed.x() : width;
            size_t suffix = static_cast<size_t>(width) - prefix;
            if (prefix && fwrite(image.scanline(y), 4, prefix, output) != prefix)
                return false;
            if (suffix && fwrite(popup->bitmap.scanline(y), 4, suffix, output) != suffix)
                return false;
        }
        return fflush(output) == 0;
    });
}

int run_commands(Core::EventLoop& loop, int input, auto dispatch)
{
    // Match mellow_surface::MAX_PACKET even for rejected input.
    char line[96 * 1024] { };
    size_t written = 0;
    auto listener = Core::Notifier::construct(input, Core::Notifier::Type::Read);
    listener->on_activation = [&] {
        char buffer[2048];
        auto count = read(input, buffer, sizeof(buffer));
        if (count < 0 && errno == EINTR)
            return;
        if (count <= 0) {
            loop.quit(count == 0 ? 0 : 5);
            return;
        }
        for (ssize_t i = 0; i < count; ++i) {
            if (buffer[i] == '\n') {
                StringView command { line, written };
                if (!dispatch(command)) {
                    loop.quit(6);
                    return;
                }
                if (loop.was_exit_requested())
                    return;
                written = 0;
            } else if (written == sizeof(line)) {
                loop.quit(6);
                return;
            } else {
                line[written++] = buffer[i];
            }
        }
    };
    return loop.exec();
}

}

#ifdef MELLOW_LADYBIRD_LINKED
#include "profiles.h"
#endif

ErrorOr<int> ladybird_main(Main::Arguments)
{
    // A final paint may race the shell retiring its reply reader. Let
    // fwrite fail normally so the saved profile still flushes on exit.
    TRY(Core::System::signal(SIGPIPE, SIG_IGN));
    auto address = Core::Environment::get("MELLOW_PROBE"sv);
    auto mode = Core::Environment::get("MELLOW_MODE"sv);
#ifdef MELLOW_PRIOR_UBLOCK
    if (mode != "ladybird-profile-2"sv || !Core::Environment::get("MELLOW_FILTER"sv).has_value())
        return 2;
#endif
    bool linked = false;
#ifdef MELLOW_LADYBIRD_LINKED
    if (mode == "ladybird-profile-2"sv)
        return run_profile_probe();
    linked = mode == "ladybird-compare-1"sv;
#endif
    if (!address.has_value() || (mode != "ladybird-probe-1"sv && !linked) || !loopback_only())
        return 2;
    auto url = URL::Parser::basic_parse(*address);
    if (!url.has_value() || url->scheme() != "http"sv || url->serialized_host() != "127.0.0.1"sv
        || !url->username().is_empty() || !url->password().is_empty() || !url->port().has_value()
        || url->query().has_value() || url->fragment().has_value() || !url->serialize_path().starts_with("/case/"sv)
        || (linked && url->serialize_path() != "/case/compare"sv) || url->serialize() != *address)
        return 2;
    auto input = fcntl(STDIN_FILENO, F_DUPFD_CLOEXEC, 3);
    auto output = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
    if (input < 0 || output < 0 || !freopen("/dev/null", "r", stdin) || dup2(STDERR_FILENO, STDOUT_FILENO) < 0)
        return 2;
    auto* stream = fdopen(output, "w");
    if (!stream)
        return 2;
    Core::EventLoop loop;
    StringView arguments[] = { "mellow-ladybird"sv, "--temporary-profile"sv };
    auto app = TRY(ProbeApp::create({ .strings = arguments }));
    auto& settings = WebView::Application::settings();
    settings.set_background_networking_enabled(false);
    if (settings.automatic_filter_list_updates_allowed())
        return 7;
    auto filter = Core::Environment::get("MELLOW_FILTER"sv);
    bool extension = filter == "ublock"sv;
    bool filtering = filter == "native"sv;
    if ((linked && !extension) || (!extension && !filtering && filter != "off"sv))
        return 7;
    settings.set_content_blocker_enabled(filtering);
    if (filtering && (!install_test_rules(settings) || !app->content_blocking_enabled()))
        return 7;
    auto theme = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
    if (extension)
        TRY(configure_ublock(*app, loop, theme.string(), linked ? FixtureRules::ReadOnly : FixtureRules::Install));
#ifdef MELLOW_LADYBIRD_LINKED
    ExtensionGuard blocker;
    if (extension && !blocker.start())
        return 7;
    bool ready = false;
#endif
    auto page = TRY(WebView::HeadlessWebView::try_create(TRY(Gfx::load_system_theme(theme.string())), { 480, 760 }, extension ? WebView::IsPrivate::No : WebView::IsPrivate::Yes));
    page->set_presents_from_cpu_memory(true);
    page->on_new_web_view = nullptr;
    page->on_web_content_crashed = [&](auto) { loop.quit(3); };
    page->on_ready_to_paint = [&] {
        if (!paint(*page, stream))
            loop.quit(4);
    };
    Controls controls { *page };
#ifdef MELLOW_LADYBIRD_LINKED
    if (linked) {
        controls.linked_output = stream;
        page->set_page_mute_state(Web::HTML::MuteState::Muted);
        page->on_load_finish = [&](auto const& loaded) {
            if (loaded == *url && !ready) {
                ready = Comparison::loaded(stream, loaded);
                if (!ready)
                    loop.quit(4);
            }
        };
        page->on_title_change = [&](auto const& value) {
            if (ready && !Comparison::title(stream, page->url(), value))
                loop.quit(4);
        };
        page->on_url_change = [&](auto const& next) {
            if (ready && (!next.equals(*url, URL::ExcludeFragment::Yes) || !Comparison::address(stream, next, true)))
                loop.quit(8);
        };
    }
#endif
    page->load_from_browser_ui(*url);
    return run_commands(loop, input, [&](StringView command) {
        if (command == "\"Close\""sv) {
            loop.quit(0);
            return true;
        }
        return controls.handle(command);
    });
}
