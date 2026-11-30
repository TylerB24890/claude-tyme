use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Scroll;
use eframe::egui;
use egui_commonmark::CommonMarkCache;

use crate::activity::Activity;
use crate::editor::diagnostics::{self, Diagnostic};
use crate::editor::format::Formatter;
use crate::editor::lint::Linter;
use crate::editor::merge::{self, claude_command, merge_prompt, merge_succeeded};
use crate::editor::open_file::{Notice, OpenFile, OpenFiles, SaveOutcome, apply_to_disk};
use crate::git::{RepoInfo, repo_info};
use crate::input::completion;
use crate::input::completion_list::CompletionList;
use crate::input::highlight::{layout_job, load_names, tokenize};
use crate::input::history::{History, parse_claude_history, parse_zsh_history};
use crate::input::input_box::{BoxKind, InputBox};
use crate::input::mode::{ClaudeBox, HideReason, Mode, ModeEvent};
use crate::input::routing::{Route, route_frame, route_toggles};
use crate::layout::TabId;
use crate::lsp::LanguageServers;
use crate::lsp::protocol::{FileEdits, Location};
use crate::project_files;
use crate::render::file_pane::{self, PaneAction};
use crate::render::fonts::TermFonts;
use crate::render::grid_view::GridView;
use crate::render::palette::Palette;
use crate::render::sidebar::{FileRow, TabRow};
use crate::render::theme::{CLAUDE, STATUS_COLOR};
use crate::session::support_dir;
use crate::shell_integration::{self, ShellPaths, submit_bytes, tty_options};
use crate::terminal::keys::{claude_clear_input, claude_submit};
use crate::terminal::session::{GridSize, Session};
use crate::terminal::signals::{ClaudeSignal, Signal};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long typing has to stop before the project's linter looks at the unsaved text.
const LINT_PAUSE: Duration = Duration::from_millis(800);
const CLAUDE_COMMAND: &str = "claude";
const CLAUDE_ICON_SIZE: f32 = 18.0;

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

pub enum TabEvent {
    Exit,
    Title(String),
    ResetTitle,
    Attention,
    FilesChanged,
}

pub struct Tab {
    id: TabId,
    session: Session,
    paths: ShellPaths,
    grid: GridView,
    input: InputBox,
    completion: CompletionList,
    parked: String,
    /// Set by the Claude button until Claude starts, so the box stays usable through startup and keeps its draft.
    launching: bool,
    mode: Mode,
    activity: Activity,
    shell_history: History,
    claude_history: History,
    claude_history_file: PathBuf,
    shell_history_load: Receiver<Vec<String>>,
    claude_history_load: Receiver<Vec<String>>,
    recalled: Option<String>,
    last_prompt: String,
    prompt_restored: bool,
    held: Vec<egui::Event>,
    submit_pending: bool,
    pasted_images: usize,
    names: HashSet<String>,
    /// The shell's PATH, so project tools run the way they would at the prompt even when the app was opened from Finder.
    tool_path: Option<OsString>,
    cwd: PathBuf,
    home: PathBuf,
    repo: Option<RepoInfo>,
    files: OpenFiles,
    markdown: Option<CommonMarkCache>,
    pane_focused: bool,
    merges: usize,
    claude_merges: Vec<ClaudeMerge>,
    formats: Vec<Format>,
    lints: Vec<Lint>,
    last_check: Option<Instant>,
}

impl Tab {
    pub fn spawn(
        ctx: &egui::Context,
        id: TabId,
        home: &Path,
        dir: &Path,
        size: GridSize,
    ) -> io::Result<Tab> {
        let ctx = ctx.clone();
        let dir = start_dir(dir, home);
        let parent_env = std::env::vars().collect();
        let paths = shell_integration::install(&support_dir(home))?;
        let options = tty_options(&paths, &parent_env, dir);
        let session = Session::spawn(&options, size, Arc::new(move || ctx.request_repaint()))?;

        Ok(Tab {
            id,
            session,
            paths,
            grid: GridView::default(),
            input: InputBox::new(egui::Id::unique(("tyme-input", id.0))),
            completion: CompletionList::default(),
            parked: String::new(),
            launching: false,
            mode: Mode::Starting,
            activity: Activity::Idle,
            shell_history: History::new(Vec::new()),
            claude_history: History::new(Vec::new()),
            claude_history_file: home.join(".claude/history.jsonl"),
            shell_history_load: load_history(home.join(".zsh_history"), |bytes| {
                parse_zsh_history(&bytes)
            }),
            claude_history_load: mpsc::channel().1,
            recalled: None,
            last_prompt: String::new(),
            prompt_restored: false,
            held: Vec::new(),
            submit_pending: false,
            pasted_images: 0,
            names: HashSet::new(),
            tool_path: None,
            cwd: dir.to_path_buf(),
            home: home.to_path_buf(),
            repo: repo_info(dir),
            files: OpenFiles::default(),
            markdown: None,
            pane_focused: false,
            merges: 0,
            claude_merges: Vec::new(),
            formats: Vec::new(),
            lints: Vec::new(),
            last_check: None,
        })
    }

