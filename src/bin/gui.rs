//! sp500-gui: minimal Quick-scan front end (mock or real USB backend).
//! Not a replica of the legacy Frontier UI. Per-roll flow (docs/SCAN_FLOW.md):
//!   1. "Prescan roll": the scanner prescans the whole roll forward, thumbnails appear as they arrive.
//!   2. Adjust view: frames are shown in reverse (scan) order, last frame first. Enter confirms a
//!      frame and moves on to the next one; confirmed frames join the fine-scan queue.
//!   3. A background worker fine-scans the queue in reverse order while you keep adjusting, and
//!      writes each output (original frame number) to the output folder as soon as it is done.
#![cfg_attr(windows, windows_subsystem = "windows")]
use eframe::egui;
use egui::{Color32, RichText};
use sp500_core::capture::{CaptureLog, Logged};
use sp500_core::handshake::{self, ProbeOptions};
use sp500_core::packed::Frame10;
use sp500_core::render::{Adjust, Renderer};
use sp500_core::safety::Policy;
use sp500_core::scanflow::{self, Carrier, Event, FilmType, FrameState, Format, QuickScanConfig, Resolution, Scanner, Shared};
use sp500_core::session::EdbClient;
use sp500_core::transport::Transport;
use sp500_core::{export, mock, usb};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

type Dev = Scanner<Box<dyn Transport + Send>>;

#[derive(PartialEq, Clone, Copy)]
enum Backend { Mock, Usb }
#[derive(PartialEq, Clone, Copy)]
enum Phase { Idle, Prescanning, Adjusting, Finished }

enum Msg { Ev(Event), Connected(String), ConnectFailed(String), Busy(bool), SessionEnd }

struct FrameView { img: Option<Frame10>, tex: Option<egui::TextureHandle>, adjust: Adjust }

struct App {
    backend: Backend,
    allow_hw: bool,
    /// Connect: start the scanner application if it is in its loader stage (same as `sp500-probe probe --start-app`).
    start_app: bool,
    cfg: QuickScanConfig,
    out_dir_text: String,
    dev: Arc<Mutex<Option<Dev>>>,
    log: CaptureLog,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    busy: bool,
    connected: bool,
    status: String,
    phase: Phase,
    shared: Option<Shared>,
    views: Vec<FrameView>,
    selected: u32,
    saved: Vec<PathBuf>,
    show_log: bool,
    /// Screenshot/demo mode (SP500_GUI_AUTOSCAN): connect, prescan, confirm two frames automatically.
    auto: bool,
}

