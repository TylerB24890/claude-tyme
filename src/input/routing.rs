use alacritty_terminal::term::TermMode;
use eframe::egui::{Event, Key, Modifiers};

use crate::input::mode::{ClaudeBox, HideReason, Mode, ModeEvent};
use crate::terminal::keys::{encode_key, encode_paste, encode_text};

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
    pub completing: bool,
    pub suggesting: bool,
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
    CompleteUp,
    CompleteDown,
    CompleteAccept,
    CompleteClose,
    AcceptSuggestion,
    Ignore,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shortcut {
    NewTab,
    CloseTab,
    ToggleTree,
    ToggleChanges,
    ToggleSession,
    ToggleServers,
    Quit,
    Save,
    SwitchTo(usize),
    OpenPalette,
    NewWorktreeTab,
    Find,
    GoToDefinition,
    RenameSymbol,
    QuickFix,
    FormatDocument,
    TogglePopOut,
    FocusPopOut,
}

pub struct Frame {
    pub mode: Mode,
    pub routes: Vec<Route>,
    pub held: Vec<Event>,
    pub copy: bool,
}

/// egui applies box edits after routing, so input that follows a box edit waits for the next frame to see the box as it really is.
pub fn route_frame(
    events: &mut Vec<Event>,
    mut mode: Mode,
    state: BoxState,
    term_mode: TermMode,
    has_selection: bool,
) -> Frame {
    let mut routes = Vec::new();
    let mut held = Vec::new();
    let mut copy = false;
    let mut box_edited = false;

    events.retain(|event| {
        if box_edited && matches!(event, Event::Key { .. } | Event::Text(_) | Event::Paste(_)) {
            held.push(event.clone());
            return false;
        }
        let input = match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => Input::Key {
                key: *key,
                mods: *modifiers,
            },
            Event::Text(text) => Input::Text(text.clone()),
            Event::Copy if has_selection => {
                copy = true;
                return false;
            }
            Event::Paste(text) if !mode.box_active() => {
                routes.push(Route::Pty(encode_paste(text, term_mode)));
                return false;
            }
            Event::Paste(_) => {
                box_edited = true;
                return true;
            }
            _ => return true,
        };

        let box_was_active = mode.box_active();
        let routed = route(mode, &input, state, term_mode);
        mode = match routed {
            Route::Toggle => mode.next(&ModeEvent::Toggle),
            Route::Handoff(_) => mode.next(&ModeEvent::Handoff),
            Route::EscToClaude => mode.next(&ModeEvent::EscWhileHidden),
            _ => mode,
        };
        box_edited = routed == Route::Box;
        let keep = box_edited || (routed == Route::Ignore && !box_was_active);
        routes.push(routed);
        keep
    });

    Frame {
        mode,
        routes,
        held,
        copy,
    }
}

