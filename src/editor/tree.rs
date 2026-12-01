use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use crate::background::in_background;
use crate::project_files;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

pub type Children = HashMap<PathBuf, Vec<Node>>;

pub enum Loaded {
    All(Children),
    Dir(PathBuf, Vec<Node>),
}

pub struct FileTree {
    pub root: PathBuf,
    pub in_repo: bool,
    children: Children,
    expanded: HashSet<PathBuf>,
    loading: Vec<Receiver<Loaded>>,
    revealing: Option<PathBuf>,
}

fn sort(nodes: &mut [Node]) {
    nodes.sort_by_key(|n| (!n.is_dir, n.name.to_lowercase()));
}

pub fn group_paths(files: &[String]) -> Children {
    let mut children = Children::new();
    let mut seen = HashSet::new();
    for file in files {
        let path = Path::new(file);
        for (index, ancestor) in path.ancestors().enumerate() {
            if ancestor.as_os_str().is_empty() || !seen.insert(ancestor.to_path_buf()) {
                continue;
            }
            let parent = ancestor.parent().unwrap_or(Path::new(""));
            children
                .entry(parent.to_path_buf())
                .or_default()
                .push(Node {
                    name: ancestor
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    path: ancestor.to_path_buf(),
                    is_dir: index > 0,
                });
        }
    }
    for nodes in children.values_mut() {
        sort(nodes);
    }
    children
}

pub fn read_level(root: &Path, dir: &Path) -> Vec<Node> {
    let Ok(entries) = fs::read_dir(root.join(dir)) else {
        return Vec::new();
    };
    let mut nodes: Vec<Node> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let metadata = fs::metadata(entry.path()).ok()?;
            Some(Node {
                path: dir.join(&name),
                name,
                is_dir: metadata.is_dir(),
            })
        })
        .collect();
    sort(&mut nodes);
    nodes
}

impl FileTree {
    pub fn new(root: PathBuf, in_repo: bool) -> FileTree {
        FileTree {
            root: root.canonicalize().unwrap_or(root),
            in_repo,
            children: Children::new(),
            expanded: HashSet::new(),
            loading: Vec::new(),
            revealing: None,
        }
    }

