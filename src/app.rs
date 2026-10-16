use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::event::Event;
use alacritty_terminal::tty::{Options, Shell};
use eframe::egui;

use crate::fonts::{self, TermFonts};
use crate::grid_view::GridView;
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

        Ok(App {
            session,
            palette: Palette::default(),
            grid: GridView::default(),
        })
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for event in self.session.events() {
            if let Event::Exit = event {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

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
