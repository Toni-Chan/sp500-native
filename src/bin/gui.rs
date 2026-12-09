//! sp500-gui: minimal Quick-scan front end (mock or real WinUSB backend).
//! Deliberately NOT a replica of the legacy Frontier UI: pick carrier/film/resolution/format and
//! an output folder, press Scan; files are written straight to that folder.
#![cfg_attr(windows, windows_subsystem = "windows")]
use eframe::egui;
use sp500_core::capture::{CaptureLog, Logged};
use sp500_core::handshake::{self, ProbeOptions};
use sp500_core::packed::Frame10;
use sp500_core::render::Renderer;
use sp500_core::safety::Policy;
use sp500_core::scanflow::{self, Carrier, Event, FilmType, Format, QuickScanConfig, Resolution, Scanner};
use sp500_core::session::EdbClient;
use sp500_core::transport::Transport;
use sp500_core::{export, mock, usb};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

type Dev = Scanner<Box<dyn Transport + Send>>;

#[derive(PartialEq, Clone, Copy)]
enum Backend { Mock, Usb }

enum Msg { Ev(Event), Connected(String), ConnectFailed(String), Busy(bool) }

struct App {
    backend: Backend,
    allow_hw: bool,
    cfg: QuickScanConfig,
    out_dir_text: String,
    dev: Arc<Mutex<Option<Dev>>>,
    log: CaptureLog,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    busy: bool,
    status: String,
    lines: Vec<String>,
    thumbs: Vec<(u32, egui::TextureHandle)>,
    pending_previews: Vec<(u32, Frame10)>,
    saved: Vec<PathBuf>,
    show_log: bool,
    /// Screenshot/demo mode: connect and scan automatically (SP500_GUI_AUTOSCAN).
    auto: bool,
}

