use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, FontId, Margin, ScrollArea, Sense};

use super::completion::{AtQuery, Entry, Match, Span, find_query, insert_text, rank, row_spans};
use crate::render::theme::{ACCENT, SELECTED, STATUS_COLOR, TEXT, card_frame};

const VISIBLE_ROWS: f32 = 8.0;
const ROW_MARGIN: i8 = 2;
pub(crate) const LOADING_REPAINT: Duration = Duration::from_millis(50);
const CARD_GAP: f32 = 5.0;

#[derive(Default)]
pub struct CompletionList {
    entries: Vec<Entry>,
    root: Option<PathBuf>,
    loading: Option<Receiver<Vec<Entry>>>,
    query: Option<AtQuery>,
    matches: Vec<Match>,
    selected: usize,
    /// Scrolling every frame would undo mouse-wheel scrolling, so only scroll when the selection moves.
    scroll_pending: bool,
    dismissed: Option<usize>,
}

impl CompletionList {
    /// Returns true on the frame a query opens, so the caller can start a load.
    pub fn refresh(&mut self, text: &str, cursor: Option<usize>) -> bool {
        let mut arrived = false;
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(entries) => {
                    self.entries = entries;
                    self.loading = None;
                    arrived = true;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        let found = cursor.and_then(|c| find_query(text, c));
        if let Some(dismissed) = self.dismissed {
            let still_at = text.chars().nth(dismissed) == Some('@');
            let same_token = found.as_ref().is_some_and(|q| q.start == dismissed);
            if !still_at || (found.is_some() && !same_token) {
                self.dismissed = None;
            }
        }
        let found = found.filter(|q| Some(q.start) != self.dismissed);

        let opened = found
            .as_ref()
            .is_some_and(|q| self.query.as_ref().map(|p| p.start) != Some(q.start));
        let text_changed =
            self.query.as_ref().map(|q| &q.query) != found.as_ref().map(|q| &q.query);
        self.query = found;

        if text_changed || opened || arrived {
            self.matches = match &self.query {
                Some(q) => rank(&self.entries, &q.query),
                None => Vec::new(),
            };
        }
        let before = self.selected;
        if text_changed {
            self.selected = 0;
        }
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        self.scroll_pending |= text_changed || self.selected != before;
        opened
    }

    pub fn load(&mut self, root: PathBuf, entries: Receiver<Vec<Entry>>) {
        if self.root.as_ref() != Some(&root) {
            self.entries.clear();
            self.matches.clear();
        }
        self.root = Some(root);
        self.loading = Some(entries);
    }

    pub fn is_open(&self) -> bool {
        self.query.is_some() && (!self.matches.is_empty() || self.loading.is_some())
    }

    pub fn move_selection(&mut self, down: bool) {
        self.selected = if down {
            (self.selected + 1).min(self.matches.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
        self.scroll_pending = true;
    }

    pub fn accept(&mut self, index: Option<usize>) -> Option<(Range<usize>, String)> {
        let query = self.query.as_ref()?;
        let found = self.matches.get(index.unwrap_or(self.selected))?;
        let text = insert_text(&self.entries[found.entry].path);
        let range = query.start..query.end;
        self.dismissed = Some(query.start);
        Some((range, text))
    }

    pub fn dismiss(&mut self) {
        self.dismissed = self.query.as_ref().map(|q| q.start);
    }

    /// Returns the index of the row that was clicked.
    pub fn show(&mut self, ui: &egui::Ui, card: egui::Rect, font: FontId) -> Option<usize> {
        if !self.is_open() {
            return None;
        }
        if self.loading.is_some() {
            ui.ctx().request_repaint_after(LOADING_REPAINT);
        }
        if self.matches.is_empty() {
            return None;
        }
        let frame = card_frame().inner_margin(4);
        let mut clicked = None;
        egui::Area::new(ui.scope_id().with("completion"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(card.left_top() - egui::vec2(0.0, CARD_GAP))
            .show(ui.ctx(), |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(card.width() - frame.total_margin().sum().x);
                    clicked = rows(
                        ui,
                        &self.entries,
                        &self.matches,
                        self.selected,
                        self.scroll_pending,
                        &font,
                    );
                    self.scroll_pending = false;
                });
            });
        clicked
    }
}

/// Returns the index of the clicked row. `scroll` brings the selected row into view.
pub(crate) fn rows(
    ui: &mut egui::Ui,
    entries: &[Entry],
    matches: &[Match],
    selected: usize,
    scroll: bool,
    font: &FontId,
) -> Option<usize> {
    let row_height = ui.fonts_mut(|f| f.row_height(font)) + 2.0 * f32::from(ROW_MARGIN);
    let mut clicked = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical()
        .max_height(VISIBLE_ROWS * row_height)
        .show_rows(ui, row_height, matches.len(), |ui, range| {
            if scroll {
                let top = ui.max_rect().top() + (selected as f32 - range.start as f32) * row_height;
                let rect =
                    egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=top + row_height);
                ui.scroll_to_rect(rect, None);
            }
            for index in range {
                let found = &matches[index];
                let path = &entries[found.entry].path;
                if row(ui, path, found, font, index == selected).clicked() {
                    clicked = Some(index);
                }
            }
        });
    clicked
}

fn row(
    ui: &mut egui::Ui,
    path: &str,
    found: &Match,
    font: &FontId,
    selected: bool,
) -> egui::Response {
    let mut job = LayoutJob::default();
    for (range, span) in row_spans(path, found.hit.clone()) {
        let color = match span {
            Span::Folder => STATUS_COLOR,
            Span::Name => TEXT,
            Span::Hit => ACCENT,
        };
        job.append(&path[range], 0.0, TextFormat::simple(font.clone(), color));
    }
    egui::Frame::NONE
        .fill(if selected {
            SELECTED
        } else {
            egui::Color32::TRANSPARENT
        })
        .corner_radius(4)
        .inner_margin(Margin::symmetric(6, ROW_MARGIN))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(job).truncate());
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn loaded(paths: &[&str]) -> CompletionList {
        let mut list = CompletionList::default();
        let (send, receive) = mpsc::channel();
        send.send(
            paths
                .iter()
                .map(|p| Entry {
                    path: (*p).into(),
                    under_cwd: true,
                })
                .collect(),
        )
        .unwrap();
        list.load(PathBuf::from("/r"), receive);
        list
    }

