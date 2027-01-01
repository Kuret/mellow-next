//! Cookie dialogs, with the ids, roles and frame structure that the common
//! consent platforms use. Served locally, so no test depends on a live site.
//! Gecko gets a shifted, later dialog. The same coordinates never work.
use super::comparison::Group;
use super::*;
use anyhow::Context;

/// The parts that differ per platform. Everything else is shared.
const PLATFORMS: &[(&str, &str)] = &[
    (
        "onetrust",
        r#"<div id="onetrust-consent-sdk"><div class="onetrust-pc-dark-filter ot-fade-in"></div>
        <div id="onetrust-banner-sdk" class="otFlat bottom vertical-align-content" tabindex="0" role="alertdialog" aria-describedby="onetrust-policy-text" aria-modal="true" aria-label="Privacy">
        <div class="ot-sdk-container" role="document"><div class="ot-sdk-row"><div id="onetrust-policy"><div id="onetrust-policy-text">We use cookies. <a class="ot-cookie-policy-link" href="/second">More information</a></div></div>
        <div id="onetrust-button-group-parent"><div id="onetrust-button-group"><button id="onetrust-pc-btn-handler">Cookies settings</button>
        <button id="onetrust-reject-all-handler">Reject all</button><button id="onetrust-accept-btn-handler" ACCEPT>Accept all cookies</button></div></div></div></div></div></div>"#,
    ),
    (
        "cookiebot",
        r#"<div id="CybotCookiebotDialog" name="CybotCookiebotDialog" role="dialog" aria-modal="true" aria-labelledby="CybotCookiebotDialogBodyContentTitle" data-template="popup">
        <div class="CybotCookiebotDialogContentWrapper"><h2 id="CybotCookiebotDialogBodyContentTitle" lang="nl">Deze website maakt gebruik van cookies</h2>
        <form class="CybotCookiebotDialogBodyLevelWrapper"><input type="checkbox" id="CybotCookiebotDialogBodyLevelButtonPreferences" class="CybotCookiebotDialogBodyLevelButton"><label for="CybotCookiebotDialogBodyLevelButtonPreferences">Voorkeuren</label></form>
        <div id="CybotCookiebotDialogFooter"><button id="CybotCookiebotDialogBodyButtonDecline" class="CybotCookiebotDialogBodyButton" tabindex="0" lang="nl">Weigeren</button>
        <button id="CybotCookiebotDialogBodyLevelButtonLevelOptinAllowAll" class="CybotCookiebotDialogBodyButton" tabindex="0" lang="nl" ACCEPT>Alles toestaan</button></div></div></div>"#,
    ),
    (
        "didomi",
        r#"<div id="didomi-host" data-nosnippet="true" aria-hidden="false"><div class="didomi-popup-backdrop didomi-notice-popup didomi-popup__backdrop"><div class="didomi-popup-container">
        <div id="didomi-popup" class="didomi-popup-view didomi-popup-notice" tabindex="0" role="dialog" aria-modal="true" aria-labelledby="didomi-notice-title"><span id="didomi-notice-title">Cookies en dataverzameling</span>
        <div id="buttons" class="didomi-buttons multiple"><button id="didomi-notice-learn-more-button" class="didomi-components-button didomi-button didomi-learn-more-button"><span>Stel voorkeuren in</span></button>
        <button id="didomi-notice-agree-button" class="didomi-components-button didomi-button didomi-dismiss-button didomi-components-button--color highlight-button" aria-label="Akkoord: gegevensverwerking accepteren en sluiten" ACCEPT><span>Akkoord</span></button></div></div></div></div></div>"#,
    ),
    (
        "quantcast",
        r#"<div class="qc-cmp2-container" id="qc-cmp2-container" data-nosnippet=""><div class="qc-cmp2-main" id="qc-cmp2-main"><div class="qc-cmp-cleanslate css-1ymsxvf"><div id="qc-cmp2-ui" class="css-BUILD" role="dialog" aria-modal="true" tabindex="0" aria-labelledby="qc-cmp2-title">
        <h2 id="qc-cmp2-title">We value your privacy</h2><div class="qc-cmp2-footer"><div class="qc-cmp2-summary-buttons"><button mode="secondary" size="large" class=" css-BUILD"><span>MORE OPTIONS</span></button><button mode="primary" size="large" class=" css-BUILD" ACCEPT><span>AGREE</span></button></div></div></div></div></div></div>"#,
    ),
    (
        "funding-choices",
        r#"<div class="fc-consent-root"><div class="fc-dialog-overlay"></div><div class="fc-dialog-container"><div class="fc-dialog fc-choice-dialog" role="dialog" aria-label="This site asks for consent to use your data" tabindex="0">
        <div class="fc-footer-buttons-container"><div class="fc-footer-buttons"><button class="fc-button fc-cta-manage-options fc-secondary-button" role="button" aria-label="Manage options" tabindex="0"><div class="fc-button-background"></div><p class="fc-button-label">Manage options</p></button>
        <button class="fc-button fc-cta-consent fc-primary-button" role="button" aria-label="Consent" tabindex="0" ACCEPT><div class="fc-button-background"></div><p class="fc-button-label">Consent</p></button></div></div></div></div></div>"#,
    ),
];

