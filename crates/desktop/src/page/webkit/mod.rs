//! Shared WebKit platform code. A tab and a linked comparison each
//! own a delegate, view configuration and navigation policy.
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) mod cookies;
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
mod filtering;
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) mod navigation;
#[cfg(any(test, all(target_os = "macos", feature = "mac-webkit")))]
mod policy;
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) mod rules;
#[cfg(any(test, all(target_os = "macos", feature = "mac-webkit")))]
mod sets;
#[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
mod sign_in;

#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) fn allowed(url: &str) -> bool {
    policy::Site::from_url(url).is_some()
}

#[cfg(any(test, all(target_os = "macos", feature = "native-webkit")))]
fn numeric_version(value: &str) -> Option<String> {
    let parts: Vec<_> = value.split('.').collect();
    if parts.len() < 2
        || parts
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let version = parts[..parts.len().min(4)].join(".");
    (version.len() <= 40).then_some(version)
}

#[cfg(test)]
#[test]
fn webkit_builds_fit_the_browser_version_field() {
    for version in ["26.2", "20620.2.4.11.5", "620.2.4.11.5.1"] {
        let version = numeric_version(version).unwrap();
        assert!(mellow_host::WebEvent::Version(version).valid());
    }
    assert_eq!(
        numeric_version("20620.2.4.11.5").as_deref(),
        Some("20620.2.4.11")
    );
    for input in ["", "17", "17.a", "17.2.", "12.3.4.5.bad", "1..2"] {
        assert!(numeric_version(input).is_none());
    }
}

#[cfg(all(target_os = "macos", feature = "native-webkit"))]
pub(super) fn version() -> String {
    use objc2::ClassType;
    use objc2_foundation::{NSBundle, NSString};
    use objc2_web_kit::WKWebView;
    // SAFETY: WKWebView is a public class in the linked WebKit framework.
    let bundle = unsafe { NSBundle::bundleForClass(WKWebView::class()) };
    for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
        if let Some(value) = bundle.objectForInfoDictionaryKey(&NSString::from_str(key))
            && let Some(s) = value.downcast_ref::<NSString>()
            && (1..=64).contains(&s.length())
            && let Some(number) = numeric_version(&s.to_string())
        {
            return number;
        }
    }
    "WKWebView".into()
}

/// A web view inherits the appearance of its window, which macOS keeps in
/// step with the system. Mellow's looks never change it. Only an override
/// for tests and troubleshooting needs to reach the view itself.
#[cfg(all(target_os = "macos", feature = "native-webkit"))]
pub(super) fn apply_color_scheme(view: &objc2_web_kit::WKWebView) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    };
    let Some(scheme) = mellow_host::forced_color_scheme() else {
        return;
    };
    // SAFETY: AppKit exports both names as constants.
    let name = unsafe {
        match scheme {
            mellow_host::ColorScheme::Light => NSAppearanceNameAqua,
            mellow_host::ColorScheme::Dark => NSAppearanceNameDarkAqua,
        }
    };
    view.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}
