use eframe::egui::{Key, Modifiers};

use crate::editor::command::{Command, Motion};

/// The key bindings of a macOS text view, plus the usual code-editor ones.
pub fn command(key: Key, modifiers: Modifiers, page: usize) -> Option<Command> {
    let Modifiers {
        alt,
        ctrl,
        shift,
        command,
        ..
    } = modifiers;
    let page = page as isize;
    let motion = match key {
        Key::ArrowLeft if command => Motion::LineStart,
        Key::ArrowLeft if alt => Motion::WordLeft,
        Key::ArrowLeft => Motion::Left,
        Key::ArrowRight if command => Motion::LineEnd,
        Key::ArrowRight if alt => Motion::WordRight,
        Key::ArrowRight => Motion::Right,
        Key::ArrowUp if command => Motion::DocumentStart,
        Key::ArrowUp => Motion::Up,
        Key::ArrowDown if command => Motion::DocumentEnd,
        Key::ArrowDown => Motion::Down,
        Key::Home if command => Motion::DocumentStart,
        Key::Home => Motion::LineStart,
        Key::End if command => Motion::DocumentEnd,
        Key::End => Motion::LineEnd,
        Key::PageUp => Motion::Lines(-page),
        Key::PageDown => Motion::Lines(page),
        Key::A if ctrl => Motion::LineStart,
        Key::E if ctrl => Motion::LineEnd,
        Key::F if ctrl => Motion::Right,
        Key::B if ctrl => Motion::Left,
        Key::N if ctrl => Motion::Down,
        Key::P if ctrl => Motion::Up,
        _ => return edit(key, modifiers),
    };
    Some(Command::Move(motion, shift))
}

fn edit(key: Key, modifiers: Modifiers) -> Option<Command> {
    let Modifiers {
        alt,
        ctrl,
        shift,
        command,
        ..
    } = modifiers;
    Some(match key {
        Key::Backspace if command => Command::Delete(Motion::LineStart),
        Key::Backspace if alt => Command::Delete(Motion::WordLeft),
        Key::Backspace => Command::Delete(Motion::Left),
        Key::Delete if command => Command::Delete(Motion::LineEnd),
        Key::Delete if alt => Command::Delete(Motion::WordRight),
        Key::Delete => Command::Delete(Motion::Right),
        Key::K if ctrl => Command::Delete(Motion::LineEnd),
        Key::D if ctrl => Command::Delete(Motion::Right),
        Key::H if ctrl => Command::Delete(Motion::Left),
        Key::Enter if !command => Command::Newline,
        Key::Tab if shift => Command::Outdent,
        Key::Tab => Command::Indent,
        Key::CloseBracket if command => Command::Indent,
        Key::OpenBracket if command => Command::Outdent,
        Key::Slash if command => Command::ToggleComment,
        Key::A if command => Command::SelectAll,
        Key::D if command => Command::AddNextOccurrence,
        Key::Z if command && shift => Command::Redo,
        Key::Z if command => Command::Undo,
        Key::Escape => Command::CollapseCursors,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Option<Command> {
        command(key, modifiers, 20)
    }

    #[test]
    fn arrows_follow_the_macos_modifiers() {
        let moved = |motion, extend| Some(Command::Move(motion, extend));
        assert_eq!(
            key(Key::ArrowLeft, Modifiers::NONE),
            moved(Motion::Left, false)
        );
        assert_eq!(
            key(Key::ArrowLeft, Modifiers::ALT),
            moved(Motion::WordLeft, false)
        );
        assert_eq!(
            key(Key::ArrowRight, Modifiers::COMMAND),
            moved(Motion::LineEnd, false)
        );
        assert_eq!(
            key(Key::ArrowUp, Modifiers::COMMAND),
            moved(Motion::DocumentStart, false)
        );
        let shift_alt = Modifiers::SHIFT | Modifiers::ALT;
        assert_eq!(
            key(Key::ArrowRight, shift_alt),
            moved(Motion::WordRight, true)
        );
        assert_eq!(
            key(Key::PageDown, Modifiers::SHIFT),
            moved(Motion::Lines(20), true)
        );
        assert_eq!(key(Key::E, Modifiers::CTRL), moved(Motion::LineEnd, false));
    }

    #[test]
    fn plain_letters_are_left_to_text_input() {
        for letter in [Key::A, Key::D, Key::E, Key::K, Key::Z, Key::F, Key::Slash] {
            assert_eq!(key(letter, Modifiers::NONE), None);
            assert_eq!(key(letter, Modifiers::SHIFT), None);
        }
    }

    #[test]
    fn editing_keys_map_to_commands() {
        assert_eq!(
            key(Key::Backspace, Modifiers::NONE),
            Some(Command::Delete(Motion::Left))
        );
        assert_eq!(
            key(Key::Backspace, Modifiers::ALT),
            Some(Command::Delete(Motion::WordLeft))
        );
        let line_start = Some(Command::Delete(Motion::LineStart));
        assert_eq!(key(Key::Backspace, Modifiers::COMMAND), line_start);
        assert_eq!(
            key(Key::K, Modifiers::CTRL),
            Some(Command::Delete(Motion::LineEnd))
        );
        assert_eq!(key(Key::Enter, Modifiers::NONE), Some(Command::Newline));
        assert_eq!(key(Key::Enter, Modifiers::COMMAND), None);
        assert_eq!(key(Key::Tab, Modifiers::SHIFT), Some(Command::Outdent));
        assert_eq!(key(Key::Z, Modifiers::COMMAND), Some(Command::Undo));
        let redo = Modifiers::COMMAND | Modifiers::SHIFT;
        assert_eq!(key(Key::Z, redo), Some(Command::Redo));
        assert_eq!(
            key(Key::D, Modifiers::COMMAND),
            Some(Command::AddNextOccurrence)
        );
        assert_eq!(
            key(Key::Slash, Modifiers::COMMAND),
            Some(Command::ToggleComment)
        );
        assert_eq!(
            key(Key::Escape, Modifiers::NONE),
            Some(Command::CollapseCursors)
        );
    }
}
