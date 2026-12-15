use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::text::CCursorRange;
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align2, Color32, FontId, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, pos2, vec2,
};

use crate::background::in_background;
use crate::changes::{Change, Status};
use crate::editor::file_ops;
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

pub enum Target {
    New { dir: PathBuf, folder: bool },
    Rename(PathBuf),
}

/// A name being typed in the tree, for a new file or folder or to rename one.
pub struct Naming {
    pub target: Target,
    pub text: String,
}

pub enum TreeAction {
    None,
    Toggle(PathBuf),
    Open(PathBuf, bool),
    OpenInPopOut(PathBuf),
    Select(PathBuf),
    SelectToggle(PathBuf),
    SelectTo(PathBuf),
    ViewChanges(PathBuf),
    Name(Naming),
    Create(PathBuf, String, bool),
    Rename(PathBuf, String),
    Duplicate(PathBuf),
    Paste(PathBuf),
    Delete(Vec<PathBuf>),
    Move(Vec<PathBuf>, PathBuf),
}

struct Dragged(Vec<PathBuf>);

enum Row<'a> {
    Node(usize, &'a Node),
    Naming(usize),
}

pub fn show(
    ui: &mut egui::Ui,
    tree: &mut FileTree,
    shown: Option<&Path>,
    unsaved: &[&Path],
    changes: &[Change],
    naming: &mut Option<Naming>,
    font: FontId,
) -> TreeAction {
    let scroll_to = tree.take_reveal_row();
    let tree = &*tree;
    let mut action = TreeAction::None;

    let statuses: HashMap<&Path, Status> = changes
        .iter()
        .map(|change| (change.path.as_path(), change.status))
        .collect();
    let changed_dirs = folders_with_changes(changes, &tree.root);
    let rows = rows_with_naming(tree, naming.as_ref());

    let text_height = ui.fonts_mut(|f| f.row_height(&font));
    let row_height = text_height + 2.0 * ROW_MARGIN as f32;
    let margin = Margin::symmetric(6, ROW_MARGIN);
    ui.spacing_mut().item_spacing.y = 0.0;

    let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
    if let Some(row) = scroll_to {
        let offset = row as f32 * row_height - ui.available_height() / 2.0;
        area = area.vertical_scroll_offset(offset.max(0.0));
    }

    let mut drawn = false;
    let output = area.show_rows(ui, row_height, rows.len(), |ui, range| {
        for row in &rows[range] {
            let (depth, node) = match *row {
                Row::Node(depth, node) => (depth, node),
                Row::Naming(depth) => {
                    naming_row(ui, depth, naming, &font, text_height, margin, &mut action);
                    drawn = true;
                    continue;
                }
            };

            let path = tree.root.join(&node.path);
            let status = statuses.get(path.as_path()).copied();
            let renaming = matches!(
                naming,
                Some(Naming {
                    target: Target::Rename(renamed),
                    ..
                }) if *renamed == path
            );
            let color = row_color(status, changed_dirs.contains(path.as_path()), node);
            let dot = if unsaved.contains(&path.as_path()) {
                " ●"
            } else {
                ""
            };
            let fill = if shown == Some(path.as_path()) || tree.selection.contains(&path) {
                SELECTED
            } else {
                egui::Color32::TRANSPARENT
            };

            let response = list_row(ui, fill, 6, margin, Sense::click_and_drag(), |ui| {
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

                    if renaming {
                        name_field(ui, naming, &font, &mut action);
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}{dot}", node.name))
                                    .font(font.clone())
                                    .color(color),
                            )
                            .truncate(),
                        );
                    }
                });
            });
            if renaming {
                drawn = true;
                continue;
            }

            row_events(
                ui,
                tree,
                node,
                path,
                &response,
                status.is_some(),
                &mut action,
            );
        }
    });
    if !drawn {
        *naming = None;
    }

    space_below_rows(ui, &output, &tree.root, &mut action);
    action
}

fn folders_with_changes<'a>(changes: &'a [Change], root: &Path) -> HashSet<&'a Path> {
    changes
        .iter()
        .flat_map(|change| {
            change
                .path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
        })
        .collect()
}

fn row_color(status: Option<Status>, holds_changes: bool, node: &Node) -> Color32 {
    match status {
        Some(status) => status_mark(status).1,
        None if holds_changes => CHANGED_FOLDER,
        None if node.ignored => STATUS_COLOR,
        None => TEXT,
    }
}

