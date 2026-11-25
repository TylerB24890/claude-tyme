use eframe::egui::epaint::text::PlacedRow;
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditOutput;
use eframe::egui::{
    self, Align, Align2, Button, EventFilter, FontId, Label, Layout, Margin, RichText, ScrollArea,
    Sense, Stroke, TextEdit,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::editor::assist;
use crate::editor::diagnostics::{self, Diagnostic, Severity};
use crate::editor::open_file::{Notice, OpenFile, ViewMode, is_markdown};
use crate::layout::TabId;
use crate::render::theme::{ERROR, STATUS_COLOR, TEXT, WARNING};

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
    FixWithClaude,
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
    let mut fix = false;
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
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                fix = problems_strip(ui, id, &file.diagnostics);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    editor(ui, id, file, font)
                })
                .inner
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
    if close {
        PaneAction::Close
    } else if fix {
        PaneAction::FixWithClaude
    } else {
        action
    }
}

fn editor(ui: &mut egui::Ui, id: egui::Id, file: &mut OpenFile, font: FontId) -> egui::Response {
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
    let gutter_width = lines.to_string().len() as f32 * digit + GUTTER_GAP;
    let jump: Option<(usize, usize)> = ui.data_mut(|data| data.remove_temp(jump_id(id)));
    let jump =
        jump.map(|(line, column)| CCursor::new(diagnostics::char_index(&file.text, line, column)));
    if let Some(cursor) = jump {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
        TextEdit::store_state(ui.ctx(), id, state);
    }
    if editable && ui.memory(|memory| memory.has_focus(id)) {
        indent_new_lines(ui, id, &file.text);
    }
    let revision = file.revision;
    let response = ScrollArea::vertical()
        .id_salt((id, "markdown"))
        .show(ui, |ui| {
            let output = TextEdit::multiline(&mut file.text)
                .id(id)
                .interactive(editable)
                .font(font.clone())
                .layouter(&mut layouter)
                .event_filter(HOLD_FOCUS)
                .margin(Margin {
                    left: gutter_width as i8,
                    ..Margin::symmetric(4, 2)
                })
                .desired_width(f32::INFINITY)
                .show(ui);
            if let Some(cursor) = jump {
                let rect = output.galley.pos_from_cursor(cursor);
                ui.scroll_to_rect(
                    rect.translate(output.galley_pos.to_vec2()),
                    Some(Align::Center),
                );
            }
            bracket_marks(ui, id, &output, revision, digit);
            if let Some(line) = gutter(ui, id, &output, font.clone(), &file.diagnostics) {
                ui.data_mut(|data| data.insert_temp(cursor_line_id(id), line));
            }
            output.response.response
        })
        .inner;
    if response.changed() {
        file.touch();
        ui.ctx().request_repaint();
    }
    if let Some(edit) = file.highlight.take_edit() {
        diagnostics::shift(&mut file.diagnostics, edit.at, edit.removed, edit.added);
    }
    response
}

/// Turns a plain Enter into text the editor inserts, since the editor's own Enter adds a bare newline.
fn indent_new_lines(ui: &egui::Ui, id: egui::Id, text: &str) {
    let cursor = TextEdit::load_state(ui.ctx(), id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.as_sorted_char_range().start.0);
    let Some(cursor) = cursor else {
        return;
    };
    ui.input_mut(|input| {
        for event in &mut input.events {
            let enter = matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none()
            );
            if enter {
                *event = egui::Event::Text(assist::newline(text, cursor));
            }
        }
    });
}

/// Outlines the bracket beside the cursor and its partner. The search is redone only when the text or the cursor changes.
fn bracket_marks(ui: &egui::Ui, id: egui::Id, output: &TextEditOutput, revision: u64, width: f32) {
    let Some(range) = output.cursor_range.filter(CCursorRange::is_empty) else {
        return;
    };
    let cursor = range.primary.index.0;
    let cache = id.with("brackets");
    type Found = (u64, usize, Option<(usize, usize)>);
    let known: Option<Found> = ui.data(|data| data.get_temp(cache));
    let pair = match known {
        Some((at_revision, at_cursor, pair)) if (at_revision, at_cursor) == (revision, cursor) => {
            pair
        }
        _ => {
            let pair = assist::matching_bracket(output.galley.text(), cursor);
            ui.data_mut(|data| data.insert_temp(cache, (revision, cursor, pair)));
            pair
        }
    };
    let Some((open, close)) = pair else {
        return;
    };
    for index in [open, close] {
        let corner = output.galley.pos_from_cursor(CCursor::new(index));
        let rect = egui::Rect::from_min_size(corner.min, egui::vec2(width, corner.height()));
        ui.painter().rect_stroke(
            rect.translate(output.galley_pos.to_vec2()),
            2,
            Stroke::new(1.0, STATUS_COLOR),
            egui::StrokeKind::Inside,
        );
    }
}

