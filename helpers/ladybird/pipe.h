#pragma once

#include "view.h"
#include <LibCore/Notifier.h>
#include <unistd.h>

namespace {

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
