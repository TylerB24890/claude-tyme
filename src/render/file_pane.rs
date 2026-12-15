use eframe::egui::{
    self, Align, Button, EventFilter, FontId, Key, Label, Layout, RichText, ScrollArea, Sense,
    TextEdit,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::editor::diagnostics::{self, Diagnostic, Severity};
use crate::editor::document::{Selection, char_index};
use crate::editor::open_file::{Notice, OpenFile, ViewMode, is_markdown};
use crate::layout::TabId;
use crate::render::editor_view::{self, comment_field_id, find_field_id};
use crate::render::theme::{ERROR, STATUS_COLOR, WARNING};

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
    FixWithClaude,
    Review,
    /// Answers whether the project's own tools may run.
    Trust(bool),
    Close,
    TogglePopOut,
}

/// What the header row shows besides the file's name.
pub struct Header {
    pub comments: usize,
    pub popped_out: bool,
}

/// The editor and the preview share one id, so the pane keeps focus when the mode switches.
pub fn show(
    ui: &mut egui::Ui,
    tab: TabId,
    file: &mut OpenFile,
    cache: &mut CommonMarkCache,
    font: FontId,
    focused: bool,
    header: Header,
) -> PaneAction {
    let id = egui::Id::unique(("file-pane", tab.0, &file.path, file.diff.is_some()));
    let mut review = false;
    let mut pop_out = false;
    let close = ui
        .horizontal(|ui| {
            let dot = if file.dirty() { " ●" } else { "" };
            let read_only = if file.diff.is_some() {
                " (read-only)"
            } else {
                ""
            };
            ui.label(format!("{}{read_only}{dot}", file.label));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close = ui.add(Button::new("×").frame(false)).clicked();
                let (label, hover) = if header.popped_out {
                    ("Dock", "Put the editor back in the main window")
                } else {
                    ("Pop Out", "Open the editor in its own window")
                };
                pop_out = ui.button(label).on_hover_text(hover).clicked();
                let comments = header.comments;
                if comments > 0 {
                    let plural = if comments == 1 { "" } else { "s" };
                    review = ui
                        .button(format!("Review {comments} comment{plural}"))
                        .clicked();
                }
                if is_markdown(&file.path) && file.diff.is_none() {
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
    let mut finding = false;
    let response = match file.mode {
        ViewMode::Preview => {
            let rect = ui.available_rect_before_wrap();
            ScrollArea::vertical()
                .id_salt((id, "preview"))
                .show(ui, |ui| {
                    CommonMarkViewer::new().show(ui, cache, file.text());
                });
            ui.interact(rect, id, Sense::focusable_noninteractive())
        }
        ViewMode::Markdown if file.diff.is_some() => editor_view::show(ui, id, file, font, false),
        ViewMode::Markdown => {
            finding = find_bar(ui, id, file);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                fix = problems_strip(ui, file);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    let editable = file.notice != Notice::Merging;
                    editor_view::show(ui, id, file, font, editable)
                })
                .inner
            })
            .inner
        }
    };
    let commenting = comment_field_id(id);
    if !focused {
        response.surrender_focus();
        ui.memory_mut(|m| m.surrender_focus(commenting));
    } else if response.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, HOLD_FOCUS));
    } else if !finding && file.renaming.is_none() && !ui.memory(|m| m.has_focus(commenting)) {
        response.request_focus();
    }
    if close {
        PaneAction::Close
    } else if pop_out {
        PaneAction::TogglePopOut
    } else if review {
        PaneAction::Review
    } else if fix {
        PaneAction::FixWithClaude
    } else {
        action
    }
}

