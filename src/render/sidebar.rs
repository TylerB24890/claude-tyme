use std::collections::HashMap;
use std::time::Duration;

use eframe::egui::text::CCursorRange;
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{self, Margin, RichText, Sense, Stroke};

use crate::activity::Activity;
use crate::input::routing::Shortcut;
use crate::layout::{Group, GroupId, Item, Layout, Place, TabId};
use crate::render::file_tree::{ICON, paint_folder, paint_page};
use crate::render::theme::{
    ACCENT, BORDER, CLAUDE, ERROR, SELECTED, STATUS_COLOR, TEXT, row as list_row,
};
use crate::selection::Selection;

const TITLEBAR_HEIGHT: f32 = 28.0;
const HEADER_BUTTON: f32 = 22.0;
const DOT_RADIUS: f32 = 3.5;
const PULSE_SECONDS: f64 = 1.2;
const GROUP_INDENT: f32 = 12.0;
const CLOSE_SIZE: f32 = 16.0;
const TRAILING: f32 = 16.0;
const EMPTY_MIN_HEIGHT: f32 = 40.0;
const PULSE_FRAME: Duration = Duration::from_millis(50);
const SPIN_SECONDS: f64 = 1.0;
const SPIN_SWEEP: f64 = std::f64::consts::TAU * 0.75;
const SPIN_POINTS: u32 = 12;
const SPIN_RADIUS: f32 = 4.5;

pub struct TabRow {
    pub claude: bool,
    pub label: String,
    pub branch: Option<String>,
    pub project: String,
    pub status: Activity,
    pub files: Vec<FileRow>,
    pub shown_file: Option<usize>,
}

#[derive(Clone, Copy)]
pub struct Panels {
    pub tree: bool,
    pub changes: bool,
    pub picker: bool,
}

pub struct FileRow {
    pub label: String,
    pub dirty: bool,
    pub preview: bool,
}

pub struct Rename {
    group: GroupId,
    text: String,
}

#[derive(Clone, PartialEq, Debug)]
pub enum SidebarAction {
    Activate(TabId),
    Toggle(TabId),
    Extend(TabId),
    NewTab,
    NewGroup,
    NewTabInGroup(GroupId),
    CreateGroup(TabId),
    Ungroup(TabId),
    Close(TabId),
    ShowFile(TabId, usize),
    CloseFile(TabId, usize),
    RemoveGroup(GroupId),
    RenameGroup(GroupId, String),
    ToggleCollapsed(GroupId),
    MoveTab(TabId, Place),
    MoveGroup(GroupId, Place),
    Shortcut(Shortcut),
}

#[derive(Clone, Copy)]
enum Dragged {
    Tab(TabId),
    Group(GroupId),
}

fn moved(dragged: Dragged, place: Place) -> SidebarAction {
    match dragged {
        Dragged::Tab(id) => SidebarAction::MoveTab(id, place),
        Dragged::Group(id) => SidebarAction::MoveGroup(id, place),
    }
}

pub fn show(
    ui: &mut egui::Ui,
    layout: &Layout,
    rows: &HashMap<TabId, TabRow>,
    active: TabId,
    selection: &Selection,
    renaming: &mut Option<Rename>,
    open: Panels,
) -> Vec<SidebarAction> {
    let mut actions = Vec::new();
    header(ui, open, &mut actions);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for item in &layout.items {
                match item {
                    Item::Tab(id) => {
                        tab_entry(ui, *id, rows, active, selection, false, &mut actions)
                    }
                    Item::Group(group) => {
                        group_entry(ui, group, rows, active, selection, renaming, &mut actions)
                    }
                }
            }
            empty_space(ui, &mut actions);
        });
    actions
}

fn empty_space(ui: &mut egui::Ui, actions: &mut Vec<SidebarAction>) {
    let height = ui.available_height().max(EMPTY_MIN_HEIGHT);
    let (rest, empty) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    if empty.dnd_hover_payload::<Dragged>().is_some() {
        drop_line(ui, rest, rest.top());
    }
    if let Some(dragged) = empty.dnd_release_payload::<Dragged>() {
        actions.push(moved(*dragged, Place::End));
    }
    empty.context_menu(|ui| {
        if ui.button("New Tab Group").clicked() {
            actions.push(SidebarAction::NewGroup);
        }
        if ui.button("New Tab").clicked() {
            actions.push(SidebarAction::NewTab);
        }
    });
}

