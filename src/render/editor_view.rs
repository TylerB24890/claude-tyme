use std::ops::Range;
use std::sync::Arc;

use eframe::egui::text::{CCursor, LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Event, FontId, Galley, ImeEvent, Key, Modifiers, Pos2, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, ViewportCommand,
};

use crate::changes::LineKind;
use crate::editor::assist::matching_bracket;
use crate::editor::command::{
    Command, Motion, at_column, line_column, line_len, moved, selected_text, word_at,
};
use crate::editor::conflicts::{Accept, Part};
use crate::editor::diagnostics::{self, Diagnostic, Severity};
use crate::editor::document::Selection;
use crate::editor::folds::can_fold;
use crate::editor::grammar::STYLES;
use crate::editor::open_file::OpenFile;
use crate::editor::review;
use crate::editor::suggest::is_word;
use crate::editor::wrap::{RowEdge, row_edge};
use crate::language_servers::Ask;
use crate::render::keymap;
use crate::render::theme::{
    self, ACCENT, BACKGROUND, BORDER, CODE, CURRENT_LINE, ERROR, FIND_MATCH, STATUS_COLOR, TEXT,
    WARNING,
};

const GUTTER_GAP: f32 = 12.0;
const FOLD_COLUMN: f32 = 16.0;
const TEXT_PAD: egui::Vec2 = egui::vec2(10.0, 8.0);
const CARET_WIDTH: f32 = 1.5;
const COMMENT_MARK: f32 = 3.0;
const BUBBLE: egui::Vec2 = egui::vec2(14.0, 10.0);
const COMMENT_PAD: i8 = 12;
const COMMENT_GAP: f32 = 4.0;
const COMMENT_BUTTON: egui::Vec2 = egui::vec2(72.0, 26.0);
/// The space either side of the bar between conflict actions.
const LENS_GAP: f32 = 8.0;
const NOTE_PAD: egui::Vec2 = egui::vec2(16.0, 12.0);
const NOTE_GAP: f32 = 4.0;
const BLINK_SECONDS: f64 = 0.5;
const DEFAULT_PAGE_LINES: usize = 30;
const SUGGESTION_ROWS: usize = 8;
const SUGGESTION_WIDTH: f32 = 420.0;
const HOVER_DELAY: f64 = 0.4;
const HOVER_WIDTH: f32 = 520.0;
const MIN_COLUMNS: f32 = 20.0;
const MEASURE_BUDGET: std::time::Duration = std::time::Duration::from_millis(3);

/// Where things are on screen this frame.
struct Layout {
    font: FontId,
    row_height: f32,
    digit: f32,
    /// The top-left of the whole text, which moves as the view scrolls.
    origin: Pos2,
    gutter_width: f32,
    /// The width lines wrap at.
    wrap_width: f32,
    /// The screen row each line starts on, with one more entry for where the text ends. A line's rows include the comments shown under it.
    tops: Vec<u32>,
    notes: Vec<Note>,
    /// The first line of each conflict with its actions shown in the row above.
    lenses: Vec<usize>,
}

/// A saved diff comment, shown under the last line it covers.
struct Note {
    comment: usize,
    line: usize,
    galley: Arc<Galley>,
    rows: u32,
}

impl Layout {
    fn text_left(&self) -> f32 {
        self.origin.x + self.gutter_width + TEXT_PAD.x
    }

    fn gutter_right(&self) -> f32 {
        self.origin.x + self.gutter_width
    }

    fn lines(&self) -> usize {
        self.tops.len() - 1
    }

    /// The rows a line's text takes, without the comments under it or the conflict actions above the next line.
    fn rows(&self, line: usize) -> u32 {
        let lens = u32::from(self.lenses.contains(&(line + 1)));
        self.tops[line + 1] - self.tops[line] - self.note_rows(line) - lens
    }

    fn note_rows(&self, line: usize) -> u32 {
        self.notes
            .iter()
            .filter(|note| note.line == line)
            .map(|note| note.rows)
            .sum()
    }

    fn line_top(&self, line: usize) -> f32 {
        self.origin.y + TEXT_PAD.y + self.tops[line] as f32 * self.row_height
    }

    /// The line drawn at a height on screen. Past either end it is the first or last line.
    fn line_at(&self, y: f32) -> usize {
        let row = ((y - self.origin.y - TEXT_PAD.y) / self.row_height).max(0.0) as u32;
        let line = self.tops[1..].partition_point(|top| *top <= row);
        line.min(self.lines() - 1)
    }
}

/// The editor: only the lines on screen are laid out, so its cost doesn't grow with the file.
pub fn show(
    ui: &mut egui::Ui,
    id: egui::Id,
    file: &mut OpenFile,
    font: FontId,
    editable: bool,
) -> egui::Response {
    let page_id = id.with("page");
    let page = ui
        .data(|data| data.get_temp(page_id))
        .unwrap_or(DEFAULT_PAGE_LINES);
    file.take_answer();
    let focused = ui.memory(|memory| memory.has_focus(id));
    if editable && focused {
        keyboard(ui, id, file, page);
    } else if focused && file.diff.is_some() && ui.input(|i| i.events.contains(&Event::Copy)) {
        copy(ui, file);
    }
    let head = file.doc.primary().head;
    let open =
        |list: &crate::editor::suggest::Suggestions| list.matching(file.doc.rope(), head).is_some();
    if !file.suggestions.as_ref().is_some_and(open) {
        file.suggestions = None;
    }
    let ctx = ui.ctx().clone();
    file.syntax
        .refresh(file.doc.rope(), file.doc.revision(), move || {
            ctx.request_repaint()
        });
    if let Some(find) = &mut file.find {
        find.refresh(&mut file.doc);
    }
    if file.diff.is_none() {
        file.refresh_conflicts();
    }
    if file.reveal {
        let rope = file.doc.rope();
        file.folds
            .reveal(rope, rope.char_to_line(file.doc.primary().head));
    }
    let (row_height, digit) =
        ui.fonts_mut(|fonts| (fonts.row_height(&font), fonts.glyph_width(&font, '0')));
    let lines = file.doc.rope().len_lines();
    let gutter_width = lines.to_string().len() as f32 * digit + GUTTER_GAP + FOLD_COLUMN;
    let room = ui.available_width() - gutter_width - TEXT_PAD.x * 2.0;
    let wrap_width = room.max(digit * MIN_COLUMNS);
    file.wrap
        .sync(file.doc.rope(), (wrap_width / digit) as usize);
    let mut tops = file.wrap.tops(&file.folds.hidden(file.doc.rope()));
    let notes = notes(ui, file, wrap_width, row_height);
    for note in &notes {
        for top in &mut tops[note.line + 1..] {
            *top += note.rows;
        }
    }
    let lenses: Vec<usize> = file
        .conflicts
        .iter()
        .map(|conflict| conflict.start)
        .filter(|&line| editable && tops[line + 1] > tops[line])
        .collect();
    for &line in &lenses {
        for top in &mut tops[line..] {
            *top += 1;
        }
    }
    let height = TEXT_PAD.y + (tops[lines] + 1) as f32 * row_height;
    ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .auto_shrink(false)
        .show_viewport(ui, |ui, viewport| {
            let size = egui::vec2(ui.available_width(), height.max(viewport.height()));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let response = ui.interact(rect, id, Sense::click_and_drag());
            let layout = Layout {
                font,
                row_height,
                digit,
                origin: rect.min,
                gutter_width,
                wrap_width,
                tops,
                notes,
                lenses,
            };
            ui.data_mut(|data| {
                let visible = (viewport.height() / row_height) as usize;
                data.insert_temp(page_id, visible.saturating_sub(1).max(1));
            });
            if editable {
                move_by_rows(ui, file, &layout);
                move_to_row_edges(ui, file, &layout);
                pointer(ui, file, &layout, &response);
                hover(ui, id, file, &layout, &response);
            } else if file.diff.is_some() {
                review_pointer(ui, file, &layout, &response);
            }
            let visible = rect.min.y + viewport.min.y..rect.min.y + viewport.max.y;
            for (line, rows) in paint(ui, id, file, &layout, visible.clone()) {
                file.wrap.measured(line, rows);
            }
            let accepted = conflict_lenses(ui, id, file, &layout, visible.clone());
            match paint_notes(ui, &layout, visible, file.commenting.is_none()) {
                Some(NoteAction::Edit(index)) => {
                    file.commenting = Some(file.comments[index].clone());
                    file.editing = Some(file.comments[index].clone());
                }
                Some(NoteAction::Send(index)) => file.sending = Some(file.comments.remove(index)),
                None => {}
            }
            if ui.memory(|memory| memory.has_focus(id)) {
                place_ime(ui, file, &layout);
            }
            measure_more(ui, file, &layout);
            if let Some(chosen) = suggestions(ui, id, file, &layout) {
                file.accept_suggestion(chosen);
            }
            if let Some(chosen) = offered_actions(ui, id, file, &layout) {
                file.choose_action(chosen);
            }
            rename_field(ui, id, file, &layout);
            comment_field(ui, id, file, &layout);
            if std::mem::take(&mut file.reveal) {
                let caret = caret_rect(
                    ui,
                    file,
                    &layout,
                    file.doc.primary().head,
                    file.doc.primary().after_wrap,
                );
                ui.scroll_to_rect(caret.expand2(egui::vec2(0.0, row_height)), None);
            }
            if let Some((index, accept)) = accepted {
                file.accept(index, accept);
            }
            response
        })
        .inner
}

