use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use objc2::ClassType;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::{NSArray, NSFileManager, NSString, NSURL};

/// Refuses a name that would land outside the folder it is typed in.
pub fn check_name(name: &str) -> io::Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("\"{name}\" is not a valid name"),
        ));
    }
    Ok(())
}

pub fn create(path: &Path, folder: bool) -> io::Result<()> {
    if folder {
        fs::create_dir(path)
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(|_| ())
    }
}

/// `fs::rename` replaces an existing file, so a taken name is refused first.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Copies a file or folder into `dir`, naming the copy the way Finder does when the name is taken.
pub fn copy_into(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    let target = target_in(from, dir)?;
    copy_item(from, &target)?;
    Ok(target)
}

/// Moves a file or folder into `dir`, named the way a copy is when the name is taken.
pub fn move_into(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    let target = target_in(from, dir)?;
    fs::rename(from, &target)?;
    Ok(target)
}

/// Whether dropping `paths` on `dir` moves anything: no folder goes into itself, and not every item is already there.
pub fn can_move(paths: &[PathBuf], dir: &Path) -> bool {
    !paths.iter().any(|path| dir.starts_with(path))
        && paths.iter().any(|path| path.parent() != Some(dir))
}

fn target_in(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    if dir.starts_with(from) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a folder can't go into itself",
        ));
    }
    let name = from.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok(free_name(&dir.join(name)))
}

fn copy_item(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return fs::copy(from, to).map(|_| ());
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy_item(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

fn free_name(wanted: &Path) -> PathBuf {
    if fs::symlink_metadata(wanted).is_err() {
        return wanted.to_path_buf();
    }
    let stem = wanted.file_stem().unwrap_or_default().to_string_lossy();
    let extension = wanted
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    (1..)
        .map(|n| match n {
            1 => wanted.with_file_name(format!("{stem} copy{extension}")),
            n => wanted.with_file_name(format!("{stem} copy {n}{extension}")),
        })
        .find(|path| fs::symlink_metadata(path).is_err())
        .unwrap_or_default()
}

pub fn trash(path: &Path) -> io::Result<()> {
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&file_url(path), None)
        .map_err(|err| io::Error::other(err.localizedDescription().to_string()))
}

/// Puts the files on the macOS clipboard, so Finder can paste them too. Their paths go on as text as well, since egui reports ⌘V only when the clipboard holds text.
pub fn copy_to_clipboard(paths: &[PathBuf]) {
    let urls: Vec<Retained<NSURL>> = paths.iter().map(|path| file_url(path)).collect();
    let objects: Vec<_> = urls
        .iter()
        .map(|url| ProtocolObject::from_ref(&**url))
        .collect();
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.writeObjects(&NSArray::from_slice(&objects));
    let text: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
    board.setString_forType(&NSString::from_str(&text.join("\n")), unsafe {
        NSPasteboardTypeString
    });
}

/// The files on the macOS clipboard, whether copied here or in Finder.
pub fn clipboard_files() -> Vec<PathBuf> {
    let board = NSPasteboard::generalPasteboard();
    let classes = NSArray::from_slice(&[NSURL::class()]);
    let Some(objects) = (unsafe { board.readObjectsForClasses_options(&classes, None) }) else {
        return Vec::new();
    };
    objects
        .iter()
        .filter_map(|object| object.downcast::<NSURL>().ok())
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()))
        .collect()
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;

    #[test]
    fn copies_and_moves_take_free_names_and_never_replace_a_file() {
        let root = fixture();
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(root.join(".env"), "").unwrap();
        fs::create_dir_all(root.join("d/e")).unwrap();
        fs::write(root.join("d/e/f"), "f").unwrap();
        let copy = |from: &str| copy_into(&root.join(from), &root).unwrap();
        assert_eq!(copy("a.txt"), root.join("a copy.txt"));
        assert_eq!(copy("a.txt"), root.join("a copy 2.txt"));
        assert_eq!(copy(".env"), root.join(".env copy"));
        assert_eq!(copy("d"), root.join("d copy"));
        assert_eq!(fs::read_to_string(root.join("d copy/e/f")).unwrap(), "f");
        assert!(copy_into(&root.join("d"), &root.join("d/e")).is_err());
        assert!(rename(&root.join("a.txt"), &root.join("a copy.txt")).is_err());
        assert_eq!(fs::read_to_string(root.join("a copy.txt")).unwrap(), "a");
        let inside = |dir: &str| can_move(&[root.join("d"), root.join("a.txt")], &root.join(dir));
        assert!(!inside("d"));
        assert!(!inside("d/e"));
        assert!(!inside(""));
        assert!(inside("d copy"));
        assert!(move_into(&root.join("d"), &root.join("d/e")).is_err());
        fs::write(root.join("d/a.txt"), "inner").unwrap();
        let moved = move_into(&root.join("a.txt"), &root.join("d")).unwrap();
        assert_eq!(moved, root.join("d/a copy.txt"));
        assert_eq!(fs::read_to_string(root.join("d/a.txt")).unwrap(), "inner");
        assert!(!root.join("a.txt").exists());
    }
}
