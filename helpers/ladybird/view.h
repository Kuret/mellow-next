#pragma once

#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <LibCore/Environment.h>
#include <LibCore/EventLoop.h>
#include <LibGfx/SharedImageBuffer.h>
#include <LibWebView/Application.h>
#include <LibWebView/HeadlessWebView.h>
#include <cerrno>
#include <cmath>
#include <cstdio>
#ifdef MELLOW_LADYBIRD_LINKED
#include "comparison.h"
#    ifndef MELLOW_LADYBIRD_GUIDE
#        include "site_input.h"
#    endif
#endif

namespace {

class ProbeApp final : public WebView::Application {
    WEB_VIEW_APPLICATION(ProbeApp)

#ifdef LADYBIRD_BINARY_PATH
    ProbeApp()
        : WebView::Application(LADYBIRD_BINARY_PATH)
    {
    }
#endif

    void create_platform_options(WebView::BrowserOptions& options, WebView::RequestServerOptions&, WebView::WebContentOptions&) override
    {
        // A saved store has an exclusive writer lease. LibWebView keeps
        // IndexedDB and service workers in RAM in potentially shared
        // headless profiles, even when backing cookies with SQLite.
        if (owns_profile()) {
            options.disable_sql_database = WebView::DisableSQLDatabase::No;
            return;
        }
        // Upstream's headless mode sends AudioServer output to a null sink.
        // The isolated sound test still uses a headless view, but allows the
        // sandboxed AudioServer to reach the private test mixer.
        if (!audio_test())
            options.headless_mode = WebView::HeadlessMode::Manual;
        options.disable_sql_database = WebView::DisableSQLDatabase::Yes;
    }
    Core::EventLoop& create_platform_event_loop() override { return Core::EventLoop::current(); }
    static bool owns_profile()
    {
#if defined(MELLOW_LADYBIRD_LINKED) && !defined(MELLOW_LADYBIRD_GUIDE)
        return Core::Environment::get("MELLOW_MODE"sv) == "ladybird-profile-2"sv
            && Core::Environment::get("MELLOW_SITES"sv).has_value();
#else
        return false;
#endif
    }
    bool should_coordinate_browser_process() const override { return owns_profile(); }

    // Never let LibWebView choose a destination without a prompt. Only
    // the offline profile test accepts an explicit response handoff.
#ifdef MELLOW_LADYBIRD_LINKED
    ErrorOr<ByteString> default_download_directory() const override { return Error::from_errno(ECANCELED); }
#elif defined(MELLOW_LADYBIRD_ALPHA)
    ErrorOr<LexicalPath> default_path_for_downloaded_file(ByteString const&) const override { return Error::from_errno(ECANCELED); }
#endif
    void resolve_external_url_handler(URL::URL const&, WebView::ExternalURLHandlerCallback callback) const override { callback(nullptr); }
    // A headless diagnostic can include the entire external address.
    void display_error_dialog(StringView) const override
    {
        warnln("Ladybird reported an error. Details were hidden because they may include a URL.");
    }

#ifdef MELLOW_LADYBIRD_LINKED
#    ifdef USE_VULKAN_DMABUF_IMAGES
    Vector<u64> platform_presentation_drm_format_modifiers() const override
    {
        if (Core::Environment::get("MELLOW_DMABUF"sv) == "2"sv)
            return { 0ull };
        return {};
    }
#    endif
    bool m_place_tabs { false };
    bool ui_places_tabs_in_windows() const override { return m_place_tabs; }

    Optional<WebView::ViewImplementation&> open_blank_new_tab(Web::HTML::ActivateTab active, WebView::ViewImplementation const* source, MayBePrivate) const override
    {
        if (!m_place_tabs || !open_tool || active != Web::HTML::ActivateTab::Yes
            || !source || source->is_private() != WebView::IsPrivate::No)
            return {};
        return open_tool(*source);
    }

public:
    Function<Optional<WebView::ViewImplementation&>(WebView::ViewImplementation const&)> open_tool;
    void begin_extension_window() { m_place_tabs = true; }
#else
public:
#endif
    static bool audio_test()
    {
#if defined(MELLOW_LADYBIRD_LINKED) && !defined(MELLOW_LADYBIRD_GUIDE)
        return Core::Environment::get("MELLOW_MODE"sv) == "ladybird-profile-2"sv
            && Core::Environment::get("MELLOW_LADYBIRD_SOUND_TEST"sv) == "1"sv
            && Core::Environment::get("PULSE_SERVER"sv) == "unix:/run/sound/pulse/native"sv
            && !Core::Environment::get("MELLOW_FILTER"sv).has_value() && !owns_profile();
#else
        return false;
#endif
    }
};

// The host uses logical pixels and a 10-bit fractional scale. Keep page
// zoom independent from the display and round the backing extent up.
struct Viewport {
    Web::DevicePixelSize pixels;
    double density;

