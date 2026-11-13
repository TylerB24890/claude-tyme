use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use eframe::egui::Color32;

use crate::render::theme;

const FOREGROUND: Rgb = rgb(0xd4, 0xd4, 0xd4);
const BACKGROUND: Rgb = rgb(
    theme::BACKGROUND.r(),
    theme::BACKGROUND.g(),
    theme::BACKGROUND.b(),
);

const ANSI: [Rgb; 16] = [
    rgb(0x00, 0x00, 0x00),
    rgb(0xcd, 0x31, 0x31),
    rgb(0x0d, 0xbc, 0x79),
    rgb(0xe5, 0xe5, 0x10),
    rgb(0x24, 0x72, 0xc8),
    rgb(0xbc, 0x3f, 0xbc),
    rgb(0x11, 0xa8, 0xcd),
    rgb(0xe5, 0xe5, 0xe5),
    rgb(0x66, 0x66, 0x66),
    rgb(0xf1, 0x4c, 0x4c),
    rgb(0x23, 0xd1, 0x8b),
    rgb(0xf5, 0xf5, 0x43),
    rgb(0x3b, 0x8e, 0xea),
    rgb(0xd6, 0x70, 0xd6),
    rgb(0x29, 0xb8, 0xdb),
    rgb(0xe5, 0xe5, 0xe5),
];

const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

fn dim(color: Rgb) -> Rgb {
    let scale = |c: u8| (c as u16 * 2 / 3) as u8;
    rgb(scale(color.r), scale(color.g), scale(color.b))
}

fn to_color32(color: Rgb) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

pub fn ansi(color: NamedColor) -> Color32 {
    to_color32(ANSI[color as usize])
}

pub fn foreground() -> Color32 {
    to_color32(FOREGROUND)
}

pub struct Palette {
    colors: [Rgb; COUNT],
}

impl Default for Palette {
    fn default() -> Palette {
        let mut colors = [BACKGROUND; COUNT];
        colors[..16].copy_from_slice(&ANSI);
        for i in 0..216 {
            colors[16 + i] = rgb(
                CUBE_LEVELS[i / 36],
                CUBE_LEVELS[(i / 6) % 6],
                CUBE_LEVELS[i % 6],
            );
        }
        for i in 0..24 {
            let level = 8 + 10 * i as u8;
            colors[232 + i] = rgb(level, level, level);
        }
        colors[NamedColor::Foreground as usize] = FOREGROUND;
        colors[NamedColor::Background as usize] = BACKGROUND;
        colors[NamedColor::Cursor as usize] = FOREGROUND;
        for i in 0..8 {
            colors[NamedColor::DimBlack as usize + i] = dim(ANSI[i]);
        }
        colors[NamedColor::BrightForeground as usize] = FOREGROUND;
        colors[NamedColor::DimForeground as usize] = dim(FOREGROUND);
        Palette { colors }
    }
}

impl Palette {
    pub fn rgb(&self, index: usize, overrides: &Colors) -> Rgb {
        overrides[index].unwrap_or(self.colors[index])
    }

    pub fn cell_colors(&self, cell: &Cell, overrides: &Colors) -> (Color32, Color32) {
        let mut fg_color = cell.fg;
        if cell.flags.contains(Flags::BOLD)
            && let Color::Named(named) = fg_color
            && (named as usize) < 8
        {
            fg_color = Color::Named(named.to_bright());
        }

        let mut fg = self.resolve(fg_color, overrides);
        let mut bg = self.resolve(cell.bg, overrides);
        if cell.flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        (to_color32(fg), to_color32(bg))
    }

    fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb,
            Color::Indexed(index) => self.rgb(index as usize, overrides),
            Color::Named(named) => self.rgb(named as usize, overrides),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Color32 {
        Color32::from_hex(s).unwrap()
    }

    fn colors(fg: Color, bg: Color, flags: Flags, overrides: &Colors) -> (Color32, Color32) {
        let cell = Cell {
            fg,
            bg,
            flags,
            ..Cell::default()
        };
        Palette::default().cell_colors(&cell, overrides)
    }

    fn fg(color: Color, flags: Flags) -> Color32 {
        colors(
            color,
            Color::Named(NamedColor::Background),
            flags,
            &Colors::default(),
        )
        .0
    }

    #[test]
    fn named_red_resolves_to_ansi_1() {
        assert_eq!(
            fg(Color::Named(NamedColor::Red), Flags::empty()),
            hex("#cd3131")
        );
    }

    #[test]
    fn bold_named_red_uses_bright() {
        assert_eq!(
            fg(Color::Named(NamedColor::Red), Flags::BOLD),
            hex("#f14c4c")
        );
    }

    #[test]
    fn indexed_196_is_cube_red() {
        assert_eq!(
            fg(Color::Indexed(196), Flags::empty()),
            Color32::from_rgb(255, 0, 0)
        );
    }

    #[test]
    fn indexed_244_is_gray_128() {
        assert_eq!(
            fg(Color::Indexed(244), Flags::empty()),
            Color32::from_rgb(128, 128, 128)
        );
    }

    #[test]
    fn spec_passes_through() {
        let spec = Color::Spec(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(fg(spec, Flags::empty()), Color32::from_rgb(1, 2, 3));
    }

    #[test]
    fn inverse_swaps() {
        let result = colors(
            Color::Named(NamedColor::Foreground),
            Color::Named(NamedColor::Background),
            Flags::INVERSE,
            &Colors::default(),
        );
        assert_eq!(result, (hex("#171b1a"), hex("#d4d4d4")));
    }

    #[test]
    fn override_wins() {
        let mut overrides = Colors::default();
        overrides[1] = Some(Rgb { r: 9, g: 9, b: 9 });
        let result = colors(
            Color::Named(NamedColor::Red),
            Color::Named(NamedColor::Background),
            Flags::empty(),
            &overrides,
        );
        assert_eq!(result.0, Color32::from_rgb(9, 9, 9));
    }
}