/// The comments to show under a diff view's lines, laid out to the width lines wrap at.
fn notes(ui: &egui::Ui, file: &OpenFile, wrap_width: f32, row_height: f32) -> Vec<Note> {
    let Some(rows) = &file.diff else {
        return Vec::new();
    };
    let mut font = egui::TextStyle::Body.resolve(ui.style());
    font.size += 1.0;
    let width = wrap_width - NOTE_PAD.x * 2.0 - COMMENT_MARK;
    file.comments
        .iter()
        .enumerate()
        .filter(|(_, comment)| file.editing.as_ref() != Some(comment))
        .filter_map(|(index, comment)| {
            let line = review::rows_of(comment, rows)?.end - 1;
            let galley =
                ui.fonts_mut(|fonts| fonts.layout(comment.text.clone(), font.clone(), TEXT, width));
            let height = galley.size().y + NOTE_PAD.y * 3.0 + COMMENT_BUTTON.y + NOTE_GAP * 2.0;
            Some(Note {
                comment: index,
                line,
                galley,
                rows: (height / row_height).ceil() as u32,
            })
        })
        .collect()
}

enum NoteAction {
    Edit(usize),
    Send(usize),
}

/// Draws each comment as a card in the rows reserved under its line. Its buttons work only while no comment box is open.
fn paint_notes(
    ui: &mut egui::Ui,
    layout: &Layout,
    visible: Range<f32>,
    open: bool,
) -> Option<NoteAction> {
    let painter = ui.painter().clone();
    let mut action = None;
    let mut below = Vec::<(usize, f32)>::new();
    for note in &layout.notes {
        let stacked = below
            .iter()
            .find(|(line, _)| *line == note.line)
            .map_or(0.0, |(_, height)| *height);
        let top = layout.line_top(note.line)
            + layout.rows(note.line) as f32 * layout.row_height
            + stacked;
        let height = note.rows as f32 * layout.row_height;
        match below.iter_mut().find(|(line, _)| *line == note.line) {
            Some((_, total)) => *total += height,
            None => below.push((note.line, height)),
        }
        if top > visible.end || top + height < visible.start {
            continue;
        }
        let card = Rect::from_min_size(
            egui::pos2(layout.text_left(), top + NOTE_GAP),
            egui::vec2(layout.wrap_width, height - NOTE_GAP * 2.0),
        );
        painter.rect_filled(card, 6, theme::CARD);
        painter.rect_stroke(card, 6, Stroke::new(1.0, BORDER), StrokeKind::Inside);
        let mark = Rect::from_min_size(card.min, egui::vec2(COMMENT_MARK, card.height()));
        painter.rect_filled(
            mark,
            egui::CornerRadius {
                nw: 6,
                sw: 6,
                ne: 0,
                se: 0,
            },
            theme::CLAUDE,
        );
        let text = card.min + egui::vec2(COMMENT_MARK + NOTE_PAD.x, NOTE_PAD.y);
        painter.galley(text, note.galley.clone(), TEXT);
        let send = Rect::from_min_size(card.max - NOTE_PAD - COMMENT_BUTTON, COMMENT_BUTTON);
        let edit = send.translate(egui::vec2(-COMMENT_BUTTON.x - 8.0, 0.0));
        let label = egui::RichText::new("Send Now").color(BACKGROUND).strong();
        let button = egui::Button::new(label).fill(ACCENT).corner_radius(6);
        if ui
            .put(send, |ui: &mut egui::Ui| ui.add_enabled(open, button))
            .clicked()
        {
            action = Some(NoteAction::Send(note.comment));
        }
        let button = egui::Button::new("Edit").corner_radius(6);
        if ui
            .put(edit, |ui: &mut egui::Ui| ui.add_enabled(open, button))
            .clicked()
        {
            action = Some(NoteAction::Edit(note.comment));
        }
    }
    action
}

/// Lays out lines that haven't been measured yet, a few milliseconds' worth per frame, so the scroll bar settles without the first frame paying for the whole file.
fn measure_more(ui: &egui::Ui, file: &mut OpenFile, layout: &Layout) {
    let started = std::time::Instant::now();
    while let Some(line) = file.wrap.next_unmeasured() {
        if started.elapsed() >= MEASURE_BUDGET {
            ui.ctx().request_repaint();
            return;
        }
        let rows = line_galley(ui, file, layout, line).rows.len();
        file.wrap.measured(line, rows);
    }
}

/// Carries out the up and down moves the keyboard asked for. They go by screen rows, so a cursor in a wrapped line moves to the row above or below, and it keeps aiming for the horizontal place it started from.
fn move_by_rows(ui: &egui::Ui, file: &mut OpenFile, layout: &Layout) {
    for (rows, extend) in std::mem::take(&mut file.vertical) {
        let first = layout.line_top(0);
        let last = layout.line_top(layout.lines() - 1)
            + layout.rows(layout.lines() - 1) as f32 * layout.row_height;
        let moved = file
            .doc
            .selections()
            .iter()
            .map(|selection| {
                let caret = caret_rect(ui, file, layout, selection.head, selection.after_wrap);
                let goal = selection
                    .goal
                    .unwrap_or((caret.left() - layout.text_left()).max(0.0) as usize);
                let y = caret.center().y + rows as f32 * layout.row_height;
                let (head, after_wrap) = if y < first {
                    (0, false)
                } else if y >= last {
                    (file.doc.rope().len_chars(), false)
                } else {
                    index_near(
                        ui,
                        file,
                        layout,
                        egui::pos2(layout.text_left() + goal as f32, y),
                    )
                };
                Selection {
                    anchor: if extend { selection.anchor } else { head },
                    head,
                    goal: Some(goal),
                    after_wrap,
                }
            })
            .collect();
        file.doc.set_selections(moved);
    }
}