fn jump_id(id: egui::Id) -> egui::Id {
    id.with("jump")
}

fn cursor_line_id(id: egui::Id) -> egui::Id {
    id.with("cursor-line")
}

/// Shows the problem on the cursor's line, which the editor recorded last frame. Returns true when the fix button was clicked.
fn problems_strip(ui: &mut egui::Ui, id: egui::Id, all: &[Diagnostic]) -> bool {
    if all.is_empty() {
        return false;
    }
    let cursor_line: Option<usize> = ui.data(|data| data.get_temp(cursor_line_id(id)));
    let count = |severity| {
        all.iter()
            .filter(|diagnostic| diagnostic.severity == severity)
            .count()
    };
    let fix = ui
        .horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let fix = ui
                    .button("Fix with Claude")
                    .on_hover_text(
                        "Puts a prompt in Claude's input box, or copies it when Claude isn't waiting.",
                    )
                    .clicked();
                if ui.button("Next").clicked()
                    && let Some(next) = diagnostics::next_after(all, cursor_line)
                {
                    let column = next.columns.as_ref().map_or(0, |columns| columns.start);
                    ui.data_mut(|data| data.insert_temp(jump_id(id), (next.line, column)));
                    ui.ctx().request_repaint();
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    for (severity, color) in [(Severity::Error, ERROR), (Severity::Warning, WARNING)]
                    {
                        let count = count(severity);
                        if count > 0 {
                            ui.colored_label(color, format!("● {count}"));
                        }
                    }
                    let here = cursor_line.and_then(|line| diagnostics::on_line(all, line).first());
                    if let Some(diagnostic) = here {
                        let text = format!("{} [{}]", diagnostic.message, diagnostic.source);
                        ui.add(Label::new(RichText::new(text).color(STATUS_COLOR)).truncate());
                    }
                });
                fix
            })
            .inner
        })
        .inner;
    ui.separator();
    fix
}

/// Returns the cursor's line, counted from zero.
fn gutter(
    ui: &egui::Ui,
    id: egui::Id,
    output: &TextEditOutput,
    font: FontId,
    all: &[Diagnostic],
) -> Option<usize> {
    let rows = &output.galley.rows;
    let line_of = |row: usize| {
        let above = rows[..row].iter().filter(|row| row.ends_with_newline);
        above.count()
    };
    let current = output
        .cursor_range
        .map(|range| line_of(output.galley.layout_from_cursor(range.primary).row));
    let visible = ui.clip_rect().y_range();
    let left = output.response.response.rect.left();
    let (mut line, mut start) = (0, 0);
    while start < rows.len() {
        let wrapped = rows[start..].iter().position(|row| row.ends_with_newline);
        let end = wrapped.map_or(rows.len(), |last| start + last + 1);
        let top = output.galley_pos.y + rows[start].pos.y;
        let bottom = output.galley_pos.y + rows[end - 1].pos.y + rows[end - 1].size.y;
        if visible.intersects((top..=bottom).into()) {
            let found = diagnostics::on_line(all, line);
            let color = match diagnostics::worst(found) {
                Some(severity) => severity_color(severity),
                None if current == Some(line) => TEXT,
                None => STATUS_COLOR,
            };
            let number = egui::pos2(output.galley_pos.x - GUTTER_GAP, top);
            ui.painter()
                .text(number, Align2::RIGHT_TOP, line + 1, font.clone(), color);
            for diagnostic in found {
                underline(ui, output, &rows[start..end], diagnostic);
            }
            if !found.is_empty() {
                let cell = egui::Rect::from_min_max(
                    egui::pos2(left, top),
                    egui::pos2(output.galley_pos.x, top + rows[start].size.y),
                );
                let messages: Vec<&str> = found.iter().map(|d| d.message.as_str()).collect();
                ui.interact(cell, id.with(("problems", line)), Sense::hover())
                    .on_hover_text(messages.join("\n"));
            }
        }
        line += 1;
        start = end;
    }
    current
}