fn tab_entry(
    ui: &mut egui::Ui,
    id: TabId,
    rows: &HashMap<TabId, TabRow>,
    active: TabId,
    selection: &Selection,
    grouped: bool,
    actions: &mut Vec<SidebarAction>,
) {
    let Some(row) = rows.get(&id) else {
        return;
    };
    let (response, close) = tab_row(ui, row, id == active, selection.contains(id));
    if close {
        actions.push(SidebarAction::Close(id));
    }
    response.dnd_set_drag_payload(Dragged::Tab(id));
    tab_drop(ui, &response, id, grouped, actions);
    if response.clicked() {
        let mods = ui.input(|i| i.modifiers);
        actions.push(if mods.command {
            SidebarAction::Toggle(id)
        } else if mods.shift {
            SidebarAction::Extend(id)
        } else {
            SidebarAction::Activate(id)
        });
    }
    response.context_menu(|ui| {
        if ui.button("Create group").clicked() {
            actions.push(SidebarAction::CreateGroup(id));
        }
        if grouped && ui.button("Remove from group").clicked() {
            actions.push(SidebarAction::Ungroup(id));
        }
        if ui.button("Close").clicked() {
            actions.push(SidebarAction::Close(id));
        }
    });
    for (index, file) in row.files.iter().enumerate() {
        let shown = id == active && row.shown_file == Some(index);
        let (response, close) = file_row(ui, file, shown);
        if close {
            actions.push(SidebarAction::CloseFile(id, index));
        } else if response.clicked() {
            actions.push(SidebarAction::ShowFile(id, index));
        }
    }
}

fn header_button(
    ui: &mut egui::Ui,
    tooltip: &str,
    active: bool,
    paint: fn(&egui::Painter, egui::Pos2, egui::Color32),
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(HEADER_BUTTON, HEADER_BUTTON), Sense::click());
    if active || response.hovered() {
        ui.painter().rect_filled(rect, 4.0, SELECTED);
    }
    let color = if active {
        ACCENT
    } else if response.hovered() {
        TEXT
    } else {
        STATUS_COLOR
    };
    paint(ui.painter(), rect.center(), color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
        .clicked()
}

fn paint_search(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = Stroke::new(1.5, color);
    let radius = ICON * 0.3;
    let lens = center - egui::vec2(ICON * 0.12, ICON * 0.12);
    painter.circle_stroke(lens, radius, stroke);
    let reach = radius * std::f32::consts::FRAC_1_SQRT_2;
    painter.line_segment(
        [
            lens + egui::vec2(reach, reach),
            center + egui::vec2(ICON * 0.4, ICON * 0.4),
        ],
        stroke,
    );
}

fn paint_changes(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = Stroke::new(1.5, color);
    let half = ICON * 0.35;
    let plus = center - egui::vec2(0.0, ICON * 0.2);
    painter.hline(plus.x - half..=plus.x + half, plus.y, stroke);
    painter.vline(plus.x, plus.y - half..=plus.y + half, stroke);
    let minus = center.y + ICON * 0.45;
    painter.hline(center.x - half..=center.x + half, minus, stroke);
}

fn paint_plus(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = Stroke::new(1.5, color);
    let half = ICON / 2.0;
    painter.hline(center.x - half..=center.x + half, center.y, stroke);
    painter.vline(center.x, center.y - half..=center.y + half, stroke);
}

/// Returns the row's response and whether its close button was clicked.
fn file_row(ui: &mut egui::Ui, file: &FileRow, shown: bool) -> (egui::Response, bool) {
    let fill = if shown {
        SELECTED
    } else {
        egui::Color32::TRANSPARENT
    };
    let margin = Margin {
        left: 10 + GROUP_INDENT as i8,
        right: 10,
        top: 4,
        bottom: 4,
    };
    let response = list_row(ui, fill, 6, margin, Sense::click(), |ui| {
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(egui::vec2(ICON, ICON), Sense::hover());
            paint_page(ui.painter(), icon.center(), STATUS_COLOR);
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - TRAILING).max(0.0));
                let dot = if file.dirty { " ●" } else { "" };
                let mut label = RichText::new(format!("{}{dot}", file.label))
                    .size(13.0)
                    .color(TEXT);
                if file.preview {
                    label = label.italics();
                }
                ui.add(egui::Label::new(label).truncate());
            });
        });
    });
    let close = (shown || response.contains_pointer())
        && close_button(ui, response.rect, response.id.with("close"));
    (response, close)
}

