//! Shared WebKit platform code. A tab and a linked comparison each
//! own a delegate, view configuration and navigation policy.
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) mod navigation;
#[cfg(any(test, all(target_os = "macos", feature = "mac-webkit")))]
mod policy;
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
mod rules;

#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) fn allowed(url: &str) -> bool {
    policy::Site::from_url(url).is_some()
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
        {
            return s.to_string();
        }
    }
    "WKWebView".into()
}