/// Returns true while the find field has the keyboard, so the pane doesn't hand focus back to the editor.
fn find_bar(ui: &mut egui::Ui, id: egui::Id, file: &mut OpenFile) -> bool {
    let Some(find) = &mut file.find else {
        return false;
    };
    let field_id = find_field_id(id);
    let mut close = false;
    let mut step = None;
    let mut retyped = false;
    let focused = ui
        .horizontal(|ui| {
            ui.label("Find");
            let field = ui.add(
                TextEdit::singleline(&mut find.query)
                    .id(field_id)
                    .desired_width(220.0),
            );
            let wanted = ui.data_mut(|data| data.remove_temp::<()>(field_id));
            if wanted.is_some() {
                field.request_focus();
            }
            if field.changed() {
                retyped = true;
                step = Some(true);
            }
            let (enter, shift, escape) = ui.input(|input| {
                (
                    input.key_pressed(Key::Enter),
                    input.modifiers.shift,
                    input.key_pressed(Key::Escape),
                )
            });
            if field.lost_focus() && enter {
                step = Some(!shift);
                field.request_focus();
            }
            let again = ui.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key: Key::G,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command => Some(!modifiers.shift),
                    _ => None,
                })
            });
            if field.has_focus() {
                step = again.or(step);
            }
            close = field.lost_focus() && escape;
            let count = find.matches().len();
            let matches = if count == 1 { "match" } else { "matches" };
            ui.colored_label(STATUS_COLOR, format!("{count} {matches}"));
            if ui.small_button("‹").clicked() {
                step = Some(false);
            }
            if ui.small_button("›").clicked() {
                step = Some(true);
            }
            close |= ui.small_button("×").clicked();
            field.has_focus()
        })
        .inner;
    ui.separator();
    if let Some(forward) = step {
        if retyped {
            let start = file.doc.primary().range().start;
            file.doc.set_selections(vec![Selection::caret(start)]);
        }
        file.step_find(forward);
    }
    if close {
        file.find = None;
        return false;
    }
    focused
}

