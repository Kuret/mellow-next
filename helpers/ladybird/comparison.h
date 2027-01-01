#pragma once

#include <LibCore/BrowserVersion.h>
#include <LibWebCommon/WebView/Debugger.h>
#include <LibWebView/WebContentPage.h>
#include <mellow_target.h>

// Events for the pinned snapshot. The linked-input test uses unprefixed
// packets. The separate storage fixture prefixes each packet with a view ID.
namespace Comparison {

inline bool emit(FILE* output, StringView name, JsonValue data, u32 view_id = 0)
{
    JsonObject event;
    event.set(name, move(data));
    auto packet = event.serialized();
    // PageSemantics reserves up to 28 KiB of labels for 384 nodes.
    // The Rust receiver also checks each node and the total event size.
    auto limit = view_id && name == "Accessibility"sv ? 96 * 1024u : 4096u;
    if (packet.bytes().size() > limit)
        return false;
    if (view_id && fwrite(&view_id, sizeof(view_id), 1, output) != 1)
        return false;
    auto length = static_cast<u32>(packet.bytes().size());
    return fwrite("MLE1", 1, 4, output) == 4 && fwrite(&length, sizeof(length), 1, output) == 1
        && fwrite(packet.bytes().data(), 1, length, output) == length && fflush(output) == 0;
}

inline bool address(FILE* output, URL::URL const& url, bool same_document, u32 view_id = 0)
{
    JsonObject address;
    address.set("url"sv, url.serialize());
    address.set("share"sv, true);
    address.set("same_document"sv, same_document);
    return emit(output, "Address"sv, move(address), view_id);
}

inline bool title(FILE* output, URL::URL const& source, Utf16String const& value, u32 view_id = 0)
{
    if (value.length_in_code_units() > 256)
        return false;
    JsonObject details;
    details.set("url"sv, source.serialize());
    details.set("title"sv, value.to_well_formed_utf8());
    return emit(output, "Title"sv, move(details), view_id);
}

inline bool loaded(FILE* output, URL::URL const& url, u32 view_id = 0)
{
    JsonObject finished;
    finished.set("running"sv, false);
    finished.set("back"sv, false);
    finished.set("forward"sv, false);
    return emit(output, "Version"sv, BROWSER_VERSION ""sv, view_id)
        && address(output, url, false, view_id)
        && emit(output, "Loading"sv, move(finished), view_id);
}

inline bool pulse(WebView::HeadlessWebView& view, FILE* output, JsonObject const& command, u32 view_id = 0)
{
    auto id = command.get_u32("id"sv).value_or(0);
    if (!id)
        return false;
    if (!command.get_bool("document"sv).value_or(false))
        return emit(output, "Pulse"sv, id, view_id);
    // Use Ladybird's renderer health message. A busy DOM task delays
    // this reply, while the helper can still answer its own heartbeat.
    view.page().async_check_responsiveness([weak = view.make_weak_ptr(), id, output, view_id](IPC::ReplyOr<void> result) {
        if (weak && !result.is_error())
            emit(output, "Pulse"sv, id, view_id);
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
#ifdef MELLOW_LADYBIRD_GUIDE
    auto port = Core::Environment::get("MELLOW_GUIDE_PORT"sv).value_or(""sv).to_number<u16>();
    if (!port.value_or(0))
        return false;
    auto script = String::formatted("(() => {{{}\nreturn JSON.stringify(mellowTarget(document, JSON.parse({}), {}));}})()", target_script, data, *port);
#else
    auto script = String::formatted("(() => {{{}\nreturn JSON.stringify(mellowTarget(document, JSON.parse({})));}})()", target_script, data);
#endif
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