    pub fn update(&mut self, ctx: &egui::Context, palette: &Palette) -> Vec<TabEvent> {
        let mut tab_events = Vec::new();
        for event in self.session.events() {
            match event {
                Event::PtyWrite(text) => self.session.write(text.into_bytes()),
                Event::ColorRequest(index, format) => {
                    let rgb = palette.rgb(index, self.session.emulator().term.colors());
                    self.session.write(format(rgb).into_bytes());
                }
                Event::TextAreaSizeRequest(format) => {
                    if let Some(size) = self.grid.size() {
                        self.session.write(format(size.into()).into_bytes());
                    }
                }
                Event::ClipboardStore(_, text) => ctx.copy_text(text),
                Event::Title(title) => tab_events.push(TabEvent::Title(title)),
                Event::ResetTitle => tab_events.push(TabEvent::ResetTitle),
                Event::Exit => tab_events.push(TabEvent::Exit),
                _ => {}
            }
        }

        let was_claude = self.mode.is_claude();
        let was_launching = self.launching;
        let was_status = self.status();
        let mut files_changed = false;
        for signal in self.session.signals() {
            self.activity = self.activity.next(&signal);
            match &signal {
                Signal::Prompt => {
                    self.names = load_names(&self.paths.session_dir.join("names"));
                    self.tool_path = load_path(&self.paths.session_dir.join("path"));
                    self.launching = false;
                }
                Signal::Cwd(path) => self.cwd = path.clone(),
                Signal::Submitted => self.submit_pending = false,
                Signal::Claude(ClaudeSignal::SessionStart) => self.launching = false,
                _ => {}
            }
            if matches!(signal, Signal::Prompt | Signal::Cwd(_)) {
                self.repo = repo_info(&self.cwd);
            }
            files_changed |= matches!(
                signal,
                Signal::Prompt | Signal::Cwd(_) | Signal::Claude(ClaudeSignal::Stop)
            );
            self.mode = self.mode.next(&ModeEvent::Signal(signal));
        }
        if files_changed {
            tab_events.push(TabEvent::FilesChanged);
        }
        let status = self.status();
        if status != was_status && status.needs_attention() {
            tab_events.push(TabEvent::Attention);
        }
        let is_claude = self.mode.is_claude();
        if was_claude != is_claude {
            self.input.swap(ctx, &mut self.parked);
            if is_claude && was_launching {
                let draft = std::mem::take(&mut self.parked);
                self.input.set_text(ctx, draft);
            }
            self.shell_history.reset();
            self.claude_history.reset();
            self.recalled = None;
        }
        if !was_claude && is_claude {
            self.load_claude_history();
        }
        if self.launching && is_claude {
            if trust_prompt_shown(&self.session.screen_text()) {
                self.launching = false;
                self.mode = Mode::Claude(ClaudeBox::Hidden(HideReason::Claude));
            } else if self.mode.waiting_on_user() {
                self.mode = Mode::Claude(ClaudeBox::Visible);
            }
        }
        if let Ok(entries) = self.shell_history_load.try_recv() {
            self.shell_history = History::new(entries);
        }
        if let Ok(entries) = self.claude_history_load.try_recv() {
            self.claude_history = History::new(entries);
        }
        self.check_files(ctx);
        self.finish_merges(ctx);
        self.finish_formats();
        self.run_lints(ctx);
        tab_events
    }

