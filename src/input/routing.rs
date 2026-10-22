use alacritty_terminal::term::TermMode;
use eframe::egui::{Key, Modifiers};

use crate::input::mode::{ClaudeBox, HideReason, Mode};
use crate::terminal::keys::{encode_key, encode_text};

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key { key: Key, mods: Modifiers },
    Text(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BoxState {
    pub empty: bool,
    pub on_first_row: bool,
    pub on_last_row: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Box,
    Pty(Vec<u8>),
    Submit,
    ClearBox,
    Toggle,
    HistoryPrev,
    HistoryNext,
    Handoff(Vec<u8>),
    EscToClaude,
    Ignore,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shortcut {
    NewTab,
    CloseTab,
    SwitchTo(usize),
}

pub fn shortcut(key: Key, mods: Modifiers) -> Option<Shortcut> {
    if !is_cmd_only(&mods) {
        return None;
    }
    let digits = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ];
    match key {
        Key::T => Some(Shortcut::NewTab),
        Key::W => Some(Shortcut::CloseTab),
        _ => digits
            .iter()
            .position(|digit| *digit == key)
            .map(|i| Shortcut::SwitchTo(i + 1)),
    }
}

pub fn route(mode: Mode, input: &Input, state: BoxState, term_mode: TermMode) -> Route {
    if let Input::Key { key: Key::I, mods } = input
        && is_cmd_only(mods)
    {
        return match mode {
            Mode::Shell { .. } | Mode::Claude(_) => Route::Toggle,
            _ => Route::Ignore,
        };
    }

    if !mode.box_active() {
        return match input {
            Input::Key {
                key: Key::Escape, ..
            } if mode == Mode::Claude(ClaudeBox::Hidden(HideReason::Claude)) => Route::EscToClaude,
            Input::Key { key, mods } => to_pty(*key, *mods, term_mode),
            Input::Text(text) => Route::Pty(encode_text(text)),
        };
    }

    let claude = matches!(mode, Mode::Claude(_));
    let (key, mods) = match input {
        Input::Text(text) if claude && state.empty && (text == "/" || text == "!") => {
            return Route::Handoff(encode_text(text));
        }
        Input::Text(_) => return Route::Box,
        Input::Key { key, mods } => (*key, *mods),
    };

    match key {
        Key::Enter if mods.is_none() && claude && state.empty => Route::Ignore,
        Key::Enter if mods.is_none() => Route::Submit,
        Key::ArrowUp if mods.is_none() && state.on_first_row => Route::HistoryPrev,
        Key::ArrowDown if mods.is_none() && state.on_last_row => Route::HistoryNext,
        _ if claude => claude_key(key, mods, term_mode),
        _ => shell_key(key, mods, state),
    }
}

fn claude_key(key: Key, mods: Modifiers, term_mode: TermMode) -> Route {
    match key {
        Key::Escape => Route::Pty(b"\x1b".to_vec()),
        Key::Tab if mods.shift => Route::Pty(b"\x1b[Z".to_vec()),
        Key::Tab => Route::Ignore,
        _ if mods.ctrl => to_pty(key, mods, term_mode),
        _ => Route::Box,
    }
}

fn shell_key(key: Key, mods: Modifiers, state: BoxState) -> Route {
    match key {
        Key::Tab => Route::Ignore,
        Key::C if mods.ctrl => Route::ClearBox,
        Key::D if mods.ctrl && state.empty => Route::Pty(vec![0x04]),
        Key::L if mods.ctrl => Route::Pty(vec![0x0c]),
        _ => Route::Box,
    }
}

fn to_pty(key: Key, mods: Modifiers, term_mode: TermMode) -> Route {
    encode_key(key, mods, term_mode).map_or(Route::Ignore, Route::Pty)
}

fn is_cmd_only(mods: &Modifiers) -> bool {
    mods.mac_cmd && !mods.shift && !mods.alt && !mods.ctrl
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::mode::{ClaudeBox, HideReason, Mode};
    use alacritty_terminal::term::TermMode;
    use eframe::egui::{Key, Modifiers};

    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::CTRL;
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const CMD: Modifiers = Modifiers::MAC_CMD;

    const SHELL_ON: Mode = Mode::Shell { box_on: true };
    const VISIBLE: Mode = Mode::Claude(ClaudeBox::Visible);
    const HIDDEN_CLAUDE: Mode = Mode::Claude(ClaudeBox::Hidden(HideReason::Claude));

    const EMPTY: BoxState = BoxState {
        empty: true,
        on_first_row: true,
        on_last_row: true,
    };
    const TYPED: BoxState = BoxState {
        empty: false,
        on_first_row: false,
        on_last_row: false,
    };
    const FIRST_ROW: BoxState = BoxState {
        empty: false,
        on_first_row: true,
        on_last_row: false,
    };
    const MIDDLE_ROW: BoxState = TYPED;
    const LAST_ROW: BoxState = BoxState {
        empty: false,
        on_first_row: false,
        on_last_row: true,
    };

    fn key(key: Key, mods: Modifiers) -> Input {
        Input::Key { key, mods }
    }

    fn text(text: &str) -> Input {
        Input::Text(text.to_owned())
    }

    #[test]
    fn shortcuts_need_cmd_only() {
        assert_eq!(shortcut(Key::T, CMD), Some(Shortcut::NewTab));
        assert_eq!(shortcut(Key::W, CMD), Some(Shortcut::CloseTab));
        assert_eq!(shortcut(Key::Num1, CMD), Some(Shortcut::SwitchTo(1)));
        assert_eq!(shortcut(Key::Num9, CMD), Some(Shortcut::SwitchTo(9)));
        assert_eq!(shortcut(Key::T, NONE), None);
        assert_eq!(shortcut(Key::T, CTRL), None);
        assert_eq!(shortcut(Key::T, CMD | SHIFT), None);
        assert_eq!(shortcut(Key::Num0, CMD), None);
    }

    #[test]
    fn cmd_i_toggles() {
        assert_eq!(
            route(SHELL_ON, &key(Key::I, CMD), EMPTY, TermMode::empty()),
            Route::Toggle
        );
        assert_eq!(
            route(Mode::Running, &key(Key::I, CMD), EMPTY, TermMode::empty()),
            Route::Ignore
        );
    }

    #[test]
    fn running_passes_keys() {
        assert_eq!(
            route(
                Mode::Running,
                &key(Key::ArrowUp, NONE),
                EMPTY,
                TermMode::empty()
            ),
            Route::Pty(b"\x1b[A".to_vec())
        );
    }

    #[test]
    fn running_passes_text() {
        assert_eq!(
            route(Mode::Running, &text("q"), EMPTY, TermMode::empty()),
            Route::Pty(b"q".to_vec())
        );
    }

    #[test]
    fn shell_enter_submits_shift_enter_edits() {
        assert_eq!(
            route(SHELL_ON, &key(Key::Enter, NONE), EMPTY, TermMode::empty()),
            Route::Submit
        );
        assert_eq!(
            route(SHELL_ON, &key(Key::Enter, SHIFT), EMPTY, TermMode::empty()),
            Route::Box
        );
    }

    #[test]
    fn shell_ctrl_keys() {
        assert_eq!(
            route(SHELL_ON, &key(Key::C, CTRL), TYPED, TermMode::empty()),
            Route::ClearBox
        );
        assert_eq!(
            route(SHELL_ON, &key(Key::D, CTRL), EMPTY, TermMode::empty()),
            Route::Pty(vec![0x04])
        );
        assert_eq!(
            route(SHELL_ON, &key(Key::D, CTRL), TYPED, TermMode::empty()),
            Route::Box
        );
        assert_eq!(
            route(SHELL_ON, &key(Key::L, CTRL), TYPED, TermMode::empty()),
            Route::Pty(vec![0x0c])
        );
        assert_eq!(
            route(SHELL_ON, &key(Key::A, CTRL), TYPED, TermMode::empty()),
            Route::Box
        );
    }

    #[test]
    fn shell_tab_is_ignored() {
        assert_eq!(
            route(SHELL_ON, &key(Key::Tab, NONE), TYPED, TermMode::empty()),
            Route::Ignore
        );
    }

    #[test]
    fn history_only_at_edges() {
        assert_eq!(
            route(
                SHELL_ON,
                &key(Key::ArrowUp, NONE),
                FIRST_ROW,
                TermMode::empty()
            ),
            Route::HistoryPrev
        );
        assert_eq!(
            route(
                SHELL_ON,
                &key(Key::ArrowUp, NONE),
                MIDDLE_ROW,
                TermMode::empty()
            ),
            Route::Box
        );
        assert_eq!(
            route(
                VISIBLE,
                &key(Key::ArrowDown, NONE),
                LAST_ROW,
                TermMode::empty()
            ),
            Route::HistoryNext
        );
        assert_eq!(
            route(
                SHELL_ON,
                &key(Key::ArrowUp, SHIFT),
                FIRST_ROW,
                TermMode::empty()
            ),
            Route::Box
        );
    }

    #[test]
    fn claude_box_forwards_esc_ctrl_shift_tab() {
        assert_eq!(
            route(VISIBLE, &key(Key::Escape, NONE), TYPED, TermMode::empty()),
            Route::Pty(b"\x1b".to_vec())
        );
        assert_eq!(
            route(VISIBLE, &key(Key::V, CTRL), TYPED, TermMode::empty()),
            Route::Pty(vec![0x16])
        );
        assert_eq!(
            route(VISIBLE, &key(Key::Tab, SHIFT), TYPED, TermMode::empty()),
            Route::Pty(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            route(VISIBLE, &key(Key::Tab, NONE), TYPED, TermMode::empty()),
            Route::Ignore
        );
        assert_eq!(
            route(VISIBLE, &key(Key::Enter, NONE), TYPED, TermMode::empty()),
            Route::Submit
        );
    }

    #[test]
    fn claude_enter_in_empty_box_sends_nothing() {
        assert_eq!(
            route(VISIBLE, &key(Key::Enter, NONE), EMPTY, TermMode::empty()),
            Route::Ignore
        );
    }

    #[test]
    fn claude_slash_or_bang_in_empty_box_hands_off() {
        assert_eq!(
            route(VISIBLE, &text("/"), EMPTY, TermMode::empty()),
            Route::Handoff(b"/".to_vec())
        );
        assert_eq!(
            route(VISIBLE, &text("!"), EMPTY, TermMode::empty()),
            Route::Handoff(b"!".to_vec())
        );
        assert_eq!(
            route(VISIBLE, &text("/"), TYPED, TermMode::empty()),
            Route::Box
        );
        assert_eq!(
            route(SHELL_ON, &text("/"), EMPTY, TermMode::empty()),
            Route::Box
        );
    }

    #[test]
    fn hidden_claude_esc_reopens() {
        assert_eq!(
            route(
                HIDDEN_CLAUDE,
                &key(Key::Escape, NONE),
                EMPTY,
                TermMode::empty()
            ),
            Route::EscToClaude
        );
        let manual = Mode::Claude(ClaudeBox::Hidden(HideReason::Manual));
        assert_eq!(
            route(manual, &key(Key::Escape, NONE), EMPTY, TermMode::empty()),
            Route::Pty(b"\x1b".to_vec())
        );
    }
}
