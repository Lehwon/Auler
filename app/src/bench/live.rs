//! Development-only workflow timing using a disposable copy of a finalized workspace backup.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, PlatformError, Timer, TimerMode};

use crate::{AppWindow, ExportCommand, INITIAL_SIZE};

use super::{TICK, mb, private_bytes};

const IDLE: Duration = Duration::from_secs(6);
const COOLDOWN: Duration = Duration::from_secs(10);
const JOB_TIMEOUT: Duration = Duration::from_secs(30);
const TURN_PAUSE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Work,
    Solver(Instant),
    Pdf(Instant),
    Cooldown,
}

struct Run {
    started: Instant,
    until: Instant,
    next_turn: Instant,
    phase: Phase,
    start_ms: Option<f64>,
    idle: usize,
    first_work: usize,
    work_peak: usize,
    solver_peak: usize,
    pdf_peak: usize,
    stream_peak: usize,
    stream_delta: usize,
    filter: Vec<f64>,
    validation: Vec<f64>,
    solver: Vec<f64>,
    preview: Vec<f64>,
    stream: Vec<f64>,
}

pub fn run(backup: Option<PathBuf>) -> Result<(), PlatformError> {
    let backup = backup
        .filter(|path| path.extension().is_some_and(|ext| ext == "auler-backup"))
        .ok_or_else(|| {
            PlatformError::from("Workflow benchmark requires a finalized .auler-backup path")
        })?;
    let scratch =
        tempfile::tempdir().map_err(|error| PlatformError::OtherError(Box::new(error)))?;
    let path = scratch.path().join("measurement.auler");
    std::fs::copy(backup, &path).map_err(|error| PlatformError::OtherError(Box::new(error)))?;
    let seconds = std::env::var("AULER_BENCH_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(180)
        .clamp(15, 3600);
    let started = Instant::now();
    let ui = AppWindow::new()?;
    crate::workspace::init(&ui, crate::startup_language(), Some(&path));
    if !ui.get_workspace_open() || !ui.get_export_view().ready || ui.get_home_stats().editing {
        return Err(
            "Workflow backup must contain a finalized timetable in the current term".into(),
        );
    }
    crate::placement::place_initial_window(&ui, INITIAL_SIZE);

    let mut run = Run {
        started,
        until: started + IDLE,
        next_turn: started + IDLE,
        phase: Phase::Idle,
        start_ms: None,
        idle: 0,
        first_work: 0,
        work_peak: 0,
        solver_peak: 0,
        pdf_peak: 0,
        stream_peak: 0,
        stream_delta: 0,
        filter: Vec::new(),
        validation: Vec::new(),
        solver: Vec::new(),
        preview: Vec::new(),
        stream: Vec::new(),
    };
    let duration = Duration::from_secs(seconds);
    let weak = ui.as_weak();
    let error = Rc::new(RefCell::new(None));
    let tick_error = error.clone();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, TICK, move || {
        let Some(ui) = weak.upgrade() else { return };
        match run.tick(&ui, duration) {
            Ok(false) => return,
            Ok(true) => {}
            Err(message) => {
                tick_error.replace(Some(message));
            }
        };
        let _ = slint::quit_event_loop();
    });
    ui.run()?;
    drop(timer);
    drop(ui);
    if let Some(message) = error.take() {
        return Err(message.into());
    }
    Ok(())
}

