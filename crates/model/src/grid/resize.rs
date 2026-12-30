use super::{Axis, Id, Pane};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
struct Change {
    id: Id,
    percent: u8,
    axis: Axis,
}

// The one edit that can be replayed for a device without review.
enum Edit {
    Divider(Change),
    Detach { tab: Id, divider: Id },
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

    // The divider that goes away with a tab: the split holding its leaf.
    fn holder(&self, tab: Id) -> Option<Id> {
        let Pane::Split {
            divider,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        let leaf = |pane: &Pane| matches!(pane, Pane::Tab { tab: id, .. } if *id == tab);
        if leaf(first) || leaf(second) {
            Some(*divider)
        } else {
            first.holder(tab).or_else(|| second.holder(tab))
        }
    }

    // `next` has to be exactly what `detach` makes of this layout for one
    // tab, and still a layout. Anything else that changes the structure (a
    // second tab, a swap, a new pane or divider ID, a resize in the same
    // step) is not a detach. Returns the tab and the divider it takes along.
    fn detached(&self, next: &Self) -> Option<(Id, Id)> {
        if !matches!(next, Pane::Split { .. }) {
            return None;
        }
        let mut kept = BTreeSet::new();
        next.visit(&mut |tab| {
            kept.insert(tab);
        });
        let mut gone = Vec::new();
        self.visit(&mut |tab| {
            if !kept.contains(&tab) {
                gone.push(tab);
            }
        });
        let [tab] = *gone.as_slice() else {
            return None;
        };
        let divider = self.holder(tab)?;
        (self.clone().detach(tab).as_ref() == Some(next)).then_some((tab, divider))
    }

    fn edit(&self, next: &Self) -> Option<Edit> {
        let mut changed = Vec::new();
        if !self.resizes(next, |item| changed.push(item)) {
            let (tab, divider) = self.detached(next)?;
            return Some(Edit::Detach { tab, divider });
        }
        match *changed.as_slice() {
            [change] => Some(Edit::Divider(change)),
            _ => None,
        }
    }

    // `version` only resizes this layout, and leaves `divider` alone.
    fn keeps(&self, version: &Self, divider: Id) -> bool {
        let mut overlap = false;
        self.resizes(version, |other| overlap |= other.id == divider) && !overlap
    }

    /// Replay one local edit over a complete, ordered series of committed
    /// layouts. The edit is a change to one divider, or one tab taken out
    /// with `detach`.
    ///
    /// A committed change to the divider that the edit changes or removes
    /// is a conflict in *any* revision, even if a later edit restored its
    /// original percentage. A detach is only replayed over resizes. A
    /// divider change may also cross one committed detach that does nothing
    /// else, if its divider is still there afterwards. `None` leaves the
    /// edit for review.
    pub fn merge_resize<'a>(
        &self,
        requested: &Pane,
        committed: impl IntoIterator<Item = &'a Pane>,
    ) -> Option<Self> {
        let edit = self.edit(requested)?;
        let guarded = match edit {
            Edit::Divider(change) => change.id,
            Edit::Detach { divider, .. } => divider,
        };
        // This layout without the tab that a committed revision detached.
        let mut shape: Option<Pane> = None;
        let mut last = None;
        for version in committed {
            if !shape.as_ref().unwrap_or(self).keeps(version, guarded) {
                // Two detaches are never combined, so only a divider change
                // crosses a detach, and only one.
                if shape.is_some() || !matches!(edit, Edit::Divider(_)) {
                    return None;
                }
                let (tab, _) = last.unwrap_or(self).detached(version)?;
                let pruned = self.clone().detach(tab)?;
                if !pruned.keeps(version, guarded) {
                    return None;
                }
                shape = Some(pruned);
            }
            last = Some(version);
        }
        let mut merged = last?.clone();
        match edit {
            // This fails if the committed detach removed the divider.
            Edit::Divider(change) => merged
                .set_divider(change.id, change.percent, change.axis)
                .then_some(merged),
            Edit::Detach { tab, .. } => merged.detach(tab),
        }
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

    const BAY: u128 = 1;
    const PIER: u128 = 2;
    const RIDGE: u128 = 3;
    const QUAY: u128 = 4;
    const OUTER: u128 = 11;
    const INNER: u128 = 12;
    const MIDDLE: u128 = 13;
    use Axis::{Horizontal as H, Vertical as V};

    fn id(n: u128) -> Id {
        Id::from_u128(n)
    }

    fn leaf(n: u128) -> Pane {
        Pane::Tab {
            pane: id(n + 100),
            tab: id(n),
        }
    }

    fn join(n: u128, axis: Axis, first_percent: u8, first: Pane, second: Pane) -> Pane {
        Pane::Split {
            divider: id(n),
            axis,
            first_percent,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    // Bay | (Pier / Ridge)
    fn harbor() -> Pane {
        let right = join(INNER, V, 55, leaf(PIER), leaf(RIDGE));
        join(OUTER, H, 40, leaf(BAY), right)
    }

    // Bay | ((Pier / Ridge) | Quay)
    fn wharf() -> Pane {
        let stack = join(INNER, V, 55, leaf(PIER), leaf(RIDGE));
        join(
            OUTER,
            H,
            40,
            leaf(BAY),
            join(MIDDLE, H, 60, stack, leaf(QUAY)),
        )
    }

    fn set(tree: &Pane, divider: u128, percent: u8, axis: Axis) -> Pane {
        let mut tree = tree.clone();
        assert!(tree.set_divider(id(divider), percent, axis));
        tree
    }

    fn without(tree: &Pane, tab: u128) -> Pane {
        tree.clone().detach(id(tab)).unwrap()
    }

    #[test]
    fn a_detach_keeps_committed_changes_to_the_dividers_that_stay() {
        let base = harbor();
        let mine = without(&base, RIDGE);
        let remote = set(&base, OUTER, 30, H);
        let newer = set(&remote, OUTER, 62, V);
        assert_eq!(
            base.merge_resize(&mine, [&remote]),
            Some(join(OUTER, H, 30, leaf(BAY), leaf(PIER)))
        );
        assert_eq!(
            base.merge_resize(&mine, [&remote, &newer]),
            Some(join(OUTER, V, 62, leaf(BAY), leaf(PIER)))
        );
        // The divider that stays may be changed and put back.
        assert_eq!(
            base.merge_resize(&mine, [&remote, &base]),
            Some(mine.clone())
        );
        assert!(base.merge_resize(&mine, []).is_none());

        // Taking out Bay removes the outer divider and keeps the other two.
        let base = wharf();
        let remote = set(&base, INNER, 20, H);
        let newer = set(&remote, MIDDLE, 45, V);
        let stack = join(INNER, H, 20, leaf(PIER), leaf(RIDGE));
        assert_eq!(
            base.merge_resize(&without(&base, BAY), [&remote, &newer]),
            Some(join(MIDDLE, V, 45, stack, leaf(QUAY)))
        );
    }

    #[test]
    fn a_resize_crosses_a_committed_detach_that_keeps_its_divider() {
        let base = harbor();
        let mine = set(&base, OUTER, 30, V);
        assert_eq!(
            base.merge_resize(&mine, [&without(&base, RIDGE)]),
            Some(join(OUTER, V, 30, leaf(BAY), leaf(PIER)))
        );

        // Committed resizes before and after the detach stay as they are,
        // also one to the divider that the committed detach then removed.
        let base = wharf();
        let mine = set(&base, OUTER, 25, H);
        let first = set(&base, INNER, 70, V);
        let second = without(&first, RIDGE);
        let third = set(&second, MIDDLE, 45, V);
        let right = join(MIDDLE, V, 45, leaf(PIER), leaf(QUAY));
        assert_eq!(
            base.merge_resize(&mine, [&first, &second, &third]),
            Some(join(OUTER, H, 25, leaf(BAY), right))
        );

        // An inner divider survives the removal of the outer one.
        let mine = set(&base, INNER, 20, H);
        let stack = join(INNER, H, 20, leaf(PIER), leaf(RIDGE));
        assert_eq!(
            base.merge_resize(&mine, [&without(&base, BAY)]),
            Some(join(MIDDLE, H, 60, stack, leaf(QUAY)))
        );
    }

    #[test]
    fn a_change_to_the_divider_that_a_detach_removes_requires_review() {
        let base = harbor();
        let detach = without(&base, RIDGE);
        let inner = set(&base, INNER, 70, V);
        let turned = set(&base, INNER, 55, H);
        assert!(base.merge_resize(&detach, [&inner]).is_none());
        assert!(base.merge_resize(&detach, [&turned]).is_none());
        assert!(base.merge_resize(&detach, [&inner, &base]).is_none());
        let both = set(&inner, OUTER, 30, H);
        assert!(base.merge_resize(&detach, [&inner, &both]).is_none());
        assert!(base.merge_resize(&inner, [&detach]).is_none());

        let outer = set(&base, OUTER, 30, H);
        let stack = without(&base, BAY);
        assert!(base.merge_resize(&outer, [&stack]).is_none());
        assert!(base.merge_resize(&stack, [&outer]).is_none());
    }

    #[test]
    fn a_detach_does_not_hide_another_change_to_the_requested_divider() {
        let base = wharf();
        let mine = set(&base, OUTER, 25, H);
        let moved = set(&base, OUTER, 50, H);
        let gone = without(&base, RIDGE);
        let after = set(&gone, OUTER, 50, H);
        assert!(base.merge_resize(&mine, [&moved, &base, &gone]).is_none());
        let late = without(&moved, RIDGE);
        assert!(base.merge_resize(&mine, [&moved, &late]).is_none());
        assert!(base.merge_resize(&mine, [&gone, &after]).is_none());
        assert!(base.merge_resize(&mine, [&gone, &after, &gone]).is_none());
        let other = set(&gone, MIDDLE, 45, H);
        assert!(base.merge_resize(&mine, [&gone, &other]).is_some());
    }

    #[test]
    fn a_second_detach_or_a_detach_with_another_change_requires_review() {
        let base = wharf();
        let mine = without(&base, RIDGE);
        let resize = set(&base, OUTER, 30, H);

        // Another device's detach, of another tab or of the same one.
        assert!(base.merge_resize(&mine, [&without(&base, QUAY)]).is_none());
        assert!(base.merge_resize(&mine, [&mine]).is_none());
        let late = without(&resize, QUAY);
        assert!(base.merge_resize(&mine, [&resize, &late]).is_none());
        let two = without(&mine, QUAY);
        assert!(base.merge_resize(&resize, [&mine, &two]).is_none());
        assert!(base.merge_resize(&two, [&resize]).is_none());
        assert!(base.merge_resize(&resize, [&two]).is_none());

        // A detach and a resize in one step, on either side.
        let mixed = set(&mine, MIDDLE, 45, H);
        assert!(base.merge_resize(&resize, [&mixed]).is_none());
        assert!(base.merge_resize(&mixed, [&resize]).is_none());

        // A swap, a new pane ID or a new divider ID along with the detach.
        let right = join(MIDDLE, H, 60, leaf(PIER), leaf(QUAY));
        let swapped = join(OUTER, H, 40, right.clone(), leaf(BAY));
        let pane = Pane::Tab {
            pane: id(999),
            tab: id(BAY),
        };
        let replaced = join(OUTER, H, 40, pane, right);
        let right = join(99, H, 60, leaf(PIER), leaf(QUAY));
        let renamed = join(OUTER, H, 40, leaf(BAY), right);
        for other in [&swapped, &replaced, &renamed] {
            assert!(base.merge_resize(&resize, [other]).is_none());
            assert!(base.merge_resize(other, [&resize]).is_none());
        }

        // A tab that was taken out and put back is not the same layout.
        let mut again = mine.clone();
        assert!(again.split(id(PIER), id(RIDGE), V, id(INNER), id(RIDGE + 100)));
        assert!(base.merge_resize(&resize, [&mine, &again]).is_none());
    }

    #[test]
    fn a_detach_that_leaves_one_pane_is_not_replayed() {
        let pair = join(INNER, V, 55, leaf(PIER), leaf(RIDGE));
        let resize = set(&pair, INNER, 30, V);
        assert!(pair.merge_resize(&leaf(PIER), [&pair]).is_none());
        assert!(pair.merge_resize(&resize, [&leaf(PIER)]).is_none());
        let base = harbor();
        let outer = set(&base, OUTER, 30, H);
        assert!(base.merge_resize(&outer, [&leaf(BAY)]).is_none());
    }
}