    static Optional<Viewport> parse(JsonObject const& size)
    {
        auto width = size.get_i32("width"sv).value_or(0);
        auto height = size.get_i32("height"sv).value_or(0);
        auto scale = size.get_i32("scale"sv).value_or(1024);
        if (width < 160 || width > 4096 || height < 120 || height > 2560 || scale < 1024 || scale > 4096)
            return {};
        auto physical = [scale](int length) { return (length * scale + 1023) / 1024; };
        if (physical(width) > 4096 || physical(height) > 2560)
            return {};
        return Viewport { { physical(width), physical(height) }, scale / 1024. };
    }

    void apply(WebView::HeadlessWebView& view) const
    {
        if (density != view.device_pixel_ratio())
            view.set_device_pixel_ratio_for_testing(view.page(), density);
        view.reset_viewport_size(pixels);
    }
};

// The protocol always carries opaque BGRA rows, even when the compositor
// supplies a larger backing allocation or a stride with padding.
bool visit_frame(WebView::ViewImplementation const& view, auto visit, Gfx::IntSize minimum = { 160, 120 })
{
    auto frame = view.backing_stores().displayed_frame();
    if (!frame.has_value() || !frame->shared_image_buffer)
        return true;
    // A monitor change can leave both physical dimensions unchanged.
    if (frame->device_pixel_ratio != view.device_pixel_ratio())
        return true;
    auto image = frame->shared_image_buffer->bitmap_if_present();
    int width = frame->size.width();
    int height = frame->size.height();
    if (!image || image->format() != Gfx::BitmapFormat::BGRA8888 || width < minimum.width() || width > 4096 || height < minimum.height() || height > 2560 || width > image->width() || height > image->height())
        return false;
    return visit(*image, width, height);
}

struct Pointer {
    Web::DevicePixelPoint position { };
    Web::UIEvents::MouseButton buttons { Web::UIEvents::MouseButton::None };

    bool press(WebView::ViewImplementation& view, bool down)
    {
        using Mouse = Web::MouseEvent;
        using Button = Web::UIEvents::MouseButton;
        buttons = down ? Button::Primary : Button::None;
        view.enqueue_input_event(Mouse {
            .type = down ? Mouse::Type::MouseDown : Mouse::Type::MouseUp,
            .position = position,
            .screen_position = position,
            .button = Button::Primary,
            .buttons = buttons,
            .click_count = 1,
        });
        return true;
    }

    void leave(WebView::ViewImplementation& view)
    {
        using Mouse = Web::MouseEvent;
        view.enqueue_input_event(Mouse { .type = Mouse::Type::MouseLeave, .position = position, .screen_position = position });
    }

    bool input(WebView::ViewImplementation& view, JsonObject const& event, double scale, int left = 0)
    {
        using Mouse = Web::MouseEvent;
        Mouse mouse { .type = Mouse::Type::MouseMove, .position = position, .screen_position = position };
        if (auto button = event.get_array("Button"sv); button.has_value()) {
            if (button->size() != 2 || button->at(0).get_int() != 0x110 || !button->at(1).is_bool())
                return false;
            return press(view, button->at(1).as_bool());
        } else {
            bool motion = event.has_array("Motion"sv);
            auto values = event.get_array(motion ? "Motion"sv : "Scroll"sv);
            if (!values.has_value() || values->size() != 2)
                return false;
            auto x = values->at(0).get_double_with_precision_loss();
            auto y = values->at(1).get_double_with_precision_loss();
            if (!x.has_value() || !y.has_value() || !std::isfinite(*x) || !std::isfinite(*y) || std::abs(*x) > 32768 || std::abs(*y) > 32768)
                return false;
            if (motion) {
                position = { static_cast<int>(std::round(*x * scale)) - left, static_cast<int>(std::round(*y * scale)) };
                mouse.position = mouse.screen_position = position;
            } else {
                mouse.type = Mouse::Type::MouseWheel;
                // Like the Qt front end, supply wheel deltas in logical pixels.
                mouse.wheel_delta_x = *x;
                mouse.wheel_delta_y = *y;
            }
        }
        mouse.buttons = buttons;
        view.enqueue_input_event(move(mouse));
        return true;
    }
};

struct Controls {
    WebView::HeadlessWebView& view;
    Pointer pointer {};
    Optional<double> painted_zoom {};

