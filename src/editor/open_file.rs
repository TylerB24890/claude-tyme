use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use super::command::word_at;
use super::command::{self, Command};
use super::conflicts::{self, Accept, Conflict};
use super::diagnostics::{self, Diagnostic};
use super::document::{After, Edit, Kind};
use super::document::{Applied, Document, Selection, char_index};
use super::find::Find;
use super::folds::Folds;
use super::merge::{self, Backups, Merge};
use super::suggest::{Suggestions, asks_for_completions};
use super::syntax::Syntax;
use super::wrap::{RowEdge, Wrap};
use crate::changes::{Diff, DiffRow};
use crate::editor::review::Comment;
use crate::language_servers::protocol::{Action, FileEdits, Location, TextEdit};
use crate::language_servers::{Answer, Ask};

pub const MAX_OPEN_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ViewMode {
    Preview,
    Markdown,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Notice {
    None,
    ChangedOnDisk,
    Deleted,
    Conflict,
    Merging,
    Error(String),
    /// The project has its own lint or format tools, which won't run until it is trusted.
    Untrusted(PathBuf),
}

#[derive(PartialEq, Debug)]
pub enum SaveOutcome {
    Saved,
    Merged,
    Conflict(Backups),
}

pub struct OpenFile {
    pub path: PathBuf,
    pub label: String,
    pub doc: Document,
    pub syntax: Syntax,
    pub folds: Folds,
    pub wrap: Wrap,
    /// Moves up or down by screen rows, waiting for the editor to carry them out, since only it knows where lines wrap. The flag extends the selection.
    pub vertical: Vec<(isize, bool)>,
    /// Moves to the start or end of the caret's screen row, waiting for the editor for the same reason. The flag extends the selection.
    pub edges: Vec<(RowEdge, bool)>,
    pub find: Option<Find>,
    /// Set when the cursor moved, so the editor scrolls it into view on the next frame.
    pub reveal: bool,
    /// Text an input method is still composing, shown at the cursor until it is committed.
    pub composing: String,
    /// What the editor wants a language server to tell it, and the latest reply. The servers pick the question up and leave the answer here.
    pub ask: Option<Ask>,
    pub answer: Option<Answer>,
    /// The characters after which the file's server wants to be asked for completions, once it has said.
    pub triggers: Option<Vec<char>>,
    pub suggestions: Option<Suggestions>,
    /// What a server said about the symbol at a character offset, shown while the pointer stays on it.
    pub hover: Option<(usize, String)>,
    /// A definition in another file, waiting for the app to open it.
    pub goto: Option<Location>,
    /// Changes a server wants made, waiting for the tab to apply them, since they can reach other files.
    pub edits: Option<FileEdits>,
    /// The new name being typed for the symbol at the cursor.
    pub renaming: Option<String>,
    /// What a server offered to do at the cursor, and which offer is highlighted.
    pub actions: Option<(Vec<Action>, usize)>,
    pub mode: ViewMode,
    pub notice: Notice,
    pub pending: Option<Backups>,
    /// A preview file is replaced by the next preview open, until it is edited or opened again to keep.
    pub preview: bool,
    /// Set for a read-only view of a file's changes, one entry per line, which nothing saves or sends to a server.
    pub diff: Option<Vec<DiffRow>>,
    /// Review comments on a diff view, kept until they are sent to Claude.
    pub comments: Vec<Comment>,
    /// The comment being typed on a diff view. It stays open, text and all, until it is added or cancelled.
    pub commenting: Option<Comment>,
    /// The saved comment the comment box is changing. It stays as it was if the box is cancelled.
    pub editing: Option<Comment>,
    /// A saved comment to send to Claude on its own, taken off the diff view.
    pub sending: Option<Comment>,
    /// Merge conflicts in the text, found again when the revision changes.
    pub conflicts: Vec<Conflict>,
    conflicts_at: Option<u64>,
    /// A conflict was resolved and the file should be saved.
    pub save_due: bool,
    pub diagnostics: Vec<Diagnostic>,
    /// Set whenever the text matches the disk again, which is when the project's linter should look at it.
    pub lint_due: bool,
    /// The revision the linter last looked at, so it runs again once typing pauses on a newer one.
    pub linted: Option<u64>,
    /// When the text last changed, so work that follows typing can wait for a pause.
    pub edited: Instant,
    base: String,
    /// The revision that matched the disk, which lets an untouched file skip comparing its text.
    clean: u64,
    modified: Option<SystemTime>,
}

impl OpenFile {
    pub fn open(path: PathBuf, label: String) -> io::Result<OpenFile> {
        let meta = fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        if meta.len() > MAX_OPEN_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "file is larger than the open limit",
            ));
        }
        let text = fs::read_to_string(&path)?;
        let modified = modified_time(&path);
        let mode = if is_markdown(&path) {
            ViewMode::Preview
        } else {
            ViewMode::Markdown
        };
        Ok(OpenFile {
            mode,
            modified,
            ..OpenFile::new(path, label, text)
        })
    }

    pub fn diff_view(path: PathBuf, label: String, diff: Diff) -> OpenFile {
        OpenFile {
            lint_due: false,
            preview: true,
            syntax: Syntax::for_diff(&path, &diff),
            diff: Some(diff.rows),
            ..OpenFile::new(path, label, diff.text)
        }
    }

    fn new(path: PathBuf, label: String, text: String) -> OpenFile {
        OpenFile {
            doc: Document::new(&text),
            syntax: Syntax::for_file(&path),
            folds: Folds::default(),
            wrap: Wrap::default(),
            vertical: Vec::new(),
            edges: Vec::new(),
            find: None,
            reveal: false,
            composing: String::new(),
            ask: None,
            answer: None,
            triggers: None,
            suggestions: None,
            hover: None,
            goto: None,
            edits: None,
            renaming: None,
            actions: None,
            diagnostics: Vec::new(),
            lint_due: true,
            linted: None,
            edited: Instant::now(),
            clean: 0,
            path,
            label,
            base: text,
            mode: ViewMode::Markdown,
            notice: Notice::None,
            pending: None,
            preview: false,
            diff: None,
            comments: Vec::new(),
            commenting: None,
            editing: None,
            sending: None,
            conflicts: Vec::new(),
            conflicts_at: None,
            save_due: false,
            modified: None,
        }
    }

    /// The whole text as one string, for saving and for the tools that read it that way.
    pub fn text(&mut self) -> &str {
        self.doc.text()
    }

    pub fn run(&mut self, command: Command) {
        let applied = command::run(&mut self.doc, command, &self.path);
        self.reveal = true;
        self.absorb(&applied);
    }

    /// Types text at every cursor, and asks for completions when it is the kind of text that calls for them.
    pub fn type_text(&mut self, text: String) {
        let asks = asks_for_completions(&text, self.triggers.as_deref().unwrap_or_default());
        let names = text.chars().all(super::suggest::is_word);
        self.run(Command::Insert(text));
        if asks && (self.suggestions.is_none() || !names) {
            self.suggestions = None;
            self.ask = Some(Ask::Completion(self.doc.primary().head));
        }
    }

    /// Puts the chosen completion in place of what was typed of the word.
    pub fn accept_suggestion(&mut self, index: usize) {
        let head = self.doc.primary().head;
        let chosen = self
            .suggestions
            .take()
            .and_then(|suggestions| suggestions.accept(self.doc.rope(), head, index));
        if let Some((range, text)) = chosen {
            let applied = self
                .doc
                .edit(Kind::Other, vec![Edit { range, text }], After::Carets);
            self.reveal = true;
            self.absorb(&applied);
        }
    }

    /// Takes what a language server answered and turns it into what the editor shows.
    pub fn take_answer(&mut self) {
        let head = self.doc.primary().head;
        match self.answer.take() {
            Some(Answer::Completion { at, items }) if at <= head => {
                let suggestions = Suggestions::new(self.doc.rope(), at, items);
                let fits = |s: &Suggestions| s.matching(self.doc.rope(), head).is_some();
                self.suggestions = suggestions.filter(fits);
            }
            Some(Answer::Hover { at, text }) => self.hover = Some((at, text)),
            Some(Answer::Edits(edits)) => self.edits = Some(edits),
            Some(Answer::Actions(offered)) if !offered.is_empty() => {
                self.actions = Some((offered, 0));
            }
            Some(Answer::Definition(found)) => {
                let Some(location) = found.into_iter().next() else {
                    return;
                };
                if location.path == self.path {
                    self.go_to(location.line, location.column);
                } else {
                    self.goto = Some(location);
                }
            }
            _ => {}
        }
    }

    /// Opens the rename field with the name at the cursor in it.
    pub fn start_rename(&mut self) {
        let rope = self.doc.rope();
        let word = word_at(rope, self.doc.primary().head);
        let name = rope.slice(word).to_string();
        let named = name.chars().all(super::suggest::is_word)
            && name.starts_with(|first: char| !first.is_ascii_digit());
        if named {
            self.renaming = Some(name);
        }
    }

    /// Asks what the server can do about the selection, or about the cursor's line when nothing is selected, which is where a problem's fix is offered.
    pub fn ask_for_actions(&mut self) {
        let rope = self.doc.rope();
        let range = self.doc.primary().range();
        let line = rope.char_to_line(range.start);
        let whole_line = rope.line_to_char(line)..command::at_column(rope, line, usize::MAX);
        let range = if range.is_empty() { whole_line } else { range };
        self.ask = Some(Ask::Actions(range.start, range.end));
    }

    /// Opens find with the selected text as the query when it is on one line.
    pub fn open_find(&mut self) {
        let selected = command::selected_text(&self.doc);
        let find = self.find.get_or_insert_with(Find::default);
        if !selected.is_empty() && !selected.contains('\n') {
            find.query = selected;
        }
    }

    pub fn step_find(&mut self, forward: bool) {
        let Some(find) = &mut self.find else {
            return;
        };
        find.refresh(&mut self.doc);
        let range = self.doc.primary().range();
        let found = if forward {
            find.next(range.end)
        } else {
            find.previous(range.start)
        };
        if let Some(found) = found {
            self.doc
                .set_selections(vec![Selection::new(found.start, found.end)]);
            self.reveal = true;
        }
    }

    /// Carries out the highlighted offer: its changes are applied if the server sent them, and asked for otherwise.
    pub fn choose_action(&mut self, index: usize) {
        let Some((mut offered, _)) = self.actions.take() else {
            return;
        };
        if index >= offered.len() {
            return;
        }
        let action = offered.swap_remove(index);
        match action.edits {
            Some(edits) => self.edits = Some(edits),
            None => self.ask = Some(Ask::Resolve(action)),
        }
    }

    /// Makes a server's replacements in this file as one undoable edit.
    pub fn apply_edits(&mut self, edits: &[TextEdit]) {
        let applied = apply(&mut self.doc, edits);
        self.absorb(&applied);
    }

    /// Moves the cursor to a line and UTF-16 column and scrolls there.
    pub fn go_to(&mut self, line: usize, column: usize) {
        let rope = self.doc.rope();
        let at = char_index(rope, line, column);
        self.doc.set_selections(vec![Selection::caret(at)]);
        self.reveal = true;
    }

    pub fn refresh_conflicts(&mut self) {
        let revision = self.doc.revision();
        if self.conflicts_at != Some(revision) {
            self.conflicts = conflicts::find(self.doc.rope());
            self.conflicts_at = Some(revision);
        }
    }

    /// Replaces a conflict with the chosen side as one undoable edit, then asks for a save.
    pub fn accept(&mut self, index: usize, accept: Accept) {
        let edit = self.conflicts[index].resolve(self.doc.rope(), accept);
        let applied = self.doc.edit(Kind::Other, vec![edit], After::Mapped);
        self.absorb(&applied);
        self.save_due = true;
    }

    pub fn set_text(&mut self, text: &str) {
        let applied = self.doc.set_text(text);
        self.absorb(&applied);
    }

    /// Everything that is tied to positions in the text follows each edit: highlighting, problems and folds.
    fn absorb(&mut self, applied: &[Applied]) {
        for edit in applied {
            self.syntax.edited(edit);
            diagnostics::shift(
                &mut self.diagnostics,
                edit.line,
                edit.lines_removed,
                edit.lines_added,
            );
            self.folds
                .shift(edit.line, edit.lines_removed, edit.lines_added);
            self.wrap.edited(
                self.doc.rope(),
                edit.line,
                edit.lines_removed,
                edit.lines_added,
            );
        }
        if !applied.is_empty() {
            self.edited = Instant::now();
        }
    }

    pub fn dirty(&self) -> bool {
        self.doc.revision() != self.clean && *self.doc.rope() != self.base.as_str()
    }

    fn has_review(&self) -> bool {
        !self.comments.is_empty() || self.commenting.is_some()
    }

    fn mark_clean(&mut self) {
        self.base = self.doc.text().to_owned();
        self.clean = self.doc.revision();
        self.modified = modified_time(&self.path);
        self.notice = Notice::None;
        self.lint_due = true;
    }

    pub fn check_disk(&mut self) {
        if self.notice == Notice::Merging {
            return;
        }
        if !self.path.exists() {
            if matches!(self.notice, Notice::None | Notice::ChangedOnDisk) {
                self.notice = Notice::Deleted;
            }
            return;
        }
        if modified_time(&self.path) == self.modified {
            return;
        }
        if (self.dirty() || self.reload().is_err())
            && matches!(self.notice, Notice::None | Notice::Deleted)
        {
            self.notice = Notice::ChangedOnDisk;
        }
    }

    pub fn overwrite(&mut self) -> io::Result<()> {
        fs::write(&self.path, self.doc.text())?;
        self.mark_clean();
        Ok(())
    }

    pub fn save(&mut self, scratch: &Path, stem: &str) -> io::Result<SaveOutcome> {
        match fs::read_to_string(&self.path) {
            Ok(disk) if disk != self.base => {}
            Ok(_) => {
                self.overwrite()?;
                return Ok(SaveOutcome::Saved);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.overwrite()?;
                return Ok(SaveOutcome::Saved);
            }
            Err(err) => return Err(err),
        }
        match merge::three_way(scratch, stem, self.doc.text(), &self.base, &self.path)? {
            Merge::Clean(merged) => {
                fs::write(&self.path, &merged)?;
                self.set_text(&merged);
                self.mark_clean();
                Ok(SaveOutcome::Merged)
            }
            Merge::Conflict(backups) => {
                self.notice = Notice::Conflict;
                Ok(SaveOutcome::Conflict(backups))
            }
        }
    }

    pub(crate) fn reload(&mut self) -> io::Result<()> {
        let text = fs::read_to_string(&self.path)?;
        self.set_text(&text);
        self.mark_clean();
        Ok(())
    }
}

