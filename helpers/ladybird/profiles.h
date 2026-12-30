#pragma once

#include <AK/HashMap.h>
#include <AK/QuickSort.h>
#include <AK/ScopeGuard.h>
#include <sys/file.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/CookieJar.h>

#include "composition.h"
#include "keyboard.h"
#include "history.h"
#include "ublock.h"
#include "extension_guard.h"
#include "graphics.h"
#include "file_picker.h"
#include "download.h"
#include "accessibility.h"

// A separate executable mode for the offline profile tests. It accepts a
// subset of Mellow's ProfileCommand and writes normal ProfileReply packets.
// The lab gives each process an empty home and mounts no user directories.
namespace {

bool profile_fixture(URL::URL const& url)
{
    if (url.serialized_host() != "127.0.0.1"sv
        || !url.username().is_empty() || !url.password().is_empty() || !url.port().value_or(0)
        || url.fragment().has_value())
        return false;
    auto path = url.serialize_path();
    if (ProbeApp::audio_test())
        return url.scheme() == "http"sv && !url.query().has_value() && (path == "/tone-a"sv || path == "/tone-b"sv);
    if (path == "/field-check"sv)
        return url.scheme() == "https"sv && (!url.query().has_value() || *url.query() == "save"sv);
    if (url.scheme() != "http"sv || url.query().has_value())
        return false;
    return path == "/editor"sv || path == "/corner"sv
        || path == "/write-state"sv || path == "/write-saved"sv || path == "/read-state"sv || path == "/crash-view"sv
        || path == "/dynamic"sv || path == "/picker"sv || path == "/write-filter"sv || path == "/read-filter"sv || path == "/permissions"sv || path == "/observe"sv
        || path == "/screen"sv || path == "/ime"sv || path == "/busy"sv || path == "/animation"sv
        || path == "/cinema"sv || path == "/movie"sv || path == "/lookout"sv || path == "/preedit"sv || path == "/uploads"sv || path == "/files"sv
        || path == "/reader"sv;
}

struct ProfilePane {
    AK_ALLOC_WITH_KMALLOC;

public:
    explicit ProfilePane(NonnullOwnPtr<WebView::HeadlessWebView> owner)
        : view(move(owner))
        , controls { *view }
        , composition(*view)
    {
    }

    Gfx::IntSize bounds;
    bool form { false };
    bool muted { false };
    bool frozen { false };

    void set_output()
    {
        using Mute = Web::HTML::MuteState;
        view->set_page_mute_state(ProbeApp::audio_test() && !muted && !frozen ? Mute::Unmuted : Mute::Muted);
    }

    NonnullOwnPtr<WebView::HeadlessWebView> view;
    Controls controls;
    MarkedText composition;
    Optional<HistoryProbe> history;
    Optional<PickerProbe> picker;
    Optional<DownloadProbe> download;
    Optional<AccessiblePage> reader;
    Optional<ToolbarProbe> toolbar;
};

struct ProfileTest {
    Core::EventLoop& loop;
    FILE* stream;
    FramePublisher& frames;
    HashMap<u32, NonnullOwnPtr<ProfilePane>> panes;
    u32 last_id { 0 };
    u32 selected { 0 };
    bool focused { false };

    // An unplaced headless view is normally the active tab of a separate
    // window. Describe this profile to extensions as one ordered window.
    bool report_tabs()
    {
        if (!WebView::Application::the().ui_places_tabs_in_windows())
            return true;
        auto ids = panes.keys();
        quick_sort(ids);
        if (!panes.contains(selected))
            selected = ids.is_empty() ? 0 : ids.first();

        ExtensionPage* popup = nullptr;
        WebView::WindowReport window;
        window.window_key = 1;
        window.is_focused = focused && selected;
        for (auto key : ids) {
            auto& pane = *panes.get(key).value();
            if (key == selected) {
                window.current_index = window.view_ids.size();
                window.bounds.set_size(pane.bounds);
            }
            if (pane.toolbar.has_value() && (key != selected || !focused) && !pane.toolbar->dismiss(false))
                return false;
            window.view_ids.append(pane.view->view_id());
            if (pane.toolbar.has_value()) {
                if (auto* tool = pane.toolbar->tool()) {
                    if (tool->popup()) {
                        popup = tool;
                        window.is_focused = false;
                    } else {
                        window.current_index = window.view_ids.size();
                        window.view_ids.append(tool->view().view_id());
                    }
                }
            }
        }
        return WebView::ExtensionTabs::window_did_report(window) && (!popup || popup->report());
    }