fn group_entry(
    ui: &mut egui::Ui,
    group: &Group,
    rows: &HashMap<TabId, TabRow>,
    active: TabId,
    selection: &Selection,
    renaming: &mut Option<Rename>,
    actions: &mut Vec<SidebarAction>,
) {
    if renaming
        .as_ref()
        .is_some_and(|rename| rename.group == group.id)
    {
        rename_row(ui, group.collapsed, renaming, actions);
    } else {
        group_header(ui, group, rows, active, renaming, actions);
    }
    if group.collapsed || group.tabs.is_empty() {
        return;
    }
    let tabs = ui.horizontal(|ui| {
        ui.add_space(GROUP_INDENT);
        ui.vertical(|ui| {
            for tab in &group.tabs {
                tab_entry(ui, *tab, rows, active, selection, true, actions);
            }
        });
    });
    let rect = tabs.response.rect;
    let x = rect.left() + GROUP_INDENT / 2.0;
    ui.painter()
        .vline(x, rect.y_range(), Stroke::new(1.0, BORDER));
}

fn group_header(
    ui: &mut egui::Ui,
    group: &Group,
    rows: &HashMap<TabId, TabRow>,
    active: TabId,
    renaming: &mut Option<Rename>,
    actions: &mut Vec<SidebarAction>,
) {
    let name = group.name.as_deref().unwrap_or_else(|| {
        group
            .tabs
            .first()
            .and_then(|tab| rows.get(tab))
            .map_or("New group", |row| row.project.as_str())
    });
    let response = group_row(ui, name, group.collapsed);
    response.dnd_set_drag_payload(Dragged::Group(group.id));
    group_drop(ui, &response, group.id, actions);
    let status = group
        .tabs
        .iter()
        .filter(|tab| **tab != active)
        .filter_map(|tab| rows.get(tab))
        .map(|row| row.status)
        .max();
    if group.collapsed
        && let Some(status) = status
    {
        let center = egui::pos2(response.rect.right() - 12.0, response.rect.center().y);
        status_marker(ui, center, status);
    }
    if response.clicked() {
        actions.push(SidebarAction::ToggleCollapsed(group.id));
    }
    response.context_menu(|ui| {
        if ui.button("New tab in group").clicked() {
            actions.push(SidebarAction::NewTabInGroup(group.id));
        }
        if ui.button("Rename group").clicked() {
            *renaming = Some(Rename {
                group: group.id,
                text: name.to_owned(),
            });
        }
        if ui.button("Remove group").clicked() {
            actions.push(SidebarAction::RemoveGroup(group.id));
        }
    });
}

/// Focus never leaves on a click elsewhere (surrender_focus_on is Never), so a click away is caught here and saves.
fn rename_row(
    ui: &mut egui::Ui,
    collapsed: bool,
    renaming: &mut Option<Rename>,
    actions: &mut Vec<SidebarAction>,
) {
    let Some(rename) = renaming.as_mut() else {
        return;
    };
    let id = egui::Id::unique(("rename-group", rename.group.0));
    let edit = group_frame(ui, collapsed, |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut rename.text)
                .id(id)
                .font(egui::FontId::proportional(14.0))
                .text_color(TEXT)
                .desired_width(f32::INFINITY),
        )
    })
    .inner;
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if edit.lost_focus() && escape {
        *renaming = None;
    } else if edit.lost_focus() || edit.clicked_elsewhere() {
        if let Some(rename) = renaming.take() {
            actions.push(SidebarAction::RenameGroup(rename.group, rename.text));
        }
    } else if !edit.has_focus() {
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::select_all_str(&rename.text)));
        state.store(ui.ctx(), id);
        edit.request_focus();
    }
}

