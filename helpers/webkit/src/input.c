// WebKitGTK exposes its input method as a subclassable GObject. The Rust
// bindings omit get_preedit and the vtable. Keep those details here.
#include <webkit/webkit.h>

typedef struct {
    WebKitInputMethodContext parent;
    gboolean focused;
    gchar* text;
    guint start;
    guint end;
} MellowInput;
typedef WebKitInputMethodContextClass MellowInputClass;

G_DEFINE_TYPE(MellowInput, mellow_input, WEBKIT_TYPE_INPUT_METHOD_CONTEXT)

static guint caret_signal;

static void reset(WebKitInputMethodContext* context)
{
    MellowInput* input = (MellowInput*)context;
    g_clear_pointer(&input->text, g_free);
    input->start = input->end = 0;
}

static void focus_in(WebKitInputMethodContext* context)
{
    ((MellowInput*)context)->focused = TRUE;
}

static void focus_out(WebKitInputMethodContext* context)
{
    ((MellowInput*)context)->focused = FALSE;
    reset(context);
}

static void cursor_area(WebKitInputMethodContext* context, int x, int y, int width, int height)
{
    (void)width;
    if (height > 0)
        g_signal_emit(context, caret_signal, 0, x, y, height);
}

static void get_preedit(WebKitInputMethodContext* context, gchar** text, GList** underlines, guint* cursor)
{
    MellowInput* input = (MellowInput*)context;
    if (text)
        *text = g_strdup(input->text ? input->text : "");
    if (cursor)
        *cursor = input->end;
    if (underlines) {
        *underlines = NULL;
        if (input->start < input->end) {
            WebKitInputMethodUnderline* span = webkit_input_method_underline_new(input->start, input->end);
            *underlines = g_list_prepend(NULL, span);
        }
    }
}

static void finalize(GObject* object)
{
    reset(WEBKIT_INPUT_METHOD_CONTEXT(object));
    G_OBJECT_CLASS(mellow_input_parent_class)->finalize(object);
}

static void mellow_input_class_init(MellowInputClass* klass)
{
    klass->notify_focus_in = focus_in;
    klass->notify_focus_out = focus_out;
    klass->notify_cursor_area = cursor_area;
    klass->reset = reset;
    klass->get_preedit = get_preedit;
    G_OBJECT_CLASS(klass)->finalize = finalize;
    caret_signal = g_signal_new("mellow-caret", G_TYPE_FROM_CLASS(klass), G_SIGNAL_RUN_LAST, 0,
        NULL, NULL, NULL, G_TYPE_NONE, 3, G_TYPE_INT, G_TYPE_INT, G_TYPE_INT);
}

static void mellow_input_init(MellowInput* input) { (void)input; }

WebKitInputMethodContext* mellow_input_new(void)
{
    return g_object_new(mellow_input_get_type(), NULL);
}

void mellow_input_update(WebKitInputMethodContext* context, const char* text, guint start, guint end, gboolean initial)
{
    MellowInput* input = (MellowInput*)context;
    if (!input->focused || (!initial && !input->text))
        return;
    if (initial) {
        if (input->text)
            g_signal_emit_by_name(context, "preedit-finished");
        g_signal_emit_by_name(context, "preedit-started");
    }
    g_free(input->text);
    input->text = g_strdup(text);
    input->start = start;
    input->end = end;
    g_signal_emit_by_name(context, "preedit-changed");
}

// NULL confirms the current value. An explicit commit can supply a
// converted replacement. Cancellation never confirms text to WebKit.
void mellow_input_end(WebKitInputMethodContext* context, const char* text, gboolean cancel)
{
    MellowInput* input = (MellowInput*)context;
    if (!input->text)
        return;
    g_autofree char* prior = g_steal_pointer(&input->text);
    reset(context);
    if (!cancel && input->focused)
        g_signal_emit_by_name(context, "committed", text ? text : prior);
    g_signal_emit_by_name(context, "preedit-finished");
}
