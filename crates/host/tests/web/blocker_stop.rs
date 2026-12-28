//! Both tests stop an extension process while a second tab is loading.
//! Already sent requests cannot be recalled. No script discovered by
//! parsing the held response may reach this origin.
use super::*;

pub(crate) enum Response {
    Serve(&'static str, &'static str),
    Hold(&'static str),
}

pub(crate) fn interrupt(
    mut first: Tab,
    open: impl FnOnce(u16) -> Result<Tab>,
    mut respond: impl FnMut(&str) -> Result<Response>,
    mut stop: impl FnMut(&mut Tab) -> Result<()>,
) -> Result<()> {
    let mut server = test_origin::Origin::new()?;
    let loading = open(server.port()?)?;
    let start = Instant::now();
    let mut stopped = None;
    loop {
        while let Some(request) = server.poll()? {
            ensure!(
                stopped.is_none(),
                "Follow-up request reached the server after uBO stopped: {}",
                request.path
            );
            match respond(&request.path)? {
                Response::Serve(mime, body) => request.serve(mime, body)?,
                Response::Hold(html) => {
                    stop(&mut first)?;
                    stopped = Some(Instant::now());
                    thread::sleep(Duration::from_millis(15));
                    // The expected outcome can close the socket at once.
                    let _ = request.serve("text/html", html);
                }
            }
        }
        if first.host.error().is_some()
            && loading.host.error().is_some()
            && stopped.is_some_and(|t| t.elapsed() > Duration::from_millis(300))
        {
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "Expected both views to stop"
        );
        thread::sleep(Duration::from_millis(3));
    }
    Ok(())
}