fn log_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("sp500-logs"))).unwrap_or_else(|| PathBuf::from("sp500-logs"))
}
fn default_out() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join("Pictures").join("SP500"))
        .unwrap_or_else(|| PathBuf::from("scans"))
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let log = CaptureLog::create(&log_dir(), "gui").unwrap_or_else(|_| CaptureLog::memory());
        let mut cfg = QuickScanConfig { out_dir: default_out(), ..Default::default() };
        if std::env::var_os("SP500_GUI_OUT").is_some() { cfg.out_dir = PathBuf::from(std::env::var_os("SP500_GUI_OUT").unwrap()); }
        let backend = if std::env::var("SP500_GUI_BACKEND").map(|v| v == "usb").unwrap_or(false) { Backend::Usb } else { Backend::Mock };
        Self { backend, allow_hw: false, out_dir_text: cfg.out_dir.display().to_string(), cfg, dev: Arc::new(Mutex::new(None)), log, tx, rx,
               cancel: Arc::new(AtomicBool::new(false)), busy: false, status: "Not connected".into(), lines: vec![], thumbs: vec![],
               pending_previews: vec![], saved: vec![], show_log: true, auto: false }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let (tx, log, dev, backend, ctx) = (self.tx.clone(), self.log.clone(), self.dev.clone(), self.backend, ctx.clone());
        *dev.lock().unwrap() = None;
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Busy(true));
            let t: Result<Box<dyn Transport + Send>, String> = match backend {
                Backend::Mock => { log.note("GUI backend: MOCK"); Ok(Box::new(Logged::new(mock::MockScanner::new(), log.clone()))) }
                Backend::Usb => usb::UsbScanner::open(&usb::OpenOptions::default(), log.clone()).map(|(s, r)| {
                    log.note(format!("GUI: opened USB, speed {}", r.speed)); Box::new(s) as Box<dyn Transport + Send> }).map_err(|e| format!("{e:?}")),
            };
            match t {
                Ok(t) => {
                    let mut s = Scanner::new(EdbClient::with(t, Policy::read_only(), log.clone()));
                    let res = handshake::run(&mut s, &ProbeOptions { listen_ms: 1000, allow_hw: false, prescan: false }, &mut |r| {
                        log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title)); });
                    let ok = res.iter().any(|r| r.id == "S6" && r.outcome == handshake::Outcome::Ok);
                    let summary = res.iter().map(|r| format!("{}:{}", r.id, r.outcome.tag())).collect::<Vec<_>>().join(" ");
                    *dev.lock().unwrap() = Some(s);
                    let _ = tx.send(if ok { Msg::Connected(format!("Connected ({summary})")) } else { Msg::ConnectFailed(format!("Opened, but status query failed ({summary}); see log")) });
                }
                Err(e) => { let _ = tx.send(Msg::ConnectFailed(e)); }
            }
            let _ = tx.send(Msg::Busy(false));
            ctx.request_repaint();
        });
    }

    fn scan(&mut self, ctx: &egui::Context) {
        self.cfg.out_dir = PathBuf::from(self.out_dir_text.trim());
        let cfg = self.cfg.clone();
        let allow = self.allow_hw || self.backend == Backend::Mock;
        let (tx, dev, cancel, ctx, log) = (self.tx.clone(), self.dev.clone(), self.cancel.clone(), ctx.clone(), self.log.clone());
        cancel.store(false, Ordering::Relaxed);
        self.thumbs.clear(); self.saved.clear();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Busy(true));
            let mut g = dev.lock().unwrap();
            match g.as_mut() {
                None => { let _ = tx.send(Msg::Ev(Event::Failed("Not connected".into()))); }
                Some(s) => {
                    s.c.policy.allow_hw = allow;
                    let ctx2 = ctx.clone();
                    let r = scanflow::quick_scan(s, &cfg, &mut |e| { let _ = tx.send(Msg::Ev(e)); ctx2.request_repaint(); }, &|| cancel.load(Ordering::Relaxed));
                    if let Err(e) = r { log.err(format!("scan stopped: {e:?}")); let _ = tx.send(Msg::Ev(Event::Failed(format!("{e:?}")))); }
                    s.c.policy.allow_hw = false;
                }
            }
            let _ = tx.send(Msg::Busy(false));
            ctx.request_repaint();
        });
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Busy(b) => self.busy = b,
                Msg::Connected(s) => { self.status = s; if self.auto { self.auto = false; self.scan(ctx); } }
                Msg::ConnectFailed(s) => self.status = format!("Connect failed: {s}"),
                Msg::Ev(e) => match e {
                    Event::Step(s) => { self.status = s.clone(); self.lines.push(s); }
                    Event::Warn(s) => { self.lines.push(format!("WARNING: {s}")); }
                    Event::Preview { frame, img } => self.pending_previews.push((frame, img)),
                    Event::Saved { path, .. } => { self.lines.push(format!("saved {}", path.display())); self.saved.push(path); }
                    Event::Done { saved } => { self.status = format!("Done: {saved} frame(s) written to {}", self.cfg.out_dir.display()); self.lines.push(self.status.clone()); }
                    Event::Failed(s) => { self.status = format!("Stopped: {s}"); self.lines.push(self.status.clone()); }
                },
            }
        }
        for (frame, img) in self.pending_previews.drain(..) {
            let px = export::renderer_for(self.cfg.film).render(&img);
            let rgb8 = export::to8(&px);
            let ci = egui::ColorImage::from_rgb([img.w, img.h], &rgb8);
            self.thumbs.push((frame, ctx.load_texture(format!("f{frame}"), ci, egui::TextureOptions::LINEAR)));
        }
    }
}

