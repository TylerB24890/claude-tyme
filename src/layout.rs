#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TabId(pub u64);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GroupId(pub u64);

pub struct Group {
    pub id: GroupId,
    pub tabs: Vec<TabId>,
    pub collapsed: bool,
    pub name: Option<String>,
}

pub enum Item {
    Tab(TabId),
    Group(Group),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    BeforeTab(TabId),
    AfterTab(TabId),
    BeforeGroup(GroupId),
    IntoGroup(GroupId),
    End,
}

#[derive(Default)]
pub struct Layout {
    pub items: Vec<Item>,
    next_tab: u64,
    next_group: u64,
}

impl Layout {
    pub fn new_tab_id(&mut self) -> TabId {
        self.next_tab += 1;
        TabId(self.next_tab)
    }

    pub fn new_group(&mut self) -> GroupId {
        let id = self.next_group_id();
        self.items.push(empty_group(id));
        id
    }

    pub fn insert(&mut self, tab: TabId, place: Place) {
        let index = match place {
            Place::BeforeTab(anchor) | Place::AfterTab(anchor) => {
                let offset = usize::from(matches!(place, Place::AfterTab(_)));
                match self.locate(anchor) {
                    Some((i, Some(j))) => {
                        if let Item::Group(group) = &mut self.items[i] {
                            group.tabs.insert(j + offset, tab);
                        }
                        return;
                    }
                    Some((i, None)) => i + offset,
                    None => self.items.len(),
                }
            }
            Place::BeforeGroup(id) => self.group_index(id).unwrap_or(self.items.len()),
            Place::IntoGroup(id) => match self.group_mut(id) {
                Some(group) => {
                    group.tabs.push(tab);
                    return;
                }
                None => self.items.len(),
            },
            Place::End => self.items.len(),
        };
        self.items.insert(index, Item::Tab(tab));
    }

    pub fn remove(&mut self, tab: TabId) {
        match self.locate(tab) {
            Some((i, Some(j))) => {
                if let Item::Group(group) = &mut self.items[i] {
                    group.tabs.remove(j);
                }
            }
            Some((i, None)) => {
                self.items.remove(i);
            }
            None => {}
        }
    }

    pub fn order(&self) -> Vec<TabId> {
        let mut order = Vec::new();
        for item in &self.items {
            match item {
                Item::Tab(tab) => order.push(*tab),
                Item::Group(group) => order.extend(&group.tabs),
            }
        }
        order
    }

    pub fn visible_order(&self) -> Vec<TabId> {
        let mut order = Vec::new();
        for item in &self.items {
            match item {
                Item::Tab(tab) => order.push(*tab),
                Item::Group(group) if !group.collapsed => order.extend(&group.tabs),
                Item::Group(_) => {}
            }
        }
        order
    }

    pub fn reveal(&mut self, tab: TabId) {
        if let Some(group) = self.group_of(tab).and_then(|id| self.group_mut(id)) {
            group.collapsed = false;
        }
    }

    pub fn nth(&self, n: usize) -> Option<TabId> {
        self.order().get(n.checked_sub(1)?).copied()
    }

    pub fn group_of(&self, tab: TabId) -> Option<GroupId> {
        match self.locate(tab)? {
            (i, Some(_)) => match &self.items[i] {
                Item::Group(group) => Some(group.id),
                Item::Tab(_) => None,
            },
            (_, None) => None,
        }
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.items.iter().find_map(|item| match item {
            Item::Group(group) if group.id == id => Some(group),
            _ => None,
        })
    }

    pub fn toggle_collapsed(&mut self, id: GroupId) {
        if let Some(group) = self.group_mut(id) {
            group.collapsed = !group.collapsed;
        }
    }

    pub fn rename_group(&mut self, id: GroupId, name: &str) {
        if let Some(group) = self.group_mut(id) {
            let name = name.trim();
            group.name = (!name.is_empty()).then(|| name.to_owned());
        }
    }

    pub fn create_group(&mut self, tabs: &[TabId]) -> Option<GroupId> {
        let members: Vec<TabId> = self
            .order()
            .into_iter()
            .filter(|tab| tabs.contains(tab))
            .collect();
        let index = match self.locate(*members.first()?)? {
            (i, None) => i,
            (i, Some(_)) => i + 1,
        };
        let id = self.next_group_id();
        self.items.insert(index, empty_group(id));
        for tab in &members {
            self.remove(*tab);
        }
        if let Some(group) = self.group_mut(id) {
            group.tabs = members;
        }
        Some(id)
    }

    pub fn ungroup(&mut self, tab: TabId) {
        if let Some((i, Some(_))) = self.locate(tab) {
            self.remove(tab);
            self.items.insert(i + 1, Item::Tab(tab));
        }
    }