/// Home and End on a wrapped line stop at the ends of the screen row; on its first and last rows they act on the whole line.
fn move_to_row_edges(ui: &egui::Ui, file: &mut OpenFile, layout: &Layout) {
    for (edge, extend) in std::mem::take(&mut file.edges) {
        let rope = file.doc.rope();
        let moved = file
            .doc
            .selections()
            .iter()
            .map(|selection| {
                let (line, column) = line_column(rope, selection.head);
                let galley = line_galley(ui, file, layout, line);
                let mut start = 0;
                let rows: Vec<Range<usize>> = galley
                    .rows
                    .iter()
                    .map(|row| {
                        let range = start..start + row.char_count_excluding_newline().0;
                        start += row.char_count_including_newline().0;
                        range
                    })
                    .collect();
                match row_edge(&rows, column, selection.after_wrap, edge) {
                    Some((column, after_wrap)) => {
                        let head = rope.line_to_char(line) + column;
                        Selection {
                            anchor: if extend { selection.anchor } else { head },
                            head,
                            goal: None,
                            after_wrap,
                        }
                    }
                    None => {
                        let motion = match edge {
                            RowEdge::Start => Motion::LineStart,
                            RowEdge::End => Motion::LineEnd,
                        };
                        moved(rope, selection, motion, extend)
                    }
                }
            })
            .collect();
        file.doc.set_selections(moved);
    }
}

fn keyboard(ui: &egui::Ui, id: egui::Id, file: &mut OpenFile, page: usize) {
    let events = ui.input(|input| input.events.clone());
    for event in events {
        match event {
            Event::Text(text) => file.type_text(text),
            Event::Paste(text) => file.run(Command::Paste(text)),
            Event::Copy => {
                copy(ui, file);
            }
            Event::Cut => {
                if copy(ui, file) {
                    file.run(Command::Insert(String::new()));
                }
            }
            Event::Ime(ImeEvent::Preedit { text, .. }) => file.composing = text,
            Event::Ime(ImeEvent::Commit(text)) => {
                file.composing.clear();
                if !text.is_empty() {
                    file.run(Command::Insert(text));
                }
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if suggestion_key(file, key, modifiers) || action_key(file, key, modifiers) {
                    continue;
                }
                if key == Key::F12 {
                    file.ask = Some(Ask::Definition(file.doc.primary().head));
                } else if key == Key::F2 {
                    file.start_rename();
                } else if modifiers.command && key == Key::Period {
                    file.ask_for_actions();
                } else if modifiers.command && key == Key::F {
                    file.open_find();
                    ui.data_mut(|data| data.insert_temp(find_field_id(id), ()));
                } else if modifiers.command && key == Key::G {
                    file.step_find(!modifiers.shift);
                } else if key == Key::Escape
                    && file.find.is_some()
                    && file.doc.selections().len() == 1
                {
                    file.find = None;
                } else if let Some(command) = keymap::command(key, modifiers, page) {
                    match command {
                        Command::Move(Motion::Up, extend) => file.vertical.push((-1, extend)),
                        Command::Move(Motion::Down, extend) => file.vertical.push((1, extend)),
                        Command::Move(Motion::Lines(lines), extend) => {
                            file.vertical.push((lines, extend))
                        }
                        Command::Move(Motion::RowStart, extend) => {
                            file.edges.push((RowEdge::Start, extend))
                        }
                        Command::Move(Motion::RowEnd, extend) => {
                            file.edges.push((RowEdge::End, extend))
                        }
                        command => {
                            file.run(command);
                            continue;
                        }
                    }
                    file.reveal = true;
                }
            }
            _ => {}
        }
    }
}

/// While the completion list is open it takes the keys that move through it, accept from it and close it. Returns true when it took the key.
fn suggestion_key(file: &mut OpenFile, key: Key, modifiers: Modifiers) -> bool {
    let Some(list) = &mut file.suggestions else {
        return false;
    };
    if modifiers.any() {
        return false;
    }
    let head = file.doc.primary().head;
    match key {
        Key::ArrowDown => list.step(file.doc.rope(), head, 1),
        Key::ArrowUp => list.step(file.doc.rope(), head, -1),
        Key::Enter | Key::Tab => {
            let selected = list.selected;
            file.accept_suggestion(selected);
        }
        Key::Escape => file.suggestions = None,
        _ => return false,
    }
    true
}

/// While the list of offered actions is open it takes the same keys the completion list does.
fn action_key(file: &mut OpenFile, key: Key, modifiers: Modifiers) -> bool {
    let Some((offered, selected)) = &mut file.actions else {
        return false;
    };
    if modifiers.any() {
        return false;
    }
    let count = offered.len() as isize;
    match key {
        Key::ArrowDown => *selected = (*selected as isize + 1).rem_euclid(count) as usize,
        Key::ArrowUp => *selected = (*selected as isize - 1).rem_euclid(count) as usize,
        Key::Enter | Key::Tab => {
            let chosen = *selected;
            file.choose_action(chosen);
        }
        Key::Escape => file.actions = None,
        _ => {
            file.actions = None;
            return false;
        }
    }
    true
}

/// Returns false when nothing is selected, in which case the clipboard is left alone.
fn copy(ui: &egui::Ui, file: &OpenFile) -> bool {
    let text = selected_text(&file.doc);
    let any = !text.is_empty();
    if any {
        ui.ctx().copy_text(text);
    }
    any
}

/// The id of the find field for an editor. A marker stored under it asks the field to take the keyboard when it next appears.
pub fn find_field_id(id: egui::Id) -> egui::Id {
    id.with("find")
}

fn pointer(ui: &egui::Ui, file: &mut OpenFile, layout: &Layout, response: &egui::Response) {
    response.context_menu(|ui| menu(ui, file));
    let Some(position) = response.interact_pointer_pos() else {
        return;
    };
    let rope = file.doc.rope();
    let line = layout.line_at(position.y);
    let pressed = ui.input(|input| input.pointer.primary_pressed());
    if position.x < layout.gutter_right() {
        if pressed {
            response.request_focus();
            file.folds.toggle(rope, line);
        }
        return;
    }
    let (at, after_wrap) = index_near(ui, file, layout, position);
    let caret = Selection {
        after_wrap,
        ..Selection::caret(at)
    };
    let to = |anchor| Selection {
        after_wrap,
        ..Selection::new(anchor, at)
    };
    let modifiers = ui.input(|input| input.modifiers);
    let mut selections = file.doc.selections().to_vec();
    if response.triple_clicked() {
        let end = rope.line_to_char((line + 1).min(rope.len_lines()));
        selections = vec![Selection::new(rope.line_to_char(line), end)];
    } else if response.double_clicked() {
        let word = word_at(rope, at);
        selections = vec![Selection::new(word.start, word.end)];
    } else if ui.input(|input| input.pointer.secondary_pressed()) {
        let inside = selections
            .iter()
            .any(|selection| selection.range().contains(&at));
        if inside {
            return;
        }
        response.request_focus();
        selections = vec![caret];
    } else if pressed {
        response.request_focus();
        if modifiers.command {
            selections = vec![caret];
            file.ask = Some(Ask::Definition(at));
        } else if modifiers.alt {
            selections.push(caret);
        } else if modifiers.shift {
            let anchor = file.doc.primary().anchor;
            selections = vec![to(anchor)];
        } else {
            selections = vec![caret];
        }
    } else if response.dragged() {
        let anchor = selections.remove(file.doc.primary_index()).anchor;
        selections.push(to(anchor));
        file.reveal = true;
    } else {
        return;
    }
    file.doc.set_selections(selections);
}