    Optional<WebView::ViewImplementation&> open_tool(WebView::ViewImplementation const& source)
    {
        if (!focused || !selected)
            return {};
        auto found = panes.find(selected);
        if (found == panes.end() || !found->value->toolbar.has_value())
            return {};
        auto& pane = *found->value;
        if (&source != pane.view.ptr())
            return {};
        auto tab = pane.toolbar->from_popup(pane.bounds);
        if (tab.has_value()) {
            // Finish tabs.create before reporting the placement to the
            // extension. Its continuation can immediately issue a query.
            loop.deferred_invoke([this] {
                if (!report_tabs())
                    loop.quit(4);
            });
        }
        return tab;
    }

    Optional<u64> open_popup(WebView::WindowRequest const& request)
    {
        if (request.kind != WebView::WindowRequest::Kind::OpenWindow || !request.is_popup
            || request.urls.size() != 1 || request.is_private || request.view_id.has_value()
            || !focused || !selected || !panes.contains(selected))
            return {};
        auto& pane = *panes.get(selected).value();
        if (!pane.toolbar.has_value() || !pane.toolbar->from_popup(pane.bounds).has_value())
            return {};
        auto key = pane.toolbar->tool()->open_popup(request.urls.first(), pane.bounds);
        if (!key.has_value() || !report_tabs()) {
            if (!pane.toolbar->dismiss())
                loop.quit(4);
            return {};
        }
        return key;
    }

    bool close(u32 id)
    {
        if (!panes.remove(id))
            return id && id <= last_id;
        u32 closed[] { 0, id };
        return report_tabs() && fwrite(closed, sizeof(u32), 2, stream) == 2 && fflush(stream) == 0;
    }

