use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::tty::{Options, Shell};
use tyme_term::terminal::session::{GridSize, Session};
use tyme_term::terminal::signals::Signal;

fn spawn(program: &str, args: &[&str]) -> Session {
    let options = Options {
        shell: Some(Shell::new(
            program.to_owned(),
            args.iter().map(|a| a.to_string()).collect(),
        )),
        ..Default::default()
    };
    let size = GridSize {
        cols: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    Session::spawn(&options, size, Arc::new(|| {})).unwrap()
}

fn screen_text(session: &Session) -> String {
    let emulator = session.emulator();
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

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn child_output_reaches_grid() {
    let session = spawn("/bin/echo", &["hello tyme"]);
    wait_until(|| session.events().iter().any(|e| matches!(e, Event::Exit)));
    assert!(screen_text(&session).contains("hello tyme"));
}

#[test]
fn written_bytes_reach_child() {
    let session = spawn("/bin/cat", &[]);
    session.write(b"ping\r".to_vec());
    wait_until(|| screen_text(&session).contains("ping"));
}

#[test]
fn resize_reaches_child() {
    let mut session = spawn("/bin/sh", &["-c", "sleep 0.5; stty size"]);
    session.resize(GridSize {
        cols: 100,
        rows: 30,
        cell_width: 8,
        cell_height: 16,
    });
    wait_until(|| screen_text(&session).contains("30 100"));
}

#[test]
fn signals_reach_session() {
    let session = spawn("/usr/bin/printf", &["\\033]777;tyme-term;prompt\\007hi"]);
    wait_until(|| session.signals().contains(&Signal::Prompt));
}

#[test]
fn close_kills_a_child_that_ignores_sighup() {
    let session = spawn("/bin/sh", &["-c", "trap '' HUP; sleep 60"]);
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    session.close().join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn close_returns_without_waiting_for_the_child() {
    let session = spawn("/bin/sh", &["-c", "trap '' HUP; sleep 5"]);
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    session.close();
    assert!(start.elapsed() < Duration::from_secs(1));
}
