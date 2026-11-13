use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use alacritty_terminal::tty::{Options, Shell};

pub const SUBMIT_KEY: &[u8] = b"\x1b[9999~";

const ZSHENV: &str = include_str!("../shell/zshenv");
const INTEGRATION: &str = include_str!("../shell/integration.zsh");

static SESSION_COUNT: AtomicUsize = AtomicUsize::new(0);

pub struct ShellPaths {
    pub zsh_dir: PathBuf,
    pub session_dir: PathBuf,
}

impl Drop for ShellPaths {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.session_dir);
    }
}

pub fn install(base: &Path) -> io::Result<ShellPaths> {
    let zsh_dir = base.join("zsh");
    fs::create_dir_all(&zsh_dir)?;
    write_atomic(&zsh_dir.join(".zshenv"), ZSHENV)?;
    write_atomic(&zsh_dir.join("integration.zsh"), INTEGRATION)?;

    Ok(ShellPaths {
        zsh_dir,
        session_dir: create_session_dir(&std::env::temp_dir())?,
    })
}

/// A zsh starting in another tab may be reading this file, so it is replaced by a rename instead of rewritten in place.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temp, contents)?;
    fs::rename(&temp, path)
}

/// Creating the folder ourselves, never reusing one that exists, guarantees we own it.
fn create_session_dir(temp: &Path) -> io::Result<PathBuf> {
    loop {
        let count = SESSION_COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = temp.join(format!("tyme-term-{}-{count}", std::process::id()));
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

pub fn tty_options(
    paths: &ShellPaths,
    parent_env: &HashMap<String, String>,
    dir: &Path,
) -> Options {
    let home = parent_env.get("HOME").cloned().unwrap_or_default();
    let zsh_dir = paths.zsh_dir.display().to_string();
    let mut env = HashMap::from([
        ("HOME".to_owned(), home.clone()),
        ("ZDOTDIR".to_owned(), zsh_dir.clone()),
        ("TYME_TERM_ZSH_DIR".to_owned(), zsh_dir),
        ("TYME_TERM".to_owned(), "1".to_owned()),
        (
            "TYME_TERM_DIR".to_owned(),
            paths.session_dir.display().to_string(),
        ),
        ("TERM".to_owned(), "xterm-256color".to_owned()),
        ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ("TERM_PROGRAM".to_owned(), "tyme-term".to_owned()),
    ]);
    if let Some(zdotdir) = parent_env.get("ZDOTDIR") {
        env.insert("TYME_TERM_USER_ZDOTDIR".to_owned(), zdotdir.clone());
    }
    if !parent_env.contains_key("LANG") && !parent_env.contains_key("LC_ALL") {
        env.insert("LANG".to_owned(), "en_US.UTF-8".to_owned());
    }

    Options {
        shell: Some(Shell::new("/bin/zsh".into(), vec!["-l".into()])),
        working_directory: Some(dir.to_path_buf()),
        env,
        ..Default::default()
    }
}

pub fn submit_bytes(paths: &ShellPaths, text: &str) -> io::Result<Vec<u8>> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(paths.session_dir.join("submit"))?
        .write_all(text.as_bytes())?;
    Ok(SUBMIT_KEY.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> ShellPaths {
        ShellPaths {
            zsh_dir: "/z".into(),
            session_dir: "/s".into(),
        }
    }

    fn env_with(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let mut env = HashMap::from([("HOME".to_owned(), "/home/me".to_owned())]);
        for (key, value) in pairs {
            env.insert(key.to_string(), value.to_string());
        }
        tty_options(&paths(), &env, Path::new("/w")).env
    }

    #[test]
    fn tty_options_starts_in_given_dir() {
        let env = HashMap::from([("HOME".to_owned(), "/home/me".to_owned())]);
        let options = tty_options(&paths(), &env, Path::new("/work/proj"));
        assert_eq!(options.working_directory, Some(PathBuf::from("/work/proj")));
    }

    #[test]
    fn tty_options_sets_utf8_locale_when_missing() {
        assert_eq!(
            env_with(&[]).get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
        assert_eq!(env_with(&[("LANG", "fr_FR.UTF-8")]).get("LANG"), None);
        assert_eq!(env_with(&[("LC_ALL", "C.UTF-8")]).get("LANG"), None);
    }

    fn fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tyme-si-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn dropping_paths_removes_the_session_dir() {
        let paths = install(&fixture("drop")).unwrap();
        let dir = paths.session_dir.clone();
        assert!(dir.is_dir());
        drop(paths);
        assert!(!dir.exists());
    }

    #[test]
    fn existing_session_dir_is_never_reused() {
        let temp = fixture("reuse");
        let next = SESSION_COUNT.load(Ordering::Relaxed);
        let taken: Vec<PathBuf> = (next..next + 3)
            .map(|count| temp.join(format!("tyme-term-{}-{count}", std::process::id())))
            .collect();
        for dir in &taken {
            fs::create_dir(dir).unwrap();
        }
        let created = create_session_dir(&temp).unwrap();
        assert!(!taken.contains(&created));
    }

    #[test]
    fn tty_options_passes_user_zdotdir() {
        assert_eq!(
            env_with(&[("ZDOTDIR", "/x")])
                .get("TYME_TERM_USER_ZDOTDIR")
                .map(String::as_str),
            Some("/x")
        );
        assert_eq!(env_with(&[]).get("TYME_TERM_USER_ZDOTDIR"), None);
    }
}
