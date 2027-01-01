//! Tell the page helpers whether the operating system prefers light or dark.
//! Mellow's own looks never take part in this.
use gpui::{App, Window, WindowAppearance};
use mellow_host::{ColorScheme, set_color_scheme};

fn scheme(appearance: WindowAppearance) -> ColorScheme {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ColorScheme::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => ColorScheme::Light,
    }
}

/// Call before the first window can open a page.
pub fn start(cx: &App) {
    // GPUI reports light on Linux until the desktop portal has answered. A
    // page from an incoming link would start light and then change. Ask now,
    // but never hold up the window for a portal that is slow or missing.
    #[cfg(target_os = "linux")]
    {
        let question = cx.background_executor().spawn(portal::read());
        if let Ok(Ok(scheme)) = cx
            .foreground_executor()
            .block_with_timeout(std::time::Duration::from_millis(250), question)
        {
            set_color_scheme(scheme);
        }
    }
    #[cfg(not(target_os = "linux"))]
    set_color_scheme(scheme(cx.window_appearance()));
}

/// Follow every later change, including while the window is not visible.
pub fn follow(window: &Window) {
    #[cfg(not(target_os = "linux"))]
    window
        .observe_window_appearance(|window, _| set_color_scheme(scheme(window.appearance())))
        .detach();
    // A new window can also announce GPUI's light placeholder. Take this only
    // as a reason to ask the portal again. A newer question replaces an older.
    #[cfg(target_os = "linux")]
    {
        let mut asking = None;
        window
            .observe_window_appearance(move |window, cx| {
                let fallback = scheme(window.appearance());
                let question = cx.background_executor().spawn(portal::read());
                drop(asking.replace(cx.spawn(async move |_| {
                    set_color_scheme(question.await.unwrap_or(fallback));
                })));
            })
            .detach();
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use super::ColorScheme;
    use zbus::{Connection, zvariant::Value};

    // https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html
    pub(super) async fn read() -> zbus::Result<ColorScheme> {
        let reply = Connection::session()
            .await?
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "Read",
                &("org.freedesktop.appearance", "color-scheme"),
            )
            .await?;
        Ok(parse(reply.body().deserialize()?))
    }

    // Read wraps its answer in a second variant. 1 is dark and 2 is light.
    pub(super) fn parse(mut value: Value<'_>) -> ColorScheme {
        while let Value::Value(inner) = value {
            value = *inner;
        }
        if matches!(value, Value::U32(1)) {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibrant_windows_follow_the_same_preference() {
        for (appearance, expected) in [
            (WindowAppearance::Light, ColorScheme::Light),
            (WindowAppearance::VibrantLight, ColorScheme::Light),
            (WindowAppearance::Dark, ColorScheme::Dark),
            (WindowAppearance::VibrantDark, ColorScheme::Dark),
        ] {
            assert_eq!(scheme(appearance), expected);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_an_explicit_portal_answer_is_dark() {
        use zbus::zvariant::Value;
        let wrapped = |n: u32| Value::Value(Box::new(Value::U32(n)));
        assert_eq!(portal::parse(wrapped(1)), ColorScheme::Dark);
        assert_eq!(portal::parse(Value::U32(1)), ColorScheme::Dark);
        for other in [0, 2, 9] {
            assert_eq!(portal::parse(wrapped(other)), ColorScheme::Light);
        }
        assert_eq!(portal::parse(Value::from("dark")), ColorScheme::Light);
    }
}
