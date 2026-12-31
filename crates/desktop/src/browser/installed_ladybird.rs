//! Run the installed engine through a real desktop window. The runner has
//! a private desktop and the test supplies its own unpaired profile.
use super::{App, Arc, Browser, Duration, Edit, Inbox, Instant, Panel, Session, Web};
use anyhow::{Context as _, Result, ensure};
use gpui::AppContext as _;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
#[ignore = "requires a desktop and the packaged Ladybird runtime"]
fn menu_opens_a_regular_ladybird_tab() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let core = Arc::new(Session::desktop(dir.path(), None)?);
    let sample = core.page(false)?;
    let tab = core.open_url(String::new(), sample.url.clone())?;
    let updates = dir.path().join("updates");
    let result = Rc::new(RefCell::new(Err(anyhow::anyhow!("window closed early"))));
    let finished = result.clone();
    gpui_platform::application()
        .with_assets(crate::assets::Assets)
        .run(move |cx: &mut App| {
            let opts = crate::window_options(cx, "Mellow Next".into(), false);
            let opened = finished.clone();
            let task = crate::open(cx, opts, move |w, cx| {
                cx.new(|cx| {
                    let mut browser = Browser::new(core, Inbox::default(), None, updates, w, cx);
                    let choices = browser.items(&Panel::Engine(Edit::TabEngine, tab.id.clone()));
                    let item = choices.into_iter().find(|e| e.label == "Ladybird");
                    if let Some(item) = item {
                        browser.run(item.op, w, cx);
                        browser.select(tab.id.clone(), cx);
                    }
                    cx.spawn(async move |entity, cx| {
                        let start = Instant::now();
                        let mut searching = false;
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(80))
                                .await;
                            let check = entity.update(cx, |browser, _| -> Result<bool> {
                                let row = browser.row(&tab.id).context("tab")?;
                                ensure!(
                                    row.tab_engine == "Ladybird",
                                    "menu did not select Ladybird"
                                );
                                let p = browser.page_mut().context("missing tab")?;
                                ensure!(p.engine == "Ladybird", "engine fallback");
                                ensure!(!p.crashed() && p.failure.is_none(), "page failed");
                                ensure!(
                                    start.elapsed() < Duration::from_secs(50),
                                    "timeout, image={} title={} loading={} private={} find={:?}",
                                    p.image.is_some(),
                                    p.document.title == "Mellow test page",
                                    p.loading,
                                    p.document.private_result,
                                    p.matches
                                );
                                if p.image.is_none()
                                    || p.loading
                                    || p.document.title != "Mellow test page"
                                    || p.document.private_result
                                {
                                    return Ok(false);
                                }
                                ensure!(p.document.url == sample.url);
                                if !searching {
                                    p.action(Web::Find {
                                        text: "Engine check".into(),
                                        forward: true,
                                        next: false,
                                    });
                                    searching = true;
                                    return Ok(false);
                                }
                                if p.matches != (1, 1) {
                                    return Ok(false);
                                }
                                let visits =
                                    browser.core.history_page(String::new(), String::new(), 2);
                                ensure!(
                                    visits.entries.len() == 1
                                        && visits.entries[0].url == sample.url,
                                    "visit was not saved exactly once"
                                );
                                Ok(true)
                            });
                            let Ok(check) = check else { break };
                            if !matches!(check, Ok(false)) {
                                *opened.borrow_mut() = check.map(drop);
                                cx.update(|cx| cx.quit());
                                break;
                            }
                        }
                    })
                    .detach();
                    browser
                })
            });
            cx.spawn(async move |cx| {
                let ready = task.await;
                cx.update(|cx| match ready {
                    Ok(()) => cx.activate(true),
                    Err(error) => {
                        *finished.borrow_mut() = Err(error);
                        cx.quit();
                    }
                });
            })
            .detach();
        });
    ensure!(mellow_host::wait_for_renderers(Duration::from_secs(8)));
    result.replace(Ok(()))
}