    pub fn route_input(&mut self, ctx: &egui::Context) {
        if self.pane_focused() {
            self.mode = ctx.input_mut(|i| route_toggles(&mut i.events, self.mode));
            return;
        }
        if self
            .recalled
            .as_deref()
            .is_some_and(|recalled| recalled != self.input.text())
        {
            self.history_mut().reset();
            self.recalled = None;
        }
        let term_mode = *self.session.emulator().term.mode();
        let cursor = (self.mode == Mode::Claude(ClaudeBox::Visible))
            .then(|| self.input.cursor(ctx))
            .flatten();
        if self.completion.refresh(self.input.text(), cursor) {
            self.load_files();
        }
        let mut state = self.input.state(ctx);
        state.completing = self.completion.is_open();
        state.suggesting = self.suggestion(ctx).is_some();
        let selection = self.grid.selection_text(&self.session);
        let held = std::mem::take(&mut self.held);
        self.paste_paths(ctx);

        let frame = ctx.input_mut(|i| {
            i.events.splice(0..0, held);
            route_frame(
                &mut i.events,
                self.mode,
                state,
                term_mode,
                selection.is_some(),
            )
        });

        self.mode = frame.mode;
        if frame.copy
            && let Some(text) = selection
        {
            ctx.copy_text(text);
        }
        if !frame.held.is_empty() {
            ctx.request_repaint();
        }
        self.held = frame.held;
        for routed in frame.routes {
            self.apply(ctx, routed);
        }
    }

    /// Routing is skipped while a prompt is open, so the list would otherwise keep showing its last state.
    pub fn close_completion(&mut self) {
        self.completion.refresh(self.input.text(), None);
    }

    pub fn show_completion(&mut self, ui: &egui::Ui, card: egui::Rect, fonts: &TermFonts) {
        if let Some(index) = self.completion.show(ui, card, fonts.regular.clone()) {
            self.accept_completion(ui.ctx(), Some(index));
        }
    }