impl Run {
    // The worker timers are the same ones used in the regular workbench and export screens.
    fn tick(&mut self, ui: &AppWindow, duration: Duration) -> Result<bool, &'static str> {
        let now = Instant::now();
        let private = private_bytes();
        let startup = *self.start_ms.get_or_insert_with(|| ms(now - self.started));
        match self.phase {
            Phase::Idle if now >= self.until => {
                self.idle = private;
                self.until = now + duration;
                ui.invoke_navigate_home_target(7);
                ui.invoke_finalize_action(4, 0);
                if !ui.get_home_stats().editing {
                    return Err("Could not open a correction draft in the benchmark copy");
                }
                self.start_turn(ui)?;
            }
            Phase::Work if now >= self.until => {
                ui.set_page(0);
                self.phase = Phase::Cooldown;
                self.until = now + COOLDOWN;
            }
            Phase::Work => {
                self.work_peak = self.work_peak.max(private);
                if now >= self.next_turn {
                    self.start_turn(ui)?;
                }
            }
            Phase::Solver(start) => {
                self.solver_peak = self.solver_peak.max(private);
                let view = ui.get_workbench_view();
                if !view.error.is_empty() {
                    return Err("The benchmark solver reported an error");
                }
                if view.solver_stage == 3 {
                    if view.solver_message.is_empty() {
                        return Err("The benchmark solver did not produce a preview");
                    }
                    self.solver.push(ms(now - start));
                    ui.invoke_work_action(13, 0);
                    ui.set_page(5);
                    let start = Instant::now();
                    ui.invoke_export_command(ExportCommand::Preview, 0);
                    if !ui.get_export_view().busy {
                        return Err("Could not start a fresh PDF preview");
                    }
                    self.phase = Phase::Pdf(start);
                } else if now.duration_since(start) > JOB_TIMEOUT {
                    return Err("The benchmark solver preview timed out");
                }
            }
            Phase::Pdf(start) => {
                self.pdf_peak = self.pdf_peak.max(private);
                let view = ui.get_export_view();
                if !view.busy {
                    if view.pages == 0 || !view.error.is_empty() {
                        return Err("Could not render an offline PDF preview");
                    }
                    self.preview.push(ms(now - start));
                    ui.set_page(3);
                    let before = private_bytes();
                    let start = Instant::now();
                    let stream_ok = crate::chatgpt::benchmark_stream();
                    self.stream.push(ms(start.elapsed()));
                    let after = private_bytes();
                    self.stream_peak = self.stream_peak.max(after);
                    self.stream_delta = self.stream_delta.max(after.saturating_sub(before));
                    if !stream_ok {
                        return Err("Could not decode the synthetic AI response stream");
                    }
                    self.phase = Phase::Work;
                } else if now.duration_since(start) > JOB_TIMEOUT {
                    return Err("The benchmark PDF preview timed out");
                }
            }
            Phase::Cooldown if now >= self.until => {
                let window = ui.window();
                let size = window.size().to_logical(window.scale_factor());
                let stats = ui.get_home_stats();
                eprintln!(
                    "AULER_WORKFLOW seconds={} turns={} sections={} meetings={} rooms={} startup_ms={:.2} idle_mib={:.2} first_work_mib={:.2} work_mib={:.2} solver_mib={:.2} pdf_mib={:.2} after_stream_mib={:.2} max_stream_delta_mib={:.2} settled_mib={:.2} scale={} content={}x{}",
                    duration.as_secs(),
                    self.preview.len(),
                    stats.sections,
                    ui.get_final_view().placed,
                    stats.rooms,
                    startup,
                    mb(self.idle),
                    mb(self.first_work),
                    mb(self.work_peak),
                    mb(self.solver_peak),
                    mb(self.pdf_peak),
                    mb(self.stream_peak),
                    mb(self.stream_delta),
                    mb(private),
                    window.scale_factor(),
                    size.width.round(),
                    size.height.round(),
                );
                for (action, samples) in [
                    ("filter", &self.filter),
                    ("validation", &self.validation),
                    ("solver_preview", &self.solver),
                    ("pdf_preview", &self.preview),
                    ("synthetic_stream", &self.stream),
                ] {
                    eprintln!("AULER_TIMES {action} {samples:?}");
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn start_turn(&mut self, ui: &AppWindow) -> Result<(), &'static str> {
        ui.set_page(3);
        let start = Instant::now();
        self.next_turn = start + TURN_PAUSE;
        ui.invoke_work_option(0, 1);
        ui.invoke_work_option(1, 0);
        ui.invoke_work_option(0, 0);
        self.filter.push(ms(start.elapsed()));
        if ui.get_cards().row_count() == 0 {
            return Err("Expected assigned timetable cards in the benchmark fixture");
        }
        let start = Instant::now();
        ui.invoke_navigate_home_target(7);
        self.validation.push(ms(start.elapsed()));
        if !ui.get_final_view().error.is_empty() {
            return Err("The benchmark validation reported an error");
        }
        ui.set_home_filter(3);
        let private = private_bytes();
        if self.filter.len() == 1 {
            self.first_work = private;
        }
        self.work_peak = self.work_peak.max(private);
        ui.invoke_work_action(11, 0);
        let start = Instant::now();
        ui.invoke_work_action(12, 0);
        if ui.get_workbench_view().solver_stage != 2 {
            return Err("Could not start the benchmark solver");
        }
        self.phase = Phase::Solver(start);
        Ok(())
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
