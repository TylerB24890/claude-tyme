use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_commonmark::CommonMarkCache;
use ropey::Rope;

use crate::background::in_background;
use crate::changes::DiffRow;
use crate::editor::diagnostics::{self, Diagnostic};
use crate::editor::format::Formatter;
use crate::editor::lint::Linter;
use crate::editor::merge::{self, merge_prompt, merge_succeeded};
use crate::editor::open_file::{Notice, OpenFile, OpenFiles, SaveOutcome, apply_to_disk};
use crate::editor::review;
use crate::language_servers::protocol::FileEdits;
use crate::layout::TabId;
use crate::render::file_pane::{self, Header, PaneAction};
use crate::render::theme::{self, ACCENT, BACKGROUND, CODE, ERROR, STATUS_COLOR};
use crate::trust::Trust;

const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long typing has to stop before the project's linter looks at the unsaved text.
const LINT_PAUSE: Duration = Duration::from_millis(800);
const REVIEW_WIDTH: f32 = 520.0;
const REVIEW_BUTTON: egui::Vec2 = egui::vec2(72.0, 26.0);

struct ClaudeMerge {
    path: PathBuf,
    before: String,
    prompt: String,
    exited_ok: Receiver<bool>,
}

struct Format {
    path: PathBuf,
    /// The revision that was sent to the formatter. Its result only applies while the text is still that one.
    revision: u64,
    formatted: Receiver<Result<String, String>>,
}

struct Lint {
    path: PathBuf,
    source: &'static str,
    found: Receiver<Vec<Diagnostic>>,
}

/// What the pane needs its tab to do, since the tab owns Claude's input and the window owns closing files.
pub enum PaneRequest {
    None,
    Close,
    HandToClaude(String),
    SendToClaude(String),
    Save,
    Merge {
        path: PathBuf,
        before: String,
        prompt: String,
    },
}

/// A tab's open files and the background work on them: saving, formatting, linting and merging.
#[derive(Default)]
pub struct Pane {
    pub files: OpenFiles,
    pub focused: bool,
    /// Shown in its own window instead of beside the terminal.
    pub popped_out: bool,
    markdown: Option<CommonMarkCache>,
    merges: usize,
    claude_merges: Vec<ClaudeMerge>,
    formats: Vec<Format>,
    lints: Vec<Lint>,
    last_check: Option<Instant>,
    trust: Trust,
    /// Set while the review of every diff's comments is open.
    reviewing: bool,
    /// The file and comment whose text is open for editing in the review.
    review_editing: Option<(usize, usize)>,
}

impl Pane {
    pub fn new(trust: Trust) -> Pane {
        Pane {
            trust,
            ..Pane::default()
        }
    }

