use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use tyme_term::input::highlight::load_names;
use tyme_term::shell_integration::{ShellPaths, install, submit_bytes, tty_options};
use tyme_term::terminal::session::{GridSize, Session};
use tyme_term::terminal::signals::Signal;

struct TestShell {
    session: Session,
    paths: ShellPaths,
    home: PathBuf,
    seen: Vec<Signal>,
}

impl TestShell {
    fn start(name: &str, zshenv: &str) -> TestShell {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("tyme-test-{name}-{}", std::process::id()));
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
        )
        .unwrap();
        let mut shell = TestShell {
            session,
            paths,
            home,
            seen: Vec::new(),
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
        let emulator = self.session.emulator();
        let grid = emulator.term.grid();
        let mut text = String::new();
        for row in 0..grid.screen_lines() {
            for col in 0..grid.columns() {
                text.push(grid[Line(row as i32)][Column(col)].c);
            }
            text.push('\n');
        }
        text
    }

    fn prompts(&self) -> usize {
        self.seen.iter().filter(|s| **s == Signal::Prompt).count()
    }
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn prompt_and_cwd_signals_arrive() {
    let shell = TestShell::start("cwd", "");
    assert!(shell.seen.contains(&Signal::Cwd(shell.home.clone())));
}

#[test]
fn user_zshenv_still_loads() {
    let shell = TestShell::start("zshenv", "export TYME_TEST=loaded\n");
    shell.submit("echo \"[$TYME_TEST]\"");
    shell.wait_for_screen("[loaded]");
}

#[test]
fn exec_reports_first_word_after_assignments() {
    let mut shell = TestShell::start("exec", "");
    shell.submit("FOO=1 echo hi");
    shell.wait_for(|s| *s == Signal::Exec("echo".into()));
}

#[test]
fn submit_is_acknowledged() {
    let mut shell = TestShell::start("ack", "");
    shell.submit("true");
    shell.wait_for(|s| *s == Signal::Submitted);
}

#[test]
fn submit_preserves_unicode() {
    let shell = TestShell::start("unicode", "");
    shell.submit("echo héllo 🚀");
    shell.wait_for_screen("\nhéllo 🚀");
}

#[test]
fn submit_multiline_command_runs_once() {
    let mut shell = TestShell::start("multiline", "");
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
    let mut shell = TestShell::start("unclosed", "");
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
    let shell = TestShell::start("typeahead", "");
    shell.session.write(b"garbage".to_vec());
    shell.submit("echo clean");
    shell.wait_for_screen("\nclean");
    assert!(!shell.screen().contains("not found"));
}

#[test]
fn path_file_holds_the_shell_path() {
    let shell = TestShell::start("path", "");
    let path = std::fs::read_to_string(shell.paths.session_dir.join("path")).unwrap();
    assert!(path.split(':').any(|dir| dir == "/bin"));
    assert!(path.ends_with('\n') && path.lines().count() == 1);
}

#[test]
fn names_file_lists_builtins_and_commands() {
    let shell = TestShell::start("names", "");
    let names = load_names(&shell.paths.session_dir.join("names"));
    assert!(names.contains("cd"));
    assert!(names.contains("ls"));
}
