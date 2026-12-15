use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::Instant;

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Scroll;
use eframe::egui;

use crate::activity::{self, Activity};
use crate::background::in_background;
use crate::changes::{self, View};
use crate::claude_stats::{ClaudeStats, Usage};
use crate::editor::merge::claude_command;
use crate::editor::open_file::OpenFiles;
use crate::git::{RepoInfo, repo_info};
use crate::input::completion;
use crate::input::completion_list::CompletionList;
use crate::input::highlight::{Token, layout_job, load_names, tokenize};
use crate::input::history::{History, parse_claude_history, parse_zsh_history};
use crate::input::input_box::{BoxKind, InputBox};
use crate::input::mode::{ClaudeBox, HideReason, Mode, ModeEvent, tool_done_elsewhere};
use crate::input::routing::Shortcut;
use crate::input::routing::{Route, route_frame, route_toggles};
use crate::language_servers::protocol::Location;
use crate::language_servers::{Ask, LanguageServers};
use crate::layout::TabId;
use crate::pane::{Pane, PaneRequest};
use crate::project_files;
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
use crate::trust::Trust;

const CLAUDE_COMMAND: &str = "claude";
const CLAUDE_ICON_SIZE: f32 = 18.0;
const BRANCH_COMMANDS: [&str; 12] = [
    "checkout",
    "switch",
    "merge",
    "rebase",
    "branch",
    "push",
    "pull",
    "log",
    "diff",
    "reset",
    "show",
    "cherry-pick",
];
/// The word after these names a branch that doesn't exist yet.
const NEW_BRANCH_FLAGS: [&str; 4] = ["-b", "-B", "-c", "-C"];

