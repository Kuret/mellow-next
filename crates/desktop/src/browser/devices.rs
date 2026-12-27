use super::*;
use mellow_session::SyncDevice;

impl Browser {
    pub(super) fn manage_devices(&mut self, remove: Option<SyncDevice>, at: Pos, cx: &mut Cx) {
        if self.importing || self.sidebar.locked || self.core.is_isolated() || !self.sidebar.paired
        {
            return;
        }
        let started = Instant::now();
        let core = self.core.clone();
        let removing = remove.is_some();
        let worker = cx.background_executor().clone();
        let recovery = remove.as_ref().is_some_and(|device| device.recovery);
        let title = match (removing, recovery) {
            (_, true) => "Removing recovery code…",
            (true, _) => "Removing device…",
            _ => "Checking linked devices…",
        };
        self.popup(Panel::CheckingDevices(started, title), at);
        cx.spawn(async move |this, cx| {
            let session = core.clone();
            let (removed, result) = worker
                .spawn(async move {
                    if let Some(peer) = remove
                        && let Err(error) = session.remove_linked_device(peer)
                    {
                        return (false, Err(error));
                    }
                    (removing, session.linked_devices())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Opening a different panel, profile or Space retires this response.
                if this.sidebar.locked
                    || !Arc::ptr_eq(&core, &this.core)
                    || !matches!(&this.menu, Some((Panel::CheckingDevices(marker, _), _)) if *marker == started)
                {
                    return;
                }
                let panel = match result {
                    Ok(devices) => Panel::Devices(Arc::new(devices)),
                    Err(error) => Panel::DevicesError(error.to_string()),
                };
                this.popup(panel, at);
                if removed {
                    this.tell(if recovery {
                        "Recovery code removed."
                    } else {
                        "Device removed. Remaining devices will use new sync keys."
                    });
                }
                cx.notify();
            });
        }).detach();
    }
}
