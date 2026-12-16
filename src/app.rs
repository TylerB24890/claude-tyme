use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::changes::Source;
use crate::editor::file_ops;
use crate::editor::open_file::{OpenFiles, open_error_text};
use crate::editor::tree::FileTree;
use crate::input::completion;
use crate::input::routing::{Shortcut, shortcut};
use crate::keep_awake::KeepAwake;
use crate::language_servers::LanguageServers;
use crate::layout::{Layout, Place, TabId};
use crate::menu::AppMenu;
use crate::open_documents;
use crate::render::changes_panel::{ChangesPanel, Picked};
use crate::render::command_palette::{Chosen, CommandPalette};
use crate::render::file_tree::{self, Naming, Target, TreeAction};
use crate::render::fonts::{self, TermFonts};
use crate::render::grid_view::grid_size;
use crate::render::palette::Palette;
use crate::render::server_panel::ServerPanel;
use crate::render::session_panel;
use crate::render::sidebar::{self, Rename, SidebarAction};
use crate::render::theme::{BACKGROUND, BORDER, CLAUDE, ERROR, WINDOW, card_frame};
use crate::render::title_bar::{self, Panels};
use crate::selection::Selection;
use crate::session::{Entry, Session, adopt_old_support_dir, support_dir};
use crate::shell_integration::remove_stale_session_dirs;
use crate::tab::{Tab, TabEvent};
use crate::terminal::session::GridSize;
use crate::window_buttons;

pub const APP_NAME: &str = "Claude Tyme";

const FONT_SIZE: f32 = 14.0;
const PANEL_FONT_SIZE: f32 = 13.0;
const STRIP_ROWS: f32 = 5.0;
const STRIP_MARGIN: f32 = 10.0;
const SIDEBAR_WIDTH: f32 = 250.0;
const SIDE_PANEL_WIDTH: f32 = 320.0;
/// The padding inside the tab sidebar and the panels beside it; the title bar above already provides the top gap.
const PANEL_MARGIN: egui::Margin = egui::Margin {
    left: 14,
    right: 14,
    top: 0,
    bottom: INSET,
};
/// Tall enough to hold the window buttons macOS draws over the content, plus the gap above the panels.
const TITLEBAR_HEIGHT: f32 = 40.0;
const INSET: i8 = 8;
const RADIUS: u8 = 10;
const GRID_MARGIN: i8 = 12;
const TREE_POLL: Duration = Duration::from_millis(50);
const OPEN_ERROR_SHOWN: Duration = Duration::from_secs(5);

/// How a file chosen in a side panel is shown.
#[derive(Clone, Copy, PartialEq)]
enum OpenIn {
    Preview,
    Editor,
    PopOut,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Closing {
    Tab(TabId),
    File(TabId, usize),
    PopOut(TabId),
    Quit,
}

pub struct App {
    tabs: HashMap<TabId, Tab>,
    layout: Layout,
    active: TabId,
    home: PathBuf,
    palette: Palette,
    size: GridSize,
    closing: Option<Closing>,
    quitting: bool,
    selection: Selection,
    renaming: Option<Rename>,
    naming: Option<Naming>,
    /// Whether the file tree was pressed last, so it takes ⌘C and ⌘V. A press while a menu is open doesn't count, since the tree's own menu reaches past its panel.
    tree_focused: bool,
    show_tree: bool,
    show_session: bool,
    trees: HashMap<PathBuf, FileTree>,
    changes: ChangesPanel,
    commands: CommandPalette,
    keep_awake: KeepAwake,
    languages: LanguageServers,
    server_panel: ServerPanel,
    /// The message and when it appeared.
    open_error: Option<(String, Instant)>,
    menu: AppMenu,
    reveal: Option<PathBuf>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> std::io::Result<App> {
        fonts::install(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);

        let home = std::env::home_dir().ok_or(std::io::ErrorKind::NotFound)?;
        let size = GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.all_styles_mut(|style| {
            style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
        });
        cc.egui_ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
            o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never;
        });

