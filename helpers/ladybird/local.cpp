// Check the native LibWebView embedding without test servers, installed
// extensions, a Mellow profile, an external URL or even standard input.
#include "view.h"
#include <AK/LexicalPath.h>
#include <LibCore/ElapsedTimer.h>
#include <LibCore/Timer.h>
#include <LibGfx/SystemTheme.h>
#include <LibMain/Main.h>
#include <LibWebView/Settings.h>
#include <LibWebView/Utilities.h>

namespace {

constexpr auto document = R"HTML(<!doctype html>
<meta charset=utf-8>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<style>
body { margin: 0; height: 1600px; background: #e7ebed }
button { position: absolute; left: 144px; top: 80px; width: 104px; height: 56px;
         padding: 0; border: 0; appearance: none; background: #1c4d72 }
input { position: absolute; top: 10px; left: 10px; width: 60px }
i { position: fixed; top: 0; right: 0; width: 64px; height: 48px; background: #418c76 }
@media (min-resolution: 2dppx) and (max-width: 310px) { i { background: #b94168 } }
</style>
<input><button></button><i></i>
<script>
const field = document.querySelector('input'), button = document.querySelector('button');
let clicks = 0;
button.onclick = () => {
  button.style.background = ++clicks === 1 ? '#167251' : '#834e2b';
  field.focus();
};
field.oninput = () => { if (field.value === 'a') button.style.background = '#4f27bc'; };
onscroll = () => { if (scrollY > 72) document.body.style.background = '#2c7896'; };
</script>)HTML"sv;

enum class Step { First, Click, Key, Dense, SecondClick, Normal, Wheel, Done };

struct Check {
    Controls controls;
    Core::ElapsedTimer clock;
    Step step { Step::First };
    JsonObject times;

    bool frame(Gfx::Bitmap const& image, int width, int height)
    {
        auto color = [&](int x, int y) { return image.get_pixel(x, y).value() & 0xffffffu; };
        auto regular = width == 600 && height == 440;
        auto button = regular ? color(186, 98) : 0;
        auto dense = regular ? color(372, 196) : 0;
        auto indicator = regular ? color(555, 22) : 0;
        auto advance = [&](StringView name, Step next) {
            times.set(name, clock.elapsed_milliseconds());
            clock.start();
            step = next;
        };
        auto click = [&] {
            return controls.handle(R"({"Input":{"Motion":[186,98]}})"sv)
                && controls.handle(R"({"Input":{"Button":[272,true]}})"sv)
                && controls.handle(R"({"Input":{"Button":[272,false]}})"sv);
        };
        switch (step) {
        case Step::First:
            if (width != 480 || height != 300 || color(186, 98) != 0x1c4d72)
                return true;
            advance("paint_ms"sv, Step::Click);
            return click();
        case Step::Click:
            if (width != 480 || height != 300 || color(186, 98) != 0x167251)
                return true;
            advance("click_ms"sv, Step::Key);
            return controls.handle(R"({"Input":{"Key":[30,true]}})"sv)
                && controls.handle(R"({"Input":{"Key":[30,false]}})"sv);
        case Step::Key:
            if (width != 480 || height != 300 || color(186, 98) != 0x4f27bc)
                return true;
            advance("key_ms"sv, Step::Dense);
            return controls.handle(R"({"Input":{"Resize":{"width":300,"height":220,"scale":2048}}})"sv);
        case Step::Dense:
            if (dense != 0x4f27bc || indicator != 0xb94168)
                return true;
            advance("scale_up_ms"sv, Step::SecondClick);
            return click();
        case Step::SecondClick:
            if (dense != 0x834e2b || indicator != 0xb94168)
                return true;
            advance("dense_click_ms"sv, Step::Normal);
            // Change only density, keeping the backing buffer dimensions.
            return controls.handle(R"({"Input":{"Resize":{"width":600,"height":440,"scale":1024}}})"sv);
        case Step::Normal:
            if (button != 0x834e2b || indicator != 0x418c76)
                return true;
            advance("scale_down_ms"sv, Step::Wheel);
            return controls.handle(R"({"Input":{"Motion":[186,98]}})"sv)
                && controls.handle(R"({"Input":{"Scroll":[0,180]}})"sv);
        case Step::Wheel:
            if (button != 0x2c7896 || indicator != 0x418c76)
                return true;
            advance("wheel_ms"sv, Step::Done);
            Core::EventLoop::current().quit(0);
            return true;
        case Step::Done:
            return true;
        }
        VERIFY_NOT_REACHED();
    }
};

}

ErrorOr<int> ladybird_main(Main::Arguments supplied)
{
    if (supplied.strings.size() != 1)
        return 2;
    auto clock = Core::ElapsedTimer::start_new(Core::TimerType::Precise);
    Core::EventLoop loop;
    StringView arguments[] = { "mellow-ladybird-check"sv, "--temporary-profile"sv, "--disable-content-blocker"sv };
    auto app = TRY(ProbeApp::create({ .strings = arguments }));
    auto& settings = WebView::Application::settings();
    settings.set_background_networking_enabled(false);
    if (!app->profile().is_temporary() || settings.automatic_filter_list_updates_allowed() || settings.background_networking_enabled())
        return 7;
    auto theme = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
    auto page = TRY(WebView::HeadlessWebView::try_create(TRY(Gfx::load_system_theme(theme.string())), { 480, 300 }, WebView::IsPrivate::Yes));
    Check check { .controls = { *page }, .clock = clock, .times = {} };
    page->set_presents_from_cpu_memory(true);
    page->on_new_web_view = nullptr;
    page->on_web_content_crashed = [&](auto) { loop.quit(3); };
    page->on_ready_to_paint = [&] {
        if (!visit_frame(*page, [&](auto const& image, int w, int h) { return check.frame(image, w, h); }))
            loop.quit(4);
    };
    auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(30), [&] { loop.quit(5); });
    deadline->start();
    page->load_html(document);
    auto result = loop.exec();
    page->on_ready_to_paint = nullptr;
    if (result != 0 || check.step != Step::Done) {
        warnln("Ladybird check stopped at step {} ({})", static_cast<int>(check.step), result);
        return result ? result : 6;
    }
    outln("MLB1 {}", check.times.serialized());
    return 0;
}