/// The character nearest a point, and whether it sits at the start of a wrapped row rather than the end of the one before.
fn index_near(ui: &egui::Ui, file: &OpenFile, layout: &Layout, position: Pos2) -> (usize, bool) {
    let (line, cursor, _) = nearest(ui, file, layout, position);
    (
        at_column(file.doc.rope(), line, cursor.index.0),
        cursor.prefer_next_row,
    )
}

/// The line under a point, the cursor the point is nearest on it, and the line's layout.
fn nearest(
    ui: &egui::Ui,
    file: &OpenFile,
    layout: &Layout,
    position: Pos2,
) -> (usize, CCursor, Arc<Galley>) {
    let line = layout.line_at(position.y);
    let galley = line_galley(ui, file, layout, line);
    let within = egui::vec2(
        position.x - layout.text_left(),
        position.y - layout.line_top(line),
    );
    (line, galley.cursor_from_pos(within), galley)
}

/// The character a point is actually over, or None in the gutter, in the margin, or past the end of a line.
fn index_at(ui: &egui::Ui, file: &OpenFile, layout: &Layout, position: Pos2) -> Option<usize> {
    if position.x < layout.gutter_right() {
        return None;
    }
    let (line, cursor, galley) = nearest(ui, file, layout, position);
    let column = cursor.index.0;
    let column = column.min(line_len(file.doc.rope(), line));
    let origin = egui::pos2(layout.text_left(), layout.line_top(line));
    let over = |rect: &Rect| rect.contains(position);
    column_rects(&galley, column..column + 1, origin, layout.row_height)
        .iter()
        .any(over)
        .then(|| at_column(file.doc.rope(), line, column))
}

/// The rectangles covering a range of columns of a laid-out line, one for each wrapped row the range touches.
fn column_rects(
    galley: &Galley,
    columns: Range<usize>,
    origin: Pos2,
    row_height: f32,
) -> Vec<Rect> {
    let mut rects = Vec::new();
    let mut first = 0;
    for row in &galley.rows {
        let count = row.glyphs.len();
        let from = columns.start.max(first);
        let to = columns.end.min(first + count);
        if from < to {
            let edge = |column: usize| match row.glyphs.get(column - first) {
                Some(glyph) => glyph.pos.x,
                None => row.size.x,
            };
            let left = origin.x + row.pos.x;
            let top = origin.y + row.pos.y;
            rects.push(Rect::from_min_max(
                egui::pos2(left + edge(from), top),
                egui::pos2(left + edge(to), top + row_height),
            ));
        }
        first += count;
    }
    rects
}

/// Asks about the name under the pointer once it has rested there, and shows the answer while it stays on that name.
fn hover(
    ui: &egui::Ui,
    id: egui::Id,
    file: &mut OpenFile,
    layout: &Layout,
    response: &egui::Response,
) {
    let rested = id.with("hover");
    let pointer = response.hover_pos().filter(|_| !response.dragged());
    let rope = file.doc.rope();
    let word = pointer
        .and_then(|pointer| index_at(ui, file, layout, pointer))
        .filter(|at| rope.get_char(*at).is_some_and(is_word))
        .map(|at| word_at(rope, at));
    let Some((word, pointer)) = word.zip(pointer) else {
        file.hover = None;
        ui.data_mut(|data| data.remove_temp::<(usize, f64, bool)>(rested));
        return;
    };
    let now = ui.input(|input| input.time);
    let known: Option<(usize, f64, bool)> = ui.data(|data| data.get_temp(rested));
    let (since, asked) = match known {
        Some((start, since, asked)) if start == word.start => (since, asked),
        _ => {
            file.hover = None;
            (now, false)
        }
    };
    let waited = now - since;
    let ask = !asked && waited >= HOVER_DELAY && file.ask.is_none();
    if ask {
        file.ask = Some(Ask::Hover(word.start));
    } else if !asked {
        let left = (HOVER_DELAY - waited).max(0.0);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    ui.data_mut(|data| data.insert_temp(rested, (word.start, since, asked || ask)));
    let Some((at, text)) = &file.hover else {
        return;
    };
    if !word.contains(at) {
        return;
    }
    egui::Area::new(rested)
        .order(egui::Order::Tooltip)
        .fixed_pos(pointer + egui::vec2(12.0, layout.row_height))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(HOVER_WIDTH);
                ui.label(egui::RichText::new(text).font(layout.font.clone()));
            });
        });
}

/// Draws the completion list under the cursor. Returns the index of an item that was clicked.
fn suggestions(ui: &egui::Ui, id: egui::Id, file: &OpenFile, layout: &Layout) -> Option<usize> {
    let list = file.suggestions.as_ref()?;
    let head = file.doc.primary().head;
    let matching = list.matching(file.doc.rope(), head)?;
    let selected = list.selected.min(matching.len() - 1);
    let first = selected.saturating_sub(SUGGESTION_ROWS - 1);
    let caret = caret_rect(ui, file, layout, head, file.doc.primary().after_wrap);
    let mut clicked = None;
    popup(ui, id.with("suggestions"), caret.left_bottom(), |ui| {
        ui.set_width(SUGGESTION_WIDTH);
        let shown = matching
            .iter()
            .enumerate()
            .skip(first)
            .take(SUGGESTION_ROWS);
        for (index, item) in shown {
            let label = egui::RichText::new(&item.label).font(layout.font.clone());
            let row = ui.horizontal(|ui| {
                let row = ui.selectable_label(index == selected, label);
                let detail = egui::RichText::new(&item.detail).color(STATUS_COLOR);
                ui.add(egui::Label::new(detail).truncate());
                row
            });
            if row.inner.clicked() {
                clicked = Some(index);
            }
        }
    });
    clicked
}

/// A popup below the cursor, above the text.
fn popup(ui: &egui::Ui, id: egui::Id, at: Pos2, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, add_contents);
        });
}

fn menu(ui: &mut egui::Ui, file: &mut OpenFile) {
    let any = file
        .doc
        .selections()
        .iter()
        .any(|selection| !selection.is_empty());
    if ui.add_enabled(any, egui::Button::new("Cut")).clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::RequestCut);
    }
    if ui.add_enabled(any, egui::Button::new("Copy")).clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::RequestCopy);
    }
    if ui.button("Paste").clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
    }
    ui.separator();
    if ui.button("Select All").clicked() {
        file.run(Command::SelectAll);
    }
    ui.separator();
    if ui.button("Go to Definition").clicked() {
        file.ask = Some(Ask::Definition(file.doc.primary().head));
    }
    if ui.button("Rename Symbol…").clicked() {
        file.start_rename();
    }
    if ui.button("Quick Fix…").clicked() {
        file.ask_for_actions();
    }
    if ui.button("Format Document").clicked() {
        file.ask = Some(Ask::Format);
    }
}

/// Draws the list of things the server offered to do at the cursor. Returns the index of one that was clicked.
fn offered_actions(ui: &egui::Ui, id: egui::Id, file: &OpenFile, layout: &Layout) -> Option<usize> {
    let (offered, selected) = file.actions.as_ref()?;
    let caret = caret_rect(
        ui,
        file,
        layout,
        file.doc.primary().head,
        file.doc.primary().after_wrap,
    );
    let mut clicked = None;
    popup(ui, id.with("actions"), caret.left_bottom(), |ui| {
        for (index, action) in offered.iter().enumerate() {
            if ui
                .selectable_label(index == *selected, &action.title)
                .clicked()
            {
                clicked = Some(index);
            }
        }
    });
    clicked
}