    bool open(JsonObject const& message)
    {
        u32 id = message.get_u32("id"sv).value_or(0);
        auto size = message.get_object("size"sv);
        auto address = message.get_string("url"sv);
        if (!size.has_value() || !address.has_value() || id <= last_id || panes.size() >= 32)
            return false;
        auto viewport = Viewport::parse(*size);
        auto url = URL::Parser::basic_parse(*address);
        if (!viewport.has_value() || !url.has_value() || !profile_fixture(*url) || url->serialize() != *address)
            return false;
        auto theme_path = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
        auto theme = Gfx::load_system_theme(theme_path.string());
        if (theme.is_error())
            return false;
        auto created = WebView::HeadlessWebView::try_create(theme.release_value(), viewport->pixels);
        if (created.is_error())
            return false;
        auto view = created.release_value();
        auto& page = *view;
        viewport->apply(page);
        page.set_presents_from_cpu_memory(!frames.uses_textures());
        page.on_new_web_view = nullptr;
        page.on_request_file_picker = nullptr;
        page.on_request_external_url_confirmation = nullptr;
        // The default headless callbacks invent their own screen size.
        // Keep Mellow's viewport until the shell supplies its new bounds.
        using Fullscreen = Web::ViewportIsFullscreen;
        auto fullscreen = [this, &page, id](bool active) {
            page.set_is_fullscreen(active ? Fullscreen::Yes : Fullscreen::No);
            if (!Comparison::emit(stream, "Fullscreen"sv, active, id))
                loop.quit(4);
        };
        page.on_fullscreen_window = [fullscreen] { fullscreen(true); };
        page.on_exit_fullscreen_window = [fullscreen] { fullscreen(false); };
        page.on_request_permission = [](auto const&, auto respond) {
            respond(Web::Permissions::PromptOutcome::Block);
        };
        // Unwind the WebContent callback before destroying its view.
        auto close_later = [this, id] {
            loop.deferred_invoke([this, id] {
                if (!close(id))
                    loop.quit(4);
            });
        };
        page.on_close = [close_later] { close_later(); };
        page.on_web_content_crashed = [close_later](auto) { close_later(); };
        page.on_load_finish = [this, id, &page, expected = *url, observed = false](auto const& loaded) mutable {
            if (loaded != expected)
                return;
            // Report the renderer that actually painted this page. The
            // zygote has the same executable name, so matching by name
            // alone would check the wrong process.
            if (expected.serialize_path() == "/files"sv && exchange(observed, true))
                return;
            if (expected.serialize_path() == "/observe"sv) {
                // An attachment can finish a load on the original page.
                // It did not commit a second document or renderer.
                if (observed)
                    return;
                observed = true;
                auto fd = ::open("profile-observer", O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
                if (fd < 0 || dprintf(fd, "%d %d", getpid(), page.web_content_pid()) < 0 || ::close(fd) != 0) {
                    loop.quit(4);
                    return;
                }
            }
            if (!Comparison::loaded(stream, loaded, id)) {
                loop.quit(4);
                return;
            }
            // Only the offline profile fixture can open this page. Use
            // Ladybird's own test action, with no arbitrary debug command.
            if (expected.serialize_path() == "/crash-view"sv)
                page.debug_request("crash-current-page");
        };
        page.on_title_change = [this, id, &page, expected = *url](auto const& title) {
            auto const& url = page.url();
            if ((url == expected || (expected.serialize_path() == "/uploads"sv && url.serialize() == MUST(String::formatted("{}?next", expected.serialize()))))
                && !Comparison::title(stream, url, title, id))
                loop.quit(4);
        };
        page.on_url_change = [this, expected = *url](auto const& next) {
            if (next != expected && next.serialize() != "about:blank"sv)
                loop.quit(8);
        };
        auto pane = make<ProfilePane>(move(view));
        pane->set_output();
        pane->bounds = { *size->get_i32("width"sv), *size->get_i32("height"sv) };
        pane->form = url->serialize_path() == "/ime"sv || url->serialize_path() == "/preedit"sv;
        if (url->serialize_path() == "/reader"sv)
            pane->reader.emplace(page, stream, id);
        if (url->serialize_path() == "/files"sv)
            pane->download.emplace(page, stream, id, *url);
        if (url->serialize_path() == "/uploads"sv) {
            if (!WebView::Application::the().profile().is_temporary() || Core::Environment::get("MELLOW_FILTER"sv).has_value())
                return false;
            pane->picker.emplace(page, stream, id, *url);
        }
        if (pane->form)
            pane->composition.watch(stream, id);
        if (url->serialize_path() == "/reader"sv || url->serialize_path() == "/editor"sv || url->serialize_path() == "/corner"sv || url->serialize_path() == "/picker"sv
            || url->serialize_path() == "/write-filter"sv || url->serialize_path() == "/dynamic"sv || url->serialize_path() == "/lookout"sv)
            pane->history.emplace(page, loop, stream, id, *url);
        if (Core::Environment::get("MELLOW_FILTER"sv).has_value()) {
            pane->toolbar.emplace(page, loop, stream, id);
            pane->controls.on_paint([this, &toolbar = *pane->toolbar] {
                if (!toolbar.present())
                    loop.quit(4);
            });
        } else {
            pane->controls.on_paint([this, &page, id] {
                if (!frames.present(page, stream, id))
                    loop.quit(4);
            });
        }
        panes.set(id, move(pane));
        last_id = id;
        if (!report_tabs())
            return false;
        page.load_from_browser_ui(*url);
        return true;
    }

    bool send(JsonObject const& message)
    {
        auto id = message.get_u32("id"sv).value_or(0);
        auto found = panes.find(id);
        // A command already in flight can arrive after a crash.
        if (found == panes.end())
            return id && id <= last_id;
        if (message.get_string("command"sv) == "Close"sv)
            return close(id);
        auto& pane = *found->value;
        auto& page = *pane.view;
        auto command = message.get_object("command"sv);
        if (!command.has_value())
            return false;
        if (auto pulse = command->get_object("Pulse"sv); pulse.has_value())
            return Comparison::pulse(page, stream, *pulse, id);
        if (auto reply = command->get_object("Download"sv); reply.has_value()) {
            if (pane.download.has_value())
                pane.download->answer(*reply);
            return true;
        }
        if (auto answer = command->get_object("Upload"sv); answer.has_value()) {
            if (pane.picker.has_value())
                pane.picker->answer(*answer);
            return true;
        }
        if (auto hidden = command->get_bool("Freeze"sv); hidden.has_value()) {
            pane.frozen = *hidden;
            pane.set_output();
            if (pane.picker.has_value())
                pane.picker->hide(*hidden);
            if (pane.download.has_value())
                pane.download->hide(*hidden);
            if (pane.reader.has_value())
                pane.reader->hide(*hidden);
            if (*hidden) {
                pane.composition.cancel();
                if (pane.toolbar.has_value()) {
                    if (selected == id)
                        focused = false;
                    if (!pane.toolbar->dismiss(false) || !report_tabs())
                        return false;
                }
            }
            using Visibility = Web::HTML::VisibilityState;
            page.set_system_visibility_state(*hidden ? Visibility::Hidden : Visibility::Visible);
            return true;
        }
        if (pane.toolbar.has_value()) {
            auto before = pane.toolbar->panel_id();
            auto sent = pane.toolbar->intercept(*command);
            if (pane.toolbar->panel_id() != before && !report_tabs())
                return false;
            if (sent.has_value())
                return *sent;
        }
        if (auto input = command->get_object("Input"sv); input.has_value()) {
            if (!pane.controls.input(*command))
                return false;
            if (auto size = input->get_object("Resize"sv); size.has_value()) {
                pane.bounds = { *size->get_i32("width"sv), *size->get_i32("height"sv) };
                return report_tabs();
            }
            return true;
        }
        if (auto simple = command->get_string("Web"sv); simple.has_value()) {
            if (pane.history.has_value() && pane.history->allows_browser_traversal()
                && (*simple == "Back"sv || *simple == "Forward"sv)) {
                page.traverse_the_history_by_delta(*simple == "Back"sv ? -1 : 1);
                return true;
            }
            if (*simple == "Stop"sv && pane.history.has_value()) {
                page.stop_loading();
                return true;
            }
            if (*simple == "CancelComposition"sv)
                pane.composition.cancel();
            else if (*simple == "FinishComposition"sv)
                pane.composition.finish();
            else if (*simple == "Leave"sv)
                pane.controls.leave();
            else if (*simple == "ExitFullscreen"sv)
                page.exit_fullscreen();
            else
                return Comparison::emit(stream, "Refused"sv, JsonValue {}, id);
            return true;
        }
        if (auto event = command->get_object("Web"sv); event.has_value()) {
            if (auto generation = event->get_u32("Accessibility"sv); generation.has_value() && pane.reader.has_value()) {
                pane.reader->subscribe(*generation);
                return true;
            }
            if (auto request = event->get_object("Assist"sv); request.has_value() && pane.reader.has_value()) {
                if (focused && selected == id)
                    pane.reader->assist(*request);
                return true;
            }
            if (auto panel = event->get_string("Blocker"sv); panel.has_value() && pane.toolbar.has_value()) {
                if (*panel != "Closed"sv && (!focused || selected != id))
                    return Comparison::emit(stream, "Refused"sv, JsonValue {}, id);
                return pane.toolbar->command(*panel, panes, pane.bounds) && report_tabs();
            }
            if (auto load = event->get_string("Load"sv); pane.history.has_value() && load.has_value())
                return pane.history->load(*load);
            if (auto reload = event->get_object("Reload"sv); pane.history.has_value() && reload.has_value())
                return pane.history->reload(*reload);
            if (auto key = event->get_object("Key"sv); key.has_value()) {
                // A release can arrive after focus switches to this view.
                auto accepted = pane.form ? FormInput::keyboard(page, *key) : Comparison::navigate(page, *key);
                return accepted || !key->get_bool("down"sv).value_or(true)
                    || Comparison::emit(stream, "Refused"sv, JsonValue {}, id);
            }
            if (auto zoom = event->get_u32("Zoom"sv); zoom.has_value() && *zoom >= 50 && *zoom <= 200) {
                pane.controls.set_zoom(*zoom);
                return true;
            }
            if (auto muted = event->get_bool("Mute"sv); muted.has_value()) {
                pane.muted = *muted;
                pane.set_output();
                return true;
            }
            if (auto compose = event->get_object("Compose"sv); compose.has_value())
                return (pane.form && pane.composition.compose(*compose, stream, id))
                    || Comparison::emit(stream, "Refused"sv, JsonValue {}, id);
            if (auto text = event->get_string("CommitComposition"sv); text.has_value())
                return pane.composition.commit(*text);
            if (auto click = event->get_object("Click"sv); click.has_value()) {
                auto down = click->get_bool("down"sv);
                if (down.value_or(false))
                    pane.composition.cancel();
                if (click->get_string("button"sv) != "Left"sv)
                    return Comparison::emit(stream, "Refused"sv, JsonValue {}, id);
                if (down.value_or(false) && pane.picker.has_value())
                    pane.picker->activate();
                if (down.value_or(false) && pane.download.has_value())
                    pane.download->activate();
                return down.has_value() && pane.controls.press(*down);
            }
            if (auto focus = event->get_bool("Focus"sv); focus.has_value()) {
                if (!*focus)
                    pane.composition.cancel();
                page.set_has_system_focus(*focus && (!pane.toolbar.has_value() || !pane.toolbar->tool()));
                if (*focus)
                    selected = id;
                if (selected != id)
                    return true;
                focused = *focus;
                return report_tabs();
            }
            if (auto text = event->get_string("Text"sv); text.has_value() && text->bytes().size() <= 256) {
                if (pane.history.has_value() && page.input_method_state().is_enabled
                    && !Comparison::emit(stream, "Edited"sv, JsonValue {}, id))
                    return false;
                page.commit_text_from_input_method(Utf16String::from_utf8(*text));
                return true;
            }
            return Comparison::emit(stream, "Refused"sv, JsonValue {}, id);
        }
        return false;
    }

    bool handle(StringView line)
    {
        if (line == "\"Shutdown\""sv) {
            loop.quit(0);
            return true;
        }
        auto data = JsonValue::from_string(line);
        if (data.is_error() || !data.value().is_object())
            return false;
        auto const& command = data.value().as_object();
        if (auto id = command.get_u32("Prepare"sv); id.has_value())
            return *id > last_id && fwrite(&*id, sizeof(u32), 1, stream) == 1
                && fwrite("MLP1", 1, 4, stream) == 4 && fflush(stream) == 0;
        if (auto message = command.get_object("Open"sv); message.has_value())
            return open(*message);
        if (auto message = command.get_object("Send"sv); message.has_value())
            return send(*message);
        return false;
    }
};

ErrorOr<int> run_profile_probe()
{
    auto saved = Core::Environment::get("MELLOW_SITES"sv);
    auto home = Core::Environment::get("HOME"sv);
    if (!loopback_only() || !home.has_value() || !home->starts_with("/tmp/"sv)
        || access("/mellow-fixture/ublock.xpi", R_OK) != 0)
        return 2;
    if (Core::Environment::get("MELLOW_DMABUF"sv).has_value() && (saved.has_value() || Core::Environment::get("MELLOW_FILTER"sv).has_value()))
        return 2;
    if (saved.has_value() && (!saved->starts_with("/tmp/"sv) || !saved->ends_with("/ladybird-lab"sv)
            || LexicalPath { *saved }.string() != *saved))
        return 2;
    // A custom --profile-path also locates the Unix socket under the data
    // path. For a deep Space that exceeds sockaddr_un. Keep this helper's
    // runtime files in the disposable home. The host already has a writer
    // lease. Also exclude a second helper using the same profile directory,
    // since each process has its own runtime directory.
    int writer = -1;
    ScopeGuard unlock = [&] {
        if (writer >= 0)
            ::close(writer);
    };
    if (saved.has_value()) {
        writer = TRY(Core::System::open(*saved, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW));
        if (flock(writer, LOCK_EX | LOCK_NB) < 0)
            return 2;
        using Core::Environment::Overwrite;
        TRY(Core::Environment::set("XDG_CONFIG_HOME"sv, LexicalPath::join(*saved, "config"sv).string(), Overwrite::Yes));
        TRY(Core::Environment::set("XDG_DATA_HOME"sv, LexicalPath::join(*saved, "data"sv).string(), Overwrite::Yes));
        TRY(Core::Environment::set("XDG_CACHE_HOME"sv, LexicalPath::join(*saved, "cache"sv).string(), Overwrite::Yes));
        TRY(Core::Environment::set("XDG_RUNTIME_DIR"sv, *home, Overwrite::Yes));
    }
    auto input = fcntl(STDIN_FILENO, F_DUPFD_CLOEXEC, 3);
    auto output = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
    if (input < 0 || output < 0 || !freopen("/dev/null", "r", stdin) || dup2(STDERR_FILENO, STDOUT_FILENO) < 0)
        return 2;
    auto* stream = fdopen(output, "w");
    if (!stream)
        return 2;
    Core::EventLoop loop;
    StringView temporary[] = { "mellow-ladybird"sv, "--temporary-profile"sv };
    StringView owned[] = { "mellow-ladybird"sv, "--profile"sv, "m"sv };
    auto app = TRY(ProbeApp::create({ .strings = saved.has_value() ? Span<StringView> { owned } : Span<StringView> { temporary } }));
    if (app->should_exit_after_profile_coordination())
        return 2;
    auto const& profile = app->profile();
    if (saved.has_value()) {
        auto expected = LexicalPath::join(*saved, "data/Ladybird/Profiles/m"sv).string();
        if (profile.is_temporary() || profile.paths().identity != expected
            || profile.paths().config != LexicalPath::join(*saved, "config/Ladybird/Profiles/m"sv).string()
            || profile.paths().cache != LexicalPath::join(*saved, "cache/Ladybird/Profiles/m"sv).string()
            || profile.paths().runtime != LexicalPath::join(*home, "Ladybird/Profiles/m"sv).string())
            return 2;
    } else if (!profile.is_temporary()) {
        return 2;
    }
    auto& settings = app->settings();
    settings.set_background_networking_enabled(false);
    // A renderer shared by origin takes every open page on that site
    // down on a crash. Leave site isolation on. Mellow, not the helper,
    // knows which hidden tabs still own drafts.
    auto tabs = settings.tab_settings();
    tabs.tab_processes = WebView::TabProcesses::PerTab;
    tabs.discard_hidden_tabs_after_minutes = 0;
    settings.set_tab_settings(tabs);
    if (settings.automatic_filter_list_updates_allowed() || app->tab_processes() != WebView::TabProcesses::PerTab
        || settings.tab_settings().discard_hidden_tabs_after_minutes != 0)
        return 7;
    ExtensionGuard blocker;
    if (auto filter = Core::Environment::get("MELLOW_FILTER"sv); filter.has_value()) {
        if (!saved.has_value() || (*filter != "install"sv && *filter != "read"sv))
            return 7;
        settings.set_content_blocker_enabled(false);
        if (app->content_blocking_enabled())
            return 7;
        auto theme_path = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
        auto action = *filter == "install"sv ? FixtureRules::Install : FixtureRules::ReadOnly;
        TRY(configure_ublock(*app, loop, theme_path.string(), action));
        if (!blocker.start())
            return 7;
        auto fd = ::open("extension-observer", O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
        if (fd < 0 || dprintf(fd, "%d %d", getpid(), blocker.pid()) < 0 || ::close(fd) != 0)
            return 7;
        app->begin_extension_window();
    }
    FramePublisher frames(input);
    ProfileTest test { loop, stream, frames, {} };
    WebView::MellowDownload::set_handler([&test](u64 view, auto const& url, auto const& name, auto size, auto reply) {
        for (auto& entry : test.panes) {
            auto& pane = *entry.value;
            if (pane.view->view_id() == view && pane.download.has_value())
                return pane.download->offer(url, name, size, move(reply));
        }
        (void)reply({});
    });
    app->open_tool = [&test](auto const& source) { return test.open_tool(source); };
    WebView::ExtensionTabs::set_ui_window_request_handler([&test](auto const& request, auto respond) {
        if (auto key = test.open_popup(request); key.has_value())
            respond({}, key);
        else
            respond("Unsupported window request"_string, {});
    });
    WebView::ExtensionTabs::ui_did_start();
    auto beat = [&] {
        for (auto& entry : test.panes) {
            if (entry.value->picker.has_value())
                entry.value->picker->expire();
        }
        u32 bytes[] { 0, 0 };
        if (fwrite(bytes, sizeof(u32), 2, stream) != 2 || fflush(stream) != 0)
            loop.quit(4);
    };
    beat();
    auto heartbeat = Core::Timer::create_repeating(AK::Duration::from_seconds(1), move(beat));
    heartbeat->start();
    auto status = run_commands(loop, input, [&](StringView command) { return test.handle(command); });
    heartbeat->stop();
    WebView::ExtensionTabs::set_ui_window_request_handler(nullptr);
    WebView::MellowDownload::set_handler(nullptr);
    app->open_tool = nullptr;
    test.panes.clear();
    if (saved.has_value()) {
        // The last session reference can belong to a pending callback
        // after the loop stops. Flush the jar here, while we still own
        // the database, without waiting for its 30-second timer.
        app->default_session().cookie_jar = WebView::CookieJar::create();
    }
    return status;
}

}
