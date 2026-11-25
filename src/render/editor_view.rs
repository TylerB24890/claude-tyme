use std::ops::Range;
use std::sync::Arc;

use eframe::egui::text::{CCursor, LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Event, FontId, Galley, ImeEvent, Key, Modifiers, Pos2, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, ViewportCommand,
};

use crate::editor::assist::matching_bracket;
use crate::editor::command::{Command, Motion, line_len, selected_text, word_at};
use crate::editor::diagnostics::{self, Diagnostic, Severity};
use crate::editor::document::Selection;
use crate::editor::find::Find;
use crate::editor::folds::can_fold;
use crate::editor::grammar::STYLES;
use crate::editor::open_file::OpenFile;
use crate::editor::suggest::is_word;
use crate::lsp::Ask;
use crate::render::theme::{
    self, CODE, CURRENT_LINE, ERROR, FIND_MATCH, STATUS_COLOR, TEXT, WARNING,
};

const GUTTER_GAP: f32 = 12.0;
const FOLD_COLUMN: f32 = 16.0;
const TEXT_PAD: egui::Vec2 = egui::vec2(10.0, 8.0);
const CARET_WIDTH: f32 = 1.5;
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
    /// The screen row each line starts on, with one more entry for where the text ends.
    tops: Vec<u32>,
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

    fn rows(&self, line: usize) -> u32 {
        self.tops[line + 1] - self.tops[line]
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
    if editable && ui.memory(|memory| memory.has_focus(id)) {
        keyboard(ui, id, file, page);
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
    let tops = file.wrap.tops(&file.folds.hidden(file.doc.rope()));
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
            };
            ui.data_mut(|data| {
                let visible = (viewport.height() / row_height) as usize;
                data.insert_temp(page_id, visible.saturating_sub(1).max(1));
            });
            if editable {
                move_by_rows(ui, file, &layout);
                pointer(ui, file, &layout, &response);
                hover(ui, id, file, &layout, &response);
            }
            let visible = rect.min.y + viewport.min.y..rect.min.y + viewport.max.y;
            for (line, rows) in paint(ui, id, file, &layout, visible) {
                file.wrap.measured(line, rows);
            }
            measure_more(ui, file, &layout);
            if let Some(chosen) = suggestions(ui, id, file, &layout) {
                file.accept_suggestion(chosen);
            }
            if let Some(chosen) = offered_actions(ui, id, file, &layout) {
                file.choose_action(chosen);
            }
            rename_field(ui, id, file, &layout);
            if std::mem::take(&mut file.reveal) {
                let caret = caret_rect(ui, file, &layout, file.doc.primary().head);
                ui.scroll_to_rect(caret.expand2(egui::vec2(0.0, row_height)), None);
            }
            response
        })
        .inner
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
                let caret = caret_rect(ui, file, layout, selection.head);
                let goal = selection
                    .goal
                    .unwrap_or((caret.left() - layout.text_left()).max(0.0) as usize);
                let y = caret.center().y + rows as f32 * layout.row_height;
                let head = if y < first {
                    0
                } else if y >= last {
                    file.doc.rope().len_chars()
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
                    ask_for_actions(file);
                } else if modifiers.command && key == Key::F {
                    open_find(file);
                    ui.data_mut(|data| data.insert_temp(find_field_id(id), ()));
                } else if modifiers.command && key == Key::G {
                    step_find(file, !modifiers.shift);
                } else if key == Key::Escape
                    && file.find.is_some()
                    && file.doc.selections().len() == 1
                {
                    file.find = None;
                } else if let Some(command) = key_command(key, modifiers, page) {
                    let rows = match command {
                        Command::Move(Motion::Up, _) => Some(-1),
                        Command::Move(Motion::Down, _) => Some(1),
                        Command::Move(Motion::Lines(lines), _) => Some(lines),
                        _ => None,
                    };
                    match (rows, &command) {
                        (Some(rows), Command::Move(_, extend)) => {
                            file.vertical.push((rows, *extend));
                            file.reveal = true;
                        }
                        _ => file.run(command),
                    }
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

/// Asks what the server can do about the selection, or about the cursor's line when nothing is selected, which is where a problem's fix is offered.
fn ask_for_actions(file: &mut OpenFile) {
    let rope = file.doc.rope();
    let range = file.doc.primary().range();
    let line = rope.char_to_line(range.start);
    let whole_line = rope.line_to_char(line)..rope.line_to_char(line) + line_len(rope, line);
    let range = if range.is_empty() { whole_line } else { range };
    file.ask = Some(Ask::Actions(range.start, range.end));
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

/// The key bindings of a macOS text view, plus the usual code-editor ones.
fn key_command(key: Key, modifiers: Modifiers, page: usize) -> Option<Command> {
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
        _ => return edit_command(key, modifiers),
    };
    Some(Command::Move(motion, shift))
}

fn edit_command(key: Key, modifiers: Modifiers) -> Option<Command> {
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

/// The id of the find field for an editor. A marker stored under it asks the field to take the keyboard when it next appears.
pub fn find_field_id(id: egui::Id) -> egui::Id {
    id.with("find")
}

/// Opens find with the selected text as the query when it is on one line.
fn open_find(file: &mut OpenFile) {
    let selected = selected_text(&file.doc);
    let find = file.find.get_or_insert_with(Find::default);
    if !selected.is_empty() && !selected.contains('\n') {
        find.query = selected;
    }
}

pub fn step_find(file: &mut OpenFile, forward: bool) {
    let Some(find) = &mut file.find else {
        return;
    };
    find.refresh(&mut file.doc);
    let range = file.doc.primary().range();
    let found = if forward {
        find.next(range.end)
    } else {
        find.previous(range.start)
    };
    if let Some(found) = found {
        file.doc
            .set_selections(vec![Selection::new(found.start, found.end)]);
        file.reveal = true;
    }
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
    let at = index_near(ui, file, layout, position);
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
        selections = vec![Selection::caret(at)];
    } else if pressed {
        response.request_focus();
        if modifiers.command {
            selections = vec![Selection::caret(at)];
            file.ask = Some(Ask::Definition(at));
        } else if modifiers.alt {
            selections.push(Selection::caret(at));
        } else if modifiers.shift {
            let anchor = file.doc.primary().anchor;
            selections = vec![Selection::new(anchor, at)];
        } else {
            selections = vec![Selection::caret(at)];
        }
    } else if response.dragged() {
        let anchor = selections.remove(file.doc.primary_index()).anchor;
        selections.push(Selection::new(anchor, at));
        file.reveal = true;
    } else {
        return;
    }
    file.doc.set_selections(selections);
}

/// The character nearest a point, as a click or a move up or down wants it.
fn index_near(ui: &egui::Ui, file: &OpenFile, layout: &Layout, position: Pos2) -> usize {
    let rope = file.doc.rope();
    let line = layout.line_at(position.y);
    let galley = line_galley(ui, file, layout, line);
    let within = egui::vec2(
        position.x - layout.text_left(),
        position.y - layout.line_top(line),
    );
    let column = galley.cursor_from_pos(within).index.0;
    rope.line_to_char(line) + column.min(line_len(rope, line))
}

/// The character a point is actually over, or None in the gutter, in the margin, or past the end of a line.
fn index_at(ui: &egui::Ui, file: &OpenFile, layout: &Layout, position: Pos2) -> Option<usize> {
    if position.x < layout.gutter_right() {
        return None;
    }
    let at = index_near(ui, file, layout, position);
    let rope = file.doc.rope();
    let line = rope.char_to_line(at);
    let column = at - rope.line_to_char(line);
    let galley = line_galley(ui, file, layout, line);
    let origin = egui::pos2(layout.text_left(), layout.line_top(line));
    let over = |rect: &Rect| rect.contains(position);
    column_rects(&galley, column..column + 1, origin, layout.row_height)
        .iter()
        .any(over)
        .then_some(at)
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
    let caret = caret_rect(ui, file, layout, head);
    let mut clicked = None;
    egui::Area::new(id.with("suggestions"))
        .order(egui::Order::Foreground)
        .fixed_pos(caret.left_bottom())
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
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
        });
    clicked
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
        ask_for_actions(file);
    }
    if ui.button("Format Document").clicked() {
        file.ask = Some(Ask::Format);
    }
}

