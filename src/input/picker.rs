use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{self, FontId, Key, Modifiers};

use super::completion::{Entry, Match, rank};
use super::completion_list::{LOADING_REPAINT, rows};
use crate::project_files::WALK_LIMIT;
use crate::render::theme::{STATUS_COLOR, card_frame};

const WIDTH_RATIO: f32 = 0.6;
const TOP_GAP: f32 = 12.0;

pub fn files_only(entries: Vec<Entry>) -> Vec<Entry> {
    entries
        .into_iter()
        .filter(|e| !e.path.ends_with('/'))
        .collect()
}

fn capped(entries: &[Entry], in_repo: bool) -> bool {
    !in_repo && entries.iter().filter(|e| !e.path.ends_with('/')).count() == WALK_LIMIT
}

#[derive(Default)]
pub struct Picker {
    open: bool,
    query: String,
    entries: Vec<Entry>,
    loading: Option<Receiver<Vec<Entry>>>,
    matches: Vec<Match>,
    selected: usize,
    in_repo: bool,
    capped: bool,
}

impl Picker {
    pub fn open(&mut self, entries: Receiver<Vec<Entry>>, in_repo: bool) {
        *self = Picker {
            open: true,
            in_repo,
            loading: Some(entries),
            ..Picker::default()
        };
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the chosen path relative to the tab's cwd.
    pub fn show(&mut self, ui: &egui::Ui, panel: egui::Rect, font: FontId) -> Option<String> {
        if !self.open {
            return None;
        }
        self.receive();
        if self.loading.is_some() {
            ui.ctx().request_repaint_after(LOADING_REPAINT);
        }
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
        let before = self.selected;
        if down {
            self.selected = (self.selected + 1).min(self.matches.len().saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        let mut chosen = enter.then_some(self.selected);

        let frame = card_frame().inner_margin(8);
        let width = panel.width() * WIDTH_RATIO;
        egui::Area::new(ui.scope_id().with("picker"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                panel.center().x - width / 2.0,
                panel.top() + TOP_GAP,
            ))
            .show(ui.ctx(), |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(width - frame.total_margin().sum().x);
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .font(font.clone())
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                    input.request_focus();
                    if input.changed() {
                        self.matches = rank(&self.entries, &self.query);
                        self.selected = 0;
                    }
                    let scroll = self.selected != before || input.changed();
                    if let Some(index) = rows(
                        ui,
                        &self.entries,
                        &self.matches,
                        self.selected,
                        scroll,
                        &font,
                    ) {
                        chosen = Some(index);
                    }
                    if self.capped {
                        ui.label(
                            egui::RichText::new("Showing the first 10,000 files.")
                                .font(font.clone())
                                .color(STATUS_COLOR),
                        );
                    }
                });
            });

        let path = self
            .matches
            .get(chosen?)
            .map(|found| self.entries[found.entry].path.clone())?;
        self.open = false;
        Some(path)
    }

    fn receive(&mut self) {
        let Some(receiver) = &self.loading else {
            return;
        };
        match receiver.try_recv() {
            Ok(entries) => {
                self.capped = capped(&entries, self.in_repo);
                self.entries = files_only(entries);
                self.matches = rank(&self.entries, &self.query);
                self.selected = self.selected.min(self.matches.len().saturating_sub(1));
                self.loading = None;
            }
            Err(TryRecvError::Disconnected) => self.loading = None,
            Err(TryRecvError::Empty) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_only_outside_a_repo_at_the_walk_limit() {
        let files: Vec<Entry> = (0..WALK_LIMIT)
            .map(|i| Entry {
                path: format!("f{i}"),
                under_cwd: true,
            })
            .collect();
        let mut with_folder = files.clone();
        with_folder.push(Entry {
            path: "d/".into(),
            under_cwd: true,
        });
        assert!(capped(&with_folder, false));
        assert!(!capped(&with_folder, true));
        assert!(!capped(&files[1..], false));
    }

    #[test]
    fn files_only_drops_folders() {
        let entries = ["docs/", "docs/a.md", "src/main.rs"].map(|p| Entry {
            path: p.into(),
            under_cwd: true,
        });
        let kept: Vec<_> = files_only(entries.to_vec())
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(kept, ["docs/a.md", "src/main.rs"]);
    }
}
