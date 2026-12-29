use super::{Axis, Id, Pane};

#[derive(Clone, Copy)]
struct Change {
    id: Id,
    percent: u8,
    axis: Axis,
}

impl Pane {
    // Refuse to treat any change to a tab, slot, divider identity or
    // nesting as a resize. A rotation and a resize affect the same field.
    fn resizes(&self, next: &Self, mut visit: impl FnMut(Change)) -> bool {
        fn check(a: &Pane, b: &Pane, visit: &mut impl FnMut(Change)) -> bool {
            match (a, b) {
                (Pane::Tab { .. }, Pane::Tab { .. }) => a == b,
                (
                    Pane::Split {
                        divider,
                        axis,
                        first_percent,
                        first,
                        second,
                    },
                    Pane::Split {
                        divider: id,
                        axis: direction,
                        first_percent: percent,
                        first: left,
                        second: right,
                    },
                ) if divider == id => {
                    if axis != direction || first_percent != percent {
                        visit(Change {
                            id: *id,
                            percent: *percent,
                            axis: *direction,
                        });
                    }
                    check(first, left, visit) && check(second, right, visit)
                }
                _ => false,
            }
        }
        check(self, next, &mut visit)
    }

    /// Replay one local change to a divider over a complete, ordered series
    /// of committed resizes. A change to that divider in *any* revision is
    /// a conflict, even if a later edit restored its original percentage.
    pub fn merge_resize<'a>(
        &self,
        requested: &Pane,
        committed: impl IntoIterator<Item = &'a Pane>,
    ) -> Option<Self> {
        let mut changed = Vec::new();
        if !self.resizes(requested, |item| changed.push(item)) {
            return None;
        }
        let [change] = changed.as_slice() else {
            return None;
        };
        let mut last = None;
        for version in committed {
            let mut overlap = false;
            if !self.resizes(version, |other| overlap |= other.id == change.id) || overlap {
                return None;
            }
            last = Some(version);
        }
        let mut merged = last?.clone();
        merged
            .set_divider(change.id, change.percent, change.axis)
            .then_some(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (Pane, Id, Id) {
        let root = Id::new_v4();
        let other = Id::new_v4();
        let tab = Id::new_v4();
        let mut pane = Pane::Tab {
            pane: Id::new_v4(),
            tab,
        };
        assert!(pane.split(tab, Id::new_v4(), Axis::Horizontal, root, Id::new_v4()));
        assert!(pane.split(tab, Id::new_v4(), Axis::Vertical, other, Id::new_v4()));
        (pane, root, other)
    }

    #[test]
    fn disjoint_resizes_keep_the_latest_value_of_each_divider() {
        let (base, a, b) = tree();
        let mut remote = base.clone();
        let mut mine = base.clone();
        assert!(remote.set_divider(b, 61, Axis::Vertical));
        assert!(mine.set_divider(a, 32, Axis::Vertical));
        let mut newer = remote.clone();
        assert!(newer.set_divider(b, 47, Axis::Horizontal));
        let mut expected = newer.clone();
        assert!(expected.set_divider(a, 32, Axis::Vertical));
        assert_eq!(base.merge_resize(&mine, [&remote, &newer]), Some(expected));
        assert!(base.merge_resize(&mine, []).is_none());
        assert!(base.merge_resize(&base, [&remote]).is_none());
    }

    #[test]
    fn an_intervening_edit_to_the_same_divider_is_never_overwritten() {
        let (base, a, b) = tree();
        let mut mine = base.clone();
        assert!(mine.set_divider(a, 30, Axis::Horizontal));
        let mut remote = base.clone();
        assert!(remote.set_divider(a, 50, Axis::Vertical));
        assert!(base.merge_resize(&mine, [&remote, &base]).is_none());
        assert!(mine.set_divider(b, 65, Axis::Vertical));
        assert!(base.merge_resize(&mine, [&base]).is_none());
    }

    #[test]
    fn replacing_a_pane_or_changing_membership_requires_review() {
        let (base, a, _) = tree();
        let mut mine = base.clone();
        assert!(mine.set_divider(a, 30, Axis::Horizontal));
        let mut remote = base.clone();
        let Pane::Split { second, .. } = &mut remote else {
            unreachable!()
        };
        let Pane::Tab { tab, pane } = second.as_mut() else {
            unreachable!()
        };
        let target = *tab;
        *pane = Id::new_v4();
        assert!(base.merge_resize(&mine, [&remote]).is_none());
        let mut more = base.clone();
        assert!(more.split(
            target,
            Id::new_v4(),
            Axis::Vertical,
            Id::new_v4(),
            Id::new_v4()
        ));
        assert!(base.merge_resize(&mine, [&more]).is_none());
        assert!(base.merge_resize(&more, [&mine]).is_none());
    }
}
