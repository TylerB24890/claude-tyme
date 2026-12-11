use std::f32::consts::TAU;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Color32, FontId, Label, Pos2, Rect, RichText, Sense, Stroke, Ui};

use crate::claude_stats::{Agent, ClaudeStats, Limit, Outcome, Usage};
use crate::render::theme::{ACCENT, BORDER, CLAUDE, ERROR, FOLDER, STATUS_COLOR, TEXT, card_frame};

const BAR_HEIGHT: f32 = 6.0;
const CARD_MARGIN: i8 = 10;
const CONNECTOR: f32 = 18.0;
const SEGMENT: f32 = 6.0;
const SEGMENT_GAP: f32 = 1.0;
const STATUS_DOT: f32 = 8.0;
const PIPS_WIDTH: f32 = 20.0;
const APPEAR: Duration = Duration::from_millis(300);
const FRAME: Duration = Duration::from_millis(33);

pub fn show(ui: &mut Ui, stats: Option<&ClaudeStats>, working: bool, font: &FontId) {
    let Some(stats) = stats else {
        text(ui, "No Claude session in this tab", STATUS_COLOR, font);
        return;
    };
    let time = ui.input(|i| i.time) as f32;
    let running = stats.agents.iter().any(|agent| agent.stopped.is_none());
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            card_frame().inner_margin(CARD_MARGIN).show(ui, |ui| {
                usage_card(ui, stats.usage.as_ref(), working, time, font)
            });
            for agent in &stats.agents {
                connector(ui, agent.stopped.is_none(), time);
                agent_card(ui, agent, time, font);
            }
            if !stats.checks.is_empty() {
                connector(ui, false, time);
                card_frame()
                    .inner_margin(CARD_MARGIN)
                    .show(ui, |ui| gate_card(ui, stats, font));
            }
        });
    let settling = stats
        .checks
        .last()
        .is_some_and(|check| check.added.elapsed() < APPEAR)
        || stats.agents.iter().any(|agent| {
            agent.started.elapsed() < APPEAR
                || agent
                    .stopped
                    .is_some_and(|stopped| stopped.elapsed() < APPEAR)
        });
    if working || running || settling {
        ui.ctx().request_repaint_after(FRAME);
    }
}

fn usage_card(ui: &mut Ui, usage: Option<&Usage>, working: bool, time: f32, font: &FontId) {
    ui.set_width(ui.available_width());
    ui.horizontal(|ui| {
        let model = usage
            .map(|usage| usage.model.as_str())
            .filter(|model| !model.is_empty())
            .unwrap_or("Claude");
        let effort = usage.and_then(|usage| usage.effort.as_deref());
        let (label, color) = if working {
            ("working", CLAUDE)
        } else {
            ("idle", STATUS_COLOR)
        };
        let width = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), TEXT)
                .size()
                .x
        };
        let gap = ui.spacing().item_spacing.x;
        let mut trailing = width(label) + STATUS_DOT + 2.0 * gap;
        if let Some(effort) = effort {
            trailing += PIPS_WIDTH + width(effort) + 2.0 * gap;
        }
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - trailing).max(0.0));
            ui.add(
                Label::new(
                    RichText::new(model)
                        .font(font.clone())
                        .color(CLAUDE)
                        .strong(),
                )
                .truncate(),
            );
        });
        if let Some(effort) = effort {
            pips(ui, effort_level(effort), font);
            text(ui, effort, STATUS_COLOR, font);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            text(ui, label, color, font);
            let alpha = if working {
                0.55 + 0.45 * (time * TAU * 0.8).sin()
            } else {
                1.0
            };
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(STATUS_DOT, STATUS_DOT), Sense::hover());
            ui.painter()
                .circle_filled(rect.center(), 3.5, color.gamma_multiply(alpha));
        });
    });
    let Some(usage) = usage else {
        text(
            ui,
            "Usage appears after Claude's first reply",
            STATUS_COLOR,
            font,
        );
        return;
    };
    if let Some(percent) = usage.context_percent {
        let tokens = match (usage.context_tokens, usage.context_size) {
            (Some(used), Some(size)) => format!(" {}/{}", tokens(used), tokens(size)),
            _ => String::new(),
        };
        meter(ui, "ctx", percent, &tokens, CLAUDE, None, font);
    }
    if let Some(cost) = usage.cost_usd {
        text(ui, &format!("${cost:.2}"), TEXT, font);
    }
    for (name, limit) in [("5h", &usage.five_hour), ("7d", &usage.seven_day)] {
        if let Some(limit) = limit {
            meter(ui, name, limit.percent, "", FOLDER, resets(limit), font);
        }
    }
}

