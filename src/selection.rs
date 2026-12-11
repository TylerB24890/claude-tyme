use crate::layout::TabId;

pub struct Selection<T = TabId> {
    tabs: Vec<T>,
    anchor: Option<T>,
}

impl<T> Default for Selection<T> {
    fn default() -> Self {
        Selection {
            tabs: Vec::new(),
            anchor: None,
        }
    }
}

impl<T: Clone + PartialEq> Selection<T> {
    pub fn click(&mut self, tab: T) {
        self.tabs = vec![tab.clone()];
        self.anchor = Some(tab);
    }

    pub fn toggle(&mut self, tab: T) {
        if self.contains(&tab) {
            self.tabs.retain(|t| *t != tab);
        } else {
            self.tabs.push(tab);
        }
    }

    pub fn extend(&mut self, tab: T, order: &[T]) {
        let position = |id: &T| order.iter().position(|t| t == id);
        let range = self.anchor.as_ref().and_then(position).zip(position(&tab));
        self.tabs = match range {
            Some((a, b)) => order[a.min(b)..=a.max(b)].to_vec(),
            None => vec![tab],
        };
    }

    pub fn contains(&self, tab: &T) -> bool {
        self.tabs.contains(tab)
    }

    pub fn targets(&self, clicked: T, order: &[T]) -> Vec<T> {
        if !self.contains(&clicked) {
            return vec![clicked];
        }
        order
            .iter()
            .filter(|tab| self.contains(tab))
            .cloned()
            .collect()
    }

    pub fn forget(&mut self, tab: T) {
        self.tabs.retain(|t| *t != tab);
        if self.anchor.as_ref() == Some(&tab) {
            self.anchor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u64) -> Vec<TabId> {
        (1..=n).map(TabId).collect()
    }

    #[test]
    fn click_selects_only_that_tab() {
        let mut s = Selection::default();
        s.click(TabId(1));
        s.click(TabId(2));
        assert!(!s.contains(&TabId(1)));
        assert!(s.contains(&TabId(2)));
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut s = Selection::default();
        s.click(TabId(1));
        s.toggle(TabId(3));
        assert!(s.contains(&TabId(3)));
        s.toggle(TabId(3));
        assert!(!s.contains(&TabId(3)));
        assert!(s.contains(&TabId(1)));
    }

    #[test]
    fn extend_selects_range_from_anchor() {
        let order = ids(5);
        let mut s = Selection::default();
        s.click(TabId(4));
        s.extend(TabId(2), &order);
        assert_eq!(s.targets(TabId(3), &order), ids(4)[1..].to_vec());
    }

    #[test]
    fn extend_without_anchor_selects_one() {
        let order = ids(3);
        let mut s = Selection::default();
        s.extend(TabId(2), &order);
        assert_eq!(s.targets(TabId(2), &order), vec![TabId(2)]);
    }

    #[test]
    fn targets_ignore_selection_when_clicked_is_outside() {
        let order = ids(4);
        let mut s = Selection::default();
        s.click(TabId(1));
        s.toggle(TabId(2));
        assert_eq!(s.targets(TabId(4), &order), vec![TabId(4)]);
        assert_eq!(s.targets(TabId(2), &order), vec![TabId(1), TabId(2)]);
    }

    #[test]
    fn forget_removes_tab_and_anchor() {
        let order = ids(4);
        let mut s = Selection::default();
        s.click(TabId(2));
        s.forget(TabId(2));
        assert!(!s.contains(&TabId(2)));
        s.extend(TabId(3), &order);
        assert_eq!(s.targets(TabId(3), &order), vec![TabId(3)]);
    }
}
