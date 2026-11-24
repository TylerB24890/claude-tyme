use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, PartialEq, Debug)]
pub struct Backups {
    pub mine: PathBuf,
    pub base: PathBuf,
}

#[derive(PartialEq, Debug)]
pub enum Merge {
    Clean(String),
    Conflict(Backups),
}

pub fn three_way(
    scratch: &Path,
    stem: &str,
    mine: &str,
    base: &str,
    theirs: &Path,
) -> io::Result<Merge> {
    let mine_path = scratch.join(format!("{stem}-mine.md"));
    let base_path = scratch.join(format!("{stem}-base.md"));
    fs::write(&mine_path, mine)?;
    fs::write(&base_path, base)?;
    let output = Command::new("git")
        .args(["merge-file", "-p"])
        .args([&mine_path, &base_path])
        .arg(theirs)
        .output()?;
    match output.status.code() {
        Some(0) => {
            let merged = String::from_utf8(output.stdout)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            fs::remove_file(&mine_path)?;
            fs::remove_file(&base_path)?;
            Ok(Merge::Clean(merged))
        }
        Some(1..=127) => Ok(Merge::Conflict(Backups {
            mine: mine_path,
            base: base_path,
        })),
        _ => Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use std::fs;

    #[test]
    fn separate_edits_merge_cleanly_and_clean_up() {
        let dir = fixture("merge-clean");
        let theirs = dir.join("my notes é.md");
        fs::write(&theirs, "a\nb\nC\n").unwrap();
        let merged = three_way(&dir, "m1", "A\nb\nc\n", "a\nb\nc\n", &theirs).unwrap();
        assert_eq!(merged, Merge::Clean("A\nb\nC\n".into()));
        assert!(!dir.join("m1-mine.md").exists());
        assert!(!dir.join("m1-base.md").exists());
    }

    #[test]
    fn same_line_edits_conflict_and_keep_backups() {
        let dir = fixture("merge-conflict");
        let theirs = dir.join("theirs.md");
        fs::write(&theirs, "theirs\n").unwrap();
        let merged = three_way(&dir, "m2", "mine\n", "a\n", &theirs).unwrap();
        let backups = Backups {
            mine: dir.join("m2-mine.md"),
            base: dir.join("m2-base.md"),
        };
        assert_eq!(merged, Merge::Conflict(backups.clone()));
        assert_eq!(fs::read_to_string(&backups.mine).unwrap(), "mine\n");
        assert_eq!(fs::read_to_string(&backups.base).unwrap(), "a\n");
    }
}