// A dialog inside an open shadow root, and one in an invited frame.
const USERCENTRICS: &str = r#"<div id="usercentrics-root" data-created-at="BUILD"></div><script>
    const tree = document.getElementById('usercentrics-root').attachShadow({mode:'open'});
    tree.innerHTML = `<style>${document.querySelector('style').textContent}</style><div id="focus-lock-id"><div data-testid="uc-app-container" class="sc-BUILD"><div class="sc-BUILD" role="dialog" aria-modal="true" aria-label="Privacy instellingen" data-testid="uc-default-wall">
      <div data-testid="uc-buttons-container"><button role="button" data-testid="uc-deny-all-button" class="sc-BUILD">Weigeren</button><button role="button" data-testid="uc-accept-all-button" class="sc-BUILD">Alles accepteren</button></div></div></div></div>`;
    tree.querySelector('[data-testid=uc-accept-all-button]').setAttribute('data-accept','');
    tree.querySelector('[data-accept]').onclick = accept;
</script>"#;

const STYLE: &str = r#"<style>*{box-sizing:border-box}html,body{margin:0;height:100%}body{background:#1470d0;font:16px sans-serif}
  dialog,[role=dialog],[role=alertdialog]{position:absolute;left:40px;top:60px;width:640px;height:340px;background:#fff;padding:12px}
  button,a[role=button]{position:absolute;left:30px;top:250px;width:150px;height:50px;display:block;background:#ddd;border:0}
  button+button,a[role=button]+a[role=button]{left:220px}[data-accept]{left:410px!important;top:250px;background:#0a5}
  .later [role=dialog],.later [role=alertdialog]{left:10px;top:20px;height:400px}.later [data-accept]{left:60px!important;top:320px!important}
  iframe{position:fixed;border:3px solid #333;left:30px;top:40px;width:620px;height:360px;background:#fff}
  .later iframe{left:70px;top:20px;width:560px;height:420px;border-width:0}</style>"#;

const SCRIPT: &str = r#"<script>
  const gecko = navigator.userAgent.includes('Firefox');
  if (gecko) document.documentElement.className = 'later';
  function accept() {
    document.cookie = 'consent=yes; Max-Age=86400; Path=/';
    document.title = 'Accepted';
    document.getElementById('layer')?.remove();
  }
  addEventListener('message', event => { if (event.data === 'consent-given') accept(); });
  const given = document.cookie.includes('consent=yes');
  document.title = given ? 'Remembered' : 'Asking';
</script>"#;

fn html(body: &str) -> Vec<u8> {
    // Two visits to a real site rarely get the same class names.
    static BUILD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
    let build = BUILD.fetch_add(1, Ordering::Relaxed);
    format!("<!doctype html><meta charset=utf-8><title>Site</title>{STYLE}{SCRIPT}<main><h1>Market</h1><a href=/second>Read more</a></main>{body}")
        .replace("BUILD", &format!("x{build}"))
        .replace("NUMBER", &build.to_string())
        .replace("ACCEPT", "data-accept onclick=accept()")
        .into_bytes()
}

// The dialog opens late in one engine. The first click finds nothing there.
fn banner(markup: &str) -> Vec<u8> {
    html(&format!(
        "<div id=layer hidden>{markup}</div><script>if (!given) setTimeout(() => layer.hidden = false, gecko ? 1400 : 0)</script>"
    ))
}

/// Answers every address under /cookies/. The dialog of another company
/// comes from `remote`, which is a different origin.
pub(super) fn serve(path: &str, post: bool, remote: &str, host: &str) -> (String, Vec<u8>) {
    let ok = |body: Vec<u8>| ("200 OK".to_owned(), body);
    let name = path.strip_prefix("/cookies/").unwrap_or_default();
    if let Some((_, markup)) = PLATFORMS.iter().find(|(platform, _)| *platform == name) {
        return ok(banner(markup));
    }
    match name.split('?').next().unwrap_or_default() {
        "usercentrics" => ok(html(USERCENTRICS)),
        // The id of a message differs per campaign, and so per visitor.
        "sourcepoint" => ok(html(&format!(
            r#"<div id=layer><div id="sp_message_container_12NUMBER" style="display:block"><iframe id="sp_message_iframe_12NUMBER" title="SP Consent Message" src="{remote}/cookies/sourcepoint-message?message_id=12BUILD&consentUUID=null"></iframe></div></div><script>if (given) layer.remove()</script>"#
        ))),
        "sourcepoint-message" => ok(frame(
            r#"<div class="message-container" role="dialog" aria-label="Privacy"><div class="message type-modal"><div class="message-row"><button title="Manage" aria-label="Manage" class="message-component message-button no-children focusable sp_choice_type_12">Manage</button><button title="Accept all" aria-label="Accept all" class="message-component message-button no-children focusable sp_choice_type_11" SEND>Accept all</button></div></div></div>"#,
        )),
        // The dialog is still on its way in one engine. Another button passes
        // under the point where the right one was.
        "sliding" => ok(html(&format!(
            r#"<style>#slide{{position:absolute;left:40px;top:60px;width:300px;height:330px;background:#fff}}#slide button{{left:30px;width:200px;height:30px;top:auto}}
              .moving{{animation:slide .14s linear infinite alternate}}@keyframes slide{{from{{transform:translateY(-290px)}}to{{transform:none}}}}</style>
              <div id=slide role=dialog aria-label="Cookie settings">{}</div><script>
              if (gecko === location.search.includes('gecko')) {{ slide.className = 'moving'; setTimeout(() => slide.className = '', 6000); }}</script>"#,
            (0..9)
                .map(|i| {
                    let (name, done) = if i == 4 { ("Accept all", "Accepted") } else { ("Reject all", "Rejected") };
                    format!("<button style='top:{}px' onclick=\"document.title='{done}'\">{name}</button>", 20 + 32 * i)
                })
                .collect::<String>()
        ))),
        // Two levels deep, with a link that acts as a button.
        "trustarc" => ok(html(&format!(
            r#"<div id=layer><div class="truste_overlay"></div><div class="truste_box_overlay"><div class="truste_box_overlay_inner"><iframe id="pop-frame0BUILD" name="pop-frame0BUILD" title="TrustArc Cookie Consent Manager" src="{remote}/cookies/trustarc-outer"></iframe></div></div></div><script>if (given) layer.remove()</script>"#
        ))),
        "trustarc-outer" => ok(b"<!doctype html><style>*{margin:0;border:0}iframe{position:absolute;left:9px;top:7px;width:540px;height:340px}</style><iframe title=Preferences src=/cookies/trustarc-inner></iframe><script>onmessage=e=>parent.postMessage(e.data,'*')</script>".to_vec()),
        "trustarc-inner" => ok(frame(
            r#"<div class="mainContent" role="dialog" aria-label="Cookie preferences"><div class="pdynamicbutton"><a class="required" role="button" tabindex="0">Required only</a><a class="call" role="button" tabindex="0" SEND>Agree and proceed</a></div></div>"#,
        )),
        // A page that redirects to a consent page on another host first.
        "gate" => ok(b"<title>Front page</title><body style='background:#b3ca81'>Front page".to_vec()),
        "gate-start" => (
            format!("302 Found\r\nLocation: {remote}/cookies/gate-consent?siteKey=abc&callbackUrl=http%3A%2F%2F{host}%2Fcookies%2Fgate-accept"),
            vec![],
        ),
        "gate-consent" => ok(html(r#"<div id="pg-root"></div><script>
            const tree = document.getElementById('pg-root').attachShadow({mode:'open'});
            tree.innerHTML = `<style>${document.querySelector('style').textContent}</style><div class="pg-layer" role="dialog" aria-label="Jouw cookie-instellingen"><button id="pg-configure-btn" class="pg-button">Instellen</button><button id="pg-accept-btn" class="pg-button" data-accept>Akkoord</button></div>`;
            tree.getElementById('pg-accept-btn').onclick = () => { location = new URL(location).searchParams.get('callbackUrl') + '?authId=' + Math.random(); };
          </script>"#)),
        "gate-accept" => (
            "302 Found\r\nSet-Cookie: gate=open; Path=/; Max-Age=86400\r\nLocation: /cookies/gate".into(),
            vec![],
        ),
        // A full page with a form. The answer is a POST in every pane.
        "form-start" => (
            format!("302 Found\r\nLocation: {remote}/cookies/form-consent?continue=http%3A%2F%2F{host}%2Fcookies%2Fgate"),
            vec![],
        ),
        "form-consent" => ok(html(r#"<form action="/cookies/form-save" method="POST"><input type=hidden name=continue id=next><input type=hidden name=set_eom value=false>
            <div role=dialog aria-label="We use cookies"><button jsname="tWT92d" type=submit aria-label="Reject all"><span>Reject all</span></button><button jsname="tWT92d" type=submit aria-label="Accept all" data-accept><span>Accept all</span></button></div></form>
            <script>next.value = new URL(location).searchParams.get('continue')</script>"#)),
        "form-save" if post => (
            // The test server knows one destination. Real ones check it.
            format!("303 See Other\r\nLocation: {remote}/cookies/gate"),
            vec![],
        ),
        _ => ("404 Not Found".into(), vec![]),
    }
}

fn frame(markup: &str) -> Vec<u8> {
    let style = STYLE.replace("iframe{", "x{");
    format!("<!doctype html><meta charset=utf-8>{style}<style>[role=dialog]{{left:0!important;top:0!important;width:100%;height:100%!important}}</style><script>if (navigator.userAgent.includes('Firefox')) document.documentElement.className='later'</script>{markup}")
        .replace("SEND", "data-accept onclick=\"parent.postMessage('consent-given','*')\"")
        .into_bytes()
}

/// Where the accept button is in the leading engine, Chromium.
fn button(name: &str) -> (f64, f64) {
    match name {
        // The frame sits at 33,43. Its page starts at the same corner.
        "sourcepoint" => (33. + 485., 43. + 275.),
        "trustarc" => (33. + 9. + 485., 43. + 7. + 275.),
        _ => (40. + 485., 60. + 275.),
    }
}

/// One click in front is enough, also while the panes only follow.
fn accepts(name: &str) -> Result<()> {
    let company = Site::new(String::new())?;
    let site = Site::new(company.origin.clone())?;
    let url = format!("{}/cookies/{name}", site.origin);
    let mut group = Group::new(&url)?.following();
    group.title("Asking")?;
    let (x, y) = button(name);
    group.click(x, y).with_context(|| name.to_owned())?;
    group
        .title("Accepted")
        .with_context(|| format!("{name} stayed open"))?;
    // The choice belongs to the profile. A reload doesn't ask again.
    group.reload();
    group.title("Remembered").with_context(|| name.to_owned())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn one_click_answers_a_cookie_dialog_that_opens_later_elsewhere() -> Result<()> {
    for (name, _) in PLATFORMS {
        accepts(name)?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn one_click_answers_a_cookie_dialog_in_a_shadow_root() -> Result<()> {
    accepts("usercentrics")
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn one_click_answers_a_cookie_dialog_from_another_origin() -> Result<()> {
    accepts("sourcepoint")
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn one_click_answers_a_cookie_dialog_two_frames_deep() -> Result<()> {
    accepts("trustarc")
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn one_click_passes_a_consent_page_on_another_host() -> Result<()> {
    let company = Site::new(String::new())?;
    let site = Site::new(company.origin.clone())?;
    let mut group = Group::new(&format!("{}/cookies/gate-start", site.origin))?.following();
    group.title("Asking")?;
    group.click(525., 335.)?;
    group.title("Front page")?;
    group.same_address(&format!("{}/cookies/gate", site.origin))
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn one_click_submits_a_full_page_consent_form_in_every_pane() -> Result<()> {
    let company = Site::new(String::new())?;
    let site = Site::new(company.origin.clone())?;
    // The form is on the company's host and returns to the site. Its save
    // address only knows that host, so let both roles meet there.
    let home = Site::new(site.origin.clone())?;
    let mut group = Group::new(&format!("{}/cookies/form-start", home.origin))?.following();
    group.title("Asking")?;
    group.click(525., 335.)?;
    group.title("Front page")
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_dialog_that_still_slides_in_never_gets_the_press_on_another_button() -> Result<()> {
    let site = Site::new(String::new())?;
    for (leader, late) in [(0, "gecko"), (1, "chromium"), (0, "gecko"), (1, "chromium")] {
        let url = format!("{}/cookies/sliding?{late}", site.origin);
        let mut group = Group::new(&url)?.following();
        group.title("Asking")?;
        if leader > 0 {
            group.ready()?;
            group.change_leader(leader);
        }
        group.click(40. + 130., 60. + 20. + 32. * 4. + 15.)?;
        group.title_in(leader, "Accepted")?;
        group.title_in(1 - leader, "Accepted")?;
        for pane in 0..2 {
            group.silent_in(pane, "Rejected");
        }
    }
    Ok(())
}