fn log_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Logs").join("SP500Native");
        }
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("sp500-logs"))).unwrap_or_else(|| PathBuf::from("sp500-logs"))
}
fn default_out() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join("Pictures").join("SP500"))
        .unwrap_or_else(|| PathBuf::from("scans"))
}
fn state_color(s: FrameState) -> Color32 {
    match s {
        FrameState::Pending => Color32::GRAY, FrameState::Prescanned => Color32::from_rgb(120, 170, 255), FrameState::Adjusting => Color32::from_rgb(255, 220, 80),
        FrameState::Queued => Color32::from_rgb(255, 160, 60), FrameState::Scanning => Color32::from_rgb(90, 255, 140), FrameState::Done => Color32::from_rgb(60, 200, 80),
        FrameState::Passed => Color32::from_rgb(130, 130, 140),
        FrameState::Skipped => Color32::from_rgb(100, 100, 110),
        FrameState::Failed => Color32::from_rgb(255, 80, 80),
    }
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let log = CaptureLog::create(&log_dir(), "gui").unwrap_or_else(|_| CaptureLog::memory());
        let mut cfg = QuickScanConfig { out_dir: default_out(), ..Default::default() };
        if let Some(o) = std::env::var_os("SP500_GUI_OUT") { cfg.out_dir = PathBuf::from(o); }
        let backend = if std::env::var("SP500_GUI_BACKEND").map(|v| v == "usb").unwrap_or(false) { Backend::Usb } else { Backend::Mock };
        Self { backend, allow_hw: false, start_app: false, out_dir_text: cfg.out_dir.display().to_string(), cfg, dev: Arc::new(Mutex::new(None)), log, tx, rx,
               busy: false, connected: false, status: "Not connected".into(), phase: Phase::Idle, shared: None, views: vec![], selected: 1,
               saved: vec![], show_log: true, auto: false }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let (tx, log, dev, backend, ctx, start_app) = (self.tx.clone(), self.log.clone(), self.dev.clone(), self.backend, ctx.clone(), self.start_app);
        *dev.lock().unwrap() = None;
        self.connected = false;
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Busy(true));
            let t: Result<Box<dyn Transport + Send>, String> = match backend {
                Backend::Mock => {
                    // The real fine scan is slow; the simulator imitates that (SP500_MOCK_FINE_MS, default 3000).
                    let ms = std::env::var("SP500_MOCK_FINE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
                    log.note(format!("GUI backend: MOCK (fine scan takes {ms} ms)"));
                    Ok(Box::new(Logged::new(mock::MockScanner::app().with_upload_demo().with_fine_delay(ms), log.clone())))
                }
                Backend::Usb => usb::UsbScanner::open(&usb::OpenOptions::default(), log.clone()).map(|(s, r)| {
                    log.note(format!("GUI: opened USB, speed {}", r.speed)); Box::new(s) as Box<dyn Transport + Send> }).map_err(|e| format!("{e:?}")),
            };
            match t {
                Ok(t) => {
                    let pol = Policy { allow_boot: start_app && backend == Backend::Usb, ..Policy::read_only() };
                    let mut s = Scanner::new(EdbClient::with(t, pol, log.clone()));
                    let o = ProbeOptions { listen_ms: 1000, allow_hw: false, prescan: false, start_app: pol.allow_boot, ..Default::default() };
                    let mut res = handshake::run(&mut s, &o, &mut |r| { log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title)); });
                    // Same as sp500-probe: after 0x1077 the scanner re-enumerates; reopen and run the read-only steps again.
                    if res.iter().any(|r| r.id == "S5c" && r.outcome == handshake::Outcome::Partial) {
                        drop(s);
                        let _ = tx.send(Msg::ConnectFailed("Starting the scanner application; reconnecting (up to 60 s)...".into()));
                        log.note("GUI: reconnect after 0x1077");
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        let mut t2 = None;
                        for _ in 0..60 {
                            if let Ok((t, _)) = usb::UsbScanner::open(&usb::OpenOptions::default(), log.clone()) { t2 = Some(Box::new(t) as Box<dyn Transport + Send>); break; }
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                        let Some(t2) = t2 else { let _ = tx.send(Msg::ConnectFailed("Scanner did not come back on USB within 60 s after starting the application".into())); let _ = tx.send(Msg::Busy(false)); ctx.request_repaint(); return; };
                        s = Scanner::new(EdbClient::with(t2, Policy::read_only(), log.clone()));
                        res = handshake::run(&mut s, &ProbeOptions { start_app: false, ..o.clone() }, &mut |r| { log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title)); });
                    }
                    let ok = res.iter().any(|r| r.id == "S6" && r.outcome == handshake::Outcome::Ok);
                    let summary = res.iter().map(|r| format!("{}:{}", r.id, r.outcome.tag())).collect::<Vec<_>>().join(" ");
                    let stage = s.c.evidence().stage();
                    let loader = stage == sp500_core::nn::Stage::Loader;
                    *dev.lock().unwrap() = Some(s);
                    let _ = tx.send(if ok { Msg::Connected(format!("Connected ({summary})")) }
                        else if loader { Msg::ConnectFailed(format!("Scanner is in its loader stage (application not started). Tick \"Start scanner application on Connect\" (or run `sp500-probe probe --start-app`), then Connect again ({summary})")) }
                        else if stage == sp500_core::nn::Stage::Unknown { Msg::ConnectFailed(format!("Scanner stage unknown (no object announcement in this session and no loader reply). Power-cycle the scanner and Connect again, or run `sp500-probe probe` ({summary})")) }
                        else { Msg::ConnectFailed(format!("Opened, but status query failed ({summary}); see log")) });
                }
                Err(e) => { let _ = tx.send(Msg::ConnectFailed(e)); }
            }
            let _ = tx.send(Msg::Busy(false));
            ctx.request_repaint();
        });
    }

    /// Phase 1 (prescan the roll forward), then hand over to the fine-scan worker (phases 2+3).
    fn start_roll(&mut self, ctx: &egui::Context) {
        self.cfg.out_dir = PathBuf::from(self.out_dir_text.trim());
        let mut cfg = self.cfg.clone();
        if self.backend == Backend::Mock { cfg.settle_ms = 500; cfg.film_wait_ms = 2000; }
        let sh = scanflow::new_pipeline(cfg.frames);
        self.shared = Some(sh.clone());
        self.views = (0..cfg.frames).map(|_| FrameView { img: None, tex: None, adjust: Adjust::default() }).collect();
        self.selected = cfg.frames; self.saved.clear(); self.phase = Phase::Prescanning;
        let allow = self.allow_hw || self.backend == Backend::Mock;
        let (tx, dev, ctx, log) = (self.tx.clone(), self.dev.clone(), ctx.clone(), self.log.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Busy(true));
            let mut g = dev.lock().unwrap();
            match g.as_mut() {
                None => { let _ = tx.send(Msg::Ev(Event::Failed("Not connected".into()))); }
                Some(s) => {
                    s.c.policy.allow_hw = allow;
                    let mut emit = |e: Event| { let _ = tx.send(Msg::Ev(e)); ctx.request_repaint(); };
                    let r = scanflow::prescan_roll(s, &cfg, &sh, &mut emit).and_then(|_| scanflow::fine_worker(s, &cfg, &sh, &mut emit));
                    if let Err(e) = r { log.err(format!("scan stopped: {e:?}")); emit(Event::Failed(format!("{e:?}"))); }
                    s.c.policy.allow_hw = false;
                }
            }
            let _ = tx.send(Msg::SessionEnd);
            let _ = tx.send(Msg::Busy(false));
            ctx.request_repaint();
        });
    }

    fn render_tex(&mut self, ctx: &egui::Context, frame: u32) {
        let film = self.cfg.film;
        let v = &mut self.views[frame as usize - 1];
        let Some(img) = &v.img else { return };
        let px = export::renderer_for(film, v.adjust).render(img);
        let ci = egui::ColorImage::from_rgb([img.w, img.h], &export::to8(&px));
        match &mut v.tex { Some(t) => t.set(ci, egui::TextureOptions::LINEAR), None => v.tex = Some(ctx.load_texture(format!("f{frame}"), ci, egui::TextureOptions::LINEAR)) }
    }

    fn states(&self) -> (Vec<FrameState>, Option<u32>, Option<u32>) {
        match &self.shared {
            Some(sh) => { let g = sh.0.lock().unwrap(); (g.frames.iter().map(|f| f.state).collect(), g.waiting_for, g.scanning) }
            None => (vec![], None, None),
        }
    }

    /// Select the next frame in reverse order that is not confirmed yet.
    fn advance(&mut self, from: u32) {
        let (st, _, _) = self.states();
        for f in (1..from).rev() { if matches!(st[f as usize - 1], FrameState::Prescanned | FrameState::Adjusting) { self.selected = f; return; } }
    }

    fn confirm_selected(&mut self) {
        let Some(sh) = self.shared.clone() else { return };
        let f = self.selected;
        if scanflow::confirm(&sh, f, self.views[f as usize - 1].adjust) { self.advance(f); }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Busy(b) => self.busy = b,
                Msg::SessionEnd => { if matches!(self.phase, Phase::Prescanning | Phase::Adjusting) { self.phase = Phase::Finished; } }
                Msg::Connected(s) => { self.status = s; self.connected = true;
                    if self.auto { self.start_roll(ctx); } }
                Msg::ConnectFailed(s) => self.status = format!("Connect failed: {s}"),
                Msg::Ev(e) => match e {
                    Event::Step(s) => { self.status = s.clone(); }
                    Event::Warn(s) => { self.log.note(format!("WARNING {s}")); self.status = format!("WARNING: {s}"); }
                    Event::Prescan { frame, img } => { self.views[frame as usize - 1].img = Some(img); self.render_tex(ctx, frame); }
                    Event::PrescanDone { .. } => {
                        self.phase = Phase::Adjusting; self.selected = self.cfg.frames;
                        if self.auto { // demo: confirm the last two frames, start adjusting the third
                            let n = self.cfg.frames;
                            if let Some(sh) = self.shared.clone() {
                                self.views[n as usize - 1].adjust = Adjust::default();
                                scanflow::confirm(&sh, n, self.views[n as usize - 1].adjust);
                                scanflow::confirm(&sh, n - 1, Adjust::default());
                                self.selected = n - 2;
                                let a = Adjust::new(3, -2, 1, 2);
                                self.views[n as usize - 3].adjust = a;
                                scanflow::mark_adjusting(&sh, n - 2, a);
                                self.render_tex(ctx, n - 2);
                            }
                            self.auto = false;
                        }
                    }
                    Event::Waiting { .. } | Event::FineStart { .. } | Event::FinePreview { .. } | Event::ScanAhead { .. } | Event::SharpPreview { .. } | Event::RescanView { .. } | Event::RescanProblem { .. } | Event::AllScanned | Event::RescanClosed | Event::CarrierFault { .. } | Event::FrameProblem { .. } | Event::FrameDone { .. } | Event::FramePassed { .. } => {}
                    Event::Saved { path, .. } => { self.saved.push(path); }
                    Event::Done { saved } => { self.phase = Phase::Finished; self.status = format!("Finished: {saved} frame(s) written to {}", self.cfg.out_dir.display()); }
                    Event::Failed(s) => { self.phase = Phase::Finished; self.status = format!("Stopped: {s}"); }
                },
            }
        }
    }
}

