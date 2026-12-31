//! `ScannerController`: the one high-level API for a scanner session (0.2.7).
//!
//! Both front ends call it: `sp500-probe` (CLI) and the Tauri desktop bridge. Each public method is
//! one explicit step, and every safety gate lives here, so the CLI and the UI cannot drift apart:
//!
//! | step | method | sends | gate |
//! |---|---|---|---|
//! | connect (S3..S6, optional S5c 0x1077) | [`ScannerController::connect`] | routing, read-only queries; 0x1077 only if `start_app` **and** the stage is LOADER | 0x1077 never at UNKNOWN stage (handshake S5c) |
//! | power on + carrier init + initialize (S7a, S7a2, S7b, S7c, optional S7w) | [`ScannerController::prepare`] | PWRON, 0x3493 (zero version table), 0x3440, INITIALIZE | needs [`Arming::allow_hw`] and `policy.allow_hw` |
//! | read-only watch (S7w) | [`ScannerController::watch`] | nothing | none (read-only) |
//! | whole-roll prescan + reverse fine scan | [`ScannerController::prescan_roll`], [`ScannerController::fine_worker`] | scan ECs | allow_hw; readiness gate incl. carrier link error |
//! | single-frame prescan (S8) | [`ScannerController::probe`] (= `handshake::run` with `prescan`) | 0x3112/0x310c | same |
//! | eject | [`ScannerController::eject`] | FILMEJECT 0x3119 [ESTIMATE payload] | allow_hw, initialized, no link error |
//!
//! POFFCHK (0x3103) is only ever sent by S6, before PWRON. After PWRON the controller refuses a new
//! connect handshake on the same session (`connect` returns a refusal step), and no method sends
//! POFFCHK. Nothing here powers the scanner off.

use crate::capture::CaptureLog;
use crate::edb::Edb;
use crate::handshake::{self, Outcome, ProbeOptions, StepResult};
use crate::nn::Stage;
use crate::safety::Policy;
use crate::scanflow::{Event, QuickScanConfig, Readiness, Scanner, Shared};
use crate::session::EdbClient;
use crate::transport::Transport;
use crate::{ec, ids, Error, Result};

/// What the operator explicitly allowed for this session (the desktop "Safety" switches, the CLI
/// `--allow-hw` / `--start-app` flags). Default: nothing (read-only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Arming {
    /// Allow commands that move or energise hardware (PWRON, carrier power-on, INITIALIZE, scans, eject).
    pub allow_hw: bool,
    /// Allow 0x1077 (start the application firmware) when the scanner is in its LOADER stage.
    pub start_app: bool,
}

/// Where the session is. Steps refuse to run out of order (e.g. prepare before connect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Link open, connect handshake not run yet.
    Open,
    /// Connect ran; the application (gmb_main 0x3201) did not answer S6 (loader stage, unknown stage, or S6 failed).
    NotReady,
    /// S6 answered: application running, nothing that moves hardware sent yet.
    Connected,
    /// PWRON was sent (successfully or not). From here on POFFCHK is never sent.
    Powered,
    /// INITIALIZE answered status 0.
    Initialized,
}

/// Options for the unified production startup sequence ([`ScannerController::startup`]).
#[derive(Debug, Clone)]
pub struct StartupOptions {
    /// Scan settings (carrier feed lengths, S2 mode, etc.).
    pub scan: QuickScanConfig,
    /// Run white calibration (`SCANNERCORRECT 0x311a`, mode 1) at startup when the carrier has no film.
    pub calibrate: bool,
    /// Automatically boot application firmware (`0x1077`) if the scanner is in its Loader stage.
    pub auto_start_app: bool,
    /// Passive route-announcement listen time in ms (default 1500 ms).
    pub listen_ms: u32,
}

impl Default for StartupOptions {
    fn default() -> Self {
        Self {
            scan: QuickScanConfig::default(),
            calibrate: false,
            auto_start_app: true,
            listen_ms: 1500,
        }
    }
}

/// Result of [`ScannerController::startup`].
#[derive(Debug, Clone)]
pub struct StartupReport {
    pub steps: Vec<StepResult>,
    pub stage: Stage,
    /// True if `0x1077` was sent to boot application firmware and USB dropped to re-enumerate.
    pub needs_reconnect: bool,
    /// True once the scanner is powered, initialized (or seamlessly resumed), and ready for roll setup.
    pub initialized: bool,
    /// True when the scanner was ALREADY powered & initialized before this app started (e.g. app was
    /// accidentally closed and restarted) and we resumed directly without re-running PWRON/INITIALIZE.
    pub resumed: bool,
    /// True if startup white calibration (`SCANNERCORRECT 0x311a`) completed cleanly.
    pub calibrated: bool,
    /// True if the scanner reported calibration level >= 2 (calibration recommended).
    pub calib_requested: bool,
    pub readiness: Option<Readiness>,
    pub ready_for_prescan: bool,
    pub summary: String,
}

/// Result of [`ScannerController::connect`].
#[derive(Debug, Clone)]
pub struct ConnectReport {
    pub steps: Vec<StepResult>,
    pub stage: Stage,
    /// S6 answered: the application is running.
    pub ready: bool,
    /// S5c started the application and the USB link dropped (S5c PARTIAL): the caller must reopen the
    /// device and call [`ScannerController::adopt_reconnected`] (CLI and desktop both do this).
    pub needs_reconnect: bool,
}

/// Result of [`ScannerController::prepare`] (S7 without S8).
#[derive(Debug, Clone)]
pub struct PrepareReport {
    pub steps: Vec<StepResult>,
    /// INITIALIZE answered status 0.
    pub initialized: bool,
    /// S7c readiness (None if S7c did not run).
    pub readiness: Option<Readiness>,
    /// Readiness allows a prescan (ready carrier or film; never with a carrier link error).
    pub ready_for_prescan: bool,
}

impl PrepareReport {
    pub fn step(&self, id: &str) -> Option<&StepResult> { self.steps.iter().find(|r| r.id == id) }
}

pub struct ScannerController<T: Transport> {
    pub scanner: Scanner<T>,
    pub arming: Arming,
    pub phase: Phase,
    pub stage: Stage,
    /// Steps of the last connect / probe run (for UIs that show the handshake).
    pub last_steps: Vec<StepResult>,
    pub readiness: Option<Readiness>,
    /// Where the per-roll flow is (0.2.10): prepare -> configure -> INSERT FILM -> film detected ->
    /// intake prescan -> reverse-order fine scans -> eject.
    pub roll_stage: RollStage,
    /// Film was reported (0xb11e/0xb11f, or film bits in the carrier block) before the insert slot was
    /// opened. The original Fujifilm order has no film before "insert film", so the roll is refused.
    pub film_before_insert: bool,
    /// Settings recorded by `configure` (host-side: export format, resolution, film type ...).
    pub roll_cfg: Option<QuickScanConfig>,
    /// Operator confirmation that the film is in (CLI: Enter; desktop: `confirm_film_loaded`). 0.2.12.
    pub film_confirm: std::sync::Arc<FilmConfirm>,
    /// True when `startup()` resumed an already-powered/initialized scanner from an earlier session.
    pub resumed_session: bool,
    /// Currently active physical 135 scanning mask (`Full135` or `Half135`).
    pub active_mask: crate::payload::ScanMask,
    /// Currently active firmware film mode (`ColorNeg = 1`, `ColorPos = 2`, `BwNeg = 3`).
    pub active_film: crate::scanflow::FilmType,
    /// Last synced `CY_AFC_FEED (0x3440)` `(full, half)` feed lengths in `0.01 mm`.
    pub active_afc_feed: (u16, u16),
    /// Last synced `WRT_MODE (0x3130 +0x08)` `FrmDtc135` flag (`false` = auto, `true` = fixed pitch).
    pub active_fixed_feed: bool,
    /// True after `WRT_MODE (0x3130)` has been sent post-`INITIALIZE` with a non-zero `film_mode` (`1..=3`).
    pub film_mode_synced: bool,
    /// Latched when a film jam / carrier removal / recovery fault is observed; cleared only after
    /// `reidentify_carrier` confirms the carrier was removed (if jammed), reinstalled empty, synced, and ready.
    pub carrier_recovery_required: bool,
}

/// Shared flag the operator sets when the film is in but the scanner has not reported it. 0.2.12.
/// Set from outside the controller while `await_film_insert` is waiting (it is not behind the controller).
#[derive(Debug, Default)]
pub struct FilmConfirm {
    confirmed: std::sync::atomic::AtomicBool,
    waiting: std::sync::atomic::AtomicBool,
    cancelled: std::sync::atomic::AtomicBool,
}
impl FilmConfirm {
    /// Operator: the film is inserted. Returns true if a film wait was in progress (the flag is kept either way
    /// only while waiting).
    pub fn confirm(&self) -> bool {
        use std::sync::atomic::Ordering::*;
        let w = self.waiting.load(SeqCst);
        if w { self.confirmed.store(true, SeqCst); }
        w
    }
    /// Cancel an active indefinite film wait.
    pub fn cancel(&self) {
        use std::sync::atomic::Ordering::*;
        self.cancelled.store(true, SeqCst);
    }
    pub fn reset_cancel(&self) {
        self.cancelled.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool { self.cancelled.load(std::sync::atomic::Ordering::SeqCst) }
    pub fn is_waiting(&self) -> bool { self.waiting.load(std::sync::atomic::Ordering::SeqCst) }
    fn take(&self) -> bool { self.confirmed.swap(false, std::sync::atomic::Ordering::SeqCst) }
}

/// Stages of the per-roll flow (0.2.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollStage { Idle, Configured, WaitingForFilm, FilmIn, IntakePrescanned }

/// Result of [`ScannerController::configure`].
#[derive(Debug, Clone)]
pub struct ConfigureReport {
    /// Settings as they will be used for this roll.
    pub settings: Vec<String>,
    /// What was sent to the scanner for these settings (nothing, see `configure`).
    pub sent: Vec<String>,
    /// Film already reported before the insert slot (the roll will be refused).
    pub film_before_insert: bool,
}

/// Result of [`ScannerController::await_film_insert`].
#[derive(Debug, Clone)]
pub struct FilmInsertReport {
    /// What reported the film ("IND_FILM_135", "carrier block film status 1", ...).
    pub detected_by: String,
    /// Milliseconds from the start of the wait.
    pub after_ms: u64,
}

fn skipped(id: &'static str, title: &'static str, why: String) -> StepResult {
    StepResult { id, title, confidence: "n/a", outcome: Outcome::Skipped, detail: why }
}

impl<T: Transport> ScannerController<T> {
    pub fn new(scanner: Scanner<T>, arming: Arming) -> Self {
        Self { scanner, arming, phase: Phase::Open, stage: Stage::Unknown, last_steps: vec![], readiness: None, roll_stage: RollStage::Idle,
               film_before_insert: false, roll_cfg: None, film_confirm: std::sync::Arc::new(Default::default()), resumed_session: false,
               active_mask: crate::payload::ScanMask::Full135,
               active_film: crate::scanflow::FilmType::ColorNeg,
               active_afc_feed: (3810, 1940),
               active_fixed_feed: false,
               film_mode_synced: false,
               carrier_recovery_required: false }
    }
    pub fn from_transport(t: T, policy: Policy, log: CaptureLog, arming: Arming) -> Self {
        Self::new(Scanner::new(EdbClient::with(t, policy, log)), arming)
    }
    pub fn log(&self) -> &CaptureLog { &self.scanner.c.log }
    pub fn powered(&self) -> bool { matches!(self.phase, Phase::Powered | Phase::Initialized) }

