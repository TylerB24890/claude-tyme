use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Running a project's own lint and format tools runs its code, so each project is asked about once: a yes is kept on disk, a no until the tab closes.
#[derive(Default)]
pub struct Trust {
    file: PathBuf,
    declined: HashSet<PathBuf>,
}

impl Trust {
    pub fn new(file: PathBuf) -> Trust {
        Trust {
            file,
            declined: HashSet::new(),
        }
    }

    pub fn allows(&self, project: &Path) -> bool {
        fs::read_to_string(&self.file)
            .is_ok_and(|text| text.lines().any(|line| Path::new(line) == project))
    }

    pub fn declined(&self, project: &Path) -> bool {
        self.declined.contains(project)
    }

    /// A folder whose name has a line break can't be written as one line, so it is never trusted.
    pub fn trust(&self, project: &Path) -> io::Result<()> {
        let line = project
            .to_str()
            .filter(|line| !line.contains(['\n', '\r']))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unusual folder name"))?;
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)?;
        writeln!(file, "{line}")
    }

    pub fn decline(&mut self, project: PathBuf) {
        self.declined.insert(project);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;

    #[test]
    fn a_trusted_project_is_remembered_and_a_declined_one_only_asked_once() {
        let dir = fixture();
        let mut trust = Trust::new(dir.join("support/trusted-projects"));
        let (yes, no) = (Path::new("/p/yes"), PathBuf::from("/p/no"));
        assert!(!trust.allows(yes));
        trust.trust(yes).unwrap();
        trust.decline(no.clone());
        let reopened = Trust::new(dir.join("support/trusted-projects"));
        assert!(reopened.allows(yes));
        assert!(!reopened.allows(Path::new("/p")));
        assert!(trust.declined(&no) && !reopened.declined(&no));
        assert!(trust.trust(Path::new("/p/a\n/p/no")).is_err());
        assert!(!reopened.allows(&no));
    }
}
