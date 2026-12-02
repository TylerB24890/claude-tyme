use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::process::Command;

pub const WALK_LIMIT: usize = 10_000;

pub fn list(root: &Path, in_repo: bool) -> Vec<String> {
    in_repo
        .then(|| git_files(root, &["--cached"]))
        .flatten()
        .unwrap_or_else(|| walk(root, WALK_LIMIT))
}

/// Ignored folders end in `/` and stand for everything inside them. Git also lists an ignored folder that sits inside another one, so those are dropped.
pub fn ignored(root: &Path) -> Vec<String> {
    let mut paths = git_files(root, &["--ignored", "--directory"]).unwrap_or_default();
    let dirs: Vec<String> = paths.iter().filter(|p| p.ends_with('/')).cloned().collect();
    paths.retain(|path| {
        !dirs
            .iter()
            .any(|dir| path != dir && path.starts_with(dir.as_str()))
    });
    paths
}

fn git_files(root: &Path, args: &[&str]) -> Option<Vec<String>> {
    let output = Command::new("git")
        .arg("ls-files")
        .args(args)
        .args(["--others", "--exclude-standard", "-z"])
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

fn walk(root: &Path, limit: usize) -> Vec<String> {
    let mut files = Vec::new();
    let mut queue = VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    queue.push_back(path);
                }
            } else if file_type.is_file() {
                if let Ok(relative) = path.strip_prefix(root) {
                    files.push(relative.to_string_lossy().into_owned());
                }
                if files.len() >= limit {
                    return files;
                }
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture, git};
    use std::fs;

    #[test]
    fn walk_skips_dot_folders_and_keeps_dot_files() {
        let root = fixture();
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("a/b.txt"), "").unwrap();
        fs::write(root.join(".git/x"), "").unwrap();
        fs::write(root.join(".env"), "").unwrap();
        let mut files = walk(&root, WALK_LIMIT);
        files.sort();
        assert_eq!(files, vec![".env", "a/b.txt"]);
    }

    #[test]
    fn walk_stops_at_the_limit() {
        let root = fixture();
        for name in ["a", "b", "c"] {
            fs::write(root.join(name), "").unwrap();
        }
        assert_eq!(walk(&root, 2).len(), 2);
    }

    #[test]
    fn list_in_a_repo_skips_gitignored_files() {
        let root = fixture();
        git(&root, &["init", "-q"]);
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("target/out"), "").unwrap();
        fs::write(root.join("main.rs"), "").unwrap();
        fs::create_dir_all(root.join("docs/inner")).unwrap();
        fs::write(root.join("docs/inner/a"), "").unwrap();
        fs::write(root.join(".gitignore"), "target/\ndocs/inner\n").unwrap();
        let mut files = list(&root, true);
        files.sort();
        assert_eq!(files, vec![".gitignore", "main.rs"]);
        let mut ignored = ignored(&root);
        ignored.sort();
        assert_eq!(ignored, vec!["docs/", "target/"]);
    }
}
