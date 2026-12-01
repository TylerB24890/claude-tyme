use std::io::Write;
use std::path::PathBuf;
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
}
