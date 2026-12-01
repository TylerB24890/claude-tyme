use std::ops::Deref;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

/// A temporary folder, deleted when dropped. The path is canonical because macOS links the temp folder through `/private`.
pub struct Fixture {
    _dir: TempDir,
    path: PathBuf,
}

impl Deref for Fixture {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

pub fn fixture() -> Fixture {
    let dir = tempfile::Builder::new()
        .prefix("claude-tyme-")
        .tempdir()
        .unwrap();
    let path = dir.path().canonicalize().unwrap();
    Fixture { _dir: dir, path }
}

impl AsRef<Path> for Fixture {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