/// While the file pane has focus only Cmd+I is routed, so it still toggles the box.
pub fn route_toggles(events: &mut Vec<Event>, mut mode: Mode) -> Mode {
    events.retain(|event| {
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return true;
        };
        let input = Input::Key {
            key: *key,
            mods: *modifiers,
        };
        if route(mode, &input, BoxState::default(), TermMode::empty()) != Route::Toggle {
            return true;
        }
        mode = mode.next(&ModeEvent::Toggle);
        false
    });
    mode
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
        Key::P | Key::K => Some(Shortcut::OpenPalette),
        Key::S => Some(Shortcut::Save),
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

    let claude = mode.is_claude();
    let (key, mods) = match input {
        Input::Text(text) if claude && state.empty && (text == "/" || text == "!") => {
            return Route::Handoff(encode_text(text));
        }
        Input::Text(_) => return Route::Box,
        Input::Key { key, mods } => (*key, *mods),
    };

    if claude && state.completing && mods.is_none() {
        match key {
            Key::ArrowUp => return Route::CompleteUp,
            Key::ArrowDown => return Route::CompleteDown,
            Key::Enter | Key::Tab => return Route::CompleteAccept,
            Key::Escape => return Route::CompleteClose,
            _ => {}
        }
    }

    if state.suggesting && mods.is_none() && matches!(key, Key::ArrowRight | Key::Tab) {
        return Route::AcceptSuggestion;
    }

    match key {
        Key::Enter if mods.is_none() && claude && state.empty => Route::Ignore,
        Key::Enter if mods.is_none() => Route::Submit,
        Key::ArrowLeft if mods.is_none() && claude && state.empty => {
            encode_key(key, mods, term_mode).map_or(Route::Ignore, Route::Handoff)
        }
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
    use eframe::egui::{self, Key, Modifiers};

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
        completing: false,
        suggesting: false,
    };
    const TYPED: BoxState = BoxState {
        empty: false,
        on_first_row: false,
        on_last_row: false,
        completing: false,
        suggesting: false,
    };
    const FIRST_ROW: BoxState = BoxState {
        empty: false,
        on_first_row: true,
        on_last_row: false,
        completing: false,
        suggesting: false,
    };
    const COMPLETING: BoxState = BoxState {
        empty: false,
        on_first_row: true,
        on_last_row: true,
        completing: true,
        suggesting: false,
    };
    const MIDDLE_ROW: BoxState = TYPED;
    const LAST_ROW: BoxState = BoxState {
        empty: false,
        on_first_row: false,
        on_last_row: true,
        completing: false,
        suggesting: false,
    };

    #[test]
    fn completion_list_takes_its_keys_first() {
        let r = |input: Input| route(VISIBLE, &input, COMPLETING, TermMode::empty());
        assert_eq!(r(key(Key::ArrowUp, NONE)), Route::CompleteUp);
        assert_eq!(r(key(Key::ArrowDown, NONE)), Route::CompleteDown);
        assert_eq!(r(key(Key::Enter, NONE)), Route::CompleteAccept);
        assert_eq!(r(key(Key::Tab, NONE)), Route::CompleteAccept);
        assert_eq!(r(key(Key::Escape, NONE)), Route::CompleteClose);
        assert_eq!(r(key(Key::Enter, SHIFT)), Route::Box);
        assert_eq!(r(text("a")), Route::Box);
    }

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
        assert_eq!(shortcut(Key::P, CMD), Some(Shortcut::OpenPalette));
        assert_eq!(shortcut(Key::S, CMD), Some(Shortcut::Save));
        assert_eq!(shortcut(Key::K, CMD), Some(Shortcut::OpenPalette));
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
    fn claude_slash_bang_or_left_in_empty_box_hands_off() {
        assert_eq!(
            route(VISIBLE, &text("/"), EMPTY, TermMode::empty()),
            Route::Handoff(b"/".to_vec())
        );
        assert_eq!(
            route(
                VISIBLE,
                &key(Key::ArrowLeft, NONE),
                EMPTY,
                TermMode::empty()
            ),
            Route::Handoff(b"\x1b[D".to_vec())
        );
        assert_eq!(
            route(
                VISIBLE,
                &key(Key::ArrowLeft, NONE),
                TYPED,
                TermMode::empty()
            ),
            Route::Box
        );
        assert_eq!(
            route(
                SHELL_ON,
                &key(Key::ArrowLeft, NONE),
                EMPTY,
                TermMode::empty()
            ),
            Route::Box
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

    fn press(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: NONE,
        }
    }

    fn typed(text: &str) -> egui::Event {
        egui::Event::Text(text.to_owned())
    }

    fn frame(mode: Mode, state: BoxState, events: Vec<egui::Event>) -> (Frame, Vec<egui::Event>) {
        let mut events = events;
        let frame = route_frame(&mut events, mode, state, TermMode::empty(), false);
        (frame, events)
    }

    #[test]
    fn route_toggles_takes_only_cmd_i() {
        let cmd_i = egui::Event::Key {
            key: Key::I,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: CMD,
        };
        let mut events = vec![typed("i"), cmd_i, press(Key::A)];
        let mode = route_toggles(&mut events, SHELL_ON);
        assert_eq!(mode, Mode::Shell { box_on: false });
        assert_eq!(events, vec![typed("i"), press(Key::A)]);
    }

    #[test]
    fn slash_after_typing_in_one_frame_waits_for_the_box() {
        let (frame, kept) = frame(VISIBLE, EMPTY, vec![typed("a"), typed("/")]);
        assert_eq!(frame.routes, vec![Route::Box]);
        assert_eq!(kept, vec![typed("a")]);
        assert_eq!(frame.held, vec![typed("/")]);
    }

    #[test]
    fn enter_after_typing_in_one_frame_waits_for_the_box() {
        let (frame, kept) = frame(VISIBLE, EMPTY, vec![typed("x"), press(Key::Enter)]);
        assert_eq!(frame.routes, vec![Route::Box]);
        assert_eq!(kept, vec![typed("x")]);
        assert_eq!(frame.held, vec![press(Key::Enter)]);
    }

    #[test]
    fn paste_into_the_box_holds_later_input() {
        let (frame, kept) = frame(
            VISIBLE,
            EMPTY,
            vec![egui::Event::Paste("p".into()), typed("/")],
        );
        assert_eq!(kept, vec![egui::Event::Paste("p".into())]);
        assert_eq!(frame.held, vec![typed("/")]);
    }

    #[test]
    fn input_before_a_box_edit_is_routed_now() {
        let (frame, kept) = frame(SHELL_ON, TYPED, vec![press(Key::Enter), typed("a")]);
        assert_eq!(frame.routes, vec![Route::Submit, Route::Box]);
        assert_eq!(kept, vec![typed("a")]);
        assert!(frame.held.is_empty());
    }

    #[test]
    fn hidden_box_holds_nothing() {
        let (frame, kept) = frame(Mode::Running, EMPTY, vec![typed("a"), typed("b")]);
        assert_eq!(
            frame.routes,
            vec![Route::Pty(b"a".to_vec()), Route::Pty(b"b".to_vec())]
        );
        assert!(kept.is_empty());
        assert!(frame.held.is_empty());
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
