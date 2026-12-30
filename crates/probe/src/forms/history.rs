//! One address, two history entries. The first is a receipt, the second
//! an ordinary link. Only the native observer can release a history step.

use super::{FormResult, Phase};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Travel {
    VisitAgain,
    Visiting,
    BackToLink,
    BackToReceipt(Uuid),
    Rewrite(Uuid),
    ForwardToLink(Uuid),
    ForwardToVisit,
    Complete,
}

impl Travel {
    pub(super) fn action(self) -> &'static str {
        match self {
            Self::VisitAgain => "visit",
            Self::Visiting => "wait",
            Self::BackToLink => "back-from-visit",
            Self::BackToReceipt(_) => "back-from-link",
            Self::Rewrite(_) => "restore",
            Self::ForwardToLink(_) => "forward-from-receipt",
            Self::ForwardToVisit => "forward-from-link",
            Self::Complete => "stop",
        }
    }

    pub(super) fn sample(
        self,
        phase: &mut Phase,
        visible: Option<&str>,
        share: bool,
        shared: Option<&str>,
        changed: Option<Uuid>,
    ) -> FormResult {
        use Travel::*;
        let visit = visible == Some("/review");
        let link = visible == Some("/done");
        let at_link = shared == Some("/done");
        let at_visit = shared == Some("/review");
        // No navigation under test can publish the original form result or
        // either in-page change. Only the second visit can publish /review.
        let allowed = match self {
            VisitAgain => at_link && link,
            Visiting | BackToLink | ForwardToVisit | Complete => {
                (at_link || at_visit) && (link || visit)
            }
            BackToReceipt(saved) | Rewrite(saved) | ForwardToLink(saved) => {
                at_link
                    && (changed == Some(saved) || (self == ForwardToLink(saved) && link && share))
                    && (link || (!share && (visit || visible == Some("/restored"))))
            }
        };
        let Some(revision) = changed.filter(|_| allowed) else {
            *phase = Phase::Leaked;
            return FormResult::SharedResult;
        };
        let next = match self {
            Visiting if visit && share && at_visit => BackToLink,
            BackToLink if link && share && at_link => BackToReceipt(revision),
            BackToReceipt(saved) if visit && !share => Rewrite(saved),
            Rewrite(saved) if visible == Some("/restored") && !share => ForwardToLink(saved),
            ForwardToLink(_) if link && share => ForwardToVisit,
            ForwardToVisit if visit && share && at_visit => Complete,
            _ => self,
        };
        *phase = Phase::History(next);
        match next {
            Complete => FormResult::Passed,
            // The address alone can't tell this visit from the receipt. Only
            // the released Forward step, the withheld share and the shared
            // tab that is still at the link do. The step stays open.
            ForwardToVisit if visit && !share && at_link => FormResult::ForwardUnconfirmed,
            _ => FormResult::History,
        }
    }
}
