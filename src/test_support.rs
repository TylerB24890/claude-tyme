use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::editor::open_file::OpenFile;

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

/// Writes an executable shell script standing in for a project tool.
pub fn tool(dir: &Path, program: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(program);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Writes the file into the folder and opens it.
pub fn open_file(dir: &Path, name: &str, text: &str) -> OpenFile {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, text).unwrap();
    OpenFile::open(path, name.into()).unwrap()
}

/// Runs git in the folder with a throwaway identity, failing the test if git fails.
pub fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status;
    assert!(status.success(), "git {args:?}");
}
