#pragma once

#include <AK/Utf8View.h>
#include <LibWebCommon/Page/InputEvent.h>

// Only the form fixture receives ordinary typing. Linked comparisons
// continue to use Comparison::navigate and its short list of safe keys.
namespace FormInput {

inline Web::UIEvents::KeyCode position(u32 code)
{
    using namespace Web::UIEvents;
    // The host sends virtual-key positions independently from the text
    // produced by the active keyboard layout. Only these ranges coincide.
    if (code == 8 || code == 9 || code == 13 || code == 27 || (code >= 32 && code <= 40)
        || code == 46 || (code >= 48 && code <= 57) || (code >= 65 && code <= 90)
        || (code >= 112 && code <= 123))
        return static_cast<KeyCode>(code);
    switch (code) {
    case 45: return Key_Insert;
    case 186: return Key_Semicolon;
    case 187: return Key_Equal;
    case 188: return Key_Comma;
    case 189: return Key_Minus;
    case 190: return Key_Period;
    case 191: return Key_Slash;
    case 192: return Key_Backtick;
    case 219: return Key_LeftBracket;
    case 220: return Key_Backslash;
    case 221: return Key_RightBracket;
    case 222: return Key_Apostrophe;
    default: return Key_Invalid;
    }
}

inline bool keyboard(WebView::HeadlessWebView& page, JsonObject const& key)
{
    using namespace Web::UIEvents;
    using Key = Web::KeyEvent;
    auto down = key.get_bool("down"sv);
    auto text = key.get_string("text"sv);
    auto code = key.get_u32("code"sv);
    auto flags = key.get_u32("modifiers"sv);
    if (!down.has_value() || !text.has_value() || !code.has_value() || !flags.has_value() || *flags & ~(2u | 4u | 8u | 128u))
        return false;
    auto modifiers = Mod_None;
    if (*flags & 2)
        modifiers |= Mod_Shift;
    if (*flags & 4)
        modifiers |= Mod_Ctrl;
    if (*flags & 8)
        modifiers |= Mod_Alt;
    if (*flags & 128)
        modifiers |= Mod_Super;

    auto physical = position(*code);
    auto points = Utf8View(*text);
    if ((*code && physical == Key_Invalid) || points.length() > 1)
        return false;
    u32 value = text->is_empty() ? 0 : *points.begin();
    if (physical == Key_Return)
        value = '\n';
    auto logical = code_point_to_key_code(value);
    if (logical == Key_Invalid)
        logical = physical;
    page.enqueue_input_event(Key {
        .type = *down ? Key::Type::KeyDown : Key::Type::KeyUp,
        .key = logical,
        .modifiers = modifiers,
        .code_point = value,
        .should_insert_text = *down && value && !(modifiers & (Mod_Ctrl | Mod_Super)),
        .physical_key = physical,
        .unmodified_key = physical,
    });
    return true;
}

}