    pub fn apply(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::All(children) => self.children = children,
            Loaded::Dir(dir, nodes) => {
                self.children.insert(dir, nodes);
            }
        }
    }

    pub fn toggle(&mut self, dir: &Path) -> bool {
        if !self.expanded.remove(dir) {
            self.expanded.insert(dir.to_path_buf());
            return !self.in_repo;
        }
        false
    }

    pub fn reveal(&mut self, file: &Path) {
        for dir in file.ancestors().skip(1) {
            if dir.as_os_str().is_empty() {
                break;
            }
            if self.expanded.insert(dir.to_path_buf()) && !self.in_repo {
                self.load_dir(dir.to_path_buf());
            }
        }
        self.revealing = Some(file.to_path_buf());
    }

    /// Waits for folders still loading, so the row can appear before it is given up on.
    pub fn take_reveal_row(&mut self) -> Option<usize> {
        let target = self.revealing.as_ref()?;
        let row = self
            .rows()
            .iter()
            .position(|(_, node)| &node.path == target);
        if row.is_some() || self.loading.is_empty() {
            self.revealing = None;
        }
        row
    }

    pub fn is_expanded(&self, dir: &Path) -> bool {
        self.expanded.contains(dir)
    }

    pub fn rows(&self) -> Vec<(usize, &Node)> {
        let mut rows = Vec::new();
        self.collect_rows(Path::new(""), 0, &mut rows);
        rows
    }

    fn collect_rows<'a>(&'a self, dir: &Path, depth: usize, rows: &mut Vec<(usize, &'a Node)>) {
        for node in self.children.get(dir).into_iter().flatten() {
            rows.push((depth, node));
            if node.is_dir && self.expanded.contains(&node.path) {
                self.collect_rows(&node.path, depth + 1, rows);
            }
        }
    }

    pub fn reload(&mut self) {
        if self.in_repo {
            self.loading.clear();
            let root = self.root.clone();
            self.loading.push(in_background(move || {
                Loaded::All(group_paths(&project_files::list(&root, true)))
            }));
            return;
        }
        let dirs: Vec<PathBuf> = std::iter::once(PathBuf::new())
            .chain(self.expanded.iter().cloned())
            .collect();
        for dir in dirs {
            self.load_dir(dir);
        }
    }

    pub fn load_dir(&mut self, dir: PathBuf) {
        let root = self.root.clone();
        self.loading.push(in_background(move || {
            let nodes = read_level(&root, &dir);
            Loaded::Dir(dir, nodes)
        }));
    }

    pub fn receive(&mut self) -> bool {
        let mut finished = Vec::new();
        self.loading.retain(|receiver| match receiver.try_recv() {
            Ok(loaded) => {
                finished.push(loaded);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for loaded in finished {
            self.apply(loaded);
        }
        !self.loading.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use std::fs;

    fn names(nodes: &[Node]) -> Vec<String> {
        nodes.iter().map(|n| n.name.clone()).collect()
    }

    fn row_list(tree: &FileTree) -> Vec<(String, usize)> {
        tree.rows()
            .into_iter()
            .map(|(depth, node)| (node.name.clone(), depth))
            .collect()
    }

    fn all(files: &[&str]) -> Loaded {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        Loaded::All(group_paths(&files))
    }

    #[test]
    fn group_paths_builds_sorted_folders() {
        let children = group_paths(&[
            "b.md".into(),
            "src/z.rs".into(),
            "src/a/x.rs".into(),
            "A.md".into(),
        ]);
        let names = |dir: &str| {
            children[Path::new(dir)]
                .iter()
                .map(|n| n.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["src", "A.md", "b.md"]);
        assert_eq!(names("src"), ["a", "z.rs"]);
        assert_eq!(names("src/a"), ["x.rs"]);
        assert_eq!(
            children[Path::new("src")][0],
            Node {
                name: "a".into(),
                path: "src/a".into(),
                is_dir: true
            }
        );
    }

    #[test]
    fn read_level_reads_one_level_and_hides_dot_entries() {
        let root = fixture();
        fs::create_dir_all(root.join("d")).unwrap();
        fs::write(root.join("d/inner.txt"), "").unwrap();
        fs::write(root.join("f.txt"), "").unwrap();
        fs::write(root.join(".hidden"), "").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        assert_eq!(
            read_level(&root, Path::new("")),
            [
                Node {
                    name: "d".into(),
                    path: "d".into(),
                    is_dir: true
                },
                Node {
                    name: "f.txt".into(),
                    path: "f.txt".into(),
                    is_dir: false
                },
            ]
        );
    }

    #[test]
    fn read_level_follows_symlinks() {
        let root = fixture();
        fs::create_dir_all(root.join("real")).unwrap();
        fs::write(root.join("real/a.txt"), "").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let top = read_level(&root, Path::new(""));
        assert!(top.iter().any(|n| n.name == "link" && n.is_dir));
        let inside = read_level(&root, Path::new("link"));
        assert_eq!(inside.len(), 1);
        assert_eq!(inside[0].name, "a.txt");
        assert_eq!(inside[0].path, Path::new("link/a.txt"));
    }

    #[test]
    fn read_level_of_a_missing_folder_is_empty() {
        let root = fixture();
        assert!(read_level(&root, Path::new("nope")).is_empty());
    }

    #[test]
    fn rows_descend_only_into_expanded_folders() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        tree.apply(all(&["src/a.rs", "b.md"]));
        assert_eq!(
            row_list(&tree),
            [("src".to_string(), 0), ("b.md".to_string(), 0)]
        );
        assert!(!tree.toggle(Path::new("src")));
        assert_eq!(
            row_list(&tree),
            [
                ("src".to_string(), 0),
                ("a.rs".to_string(), 1),
                ("b.md".to_string(), 0)
            ]
        );
    }

    #[test]
    fn toggle_asks_to_load_an_unread_folder_outside_a_repo() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), false);
        assert!(tree.toggle(Path::new("d")));
        assert!(!tree.toggle(Path::new("d")));
        tree.apply(Loaded::Dir("d".into(), vec![]));
        assert!(tree.toggle(Path::new("d")));
    }

    #[test]
    fn toggle_does_not_ask_to_load_inside_a_repo() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        assert!(!tree.toggle(Path::new("d")));
    }

    #[test]
    fn reload_outside_a_repo_reads_the_root_and_expanded_folders() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), false);
        tree.toggle(Path::new("d"));
        tree.reload();
        assert_eq!(tree.loading.len(), 2);
    }

    #[test]
    fn reload_result_keeps_expanded_folders_and_drops_gone_ones() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        tree.apply(all(&["src/a.rs"]));
        tree.toggle(Path::new("src"));
        tree.apply(all(&["src/a.rs", "src/b.rs"]));
        assert!(row_list(&tree).contains(&("b.rs".to_string(), 1)));
        tree.apply(all(&["c.md"]));
        assert_eq!(row_list(&tree), [("c.md".to_string(), 0)]);
    }

    #[test]
    fn new_canonicalizes_a_symlinked_root() {
        let real = fixture();
        fs::write(real.join("a.md"), "").unwrap();
        let links = fixture();
        let link = links.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let tree = FileTree::new(link.clone(), false);
        assert_eq!(tree.root, fs::canonicalize(&real).unwrap());
        assert_eq!(
            tree.root.join("a.md"),
            fs::canonicalize(link.join("a.md")).unwrap()
        );
    }

    #[test]
    fn repo_reload_drops_older_pending_jobs() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        let (_sender, stale) = std::sync::mpsc::channel();
        tree.loading.push(stale);
        tree.reload();
        assert_eq!(tree.loading.len(), 1);
    }

    #[test]
    fn receive_applies_finished_jobs() {
        let root = fixture();
        fs::write(root.join("f.txt"), "").unwrap();
        let mut tree = FileTree::new(root.to_path_buf(), false);
        tree.reload();
        while tree.receive() {
            std::thread::yield_now();
        }
        assert_eq!(names(&tree.children[Path::new("")]), ["f.txt"]);
    }

    #[test]
    fn reveal_expands_the_folders_above_a_file_and_finds_its_row() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        tree.apply(all(&["src/a/x.rs", "src/b.rs", "c.md"]));
        tree.reveal(Path::new("src/a/x.rs"));
        assert!(tree.is_expanded(Path::new("src")));
        assert!(tree.is_expanded(Path::new("src/a")));
        assert!(tree.loading.is_empty());
        assert_eq!(tree.take_reveal_row(), Some(2));
        assert_eq!(tree.take_reveal_row(), None);
    }

    #[test]
    fn reveal_outside_a_repo_waits_for_folders_to_load() {
        let root = fixture();
        fs::create_dir_all(root.join("d")).unwrap();
        fs::write(root.join("d/inner.txt"), "").unwrap();
        let mut tree = FileTree::new(root.to_path_buf(), false);
        tree.reload();
        tree.reveal(Path::new("d/inner.txt"));
        assert_eq!(tree.loading.len(), 2);
        assert_eq!(tree.take_reveal_row(), None);
        while tree.receive() {
            std::thread::yield_now();
        }
        assert_eq!(tree.take_reveal_row(), Some(1));
    }

    #[test]
    fn take_reveal_row_gives_up_when_nothing_is_loading() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        tree.apply(all(&["a.md"]));
        tree.reveal(Path::new("gone.md"));
        assert_eq!(tree.take_reveal_row(), None);
        tree.apply(all(&["a.md", "gone.md"]));
        assert_eq!(tree.take_reveal_row(), None);
    }
}
