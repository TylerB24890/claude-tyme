use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{self, FontId, Label, Margin, RichText, Sense};

use crate::background::in_background;
use crate::changes::{self, Change, Diff, Source, Status, Totals, View};
use crate::layout::TabId;
use crate::render::theme::{
    ACCENT, CLAUDE, ERROR, FOLDER, ROW_MARGIN, SELECTED, STATUS_COLOR, TEXT, WARNING,
    row as list_row,
};

/// A diff ready to open in the tab that asked for it.
pub struct Opened {
    pub tab: TabId,
    pub path: PathBuf,
    pub label: String,
    pub diff: Diff,
    /// Read again for a refresh, so it only updates the diff if it is still open.
    pub refreshed: bool,
}

type Listed = (Vec<Change>, Totals, Vec<PathBuf>);

/// What a row in the list asked for.
pub enum Picked {
    Diff(usize),
    Open(PathBuf),
    OpenInPopOut(PathBuf),
}

/// The changed files for the active tab, read from git off the UI thread.
#[derive(Default)]
pub struct ChangesPanel {
    pub open: bool,
    changes: Vec<Change>,
    totals: Totals,
    /// The project's agent worktrees, each offered as a view.
    worktrees: Vec<PathBuf>,
    /// Where the list came from, so a chosen file's diff is read the same way.
    source: Option<Source>,
    /// Set when the list may be stale, so it is read again; the title bar shows its line counts even while the panel is closed.
    due: bool,
    /// The tab the list belongs to, so switching tabs reads it again.
    listed_for: Option<TabId>,
    listing: Option<(TabId, Source, Receiver<Listed>)>,
    diffing: Vec<(TabId, Change, bool, Receiver<Diff>)>,
}

impl ChangesPanel {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.due = true;
    }

    pub fn mark_due(&mut self) {
        self.due = true;
    }

    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    pub fn totals(&self) -> Totals {
        self.totals
    }

    /// Reads the list again when it is stale, along with the diff the tab is showing, and returns a diff that is ready to open.
    pub fn refresh(
        &mut self,
        ctx: &egui::Context,
        tab: TabId,
        source: impl FnOnce() -> Source,
        shown_diff: Option<PathBuf>,
    ) -> Option<Opened> {
        if (self.due || self.listed_for != Some(tab)) && self.listing.is_none() {
            if self.listed_for != Some(tab) {
                self.changes.clear();
                self.totals = Totals::default();
                self.worktrees.clear();
                self.source = None;
            }
            self.due = false;
            self.listed_for = Some(tab);
            let source = source();
            let reading = source.clone();
            let repaint = ctx.clone();
            let receiver = in_background(move || {
                let found = changes::list(&reading);
                let totals = changes::totals(&reading, &found);
                let worktrees = match &reading {
                    Source::Git { root, .. } => changes::worktrees(root),
                    Source::Session { .. } => Vec::new(),
                };
                repaint.request_repaint();
                (found, totals, worktrees)
            });
            self.listing = Some((tab, source, receiver));
        }
        if let Some((_, _, receiver)) = &self.listing
            && let Ok((found, totals, worktrees)) = receiver.try_recv()
            && let Some((listed, source, _)) = self.listing.take()
            && listed == tab
        {
            self.changes = found;
            self.totals = totals;
            self.worktrees = worktrees;
            self.source = Some(source);
            if let Some(change) = shown_diff
                .and_then(|path| self.changes.iter().find(|change| change.path == path))
                .cloned()
            {
                self.request_diff(ctx, tab, change, true);
            }
        }
        self.take_diff()
    }

    pub fn choose(&mut self, ctx: &egui::Context, tab: TabId, index: usize) {
        if let Some(change) = self.changes.get(index).cloned() {
            self.request_diff(ctx, tab, change, false);
        }
    }

    fn request_diff(&mut self, ctx: &egui::Context, tab: TabId, change: Change, refreshed: bool) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if !refreshed {
            self.diffing.retain(|pending| pending.2 || pending.0 != tab);
        }
        let wanted = change.clone();
        let repaint = ctx.clone();
        let receiver = in_background(move || {
            let diff = changes::diff(&source, &wanted);
            repaint.request_repaint();
            diff
        });
        self.diffing.push((tab, change, refreshed, receiver));
    }

    fn take_diff(&mut self) -> Option<Opened> {
        let mut opened = None;
        self.diffing.retain(|(tab, change, refreshed, receiver)| {
            if opened.is_some() {
                return true;
            }
            match receiver.try_recv() {
                Ok(diff) => {
                    opened = Some(Opened {
                        tab: *tab,
                        path: change.path.clone(),
                        label: change.label.clone(),
                        diff,
                        refreshed: *refreshed,
                    });
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            }
        });
        opened
    }

    /// Draws the list, under the switch between views when `view` is Some (inside a repository), with the shown diff's row highlighted. Returns what a row asked for and a newly chosen view.
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        font: FontId,
        view: Option<&View>,
        shown_diff: Option<&Path>,
    ) -> (Option<Picked>, Option<View>) {
        let mut chosen = None;

        if let Some(view) = view {
            let mut picked = view.clone();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut picked, View::Uncommitted, "Uncommitted")
                    .on_hover_text("Changes since the last commit");
                ui.selectable_value(&mut picked, View::Branch, "Branch")
                    .on_hover_text("Everything since this branch split from the main branch");

                for worktree in &self.worktrees {
                    let name = worktree.file_name().unwrap_or_default().to_string_lossy();
                    ui.selectable_value(&mut picked, View::Worktree(worktree.clone()), name)
                        .on_hover_text(
                            "What this agent's worktree changed since it split from your checkout",
                        );
                }
            });
            ui.add_space(6.0);

            if self.is_gone(&picked) {
                picked = View::Uncommitted;
            }
            chosen = Some(picked).filter(|picked| picked != view);
        }

        (show(ui, &self.changes, font, shown_diff), chosen)
    }

    /// A viewed worktree that the last listing no longer found, such as one removed after its agent's work was merged.
    fn is_gone(&self, view: &View) -> bool {
        matches!(view, View::Worktree(path) if self.source.is_some() && !self.worktrees.contains(path))
    }
}