pub enum TabEvent {
    Exit,
    Title(String),
    ResetTitle,
    Attention,
    FilesChanged,
    ToolDone,
    Saved,
    /// Claude asked to show a file, at a line counted from 1.
    Open(PathBuf, usize),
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
    stats: ClaudeStats,
    /// What Claude is waiting for, or why its last turn failed, shown in the tab's row.
    note: Option<String>,
    asker: String,
    asked_call: String,
    pub changes_view: View,
    /// Where Claude works when that isn't the shell's folder, such as the worktree `claude -w` makes. The tab's project follows it until the shell prompt is back.
    claude_dir: Option<PathBuf>,
    /// A Claude command to run once the shell shows its first prompt, for a tab opened to run one.
    pending_claude: Option<String>,
    shell_history: History,
    claude_history: History,
    claude_history_file: PathBuf,
    shell_history_load: Receiver<Vec<String>>,
    claude_history_load: Receiver<Vec<String>>,
    recalled: Option<String>,
    claude_suggestion: Option<String>,
    last_prompt: String,
    prompt_restored: bool,
    held: Vec<egui::Event>,
    submit_pending: bool,
    pasted_images: usize,
    names: HashSet<String>,
    branches: Vec<String>,
    branches_load: Receiver<Vec<String>>,
    /// The shell's PATH, so project tools run the way they would at the prompt even when the app was opened from Finder.
    tool_path: Option<OsString>,
    cwd: PathBuf,
    home: PathBuf,
    repo: Option<RepoInfo>,
    pane: Pane,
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
        let parent_env = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        let paths = shell_integration::install(&support_dir(home))?;
        let options = tty_options(&paths, &parent_env, dir);
        let session = Session::spawn(
            &options,
            size,
            Arc::new(move || ctx.request_repaint()),
            &paths.token,
            &paths.events(),
        )?;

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
            stats: ClaudeStats::default(),
            note: None,
            asker: String::new(),
            asked_call: String::new(),
            changes_view: View::default(),
            claude_dir: None,
            pending_claude: None,
            shell_history: History::new(Vec::new()),
            claude_history: History::new(Vec::new()),
            claude_history_file: home.join(".claude/history.jsonl"),
            shell_history_load: load_history(home.join(".zsh_history"), |bytes| {
                parse_zsh_history(&bytes)
            }),
            claude_history_load: mpsc::channel().1,
            recalled: None,
            claude_suggestion: None,
            last_prompt: String::new(),
            prompt_restored: false,
            held: Vec::new(),
            submit_pending: false,
            pasted_images: 0,
            names: HashSet::new(),
            branches: Vec::new(),
            branches_load: mpsc::channel().1,
            tool_path: None,
            cwd: dir.to_path_buf(),
            home: home.to_path_buf(),
            repo: repo_info(dir),
            pane: Pane::new(Trust::new(support_dir(home).join("trusted-projects"))),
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
        let mut tool_done = false;
        for signal in self.session.signals() {
            if self.mode.waiting_on_user()
                && tool_done_elsewhere(&signal, &self.asker, &self.asked_call)
            {
                tool_done = true;
                continue;
            }
            self.activity = self.activity.next(&signal);
            if let Signal::Claude(kind, detail) = &signal {
                self.stats.apply(*kind, detail, Instant::now());
            }
            if matches!(signal, Signal::Claude(ClaudeSignal::Status, _))
                && let Some(usage) = fs::read_to_string(self.paths.session_dir.join("status.json"))
                    .ok()
                    .and_then(|json| Usage::parse(&json))
            {
                self.stats.usage = Some(usage);
            }
            match &signal {
                Signal::Prompt => {
                    self.names = load_names(&self.paths.session_dir.join("names"));
                    self.tool_path = load_path(&self.paths.session_dir.join("path"));
                    if let Some(cwd) = load_path(&self.paths.session_dir.join("cwd")) {
                        self.cwd = cwd.into();
                    }
                    self.launching = false;
                    self.claude_dir = None;
                    if let Some(command) = self.pending_claude.take()
                        && self.run_shell(&command)
                    {
                        self.launching = true;
                    }
                }
                Signal::Submitted => self.submit_pending = false,
                Signal::Open(path, line) => tab_events.push(TabEvent::Open(path.clone(), *line)),
                Signal::Claude(ClaudeSignal::Permission | ClaudeSignal::Ask, _) => {
                    self.asker.clear();
                    self.asked_call.clear();
                }
                Signal::Claude(ClaudeSignal::PromptSubmit, _) => self.claude_suggestion = None,
                Signal::Claude(ClaudeSignal::Suggest, text) => {
                    self.claude_suggestion = Some(text.clone()).filter(|text| !text.is_empty());
                }
                Signal::Claude(ClaudeSignal::Asked, detail) => {
                    let mut fields = detail.split(';');
                    self.asked_call = fields.next().unwrap_or_default().to_owned();
                    self.asker = fields.next().unwrap_or_default().to_owned();
                }
                Signal::Claude(ClaudeSignal::SessionStart, dir) => {
                    self.launching = false;
                    let dir = PathBuf::from(dir);
                    if !dir.as_os_str().is_empty() && dir != self.cwd {
                        self.repo = repo_info(&dir);
                        self.claude_dir = Some(dir);
                    }
                }
                _ => {}
            }
            if signal == Signal::Prompt {
                self.repo = repo_info(&self.cwd);
                let cwd = self.cwd.clone();
                self.branches_load = in_background(move || changes::branches(&cwd));
            }
            if let Some(note) = activity::note(&signal) {
                self.note = note;
            }
            tool_done |= matches!(signal, Signal::Claude(ClaudeSignal::ToolDone, _));
            files_changed |= matches!(
                signal,
                Signal::Prompt
                    | Signal::Claude(
                        ClaudeSignal::SessionStart | ClaudeSignal::Stop | ClaudeSignal::Paused,
                        _
                    )
            );
            self.mode = self.mode.next(&ModeEvent::Signal(signal));
        }
        if files_changed {
            tab_events.push(TabEvent::FilesChanged);
        }
        if tool_done {
            tab_events.push(TabEvent::ToolDone);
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
            self.claude_suggestion = None;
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
        if let Ok(branches) = self.branches_load.try_recv() {
            self.branches = branches;
        }
        let (failed, saved) =
            self.pane
                .update(ctx, self.tool_path.as_deref(), &self.paths.session_dir);
        for (path, prompt) in failed {
            let handed = self.hand_to_claude(ctx, prompt);
            self.pane.merge_failed(&path, handed);
        }
        if saved {
            tab_events.push(TabEvent::Saved);
        }
        tab_events
    }