/// The row where a new file or folder gets its name.
fn naming_row(
    ui: &mut egui::Ui,
    depth: usize,
    naming: &mut Option<Naming>,
    font: &FontId,
    text_height: f32,
    margin: Margin,
    action: &mut TreeAction,
) {
    let folder = matches!(
        naming,
        Some(Naming {
            target: Target::New { folder: true, .. },
            ..
        })
    );

    list_row(ui, Color32::TRANSPARENT, 6, margin, Sense::hover(), |ui| {
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * INDENT);
            ui.label(RichText::new(" ").font(font.clone()));
            let (icon, _) = ui.allocate_exact_size(vec2(ICON, text_height), Sense::hover());
            if folder {
                paint_folder(ui.painter(), icon.center(), FOLDER);
            } else {
                paint_page(ui.painter(), icon.center(), STATUS_COLOR);
            }
            name_field(ui, naming, font, action);
        });
    });
}

/// Turns what the pointer did to a row into the tree's action: selecting, dragging, dropping, its menu, or a click.
fn row_events(
    ui: &egui::Ui,
    tree: &FileTree,
    node: &Node,
    path: PathBuf,
    response: &egui::Response,
    changed: bool,
    action: &mut TreeAction,
) {
    let targets = || {
        if tree.selection.contains(&path) {
            tree.selected()
        } else {
            vec![path.clone()]
        }
    };

    if (response.secondary_clicked() || response.drag_started()) && !tree.selection.contains(&path)
    {
        *action = TreeAction::Select(path.clone());
    }
    if response.drag_started() {
        egui::DragAndDrop::set_payload(ui.ctx(), Dragged(targets()));
    }
    if node.is_dir {
        drop_target(ui, response, &path, action);
    }
    response.context_menu(|ui| {
        row_menu(ui, &path, node, changed, targets(), action);
    });

    if response.double_clicked() && !node.is_dir {
        *action = TreeAction::Open(node.path.clone(), false);
    } else if response.clicked() {
        let mods = ui.input(|i| i.modifiers);
        *action = if mods.command {
            TreeAction::SelectToggle(path)
        } else if mods.shift {
            TreeAction::SelectTo(path)
        } else if node.is_dir {
            TreeAction::Toggle(node.path.clone())
        } else {
            TreeAction::Open(node.path.clone(), true)
        };
    }
}

/// The empty space under the last row takes drops and the menu for the project's root folder.
fn space_below_rows(
    ui: &egui::Ui,
    output: &egui::scroll_area::ScrollAreaOutput<()>,
    root: &Path,
    action: &mut TreeAction,
) {
    let inner = output.inner_rect;
    let below = inner.top() + output.content_size.y - output.state.clamped_offset().y;
    if below >= inner.bottom() {
        return;
    }

    let empty = Rect::from_min_max(pos2(inner.left(), below), inner.max);
    let response = ui.interact(empty, ui.scope_id().with("tree-empty"), Sense::click());
    drop_target(ui, &response, root, action);
    response.context_menu(|ui| folder_items(ui, root, action));
}

