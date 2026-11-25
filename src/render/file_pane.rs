use eframe::egui::text_edit::TextEditOutput;
use eframe::egui::{
    self, Align, Align2, Button, EventFilter, FontId, Layout, Margin, ScrollArea, Sense, TextEdit,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::editor::open_file::{Notice, OpenFile, ViewMode, is_markdown};
use crate::layout::TabId;
use crate::render::theme::{ERROR, STATUS_COLOR, TEXT};

const HOLD_FOCUS: EventFilter = EventFilter {
    tab: true,
    horizontal_arrows: true,
    vertical_arrows: true,
    escape: true,
};
const GUTTER_GAP: f32 = 12.0;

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
            let lines = file.text.matches('\n').count() + 1;
            let digit = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
            let gutter = lines.to_string().len() as f32 * digit + GUTTER_GAP;
            ScrollArea::vertical()
                .id_salt((id, "markdown"))
                .show(ui, |ui| {
                    let output = TextEdit::multiline(&mut file.text)
                        .id(id)
                        .interactive(editable)
                        .font(font.clone())
                        .layouter(&mut layouter)
                        .event_filter(HOLD_FOCUS)
                        .margin(Margin {
                            left: gutter as i8,
                            ..Margin::symmetric(4, 2)
                        })
                        .desired_width(f32::INFINITY)
                        .show(ui);
                    line_numbers(ui, &output, font.clone());
                    output.response.response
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

fn line_numbers(ui: &egui::Ui, output: &TextEditOutput, font: FontId) {
    let rows = &output.galley.rows;
    let line_of = |row: usize| {
        let above = rows[..row].iter().filter(|row| row.ends_with_newline);
        above.count() + 1
    };
    let current = output
        .cursor_range
        .map(|range| line_of(output.galley.layout_from_cursor(range.primary).row));
    let visible = ui.clip_rect().y_range();
    let right = output.galley_pos.x - GUTTER_GAP;
    let mut line = 0;
    for (index, row) in rows.iter().enumerate() {
        if index > 0 && !rows[index - 1].ends_with_newline {
            continue;
        }
        line += 1;
        let top = output.galley_pos.y + row.pos.y;
        if !visible.intersects((top..=top + row.row.size.y).into()) {
            continue;
        }
        let color = if current == Some(line) {
            TEXT
        } else {
            STATUS_COLOR
        };
        ui.painter().text(
            egui::pos2(right, top),
            Align2::RIGHT_TOP,
            line,
            font.clone(),
            color,
        );
    }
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