    pub fn show_strip(&mut self, ui: &mut egui::Ui, fonts: &TermFonts) {
        if self.mode.box_active() {
            let ghost = self.suggestion(ui.ctx());
            let ghost = ghost.as_deref();
            if self.mode.is_claude() {
                self.input.show(ui, BoxKind::Claude, fonts, None, ghost);
                return;
            }
            let font = fonts.regular.clone();
            let (names, cwd, home) = (&self.names, &self.cwd, &self.home);
            let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
                let text = buffer.as_str();
                let tokens = tokenize(text, &|word| is_known(names, cwd, home, word));
                ui.fonts_mut(|f| f.layout_job(layout_job(text, &tokens, font.clone(), wrap_width)))
            };
            let mut run_claude = false;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                run_claude = claude_button(ui, egui::FontId::monospace(CLAUDE_ICON_SIZE)).clicked();
                self.input
                    .show(ui, BoxKind::Shell, fonts, Some(&mut layouter), ghost);
            });
            if run_claude && !self.submit_pending && self.run_shell(CLAUDE_COMMAND) {
                self.launching = true;
            }
            return;
        }
        let status = match self.mode {
            Mode::Claude(ClaudeBox::Hidden(HideReason::Claude)) => {
                "keys go to Claude · Cmd+I for the input box"
            }
            Mode::Shell { box_on: false } | Mode::Claude(ClaudeBox::Hidden(HideReason::Manual)) => {
                "input box off · Cmd+I to turn on"
            }
            _ => "running",
        };
        ui.label(
            egui::RichText::new(status)
                .font(fonts.regular.clone())
                .color(STATUS_COLOR),
        );
    }

    pub fn show_grid(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        palette: &Palette,
        fonts: &TermFonts,
    ) {
        let show_cursor = !self.mode.box_active();
        self.grid
            .show(ui, rect, &mut self.session, palette, fonts, show_cursor);
    }

    /// Returns true when the shown file's close button was clicked; closing may need a prompt, which App owns.
    pub fn show_pane(&mut self, ui: &mut egui::Ui, fonts: &TermFonts) -> bool {
        if let Some(edits) = self.files.shown_mut().and_then(|file| file.edits.take()) {
            self.apply_edits(edits);
        }
        let Some(file) = self.files.shown_mut() else {
            return false;
        };
        let action = file_pane::show(
            ui,
            self.id,
            file,
            self.markdown.get_or_insert_default(),
            fonts.regular.clone(),
            self.pane_focused,
        );
        if file.dirty() {
            file.preview = false;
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
                    return false;
                };
                let before = std::fs::read_to_string(&file.path).unwrap_or_default();
                file.notice = Notice::Merging;
                let path = file.path.clone();
                self.start_merge(ui.ctx(), path, before, prompt);
            }
            PaneAction::FixWithClaude => {
                let prompt = diagnostics::fix_prompt(&file.path, &file.diagnostics);
                self.hand_to_claude(ui.ctx(), prompt);
            }
            PaneAction::Close => return true,
            PaneAction::None => {}
        }
        false
    }

    fn start_merge(&mut self, ctx: &egui::Context, path: PathBuf, before: String, prompt: String) {
        let shell =
            std::env::var_os("SHELL").map_or_else(|| PathBuf::from("/bin/zsh"), PathBuf::from);
        let root = self.project_root();
        let mut command = claude_command(&shell, &[&self.paths.session_dir, &root]);
        command.current_dir(&self.cwd);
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

    fn finish_merges(&mut self, ctx: &egui::Context) {
        for claude_merge in std::mem::take(&mut self.claude_merges) {
            match claude_merge.exited_ok.try_recv() {
                Ok(exited_ok) => self.finish_merge(ctx, &claude_merge, exited_ok),
                Err(TryRecvError::Disconnected) => self.finish_merge(ctx, &claude_merge, false),
                Err(TryRecvError::Empty) => self.claude_merges.push(claude_merge),
            }
        }
    }

    fn finish_merge(&mut self, ctx: &egui::Context, claude_merge: &ClaudeMerge, exited_ok: bool) {
        let Some(file) = merging_file(&mut self.files.files, &claude_merge.path) else {
            return;
        };
        let after = std::fs::read_to_string(&file.path).ok();
        if merge_succeeded(exited_ok, &claude_merge.before, after.as_deref())
            && file.reload().is_ok()
        {
            if let Some(backups) = file.pending.take() {
                let _ = std::fs::remove_file(backups.mine);
                let _ = std::fs::remove_file(backups.base);
            }
            return;
        }
        let reason = if self.hand_to_claude(ctx, claude_merge.prompt.clone()) {
            "Claude couldn't merge. The prompt is in the input box."
        } else {
            "Claude couldn't merge. The prompt was copied to the clipboard."
        };
        if let Some(file) = merging_file(&mut self.files.files, &claude_merge.path) {
            file.notice = Notice::MergeFailed(reason.to_owned());
        }
    }

    /// Returns true when the prompt went into Claude's input box, false when it was copied to the clipboard instead.
    fn hand_to_claude(&mut self, ctx: &egui::Context, prompt: String) -> bool {
        let waiting = self.mode == Mode::Claude(ClaudeBox::Visible) && self.input.text().is_empty();
        if waiting {
            self.input.set_text(ctx, prompt);
        } else {
            ctx.copy_text(prompt);
        }
        waiting
    }

    fn run_lints(&mut self, ctx: &egui::Context) {
        for file in &mut self.files.files {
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
            let Some(linter) = Linter::find(&file.path, self.tool_path.as_deref()) else {
                continue;
            };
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
                    if let Some(file) = self.files.files.iter_mut().find(|f| f.path == lint.path) {
                        diagnostics::replace(&mut file.diagnostics, lint.source, found);
                    }
                }
                Err(TryRecvError::Empty) => self.lints.push(lint),
                Err(TryRecvError::Disconnected) => {}
            }
        }
    }

    pub fn save_shown(&mut self, ctx: &egui::Context) {
        let Some(file) = self.files.shown_mut() else {
            return;
        };
        if self.formats.iter().any(|format| format.path == file.path) {
            return;
        }
        let Some(formatter) = Formatter::find(&file.path, self.tool_path.as_deref()) else {
            self.save(self.files.shown);
            return;
        };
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

    fn save(&mut self, index: usize) {
        self.merges += 1;
        let stem = format!("merge-{}", self.merges);
        save_file(&mut self.files.files[index], &self.paths.session_dir, &stem);
    }

    /// The file is saved either way. A formatted result is dropped when the text was edited while the formatter ran.
    fn finish_formats(&mut self) {
        for format in std::mem::take(&mut self.formats) {
            let formatted = match format.formatted.try_recv() {
                Ok(formatted) => formatted,
                Err(TryRecvError::Disconnected) => Err("the formatter stopped".to_owned()),
                Err(TryRecvError::Empty) => {
                    self.formats.push(format);
                    continue;
                }
            };
            let Some(index) = self
                .files
                .files
                .iter()
                .position(|file| file.path == format.path)
            else {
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
            self.save(index);
            let file = &mut self.files.files[index];
            if let Some(reason) = failed
                && file.notice == Notice::None
            {
                file.notice = Notice::MergeFailed(format!("Saved without formatting: {reason}"));
            }
        }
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
        if let Some(file) = self.files.shown_mut() {
            file.check_disk();
        }
    }

    pub fn fit(&mut self, size: GridSize) {
        self.grid.fit(&mut self.session, size);
    }

    pub fn close(self) -> JoinHandle<()> {
        self.session.close()
    }

    pub fn clear_selection(&mut self) {
        self.session.emulator().term.selection = None;
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn files(&self) -> &OpenFiles {
        &self.files
    }

    pub fn files_mut(&mut self) -> &mut OpenFiles {
        &mut self.files
    }

    /// Makes a server's changes: in the editor for files open in this tab, where they can be undone, and on disk for the rest.
    fn apply_edits(&mut self, edits: FileEdits) {
        let mut failed = None;
        for (path, edits) in edits {
            match self.files.files.iter_mut().find(|file| file.path == path) {
                Some(file) => file.apply_edits(&edits),
                None => {
                    if let Err(err) = apply_to_disk(&path, &edits) {
                        failed = Some(format!("Couldn't change {}: {err}", path.display()));
                    }
                }
            }
        }
        if let (Some(reason), Some(file)) = (failed, self.files.shown_mut()) {
            file.notice = Notice::MergeFailed(reason);
        }
    }

    /// A definition the shown file wants opened, which only the app can do since it owns opening files.
    pub fn take_goto(&mut self) -> Option<Location> {
        self.files.shown_mut()?.goto.take()
    }

    pub fn sync_languages(&mut self, ctx: &egui::Context, servers: &mut LanguageServers) {
        servers.sync(ctx, &mut self.files.files);
    }

    pub fn pane_focused(&self) -> bool {
        self.pane_focused && !self.files.files.is_empty()
    }

    pub fn set_pane_focused(&mut self, focused: bool) {
        self.pane_focused = focused;
    }

    pub fn row(&self) -> TabRow {
        let root = self.repo.as_ref().map(|repo| repo.root.as_path());
        TabRow {
            claude: self.mode.is_claude(),
            label: dir_label(&self.cwd, &self.home),
            branch: self.repo.as_ref().map(|repo| repo.branch.clone()),
            project: project_name(&self.cwd, root, &self.home),
            status: self.status(),
            files: self
                .files
                .files
                .iter()
                .map(|file| FileRow {
                    label: file.label.clone(),
                    dirty: file.dirty(),
                    preview: file.preview,
                })
                .collect(),
            shown_file: (!self.files.files.is_empty()).then_some(self.files.shown),
        }
    }

    pub fn mark_seen(&mut self) {
        self.activity = self.activity.seen();
    }

    fn status(&self) -> Activity {
        if self.mode.waiting_on_user() {
            Activity::NeedsYou
        } else {
            self.activity
        }
    }

    fn apply(&mut self, ctx: &egui::Context, routed: Route) {
        match routed {
            Route::Pty(bytes) | Route::Handoff(bytes) => {
                if self.mode.is_claude()
                    && bytes == b"\x1b"
                    && self.interrupt()
                    && self.input.text().is_empty()
                {
                    self.input.set_text(ctx, self.last_prompt.clone());
                }
                self.write_input(bytes);
            }
            Route::EscToClaude => {
                self.interrupt();
                self.write_input(b"\x1b".to_vec());
            }
            Route::Submit => self.submit(ctx),
            Route::ClearBox => {
                self.input.take();
            }
            Route::HistoryPrev => self.recall(ctx, true),
            Route::HistoryNext => self.recall(ctx, false),
            Route::CompleteUp => self.completion.move_selection(false),
            Route::CompleteDown => self.completion.move_selection(true),
            Route::CompleteAccept => self.accept_completion(ctx, None),
            Route::CompleteClose => self.completion.dismiss(),
            Route::AcceptSuggestion => self.accept_suggestion(ctx),
            Route::Box | Route::Toggle | Route::Ignore => {}
        }
    }

    /// One submit file is shared by every shell submit, so a second one waits until zsh has read the first.
    fn submit(&mut self, ctx: &egui::Context) {
        if self.mode.is_claude() {
            if self.launching {
                return;
            }
            let text = self.input.take();
            if std::mem::take(&mut self.prompt_restored) {
                self.write_input(claude_clear_input(self.last_prompt.lines().count().max(1)));
            }
            self.write_input(claude_submit(&text));
            self.last_prompt.clone_from(&text);
            self.history_mut().push(text);
        } else {
            if self.submit_pending {
                return;
            }
            let text = self.input.take();
            if !self.run_shell(&text) {
                self.input.set_text(ctx, text);
                return;
            }
        }
        self.recalled = None;
    }

    fn run_shell(&mut self, text: &str) -> bool {
        let Ok(bytes) = submit_bytes(&self.paths, text) else {
            return false;
        };
        self.submit_pending = true;
        self.write_input(bytes);
        self.history_mut().push(text.to_owned());
        true
    }

    fn recall(&mut self, ctx: &egui::Context, older: bool) {
        let current = self.input.text().to_owned();
        let history = self.history_mut();
        let entry = if older {
            history.older(&current)
        } else {
            history.newer()
        };
        if let Some(entry) = entry.map(str::to_owned) {
            self.input.set_text(ctx, entry.clone());
            self.recalled = Some(entry);
        }
    }

    fn suggestion(&self, ctx: &egui::Context) -> Option<String> {
        let text = self.input.text();
        if self.recalled.is_some()
            || self.completion.is_open()
            || self.input.cursor(ctx) != Some(text.chars().count())
        {
            return None;
        }
        let history = match self.mode {
            Mode::Claude(_) => &self.claude_history,
            _ => &self.shell_history,
        };
        history.suggest(text).map(str::to_owned)
    }

    fn accept_suggestion(&mut self, ctx: &egui::Context) {
        if let Some(rest) = self.suggestion(ctx) {
            let text = format!("{}{rest}", self.input.text());
            self.input.set_text(ctx, text);
        }
    }

    fn history_mut(&mut self) -> &mut History {
        match self.mode {
            Mode::Claude(_) => &mut self.claude_history,
            _ => &mut self.shell_history,
        }
    }

    fn load_claude_history(&mut self) {
        let cwd = self.cwd.clone();
        self.claude_history_load = load_history(self.claude_history_file.clone(), move |bytes| {
            parse_claude_history(&String::from_utf8_lossy(&bytes), &cwd)
        });
    }

    fn load_files(&mut self) {
        let (root, entries) = self.list_files();
        self.completion.load(root, entries);
    }

    pub fn project_root(&self) -> PathBuf {
        self.repo
            .as_ref()
            .map_or_else(|| self.cwd.clone(), |repo| repo.root.clone())
    }

    pub fn in_repo(&self) -> bool {
        self.repo.is_some()
    }

    pub fn list_files(&self) -> (PathBuf, Receiver<Vec<completion::Entry>>) {
        let root = self.project_root();
        let in_repo = self.in_repo();
        let (job_root, cwd) = (root.clone(), self.cwd.clone());
        let entries = in_background(move || {
            completion::entries(&job_root, &cwd, &project_files::list(&job_root, in_repo))
        });
        (root, entries)
    }

    /// A clicked row is accepted after the text edit ran this frame, so the text may already be shorter than the range.
    fn accept_completion(&mut self, ctx: &egui::Context, index: Option<usize>) {
        if let Some((range, text)) = self.completion.accept(index)
            && range.end <= self.input.text().chars().count()
        {
            self.input.replace(ctx, range, &text);
        }
    }

    /// Claude Code runs no Stop hook when Escape interrupts a turn, so nothing else would end Working.
    /// It also puts the cancelled prompt back in its own input, under the box, where the next submit would append to it.
    fn interrupt(&mut self) -> bool {
        let working = self.activity == Activity::Working;
        if working {
            self.activity = Activity::Idle;
            self.prompt_restored = true;
        }
        working
    }

    fn write_input(&mut self, bytes: Vec<u8>) {
        self.session.emulator().term.scroll_display(Scroll::Bottom);
        self.session.write(bytes);
    }

    /// Dropped files and pasted images become a paste of their paths, which Claude Code reads as attachments.
    fn paste_paths(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|i| {
            for event in &mut i.events {
                if let egui::Event::PasteImage(pasted) = event
                    && let Ok(path) = self.save_image(pasted)
                {
                    *event = egui::Event::Paste(escape_paths(&[path]));
                }
            }
            let dropped: Vec<PathBuf> = i
                .raw
                .dropped_files
                .drain(..)
                .map(|file| file.path().to_path_buf())
                .collect();
            if !dropped.is_empty() {
                i.events.push(egui::Event::Paste(escape_paths(&dropped)));
            }
        });
    }

    fn save_image(&mut self, pasted: &egui::ColorImage) -> image::ImageResult<PathBuf> {
        self.pasted_images += 1;
        let path = self
            .paths
            .session_dir
            .join(format!("pasted-{}.png", self.pasted_images));
        let rgba: Vec<u8> = pasted
            .pixels
            .iter()
            .flat_map(|pixel| pixel.to_srgba_unmultiplied())
            .collect();
        image::save_buffer(
            &path,
            &rgba,
            pasted.width() as u32,
            pasted.height() as u32,
            image::ColorType::Rgba8,
        )?;
        Ok(path)
    }
}

fn save_failed(err: &io::Error) -> Notice {
    Notice::MergeFailed(format!("Couldn't save: {err}"))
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

/// Escaped with backslashes like Terminal.app does on a drop, since that is what Claude Code expects to receive.
fn escape_paths(paths: &[PathBuf]) -> String {
    let mut text = String::new();
    for path in paths {
        for c in path.to_string_lossy().chars() {
            if !(c.is_alphanumeric() || "/._-+,:@%=".contains(c)) {
                text.push('\\');
            }
            text.push(c);
        }
        text.push(' ');
    }
    text
}

pub fn dir_label(dir: &Path, home: &Path) -> String {
    if dir == home {
        return "~".to_owned();
    }
    dir.file_name().map_or_else(
        || "/".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// A tab can't start in a folder that has been deleted, so it starts in home instead.
fn start_dir<'a>(dir: &'a Path, home: &'a Path) -> &'a Path {
    if dir.is_dir() { dir } else { home }
}

fn load_path(file: &Path) -> Option<OsString> {
    let path = std::fs::read_to_string(file).ok()?;
    Some(path.trim_end_matches('\n').into())
}

/// History files can be large, so they are read and parsed off the UI thread.
fn load_history(
    path: PathBuf,
    parse: impl FnOnce(Vec<u8>) -> Vec<String> + Send + 'static,
) -> Receiver<Vec<String>> {
    in_background(move || std::fs::read(&path).map(parse).unwrap_or_default())
}

pub(crate) fn in_background<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(job());
    });
    receiver
}

pub fn project_name(dir: &Path, repo_root: Option<&Path>, home: &Path) -> String {
    dir_label(repo_root.unwrap_or(dir), home)
}

fn is_known(names: &HashSet<String>, cwd: &Path, home: &Path, word: &str) -> bool {
    if names.contains(word) {
        return true;
    }
    let path = match word.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => cwd.join(word),
    };
    word.contains('/') && path.exists()
}