/// A diff view can't be edited, but its lines can be selected, copied and commented on.
fn review_pointer(ui: &egui::Ui, file: &mut OpenFile, layout: &Layout, response: &egui::Response) {
    response.context_menu(|ui| review_menu(ui, file));
    let Some(position) = response.interact_pointer_pos() else {
        return;
    };
    let primary = file.doc.primary();
    let (pressed, right, shift) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.secondary_pressed(),
            i.modifiers.shift,
        )
    });
    let line = layout.line_at(position.y);
    let rope = file.doc.rope();
    let whole = |line: usize| rope.line_to_char(line)..rope.line_to_char(line + 1);
    if pressed && file.commenting.is_none() && bubble_rect(layout, line).contains(position) {
        if !selected_line(file, line) {
            let row = whole(line);
            file.doc
                .set_selections(vec![Selection::new(row.start, row.end)]);
        }
        response.request_focus();
        start_comment(file);
        return;
    }
    if position.x < layout.gutter_right() {
        let anchor_line = rope.char_to_line(primary.anchor.min(rope.len_chars()));
        let (anchor, head) = if right {
            return;
        } else if pressed && !shift {
            (whole(line).start, whole(line).end)
        } else if pressed || response.dragged() {
            if line >= anchor_line {
                (whole(anchor_line).start, whole(line).end)
            } else {
                (whole(anchor_line).end, whole(line).start)
            }
        } else {
            return;
        };
        response.request_focus();
        file.doc.set_selections(vec![Selection::new(anchor, head)]);
        return;
    }
    let (at, after_wrap) = index_near(ui, file, layout, position);
    let anchor = if right && primary.range().contains(&at) {
        return;
    } else if (pressed && shift) || (response.dragged() && !right) {
        primary.anchor
    } else if pressed || right {
        at
    } else {
        return;
    };
    response.request_focus();
    file.doc.set_selections(vec![Selection {
        after_wrap,
        ..Selection::new(anchor, at)
    }]);
}

/// Where a diff line's comment button sits: at the right end of its first row.
fn bubble_rect(layout: &Layout, line: usize) -> Rect {
    let right = layout.text_left() + layout.wrap_width;
    let top = layout.line_top(line) + (layout.row_height - BUBBLE.y) / 2.0;
    Rect::from_min_size(egui::pos2(right - BUBBLE.x, top), BUBBLE)
}

/// Whether any selection covers part of a line. A selection ending at the start of a line doesn't cover it.
fn selected_line(file: &OpenFile, line: usize) -> bool {
    let rope = file.doc.rope();
    file.doc.selections().iter().any(|selection| {
        let range = selection.range();
        if range.is_empty() {
            return false;
        }
        let first = rope.char_to_line(range.start);
        let last = rope.char_to_line(range.end - 1);
        (first..=last).contains(&line)
    })
}

/// A speech bubble: a rounded box with a small tail at its lower left.
fn paint_bubble(painter: &egui::Painter, rect: Rect, color: egui::Color32) {
    let stroke = Stroke::new(1.2, color);
    let body = Rect::from_min_max(rect.min, rect.max - egui::vec2(0.0, 3.0));
    painter.rect_stroke(body, 2, stroke, StrokeKind::Inside);
    let tail = [
        egui::pos2(body.left() + 3.0, body.bottom()),
        egui::pos2(body.left() + 3.0, rect.bottom()),
        egui::pos2(body.left() + 6.0, body.bottom()),
    ];
    painter.add(egui::Shape::line(tail.to_vec(), stroke));
}

fn review_menu(ui: &mut egui::Ui, file: &mut OpenFile) {
    let any = !file.doc.primary().is_empty();
    if ui.add_enabled(any, egui::Button::new("Copy")).clicked() {
        copy(ui, file);
    }
    let open = file.commenting.is_none();
    if ui
        .add_enabled(open, egui::Button::new("Comment…"))
        .clicked()
    {
        start_comment(file);
    }
}

/// Opens the comment box on the selected lines of a diff view.
fn start_comment(file: &mut OpenFile) {
    let Some(rows) = &file.diff else {
        return;
    };
    let rope = file.doc.rope();
    let range = file.doc.primary().range();
    let first = rope.char_to_line(range.start);
    let last = rope.char_to_line(
        range
            .end
            .saturating_sub(usize::from(!range.is_empty()))
            .max(range.start),
    );
    let covered = rows
        .get(first..=last.min(rows.len().saturating_sub(1)))
        .unwrap_or_default();
    let refs: Vec<_> = covered.iter().filter_map(review::line_ref).collect();
    if let (Some(from), Some(to)) = (refs.first(), refs.last()) {
        file.commenting = Some(review::Comment {
            from: *from,
            to: *to,
            text: String::new(),
        });
    }
}

pub fn comment_field_id(id: egui::Id) -> egui::Id {
    id.with("comment")
}

/// The box under a diff view's commented lines. Cmd+Enter or Add comment keeps the comment; Escape or Cancel drops it. Anything else leaves it open.
fn comment_field(ui: &egui::Ui, id: egui::Id, file: &mut OpenFile, layout: &Layout) {
    let (Some(draft), Some(rows)) = (&mut file.commenting, &file.diff) else {
        return;
    };
    let last = review::rows_of(draft, rows).map_or(0, |covered| covered.end - 1);
    let top = layout.line_top(last);
    if !ui.clip_rect().y_range().contains(top) {
        return;
    }
    let below = egui::pos2(layout.text_left(), layout.line_top(last + 1));
    let field_id = comment_field_id(id);
    let (mut add, mut cancel) = (false, false);
    let card = theme::card_frame()
        .inner_margin(COMMENT_PAD)
        .shadow(ui.style().visuals.popup_shadow);
    let width = layout.wrap_width - card.total_margin().sum().x;
    egui::Area::new(field_id.with("area"))
        .order(egui::Order::Foreground)
        .fixed_pos(below + egui::vec2(0.0, COMMENT_GAP))
        .show(ui.ctx(), |ui| {
            card.show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = COMMENT_PAD as f32;
                let focused = ui.memory(|memory| memory.has_focus(field_id));
                if focused {
                    add = ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
                }
                let field = egui::Frame::NONE
                    .fill(BACKGROUND)
                    .stroke(Stroke::new(1.0, if focused { ACCENT } else { BORDER }))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut draft.text)
                                .id(field_id)
                                .frame(egui::Frame::NONE)
                                .hint_text("Comment for Claude")
                                .desired_width(f32::INFINITY)
                                .desired_rows(3),
                        )
                    })
                    .inner;
                let opened = ui.data_mut(|data| {
                    let seen = data.get_temp::<()>(field_id).is_some();
                    data.insert_temp(field_id, ());
                    !seen
                });
                if opened {
                    field.request_focus();
                } else if field.lost_focus() && ui.input(|input| input.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let any = !draft.text.trim().is_empty();
                    let label = egui::RichText::new("Add comment")
                        .color(BACKGROUND)
                        .strong();
                    add |= ui
                        .add_enabled(
                            any,
                            egui::Button::new(label)
                                .fill(ACCENT)
                                .corner_radius(6)
                                .min_size(COMMENT_BUTTON),
                        )
                        .clicked();
                    cancel |= ui
                        .add(
                            egui::Button::new("Cancel")
                                .corner_radius(6)
                                .min_size(COMMENT_BUTTON),
                        )
                        .clicked();
                });
            });
        });
    if !add && !cancel {
        return;
    }
    ui.data_mut(|data| data.remove_temp::<()>(field_id));
    let editing = file.editing.take();
    let Some(draft) = file
        .commenting
        .take()
        .filter(|draft| add && !draft.text.trim().is_empty())
    else {
        return;
    };
    let comment = review::Comment {
        text: draft.text.trim().to_owned(),
        ..draft
    };
    match file
        .comments
        .iter()
        .position(|saved| Some(saved) == editing.as_ref())
    {
        Some(index) => file.comments[index] = comment,
        None => file.comments.push(comment),
    }
}

