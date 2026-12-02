use std::ops::Range;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align, FontId, Key, Label, Layout, Modifiers, RichText, Sense};

use crate::actions::{Action, matching};
use crate::input::completion::{Entry, Match, rank};
use crate::input::completion_list::{LOADING_REPAINT, rows as file_rows};
use crate::input::routing::Shortcut;
use crate::project_files::WALK_LIMIT;
use crate::render::theme::{
    ACCENT, BORDER, CARD, ROW_MARGIN, SELECTED, STATUS_COLOR, TEXT, card_frame, row as list_row,
};

const FIELD_WIDTH: f32 = 480.0;
const FIELD_HEIGHT: f32 = 22.0;
const LIST_GAP: f32 = 4.0;
const HINT: &str = "Search actions and files";

pub enum Chosen {
    /// The closed field was clicked; the app opens the palette with the tab's files.
    Open,
    Action(Shortcut),
    /// A file path relative to the tab's cwd.
    File(String),
}

/// The search field in the title bar that finds app actions and project files.
#[derive(Default)]
pub struct CommandPalette {
    open: bool,
    query: String,
    selected: usize,
    entries: Vec<Entry>,
    /// The files matching the query, ranked again only when the query or the entries change.
    files: Vec<Match>,
    loading: Option<Receiver<Vec<Entry>>>,
    in_repo: bool,
    capped: bool,
}

impl CommandPalette {
    pub fn open(&mut self, files: Receiver<Vec<Entry>>, in_repo: bool) {
        *self = CommandPalette {
            open: true,
            in_repo,
            loading: Some(files),
            ..CommandPalette::default()
        };
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Draws the field centred in the title bar and, while open, the matching actions and files below it.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        font: FontId,
        has_file: bool,
        in_repo: bool,
    ) -> Option<Chosen> {
        let bar = ui.max_rect();
        let width = FIELD_WIDTH.min(bar.width() * 0.4);
        let field = egui::Rect::from_center_size(bar.center(), egui::vec2(width, FIELD_HEIGHT));
        if !self.open {
            return closed_field(ui, field, &font).then_some(Chosen::Open);
        }
        self.receive();
        if self.loading.is_some() {
            ui.ctx().request_repaint_after(LOADING_REPAINT);
        }
        let actions = matching(&self.query, has_file, in_repo);
        let total = actions.len() + self.files.len();

        let (up, down, enter, close) = ui.ctx().input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape)
                    || i.consume_key(Modifiers::COMMAND, Key::K)
                    || i.consume_key(Modifiers::COMMAND, Key::P),
            )
        });
        if close {
            self.open = false;
            return None;
        }
        let before = self.selected;
        if down {
            self.selected = (self.selected + 1).min(total.saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }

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
                        .hint_text(HINT)
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
        input.request_focus();
        if input.changed() {
            self.selected = 0;
            self.files = file_matches(&self.entries, &self.query);
        }
        let scroll = self.selected != before || input.changed();

        let list = egui::Area::new(ui.scope_id().with("palette-list"))
            .order(egui::Order::Foreground)
            .fixed_pos(field.left_bottom() + egui::vec2(0.0, LIST_GAP))
            .show(ui.ctx(), |ui| {
                card_frame()
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(width - 12.0);
                        let mut clicked = action_rows(ui, &actions, self.selected, &font);
                        if !self.files.is_empty() {
                            if !actions.is_empty() {
                                ui.separator();
                            }
                            let selected = self.selected.checked_sub(actions.len());
                            let file = file_rows(
                                ui,
                                &self.entries,
                                &self.files,
                                selected.unwrap_or(usize::MAX),
                                scroll && selected.is_some(),
                                &font,
                            );
                            clicked = clicked.or(file.map(|index| actions.len() + index));
                        }
                        let note = if total == 0 {
                            Some("No matches")
                        } else if self.capped && !self.files.is_empty() {
                            Some("Showing the first 10,000 files.")
                        } else {
                            None
                        };
                        if let Some(note) = note {
                            ui.label(RichText::new(note).font(font.clone()).color(STATUS_COLOR));
                        }
                        clicked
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
        let index = enter.then_some(self.selected).or(list.inner)?;
        let picked = match actions.get(index) {
            Some((action, _)) => Chosen::Action(action.shortcut),
            None => {
                let found = self.files.get(index - actions.len())?;
                Chosen::File(self.entries[found.entry].path.clone())
            }
        };
        self.open = false;
        Some(picked)
    }

    fn receive(&mut self) {
        let Some(receiver) = &self.loading else {
            return;
        };
        match receiver.try_recv() {
            Ok(entries) => {
                self.entries = files_only(entries);
                self.capped = capped(&self.entries, self.in_repo);
                self.files = file_matches(&self.entries, &self.query);
                self.loading = None;
            }
            Err(TryRecvError::Disconnected) => self.loading = None,
            Err(TryRecvError::Empty) => {}
        }
    }
}

/// Draws the closed field and returns whether it was clicked.
fn closed_field(ui: &egui::Ui, field: egui::Rect, font: &FontId) -> bool {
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
        HINT,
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
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn files_only(entries: Vec<Entry>) -> Vec<Entry> {
    entries
        .into_iter()
        .filter(|e| !e.path.ends_with('/'))
        .collect()
}

fn capped(files: &[Entry], in_repo: bool) -> bool {
    !in_repo && files.len() == WALK_LIMIT
}

/// Files are only listed once something is typed, so the actions lead an empty search.
fn file_matches(entries: &[Entry], query: &str) -> Vec<Match> {
    if query.is_empty() {
        Vec::new()
    } else {
        rank(entries, query)
    }
}

fn action_rows(
    ui: &mut egui::Ui,
    found: &[(&Action, Range<usize>)],
    selected: usize,
    font: &FontId,
) -> Option<usize> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str) -> Entry {
        Entry {
            path: path.into(),
            under_cwd: true,
        }
    }

    #[test]
    fn capped_only_outside_a_repo_at_the_walk_limit() {
        let files: Vec<Entry> = (0..WALK_LIMIT).map(|i| entry(&format!("f{i}"))).collect();
        assert!(capped(&files, false));
        assert!(!capped(&files, true));
        assert!(!capped(&files[1..], false));
    }

    #[test]
    fn files_only_drops_folders() {
        let entries = ["docs/", "docs/a.md", "src/main.rs"].map(entry);
        let kept: Vec<_> = files_only(entries.to_vec())
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(kept, ["docs/a.md", "src/main.rs"]);
    }

    #[test]
    fn files_are_listed_only_once_something_is_typed() {
        let entries = [entry("src/main.rs")];
        assert!(file_matches(&entries, "").is_empty());
        assert_eq!(file_matches(&entries, "main").len(), 1);
    }
}
