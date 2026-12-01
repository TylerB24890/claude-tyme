use std::ops::Range;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align, FontId, Key, Label, Layout, Modifiers, RichText, Sense};

use crate::actions::{Action, matching};
use crate::input::routing::Shortcut;
use crate::render::theme::{
    ACCENT, BORDER, CARD, ROW_MARGIN, SELECTED, STATUS_COLOR, TEXT, card_frame, row as list_row,
};

const FIELD_WIDTH: f32 = 480.0;
const FIELD_HEIGHT: f32 = 22.0;
const LIST_GAP: f32 = 4.0;

/// The search field in the title bar that finds and runs app actions.
#[derive(Default)]
pub struct CommandPalette {
    open: bool,
    query: String,
    selected: usize,
}

impl CommandPalette {
    pub fn open(&mut self) {
        *self = CommandPalette {
            open: true,
            ..CommandPalette::default()
        };
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Draws the field centred in the title bar and, while open, the actions below it. Returns the action to run.
    pub fn show(&mut self, ui: &mut egui::Ui, font: FontId, has_file: bool) -> Option<Shortcut> {
        let bar = ui.max_rect();
        let width = FIELD_WIDTH.min(bar.width() * 0.4);
        let field = egui::Rect::from_center_size(bar.center(), egui::vec2(width, FIELD_HEIGHT));
        if !self.open {
            let response = ui.interact(field, ui.scope_id().with("palette-field"), Sense::click());
            let fill = if response.hovered() { SELECTED } else { CARD };
            ui.painter().rect(
                field,
                6.0,
                fill,
                egui::Stroke::new(1.0, BORDER),
                egui::StrokeKind::Inside,
            );
            let text = field.shrink2(egui::vec2(10.0, 0.0));
            ui.painter().text(
                text.left_center(),
                egui::Align2::LEFT_CENTER,
                "Search actions",
                font.clone(),
                STATUS_COLOR,
            );
            ui.painter().text(
                text.right_center(),
                egui::Align2::RIGHT_CENTER,
                "⌘K",
                font.clone(),
                STATUS_COLOR,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.open();
            }
            return None;
        }

        let found = matching(&self.query, has_file);
        let (up, down, enter, escape) = ui.ctx().input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if escape {
            self.open = false;
            return None;
        }
        if down {
            self.selected = (self.selected + 1).min(found.len().saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        let mut chosen = enter.then_some(self.selected);

        let mut field_ui = ui.new_child(egui::UiBuilder::new().max_rect(field));
        let input = egui::Frame::NONE
            .fill(CARD)
            .stroke(egui::Stroke::new(1.0, ACCENT))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(&mut field_ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .font(font.clone())
                        .frame(egui::Frame::NONE)
                        .hint_text("Search actions")
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
        input.request_focus();
        if input.changed() {
            self.selected = 0;
        }

        let list = egui::Area::new(ui.scope_id().with("palette-list"))
            .order(egui::Order::Foreground)
            .fixed_pos(field.left_bottom() + egui::vec2(0.0, LIST_GAP))
            .show(ui.ctx(), |ui| {
                card_frame()
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(width - 12.0);
                        rows(ui, &found, self.selected, &font)
                    })
                    .inner
            });
        let pressed_outside = ui.ctx().input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .press_origin()
                    .is_some_and(|at| !field.contains(at) && !list.response.rect.contains(at))
        });
        if pressed_outside {
            self.open = false;
            return None;
        }
        chosen = chosen.or(list.inner);
        let action = found.get(chosen?).map(|(action, _)| action.shortcut)?;
        self.open = false;
        Some(action)
    }
}

fn rows(
    ui: &mut egui::Ui,
    found: &[(&Action, Range<usize>)],
    selected: usize,
    font: &FontId,
) -> Option<usize> {
    if found.is_empty() {
        ui.label(
            RichText::new("No matching actions")
                .font(font.clone())
                .color(STATUS_COLOR),
        );
        return None;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut clicked = None;
    for (index, (action, hit)) in found.iter().enumerate() {
        let fill = if index == selected {
            SELECTED
        } else {
            egui::Color32::TRANSPARENT
        };
        let margin = egui::Margin::symmetric(8, ROW_MARGIN + 1);
        let response = list_row(ui, fill, 4, margin, Sense::click(), |ui| {
            ui.horizontal(|ui| {
                ui.add(Label::new(highlighted(action.label, hit.clone(), font)).selectable(false));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(action.keys)
                            .font(font.clone())
                            .color(STATUS_COLOR),
                    );
                });
            });
        });
        if response.clicked() {
            clicked = Some(index);
        }
    }
    clicked
}

fn highlighted(label: &str, hit: Range<usize>, font: &FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (range, color) in [
        (0..hit.start, TEXT),
        (hit.clone(), ACCENT),
        (hit.end..label.len(), TEXT),
    ] {
        if !range.is_empty() {
            job.append(&label[range], 0.0, TextFormat::simple(font.clone(), color));
        }
    }
    job
}