    pub fn route_input(&mut self, ctx: &egui::Context) {
        if self.pane_focused() {
            self.mode = ctx.input_mut(|i| route_toggles(&mut i.events, self.mode));
            return;
        }
        if !self.input.text().is_empty() {
            self.claude_suggestion = None;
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    claude_mark(ui, egui::FontId::monospace(CLAUDE_ICON_SIZE));
                    self.input.show(ui, BoxKind::Claude, fonts, None, ghost);
                });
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
        match self.pane.show(ui, self.id, fonts.regular.clone()) {
            PaneRequest::Close => return true,
            PaneRequest::HandToClaude(prompt) => {
                self.hand_to_claude(ui.ctx(), prompt);
            }
            PaneRequest::SendToClaude(prompt) => self.send_to_claude(ui.ctx(), prompt),
            PaneRequest::Save => self.save_shown(ui.ctx()),
            PaneRequest::Merge {
                path,
                before,
                prompt,
            } => {
                let shell = std::env::var_os("SHELL")
                    .map_or_else(|| PathBuf::from("/bin/zsh"), PathBuf::from);
                let root = self.project_root();
                let mut command = claude_command(&shell, &[&self.paths.session_dir, &root]);
                command.current_dir(&self.cwd);
                self.pane
                    .start_merge(ui.ctx(), command, path, before, prompt);
            }
            PaneRequest::None => {}
        }
        false
    }

    pub fn save_shown(&mut self, ctx: &egui::Context) {
        self.pane
            .save_shown(ctx, self.tool_path.as_deref(), &self.paths.session_dir);
    }

    /// Submits straight away when Claude is waiting at its prompt. While it works or asks something, the message waits in the input box under anything already typed; with Claude not running it becomes Claude's draft.
    fn send_to_claude(&mut self, ctx: &egui::Context, prompt: String) {
        let ready = self.mode == Mode::Claude(ClaudeBox::Visible)
            && !self.launching
            && !self.busy()
            && self.input.text().is_empty();
        if ready {
            self.submit_to_claude(prompt);
            return;
        }
        let waiting = if self.mode.is_claude() {
            self.input.text().to_owned()
        } else {
            std::mem::take(&mut self.parked)
        };
        let text = if waiting.is_empty() {
            prompt
        } else {
            format!("{waiting}\n\n{prompt}")
        };
        if self.mode.is_claude() {
            self.input.set_text(ctx, text);
        } else {
            self.parked = text;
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

    pub fn fit(&mut self, size: GridSize) {
        self.grid
            .fit(&mut self.session, size, self.mode.is_claude());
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
        &self.pane.files
    }

    pub fn files_mut(&mut self) -> &mut OpenFiles {
        &mut self.pane.files
    }

    /// A definition the shown file wants opened, which only the app can do since it owns opening files.
    pub fn take_goto(&mut self) -> Option<Location> {
        self.pane.files.shown_mut()?.goto.take()
    }

    pub fn sync_languages(&mut self, ctx: &egui::Context, servers: &mut LanguageServers) {
        servers.sync(ctx, &mut self.pane.files.files);
    }

    pub fn pane_focused(&self) -> bool {
        self.pane.focused && !self.pane.files.files.is_empty()
    }

    /// Runs an editor action on the shown file and gives the editor the keyboard.
    pub fn editor_action(&mut self, action: Shortcut) {
        let Some(file) = self
            .pane
            .files
            .shown_mut()
            .filter(|file| file.diff.is_none())
        else {
            return;
        };
        match action {
            Shortcut::Find => file.open_find(),
            Shortcut::GoToDefinition => file.ask = Some(Ask::Definition(file.doc.primary().head)),
            Shortcut::RenameSymbol => file.start_rename(),
            Shortcut::QuickFix => file.ask_for_actions(),
            Shortcut::FormatDocument => file.ask = Some(Ask::Format),
            _ => return,
        }
        self.set_pane_focused(true);
    }

    /// Whether a file the editor can act on is shown.
    pub fn has_editable_file(&self) -> bool {
        let files = &self.pane.files;
        files
            .files
            .get(files.shown)
            .is_some_and(|file| file.diff.is_none())
    }

    pub fn set_pane_focused(&mut self, focused: bool) {
        self.pane.focused = focused;
    }

    pub fn popped_out(&self) -> bool {
        self.pane.popped_out
    }

    pub fn set_popped_out(&mut self, popped_out: bool) {
        self.pane.popped_out = popped_out;
    }

    pub fn row(&self) -> TabRow {
        let root = self.repo.as_ref().map(|repo| repo.root.as_path());
        TabRow {
            claude: self.mode.is_claude(),
            label: dir_label(&self.cwd, &self.home),
            branch: self.repo.as_ref().map(|repo| repo.branch.clone()),
            project: project_name(&self.cwd, root, &self.home),
            status: self.status(),
            note: self.note.clone(),
            files: self
                .pane
                .files
                .files
                .iter()
                .map(|file| FileRow {
                    label: file.label.clone(),
                    dirty: file.dirty(),
                    preview: file.preview,
                })
                .collect(),
            shown_file: (!self.pane.files.files.is_empty()).then_some(self.pane.files.shown),
        }
    }

    /// Working, or paused with background work that will wake Claude again.
    pub fn busy(&self) -> bool {
        matches!(self.activity, Activity::Working | Activity::Paused)
    }

    pub fn stats(&self) -> Option<&ClaudeStats> {
        self.mode.is_claude().then_some(&self.stats)
    }

    pub fn working(&self) -> bool {
        self.activity == Activity::Working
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

    fn submit_to_claude(&mut self, text: String) {
        if std::mem::take(&mut self.prompt_restored) {
            self.write_input(claude_clear_input(self.last_prompt.lines().count().max(1)));
        }
        self.write_input(claude_submit(&text));
        self.claude_suggestion = None;
        self.last_prompt.clone_from(&text);
        self.history_mut().push(text);
    }

    /// One submit file is shared by every shell submit, so a second one waits until zsh has read the first.
    fn submit(&mut self, ctx: &egui::Context) {
        if self.mode.is_claude() {
            if self.launching {
                return;
            }
            let text = self.input.take();
            self.submit_to_claude(text);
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
        if text.is_empty() {
            let at_prompt = self.mode == Mode::Claude(ClaudeBox::Visible) && !self.busy();
            return self.claude_suggestion.clone().filter(|_| at_prompt);
        }
        if !self.mode.is_claude()
            && let Some(rest) = branch_suggestion(text, &self.branches)
        {
            return Some(rest);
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
        match &self.repo {
            Some(repo) => repo.root.clone(),
            None => self.claude_dir.clone().unwrap_or_else(|| self.cwd.clone()),
        }
    }

    pub fn launch_claude_when_ready(&mut self, command: &str) {
        self.pending_claude = Some(command.to_owned());
    }

    pub fn session_dir(&self) -> &Path {
        &self.paths.session_dir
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
            self.note = None;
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

/// The rest of the newest branch starting with the word typed last, when that word is a branch argument of a git command.
fn branch_suggestion(text: &str, branches: &[String]) -> Option<String> {
    if text.ends_with(char::is_whitespace) {
        return None;
    }
    let tokens = tokenize(text, &|_| true);
    let command = tokens
        .iter()
        .rposition(|(_, token)| *token == Token::Command)?;
    let words: Vec<&str> = tokens[command..]
        .iter()
        .map(|(range, _)| &text[range.clone()])
        .filter(|word| !word.trim().is_empty())
        .collect();
    let [git, subcommand, rest @ ..] = words.as_slice() else {
        return None;
    };
    let (word, before) = rest.split_last()?;
    let naming_new = before
        .last()
        .is_some_and(|flag| NEW_BRANCH_FLAGS.contains(flag));
    if *git != "git" || !BRANCH_COMMANDS.contains(subcommand) || word.starts_with('-') || naming_new
    {
        return None;
    }
    branches
        .iter()
        .find(|branch| branch.len() > word.len() && branch.starts_with(word))
        .map(|branch| branch[word.len()..].to_owned())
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

/// The button's place in Claude's box, lit so the box can't be mistaken for the shell's.
fn claude_mark(ui: &mut egui::Ui, font: egui::FontId) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(font.size, font.size), egui::Sense::hover());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "✳",
        font,
        CLAUDE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;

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

    #[test]
    fn dir_label_cases() {
        let home = Path::new("/Users/me");
        assert_eq!(dir_label(home, home), "~");
        assert_eq!(dir_label(Path::new("/"), home), "/");
        assert_eq!(dir_label(Path::new("/Users/me/www/proj"), home), "proj");
    }

    #[test]
    fn is_known_expands_tilde_paths() {
        let home = fixture();
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::write(home.join("bin/tool"), "").unwrap();
        let names = HashSet::new();
        assert!(is_known(&names, Path::new("/"), &home, "~/bin/tool"));
        assert!(!is_known(&names, Path::new("/"), &home, "~/bin/missing"));
    }

    #[test]
    fn load_history_of_a_missing_file_is_empty() {
        let path = std::env::temp_dir().join("claude-tyme-no-such-history");
        let entries = load_history(path, |bytes| parse_zsh_history(&bytes));
        assert!(entries.recv().unwrap().is_empty());
    }
}
