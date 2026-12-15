use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use alacritty_terminal::tty::{Options, Shell};

pub const SUBMIT_KEY: &[u8] = b"\x1b[9999~";

const ZSHENV: &str = include_str!("../shell/zshenv");
const INTEGRATION: &str = include_str!("../shell/integration.zsh");
const STATUS: &str = include_str!("../shell/status.sh");
const MOD_FILES: [(&str, &str); 7] = [
    (
        ".claude-plugin/plugin.json",
        include_str!("../claude-mod/.claude-plugin/plugin.json"),
    ),
    (
        "hooks/hooks.json",
        include_str!("../claude-mod/hooks/hooks.json"),
    ),
    (
        "hooks/register.ts",
        include_str!("../claude-mod/hooks/register.ts"),
    ),
    (
        "hooks/suggest.ts",
        include_str!("../claude-mod/hooks/suggest.ts"),
    ),
    (
        "hooks/editor.ts",
        include_str!("../claude-mod/hooks/editor.ts"),
    ),
    ("hooks/send.ts", include_str!("../claude-mod/hooks/send.ts")),
    (
        "hooks/signals.ts",
        include_str!("../claude-mod/hooks/signals.ts"),
    ),
];

static SESSION_COUNT: AtomicUsize = AtomicUsize::new(0);

pub struct ShellPaths {
    pub zsh_dir: PathBuf,
    pub mod_dir: PathBuf,
    pub session_dir: PathBuf,
    /// The secret the shell's marks in the terminal output carry, so printed output can't fake them.
    pub token: String,
}

impl ShellPaths {
    pub fn events(&self) -> PathBuf {
        self.session_dir.join("claude-events")
    }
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
    let status = zsh_dir.join("status.sh");
    write_atomic(&status, STATUS)?;
    fs::set_permissions(&status, fs::Permissions::from_mode(0o755))?;

    let mod_dir = base.join("mod");
    fs::create_dir_all(mod_dir.join(".claude-plugin"))?;
    fs::create_dir_all(mod_dir.join("hooks"))?;
    for (name, contents) in MOD_FILES {
        write_atomic(&mod_dir.join(name), contents)?;
    }

    let paths = ShellPaths {
        zsh_dir,
        mod_dir,
        session_dir: create_session_dir(&std::env::temp_dir())?,
        token: random_token(),
    };
    let fifo = CString::new(paths.events().into_os_string().into_vec())?;
    if unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(paths)
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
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
        let dir = temp.join(format!("claude-tyme-{}-{count}", std::process::id()));
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Removes session folders left by an app that was killed or crashed; a folder whose pid is alive is kept even if the pid was reused.
pub fn remove_stale_session_dirs() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix("claude-tyme-"))
            .and_then(|rest| rest.split_once('-'))
            .filter(|(_, count)| count.parse::<usize>().is_ok())
            .and_then(|(pid, _)| pid.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let dead = unsafe { libc::kill(pid, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if is_dir && dead {
            let _ = fs::remove_dir_all(entry.path());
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
        ("CLAUDE_TYME_ZSH_DIR".to_owned(), zsh_dir),
        ("CLAUDE_TYME".to_owned(), "1".to_owned()),
        ("CLAUDE_TYME_TOKEN".to_owned(), paths.token.clone()),
        (
            "CLAUDE_TYME_DIR".to_owned(),
            paths.session_dir.display().to_string(),
        ),
        ("TERM".to_owned(), "xterm-256color".to_owned()),
        ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ("TERM_PROGRAM".to_owned(), "claude-tyme".to_owned()),
    ]);
    if let Some(zdotdir) = parent_env.get("ZDOTDIR") {
        env.insert("CLAUDE_TYME_USER_ZDOTDIR".to_owned(), zdotdir.clone());
    }
    let mod_dir = paths.mod_dir.display().to_string();
    let plugin_dirs = match parent_env.get("CLAUDE_CODE_PLUGIN_DIRS") {
        Some(dirs) if !dirs.is_empty() => format!("{dirs}:{mod_dir}"),
        _ => mod_dir,
    };
    env.insert("CLAUDE_CODE_PLUGIN_DIRS".to_owned(), plugin_dirs);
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
    use crate::test_support::fixture;
    use std::os::unix::fs::FileTypeExt;

    fn paths() -> ShellPaths {
        ShellPaths {
            zsh_dir: "/z".into(),
            mod_dir: "/m".into(),
            session_dir: "/s".into(),
            token: "t".into(),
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
    fn tty_options_sets_utf8_locale_when_missing() {
        assert_eq!(
            env_with(&[]).get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
        assert_eq!(env_with(&[("LANG", "fr_FR.UTF-8")]).get("LANG"), None);
        assert_eq!(env_with(&[("LC_ALL", "C.UTF-8")]).get("LANG"), None);
    }

    #[test]
    fn dropping_paths_removes_the_session_dir() {
        let support = fixture();
        let paths = install(&support).unwrap();
        let dir = paths.session_dir.clone();
        assert!(dir.is_dir());
        assert!(fs::metadata(paths.events()).unwrap().file_type().is_fifo());
        assert_eq!(paths.token.len(), 32);
        assert!(support.join("mod/hooks/register.ts").is_file());
        drop(paths);
        assert!(!dir.exists());
    }

    #[test]
    fn existing_session_dir_is_never_reused() {
        let temp = fixture();
        let next = SESSION_COUNT.load(Ordering::Relaxed);
        let taken: Vec<PathBuf> = (next..next + 3)
            .map(|count| temp.join(format!("claude-tyme-{}-{count}", std::process::id())))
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
                .get("CLAUDE_TYME_USER_ZDOTDIR")
                .map(String::as_str),
            Some("/x")
        );
        assert_eq!(env_with(&[]).get("CLAUDE_TYME_USER_ZDOTDIR"), None);
        assert_eq!(
            env_with(&[])
                .get("CLAUDE_CODE_PLUGIN_DIRS")
                .map(String::as_str),
            Some("/m")
        );
        assert_eq!(
            env_with(&[("CLAUDE_CODE_PLUGIN_DIRS", "/a:/b")])
                .get("CLAUDE_CODE_PLUGIN_DIRS")
                .map(String::as_str),
            Some("/a:/b:/m")
        );
    }
}