        adopt_old_support_dir(&home);
        remove_stale_session_dirs();
        let session = Session::load(&home).unwrap_or_else(|| Session::fresh(&home));
        let languages = LanguageServers::new(support_dir(&home).join("servers"));
        let mut app = App {
            tabs: HashMap::new(),
            layout: Layout::default(),
            active: TabId(0),
            home,
            palette: Palette::default(),
            size,
            closing: None,
            quitting: false,
            selection: Selection::default(),
            renaming: None,
            naming: None,
            tree_focused: false,
            show_tree: false,
            show_session: false,
            trees: HashMap::new(),
            changes: ChangesPanel::default(),
            commands: CommandPalette::default(),
            keep_awake: KeepAwake::default(),
            languages,
            server_panel: ServerPanel::default(),
            open_error: None,
            menu: AppMenu::install(&cc.egui_ctx).map_err(std::io::Error::other)?,
            reveal: None,
        };
        app.restore(&cc.egui_ctx, &session);
        if let Ok(handle) = cc.window_handle()
            && let RawWindowHandle::AppKit(appkit) = handle.as_raw()
        {
            window_buttons::center_in_title_bar(appkit.ns_view, f64::from(TITLEBAR_HEIGHT));
        }
        if app.tabs.is_empty() {
            return Err(std::io::Error::other("no shell could be started"));
        }
        Ok(app)
    }

    fn restore(&mut self, ctx: &egui::Context, session: &Session) {
        for entry in &session.entries {
            match entry {
                Entry::Tab(dir) => self.new_tab(ctx, dir.clone(), Place::End),
                Entry::Group {
                    name,
                    collapsed,
                    tabs,
                } => {
                    let group = self.layout.new_group();
                    for dir in tabs {
                        self.new_tab(ctx, dir.clone(), Place::IntoGroup(group));
                    }
                    if let Some(name) = name {
                        self.layout.rename_group(group, name);
                    }
                    if *collapsed {
                        self.layout.toggle_collapsed(group);
                    }
                }
            }
        }
        let order = self.layout.order();
        if let Some(id) = order.get(session.active).or(order.first()) {
            self.activate(*id);
        }
    }

    fn update_tabs(&mut self, ctx: &egui::Context) {
        let mut exited = Vec::new();
        let mut opened = Vec::new();
        for (id, tab) in &mut self.tabs {
            for event in tab.update(ctx, &self.palette) {
                match event {
                    TabEvent::Exit => exited.push(*id),
                    TabEvent::Title(title) if *id == self.active => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title))
                    }
                    TabEvent::ResetTitle if *id == self.active => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(APP_NAME.into()))
                    }
                    TabEvent::FilesChanged => {
                        if let Some(tree) = self.trees.get_mut(&tab.project_root()) {
                            tree.reload();
                        }
                        if *id == self.active {
                            self.changes.mark_due();
                        }
                    }
                    TabEvent::ToolDone | TabEvent::Saved if *id == self.active => {
                        self.changes.mark_due()
                    }
                    TabEvent::Open(path, line) => opened.push((*id, path, line)),
                    TabEvent::Attention if !ctx.input(|i| i.focused) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ))
                    }
                    _ => {}
                }
            }
        }
        for (id, path, line) in opened {
            if self.open_path_in(id, path, false).is_some()
                && let Some(file) = self
                    .tabs
                    .get_mut(&id)
                    .and_then(|tab| tab.files_mut().shown_mut())
            {
                file.go_to(line.saturating_sub(1), 0);
            }
        }
        for id in exited {
            if self
                .tabs
                .get(&id)
                .is_some_and(|tab| tab.files().has_unsaved())
            {
                self.closing = Some(Closing::Tab(id));
            } else {
                self.close_tab(ctx, id);
            }
        }
    }

    fn take_shortcuts(ctx: &egui::Context) -> Vec<Shortcut> {
        let mut shortcuts = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => match shortcut(*key, *modifiers) {
                    Some(found) => {
                        shortcuts.push(found);
                        false
                    }
                    None => true,
                },
                _ => true,
            })
        });
        shortcuts
    }

    /// Saving, closing and editor actions go to `target`, the tab whose window has the keyboard.
    fn apply_shortcut(&mut self, ctx: &egui::Context, target: TabId, found: Shortcut) {
        match found {
            Shortcut::NewTab => self.new_tab(ctx, self.active_dir(), Place::AfterTab(self.active)),
            Shortcut::SwitchTo(n) => {
                if let Some(id) = self.layout.nth(n) {
                    self.activate(id);
                }
            }
            Shortcut::CloseTab => {
                let shown = self
                    .tabs
                    .get(&target)
                    .filter(|tab| tab.pane_focused())
                    .map(|tab| tab.files().shown);
                match shown {
                    Some(index) => self.request_close_file(target, index),
                    None => self.request_close(ctx, target),
                }
            }
            Shortcut::Save => {
                if let Some(tab) = self.tabs.get_mut(&target) {
                    tab.save_shown(ctx);
                    self.changes.mark_due();
                }
            }
            Shortcut::ToggleTree => self.show_tree = !self.show_tree,
            Shortcut::ToggleChanges => self.changes.toggle(),
            Shortcut::ToggleSession => self.show_session = !self.show_session,
            Shortcut::NewWorktreeTab => {
                let Some(root) = self
                    .tabs
                    .get(&self.active)
                    .filter(|tab| tab.in_repo())
                    .map(Tab::project_root)
                else {
                    return;
                };
                let opener = self.active;
                self.new_tab(ctx, root, Place::AfterTab(opener));
                if self.active != opener
                    && let Some(tab) = self.tabs.get_mut(&self.active)
                {
                    tab.launch_claude_when_ready("claude --worktree");
                }
            }
            Shortcut::OpenPalette => {
                if let Some(tab) = self.tabs.get(&self.active) {
                    self.commands.open(tab.list_files().1, tab.in_repo());
                }
            }
            Shortcut::Find
            | Shortcut::GoToDefinition
            | Shortcut::RenameSymbol
            | Shortcut::QuickFix
            | Shortcut::FormatDocument => {
                if let Some(tab) = self.tabs.get_mut(&target) {
                    tab.editor_action(found);
                }
            }
            Shortcut::ToggleServers => self.server_panel.open = !self.server_panel.open,
            Shortcut::TogglePopOut => {
                if let Some(tab) = self.tabs.get_mut(&target)
                    && !tab.files().files.is_empty()
                {
                    tab.set_popped_out(!tab.popped_out());
                }
            }
            Shortcut::FocusPopOut => {
                if self.tabs.get(&target).is_some_and(Tab::popped_out) {
                    ctx.send_viewport_cmd_to(popout_viewport(target), egui::ViewportCommand::Focus);
                }
            }
            Shortcut::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn apply_sidebar(&mut self, ctx: &egui::Context, action: SidebarAction) {
        if matches!(
            action,
            SidebarAction::Activate(_) | SidebarAction::ShowFile(..)
        ) {
            self.commands.close();
        }
        match action {
            SidebarAction::Activate(id) => self.activate(id),
            SidebarAction::Toggle(id) => self.selection.toggle(id),
            SidebarAction::Extend(id) => self.selection.extend(id, &self.layout.visible_order()),
            SidebarAction::NewTab => self.new_tab(ctx, self.active_dir(), Place::End),
            SidebarAction::NewGroup => {
                self.layout.new_group();
            }
            SidebarAction::NewTabInGroup(group) => {
                let dir = self
                    .layout
                    .group(group)
                    .and_then(|group| group.tabs.first())
                    .and_then(|first| self.tabs.get(first))
                    .map_or_else(|| self.active_dir(), |tab| tab.cwd().to_path_buf());
                self.new_tab(ctx, dir, Place::IntoGroup(group));
            }
            SidebarAction::CreateGroup(id) => {
                let tabs = self.selection.targets(id, &self.layout.visible_order());
                self.layout.create_group(&tabs);
            }
            SidebarAction::Ungroup(id) => self.layout.ungroup(id),
            SidebarAction::Close(id) => self.request_close(ctx, id),
            SidebarAction::ShowFile(id, index) => {
                self.activate(id);
                if let Some(tab) = self.tabs.get_mut(&id) {
                    tab.files_mut().shown = index;
                }
            }
            SidebarAction::CloseFile(id, index) => self.request_close_file(id, index),
            SidebarAction::RemoveGroup(group) => self.layout.remove_group(group),
            SidebarAction::RenameGroup(group, name) => self.layout.rename_group(group, &name),
            SidebarAction::ToggleCollapsed(group) => self.layout.toggle_collapsed(group),
            SidebarAction::MoveTab(id, place) => self.layout.move_tab(id, place),
            SidebarAction::MoveGroup(group, place) => self.layout.move_group(group, place),
        }
    }

    fn activate(&mut self, id: TabId) {
        self.active = id;
        self.layout.reveal(id);
        self.selection.click(id);
    }

    fn active_dir(&self) -> PathBuf {
        self.tab_dir(self.active)
    }

    fn tab_dir(&self, id: TabId) -> PathBuf {
        self.tabs
            .get(&id)
            .map_or_else(|| self.home.clone(), |tab| tab.cwd().to_path_buf())
    }

    fn open_path(&mut self, path: PathBuf, preview: bool) -> Option<PathBuf> {
        self.open_path_in(self.active, path, preview)
    }

    fn open_path_in(&mut self, id: TabId, path: PathBuf, preview: bool) -> Option<PathBuf> {
        let tab = self.tabs.get_mut(&id)?;
        let resolved = std::fs::canonicalize(&path).and_then(|full| {
            let cwd = std::fs::canonicalize(tab.cwd())?;
            let label = completion::relative(&full, &cwd);
            Ok((full, label))
        });
        let opened = match resolved {
            Ok((full, label)) => tab
                .files_mut()
                .open(full.clone(), label.clone(), preview)
                .map(|()| full)
                .map_err(|err| open_error_text(&label, &err)),
            Err(err) => Err(open_error_text(&path.to_string_lossy(), &err)),
        };
        match opened {
            Ok(full) => {
                self.open_error = None;
                Some(full)
            }
            Err(text) => {
                self.open_error = Some((text, Instant::now()));
                None
            }
        }
    }

    fn open_from_panel(&mut self, path: PathBuf, how: OpenIn) {
        if self.open_path(path, how == OpenIn::Preview).is_some()
            && how == OpenIn::PopOut
            && let Some(tab) = self.tabs.get_mut(&self.active)
        {
            tab.set_popped_out(true);
        }
    }

    fn new_tab(&mut self, ctx: &egui::Context, dir: PathBuf, place: Place) {
        let id = self.layout.new_tab_id();
        if let Ok(tab) = Tab::spawn(ctx, id, &self.home, &dir, self.size) {
            self.tabs.insert(id, tab);
            self.layout.insert(id, place);
            self.activate(id);
        }
    }

    fn request_close(&mut self, ctx: &egui::Context, id: TabId) {
        let Some(tab) = self.tabs.get(&id) else {
            return;
        };
        if tab.mode().idle() && !tab.files().has_unsaved() {
            self.close_tab(ctx, id);
        } else {
            self.closing = Some(Closing::Tab(id));
        }
    }

    fn request_close_file(&mut self, id: TabId, index: usize) {
        let Some(tab) = self.tabs.get_mut(&id) else {
            return;
        };
        let Some(file) = tab.files().files.get(index) else {
            return;
        };
        if file.dirty() {
            self.closing = Some(Closing::File(id, index));
        } else {
            tab.files_mut().close(index);
        }
    }

    fn closing_message(&self, closing: Closing) -> &'static str {
        match closing {
            Closing::File(..) => "Close this file? Unsaved changes will be lost.",
            Closing::PopOut(_) => "Close this editor? Unsaved changes will be lost.",
            Closing::Quit => "Quit? Unsaved file changes will be lost.",
            Closing::Tab(id) if self.tabs.get(&id).is_some_and(|tab| tab.mode().idle()) => {
                "Close this tab? Unsaved file changes will be lost."
            }
            Closing::Tab(id)
                if self
                    .tabs
                    .get(&id)
                    .is_some_and(|tab| tab.files().has_unsaved()) =>
            {
                "Close this tab? Its running process will be stopped and unsaved file changes will be lost."
            }
            Closing::Tab(_) => "Close this tab? Its running process will be stopped.",
        }
    }

    fn confirm_close(&mut self, ctx: &egui::Context, closing: Closing) {
        let message = self.closing_message(closing);
        let response = egui::Modal::new(egui::Id::unique("close-confirm")).show(ctx, |ui| {
            ui.label(message);
            ui.add_space(8.0);
            ui.horizontal(|ui| (ui.button("Close").clicked(), ui.button("Cancel").clicked()))
                .inner
        });
        let (close, cancel) = response.inner;
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        if close || enter {
            self.closing = None;
            match closing {
                Closing::Tab(id) => self.close_tab(ctx, id),
                Closing::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Closing::File(id, index) => {
                    if let Some(tab) = self.tabs.get_mut(&id) {
                        tab.files_mut().close(index);
                    }
                }
                Closing::PopOut(id) => {
                    if let Some(tab) = self.tabs.get_mut(&id) {
                        *tab.files_mut() = OpenFiles::default();
                    }
                }
            }
        } else if cancel || response.should_close() {
            self.closing = None;
        }
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_)
                )
            })
        });
    }

    fn close_tab(&mut self, ctx: &egui::Context, id: TabId) {
        if matches!(self.closing, Some(Closing::Tab(t) | Closing::File(t, _) | Closing::PopOut(t)) if t == id)
        {
            self.closing = None;
        }
        let next = self.layout.next_after_close(id);
        self.layout.remove(id);
        if let Some(tab) = self.tabs.remove(&id) {
            tab.close();
        }
        self.selection.forget(id);
        if self.active == id
            && let Some(next) = next
        {
            self.activate(next);
        }
        if self.tabs.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Keeps the changed files list current for the active tab and draws it on the right when open.
    fn show_changes(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, font: egui::FontId) {
        let Some(tab) = self.tabs.get(&self.active) else {
            return;
        };
        let files = tab.files();
        let shown_diff = files
            .files
            .get(files.shown)
            .filter(|file| file.diff.is_some())
            .map(|file| file.path.clone());
        let source = || {
            if tab.in_repo() {
                Source::Git {
                    root: tab.project_root(),
                    view: tab.changes_view.clone(),
                }
            } else {
                Source::Session {
                    session_dir: tab.session_dir().to_path_buf(),
                    root: tab.project_root(),
                    home: self.home.clone(),
                }
            }
        };
        let opened = self
            .changes
            .refresh(ctx, self.active, source, shown_diff.clone());
        if let Some(opened) = opened
            && let Some(tab) = self.tabs.get_mut(&opened.tab)
        {
            let files = tab.files_mut();
            if opened.refreshed {
                files.refresh_diff(opened.path, opened.label, opened.diff);
            } else {
                files.open_diff(opened.path, opened.label, opened.diff);
            }
        }
        if !self.changes.open {
            return;
        }
        let view = self
            .tabs
            .get(&self.active)
            .filter(|tab| tab.in_repo())
            .map(|tab| tab.changes_view.clone());
        let (chosen, chosen_view) = egui::Panel::right("changes")
            .resizable(true)
            .default_size(SIDE_PANEL_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(WINDOW).inner_margin(PANEL_MARGIN))
            .show(ui, |ui| {
                self.changes
                    .show(ui, font, view.as_ref(), shown_diff.as_deref())
            })
            .inner;
        match chosen {
            Some(Picked::Diff(index)) => self.changes.choose(ctx, self.active, index),
            Some(Picked::Open(path)) => self.open_from_panel(path, OpenIn::Editor),
            Some(Picked::OpenInPopOut(path)) => self.open_from_panel(path, OpenIn::PopOut),
            None => {}
        }
        if let Some(view) = chosen_view
            && let Some(tab) = self.tabs.get_mut(&self.active)
        {
            tab.changes_view = view;
            self.changes.mark_due();
        }
    }

    /// Draws the project's file tree beside the terminal. Returns a file to open and how to show it.
    fn show_tree(&mut self, ui: &mut egui::Ui, font: egui::FontId) -> Option<(PathBuf, OpenIn)> {
        let tab = self.tabs.get(&self.active)?;
        let root = tab.project_root();
        let in_repo = tab.in_repo();
        let files = tab.files();
        let shown = files.files.get(files.shown).map(|file| file.path.as_path());
        let unsaved: Vec<&Path> = files
            .files
            .iter()
            .filter(|file| file.dirty())
            .map(|file| file.path.as_path())
            .collect();
        if self
            .trees
            .get(&root)
            .is_some_and(|tree| tree.in_repo != in_repo)
        {
            self.trees.remove(&root);
        }
        let tree = self.trees.entry(root.clone()).or_insert_with(|| {
            let mut tree = FileTree::new(root.clone(), in_repo);
            tree.reload();
            tree
        });
        if let Some(file) = self.reveal.take()
            && let Ok(relative) = file.strip_prefix(&tree.root)
        {
            tree.reveal(relative);
        }
        if tree.receive() {
            ui.ctx().request_repaint_after(TREE_POLL);
        }
        let in_menu = egui::Popup::is_any_open(ui.ctx());
        let panel = egui::Panel::left("file-tree")
            .resizable(true)
            .default_size(SIDE_PANEL_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(WINDOW).inner_margin(PANEL_MARGIN))
            .show(ui, |ui| {
                file_tree::show(
                    ui,
                    tree,
                    shown,
                    &unsaved,
                    self.changes.changes(),
                    &mut self.naming,
                    font,
                )
            });
        ui.painter().vline(
            panel.response.rect.left(),
            panel.response.rect.y_range(),
            egui::Stroke::new(1.0, BORDER),
        );
        let (pressed, inside) = ui.input(|i| {
            let origin = i.pointer.press_origin();
            (
                i.pointer.any_pressed(),
                origin.is_some_and(|pos| panel.response.rect.contains(pos)),
            )
        });
        if pressed && !in_menu {
            self.tree_focused = inside;
        }
        match panel.inner {
            TreeAction::Toggle(dir) => {
                tree.selection.click(tree.root.join(&dir));
                if tree.toggle(&dir) {
                    tree.load_dir(dir);
                }
                None
            }
            TreeAction::Open(path, preview) => {
                self.commands.close();
                let path = tree.root.join(path);
                tree.selection.click(path.clone());
                let how = if preview {
                    OpenIn::Preview
                } else {
                    OpenIn::Editor
                };
                Some((path, how))
            }
            TreeAction::OpenInPopOut(path) => {
                self.commands.close();
                Some((tree.root.join(path), OpenIn::PopOut))
            }
            TreeAction::Select(path) => {
                tree.selection.click(path);
                None
            }
            TreeAction::SelectToggle(path) => {
                tree.selection.toggle(path);
                None
            }
            TreeAction::SelectTo(path) => {
                let order: Vec<PathBuf> = tree
                    .rows()
                    .iter()
                    .map(|(_, node)| tree.root.join(&node.path))
                    .collect();
                tree.selection.extend(path, &order);
                None
            }
            TreeAction::ViewChanges(path) => {
                let ctx = ui.ctx().clone();
                if let Some(index) = self
                    .changes
                    .changes()
                    .iter()
                    .position(|change| change.path == path)
                {
                    self.changes.choose(&ctx, self.active, index);
                }
                None
            }
            TreeAction::Name(naming) => {
                let dir = match &naming.target {
                    Target::New { dir, .. } => dir.strip_prefix(&tree.root).ok(),
                    Target::Rename(_) => None,
                };
                if let Some(dir) = dir.filter(|dir| !dir.as_os_str().is_empty())
                    && !tree.is_expanded(dir)
                    && tree.toggle(dir)
                {
                    tree.load_dir(dir.to_path_buf());
                }
                self.naming = Some(naming);
                None
            }
            TreeAction::Create(dir, name, folder) => {
                let path = dir.join(&name);
                let done =
                    file_ops::check_name(&name).and_then(|()| file_ops::create(&path, folder));
                (self.after_file_op(&root, done, &format!("create {name}")) && !folder)
                    .then_some((path, OpenIn::Editor))
            }
            TreeAction::Rename(from, name) => {
                let to = from.with_file_name(&name);
                let done = file_ops::check_name(&name).and_then(|()| file_ops::rename(&from, &to));
                if self.after_file_op(&root, done, &format!("rename {}", name_of(&from))) {
                    self.tabs_follow(&from, &to);
                }
                None
            }
            TreeAction::Move(paths, dir) => {
                let done = paths
                    .iter()
                    .filter(|from| from.parent() != Some(dir.as_path()))
                    .try_for_each(|from| {
                        let to = file_ops::move_into(from, &dir)?;
                        self.tabs_follow(from, &to);
                        Ok(())
                    });
                self.after_file_op(&root, done, &format!("move {}", names_of(&paths)));
                None
            }
            TreeAction::Duplicate(path) => {
                let done = path
                    .parent()
                    .ok_or(std::io::ErrorKind::InvalidInput.into())
                    .and_then(|dir| file_ops::copy_into(&path, dir))
                    .map(|_| ());
                self.after_file_op(&root, done, &format!("duplicate {}", name_of(&path)));
                None
            }
            TreeAction::Paste(dir) => {
                self.paste_into(&root, &dir);
                None
            }
            TreeAction::Delete(paths) => {
                let done = paths.iter().try_for_each(|path| {
                    file_ops::trash(path)?;
                    for tab in self.tabs.values_mut() {
                        tab.files_mut().close_deleted(path);
                    }
                    Ok(())
                });
                self.after_file_op(&root, done, &format!("delete {}", names_of(&paths)));
                None
            }
            TreeAction::None => None,
        }
    }

    /// Gives ⌘C and ⌘V to the file tree. A copy with nothing selected and a paste of anything but files stay with the terminal.
    fn tree_keys(&mut self, ctx: &egui::Context) {
        let pasted = |event: &egui::Event| {
            matches!(event, egui::Event::Paste(_) | egui::Event::PasteImage(_))
        };
        let (copy, paste) = ctx.input(|i| {
            (
                i.events.contains(&egui::Event::Copy),
                i.events.iter().any(pasted),
            )
        });
        if !copy && !paste {
            return;
        }
        let Some(root) = self.tabs.get(&self.active).map(Tab::project_root) else {
            return;
        };
        let Some(tree) = self.trees.get(&root) else {
            return;
        };
        let selected = tree.selected();
        let dir = match selected.first() {
            Some(path) if path.is_dir() => path.clone(),
            Some(path) => path.parent().unwrap_or(&tree.root).to_path_buf(),
            None => tree.root.clone(),
        };
        let copy = copy && !selected.is_empty();
        let paste = paste && !file_ops::clipboard_files().is_empty();
        ctx.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Copy => !copy,
                event if pasted(event) => !paste,
                _ => true,
            })
        });
        if copy {
            file_ops::copy_to_clipboard(&selected);
        }
        if paste {
            self.paste_into(&root, &dir);
        }
    }

    fn paste_into(&mut self, root: &Path, dir: &Path) {
        let done = file_ops::clipboard_files()
            .iter()
            .try_for_each(|file| file_ops::copy_into(file, dir).map(|_| ()));
        self.after_file_op(root, done, "paste");
    }

    fn tabs_follow(&mut self, from: &Path, to: &Path) {
        for tab in self.tabs.values_mut() {
            let cwd = std::fs::canonicalize(tab.cwd()).unwrap_or_default();
            tab.files_mut()
                .moved(from, to, |path| completion::relative(path, &cwd));
        }
    }

    /// Reloads the tree after a change on disk, or shows why it failed.
    fn after_file_op(&mut self, root: &Path, done: std::io::Result<()>, what: &str) -> bool {
        if let Some(tree) = self.trees.get_mut(root) {
            tree.reload();
        }
        self.changes.mark_due();
        match done {
            Ok(()) => {
                self.open_error = None;
                true
            }
            Err(err) => {
                self.open_error = Some((format!("Couldn't {what}: {err}"), Instant::now()));
                false
            }
        }
    }
    /// A quit with unsaved files waits for the owner's answer.
    fn hold_quit_for_unsaved(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.tabs.values().any(|tab| tab.files().has_unsaved())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = Some(Closing::Quit);
        }
    }

    fn sync_languages(&mut self, ctx: &egui::Context) {
        self.languages.begin(ctx);
        for tab in self.tabs.values_mut() {
            tab.sync_languages(ctx, &mut self.languages);
        }
        self.languages.end(ctx);
        self.server_panel.show(ctx, &mut self.languages);
    }

    /// Keys go to the close prompt when one is open, to nothing while a name or the search bar is being typed in, and otherwise to shortcuts and the active tab.
    fn route_keys(&mut self, ctx: &egui::Context) {
        if let Some(closing) = self.closing {
            self.confirm_close(ctx, closing);
        } else if self.renaming.is_none() && self.naming.is_none() && !self.commands.is_open() {
            if self.show_tree && self.tree_focused {
                self.tree_keys(ctx);
            }
            for found in Self::take_shortcuts(ctx) {
                self.apply_shortcut(ctx, self.active, found);
            }
            if let Some(tab) = self.tabs.get_mut(&self.active) {
                tab.route_input(ctx);
            }
        }

        if (self.closing.is_some() || self.renaming.is_some() || self.naming.is_some())
            && let Some(tab) = self.tabs.get_mut(&self.active)
        {
            tab.close_completion();
        }
    }

    fn show_title_bar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, font: &egui::FontId) {
        let in_repo = self.tabs.get(&self.active).is_some_and(Tab::in_repo);
        let has_file = self
            .tabs
            .get(&self.active)
            .is_some_and(Tab::has_editable_file);

        let chosen = egui::Panel::top("titlebar")
            .resizable(false)
            .exact_size(TITLEBAR_HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(WINDOW))
            .show(ui, |ui| {
                let drag = ui.interact(
                    ui.max_rect(),
                    ui.scope_id().with("drag"),
                    egui::Sense::drag(),
                );
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                let open = Panels {
                    tree: self.show_tree,
                    changes: self.changes.open,
                    session: self.show_session,
                };
                let button = title_bar::show(ui, open, self.changes.totals(), font);
                self.commands
                    .show(ui, font.clone(), has_file, in_repo)
                    .or(button.map(Chosen::Action))
            })
            .inner;

        match chosen {
            Some(Chosen::Open) => self.apply_shortcut(ctx, self.active, Shortcut::OpenPalette),
            Some(Chosen::Action(action)) => self.apply_shortcut(ctx, self.active, action),
            Some(Chosen::File(path)) => {
                if let Some(full) = self.open_path(self.active_dir().join(path), true) {
                    self.show_tree = true;
                    self.reveal = Some(full);
                }
            }
            None => {}
        }
    }

    fn show_sidebar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let rows = self.tabs.iter().map(|(id, tab)| (*id, tab.row())).collect();
        let actions = egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(SIDEBAR_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(WINDOW).inner_margin(PANEL_MARGIN))
            .show(ui, |ui| {
                sidebar::show(
                    ui,
                    &self.layout,
                    &rows,
                    self.active,
                    &self.selection,
                    &mut self.renaming,
                )
            })
            .inner;

        for action in actions {
            self.apply_sidebar(ctx, action);
        }
    }

    fn show_session(&self, ui: &mut egui::Ui, font: &egui::FontId) {
        let tab = self.tabs.get(&self.active);
        egui::Panel::right("session")
            .resizable(true)
            .default_size(SIDE_PANEL_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(WINDOW).inner_margin(PANEL_MARGIN))
            .show(ui, |ui| {
                session_panel::show(
                    ui,
                    tab.and_then(Tab::stats),
                    tab.is_some_and(Tab::working),
                    font,
                )
            });
    }

    fn expire_open_error(&mut self, ctx: &egui::Context) {
        if let Some((_, at)) = &self.open_error {
            let left = OPEN_ERROR_SHOWN.saturating_sub(at.elapsed());
            if left.is_zero() {
                self.open_error = None;
            } else {
                ctx.request_repaint_after(left);
            }
        }
    }

    /// The card that holds the terminal, with the file pane on its right and the input strip along its bottom.
    fn show_main(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, fonts: &TermFonts) {
        let frame = egui::Frame::NONE.fill(WINDOW).inner_margin(egui::Margin {
            left: 0,
            right: INSET,
            top: 0,
            bottom: INSET,
        });

        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let panel = ui.max_rect();
            ui.painter().rect(
                panel,
                RADIUS,
                BACKGROUND,
                egui::Stroke::new(1.0, BORDER),
                egui::StrokeKind::Inside,
            );
            self.show_open_error(ctx, ui, panel);

            self.show_file_pane(ctx, ui, panel, fonts);

            let strip = self.show_strip(ui, fonts);
            if pressed_in(ctx, strip)
                && let Some(tab) = self.tabs.get_mut(&self.active)
            {
                tab.clear_selection();
            }

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(GRID_MARGIN))
                .show(ui, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    self.size = grid_size(rect, fonts);
                    if let Some(tab) = self.tabs.get_mut(&self.active) {
                        tab.fit(self.size);
                        tab.show_grid(ui, rect, &self.palette, fonts);
                    }
                });
        });
    }

    fn show_open_error(&self, ctx: &egui::Context, ui: &egui::Ui, panel: egui::Rect) {
        let Some((error, _)) = &self.open_error else {
            return;
        };

        let width = panel.width() - 2.0 * STRIP_MARGIN;
        egui::Area::new(ui.scope_id().with("open-error"))
            .order(egui::Order::Foreground)
            .fixed_pos(panel.min + egui::vec2(STRIP_MARGIN, STRIP_MARGIN))
            .show(ctx, |ui| {
                card_frame().inner_margin(STRIP_MARGIN).show(ui, |ui| {
                    ui.set_width(width - 2.0 * STRIP_MARGIN);
                    ui.label(egui::RichText::new(error).color(ERROR));
                });
            });
    }

    /// Shows the active tab's open files beside the terminal, then acts on a close click or a jump to another file.
    fn show_file_pane(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        panel: egui::Rect,
        fonts: &TermFonts,
    ) {
        let mut close_shown = None;
        let mut goto = None;

        if let Some(tab) = self.tabs.get_mut(&self.active) {
            if pressed_in(ctx, panel)
                || self.renaming.is_some()
                || self.naming.is_some()
                || self.commands.is_open()
            {
                tab.set_pane_focused(false);
            }

            if !tab.files().files.is_empty() && !tab.popped_out() {
                egui::Panel::right("file-pane")
                    .resizable(true)
                    .default_size(ui.available_width() / 2.0)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        if pressed_in(ctx, ui.max_rect()) {
                            tab.set_pane_focused(true);
                        }
                        let close = egui::Frame::NONE
                            .inner_margin(GRID_MARGIN)
                            .show(ui, |ui| tab.show_pane(ui, fonts))
                            .inner;
                        if close {
                            close_shown = Some(tab.files().shown);
                        }
                    });
                goto = tab.take_goto();
            }
        }

        if let Some(index) = close_shown {
            self.request_close_file(self.active, index);
        }
        if let Some(location) = goto
            && self.open_path(location.path, false).is_some()
            && let Some(tab) = self.tabs.get_mut(&self.active)
            && let Some(file) = tab.files_mut().shown_mut()
        {
            file.go_to(location.line, location.column);
        }
    }

    /// Draws each popped-out editor in its own window, which stays with the tab that opened it.
    fn show_popouts(&mut self, ctx: &egui::Context, fonts: &TermFonts) {
        let popped: Vec<(TabId, String)> = self
            .tabs
            .iter()
            .filter(|(_, tab)| tab.popped_out())
            .map(|(id, tab)| (*id, name_of(&tab.project_root())))
            .collect();
        for (id, name) in popped {
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("{name} — {APP_NAME}"))
                .with_inner_size([900.0, 800.0]);
            ctx.show_viewport_immediate(popout_viewport(id), builder, |ui, _| {
                self.show_popout(ui, id, fonts)
            });
        }
    }

    /// The window's keys and focus belong to its tab. Closing the window closes its files, and the window goes once the tab has none.
    fn show_popout(&mut self, ui: &mut egui::Ui, id: TabId, fonts: &TermFonts) {
        let ctx = ui.ctx().clone();
        let Some(tab) = self.tabs.get_mut(&id) else {
            return;
        };
        if ctx.input(|i| i.viewport().close_requested()) {
            if tab.files().has_unsaved() {
                self.closing.get_or_insert(Closing::PopOut(id));
            } else {
                *tab.files_mut() = OpenFiles::default();
            }
        }
        if tab.files().files.is_empty() {
            tab.set_popped_out(false);
            return;
        }
        let focused = ctx.input(|i| i.focused);
        tab.set_pane_focused(focused);

        if focused && self.closing.is_none() {
            for found in Self::take_shortcuts(&ctx) {
                self.apply_shortcut(&ctx, id, found);
            }
        }

        let Some(tab) = self.tabs.get_mut(&id) else {
            return;
        };
        let frame = egui::Frame::NONE.fill(BACKGROUND).inner_margin(GRID_MARGIN);
        let close = egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| tab.show_pane(ui, fonts))
            .inner;
        let shown = tab.files().shown;
        let goto = tab.take_goto();

        if close {
            self.request_close_file(id, shown);
        }
        if let Some(location) = goto
            && self.open_path_in(id, location.path, false).is_some()
            && let Some(tab) = self.tabs.get_mut(&id)
            && let Some(file) = tab.files_mut().shown_mut()
        {
            file.go_to(location.line, location.column);
        }
    }

    /// Returns the strip's rect, so a press in it can clear the terminal's selection.
    fn show_strip(&mut self, ui: &mut egui::Ui, fonts: &TermFonts) -> egui::Rect {
        let strip = egui::Panel::bottom("strip")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(STRIP_ROWS * fonts.cell_height + 4.0 * STRIP_MARGIN)
            .frame(egui::Frame::NONE.inner_margin(STRIP_MARGIN))
            .show(ui, |ui| {
                let claude = self.tabs.get(&self.active).is_some_and(|tab| {
                    let mode = tab.mode();
                    mode.is_claude() && mode.box_active()
                });
                let mut frame = card_frame();
                if claude {
                    frame = frame.stroke(egui::Stroke::new(1.0, CLAUDE.gamma_multiply(0.5)));
                }

                let card = frame
                    .inner_margin(STRIP_MARGIN)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        if let Some(tab) = self.tabs.get_mut(&self.active) {
                            tab.show_strip(ui, fonts);
                        }
                    })
                    .response
                    .rect;
                if let Some(tab) = self.tabs.get_mut(&self.active) {
                    tab.show_completion(ui, card, fonts);
                }
            });
        strip.response.rect
    }
}