/// A group dropped on a tab inside another group would land before that whole group, so grouped tabs refuse group drops.
fn tab_drop(
    ui: &egui::Ui,
    response: &egui::Response,
    id: TabId,
    grouped: bool,
    actions: &mut Vec<SidebarAction>,
) {
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let accepts = |dragged: &Dragged| !(grouped && matches!(dragged, Dragged::Group(_)));
    let rect = response.rect;
    let before = pointer.y < rect.center().y;
    if response
        .dnd_hover_payload::<Dragged>()
        .is_some_and(|dragged| accepts(&dragged))
    {
        drop_line(ui, rect, if before { rect.top() } else { rect.bottom() });
    }
    if let Some(dragged) = response
        .dnd_release_payload::<Dragged>()
        .filter(|dragged| accepts(dragged))
    {
        let place = if before {
            Place::BeforeTab(id)
        } else {
            Place::AfterTab(id)
        };
        actions.push(moved(*dragged, place));
    }
}

/// A tab dropped on the top half of a group header lands before the group, and on the bottom half inside it.
fn group_drop(
    ui: &egui::Ui,
    response: &egui::Response,
    id: GroupId,
    actions: &mut Vec<SidebarAction>,
) {
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let rect = response.rect;
    let into =
        |dragged: &Dragged| matches!(dragged, Dragged::Tab(_)) && pointer.y >= rect.center().y;
    if let Some(dragged) = response.dnd_hover_payload::<Dragged>() {
        if into(&dragged) {
            ui.painter()
                .rect_stroke(rect, 6, Stroke::new(1.5, ACCENT), egui::StrokeKind::Inside);
        } else {
            drop_line(ui, rect, rect.top());
        }
    }
    if let Some(dragged) = response.dnd_release_payload::<Dragged>() {
        let place = if into(&dragged) {
            Place::IntoGroup(id)
        } else {
            Place::BeforeGroup(id)
        };
        actions.push(moved(*dragged, place));
    }
}

fn drop_line(ui: &egui::Ui, rect: egui::Rect, y: f32) {
    ui.painter()
        .hline(rect.x_range(), y, Stroke::new(2.0, ACCENT));
}

fn chevron(ui: &mut egui::Ui, collapsed: bool) {
    let chevron = if collapsed { "▸" } else { "▾" };
    ui.label(RichText::new(chevron).size(11.0).color(STATUS_COLOR));
}

fn group_row(ui: &mut egui::Ui, name: &str, collapsed: bool) -> egui::Response {
    group_frame(ui, collapsed, |ui| {
        ui.set_max_width((ui.max_rect().width() - TRAILING).max(0.0));
        ui.add(egui::Label::new(RichText::new(name).size(14.0).color(TEXT)).truncate());
    })
    .response
    .interact(Sense::click_and_drag())
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn group_frame<R>(
    ui: &mut egui::Ui,
    collapsed: bool,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    egui::Frame::NONE
        .corner_radius(6)
        .inner_margin(Margin::symmetric(6, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                chevron(ui, collapsed);
                add_contents(ui)
            })
            .inner
        })
}

fn header(ui: &mut egui::Ui, open: Panels, actions: &mut Vec<SidebarAction>) {
    let drag = ui.interact(
        egui::Rect::from_min_size(
            ui.max_rect().min,
            egui::vec2(ui.max_rect().width(), TITLEBAR_HEIGHT),
        ),
        ui.scope_id().with("titlebar"),
        Sense::drag(),
    );
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    ui.add_space(TITLEBAR_HEIGHT + 8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("»").size(20.0).color(ACCENT));
        ui.label(RichText::new("Claude Tyme").size(16.0).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if header_button(ui, "New tab (Cmd+T)", false, paint_plus) {
                actions.push(SidebarAction::Shortcut(Shortcut::NewTab));
            }
            if header_button(
                ui,
                "Toggle changed files (Cmd+Shift+E)",
                open.changes,
                paint_changes,
            ) {
                actions.push(SidebarAction::Shortcut(Shortcut::ToggleChanges));
            }
            if header_button(ui, "Toggle file explorer (Cmd+E)", open.tree, paint_folder) {
                actions.push(SidebarAction::Shortcut(Shortcut::ToggleTree));
            }
            if header_button(ui, "Search files (Cmd+P)", open.picker, paint_search) {
                actions.push(SidebarAction::Shortcut(Shortcut::OpenPicker));
            }
        });
    });
    ui.add_space(18.0);
    ui.label(RichText::new("PROJECTS").size(11.0).color(STATUS_COLOR));
    ui.add_space(6.0);
}

