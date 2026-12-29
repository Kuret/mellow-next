// Show the compiled trail guide alongside Mellow's other engines. The
// loopback port identifies their copy in the UI. Ladybird never visits it.
#include <AK/LexicalPath.h>
#include <AK/StringBuilder.h>
#include <LibCore/System.h>
#include <LibGfx/SystemTheme.h>
#include <LibMain/Main.h>
#include <LibURL/Parser.h>
#include <LibWebView/Settings.h>
#include <LibWebView/Utilities.h>
#include <csignal>
#include <fcntl.h>
#include <mellow_guide.h>

#include "pipe.h"

namespace {

#if defined(AK_OS_WINDOWS)
int binary_pipe(FILE* channel)
{
    auto fd = _dup(_fileno(channel));
    if (fd < 0)
        return -1;
    auto handle = reinterpret_cast<HANDLE>(_get_osfhandle(fd));
    if (GetFileType(handle) != FILE_TYPE_PIPE || !SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) || _setmode(fd, _O_BINARY) < 0)
        return -1;
    return fd;
}
#endif

}

ErrorOr<int> ladybird_main(Main::Arguments supplied)
{
    auto port = Core::Environment::get("MELLOW_GUIDE_PORT"sv).value_or(""sv).to_number<u16>();
    if (supplied.strings.size() != 1 || Core::Environment::get("MELLOW_MODE"sv) != "ladybird-guide-1"sv || !port.value_or(0))
        return 2;
    auto label = URL::Parser::basic_parse(TRY(String::formatted("http://127.0.0.1:{}/case/guide", *port)));
    if (!label.has_value() || label->port() != port)
        return 2;

#if defined(AK_OS_WINDOWS)
    auto input = binary_pipe(stdin);
    auto output = binary_pipe(stdout);
    FILE* redirected = nullptr;
    if (input < 0 || output < 0 || freopen_s(&redirected, "NUL", "r", stdin) || freopen_s(&redirected, "NUL", "w", stdout))
        return 2;
    auto* stream = _fdopen(output, "wb");
#else
    TRY(Core::System::signal(SIGPIPE, SIG_IGN));
    auto input = fcntl(STDIN_FILENO, F_DUPFD_CLOEXEC, 3);
    auto output = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
    if (input < 0 || output < 0 || !freopen("/dev/null", "r", stdin) || !freopen("/dev/null", "w", stdout))
        return 2;
    auto* stream = fdopen(output, "wb");
#endif
    if (!stream)
        return 2;

    Core::EventLoop loop;
    StringView arguments[] = { "mellow-ladybird-guide"sv, "--temporary-profile"sv, "--disable-content-blocker"sv };
    auto app = TRY(ProbeApp::create({ .strings = arguments }));
    auto& settings = WebView::Application::settings();
    settings.set_background_networking_enabled(false);
    if (!app->profile().is_temporary() || settings.background_networking_enabled() || settings.automatic_filter_list_updates_allowed())
        return 7;
    auto theme = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
    auto page = TRY(WebView::HeadlessWebView::try_create(TRY(Gfx::load_system_theme(theme.string())), { 480, 760 }, WebView::IsPrivate::Yes));
    page->set_presents_from_cpu_memory(true);
    page->set_page_mute_state(Web::HTML::MuteState::Muted);
    page->on_new_web_view = nullptr;
    page->on_web_content_crashed = [&](auto) { loop.quit(3); };
    page->on_ready_to_paint = [&] {
        if (!paint(*page, stream))
            loop.quit(4);
    };
    bool loaded = false;
    page->on_load_finish = [&](auto const& url) {
        if (url == URL::about_blank() && !loaded)
            return;
        if (loaded || url != URL::about_srcdoc()) {
            loop.quit(8);
            return;
        }
        loaded = Comparison::loaded(stream, *label);
        if (!loaded)
            loop.quit(4);
    };
    page->on_url_change = [&](auto const& url) {
        if (url != URL::about_srcdoc() && (loaded || url != URL::about_blank()))
            loop.quit(8);
    };
    Controls controls { *page };
    controls.linked_output = stream;
    bool verify = Core::Environment::get("MELLOW_GUIDE_VERIFY"sv) == "1"sv;
    if (verify) {
        page->on_title_change = [&](auto const& title) {
            if (!Comparison::title(stream, *label, title))
                loop.quit(4);
        };
    }
    page->load_html(guide_document(verify));
    return run_commands(loop, input, [&](StringView command) {
        if (command == "\"Close\""sv) {
            loop.quit(0);
            return true;
        }
        return controls.handle(command);
    });
}
