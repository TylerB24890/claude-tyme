use std::path::{Path, PathBuf};

use eframe::egui::{self, FontId, Margin, RichText, Sense};

use crate::editor::tree::FileTree;
use crate::render::theme::{SELECTED, STATUS_COLOR, TEXT};

const INDENT: f32 = 12.0;
const ROW_MARGIN: i8 = 2;

pub enum TreeAction {
    None,
    Toggle(PathBuf),
    Open(PathBuf),
}

pub fn show(ui: &mut egui::Ui, tree: &FileTree, shown: Option<&Path>, font: FontId) -> TreeAction {
    let mut action = TreeAction::None;
    let rows = tree.rows();
    let row_height = ui.fonts_mut(|f| f.row_height(&font)) + 2.0 * ROW_MARGIN as f32;
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(ui, row_height, rows.len(), |ui, range| {
            for &(depth, node) in &rows[range] {
                let selected = shown == Some(tree.root.join(&node.path).as_path());
                let fill = if selected {
                    SELECTED
                } else {
                    egui::Color32::TRANSPARENT
                };
                let response = egui::Frame::NONE
                    .fill(fill)
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(6, ROW_MARGIN))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.add_space(depth as f32 * INDENT);
                            let marker = match (node.is_dir, tree.is_expanded(&node.path)) {
                                (true, true) => "▾",
                                (true, false) => "▸",
                                (false, _) => " ",
                            };
                            ui.label(RichText::new(marker).font(font.clone()).color(STATUS_COLOR));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&node.name).font(font.clone()).color(TEXT),
                                )
                                .truncate(),
                            );
                        });
                    })
                    .response
                    .interact(Sense::click());
                if response.clicked() {
                    action = if node.is_dir {
                        TreeAction::Toggle(node.path.clone())
                    } else {
                        TreeAction::Open(node.path.clone())
                    };
                }
            }
        });
    action
}
