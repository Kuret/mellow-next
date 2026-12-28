#pragma once

#include <LibCore/BrowserVersion.h>
#include <LibWebCommon/WebView/Debugger.h>
#include <mellow_target.h>

// Narrow event channel for the linked-input test. The executable is only
// built against the pinned snapshot. No debugging socket, arbitrary script
// input, history, file picker, permission grant or stored profile.
namespace Comparison {

inline bool emit(FILE* output, StringView name, JsonValue data)
{
    JsonObject event;
    event.set(name, move(data));
    auto packet = event.serialized();
    if (packet.bytes().size() > 4096)
        return false;
    auto length = static_cast<u32>(packet.bytes().size());
    return fwrite("MLE1", 1, 4, output) == 4 && fwrite(&length, sizeof(length), 1, output) == 1
        && fwrite(packet.bytes().data(), 1, length, output) == length && fflush(output) == 0;
}

inline bool address(FILE* output, URL::URL const& url, bool same_document)
{
    JsonObject address;
    address.set("url"sv, url.serialize());
    address.set("share"sv, true);
    address.set("same_document"sv, same_document);
    return emit(output, "Address"sv, move(address));
}

inline bool title(FILE* output, URL::URL const& source, Utf16String const& value)
{
    if (value.length_in_code_units() > 256)
        return false;
    JsonObject details;
    details.set("url"sv, source.serialize());
    details.set("title"sv, value.to_well_formed_utf8());
    return emit(output, "Title"sv, move(details));
}

inline bool loaded(FILE* output, URL::URL const& url)
{
    JsonObject finished;
    finished.set("running"sv, false);
    finished.set("back"sv, false);
    finished.set("forward"sv, false);
    return emit(output, "Version"sv, BROWSER_VERSION ""sv)
        && address(output, url, false)
        && emit(output, "Loading"sv, move(finished));
}

inline bool pulse(WebView::HeadlessWebView& view, FILE* output, JsonObject const& command)
{
    auto id = command.get_u32("id"sv).value_or(0);
    if (!id)
        return false;
    if (!command.get_bool("document"sv).value_or(false))
        return emit(output, "Pulse"sv, id);
    view.js_console_input("1"_string, [id, output](ErrorOr<WebView::DebuggerValue> result) {
        if (!result.is_error() && result.value().type == WebView::DebuggerValueType::Number)
            emit(output, "Pulse"sv, id);
    });
    return true;
}

inline bool inspect(WebView::HeadlessWebView& view, FILE* output, JsonObject const& query)
{
    auto id = query.get_u32("id"sv).value_or(0);
    if (!id)
        return false;
    // The Rust writer can only serialize a typed query. Quote it as a
    // JSON string literal before parsing it in the loopback test page.
    auto data = JsonValue(query.serialized()).serialized();
    auto script = String::formatted("JSON.stringify(({})(document, JSON.parse({})))", target_script, data);
    if (script.is_error())
        return false;
    view.js_console_input(script.release_value(), [id, output](ErrorOr<WebView::DebuggerValue> value) {
        if (!value.is_error() && value.value().type == WebView::DebuggerValueType::String
            && value.value().text.length_in_code_units() <= 1024) {
            auto result = JsonValue::from_string(value.value().text.to_well_formed_utf8());
            if (!result.is_error() && result.value().is_object()
                && result.value().as_object().get_u32("id"sv) == id
                && result.value().as_object().size() == 2
                && emit(output, "Compared"sv, result.release_value()))
                return;
        }
        JsonObject failure;
        failure.set("Err"sv, "Page"sv);
        JsonObject reply;
        reply.set("id"sv, id);
        reply.set("result"sv, move(failure));
        emit(output, "Compared"sv, move(reply));
    });
    return true;
}

inline bool navigate(WebView::HeadlessWebView& view, JsonObject const& key)
{
    auto code = key.get_u32("code"sv).value_or(0);
    auto down = key.get_bool("down"sv);
    auto modifiers = key.get_u32("modifiers"sv).value_or(0);
    // Tab, BackTab, End, Home and the four arrow keys. The common VK
    // codes for these keys match LibWeb's KeyCode values.
    if (!down.has_value() || !(code == 9 || (code >= 35 && code <= 40))
        || (modifiers && !(code == 9 && modifiers == 2)))
        return false;
    using Key = Web::KeyEvent;
    view.enqueue_input_event(Key {
        .type = *down ? Key::Type::KeyDown : Key::Type::KeyUp,
        .key = static_cast<Web::UIEvents::KeyCode>(code),
        .modifiers = modifiers ? Web::UIEvents::Mod_Shift : Web::UIEvents::Mod_None,
    });
    return true;
}

}
