use crate::layout::TabId;

#[derive(Default)]
pub struct Selection {
    tabs: Vec<TabId>,
    anchor: Option<TabId>,
}

impl Selection {
    pub fn click(&mut self, tab: TabId) {
        self.tabs = vec![tab];
        self.anchor = Some(tab);
    }

    pub fn toggle(&mut self, tab: TabId) {
        if self.contains(tab) {
            self.tabs.retain(|t| *t != tab);
        } else {
            self.tabs.push(tab);
        }
    }

    pub fn extend(&mut self, tab: TabId, order: &[TabId]) {
        let position = |id: TabId| order.iter().position(|t| *t == id);
        let range = self.anchor.and_then(position).zip(position(tab));
        self.tabs = match range {
            Some((a, b)) => order[a.min(b)..=a.max(b)].to_vec(),
            None => vec![tab],
        };
    }

    pub fn contains(&self, tab: TabId) -> bool {
        self.tabs.contains(&tab)
    }

    pub fn targets(&self, clicked: TabId, order: &[TabId]) -> Vec<TabId> {
        if !self.contains(clicked) {
            return vec![clicked];
        }
        order
            .iter()
            .copied()
            .filter(|tab| self.contains(*tab))
            .collect()
    }

    pub fn forget(&mut self, tab: TabId) {
        self.tabs.retain(|t| *t != tab);
        if self.anchor == Some(tab) {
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
        assert!(!s.contains(TabId(1)));
        assert!(s.contains(TabId(2)));
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut s = Selection::default();
        s.click(TabId(1));
        s.toggle(TabId(3));
        assert!(s.contains(TabId(3)));
        s.toggle(TabId(3));
        assert!(!s.contains(TabId(3)));
        assert!(s.contains(TabId(1)));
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
        assert!(!s.contains(TabId(2)));
        s.extend(TabId(3), &order);
        assert_eq!(s.targets(TabId(3), &order), vec![TabId(3)]);
    }
}