/// Returns the row's response and whether its close button was clicked.
pub fn tab_row(
    ui: &mut egui::Ui,
    row: &TabRow,
    active: bool,
    selected: bool,
) -> (egui::Response, bool) {
    let (icon, color) = if row.claude {
        ("✳", CLAUDE)
    } else {
        (">_", ACCENT)
    };
    let fill = if active {
        SELECTED
    } else if selected {
        SELECTED.gamma_multiply(0.5)
    } else {
        egui::Color32::TRANSPARENT
    };
    let margin = Margin::symmetric(10, 6);
    let response = list_row(ui, fill, 6, margin, Sense::click_and_drag(), |ui| {
        ui.horizontal(|ui| {
            let marked = row.status != Activity::Idle;
            let icon_color = if marked {
                egui::Color32::TRANSPARENT
            } else {
                color
            };
            let icon = ui.label(RichText::new(icon).monospace().color(icon_color));
            if marked {
                status_marker(ui, icon.rect.center(), row.status);
            }
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - TRAILING).max(0.0));
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(
                    egui::Label::new(RichText::new(&row.label).size(14.0).color(TEXT)).truncate(),
                );
                if let Some(branch) = &row.branch {
                    ui.add(
                        egui::Label::new(RichText::new(branch).size(12.0).color(STATUS_COLOR))
                            .truncate(),
                    );
                }
            });
        });
    });
    let show_close = active || response.contains_pointer();
    let close = show_close && close_button(ui, response.rect, response.id.with("close"));
    (response, close)
}

fn close_button(ui: &egui::Ui, row: egui::Rect, id: egui::Id) -> bool {
    let center = egui::pos2(row.right() - 14.0, row.center().y);
    let rect = egui::Rect::from_center_size(center, egui::vec2(CLOSE_SIZE, CLOSE_SIZE));
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if response.hovered() {
        ui.painter().rect_filled(rect, 4, BORDER);
        TEXT
    } else {
        STATUS_COLOR
    };
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        "×",
        egui::FontId::proportional(14.0),
        color,
    );
    response.clicked()
}

fn status_marker(ui: &egui::Ui, center: egui::Pos2, status: Activity) {
    match status {
        Activity::NeedsYou => attention_dot(ui, center),
        Activity::Working => working_arc(ui, center),
        Activity::Done => {
            ui.painter().circle_filled(center, DOT_RADIUS, ACCENT);
        }
        Activity::Failed => {
            ui.painter().circle_filled(center, DOT_RADIUS, ERROR);
        }
        Activity::Idle => {}
    }
}

fn attention_dot(ui: &egui::Ui, center: egui::Pos2) {
    let time = ui.input(|i| i.time);
    let phase = (time / PULSE_SECONDS * std::f64::consts::TAU).sin() as f32;
    ui.painter()
        .circle_filled(center, DOT_RADIUS, CLAUDE.gamma_multiply(0.6 + 0.4 * phase));
    ui.ctx().request_repaint_after(PULSE_FRAME);
}

/// egui's Spinner repaints every frame, which would redraw the whole window for as long as Claude works.
fn working_arc(ui: &egui::Ui, center: egui::Pos2) {
    let start = ui.input(|i| i.time) / SPIN_SECONDS * std::f64::consts::TAU;
    let points = (0..=SPIN_POINTS)
        .map(|i| {
            let angle = start + f64::from(i) / f64::from(SPIN_POINTS) * SPIN_SWEEP;
            center + SPIN_RADIUS * egui::vec2(angle.cos() as f32, angle.sin() as f32)
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.5, STATUS_COLOR)));
    ui.ctx().request_repaint_after(PULSE_FRAME);
}
