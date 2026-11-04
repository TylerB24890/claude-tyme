use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Debug)]
pub struct RepoInfo {
    pub root: PathBuf,
    pub branch: String,
}

pub fn repo_info(dir: &Path) -> Option<RepoInfo> {
    let root = dir.ancestors().find(|d| d.join(".git").exists())?;
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let contents = fs::read_to_string(&dot_git).ok()?;
        root.join(contents.strip_prefix("gitdir:")?.trim())
    };
    let branch = parse_head(&fs::read_to_string(git_dir.join("HEAD")).ok()?)?;
    Some(RepoInfo {
        root: root.to_path_buf(),
        branch,
    })
}

pub fn parse_head(contents: &str) -> Option<String> {
    let contents = contents.trim();
    if let Some(branch) = contents.strip_prefix("ref: refs/heads/") {
        return Some(branch.to_owned());
    }
    let is_hash =
        matches!(contents.len(), 40 | 64) && contents.chars().all(|c| c.is_ascii_hexdigit());
    is_hash.then(|| contents[..7].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("tyme-git-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn parse_head_branch() {
        assert_eq!(
            parse_head("ref: refs/heads/feature/x\n"),
            Some("feature/x".into())
        );
    }

    #[test]
    fn detached_head_shows_short_hash() {
        assert_eq!(
            parse_head("0123456789abcdef0123456789abcdef01234567\n"),
            Some("0123456".into())
        );
    }

    #[test]
    fn detached_head_in_sha256_repo_shows_short_hash() {
        assert_eq!(
            parse_head(&format!("{}\n", "ab".repeat(32))),
            Some("abababa".into())
        );
    }

    #[test]
    fn parse_head_garbage_is_none() {
        assert_eq!(parse_head("hello"), None);
    }

    #[test]
    fn repo_info_walks_up_from_subdir() {
        let repo = fixture("walk");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/trunk\n").unwrap();
        assert_eq!(
            repo_info(&repo.join("src")),
            Some(RepoInfo {
                root: repo.clone(),
                branch: "trunk".into()
            })
        );
    }

    #[test]
    fn repo_info_follows_gitdir_file() {
        let root = fixture("worktree");
        let wt = root.join("wt");
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(root.join("real")).unwrap();
        fs::write(wt.join(".git"), "gitdir: ../real\n").unwrap();
        fs::write(root.join("real/HEAD"), "ref: refs/heads/wt-branch\n").unwrap();
        assert_eq!(repo_info(&wt).map(|r| r.branch), Some("wt-branch".into()));
    }

    #[test]
    fn repo_info_none_outside_repo() {
        let plain_dir = fixture("plain");
        assert_eq!(repo_info(&plain_dir), None);
        assert_eq!(repo_info(&plain_dir.join("deleted")), None);
    }
}
