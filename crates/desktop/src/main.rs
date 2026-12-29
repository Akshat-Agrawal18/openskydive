// Double-clicking the released app opens only its window, no black console box.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod count;

use count::Counter;
use eframe::egui;
use open_skydive_actuator::{Actuator, DryRunActuator, GuardedActuator};
use open_skydive_guardrails::{Ctx, Guardrails};
use open_skydive_ipc::{A11yNode, Action, Verb};
use open_skydive_overlay::{HeadlessOverlay, Overlay, OverlayEvent};
use open_skydive_store::{RunRecord, Store};
use std::path::PathBuf;
use std::sync::Arc;

const OOPS: &str = "Oops, that did not work";
const SHOT_PATH: &str = "./open-skydive-shot.bmp";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct DemoCounts {
    allowed: usize,
    confirmed: usize,
    blocked: usize,
    errors: usize,
}

fn clamp_steps_usize(steps: usize) -> usize {
    steps.clamp(1, 3)
}

fn adjust_steps(current: usize, delta: i32) -> usize {
    (current as i32 + delta).clamp(1, 3) as usize
}

fn notes_path_from(env_value: Option<String>) -> PathBuf {
    match env_value {
        Some(s) if !s.is_empty() => PathBuf::from(s),
        _ => PathBuf::from("run-notes.md"),
    }
}

fn resolve_notes_path() -> PathBuf {
    notes_path_from(std::env::var("OPEN_SKYDRIVE_NOTES").ok())
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn tally_result(counts: &mut DemoCounts, result: Result<(), String>) {
    match result {
        Ok(()) => counts.allowed += 1,
        Err(e) if e.starts_with("confirm-required:") => counts.confirmed += 1,
        Err(e) if e.starts_with("blocked:") => counts.blocked += 1,
        Err(_) => counts.errors += 1,
    }
}

fn run_demo_counts<A: Actuator>(guarded: &mut GuardedActuator<A>, steps: usize) -> DemoCounts {
    let mut counts = DemoCounts::default();
    for _ in 0..clamp_steps_usize(steps) {
        tally_result(&mut counts, guarded.dispatch(&Action::click(100.0, 100.0)));
        tally_result(
            &mut counts,
            guarded.dispatch(&Action::new(Verb::Screenshot)),
        );
    }
    counts
}

fn execute_demo(steps: usize, live: bool) -> DemoCounts {
    let mut overlay = HeadlessOverlay::default();
    overlay.push(OverlayEvent::Caption("Demo".to_string()));
    overlay.push(OverlayEvent::Highlight {
        x: 100.0,
        y: 100.0,
        w: 0.0,
        h: 0.0,
        label: "Demo".to_string(),
    });
    let _ = overlay.events.len();
    let guard = Arc::new(Guardrails::default());
    #[cfg(windows)]
    if live {
        let mut guarded = GuardedActuator::new(
            open_skydive_actuator::WinSendInput::new(),
            guard,
            Ctx::default(),
        );
        return run_demo_counts(&mut guarded, steps);
    }
    let mut guarded = GuardedActuator::new(DryRunActuator::default(), guard, Ctx::default());
    run_demo_counts(&mut guarded, steps)
}

fn effective_live(requested: bool) -> bool {
    cfg!(windows) && requested
}

fn format_history_lines(records: &[RunRecord]) -> Vec<String> {
    records
        .iter()
        .map(|r| {
            let good = r.allowed.saturating_add(r.confirmed);
            format!(
                "{}: {good} good, {} blocked",
                pretty_task(&r.task),
                r.blocked
            )
        })
        .collect()
}

fn pretty_task(task: &str) -> String {
    let trimmed = task.trim();
    if trimmed.is_empty() {
        return "Demo".to_string();
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Demo".to_string(),
    }
}

fn screen_summary(nodes: &[A11yNode]) -> (usize, Vec<String>) {
    let mut flat: Vec<&A11yNode> = Vec::new();
    open_skydive_a11y::flatten(nodes, &mut flat);
    let labels = flat
        .iter()
        .filter(|n| n.enabled)
        .filter_map(|n| n.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .take(8)
        .map(|name| name.to_string())
        .collect();
    (flat.len(), labels)
}

/// Design system (locked):
/// 60% Warm Paper #F7F6F2 bg · 30% Soft Mist #EBF0EC surfaces ·
/// 10% Deep Sage #2D4C45 primary CTA · Warm Amber #C48B5C reserved for
/// success/value moments only · Charcoal #1E2421 text · Slate #5C6661
/// secondary. Dark: #121715 bg · #1B2320 cards · #6FA194 CTA · #EDEFEB text.
/// Never pure white on pure black; generous whitespace everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Palette {
    bg: egui::Color32,
    surface: egui::Color32,
    cta: egui::Color32,
    cta_text: egui::Color32,
    text: egui::Color32,
    secondary: egui::Color32,
}

const WARM_AMBER: egui::Color32 = egui::Color32::from_rgb(0xC4, 0x8B, 0x5C);

impl Palette {
    fn light() -> Self {
        Self {
            bg: egui::Color32::from_rgb(0xF7, 0xF6, 0xF2),
            surface: egui::Color32::from_rgb(0xEB, 0xF0, 0xEC),
            cta: egui::Color32::from_rgb(0x2D, 0x4C, 0x45),
            cta_text: egui::Color32::from_rgb(0xF7, 0xF6, 0xF2),
            text: egui::Color32::from_rgb(0x1E, 0x24, 0x21),
            secondary: egui::Color32::from_rgb(0x5C, 0x66, 0x61),
        }
    }
    fn dark() -> Self {
        Self {
            bg: egui::Color32::from_rgb(0x12, 0x17, 0x15),
            surface: egui::Color32::from_rgb(0x1B, 0x23, 0x20),
            cta: egui::Color32::from_rgb(0x6F, 0xA1, 0x94),
            cta_text: egui::Color32::from_rgb(0x12, 0x17, 0x15),
            text: egui::Color32::from_rgb(0xED, 0xEF, 0xEB),
            secondary: egui::Color32::from_rgb(0x9A, 0xA8, 0xA2),
        }
    }
}

fn big_button(text: &str, width: f32, pal: Palette) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(text.to_string())
            .size(22.0)
            .color(pal.cta_text),
    )
    .fill(pal.cta)
    .rounding(egui::Rounding::same(16.0))
    .min_size(egui::vec2(width, 68.0))
}