/// Claude's folder-trust screen fires no hook, so it is spotted by its text.
fn trust_prompt_shown(screen: &str) -> bool {
    screen.contains("I trust this folder")
}

fn claude_button(ui: &mut egui::Ui, font: egui::FontId) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(font.size, font.size), egui::Sense::click());
    let color = if response.hovered() {
        CLAUDE
    } else {
        STATUS_COLOR
    };
    ui.painter()
        .text(rect.center(), egui::Align2::CENTER_CENTER, "✳", font, color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Run claude")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;

    #[test]
    fn trust_prompt_is_spotted_by_its_choice_text() {
        assert!(trust_prompt_shown(
            "Quick safety check\n> 1. Yes, I trust this folder\n  2. No, exit"
        ));
        assert!(!trust_prompt_shown("Welcome to Claude Code\n> "));
    }

    #[test]
    fn escape_paths_backslashes_shell_characters() {
        let paths = [
            PathBuf::from("/Users/me/Screen Shot (1).png"),
            PathBuf::from("/tmp/it's.txt"),
            PathBuf::from("/tmp/résumé-v2.pdf"),
        ];
        assert_eq!(
            escape_paths(&paths),
            "/Users/me/Screen\\ Shot\\ \\(1\\).png /tmp/it\\'s.txt /tmp/résumé-v2.pdf "
        );
    }

    fn conflicted_file(dir: &Path, name: &str) -> OpenFile {
        let path = dir.join(name);
        std::fs::write(&path, "one\n").unwrap();
        let mut file = OpenFile::open(path.clone(), name.into()).unwrap();
        file.set_text("mine\n");
        std::fs::write(&path, "theirs\n").unwrap();
        file
    }

    #[test]
    fn save_file_keeps_backups_on_each_file() {
        let dir = fixture("save-conflict");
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
        let dir = fixture("save-merging");
        let mut file = conflicted_file(&dir, "a.md");
        file.notice = Notice::Merging;
        save_file(&mut file, &dir, "merge-1");
        assert_eq!(file.notice, Notice::Merging);
        assert!(file.pending.is_none());
        assert!(!dir.join("merge-1-mine.md").exists());
    }

    #[test]
    fn save_file_reports_a_write_error() {
        let dir = fixture("save-error");
        let path = dir.join("gone/a.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "one\n").unwrap();
        let mut file = OpenFile::open(path.clone(), "a.md".into()).unwrap();
        file.set_text("mine\n");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        save_file(&mut file, &dir, "merge-1");
        assert!(file.pending.is_none());
        assert!(
            matches!(&file.notice, Notice::MergeFailed(text) if text.starts_with("Couldn't save: "))
        );
    }

    #[test]
    fn merge_prompt_for_backs_up_the_current_text() {
        let dir = fixture("merge-prompt");
        let mut file = conflicted_file(&dir, "a.md");
        save_file(&mut file, &dir, "merge-1");
        file.set_text("mine, then more\n");
        assert!(merge_prompt_for(&mut file).is_some());
        let mine = file.pending.unwrap().mine;
        assert_eq!(std::fs::read_to_string(mine).unwrap(), "mine, then more\n");
    }

    #[test]
    fn merge_prompt_for_reports_a_backup_write_error() {
        let dir = fixture("merge-prompt-error");
        let mut file = conflicted_file(&dir, "a.md");
        save_file(&mut file, &dir, "merge-1");
        std::fs::remove_file(&file.pending.as_ref().unwrap().mine).unwrap();
        std::fs::create_dir(&file.pending.as_ref().unwrap().mine).unwrap();
        assert!(merge_prompt_for(&mut file).is_none());
        assert!(matches!(&file.notice, Notice::MergeFailed(_)));
    }

    #[test]
    fn merging_file_ignores_files_not_merging() {
        let dir = fixture("merging-file");
        let mut files = vec![conflicted_file(&dir, "a.md")];
        let path = files[0].path.clone();
        assert!(merging_file(&mut files, &path).is_none());
        files[0].notice = Notice::Merging;
        assert!(merging_file(&mut files, &path).is_some());
    }

    #[test]
    fn dir_label_cases() {
        let home = Path::new("/Users/me");
        assert_eq!(dir_label(home, home), "~");
        assert_eq!(dir_label(Path::new("/"), home), "/");
        assert_eq!(dir_label(Path::new("/Users/me/www/proj"), home), "proj");
    }

    #[test]
    fn project_name_prefers_repo_root() {
        let home = Path::new("/Users/me");
        assert_eq!(
            project_name(
                Path::new("/Users/me/www/proj/src"),
                Some(Path::new("/Users/me/www/proj")),
                home
            ),
            "proj"
        );
        assert_eq!(project_name(Path::new("/tmp/x"), None, home), "x");
    }

    #[test]
    fn is_known_expands_tilde_paths() {
        let home = fixture("known");
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::write(home.join("bin/tool"), "").unwrap();
        let names = HashSet::new();
        assert!(is_known(&names, Path::new("/"), &home, "~/bin/tool"));
        assert!(!is_known(&names, Path::new("/"), &home, "~/bin/missing"));
    }

    #[test]
    fn start_dir_falls_back_to_home_when_dir_is_gone() {
        let home = std::env::temp_dir();
        let gone = home.join("tyme-term-no-such-dir");
        assert_eq!(start_dir(&gone, &home), home.as_path());
        assert_eq!(start_dir(&home, Path::new("/")), home.as_path());
    }

    #[test]
    fn load_history_parses_the_file() {
        let path = fixture("hist").join("history");
        std::fs::write(&path, "ls\npwd\n").unwrap();
        let entries = load_history(path, |bytes| parse_zsh_history(&bytes));
        assert_eq!(entries.recv().unwrap(), vec!["ls", "pwd"]);
    }

    #[test]
    fn load_history_of_a_missing_file_is_empty() {
        let path = std::env::temp_dir().join("tyme-term-no-such-history");
        let entries = load_history(path, |bytes| parse_zsh_history(&bytes));
        assert!(entries.recv().unwrap().is_empty());
    }

    #[test]
    fn in_background_sends_the_job_result() {
        assert_eq!(in_background(|| 2 + 2).recv().unwrap(), 4);
    }
}
