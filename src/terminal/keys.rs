use alacritty_terminal::term::TermMode;
use eframe::egui::{Key, Modifiers};

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

pub fn encode_key(key: Key, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if mods.mac_cmd {
        return None;
    }
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let modifier = 1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8;

    let bytes = match key {
        Key::Enter => b"\r".to_vec(),
        Key::Backspace => vec![0x7f],
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Escape => b"\x1b".to_vec(),
        Key::ArrowUp => cursor_key(b'A', modifier, app_cursor),
        Key::ArrowDown => cursor_key(b'B', modifier, app_cursor),
        Key::ArrowRight => cursor_key(b'C', modifier, app_cursor),
        Key::ArrowLeft => cursor_key(b'D', modifier, app_cursor),
        Key::Home => cursor_key(b'H', modifier, app_cursor),
        Key::End => cursor_key(b'F', modifier, app_cursor),
        Key::Insert => tilde_key(2, modifier),
        Key::Delete => tilde_key(3, modifier),
        Key::PageUp => tilde_key(5, modifier),
        Key::PageDown => tilde_key(6, modifier),
        Key::F1 => cursor_key(b'P', modifier, true),
        Key::F2 => cursor_key(b'Q', modifier, true),
        Key::F3 => cursor_key(b'R', modifier, true),
        Key::F4 => cursor_key(b'S', modifier, true),
        Key::F5 => tilde_key(15, modifier),
        Key::F6 => tilde_key(17, modifier),
        Key::F7 => tilde_key(18, modifier),
        Key::F8 => tilde_key(19, modifier),
        Key::F9 => tilde_key(20, modifier),
        Key::F10 => tilde_key(21, modifier),
        Key::F11 => tilde_key(23, modifier),
        Key::F12 => tilde_key(24, modifier),
        _ if mods.ctrl => return ctrl_byte(key).map(|byte| vec![byte]),
        _ => return None,
    };
    Some(bytes)
}

pub fn encode_text(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let cleaned: String = text
        .replace("\x1b[201~", "")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .map(|c| if c == '\n' { '\r' } else { c })
        .collect();

    if !mode.contains(TermMode::BRACKETED_PASTE) {
        return cleaned.into_bytes();
    }
    [PASTE_START, cleaned.as_bytes(), PASTE_END].concat()
}

pub fn claude_submit(text: &str) -> Vec<u8> {
    let mut bytes = encode_paste(text, TermMode::BRACKETED_PASTE);
    bytes.push(b'\r');
    bytes
}

/// Claude Code's Ctrl+U deletes one line, so each line takes a Ctrl+U plus a Backspace for its newline. Both do nothing on an empty input.
pub fn claude_clear_input(lines: usize) -> Vec<u8> {
    b"\x15\x7f".repeat(lines)
}

fn cursor_key(letter: u8, modifier: u8, application: bool) -> Vec<u8> {
    if modifier > 1 {
        format!("\x1b[1;{modifier}{}", letter as char).into_bytes()
    } else if application {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

fn tilde_key(code: u8, modifier: u8) -> Vec<u8> {
    if modifier > 1 {
        format!("\x1b[{code};{modifier}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn ctrl_byte(key: Key) -> Option<u8> {
    match key {
        Key::Space => Some(0x00),
        Key::OpenBracket => Some(0x1b),
        Key::Backslash => Some(0x1c),
        Key::CloseBracket => Some(0x1d),
        _ => match key.name().as_bytes() {
            [letter] if letter.is_ascii_uppercase() => Some(letter & 0x1f),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::CTRL;
    const SHIFT: Modifiers = Modifiers::SHIFT;

    fn key(key: Key, mods: Modifiers, mode: TermMode) -> Vec<u8> {
        encode_key(key, mods, mode).unwrap()
    }

    #[test]
    fn up_arrow_normal() {
        assert_eq!(key(Key::ArrowUp, NONE, TermMode::empty()), b"\x1b[A");
    }

    #[test]
    fn up_arrow_app_cursor() {
        assert_eq!(key(Key::ArrowUp, NONE, TermMode::APP_CURSOR), b"\x1bOA");
    }

    #[test]
    fn ctrl_left_has_modifier() {
        assert_eq!(key(Key::ArrowLeft, CTRL, TermMode::empty()), b"\x1b[1;5D");
    }

    #[test]
    fn ctrl_c_is_etx() {
        assert_eq!(key(Key::C, CTRL, TermMode::empty()), [0x03]);
    }

    #[test]
    fn shift_tab_is_backtab() {
        assert_eq!(key(Key::Tab, SHIFT, TermMode::empty()), b"\x1b[Z");
    }

    #[test]
    fn backspace_is_del() {
        assert_eq!(key(Key::Backspace, NONE, TermMode::empty()), [0x7f]);
    }

    #[test]
    fn printable_key_is_none() {
        assert_eq!(encode_key(Key::A, NONE, TermMode::empty()), None);
    }

    #[test]
    fn cmd_key_is_none() {
        assert_eq!(
            encode_key(Key::C, Modifiers::MAC_CMD, TermMode::empty()),
            None
        );
    }

    #[test]
    fn paste_bracketed() {
        assert_eq!(
            encode_paste("a\nb", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a\rb\x1b[201~"
        );
    }

    #[test]
    fn paste_plain() {
        assert_eq!(encode_paste("a\r\nb", TermMode::empty()), b"a\rb");
    }

    #[test]
    fn paste_keeps_lone_carriage_return_as_line_break() {
        assert_eq!(encode_paste("a\rb", TermMode::empty()), b"a\rb");
    }

    #[test]
    fn paste_strips_paste_end_and_controls() {
        assert_eq!(
            encode_paste("a\x1b[201~b\x07c\td", TermMode::BRACKETED_PASTE),
            b"\x1b[200~abc\td\x1b[201~"
        );
    }

    #[test]
    fn claude_submit_wraps_and_enters() {
        assert_eq!(
            claude_submit("hi 🚀"),
            "\x1b[200~hi 🚀\x1b[201~\r".as_bytes()
        );
    }
}