    #[test]
    fn opens_on_a_query_and_reports_it_once() {
        let mut list = loaded(&["side.rs"]);
        assert!(list.refresh("@s", Some(2)));
        assert!(list.is_open());
        assert!(!list.refresh("@si", Some(3)));
    }

    #[test]
    fn closes_without_a_cursor_or_matches() {
        let mut list = loaded(&["side.rs"]);
        list.refresh("@s", Some(2));
        list.refresh("@s", None);
        assert!(!list.is_open());
        list.refresh("@zz", Some(3));
        assert!(!list.is_open());
    }

    #[test]
    fn stays_open_while_loading() {
        let mut list = CompletionList::default();
        let (_send, receive) = mpsc::channel::<Vec<Entry>>();
        list.load(PathBuf::from("/r"), receive);
        list.refresh("@s", Some(2));
        assert!(list.is_open());
    }

    #[test]
    fn ranks_entries_that_arrive_after_the_query_opened() {
        let mut list = CompletionList::default();
        let (send, receive) = mpsc::channel();
        list.load(PathBuf::from("/r"), receive);
        list.refresh("@s", Some(2));
        send.send(vec![Entry {
            path: "side.rs".into(),
            under_cwd: true,
        }])
        .unwrap();
        list.refresh("@s", Some(2));
        assert_eq!(list.accept(None).unwrap().1, "@side.rs ");
    }

    #[test]
    fn accept_replaces_the_whole_token_and_dismisses() {
        let mut list = loaded(&["src/foo.rs"]);
        list.refresh("x @src/fo bar", Some(6));
        assert_eq!(list.accept(None), Some((2..9, "@src/foo.rs ".into())));
        list.refresh("x @src/foo.rs bar", Some(13));
        assert!(!list.is_open());
    }

    #[test]
    fn escape_dismisses_until_a_new_at() {
        let mut list = loaded(&["side.rs"]);
        list.refresh("@s", Some(2));
        list.dismiss();
        list.refresh("@si", Some(3));
        assert!(!list.is_open());
        list.refresh("@si @s", Some(6));
        assert!(list.is_open());
    }

    #[test]
    fn loading_a_new_root_drops_the_old_matches() {
        let mut list = loaded(&["side.rs"]);
        list.refresh("@s", Some(2));
        let (_send, receive) = mpsc::channel::<Vec<Entry>>();
        list.load(PathBuf::from("/other"), receive);
        assert_eq!(list.accept(None), None);
    }

    #[test]
    fn selection_clamps_and_resets_when_the_query_changes() {
        let mut list = loaded(&["a1", "a2"]);
        list.refresh("@a", Some(2));
        list.move_selection(true);
        list.move_selection(true);
        assert_eq!(list.accept(None).unwrap().1, "@a2 ");
        let mut list = loaded(&["a1", "a2"]);
        list.refresh("@a", Some(2));
        list.move_selection(true);
        list.refresh("@a1", Some(3));
        assert_eq!(list.accept(None).unwrap().1, "@a1 ");
    }
}