struct DesktopApp {
    status: String,
    details: Vec<String>,
    steps: usize,
    real_clicks: bool,
    night: bool,
    /// Amber marks success/value moments only (design rule).
    success: bool,
    /// Set only in the running app, so tests never touch the saved answer.
    count: Option<Counter>,
}

impl Default for DesktopApp {
    fn default() -> Self {
        Self {
            status: "Tap a big button to start!".to_string(),
            details: Vec::new(),
            steps: 1,
            real_clicks: false,
            night: false,
            success: false,
            count: None,
        }
    }
}

impl DesktopApp {
    fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.details.clear();
        self.success = false;
    }

    fn set_success(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.details.clear();
        self.success = true;
    }

    fn palette(&self) -> Palette {
        if self.night {
            Palette::dark()
        } else {
            Palette::light()
        }
    }

    fn take_picture(&mut self) {
        let cap = open_skydive_capture::platform_capture();
        match open_skydive_capture::ScreenCapture::grab(&*cap) {
            Ok(frame) => {
                let bmp = open_skydive_capture::frame_to_bmp(&frame);
                if bmp.is_empty() {
                    self.set_status(OOPS);
                    return;
                }
                // Never follow a pre-planted symlink at the output path.
                if std::fs::symlink_metadata(SHOT_PATH)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
                {
                    self.set_status(OOPS);
                    return;
                }
                match std::fs::write(SHOT_PATH, &bmp) {
                    Ok(()) => self.set_success("Picture saved!"),
                    Err(_) => self.set_status(OOPS),
                }
            }
            Err(_) => self.set_status(OOPS),
        }
    }

    fn do_demo(&mut self) {
        let live = effective_live(self.real_clicks);
        let counts = execute_demo(self.steps, live);
        let store = Store::new(resolve_notes_path());
        let record = RunRecord {
            ts_unix: now_unix(),
            task: "demo".to_string(),
            allowed: counts.allowed.min(u32::MAX as usize) as u32,
            confirmed: counts.confirmed.min(u32::MAX as usize) as u32,
            blocked: counts.blocked.min(u32::MAX as usize) as u32,
            errors: counts.errors.min(u32::MAX as usize) as u32,
            live,
        };
        match store.record_run(&record) {
            Ok(()) => {
                if self.real_clicks && !live {
                    self.set_success("All done! Real clicks are not on this computer yet.");
                } else {
                    self.set_success("All done!");
                }
            }
            Err(_) => self.set_status(OOPS),
        }
    }

    fn show_screen(&mut self) {
        #[cfg(windows)]
        {
            match open_skydive_a11y::WinUiaProvider::new().snapshot_result() {
                Ok(nodes) => {
                    let (count, labels) = screen_summary(&nodes);
                    self.status = format!("I can see {count} things");
                    self.details = labels;
                    self.success = false;
                }
                Err(_) => self.set_status(OOPS),
            }
        }
        #[cfg(not(windows))]
        {
            self.set_status("Not on this computer yet");
        }
    }

    fn show_history(&mut self) {
        let store = Store::new(resolve_notes_path());
        match store.history(5) {
            Ok(records) => {
                let lines = format_history_lines(&records);
                if lines.is_empty() {
                    self.set_status("Nothing yet");
                } else {
                    self.status = "Here's what happened!".to_string();
                    self.details = lines;
                    self.success = false;
                }
            }
            Err(_) => self.set_status(OOPS),
        }
    }
}

