// An out-of-process LibWebView experiment. Only the Mellow engine test
// runs this binary, inside a network namespace containing just loopback.
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/LexicalPath.h>
#include <LibCore/Environment.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Notifier.h>
#include <LibCore/Timer.h>
#include <LibGfx/SharedImageBuffer.h>
#include <LibGfx/SystemTheme.h>
#include <LibMain/Main.h>
#include <LibURL/Parser.h>
#include <LibWebView/Application.h>
#include <LibWebView/Extension.h>
#include <LibWebView/HeadlessWebView.h>
#include <LibWebView/Settings.h>
#include <LibWebView/Utilities.h>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <fcntl.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <unistd.h>

namespace {

class ProbeApp final : public WebView::Application {
    WEB_VIEW_APPLICATION(ProbeApp)

    void create_platform_options(WebView::BrowserOptions& options, WebView::RequestServerOptions&, WebView::WebContentOptions&) override
    {
        options.headless_mode = WebView::HeadlessMode::Manual;
        options.disable_sql_database = WebView::DisableSQLDatabase::Yes;
    }
    Core::EventLoop& create_platform_event_loop() override { return Core::EventLoop::current(); }
    bool should_coordinate_browser_process() const override { return false; }
};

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

// Uses a fresh temporary profile. The launcher mounts only the
// checksum-verified Mozilla package and the synthetic test site.
ErrorOr<void> configure_ublock(ProbeApp& app, Core::EventLoop& loop, StringView theme)
{
    auto result = app.load_extension("/mellow-fixture/ublock.xpi"sv);
    if (result.is_error()) {
        warnln("uBlock Origin: {}", result.error());
        return Error::from_string_literal("Ladybird could not load the expected uBlock Origin package.");
    }
    auto addon = result.release_value();
    warnln("{} {} (MV{})", addon->id(), addon->version(), addon->manifest_version());
    if (addon->id() != "uBlock0@raymondhill.net"sv || addon->version() != "1.78.2"sv || addon->manifest_version() != 2)
        return Error::from_string_literal("Ladybird could not load the expected uBlock Origin package.");
    bool expired = false;
    auto limit = Core::Timer::create_single_shot(AK::Duration::from_seconds(12), [&] { expired = true; });
    limit->start();
    loop.spin_until([&] { return expired || addon->has_web_request_listeners("onBeforeRequest"sv); });
    if (expired)
        return Error::from_string_literal("uBlock Origin did not start listening for requests.");
    warnln("uBlock Origin registered its request listener");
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
            const rules = '/ads/*$script,xmlhttprequest,domain=127.0.0.1\n127.0.0.1##.ad-banner\n127.0.0.1##+js(set-constant, mellowFilterMarker, true)\n';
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
    options->on_load_finish = nullptr;
    warnln("uBlock Origin saved the fixture rules");
    return {};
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

// The protocol always carries opaque BGRA rows, even when the compositor
// supplies a larger backing allocation or a stride with padding.
bool paint(WebView::HeadlessWebView const& view, FILE* output)
{
    auto frame = view.backing_stores().displayed_frame();
    if (!frame.has_value() || !frame->shared_image_buffer)
        return true;
    auto image = frame->shared_image_buffer->bitmap_if_present();
    int width = frame->size.width();
    int height = frame->size.height();
    if (!image || image->format() != Gfx::BitmapFormat::BGRA8888 || width < 160 || width > 4096 || height < 120 || height > 2560 || width > image->width() || height > image->height())
        return false;
    u32 dimensions[] = { static_cast<u32>(width), static_cast<u32>(height) };
    if (fwrite("MLW1", 1, 4, output) != 4 || fwrite(dimensions, sizeof(u32), 2, output) != 2)
        return false;
    for (int y = 0; y < height; ++y) {
        if (fwrite(image->scanline(y), 4, width, output) != static_cast<size_t>(width))
            return false;
    }
    return fflush(output) == 0;
}

struct Controls {
    WebView::HeadlessWebView& view;
    Web::DevicePixelPoint position {};
    Web::UIEvents::MouseButton buttons { Web::UIEvents::MouseButton::None };

    bool handle(StringView line)
    {
        auto decoded = JsonValue::from_string(line);
        if (decoded.is_error() || !decoded.value().is_object())
            return false;
        auto event = decoded.value().as_object().get_object("Input"sv);
        if (!event.has_value())
            return false;
        if (auto resize = event->get_object("Resize"sv); resize.has_value()) {
            auto width = resize->get_i32("width"sv).value_or(0);
            auto height = resize->get_i32("height"sv).value_or(0);
            if (width < 160 || width > 4096 || height < 120 || height > 2560 || resize->get_i32("scale"sv).value_or(1024) != 1024)
                return false;
            view.reset_viewport_size({ width, height });
            return true;
        }
        if (auto key = event->get_array("Key"sv); key.has_value()) {
            // The common engine fixture types "a" using its evdev code.
            if (key->size() != 2 || key->at(0).get_int() != 30 || !key->at(1).is_bool())
                return false;
            using Key = Web::KeyEvent;
            bool down = key->at(1).as_bool();
            view.enqueue_input_event(Key {
                .type = down ? Key::Type::KeyDown : Key::Type::KeyUp,
                .key = Web::UIEvents::KeyCode::Key_A,
                .code_point = 'a',
                .should_insert_text = down,
            });
            return true;
        }
        using Mouse = Web::MouseEvent;
        using Button = Web::UIEvents::MouseButton;
        Mouse mouse { .type = Mouse::Type::MouseMove, .position = position, .screen_position = position };
        if (auto button = event->get_array("Button"sv); button.has_value()) {
            if (button->size() != 2 || button->at(0).get_int() != 0x110 || !button->at(1).is_bool())
                return false;
            bool down = button->at(1).as_bool();
            mouse.type = down ? Mouse::Type::MouseDown : Mouse::Type::MouseUp;
            mouse.button = Button::Primary;
            mouse.click_count = 1;
            buttons = down ? Button::Primary : Button::None;
        } else {
            bool motion = event->has_array("Motion"sv);
            auto values = event->get_array(motion ? "Motion"sv : "Scroll"sv);
            if (!values.has_value() || values->size() != 2)
                return false;
            auto x = values->at(0).get_double_with_precision_loss();
            auto y = values->at(1).get_double_with_precision_loss();
            if (!x.has_value() || !y.has_value() || !std::isfinite(*x) || !std::isfinite(*y) || std::abs(*x) > 32768 || std::abs(*y) > 32768)
                return false;
            if (motion) {
                position = { static_cast<int>(*x), static_cast<int>(*y) };
                mouse.position = mouse.screen_position = position;
            } else {
                mouse.type = Mouse::Type::MouseWheel;
                mouse.wheel_delta_x = *x;
                mouse.wheel_delta_y = *y;
            }
        }
        mouse.buttons = buttons;
        view.enqueue_input_event(move(mouse));
        return true;
    }
};

}

ErrorOr<int> ladybird_main(Main::Arguments)
{
    auto address = Core::Environment::get("MELLOW_PROBE"sv);
    if (!address.has_value() || Core::Environment::get("MELLOW_MODE"sv) != "ladybird-probe-1"sv || !loopback_only())
        return 2;
    auto url = URL::Parser::basic_parse(*address);
    if (!url.has_value() || url->scheme() != "http"sv || url->serialized_host() != "127.0.0.1"sv
        || !url->username().is_empty() || !url->password().is_empty() || !url->port().has_value()
        || url->query().has_value() || url->fragment().has_value() || !url->serialize_path().starts_with("/case/"sv)
        || url->serialize() != *address)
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
    if (!extension && !filtering && filter != "off"sv)
        return 7;
    settings.set_content_blocker_enabled(filtering);
    if (filtering && (!install_test_rules(settings) || !app->content_blocking_enabled()))
        return 7;
    auto theme = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
    if (extension)
        TRY(configure_ublock(*app, loop, theme.string()));
    auto page = TRY(WebView::HeadlessWebView::try_create(TRY(Gfx::load_system_theme(theme.string())), { 480, 760 }, extension ? WebView::IsPrivate::No : WebView::IsPrivate::Yes));
    page->set_presents_from_cpu_memory(true);
    page->on_new_web_view = nullptr;
    page->on_web_content_crashed = [&](auto) { loop.quit(3); };
    page->on_ready_to_paint = [&] {
        if (!paint(*page, stream))
            loop.quit(4);
    };
    Controls controls { *page };
    char line[1024] {};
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
                if (command == "\"Close\""sv) {
                    loop.quit(0);
                    return;
                }
                if (!controls.handle(command)) {
                    loop.quit(6);
                    return;
                }
                written = 0;
            } else if (written == sizeof(line)) {
                loop.quit(6);
                return;
            } else {
                line[written++] = buffer[i];
            }
        }
    };
    page->load_from_browser_ui(*url);
    return loop.exec();
}
