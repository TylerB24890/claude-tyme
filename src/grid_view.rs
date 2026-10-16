use std::time::Instant;

use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::point_to_viewport;
use alacritty_terminal::vte::ansi::{CursorShape, NamedColor};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};

use crate::fonts::TermFonts;
use crate::palette::Palette;
use crate::session::{GridSize, Session};

pub fn grid_size(rect: Rect, fonts: &TermFonts) -> GridSize {
    GridSize {
        cols: (rect.width() / fonts.cell_width).floor().max(1.0) as u16,
        rows: (rect.height() / fonts.cell_height).floor().max(1.0) as u16,
        cell_width: fonts.cell_width.round() as u16,
        cell_height: fonts.cell_height.round() as u16,
    }
}

#[derive(Default)]
pub struct GridView {
    size: Option<GridSize>,
}

struct Fill {
    line: usize,
    col: usize,
    end_col: usize,
    color: Color32,
}

struct TextRun {
    line: usize,
    col: usize,
    end_col: usize,
    text: String,
    color: Color32,
    font: FontId,
    decoration: Flags,
    mergeable: bool,
}

impl GridView {
    pub fn size(&self) -> Option<GridSize> {
        self.size
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        session: &mut Session,
        palette: &Palette,
        fonts: &TermFonts,
        show_cursor: bool,
    ) {
        let size = grid_size(rect, fonts);
        if self.size != Some(size) {
            session.resize(size);
            self.size = Some(size);
        }
        if let Some(deadline) = session.flush_sync_timeout() {
            ui.ctx()
                .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }

        let painter = ui.painter_at(rect);
        let cell = Vec2::new(fonts.cell_width, fonts.cell_height);
        let cell_rect = |line: usize, col: usize, cols: usize| {
            let min = rect.min + Vec2::new(col as f32 * cell.x, line as f32 * cell.y);
            Rect::from_min_size(min, Vec2::new(cols as f32 * cell.x, cell.y))
        };

        let emulator = session.emulator();
        let term = &emulator.term;
        let content = term.renderable_content();
        let overrides = content.colors;
        let default_bg = palette.cell_colors(&Cell::default(), overrides).1;

        let mut fills: Vec<Fill> = Vec::new();
        let mut runs: Vec<TextRun> = Vec::new();

        for indexed in content.display_iter {
            if indexed
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let Some(point) = point_to_viewport(content.display_offset, indexed.point) else {
                continue;
            };
            let (line, col) = (point.line, point.column.0);
            let width = if indexed.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let (fg, bg) = palette.cell_colors(&indexed, overrides);

            if bg != default_bg {
                match fills.last_mut() {
                    Some(last) if last.line == line && last.end_col == col && last.color == bg => {
                        last.end_col += width;
                    }
                    _ => fills.push(Fill {
                        line,
                        col,
                        end_col: col + width,
                        color: bg,
                    }),
                }
            }

            let mut text = indexed.c.to_string();
            if let Some(zerowidth) = indexed.zerowidth() {
                text.extend(zerowidth);
            }
            let font = font_for(fonts, indexed.flags);
            let decoration = indexed.flags & (Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            let mergeable = text.len() == 1 && text.is_ascii();

            if let Some(last) = runs.last_mut()
                && mergeable
                && last.mergeable
                && last.line == line
                && last.end_col == col
                && last.color == fg
                && last.font == font
                && last.decoration == decoration
            {
                last.text.push_str(&text);
                last.end_col += width;
                continue;
            }
            if text == " " && decoration.is_empty() {
                continue;
            }
            runs.push(TextRun {
                line,
                col,
                end_col: col + width,
                text,
                color: fg,
                font,
                decoration,
                mergeable,
            });
        }

        for fill in &fills {
            painter.rect_filled(
                cell_rect(fill.line, fill.col, fill.end_col - fill.col),
                0.0,
                fill.color,
            );
        }

        for run in &runs {
            let area = cell_rect(run.line, run.col, run.end_col - run.col);
            painter.text(
                area.min,
                Align2::LEFT_TOP,
                &run.text,
                run.font.clone(),
                run.color,
            );
            let stroke = Stroke::new(1.0, run.color);
            if run.decoration.intersects(Flags::ALL_UNDERLINES) {
                let y = area.max.y - 1.0;
                painter.hline(area.x_range(), y, stroke);
            }
            if run.decoration.contains(Flags::STRIKEOUT) {
                painter.hline(area.x_range(), area.center().y, stroke);
            }
        }

        let cursor = content.cursor;
        if !show_cursor || cursor.shape == CursorShape::Hidden {
            return;
        }
        let Some(point) = point_to_viewport(content.display_offset, cursor.point) else {
            return;
        };
        let color = palette.cell_colors(
            &Cell {
                fg: alacritty_terminal::vte::ansi::Color::Named(NamedColor::Cursor),
                ..Cell::default()
            },
            overrides,
        );
        let cursor_color = color.0;
        let area = cell_rect(point.line, point.column.0, 1);
        match cursor.shape {
            CursorShape::Block => {
                painter.rect_filled(area, 0.0, cursor_color);
                let under = &term.grid()[cursor.point.line][cursor.point.column];
                painter.text(
                    area.min,
                    Align2::LEFT_TOP,
                    under.c,
                    font_for(fonts, under.flags),
                    default_bg,
                );
            }
            CursorShape::Beam => {
                let beam = Rect::from_min_size(area.min, Vec2::new(2.0, area.height()));
                painter.rect_filled(beam, 0.0, cursor_color);
            }
            CursorShape::Underline => {
                let min = Pos2::new(area.min.x, area.max.y - 2.0);
                painter.rect_filled(Rect::from_min_max(min, area.max), 0.0, cursor_color);
            }
            CursorShape::HollowBlock => {
                painter.rect_stroke(
                    area.shrink(0.5),
                    0.0,
                    Stroke::new(1.0, cursor_color),
                    egui::StrokeKind::Inside,
                );
            }
            CursorShape::Hidden => {}
        }
    }
}

fn font_for(fonts: &TermFonts, flags: Flags) -> FontId {
    match (flags.contains(Flags::BOLD), flags.contains(Flags::ITALIC)) {
        (true, true) => fonts.bold_italic.clone(),
        (true, false) => fonts.bold.clone(),
        (false, true) => fonts.italic.clone(),
        (false, false) => fonts.regular.clone(),
    }
}
