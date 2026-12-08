use eframe::egui::{self, Align, Color32, FontId, Layout, Painter, Pos2, Sense, Stroke, UiBuilder};

use crate::actions::tooltip;
use crate::changes::Totals;
use crate::input::routing::Shortcut;
use crate::render::file_tree::{ICON, paint_folder};
use crate::render::theme::{ACCENT, ERROR, SELECTED, STATUS_COLOR, TEXT};

/// Room for the window buttons macOS draws at the left of the bar, plus a gap.
const WINDOW_BUTTONS: f32 = 92.0;
const EDGE: f32 = 14.0;
const GAP: f32 = 6.0;
const BUTTON: f32 = 22.0;

#[derive(Clone, Copy)]
pub struct Panels {
    pub tree: bool,
    pub changes: bool,
    pub session: bool,
}

/// The new tab and explorer buttons on the left; the changed files button with its line counts and the session button on the right.
pub fn show(ui: &mut egui::Ui, open: Panels, totals: Totals, font: &FontId) -> Option<Shortcut> {
    let bar = ui.max_rect();
    let center = bar.center().y;
    let top = center - BUTTON / 2.0;
    let bottom = center + BUTTON / 2.0;
    let mut chosen = None;
    let fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
    let inset = if fullscreen { EDGE } else { WINDOW_BUTTONS };
    let left = egui::Rect::from_min_max(
        egui::pos2(bar.left() + inset, top),
        egui::pos2(bar.center().x, bottom),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(left)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            if icon_button(ui, Shortcut::NewTab, false, paint_plus) {
                chosen = Some(Shortcut::NewTab);
            }
            if icon_button(ui, Shortcut::ToggleTree, open.tree, paint_folder) {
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
            if icon_button(ui, Shortcut::ToggleSession, open.session, paint_pulse) {
                chosen = Some(Shortcut::ToggleSession);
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
    let (rect, response, color) = button(ui, BUTTON + text_width, active);
    let icon = egui::pos2(rect.left() + BUTTON / 2.0, rect.center().y);
    paint_changes(ui.painter(), icon, color);
    if let Some((added, removed)) = counts {
        let mut x = rect.left() + BUTTON + GAP;
        for galley in [added, removed] {
            let top = rect.center().y - galley.size().y / 2.0;
            let width = galley.size().x;
            ui.painter().galley(egui::pos2(x, top), galley, TEXT);
            x += width + GAP;
        }
    }
    clicked(response, Shortcut::ToggleChanges)
}

fn icon_button(
    ui: &mut egui::Ui,
    shortcut: Shortcut,
    active: bool,
    paint: fn(&Painter, Pos2, Color32),
) -> bool {
    let (rect, response, color) = button(ui, BUTTON, active);
    paint(ui.painter(), rect.center(), color);
    clicked(response, shortcut)
}

/// Allocates a button of the bar's height with its hover fill, and the colour its icon takes.
fn button(ui: &mut egui::Ui, width: f32, active: bool) -> (egui::Rect, egui::Response, Color32) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, BUTTON), Sense::click());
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
    (rect, response, color)
}

fn clicked(response: egui::Response, shortcut: Shortcut) -> bool {
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip(shortcut))
        .clicked()
}

fn paint_changes(painter: &Painter, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let half = ICON * 0.35;
    let plus = center - egui::vec2(0.0, ICON * 0.2);
    painter.hline(plus.x - half..=plus.x + half, plus.y, stroke);
    painter.vline(plus.x, plus.y - half..=plus.y + half, stroke);
    let minus = center.y + ICON * 0.45;
    painter.hline(center.x - half..=center.x + half, minus, stroke);
}

fn paint_pulse(painter: &Painter, center: Pos2, color: Color32) {
    let half = ICON / 2.0;
    let points = [
        (-1.0, 0.0),
        (-0.4, 0.0),
        (-0.15, -0.8),
        (0.15, 0.8),
        (0.4, 0.0),
        (1.0, 0.0),
    ]
    .map(|(x, y)| center + egui::vec2(x * half, y * half));
    painter.line(points.to_vec(), Stroke::new(1.5, color));
}

fn paint_plus(painter: &Painter, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let half = ICON / 2.0;
    painter.hline(center.x - half..=center.x + half, center.y, stroke);
    painter.vline(center.x, center.y - half..=center.y + half, stroke);
}
