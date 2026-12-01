use eframe::egui::{self, Align, FontId, Layout, Sense, UiBuilder};

use crate::changes::Totals;
use crate::input::routing::Shortcut;
use crate::render::file_tree::paint_folder;
use crate::render::sidebar::{HEADER_BUTTON, header_button, paint_changes, paint_plus};
use crate::render::theme::{ACCENT, ERROR, SELECTED, STATUS_COLOR, TEXT};

/// Room for the window buttons macOS draws at the left of the bar, plus a gap.
const WINDOW_BUTTONS: f32 = 92.0;
/// Where macOS centres its window buttons, which it places on its own whatever the bar's height.
const WINDOW_BUTTONS_CENTER: f32 = 15.0;
const EDGE: f32 = 14.0;
const GAP: f32 = 6.0;

#[derive(Clone, Copy)]
pub struct Panels {
    pub tree: bool,
    pub changes: bool,
}

/// The new tab and explorer buttons on the left, the changed files button with its line counts on the right.
pub fn show(ui: &mut egui::Ui, open: Panels, totals: Totals, font: &FontId) -> Option<Shortcut> {
    let bar = ui.max_rect();
    let center = bar.top() + WINDOW_BUTTONS_CENTER;
    let top = center - HEADER_BUTTON / 2.0;
    let bottom = center + HEADER_BUTTON / 2.0;
    let mut chosen = None;
    let left = egui::Rect::from_min_max(
        egui::pos2(bar.left() + WINDOW_BUTTONS, top),
        egui::pos2(bar.center().x, bottom),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(left)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            if header_button(ui, "New tab (Cmd+T)", false, paint_plus) {
                chosen = Some(Shortcut::NewTab);
            }
            if header_button(ui, "Toggle file explorer (Cmd+E)", open.tree, paint_folder) {
                chosen = Some(Shortcut::ToggleTree);
            }
        },
    );
    let right = egui::Rect::from_min_max(
        egui::pos2(bar.center().x, top),
        egui::pos2(bar.right() - EDGE, bottom),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(right)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            if changes_button(ui, open.changes, totals, font) {
                chosen = Some(Shortcut::ToggleChanges);
            }
        },
    );
    chosen
}

/// The icon and the counts are one button, so clicking either opens the panel.
fn changes_button(ui: &mut egui::Ui, active: bool, totals: Totals, font: &FontId) -> bool {
    let counts = (totals.added + totals.removed > 0).then(|| {
        let added = ui
            .painter()
            .layout_no_wrap(format!("+{}", totals.added), font.clone(), ACCENT);
        let removed =
            ui.painter()
                .layout_no_wrap(format!("-{}", totals.removed), font.clone(), ERROR);
        (added, removed)
    });
    let text_width = counts.as_ref().map_or(0.0, |(added, removed)| {
        GAP + added.size().x + GAP + removed.size().x + GAP
    });
    let size = egui::vec2(HEADER_BUTTON + text_width, HEADER_BUTTON);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if active || response.hovered() {
        ui.painter().rect_filled(rect, 4.0, SELECTED);
    }
    let color = if active {
        ACCENT
    } else if response.hovered() {
        TEXT
    } else {
        STATUS_COLOR
    };
    let icon = egui::pos2(rect.left() + HEADER_BUTTON / 2.0, rect.center().y);
    paint_changes(ui.painter(), icon, color);
    if let Some((added, removed)) = counts {
        let mut x = rect.left() + HEADER_BUTTON + GAP;
        for galley in [added, removed] {
            let top = rect.center().y - galley.size().y / 2.0;
            let width = galley.size().x;
            ui.painter().galley(egui::pos2(x, top), galley, TEXT);
            x += width + GAP;
        }
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Toggle changed files (Cmd+Shift+E)")
        .clicked()
}
