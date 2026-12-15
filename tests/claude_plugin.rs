use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;

fn plugin_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("claude-plugin/plugins/claude-tyme")
}

fn run_signal(event: &str, inside_claude_tyme: bool) -> (String, bool) {
    run_signal_with(event, inside_claude_tyme, "{}")
}

/// Runs the hook against a real events FIFO and returns what it wrote there.
fn run_signal_with(event: &str, inside_claude_tyme: bool, input: &str) -> (String, bool) {
    let session = TempDir::with_prefix("claude-tyme-").unwrap();
    let events = session.path().join("claude-events");
    assert!(
        Command::new("mkfifo")
            .arg(&events)
            .status()
            .unwrap()
            .success()
    );
    let mut fifo = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&events)
        .unwrap();
    let mut command = Command::new(plugin_dir().join("scripts/signal.sh"));
    command
        .arg(event)
        .env("CLAUDE_TYME_DIR", session.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if inside_claude_tyme {
        command.env("CLAUDE_TYME", "1");
    } else {
        command.env_remove("CLAUDE_TYME");
    }
    let mut child = command.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
    fifo.write_all(b"end\n").unwrap();
    let mut written = Vec::new();
    let mut buf = [0u8; 4096];
    while !written.ends_with(b"end\n") {
        let n = fifo.read(&mut buf).unwrap();
        written.extend_from_slice(&buf[..n]);
    }
    written.truncate(written.len() - 4);
    (String::from_utf8(written).unwrap(), output.status.success())
}

fn sequence(body: &str) -> String {
    format!("{body}\n")
}

#[test]
fn signal_writes_the_event_inside_claude_tyme() {
    let (written, success) = run_signal("permission", true);
    assert!(success);
    assert_eq!(written, "permission\nasked;;;;\n");
}

#[test]
fn stopping_with_background_tasks_signals_paused() {
    let busy = r#"{"background_tasks":[{"id":"a","type":"shell"}]}"#;
    assert_eq!(run_signal_with("stop", true, busy).0, sequence("paused"));
    let done = r#"{"background_tasks":[]}"#;
    assert_eq!(run_signal_with("stop", true, done).0, sequence("stop"));
}

#[test]
fn a_permission_signal_names_the_tool_and_what_it_runs() {
    let bash = r#"{"tool_name":"Bash","tool_input":{"command":"npm test"}}"#;
    assert_eq!(
        run_signal_with("permission", true, bash).0,
        "permission;Bash: npm test\nasked;;;Bash;npm test\n"
    );
    let edit = r#"{"tool_name":"Edit","tool_input":{"file_path":"/p/a \"b\".rs"}}"#;
    assert_eq!(
        run_signal_with("permission", true, edit).0,
        "permission;Edit: /p/a \"b\".rs\nasked;;;Edit;/p/a \"b\".rs\n"
    );
    let long = format!(
        r#"{{"tool_name":"Bash","tool_input":{{"command":"echo one\n{}"}}}}"#,
        "x".repeat(100)
    );
    assert_eq!(
        run_signal_with("permission", true, &long).0,
        format!(
            "permission;Bash: echo one {}\nasked;;;Bash;echo one {}\n",
            "x".repeat(65),
            "x".repeat(71)
        )
    );
}

#[test]
fn session_start_carries_the_folder_claude_works_in() {
    let worktree = r#"{"cwd":"/Users/me/www/a-long-project-name/.claude/worktrees/bright-running-fox-with-a-longer-name"}"#;
    assert_eq!(
        run_signal_with("session-start", true, worktree).0,
        "session-start;/Users/me/www/a-long-project-name/.claude/worktrees/bright-running-fox-with-a-longer-name\nreset\n"
    );
    let compact = r#"{"cwd":"/p","source":"compact"}"#;
    assert_eq!(
        run_signal_with("session-start", true, compact).0,
        sequence("session-start;/p")
    );
}

