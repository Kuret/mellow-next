// Preferences for each Mellow Gecko profile.
user_pref("sidebar.revamp", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.startup.page", 0);
user_pref("browser.newtabpage.enabled", false);
// Mellow supplies the new tab page. Firefox's built-in content feeds can
// still make requests at startup even when no new tab page is shown.
user_pref("browser.newtabpage.activity-stream.feeds.topsites", false);
user_pref("browser.newtabpage.activity-stream.feeds.section.topstories", false);
user_pref("browser.newtabpage.activity-stream.showSponsored", false);
user_pref("browser.newtabpage.activity-stream.showSponsoredTopSites", false);
user_pref("browser.tabs.warnOnClose", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("browser.sessionstore.resume_session_once", false);
user_pref("browser.sessionstore.privacy_level", 2);
user_pref("browser.sessionstore.max_tabs_undo", 0);
user_pref("browser.sessionstore.max_windows_undo", 0);
user_pref("places.history.enabled", false);
user_pref("browser.urlbar.quicksuggest.enabled", false);
user_pref("browser.urlbar.speculativeConnect.enabled", false);
user_pref("browser.search.suggest.enabled", false);
// The region service runs independently of site geolocation permissions.
user_pref("browser.region.network.url", "");
user_pref("browser.region.network.scan", false);
user_pref("browser.region.update.enabled", false);
user_pref("browser.pagethumbnails.capturing_disabled", true);
user_pref("browser.translations.automaticallyPopup", false);
user_pref("browser.download.always_ask_before_handling_new_types", true);
user_pref("browser.download.useDownloadDir", false);
user_pref("browser.formfill.enable", false);
user_pref("signon.rememberSignons", false);
user_pref("extensions.formautofill.addresses.enabled", false);
user_pref("extensions.formautofill.creditCards.enabled", false);
user_pref("extensions.update.enabled", false);
// The shield controls tracking-content requests, also in private windows.
// Keep Gecko's cookie partitioning, Safe Browsing and signature checks.
user_pref("privacy.trackingprotection.enabled", false);
user_pref("privacy.trackingprotection.pbmode.enabled", false);
user_pref("xpinstall.enabled", false);
user_pref("extensions.getAddons.cache.enabled", false);
user_pref("xpinstall.signatures.required", true);
user_pref("dom.disable_open_during_load", true);
user_pref("dom.popup_allowed_events", "");
// Keep scripted windows out of native tabs. Only the shell can open one
// after a trusted gesture and a successful popup check.
user_pref("dom.popup_maximum", 0);
user_pref("dom.disable_open_click_delay", 0);
user_pref("dom.disable_window_move_resize", true);
user_pref("dom.allow_scripts_to_close_windows", false);
user_pref("browser.link.open_newwindow", 3);
user_pref("browser.link.open_newwindow.restriction", 0);
user_pref("browser.tabs.closeWindowWithLastTab", false);
// The first native panel otherwise opens despite alwaysOpenPanel=false.
// It can intercept a click above the page after the transfer is canceled.
user_pref("browser.download.panel.shown", true);
user_pref("browser.download.alwaysOpenPanel", false);
user_pref("browser.download.start_downloads_in_tmp_dir", true);
user_pref("dom.webserial.enabled", false);
user_pref("dom.disable_beforeunload", true);
user_pref("dom.webnotifications.enabled", false);
user_pref("dom.push.enabled", false);
user_pref("media.navigator.enabled", false);
user_pref("media.peerconnection.enabled", false);
user_pref("permissions.default.geo", 2);
user_pref("permissions.default.camera", 2);
user_pref("permissions.default.microphone", 2);
user_pref("permissions.default.desktop-notification", 2);
user_pref("permissions.default.xr", 2);
user_pref("network.protocol-handler.external-default", false);
user_pref("network.protocol-handler.external.mailto", false);
user_pref("network.protocol-handler.external.tel", false);
user_pref("network.protocol-handler.external.sms", false);
user_pref("network.protocol-handler.external.news", false);
user_pref("network.captive-portal-service.enabled", false);
user_pref("network.connectivity-service.enabled", false);
user_pref("network.prefetch-next", false);
user_pref("network.dns.disablePrefetch", true);
user_pref("app.update.auto", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("layout.css.devPixelsPerPx", "1.0");
// The shell already applies the system's wheel speed to every distance.
user_pref("mousewheel.system_scroll_override.enabled", false);
// The same as LINE in input.js. A page keeps what it found at its first paint,
// which can come before the window sets this for its own scale.
user_pref("mousewheel.min_line_scroll_amount", 40);
