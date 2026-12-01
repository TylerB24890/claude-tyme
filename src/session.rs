use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::layout::{Item, Layout, TabId};
use crate::shell_integration::write_atomic;

pub struct Session {
    pub entries: Vec<Entry>,
    pub active: usize,
}

pub enum Entry {
    Tab(PathBuf),
    Group {
        name: Option<String>,
        collapsed: bool,
        tabs: Vec<PathBuf>,
    },
}

impl Session {
    pub fn fresh(home: &Path) -> Session {
        Session {
            entries: vec![Entry::Tab(home.to_path_buf())],
            active: 0,
        }
    }

    pub fn capture(layout: &Layout, active: TabId, cwd: impl Fn(TabId) -> PathBuf) -> Session {
        let entries = layout
            .items
            .iter()
            .map(|item| match item {
                Item::Tab(tab) => Entry::Tab(cwd(*tab)),
                Item::Group(group) => Entry::Group {
                    name: group.name.clone(),
                    collapsed: group.collapsed,
                    tabs: group.tabs.iter().map(|tab| cwd(*tab)).collect(),
                },
            })
            .collect();
        let active = layout
            .order()
            .iter()
            .position(|tab| *tab == active)
            .unwrap_or(0);
        Session { entries, active }
    }

    /// Closing the last tab saves a session with no tabs, and that should start fresh rather than restore nothing.
    pub fn load(home: &Path) -> Option<Session> {
        let text = fs::read_to_string(file(home)).ok()?;
        let session = from_json(&serde_json::from_str(&text).ok()?)?;
        session.has_tabs().then_some(session)
    }

    pub fn save(&self, home: &Path) -> io::Result<()> {
        let path = file(home);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(&path, &self.to_json().to_string())
    }

    fn has_tabs(&self) -> bool {
        self.entries.iter().any(|entry| match entry {
            Entry::Tab(_) => true,
            Entry::Group { tabs, .. } => !tabs.is_empty(),
        })
    }

    fn to_json(&self) -> Value {
        let path = |dir: &PathBuf| dir.to_string_lossy().into_owned();
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Tab(dir) => json!({ "tab": path(dir) }),
                Entry::Group {
                    name,
                    collapsed,
                    tabs,
                } => json!({
                    "group": {
                        "name": name,
                        "collapsed": collapsed,
                        "tabs": tabs.iter().map(path).collect::<Vec<_>>(),
                    }
                }),
            })
            .collect();
        json!({ "active": self.active, "entries": entries })
    }
}

pub fn support_dir(home: &Path) -> PathBuf {
    home.join("Library/Application Support/claude-tyme")
}

/// Carries tabs and downloaded servers over from before the app was renamed from tyme-term.
pub fn adopt_old_support_dir(home: &Path) {
    let old = home.join("Library/Application Support/tyme-term");
    let new = support_dir(home);
    if !new.exists() && old.is_dir() {
        let _ = fs::rename(old, new);
    }
}

fn file(home: &Path) -> PathBuf {
    support_dir(home).join("session.json")
}

fn from_json(value: &Value) -> Option<Session> {
    let entries = value["entries"]
        .as_array()?
        .iter()
        .map(entry_from_json)
        .collect::<Option<Vec<_>>>()?;
    let active = value["active"].as_u64().unwrap_or(0) as usize;
    Some(Session { entries, active })
}

fn entry_from_json(value: &Value) -> Option<Entry> {
    if let Some(dir) = value["tab"].as_str() {
        return Some(Entry::Tab(PathBuf::from(dir)));
    }
    let group = &value["group"];
    let tabs = group["tabs"]
        .as_array()?
        .iter()
        .map(|tab| tab.as_str().map(PathBuf::from))
        .collect::<Option<Vec<_>>>()?;
    Some(Entry::Group {
        name: group["name"].as_str().map(str::to_owned),
        collapsed: group["collapsed"].as_bool()?,
        tabs,
    })
}
