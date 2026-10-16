use std::sync::Arc;

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, EventFilter, Galley, Id, Key, KeyboardShortcut, Modifiers, ScrollArea, TextBuffer,
    TextEdit,
};

use crate::input::routing::BoxState;
use crate::render::fonts::TermFonts;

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
    pub fn new() -> InputBox {
        InputBox {
            text: String::new(),
            galley: None,
            id: Id::unique("tyme-input"),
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
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        kind: BoxKind,
        fonts: &TermFonts,
        layouter: Option<Layouter<'_>>,
    ) {
        let hint = match kind {
            BoxKind::Shell => "Type a command",
            BoxKind::Claude => "Message Claude",
        };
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

        let output = ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| edit.show(ui))
            .inner;
        if !output.response.has_focus() {
            output.response.request_focus();
        }
        self.galley = Some(output.galley);
    }

    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    pub fn set_text(&mut self, ctx: &egui::Context, text: String) {
        let end = CCursor::new(text.chars().count());
        self.text = text;
        let mut state = TextEditState::load(ctx, self.id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(end)));
        state.store(ctx, self.id);
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

impl Default for InputBox {
    fn default() -> InputBox {
        InputBox::new()
    }
}