    /// Polls the background work. Returns the merges Claude couldn't finish, as their file and prompt, for the tab to hand over, and whether a formatted file was saved.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        tool_path: Option<&OsStr>,
        session_dir: &Path,
    ) -> (Vec<(PathBuf, String)>, bool) {
        self.check_files(ctx);
        let failed = self.finish_merges();
        let saved = self.finish_formats(session_dir);
        self.run_lints(ctx, tool_path);
        (failed, saved)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, id: TabId, font: egui::FontId) -> PaneRequest {
        if let Some(edits) = self.files.shown_mut().and_then(|file| file.edits.take()) {
            self.apply_edits(edits);
        }
        if self.reviewing
            && let Some(prompt) = self.review(ui.ctx())
        {
            return PaneRequest::SendToClaude(prompt);
        }
        let comments = self
            .files
            .files
            .iter()
            .map(|file| file.comments.len())
            .sum();
        let Some(file) = self.files.shown_mut() else {
            return PaneRequest::None;
        };
        let action = file_pane::show(
            ui,
            id,
            file,
            self.markdown.get_or_insert_default(),
            font,
            self.focused && !self.reviewing,
            Header {
                comments,
                popped_out: self.popped_out,
            },
        );
        if file.dirty() {
            file.preview = false;
        }
        if let (Some(comment), Some(rows)) = (file.sending.take(), &file.diff) {
            let prompt = review::prompt(
                &file.label,
                std::slice::from_ref(&comment),
                rows,
                file.doc.rope(),
            );
            return PaneRequest::SendToClaude(prompt);
        }
        if std::mem::take(&mut file.save_due) {
            return PaneRequest::Save;
        }
        match action {
            PaneAction::Overwrite => {
                if let Err(err) = file.overwrite() {
                    file.notice = save_failed(&err);
                }
                file.pending = None;
            }
            PaneAction::Cancel => {
                file.notice = Notice::ChangedOnDisk;
                file.pending = None;
            }
            PaneAction::MergeWithClaude => {
                let Some(prompt) = merge_prompt_for(file) else {
                    return PaneRequest::None;
                };
                let before = std::fs::read_to_string(&file.path).unwrap_or_default();
                file.notice = Notice::Merging;
                return PaneRequest::Merge {
                    path: file.path.clone(),
                    before,
                    prompt,
                };
            }
            PaneAction::FixWithClaude => {
                return PaneRequest::HandToClaude(diagnostics::fix_prompt(
                    &file.path,
                    &file.diagnostics,
                ));
            }
            PaneAction::Review => self.reviewing = true,
            PaneAction::Trust(trusted) => {
                if let Notice::Untrusted(project) =
                    std::mem::replace(&mut file.notice, Notice::None)
                {
                    self.decide_trust(project, trusted);
                }
            }
            PaneAction::Close => return PaneRequest::Close,
            PaneAction::TogglePopOut => self.popped_out = !self.popped_out,
            PaneAction::None => {}
        }
        PaneRequest::None
    }

    /// Lists the comments on every diff in the tab to edit or delete. Returns one message for all of them once sent.
    fn review(&mut self, ctx: &egui::Context) -> Option<String> {
        let response = egui::Modal::new(egui::Id::unique("review")).show(ctx, |ui| {
            ui.set_width(REVIEW_WIDTH);
            ui.heading("Review comments");
            ui.add_space(8.0);
            let height = ui.ctx().content_rect().height() * 0.6;
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    for (index, file) in self.files.files.iter_mut().enumerate() {
                        let Some(rows) = &file.diff else {
                            continue;
                        };
                        if file.comments.is_empty() {
                            continue;
                        }
                        ui.label(egui::RichText::new(&file.label).strong());
                        ui.add_space(8.0);
                        let text = file.doc.rope();
                        let mut deleted = None;
                        for (number, comment) in file.comments.iter_mut().enumerate() {
                            let editing = self.review_editing == Some((index, number));
                            let (edit, delete) = review_card(ui, comment, rows, text, editing);
                            if edit {
                                self.review_editing = (!editing).then_some((index, number));
                            }
                            if delete {
                                deleted = Some(number);
                            }
                            ui.add_space(10.0);
                        }
                        if let Some(number) = deleted {
                            file.comments.remove(number);
                            self.review_editing = None;
                        }
                        ui.add_space(6.0);
                    }
                });
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let label = egui::RichText::new("Send to Claude")
                    .color(BACKGROUND)
                    .strong();
                let send = ui
                    .add(
                        egui::Button::new(label)
                            .fill(ACCENT)
                            .corner_radius(6)
                            .min_size(REVIEW_BUTTON),
                    )
                    .clicked();
                let close = ui
                    .add(
                        egui::Button::new("Close")
                            .corner_radius(6)
                            .min_size(REVIEW_BUTTON),
                    )
                    .clicked();
                (send, close)
            })
            .inner
        });
        let (send, close) = response.inner;
        let empty = self.files.files.iter().all(|file| file.comments.is_empty());
        if send || close || empty || response.should_close() {
            self.reviewing = false;
            self.review_editing = None;
        }
        if !send {
            return None;
        }
        let parts: Vec<String> = self
            .files
            .files
            .iter_mut()
            .filter_map(|file| {
                file.comments
                    .retain(|comment| !comment.text.trim().is_empty());
                let rows = file.diff.as_ref()?;
                if file.comments.is_empty() {
                    return None;
                }
                let prompt = review::prompt(&file.label, &file.comments, rows, file.doc.rope());
                file.comments.clear();
                Some(prompt)
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// Settles every open file waiting on the project, and lints them again once its tools may run.
    fn decide_trust(&mut self, project: PathBuf, trusted: bool) {
        let failed = if trusted {
            self.trust.trust(&project).err()
        } else {
            self.trust.decline(project.clone());
            None
        };
        for file in &mut self.files.files {
            if file.notice == Notice::Untrusted(project.clone()) {
                file.notice = Notice::None;
            }
            file.lint_due |= trusted;
        }
        if let (Some(err), Some(file)) = (failed, self.files.shown_mut()) {
            file.notice = Notice::Error(format!("Couldn't remember the project: {err}"));
        }
    }

    pub fn start_merge(
        &mut self,
        ctx: &egui::Context,
        command: Command,
        path: PathBuf,
        before: String,
        prompt: String,
    ) {
        let (ctx, job_prompt) = (ctx.clone(), prompt.clone());
        let exited_ok = in_background(move || {
            let exited_ok = merge::run(command, &job_prompt);
            ctx.request_repaint();
            exited_ok
        });
        self.claude_merges.push(ClaudeMerge {
            path,
            before,
            prompt,
            exited_ok,
        });
    }

    /// Says on the file what became of a merge Claude couldn't finish.
    pub fn merge_failed(&mut self, path: &Path, handed_to_claude: bool) {
        let reason = if handed_to_claude {
            "Claude couldn't merge. The prompt is in the input box."
        } else {
            "Claude couldn't merge. The prompt was copied to the clipboard."
        };
        if let Some(file) = merging_file(&mut self.files.files, path) {
            file.notice = Notice::Error(reason.to_owned());
        }
    }

    fn finish_merges(&mut self) -> Vec<(PathBuf, String)> {
        let mut failed = Vec::new();
        for claude_merge in std::mem::take(&mut self.claude_merges) {
            let exited_ok = match claude_merge.exited_ok.try_recv() {
                Ok(exited_ok) => exited_ok,
                Err(TryRecvError::Disconnected) => false,
                Err(TryRecvError::Empty) => {
                    self.claude_merges.push(claude_merge);
                    continue;
                }
            };
            if !self.finish_merge(&claude_merge, exited_ok) {
                failed.push((claude_merge.path, claude_merge.prompt));
            }
        }
        failed
    }

    /// Returns false when the merge failed and its prompt should go to the person instead.
    fn finish_merge(&mut self, claude_merge: &ClaudeMerge, exited_ok: bool) -> bool {
        let Some(file) = merging_file(&mut self.files.files, &claude_merge.path) else {
            return true;
        };
        let after = std::fs::read_to_string(&file.path).ok();
        if merge_succeeded(exited_ok, &claude_merge.before, after.as_deref())
            && file.reload().is_ok()
        {
            if let Some(backups) = file.pending.take() {
                let _ = std::fs::remove_file(backups.mine);
                let _ = std::fs::remove_file(backups.base);
            }
            return true;
        }
        false
    }

    fn run_lints(&mut self, ctx: &egui::Context, tool_path: Option<&OsStr>) {
        for file in self
            .files
            .files
            .iter_mut()
            .filter(|file| file.diff.is_none())
        {
            let revision = file.doc.revision();
            let waited = file.edited.elapsed();
            let paused = file.linted != Some(revision) && waited >= LINT_PAUSE;
            if !file.lint_due && file.linted != Some(revision) && !paused {
                ctx.request_repaint_after(LINT_PAUSE - waited);
            }
            let running = self.lints.iter().any(|lint| lint.path == file.path);
            if running || !(file.lint_due || paused) {
                continue;
            }
            file.lint_due = false;
            file.linted = Some(revision);
            let Some(linter) = Linter::find(&file.path, tool_path) else {
                continue;
            };
            let project = linter.project();
            if !self.trust.allows(&project) {
                ask_trust(&self.trust, file, project);
                continue;
            }
            let (ctx, text) = (ctx.clone(), file.text().to_owned());
            self.lints.push(Lint {
                path: file.path.clone(),
                source: linter.source,
                found: in_background(move || {
                    let found = linter.run(&text);
                    ctx.request_repaint();
                    found
                }),
            });
        }
        for lint in std::mem::take(&mut self.lints) {
            match lint.found.try_recv() {
                Ok(found) => {
                    if let Some(file) = self.files.find_mut(&lint.path) {
                        diagnostics::replace(&mut file.diagnostics, lint.source, found);
                    }
                }
                Err(TryRecvError::Empty) => self.lints.push(lint),
                Err(TryRecvError::Disconnected) => {}
            }
        }
    }

    pub fn save_shown(
        &mut self,
        ctx: &egui::Context,
        tool_path: Option<&OsStr>,
        session_dir: &Path,
    ) {
        let Some(file) = self.files.shown_mut().filter(|file| file.diff.is_none()) else {
            return;
        };
        if self.formats.iter().any(|format| format.path == file.path) {
            return;
        }
        let Some(formatter) = Formatter::find(&file.path, tool_path) else {
            self.save(self.files.shown, session_dir);
            return;
        };
        if let Some(project) = formatter
            .projects()
            .find(|project| !self.trust.allows(project))
        {
            self.save(self.files.shown, session_dir);
            if let Some(file) = self.files.shown_mut() {
                ask_trust(&self.trust, file, project);
            }
            return;
        }
        let (ctx, text) = (ctx.clone(), file.text().to_owned());
        self.formats.push(Format {
            path: file.path.clone(),
            revision: file.doc.revision(),
            formatted: in_background(move || {
                let formatted = formatter.run(&text);
                ctx.request_repaint();
                formatted
            }),
        });
    }

    fn save(&mut self, index: usize, session_dir: &Path) {
        self.merges += 1;
        let stem = format!("merge-{}", self.merges);
        save_file(&mut self.files.files[index], session_dir, &stem);
    }

    /// The file is saved either way. A formatted result is dropped when the text was edited while the formatter ran.
    fn finish_formats(&mut self, session_dir: &Path) -> bool {
        let mut saved = false;
        for format in std::mem::take(&mut self.formats) {
            let formatted = match format.formatted.try_recv() {
                Ok(formatted) => formatted,
                Err(TryRecvError::Disconnected) => Err("the formatter stopped".to_owned()),
                Err(TryRecvError::Empty) => {
                    self.formats.push(format);
                    continue;
                }
            };
            let Some(index) = self.files.position(&format.path) else {
                continue;
            };
            let file = &mut self.files.files[index];
            let failed = match formatted {
                Ok(formatted) if file.doc.revision() == format.revision => {
                    file.set_text(&formatted);
                    None
                }
                Ok(_) => None,
                Err(reason) => Some(reason),
            };
            self.save(index, session_dir);
            saved = true;
            let file = &mut self.files.files[index];
            if let Some(reason) = failed
                && file.notice == Notice::None
            {
                file.notice = Notice::Error(format!("Saved without formatting: {reason}"));
            }
        }
        saved
    }

    fn check_files(&mut self, ctx: &egui::Context) {
        if self.files.files.is_empty() {
            return;
        }
        ctx.request_repaint_after(POLL_INTERVAL);
        if self
            .last_check
            .is_some_and(|checked| checked.elapsed() < POLL_INTERVAL)
        {
            return;
        }
        self.last_check = Some(Instant::now());
        if let Some(file) = self.files.shown_mut()
            && file.diff.is_none()
        {
            file.check_disk();
        }
    }

    /// Makes a server's changes: in the editor for files open in this tab, where they can be undone, and on disk for the rest.
    fn apply_edits(&mut self, edits: FileEdits) {
        let mut failed = None;
        for (path, edits) in edits {
            match self.files.find_mut(&path) {
                Some(file) => file.apply_edits(&edits),
                None => {
                    if let Err(err) = apply_to_disk(&path, &edits) {
                        failed = Some(format!("Couldn't change {}: {err}", path.display()));
                    }
                }
            }
        }
        if let (Some(reason), Some(file)) = (failed, self.files.shown_mut()) {
            file.notice = Notice::Error(reason);
        }
    }
}

fn ask_trust(trust: &Trust, file: &mut OpenFile, project: PathBuf) {
    if file.notice == Notice::None && !trust.declined(&project) {
        file.notice = Notice::Untrusted(project);
    }
}

fn save_failed(err: &io::Error) -> Notice {
    Notice::Error(format!("Couldn't save: {err}"))
}

fn merging_file<'a>(files: &'a mut [OpenFile], path: &Path) -> Option<&'a mut OpenFile> {
    files
        .iter_mut()
        .find(|file| file.path == path && file.notice == Notice::Merging)
}

