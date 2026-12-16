use std::ops::Range;
use std::sync::Arc;

use eframe::egui::text::{CCursor, CCursorRange, CharIndex, LayoutJob, TextFormat};
use eframe::egui::text_edit::{TextEditOutput, TextEditState};
use eframe::egui::{
    self, Button, EventFilter, FontId, Galley, Id, Key, KeyboardShortcut, Modifiers, PointerButton,
    Popup, ScrollArea, SetOpenCommand, TextBuffer, TextEdit, ViewportCommand,
};

use crate::input::routing::BoxState;
use crate::render::fonts::TermFonts;

const PAIRS: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

pub type Layouter<'a> = &'a mut dyn FnMut(&egui::Ui, &dyn TextBuffer, f32) -> Arc<Galley>;

#[derive(Clone, Copy, PartialEq)]
pub enum BoxKind {
    Shell,
    Claude,
}

pub struct InputBox {
    text: String,
    galley: Option<Arc<Galley>>,
    id: Id,
}

impl InputBox {
    pub fn new(id: Id) -> InputBox {
        InputBox {
            text: String::new(),
            galley: None,
            id,
        }
    }

    pub fn state(&self, ctx: &egui::Context) -> BoxState {
        let cursor = TextEditState::load(ctx, self.id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| range.primary);
        let (on_first_row, on_last_row) = match (&self.galley, cursor) {
            (Some(galley), Some(cursor)) => {
                let row = galley.layout_from_cursor(cursor).row;
                (row == 0, row + 1 >= galley.rows.len())
            }
            _ => (true, true),
        };
        BoxState {
            empty: self.text.is_empty(),
            on_first_row,
            on_last_row,
            completing: false,
            suggesting: false,
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        kind: BoxKind,
        fonts: &TermFonts,
        layouter: Option<Layouter<'_>>,
        ghost: Option<&str>,
    ) {
        let hint = match (kind, ghost) {
            (_, Some(_)) => "",
            (BoxKind::Shell, None) => "Type a command",
            (BoxKind::Claude, None) => "Message Claude",
        };
        if kind == BoxKind::Shell && ui.memory(|m| m.has_focus(self.id)) {
            self.auto_pair(ui.ctx());
        }
        let selection = self.selection(ui.ctx());
        let mut edit = TextEdit::multiline(&mut self.text)
            .id(self.id)
            .font(fonts.regular.clone())
            .hint_text(hint)
            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
            .event_filter(EventFilter {
                escape: true,
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
            })
            .desired_width(f32::INFINITY)
            .desired_rows(1)
            .frame(egui::Frame::NONE);
        if let Some(layouter) = layouter {
            edit = edit.layouter(layouter);
        }

        if ui.input(|i| i.pointer.secondary_down()) && ui.ctx().is_being_dragged(self.id) {
            ui.ctx().stop_dragging();
        }
        let output = ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                let output = edit.show(ui);
                if let Some(ghost) = ghost {
                    paint_ghost(ui, &output, ghost, fonts.regular.clone());
                }
                output
            })
            .inner;
        if ui.memory(|m| m.focused().is_none()) {
            output.response.request_focus();
        }
        let right_pressed = output.response.contains_pointer()
            && ui.input(|i| i.pointer.button_pressed(PointerButton::Secondary));
        if right_pressed {
            self.set_selection(ui.ctx(), selection);
            ui.ctx()
                .request_discard("right-click painted the cursor at the pointer");
        }
        Popup::context_menu(&output.response)
            .open_memory(right_pressed.then_some(SetOpenCommand::Bool(true)))
            .show(|ui| self.menu(ui));
        self.galley = Some(output.galley);
    }

    /// Takes the typed keys a pair rule applies to before the text field sees them.
    fn auto_pair(&mut self, ctx: &egui::Context) {
        let Some(mut cursor) = self
            .selection(ctx)
            .filter(|range| range.is_empty())
            .map(|range| range.primary.index.0)
        else {
            return;
        };
        let start = cursor;
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                let edited = match event {
                    egui::Event::Text(typed) => {
                        let mut chars = typed.chars();
                        match (chars.next(), chars.next()) {
                            (Some(c), None) => type_char(&self.text, cursor, c),
                            _ => None,
                        }
                    }
                    egui::Event::Key {
                        key: Key::Backspace,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.is_none() => backspace(&self.text, cursor),
                    _ => None,
                };
                let Some((text, moved)) = edited else {
                    return true;
                };
                self.text = text;
                cursor = moved;
                false
            })
        });
        if cursor != start {
            self.set_selection(ctx, Some(CCursorRange::one(CCursor::new(cursor))));
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        let mut state = TextEditState::load(ui.ctx(), self.id).unwrap_or_default();
        let current = (
            state.cursor.char_range().unwrap_or_default(),
            self.text.clone(),
        );
        let mut undoer = state.undoer();
        let undo = ui
            .add_enabled(undoer.has_undo(&current), Button::new("Undo"))
            .clicked();
        let redo = ui
            .add_enabled(undoer.has_redo(&current), Button::new("Redo"))
            .clicked();
        let restored = if undo {
            undoer.undo(&current)
        } else if redo {
            undoer.redo(&current)
        } else {
            None
        };
        if let Some((range, text)) = restored.cloned() {
            self.text = text;
            state.cursor.set_char_range(Some(range));
            state.set_undoer(undoer);
            state.store(ui.ctx(), self.id);
        }
        ui.separator();

        let selected = self
            .selection(ui.ctx())
            .map_or("", |range| range.slice_str(&self.text));
        if ui
            .add_enabled(!selected.is_empty(), Button::new("Cut"))
            .clicked()
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::RequestCut);
        }
        if ui
            .add_enabled(!selected.is_empty(), Button::new("Copy"))
            .clicked()
        {
            ui.ctx().copy_text(selected.to_owned());
        }
        if ui.button("Paste").clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
        }
        ui.separator();
        if ui
            .add_enabled(!self.text.is_empty(), Button::new("Select All"))
            .clicked()
        {
            self.set_selection(ui.ctx(), Some(CCursorRange::select_all_str(&self.text)));
        }
    }

    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    pub fn set_text(&mut self, ctx: &egui::Context, text: String) {
        let end = CCursor::new(text.chars().count());
        self.text = text;
        self.set_selection(ctx, Some(CCursorRange::one(end)));
    }

    pub fn cursor(&self, ctx: &egui::Context) -> Option<usize> {
        self.selection(ctx).map(|range| range.primary.index.0)
    }

    pub fn replace(&mut self, ctx: &egui::Context, range: Range<usize>, text: &str) {
        let start = CharIndex(range.start);
        self.text.delete_char_range(start..CharIndex(range.end));
        let inserted = self.text.insert_text(text, start);
        let end = CCursor::new(CharIndex(range.start + inserted));
        self.set_selection(ctx, Some(CCursorRange::one(end)));
    }

    fn selection(&self, ctx: &egui::Context) -> Option<CCursorRange> {
        TextEditState::load(ctx, self.id).and_then(|state| state.cursor.char_range())
    }

    /// egui moves the cursor on any button press, so a right-click would drop the selection the menu acts on.
    fn set_selection(&self, ctx: &egui::Context, range: Option<CCursorRange>) {
        let mut state = TextEditState::load(ctx, self.id).unwrap_or_default();
        state.cursor.set_char_range(range);
        state.store(ctx, self.id);
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Clears undo too, so undo can't bring the other draft back.
    pub fn swap(&mut self, ctx: &egui::Context, parked: &mut String) {
        let text = std::mem::replace(parked, self.take());
        self.set_text(ctx, text);
        let mut state = TextEditState::load(ctx, self.id).unwrap_or_default();
        state.clear_undoer();
        state.store(ctx, self.id);
    }
}

