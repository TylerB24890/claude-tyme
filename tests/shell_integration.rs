mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use claude_tyme::input::highlight::load_names;
use claude_tyme::shell_integration::{ShellPaths, install, submit_bytes, tty_options};
use claude_tyme::terminal::session::{GridSize, Session};
use claude_tyme::terminal::signals::{ClaudeSignal, Signal};
use tempfile::TempDir;

use common::{screen_text, wait_until};

struct TestShell {
    session: Session,
    paths: ShellPaths,
    home: PathBuf,
    seen: Vec<Signal>,
    _root: TempDir,
}

impl TestShell {
    fn start(zshenv: &str) -> TestShell {
        let temp = TempDir::with_prefix("claude-tyme-").unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".zshrc"), "").unwrap();
        std::fs::write(home.join(".zshenv"), zshenv).unwrap();

        let paths = install(&root.join("app")).unwrap();
        let parent_env = HashMap::from([
            ("HOME".to_owned(), home.display().to_string()),
            (
                "PATH".to_owned(),
                "/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
            ),
        ]);
        let size = GridSize {
            cols: 100,
            rows: 30,
            cell_width: 8,
            cell_height: 16,
        };
        let session = Session::spawn(
            &tty_options(&paths, &parent_env, &home),
            size,
            Arc::new(|| {}),
            &paths.token,
            &paths.events(),
        )
        .unwrap();
        let mut shell = TestShell {
            session,
            paths,
            home,
            seen: Vec::new(),
            _root: temp,
        };
        shell.wait_for(|s| *s == Signal::Prompt);
        shell
    }

    fn wait_for(&mut self, matches: impl Fn(&Signal) -> bool) {
        let start = self.seen.len();
        wait_until(|| {
            self.seen.extend(self.session.signals());
            self.seen[start..].iter().any(&matches)
        });
    }

    fn submit(&self, text: &str) {
        self.session.write(submit_bytes(&self.paths, text).unwrap());
    }

    fn wait_for_screen(&self, needle: &str) {
        wait_until(|| self.screen().contains(needle));
    }

    fn screen(&self) -> String {
        screen_text(&self.session)
    }

    fn prompts(&self) -> usize {
        self.seen.iter().filter(|s| **s == Signal::Prompt).count()
    }
}

#[test]
fn the_prompt_follows_the_folder_written() {
    let shell = TestShell::start("");
    let cwd = std::fs::read_to_string(shell.paths.session_dir.join("cwd")).unwrap();
    assert_eq!(cwd, format!("{}\n", shell.home.display()));
}

#[test]
fn claude_events_arrive_through_the_fifo_but_printed_marks_do_not() {
    let mut shell = TestShell::start("");
    shell.submit("printf '\\033]777;claude-tyme;submitted\\007'; printf 'stop\\n' > \"$CLAUDE_TYME_DIR/claude-events\"");
    shell.wait_for(|s| *s == Signal::Claude(ClaudeSignal::Stop, String::new()));
    assert_eq!(
        shell
            .seen
            .iter()
            .filter(|s| **s == Signal::Submitted)
            .count(),
        1
    );
}

#[test]
fn user_zshenv_still_loads() {
    let shell = TestShell::start("export TYME_TEST=loaded\n");
    shell.submit("echo \"[$TYME_TEST]\"");
    shell.wait_for_screen("[loaded]");
}

#[test]
fn exec_reports_first_word_after_assignments() {
    let mut shell = TestShell::start("");
    shell.submit("FOO=1 echo hi");
    shell.wait_for(|s| *s == Signal::Exec("echo".into()));
}

#[test]
fn submit_is_acknowledged() {
    let mut shell = TestShell::start("");
    shell.submit("true");
    shell.wait_for(|s| *s == Signal::Submitted);
}

#[test]
fn submit_preserves_unicode() {
    let shell = TestShell::start("");
    shell.submit("echo héllo 🚀");
    shell.wait_for_screen("\nhéllo 🚀");
}

#[test]
fn submit_multiline_command_runs_once() {
    let mut shell = TestShell::start("");
    shell.submit("echo one\necho two");
    shell.wait_for_screen("\ntwo");
    shell.wait_for(|s| *s == Signal::Prompt);
    std::thread::sleep(Duration::from_millis(300));
    shell.seen.extend(shell.session.signals());
    assert!(shell.screen().contains("\none"));
    assert_eq!(shell.prompts(), 2);
}

#[test]
fn unclosed_quote_continues_on_the_next_submit() {
    let mut shell = TestShell::start("");
    shell.submit("echo \"abc");
    shell.wait_for(|s| *s == Signal::Submitted);
    shell.submit("def\"");
    shell.wait_for(|s| *s == Signal::Prompt);
    assert!(shell.screen().contains("\nabc "));
    assert!(shell.screen().contains("\ndef "));
    assert_eq!(shell.prompts(), 2);
}

#[test]
fn submit_replaces_typed_ahead_text() {
    let shell = TestShell::start("");
    shell.session.write(b"garbage".to_vec());
    shell.submit("echo clean");
    shell.wait_for_screen("\nclean");
    assert!(!shell.screen().contains("not found"));
}

#[test]
fn path_file_holds_the_shell_path() {
    let shell = TestShell::start("");
    let path = std::fs::read_to_string(shell.paths.session_dir.join("path")).unwrap();
    assert!(path.split(':').any(|dir| dir == "/bin"));
    assert!(path.ends_with('\n') && path.lines().count() == 1);
}

#[test]
fn names_file_lists_builtins_and_commands() {
    let shell = TestShell::start("");
    let names = load_names(&shell.paths.session_dir.join("names"));
    assert!(names.contains("cd"));
    assert!(names.contains("ls"));
}
