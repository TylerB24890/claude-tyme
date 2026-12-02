use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, Color32, FontId, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, pos2, vec2,
};

use crate::changes::{Change, Status};
use crate::editor::open_file::is_markdown;
use crate::editor::tree::{FileTree, Node};
use crate::render::changes_panel::status_mark;
use crate::render::theme::{
    ACCENT, CHANGED_FOLDER, FOLDER, ROW_MARGIN, SELECTED, STATUS_COLOR, TEXT, row as list_row,
};

const INDENT: f32 = 12.0;
pub const ICON: f32 = 12.0;
const ICON_STROKE: f32 = 1.2;
const FOLD: f32 = 3.0;

pub enum TreeAction {
    None,
    Toggle(PathBuf),
    Open(PathBuf, bool),
    ViewChanges(PathBuf),
}

pub fn show(
    ui: &mut egui::Ui,
    tree: &FileTree,
    shown: Option<&Path>,
    unsaved: &[&Path],
    changes: &[Change],
    scroll_to: Option<usize>,
    font: FontId,
) -> TreeAction {
    let mut action = TreeAction::None;
    let statuses: HashMap<&Path, Status> = changes
        .iter()
        .map(|change| (change.path.as_path(), change.status))
        .collect();
    let changed_dirs: HashSet<&Path> = changes
        .iter()
        .flat_map(|change| {
            change
                .path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(&tree.root))
        })
        .collect();
    let rows = tree.rows();
    let text_height = ui.fonts_mut(|f| f.row_height(&font));
    let row_height = text_height + 2.0 * ROW_MARGIN as f32;
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
    if let Some(row) = scroll_to {
        let offset = row as f32 * row_height - ui.available_height() / 2.0;
        area = area.vertical_scroll_offset(offset.max(0.0));
    }
    area.show_rows(ui, row_height, rows.len(), |ui, range| {
        for &(depth, node) in &rows[range] {
            let path = tree.root.join(&node.path);
            let selected = shown == Some(path.as_path());
            let status = statuses.get(path.as_path()).copied();
            let color = match status {
                Some(status) => status_mark(status).1,
                None if changed_dirs.contains(path.as_path()) => CHANGED_FOLDER,
                None if node.ignored => STATUS_COLOR,
                None => TEXT,
            };
            let dot = if unsaved.contains(&path.as_path()) {
                " ●"
            } else {
                ""
            };
            let fill = if selected {
                SELECTED
            } else {
                egui::Color32::TRANSPARENT
            };
            let margin = Margin::symmetric(6, ROW_MARGIN);
            let response = list_row(ui, fill, 6, margin, Sense::click(), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * INDENT);
                    let marker = match (node.is_dir, tree.is_expanded(&node.path)) {
                        (true, true) => "▾",
                        (true, false) => "▸",
                        (false, _) => " ",
                    };
                    ui.label(RichText::new(marker).font(font.clone()).color(STATUS_COLOR));
                    let (icon, _) = ui.allocate_exact_size(vec2(ICON, text_height), Sense::hover());
                    paint_icon(ui.painter(), icon, node, &font);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{}{dot}", node.name))
                                .font(font.clone())
                                .color(color),
                        )
                        .truncate(),
                    );
                });
            });
            if status.is_some() && !node.is_dir {
                response.context_menu(|ui| {
                    if ui.button("View Changes").clicked() {
                        action = TreeAction::ViewChanges(path.clone());
                    }
                });
            }
            if response.double_clicked() && !node.is_dir {
                action = TreeAction::Open(node.path.clone(), false);
            } else if response.clicked() {
                action = if node.is_dir {
                    TreeAction::Toggle(node.path.clone())
                } else {
                    TreeAction::Open(node.path.clone(), true)
                };
            }
        }
    });
    action
}

fn paint_icon(painter: &egui::Painter, rect: Rect, node: &Node, font: &FontId) {
    if node.is_dir {
        paint_folder(painter, rect.center(), FOLDER);
    } else if is_markdown(&node.path) {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "¶",
            font.clone(),
            ACCENT,
        );
    } else {
        paint_page(painter, rect.center(), STATUS_COLOR);
    }
}

pub fn paint_page(painter: &egui::Painter, center: Pos2, color: Color32) {
    let stroke = Stroke::new(ICON_STROKE, color);
    let page = Rect::from_center_size(center, vec2(ICON * 0.75, ICON));
    let fold_x = page.right() - FOLD;
    let fold_y = page.top() + FOLD;
    painter.add(Shape::closed_line(
        vec![
            page.left_top(),
            pos2(fold_x, page.top()),
            pos2(page.right(), fold_y),
            page.right_bottom(),
            page.left_bottom(),
        ],
        stroke,
    ));
    painter.add(Shape::line(
        vec![
            pos2(fold_x, page.top()),
            pos2(fold_x, fold_y),
            pos2(page.right(), fold_y),
        ],
        stroke,
    ));
}

pub fn paint_folder(painter: &egui::Painter, center: Pos2, color: Color32) {
    let stroke = Stroke::new(ICON_STROKE, color);
    let body = Rect::from_center_size(center, vec2(ICON, ICON * 0.75));
    let tab_top = body.top() - FOLD / 2.0;
    painter.rect_stroke(body, 1.5, stroke, egui::StrokeKind::Inside);
    painter.add(Shape::line(
        vec![
            pos2(body.left() + 0.5, body.top()),
            pos2(body.left() + 0.5, tab_top),
            pos2(body.left() + ICON * 0.4, tab_top),
            pos2(body.left() + ICON * 0.5, body.top()),
        ],
        stroke,
    ));
}