#[derive(Default)]
pub struct OpenFiles {
    pub files: Vec<OpenFile>,
    pub shown: usize,
}

impl OpenFiles {
    pub fn position(&self, path: &Path) -> Option<usize> {
        self.files
            .iter()
            .position(|file| file.path == path && file.diff.is_none())
    }

    pub fn diff_position(&self, path: &Path) -> Option<usize> {
        self.files
            .iter()
            .position(|file| file.path == path && file.diff.is_some())
    }

    pub fn find_mut(&mut self, path: &Path) -> Option<&mut OpenFile> {
        self.files
            .iter_mut()
            .find(|file| file.path == path && file.diff.is_none())
    }

    /// Replaces the file's earlier diff view or an unedited preview, so diffs don't pile up.
    pub fn open_diff(&mut self, path: PathBuf, label: String, diff: Diff) {
        match self.diff_position(&path) {
            Some(index) => {
                self.replace_diff(index, path, label, diff);
                self.shown = index;
            }
            None => self.place(OpenFile::diff_view(path, label, diff), true),
        }
    }

    /// Replaces a diff that is still open without bringing it to the front.
    pub fn refresh_diff(&mut self, path: PathBuf, label: String, diff: Diff) {
        if let Some(index) = self.diff_position(&path) {
            self.replace_diff(index, path, label, diff);
        }
    }