/// A label, an eased bar and its percentage on one row.
fn meter(
    ui: &mut Ui,
    name: &str,
    percent: f32,
    suffix: &str,
    color: Color32,
    hover: Option<String>,
    font: &FontId,
) {
    let response = ui
        .horizontal(|ui| {
            text(ui, &format!("{name:<3}"), STATUS_COLOR, font);
            let label = format!("{percent:.0}%{suffix}");
            let galley = ui
                .painter()
                .layout_no_wrap(label.clone(), font.clone(), TEXT);
            let width = (ui.available_width() - galley.size().x - 8.0).max(24.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, BAR_HEIGHT), Sense::hover());
            let shown = ui.ctx().animate_value_with_time(
                ui.scope_id().with(name),
                (percent / 100.0).clamp(0.0, 1.0),
                0.4,
            );
            ui.painter().rect_filled(rect, 2.0, BORDER);
            let mut filled = rect;
            filled.set_width(rect.width() * shown);
            ui.painter().rect_filled(filled, 2.0, color);
            text(ui, &label, TEXT, font);
        })
        .response;
    if let Some(hover) = hover {
        response.on_hover_text(hover);
    }
}

fn agent_card(ui: &mut Ui, agent: &Agent, time: f32, font: &FontId) {
    let appear = (agent.started.elapsed().as_secs_f32() / APPEAR.as_secs_f32()).min(1.0);
    let settled = agent.stopped.map_or(0.0, |stopped| {
        (stopped.elapsed().as_secs_f32() / APPEAR.as_secs_f32()).min(1.0)
    });
    ui.scope(|ui| {
        ui.multiply_opacity(appear * (1.0 - 0.45 * settled));
        let frame = card_frame()
            .inner_margin(CARD_MARGIN)
            .outer_margin(egui::Margin {
                left: ((1.0 - appear) * 16.0) as i8,
                ..Default::default()
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let kind = if agent.kind.is_empty() {
                        "agent"
                    } else {
                        &agent.kind
                    };
                    ui.label(RichText::new(kind).font(font.clone()).color(TEXT).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let end = agent.stopped.unwrap_or_else(std::time::Instant::now);
                        let secs = end.duration_since(agent.started).as_secs();
                        text(
                            ui,
                            &format!("{}:{:02}", secs / 60, secs % 60),
                            STATUS_COLOR,
                            font,
                        );
                    });
                });
                if let Some(tool) = &agent.tool {
                    ui.horizontal(|ui| {
                        text(ui, tool, CLAUDE, font);
                        if !agent.preview.is_empty() {
                            ui.add(
                                Label::new(
                                    RichText::new(&agent.preview)
                                        .font(font.clone())
                                        .color(STATUS_COLOR),
                                )
                                .truncate(),
                            );
                        }
                    });
                }
                let state = if agent.stopped.is_some() {
                    "done"
                } else {
                    "running"
                };
                let plural = if agent.tools_run == 1 { "" } else { "s" };
                text(
                    ui,
                    &format!("{} tool{plural} · {state}", agent.tools_run),
                    STATUS_COLOR,
                    font,
                );
            });
        if agent.stopped.is_none() {
            orbit(ui, frame.response.rect.shrink(0.5), time);
        }
    });
}

/// A bright stretch of border that travels around a running agent's card.
fn orbit(ui: &Ui, rect: Rect, time: f32) {
    let perimeter = 2.0 * (rect.width() + rect.height());
    let head = (time * 140.0) % perimeter;
    let length = 60.0_f32.min(perimeter / 3.0);
    let points: Vec<Pos2> = (0..=12)
        .map(|step| on_rect(rect, head + length * step as f32 / 12.0, perimeter))
        .collect();
    ui.painter().line(points, Stroke::new(1.5, CLAUDE));
}

fn on_rect(rect: Rect, distance: f32, perimeter: f32) -> Pos2 {
    let mut d = distance % perimeter;
    let (w, h) = (rect.width(), rect.height());
    if d < w {
        return egui::pos2(rect.left() + d, rect.top());
    }
    d -= w;
    if d < h {
        return egui::pos2(rect.right(), rect.top() + d);
    }
    d -= h;
    if d < w {
        return egui::pos2(rect.right() - d, rect.bottom());
    }
    d -= w;
    egui::pos2(rect.left(), rect.bottom() - d)
}

