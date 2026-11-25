use eframe::egui::{self, Align, Button, EventFilter, FontId, Layout, ScrollArea, Sense, TextEdit};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::editor::open_file::{Notice, OpenFile, ViewMode, is_markdown};
use crate::layout::TabId;
use crate::render::theme::ERROR;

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
    Close,
}

/// The editor and the preview share one id, so the pane keeps focus when the mode switches.
pub fn show(
    ui: &mut egui::Ui,
    tab: TabId,
    file: &mut OpenFile,
    cache: &mut CommonMarkCache,
    font: FontId,
    focused: bool,
) -> PaneAction {
    let id = egui::Id::unique(("file-pane", tab.0, &file.path));
    let close = ui
        .horizontal(|ui| {
            let dot = if file.dirty() { " ●" } else { "" };
            ui.label(format!("{}{dot}", file.label));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close = ui.add(Button::new("×").frame(false)).clicked();
                if is_markdown(&file.path) {
                    ui.selectable_value(&mut file.mode, ViewMode::Markdown, "Markdown");
                    ui.selectable_value(&mut file.mode, ViewMode::Preview, "Preview");
                }
                close
            })
            .inner
        })
        .inner;
    ui.separator();
    let action = notice_bar(ui, &file.notice);
    let response = match file.mode {
        ViewMode::Preview => {
            let rect = ui.available_rect_before_wrap();
            ScrollArea::vertical()
                .id_salt((id, "preview"))
                .show(ui, |ui| {
                    CommonMarkViewer::new().show(ui, cache, &file.text);
                });
            ui.interact(rect, id, Sense::focusable_noninteractive())
        }
        ViewMode::Markdown => {
            let editable = file.notice != Notice::Merging;
            let highlight = &mut file.highlight;
            let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
                let job = highlight.layout(buffer.as_str(), font.clone(), wrap_width);
                if highlight.pending() {
                    ui.ctx().request_repaint();
                }
                ui.fonts_mut(|f| f.layout_job(job))
            };
            ScrollArea::vertical()
                .id_salt((id, "markdown"))
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut file.text)
                            .id(id)
                            .interactive(editable)
                            .font(font.clone())
                            .layouter(&mut layouter)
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
    if close { PaneAction::Close } else { action }
}

fn notice_bar(ui: &mut egui::Ui, notice: &Notice) -> PaneAction {
    let mut action = PaneAction::None;
    match notice {
        Notice::None => return action,
        Notice::ChangedOnDisk => {
            ui.label("Changed on disk, will merge on save.");
        }
        Notice::Deleted => {
            ui.label("Deleted on disk. Cmd+S writes it back.");
        }
        Notice::Conflict => {
            ui.horizontal(|ui| {
                ui.label("Both you and the disk changed the same lines.");
                if ui.button("Merge with Claude").clicked() {
                    action = PaneAction::MergeWithClaude;
                }
                if ui.button("Overwrite with mine").clicked() {
                    action = PaneAction::Overwrite;
                }
                if ui.button("Cancel").clicked() {
                    action = PaneAction::Cancel;
                }
            });
        }
        Notice::MergeFailed(reason) => {
            ui.colored_label(ERROR, reason);
        }
        Notice::Merging => {
            ui.label("Claude is merging…");
        }
    }
    ui.separator();
    action
}
