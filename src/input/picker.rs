use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, FontId, Key, Modifiers, ScrollArea};

use super::completion::{Entry, Match, rank};
use super::completion_list::row;
use crate::render::theme::card_frame;

const VISIBLE_ROWS: f32 = 8.0;
const ROW_MARGIN: f32 = 2.0;
const WIDTH_RATIO: f32 = 0.6;
const TOP_GAP: f32 = 12.0;
const LOADING_REPAINT: Duration = Duration::from_millis(50);

pub fn markdown_only(entries: Vec<Entry>) -> Vec<Entry> {
    entries
        .into_iter()
        .filter(|e| e.path.to_lowercase().ends_with(".md"))
        .collect()
}

#[derive(Default)]
pub struct Picker {
    open: bool,
    query: String,
    entries: Vec<Entry>,
    loading: Option<Receiver<Vec<Entry>>>,
    matches: Vec<Match>,
    selected: usize,
}

impl Picker {
    pub fn open(&mut self, entries: Receiver<Vec<Entry>>) {
        *self = Picker {
            open: true,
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

        let row_height = ui.fonts_mut(|f| f.row_height(&font)) + 2.0 * ROW_MARGIN;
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
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ScrollArea::vertical()
                        .max_height(VISIBLE_ROWS * row_height)
                        .show_rows(ui, row_height, self.matches.len(), |ui, range| {
                            if self.selected != before || input.changed() {
                                let top = ui.max_rect().top()
                                    + (self.selected as f32 - range.start as f32) * row_height;
                                let rect = egui::Rect::from_x_y_ranges(
                                    ui.max_rect().x_range(),
                                    top..=top + row_height,
                                );
                                ui.scroll_to_rect(rect, None);
                            }
                            for index in range {
                                let found = &self.matches[index];
                                let path = &self.entries[found.entry].path;
                                if row(ui, path, found, &font, index == self.selected).clicked() {
                                    chosen = Some(index);
                                }
                            }
                        });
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
                self.entries = markdown_only(entries);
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
    fn markdown_only_keeps_md_files() {
        let entries = [
            "docs/",
            "docs/a.md",
            "README.MD",
            "src/main.rs",
            "notes.mdx",
        ]
        .map(|p| Entry {
            path: p.into(),
            under_cwd: true,
        });
        let kept: Vec<_> = markdown_only(entries.to_vec())
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(kept, ["docs/a.md", "README.MD"]);
    }
}