fn combo<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, v: &mut T, all: &[T], name: fn(T) -> &'static str) {
    egui::ComboBox::from_label(label).selected_text(name(*v)).width(210.0).show_ui(ui, |ui| {
        for &x in all { ui.selectable_value(v, x, name(x)); }
    });
}

impl App {
    fn set_adjust(&mut self, ctx: &egui::Context, f: u32, a: Adjust) {
        self.views[f as usize - 1].adjust = a;
        if let Some(sh) = &self.shared { scanflow::mark_adjusting(sh, f, a); }
        self.render_tex(ctx, f);
    }
}

impl eframe::App for App {

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        let (states, waiting, scanning) = self.states();
        let n = self.cfg.frames;
        let adjusting = self.phase == Phase::Adjusting;

        // keyboard: Enter confirms and advances, Left/Right move along the scan order (N..1).
        // Legacy Frontier keypad layout (keyctrltbl.csv: +C 4, +M 5, +Y 6, -C 7, -M 8, -Y 9, +D 3, -D 1, N 2).
        if adjusting && !ctx.egui_wants_keyboard_input() {
            use egui::Key::*;
            let mut bumps: Vec<(usize, i32)> = vec![];
            let (enter, left, right) = ctx.input_mut(|i| {
                let (enter, left, right) = (i.consume_key(egui::Modifiers::NONE, Enter), i.consume_key(egui::Modifiers::NONE, ArrowLeft), i.consume_key(egui::Modifiers::NONE, ArrowRight));
                for (key, k, d) in [(Num4, 0, 1), (Num7, 0, -1), (Num5, 1, 1), (Num8, 1, -1), (Num6, 2, 1), (Num9, 2, -1), (Num3, 3, 1), (Num1, 3, -1), (Num2, 3, 0)] {
                    if i.consume_key(egui::Modifiers::NONE, key) { bumps.push((k, d)); }
                }
                (enter, left, right)
            });
            if enter { self.confirm_selected(); }
            if left && self.selected < n { self.selected += 1; }
            if right && self.selected > 1 { self.selected -= 1; }
            let f = self.selected;
            let st = states.get(f as usize - 1).copied().unwrap_or(FrameState::Pending);
            if !bumps.is_empty() && matches!(st, FrameState::Prescanned | FrameState::Adjusting) {
                let mut a = self.views[f as usize - 1].adjust;
                for (k, d) in bumps { if d == 0 { a.d = 0; } else { a.bump(k, d); } }
                self.set_adjust(&ctx, f, a);
            }
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("SP500 Quick Scan");
                ui.separator();
                ui.label("Backend:");
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.radio_value(&mut self.backend, Backend::Mock, "Simulated (mock)");
                    ui.radio_value(&mut self.backend, Backend::Usb, format!("SP500 via {}", usb::transport_label()));
                    if ui.button("Connect").clicked() { self.connect(&ctx); }
                });
                if self.backend == Backend::Usb {
                    ui.checkbox(&mut self.start_app, "Start scanner application on Connect (if in loader stage)");
                    ui.checkbox(&mut self.allow_hw, "Allow hardware commands (carrier, lamp, scan)");
                    ui.checkbox(&mut self.cfg.prescan_force, "Prescan even if no carrier/film is reported (not recommended)");
                }
            });
            ui.label(RichText::new(&self.status).strong());
        });
        egui::Panel::bottom("log").resizable(true).default_size(110.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.show_log, "Show capture log");
                if let Some(p) = self.log.path() { ui.label(format!("log file: {}", p.display())); }
            });
            if self.show_log {
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    for l in self.log.tail(200) { ui.monospace(if l.len() > 200 { format!("{}…", &l[..200]) } else { l }); }
                });
            }
        });
        egui::Panel::left("quick").resizable(false).default_size(330.0).show(ui, |ui| {
            ui.add_space(6.0);
            ui.heading("Quick scan");
            ui.add_enabled_ui(!self.busy && self.phase != Phase::Adjusting, |ui| {
                combo(ui, "Carrier", &mut self.cfg.carrier, &Carrier::ALL, Carrier::label);
                combo(ui, "Film type", &mut self.cfg.film, &FilmType::ALL, FilmType::label);
                combo(ui, "Resolution", &mut self.cfg.resolution, &Resolution::ALL, Resolution::label);
                combo(ui, "Format", &mut self.cfg.format, &Format::ALL, Format::label);
                if self.cfg.format == Format::Jpeg { ui.add(egui::Slider::new(&mut self.cfg.jpeg_quality, 50..=100).text("JPEG quality")); }
                ui.checkbox(&mut self.cfg.also_raw, "Also save raw 16-bit TIFF (scanner codes)");
                ui.horizontal(|ui| { ui.label("Roll name"); ui.text_edit_singleline(&mut self.cfg.roll); });
                ui.horizontal(|ui| { ui.label("Frames on roll"); ui.add(egui::DragValue::new(&mut self.cfg.frames).range(1..=40)); });
                ui.checkbox(&mut self.cfg.eject_at_end, "Eject film when done");
                ui.label("Output folder");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.out_dir_text).desired_width(220.0));
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_directory(&self.out_dir_text).pick_folder() { self.out_dir_text = p.display().to_string(); }
                    }
                });
                ui.label(RichText::new(format!("Files: {}_<date>_F<frame>.{} + .json", if self.cfg.roll.is_empty() { "roll" } else { &self.cfg.roll }, self.cfg.format.ext())).small());
                ui.add_space(8.0);
                let can = self.connected && !self.busy && (self.backend == Backend::Mock || self.allow_hw);
                let b = ui.add_enabled(can, egui::Button::new(RichText::new("1. Prescan roll").size(20.0)).min_size(egui::vec2(300.0, 40.0)));
                if b.clicked() { self.start_roll(&ctx); }
                if !self.connected { ui.label("Connect first."); } else if !can && !self.busy { ui.label("Tick “Allow hardware commands” to scan."); }
            });
            ui.add_space(8.0);
            ui.label(RichText::new("2. Adjust (last frame first), Enter = confirm").strong());
            ui.label(RichText::new("3. Confirmed frames are fine-scanned in reverse order in the background.").small());
            if adjusting {
                if ui.button("Accept all remaining as-is").clicked() { if let Some(sh) = &self.shared { scanflow::confirm_all(sh); } }
            }
            if self.busy && ui.button("Cancel (after current step)").clicked() { if let Some(sh) = &self.shared { scanflow::request_cancel(sh); } }
            ui.add_space(6.0);
            ui.label(RichText::new("Keys: Enter confirm + next, Left/Right previous/next frame.\nPositive conversion: invert/auto-levels + your adjustments [ESTIMATE]. Use “raw” for your own pipeline.").small().weak());
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let phase_txt = match self.phase {
                Phase::Idle => "Phase 1: press “Prescan roll”".to_string(),
                Phase::Prescanning => format!("Phase 1: prescanning roll forward ({}/{} frames)", self.views.iter().filter(|v| v.img.is_some()).count(), n),
                Phase::Adjusting => match (scanning, waiting) {
                    (Some(f), _) => format!("Phases 2+3: scanning frame {f} while you adjust"),
                    (None, Some(f)) => format!("Phases 2+3: scanner is waiting for frame {f} - confirm it with Enter"),
                    _ => "Phases 2+3: adjust frames, Enter confirms".to_string(),
                },
                Phase::Finished => "Finished".to_string(),
            };
            ui.heading(phase_txt);
            if !states.is_empty() {
                let done = states.iter().filter(|s| **s == FrameState::Done).count();
                let conf = states.iter().filter(|s| matches!(s, FrameState::Queued | FrameState::Scanning | FrameState::Done)).count();
                ui.label(format!("confirmed {conf}/{n}   fine-scanned {done}/{n}   scan order: frame {n} down to 1"));
                ui.add(egui::ProgressBar::new(done as f32 / n as f32).desired_width(420.0).text("fine scan progress"));
            }
            // strip in scan (reverse) order
            let mut click = None;
            egui::ScrollArea::horizontal().id_salt("strip").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for f in (1..=n).rev() {
                        let st = states.get(f as usize - 1).copied().unwrap_or(FrameState::Pending);
                        let sel = adjusting && f == self.selected;
                        let r = egui::Frame::NONE.stroke(egui::Stroke::new(if sel { 3.0 } else { 1.0 }, if sel { Color32::WHITE } else { Color32::from_gray(70) })).inner_margin(4.0).show(ui, |ui| {
                            ui.vertical(|ui| {
                                match self.views.get(f as usize - 1).and_then(|v| v.tex.as_ref()) {
                                    Some(t) => { let sz = t.resolution_vec2(); ui.image((t.id(), sz * (120.0 / sz.x.max(1.0)))); }
                                    None => { ui.allocate_space(egui::vec2(120.0, 80.0)); }
                                }
                                ui.label(RichText::new(format!("F{f:02}")).strong());
                                ui.label(RichText::new(st.label()).color(state_color(st)).small());
                                if waiting == Some(f) { ui.label(RichText::new("scanner waiting").color(Color32::LIGHT_RED).small()); }
                            });
                        }).response.interact(egui::Sense::click());
                        if r.clicked() { click = Some(f); }
                    }
                });
            });
            if let Some(f) = click { if adjusting { self.selected = f; } }

            // adjust view for the selected frame
            if adjusting {
                ui.separator();
                let f = self.selected;
                let st = states.get(f as usize - 1).copied().unwrap_or(FrameState::Pending);
                let editable = matches!(st, FrameState::Prescanned | FrameState::Adjusting);
                ui.horizontal_top(|ui| {
                    if let Some(t) = self.views[f as usize - 1].tex.clone() {
                        let sz = t.resolution_vec2(); ui.image((t.id(), sz * (400.0 / sz.x.max(1.0))));
                    }
                    ui.vertical(|ui| {
                        ui.heading(format!("Frame {f}"));
                        ui.label(RichText::new(if editable { "not confirmed" } else { "confirmed (locked)" }).color(state_color(st)).strong());
                        let mut a = self.views[f as usize - 1].adjust;
                        let before = a;
                        ui.add_enabled_ui(editable, |ui| {
                            egui::Grid::new("cmyd").num_columns(5).spacing([6.0, 6.0]).show(ui, |ui| {
                                for (k, name) in [(0usize, "C  Cyan"), (1, "M  Magenta"), (2, "Y  Yellow"), (3, "D  Density")] {
                                    let v: &mut f32 = match k { 0 => &mut a.c, 1 => &mut a.m, 2 => &mut a.y, _ => &mut a.d };
                                    ui.label(name);
                                    if ui.button(" - ").clicked() { *v = (*v - 1.0).clamp(-10.0, 10.0); }
                                    ui.spacing_mut().slider_width = 150.0;
                                    ui.add(egui::Slider::new(v, -10.0..=10.0).step_by(0.1).show_value(false));
                                    if ui.button(" + ").clicked() { *v = (*v + 1.0).clamp(-10.0, 10.0); }
                                    ui.label(RichText::new(format!("{:+.1}", v)).strong().monospace());
                                    ui.end_row();
                                }
                            });
                            let dd = a.density_rgb();
                            ui.label(RichText::new(format!("Density change of the print: R {:+.3} D,  G {:+.3} D,  B {:+.3} D", dd[0], dd[1], dd[2])).small());
                            ui.label(RichText::new("1 C/M/Y step = 0.036 D, 1 D step = 0.068 D.  + = darker print / more of that colour\n(e.g. +C adds cyan = removes red). Applied on the PC, not sent to the scanner.").small().weak());
                            ui.label(RichText::new("Keys (legacy keypad): 4/7 = C +/-   5/8 = M +/-   6/9 = Y +/-   3/1 = D +/-   2 = D 0").small().weak());
                            ui.horizontal(|ui| {
                                if ui.button("Reset").clicked() { a = Adjust::default(); }
                                if ui.button(RichText::new("Confirm  (Enter)").strong()).clicked() { self.views[f as usize - 1].adjust = a; self.confirm_selected(); }
                            });
                        });
                        if a != before {
                            self.set_adjust(&ctx, f, a);
                        }
                    });
                });
            }
            if !self.saved.is_empty() {
                ui.separator();
                egui::ScrollArea::vertical().id_salt("saved").max_height(90.0).stick_to_bottom(true).show(ui, |ui| {
                    for p in self.saved.iter().filter(|p| p.extension().map(|e| e != "json").unwrap_or(true)) { ui.monospace(format!("written {}", p.display())); }
                });
            }
        });
        if self.busy || self.phase == Phase::Adjusting { ctx.request_repaint_after(std::time::Duration::from_millis(150)); }
    }
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_title("SP500 Quick Scan (prototype)"), ..Default::default() };
    let auto = std::env::var_os("SP500_GUI_AUTOSCAN").is_some();
    eframe::run_native("sp500-gui", opts, Box::new(move |cc| {
        let mut app = App::new();
        if auto { app.auto = true; app.connect(&cc.egui_ctx); }
        Ok(Box::new(app))
    }))
}
