#pragma once

#include "scheme.h"
#include "view.h"
#if defined(AK_OS_WINDOWS)
#    include <LibCore/Timer.h>
#    include <AK/Windows.h>
#else
#    include <LibCore/Notifier.h>
#    include <unistd.h>
#endif

namespace {

bool paint(WebView::HeadlessWebView const& view, FILE* output, u32 view_id = 0)
{
    return visit_frame(view, [&](auto const& image, int width, int height) {
        if (view_id && fwrite(&view_id, sizeof(view_id), 1, output) != 1)
            return false;
        u32 dimensions[] = { static_cast<u32>(width), static_cast<u32>(height) };
        if (fwrite("MLW1", 1, 4, output) != 4 || fwrite(dimensions, sizeof(u32), 2, output) != 2)
            return false;
        for (int y = 0; y < height; ++y) {
            if (fwrite(image.scanline(y), 4, width, output) != static_cast<size_t>(width))
                return false;
        }
        return fflush(output) == 0;
    });
}

int run_commands(Core::EventLoop& loop, int input, auto dispatch)
{
    // The first page has not received a response yet.
    set_color_scheme(Core::Environment::get("MELLOW_COLOR_SCHEME"sv).value_or("light"sv));
    // Match mellow_surface::MAX_COMMAND even for rejected input.
    static char line[257 * 1024];
    size_t written = 0;
    auto receive = [&] {
        char buffer[2048];
#if defined(AK_OS_WINDOWS)
        // The Windows event loop monitors sockets. stdin is an anonymous
        // pipe, so peek before reading and leave the UI thread free.
        auto pipe = reinterpret_cast<HANDLE>(_get_osfhandle(input));
        DWORD available = 0;
        if (!PeekNamedPipe(pipe, nullptr, 0, nullptr, &available, nullptr)) {
            loop.quit(GetLastError() == ERROR_BROKEN_PIPE ? 0 : 5);
            return;
        }
        if (!available)
            return;
        auto count = _read(input, buffer, min(available, static_cast<DWORD>(sizeof(buffer))));
#else
        auto count = read(input, buffer, sizeof(buffer));
        if (count < 0 && errno == EINTR)
            return;
#endif
        if (count <= 0) {
            loop.quit(count == 0 ? 0 : 5);
            return;
        }
        for (size_t i = 0; i < static_cast<size_t>(count); ++i) {
            if (buffer[i] == '\n') {
                StringView command { line, written };
                // One process serves one profile, so this is not for a view.
                if (command == "{\"ColorScheme\":\"Light\"}"sv)
                    set_color_scheme("light"sv);
                else if (command == "{\"ColorScheme\":\"Dark\"}"sv)
                    set_color_scheme("dark"sv);
                else if (!dispatch(command)) {
                    loop.quit(6);
                    return;
                }
                if (loop.was_exit_requested())
                    return;
                written = 0;
            } else if (written == sizeof(line) || (written == 0 && buffer[i] == 'M')) {
                // A private MLF1 frame has no line boundary. Stop before
                // copying it into the static JSON buffer or dispatching it.
                loop.quit(6);
                return;
            } else {
                line[written++] = buffer[i];
            }
        }
    };
#if defined(AK_OS_WINDOWS)
    auto listener = Core::Timer::create_repeating(AK::Duration::from_milliseconds(4), move(receive));
    listener->start();
#else
    auto listener = Core::Notifier::construct(input, Core::Notifier::Type::Read);
    listener->on_activation = move(receive);
#endif
    return loop.exec();
}

}