    /// The session policy that matches the arming: hardware commands only when armed.
    fn hw_policy(&self) -> bool { self.arming.allow_hw && self.scanner.c.policy.allow_hw }

    /// S3..S6 (read-only), plus S5c 0x1077 only if `start_app` is armed and the stage is LOADER.
    /// Never sends PWRON. Refused (nothing sent) once PWRON was sent on this session, because S6 is
    /// POFFCHK.
    pub fn connect(&mut self, o: &ProbeOptions, on_step: &mut dyn FnMut(&StepResult)) -> ConnectReport {
        if self.powered() {
            let r = skipped("S3", "connect", "not run: the scanner was already powered on (PWRON) in this session; POFFCHK (S6) is never sent after PWRON. Disconnect and power-cycle the scanner instead.".into());
            self.log().note(format!("CONTROLLER connect refused: {}", r.detail));
            on_step(&r);
            return ConnectReport { steps: vec![r], stage: self.stage, ready: false, needs_reconnect: false };
        }
        let mut o = o.clone();
        o.allow_hw = false;
        o.prescan = false;
        o.start_app = o.start_app && self.arming.start_app;
        self.log().note(format!("CONTROLLER connect (start_app armed: {})", o.start_app));
        let steps = handshake::run(&mut self.scanner, &o, on_step);
        let stage = self.scanner.c.evidence().stage();
        let ready = steps.iter().any(|r| r.id == "S6" && r.outcome == Outcome::Ok);
        let needs_reconnect = steps.iter().any(|r| r.id == "S5c" && r.outcome == Outcome::Partial);
        self.stage = stage;
        self.phase = if ready { Phase::Connected } else { Phase::NotReady };
        self.last_steps = steps.clone();
        ConnectReport { steps, stage, ready, needs_reconnect }
    }

    /// After the USB re-enumeration that follows 0x1077: continue on the new link with the same
    /// session state (the new link starts in [`Phase::Open`]).
    pub fn adopt_reconnected(&mut self, mut fresh: ScannerController<T>) {
        fresh.arming = self.arming;
        *self = fresh;
    }

    /// After a reconnect, S5c of the first run is confirmed OK when the application is up
    /// (same rule as the 0.2.2+ CLI) [DATA 0.2.2].
    pub fn confirm_start_app(first: &mut [StepResult], second: &[StepResult], gmb_seen: bool) -> bool {
        let app_after = second.iter().any(|r| r.id == "S5" && r.outcome == Outcome::Ok) || gmb_seen;
        if app_after {
            for r in first.iter_mut().filter(|r| r.id == "S5c" && r.outcome == Outcome::Partial) {
                r.outcome = Outcome::Ok;
                r.detail += "\n-> confirmed after reconnect: the application announced gmb_main 0x3201";
            }
        }
        app_after
    }

    /// S7 without S8: PWRON -> S7a2 carrier power-on (0x3493 zero table, 0x3440) -> INITIALIZE (UPLOAD
    /// serviced) -> S7c readiness -> optional read-only S7w watch (`watch_ms`). This is exactly
    /// `probe --allow-hw [--watch N]`. Needs `allow_hw` armed; otherwise the steps are reported SKIPPED
    /// and nothing that moves hardware is sent.
    pub fn prepare(&mut self, o: &ProbeOptions, on_step: &mut dyn FnMut(&StepResult)) -> PrepareReport {
        let mut out = vec![];
        if !matches!(self.phase, Phase::Connected) {
            let why = match self.phase {
                Phase::Powered | Phase::Initialized => "not sent: the scanner is already powered on in this session",
                _ => "not sent: connect first (S6 must have answered)",
            };
            let r = skipped("S7", "PWRON + carrier power-on + INITIALIZE", why.into());
            on_step(&r); out.push(r);
            return PrepareReport { steps: out, initialized: false, readiness: None, ready_for_prescan: false };
        }
        if !self.arming.allow_hw {
            let r = skipped("S7", "PWRON + carrier power-on + INITIALIZE (moves carrier, lamp/LED)", "not sent: hardware commands are not armed (CLI --allow-hw / desktop \"Allow hardware commands\")".into());
            on_step(&r); out.push(r);
            if o.watch_ms > 0 { out.push(self.watch_step(o.watch_ms, on_step)); }
            return PrepareReport { steps: out, initialized: false, readiness: None, ready_for_prescan: false };
        }
        let mut o = o.clone();
        o.allow_hw = true;
        o.prescan = false;
        self.scanner.c.policy.allow_hw = true;
        self.phase = Phase::Powered; // PWRON may reach the scanner even if the reply is lost
        self.log().note("CONTROLLER prepare: PWRON + carrier power-on + INITIALIZE (allow_hw armed)");
        let steps = handshake::run_s7(&mut self.scanner, &o, on_step);
        let initialized = steps.iter().any(|r| r.id == "S7b" && r.outcome == Outcome::Ok);
        if initialized {
            self.phase = Phase::Initialized;
            self.film_mode_synced = false;
        }
        let readiness = if steps.iter().any(|r| r.id == "S7c") { self.readiness_now() } else { None };
        let ready_for_prescan = readiness.as_ref().map_or(false, |r| r.ready_for_prescan())
            || (o.scan.prescan_force && readiness.as_ref().map_or(false, |r| !r.carrier_link_error));
        self.readiness = readiness.clone();
        PrepareReport { steps, initialized, readiness, ready_for_prescan }
    }

    /// Unified production SP500 startup (0.3.2): replaces legacy multi-step bring-up probing with one
    /// deterministic sequence built from verified SP500 protocol behavior:
    /// 1. Link & route setup (`0x9021` `{0x3101, 0x1021}`, `0x9020` resolve `0x3201`).
    /// 2. If in Loader stage and `auto_start_app` is enabled, boots application firmware (`0x1077`).
    /// 3. Queries `RUNNINGLOG 0x3104` (read-only, never sends `POFFCHK`):
    ///    - `status == 0` -> scanner is ALREADY initialized (e.g. after accidental app close): resumes
    ///      immediately without re-running PWRON or INITIALIZE!
    ///    - `status == 1` -> fresh boot: runs `PWRON` -> `0x3493`/`0x3440` carrier init -> `INITIALIZE`
    ///      (servicing `0x3128` Unit ID upload) -> `0xb38a` -> readiness check.
    ///      (If `PWRON` itself returns `status 1` + `0xb129 0x3201`, treats as interrupted-roll resume.)
    /// 4. If `opts.calibrate` is true and no film is loaded (and no carrier link error), runs
    ///    `SCANNERCORRECT 0x311a` (mode 1) white calibration.
    pub fn startup(
        &mut self,
        opts: &StartupOptions,
        on_step: &mut dyn FnMut(&StepResult),
    ) -> StartupReport {
        let mut steps: Vec<StepResult> = Vec::new();
        fn push_step(on_step: &mut dyn FnMut(&StepResult), steps: &mut Vec<StepResult>, r: StepResult) {
            on_step(&r);
            steps.push(r);
        }
        let (me, gmb, ldr) = (ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN, ids::oid::LOADER_LOAD);

        // 1. Link & Route Setup
        self.log().note("STARTUP 1/4: link & route setup");
        let _ = self.scanner.c.listen(opts.listen_ms.min(3000));
        if let Err(e) = self
            .scanner
            .c
            .notify_route(me)
            .and_then(|_| self.scanner.c.notify_route(crate::nn::pc::RTCSRV))
            .and_then(|_| self.scanner.c.listen(600))
        {
            let r = StepResult {
                id: "LINK",
                title: "USB link & route setup",
                confidence: "verified",
                outcome: Outcome::Failed,
                detail: format!("{e:?}"),
            };
            push_step(on_step, &mut steps, r);
            return StartupReport {
                steps,
                stage: Stage::Unknown,
                needs_reconnect: false,
                initialized: false,
                resumed: false,
                calibrated: false,
                calib_requested: false,
                readiness: None,
                ready_for_prescan: false,
                summary: format!("USB link failed: {e:?}"),
            };
        }

        let mut st = self.scanner.c.evidence().stage();
        if st != Stage::Application {
            let _ = self
                .scanner
                .c
                .resolve_routes(&[0xffff])
                .and_then(|_| self.scanner.c.resolve_route(ldr))
                .and_then(|_| self.scanner.c.resolve_route(gmb))
                .and_then(|_| self.scanner.c.listen(2000));
            st = self.scanner.c.evidence().stage();
        }
        if st != Stage::Application {
            let _ = self.scanner.c.loader_probe(4000);
            st = self.scanner.c.evidence().stage();
        }

        push_step(
            on_step,
            &mut steps,
            StepResult {
                id: "LINK",
                title: "USB link & firmware stage",
                confidence: "verified",
                outcome: if st == Stage::Unknown { Outcome::Failed } else { Outcome::Ok },
                detail: format!("Stage: {:?}", st),
            },
        );

        // 2. Auto-boot application firmware if in Loader stage
        if st == Stage::Loader {
            if !opts.auto_start_app || !self.arming.start_app {
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "BOOT",
                        title: "Start scanner application (0x1077)",
                        confidence: "verified",
                        outcome: Outcome::Skipped,
                        detail: "Scanner is in Loader stage; enable auto_start_app / start_app to boot.".into(),
                    },
                );
                self.stage = st;
                self.phase = Phase::NotReady;
                return StartupReport {
                    steps,
                    stage: st,
                    needs_reconnect: false,
                    initialized: false,
                    resumed: false,
                    calibrated: false,
                    calib_requested: false,
                    readiness: None,
                    ready_for_prescan: false,
                    summary: "Scanner is in Loader stage (application firmware not started).".into(),
                };
            }
            self.log().note("STARTUP 2/4: booting application firmware (0x1077 -> 0x3031)");
            self.scanner.c.policy.allow_boot = true;
            match self.scanner.c.start_application(6000) {
                Ok(_) => {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
                    while !self.scanner.c.remote_oids.contains(&gmb) && std::time::Instant::now() < deadline {
                        if self.scanner.c.listen(400).is_err() {
                            break;
                        }
                        if !self.scanner.c.remote_oids.contains(&gmb) {
                            let _ = self.scanner.c.resolve_route(gmb);
                        }
                    }
                    if self.scanner.c.remote_oids.contains(&gmb) {
                        st = Stage::Application;
                        push_step(
                            on_step,
                            &mut steps,
                            StepResult {
                                id: "BOOT",
                                title: "Start scanner application (0x1077)",
                                confidence: "verified",
                                outcome: Outcome::Ok,
                                detail: "Application firmware running (gmb_main 0x3201 online)".into(),
                            },
                        );
                    } else {
                        push_step(
                            on_step,
                            &mut steps,
                            StepResult {
                                id: "BOOT",
                                title: "Start scanner application (0x1077)",
                                confidence: "verified",
                                outcome: Outcome::Partial,
                                detail: "USB re-enumerating into Application firmware — reconnecting…".into(),
                            },
                        );
                        self.stage = Stage::Loader;
                        self.phase = Phase::NotReady;
                        return StartupReport {
                            steps,
                            stage: Stage::Loader,
                            needs_reconnect: true,
                            initialized: false,
                            resumed: false,
                            calibrated: false,
                            calib_requested: false,
                            readiness: None,
                            ready_for_prescan: false,
                            summary: "Booting scanner application — reconnecting over USB…".into(),
                        };
                    }
                }
                Err(e) => {
                    push_step(
                        on_step,
                        &mut steps,
                        StepResult {
                            id: "BOOT",
                            title: "Start scanner application (0x1077)",
                            confidence: "verified",
                            outcome: Outcome::Failed,
                            detail: format!("{e:?}"),
                        },
                    );
                    self.stage = st;
                    self.phase = Phase::NotReady;
                    return StartupReport {
                        steps,
                        stage: st,
                        needs_reconnect: false,
                        initialized: false,
                        resumed: false,
                        calibrated: false,
                        calib_requested: false,
                        readiness: None,
                        ready_for_prescan: false,
                        summary: format!("Failed to start scanner application: {e:?}"),
                    };
                }
            }
        }

