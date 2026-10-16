use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::tty::{Options, Shell};
use eframe::egui;

use crate::fonts::{self, TermFonts};
use crate::grid_view::GridView;
use crate::keys::{encode_key, encode_paste, encode_text};
use crate::palette::Palette;
use crate::session::{GridSize, Session};

const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x1e, 0x1e);
const FONT_SIZE: f32 = 13.0;

pub struct App {
    session: Session,
    palette: Palette,
    grid: GridView,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> std::io::Result<App> {
        fonts::install(&cc.egui_ctx);

        let ctx = cc.egui_ctx.clone();
        let options = Options {
            shell: Some(Shell::new("/bin/zsh".into(), vec!["-l".into()])),
            env: HashMap::from([
                ("TERM".into(), "xterm-256color".into()),
                ("COLORTERM".into(), "truecolor".into()),
            ]),
            ..Default::default()
        };
        let size = GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let session = Session::spawn(&options, size, Arc::new(move || ctx.request_repaint()))?;

        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        Ok(App {
            session,
            palette: Palette::default(),
            grid: GridView::default(),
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

    fn forward_input(&mut self, ctx: &egui::Context) {
        let mode = *self.session.emulator().term.mode();
        let mut writes = Vec::new();
        let selection = self.grid.selection_text(&self.session);
        let mut copied = None;
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                if matches!(event, egui::Event::Copy) && selection.is_some() {
                    copied = selection.clone();
                    return false;
                }
                let bytes = match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => encode_key(*key, *modifiers, mode),
                    egui::Event::Text(text) => Some(encode_text(text)),
                    egui::Event::Paste(text) => Some(encode_paste(text, mode)),
                    _ => None,
                };
                match bytes {
                    Some(bytes) => {
                        writes.push(bytes);
                        false
                    }
                    None => true,
                }
            })
        });
        if let Some(text) = copied {
            ctx.copy_text(text);
        }
        if !writes.is_empty() {
            self.session.emulator().term.scroll_display(Scroll::Bottom);
        }
        for bytes in writes {
            self.session.write(bytes);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for event in self.session.events() {
            self.handle_term_event(&ctx, event);
        }
        self.forward_input(&ctx);

        let fonts = TermFonts::measure(&ctx, FONT_SIZE);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| {
                let rect = ui.available_rect_before_wrap();
                self.grid
                    .show(ui, rect, &mut self.session, &self.palette, &fonts, true);
            });
    }
}