fn pressed_in(ctx: &egui::Context, rect: egui::Rect) -> bool {
    ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .press_origin()
                .is_some_and(|pos| rect.contains(pos))
    })
}

fn popout_viewport(id: TabId) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("popout", id.0))
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn names_of(paths: &[PathBuf]) -> String {
    match paths {
        [path] => name_of(path),
        _ => format!("{} items", paths.len()),
    }
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        let session = Session::capture(&self.layout, self.active, |id| self.tab_dir(id));
        let _ = session.save(&self.home);
        let closing: Vec<_> = self.tabs.drain().map(|(_, tab)| tab.close()).collect();
        for handle in closing {
            let _ = handle.join();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.hold_quit_for_unsaved(&ctx);

        self.menu
            .set_in_repo(self.tabs.get(&self.active).is_some_and(Tab::in_repo));
        for found in self.menu.shortcuts() {
            self.apply_shortcut(&ctx, self.active, found);
        }
        for path in open_documents::take(&ctx) {
            self.open_path(path, false);
        }
        self.update_tabs(&ctx);
        self.keep_awake.set(self.tabs.values().any(Tab::busy));
        self.sync_languages(&ctx);
        if ctx.input(|i| i.focused)
            && let Some(tab) = self.tabs.get_mut(&self.active)
        {
            tab.mark_seen();
        }
        self.route_keys(&ctx);

        let fonts = TermFonts::measure(&ctx, FONT_SIZE);
        let panel_font = egui::FontId::monospace(PANEL_FONT_SIZE);
        self.show_title_bar(&ctx, ui, &panel_font);
        self.show_sidebar(&ctx, ui);

        let tree_open = if self.show_tree {
            self.show_tree(ui, panel_font.clone())
        } else {
            None
        };
        if let Some((path, how)) = tree_open {
            self.open_from_panel(path, how);
        }
        self.show_changes(&ctx, ui, panel_font.clone());
        if self.show_session {
            self.show_session(ui, &panel_font);
        }

        self.expire_open_error(&ctx);
        self.show_main(&ctx, ui, &fonts);
        self.show_popouts(&ctx, &fonts);
    }
}