    /// An unchanged diff is left alone so its selection survives; a changed one keeps its comments and the comment being typed.
    fn replace_diff(&mut self, index: usize, path: PathBuf, label: String, diff: Diff) {
        let old = &mut self.files[index];
        if old.base == diff.text && old.diff.as_ref() == Some(&diff.rows) {
            return;
        }
        let comments = std::mem::take(&mut old.comments);
        let commenting = old.commenting.take();
        let editing = old.editing.take();
        self.files[index] = OpenFile {
            comments,
            commenting,
            editing,
            ..OpenFile::diff_view(path, label, diff)
        };
    }

    pub fn open(&mut self, path: PathBuf, label: String, preview: bool) -> io::Result<()> {
        if let Some(index) = self.position(&path) {
            self.shown = index;
            self.files[index].preview &= preview;
            return Ok(());
        }
        let mut file = OpenFile::open(path, label)?;
        file.preview = preview;
        self.place(file, preview);
        Ok(())
    }

    /// Shows a file in place of an unedited preview when `replace` is set, otherwise in a new tab.
    fn place(&mut self, file: OpenFile, replace: bool) {
        let replaced = self
            .files
            .iter()
            .position(|open| open.preview && !open.dirty() && !open.has_review())
            .filter(|_| replace);
        match replaced {
            Some(index) => {
                self.files[index] = file;
                self.shown = index;
            }
            None => {
                self.files.push(file);
                self.shown = self.files.len() - 1;
            }
        }
    }