    pub fn remove_group(&mut self, id: GroupId) {
        let Some(i) = self.group_index(id) else {
            return;
        };
        if let Item::Group(group) = self.items.remove(i) {
            self.items
                .splice(i..i, group.tabs.into_iter().map(Item::Tab));
        }
    }

    pub fn move_tab(&mut self, tab: TabId, place: Place) {
        let onto_itself = matches!(place, Place::BeforeTab(t) | Place::AfterTab(t) if t == tab);
        if onto_itself || self.locate(tab).is_none() {
            return;
        }
        self.remove(tab);
        self.insert(tab, place);
    }

    pub fn move_group(&mut self, id: GroupId, place: Place) {
        let onto_itself = match place {
            Place::BeforeTab(t) | Place::AfterTab(t) => self.group_of(t) == Some(id),
            Place::BeforeGroup(g) | Place::IntoGroup(g) => g == id,
            Place::End => false,
        };
        let Some(i) = self.group_index(id) else {
            return;
        };
        if onto_itself {
            return;
        }
        let item = self.items.remove(i);
        let index = match place {
            Place::BeforeTab(t) => self.locate(t).map(|(i, _)| i),
            Place::AfterTab(t) => self
                .locate(t)
                .map(|(i, j)| if j.is_some() { i } else { i + 1 }),
            Place::BeforeGroup(g) | Place::IntoGroup(g) => self.group_index(g),
            Place::End => None,
        };
        self.items.insert(index.unwrap_or(self.items.len()), item);
    }

    pub fn next_after_close(&self, tab: TabId) -> Option<TabId> {
        let order = self.order();
        let i = order.iter().position(|t| *t == tab)?;
        order
            .get(i + 1)
            .or_else(|| order.get(i.checked_sub(1)?))
            .copied()
    }

    fn next_group_id(&mut self) -> GroupId {
        self.next_group += 1;
        GroupId(self.next_group)
    }

    /// The item index of `tab`, plus its index inside a group when it is grouped.
    fn locate(&self, tab: TabId) -> Option<(usize, Option<usize>)> {
        self.items
            .iter()
            .enumerate()
            .find_map(|(i, item)| match item {
                Item::Tab(t) if *t == tab => Some((i, None)),
                Item::Group(group) => group
                    .tabs
                    .iter()
                    .position(|t| *t == tab)
                    .map(|j| (i, Some(j))),
                Item::Tab(_) => None,
            })
    }

    fn group_index(&self, id: GroupId) -> Option<usize> {
        self.items
            .iter()
            .position(|item| matches!(item, Item::Group(group) if group.id == id))
    }

    fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.items.iter_mut().find_map(|item| match item {
            Item::Group(group) if group.id == id => Some(group),
            _ => None,
        })
    }
}