/// The field for a symbol's new name, shown at the cursor. Return renames, and Escape or clicking away cancels.
fn rename_field(ui: &egui::Ui, id: egui::Id, file: &mut OpenFile, layout: &Layout) {
    if file.renaming.is_none() {
        return;
    }
    let caret = caret_rect(
        ui,
        file,
        layout,
        file.doc.primary().head,
        file.doc.primary().after_wrap,
    );
    let Some(name) = &mut file.renaming else {
        return;
    };
    let field_id = id.with("rename");
    let mut done = None;
    popup(ui, field_id.with("area"), caret.left_bottom(), |ui| {
        let field = ui.add(
            egui::TextEdit::singleline(name)
                .id(field_id)
                .font(layout.font.clone())
                .desired_width(240.0),
        );
        let opened = ui.data_mut(|data| {
            let seen = data.get_temp::<()>(field_id).is_some();
            data.insert_temp(field_id, ());
            !seen
        });
        if opened {
            field.request_focus();
        } else if field.lost_focus() {
            done = Some(ui.input(|input| input.key_pressed(Key::Enter)));
        }
    });
    let Some(accepted) = done else {
        return;
    };
    ui.data_mut(|data| data.remove_temp::<()>(field_id));
    let name = file.renaming.take().unwrap_or_default();
    if accepted && !name.trim().is_empty() {
        file.ask = Some(Ask::Rename(file.doc.primary().head, name.trim().to_owned()));
    }
}

/// Draws the lines between two heights on screen. Returns how many rows each drawn line turned out to take.
fn paint(
    ui: &egui::Ui,
    id: egui::Id,
    file: &OpenFile,
    layout: &Layout,
    visible: Range<f32>,
) -> Vec<(usize, usize)> {
    let rope = file.doc.rope();
    let clip = ui.clip_rect();
    let painter = ui.painter();
    let focused = ui.memory(|memory| memory.has_focus(id));
    let primary = file.doc.primary();
    let current = primary.is_empty().then(|| rope.char_to_line(primary.head));
    let brackets = bracket_pair(ui, id, file);
    let caret_on = focused && file.diff.is_none() && caret_visible(ui, id, file);
    let selection_color = ui.visuals().selection.bg_fill;
    let commented: Vec<Range<usize>> = match &file.diff {
        Some(rows) => file
            .comments
            .iter()
            .filter_map(|comment| review::rows_of(comment, rows))
            .collect(),
        None => Vec::new(),
    };
    let mut measured = Vec::new();

    let mut line = layout.line_at(visible.start);
    while line < layout.lines() && layout.line_top(line) < visible.end {
        if layout.rows(line) == 0 {
            line += 1;
            continue;
        }

        let top = layout.line_top(line);
        let galley = line_galley(ui, file, layout, line);
        measured.push((line, galley.rows.len()));
        let at = PaintedLine {
            line,
            start: rope.line_to_char(line),
            len: line_len(rope, line),
            origin: egui::pos2(layout.text_left(), top),
            galley: &galley,
            row_height: layout.row_height,
        };

        if let Some(color) = band_color(file, line, current == Some(line)) {
            let height = galley.rows.len() as f32 * layout.row_height;
            let band = Rect::from_min_max(
                egui::pos2(layout.gutter_right(), top),
                egui::pos2(clip.right(), top + height),
            );
            painter.rect_filled(band, 0, color);
        }
        paint_selections(painter, file, layout, &at, selection_color);
        paint_find_matches(painter, file, &at);
        painter.galley(at.origin, galley.clone(), CODE);

        paint_end_marks(painter, file, layout, &at);
        paint_problems(painter, file, &at);
        if let Some(pair) = brackets {
            paint_brackets(painter, pair, &at);
        }
        paint_carets(painter, file, layout, &at, caret_on);

        if file.diff.is_some() {
            paint_comment_bubble(ui, file, layout, line);
        }
        paint_gutter(
            ui,
            id,
            file,
            layout,
            line,
            current == Some(line),
            &commented,
        );
        line += 1;
    }
    measured
}

/// A line being painted: its laid-out text, where it sits, and its place in the document.
struct PaintedLine<'a> {
    line: usize,
    start: usize,
    len: usize,
    origin: Pos2,
    galley: &'a Galley,
    row_height: f32,
}

impl PaintedLine<'_> {
    fn rects(&self, columns: Range<usize>) -> Vec<Rect> {
        column_rects(self.galley, columns, self.origin, self.row_height)
    }

    fn point(&self, column: usize) -> Pos2 {
        let cursor = CCursor::new(column.min(self.len));
        self.origin + self.galley.pos_from_cursor(cursor).min.to_vec2()
    }

    fn columns(&self, range: &Range<usize>) -> Range<usize> {
        range.start.saturating_sub(self.start)..range.end.saturating_sub(self.start).min(self.len)
    }
}

fn band_color(file: &OpenFile, line: usize, current: bool) -> Option<egui::Color32> {
    match diff_kind(file, line) {
        Some(LineKind::Added) => Some(theme::DIFF_ADDED),
        Some(LineKind::Removed) => Some(theme::DIFF_REMOVED),
        Some(LineKind::Hunk) => Some(CURRENT_LINE),
        Some(LineKind::Context) => None,
        None => conflict_part(file, line)
            .and_then(conflict_color)
            .or(current.then_some(CURRENT_LINE)),
    }
}

fn paint_selections(
    painter: &egui::Painter,
    file: &OpenFile,
    layout: &Layout,
    at: &PaintedLine,
    color: egui::Color32,
) {
    let end = at.start + at.len;
    for selection in file.doc.selections() {
        let range = selection.range();
        if range.is_empty() || range.end < at.start || range.start > end {
            continue;
        }

        for rect in at.rects(at.columns(&range)) {
            painter.rect_filled(rect, 0, color);
        }
        if range.end > end {
            let size = egui::vec2(layout.digit, layout.row_height);
            let newline = Rect::from_min_size(at.point(at.len), size);
            painter.rect_filled(newline, 0, color);
        }
    }
}

fn paint_find_matches(painter: &egui::Painter, file: &OpenFile, at: &PaintedLine) {
    let Some(find) = &file.find else {
        return;
    };
    for found in find.within(at.start..at.start + at.len + 1) {
        for rect in at.rects(at.columns(found)) {
            painter.rect_filled(rect, 2, FIND_MATCH);
        }
    }
}

/// The notes drawn after a line's text: which side of a conflict it opens, and that it is folded.
fn paint_end_marks(painter: &egui::Painter, file: &OpenFile, layout: &Layout, at: &PaintedLine) {
    let side = match conflict_part(file, at.line) {
        Some(Part::CurrentMarker) => Some("(Current Change)"),
        Some(Part::IncomingMarker) => Some("(Incoming Change)"),
        _ => None,
    };
    let folded = file.folds.is_folded(at.line).then_some("⋯");

    let after = at.point(at.len) + egui::vec2(layout.digit, 0.0);
    for mark in [side, folded].into_iter().flatten() {
        painter.text(
            after,
            Align2::LEFT_TOP,
            mark,
            layout.font.clone(),
            STATUS_COLOR,
        );
    }
}