impl eframe::App for DesktopApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let pal = self.palette();
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(pal.bg))
            .show(ctx, |ui| {
                let available = ui.available_width();
                let width = available.min(520.0);
                let side = ((available - width) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_max_width(width);
                        ui.set_min_width(width);
                        ui.add_space(36.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("Open Skydive")
                                    .size(34.0)
                                    .strong()
                                    .color(pal.text),
                            );
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new("Your computer helper")
                                    .size(20.0)
                                    .color(pal.secondary),
                            );
                        });
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let night_label = if self.night {
                                        "Night: on"
                                    } else {
                                        "Night: off"
                                    };
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(night_label)
                                                    .size(15.0)
                                                    .color(pal.secondary),
                                            )
                                            .fill(pal.surface)
                                            .rounding(egui::Rounding::same(12.0)),
                                        )
                                        .clicked()
                                    {
                                        self.night = !self.night;
                                    }
                                    if let Some(counter) = self.count.as_mut() {
                                        if let Some(mut on) = counter.choice {
                                            let label = egui::RichText::new("Count me")
                                                .size(15.0)
                                                .color(pal.secondary);
                                            if ui.checkbox(&mut on, label).changed() {
                                                counter.set(on);
                                                counter.count_now();
                                            }
                                        }
                                    }
                                },
                            );
                        });
                        if let Some(counter) = self.count.as_mut() {
                            if counter.choice.is_none() {
                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(
                                            "Count you? Once a day sends a random number, nothing else.",
                                        )
                                        .size(15.0)
                                        .color(pal.text),
                                    );
                                    let yes = ui.button("Yes").clicked();
                                    if yes || ui.button("No").clicked() {
                                        counter.set(yes);
                                        counter.count_now();
                                    }
                                });
                            }
                        }
                        ui.add_space(20.0);
                        egui::Frame::default()
                            .fill(pal.surface)
                            .rounding(egui::Rounding::same(16.0))
                            .inner_margin(egui::Margin::same(20.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if self.success {
                                        ui.label(
                                            egui::RichText::new("★").size(20.0).color(WARM_AMBER),
                                        );
                                        ui.add_space(6.0);
                                    }
                                    ui.label(
                                        egui::RichText::new(self.status.clone())
                                            .size(20.0)
                                            .color(pal.text),
                                    );
                                });
                                for line in &self.details {
                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new(line.as_str())
                                            .size(15.0)
                                            .color(pal.secondary),
                                    );
                                }
                            });
                        ui.add_space(26.0);
                        if ui.add(big_button("Take a picture", width, pal)).clicked() {
                            self.take_picture();
                        }
                        ui.add_space(18.0);
                        if ui.add(big_button("Do the demo", width, pal)).clicked() {
                            self.do_demo();
                        }
                        ui.add_space(18.0);
                        if ui
                            .add(big_button("What's on screen?", width, pal))
                            .clicked()
                        {
                            self.show_screen();
                        }
                        ui.add_space(18.0);
                        if ui
                            .add(big_button("Show what happened", width, pal))
                            .clicked()
                        {
                            self.show_history();
                        }
                        ui.add_space(32.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("How many times?")
                                    .size(20.0)
                                    .color(pal.text),
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let stepper_width = 180.0;
                                let inset = ((ui.available_width() - stepper_width) / 2.0).max(0.0);
                                ui.add_space(inset);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("[-]").size(22.0).color(pal.text),
                                        )
                                        .fill(pal.surface)
                                        .rounding(egui::Rounding::same(16.0))
                                        .min_size(egui::vec2(52.0, 48.0)),
                                    )
                                    .clicked()
                                {
                                    self.steps = adjust_steps(self.steps, -1);
                                }
                                ui.add_space(12.0);
                                ui.label(
                                    egui::RichText::new(self.steps.to_string())
                                        .size(28.0)
                                        .strong()
                                        .color(pal.text),
                                );
                                ui.add_space(12.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("[+]").size(22.0).color(pal.text),
                                        )
                                        .fill(pal.surface)
                                        .rounding(egui::Rounding::same(16.0))
                                        .min_size(egui::vec2(52.0, 48.0)),
                                    )
                                    .clicked()
                                {
                                    self.steps = adjust_steps(self.steps, 1);
                                }
                            });
                        });
                        ui.add_space(36.0);
                        ui.horizontal(|ui| {
                            ui.add(egui::Checkbox::new(
                                &mut self.real_clicks,
                                egui::RichText::new("Grown-up switch: real clicks")
                                    .size(20.0)
                                    .color(pal.text),
                            ));
                        });
                        if self.real_clicks {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new("Real clicks are ON")
                                    .size(20.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(0xB9, 0x1C, 0x1C)),
                            );
                        }
                    });
                });
            });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([560.0, 760.0])
            .with_min_inner_size([480.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Open Skydive",
        options,
        Box::new(|_cc| {
            let mut app = DesktopApp::default();
            if std::env::var("DO_NOT_TRACK").map_or(true, |v| v != "1") {
                let folder =
                    std::env::var_os("APPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
                let mut counter = Counter::load(folder.join("OpenSkydive").join("count.txt"));
                counter.count_now();
                app.count = Some(counter);
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use open_skydive_guardrails::{Ctx, Guardrails};
    use open_skydive_ipc::Rect;

    fn test_ctx(label: &str, secure: bool) -> Ctx {
        Ctx {
            app: "test".to_string(),
            url: String::new(),
            target_secure: secure,
            target_label: label.to_string(),
        }
    }

    fn node(name: Option<&str>, enabled: bool, children: Vec<A11yNode>) -> A11yNode {
        A11yNode {
            id: name.unwrap_or("node").to_string(),
            role: "Thing".to_string(),
            name: name.map(|s| s.to_string()),
            value: None,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            enabled,
            secure: false,
            actions: Vec::new(),
            children,
        }
    }

    #[test]
    fn steps_clamp_and_adjust() {
        assert_eq!(clamp_steps_usize(0), 1);
        assert_eq!(clamp_steps_usize(1), 1);
        assert_eq!(clamp_steps_usize(3), 3);
        assert_eq!(clamp_steps_usize(99), 3);
        assert_eq!(adjust_steps(1, -1), 1);
        assert_eq!(adjust_steps(1, 1), 2);
        assert_eq!(adjust_steps(3, 1), 3);
        assert_eq!(adjust_steps(3, -1), 2);
    }

    #[test]
    fn notes_path_fallback() {
        assert_eq!(notes_path_from(None), PathBuf::from("run-notes.md"));
        assert_eq!(
            notes_path_from(Some(String::new())),
            PathBuf::from("run-notes.md")
        );
        assert_eq!(
            notes_path_from(Some("other-notes.md".to_string())),
            PathBuf::from("other-notes.md")
        );
    }

    #[test]
    fn tally_classifies_results() {
        let mut counts = DemoCounts::default();
        tally_result(&mut counts, Ok(()));
        tally_result(&mut counts, Err("confirm-required:pay:ask".to_string()));
        tally_result(&mut counts, Err("blocked:secure-field:stop".to_string()));
        tally_result(&mut counts, Err("other problem".to_string()));
        assert_eq!(
            counts,
            DemoCounts {
                allowed: 1,
                confirmed: 1,
                blocked: 1,
                errors: 1,
            }
        );
    }

    #[test]
    fn demo_counts_with_safe_practice_clicks() {
        let guard = Arc::new(Guardrails::default());
        let mut guarded = GuardedActuator::new(DryRunActuator::default(), guard, Ctx::default());
        assert_eq!(
            run_demo_counts(&mut guarded, 2),
            DemoCounts {
                allowed: 4,
                confirmed: 0,
                blocked: 0,
                errors: 0,
            }
        );
        assert_eq!(guarded.inner.log.len(), 4);
    }

    #[test]
    fn demo_counts_clamp_steps() {
        let guard = Arc::new(Guardrails::default());
        let mut guarded = GuardedActuator::new(DryRunActuator::default(), guard, Ctx::default());
        assert_eq!(run_demo_counts(&mut guarded, 0).allowed, 2);
        guarded.inner.log.clear();
        assert_eq!(run_demo_counts(&mut guarded, 99).allowed, 6);
    }

    #[test]
    fn demo_counts_blocked_and_asked_first() {
        let guard = Arc::new(Guardrails::default());
        let mut secured =
            GuardedActuator::new(DryRunActuator::default(), guard.clone(), test_ctx("", true));
        assert_eq!(
            run_demo_counts(&mut secured, 1),
            DemoCounts {
                allowed: 0,
                confirmed: 0,
                blocked: 2,
                errors: 0,
            }
        );
        let mut asked = GuardedActuator::new(
            DryRunActuator::default(),
            guard,
            test_ctx("Pay Now checkout", false),
        );
        let counts = run_demo_counts(&mut asked, 1);
        assert_eq!(counts.confirmed, 1);
        assert_eq!(counts.allowed, 1);
    }

    #[test]
    fn history_lines_plain_words() {
        let records = vec![
            RunRecord {
                ts_unix: 2,
                task: "demo".to_string(),
                allowed: 2,
                confirmed: 1,
                blocked: 3,
                errors: 9,
                live: false,
            },
            RunRecord {
                ts_unix: 1,
                task: "demo".to_string(),
                allowed: 0,
                confirmed: 0,
                blocked: 0,
                errors: 0,
                live: true,
            },
        ];
        assert_eq!(
            format_history_lines(&records),
            vec![
                "Demo: 3 good, 3 blocked".to_string(),
                "Demo: 0 good, 0 blocked".to_string(),
            ]
        );
        assert!(format_history_lines(&[]).is_empty());
        assert_eq!(pretty_task(""), "Demo");
        assert_eq!(pretty_task("demo"), "Demo");
    }

    #[test]
    fn screen_summary_counts_and_labels() {
        let nodes = vec![
            node(Some("First"), true, vec![node(Some("Child"), true, vec![])]),
            node(Some("Off"), false, vec![]),
            node(None, true, vec![]),
            node(Some("  "), true, vec![]),
            node(Some("Second"), true, vec![]),
        ];
        let (count, labels) = screen_summary(&nodes);
        assert_eq!(count, 6);
        assert_eq!(labels, vec!["First", "Child", "Second"]);
    }

    #[test]
    fn screen_summary_labels_capped_at_eight() {
        let names: Vec<String> = (0..10).map(|i| format!("Item{i}")).collect();
        let nodes: Vec<A11yNode> = names
            .iter()
            .map(|name| node(Some(name.as_str()), true, vec![]))
            .collect();
        let (count, labels) = screen_summary(&nodes);
        assert_eq!(count, 10);
        assert_eq!(labels.len(), 8);
        assert_eq!(labels[0], "Item0");
        assert_eq!(labels[7], "Item7");
    }

    #[test]
    fn palette_matches_design_system() {
        let l = Palette::light();
        assert_eq!(l.bg, egui::Color32::from_rgb(0xF7, 0xF6, 0xF2)); // Warm Paper
        assert_eq!(l.surface, egui::Color32::from_rgb(0xEB, 0xF0, 0xEC)); // Soft Mist
        assert_eq!(l.cta, egui::Color32::from_rgb(0x2D, 0x4C, 0x45)); // Deep Sage
        assert_eq!(l.text, egui::Color32::from_rgb(0x1E, 0x24, 0x21)); // Charcoal
        assert_eq!(l.secondary, egui::Color32::from_rgb(0x5C, 0x66, 0x61)); // Slate
        assert_eq!(WARM_AMBER, egui::Color32::from_rgb(0xC4, 0x8B, 0x5C));
        let d = Palette::dark();
        assert_eq!(d.bg, egui::Color32::from_rgb(0x12, 0x17, 0x15));
        assert_eq!(d.surface, egui::Color32::from_rgb(0x1B, 0x23, 0x20));
        assert_eq!(d.cta, egui::Color32::from_rgb(0x6F, 0xA1, 0x94));
        assert_eq!(d.text, egui::Color32::from_rgb(0xED, 0xEF, 0xEB));
        // never pure white on pure black
        assert_ne!(l.bg, egui::Color32::WHITE);
        assert_ne!(d.bg, egui::Color32::BLACK);
    }

    #[test]
    fn effective_live_only_when_requested_on_windows() {
        #[cfg(windows)]
        assert!(effective_live(true));
        #[cfg(not(windows))]
        assert!(!effective_live(true));
        assert!(!effective_live(false));
    }
}
