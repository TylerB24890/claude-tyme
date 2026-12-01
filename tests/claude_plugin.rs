use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn plugin_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("claude-plugin/plugins/claude-tyme")
}

fn run_signal(event: &str, inside_claude_tyme: bool) -> (String, bool) {
    let mut command = Command::new(plugin_dir().join("scripts/signal.sh"));
    command
        .arg(event)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if inside_claude_tyme {
        command.env("CLAUDE_TYME", "1");
    } else {
        command.env_remove("CLAUDE_TYME");
    }
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"{}").unwrap();
    let output = child.wait_with_output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        output.status.success(),
    )
}

#[test]
fn signal_outputs_terminal_sequence_inside_claude_tyme() {
    let (stdout, success) = run_signal("permission", true);
    assert!(success);
    assert_eq!(
        stdout,
        r#"{"terminalSequence":"\u001b]777;claude-tyme;claude;permission\u0007"}"#.to_owned()
            + "\n"
    );
}

#[test]
fn signal_is_silent_outside_claude_tyme() {
    let (stdout, success) = run_signal("permission", false);
    assert!(success);
    assert_eq!(stdout, "");
}

#[test]
fn hooks_cover_every_event() {
    let hooks = std::fs::read_to_string(plugin_dir().join("hooks/hooks.json")).unwrap();
    for event in [
        "session-start",
        "prompt-submit",
        "permission",
        "ask",
        "tool-done",
        "stop",
        "stop-failure",
        "idle",
    ] {
        assert!(
            hooks.contains(&format!("signal.sh\\\" {event}\"")),
            "missing {event}"
        );
    }
    assert!(hooks.contains("baseline.sh"));
    assert!(hooks.contains("Edit|Write|MultiEdit"));
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("claude-tyme-plugin-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("session")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        Scratch(root)
    }

    fn session(&self) -> PathBuf {
        self.0.join("session")
    }

    fn work(&self) -> PathBuf {
        self.0.join("work")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_baseline(path: &Path, session_dir: Option<&Path>) {
    let mut command = Command::new(plugin_dir().join("scripts/baseline.sh"));
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    match session_dir {
        Some(dir) => command.env("CLAUDE_TYME_DIR", dir),
        None => command.env_remove("CLAUDE_TYME_DIR"),
    };
    let mut child = command.spawn().unwrap();
    let input = serde_json::json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": path },
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
}

fn baseline_of(session_dir: &Path, path: &Path) -> PathBuf {
    session_dir.join(format!("baseline{}", path.display()))
}

#[test]
fn baseline_copies_the_file_before_the_first_edit_only() {
    let scratch = Scratch::new("first-edit");
    let file = scratch.work().join("a b.txt");
    fs::write(&file, "one").unwrap();
    run_baseline(&file, Some(&scratch.session()));
    fs::write(&file, "two").unwrap();
    run_baseline(&file, Some(&scratch.session()));
    assert_eq!(
        fs::read_to_string(baseline_of(&scratch.session(), &file)).unwrap(),
        "one"
    );
}

#[test]
fn baseline_records_a_new_file_as_created() {
    let scratch = Scratch::new("created");
    let file = scratch.work().join("new/b.txt");
    run_baseline(&file, Some(&scratch.session()));
    assert_eq!(
        fs::read_to_string(baseline_of(&scratch.session(), &file)).unwrap(),
        ""
    );
    assert!(
        scratch
            .session()
            .join(format!("created{}", file.display()))
            .exists()
    );
}

#[test]
fn baseline_skips_files_in_a_git_repo() {
    let scratch = Scratch::new("repo");
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(scratch.work())
        .status()
        .unwrap();
    assert!(status.success());
    run_baseline(&scratch.work().join("sub/c.txt"), Some(&scratch.session()));
    assert!(!scratch.session().join("baseline").exists());
}

#[test]
fn baseline_is_silent_outside_claude_tyme() {
    let scratch = Scratch::new("outside");
    let file = scratch.work().join("d.txt");
    fs::write(&file, "x").unwrap();
    run_baseline(&file, None);
    assert!(!scratch.session().join("baseline").exists());
}
