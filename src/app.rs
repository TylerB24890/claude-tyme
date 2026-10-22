use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Scroll;
use eframe::egui;

use crate::input::highlight::{layout_job, load_names, tokenize};
use crate::input::history::{History, parse_claude_history, parse_zsh_history};
use crate::input::input_box::{BoxKind, InputBox};
use crate::input::mode::{ClaudeBox, HideReason, Mode, ModeEvent};
use crate::input::routing::{Input, Route, route};
use crate::render::fonts::{self, TermFonts};
use crate::render::grid_view::GridView;
use crate::render::palette::Palette;
use crate::shell_integration::{self, ShellPaths, submit_bytes, tty_options};
use crate::terminal::keys::{claude_submit, encode_paste};
use crate::terminal::session::{GridSize, Session};
use crate::terminal::signals::Signal;

const WINDOW: egui::Color32 = egui::Color32::from_rgb(0x1f, 0x21, 0x23);
const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(0x17, 0x1b, 0x1a);
const CARD: egui::Color32 = egui::Color32::from_rgb(0x21, 0x24, 0x26);
const SELECTED: egui::Color32 = egui::Color32::from_rgb(0x2a, 0x2d, 0x30);
const BORDER: egui::Color32 = egui::Color32::from_rgb(0x2c, 0x30, 0x31);
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xe4, 0xe6, 0xe7);
const STATUS_COLOR: egui::Color32 = egui::Color32::from_rgb(0x7d, 0x83, 0x87);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x5f, 0xd3, 0x8d);
const CLAUDE: egui::Color32 = egui::Color32::from_rgb(0xe8, 0x87, 0x5b);
const FONT_SIZE: f32 = 13.0;
const STRIP_ROWS: f32 = 5.0;
const STRIP_MARGIN: f32 = 10.0;
const SIDEBAR_WIDTH: f32 = 220.0;
const TITLEBAR_HEIGHT: f32 = 28.0;
const INSET: i8 = 8;
const RADIUS: u8 = 10;
const GRID_MARGIN: i8 = 12;

