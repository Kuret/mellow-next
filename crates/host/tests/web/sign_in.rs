use super::*;
use std::num::NonZeroU32;

pub(super) fn form(other: &str) -> String {
    r#"<!doctype html><meta charset=utf-8><title>Login</title>
<style>body{margin:0;background:#1470d0}input,iframe,div{display:block;width:220px;height:50px;box-sizing:border-box;border:0}</style>
<input type=email autocomplete=off><input type=password autocomplete=off>
<div contenteditable></div>
<iframe src=/sign-in-frame></iframe><iframe src=OTHER/sign-in-frame></iframe>
<input type=text readonly>
<script>
const [nameField,code] = document.querySelectorAll('input');
oninput = () => {
    const expected = ['x/', 'x/x', 'xx/x'];
    document.title = 'Edit ' + (1 + expected.indexOf(nameField.value + '/' + code.value));
};
onmessage = e => { if (e.data === 'edited') document.title = 'Frame received text' };
</script>"#.replace("OTHER",other)
}

pub(super) const FRAME: &str = r#"<!doctype html><style>body{margin:0}input{width:200px;height:44px}</style>
<input autocomplete=off><script>oninput = () => parent.postMessage('edited','*')</script>"#;

fn field(tab: &mut Tab) -> Result<NonZeroU32> {
    let found = std::cell::Cell::new(None);
    tab.wait(|event| {
        if let E::SignInField(Some(id)) = event {
            found.set(Some(*id));
            return true;
        }
        false
    })?;
    Ok(found.get().unwrap())
}

fn exercise(launch: fn(&str) -> Result<Tab>) -> Result<()> {
    let other = Site::new(String::new())?;
    let site = Site::new(other.origin.clone())?;
    let mut tab = launch(&format!("{}/sign-in", site.origin))?;
    tab.host.web(A::Focus(true));
    tab.title("Login")?;
    tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    let first = field(&mut tab)?;
    ensure!(tab.host.sign_in(first, A::Text("x".into())));
    tab.title("Edit 1")?;

    tab.click(75.);
    let second = field(&mut tab)?;
    ensure!(second != first);
    ensure!(tab.host.sign_in(first, A::Paste("x".into())));
    tab.wait(|e| matches!(e, E::InputInterrupted))?;
    // The failed stale paste must not have reached the new control.
    tab.click(75.);
    ensure!(tab.host.sign_in(second, A::Paste("x".into())));
    tab.title("Edit 2")?;
    for y in [125., 175., 225., 275.] {
        tab.click(25.);
        let prior = field(&mut tab)?;
        tab.seen.clear();
        tab.click(y);
        tab.wait(|e| matches!(e, E::SignInField(None)))?;
        ensure!(tab.host.sign_in(prior, A::Text("x".into())));
        tab.wait(|e| matches!(e, E::InputInterrupted))?;
        ensure!(
            !tab.seen
                .iter()
                .any(|e| matches!(e, E::SignInField(Some(_))))
        );
    }
    tab.click(25.);
    let last = field(&mut tab)?;
    ensure!(last != first);
    ensure!(tab.host.sign_in(last, A::Text("x".into())));
    tab.title("Edit 3")?;
    ensure!(
        !tab.seen
            .iter()
            .any(|e| matches!(e,E::Title{title,..} if title=="Frame received text"))
    );
    tab.host.stop();
    Ok(())
}

#[test]
#[ignore = "requires Chromium"]
fn browser_sign_in_stays_in_the_selected_top_level_field() -> Result<()> {
    exercise(Tab::open)
}

#[test]
#[ignore = "requires Gecko"]
fn gecko_sign_in_stays_in_the_selected_top_level_field() -> Result<()> {
    exercise(Tab::gecko)
}
