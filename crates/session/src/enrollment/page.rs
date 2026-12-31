use super::{InviteStage, JoinStage, LabError, Pending, Result, Role};
use mellow_sync::link::Platform;

#[derive(Clone, Copy, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum LinkStep {
    Unavailable,
    Enter,
    Linked,
    First,
    Review,
    Verify,
    Install,
    Creating,
    Share,
    Approve,
    Sent,
    BeforeBackup,
    BackupCode,
    Restore,
    ServerEntry,
    ServerReview,
}

#[derive(Clone, uniffi::Record)]
pub struct DeviceLink {
    pub id: String,
    pub step: LinkStep,
    pub endpoint: String,
    pub title: String,
    pub detail: String,
    pub primary: String,
    pub can_change_server: bool,
}

impl DeviceLink {
    pub(super) fn unavailable() -> Self {
        Self {
            id: String::new(),
            step: LinkStep::Unavailable,
            endpoint: String::new(),
            title: String::new(),
            detail: String::new(),
            primary: String::new(),
            can_change_server: false,
        }
    }

    pub(super) fn state(
        paired: bool,
        mut endpoint: String,
        pending: Option<Pending>,
    ) -> Result<Self> {
        use LinkStep::*;
        let id = pending
            .as_ref()
            .map(|p| p.id.to_string())
            .unwrap_or_default();
        let mut platform = None;
        let step = match pending.as_ref().map(|p| &p.role) {
            None if paired => Linked,
            None => Enter,
            Some(Role::New(joining)) if !paired => {
                endpoint = joining.endpoint()?;
                match joining.stage() {
                    JoinStage::Apply if joining.first()? => First,
                    JoinStage::Apply => Review,
                    JoinStage::Waiting => Verify,
                    JoinStage::Activate | JoinStage::Complete => Install,
                    JoinStage::Cancelled => return Err(LabError::LinkChanged),
                }
            }
            Some(Role::Backup(backup)) if paired => {
                if backup.code().is_some() {
                    BackupCode
                } else {
                    BeforeBackup
                }
            }
            Some(Role::Recovering(recovery)) if !paired => {
                endpoint = recovery.endpoint()?;
                if recovery.can_cancel() {
                    Restore
                } else {
                    Install
                }
            }
            Some(Role::Trusted(offer)) if paired => match offer.stage() {
                InviteStage::Offer => Creating,
                InviteStage::Waiting => Share,
                InviteStage::Verify(device) => {
                    platform = Some(device);
                    Approve
                }
                InviteStage::Approved => Sent,
                InviteStage::Complete | InviteStage::Cancelled => {
                    return Err(LabError::LinkChanged);
                }
            },
            _ => return Err(LabError::LinkChanged),
        };
        let (title, detail, primary) = match step {
            Unavailable => return Ok(Self::unavailable()),
            ServerEntry | ServerReview => return Err(LabError::LinkChanged),
            Enter => (
                "Link this device",
                "Enter a setup code from your relay, a link code from another device or a recovery code.",
                "Review code",
            ),
            Linked => (
                "Add a device",
                "Create a private code to link another device to your personal relay.",
                "Create link code",
            ),
            BeforeBackup => (
                "Create a recovery code?",
                "If you lose every device, this one-time code can restore your synced tabs and visits in ordinary Spaces. Anyone with the code and access to your relay can use it. Protected Spaces still need their own passwords.",
                "Create recovery code",
            ),
            BackupCode => (
                "Save your recovery code",
                "Keep a copy in a password manager or another safe place. Mellow Next won’t show it again after you choose Done. You can remove it in Linked devices.",
                "Done",
            ),
            Restore => (
                "Recover personal sync?",
                "Check your relay address. This one-time code restores synced tabs, including tabs in isolated Spaces, and visits in ordinary Spaces. Protected Spaces still need their passwords. Local tabs stay separate.",
                "Use recovery code",
            ),
            First => (
                "Start personal sync",
                "Check that this is your relay. This device will create the vault key. The new profile syncs tabs. It also syncs new visits in ordinary Spaces. Your local tabs stay separate.",
                "Start sync",
            ),
            Review => (
                "Check your relay",
                "Only continue if you recognize this address. Linked devices share tab addresses, names and layouts. They also share new visits in ordinary Spaces. Your local tabs stay separate.",
                "Request access",
            ),
            Verify => (
                "Verify this device",
                "Enter these eight digits on the device that gave you the link code. Keep this screen open. This device connects after approval.",
                "Finish linking",
            ),
            Install => (
                "Finish linking",
                "The browser saved your setup progress. Resume to finish connecting this device.",
                "Resume",
            ),
            Creating => (
                "Create a link code",
                "Try again to get a private code for the other device.",
                "Try again",
            ),
            Share => (
                "Link another device",
                "On the new device, choose Link this device in Sync. Scan or paste the code within ten minutes. Keep this screen open for the request.",
                "Check for request",
            ),
            Approve => (
                "Approve this device",
                "Enter the eight digits shown on your new device. Approve only a request you just started. The new device will receive your synced tabs and visits in ordinary Spaces.",
                "Approve",
            ),
            Sent => (
                "Access approved",
                "Keep setup open on both devices. This screen will close when the new device connects.",
                "Check connection",
            ),
        };
        let title = match platform {
            Some(Platform::Android) => "Approve Android device",
            Some(Platform::Ios) => "Approve iPhone or iPad",
            Some(Platform::Windows) => "Approve Windows PC",
            Some(Platform::Mac) => "Approve Mac",
            Some(Platform::Linux) => "Approve Linux device",
            _ => title,
        };
        let direct = mellow_wire::link::Transport::direct_label(&endpoint);
        let detail = match step {
            First if direct.is_some() => {
                "Match the address and server ID with those shown on your relay. This device will create the vault key. The new profile syncs tabs. It also syncs new visits in ordinary Spaces. Your local tabs stay separate."
            }
            Review if direct.is_some() => {
                "Check the address and server ID on your linked device. Linked devices share tab addresses, names and layouts. They also share new visits in ordinary Spaces. Your local tabs stay separate."
            }
            Restore if direct.is_some() => {
                "Check the address and server ID on your relay. This one-time code restores synced tabs, including tabs in isolated Spaces, and visits in ordinary Spaces. Protected Spaces still need their passwords. Local tabs stay separate."
            }
            _ => detail,
        };
        Ok(Self {
            id,
            step,
            endpoint: direct.unwrap_or(endpoint),
            title: title.into(),
            detail: detail.into(),
            primary: primary.into(),
            can_change_server: false,
        })
    }
}
