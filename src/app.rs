use std::path::PathBuf;

use eframe::egui;

use crate::layout::TabId;
use crate::render::fonts::{self, TermFonts};
use crate::render::palette::Palette;
use crate::render::sidebar;
use crate::render::theme::{BACKGROUND, BORDER, CARD, WINDOW};
use crate::tab::{Tab, TabEvent};
use crate::terminal::session::GridSize;

const FONT_SIZE: f32 = 13.0;
const STRIP_ROWS: f32 = 5.0;
const STRIP_MARGIN: f32 = 10.0;
const SIDEBAR_WIDTH: f32 = 220.0;
const INSET: i8 = 8;
const RADIUS: u8 = 10;
const GRID_MARGIN: i8 = 12;

pub struct App {
    tab: Tab,
    palette: Palette,
    home: PathBuf,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> std::io::Result<App> {
        fonts::install(&cc.egui_ctx);

        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let size = GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let tab = Tab::spawn(&cc.egui_ctx, TabId(1), &home, &home, size)?;

        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
            o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never;
        });

        Ok(App {
            tab,
            palette: Palette::default(),
            home,
        })
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for event in self.tab.update(&ctx, &self.palette) {
            match event {
                TabEvent::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                TabEvent::Title(title) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title(title))
                }
                TabEvent::ResetTitle => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title("tyme-term".into()))
                }
            }
        }
        self.tab.route_input(&ctx);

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
            .show(ui, |ui| {
                sidebar::header(ui);
                sidebar::tab_row(ui, &self.tab.row(&self.home), true);
            });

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
                                self.tab.show_strip(ui, &fonts);
                            });
                    });
                let pressed_in_strip = ctx.input(|i| {
                    i.pointer.any_pressed()
                        && i.pointer
                            .press_origin()
                            .is_some_and(|pos| strip.response.rect.contains(pos))
                });
                if pressed_in_strip {
                    self.tab.clear_selection();
                }

                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.inner_margin(GRID_MARGIN))
                    .show(ui, |ui| {
                        let rect = ui.available_rect_before_wrap();
                        self.tab.show_grid(ui, rect, &self.palette, &fonts);
                    });
            });
    }
}