fn combo<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, v: &mut T, all: &[T], name: fn(T) -> &'static str) {
    egui::ComboBox::from_label(label).selected_text(name(*v)).width(210.0).show_ui(ui, |ui| {
        for &x in all { ui.selectable_value(v, x, name(x)); }
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("SP500 Quick Scan");
                ui.separator();
                ui.label("Backend:");
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.radio_value(&mut self.backend, Backend::Mock, "Simulated (mock)");
                    ui.radio_value(&mut self.backend, Backend::Usb, "SP500 via WinUSB");
                    if ui.button("Connect").clicked() { self.connect(&ctx); }
                });
                if self.backend == Backend::Usb {
                    ui.checkbox(&mut self.allow_hw, "Allow hardware commands (carrier, lamp, scan)");
                }
            });
            ui.label(egui::RichText::new(&self.status).strong());
        });
        egui::Panel::bottom("log").resizable(true).default_size(160.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.show_log, "Show capture log");
                if let Some(p) = self.log.path() { ui.label(format!("log file: {}", p.display())); }
            });
            if self.show_log {
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    for l in self.log.tail(300) { ui.monospace(if l.len() > 220 { format!("{}…", &l[..220]) } else { l }); }
                });
            }
        });
        egui::Panel::left("quick").resizable(false).default_size(330.0).show(ui, |ui| {
            ui.add_space(6.0);
            ui.heading("Quick scan");
            ui.add_enabled_ui(!self.busy, |ui| {
                combo(ui, "Carrier", &mut self.cfg.carrier, &Carrier::ALL, Carrier::label);
                combo(ui, "Film type", &mut self.cfg.film, &FilmType::ALL, FilmType::label);
                combo(ui, "Resolution", &mut self.cfg.resolution, &Resolution::ALL, Resolution::label);
                combo(ui, "Format", &mut self.cfg.format, &Format::ALL, Format::label);
                if self.cfg.format == Format::Jpeg { ui.add(egui::Slider::new(&mut self.cfg.jpeg_quality, 50..=100).text("JPEG quality")); }
                ui.checkbox(&mut self.cfg.also_raw, "Also save raw (16-bit TIFF of scanner codes + JSON)");
                ui.horizontal(|ui| { ui.label("Roll name"); ui.text_edit_singleline(&mut self.cfg.roll); });
                ui.horizontal(|ui| { ui.label("Frames"); ui.add(egui::DragValue::new(&mut self.cfg.frames).range(1..=40)); });
                ui.checkbox(&mut self.cfg.eject_at_end, "Eject film when done");
                ui.label("Output folder");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.out_dir_text).desired_width(220.0));
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_directory(&self.out_dir_text).pick_folder() { self.out_dir_text = p.display().to_string(); }
                    }
                });
                ui.label(egui::RichText::new(format!("Files: {}_<date>_F01.{}", if self.cfg.roll.is_empty() { "roll" } else { &self.cfg.roll }, self.cfg.format.ext())).small());
                ui.add_space(8.0);
                let connected = self.dev.try_lock().map(|g| g.is_some()).unwrap_or(true);
                let can = connected && (self.backend == Backend::Mock || self.allow_hw);
                let b = ui.add_enabled(can, egui::Button::new(egui::RichText::new("  Scan  ").size(22.0)).min_size(egui::vec2(300.0, 44.0)));
                if b.clicked() { self.scan(&ctx); }
                if !connected { ui.label("Connect first."); } else if !can { ui.label("Tick “Allow hardware commands” to scan."); }
            });
            if self.busy && ui.button("Cancel after current frame").clicked() { self.cancel.store(true, Ordering::Relaxed); }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Positive conversion: simple invert/auto-levels [ESTIMATE]. Use “raw” for your own pipeline.").small().weak());
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Frames");
            egui::ScrollArea::vertical().show(ui, |ui| {
                let tw = 200.0;
                let per_row = ((ui.available_width() / (tw + 12.0)).floor() as usize).max(1);
                for row in self.thumbs.chunks(per_row) {
                    ui.horizontal(|ui| {
                        for (f, t) in row {
                            ui.vertical(|ui| {
                                let sz = t.resolution_vec2(); let k = tw / sz.x.max(1.0);
                                ui.image((t.id(), sz * k));
                                ui.label(format!("F{f:02}"));
                            });
                        }
                    });
                }
                if !self.saved.is_empty() {
                    ui.separator();
                    ui.label("Written:");
                    for p in &self.saved { ui.monospace(p.display().to_string()); }
                }
            });
        });
        if self.busy { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
    }
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([1180.0, 760.0]).with_title("SP500 Quick Scan (prototype)"), ..Default::default() };
    let auto = std::env::var_os("SP500_GUI_AUTOSCAN").is_some();
    eframe::run_native("sp500-gui", opts, Box::new(move |cc| {
        let mut app = App::new();
        if auto { app.connect(&cc.egui_ctx); app.auto = true; }
        Ok(Box::new(app))
    }))
}