fn empty_group(id: GroupId) -> Item {
    Item::Group(Group {
        id,
        tabs: Vec::new(),
        collapsed: false,
        name: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(n: usize) -> (Layout, Vec<TabId>) {
        let mut layout = Layout::default();
        let tabs = (0..n)
            .map(|_| {
                let tab = layout.new_tab_id();
                layout.insert(tab, Place::End);
                tab
            })
            .collect();
        (layout, tabs)
    }

    fn shape(layout: &Layout) -> String {
        let ids = |tabs: &[TabId]| {
            tabs.iter()
                .map(|tab| tab.0.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        layout
            .items
            .iter()
            .map(|item| match item {
                Item::Tab(tab) => tab.0.to_string(),
                Item::Group(group) => format!("[{}]", ids(&group.tabs)),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn order_flattens_groups() {
        let (mut l, t) = setup(4);
        l.create_group(&[t[1], t[2]]);
        assert_eq!(shape(&l), "1 [2 3] 4");
        assert_eq!(l.order(), t);
    }

    #[test]
    fn visible_order_skips_collapsed_groups() {
        let (mut l, t) = setup(4);
        let g = l.create_group(&[t[1], t[2]]).unwrap();
        l.toggle_collapsed(g);
        assert_eq!(l.visible_order(), vec![t[0], t[3]]);
        l.toggle_collapsed(g);
        assert_eq!(l.visible_order(), t);
    }

    #[test]
    fn reveal_expands_the_tabs_group() {
        let (mut l, t) = setup(3);
        let g = l.create_group(&[t[1]]).unwrap();
        l.toggle_collapsed(g);
        l.reveal(t[0]);
        assert!(l.group(g).unwrap().collapsed);
        l.reveal(t[1]);
        assert!(!l.group(g).unwrap().collapsed);
    }

    #[test]
    fn nth_counts_collapsed_groups() {
        let (mut l, t) = setup(4);
        let g = l.create_group(&[t[1], t[2]]).unwrap();
        l.toggle_collapsed(g);
        assert_eq!(l.nth(3), Some(t[2]));
        assert_eq!(l.nth(1), Some(t[0]));
        assert_eq!(l.nth(7), None);
        assert_eq!(l.nth(0), None);
    }

    #[test]
    fn insert_after_lands_in_anchor_group() {
        let (mut l, t) = setup(4);
        l.create_group(&[t[1], t[2]]);
        let n = l.new_tab_id();
        l.insert(n, Place::AfterTab(t[1]));
        assert_eq!(shape(&l), "1 [2 5 3] 4");
    }

    #[test]
    fn create_group_keeps_sidebar_order() {
        let (mut l, t) = setup(4);
        l.create_group(&[t[3], t[1]]);
        assert_eq!(shape(&l), "1 [2 4] 3");
    }

    #[test]
    fn create_group_from_grouped_tab_goes_after_its_group() {
        let (mut l, t) = setup(4);
        l.create_group(&[t[1], t[2]]);
        l.create_group(&[t[2], t[3]]);
        assert_eq!(shape(&l), "1 [2] [3 4]");
    }

    #[test]
    fn create_group_ignores_unknown_tabs() {
        let (mut l, t) = setup(3);
        assert_eq!(l.create_group(&[TabId(99)]), None);
        l.create_group(&[TabId(99), t[1]]);
        assert_eq!(shape(&l), "1 [2] 3");
    }

    #[test]
    fn remove_keeps_empty_group() {
        let (mut l, t) = setup(3);
        l.create_group(&[t[1]]);
        l.remove(t[1]);
        assert_eq!(shape(&l), "1 [] 3");
    }

    #[test]
    fn new_group_is_empty_at_end() {
        let (mut l, _) = setup(2);
        l.new_group();
        assert_eq!(shape(&l), "1 2 []");
    }

    #[test]
    fn ungroup_places_tab_after_group() {
        let (mut l, t) = setup(4);
        l.create_group(&[t[1], t[2]]);
        l.ungroup(t[1]);
        assert_eq!(shape(&l), "1 [3] 2 4");
    }

    #[test]
    fn remove_group_keeps_tabs_in_place() {
        let (mut l, t) = setup(4);
        let g = l.create_group(&[t[1], t[2]]).unwrap();
        l.remove_group(g);
        assert_eq!(shape(&l), "1 2 3 4");
    }

    #[test]
    fn move_tab_in_and_out_of_groups() {
        let (mut l, t) = setup(4);
        let g = l.create_group(&[t[1], t[2]]).unwrap();
        l.move_tab(t[3], Place::IntoGroup(g));
        assert_eq!(shape(&l), "1 [2 3 4]");
        l.move_tab(t[1], Place::End);
        assert_eq!(shape(&l), "1 [3 4] 2");
        l.move_tab(t[0], Place::AfterTab(t[2]));
        assert_eq!(shape(&l), "[3 1 4] 2");
        l.move_tab(t[3], Place::BeforeGroup(g));
        assert_eq!(shape(&l), "4 [3 1] 2");
    }

    #[test]
    fn move_tab_relative_to_itself_is_noop() {
        let (mut l, t) = setup(3);
        l.move_tab(t[1], Place::BeforeTab(t[1]));
        l.move_tab(t[1], Place::AfterTab(t[1]));
        assert_eq!(shape(&l), "1 2 3");
    }

    #[test]
    fn move_group_reorders() {
        let (mut l, t) = setup(4);
        let g = l.create_group(&[t[1], t[2]]).unwrap();
        l.move_group(g, Place::End);
        assert_eq!(shape(&l), "1 4 [2 3]");
        l.move_group(g, Place::BeforeTab(t[0]));
        assert_eq!(shape(&l), "[2 3] 1 4");
    }

    #[test]
    fn move_group_onto_own_tab_is_noop() {
        let (mut l, t) = setup(4);
        let g = l.create_group(&[t[1], t[2]]).unwrap();
        l.move_group(g, Place::BeforeTab(t[2]));
        l.move_group(g, Place::IntoGroup(g));
        assert_eq!(shape(&l), "1 [2 3] 4");
    }

    #[test]
    fn next_after_close_prefers_next_then_previous() {
        let (l, t) = setup(3);
        assert_eq!(l.next_after_close(t[1]), Some(t[2]));
        assert_eq!(l.next_after_close(t[2]), Some(t[1]));
        let (l, t) = setup(1);
        assert_eq!(l.next_after_close(t[0]), None);
    }
}