fn paint_problems(painter: &egui::Painter, file: &OpenFile, at: &PaintedLine) {
    for diagnostic in diagnostics::on_line(&file.diagnostics, at.line) {
        let stroke = Stroke::new(1.0, severity_color(diagnostic.severity));
        for rect in at.rects(marked_columns(diagnostic, &at.galley.job.text)) {
            painter.hline(rect.x_range(), rect.bottom() - 1.0, stroke);
        }
    }
}

fn paint_brackets(painter: &egui::Painter, (open, close): (usize, usize), at: &PaintedLine) {
    let stroke = Stroke::new(1.0, STATUS_COLOR);
    for bracket in [open, close] {
        if (at.start..at.start + at.len).contains(&bracket) {
            let column = bracket - at.start;
            for rect in at.rects(column..column + 1) {
                painter.rect_stroke(rect, 2, stroke, StrokeKind::Inside);
            }
        }
    }
}

fn paint_carets(
    painter: &egui::Painter,
    file: &OpenFile,
    layout: &Layout,
    at: &PaintedLine,
    caret_on: bool,
) {
    let rope = file.doc.rope();
    let primary = file.doc.primary();
    let caret = |at: Pos2| Rect::from_min_size(at, egui::vec2(CARET_WIDTH, layout.row_height));

    for selection in file.doc.selections() {
        let head = selection.head;
        if rope.char_to_line(head) != at.line {
            continue;
        }

        let cursor = CCursor {
            index: (head - at.start).min(at.len).into(),
            prefer_next_row: selection.after_wrap,
        };
        let spot = at.origin + at.galley.pos_from_cursor(cursor).min.to_vec2();
        if *selection == primary && !file.composing.is_empty() {
            let end = composing(painter, layout, &file.composing, spot);
            painter.rect_filled(caret(egui::pos2(end, spot.y)), 0, TEXT);
        } else if caret_on {
            painter.rect_filled(caret(spot), 0, TEXT);
        }
    }
}

/// In a diff, the bubble that opens a comment shows on the hovered line and on the last selected one.
fn paint_comment_bubble(ui: &egui::Ui, file: &OpenFile, layout: &Layout, line: usize) {
    let clip = ui.clip_rect();
    let hover = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|at| clip.contains(*at));
    let primary = file.doc.primary().range();
    let last_selected =
        !primary.is_empty() && file.doc.rope().char_to_line(primary.end - 1) == line;

    if file.commenting.is_none()
        && (last_selected || hover.is_some_and(|at| layout.line_at(at.y) == line))
    {
        let bubble = bubble_rect(layout, line);
        let color = if hover.is_some_and(|at| bubble.contains(at)) {
            TEXT
        } else {
            STATUS_COLOR
        };
        paint_bubble(ui.painter(), bubble, color);
    }
}

fn conflict_part(file: &OpenFile, line: usize) -> Option<Part> {
    let index = file
        .conflicts
        .partition_point(|conflict| conflict.end < line);
    file.conflicts.get(index)?.part(line)
}

fn conflict_color(part: Part) -> Option<egui::Color32> {
    match part {
        Part::CurrentMarker => Some(theme::CONFLICT_CURRENT_MARKER),
        Part::Current => Some(theme::CONFLICT_CURRENT),
        Part::BaseMarker => Some(theme::CONFLICT_BASE_MARKER),
        Part::Base => Some(theme::CONFLICT_BASE),
        Part::Middle => None,
        Part::Incoming => Some(theme::CONFLICT_INCOMING),
        Part::IncomingMarker => Some(theme::CONFLICT_INCOMING_MARKER),
    }
}

/// Draws the accept actions in the row above each conflict, as links separated by bars. Returns the one clicked.
fn conflict_lenses(
    ui: &egui::Ui,
    id: egui::Id,
    file: &OpenFile,
    layout: &Layout,
    visible: Range<f32>,
) -> Option<(usize, Accept)> {
    const ACTIONS: [(&str, Accept); 3] = [
        ("Accept Current Change", Accept::Current),
        ("Accept Incoming Change", Accept::Incoming),
        ("Accept Both Changes", Accept::Both),
    ];
    let font = FontId::proportional(layout.font.size - 2.0);
    let painter = ui.painter();
    let mut clicked = None;
    for (index, conflict) in file.conflicts.iter().enumerate() {
        if !layout.lenses.contains(&conflict.start) {
            continue;
        }
        let top = layout.line_top(conflict.start) - layout.row_height;
        if top > visible.end || top + layout.row_height < visible.start {
            continue;
        }
        let mut x = layout.text_left();
        for (position, (label, accept)) in ACTIONS.into_iter().enumerate() {
            if position > 0 {
                let bar = painter.text(
                    egui::pos2(x + LENS_GAP, top + layout.row_height / 2.0),
                    Align2::LEFT_CENTER,
                    "|",
                    font.clone(),
                    STATUS_COLOR,
                );
                x = bar.right() + LENS_GAP;
            }
            let galley = ui.fonts_mut(|fonts| {
                fonts.layout_no_wrap(label.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            });
            let at = egui::pos2(x, top + (layout.row_height - galley.size().y) / 2.0);
            let rect = Rect::from_min_size(at, galley.size());
            let response = ui
                .interact(rect, id.with(("conflict", index, position)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let color = if response.hovered() {
                TEXT
            } else {
                STATUS_COLOR
            };
            if response.hovered() {
                painter.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, color));
            }
            painter.galley(at, galley, color);
            if response.clicked() {
                clicked = Some((index, accept));
            }
            x = rect.right();
        }
    }
    clicked
}

/// The line number, the fold arrow, and the problems on the line as a tooltip.
fn paint_gutter(
    ui: &egui::Ui,
    id: egui::Id,
    file: &OpenFile,
    layout: &Layout,
    line: usize,
    current: bool,
    commented: &[Range<usize>],
) {
    let painter = ui.painter();
    let top = layout.line_top(line);
    let found = diagnostics::on_line(&file.diagnostics, line);
    let pointer = ui.input(|input| input.pointer.hover_pos());
    let cell = Rect::from_min_max(
        egui::pos2(layout.origin.x, top),
        egui::pos2(layout.gutter_right(), top + layout.row_height),
    );
    let color = match diagnostics::worst(found) {
        Some(severity) => severity_color(severity),
        None if current => TEXT,
        None => STATUS_COLOR,
    };
    let number = egui::pos2(layout.gutter_right() - GUTTER_GAP, top);
    if file.diff.is_some() {
        let sign = match diff_kind(file, line) {
            Some(LineKind::Added) => "+",
            Some(LineKind::Removed) => "-",
            _ => "",
        };
        let color = if selected_line(file, line) {
            let height = layout.rows(line) as f32 * layout.row_height;
            let band = Rect::from_min_size(cell.min, egui::vec2(cell.width(), height));
            painter.rect_filled(band, 0, ui.visuals().selection.bg_fill);
            TEXT
        } else {
            color
        };
        painter.text(number, Align2::RIGHT_TOP, sign, layout.font.clone(), color);
        if commented.iter().any(|covered| covered.contains(&line)) {
            let height = layout.rows(line) as f32 * layout.row_height;
            let mark = Rect::from_min_size(
                egui::pos2(layout.origin.x + 2.0, top),
                egui::vec2(COMMENT_MARK, height),
            );
            painter.rect_filled(mark, 1, theme::CLAUDE);
        }
        return;
    }
    painter.text(
        number,
        Align2::RIGHT_TOP,
        line + 1,
        layout.font.clone(),
        color,
    );
    let hovered = pointer.is_some_and(|pointer| cell.contains(pointer));
    let arrow = if file.folds.is_folded(line) {
        Some("▸")
    } else if hovered && can_fold(file.doc.rope(), line) {
        Some("▾")
    } else {
        None
    };
    if let Some(arrow) = arrow {
        let at = egui::pos2(layout.origin.x + FOLD_COLUMN / 2.0, top);
        painter.text(
            at,
            Align2::CENTER_TOP,
            arrow,
            layout.font.clone(),
            STATUS_COLOR,
        );
    }
    if !found.is_empty() {
        ui.interact(cell, id.with(("problems", line)), Sense::hover())
            .on_hover_ui(|ui| {
                for diagnostic in found {
                    ui.label(&diagnostic.message);
                }
            });
    }
}

fn diff_kind(file: &OpenFile, line: usize) -> Option<LineKind> {
    file.diff.as_ref()?.get(line).map(|row| row.kind)
}

/// Tells the input method where the cursor is, so its candidate window opens beside it.
fn place_ime(ui: &egui::Ui, file: &OpenFile, layout: &Layout) {
    let caret = caret_rect(
        ui,
        file,
        layout,
        file.doc.primary().head,
        file.doc.primary().after_wrap,
    );
    let rect = ui.clip_rect();
    ui.output_mut(|output| {
        output.ime = Some(egui::output::IMEOutput {
            purpose: egui::IMEPurpose::Normal,
            rect,
            cursor_rect: caret,
            should_interrupt_composition: false,
        });
    });
}

/// Draws the text an input method is composing over the line, underlined, and returns where it ends.
fn composing(painter: &egui::Painter, layout: &Layout, text: &str, at: Pos2) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), layout.font.clone(), TEXT);
    let rect = Rect::from_min_size(at, egui::vec2(galley.size().x, layout.row_height));
    painter.rect_filled(rect, 0, CURRENT_LINE);
    painter.galley(at, galley, TEXT);
    painter.hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, TEXT));
    rect.right()
}