/// Outlines a folder the dragged rows can move into, and moves them there when dropped.
fn drop_target(ui: &egui::Ui, response: &egui::Response, dir: &Path, action: &mut TreeAction) {
    let accepts = |dragged: &Dragged| file_ops::can_move(&dragged.0, dir);
    if response
        .dnd_hover_payload::<Dragged>()
        .is_some_and(|dragged| accepts(&dragged))
    {
        ui.painter().rect_stroke(
            response.rect,
            6,
            Stroke::new(1.5, ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(dragged) = response
        .dnd_release_payload::<Dragged>()
        .filter(|dragged| accepts(dragged))
    {
        *action = TreeAction::Move(dragged.0.clone(), dir.to_path_buf());
    }
}

/// The tree's rows, with a row for a new file or folder at the top of the folder it goes in.
fn rows_with_naming<'a>(tree: &'a FileTree, naming: Option<&Naming>) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = tree
        .rows()
        .into_iter()
        .map(|(depth, node)| Row::Node(depth, node))
        .collect();
    let Some(Naming {
        target: Target::New { dir, .. },
        ..
    }) = naming
    else {
        return rows;
    };
    if *dir == tree.root {
        rows.insert(0, Row::Naming(0));
    } else if let Some((index, depth)) =
        rows.iter().enumerate().find_map(|(index, row)| match row {
            Row::Node(depth, node)
                if tree.root.join(&node.path) == *dir && tree.is_expanded(&node.path) =>
            {
                Some((index, *depth))
            }
            _ => None,
        })
    {
        rows.insert(index + 1, Row::Naming(depth + 1));
    }
    rows
}

/// Focus never leaves on a click elsewhere (surrender_focus_on is Never), so a click away is caught here and applies the name.
fn name_field(
    ui: &mut egui::Ui,
    naming: &mut Option<Naming>,
    font: &FontId,
    action: &mut TreeAction,
) {
    let Some(current) = naming.as_mut() else {
        return;
    };
    let id = egui::Id::unique("file-tree-name");
    let edit = ui.add(
        egui::TextEdit::singleline(&mut current.text)
            .id(id)
            .font(font.clone())
            .text_color(TEXT)
            .desired_width(f32::INFINITY),
    );
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if edit.lost_focus() && escape {
        *naming = None;
    } else if edit.lost_focus() || edit.clicked_elsewhere() {
        if let Some(done) = naming.take() {
            *action = finish(done);
        }
    } else if !edit.has_focus() {
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::select_all_str(&current.text)));
        state.store(ui.ctx(), id);
        edit.request_focus();
    }
}

fn finish(naming: Naming) -> TreeAction {
    let name = naming.text.trim().to_owned();
    match naming.target {
        _ if name.is_empty() => TreeAction::None,
        Target::New { dir, folder } => TreeAction::Create(dir, name, folder),
        Target::Rename(path) if path.file_name().is_some_and(|old| *old == *name) => {
            TreeAction::None
        }
        Target::Rename(path) => TreeAction::Rename(path, name),
    }
}

fn folder_items(ui: &mut egui::Ui, dir: &Path, action: &mut TreeAction) {
    let new = |folder| {
        TreeAction::Name(Naming {
            target: Target::New {
                dir: dir.to_path_buf(),
                folder,
            },
            text: String::new(),
        })
    };
    if ui.button("New File…").clicked() {
        *action = new(false);
    }
    if ui.button("New Folder…").clicked() {
        *action = new(true);
    }
    if !file_ops::clipboard_files().is_empty() && ui.button("Paste").clicked() {
        *action = TreeAction::Paste(dir.to_path_buf());
    }
}

/// `targets` is what Copy and Delete act on; the other items show only when that is the clicked row alone.
fn row_menu(
    ui: &mut egui::Ui,
    path: &Path,
    node: &Node,
    changed: bool,
    targets: Vec<PathBuf>,
    action: &mut TreeAction,
) {
    let single = targets.len() == 1 && targets[0] == path;
    let dir = if node.is_dir {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    if single && !node.is_dir {
        if ui.button("Open in Popout Editor").clicked() {
            *action = TreeAction::OpenInPopOut(node.path.clone());
        }
        ui.separator();
    }
    if single {
        folder_items(ui, dir, action);
        ui.separator();
    }
    if ui.button("Copy").clicked() {
        file_ops::copy_to_clipboard(&targets);
    }
    if single && !node.is_dir && ui.button("Duplicate").clicked() {
        *action = TreeAction::Duplicate(path.to_path_buf());
    }
    if single && ui.button("Rename…").clicked() {
        *action = TreeAction::Name(Naming {
            target: Target::Rename(path.to_path_buf()),
            text: node.name.clone(),
        });
    }
    if ui.button("Delete").clicked() {
        *action = TreeAction::Delete(targets);
    }
    if !single {
        return;
    }
    ui.separator();
    if ui.button("Copy Path").clicked() {
        ui.ctx().copy_text(path.to_string_lossy().into_owned());
    }
    if ui.button("Copy Relative Path").clicked() {
        ui.ctx().copy_text(node.path.to_string_lossy().into_owned());
    }
    if ui.button("Reveal in Finder").clicked() {
        let path = path.to_path_buf();
        in_background(move || Command::new("open").arg("-R").arg(path).status());
    }
    if changed && !node.is_dir {
        ui.separator();
        if ui.button("View Changes").clicked() {
            *action = TreeAction::ViewChanges(path.to_path_buf());
        }
    }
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
