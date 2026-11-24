use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::merge::{self, Backups, Merge};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ViewMode {
    Preview,
    Markdown,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Notice {
    None,
    ChangedOnDisk,
    Deleted,
    Conflict,
    Merging,
    MergeFailed(String),
}

#[derive(PartialEq, Debug)]
pub enum SaveOutcome {
    Saved,
    Merged,
    Conflict(Backups),
}

pub struct OpenFile {
    pub path: PathBuf,
    pub label: String,
    pub text: String,
    pub mode: ViewMode,
    pub notice: Notice,
    base: String,
    modified: Option<SystemTime>,
}

impl OpenFile {
    pub fn open(path: PathBuf, label: String) -> io::Result<OpenFile> {
        let text = fs::read_to_string(&path)?;
        let modified = modified_time(&path);
        Ok(OpenFile {
            path,
            label,
            base: text.clone(),
            text,
            mode: ViewMode::Preview,
            notice: Notice::None,
            modified,
        })
    }

    pub fn dirty(&self) -> bool {
        self.text != self.base
    }

    pub fn check_disk(&mut self) {
        if !self.path.exists() {
            self.notice = Notice::Deleted;
            return;
        }
        if modified_time(&self.path) == self.modified {
            return;
        }
        if (self.dirty() || self.reload().is_err())
            && matches!(self.notice, Notice::None | Notice::Deleted)
        {
            self.notice = Notice::ChangedOnDisk;
        }
    }

    pub fn overwrite(&mut self) -> io::Result<()> {
        fs::write(&self.path, &self.text)?;
        self.base = self.text.clone();
        self.modified = modified_time(&self.path);
        self.notice = Notice::None;
        Ok(())
    }

    pub fn save(&mut self, scratch: &Path, stem: &str) -> io::Result<SaveOutcome> {
        match fs::read_to_string(&self.path) {
            Ok(disk) if disk != self.base => {}
            Ok(_) => {
                self.overwrite()?;
                return Ok(SaveOutcome::Saved);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.overwrite()?;
                return Ok(SaveOutcome::Saved);
            }
            Err(err) => return Err(err),
        }
        match merge::three_way(scratch, stem, &self.text, &self.base, &self.path)? {
            Merge::Clean(merged) => {
                fs::write(&self.path, &merged)?;
                self.text = merged.clone();
                self.base = merged;
                self.modified = modified_time(&self.path);
                self.notice = Notice::None;
                Ok(SaveOutcome::Merged)
            }
            Merge::Conflict(backups) => {
                self.notice = Notice::Conflict;
                Ok(SaveOutcome::Conflict(backups))
            }
        }
    }

    pub(crate) fn reload(&mut self) -> io::Result<()> {
        let text = fs::read_to_string(&self.path)?;
        self.base = text.clone();
        self.text = text;
        self.modified = modified_time(&self.path);
        self.notice = Notice::None;
        Ok(())
    }
}

fn modified_time(path: &std::path::Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use std::time::Duration;

    fn bump_mtime(path: &Path) {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified + Duration::from_secs(2))
            .unwrap();
    }

    #[test]
    fn open_reads_text_as_clean_preview() {
        let dir = fixture("open-file-open");
        let path = dir.join("a.md");
        fs::write(&path, "# Hi\r\nno final newline").unwrap();
        let file = OpenFile::open(path, "a.md".into()).unwrap();
        assert_eq!(file.text, "# Hi\r\nno final newline");
        assert_eq!(file.mode, ViewMode::Preview);
        assert!(!file.dirty());
    }

    #[test]
    fn open_fails_on_non_utf8() {
        let dir = fixture("open-file-binary");
        let path = dir.join("b.md");
        fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert!(OpenFile::open(path, "b.md".into()).is_err());
    }

    #[test]
    fn overwrite_writes_text_exactly() {
        let dir = fixture("open-file-overwrite");
        let path = dir.join("a.md");
        fs::write(&path, "old").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.text = "new\r\nline".into();
        file.overwrite().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\r\nline");
        assert!(!file.dirty());
    }

    #[test]
    fn clean_file_reloads_when_changed_on_disk() {
        let dir = fixture("open-file-reload");
        let path = dir.join("a.md");
        fs::write(&path, "old").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.text, "claude");
        assert_eq!(file.notice, Notice::None);
        assert!(!file.dirty());
    }

    #[test]
    fn dirty_file_gets_a_notice_instead_of_reloading() {
        let dir = fixture("open-file-dirty");
        let path = dir.join("a.md");
        fs::write(&path, "old").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.text = "mine".into();
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.text, "mine");
        assert_eq!(file.notice, Notice::ChangedOnDisk);
    }

    #[test]
    fn deleted_file_gets_a_notice() {
        let dir = fixture("open-file-deleted");
        let path = dir.join("a.md");
        fs::write(&path, "old").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        fs::remove_file(&path).unwrap();
        file.check_disk();
        assert_eq!(file.notice, Notice::Deleted);
        assert_eq!(file.text, "old");
    }

    #[test]
    fn dirty_check_keeps_a_conflict_notice() {
        let dir = fixture("open-file-keep-conflict");
        let path = dir.join("a.md");
        fs::write(&path, "old").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.text = "mine".into();
        file.notice = Notice::Conflict;
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.notice, Notice::Conflict);
    }

    #[test]
    fn save_writes_when_disk_matches_base() {
        let dir = fixture("open-file-save-plain");
        let path = dir.join("a.md");
        fs::write(&path, "a").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.text = "b".into();
        assert_eq!(file.save(&dir, "s1").unwrap(), SaveOutcome::Saved);
        assert_eq!(fs::read_to_string(&path).unwrap(), "b");
    }

    #[test]
    fn save_merges_content_change_even_with_same_mtime() {
        let dir = fixture("open-file-save-merge");
        let path = dir.join("a.md");
        fs::write(&path, "a\nb\nc\n").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        let recorded = fs::metadata(&path).unwrap().modified().unwrap();
        file.text = "A\nb\nc\n".into();
        fs::write(&path, "a\nb\nC\n").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(recorded)
            .unwrap();
        assert_eq!(file.save(&dir, "s2").unwrap(), SaveOutcome::Merged);
        assert_eq!(fs::read_to_string(&path).unwrap(), "A\nb\nC\n");
        assert_eq!(file.text, "A\nb\nC\n");
        assert!(!file.dirty());
    }

    #[test]
    fn save_reports_conflict_without_writing() {
        let dir = fixture("open-file-save-conflict");
        let path = dir.join("a.md");
        fs::write(&path, "a\n").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.text = "mine\n".into();
        fs::write(&path, "theirs\n").unwrap();
        assert!(matches!(
            file.save(&dir, "s3").unwrap(),
            SaveOutcome::Conflict(_)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs\n");
        assert_eq!(file.notice, Notice::Conflict);
    }

    #[test]
    fn save_recreates_a_deleted_file() {
        let dir = fixture("open-file-save-deleted");
        let path = dir.join("a.md");
        fs::write(&path, "a").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        fs::remove_file(&path).unwrap();
        file.text = "x".into();
        assert_eq!(file.save(&dir, "s4").unwrap(), SaveOutcome::Saved);
        assert_eq!(fs::read_to_string(&path).unwrap(), "x");
    }
}