pub struct App {
    session: Session,
    paths: ShellPaths,
    palette: Palette,
    grid: GridView,
    input: InputBox,
    mode: Mode,
    shell_history: History,
    claude_history: History,
    claude_history_file: PathBuf,
    recalled: Option<String>,
    submit_pending: bool,
    names: HashSet<String>,
    cwd: PathBuf,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> std::io::Result<App> {
        fonts::install(&cc.egui_ctx);

        let ctx = cc.egui_ctx.clone();
        let parent_env = std::env::vars().collect();
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let paths =
            shell_integration::install(&home.join("Library/Application Support/tyme-term"))?;
        let options = tty_options(&paths, &parent_env);
        let shell_history = std::fs::read(home.join(".zsh_history"))
            .map(|bytes| parse_zsh_history(&bytes))
            .unwrap_or_default();
        let size = GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let session = Session::spawn(&options, size, Arc::new(move || ctx.request_repaint()))?;

        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
            o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never;
        });

        Ok(App {
            session,
            paths,
            palette: Palette::default(),
            grid: GridView::default(),
            input: InputBox::new(),
            mode: Mode::Starting,
            shell_history: History::new(shell_history),
            claude_history: History::new(Vec::new()),
            claude_history_file: home.join(".claude/history.jsonl"),
            recalled: None,
            submit_pending: false,
            names: HashSet::new(),
            cwd: home,
        })
    }

    fn handle_term_event(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::PtyWrite(text) => self.session.write(text.into_bytes()),
            Event::ColorRequest(index, format) => {
                let rgb = self
                    .palette
                    .rgb(index, self.session.emulator().term.colors());
                self.session.write(format(rgb).into_bytes());
            }
            Event::TextAreaSizeRequest(format) => {
                if let Some(size) = self.grid.size() {
                    self.session.write(format(size.into()).into_bytes());
                }
            }
            Event::ClipboardStore(_, text) => ctx.copy_text(text),
            Event::Title(title) => ctx.send_viewport_cmd(egui::ViewportCommand::Title(title)),
            Event::ResetTitle => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title("tyme-term".into()))
            }
            Event::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }

    fn route_input(&mut self, ctx: &egui::Context) {
        if self
            .recalled
            .as_deref()
            .is_some_and(|recalled| recalled != self.input.text())
        {
            self.history_mut().reset();
            self.recalled = None;
        }
        let term_mode = *self.session.emulator().term.mode();
        let state = self.input.state(ctx);
        let selection = self.grid.selection_text(&self.session);
        let mut mode = self.mode;
        let mut routes = Vec::new();
        let mut copied = None;

        ctx.input_mut(|i| {
            i.events.retain(|event| {
                let input = match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Input::Key {
                        key: *key,
                        mods: *modifiers,
                    },
                    egui::Event::Text(text) => Input::Text(text.clone()),
                    egui::Event::Copy if selection.is_some() => {
                        copied = selection.clone();
                        return false;
                    }
                    egui::Event::Paste(text) if !mode.box_active() => {
                        routes.push(Route::Pty(encode_paste(text, term_mode)));
                        return false;
                    }
                    _ => return true,
                };

                let box_was_active = mode.box_active();
                let routed = route(mode, &input, state, term_mode);
                mode = match routed {
                    Route::Toggle => mode.next(&ModeEvent::Toggle),
                    Route::Handoff(_) => mode.next(&ModeEvent::Handoff),
                    Route::EscToClaude => mode.next(&ModeEvent::EscWhileHidden),
                    _ => mode,
                };
                let keep = routed == Route::Box || (routed == Route::Ignore && !box_was_active);
                routes.push(routed);
                keep
            })
        });

        self.mode = mode;
        if let Some(text) = copied {
            ctx.copy_text(text);
        }
        for routed in routes {
            self.apply(ctx, routed);
        }
    }

    fn apply(&mut self, ctx: &egui::Context, routed: Route) {
        match routed {
            Route::Pty(bytes) | Route::Handoff(bytes) => self.write_input(bytes),
            Route::EscToClaude => self.write_input(b"\x1b".to_vec()),
            Route::Submit => self.submit(ctx),
            Route::ClearBox => {
                self.input.take();
            }
            Route::HistoryPrev => self.recall(ctx, true),
            Route::HistoryNext => self.recall(ctx, false),
            Route::Box | Route::Toggle | Route::Ignore => {}
        }
    }

    /// One submit file is shared by every shell submit, so a second one waits until zsh has read the first.
    fn submit(&mut self, ctx: &egui::Context) {
        let claude = matches!(self.mode, Mode::Claude(_));
        if !claude && self.submit_pending {
            return;
        }
        let text = self.input.take();
        let bytes = if claude {
            claude_submit(&text)
        } else {
            match submit_bytes(&self.paths, &text) {
                Ok(bytes) => {
                    self.submit_pending = true;
                    bytes
                }
                Err(_) => {
                    self.input.set_text(ctx, text);
                    return;
                }
            }
        };
        self.write_input(bytes);
        self.history_mut().push(text);
        self.recalled = None;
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

    fn history_mut(&mut self) -> &mut History {
        match self.mode {
            Mode::Claude(_) => &mut self.claude_history,
            _ => &mut self.shell_history,
        }
    }

    fn load_claude_history(&mut self) {
        self.claude_history = History::new(
            std::fs::read_to_string(&self.claude_history_file)
                .map(|text| parse_claude_history(&text, &self.cwd))
                .unwrap_or_default(),
        );
    }

    fn write_input(&mut self, bytes: Vec<u8>) {
        self.session.emulator().term.scroll_display(Scroll::Bottom);
        self.session.write(bytes);
    }

    fn show_strip(&mut self, ui: &mut egui::Ui, fonts: &TermFonts) {
        if self.mode.box_active() {
            if matches!(self.mode, Mode::Claude(_)) {
                self.input.show(ui, BoxKind::Claude, fonts, None);
                return;
            }
            let font = fonts.regular.clone();
            let (names, cwd) = (&self.names, &self.cwd);
            let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
                let text = buffer.as_str();
                let tokens = tokenize(text, &|word| is_known(names, cwd, word));
                ui.fonts_mut(|f| f.layout_job(layout_job(text, &tokens, font.clone(), wrap_width)))
            };
            self.input
                .show(ui, BoxKind::Shell, fonts, Some(&mut layouter));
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

    fn show_sidebar(&self, ui: &mut egui::Ui) {
        let drag = ui.interact(
            egui::Rect::from_min_size(
                ui.max_rect().min,
                egui::vec2(ui.max_rect().width(), TITLEBAR_HEIGHT),
            ),
            ui.scope_id().with("titlebar"),
            egui::Sense::drag(),
        );
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        ui.add_space(TITLEBAR_HEIGHT + 8.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("»").size(20.0).color(ACCENT));
            ui.label(egui::RichText::new("tyme-term").size(16.0).color(TEXT));
        });
        ui.add_space(18.0);
        ui.label(
            egui::RichText::new("SESSION")
                .size(11.0)
                .color(STATUS_COLOR),
        );
        ui.add_space(6.0);

        let (icon, color) = match self.mode {
            Mode::Claude(_) => ("✳", CLAUDE),
            _ => (">_", ACCENT),
        };
        let folder = self
            .cwd
            .file_name()
            .map_or_else(|| "/".into(), |name| name.to_string_lossy());
        egui::Frame::NONE
            .fill(SELECTED)
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(icon).monospace().color(color));
                    ui.label(egui::RichText::new(folder).size(14.0).color(TEXT));
                });
            });
    }
}