/// Draws the list of things the server offered to do at the cursor. Returns the index of one that was clicked.
fn offered_actions(ui: &egui::Ui, id: egui::Id, file: &OpenFile, layout: &Layout) -> Option<usize> {
    let (offered, selected) = file.actions.as_ref()?;
    let caret = caret_rect(ui, file, layout, file.doc.primary().head);
    let mut clicked = None;
    egui::Area::new(id.with("actions"))
        .order(egui::Order::Foreground)
        .fixed_pos(caret.left_bottom())
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                for (index, action) in offered.iter().enumerate() {
                    if ui
                        .selectable_label(index == *selected, &action.title)
                        .clicked()
                    {
                        clicked = Some(index);
                    }
                }
            });
        });
    clicked
}

/// The field for a symbol's new name, shown at the cursor. Return renames, and Escape or clicking away cancels.
fn rename_field(ui: &egui::Ui, id: egui::Id, file: &mut OpenFile, layout: &Layout) {
    if file.renaming.is_none() {
        return;
    }
    let caret = caret_rect(ui, file, layout, file.doc.primary().head);
    let Some(name) = &mut file.renaming else {
        return;
    };
    let field_id = id.with("rename");
    let mut done = None;
    egui::Area::new(field_id.with("area"))
        .order(egui::Order::Foreground)
        .fixed_pos(caret.left_bottom())
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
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
    let caret_on = focused && caret_visible(ui, id, file);
    let selection_color = ui.visuals().selection.bg_fill;
    let pointer = ui.input(|input| input.pointer.hover_pos());
    let mut measured = Vec::new();

    let mut line = layout.line_at(visible.start);
    while line < layout.lines() && layout.line_top(line) < visible.end {
        if layout.rows(line) == 0 {
            line += 1;
            continue;
        }
        let top = layout.line_top(line);
        let start = rope.line_to_char(line);
        let len = line_len(rope, line);
        let galley = line_galley(ui, file, layout, line);
        measured.push((line, galley.rows.len()));
        let origin = egui::pos2(layout.text_left(), top);
        let rects =
            |columns: Range<usize>| column_rects(&galley, columns, origin, layout.row_height);
        let point = |column: usize| {
            origin
                + galley
                    .pos_from_cursor(CCursor::new(column.min(len)))
                    .min
                    .to_vec2()
        };
        let on_line = |range: &Range<usize>| {
            range.start.saturating_sub(start)..range.end.saturating_sub(start).min(len)
        };

        if current == Some(line) {
            let height = galley.rows.len() as f32 * layout.row_height;
            let band = Rect::from_min_max(
                egui::pos2(layout.gutter_right(), top),
                egui::pos2(clip.right(), top + height),
            );
            painter.rect_filled(band, 0, CURRENT_LINE);
        }
        for selection in file.doc.selections() {
            let range = selection.range();
            if range.is_empty() || range.end < start || range.start > start + len {
                continue;
            }
            for rect in rects(on_line(&range)) {
                painter.rect_filled(rect, 0, selection_color);
            }
            if range.end > start + len {
                let end = point(len);
                let newline = Rect::from_min_size(end, egui::vec2(layout.digit, layout.row_height));
                painter.rect_filled(newline, 0, selection_color);
            }
        }
        if let Some(find) = &file.find {
            for found in find.within(start..start + len + 1) {
                for rect in rects(on_line(found)) {
                    painter.rect_filled(rect, 2, FIND_MATCH);
                }
            }
        }
        painter.galley(origin, galley.clone(), CODE);
        if file.folds.is_folded(line) {
            let after = point(len) + egui::vec2(layout.digit, 0.0);
            painter.text(
                after,
                Align2::LEFT_TOP,
                "⋯",
                layout.font.clone(),
                STATUS_COLOR,
            );
        }
        let found = diagnostics::on_line(&file.diagnostics, line);
        for diagnostic in found {
            let stroke = Stroke::new(1.0, severity_color(diagnostic.severity));
            for rect in rects(marked_columns(diagnostic, &galley.job.text)) {
                painter.hline(rect.x_range(), rect.bottom() - 1.0, stroke);
            }
        }
        if let Some((open, close)) = brackets {
            for bracket in [open, close] {
                if (start..start + len).contains(&bracket) {
                    let column = bracket - start;
                    let stroke = Stroke::new(1.0, STATUS_COLOR);
                    for rect in rects(column..column + 1) {
                        painter.rect_stroke(rect, 2, stroke, StrokeKind::Inside);
                    }
                }
            }
        }
        for selection in file.doc.selections() {
            let head = selection.head;
            if rope.char_to_line(head) != line {
                continue;
            }
            let at = point(head - start);
            let caret =
                |at: Pos2| Rect::from_min_size(at, egui::vec2(CARET_WIDTH, layout.row_height));
            if *selection == primary && !file.composing.is_empty() {
                let end = composing(painter, layout, &file.composing, at);
                painter.rect_filled(caret(egui::pos2(end, at.y)), 0, TEXT);
            } else if caret_on {
                painter.rect_filled(caret(at), 0, TEXT);
            }
        }

        let cell = Rect::from_min_max(
            egui::pos2(layout.origin.x, top),
            egui::pos2(layout.gutter_right(), top + layout.row_height),
        );
        let color = match diagnostics::worst(found) {
            Some(severity) => severity_color(severity),
            None if current == Some(line) => TEXT,
            None => STATUS_COLOR,
        };
        let number = egui::pos2(layout.gutter_right() - GUTTER_GAP, top);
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
        } else if hovered && can_fold(rope, line) {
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
            let messages: Vec<&str> = found.iter().map(|d| d.message.as_str()).collect();
            ui.interact(cell, id.with(("problems", line)), Sense::hover())
                .on_hover_text(messages.join("\n"));
        }
        line += 1;
    }
    if focused {
        let caret = caret_rect(ui, file, layout, primary.head);
        ui.output_mut(|output| {
            output.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: clip,
                cursor_rect: caret,
                should_interrupt_composition: false,
            });
        });
    }
    measured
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

fn caret_rect(ui: &egui::Ui, file: &OpenFile, layout: &Layout, at: usize) -> Rect {
    let rope = file.doc.rope();
    let line = rope.char_to_line(at);
    let galley = line_galley(ui, file, layout, line);
    let column = at - rope.line_to_char(line);
    let within = galley.pos_from_cursor(CCursor::new(column)).min;
    let origin = egui::pos2(layout.text_left(), layout.line_top(line));
    Rect::from_min_size(
        origin + within.to_vec2(),
        egui::vec2(CARET_WIDTH, layout.row_height),
    )
}

/// One line laid out with its syntax colors, wrapped to the editor's width. egui keeps the result between frames while the line is unchanged.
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
    job.wrap.max_width = layout.wrap_width;
    ui.fonts_mut(|fonts| fonts.layout_job(job))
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

    fn key(key: Key, modifiers: Modifiers) -> Option<Command> {
        key_command(key, modifiers, 20)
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