/// Steps over a closer that is already next, or inserts an opener with its closer. Returns the new text and cursor.
/// Quotes aren't paired after a letter or digit so apostrophes type normally, and nothing is paired before one.
fn type_char(text: &str, cursor: usize, typed: char) -> Option<(String, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let before = cursor.checked_sub(1).and_then(|at| chars.get(at));
    let after = chars.get(cursor);
    if after == Some(&typed) && PAIRS.iter().any(|&(_, close)| close == typed) {
        return Some((text.to_owned(), cursor + 1));
    }
    let &(open, close) = PAIRS.iter().find(|&&(open, _)| open == typed)?;
    if after.is_some_and(|c| c.is_alphanumeric())
        || (open == close && before.is_some_and(|c| c.is_alphanumeric()))
    {
        return None;
    }
    let mut paired = chars;
    paired.splice(cursor..cursor, [open, close]);
    Some((paired.into_iter().collect(), cursor + 1))
}

/// Deletes both halves of an empty pair.
fn backspace(text: &str, cursor: usize) -> Option<(String, usize)> {
    let mut chars: Vec<char> = text.chars().collect();
    let before = *chars.get(cursor.checked_sub(1)?)?;
    let after = *chars.get(cursor)?;
    if !PAIRS.contains(&(before, after)) {
        return None;
    }
    chars.drain(cursor - 1..=cursor);
    Some((chars.into_iter().collect(), cursor - 1))
}

/// TextEdit maps its cursor onto every galley char, so the suggestion is painted beside the galley rather than laid out in it.
fn paint_ghost(ui: &egui::Ui, output: &TextEditOutput, ghost: &str, font: FontId) {
    let end = output.galley.pos_from_cursor(output.galley.end());
    let color = ui.visuals().weak_text_color();
    let mut job = LayoutJob::default();
    job.wrap.max_width = output.galley.job.wrap.max_width;
    job.first_row_min_height = end.height();
    job.append(ghost, end.min.x, TextFormat::simple(font, color));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let pos = output.galley_pos + egui::vec2(0.0, end.min.y);
    ui.painter().galley(pos, galley, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_swaps_a_char_range_and_moves_the_cursor_after_it() {
        let ctx = egui::Context::default();
        let mut input = InputBox::new(Id::unique("replace"));
        input.set_text(&ctx, "é @si x".to_owned());
        input.replace(&ctx, 2..5, "@src/a.rs ");
        assert_eq!(input.text(), "é @src/a.rs  x");
        assert_eq!(input.cursor(&ctx), Some(12));
    }

    #[test]
    fn swap_exchanges_drafts_and_puts_the_cursor_at_the_end() {
        let ctx = egui::Context::default();
        let mut input = InputBox::new(Id::unique("swap"));
        input.set_text(&ctx, "ls".to_owned());
        let mut parked = "héllo".to_owned();

        input.swap(&ctx, &mut parked);

        assert_eq!(input.text(), "héllo");
        assert_eq!(parked, "ls");
        let cursor = TextEditState::load(&ctx, input.id)
            .and_then(|state| state.cursor.char_range())
            .unwrap();
        assert_eq!(cursor.primary, CCursor::new(5));
    }
}