        if st != Stage::Application {
            self.stage = st;
            self.phase = Phase::NotReady;
            return StartupReport {
                steps,
                stage: st,
                needs_reconnect: false,
                initialized: false,
                resumed: false,
                calibrated: false,
                calib_requested: false,
                readiness: None,
                ready_for_prescan: false,
                summary: "Scanner did not announce Application firmware (try power-cycling the SP500).".into(),
            };
        }

        self.stage = Stage::Application;
        self.phase = Phase::Connected;

        // 3. Query RUNNINGLOG 0x3104 (read-only) to distinguish cold boot (status 1) vs already initialized (status 0).
        // When restarting the host app while the SP500 stayed powered on, the first RUNNINGLOG can time out
        // while the scanner's USB gateway / nn router resynchronizes from the dropped session; re-announce
        // host routes and retry once automatically.
        self.log().note("STARTUP 3/4: checking live scanner state (RUNNINGLOG 0x3104)");
        let to1 = self.scanner.c.link.msg_timeout_ms.clamp(200, 4500);
        let to2 = self.scanner.c.link.msg_timeout_ms.saturating_add(1000).clamp(250, 6000);
        let mut runlog_res = None;
        let mut runlog_err = None;
        for attempt in 0..2 {
            if attempt == 1 {
                self.log().warn(
                    "STARTUP 3/4: RUNNINGLOG 0x3104 timed out on attempt 1 (stale session on powered SP500); re-announcing routes and retrying once",
                );
                let _ = self.scanner.c.listen(250);
                if let Some(i) = self.scanner.c.inbox.iter().position(|e| e.ec == crate::edb::response_ec(ec::RUNNINGLOG)) {
                    runlog_res = Some(self.scanner.c.inbox.remove(i).unwrap());
                    break;
                }
                let _ = self.scanner.c.notify_route(me);
                let _ = self.scanner.c.notify_route(crate::nn::pc::RTCSRV);
                let _ = self.scanner.c.resolve_route(gmb);
                let _ = self.scanner.c.listen(350);
                if let Some(i) = self.scanner.c.inbox.iter().position(|e| e.ec == crate::edb::response_ec(ec::RUNNINGLOG)) {
                    runlog_res = Some(self.scanner.c.inbox.remove(i).unwrap());
                    break;
                }
            }
            let runlog_p = crate::payload::Builder::new(me, gmb).finish();
            let timeout_ms = if attempt == 0 { to1 } else { to2 };
            match self.scanner.c.request_timeout(gmb, ec::RUNNINGLOG, runlog_p, timeout_ms) {
                Ok(resp) => {
                    runlog_res = Some(resp);
                    break;
                }
                Err(e @ (Error::Timeout | Error::Undeliverable { .. })) if attempt == 0 => {
                    runlog_err = Some(e);
                }
                Err(e) => {
                    runlog_err = Some(e);
                    break;
                }
            }
        }
        let runlog_status = match runlog_res {
            Some(resp) => {
                let st_val = crate::status::RespHead::decode(&resp.payload).map(|h| h.status);
                let _ = self.scanner.c.listen(400);
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "STATE",
                        title: "Check scanner state (RUNNINGLOG 0x3104)",
                        confidence: "verified",
                        outcome: Outcome::Ok,
                        detail: match st_val {
                            Some(0) => "Scanner is ALREADY powered on & initialized — resuming active session.".into(),
                            Some(1) => "Scanner freshly booted (standby) — running full power-on & initialization.".into(),
                            other => format!("RUNNINGLOG status {other:?}"),
                        },
                    },
                );
                st_val
            }
            None => {
                let e = runlog_err.unwrap_or(Error::Timeout);
                self.log().err(format!(
                    "STARTUP 3/4: RUNNINGLOG 0x3104 failed after 2 attempts: {e:?} (inbox={}, state_history={})",
                    self.scanner.c.inbox.len(),
                    self.scanner.c.state_history.len()
                ));
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "STATE",
                        title: "Check scanner state (RUNNINGLOG 0x3104)",
                        confidence: "verified",
                        outcome: Outcome::Failed,
                        detail: format!("{e:?}"),
                    },
                );
                return StartupReport {
                    steps,
                    stage: st,
                    needs_reconnect: false,
                    initialized: false,
                    resumed: false,
                    calibrated: false,
                    calib_requested: false,
                    readiness: None,
                    ready_for_prescan: false,
                    summary: format!("Scanner state query failed: {e:?}"),
                };
            }
        };

        let mut resumed = false;
        let mut initialized = false;

        if runlog_status == Some(0) {
            // Seamless session resume: scanner is already powered on and initialized!
            resumed = true;
            initialized = true;
            self.resumed_session = true;
            self.phase = Phase::Initialized;
            self.roll_stage = RollStage::Idle;
            self.log().note("STARTUP RESUME: RUNNINGLOG status 0 -> scanner already initialized; skipping PWRON & INITIALIZE");
            let _ = self.scanner.settle(500);
            if self.scanner.latest_carrier().is_none() && self.arming.allow_hw {
                self.scanner.c.policy.allow_hw = true;
                let _ = self.scanner.query_carrier_status();
            }
            push_step(
                on_step,
                &mut steps,
                StepResult {
                    id: "INIT",
                    title: "Resume existing scanner session",
                    confidence: "verified",
                    outcome: Outcome::Ok,
                    detail: "Scanner remained powered and initialized from an earlier session; continued without power-cycling.".into(),
                },
            );
        } else {
            // Cold start: requires allow_hw armed
            if !self.arming.allow_hw {
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "INIT",
                        title: "Power on & initialize scanner",
                        confidence: "verified",
                        outcome: Outcome::Skipped,
                        detail: "Hardware commands not armed (allow_hw = false).".into(),
                    },
                );
                return StartupReport {
                    steps,
                    stage: st,
                    needs_reconnect: false,
                    initialized: false,
                    resumed: false,
                    calibrated: false,
                    calib_requested: false,
                    readiness: self.readiness_now(),
                    ready_for_prescan: false,
                    summary: "Connected in read-only mode (arm hardware commands to initialize).".into(),
                };
            }

            let po = ProbeOptions {
                allow_hw: true,
                prescan: false,
                start_app: opts.auto_start_app,
                scan: opts.scan.clone(),
                watch_ms: 0,
                ..Default::default()
            };
            let prep = self.prepare(&po, &mut |r| {
                on_step(r);
                steps.push(r.clone());
            });
            if prep.initialized {
                initialized = true;
                self.active_afc_feed = (
                    opts.scan.afc_feed.0.clamp(3600, 4000),
                    opts.scan.afc_feed.1.clamp(1900, 2000),
                );
                self.active_fixed_feed = opts.scan.fixed_feed_mode;
            } else {
                // Fallback crash-resume check: if PWRON failed with status 1 + 0xb129 0x3201 ("not handled in
                // current state"), the scanner was already powered/active (e.g. interrupted mid-roll).
                let pwron_not_handled = prep.steps.iter().any(|r| r.id == "S7a" && r.outcome == Outcome::Failed)
                    && self.scanner.c.state_history.iter().rev().take(8).any(|e| {
                        e.ec == ec::IND_MSG_DISPLAY
                            && crate::status::MsgDisplay::decode(&e.payload).map_or(false, |m| m.msg == 0x3201)
                    });
                if pwron_not_handled {
                    resumed = true;
                    initialized = true;
                    self.resumed_session = true;
                    self.phase = Phase::Initialized;
                    self.roll_stage = RollStage::Idle;
                    self.log().note("STARTUP RESUME (fallback): PWRON returned 0x3201 (already powered/active) -> resuming session");
                    self.scanner.c.policy.allow_hw = true;
                    self.log().note("STARTUP RESUME (fallback): sending FILMEJECT 0x3119 to reset stuck gmb state (m0_3/m0_4 -> m0_2) and refresh carrier status");
                    let _ = self.scanner.eject();
                    let _ = self.scanner.settle(500);
                    if self.scanner.latest_carrier().is_none() {
                        let _ = self.scanner.query_carrier_status();
                    }
                    push_step(
                        on_step,
                        &mut steps,
                        StepResult {
                            id: "INIT",
                            title: "Resume interrupted scanner session",
                            confidence: "verified",
                            outcome: Outcome::Ok,
                            detail: "Scanner was already active from an interrupted session; resumed cleanly (eject film if a strip is still inside).".into(),
                        },
                    );
                }
            }
        }

        let rd = self.readiness_now();
        self.readiness = rd.clone();
        let link_err = rd.as_ref().map_or(false, |r| r.carrier_link_error);
        let calib_requested = self.scanner.calib_requested
            || rd.as_ref().and_then(|r| r.calibration).map_or(false, |c| c.requested());

        // 4. Sync carrier feed pitch (0x3440, AFC only), mask/film/feed mode (0x3130), & optional startup White Calibration (0x311a)
        let mut calibrated = false;
        let is_mfc = self.scanner.is_mfc();
        let mfc_carrier = self.scanner.latest_carrier().filter(|c| c.is_mfc());
        let eff_mask = if is_mfc {
            mfc_carrier.and_then(|c| c.mfc_scan_mask()).unwrap_or(opts.scan.mask)
        } else {
            opts.scan.mask
        };
        let film_mode = opts.scan.film.wire_mode();
        let target_feed = (
            opts.scan.afc_feed.0.clamp(3600, 4000),
            opts.scan.afc_feed.1.clamp(1900, 2000),
        );
        let target_fixed_feed = if is_mfc || eff_mask.is_xpan() {
            false
        } else {
            opts.scan.fixed_feed_mode
        };
        if initialized && !link_err && self.arming.allow_hw {
            if !is_mfc && self.film_present_now().is_none() && (resumed || self.active_afc_feed != target_feed) {
                self.scanner.c.policy.allow_hw = true;
                let _ = self.scanner.set_afc_feed(target_feed.0, target_feed.1);
                self.active_afc_feed = target_feed;
            }
            // Always send WRT_MODE (0x3130) with the active film_mode (1=ColorNeg, 2=ColorPos, 3=BwNeg)
            // immediately after INITIALIZE / resume so CYA25 latches FlmKnd before LOD_FLM [DATA vmware.log L3613].
            self.scanner.c.policy.allow_hw = true;
            match self.scanner.wrt_mode_for_mask_and_feed(
                eff_mask,
                film_mode,
                target_fixed_feed,
            ) {
                Ok(_) => {
                    self.active_mask = eff_mask;
                    self.active_film = opts.scan.film;
                    self.active_fixed_feed = target_fixed_feed;
                    self.film_mode_synced = true;
                }
                Err(e) => {
                    self.log().note(format!(
                        "STARTUP: WRT_MODE 0x3130 film_mode={film_mode} warning: {e:?} (will retry before roll start)"
                    ));
                }
            }
            if is_mfc {
                let _ = self.scanner.sk_notice_mask(eff_mask);
            } else if self.film_present_now().is_none() {
                if resumed || eff_mask != crate::payload::ScanMask::Full135 {
                    let _ = self.scanner.sk_notice_mask(eff_mask);
                }
            } else if resumed {
                // Film is already in the carrier on resume: record the active mask without firing 0xb38a mid-intake.
                self.scanner.last_notified_mask = Some(eff_mask);
            }
        }
        if initialized && opts.calibrate {
            if link_err {
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "CALIB",
                        title: "White calibration (SCANNERCORRECT 0x311a)",
                        confidence: "verified",
                        outcome: Outcome::Skipped,
                        detail: "Skipped: carrier link error (0x14b4) active.".into(),
                    },
                );
            } else if is_mfc && !mfc_carrier.map_or(false, |c| c.mfc_calib_ready()) {
                let mask_desc = mfc_carrier.map(|c| c.mfc_mask_name()).unwrap_or("film holder");
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "CALIB",
                        title: "White calibration (SCANNERCORRECT 0x311a)",
                        confidence: "verified",
                        outcome: Outcome::Skipped,
                        detail: format!(
                            "Skipped: MFC-10AR film holder is installed ({mask_desc}). Remove the holder (or insert the calibration plate) and click Calibrate when ready."
                        ),
                    },
                );
            } else if let Some(film) = self.film_present_now() {
                push_step(
                    on_step,
                    &mut steps,
                    StepResult {
                        id: "CALIB",
                        title: "White calibration (SCANNERCORRECT 0x311a)",
                        confidence: "verified",
                        outcome: Outcome::Skipped,
                        detail: format!("Skipped: film detected in carrier ({film}). Eject film first to calibrate."),
                    },
                );
            } else if self.arming.allow_hw {
                let ck = if is_mfc { 2 } else { 1 };
                let mode = eff_mask.calibrate_mode_for_carrier(ck);
                self.log().note(format!(
                    "STARTUP 4/4: running white calibration (SCANNERCORRECT 0x311a mode {mode} for mask {})",
                    eff_mask.code()
                ));
                self.scanner.c.policy.allow_hw = true;
                match self.calibrate_for_mask(eff_mask) {
                    Ok(_) => {
                        calibrated = true;
                        let _ = self.scanner.wrt_mode_for_mask_and_feed(
                            eff_mask,
                            film_mode,
                            target_fixed_feed,
                        );
                        self.active_film = opts.scan.film;
                        self.active_fixed_feed = target_fixed_feed;
                        push_step(
                            on_step,
                            &mut steps,
                            StepResult {
                                id: "CALIB",
                                title: "White calibration (SCANNERCORRECT 0x311a)",
                                confidence: "verified",
                                outcome: Outcome::Ok,
                                detail: format!("White calibration completed cleanly for {}.", eff_mask.label()),
                            },
                        );
                    }
                    Err(e) => {
                        push_step(
                            on_step,
                            &mut steps,
                            StepResult {
                                id: "CALIB",
                                title: "White calibration (SCANNERCORRECT 0x311a)",
                                confidence: "verified",
                                outcome: Outcome::Failed,
                                detail: format!("Calibration failed: {e:?}"),
                            },
                        );
                    }
                }
            }
        }

        let ready_for_prescan = initialized && !link_err && (resumed || rd.as_ref().map_or(false, |r| r.ready_for_prescan()));
        let summary = if !initialized {
            "Initialization did not complete — check scanner power and USB connection.".into()
        } else if link_err {
            "Carrier link error (0x14b4) — remove and firmly re-seat the film carrier.".into()
        } else if resumed && calibrated {
            "Session resumed & white calibration completed — ready to scan.".into()
        } else if resumed {
            "Session resumed from already-initialized SP500 — ready to scan.".into()
        } else if calibrated {
            "SP500 initialized & white calibration completed — ready to scan.".into()
        } else {
            "SP500 initialized & carrier ready — configure your roll to begin.".into()
        };

        self.last_steps = steps.clone();
        StartupReport {
            steps,
            stage: self.stage,
            needs_reconnect: false,
            initialized,
            resumed,
            calibrated,
            calib_requested,
            readiness: rd,
            ready_for_prescan,
            summary,
        }
    }

    /// Run optical white calibration (`SCANNERCORRECT 0x311a`, mode 1 for 135F or mode 3 for 135H)
    /// on an already-initialized scanner (refused if film is in the carrier or a carrier link error is active).
    pub fn calibrate(&mut self) -> Result<Edb> {
        self.calibrate_for_mask(self.active_mask)
    }

    /// Refuse scanning/carrier actions until any film-stuck jam or carrier removal fault is cleared
    /// by removing the carrier tray, extracting stuck film, reinstalling empty, and confirming normal state.
    fn check_carrier_normal(&self, what: &str) -> Result<()> {
        if let Some(rd) = self.readiness_now() {
            if rd.needs_carrier_recovery() {
                let msg = match rd.latest_error() {
                    Some(info) => format!("[{}] {} — {}", info.error_id, info.title, info.action),
                    None => "Carrier recovery required — remove/reinstall the empty film carrier and confirm normal state before starting the next roll.".into(),
                };
                return Err(Error::Refused(format!("{what}: {msg}")));
            }
        }
        if self.carrier_recovery_required {
            return Err(Error::Refused(format!(
                "{what}: Carrier recovery required — remove/reinstall the empty film carrier and confirm normal state before starting the next roll."
            )));
        }
        Ok(())
    }

    /// Run optical white calibration (`SCANNERCORRECT 0x311a`) for a specific [`ScanMask`]
    /// (`mode = 1` for 135F, `mode = 3` for 135H). Checks for `0xb129 0x0fb8` ("Half-frame mask
    /// is not installed in the carrier") if calibration fails [CODE ScanMain 0x442b79].
    pub fn calibrate_for_mask(&mut self, mask: crate::payload::ScanMask) -> Result<Edb> {
        self.require_hw("calibration")?;
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("calibrate: connect and initialize the scanner first".into()));
        }
        self.check_carrier_normal("calibrate")?;
        if self.scanner.latest_carrier().is_none() {
            let _ = self.scanner.query_carrier_status();
        }
        let mut is_mfc = self.scanner.is_mfc();
        let mut ck = if is_mfc { 2 } else { 1 };
        let mut mode = mask.calibrate_mode_for_carrier(ck);
        let inspect_msgs = |hist: &[Edb]| -> (Option<crate::status::ErrorInfo>, bool) {
            let mut actionable: Option<crate::status::ErrorInfo> = None;
            let mut saw_not_handled = false;
            for e in hist {
                if e.ec == ec::IND_MSG_DISPLAY {
                    if let Some(m) = crate::status::MsgDisplay::decode(&e.payload) {
                        if m.msg == 0x3201 {
                            saw_not_handled = true;
                        }
                        if let Some(info) = m.info() {
                            if actionable.is_none() && matches!(
                                info.category,
                                crate::status::ErrorCategory::MaskMismatch
                                    | crate::status::ErrorCategory::Calibration
                                    | crate::status::ErrorCategory::CarrierCoverOrLock
                                    | crate::status::ErrorCategory::CarrierRemoved
                                    | crate::status::ErrorCategory::FilmJam
                            ) {
                                actionable = Some(info);
                            }
                        }
                    }
                }
            }
            (actionable, saw_not_handled)
        };
        let mut before_errs = self.scanner.c.state_history.len();
        self.log().note(format!("CONTROLLER calibrate: SCANNERCORRECT 0x311a mode {mode} (carrier_kind={ck}, mask={})", mask.code()));
        let mut res = self.scanner.scanner_correct_opt(mode, true, self.resumed_session);
        let (mut err_info, saw_3201) = inspect_msgs(&self.scanner.c.state_history[before_errs..]);
        if matches!(res, Err(Error::Device(1)))
            && err_info.is_none()
            && saw_3201
            && self.scanner.active_carrier_fault().is_none()
        {
            self.log().note("CONTROLLER calibrate: SCANNERCORRECT rejected with 0x3201 (gmb stuck in m0_3/m0_4); sending FILMEJECT 0x3119 and retrying once");
            let _ = self.scanner.eject();
            let _ = self.scanner.settle(500);
            if self.scanner.latest_carrier().is_none() {
                let _ = self.scanner.query_carrier_status();
            }
            is_mfc = self.scanner.is_mfc();
            if is_mfc {
                if let Some(c) = self.scanner.latest_carrier() {
                    if !c.mfc_calib_ready() {
                        return Err(Error::Refused(format!(
                            "MFC-10AR calibration refused: {} is installed. Remove the film mask holder (or insert the calibration plate) first.",
                            c.mfc_mask_name()
                        )));
                    }
                }
            }
            ck = if is_mfc { 2 } else { 1 };
            mode = mask.calibrate_mode_for_carrier(ck);
            let target_fixed_feed = if is_mfc || mask.is_xpan() { false } else { self.active_fixed_feed };
            let _ = self.scanner.wrt_mode_for_mask_and_feed(mask, self.active_film.wire_mode(), target_fixed_feed);
            let _ = self.scanner.sk_notice_mask(mask);
            before_errs = self.scanner.c.state_history.len();
            self.log().note(format!("CONTROLLER calibrate retry: SCANNERCORRECT 0x311a mode {mode} (carrier_kind={ck}, mask={})", mask.code()));
            res = self.scanner.scanner_correct_opt(mode, true, self.resumed_session);
            err_info = inspect_msgs(&self.scanner.c.state_history[before_errs..]).0;
        }
        match res {
            Ok(r) => {
                if let Some(info) = err_info {
                    return Err(Error::Refused(format!("{} ({}): {}", info.error_id, info.title, info.action)));
                }
                self.active_mask = mask;
                Ok(r)
            }
            Err(e) => {
                if let Some(info) = err_info {
                    return Err(Error::Refused(format!("{} ({}): {}", info.error_id, info.title, info.action)));
                }
                Err(e)
            }
        }
    }

    /// Send `WRT_MODE (0x3130)` to synchronize the active scanning mask and firmware film kind
    /// (`1 = ColorNeg`, `2 = ColorPos/Reversal`, `3 = BwNeg`) before film insertion so the NC100AY
    /// carrier switches border detection (`Cy_Z35ModeInf.FlmKnd`) prior to strip intake.
    pub fn apply_film_mode(&mut self, mask: crate::payload::ScanMask, film: crate::scanflow::FilmType) -> Result<()> {
        self.require_hw("film mode switch")?;
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("film mode switch: connect and initialize the scanner first".into()));
        }
        if matches!(self.roll_stage, RollStage::WaitingForFilm | RollStage::FilmIn | RollStage::IntakePrescanned) {
            return Err(Error::Refused("film mode switch: cannot change film mode while a roll is active".into()));
        }
        self.check_carrier_normal("film mode switch")?;
        let mode = film.wire_mode();
        let target_fixed_feed = if mask.is_xpan() { false } else { self.active_fixed_feed };
        self.log().note(format!(
            "CONTROLLER apply_film_mode: mask={} film={} fixed_feed={} (WRT_MODE 0x3130 film_mode={mode})",
            mask.code(), film.label(), target_fixed_feed
        ));
        let _ = self.scanner.wrt_mode_for_mask_and_feed(mask, mode, target_fixed_feed)?;
        self.active_mask = mask;
        self.active_film = film;
        self.active_fixed_feed = target_fixed_feed;
        self.film_mode_synced = true;
        Ok(())
    }

    /// Send `CY_AFC_FEED (0x3440)` followed by `WRT_MODE (0x3130)` while idle so the carrier
    /// immediately updates `135AfcFeedFull` / `135AfcFeedHalf`, recalculates `FixPls`, and applies
    /// `FrmDtc135` (`fixed_feed`: `false` = auto optical border detect, `true` = fixed-pitch feed).
    pub fn apply_afc_feed(&mut self, full: u16, half: u16, fixed_feed: bool) -> Result<()> {
        self.require_hw("carrier feed pitch")?;
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("carrier feed pitch: connect and initialize the scanner first".into()));
        }
        if matches!(self.roll_stage, RollStage::WaitingForFilm | RollStage::FilmIn | RollStage::IntakePrescanned) {
            return Err(Error::Refused("carrier feed pitch: cannot change feed pitch while a roll is active".into()));
        }
        self.check_carrier_normal("carrier feed pitch")?;
        if self.scanner.is_mfc() {
            self.log().note("CONTROLLER apply_afc_feed skipped: MFC-10AR has no transport motor");
            return Ok(());
        }
        let cf = full.clamp(3600, 4000);
        let ch = half.clamp(1900, 2000);
        self.log().note(format!(
            "CONTROLLER apply_afc_feed: 135F={cf} ({:.2}mm) 135H={ch} ({:.2}mm) fixed_feed={fixed_feed} (0x3440 -> 0x3130)",
            cf as f32 * 0.01, ch as f32 * 0.01
        ));
        let _ = self.scanner.set_afc_feed(cf, ch)?;
        let _ = self.scanner.wrt_mode_for_mask_and_feed(
            self.active_mask,
            self.active_film.wire_mode(),
            fixed_feed,
        )?;
        self.active_afc_feed = (cf, ch);
        self.active_fixed_feed = fixed_feed;
        Ok(())
    }

    /// Switch the 135 scanning mask (`Full135` <-> `Half135`) before scanning a roll, following the
    /// exact `ScanMain` `SetOvLapMask` sequence [CODE ScanMain 0x4477b0..0x448ab1, 0x442b79]:
    /// 1. `WRT_MODE 0x3130` (`+0x04 = 0x0000` for 135F or `0x0003` for 135H, `+0x06 = active_film`)
    /// 2. `NoticeMask2Gmb 0xb38a` (`+0x04 = 0x0001` for 135F or `0x0002` for 135H)
    /// 3. Optional `SCANNERCORRECT 0x311a` (`mode = 1` for 135F, `mode = 3` for 135H) to verify the
    ///    physical mask opening and build white calibration for the new mask.
    ///
    /// Refused if a roll is currently being scanned (half-frame mask cannot be swapped mid-roll).
    pub fn apply_mask_and_calibrate(&mut self, mask: crate::payload::ScanMask, calibrate: bool) -> Result<()> {
        self.require_hw("mask switch")?;
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("mask switch: connect and initialize the scanner first".into()));
        }
        if matches!(self.roll_stage, RollStage::WaitingForFilm | RollStage::FilmIn | RollStage::IntakePrescanned) {
            return Err(Error::Refused("mask switch: cannot change scanning mask while a roll is active".into()));
        }
        self.check_carrier_normal("mask switch")?;
        if self.scanner.latest_carrier().is_none() {
            let _ = self.scanner.query_carrier_status();
        }
        let is_mfc = self.scanner.is_mfc();
        let ck = if is_mfc { 2 } else { 1 };
        if calibrate {
            if is_mfc {
                if let Some(c) = self.scanner.latest_carrier() {
                    if !c.mfc_calib_ready() {
                        return Err(Error::Refused(format!(
                            "MFC-10AR calibration refused: {} is installed. Remove the film mask holder (or insert the calibration plate) first.",
                            c.mfc_mask_name()
                        )));
                    }
                }
            } else if let Some(film) = self.film_present_now() {
                return Err(Error::Refused(format!(
                    "mask switch & calibration refused: film detected in carrier ({film}). Eject or remove film first."
                )));
            }
        }
        let film_mode = self.active_film.wire_mode();
        let target_fixed_feed = if is_mfc || mask.is_xpan() { false } else { self.active_fixed_feed };
        self.log().note(format!(
            "CONTROLLER apply_mask_and_calibrate: carrier_kind={ck} mask={} film_mode={film_mode} fixed_feed={} calibrate={calibrate} (0x3130 -> 0xb38a{})",
            mask.code(),
            target_fixed_feed,
            if calibrate { format!(" -> 0x311a mode {}", mask.calibrate_mode_for_carrier(ck)) } else { String::new() }
        ));
        let _ = self.scanner.wrt_mode_for_mask_and_feed(mask, film_mode, target_fixed_feed)?;
        self.scanner.sk_notice_mask(mask)?;
        if calibrate {
            self.calibrate_for_mask(mask)?;
            // Re-affirm WRT_MODE after calibration, matching recovery trace L2348 [DATA]
            let _ = self.scanner.wrt_mode_for_mask_and_feed(mask, film_mode, target_fixed_feed)?;
        }
        self.active_mask = mask;
        self.active_fixed_feed = target_fixed_feed;
        Ok(())
    }

    /// Re-identify the film carrier after removal / jam clearing / physical mask exchange
    /// [DATA vmware_recovery.log L2147-L2355]:
    /// 1. Waits (servicing autonomous `0x3128 UPLOAD` carrier calibration/error files) until `0xb105`
    ///    reports `carrier.ready()` (`kind = 1`, `not_initialised = false`, `comm_error = false`).
    /// 2. Sends `0x3130 WRT_MODE` + `0xb38a NoticeMask2Gmb` for `mask`.
    /// 3. Optionally runs `0x311a SCANNERCORRECT` (`mode = 1` for 135F, `mode = 3` for 135H) + final `0x3130`.
    pub fn reidentify_carrier(
        &mut self,
        mask: crate::payload::ScanMask,
        calibrate: bool,
        timeout_ms: u32,
        prompt: &mut dyn FnMut(&str),
    ) -> Result<Readiness> {
        self.require_hw("carrier re-identification")?;
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("reidentify_carrier: scanner must be initialized first".into()));
        }
        let rd = self.await_carrier_ready(timeout_ms, false, prompt)?;
        self.scanner.c.inbox.retain(|m| m.ec != ec::IND_MSG_DISPLAY);
        self.carrier_recovery_required = false;
        self.roll_stage = RollStage::Idle;
        if self.scanner.is_mfc() {
            let eff_mask = self.scanner.latest_carrier().and_then(|c| c.mfc_scan_mask()).unwrap_or(mask);
            let eff_cal = calibrate && self.scanner.latest_carrier().map_or(false, |c| c.mfc_calib_ready());
            self.apply_mask_and_calibrate(eff_mask, eff_cal)?;
        } else {
            let _ = self.scanner.set_afc_feed(self.active_afc_feed.0, self.active_afc_feed.1);
            self.apply_mask_and_calibrate(mask, calibrate)?;
        }
        let final_rd = self.readiness_now().unwrap_or(rd);
        self.readiness = Some(final_rd.clone());
        Ok(final_rd)
    }

    /// Synchronize scanner state immediately after a physical carrier hot-swap (MFC-10AR <-> NC-100AR).
    pub fn sync_swapped_carrier(
        &mut self,
        mask: crate::payload::ScanMask,
        film: crate::scanflow::FilmType,
        afc_feed: (u16, u16),
        fixed_feed: bool,
    ) -> Result<Readiness> {
        self.require_hw("carrier swap sync")?;
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("sync_swapped_carrier: scanner must be initialized first".into()));
        }
        self.scanner.c.inbox.retain(|m| m.ec != ec::IND_MSG_DISPLAY);
        self.carrier_recovery_required = false;
        self.roll_stage = RollStage::Idle;
        self.active_film = film;
        self.active_afc_feed = (afc_feed.0.clamp(3600, 4000), afc_feed.1.clamp(1900, 2000));
        self.active_fixed_feed = fixed_feed;
        if self.scanner.is_mfc() {
            let eff_mask = self.scanner.latest_carrier().and_then(|c| c.mfc_scan_mask()).unwrap_or(mask);
            let _ = self.scanner.wrt_mode_for_mask_and_feed(eff_mask, film.wire_mode(), false)?;
            self.scanner.sk_notice_mask(eff_mask)?;
            self.active_mask = eff_mask;
            self.active_fixed_feed = false;
            self.film_mode_synced = true;
        } else {
            let _ = self.scanner.set_afc_feed(self.active_afc_feed.0, self.active_afc_feed.1);
            let eff_fixed = if mask.is_xpan() { false } else { fixed_feed };
            let _ = self.scanner.wrt_mode_for_mask_and_feed(mask, film.wire_mode(), eff_fixed)?;
            self.scanner.sk_notice_mask(mask)?;
            self.active_mask = mask;
            self.active_fixed_feed = eff_fixed;
            self.film_mode_synced = true;
        }
        let final_rd = self.readiness_now().unwrap_or_default();
        self.readiness = Some(final_rd.clone());
        Ok(final_rd)
    }

    /// Read-only watch: log every state / carrier / message / film indication for `ms`. Sends nothing.
    pub fn watch(&mut self, ms: u32) -> Result<(Vec<String>, Readiness)> {
        self.log().note(format!("CONTROLLER watch {} ms (read-only)", ms));
        let r = self.scanner.watch(ms)?;
        self.readiness = Some(r.1.clone());
        Ok(r)
    }

    fn watch_step(&mut self, ms: u32, on_step: &mut dyn FnMut(&StepResult)) -> StepResult {
        let r = match self.watch(ms) {
            Ok((lines, _)) => StepResult { id: "S7w", title: "diagnostic watch (read-only, nothing sent)", confidence: "n/a", outcome: Outcome::Ok, detail: lines.join("\n") },
            Err(e) => StepResult { id: "S7w", title: "diagnostic watch", confidence: "n/a", outcome: Outcome::Failed, detail: format!("{e:?}") },
        };
        on_step(&r);
        r
    }

    /// Current readiness from the session's state history (nothing sent).
    pub fn readiness_now(&self) -> Option<Readiness> {
        let mut rd = Readiness::default();
        for e in &self.scanner.c.state_history { Scanner::<T>::note_readiness(&mut rd, e); }
        Some(rd)
    }

    /// The full `probe` sequence (S3..S8) on an existing session, for the CLI and for a desktop
    /// "probe" action. Same gates as `handshake::run`; marks the session powered if S7a ran.
    pub fn probe(&mut self, o: &ProbeOptions, on_step: &mut dyn FnMut(&StepResult)) -> Vec<StepResult> {
        if self.powered() {
            let r = skipped("S3", "probe", "not run: the scanner was already powered on (PWRON) in this session; the probe starts with POFFCHK (S6), which is never sent after PWRON".into());
            on_step(&r);
            return vec![r];
        }
        let mut o = o.clone();
        o.start_app = o.start_app && self.arming.start_app;
        if o.allow_hw && !self.arming.allow_hw { o.allow_hw = false; }
        if o.allow_hw && !self.scanner.c.policy.dry_run { self.phase = Phase::Powered; }
        let steps = handshake::run(&mut self.scanner, &o, on_step);
        if steps.iter().any(|r| r.id == "S7b" && r.outcome == Outcome::Ok) { self.phase = Phase::Initialized; }
        self.stage = self.scanner.c.evidence().stage();
        self.last_steps = steps.clone();
        self.readiness = self.readiness_now();
        steps
    }

    fn require_hw(&self, what: &str) -> Result<()> {
        if !self.hw_policy() { return Err(Error::Refused(format!("{what}: hardware commands are not armed (CLI --allow-hw / desktop \"Allow hardware commands\")"))); }
        Ok(())
    }

    /// Whole-roll prescan (forward). If the session is not initialised yet, runs PWRON -> carrier
    /// power-on -> INITIALIZE first (the 0.2.6 `prescan_roll` behaviour). If `prepare` already
    /// initialised the scanner, it does **not** power on again: it re-checks readiness and prescans.
    pub fn prescan_roll(&mut self, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<()> {
        self.require_hw("prescan")?;
        self.check_carrier_normal("prescan")?;
        if self.phase == Phase::Initialized {
            self.log().note("CONTROLLER prescan_roll: already initialised; skipping PWRON / carrier power-on / INITIALIZE");
            let mut eff = cfg.clone();
            if self.resumed_session {
                // Resumed session: scanner was already initialized before reconnect so prior 0xb105 is not
                // in this process's state_history. prescan_preflight still hard-refuses any 0x14b4 link error.
                eff.prescan_force = true;
            }
            let r = crate::scanflow::prescan_roll_after_init(&mut self.scanner, &eff, sh, emit);
            if r.is_err() && self.readiness_now().map_or(false, |rd| rd.needs_carrier_recovery()) {
                self.carrier_recovery_required = true;
                self.roll_stage = RollStage::Idle;
            }
            return r;
        }
        if self.powered() {
            return Err(Error::Refused("prescan: PWRON was sent but INITIALIZE did not succeed in this session; power-cycle the scanner and connect again".into()));
        }
        if matches!(self.phase, Phase::NotReady) {
            return Err(Error::Refused("prescan: the scanner application is not ready (connect / start app first)".into()));
        }
        self.phase = Phase::Powered;
        let r = crate::scanflow::prescan_roll(&mut self.scanner, cfg, sh, emit);
        if r.is_ok() { self.phase = Phase::Initialized; }
        else if self.readiness_now().map_or(false, |rd| rd.needs_carrier_recovery()) {
            self.carrier_recovery_required = true;
            self.roll_stage = RollStage::Idle;
        }
        self.readiness = self.readiness_now();
        r
    }

    /// Reverse-order fine scan of confirmed frames (after `prescan_roll`).
    /// Unlocks `roll_stage -> Idle` once all frames of the roll finish outputting to the goal folder.
    #[cfg(feature = "export")]
    pub fn fine_worker(&mut self, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<usize> {
        self.require_hw("fine scan")?;
        let r = crate::scanflow::fine_worker(&mut self.scanner, cfg, sh, emit);
        if r.is_ok() { self.roll_stage = RollStage::Idle; }
        else if self.readiness_now().map_or(false, |rd| rd.needs_carrier_recovery()) {
            self.carrier_recovery_required = true;
            self.roll_stage = RollStage::Idle;
        }
        r
    }

    /// Run an interactive manual single-frame roll session on the **MFC-10AR** carrier.
    #[cfg(feature = "export")]
    pub fn run_mfc_roll(
        &mut self,
        cfg: &QuickScanConfig,
        sh: &Shared,
        align: Option<&crate::scanflow::FrameAlignShared>,
        auto_confirm_grade: bool,
        emit: &mut dyn FnMut(Event),
    ) -> Result<usize> {
        self.require_hw("MFC-10AR manual roll")?;
        self.check_carrier_normal("MFC-10AR manual roll")?;
        if !self.scanner.is_mfc() {
            return Err(Error::Refused("run_mfc_roll: connected carrier is not an MFC-10AR (kind != 2)".into()));
        }
        let r = crate::scanflow::mfc_manual_roll_worker(&mut self.scanner, cfg, sh, align, auto_confirm_grade, emit);
        if r.is_ok() {
            self.roll_stage = RollStage::Idle;
        } else if self.readiness_now().map_or(false, |rd| rd.needs_carrier_recovery()) {
            self.carrier_recovery_required = true;
            self.roll_stage = RollStage::Idle;
        }
        self.readiness = self.readiness_now();
        r
    }

    /// Film present right now, from the session's state history evaluated in chronological order:
    /// a 0xb11e / 0xb11f film indication means film is in, while a later 0xb105 carrier block reporting
    /// no film (e.g. after `FILMEJECT 0x3119` and removing the strip) clears it so a second roll can
    /// start in the same session without re-initialising [DATA vmware.log #197]. Nothing sent.
    pub fn film_present_now(&self) -> Option<String> {
        let mut present: Option<String> = None;
        for e in &self.scanner.c.state_history {
            if e.ec == ec::IND_FILM_135 || e.ec == ec::IND_FILM_240 {
                present = Some(ec::name(e.ec).to_string());
            } else if e.ec == ec::IND_STATE && e.payload.len() >= 0x20 {
                if let Some(c) = crate::status::CarrierStatus::decode(&e.payload[4..0x20]) {
                    if c.film_in_carrier() {
                        present = Some(format!("carrier block film status {}{}", c.film_status(),
                            if c.afc_film_loaded() { " (firmware film-loaded flag)" } else { "" }));
                    } else {
                        present = None;
                    }
                }
            } else if e.ec == ec::IND_MSG_DISPLAY {
                if let Some(msg) = crate::status::MsgDisplay::decode(&e.payload) {
                    let removed = msg.info().map_or(msg.msg == 0x14b4, |i| {
                        i.category == crate::status::ErrorCategory::CarrierRemoved
                    });
                    if removed {
                        present = None;
                    }
                }
            }
        }
        present
    }

    /// Step 2 of the per-roll flow: record the export / scan settings for this roll. The Fujifilm UI asks
    /// for output formats and scan settings before "insert film"; in this software those settings are
    /// applied host-side (output format, JPEG quality, resolution bits in the fine-scan request, file
    /// names) and no scanner command that sets export modes or scan settings before the prescan has been
    /// identified in ScanMain [ESTIMATE, see PROTOCOL.md 3.15], so **nothing is sent**. Read-only check
    /// for film that is already in: if film is reported now, it was loaded before the insert slot.
    pub fn configure(&mut self, cfg: &QuickScanConfig) -> Result<ConfigureReport> {
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("configure: prepare the scanner first (power on, carrier power-on, INITIALIZE)".into()));
        }
        if matches!(self.roll_stage, RollStage::WaitingForFilm | RollStage::FilmIn | RollStage::IntakePrescanned) {
            return Err(Error::Refused(
                "configure: roll settings and output folder are locked once prescan begins until all frames finish exporting".into()
            ));
        }
        // drain anything already received, without sending
        let _ = self.scanner.settle(0);
        let film = self.film_present_now();
        self.film_before_insert = film.is_some();
        self.roll_cfg = Some(cfg.clone());
        self.roll_stage = RollStage::Configured;
        #[cfg(feature = "export")]
        let goal_dir = cfg.effective_out_dir(&crate::export::local_date());
        #[cfg(not(feature = "export"))]
        let goal_dir = cfg.out_dir.clone();
        let mut settings = vec![
            format!("roll ID R{:03}", cfg.meta.roll_id.max(1)),
            format!("carrier {}", cfg.carrier.label()), format!("mask {}", cfg.mask.label()),
            format!("film {}", cfg.film.label()),
            format!("resolution {}", cfg.resolution.label()), format!("output {}", cfg.format.label()),
            format!("JPEG quality {}", cfg.jpeg_quality), format!("also raw {}", cfg.also_raw),
            format!("frames {}", cfg.frames), format!("roll {}", cfg.roll),
            format!("output folder {}", goal_dir.display()),
        ];
        if !cfg.meta.camera.trim().is_empty() { settings.push(format!("camera {}", cfg.meta.camera.trim())); }
        if !cfg.meta.lens.trim().is_empty() { settings.push(format!("lens {}", cfg.meta.lens.trim())); }
        if !cfg.meta.film_stock.trim().is_empty() { settings.push(format!("film stock {}", cfg.meta.film_stock.trim())); }
        self.log().note(format!("CONTROLLER configure: {} ; nothing sent to the scanner (settings are host-side){}", settings.join(", "),
            film.as_ref().map(|f| format!("; FILM ALREADY PRESENT before the insert slot ({f})")).unwrap_or_default()));
        Ok(ConfigureReport { settings, sent: vec![], film_before_insert: self.film_before_insert })
    }

    /// A handle to the operator film confirmation (clone it before moving the controller to a worker thread).
    pub fn film_confirm_handle(&self) -> std::sync::Arc<FilmConfirm> { self.film_confirm.clone() }

    /// Read-only idle poll for unsolicited carrier/film indications (`0xb105`, `0xb11e`, `0xb11f`).
    /// Sends nothing to the scanner; returns `(film_detected, readiness_now)` so the UI can enable
    /// the Start button and begin its 10-second auto-start countdown as soon as film is inserted.
    pub fn poll_idle_film(&mut self, wait_ms: u32) -> (Option<String>, Option<Readiness>) {
        let _ = self.scanner.settle(wait_ms);
        let film = self.film_present_now().or_else(|| {
            self.carrier_film_in_nibble()
                .then(|| "carrier block film-in nibble (block+8 -> 3)".to_string())
        });
        let rd = self.readiness_now();
        if rd.as_ref().map_or(false, |r| r.needs_carrier_recovery()) {
            self.carrier_recovery_required = true;
        }
        self.readiness = rd.clone();
        (film, rd)
    }

    /// Accept film that was ALREADY detected in the carrier while idle on the Roll Setup screen
    /// (allowing the operator to insert film first, then click Start or let the 10-second
    /// auto-start countdown fire without an artificial "loaded too early" refusal).
    pub fn accept_present_film(&mut self) -> Result<Option<FilmInsertReport>> {
        if self.roll_stage != RollStage::Configured {
            return Err(Error::Refused("accept_present_film: configure the roll first".into()));
        }
        self.check_carrier_normal("accept_present_film")?;
        let detected = self.film_present_now().or_else(|| {
            self.carrier_film_in_nibble()
                .then(|| "carrier block film-in nibble (block+8 -> 3)".to_string())
        });
        if let Some(by) = detected {
            self.film_before_insert = false;
            self.roll_stage = RollStage::FilmIn;
            self.log().note(format!("CONTROLLER film already inserted ({by}) — proceeding straight to intake prescan"));
            Ok(Some(FilmInsertReport { detected_by: by, after_ms: 0 }))
        } else {
            Ok(None)
        }
    }

    /// 135 auto carrier block+8 high nibble == 3: the carrier reports the film insertion (firmware sends FLMIN
    /// to the scan engine when this nibble changes to 3) [CODE fw Gsgb_RcvCyInd_STS 0x70cd0]; seen in the 0.2.11
    /// run at 44.2 s (0210 -> 1210 -> 3210) [DATA].
    fn carrier_film_in_nibble(&self) -> bool {
        let mut latest: Option<&Edb> = None;
        for e in &self.scanner.c.state_history { if e.ec == ec::IND_STATE && e.payload.len() >= 0x20 { latest = Some(e); } }
        latest.and_then(|e| crate::status::CarrierStatus::decode(&e.payload[4..0x20])).map_or(false, |c| c.kind() == 1 && c.w[4] >> 12 == 3)
    }

    /// Step 3: open the insert slot and wait (read-only, nothing sent) up to `timeout_ms` for the film.
    /// `prompt` is called once with the text to show the operator ("INSERT FILM NOW ...").
    pub fn await_film_insert(&mut self, timeout_ms: u32, prompt: &mut dyn FnMut(&str)) -> Result<FilmInsertReport> {
        self.await_film_insert_with(timeout_ms, prompt, false)
    }

    /// As [`Self::await_film_insert`]; with `force_on_timeout` a timeout is treated as an operator
    /// confirmation (the intake prescan is then attempted) instead of an error. 0.2.12.
    /// Refused if film was already reported before this point (loaded too early), or on a carrier link error.
    pub fn await_film_insert_with(&mut self, timeout_ms: u32, prompt: &mut dyn FnMut(&str), force_on_timeout: bool) -> Result<FilmInsertReport> {
        if self.roll_stage != RollStage::Configured {
            return Err(Error::Refused("waiting for film: configure the roll first (prepare -> configure -> INSERT FILM)".into()));
        }
        self.check_carrier_normal("waiting for film")?;
        if let Some(f) = self.film_present_now() { self.film_before_insert = true; let _ = f; }
        if self.film_before_insert {
            self.log().note("CONTROLLER insert slot refused: film was already reported before INSERT FILM");
            return Err(Error::Refused("film was already detected before the insert prompt. The Fujifilm order is: prepare, choose settings, then insert film on the green light; \
                there must be no film before that. Remove the film, power-cycle the scanner and start again".into()));
        }
        *crate::mock::MOCK_INSERT_PROMPT.lock().unwrap() = Some(std::time::Instant::now()); // mock operator only
        prompt("INSERT FILM NOW (insert the film into the carrier; the film is taken in automatically)");
        if timeout_ms == 0 {
            self.log().note("CONTROLLER INSERT FILM NOW: waiting indefinitely for film (read-only, listens for 0xb105 / 0xb11e / 0xb11f; operator confirm = Enter / confirm_film_loaded)");
        } else {
            self.log().note(format!("CONTROLLER INSERT FILM NOW: waiting up to {timeout_ms} ms for film (read-only, listens for 0xb105 / 0xb11e / 0xb11f; operator confirm = Enter / confirm_film_loaded)"));
        }
        self.roll_stage = RollStage::WaitingForFilm;
        self.film_confirm.take();
        self.film_confirm.reset_cancel();
        self.film_confirm.waiting.store(true, std::sync::atomic::Ordering::SeqCst);
        let nib0 = self.carrier_film_in_nibble();
        let t0 = std::time::Instant::now();
        let r = loop {
            if self.film_confirm.is_cancelled() {
                self.roll_stage = RollStage::Idle;
                self.log().note("CONTROLLER film wait cancelled by operator");
                break Err(Error::Refused("Cancelled while waiting for film".into()));
            }
            if self.film_confirm.take() {
                let after_ms = t0.elapsed().as_millis() as u64;
                self.roll_stage = RollStage::FilmIn;
                self.log().note(format!("CONTROLLER film confirmed by the operator after {after_ms} ms"));
                break Ok(FilmInsertReport { detected_by: "operator confirmation (film inserted)".into(), after_ms });
            }
            if !nib0 && self.carrier_film_in_nibble() {
                let after_ms = t0.elapsed().as_millis() as u64;
                self.roll_stage = RollStage::FilmIn;
                self.log().note(format!("CONTROLLER film detected by carrier block+8 high nibble -> 3 after {after_ms} ms"));
                break Ok(FilmInsertReport { detected_by: "carrier block film-in nibble (block+8 -> 3)".into(), after_ms });
            }
            if let Some(by) = self.film_present_now() {
                let after_ms = t0.elapsed().as_millis() as u64;
                self.roll_stage = RollStage::FilmIn;
                self.log().note(format!("CONTROLLER film detected by {by} after {after_ms} ms"));
                break Ok(FilmInsertReport { detected_by: by, after_ms });
            }
            if timeout_ms > 0 && t0.elapsed().as_millis() as u64 >= timeout_ms as u64 {
                let after_ms = t0.elapsed().as_millis() as u64;
                if force_on_timeout {
                    self.roll_stage = RollStage::FilmIn;
                    self.log().note(format!("CONTROLLER no film report within {} s; forcing the intake prescan (--force-prescan-on-timeout)", timeout_ms / 1000));
                    break Ok(FilmInsertReport { detected_by: "timeout, forced (--force-prescan-on-timeout)".into(), after_ms });
                }
                self.roll_stage = RollStage::Configured;
                break Err(Error::Refused(format!("no film detected within {} s after INSERT FILM NOW; nothing was prescanned.                     If the film is in the carrier, run again and press Enter once it has been taken in. Automatic eject after a timeout is not done:                     FILMEJECT 0x3119 has never been tried on hardware (switch the scanner off and pull the film out if needed)", timeout_ms / 1000)));
            }
            // read-only: receive indications; settle() drains the inbox into the state history
            let _ = self.scanner.settle(200);
            if let Some(rd) = self.readiness_now() {
                if rd.carrier_link_error {
                    self.roll_stage = RollStage::Configured;
                    break Err(Error::Refused(format!("carrier link error while waiting for film: {}", rd.summary())));
                }
            }
        };
        self.film_confirm.waiting.store(false, std::sync::atomic::Ordering::SeqCst);
        r
    }

    /// Step 4: the intake prescan of the whole roll (frames 1..N forward). Only after film was detected
    /// in the insert slot; never a manual prescan before the film is in.
    pub fn intake_prescan(&mut self, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<()> {
        self.intake_prescan_with_align(cfg, sh, None, emit)
    }

    /// Like [`Self::intake_prescan`], with an optional interactive manual first-frame positioning channel
    /// (`0xb440 CY_FILM_ADJUST` + live `RTSCAN` 121x181 preview).
    pub fn intake_prescan_with_align(
        &mut self,
        cfg: &QuickScanConfig,
        sh: &Shared,
        align: Option<&crate::scanflow::FrameAlignShared>,
        emit: &mut dyn FnMut(Event),
    ) -> Result<()> {
        self.require_hw("intake prescan")?;
        self.check_carrier_normal("intake prescan")?;
        if self.roll_stage != RollStage::FilmIn {
            return Err(Error::Refused(format!("intake prescan: no film was detected in the insert slot (roll stage {:?}); the prescan runs when the film is taken in, after INSERT FILM", self.roll_stage)));
        }
        self.log().note("CONTROLLER intake prescan: film in, prescanning the roll forward 1..N");
        emit(Event::Step("Film detected: intake prescan of the roll (forward, frame 1 first)".into()));
        let mut eff = cfg.clone();
        if self.resumed_session {
            eff.prescan_force = true;
        }
        let r = crate::scanflow::prescan_roll_after_init_with_align(&mut self.scanner, &eff, sh, align, emit);
        if r.is_ok() { self.roll_stage = RollStage::IntakePrescanned; }
        else if self.readiness_now().map_or(false, |rd| rd.needs_carrier_recovery()) {
            self.carrier_recovery_required = true;
            self.roll_stage = RollStage::Idle;
        }
        self.readiness = self.readiness_now();
        r
    }

    /// 135 AFC carrier currently reports a non-zero film-state nibble (block+8 high nibble != 0, e.g.
    /// 0xb = ejected strip sitting in exit sensor, 0x0 = empty) [DATA vmware.log #192 -> #197].
    fn carrier_afc_film_active(&self) -> bool {
        let mut latest: Option<&Edb> = None;
        for e in &self.scanner.c.state_history { if e.ec == ec::IND_STATE && e.payload.len() >= 0x20 { latest = Some(e); } }
        latest.and_then(|e| crate::status::CarrierStatus::decode(&e.payload[4..0x20]))
            .map_or(false, |c| c.kind() == 1 && c.film_state_nibble() != 0)
    }

    /// 0.2.19: wait (read-only on lch 0, servicing any scanner-initiated `0x3128 UPLOAD`s such as
    /// `CyA...Aj.dat` / `CyA...Err.dat`) until the film carrier clears a serial-link error (`0x14b4`)
    /// and reports ready (`0xb105` `cy = [12 01 10 04 02 10]`) after the operator removes and
    /// re-seats the carrier [DATA vmware_recovery.log L2147-L2316].
    /// Once ready, sends `0xb38a` (sk0 start indication) if `s2_mode_init` is true.
    pub fn await_carrier_ready(&mut self, timeout_ms: u32, s2_mode_init: bool, prompt: &mut dyn FnMut(&str)) -> Result<Readiness> {
        if self.phase != Phase::Initialized {
            return Err(Error::Refused("await_carrier_ready: scanner must be initialised first".into()));
        }
        let recovery_prompt = |rd: &Readiness| -> &'static str {
            if rd.film_jam_active && !rd.carrier_removed_since_jam {
                "FILM STUCK IN CARRIER: remove the entire film carrier tray, gently extract the stuck film strip, and firmly reinstall the empty carrier..."
            } else if rd.carrier_link_error {
                "CARRIER REMOVED: clear any film from the carrier and firmly reinstall the empty carrier until it latches..."
            } else if rd.carrier_syncing {
                "CARRIER SYNCING: keep connected while carrier uploads calibration data (0x3128)..."
            } else if rd.carrier.map_or(false, |c| c.film_in_carrier() || c.film_state_nibble() != 0) {
                "FILM STILL IN CARRIER: remove the carrier tray and remove all film before reinstalling..."
            } else {
                "CARRIER NOT READY: remove and firmly reinstall the empty film carrier until it latches..."
            }
        };
        let mut last_prompt: Option<&'static str>;
        if let Some(rd) = self.readiness_now() {
            if rd.is_normal_for_next_roll() && rd.carrier_empty_and_ready() {
                self.readiness = Some(rd.clone());
                return Ok(rd);
            }
            let p = recovery_prompt(&rd);
            prompt(p);
            last_prompt = Some(p);
        } else {
            let p = "CARRIER LINK ERROR (0x14b4): remove and firmly re-seat the film carrier (staying connected to service carrier uploads)...";
            prompt(p);
            last_prompt = Some(p);
        }
        self.log().note(format!("CONTROLLER awaiting carrier re-seat recovery (up to {timeout_ms} ms; servicing 0x3128 uploads)"));
        let t0 = std::time::Instant::now();
        loop {
            let _ = self.scanner.settle(200);
            if let Some(rd) = self.readiness_now() {
                if rd.is_normal_for_next_roll() && rd.carrier_empty_and_ready() {
                    self.log().note(format!("CONTROLLER carrier recovered after {} ms: {}", t0.elapsed().as_millis(), rd.summary()));
                    if s2_mode_init {
                        let _ = self.scanner.sk_notice_mask(self.active_mask);
                    }
                    self.readiness = Some(rd.clone());
                    return Ok(rd);
                }
                let p = recovery_prompt(&rd);
                if last_prompt != Some(p) {
                    prompt(p);
                    last_prompt = Some(p);
                }
            }
            if t0.elapsed().as_millis() as u64 >= timeout_ms as u64 {
                let summary = self.readiness_now().map(|r| r.summary()).unwrap_or_default();
                return Err(Error::Refused(format!("carrier did not recover within {} s ({summary}). Remove the carrier tray, clear any film, firmly reinstall empty, and try again", timeout_ms / 1000)));
            }
        }
    }

    /// Wait (read-only) until the carrier reports no film (e.g. after `FILMEJECT 0x3119`, while the
    /// operator pulls the ejected strip out before starting the next roll in the same session).
    pub fn await_film_removed(&mut self, timeout_ms: u32, prompt: &mut dyn FnMut(&str)) -> Result<()> {
        let _ = self.scanner.settle(200);
        if self.film_present_now().is_none() && !self.carrier_afc_film_active() { return Ok(()); }
        prompt("REMOVE EJECTED FILM to prepare for the next roll...");
        self.log().note(format!("CONTROLLER awaiting film removal (up to {timeout_ms} ms) before next roll"));
        let t0 = std::time::Instant::now();
        while self.film_present_now().is_some() || self.carrier_afc_film_active() {
            if t0.elapsed().as_millis() as u64 >= timeout_ms as u64 {
                return Err(Error::Refused(format!("ejected film was not removed within {} s", timeout_ms / 1000)));
            }
            let _ = self.scanner.settle(200);
        }
        self.log().note(format!("CONTROLLER film removed after {} ms; scanner idle for next roll", t0.elapsed().as_millis()));
        Ok(())
    }

    /// FILMEJECT 0x3119 (4 B -> 0x7119 8 B, returns gmb_root -> 1) [DATA vmware.log #191].
    pub fn eject(&mut self) -> Result<Edb> {
        self.require_hw("eject")?;
        if self.phase != Phase::Initialized { return Err(Error::Refused("eject: the scanner is not initialised".into())); }
        self.check_carrier_normal("eject")?;
        self.log().note("CONTROLLER eject FILMEJECT 0x3119");
        let r = self.scanner.eject()?;
        self.roll_stage = RollStage::Idle;
        Ok(r)
    }

    /// Clean Frontier S2 shutdown on explicit exit: optionally ejects any loaded film (`0x3119`),
    /// then sends `SK_B389 0xb389` + `POFFCHK 0x3103` (`Cy END 0x3403` + `Sk END 0x330f`) to
    /// power off the SP500 scan engine sensor, LED lamp, and carrier cleanly [DATA vmware.log].
    /// Only call on explicit user exit — never during connect, startup, or roll abort.
    pub fn shutdown(&mut self, eject_if_film: bool) -> Result<Edb> {
        self.require_hw("shutdown")?;
        if !matches!(self.phase, Phase::Initialized | Phase::Powered) {
            return Err(Error::Refused("shutdown: scanner is not powered/initialised".into()));
        }
        let link_err = self.readiness_now().map_or(false, |r| r.carrier_link_error);
        if eject_if_film && !link_err && self.phase == Phase::Initialized && self.film_present_now().is_some() {
            self.log().note("CONTROLLER shutdown: film detected in carrier — ejecting before power-off");
            let _ = self.scanner.eject();
            let _ = self.scanner.settle(400);
        }
        self.log().note("CONTROLLER shutdown: powering off scanner sensor & carrier (0xb389 -> 0x3103)");
        let r = self.scanner.power_off()?;
        self.phase = Phase::Connected;
        self.roll_stage = RollStage::Idle;
        self.resumed_session = false;
        Ok(r)
    }

    /// Stop a running roll: sets the pipeline cancel flag (checked between frames). Sends nothing and
    /// never powers off; to stop motion at once use the scanner's power switch.
    pub fn stop(sh: &Shared) { crate::scanflow::request_cancel(sh); }

    /// Release the link (USB handle). Sends nothing.
    pub fn disconnect(self) { drop(self.scanner); }
}

/// Convenience for front ends: is `ec` POFFCHK? (used by tests that assert it is never sent after PWRON)
pub fn is_poffchk(e: &Edb) -> bool { e.ec == ec::POFFCHK && e.did == ids::oid::GMB_MAIN }
