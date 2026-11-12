use eframe::egui;
use tyme_term::app::App;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Tyme Term")
            .with_icon(egui::IconData::default())
            .with_inner_size([1000.0, 650.0])
            .with_min_inner_size([400.0, 200.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native(
        "Tyme Term",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)?))),
    )
}