/// A short line between cards, with dots flowing down it while `active`.
fn connector(ui: &mut Ui, active: bool, time: f32) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), CONNECTOR), Sense::hover());
    let painter = ui.painter();
    for x in [
        rect.left() + rect.width() * 0.25,
        rect.left() + rect.width() * 0.75,
    ] {
        let color = if active { CLAUDE } else { BORDER };
        painter.vline(
            x,
            rect.y_range(),
            Stroke::new(1.0, color.gamma_multiply(0.6)),
        );
        if active {
            for dot in 0..2 {
                let y = rect.top() + (time * 30.0 + dot as f32 * CONNECTOR / 2.0) % CONNECTOR;
                painter.circle_filled(egui::pos2(x, y), 2.0, CLAUDE);
            }
        } else {
            painter.circle_filled(egui::pos2(x, rect.top()), 2.0, BORDER);
            painter.circle_filled(egui::pos2(x, rect.bottom()), 2.0, BORDER);
        }
    }
}

fn gate_card(ui: &mut Ui, stats: &ClaudeStats, font: &FontId) {
    ui.set_width(ui.available_width());
    let counts = stats.counts();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Gate")
                .font(font.clone())
                .color(ACCENT)
                .strong(),
        );
        text(ui, "permissions", STATUS_COLOR, font);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let plural = if stats.checks.len() == 1 { "" } else { "s" };
            text(
                ui,
                &format!("{} check{plural}", stats.checks.len()),
                STATUS_COLOR,
                font,
            );
        });
    });
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), BAR_HEIGHT * 2.0),
        Sense::hover(),
    );
    let fit = ((rect.width() + SEGMENT_GAP) / (SEGMENT + SEGMENT_GAP)).floor() as usize;
    let shown = &stats.checks[stats.checks.len().saturating_sub(fit)..];
    for (index, check) in shown.iter().enumerate() {
        let grow = (check.added.elapsed().as_secs_f32() / APPEAR.as_secs_f32()).min(1.0);
        let left = rect.left() + index as f32 * (SEGMENT + SEGMENT_GAP);
        let segment = Rect::from_min_size(
            egui::pos2(left, rect.top()),
            egui::vec2(SEGMENT * grow, rect.height()),
        );
        ui.painter()
            .rect_filled(segment, 1.0, outcome_color(check.outcome));
    }
    ui.horizontal_wrapped(|ui| {
        text(
            ui,
            &format!("{} allowed", counts.allowed),
            outcome_color(Outcome::Allowed),
            font,
        );
        text(
            ui,
            &format!("{} asked you", counts.asked),
            outcome_color(Outcome::Asked),
            font,
        );
        text(
            ui,
            &format!("{} denied", counts.denied),
            outcome_color(Outcome::Denied),
            font,
        );
    });
    text(
        ui,
        &format!(
            "file {} · shell {} · other {}",
            counts.file, counts.shell, counts.other
        ),
        STATUS_COLOR,
        font,
    );
}

fn outcome_color(outcome: Outcome) -> Color32 {
    match outcome {
        Outcome::Allowed => ACCENT,
        Outcome::Asked => FOLDER,
        Outcome::Denied => ERROR,
    }
}

fn effort_level(effort: &str) -> usize {
    match effort {
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" | "max" => 4,
        _ => 0,
    }
}

fn pips(ui: &mut Ui, level: usize, font: &FontId) {
    let height = font.size * 0.7;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(PIPS_WIDTH, height), Sense::hover());
    for pip in 0..4 {
        let pip_rect = Rect::from_min_size(
            egui::pos2(rect.left() + pip as f32 * 5.0, rect.top()),
            egui::vec2(3.0, height),
        );
        let color = if pip < level {
            CLAUDE
        } else {
            STATUS_COLOR.gamma_multiply(0.35)
        };
        ui.painter().rect_filled(pip_rect, 1.0, color);
    }
}

fn text(ui: &mut Ui, text: &str, color: Color32, font: &FontId) {
    ui.add(Label::new(RichText::new(text).font(font.clone()).color(color)).truncate());
}

fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{}k", count / 1_000),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

fn resets(limit: &Limit) -> Option<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let left = limit.resets_at?.saturating_sub(now);
    let (days, hours, minutes) = (left / 86_400, left % 86_400 / 3_600, left % 3_600 / 60);
    Some(if days > 0 {
        format!("Resets in {days}d {hours}h")
    } else {
        format!("Resets in {hours}h {minutes}m")
    })
}
