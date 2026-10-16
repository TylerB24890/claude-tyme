use eframe::egui;

const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x1e, 0x1e);

pub struct App;

impl App {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> App {
        App
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |_ui| {});
    }
}
