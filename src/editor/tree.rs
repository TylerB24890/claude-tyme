use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use crate::background::in_background;
use crate::project_files;
use crate::selection::Selection;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub ignored: bool,
}

pub type Children = HashMap<PathBuf, Vec<Node>>;

pub enum Loaded {
    All(Children),
    Dir(PathBuf, Vec<Node>),
}

pub struct FileTree {
    pub root: PathBuf,
    pub in_repo: bool,
    pub selection: Selection<PathBuf>,
    children: Children,
    expanded: HashSet<PathBuf>,
    loading: Vec<Receiver<Loaded>>,
    revealing: Option<PathBuf>,
}

fn sort(nodes: &mut [Node]) {
    nodes.sort_by_key(|n| (!n.is_dir, n.name.to_lowercase()));
}

pub fn group_paths(files: &[String], ignored: &[String]) -> Children {
    let mut children = Children::new();
    let mut seen = HashSet::new();
    let entries = files
        .iter()
        .map(|file| (file, false))
        .chain(ignored.iter().map(|file| (file, true)));
    for (file, is_ignored) in entries {
        let path = Path::new(file.trim_end_matches('/'));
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
                    is_dir: index > 0 || file.ends_with('/'),
                    ignored: index == 0 && is_ignored,
                });
        }
    }
    for nodes in children.values_mut() {
        sort(nodes);
    }
    children
}

pub fn read_level(root: &Path, dir: &Path, ignored: bool) -> Vec<Node> {
    let Ok(entries) = fs::read_dir(root.join(dir)) else {
        return Vec::new();
    };
    let mut nodes: Vec<Node> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                return None;
            }
            let metadata = fs::metadata(entry.path()).ok()?;
            Some(Node {
                path: dir.join(&name),
                name,
                is_dir: metadata.is_dir(),
                ignored,
            })
        })
        .collect();
    sort(&mut nodes);
    nodes
}

/// Git lists files only, so a folder with nothing in it is read from disk.
fn add_empty_folders(root: &Path, dir: &Path, children: &mut Children) {
    let empty: Vec<Node> = read_level(root, dir, false)
        .into_iter()
        .filter(|node| {
            node.is_dir
                && fs::read_dir(root.join(&node.path))
                    .is_ok_and(|mut inside| inside.next().is_none())
        })
        .collect();
    if empty.is_empty() {
        return;
    }
    let nodes = children.entry(dir.to_path_buf()).or_default();
    for node in empty {
        if !nodes.iter().any(|known| known.path == node.path) {
            nodes.push(node);
        }
    }
    sort(nodes);
}

impl FileTree {
    pub fn new(root: PathBuf, in_repo: bool) -> FileTree {
        FileTree {
            root: root.canonicalize().unwrap_or(root),
            in_repo,
            selection: Selection::default(),
            children: Children::new(),
            expanded: HashSet::new(),
            loading: Vec::new(),
            revealing: None,
        }
    }