    void on_paint(Function<void()> paint)
    {
        view.on_load_start = [this] { painted_zoom.clear(); };
        view.on_ready_to_paint = [this, paint = move(paint)] {
            painted_zoom = view.zoom_level();
            paint();
        };
    }

    // Ladybird can skip a paint when two quick changes cancel each
    // other. Only repeat a frame that matches the final viewport.
    void repeat_if_current()
    {
        if (painted_zoom != view.zoom_level())
            return;
        WebView::ViewImplementation& current = view;
        auto frame = view.backing_stores().displayed_frame();
        if (frame.has_value() && frame->size == current.viewport_size().to_type<int>()
            && frame->device_pixel_ratio == view.device_pixel_ratio() && view.on_ready_to_paint)
            view.on_ready_to_paint();
    }

    void set_zoom(u32 percent)
    {
        view.set_zoom(percent / 100.);
        repeat_if_current();
    }

    bool press(bool down) { return pointer.press(view, down); }
#ifdef MELLOW_LADYBIRD_LINKED
    void leave() { pointer.leave(view); }
    FILE* linked_output { nullptr };
#    ifndef MELLOW_LADYBIRD_GUIDE
    Optional<SiteInput> editor {};
#    endif

    bool web(JsonObject const& command)
    {
        if (auto compare = command.get_object("Compare"sv); compare.has_value())
            return Comparison::inspect(view, linked_output, *compare);
        if (auto key = command.get_object("Key"sv); key.has_value())
            return Comparison::navigate(view, *key) || Comparison::emit(linked_output, "Refused"sv, JsonValue { });
        if (auto click = command.get_object("Click"sv); click.has_value()) {
            auto down = click->get_bool("down"sv);
            if (!down.has_value() || click->get_string("button"sv) != "Left"sv)
                return Comparison::emit(linked_output, "Refused"sv, JsonValue { });
            return press(*down);
        }
        if (auto focus = command.get_bool("Focus"sv); focus.has_value()) {
            view.set_has_system_focus(*focus);
            return true;
        }
        if (auto zoom = command.get_u32("Zoom"sv); zoom.has_value() && *zoom >= 50 && *zoom <= 200) {
            set_zoom(*zoom);
            return true;
        }
        // Keep the experiment muted. No clipboard, page chooser or
        // navigation API is available in this mode.
        if (command.get_bool("Mute"sv).has_value())
            return true;
        return Comparison::emit(linked_output, "Refused"sv, JsonValue { });
    }
#endif

    bool handle(StringView line)
    {
        auto decoded = JsonValue::from_string(line);
        if (decoded.is_error() || !decoded.value().is_object())
            return false;
        auto const& command = decoded.value().as_object();
#ifdef MELLOW_LADYBIRD_LINKED
        if (linked_output) {
#    ifndef MELLOW_LADYBIRD_GUIDE
            if (editor.has_value()) {
                auto handled = editor->handle(command);
                if (handled.has_value())
                    return *handled;
            }
#    endif
            if (auto pulse = command.get_object("Pulse"sv); pulse.has_value())
                return Comparison::pulse(view, linked_output, *pulse);
            if (auto event = command.get_object("Web"sv); event.has_value())
                return web(*event);
            if (command.get_string("Web"sv) == "Leave"sv) {
                leave();
                return true;
            }
            if (command.has_string("Web"sv))
                return Comparison::emit(linked_output, "Refused"sv, JsonValue { });
        }
#endif
        return input(command);
    }

    bool input(JsonObject const& command)
    {
        auto event = command.get_object("Input"sv);
        if (!event.has_value())
            return false;
        if (auto resize = event->get_object("Resize"sv); resize.has_value()) {
            auto viewport = Viewport::parse(*resize);
            if (!viewport.has_value())
                return false;
            viewport->apply(view);
            repeat_if_current();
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
        return pointer.input(view, *event, view.device_pixel_ratio());
    }
};

}
