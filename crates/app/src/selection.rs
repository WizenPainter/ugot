//! Which conversations are selected, the way Finder and Gmail do it: one at a
//! time, or a range from where the last selection began.

use std::collections::HashSet;

#[derive(Default)]
pub struct Selection {
    ids: HashSet<i64>,
    /// What was selected apart from the range being drawn, which may still shrink.
    before: HashSet<i64>,
    anchor: Option<i64>,
    /// The moving end of the range.
    tip: Option<i64>,
}

impl Selection {
    pub fn len(&self) -> usize { self.ids.len() }
    pub fn is_empty(&self) -> bool { self.ids.is_empty() }
    pub fn contains(&self, id: i64) -> bool { self.ids.contains(&id) }
    pub fn clear(&mut self) { *self = Self::default() }
    pub fn iter(&self) -> impl Iterator<Item = i64> + '_ { self.ids.iter().copied() }

    pub fn toggle(&mut self, id: i64) {
        if !self.ids.remove(&id) { self.ids.insert(id); }
        if self.ids.is_empty() { return self.clear() }
        (self.before, self.anchor, self.tip) = (self.ids.clone(), Some(id), Some(id));
    }
    pub fn set(&mut self, ids: impl IntoIterator<Item = i64>) {
        self.clear();
        self.ids = ids.into_iter().collect();
        self.before = self.ids.clone();
    }
    /// Everything between the anchor and `to`, in place of the last range. Without an anchor it starts at `here`.
    pub fn range(&mut self, order: &[i64], here: usize, to: usize) {
        let at = |id: Option<i64>| id.and_then(|id| order.iter().position(|x| *x == id));
        let from = at(self.anchor).unwrap_or(here);
        let (Some(a), Some(b)) = (order.get(from), order.get(to)) else { return };
        (self.anchor, self.tip) = (Some(*a), Some(*b));
        self.ids = self.before.clone();
        self.ids.extend(&order[from.min(to)..=from.max(to)]);
    }
    /// One step up or down from the end of the range, or from `here`. Says where that is.
    pub fn step(&mut self, order: &[i64], here: usize, down: bool) -> Option<usize> {
        let tip = self.tip.and_then(|id| order.iter().position(|x| *x == id));
        // The user went elsewhere since: a new range beside the old one.
        if tip.is_none() { (self.before, self.anchor) = (self.ids.clone(), None) }
        let from = tip.unwrap_or(here);
        let to = if down { from + 1 } else { from.checked_sub(1)? };
        if to >= order.len() { return None }
        self.range(order, from, to);
        Some(to)
    }
    /// The user moved without selecting.
    pub fn moved(&mut self) { self.tip = None }
    pub fn retain(&mut self, there: &HashSet<i64>) {
        self.ids.retain(|id| there.contains(id));
        self.before.retain(|id| there.contains(id));
        if self.ids.is_empty() { self.clear() }
    }
}

#[cfg(test)]
mod tests {
    use super::Selection;
    const LIST: [i64; 6] = [10, 11, 12, 13, 14, 15];
    fn ids(s: &Selection) -> Vec<i64> { let mut v: Vec<i64> = s.iter().collect(); v.sort(); v }

    #[test]
    fn a_new_range_replaces_the_last_one_and_keeps_the_rest() {
        let mut s = Selection::default();
        s.range(&LIST, 1, 3);
        assert_eq!(ids(&s), [11, 12, 13]);
        s.range(&LIST, 5, 0); // still from the first anchor
        assert_eq!(ids(&s), [10, 11]);
        s.toggle(14);
        s.range(&LIST, 0, 5);
        assert_eq!(ids(&s), [10, 11, 14, 15]);
        s.range(&LIST, 0, 13 - 10);
        assert_eq!(ids(&s), [10, 11, 13, 14]);
    }
    #[test]
    fn steps_grow_shrink_and_stop_at_the_ends() {
        let mut s = Selection::default();
        assert_eq!((s.step(&LIST, 2, true), s.step(&LIST, 0, true)), (Some(3), Some(4)));
        assert_eq!(ids(&s), [12, 13, 14]);
        assert_eq!(s.step(&LIST, 0, false), Some(3));
        assert_eq!(ids(&s), [12, 13]);
        s.moved();
        s.step(&LIST, 0, true);
        assert_eq!(ids(&s), [10, 11, 12, 13]);
        s.set([15]);
        s.moved();
        assert_eq!(s.step(&LIST, 5, true), None);
        s.toggle(15);
        assert!(s.is_empty());
    }
}
