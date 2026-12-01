use std::collections::HashMap;
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::background::in_background;
use crate::language_servers::LanguageServers;
use crate::render::theme::STATUS_COLOR;

const SAMPLE_EVERY: Duration = Duration::from_secs(2);

/// A window listing the language servers the app is running, with what each costs in memory and a way to restart one.
#[derive(Default)]
pub struct ServerPanel {
    pub open: bool,
    /// Megabytes of memory per process, from the last sample.
    memory: HashMap<u32, u64>,
    sampling: Option<Receiver<HashMap<u32, u64>>>,
    sampled: Option<Instant>,
}

impl ServerPanel {
    pub fn show(&mut self, ctx: &egui::Context, servers: &mut LanguageServers) {
        if !self.open {
            return;
        }
        let statuses = servers.statuses();
        self.sample(
            ctx,
            statuses.iter().filter_map(|status| status.pid).collect(),
        );
        let mut restart = None;
        egui::Window::new("Language Servers")
            .open(&mut self.open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if statuses.is_empty() {
                    ui.label("None are running. One starts when you open a PHP, JavaScript or TypeScript file.");
                    return;
                }
                egui::Grid::new("language-servers")
                    .num_columns(5)
                    .spacing([18.0, 8.0])
                    .show(ui, |ui| {
                        for status in &statuses {
                            ui.label(status.kind.name());
                            let project = status.root.file_name().unwrap_or(status.root.as_os_str());
                            ui.label(project.to_string_lossy())
                                .on_hover_text(status.root.to_string_lossy());
                            ui.label(&status.state);
                            let memory = status.pid.and_then(|pid| self.memory.get(&pid));
                            match memory {
                                Some(megabytes) => ui.label(format!("{megabytes} MB")),
                                None => ui.colored_label(STATUS_COLOR, "—"),
                            };
                            if ui.button("Restart").clicked() {
                                restart = Some((status.kind, status.root.clone()));
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some((kind, root)) = restart {
            servers.restart(kind, &root);
        }
    }

    /// Reads the servers' memory use off the UI thread, every couple of seconds while the window is open.
    fn sample(&mut self, ctx: &egui::Context, pids: Vec<u32>) {
        if let Some(sampling) = &self.sampling {
            match sampling.try_recv() {
                Ok(memory) => self.memory = memory,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
            self.sampling = None;
        }
        let waited = self.sampled.map_or(SAMPLE_EVERY, |at| at.elapsed());
        if waited < SAMPLE_EVERY {
            ctx.request_repaint_after(SAMPLE_EVERY - waited);
            return;
        }
        self.sampled = Some(Instant::now());
        if pids.is_empty() {
            self.memory.clear();
            return;
        }
        let ctx = ctx.clone();
        self.sampling = Some(in_background(move || {
            let memory = resident_megabytes(&pids);
            ctx.request_repaint();
            memory
        }));
    }
}

fn resident_megabytes(pids: &[u32]) -> HashMap<u32, u64> {
    let list: Vec<String> = pids.iter().map(u32::to_string).collect();
    let output = Command::new("/bin/ps")
        .args(["-o", "pid=,rss=", "-p", &list.join(",")])
        .output();
    let report = output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    parse_report(&report.unwrap_or_default())
}

/// Reads `ps` lines of a process id and its resident kilobytes.
fn parse_report(report: &str) -> HashMap<u32, u64> {
    let line = |line: &str| {
        let mut fields = line.split_whitespace();
        let pid = fields.next()?.parse().ok()?;
        let kilobytes: u64 = fields.next()?.parse().ok()?;
        Some((pid, kilobytes / 1024))
    };
    report.lines().filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_read_per_process_in_megabytes() {
        let memory = parse_report("  812  262144\n 9001   40960\nnot a line\n");
        assert_eq!(memory, HashMap::from([(812, 256), (9001, 40)]));
        assert!(parse_report("").is_empty());
    }

    #[test]
    fn this_process_reports_some_memory() {
        let own = std::process::id();
        assert!(
            resident_megabytes(&[own])
                .get(&own)
                .is_some_and(|megabytes| *megabytes > 0)
        );
    }
}
