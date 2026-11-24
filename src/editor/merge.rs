use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

pub fn merge_prompt(file: &Path, backups: &Backups) -> String {
    let (file, mine, base) = (
        file.display(),
        backups.mine.display(),
        backups.base.display(),
    );
    format!(
        "{file} was changed on disk while I was editing it. My version is at {mine} and the version I started from is at {base}. Merge my changes into {file}, keeping the intent of both sides. Edit only {file}."
    )
}

/// Run through a login shell so `claude` is found on the owner's PATH when the app is opened from Finder.
pub fn claude_command(shell: &Path, prompt_dirs: &[&Path]) -> Command {
    let mut command = Command::new(shell);
    command.args([
        "-l",
        "-c",
        "exec claude \"$@\"",
        "claude",
        "-p",
        "--permission-mode",
        "acceptEdits",
        "--tools",
        "Read,Edit,Write",
        "--no-session-persistence",
    ]);
    for dir in prompt_dirs {
        command.arg("--add-dir").arg(dir);
    }
    command.env_remove("TYME_TERM");
    command
}

pub fn run(mut command: Command, prompt: &str) -> bool {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    child.wait().is_ok_and(|status| status.success())
}

pub fn merge_succeeded(exited_ok: bool, before: &str, after: Option<&str>) -> bool {
    exited_ok
        && after.is_some_and(|after| {
            after != before
                && !after
                    .lines()
                    .any(|line| line.starts_with("<<<<<<<") || line.starts_with(">>>>>>>"))
        })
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

    #[test]
    fn merge_prompt_names_all_three_files() {
        let backups = Backups {
            mine: "/s/merge-1-mine.md".into(),
            base: "/s/merge-1-base.md".into(),
        };
        let prompt = merge_prompt(Path::new("/p/README.md"), &backups);
        assert!(prompt.contains("/p/README.md"));
        assert!(prompt.contains("/s/merge-1-mine.md"));
        assert!(prompt.contains("/s/merge-1-base.md"));
    }

    #[test]
    fn claude_command_passes_paths_as_arguments() {
        let command = claude_command(
            Path::new("/bin/zsh"),
            &[Path::new("/tmp/s 1"), Path::new("/p")],
        );
        let args: Vec<_> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(&args[..4], ["-l", "-c", "exec claude \"$@\"", "claude"]);
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == "/tmp/s 1")
        );
        assert!(args.contains(&"--no-session-persistence".to_owned()));
        assert!(
            command
                .get_envs()
                .any(|(k, v)| k == "TYME_TERM" && v.is_none())
        );
    }

    #[test]
    fn merge_succeeds_only_when_changed_and_marker_free() {
        assert!(merge_succeeded(true, "a", Some("b")));
        assert!(!merge_succeeded(false, "a", Some("b")));
        assert!(!merge_succeeded(true, "a", Some("a")));
        assert!(!merge_succeeded(true, "a", None));
        assert!(!merge_succeeded(true, "a", Some("x\n<<<<<<< mine\ny\n")));
    }

    #[test]
    fn run_writes_the_prompt_to_stdin() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "read line; test \"$line\" = hello"]);
        assert!(run(command, "hello\n"));
    }

    #[test]
    fn run_fails_when_the_command_cannot_start() {
        assert!(!run(Command::new("/no/such/program"), "hello"));
    }
}