/// Wrapping labels have no width of their own, so the list claims the panel's width or the panel shrinks to a sliver.
fn show(
    ui: &mut egui::Ui,
    changes: &[Change],
    font: FontId,
    shown_diff: Option<&Path>,
) -> Option<Picked> {
    ui.set_min_width(ui.available_width());
    if changes.is_empty() {
        ui.label(RichText::new("No changes").font(font).color(STATUS_COLOR));
        return None;
    }
    let mut picked = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (index, change) in changes.iter().enumerate() {
                let margin = Margin::symmetric(6, ROW_MARGIN);
                let fill = if shown_diff == Some(change.path.as_path()) {
                    SELECTED
                } else {
                    egui::Color32::TRANSPARENT
                };
                let response = list_row(ui, fill, 6, margin, Sense::click(), |ui| {
                    ui.horizontal_top(|ui| {
                        let (letter, color) = status_mark(change.status);
                        ui.label(RichText::new(letter).font(font.clone()).color(color));
                        ui.add(
                            Label::new(
                                RichText::new(&change.label)
                                    .font(font.clone())
                                    .color(if change.staged { ACCENT } else { TEXT }),
                            )
                            .wrap(),
                        );
                    });
                });
                if response.clicked() {
                    picked = Some(Picked::Diff(index));
                }
                response.context_menu(|ui| {
                    if ui.button("View Changes").clicked() {
                        picked = Some(Picked::Diff(index));
                    }
                    let exists = change.status != Status::Deleted;
                    if ui
                        .add_enabled(exists, egui::Button::new("Open in Editor"))
                        .clicked()
                    {
                        picked = Some(Picked::Open(change.path.clone()));
                    }
                    if ui
                        .add_enabled(exists, egui::Button::new("Open in Popout Editor"))
                        .clicked()
                    {
                        picked = Some(Picked::OpenInPopOut(change.path.clone()));
                    }
                });
            }
        });
    picked
}

pub fn status_mark(status: Status) -> (&'static str, egui::Color32) {
    match status {
        Status::Modified => ("M", WARNING),
        Status::Added => ("A", ACCENT),
        Status::Deleted => ("D", ERROR),
        Status::Renamed => ("R", FOLDER),
        Status::Untracked => ("U", CLAUDE),
        Status::Conflicted => ("!", ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_source() -> Source {
        Source::Git {
            root: std::env::temp_dir(),
            view: View::Uncommitted,
        }
    }

    #[test]
    fn choosing_right_after_a_tab_switch_opens_nothing() {
        let ctx = egui::Context::default();
        let mut panel = ChangesPanel {
            open: true,
            changes: vec![Change {
                path: PathBuf::from("/old/a.rs"),
                label: "a.rs".into(),
                status: Status::Modified,
                from: None,
                staged: false,
            }],
            source: Some(git_source()),
            listed_for: Some(TabId(1)),
            ..ChangesPanel::default()
        };
        panel.refresh(&ctx, TabId(2), git_source, None);
        panel.choose(&ctx, TabId(2), 0);
        assert!(panel.diffing.is_empty());
    }

    #[test]
    fn the_list_is_read_while_the_panel_is_closed() {
        let ctx = egui::Context::default();
        let mut panel = ChangesPanel {
            due: true,
            ..ChangesPanel::default()
        };
        panel.refresh(&ctx, TabId(1), git_source, None);
        assert!(panel.listing.is_some());
    }
}
