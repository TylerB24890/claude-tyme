use std::collections::HashMap;

use eframe::egui::{self, Margin, RichText, Sense};

use crate::layout::{Item, Layout, TabId};
use crate::render::theme::{ACCENT, CLAUDE, SELECTED, STATUS_COLOR, TEXT};

const TITLEBAR_HEIGHT: f32 = 28.0;
const DOT_RADIUS: f32 = 3.5;
const PULSE_SECONDS: f64 = 1.2;

pub struct TabRow {
    pub claude: bool,
    pub label: String,
    pub branch: Option<String>,
    pub project: String,
    pub waiting: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SidebarAction {
    Activate(TabId),
}

pub fn show(
    ui: &mut egui::Ui,
    layout: &Layout,
    rows: &HashMap<TabId, TabRow>,
    active: TabId,
) -> Vec<SidebarAction> {
    header(ui);
    let mut actions = Vec::new();
    for item in &layout.items {
        if let Item::Tab(id) = item
            && let Some(row) = rows.get(id)
            && tab_row(ui, row, *id == active).clicked()
        {
            actions.push(SidebarAction::Activate(*id));
        }
    }
    actions
}

pub fn header(ui: &mut egui::Ui) {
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
        ui.label(RichText::new("tyme-term").size(16.0).color(TEXT));
    });
    ui.add_space(18.0);
    ui.label(RichText::new("PROJECTS").size(11.0).color(STATUS_COLOR));
    ui.add_space(6.0);
}

pub fn tab_row(ui: &mut egui::Ui, row: &TabRow, active: bool) -> egui::Response {
    let (icon, color) = if row.claude {
        ("✳", CLAUDE)
    } else {
        (">_", ACCENT)
    };
    let fill = if active {
        SELECTED
    } else {
        egui::Color32::TRANSPARENT
    };
    let response = egui::Frame::NONE
        .fill(fill)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon).monospace().color(color));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(&row.label).size(14.0).color(TEXT));
                    if let Some(branch) = &row.branch {
                        ui.label(RichText::new(branch).size(12.0).color(STATUS_COLOR));
                    }
                });
            });
        })
        .response
        .interact(Sense::click());
    if row.waiting && !active {
        attention_dot(ui, response.rect);
    }
    response
}

fn attention_dot(ui: &egui::Ui, rect: egui::Rect) {
    let time = ui.input(|i| i.time);
    let phase = (time / PULSE_SECONDS * std::f64::consts::TAU).sin() as f32;
    let center = egui::pos2(rect.right() - 12.0, rect.center().y);
    ui.painter()
        .circle_filled(center, DOT_RADIUS, CLAUDE.gamma_multiply(0.6 + 0.4 * phase));
    ui.ctx().request_repaint();
}