    pub fn close(&mut self, index: usize) {
        if index >= self.files.len() {
            return;
        }
        self.files.remove(index);
        if self.shown > index {
            self.shown -= 1;
        } else if self.shown == index {
            self.shown = index.saturating_sub(1);
        }
        self.shown = self.shown.min(self.files.len().saturating_sub(1));
    }

    /// Points files at or inside `from` to where they now are inside `to`.
    pub fn moved(&mut self, from: &Path, to: &Path, label: impl Fn(&Path) -> String) {
        for file in &mut self.files {
            if let Ok(rest) = file.path.strip_prefix(from) {
                file.path = if rest.as_os_str().is_empty() {
                    to.to_path_buf()
                } else {
                    to.join(rest)
                };
                file.label = label(&file.path);
            }
        }
    }

    /// Files with unsaved edits stay open, so their text isn't lost with the file.
    pub fn close_deleted(&mut self, deleted: &Path) {
        for index in (0..self.files.len()).rev() {
            let file = &self.files[index];
            if file.path.starts_with(deleted) && !file.dirty() {
                self.close(index);
            }
        }
    }

    pub fn shown_mut(&mut self) -> Option<&mut OpenFile> {
        self.files.get_mut(self.shown)
    }

    pub fn has_unsaved(&self) -> bool {
        self.files.iter().any(OpenFile::dirty)
    }
}