    pub fn apply(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::All(children) => self.children.extend(children),
            Loaded::Dir(dir, nodes) => {
                self.children.insert(dir, nodes);
            }
        }
    }

    pub fn toggle(&mut self, dir: &Path) -> bool {
        if !self.expanded.remove(dir) {
            self.expanded.insert(dir.to_path_buf());
            return !self.in_repo || self.is_ignored(dir);
        }
        false
    }

    /// In a repo, folders git doesn't list are read by the reload, so a disk read can't land after it and replace a listed folder.
    pub fn reveal(&mut self, file: &Path) {
        let mut unlisted = false;
        for dir in file.ancestors().skip(1) {
            if dir.as_os_str().is_empty() {
                break;
            }
            if !self.expanded.insert(dir.to_path_buf()) {
                continue;
            }
            if !self.in_repo {
                self.load_dir(dir.to_path_buf());
            } else if !self.children.contains_key(dir) {
                unlisted = true;
            }
        }
        if unlisted {
            self.reload();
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

    fn is_ignored(&self, path: &Path) -> bool {
        let parent = path.parent().unwrap_or(Path::new(""));
        self.children
            .get(parent)
            .into_iter()
            .flatten()
            .any(|node| node.path == path && node.ignored)
    }

    pub fn is_expanded(&self, dir: &Path) -> bool {
        self.expanded.contains(dir)
    }

    pub fn rows(&self) -> Vec<(usize, &Node)> {
        let mut rows = Vec::new();
        self.collect_rows(Path::new(""), 0, &mut rows);
        rows
    }

    /// The selected rows as full paths in row order, leaving out rows inside a selected folder.
    pub fn selected(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = Vec::new();
        for (_, node) in self.rows() {
            let path = self.root.join(&node.path);
            if self.selection.contains(&path)
                && !paths.last().is_some_and(|kept| path.starts_with(kept))
            {
                paths.push(path);
            }
        }
        paths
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
            let expanded = self.expanded.clone();
            self.loading.push(in_background(move || {
                let mut children = group_paths(
                    &project_files::list(&root, true),
                    &project_files::ignored(&root),
                );
                for dir in expanded.iter() {
                    children
                        .entry(dir.clone())
                        .or_insert_with(|| read_level(&root, dir, true));
                }
                for dir in std::iter::once(PathBuf::new()).chain(expanded) {
                    add_empty_folders(&root, &dir, &mut children);
                }
                Loaded::All(children)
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

    /// In a repo only ignored folders are read from disk, so everything read there is ignored.
    pub fn load_dir(&mut self, dir: PathBuf) {
        let root = self.root.clone();
        let in_repo = self.in_repo;
        self.loading.push(in_background(move || {
            let nodes = read_level(&root, &dir, in_repo);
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
    use crate::test_support::{fixture, git};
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
        Loaded::All(group_paths(&files, &[]))
    }

    #[test]
    fn group_paths_builds_sorted_folders() {
        let children = group_paths(
            &[
                "b.md".into(),
                "src/z.rs".into(),
                "src/a/x.rs".into(),
                "A.md".into(),
            ],
            &["target/".into(), "src/a.log".into()],
        );
        let names = |dir: &str| {
            children[Path::new(dir)]
                .iter()
                .map(|n| n.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["src", "target", "A.md", "b.md"]);
        assert_eq!(names("src"), ["a", "a.log", "z.rs"]);
        assert_eq!(names("src/a"), ["x.rs"]);
        assert_eq!(
            children[Path::new("src")][0],
            Node {
                name: "a".into(),
                path: "src/a".into(),
                is_dir: true,
                ignored: false
            }
        );
        assert_eq!(
            children[Path::new("")][1],
            Node {
                name: "target".into(),
                path: "target".into(),
                is_dir: true,
                ignored: true
            }
        );
        assert!(children[Path::new("src")][1].ignored);
    }

    #[test]
    fn read_level_reads_one_level_and_hides_only_git() {
        let root = fixture();
        fs::create_dir_all(root.join("d")).unwrap();
        fs::write(root.join("d/inner.txt"), "").unwrap();
        fs::write(root.join("f.txt"), "").unwrap();
        fs::write(root.join(".hidden"), "").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        assert_eq!(
            read_level(&root, Path::new(""), true),
            [
                Node {
                    name: "d".into(),
                    path: "d".into(),
                    is_dir: true,
                    ignored: true
                },
                Node {
                    name: ".hidden".into(),
                    path: ".hidden".into(),
                    is_dir: false,
                    ignored: true
                },
                Node {
                    name: "f.txt".into(),
                    path: "f.txt".into(),
                    is_dir: false,
                    ignored: true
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
        let top = read_level(&root, Path::new(""), false);
        assert!(top.iter().any(|n| n.name == "link" && n.is_dir));
        let inside = read_level(&root, Path::new("link"), false);
        assert_eq!(inside.len(), 1);
        assert_eq!(inside[0].name, "a.txt");
        assert_eq!(inside[0].path, Path::new("link/a.txt"));
    }

    #[test]
    fn read_level_of_a_missing_folder_is_empty() {
        let root = fixture();
        assert!(read_level(&root, Path::new("nope"), false).is_empty());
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
        let order: Vec<PathBuf> = ["src", "src/a.rs", "b.md"]
            .iter()
            .map(|path| tree.root.join(path))
            .collect();
        tree.selection.click(order[2].clone());
        tree.selection.extend(order[0].clone(), &order);
        assert_eq!(tree.selected(), [order[0].clone(), order[2].clone()]);
        tree.selection.toggle(order[0].clone());
        assert_eq!(tree.selected(), order[1..]);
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
    fn toggle_inside_a_repo_asks_to_load_only_ignored_folders() {
        let dir = fixture();
        let mut tree = FileTree::new(dir.to_path_buf(), true);
        tree.apply(Loaded::All(group_paths(
            &["d/a.rs".into()],
            &["target/".into()],
        )));
        assert!(!tree.toggle(Path::new("d")));
        assert!(tree.toggle(Path::new("target")));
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
    fn reveal_in_a_repo_reads_ignored_folders_from_disk() {
        let root = fixture();
        git(&root, &["init", "-q"]);
        fs::create_dir_all(root.join("target/sub")).unwrap();
        fs::write(root.join("target/sub/out"), "").unwrap();
        fs::create_dir(root.join("zz")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n").unwrap();
        let mut tree = FileTree::new(root.to_path_buf(), true);
        tree.reload();
        tree.reveal(Path::new("target/sub/out"));
        while tree.receive() {
            std::thread::yield_now();
        }
        assert_eq!(tree.take_reveal_row(), Some(2));
        assert!(tree.rows()[2].1.ignored);
        assert_eq!(tree.rows()[3].1.path, Path::new("zz"));
        assert!(!tree.rows()[3].1.ignored);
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
