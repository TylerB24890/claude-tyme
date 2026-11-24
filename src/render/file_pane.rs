use eframe::egui::{self, Align, EventFilter, FontId, Layout, ScrollArea, Sense, TextEdit};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::editor::open_file::{OpenFile, ViewMode};

const HOLD_FOCUS: EventFilter = EventFilter {
    tab: true,
    horizontal_arrows: true,
    vertical_arrows: true,
    escape: true,
};

pub enum PaneAction {
    None,
    Overwrite,
    Cancel,
    MergeWithClaude,
}

/// The editor and the preview share one id, so the pane keeps focus when the mode switches.
pub fn show(
    ui: &mut egui::Ui,
    file: &mut OpenFile,
    cache: &mut CommonMarkCache,
    font: FontId,
    focused: bool,
) -> PaneAction {
    let id = egui::Id::unique(("file-pane", &file.path));
    ui.horizontal(|ui| {
        let dot = if file.dirty() { " ●" } else { "" };
        ui.label(format!("{}{dot}", file.label));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.selectable_value(&mut file.mode, ViewMode::Markdown, "Markdown");
            ui.selectable_value(&mut file.mode, ViewMode::Preview, "Preview");
        });
    });
    ui.separator();
    let response = match file.mode {
        ViewMode::Preview => {
            let rect = ui.available_rect_before_wrap();
            ScrollArea::vertical().show(ui, |ui| {
                CommonMarkViewer::new().show(ui, cache, &file.text);
            });
            ui.interact(rect, id, Sense::focusable_noninteractive())
        }
        ViewMode::Markdown => {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut file.text)
                            .id(id)
                            .font(font)
                            .event_filter(HOLD_FOCUS)
                            .desired_width(f32::INFINITY),
                    )
                })
                .inner
        }
    };
    if !focused {
        response.surrender_focus();
    } else if response.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, HOLD_FOCUS));
    } else {
        response.request_focus();
    }
    PaneAction::None
}