/// The caret is solid while typing and blinks once the editor has been still for a moment.
fn caret_visible(ui: &egui::Ui, id: egui::Id, file: &OpenFile) -> bool {
    let seen = id.with("caret");
    let state = (file.doc.revision(), file.doc.primary());
    let now = ui.input(|input| input.time);
    let known: Option<((u64, Selection), f64)> = ui.data(|data| data.get_temp(seen));
    let since = match known {
        Some((last, since)) if last == state => since,
        _ => {
            ui.data_mut(|data| data.insert_temp(seen, (state, now)));
            now
        }
    };
    let phase = (now - since) % (BLINK_SECONDS * 2.0);
    let until_flip = BLINK_SECONDS - phase % BLINK_SECONDS;
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(until_flip));
    phase < BLINK_SECONDS
}

/// The bracket beside the cursor and its partner. The search is redone only when the text or the cursor changes.
fn bracket_pair(ui: &egui::Ui, id: egui::Id, file: &OpenFile) -> Option<(usize, usize)> {
    let primary = file.doc.primary();
    if !primary.is_empty() {
        return None;
    }
    let cache = id.with("brackets");
    let key = (file.doc.revision(), primary.head);
    type Known = ((u64, usize), Option<(usize, usize)>);
    let known: Option<Known> = ui.data(|data| data.get_temp(cache));
    if let Some((at, pair)) = known
        && at == key
    {
        return pair;
    }
    let rope = file.doc.rope();
    let is_code = |at: usize| file.syntax.is_code(rope.char_to_byte(at));
    let pair = matching_bracket(rope, primary.head, is_code);
    ui.data_mut(|data| data.insert_temp(cache, (key, pair)));
    pair
}

fn caret_rect(
    ui: &egui::Ui,
    file: &OpenFile,
    layout: &Layout,
    at: usize,
    after_wrap: bool,
) -> Rect {
    let (line, column) = line_column(file.doc.rope(), at);
    let galley = line_galley(ui, file, layout, line);
    let cursor = CCursor {
        index: column.into(),
        prefer_next_row: after_wrap,
    };
    let within = galley.pos_from_cursor(cursor).min;
    let origin = egui::pos2(layout.text_left(), layout.line_top(line));
    Rect::from_min_size(
        origin + within.to_vec2(),
        egui::vec2(CARET_WIDTH, layout.row_height),
    )
}

/// One line laid out with its syntax colors, wrapped to the editor's width. egui keeps the result between frames while the line is unchanged. Wrapped rows start under the line's text rather than at the margin; egui wraps every row to one width, so the whole line wraps to the width left after the indent.
fn line_galley(ui: &egui::Ui, file: &OpenFile, layout: &Layout, line: usize) -> Arc<Galley> {
    let rope = file.doc.rope();
    let start = rope.line_to_byte(line);
    let text = rope.line(line).to_string();
    let text = text.trim_end_matches(['\n', '\r']);
    let format = |color| TextFormat::simple(layout.font.clone(), color);
    let mut job = LayoutJob::default();
    let mut drawn = 0;
    for span in file.syntax.spans(start..start + text.len()) {
        let from = span.range.start.saturating_sub(start).max(drawn);
        let to = (span.range.end - start).min(text.len());
        if !text.is_char_boundary(from) || !text.is_char_boundary(to) || to <= from {
            continue;
        }
        job.append(&text[drawn..from], 0.0, format(CODE));
        let color = theme::syntax(STYLES[span.style as usize]);
        job.append(&text[from..to], 0.0, format(color));
        drawn = to;
    }
    job.append(&text[drawn..], 0.0, format(CODE));
    let indent = &text[..text.len() - text.trim_start_matches([' ', '\t']).len()];
    let hang = if indent.is_empty() {
        0.0
    } else {
        ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(indent.to_owned(), layout.font.clone(), CODE)
                .size()
                .x
        })
    };
    let hang = if hang * 2.0 < layout.wrap_width {
        hang
    } else {
        0.0
    };
    job.wrap.max_width = layout.wrap_width - hang;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    if hang == 0.0 || galley.rows.len() < 2 {
        return galley;
    }
    let mut hung = (*galley).clone();
    for row in hung.rows.iter_mut().skip(1) {
        row.pos.x += hang;
    }
    hung.rect.max.x += hang;
    hung.mesh_bounds.max.x += hang;
    Arc::new(hung)
}

/// The character columns a problem covers on its line. Problems report columns in UTF-16 units; one without columns covers the line's text.
fn marked_columns(diagnostic: &Diagnostic, line: &str) -> Range<usize> {
    let Some(columns) = &diagnostic.columns else {
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        return indent..line.chars().count();
    };
    let mut units = 0;
    let (mut start, mut end) = (None, 0);
    for (index, c) in line.chars().enumerate() {
        if columns.contains(&units) {
            start.get_or_insert(index);
            end = index + 1;
        }
        units += c.len_utf16();
    }
    let start = start.unwrap_or(line.chars().count());
    start..end.max(start)
}

fn severity_color(severity: Severity) -> egui::Color32 {
    match severity {
        Severity::Error => ERROR,
        Severity::Warning => WARNING,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problem_columns_are_converted_from_utf16_units() {
        let problem = |columns| Diagnostic {
            source: "ts",
            severity: Severity::Error,
            line: 0,
            columns,
            message: String::new(),
        };
        assert_eq!(marked_columns(&problem(Some(3..5)), "a🚀bcd"), 2..4);
        assert_eq!(marked_columns(&problem(Some(1..usize::MAX)), "abc"), 1..3);
        assert_eq!(marked_columns(&problem(Some(9..12)), "abc"), 3..3);
        assert_eq!(marked_columns(&problem(None), "  ab "), 2..5);
    }
}
