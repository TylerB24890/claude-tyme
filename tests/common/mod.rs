use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use claude_tyme::terminal::session::Session;

/// Every cell of the screen, trailing blanks included.
pub fn screen_text(session: &Session) -> String {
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

pub fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}