#[test]
fn tool_and_agent_signals_carry_their_ids() {
    let tool = r#"{"tool_use_id":"tu1","agent_id":"ag1","tool_name":"Grep","tool_input":{"pattern":"a;b"}}"#;
    assert_eq!(
        run_signal_with("tool-start", true, tool).0,
        sequence("tool-start;tu1;ag1;Grep;a;b")
    );
    assert_eq!(
        run_signal_with("tool-done", true, tool).0,
        sequence("tool-done;ag1")
    );
    let agent = r#"{"agent_id":"ag1","agent_type":"Explore"}"#;
    assert_eq!(
        run_signal_with("agent-start", true, agent).0,
        sequence("agent-start;ag1;Explore")
    );
}

#[test]
fn a_failure_signal_carries_its_reason() {
    let failed = r#"{"error":"rate_limit"}"#;
    assert_eq!(
        run_signal_with("stop-failure", true, failed).0,
        sequence("stop-failure;rate_limit")
    );
}

#[test]
fn signal_is_silent_outside_claude_tyme() {
    let (written, success) = run_signal("permission", false);
    assert!(success);
    assert_eq!(written, "");
}

#[test]
fn hooks_cover_every_event() {
    let text = fs::read_to_string(plugin_dir().join("hooks/hooks.json")).unwrap();
    let hooks: serde_json::Value = serde_json::from_str(&text).unwrap();
    let entries: Vec<(&str, &str)> = hooks["hooks"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|groups| groups.as_array().unwrap())
        .flat_map(|group| {
            let matcher = group["matcher"].as_str().unwrap_or("");
            group["hooks"]
                .as_array()
                .unwrap()
                .iter()
                .map(move |hook| (matcher, hook["command"].as_str().unwrap()))
        })
        .collect();
    for event in [
        "session-start",
        "prompt-submit",
        "permission",
        "ask",
        "tool-done",
        "stop",
        "stop-failure",
        "idle",
        "tool-start",
        "agent-start",
        "agent-stop",
        "denied",
    ] {
        let wanted = format!("signal.sh\" {event}");
        assert!(
            entries
                .iter()
                .any(|(_, command)| command.ends_with(&wanted)),
            "missing {event}"
        );
    }
    assert!(entries.iter().any(|(matcher, command)| {
        *matcher == "Edit|Write|MultiEdit" && command.ends_with("baseline.sh\"")
    }));
}

struct Scratch(TempDir);

impl Scratch {
    fn new() -> Scratch {
        let temp = TempDir::with_prefix("claude-tyme-").unwrap();
        fs::create_dir_all(temp.path().join("session")).unwrap();
        fs::create_dir_all(temp.path().join("work")).unwrap();
        Scratch(temp)
    }

    fn session(&self) -> PathBuf {
        self.0.path().canonicalize().unwrap().join("session")
    }

    fn work(&self) -> PathBuf {
        self.0.path().canonicalize().unwrap().join("work")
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
    let scratch = Scratch::new();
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
    let scratch = Scratch::new();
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
fn baseline_leaves_the_copy_to_the_mod_once_it_has_loaded() {
    let scratch = Scratch::new();
    let file = scratch.work().join("a.txt");
    fs::write(&file, "one").unwrap();
    fs::write(scratch.session().join("mod-loaded"), "").unwrap();
    run_baseline(&file, Some(&scratch.session()));
    assert!(!baseline_of(&scratch.session(), &file).exists());
}

#[test]
fn baseline_skips_files_in_a_git_repo() {
    let scratch = Scratch::new();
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
fn baseline_ignores_a_path_that_climbs_out() {
    let scratch = Scratch::new();
    run_baseline(Path::new("/../../escape.txt"), Some(&scratch.session()));
    assert!(!scratch.session().join("baseline").exists());
    assert!(!scratch.0.path().join("escape.txt").exists());
}

#[test]
fn baseline_is_silent_outside_claude_tyme() {
    let scratch = Scratch::new();
    let file = scratch.work().join("d.txt");
    fs::write(&file, "x").unwrap();
    run_baseline(&file, None);
    assert!(!scratch.session().join("baseline").exists());
}