fn is_known(names: &HashSet<String>, cwd: &Path, word: &str) -> bool {
    names.contains(word) || (word.contains('/') && cwd.join(word).exists())
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for event in self.session.events() {
            self.handle_term_event(&ctx, event);
        }
        let was_claude = matches!(self.mode, Mode::Claude(_));
        for signal in self.session.signals() {
            match &signal {
                Signal::Prompt => self.names = load_names(&self.paths.session_dir.join("names")),
                Signal::Cwd(path) => self.cwd = path.clone(),
                Signal::Submitted => self.submit_pending = false,
                _ => {}
            }
            self.mode = self.mode.next(&ModeEvent::Signal(signal));
        }
        if !was_claude && matches!(self.mode, Mode::Claude(_)) {
            self.load_claude_history();
        }
        self.route_input(&ctx);

        let fonts = TermFonts::measure(&ctx, FONT_SIZE);
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(SIDEBAR_WIDTH)
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(WINDOW)
                    .inner_margin(egui::Margin::symmetric(14, 0)),
            )
            .show(ui, |ui| self.show_sidebar(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(WINDOW).inner_margin(egui::Margin {
                left: 0,
                right: INSET,
                top: INSET,
                bottom: INSET,
            }))
            .show(ui, |ui| {
                ui.painter().rect(
                    ui.max_rect(),
                    RADIUS,
                    BACKGROUND,
                    egui::Stroke::new(1.0, BORDER),
                    egui::StrokeKind::Inside,
                );
                let strip = egui::Panel::bottom("strip")
                    .resizable(false)
                    .show_separator_line(false)
                    .exact_size(STRIP_ROWS * fonts.cell_height + 4.0 * STRIP_MARGIN)
                    .frame(egui::Frame::NONE.inner_margin(STRIP_MARGIN))
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .fill(CARD)
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .corner_radius(8)
                            .inner_margin(STRIP_MARGIN)
                            .show(ui, |ui| {
                                ui.set_min_size(ui.available_size());
                                self.show_strip(ui, &fonts);
                            });
                    });
                let pressed_in_strip = ctx.input(|i| {
                    i.pointer.any_pressed()
                        && i.pointer
                            .press_origin()
                            .is_some_and(|pos| strip.response.rect.contains(pos))
                });
                if pressed_in_strip {
                    self.session.emulator().term.selection = None;
                }

                let show_cursor = !self.mode.box_active();
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.inner_margin(GRID_MARGIN))
                    .show(ui, |ui| {
                        let rect = ui.available_rect_before_wrap();
                        self.grid.show(
                            ui,
                            rect,
                            &mut self.session,
                            &self.palette,
                            &fonts,
                            show_cursor,
                        );
                    });
            });
    }
}