fn merge_prompt_for(file: &mut OpenFile) -> Option<String> {
    let backups = file.pending.clone()?;
    if let Err(err) = std::fs::write(&backups.mine, file.text()) {
        file.notice = save_failed(&err);
        return None;
    }
    Some(merge_prompt(&file.path, &backups))
}

fn save_file(file: &mut OpenFile, scratch: &Path, stem: &str) {
    if file.notice == Notice::Merging {
        return;
    }
    match file.save(scratch, stem) {
        Ok(SaveOutcome::Conflict(backups)) => file.pending = Some(backups),
        Ok(_) => {}
        Err(err) => file.notice = save_failed(&err),
    }
}

/// One comment in the review: where it is, its text, and its Edit and Delete buttons. Returns whether each was clicked.
fn review_card(
    ui: &mut egui::Ui,
    comment: &mut review::Comment,
    rows: &[DiffRow],
    text: &Rope,
    editing: bool,
) -> (bool, bool) {
    theme::card_frame()
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let buttons = ui
                .horizontal(|ui| {
                    let place = egui::RichText::new(review::place(comment)).color(STATUS_COLOR);
                    ui.label(place);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let delete = egui::RichText::new("Delete").color(ERROR);
                        let delete = ui
                            .add(
                                egui::Button::new(delete)
                                    .corner_radius(6)
                                    .min_size(REVIEW_BUTTON),
                            )
                            .clicked();
                        let label = if editing { "Done" } else { "Edit" };
                        let edit = ui
                            .add(
                                egui::Button::new(label)
                                    .corner_radius(6)
                                    .min_size(REVIEW_BUTTON),
                            )
                            .clicked();
                        if let Some(code) = review::code(comment, rows, text) {
                            let code = egui::RichText::new(code).monospace().color(CODE);
                            ui.add(egui::Label::new(code).truncate());
                        }
                        (edit, delete)
                    })
                    .inner
                })
                .inner;
            ui.add_space(10.0);
            if editing {
                ui.add(
                    egui::TextEdit::multiline(&mut comment.text)
                        .desired_width(f32::INFINITY)
                        .desired_rows(3),
                );
            } else {
                ui.label(&comment.text);
            }
            buttons
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture, open_file, tool};

    fn conflicted_file(dir: &Path, name: &str) -> OpenFile {
        let mut file = open_file(dir, name, "one\n");
        file.set_text("mine\n");
        std::fs::write(dir.join(name), "theirs\n").unwrap();
        file
    }

    #[test]
    fn a_projects_tools_wait_until_it_is_trusted() {
        let dir = fixture();
        std::fs::write(dir.join("eslint.config.js"), "").unwrap();
        tool(
            &dir,
            "node_modules/.bin/eslint",
            "cat >/dev/null; echo '[]'",
        );
        let mut pane = Pane::new(Trust::new(dir.join("trusted")));
        pane.files.files.push(open_file(&dir, "a.js", "let a;\n"));
        let ctx = egui::Context::default();
        pane.run_lints(&ctx, None);
        assert!(pane.lints.is_empty());
        assert_eq!(
            pane.files.files[0].notice,
            Notice::Untrusted(dir.to_path_buf())
        );
        pane.decide_trust(dir.to_path_buf(), true);
        assert_eq!(pane.files.files[0].notice, Notice::None);
        pane.run_lints(&ctx, None);
        assert_eq!(pane.lints.len(), 1);
    }

    #[test]
    fn save_file_keeps_backups_on_each_file() {
        let dir = fixture();
        let mut a = conflicted_file(&dir, "a.md");
        let mut b = conflicted_file(&dir, "b.md");
        save_file(&mut a, &dir, "merge-1");
        save_file(&mut b, &dir, "merge-2");
        assert_eq!(a.notice, Notice::Conflict);
        assert_eq!(a.pending.unwrap().mine, dir.join("merge-1-mine.md"));
        assert_eq!(b.pending.unwrap().mine, dir.join("merge-2-mine.md"));
    }

    #[test]
    fn save_file_does_nothing_while_merging() {
        let dir = fixture();
        let mut file = conflicted_file(&dir, "a.md");
        file.notice = Notice::Merging;
        save_file(&mut file, &dir, "merge-1");
        assert_eq!(file.notice, Notice::Merging);
        assert!(file.pending.is_none());
        assert!(!dir.join("merge-1-mine.md").exists());
    }

    #[test]
    fn save_file_reports_a_write_error() {
        let dir = fixture();
        let path = dir.join("gone/a.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "one\n").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.set_text("mine\n");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        save_file(&mut file, &dir, "merge-1");
        assert!(file.pending.is_none());
        assert!(matches!(&file.notice, Notice::Error(text) if text.starts_with("Couldn't save: ")));
    }

    #[test]
    fn merge_prompt_for_backs_up_the_current_text() {
        let dir = fixture();
        let mut file = conflicted_file(&dir, "a.md");
        save_file(&mut file, &dir, "merge-1");
        file.set_text("mine, then more\n");
        assert!(merge_prompt_for(&mut file).is_some());
        let mine = file.pending.unwrap().mine;
        assert_eq!(std::fs::read_to_string(mine).unwrap(), "mine, then more\n");
    }

    #[test]
    fn merge_prompt_for_reports_a_backup_write_error() {
        let dir = fixture();
        let mut file = conflicted_file(&dir, "a.md");
        save_file(&mut file, &dir, "merge-1");
        std::fs::remove_file(&file.pending.as_ref().unwrap().mine).unwrap();
        std::fs::create_dir(&file.pending.as_ref().unwrap().mine).unwrap();
        assert!(merge_prompt_for(&mut file).is_none());
        assert!(matches!(&file.notice, Notice::Error(_)));
    }

    #[test]
    fn merging_file_ignores_files_not_merging() {
        let dir = fixture();
        let mut files = vec![conflicted_file(&dir, "a.md")];
        let path = files[0].path.clone();
        assert!(merging_file(&mut files, &path).is_none());
        files[0].notice = Notice::Merging;
        assert!(merging_file(&mut files, &path).is_some());
    }
}