/// Makes a server's replacements in a file that isn't open, straight on disk.
pub fn apply_to_disk(path: &Path, edits: &[TextEdit]) -> io::Result<()> {
    let mut document = Document::new(&fs::read_to_string(path)?);
    apply(&mut document, edits);
    fs::write(path, document.text())
}

fn apply(document: &mut Document, edits: &[TextEdit]) -> Vec<Applied> {
    let rope = document.rope();
    let place = |(line, column): (usize, usize)| char_index(rope, line, column);
    let edits = edits
        .iter()
        .map(|edit| {
            let start = place(edit.start);
            Edit {
                range: start..place(edit.end).max(start),
                text: edit.text.clone(),
            }
        })
        .collect();
    document.edit(Kind::Other, edits, After::Mapped)
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

pub fn open_error_text(label: &str, err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::FileTooLarge => format!("{label} is larger than 1 MB."),
        io::ErrorKind::InvalidData => format!("{label} isn't a text file."),
        _ => format!("Couldn't open {label}: {err}"),
    }
}

fn modified_time(path: &std::path::Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::review::LineRef;
    use crate::test_support::{Fixture, fixture, open_file};
    use std::time::Duration;

    fn bump_mtime(path: &Path) {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified + Duration::from_secs(2))
            .unwrap();
    }

    fn open_files(names: &[&str]) -> (Fixture, OpenFiles) {
        let dir = fixture();
        let mut files = OpenFiles::default();
        for file in names {
            let path = dir.join(file);
            fs::write(&path, file).unwrap();
            files.open(path, (*file).into(), false).unwrap();
        }
        (dir, files)
    }

    fn diff_of(text: &str) -> Diff {
        Diff {
            text: text.to_owned(),
            rows: vec![
                DiffRow {
                    kind: crate::changes::LineKind::Added,
                    line: Some(1),
                };
                text.lines().count()
            ],
            ..Diff::default()
        }
    }

    #[test]
    fn a_diff_view_never_matches_the_real_file() {
        let (_dir, mut files) = open_files(&["a.rs"]);
        let path = files.files[0].path.clone();
        files.open_diff(path.clone(), "a.rs".into(), diff_of("x"));
        assert_eq!(files.files.len(), 2);
        assert_eq!(files.position(&path), Some(0));
        assert_eq!(files.diff_position(&path), Some(1));
        assert_eq!(files.shown, 1);
    }

    #[test]
    fn a_commented_diff_is_replaced_only_by_its_own_update() {
        let mut files = OpenFiles::default();
        let path = PathBuf::from("/nowhere/a.rs");
        files.open_diff(path.clone(), "a.rs".into(), diff_of("one"));
        let at = LineRef {
            line: 1,
            removed: false,
        };
        files.files[0].comments.push(Comment {
            from: at,
            to: at,
            text: "rename".into(),
        });
        files.open_diff(path, "a.rs".into(), diff_of("two"));
        assert_eq!(files.files.len(), 1);
        assert_eq!(files.files[0].comments.len(), 1);
        assert_eq!(files.files[0].text(), "two");
        files.open_diff("/nowhere/b.rs".into(), "b.rs".into(), diff_of("x"));
        assert_eq!(files.files.len(), 2);
    }

    #[test]
    fn a_diff_view_is_never_dirty_and_has_a_line_per_row() {
        let diff = diff_of("x\u{c}y\nz");
        let rows = diff.rows.len();
        let file = OpenFile::diff_view("/nowhere/a.rs".into(), "a.rs".into(), diff);
        assert!(!file.dirty());
        assert!(file.preview);
        assert_eq!(file.doc.rope().len_lines(), rows);
    }

    #[test]
    fn opening_twice_shows_the_existing_file() {
        let (_dir, mut files) = open_files(&["a.md", "b.md"]);
        let path = files.files[0].path.clone();
        files.open(path, "a.md".into(), false).unwrap();
        assert_eq!(files.files.len(), 2);
        assert_eq!(files.shown, 0);
    }

    #[test]
    fn a_preview_open_replaces_the_unedited_preview_file() {
        let dir = fixture();
        let (_dir, mut files) = open_files(&["kept.md"]);
        for name in ["a.md", "b.md"] {
            fs::write(dir.join(name), name).unwrap();
        }
        files.open(dir.join("a.md"), "a.md".into(), true).unwrap();
        files.open(dir.join("b.md"), "b.md".into(), true).unwrap();
        let labels: Vec<&str> = files.files.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["kept.md", "b.md"]);
        assert_eq!(files.shown, 1);
    }

    #[test]
    fn an_edited_or_kept_preview_file_stays_open() {
        let dir = fixture();
        for name in ["a.md", "b.md", "c.md"] {
            fs::write(dir.join(name), name).unwrap();
        }
        let mut files = OpenFiles::default();
        files.open(dir.join("a.md"), "a.md".into(), true).unwrap();
        files.files[0].set_text("edited");
        files.open(dir.join("b.md"), "b.md".into(), true).unwrap();
        files.open(dir.join("b.md"), "b.md".into(), false).unwrap();
        files.open(dir.join("c.md"), "c.md".into(), true).unwrap();
        let labels: Vec<&str> = files.files.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["a.md", "b.md", "c.md"]);
        assert!(!files.files[1].preview);
    }

    #[test]
    fn closing_keeps_showing_the_same_file_when_possible() {
        let (_dir, mut files) = open_files(&["a.md", "b.md", "c.md"]);
        assert_eq!(files.shown, 2);
        files.close(0);
        assert_eq!(files.shown, 1);
        assert_eq!(files.files[1].label, "c.md");
        files.close(1);
        assert_eq!(files.shown, 0);
        assert_eq!(files.files[0].label, "b.md");
        files.close(0);
        assert!(files.files.is_empty());
        assert_eq!(files.shown, 0);
        assert!(files.shown_mut().is_none());
    }

    #[test]
    fn closing_an_index_out_of_range_changes_nothing() {
        let (_dir, mut files) = open_files(&["a.md", "b.md"]);
        files.close(5);
        assert_eq!(files.files.len(), 2);
        assert_eq!(files.shown, 1);
    }

    #[test]
    fn has_unsaved_when_any_file_is_dirty() {
        let (_dir, mut files) = open_files(&["a.md", "b.md"]);
        assert!(!files.has_unsaved());
        files.files[1].set_text("edited");
        assert!(files.has_unsaved());
    }

    #[test]
    fn open_reads_text_as_clean_preview() {
        let dir = fixture();
        let mut file = open_file(&dir, "a.md", "# Hi\r\nno final newline");
        assert_eq!(file.text(), "# Hi\r\nno final newline");
        assert_eq!(file.mode, ViewMode::Preview);
        assert!(!file.dirty());
    }

    #[test]
    fn markdown_opens_in_preview_and_other_files_in_the_editor() {
        let dir = fixture();
        for (name, mode) in [
            ("a.md", ViewMode::Preview),
            ("README.MD", ViewMode::Preview),
            ("main.rs", ViewMode::Markdown),
        ] {
            let path = dir.join(name);
            fs::write(&path, "x").unwrap();
            assert_eq!(OpenFile::open(path, name.into()).unwrap().mode, mode);
        }
    }

    #[test]
    fn files_over_the_limit_do_not_open() {
        let dir = fixture();
        let path = dir.join("big.log");
        fs::write(&path, vec![b'a'; MAX_OPEN_BYTES as usize + 1]).unwrap();
        let err = OpenFile::open(path, "big.log".into()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::FileTooLarge);
    }

    #[test]
    fn open_error_text_explains_why() {
        let text = |kind| open_error_text("f.md", &io::Error::new(kind, "gone"));
        let too_large = text(io::ErrorKind::FileTooLarge);
        let not_text = text(io::ErrorKind::InvalidData);
        let other = text(io::ErrorKind::NotFound);
        assert!(
            [&too_large, &not_text, &other]
                .iter()
                .all(|t| t.contains("f.md"))
        );
        assert!(other.contains("gone"));
        assert_ne!(too_large, not_text);
    }

    #[test]
    fn directories_do_not_open() {
        let dir = fixture();
        let err = OpenFile::open(dir.to_path_buf(), "d".into()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn open_fails_on_non_utf8() {
        let dir = fixture();
        let path = dir.join("b.md");
        fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert!(OpenFile::open(path, "b.md".into()).is_err());
    }

    #[test]
    fn overwrite_writes_text_exactly() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        file.set_text("new\r\nline");
        file.overwrite().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\r\nline");
        assert!(!file.dirty());
    }

    #[test]
    fn clean_file_reloads_when_changed_on_disk() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.text(), "claude");
        assert_eq!(file.notice, Notice::None);
        assert!(!file.dirty());
    }

    #[test]
    fn dirty_file_gets_a_notice_instead_of_reloading() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        file.set_text("mine");
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.text(), "mine");
        assert_eq!(file.notice, Notice::ChangedOnDisk);
    }

    #[test]
    fn deleted_file_gets_a_notice() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        fs::remove_file(&path).unwrap();
        file.check_disk();
        assert_eq!(file.notice, Notice::Deleted);
        assert_eq!(file.text(), "old");
    }

    #[test]
    fn deleted_file_keeps_a_merging_notice() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        file.notice = Notice::Merging;
        fs::remove_file(&path).unwrap();
        file.check_disk();
        assert_eq!(file.notice, Notice::Merging);
    }

    #[test]
    fn clean_merging_file_keeps_its_notice_when_disk_changes() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        file.notice = Notice::Merging;
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.notice, Notice::Merging);
        assert_eq!(file.text(), "old");
    }

    #[test]
    fn dirty_check_keeps_a_conflict_notice() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "old");
        file.set_text("mine");
        file.notice = Notice::Conflict;
        fs::write(&path, "claude").unwrap();
        bump_mtime(&path);
        file.check_disk();
        assert_eq!(file.notice, Notice::Conflict);
    }

    #[test]
    fn save_writes_when_disk_matches_base() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "a");
        file.set_text("b");
        assert_eq!(file.save(&dir, "s1").unwrap(), SaveOutcome::Saved);
        assert_eq!(fs::read_to_string(&path).unwrap(), "b");
    }

    #[test]
    fn save_merges_content_change_even_with_same_mtime() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "a\nb\nc\n");
        let recorded = fs::metadata(&path).unwrap().modified().unwrap();
        file.set_text("A\nb\nc\n");
        fs::write(&path, "a\nb\nC\n").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(recorded)
            .unwrap();
        assert_eq!(file.save(&dir, "s2").unwrap(), SaveOutcome::Merged);
        assert_eq!(fs::read_to_string(&path).unwrap(), "A\nb\nC\n");
        assert_eq!(file.text(), "A\nb\nC\n");
        assert!(!file.dirty());
    }

    #[test]
    fn save_reports_conflict_without_writing() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "a\n");
        file.set_text("mine\n");
        fs::write(&path, "theirs\n").unwrap();
        assert!(matches!(
            file.save(&dir, "s3").unwrap(),
            SaveOutcome::Conflict(_)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs\n");
        assert_eq!(file.notice, Notice::Conflict);
    }

    #[test]
    fn save_recreates_a_deleted_file() {
        let dir = fixture();
        let path = dir.join("a.md");
        let mut file = open_file(&dir, "a.md", "a");
        fs::remove_file(&path).unwrap();
        file.set_text("x");
        assert_eq!(file.save(&dir, "s4").unwrap(), SaveOutcome::Saved);
        assert_eq!(fs::read_to_string(&path).unwrap(), "x");
    }

    #[test]
    fn server_edits_apply_to_open_files_and_to_files_on_disk() {
        let dir = fixture();
        let path = dir.join("a.ts");
        fs::write(&path, "const old = 1;\nuse(old);\n").unwrap();
        let edit = |line, text: &str| TextEdit {
            start: (line, if line == 0 { 6 } else { 4 }),
            end: (line, if line == 0 { 9 } else { 7 }),
            text: text.to_owned(),
        };
        let edits = [edit(1, "fresh"), edit(0, "fresh")];
        apply_to_disk(&path, &edits).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "const fresh = 1;\nuse(fresh);\n"
        );

        let mut file = OpenFile::open(path, "a.ts".into()).unwrap();
        let back = [edit(0, "x"), edit(1, "x")];
        file.apply_edits(&back[..1]);
        assert_eq!(file.text(), "const xsh = 1;\nuse(fresh);\n");
        assert!(file.dirty());
        file.run(Command::Undo);
        assert!(!file.dirty());
        assert!(apply_to_disk(&dir.join("missing.ts"), &edits).is_err());
    }

    #[test]
    fn renaming_starts_from_the_name_at_the_cursor() {
        let dir = fixture();
        let mut file = open_file(&dir, "a.ts", "const total = 1;");
        file.doc.set_selections(vec![Selection::caret(8)]);
        file.start_rename();
        assert_eq!(file.renaming.as_deref(), Some("total"));
        file.renaming = None;
        file.doc.set_selections(vec![Selection::caret(14)]);
        file.start_rename();
        assert_eq!(file.renaming, None);
    }

    #[test]
    fn moved_repoints_files_inside_a_renamed_folder() {
        let (dir, mut files) = open_files(&["a.rs", "b.rs"]);
        let label = |path: &Path| path.to_string_lossy().into_owned();
        files.moved(&dir.join("a.rs"), &dir.join("sub/c.rs"), label);
        assert_eq!(files.files[0].path, dir.join("sub/c.rs"));
        assert_eq!(files.files[0].label, label(&dir.join("sub/c.rs")));
        assert_eq!(files.files[1].path, dir.join("b.rs"));
        files.moved(&dir.join("sub"), &dir.join("lib"), label);
        assert_eq!(files.files[0].path, dir.join("lib/c.rs"));
    }

    #[test]
    fn close_deleted_keeps_files_with_unsaved_edits() {
        let (dir, mut files) = open_files(&["a.rs", "b.rs", "c.rs"]);
        files.files[1].type_text("edit".into());
        files.close_deleted(&dir);
        assert_eq!(files.files.len(), 1);
        assert_eq!(files.files[0].path, dir.join("b.rs"));
    }
}
