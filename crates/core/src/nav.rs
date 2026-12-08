//! Browser-style back/forward history (like Explorer, Dolphin and Finder).

/// Visiting a new place clears the forward list; going back moves the current place onto it.
#[derive(Clone, Debug)]
pub struct NavHistory<T> {
    back: Vec<T>,
    fwd: Vec<T>,
    cap: usize,
}

impl<T> Default for NavHistory<T> {
    fn default() -> Self {
        Self {
            back: Vec::new(),
            fwd: Vec::new(),
            cap: 64,
        }
    }
}

impl<T: PartialEq> NavHistory<T> {
    /// Records leaving `from` for `to` (no entry when both are the same place).
    pub fn visit(&mut self, from: T, to: &T) {
        if from == *to {
            return;
        }
        if self.back.last() != Some(&from) {
            self.back.push(from);
        }
        if self.back.len() > self.cap {
            self.back.remove(0);
        }
        self.fwd.clear();
    }

    /// Steps back to the newest entry that is still `valid`; stale entries are dropped.
    pub fn back(&mut self, current: T, valid: impl Fn(&T) -> bool) -> Option<T> {
        Self::step(&mut self.back, &mut self.fwd, current, valid)
    }

    /// Steps forward again (only after going back without visiting somewhere new).
    pub fn forward(&mut self, current: T, valid: impl Fn(&T) -> bool) -> Option<T> {
        Self::step(&mut self.fwd, &mut self.back, current, valid)
    }

    fn step(
        from: &mut Vec<T>,
        to: &mut Vec<T>,
        current: T,
        valid: impl Fn(&T) -> bool,
    ) -> Option<T> {
        while let Some(target) = from.pop() {
            if valid(&target) && target != current {
                to.push(current);
                return Some(target);
            }
        }
        None
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.fwd.is_empty()
    }

    pub fn clear(&mut self) {
        self.back.clear();
        self.fwd.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::NavHistory;

    #[test]
    fn back_forward_like_a_browser() {
        let mut h = NavHistory::default();
        h.visit("a", &"b");
        h.visit("b", &"c");
        assert_eq!(h.back("c", |_| true), Some("b"));
        assert_eq!(h.back("b", |_| true), Some("a"));
        assert!(!h.can_back());
        assert_eq!(h.forward("a", |_| true), Some("b"));
        assert_eq!(h.forward("b", |_| true), Some("c"));
        assert!(!h.can_forward());
        // Visiting somewhere new after going back drops the forward list.
        assert_eq!(h.back("c", |_| true), Some("b"));
        h.visit("b", &"x");
        assert!(!h.can_forward());
        assert_eq!(h.back("x", |_| true), Some("b"));
    }

    #[test]
    fn stale_entries_are_skipped_and_same_place_is_ignored() {
        let mut h = NavHistory::default();
        h.visit("a", &"a");
        assert!(!h.can_back());
        h.visit("a", &"gone");
        h.visit("gone", &"c");
        assert_eq!(h.back("c", |p| *p != "gone"), Some("a"));
        assert_eq!(h.forward("a", |_| true), Some("c"));
        let mut empty: NavHistory<&str> = NavHistory::default();
        assert_eq!(empty.back("x", |_| false), None);
        assert!(!empty.can_forward(), "a failed step records nothing");
    }

    #[test]
    fn history_is_capped() {
        let mut h = NavHistory::default();
        for i in 0..100 {
            h.visit(i, &(i + 1));
        }
        let mut n = 0;
        let mut cur = 100;
        while let Some(p) = h.back(cur, |_| true) {
            cur = p;
            n += 1;
        }
        assert_eq!(n, 64);
    }
}