fn underline(ui: &egui::Ui, output: &TextEditOutput, rows: &[PlacedRow], diagnostic: &Diagnostic) {
    let stroke = Stroke::new(1.0, severity_color(diagnostic.severity));
    let mut unit = 0;
    for row in rows {
        let mut span: Option<(f32, f32)> = None;
        let mut leading = true;
        for glyph in &row.glyphs {
            leading &= glyph.chr.is_whitespace();
            let marked = match &diagnostic.columns {
                Some(columns) => columns.contains(&unit),
                None => !leading,
            };
            unit += glyph.chr.len_utf16();
            if marked {
                let right = glyph.pos.x + glyph.advance_width;
                span = Some((span.map_or(glyph.pos.x, |(left, _)| left), right));
            }
        }
        if let Some((left, right)) = span {
            let origin = output.galley_pos + row.pos.to_vec2();
            let y = origin.y + row.size.y - 1.0;
            ui.painter()
                .hline(origin.x + left..=origin.x + right, y, stroke);
        }
    }
}

fn severity_color(severity: Severity) -> egui::Color32 {
    match severity {
        Severity::Error => ERROR,
        Severity::Warning => WARNING,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use eframe::egui::{Context, Pos2, RawInput, Rect};

    fn frame(ctx: &Context, file: &mut OpenFile) {
        frame_with(ctx, file, Vec::new());
    }

    fn frame_with(ctx: &Context, file: &mut OpenFile, events: Vec<egui::Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 300.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut cache = None;
        let mut output = ctx.run_ui(input, |ui| {
            let cache = cache.get_or_insert_with(CommonMarkCache::default);
            show(ui, TabId(1), file, cache, FontId::monospace(13.0), true);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn the_editor_draws_problems_and_jumps_to_them() {
        let dir = fixture("file-pane-problems");
        let path = dir.join("a.ts");
        std::fs::write(&path, "const a = 1\n".repeat(200)).unwrap();
        let mut file = OpenFile::open(path, "a.ts".into()).unwrap();
        for (line, columns) in [
            (0, None),
            (150, Some(6..7)),
            (150, Some(0..usize::MAX)),
            (999, None),
        ] {
            file.diagnostics.push(Diagnostic {
                source: "eslint",
                severity: Severity::Error,
                line,
                columns,
                message: "problem".into(),
            });
        }
        let ctx = Context::default();
        frame(&ctx, &mut file);
        let id = egui::Id::unique(("file-pane", 1u64, &file.path));
        ctx.data_mut(|data| data.insert_temp(jump_id(id), (150usize, 6usize)));
        frame(&ctx, &mut file);
        frame(&ctx, &mut file);
        let line: Option<usize> = ctx.data(|data| data.get_temp(cursor_line_id(id)));
        assert_eq!(line, Some(150));
    }

    #[test]
    fn enter_keeps_the_indentation_and_brackets_are_matched() {
        let dir = fixture("file-pane-indent");
        let path = dir.join("a.js");
        std::fs::write(&path, "if (x) {\n\ta();\n}").unwrap();
        let mut file = OpenFile::open(path, "a.js".into()).unwrap();
        let ctx = Context::default();
        let id = egui::Id::unique(("file-pane", 1u64, &file.path));
        frame(&ctx, &mut file);
        ctx.data_mut(|data| data.insert_temp(jump_id(id), (0usize, 8usize)));
        frame(&ctx, &mut file);
        frame(&ctx, &mut file);
        type Found = (u64, usize, Option<(usize, usize)>);
        let found: Option<Found> = ctx.data(|data| data.get_temp(id.with("brackets")));
        assert_eq!(found.unwrap().2, Some((7, 15)));
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame_with(&ctx, &mut file, vec![enter]);
        assert_eq!(file.text, "if (x) {\n\t\n\ta();\n}");
        assert_eq!(file.revision, 1);
    }
}
