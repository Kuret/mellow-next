#pragma once

#include <LibWebView/Application.h>

namespace {

// The host passes the operating system's preference. A headless browser
// cannot read it. Changing this setting also updates every open document.
inline void set_color_scheme(StringView name)
{
    using WebView::ThemePreference;
    auto& settings = WebView::Application::settings();
    auto appearance = settings.appearance();
    auto preference = name.equals_ignoring_ascii_case("dark"sv) ? ThemePreference::Dark : ThemePreference::Light;
    appearance.interface_theme = preference;
    appearance.website_color_scheme = preference;
    settings.set_appearance(appearance);
}

}
