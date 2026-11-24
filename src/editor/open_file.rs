use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::SystemTime;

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
        if self.dirty() || self.reload().is_err() {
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
    use std::path::Path;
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
}
