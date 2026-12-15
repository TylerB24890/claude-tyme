use std::time::Instant;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{RenderableContent, TermMode, point_to_viewport, viewport_to_point};
use alacritty_terminal::vte::ansi::{CursorShape, NamedColor};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke, Vec2,
};

use crate::render::fonts::TermFonts;
use crate::render::palette::Palette;
use crate::terminal::keys::encode_key;
use crate::terminal::mouse::{MouseButton, MouseReport, encode_mouse};
use crate::terminal::session::{GridSize, Session};

const SELECTION_BACKGROUND: Color32 = Color32::from_rgb(0x26, 0x4f, 0x78);
const LINK: Color32 = Color32::from_rgb(0x61, 0xaf, 0xef);
/// How far past the viewport a wrapped line is searched for the rest of a link.
const LINK_LINES: usize = 10;
const URL: &str = r#"(https?|file)://[^\s<>"'`]+[^\s<>"'`.,;:!?)\]]"#;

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
    pressed: Option<MouseButton>,
    motion_cell: Option<(usize, usize)>,
    scroll_lines: f32,
    url: Option<RegexSearch>,
}

struct CellHit {
    col: usize,
    line: usize,
    side: Side,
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
    style: Flags,
    decoration: Flags,
    mergeable: bool,
}

impl GridView {
    pub fn size(&self) -> Option<GridSize> {
        self.size
    }

    pub fn fit(&mut self, session: &mut Session, size: GridSize, repaints: bool) {
        if self.size != Some(size) {
            if repaints {
                session.resize_for_repaint(size);
            } else {
                session.resize(size);
            }
            self.size = Some(size);
        }
    }

    pub fn selection_text(&self, session: &Session) -> Option<String> {
        session.emulator().term.selection_to_string()
    }

    fn handle_pointer(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        session: &mut Session,
        fonts: &TermFonts,
        size: GridSize,
    ) -> Vec<Match> {
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let mode = *session.emulator().term.mode();
        let hit = |pos: Pos2| {
            let offset = pos - rect.min;
            let col = (offset.x / fonts.cell_width).max(0.0) as usize;
            let line = (offset.y / fonts.cell_height).max(0.0) as usize;
            let side = if offset.x % fonts.cell_width < fonts.cell_width / 2.0 {
                Side::Left
            } else {
                Side::Right
            };
            CellHit {
                col: col.min(size.cols as usize - 1),
                line: line.min(size.rows as usize - 1),
                side,
            }
        };

        if response.contains_pointer() {
            self.scroll_lines += ui.input(|i| i.smooth_scroll_delta.y) / fonts.cell_height;
        }
        let lines = self.scroll_lines.trunc() as i32;
        self.scroll_lines -= lines as f32;
        if lines != 0 {
            let pointer = response.hover_pos().map(hit);
            self.scroll(session, mode, lines, pointer);
        }

        let links = self.visible_links(session);
        let modifiers = ui.input(|i| i.modifiers);
        if modifiers.command
            && let Some(pos) = response.hover_pos()
            && link_at(session, hit(pos), &links).is_some()
        {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if mode.intersects(TermMode::MOUSE_MODE) && !modifiers.shift && !modifiers.command {
            self.report_buttons(ui, rect, session, mode, hit);
        } else if modifiers.command
            && response.clicked()
            && let Some(url) = response
                .interact_pointer_pos()
                .and_then(|pos| link_at(session, hit(pos), &links))
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        } else {
            let origin = ui.input(|i| i.pointer.press_origin()).map(hit);
            let current = response.interact_pointer_pos().map(hit);
            select(&response, session, origin, current);
        }
        links
    }

    fn visible_links(&mut self, session: &Session) -> Vec<Match> {
        let emulator = session.emulator();
        let term = &emulator.term;
        let offset = term.grid().display_offset();
        let top = viewport_to_point(offset, Point::new(0, Column(0)));
        let bottom = viewport_to_point(
            offset,
            Point::new(term.screen_lines() - 1, term.last_column()),
        );
        let mut start = term.line_search_left(top);
        start.line = start.line.max(top.line - LINK_LINES);
        let mut end = term.line_search_right(bottom);
        end.line = end.line.min(bottom.line + LINK_LINES);
        let regex = self
            .url
            .get_or_insert_with(|| RegexSearch::new(URL).expect("the URL pattern is valid"));
        RegexIter::new(start, end, Direction::Right, term, regex).collect()
    }

