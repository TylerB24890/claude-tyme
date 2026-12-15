mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::tty::{Options, Shell};
use claude_tyme::terminal::session::{GridSize, Session};
use claude_tyme::terminal::signals::Signal;

use common::{screen_text, wait_until};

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
    Session::spawn(
        &options,
        size,
        Arc::new(|| {}),
        "t0k",
        Path::new("/nonexistent"),
    )
    .unwrap()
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
    let session = spawn(
        "/usr/bin/printf",
        &["\\033]777;claude-tyme;t0k;prompt\\007hi"],
    );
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

#[test]
fn resize_for_repaint_keeps_the_screen_out_of_history() {
    let script = "for i in $(seq 0 39); do echo \"older $i\"; done; \
                  printf 'screen row 0 %060d'; \
                  for i in $(seq 1 23); do printf '\\nscreen row %s %060d' $i 0; done; \
                  sleep 5";
    let mut session = spawn("/bin/sh", &["-c", script]);
    wait_until(|| screen_text(&session).contains("screen row 23"));

    let history = |session: &Session| {
        let term = &session.emulator().term;
        let top = Point::new(Line(-(term.history_size() as i32)), Column(0));
        term.bounds_to_string(top, Point::new(Line(-1), term.last_column()))
    };
    for rows in [24, 30] {
        session.resize_for_repaint(GridSize {
            cols: 40,
            rows,
            cell_width: 8,
            cell_height: 16,
        });

        let history = history(&session);
        assert!(!history.contains("screen row"), "{history}");
        assert_eq!(history.matches("older ").count(), 40, "{history}");
        assert!(screen_text(&session).trim().is_empty());
    }
}