/// Shows the problem on the cursor's line. Returns true when the fix button was clicked.
fn problems_strip(ui: &mut egui::Ui, file: &mut OpenFile) -> bool {
    if file.diagnostics.is_empty() {
        return false;
    }
    let all: &[Diagnostic] = &file.diagnostics;
    let rope = file.doc.rope();
    let cursor_line = rope.char_to_line(file.doc.primary().head);
    let count = |severity| {
        all.iter()
            .filter(|diagnostic| diagnostic.severity == severity)
            .count()
    };
    let mut jump = None;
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
                    && let Some(next) = diagnostics::next_after(all, Some(cursor_line))
                {
                    let column = next.columns.as_ref().map_or(0, |columns| columns.start);
                    jump = Some(char_index(rope, next.line, column));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    for (severity, color) in
                        [(Severity::Error, ERROR), (Severity::Warning, WARNING)]
                    {
                        let count = count(severity);
                        if count > 0 {
                            ui.colored_label(color, format!("● {count}"));
                        }
                    }
                    if let Some(diagnostic) = diagnostics::on_line(all, cursor_line).first() {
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
    if let Some(at) = jump {
        file.doc.set_selections(vec![Selection::caret(at)]);
        file.reveal = true;
    }
    fix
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
        Notice::Error(reason) => {
            ui.colored_label(ERROR, reason);
        }
        Notice::Merging => {
            ui.label("Claude is merging…");
        }
        Notice::Untrusted(project) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "{} has its own lint and format tools. Running them runs the project's code.",
                    project.display()
                ));
                if ui.button("Trust Project").clicked() {
                    action = PaneAction::Trust(true);
                }
                if ui.button("Not Now").clicked() {
                    action = PaneAction::Trust(false);
                }
            });
        }
    }
    ui.separator();
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Fixture, fixture, open_file};
    use eframe::egui::{Context, Modifiers, Pos2, RawInput, Rect};

    fn frame(ctx: &Context, file: &mut OpenFile, events: Vec<egui::Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 300.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut cache = None;
        let mut output = ctx.run_ui(input, |ui| {
            let cache = cache.get_or_insert_with(CommonMarkCache::default);
            show(
                ui,
                TabId(1),
                file,
                cache,
                FontId::monospace(13.0),
                true,
                Header {
                    comments: 0,
                    popped_out: false,
                },
            );
        });
        output.textures_delta.clear();
    }

    fn press(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn open(text: &str) -> (Fixture, OpenFile) {
        let dir = fixture();
        let file = open_file(&dir, "a.js", text);
        (dir, file)
    }

    #[test]
    fn typing_and_keys_edit_the_file() {
        let (_dir, mut file) = open("if (x) {\n\ta();\n}");
        let ctx = Context::default();
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        file.doc.set_selections(vec![Selection::caret(8)]);
        frame(&ctx, &mut file, vec![press(Key::Enter, Modifiers::NONE)]);
        frame(&ctx, &mut file, vec![egui::Event::Text("b();".into())]);
        assert_eq!(file.text(), "if (x) {\n\tb();\n\ta();\n}");
        frame(&ctx, &mut file, vec![press(Key::Z, Modifiers::COMMAND)]);
        frame(&ctx, &mut file, vec![press(Key::Z, Modifiers::COMMAND)]);
        assert_eq!(file.text(), "if (x) {\n\ta();\n}");
        assert!(!file.dirty());
    }

    #[test]
    fn problems_on_any_line_draw_without_panicking() {
        let (_dir, mut file) = open(&"const a = 1\n".repeat(200));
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
        frame(&ctx, &mut file, Vec::new());
        file.doc
            .set_selections(vec![Selection::caret(12 * 150 + 6)]);
        file.reveal = true;
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        assert!(!file.reveal);
    }

    #[test]
    fn find_selects_matches_in_turn() {
        let (_dir, mut file) = open("foo bar\nfoo baz\n");
        let ctx = Context::default();
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, vec![press(Key::F, Modifiers::COMMAND)]);
        frame(&ctx, &mut file, Vec::new());
        file.find.as_mut().unwrap().query = "foo".into();
        frame(&ctx, &mut file, vec![press(Key::G, Modifiers::COMMAND)]);
        assert_eq!(file.doc.primary().range(), 0..3);
        frame(&ctx, &mut file, vec![press(Key::G, Modifiers::COMMAND)]);
        assert_eq!(file.doc.primary().range(), 8..11);
        let back = Modifiers::COMMAND | Modifiers::SHIFT;
        frame(&ctx, &mut file, vec![press(Key::G, back)]);
        assert_eq!(file.doc.primary().range(), 0..3);
    }

    #[test]
    fn completions_open_narrow_and_insert() {
        use crate::language_servers::protocol::Completion;
        use crate::language_servers::{Answer, Ask};
        let (_dir, mut file) = open("wp\n");
        file.triggers = Some(vec!['.']);
        let ctx = Context::default();
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        file.doc.set_selections(vec![Selection::caret(2)]);
        frame(&ctx, &mut file, vec![egui::Event::Text(".".into())]);
        assert_eq!(file.ask.take(), Some(Ask::Completion(3)));
        let item = |label: &str| Completion {
            label: label.into(),
            detail: "detail".into(),
            insert: label.into(),
        };
        file.answer = Some(Answer::Completion {
            at: 3,
            items: vec![item("addAction"), item("getPost"), item("getPosts")],
        });
        frame(&ctx, &mut file, vec![egui::Event::Text("g".into())]);
        assert!(file.suggestions.is_some());
        assert_eq!(file.ask, None);
        frame(
            &ctx,
            &mut file,
            vec![press(Key::ArrowDown, Modifiers::NONE)],
        );
        frame(&ctx, &mut file, vec![press(Key::Enter, Modifiers::NONE)]);
        assert_eq!(file.text(), "wp.getPosts\n");
        assert!(file.suggestions.is_none());

        frame(&ctx, &mut file, vec![press(Key::F12, Modifiers::NONE)]);
        assert_eq!(file.ask.take(), Some(Ask::Definition(11)));
        file.answer = Some(Answer::Definition(vec![
            crate::language_servers::protocol::Location {
                path: file.path.clone(),
                line: 0,
                column: 1,
            },
        ]));
        frame(&ctx, &mut file, Vec::new());
        assert_eq!(file.doc.primary().head, 1);
    }

    #[test]
    fn rename_asks_the_server_with_the_typed_name() {
        use crate::language_servers::Ask;
        let (_dir, mut file) = open("const total = 1;\n");
        let ctx = Context::default();
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        file.doc.set_selections(vec![Selection::caret(8)]);
        frame(&ctx, &mut file, vec![press(Key::F2, Modifiers::NONE)]);
        assert_eq!(file.renaming.as_deref(), Some("total"));
        frame(&ctx, &mut file, Vec::new());
        file.renaming = Some("sum".into());
        frame(&ctx, &mut file, vec![press(Key::Enter, Modifiers::NONE)]);
        assert_eq!(file.ask.take(), Some(Ask::Rename(8, "sum".into())));
        assert_eq!(file.renaming, None);
        assert_eq!(file.text(), "const total = 1;\n");

        frame(
            &ctx,
            &mut file,
            vec![press(Key::Period, Modifiers::COMMAND)],
        );
        assert_eq!(file.ask.take(), Some(Ask::Actions(0, 16)));
    }

    #[test]
    fn long_lines_wrap_and_the_cursor_moves_by_screen_rows() {
        let long = "word ".repeat(60);
        let (_dir, mut file) = open(&format!("{long}\nshort\n"));
        let ctx = Context::default();
        for _ in 0..3 {
            frame(&ctx, &mut file, Vec::new());
        }
        let tops = file.wrap.tops(&[]);
        let rows = tops[1] as usize;
        assert!(
            rows >= 3,
            "a 300-character line fits a 600-point pane in {rows} rows"
        );
        assert_eq!(tops[2] - tops[1], 1);

        file.doc.set_selections(vec![Selection::caret(2)]);
        frame(
            &ctx,
            &mut file,
            vec![press(Key::ArrowDown, Modifiers::NONE)],
        );
        let first = file.doc.primary().head;
        assert!(
            first > 2 && first < 300,
            "one row down stays in the long line, got {first}"
        );
        frame(
            &ctx,
            &mut file,
            vec![press(Key::ArrowDown, Modifiers::NONE)],
        );
        let second = file.doc.primary().head;
        assert_eq!(second - first, first - 2);
        frame(&ctx, &mut file, vec![press(Key::ArrowUp, Modifiers::SHIFT)]);
        assert_eq!(file.doc.primary().range(), first..second);
        for _ in 1..rows {
            frame(
                &ctx,
                &mut file,
                vec![press(Key::ArrowDown, Modifiers::NONE)],
            );
        }
        assert_eq!(file.doc.rope().char_to_line(file.doc.primary().head), 1);
        for _ in 0..3 {
            frame(
                &ctx,
                &mut file,
                vec![press(Key::ArrowDown, Modifiers::NONE)],
            );
        }
        assert_eq!(file.doc.primary().head, file.doc.rope().len_chars());
    }

    fn button(at: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn dragging_selects_lines_in_a_diff_view() {
        let diff = crate::changes::parse_diff("@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n");
        let mut file = OpenFile::diff_view("/tmp/x.rs".into(), "x.rs".into(), diff);
        let ctx = Context::default();
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        let (from, to) = (Pos2::new(120.0, 70.0), Pos2::new(160.0, 110.0));
        frame(
            &ctx,
            &mut file,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        frame(&ctx, &mut file, vec![egui::Event::PointerMoved(to)]);
        frame(&ctx, &mut file, vec![button(to, false)]);
        assert!(!file.doc.primary().is_empty());
    }

    #[test]
    fn clicking_a_diff_sign_selects_its_whole_line() {
        let diff = crate::changes::parse_diff("@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n");
        let mut file = OpenFile::diff_view("/tmp/x.rs".into(), "x.rs".into(), diff);
        let ctx = Context::default();
        frame(&ctx, &mut file, Vec::new());
        frame(&ctx, &mut file, Vec::new());
        let sign = Pos2::new(10.0, 70.0);
        frame(
            &ctx,
            &mut file,
            vec![egui::Event::PointerMoved(sign), button(sign, true)],
        );
        frame(&ctx, &mut file, vec![button(sign, false)]);
        let rope = file.doc.rope();
        let selected = file.doc.primary().range();
        let line = rope.char_to_line(selected.start);
        assert_eq!(selected.start, rope.line_to_char(line));
        assert_eq!(selected.end, rope.line_to_char(line + 1));
    }
}