    fn scroll(
        &mut self,
        session: &mut Session,
        mode: TermMode,
        lines: i32,
        pointer: Option<CellHit>,
    ) {
        let up = lines > 0;
        if mode.intersects(TermMode::MOUSE_MODE) {
            let Some(pointer) = pointer else { return };
            let report = MouseReport {
                button: if up {
                    MouseButton::WheelUp
                } else {
                    MouseButton::WheelDown
                },
                pressed: true,
                motion: false,
                col: pointer.col,
                line: pointer.line,
                mods: Modifiers::NONE,
            };
            if let Some(bytes) = encode_mouse(&report, mode) {
                session.write(bytes.repeat(lines.unsigned_abs() as usize));
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if up { Key::ArrowUp } else { Key::ArrowDown };
            if let Some(bytes) = encode_key(key, Modifiers::NONE, mode) {
                session.write(bytes.repeat(lines.unsigned_abs() as usize));
            }
        } else {
            session.emulator().term.scroll_display(Scroll::Delta(lines));
        }
    }

    fn report_buttons(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        session: &mut Session,
        mode: TermMode,
        hit: impl Fn(Pos2) -> CellHit,
    ) {
        let modifiers = ui.input(|i| i.modifiers);
        for event in ui.input(|i| i.events.clone()) {
            let report = match event {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if rect.contains(pos) || (!pressed && self.pressed.is_some()) => {
                    let button = match button {
                        egui::PointerButton::Primary => MouseButton::Left,
                        egui::PointerButton::Secondary => MouseButton::Right,
                        egui::PointerButton::Middle => MouseButton::Middle,
                        _ => continue,
                    };
                    self.pressed = pressed.then_some(button);
                    self.motion_cell = None;
                    let cell = hit(pos);
                    MouseReport {
                        button,
                        pressed,
                        motion: false,
                        col: cell.col,
                        line: cell.line,
                        mods: modifiers,
                    }
                }
                egui::Event::PointerMoved(pos) if rect.contains(pos) => {
                    let Some(button) = self.pressed else { continue };
                    let cell = hit(pos);
                    if self.motion_cell == Some((cell.col, cell.line)) {
                        continue;
                    }
                    self.motion_cell = Some((cell.col, cell.line));
                    MouseReport {
                        button,
                        pressed: true,
                        motion: true,
                        col: cell.col,
                        line: cell.line,
                        mods: modifiers,
                    }
                }
                _ => continue,
            };
            if let Some(bytes) = encode_mouse(&report, mode) {
                session.write(bytes);
            }
        }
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
        if let Some(deadline) = session.flush_sync_timeout() {
            ui.ctx()
                .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
        let links = self.handle_pointer(ui, rect, session, fonts, size);

        let painter = ui.painter_at(rect);
        let cell = Vec2::new(fonts.cell_width, fonts.cell_height);
        let cell_rect = |line: usize, col: usize, cols: usize| {
            let min = rect.min + Vec2::new(col as f32 * cell.x, line as f32 * cell.y);
            Rect::from_min_size(min, Vec2::new(cols as f32 * cell.x, cell.y))
        };

        let emulator = session.emulator();
        let term = &emulator.term;
        let content = term.renderable_content();
        let (cursor, display_offset, overrides) =
            (content.cursor, content.display_offset, content.colors);
        let default_bg = palette.cell_colors(&Cell::default(), overrides).1;

        let (fills, runs) = fills_and_runs(content, palette, &links, default_bg);
        paint_fills(&painter, &fills, &cell_rect);
        paint_runs(&painter, &runs, fonts, &cell_rect);

        if !show_cursor || cursor.shape == CursorShape::Hidden {
            return;
        }
        let Some(point) = point_to_viewport(display_offset, cursor.point) else {
            return;
        };

        let cursor_cell = Cell {
            fg: alacritty_terminal::vte::ansi::Color::Named(NamedColor::Cursor),
            ..Cell::default()
        };
        let color = palette.cell_colors(&cursor_cell, overrides).0;
        let area = cell_rect(point.line, point.column.0, 1);
        let under = &term.grid()[cursor.point.line][cursor.point.column];
        paint_cursor(
            &painter,
            area,
            cursor.shape,
            under,
            color,
            default_bg,
            fonts,
        );
    }
}

/// Groups the visible cells into background fills and text runs, so a row of like cells paints as one shape.
fn fills_and_runs(
    content: RenderableContent<'_>,
    palette: &Palette,
    links: &[Match],
    default_bg: Color32,
) -> (Vec<Fill>, Vec<TextRun>) {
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

        let (mut fg, mut bg) = palette.cell_colors(&indexed, content.colors);
        if indexed.hyperlink().is_some() || links.iter().any(|link| link.contains(&indexed.point)) {
            fg = LINK;
        }
        if content
            .selection
            .is_some_and(|range| range.contains(indexed.point))
        {
            bg = SELECTION_BACKGROUND;
        }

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

        let style = indexed.flags & (Flags::BOLD | Flags::ITALIC);
        let decoration = indexed.flags & (Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        let zerowidth = indexed.zerowidth();
        let mergeable = indexed.c.is_ascii() && zerowidth.is_none();

        if let Some(last) = runs.last_mut()
            && mergeable
            && last.mergeable
            && last.line == line
            && last.end_col == col
            && last.color == fg
            && last.style == style
            && last.decoration == decoration
        {
            last.text.push(indexed.c);
            last.end_col += width;
            continue;
        }
        if indexed.c == ' ' && zerowidth.is_none() && decoration.is_empty() {
            continue;
        }

        let mut text = indexed.c.to_string();
        text.extend(zerowidth.into_iter().flatten());
        runs.push(TextRun {
            line,
            col,
            end_col: col + width,
            text,
            color: fg,
            style,
            decoration,
            mergeable,
        });
    }

    (fills, runs)
}

fn paint_fills(
    painter: &egui::Painter,
    fills: &[Fill],
    cell_rect: &impl Fn(usize, usize, usize) -> Rect,
) {
    for fill in fills {
        painter.rect_filled(
            cell_rect(fill.line, fill.col, fill.end_col - fill.col),
            0.0,
            fill.color,
        );
    }
}

fn paint_runs(
    painter: &egui::Painter,
    runs: &[TextRun],
    fonts: &TermFonts,
    cell_rect: &impl Fn(usize, usize, usize) -> Rect,
) {
    for run in runs {
        let area = cell_rect(run.line, run.col, run.end_col - run.col);
        painter.text(
            area.min,
            Align2::LEFT_TOP,
            &run.text,
            font_for(fonts, run.style),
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
}

fn paint_cursor(
    painter: &egui::Painter,
    area: Rect,
    shape: CursorShape,
    under: &Cell,
    color: Color32,
    background: Color32,
    fonts: &TermFonts,
) {
    match shape {
        CursorShape::Block => {
            painter.rect_filled(area, 0.0, color);
            painter.text(
                area.min,
                Align2::LEFT_TOP,
                under.c,
                font_for(fonts, under.flags),
                background,
            );
        }
        CursorShape::Beam => {
            let beam = Rect::from_min_size(area.min, Vec2::new(2.0, area.height()));
            painter.rect_filled(beam, 0.0, color);
        }
        CursorShape::Underline => {
            let min = Pos2::new(area.min.x, area.max.y - 2.0);
            painter.rect_filled(Rect::from_min_max(min, area.max), 0.0, color);
        }
        CursorShape::HollowBlock => {
            painter.rect_stroke(
                area.shrink(0.5),
                0.0,
                Stroke::new(1.0, color),
                egui::StrokeKind::Inside,
            );
        }
        CursorShape::Hidden => {}
    }
}

fn select(
    response: &egui::Response,
    session: &mut Session,
    origin: Option<CellHit>,
    current: Option<CellHit>,
) {
    let mut emulator = session.emulator();
    let term = &mut emulator.term;
    let offset = term.grid().display_offset();
    let to_point = |hit: &CellHit| viewport_to_point(offset, Point::new(hit.line, Column(hit.col)));

    if let Some(hit) = &current {
        let kind = if response.triple_clicked() {
            Some(SelectionType::Lines)
        } else if response.double_clicked() {
            Some(SelectionType::Semantic)
        } else {
            None
        };
        if let Some(kind) = kind {
            term.selection = Some(Selection::new(kind, to_point(hit), hit.side));
            return;
        }
    }

    if response.drag_started()
        && let Some(hit) = &origin
    {
        term.selection = Some(Selection::new(
            SelectionType::Simple,
            to_point(hit),
            hit.side,
        ));
    }
    if response.dragged()
        && let Some(hit) = &current
        && let Some(selection) = term.selection.as_mut()
    {
        selection.update(to_point(hit), hit.side);
    } else if response.clicked() {
        term.selection = None;
    }
}

fn link_at(session: &Session, hit: CellHit, links: &[Match]) -> Option<String> {
    let emulator = session.emulator();
    let term = &emulator.term;
    let point = viewport_to_point(
        term.grid().display_offset(),
        Point::new(hit.line, Column(hit.col)),
    );
    if let Some(link) = term.grid()[point].hyperlink() {
        return Some(link.uri().to_owned());
    }
    links
        .iter()
        .find(|link| link.contains(&point))
        .map(|link| term.bounds_to_string(*link.start(), *link.end()))
}

fn font_for(fonts: &TermFonts, flags: Flags) -> FontId {
    match (flags.contains(Flags::BOLD), flags.contains(Flags::ITALIC)) {
        (true, true) => fonts.bold_italic.clone(),
        (true, false) => fonts.bold.clone(),
        (false, true) => fonts.italic.clone(),
        (false, false) => fonts.regular.clone(),
    }
}
