use alacritty_terminal::term::TermMode;
use eframe::egui::Modifiers;

const LEGACY_MAX: usize = 222;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

pub struct MouseReport {
    pub button: MouseButton,
    pub pressed: bool,
    pub motion: bool,
    pub col: usize,
    pub line: usize,
    pub mods: Modifiers,
}

pub fn encode_mouse(report: &MouseReport, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if report.motion && !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
        return None;
    }

    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let mut code = match report.button {
        _ if !report.pressed && !sgr => 3,
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    if report.motion {
        code += 32;
    }
    code += 4 * report.mods.shift as usize
        + 8 * report.mods.alt as usize
        + 16 * report.mods.ctrl as usize;

    if sgr {
        let action = if report.pressed { 'M' } else { 'm' };
        let sequence = format!(
            "\x1b[<{code};{};{}{action}",
            report.col + 1,
            report.line + 1
        );
        return Some(sequence.into_bytes());
    }
    if report.col > LEGACY_MAX || report.line > LEGACY_MAX {
        return None;
    }
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + code as u8,
        33 + report.col as u8,
        33 + report.line as u8,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseButton::{Left, WheelDown};

    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::CTRL;
    const SGR: TermMode = TermMode::SGR_MOUSE;
    const CLICK: TermMode = TermMode::MOUSE_REPORT_CLICK;
    const DRAG: TermMode = TermMode::MOUSE_DRAG;

    fn report(
        button: MouseButton,
        pressed: bool,
        motion: bool,
        col: usize,
        line: usize,
    ) -> MouseReport {
        MouseReport {
            button,
            pressed,
            motion,
            col,
            line,
            mods: NONE,
        }
    }

    fn enc(
        button: MouseButton,
        pressed: bool,
        motion: bool,
        col: usize,
        line: usize,
        mods: Modifiers,
        mode: TermMode,
    ) -> Vec<u8> {
        let report = MouseReport {
            mods,
            ..report(button, pressed, motion, col, line)
        };
        encode_mouse(&report, mode).unwrap()
    }

    #[test]
    fn sgr_left_press() {
        assert_eq!(
            enc(Left, true, false, 4, 2, NONE, SGR | CLICK),
            b"\x1b[<0;5;3M"
        );
    }

    #[test]
    fn sgr_left_release() {
        assert_eq!(
            enc(Left, false, false, 4, 2, NONE, SGR | CLICK),
            b"\x1b[<0;5;3m"
        );
    }

    #[test]
    fn sgr_wheel_down_with_ctrl() {
        assert_eq!(
            enc(WheelDown, true, false, 0, 0, CTRL, SGR | CLICK),
            b"\x1b[<81;1;1M"
        );
    }

    #[test]
    fn sgr_drag_needs_drag_mode() {
        assert_eq!(
            encode_mouse(&report(Left, true, true, 1, 1), SGR | CLICK),
            None
        );
        assert_eq!(
            enc(Left, true, true, 1, 1, NONE, SGR | DRAG),
            b"\x1b[<32;2;2M"
        );
    }

    #[test]
    fn legacy_press_and_release() {
        assert_eq!(enc(Left, true, false, 0, 0, NONE, CLICK), b"\x1b[M !!");
        assert_eq!(enc(Left, false, false, 0, 0, NONE, CLICK), b"\x1b[M#!!");
    }

    #[test]
    fn legacy_out_of_range_is_none() {
        assert_eq!(
            encode_mouse(&report(Left, true, false, 223, 0), CLICK),
            None
        );
    }

    #[test]
    fn no_mouse_mode_is_none() {
        assert_eq!(
            encode_mouse(&report(Left, true, false, 0, 0), TermMode::empty()),
            None
        );
    }
}
