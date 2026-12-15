use claude_tyme::app::{APP_NAME, App};
use claude_tyme::open_documents;
use eframe::egui;

fn main() -> eframe::Result {
    open_documents::listen();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_icon(egui::IconData::default())
            .with_inner_size([1900.0, 1270.0])
            .with_min_inner_size([400.0, 200.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)?))),
    )
}
