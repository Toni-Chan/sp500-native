//! 0.2.7: the shared `ScannerController` used by the CLI and the desktop bridge. Mock scanner only.
use sp500_core::capture::CaptureLog;
use sp500_core::controller::{Arming, Phase, ScannerController, StartupOptions};

use sp500_core::handshake::{Outcome, ProbeOptions};

use sp500_core::mock::MockScanner;
use sp500_core::safety::Policy;
use sp500_core::scanflow::{self, QuickScanConfig};
use sp500_core::session::EdbClient;
use sp500_core::ec;

type Ctl = ScannerController<MockScanner>;

fn ctl(m: MockScanner, arm: Arming) -> Ctl {
    let pol = Policy { allow_hw: arm.allow_hw, allow_boot: arm.start_app, dry_run: false };
    let mut c = EdbClient::with(m, pol, CaptureLog::memory());
    c.upload_dir = Some(std::env::temp_dir().join(format!("sp500-ctl-{}", std::process::id())));
    ScannerController::new(scanflow::Scanner::new(c), arm)
}
fn cfg() -> QuickScanConfig { QuickScanConfig { settle_ms: 100, film_wait_ms: 300, carrier_timeout_ms: 2000, ..Default::default() } }
fn opts(watch_ms: u32) -> ProbeOptions { ProbeOptions { listen_ms: 50, stage_wait_ms: 200, query_timeout_ms: 500, app_wait_ms: 300, followup_ms: 50, scan: cfg(), watch_ms, ..Default::default() } }
/// Host requests received by the mock, in order (replies from the mock start with "-> ").
fn sent(c: &Ctl) -> Vec<u16> {
    c.scanner.c.link.t.log.iter().filter_map(|l| l.strip_prefix("<- ")).filter_map(|l| l.strip_suffix(|_: char| false).or_else(|| l.rsplit_once(" len=").map(|x| x.0)))
        .filter_map(|n| ALL.iter().find(|(name, _)| *name == n).map(|(_, e)| *e)).collect()
}
const ALL: &[(&str, u16)] = &[("PWRON", ec::PWRON), ("INITIALIZE", ec::INITIALIZE), ("POFFCHK", ec::POFFCHK), ("RUNNINGLOG", ec::RUNNINGLOG),
    ("CY_VERSION_TABLE(carrier power-on)", ec::CY_VERSION_TABLE), ("CY_AFC_FEED(135 feed lengths)", ec::CY_AFC_FEED),
    ("CY_FILM_ADJUST(carrier manual film shift)", ec::CY_FILM_ADJUST), ("FRAME_DECISION", ec::FRAME_DECISION),
    ("RTSCAN_COMPLETION", ec::RTSCAN_COMPLETION),
    ("FIRST_PRESCAN_EXECUTION", ec::FIRST_PRESCAN_EXECUTION), ("PRESCAN_EXECUTION", ec::PRESCAN_EXECUTION), ("FILMEJECT", ec::FILMEJECT),
    ("SCANNERCORRECT", ec::SCANNERCORRECT), ("SK_B389(sk0 stop)", ec::SK_STOP_IND)];
fn count(v: &[u16], e: u16) -> usize { v.iter().filter(|&&x| x == e).count() }
fn connect(c: &mut Ctl) -> bool { c.connect(&opts(0), &mut |_| {}).ready }


#[test]
fn prepare_runs_the_full_s7_sequence_and_roll_does_not_power_on_twice() {
    let mut c = ctl(MockScanner::app().with_upload_demo(), Arming { allow_hw: true, start_app: false });
    assert!(connect(&mut c));
    assert_eq!(c.phase, Phase::Connected);
    let rep = c.prepare(&opts(100), &mut |_| {});
    let ids: Vec<_> = rep.steps.iter().map(|r| (r.id, r.outcome)).collect();
    assert!(rep.initialized, "{ids:?}");
    assert!(ids.contains(&("S7a2", Outcome::Ok)), "{ids:?}");
    assert!(ids.contains(&("S7w", Outcome::Ok)), "{ids:?}");
    assert_eq!(c.phase, Phase::Initialized);
    let v = sent(&c);
    let pos = |e| v.iter().position(|&x| x == e).unwrap();
    assert!(pos(ec::PWRON) < pos(ec::CY_VERSION_TABLE) && pos(ec::CY_VERSION_TABLE) < pos(ec::CY_AFC_FEED) && pos(ec::CY_AFC_FEED) < pos(ec::INITIALIZE), "{v:?}");
    assert!(rep.readiness.as_ref().unwrap().carrier.unwrap().ready());

    // start roll after prepare: no second PWRON / 0x3493 / INITIALIZE
    let sh = scanflow::new_pipeline(2);
    let mut c2cfg = cfg(); c2cfg.frames = 2;
    c.prescan_roll(&c2cfg, &sh, &mut |_| {}).expect("prescan after prepare");
    let v = sent(&c);
    assert_eq!((count(&v, ec::PWRON), count(&v, ec::CY_VERSION_TABLE), count(&v, ec::INITIALIZE)), (1, 1, 1), "{v:?}");
    assert!(count(&v, ec::FIRST_PRESCAN_EXECUTION) + count(&v, ec::PRESCAN_EXECUTION) >= 1);

    // never POFFCHK after PWRON: a new connect / probe on this session is refused and sends nothing
    let before = sent(&c);
    let r = c.connect(&opts(0), &mut |_| {});
    assert!(!r.ready && r.steps[0].outcome == Outcome::Skipped);
    let r = c.probe(&ProbeOptions { allow_hw: true, ..opts(0) }, &mut |_| {});
    assert_eq!(r[0].outcome, Outcome::Skipped);
    assert_eq!(before, sent(&c));
    let v = sent(&c);
    let pw = v.iter().position(|&x| x == ec::PWRON).unwrap();
    assert!(!v[pw..].contains(&ec::POFFCHK));
}

#[test]
fn roll_without_prepare_still_runs_the_start_sequence_once() {
    let mut c = ctl(MockScanner::app().with_upload_demo(), Arming { allow_hw: true, start_app: false });
    assert!(connect(&mut c));
    let sh = scanflow::new_pipeline(1);
    let mut cf = cfg(); cf.frames = 1;
    c.prescan_roll(&cf, &sh, &mut |_| {}).expect("roll");
    let v = sent(&c);
    assert_eq!((count(&v, ec::PWRON), count(&v, ec::CY_VERSION_TABLE), count(&v, ec::CY_AFC_FEED), count(&v, ec::INITIALIZE)), (1, 1, 1, 1), "{v:?}");
}

#[test]
fn not_armed_means_nothing_moves() {
    let mut c = ctl(MockScanner::app().with_upload_demo(), Arming::default());
    assert!(connect(&mut c));
    let rep = c.prepare(&opts(0), &mut |_| {});
    assert!(!rep.initialized);
    assert_eq!(rep.steps[0].outcome, Outcome::Skipped);
    let sh = scanflow::new_pipeline(1);
    assert!(c.prescan_roll(&cfg(), &sh, &mut |_| {}).is_err());
    assert!(c.eject().is_err());
    let v = sent(&c);
    assert!(!v.iter().any(|&e| matches!(e, ec::PWRON | ec::INITIALIZE | ec::CY_VERSION_TABLE | ec::FILMEJECT)), "{v:?}");
    assert_eq!(c.phase, Phase::Connected);
}

#[test]
fn carrier_link_error_blocks_carrier_commands_prescan_and_eject() {
    let mut m = MockScanner::app().with_upload_demo();
    m.carrier_link_error = true;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: false });
    assert!(connect(&mut c));
    let mut o = opts(0); o.scan.prescan_force = true;
    let rep = c.prepare(&o, &mut |_| {});
    // 0.2.11: 0x3493 is sent even after 0x14b4 (ScanMain does not check it); the mock carrier link stays
    // down, so 0x3493 gets no reply and S7a2 fails on the timeout. Prescan / eject stay refused.
    assert_eq!(rep.step("S7a2").unwrap().outcome, Outcome::Failed);
    assert!(!rep.ready_for_prescan);
    let (_, rd) = c.watch(100).unwrap();
    assert!(rd.carrier_link_error);
    let sh = scanflow::new_pipeline(1);
    let mut cf = cfg(); cf.prescan_force = true;
    if rep.initialized {
        assert!(c.prescan_roll(&cf, &sh, &mut |_| {}).is_err(), "link error must refuse the prescan even with prescan_force");
        assert!(c.eject().is_err());
    }
    let v = sent(&c);
    assert!(c.scanner.c.link.t.carrier_requests.iter().all(|(e, _)| *e == ec::CY_VERSION_TABLE), "only the 0x3493 recovery attempt; no 0x3440 without a 0x7493 reply");
    assert!(!v.iter().any(|&e| matches!(e, ec::FIRST_PRESCAN_EXECUTION | ec::PRESCAN_EXECUTION | ec::FILMEJECT)), "{v:?}");
}

#[test]
fn start_app_only_when_armed_and_loader() {
    // loader stage, start_app NOT armed: 0x1077 is not sent
    let mut c = ctl(MockScanner::loader(), Arming::default());
    let r = c.connect(&ProbeOptions { start_app: true, ..opts(0) }, &mut |_| {});
    assert!(!r.ready);
    assert_eq!(c.scanner.c.link.t.app_starts, 0);
    // armed: 0x1077 starts the application (mock does not drop the link)
    let mut c = ctl(MockScanner::loader(), Arming { allow_hw: false, start_app: true });
    let r = c.connect(&ProbeOptions { start_app: true, ..opts(0) }, &mut |_| {});
    assert_eq!(c.scanner.c.link.t.app_starts, 1, "{:?}", r.steps.iter().map(|s| (s.id, s.outcome)).collect::<Vec<_>>());
}

#[test]
fn startup_cold_boot_initializes_without_poffchk() {
    let mut c = ctl(MockScanner::app().with_upload_demo(), Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    assert!(!rep.resumed);
    assert!(!rep.calibrated);
    assert!(rep.ready_for_prescan);
    assert_eq!(c.phase, Phase::Initialized);
    let v = sent(&c);
    assert_eq!(count(&v, ec::RUNNINGLOG), 1, "{v:?}");
    assert_eq!(count(&v, ec::PWRON), 1, "{v:?}");
    assert_eq!(count(&v, ec::INITIALIZE), 1, "{v:?}");
    assert_eq!(count(&v, ec::POFFCHK), 0, "startup must never send POFFCHK: {v:?}");
    assert_eq!(count(&v, ec::SCANNERCORRECT), 0, "{v:?}");
}

#[test]
fn startup_resumes_already_initialized_scanner_after_app_restart() {
    let mut c = ctl(
        MockScanner::app_already_initialized().with_upload_demo(),
        Arming { allow_hw: true, start_app: true },
    );
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    assert!(rep.resumed, "expected session resume when RUNNINGLOG returns status 0");
    assert!(rep.ready_for_prescan);
    assert_eq!(c.phase, Phase::Initialized);
    let v = sent(&c);
    assert_eq!(count(&v, ec::RUNNINGLOG), 1, "{v:?}");
    assert_eq!(count(&v, ec::PWRON), 0, "resumed session must skip PWRON: {v:?}");
    assert_eq!(count(&v, ec::INITIALIZE), 0, "resumed session must skip INITIALIZE: {v:?}");
    assert_eq!(count(&v, ec::POFFCHK), 0, "resumed session must never send POFFCHK: {v:?}");

    // Immediately scanning a roll works without re-running PWRON / INITIALIZE.
    let sh = scanflow::new_pipeline(1);
    let mut cf = cfg();
    cf.frames = 1;
    c.prescan_roll(&cf, &sh, &mut |_| {}).expect("prescan after session resume");
    let v2 = sent(&c);
    assert_eq!(count(&v2, ec::PWRON), 0, "{v2:?}");
    assert!(count(&v2, ec::FIRST_PRESCAN_EXECUTION) + count(&v2, ec::PRESCAN_EXECUTION) >= 1);
}

#[test]
fn startup_optional_white_calibration_runs_when_empty_and_skips_when_film_present() {
    // Empty carrier -> runs SCANNERCORRECT 0x311a
    let mut m_empty = MockScanner::app().with_upload_demo();
    m_empty.film_on_init = false;
    let mut c = ctl(m_empty, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: true, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    assert!(rep.calibrated, "expected white calibration to run on empty carrier");
    assert_eq!(count(&sent(&c), ec::SCANNERCORRECT), 1);

    // On-demand calibrate also works when carrier is empty
    c.calibrate().expect("on-demand calibrate");
    assert_eq!(count(&sent(&c), ec::SCANNERCORRECT), 2);

    // Film already in carrier -> startup succeeds, calibration safely skipped
    let mut m_film = MockScanner::app().with_upload_demo();
    m_film.film_on_init = true;
    let mut c2 = ctl(m_film, Arming { allow_hw: true, start_app: true });
    let rep2 = c2.startup(
        &StartupOptions { scan: cfg(), calibrate: true, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep2.initialized, "{}", rep2.summary);
    assert!(!rep2.calibrated, "calibration must be skipped when film is present");
    assert!(rep2.steps.iter().any(|s| s.id == "CALIB" && s.outcome == Outcome::Skipped));
    assert_eq!(count(&sent(&c2), ec::SCANNERCORRECT), 0);
}

#[test]
fn manual_first_frame_positioning_activates_on_auto_search_failure_and_sends_b440_keys() {
    let mut m = MockScanner::app().with_upload_demo().with_frames_on_strip(2);
    m.film_on_init = false;
    m.film_insert_after_prompt = Some(std::time::Duration::from_millis(20));
    m.fail_auto_frame_search = true;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });

    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    let mut cf = cfg();
    cf.frames = 2;
    c.configure(&cf).expect("configure");
    c.await_film_insert(5_000, &mut |_| {}).expect("film insert");

    let sh = scanflow::new_pipeline(2);
    let align = scanflow::new_frame_align();
    let align_op = align.clone();
    // Simulate operator receiving FrameAlignRequired, sending micro & frame shifts, then confirming
    let saw_align = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_rtscan = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_align_cb = saw_align.clone();
    let saw_rtscan_cb = saw_rtscan.clone();
    let mut op_spawned = false;

    c.intake_prescan_with_align(&cf, &sh, Some(&align), &mut |ev| match ev {
        scanflow::Event::FrameAlignRequired { auto_failed, .. } => {
            assert!(auto_failed, "expected auto_failed=true when 0x311b returns status 1");
            saw_align_cb.store(true, std::sync::atomic::Ordering::SeqCst);
            if !op_spawned {
                op_spawned = true;
                let a = align_op.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    scanflow::align_send_key(&a, scanflow::FilmAdjustKey::FrameFwd);
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    scanflow::align_send_key(&a, scanflow::FilmAdjustKey::MicroBack);
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    scanflow::align_send_key(&a, scanflow::FilmAdjustKey::Stop);
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    scanflow::align_confirm(&a);
                });
            }
        }
        scanflow::Event::RtScan { frame } => {
            assert_eq!((frame.w, frame.h), (121, 181));
            saw_rtscan_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        _ => {}
    })
    .expect("intake prescan with manual first-frame positioning");

    assert!(saw_align.load(std::sync::atomic::Ordering::SeqCst), "must enter manual first-frame align");
    assert!(saw_rtscan.load(std::sync::atomic::Ordering::SeqCst), "must pull live 121x181 RTSCAN strips");
    let v = sent(&c);
    assert_eq!(count(&v, ec::CY_FILM_ADJUST), 3, "must send 3 CY_FILM_ADJUST 0xb440 commands: {v:?}");
    assert_eq!(count(&v, ec::FRAME_DECISION), 1, "must lock with FRAME_DECISION 0x311d after confirm");
    assert_eq!(count(&v, ec::RTSCAN_COMPLETION), 1, "must stop RTSCAN 0x310a before prescan");
    // CYA25.cbf 0xe2ce / 0x2b468..0x2b4de: FrameFwd = k3 [0,0,0,2], MicroBack = k0 [2,0,0,0], Stop = [1,1,1,1]
    assert_eq!(c.scanner.c.link.t.film_adjust_keys, vec![[0, 0, 0, 2], [2, 0, 0, 0], [1, 1, 1, 1]]);
    assert!(sh.0.lock().unwrap().roll_base.is_some(), "whole-roll prescan must compute RollBaseDensity");
}

#[test]
fn shutdown_sends_sk_stop_and_poffchk_to_power_off_sensor() {
    let mut c = ctl(MockScanner::new(), Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 100 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    // Startup itself must never send POFFCHK
    assert_eq!(count(&sent(&c), ec::POFFCHK), 0);

    // Explicit user shutdown sends SK_STOP_IND (0xb389) + POFFCHK (0x3103) to power off sensor & carrier
    c.shutdown(false).expect("clean shutdown must succeed");
    let v = sent(&c);
    assert_eq!(count(&v, ec::SK_STOP_IND), 1, "shutdown must send SK_B389 0xb389: {v:?}");
    assert_eq!(count(&v, ec::POFFCHK), 1, "shutdown must send POFFCHK 0x3103: {v:?}");
    assert_eq!(c.phase, Phase::Connected);
}

#[test]
fn idle_film_insert_is_detected_and_accepted_without_timeout() {
    let mut m = MockScanner::app();
    m.film_on_init = false;
    m.listen_manual_insert = true;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 80 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    // Carrier initially empty while idle
    let (film0, _) = c.poll_idle_film(40);
    assert!(film0.is_none(), "carrier should start empty: {film0:?}");

    // Simulate inserting a 135 film strip while sitting idle on Stage 2
    sp500_core::mock::MOCK_INSERT_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let (film1, _) = c.poll_idle_film(80);
    assert!(film1.is_some(), "idle poller must detect inserted film");

    // Configuring and accepting the already-inserted film proceeds straight to FilmIn
    c.configure(&cfg()).expect("configure");
    let accepted = c.accept_present_film().expect("accept_present_film");
    assert!(accepted.is_some(), "already-inserted film must be accepted cleanly");
    assert_eq!(c.roll_stage, sp500_core::controller::RollStage::FilmIn);
}

#[test]
fn half_frame_135h_mask_switch_calibration_and_full_roll_scan() {
    use sp500_core::payload::{finescan, prescan, ScanMask};

    let mut m = MockScanner::app();
    m.film_on_init = false;
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.frames_on_strip = 2;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 80 },
        &mut |_| {},
    );
    assert!(rep.initialized, "{}", rep.summary);
    assert_eq!(c.active_mask, ScanMask::Full135);

    // 1. Switch to 135 Half-Frame mask and calibrate (carrier empty)
    c.apply_mask_and_calibrate(ScanMask::Half135, true).expect("135H mask switch + calibrate");
    assert_eq!(c.active_mask, ScanMask::Half135);
    assert!(c.scanner.c.link.t.wrt_modes.contains(&0x0003_0001), "0x3130 must carry 0x0003 (135H) + 0x0001 (CN): {:x?}", c.scanner.c.link.t.wrt_modes);
    assert!(c.scanner.c.link.t.sk_mask_ids.contains(&2), "0xb38a must notify sk0 mask_id=2 (135H): {:?}", c.scanner.c.link.t.sk_mask_ids);
    assert_eq!(c.scanner.c.link.t.scanner_correct, vec![3], "0x311a must run mode=3 for 135H");

    // 2. Configure 135H roll, insert film, prescan (241x212) + fine scan (1704x612 -> 1703x1224 Mode 1)
    let mut rcfg = cfg();
    rcfg.mask = ScanMask::Half135;
    rcfg.resolution = scanflow::Resolution::Mode1;
    rcfg.frames = 2;
    let out_dir = std::env::temp_dir().join(format!("sp500_135h_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    rcfg.out_dir = out_dir.clone();
    c.configure(&rcfg).expect("configure 135H");

    // Simulate film insertion and confirm
    c.roll_stage = sp500_core::controller::RollStage::FilmIn;
    let sh = scanflow::new_pipeline(2);
    let mut prescan_dims = vec![];
    let mut rtscan_dims = vec![];
    c.intake_prescan(&rcfg, &sh, &mut |ev| match ev {
        scanflow::Event::Prescan { img, .. } => prescan_dims.push((img.w, img.h)),
        scanflow::Event::RtScan { frame } => rtscan_dims.push((frame.w, frame.h)),
        _ => {}
    })
    .expect("135H intake prescan");

    assert_eq!(prescan_dims, vec![(prescan::HALF_WIDTH, prescan::HALF_HEIGHT); 2], "135H prescan must be 241x212");
    assert_eq!(c.scanner.c.link.t.rtscan_dims, (121, 97), "135H RTSCAN must be 121x97");
    let _ = rtscan_dims;
    // Active crop of 241x212 must be 213x154
    let sample_135h = sp500_core::packed::Frame10 { w: 241, h: 212, rgb: vec![200u16; 241 * 212 * 3], ir: None };
    let cropped = sample_135h.crop_135_prescan_active();
    assert_eq!((cropped.w, cropped.h), (213, 154));

    // Confirm all frames and fine-scan in reverse order
    assert_eq!(scanflow::confirm_all(&sh), 2);
    let mut fine_dims = vec![];
    let saved = c.fine_worker(&rcfg, &sh, &mut |ev| {
        if let scanflow::Event::FinePreview { full_w, full_h, .. } = ev {
            fine_dims.push((full_w, full_h));
        }
    })
    .expect("135H fine scan");
    assert_eq!(saved, 2);
    assert_eq!(c.scanner.c.link.t.finescan_payloads.len(), 2);
    for p in &c.scanner.c.link.t.finescan_payloads {
        assert_eq!(finescan::ccd_dims_from_payload(p), Some((finescan::HALF_CCD_W as usize, finescan::HALF_CCD_H as usize)));
    }
    // Default orientation is 90° CW: native 1703x1224 rotates to 1224x1703
    assert_eq!(fine_dims, vec![(1224, 1703); 2], "Mode 1 135H fine output (default 90° CW) must be 1224x1703");
    let _ = std::fs::remove_dir_all(&out_dir);
}

#[test]
fn half_frame_mask_missing_surfaces_w_sp_4424_error() {
    use sp500_core::payload::ScanMask;

    let mut m = MockScanner::app();
    m.film_on_init = false;
    m.half_mask_installed = false;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 80 },
        &mut |_| {},
    );
    assert!(rep.initialized);

    let err = c.apply_mask_and_calibrate(ScanMask::Half135, true).unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("W-SP-4424"), "expected W-SP-4424 (0x0fb8) when half mask missing, got: {msg}");
    assert_eq!(c.active_mask, ScanMask::Full135, "active_mask must remain Full135 on failure");
}

#[test]
fn carrier_remove_jam_and_reinstall_reidentifies_and_services_uploads() {
    use sp500_core::payload::ScanMask;
    use sp500_core::status::ErrorCategory;

    let mut m = MockScanner::app();
    m.film_on_init = false;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 80 },
        &mut |_| {},
    );
    assert!(rep.initialized);

    // 1. Simulate film jam + carrier removed
    c.scanner.c.link.t.simulate_carrier_error(0x13ee); // Feeding of film failed (jam)
    let (_, rd_jam) = c.poll_idle_film(60);
    let rd_jam = rd_jam.unwrap();
    assert!(rd_jam.carrier_link_error);
    assert!(rd_jam.needs_carrier_recovery());
    assert_eq!(rd_jam.latest_error().unwrap().category, ErrorCategory::FilmJam);

    // 2. Simulate operator removing carrier, clearing film, installing 135H mask, and reinstalling tray
    c.scanner.c.link.t.simulate_carrier_reinstall();
    let mut prompts = vec![];
    let rd_ok = c
        .reidentify_carrier(ScanMask::Half135, true, 5_000, &mut |p| prompts.push(p.to_string()))
        .expect("carrier re-identification + 135H calibration must succeed");
    assert!(!rd_ok.carrier_link_error);
    assert!(rd_ok.carrier.unwrap().ready());
    assert!(!rd_ok.carrier_syncing);
    assert_eq!(c.active_mask, ScanMask::Half135);
    // Both autonomous 0x3128 carrier uploads (Aj.dat + Err.dat) must have been serviced with status 0
    let uploaded: Vec<&str> = c.scanner.c.link.t.upload_replies.iter().map(|(_, n, _)| n.as_str()).collect();
    assert!(uploaded.contains(&"CyA10605006Aj.dat"), "expected Aj.dat upload reply: {uploaded:?}");
    assert!(uploaded.contains(&"CyA10605006Err.dat"), "expected Err.dat upload reply: {uploaded:?}");
    assert_eq!(c.scanner.c.link.t.scanner_correct, vec![3]);
}

#[test]
fn error_scn_table_decodes_carrier_jam_mask_and_sync_codes() {
    use sp500_core::status::{lookup_error, ErrorCategory};

    assert_eq!(lookup_error(0x1388).unwrap().category, ErrorCategory::CarrierRemoved);
    assert_eq!(lookup_error(0x14b4).unwrap().category, ErrorCategory::CarrierRemoved);
    assert_eq!(lookup_error(0x13cc).unwrap().category, ErrorCategory::CarrierCoverOrLock);
    assert_eq!(lookup_error(0x13ee).unwrap().category, ErrorCategory::FilmJam);
    assert_eq!(lookup_error(0x1526).unwrap().category, ErrorCategory::FilmJam);
    assert_eq!(lookup_error(0x0fb8).unwrap().category, ErrorCategory::MaskMismatch);
    assert_eq!(lookup_error(0x1452).unwrap().category, ErrorCategory::MaskMismatch);
    assert_eq!(lookup_error(0x15ee).unwrap().category, ErrorCategory::CarrierSyncing);
    assert_eq!(lookup_error(0x3205).unwrap().category, ErrorCategory::Memory);
    for (code, id) in [(0x0cf0, "E-SP-4112"), (0x0cf2, "E-SP-4114"), (0x0fc3, "W-SP-4435"), (0x0fc4, "W-SP-4436"),
        (0x0fc5, "W-SP-4437"), (0x0fc6, "W-SP-4438"), (0x0fcc, "E-SP-4444")] {
        let e = lookup_error(code).unwrap();
        assert_eq!((e.error_id, e.category), (id, ErrorCategory::Fatal));
    }

    // Firmware PPC25_vxworks.bin Cy_Cmn_ErrMsgView film-stuck classification
    for stuck in [0x13ee, 0x153a, 0x1567, 0x15e4, 0x15f0, 0x1408, 0x1406] {
        assert!(lookup_error(stuck).unwrap().is_film_stuck(), "expected {stuck:#06x} to be film stuck");
    }
    for not_stuck in [0x1536, 0x1388, 0x15ee] {
        assert!(!lookup_error(not_stuck).unwrap().is_film_stuck(), "expected {not_stuck:#06x} NOT to be film stuck");
    }
}

#[test]
fn protocol_0x3201_never_sticks_as_active_error_and_stale_710c_does_not_abort_next_roll() {
    let mut m = MockScanner::app();
    m.film_on_init = false;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 80 },
        &mut |_| {},
    );
    assert!(rep.initialized);

    // Cold-boot RUNNINGLOG emits 0xb129 0x3201 (I-SP-3201); it is transient and must NOT appear in active_errors.
    let rd = rep.readiness.expect("readiness");
    assert!(
        rd.active_errors.iter().all(|e| e.code != 0x3201),
        "transient 0x3201 must not pollute active_errors: {:?}",
        rd.active_errors
    );
    assert!(!rd.needs_carrier_recovery());

    // Inject a stale cancelled 0x710c status=1 reply (as left behind after PRESCAN_CANCEL 0x310d) into inbox,
    // then run a fresh roll: prescan_whole_roll must discard the stale 0x710c and prescan all frames cleanly.
    let stale_payload = sp500_core::payload::Builder::new(0x3201, 0x3101).u32(1).pad_to(20).finish();
    c.scanner.c.inbox.push_back(sp500_core::edb::Edb {
        sid: 0x3201,
        did: 0x3101,
        ec: 0x710c,
        payload: stale_payload,
    });

    let mut cf = cfg();
    cf.frames = 3;
    c.configure(&cf).unwrap();
    c.scanner.c.link.t.film_insert_after_prompt = Some(std::time::Duration::from_millis(40));
    c.await_film_insert(2000, &mut |_| {}).unwrap();
    let sh = sp500_core::scanflow::new_pipeline(3);
    let mut prescanned = 0usize;
    c.intake_prescan(&cf, &sh, &mut |e| {
        if matches!(e, sp500_core::scanflow::Event::Prescan { .. }) {
            prescanned += 1;
        }
    })
    .expect("stale 0x710c in inbox must be discarded and next roll must prescan cleanly");
    assert_eq!(prescanned, 3);
}

#[test]
fn per_frame_represcan_shifts_preview_and_finescan_concurrently() {
    use sp500_core::{capture, safety, scanflow, session};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir().join(format!("sp500_represcan_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut m = MockScanner::app().with_frames_on_strip(3);
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.real_wire_finescan_ccd = Some((72, 48));

    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 3,
        settle_ms: 40,
        film_wait_ms: 150,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(3);
    let represcan_events: Arc<Mutex<Vec<(u32, i32, Vec<u16>)>>> = Arc::new(Mutex::new(vec![]));
    let orig_prescans: Arc<Mutex<Vec<(u32, Vec<u16>)>>> = Arc::new(Mutex::new(vec![]));
    let rp_ev_w = represcan_events.clone();
    let orig_w = orig_prescans.clone();
    let sh_w = sh.clone();
    let cfg_w = cfg.clone();

    let handle = std::thread::spawn(move || {
        let mut s = scanflow::Scanner::new(session::EdbClient::with(
            m,
            safety::Policy { allow_hw: true, ..safety::Policy::read_only() },
            capture::CaptureLog::memory(),
        ));
        let mut emit = |e: scanflow::Event| match e {
            scanflow::Event::Prescan { frame, img, .. } => {
                orig_w.lock().unwrap().push((frame, img.rgb));
            }
            scanflow::Event::RePrescan { frame, img, shift_001mm } => {
                rp_ev_w.lock().unwrap().push((frame, shift_001mm, img.rgb));
            }
            _ => {}
        };
        scanflow::prescan_roll(&mut s, &cfg_w, &sh_w, &mut emit).unwrap();
        let saved = scanflow::fine_worker(&mut s, &cfg_w, &sh_w, &mut emit).unwrap();
        (saved, s.c.link.t)
    });

    // Wait for prescan_done
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sh.0.lock().unwrap().prescan_done {
        assert!(Instant::now() < deadline, "timed out waiting for prescan_done");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Request paced per-frame shift on frame 3 (+0.50 mm = +50) while fine_worker is waiting
    assert!(scanflow::request_represcan(&sh, 3, 50));
    // Wait until frame 3 re-prescan finishes
    let deadline = Instant::now() + Duration::from_secs(5);
    while scanflow::is_represcan_busy(&sh) {
        assert!(Instant::now() < deadline, "timed out waiting for frame 3 represcan");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Request per-frame shift on frame 1 (-2.00 mm = -200) — e.g. selected in 6-pic view!
    assert!(scanflow::request_represcan(&sh, 1, -200));
    let deadline = Instant::now() + Duration::from_secs(5);
    while scanflow::is_represcan_busy(&sh) {
        assert!(Instant::now() < deadline, "timed out waiting for frame 1 represcan");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Confirm all frames so fine_worker completes in reverse order (3, 2, 1)
    assert_eq!(scanflow::confirm_all(&sh), 3);
    // Locked frames must refuse further re-prescan requests
    assert!(!scanflow::request_represcan(&sh, 3, 100));

    let (saved, mock_after) = handle.join().expect("worker panicked");
    assert_eq!(saved, 3);
    assert_eq!(mock_after.represcan_requests, vec![(3, 50), (1, -200)]);
    // Absolute per-frame offsets from Frame_Table[frame].pos (CYA25 0x0204d8): F3=+50, F2=0, F1=-200
    assert_eq!(mock_after.finescan_shifts, vec![(3, 50), (2, 0), (1, -200)]);
    assert_eq!(mock_after.pending_blocks(), 0, "all CMM blocks from prescan, represcan, and finescan must be released");

    // Verify shifted preview pixels actually changed compared to original prescan
    let orig = orig_prescans.lock().unwrap();
    let rps = represcan_events.lock().unwrap();
    assert_eq!(rps.len(), 2);
    assert_eq!(rps[0].0, 3);
    assert_eq!(rps[0].1, 50);
    let orig_f3 = &orig.iter().find(|(f, _)| *f == 3).unwrap().1;
    assert_ne!(&rps[0].2, orig_f3, "shifted frame 3 prescan image must differ from unshifted original");
    assert_eq!(rps[1].0, 1);
    assert_eq!(rps[1].1, -200);
    let orig_f1 = &orig.iter().find(|(f, _)| *f == 1).unwrap().1;
    assert_ne!(&rps[1].2, orig_f1, "shifted frame 1 prescan image must differ from unshifted original");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_frame_shift_sends_zero_represcans_and_applies_on_finescan() {
    let dir = std::env::temp_dir().join(format!("sp500_deferred_shift_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut m = MockScanner::app().with_frames_on_strip(3);
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.real_wire_finescan_ccd = Some((72, 48));

    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 3,
        settle_ms: 40,
        film_wait_ms: 150,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(3);
    let mut s = scanflow::Scanner::new(EdbClient::with(
        m,
        Policy { allow_hw: true, ..Policy::read_only() },
        CaptureLog::memory(),
    ));
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |_| {}).unwrap();

    // Store deferred frame shifts on frames 2 & 1 (preview-only; zero scanner commands sent!)
    assert!(scanflow::set_frame_shift(&sh, 2, -150));
    assert!(scanflow::set_frame_shift(&sh, 1, 200));
    assert_eq!(scanflow::confirm_all(&sh), 3);
    // Locked frames must refuse further shift updates
    assert!(!scanflow::set_frame_shift(&sh, 2, 0));

    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |_| {}).unwrap();
    assert_eq!(saved, 3);
    assert!(
        s.c.link.t.represcan_requests.is_empty(),
        "deferred preview shift must never interrupt fine scanning with 0x310f re-prescans"
    );
    // Absolute per-frame offsets from Frame_Table[frame].pos (CYA25 0x0204d8): F3=0, F2=-150, F1=+200
    assert_eq!(s.c.link.t.finescan_shifts, vec![(3, 0), (2, -150), (1, 200)]);
    assert_eq!(s.c.link.t.pending_blocks(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apply_afc_feed_and_resumed_startup_send_3440_and_fixed_feed_mode() {
    let mut m = MockScanner::app_already_initialized();
    m.film_on_init = false;
    let mut c = ScannerController::from_transport(
        m,
        Policy::read_only(),
        CaptureLog::memory(),
        Arming { allow_hw: true, start_app: true },
    );
    let mut opts = StartupOptions::default();
    opts.scan.afc_feed = (3795, 1900);
    opts.scan.fixed_feed_mode = true;
    opts.calibrate = false;
    let rep = c.startup(&opts, &mut |_| {});
    assert!(rep.initialized && rep.resumed);
    assert_eq!(c.active_afc_feed, (3795, 1900));
    assert!(c.active_fixed_feed);

    // Verify 0x3440 was sent on resumed startup with 3795 / 1900
    let feed_req = c
        .scanner
        .c
        .link
        .t
        .carrier_requests
        .iter()
        .find(|(ec, _)| *ec == ec::CY_AFC_FEED)
        .expect("resumed startup should send 0x3440 CY_AFC_FEED");
    assert_eq!(u16::from_be_bytes([feed_req.1[4], feed_req.1[5]]), 3795);
    assert_eq!(u16::from_be_bytes([feed_req.1[6], feed_req.1[7]]), 1900);

    // Verify WRT_MODE +0x08 == 1 (fixed feed)
    let wm = c
        .scanner
        .c
        .link
        .t
        .wrt_mode_payloads
        .last()
        .expect("resumed startup should send WRT_MODE");
    assert_eq!(u16::from_be_bytes([wm[8], wm[9]]), 1);

    // Live idle update while initialized
    c.scanner.c.policy.allow_hw = true;
    c.apply_afc_feed(3800, 1905, false).unwrap();
    assert_eq!(c.active_afc_feed, (3800, 1905));
    assert!(!c.active_fixed_feed);
    let feed_reqs: Vec<&Vec<u8>> = c
        .scanner
        .c
        .link
        .t
        .carrier_requests
        .iter()
        .filter(|(ec, _)| *ec == ec::CY_AFC_FEED)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(feed_reqs.len(), 2);
    assert_eq!(u16::from_be_bytes([feed_reqs[1][4], feed_reqs[1][5]]), 3800);
    assert_eq!(u16::from_be_bytes([feed_reqs[1][6], feed_reqs[1][7]]), 1905);
    let wm2 = c.scanner.c.link.t.wrt_mode_payloads.last().unwrap();
    assert_eq!(u16::from_be_bytes([wm2[8], wm2[9]]), 0);
}

#[test]
fn bobach_85_auto_centers_residual_y_offset_via_finescan_motor_shift() {
    let dir = std::env::temp_dir().join(format!("sp500_bobach_center_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut m = MockScanner::app().with_frames_on_strip(1);
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.real_wire_finescan_ccd = Some((72, 48));

    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 1,
        mag_rate_pct: 85,
        auto_center_frame: true,
        settle_ms: 40,
        film_wait_ms: 150,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(1);
    let mut s = scanflow::Scanner::new(EdbClient::with(
        m,
        Policy { allow_hw: true, ..Policy::read_only() },
        CaptureLog::memory(),
    ));
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |_| {}).unwrap();

    // Simulate a prescan whose frame is shifted +40 CCD Y px (+1.04 mm) on Bobach 85%
    {
        let mut g = sh.0.lock().unwrap();
        let (_, auto_shift) = cfg.split_vertical_centering((0, 40));
        g.frames[0].center_offset_ccd = (0, 40);
        g.frames[0].frame_shift = auto_shift;
    }
    assert_eq!(scanflow::confirm_all(&sh), 1);
    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |_| {}).unwrap();
    assert_eq!(saved, 1);
    // 40 / 38.4 * 100 = +104 (+1.04 mm) must reach 0x3110 +0x10!
    assert_eq!(s.c.link.t.finescan_shifts, vec![(1, 104)]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn startup_always_sends_wrt_mode_with_active_film_mode() {
    let mut c = ScannerController::from_transport(
        MockScanner::app(),
        Policy::read_only(),
        CaptureLog::memory(),
        Arming { allow_hw: true, start_app: true },
    );
    let mut opts = sp500_core::controller::StartupOptions::default();
    opts.calibrate = false;
    opts.scan.film = scanflow::FilmType::ColorNeg;
    let rep = c.startup(&opts, &mut |_| {});
    assert!(rep.initialized);
    assert!(c.film_mode_synced);
    assert_eq!(c.active_film, scanflow::FilmType::ColorNeg);
    let last_wm = c.scanner.c.link.t.wrt_mode_payloads.last().expect("startup must send WRT_MODE");
    let film_word = u16::from_be_bytes([last_wm[6], last_wm[7]]);
    assert_eq!(film_word, 1, "ColorNeg must send film_mode=1 right after INITIALIZE");

    // Switching to ColorPos (Slide) sends film_mode=2
    c.apply_film_mode(sp500_core::payload::ScanMask::Full135, scanflow::FilmType::ColorPos).unwrap();
    let slide_wm = c.scanner.c.link.t.wrt_mode_payloads.last().unwrap();
    assert_eq!(u16::from_be_bytes([slide_wm[6], slide_wm[7]]), 2);
}

#[test]
fn frame_execution_w2_zero_enters_manual_first_frame_align() {
    let mut m = MockScanner::app().with_frames_on_strip(1);
    m.real_wire_prescan = true;
    m.fail_auto_frame_search_w2_zero = true;
    let mut s = scanflow::Scanner::new(EdbClient::with(
        m,
        Policy { allow_hw: true, ..Policy::read_only() },
        CaptureLog::memory(),
    ));
    let mut cfg = scanflow::QuickScanConfig::default();
    cfg.film = scanflow::FilmType::ColorPos;
    cfg.manual_first_frame = false;
    let align = scanflow::new_frame_align();
    let align_tx = align.clone();
    let confirm_thread = std::thread::spawn(move || {
        for _ in 0..80 {
            if align_tx.0.lock().unwrap().active {
                scanflow::align_confirm(&align_tx);
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    });
    let mut saw_align_prompt = false;
    s.intake_prepare_film_with_align(&cfg, Some(&align), &mut |e| {
        if matches!(e, scanflow::Event::FrameAlignRequired { auto_failed: true, .. }) {
            saw_align_prompt = true;
        }
    })
    .expect("w2==0 manual align must complete cleanly when confirmed");
    assert!(confirm_thread.join().unwrap(), "manual align loop was never activated");
    assert!(saw_align_prompt, "0x711b status=0 w2=0 must emit FrameAlignRequired");
}

#[test]
fn startup_resumed_syncs_mask_before_first_scan_and_recovers_stale_rtscan() {
    let mut m = MockScanner::app_already_initialized().with_upload_demo().with_frames_on_strip(1);
    m.film_on_init = false;
    // Simulate a previous session that closed without sending RTSCAN_COMPLETION 0x310a.
    m.rtscan_active = true;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });

    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep.initialized && rep.resumed, "expected resumed startup: {}", rep.summary);
    assert_eq!(
        c.scanner.c.link.t.sk_starts, 1,
        "resumed startup must send NoticeMask2Gmb 0xb38a while carrier is empty"
    );
    assert_eq!(
        c.scanner.last_notified_mask,
        Some(sp500_core::payload::ScanMask::Full135)
    );

    let sh = scanflow::new_pipeline(1);
    let mut cf = cfg();
    cf.frames = 1;
    c.prescan_roll(&cf, &sh, &mut |_| {})
        .expect("first scan on resumed session must recover stale rtscan and succeed");
    assert_eq!(
        c.scanner.c.link.t.sk_starts, 1,
        "first scan after resume must NOT send a duplicate 0xb38a mid-intake with film loaded"
    );
    assert!(
        c.scanner.c.link.t.rtscan_stops >= 2,
        "expected stale RTSCAN recovery stop (0x310a) before retrying 0x3107 plus normal exit stop"
    );
    assert_eq!(
        c.scanner.c.link.t.rtscan_starts, 1,
        "expected 0x3107 retry to succeed once stale RTSCAN was cleared"
    );
}

#[test]
fn startup_retries_runninglog_once_on_timeout_and_resumes_session() {
    let mut m = MockScanner::app_already_initialized().with_upload_demo();
    m.drop_runninglog_replies = 1;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    c.scanner.c.link.msg_timeout_ms = 200;

    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep.initialized, "expected retry to recover session: {}", rep.summary);
    assert!(rep.resumed, "expected resumed session after RUNNINGLOG retry");
    assert!(rep.ready_for_prescan);
    let v = sent(&c);
    assert_eq!(count(&v, ec::RUNNINGLOG), 2, "expected 2 RUNNINGLOG attempts: {v:?}");
    assert_eq!(count(&v, ec::PWRON), 0, "resumed session must not send PWRON: {v:?}");

    // Two dropped replies -> cleanly fails after exactly 2 attempts.
    let mut m2 = MockScanner::app_already_initialized().with_upload_demo();
    m2.drop_runninglog_replies = 2;
    let mut c2 = ctl(m2, Arming { allow_hw: true, start_app: true });
    c2.scanner.c.link.msg_timeout_ms = 200;
    let rep2 = c2.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(!rep2.initialized, "expected failure when both RUNNINGLOG attempts time out");
    assert_eq!(count(&sent(&c2), ec::RUNNINGLOG), 2, "expected exactly 2 RUNNINGLOG attempts");
}

#[test]
fn xpan_end_to_end_survey_prescan_and_finescan_stitch() {
    use sp500_core::payload::{finescan, ScanMask};
    use sp500_core::scanflow::{Event, Format, Resolution};

    let out_dir = std::env::temp_dir().join(format!("sp500-xpan-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);

    let mut m = MockScanner::app().with_upload_demo();
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.mock_xpan_strip = true;
    m.mock_xpan_frames = 3;

    let mut c = ctl(m, Arming { allow_hw: true, start_app: false });
    assert!(connect(&mut c));

    let mut scfg = cfg();
    scfg.mask = ScanMask::XPan135;
    scfg.resolution = Resolution::Mode0; // Fast 1-shot fine scan (`1751×2735` per half -> stitched `~5040×1751`)
    scfg.format = Format::Jpeg;
    scfg.out_dir = out_dir.clone();
    scfg.eject_at_end = true;
    scfg.ir_scratch = sp500_core::packed::IrScratchStrength::Off;
    scfg.auto_lightexp = true;

    let rep = c.prepare(&ProbeOptions { listen_ms: 50, stage_wait_ms: 200, query_timeout_ms: 500, app_wait_ms: 300, followup_ms: 50, scan: scfg.clone(), watch_ms: 0, ..Default::default() }, &mut |_| {});
    assert!(rep.initialized, "prepare failed: {:?}", rep.steps);

    // Verify WRT_MODE (135F = 0x0000, fixed_feed = 0 = optical border detection)
    let last_wrt = c.scanner.c.link.t.wrt_mode_payloads.last().expect("expected WRT_MODE 0x3130");
    assert_eq!(u16::from_be_bytes([last_wrt[4], last_wrt[5]]), 0x0000, "XPan must use 135F physical mask word");
    assert_eq!(u16::from_be_bytes([last_wrt[8], last_wrt[9]]), 0, "XPan must use optical border detection (fixed_feed=0)");

    // Prescan optical lock + 1 phase probe + minimal half-reuse stitch
    let sh = scanflow::new_pipeline(scfg.frames);
    let mut prescan_dims = Vec::new();
    c.prescan_roll(&scfg, &sh, &mut |ev| {
        if let Event::Prescan { frame, img, .. } = ev {
            prescan_dims.push((frame, img.w, img.h));
        }
    }).expect("XPan prescan_roll failed");
    assert_eq!(prescan_dims.len(), 3, "expected 3 detected XPan frames, got {prescan_dims:?}");
    for &(f, w, h) in &prescan_dims {
        let aspect = (h.max(w) as f64) / (h.min(w) as f64);
        assert!((2.65..=2.76).contains(&aspect), "prescan frame {f} ({w}x{h}) aspect={aspect:.3} out of 65:24 range");
    }

    // Optical half-reuse: 1 phase probe (+32.50 mm) + up to N (3) missing halves <= 4 calls!
    let rp_count = c.scanner.c.link.t.represcan_requests.len();
    assert!(rp_count <= 4, "expected <= 4 0x310f calls with optical half-reuse, got {rp_count}");

    // Confirm all 3 frames & run reverse-order paired fine scan + stitch
    assert_eq!(scanflow::confirm_all(&sh), 3);
    let mut saved_paths = Vec::new();
    let saved = scanflow::fine_worker(&mut c.scanner, &scfg, &sh, &mut |ev| {
        if let Event::Saved { path, .. } = ev {
            saved_paths.push(path);
        }
    }).expect("XPan fine_worker failed");
    assert_eq!(saved, 3, "expected 3 saved XPan frames");

    // Verify 3 exported JPEGs with panoramic aspect ratio
    let jpgs: Vec<_> = saved_paths.iter().filter(|p| p.extension().and_then(|s| s.to_str()) == Some("jpg")).collect();
    assert_eq!(jpgs.len(), 3, "expected 3 JPEGs, got {jpgs:?}");
    let mut fine_dims = Vec::new();
    for p in &jpgs {
        let img = image::open(p).expect("decode stitched JPEG");
        let (w, h) = (img.width(), img.height());
        let aspect = (w.max(h) as f64) / (w.min(h) as f64);
        assert!((2.65..=2.76).contains(&aspect), "fine JPEG {} ({w}x{h}) aspect={aspect:.3} out of 65:24 range", p.display());
        fine_dims.push((w, h));
    }
    let (w0, h0) = fine_dims[0];
    for &(w, h) in &fine_dims[1..] {
        assert!((w as i32 - w0 as i32).abs() <= 2 && (h as i32 - h0 as i32).abs() <= 2,
            "all XPan frames must have consistent dimensions, got {fine_dims:?}");
    }

    // Verify 6 fine-scan payloads (2 per frame) and identical Lightexp across both halves of each frame
    let fs_payloads = &c.scanner.c.link.t.finescan_payloads;
    assert_eq!(fs_payloads.len(), 6, "expected 6 0x3110 payloads (3 XPan × 2 halves)");
    for pair in fs_payloads.chunks_exact(2) {
        let exp_of = |p: &[u8]| [
            u32::from_be_bytes(p[finescan::LIGHTEXP_R..finescan::LIGHTEXP_R + 4].try_into().unwrap()),
            u32::from_be_bytes(p[finescan::LIGHTEXP_G..finescan::LIGHTEXP_G + 4].try_into().unwrap()),
            u32::from_be_bytes(p[finescan::LIGHTEXP_B..finescan::LIGHTEXP_B + 4].try_into().unwrap()),
        ];
        assert_eq!(exp_of(&pair[0]), exp_of(&pair[1]), "both halves of an XPan frame must share identical Lightexp");
    }

    // Verify AF slot was within valid survey slot range (1..=survey_slots) and clean eject occurred
    let survey_slots = sh.0.lock().unwrap().frames[0].xpan_geom.unwrap().survey_slots;
    for &af_f in &c.scanner.c.link.t.af_executions {
        assert!((1..=survey_slots).contains(&af_f), "AF frame {af_f} outside survey slot range 1..={survey_slots}");
    }
    assert!(sent(&c).contains(&ec::FILMEJECT), "expected FILMEJECT at end of roll");

    let _ = std::fs::remove_dir_all(&out_dir);
}

#[test]
fn film_stuck_mid_roll_blocks_next_roll_until_carrier_removed_cleared_and_reidentified() {
    use sp500_core::edb::Edb;
    use sp500_core::Error;
    use sp500_core::ids;
    use sp500_core::payload::ScanMask;

    let mut m = MockScanner::app();
    m.film_on_init = false;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let rep = c.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 80 },
        &mut |_| {},
    );
    assert!(rep.initialized);

    // 1. Simulate a seated film jam (carrier_link_error == false, c.ready() == true, 0xb129 0x13ee)
    c.scanner.c.link.t.simulate_film_jam(0x13ee);
    assert!(!c.scanner.c.link.t.carrier_link_error);
    let (_film, rd) = c.poll_idle_film(150);
    let rd = rd.expect("readiness after film jam");
    assert!(rd.film_jam_active, "expected film_jam_active after seated 0x13ee");
    assert!(!rd.carrier_removed_since_jam, "carrier has not been removed yet");
    assert!(rd.needs_carrier_recovery(), "expected needs_carrier_recovery");
    assert!(c.carrier_recovery_required, "controller must latch carrier_recovery_required");

    // 2. An extra seated 0xb105 (ready + film inside) must NOT wipe film_jam_active
    let mut st = vec![0x32, 0x01, 0x31, 0x01];
    st.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, 0x12, 0x01, 0x20, 0x14,
        0x52, 0x10, 0x00, 0x00, 0xff, 0xff, 0x00, 0x0e,
        0x10, 0x60, 0x50, 0x06, 0x00, 0x52, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00,
    ]);
    st.resize(0x44, 0);
    st[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
    c.scanner.c.inbox.push_back(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
    let (_film2, rd2) = c.poll_idle_film(120);
    let rd2 = rd2.expect("readiness after extra seated b105");
    assert!(rd2.film_jam_active, "seated ready b105 must NOT clear film_jam_active");
    assert!(rd2.needs_carrier_recovery());

    // 3. Starting next roll, preflight, and calibrating must all hard-refuse
    assert!(matches!(c.accept_present_film(), Err(Error::Refused(_))));
    let mut pcfg = cfg();
    pcfg.prescan_force = true;
    assert!(matches!(c.scanner.prescan_preflight(&pcfg), Err(Error::Refused(_))));
    assert!(matches!(c.calibrate(), Err(Error::Refused(_))));

    // 4. Attempting to re-identify while carrier has NOT been removed must refuse/timeout
    let res_premature = c.reidentify_carrier(ScanMask::Full135, false, 300, &mut |_| {});
    assert!(res_premature.is_err(), "reidentify must not succeed before carrier removal");
    assert!(c.carrier_recovery_required);

    // 5. Physically remove carrier (0x1388) -> poll records carrier_removed_since_jam
    c.scanner.c.link.t.simulate_carrier_error(0x1388);
    let (_film3, rd3) = c.poll_idle_film(150);
    let rd3 = rd3.expect("readiness after carrier removal");
    assert!(rd3.carrier_removed_since_jam, "removing carrier must set carrier_removed_since_jam");
    assert!(rd3.needs_carrier_recovery(), "still needs recovery until reinstalled empty");

    // 6. Reinstall empty carrier -> services both 0x3128 uploads, clears recovery lock, ready for next roll
    c.scanner.c.link.t.simulate_carrier_reinstall();
    let final_rd = c
        .reidentify_carrier(ScanMask::Full135, false, 5_000, &mut |_| {})
        .expect("reidentify after empty reinstall should succeed");
    assert!(!c.carrier_recovery_required, "recovery lock must clear after confirmed empty reinstall");
    assert!(final_rd.is_normal_for_next_roll(), "expected normal for next roll: {final_rd:?}");
    assert!(final_rd.carrier_empty_and_ready(), "expected carrier empty and ready: {final_rd:?}");
    assert!(!final_rd.film_jam_active);
    let uploads = c.scanner.c.link.t.log.iter().filter(|l| l.contains("UPLOAD")).count();
    assert!(uploads >= 2, "expected both 0x3128 carrier uploads to be serviced, log count={uploads}");
}

/// 1.5.1 sent zeros here, and the scanner then reported a blank setup date.
#[test]
fn initialize_sends_the_saved_values_of_the_connected_unit() {
    use sp500_core::idfile::{save_unit_file, synthetic, Date, IdFile};
    let dir = std::env::temp_dir().join(format!("sp500-ctl-units-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let run = |unit_dir: Option<&std::path::Path>| {
        let mut c = ctl(MockScanner::app().with_upload_demo(), Arming { allow_hw: true, start_app: false });
        let scan = QuickScanConfig { unit_dir: unit_dir.map(Into::into), ..cfg() };
        let rep = c.startup(&StartupOptions { scan, calibrate: false, auto_start_app: false, listen_ms: 50 }, &mut |_| {});
        (c, rep.initialized)
    };
    let reported = |c: &Ctl| IdFile::decode(&c.scanner.c.uploads.last().unwrap().bytes).unwrap().set_date;

    let (c, ok) = run(None);
    assert!(ok && !reported(&c).is_set(), "zeros blank the date");
    let (c, ok) = run(Some(&dir));
    assert!(ok && !reported(&c).is_set(), "nothing saved yet: unchanged behaviour");

    save_unit_file(&dir, &synthetic()).unwrap();
    let (c, ok) = run(Some(&dir));
    assert!(ok);
    assert_eq!(reported(&c), Date { y: 2002, m: 4, d: 5 });
    // oids, A, B, counters 1000 / 800 / 10 / 50, flag 0, 2002-04-05: layout of docs/VMWARE_LOG_TRACE_DECODED.md #67
    let words = [0x3101_3201u32, 0, 0, 1000, 800, 10, 50, 0, 0x07d2_0405];
    assert_eq!(c.scanner.c.link.t.init_payloads, vec![words.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>()]);

    // a damaged file must stop startup, not fall back to zeros
    std::fs::write(dir.join("3100001.bin"), b"damaged").unwrap();
    let (c, ok) = run(Some(&dir));
    assert!(!ok);
    assert_eq!(count(&sent(&c), ec::INITIALIZE), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn synthetic_b10e(tag_a: u32, tag_b: u32, size: u32, film_end: u32) -> sp500_core::edb::Edb {
    use sp500_core::{ec, edb::Edb, ids};
    let mut p = vec![0u8; 0x188];
    p[0..2].copy_from_slice(&ids::oid::GMB_MAIN.to_be_bytes());
    p[2..4].copy_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
    p[0x0c..0x10].copy_from_slice(&1u32.to_be_bytes());
    for (off, tag) in [(0x10usize, tag_a), (0x2cusize, tag_b)] {
        if tag != 0 {
            p[off..off + 4].copy_from_slice(&tag.to_be_bytes());
            p[off + 4..off + 8].copy_from_slice(&1u32.to_be_bytes());
            p[off + 8..off + 12].copy_from_slice(&size.to_be_bytes());
        }
    }
    p[0x180..0x184].copy_from_slice(&film_end.to_be_bytes());
    Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_PRESCAN_COMPLETION, p)
}

#[test]
fn cmm_buffers_released_on_prescan_abort_and_stale_inbox() {
    use sp500_core::edb::Edb;
    use sp500_core::Error;
    use sp500_core::ids;

    let mut m = MockScanner::app().with_frames_on_strip(2);
    let blk_sz = (241 * 384 * 6) as u32;
    let tag_a = 0x0100_00a1;
    let tag_b = 0x0100_00a2;
    let tag_c = 0x0100_00a3;
    m.blocks.insert(tag_a, vec![0u8; blk_sz as usize]);
    m.blocks.insert(tag_b, vec![0u8; blk_sz as usize]);
    m.blocks.insert(tag_c, vec![0u8; blk_sz as usize]);

    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    assert!(c.startup(&StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 60 }, &mut |_| {}).initialized);

    let mut cf = cfg();
    cf.frames = 2;
    c.scanner.c.policy.allow_hw = true;
    c.scanner.intake_prepare_film(&cf, &mut |_| {}).unwrap();
    let sh = sp500_core::scanflow::new_pipeline(2);

    // 1. Stale 0xb10e completion (with Area A + Area B) in inbox must be pulled & released via DTM before next prescan
    c.scanner.c.inbox.push_back(synthetic_b10e(tag_a, tag_b, blk_sz, 0));
    c.scanner.prescan_whole_roll(&cf, false, &sh, &mut |_| {}).unwrap();
    assert!(!c.scanner.c.link.t.blocks.contains_key(&tag_a), "stale Area A CMM block must be released");
    assert!(!c.scanner.c.link.t.blocks.contains_key(&tag_b), "stale Area B CMM block must be released");

    // 2. Carrier fault during prescan must release any remaining buffered 0xb10e completion arriving over the wire
    let mut fault = vec![0u8; 8];
    fault[0..2].copy_from_slice(&0x3401u16.to_be_bytes());
    fault[2..4].copy_from_slice(&0x3101u16.to_be_bytes());
    fault[4..6].copy_from_slice(&0x3401u16.to_be_bytes());
    fault[6..8].copy_from_slice(&0x13eeu16.to_be_bytes());
    c.scanner.c.link.t.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, fault));
    c.scanner.c.link.t.send_edb(synthetic_b10e(tag_c, 0, blk_sz, 1));
    let err = c.scanner.prescan_whole_roll(&cf, false, &sh, &mut |_| {}).unwrap_err();
    assert!(matches!(err, Error::Refused(ref s) if s.contains("W-SP-7040")), "expected W-SP-7040 abort, got {err:?}");
    assert!(!c.scanner.c.link.t.blocks.contains_key(&tag_c), "aborted 0xb10e CMM block must be released");
}

#[test]
fn w_sp_7001_clears_stale_film_and_b12a_clears_link_error_when_ready() {
    use sp500_core::edb::Edb;
    use sp500_core::ids;

    let mut m = MockScanner::app();
    m.film_on_init = false;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    assert!(c.startup(&StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 60 }, &mut |_| {}).initialized);

    // Film was reported, then carrier tray was pulled (0xb129 0x1388 W-SP-7001)
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_FILM_135, vec![]));
    assert!(c.film_present_now().is_some());
    let disp_7001 = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x01, 0x13, 0x88];
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, disp_7001.clone()));
    assert!(c.film_present_now().is_none(), "W-SP-7001 must clear stale film_present_now()");
    assert!(c.readiness_now().unwrap().carrier_link_error);

    // Carrier reports ready 0xb105 while 0x1388 display lingers, then 0xb12a clears 0x1388 -> carrier_link_error clears
    let mut st = vec![0x32, 0x01, 0x31, 0x01];
    st.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, 0x12, 0x01, 0x00, 0x14,
        0x02, 0x10, 0x00, 0x00, 0xff, 0xff, 0x00, 0x0e,
        0x10, 0x60, 0x50, 0x06, 0x00, 0x52, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00,
    ]);
    st.resize(0x44, 0);
    st[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, disp_7001.clone()));
    assert!(c.readiness_now().unwrap().carrier_link_error);
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_CLEAR, disp_7001));
    let rd = c.readiness_now().unwrap();
    assert!(!rd.carrier_link_error, "0xb12a clear when carrier is ready must clear carrier_link_error");
    assert!(rd.active_errors.is_empty());
}

#[test]
fn frame_execution_aborts_immediately_on_carrier_fault_and_stops_rtscan() {
    use sp500_core::edb::Edb;
    use sp500_core::Error;
    use sp500_core::ids;

    let mut m = MockScanner::app();
    m.film_on_init = false;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    assert!(c.startup(&StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 60 }, &mut |_| {}).initialized);

    // Queue a carrier fault during FRAME_EXECUTION (0x311b) wait: must abort fast & still send RTSCAN_COMPLETION (0x310a)
    let mut cf = cfg();
    cf.frames = 2;
    let fault = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x01, 0x13, 0xee];
    c.scanner.c.inbox.push_back(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, fault));
    c.scanner.c.policy.allow_hw = true;
    let t0 = std::time::Instant::now();
    let err = c.scanner.intake_prepare_film_with_align(&cf, None, &mut |_| {}).unwrap_err();
    assert!(t0.elapsed() < std::time::Duration::from_secs(5), "0x311b must abort promptly on carrier fault");
    assert!(matches!(err, Error::Refused(ref s) if s.contains("W-SP-7040")), "expected W-SP-7040, got {err:?}");
    assert_eq!(c.scanner.c.link.t.rtscan_stops, 1, "RTSCAN_COMPLETION 0x310a must always run on abort");
}

#[test]
fn mfc_10ar_startup_skips_afc_feed_and_sends_mfc_mask_id() {
    let mut m = MockScanner::mfc_10ar();
    m.mfc_mask_raw = 0x08; // 135 Mount -> 0x000c
    m.carrier_block = m.build_mfc_carrier_block(false);
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let opts = StartupOptions { scan: cfg(), calibrate: true, auto_start_app: true, listen_ms: 60 };
    let rep = c.startup(&opts, &mut |_| {});
    assert!(rep.initialized);
    assert!(!rep.calibrated, "startup calibration must be skipped while MFC holder is installed");
    assert!(c.scanner.is_mfc());
    assert!(c.scanner.c.link.t.carrier_requests.iter().all(|(ec, _)| *ec != ec::CY_AFC_FEED), "MFC startup must skip 0x3440");
    assert!(c.scanner.c.link.t.sk_mask_ids.contains(&0x000c), "expected MFC Mount 0xb38a mask ID 0x000c");
    assert!(c.scanner.c.link.t.scanner_correct.is_empty(), "must not send 0x311a with MFC holder installed");
}

#[test]
fn mfc_10ar_calibration_requires_holder_removed_and_uses_mode_2() {
    use sp500_core::edb::Edb;
    use sp500_core::ids;

    let mut m = MockScanner::mfc_10ar();
    m.mfc_mask_raw = 0x10; // 135F holder installed -> refuse calibration
    m.carrier_block = m.build_mfc_carrier_block(false);
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let opts = StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 60 };
    assert!(c.startup(&opts, &mut |_| {}).initialized);
    assert!(c.calibrate_for_mask(sp500_core::payload::ScanMask::Full135).is_err());

    // Remove film holder (raw 0x00) -> mode 2 allowed
    let mut st = vec![0u8; 0x44];
    st[4..0x20].copy_from_slice(&[
        0, 0, 0, 0, 0x22, 0x01, 0, 0, 0, 0, 0x00, 0x50, 0xff, 0xff, 0x00, 0x0e,
        0x80, 0x80, 0x17, 0x09, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    c.scanner.c.link.t.mfc_mask_raw = 0x00;
    c.scanner.c.link.t.carrier_block = c.scanner.c.link.t.build_mfc_carrier_block(false);
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
    c.calibrate_for_mask(sp500_core::payload::ScanMask::Full135).unwrap();

    // Calibration plate (raw 0x0c) -> mode 2 allowed
    let mut st2 = vec![0u8; 0x44];
    st2[4..0x20].copy_from_slice(&[
        0, 0, 0, 0, 0x22, 0x01, 0, 0, 0, 0, 0x60, 0x40, 0xff, 0xff, 0x00, 0x0e,
        0x80, 0x80, 0x17, 0x09, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    c.scanner.c.link.t.mfc_mask_raw = 0x0c;
    c.scanner.c.link.t.carrier_block = c.scanner.c.link.t.build_mfc_carrier_block(false);
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st2));
    c.calibrate_for_mask(sp500_core::payload::ScanMask::Half135).unwrap();
    assert_eq!(c.scanner.c.link.t.scanner_correct, vec![2, 2]);
}

#[cfg(feature = "export")]
#[test]
fn mfc_10ar_manual_multi_frame_roll_end_to_end() {
    let dir = std::env::temp_dir().join(format!("sp500_mfc_roll_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let m = MockScanner::mfc_10ar();
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.settle_ms = 40;
    cf.af_mode = scanflow::AfMode::EachFilm;
    let opts = StartupOptions { scan: cf.clone(), calibrate: false, auto_start_app: true, listen_ms: 60 };
    assert!(c.startup(&opts, &mut |_| {}).initialized);

    let sh = scanflow::new_pipeline(0);
    let align = scanflow::new_frame_align();
    let sh_op = sh.clone();
    let al_op = align.clone();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<String>();

    let op = std::thread::spawn(move || {
        for step in 0..3 {
            while !al_op.0.lock().unwrap().active {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            scanflow::align_confirm(&al_op);
            let target = step + 1;
            loop {
                if sh_op.0.lock().unwrap().waiting_for == Some(target) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if target == 2 {
                assert!(scanflow::pass_frame(&sh_op, target));
            } else {
                assert!(scanflow::confirm(&sh_op, target, sp500_core::render::Adjust::default()));
            }
        }
        while !al_op.0.lock().unwrap().active {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        scanflow::align_finish_roll(&al_op);
    });

    let saved = c
        .run_mfc_roll(&cf, &sh, Some(&align), false, &mut |e| {
            if let scanflow::Event::Saved { frame, .. } = e {
                let _ = ev_tx.send(format!("saved:{frame}"));
            }
        })
        .unwrap();
    op.join().unwrap();

    assert_eq!(saved, 2);
    assert_eq!(c.scanner.c.link.t.frame_executions, 0, "MFC must never send 0x311B");
    assert_eq!(c.scanner.c.link.t.frame_decisions, 3, "MFC must send 0x311D before each 0x310C prescan");
    assert!(c.scanner.c.link.t.rtscan_starts >= 4, "expected live view for F1..F4");
    assert!(c.scanner.c.link.t.rtscan_stops >= 4, "expected 0x310A after each live view");
    assert_eq!(c.scanner.c.link.t.prescan_requests, vec![ec::PRESCAN_EXECUTION; 3]);
    assert_eq!(c.scanner.c.link.t.af_executions, vec![0], "MFC EachFilm AF must pass frame=0 once");
    assert_eq!(c.scanner.c.link.t.finescan_shifts, vec![(1, 0), (1, 0)], "MFC fine scans must use firmware slot=1 shift=0");
    let saved_msgs: Vec<String> = ev_rx.try_iter().collect();
    assert!(saved_msgs.iter().any(|s| s == "saved:1"));
    assert!(saved_msgs.iter().any(|s| s == "saved:3"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "export")]
#[test]
fn mfc_10ar_carrier_removed_auto_finishes_roll_and_preserves_saved_frames() {
    use sp500_core::edb::Edb;
    use sp500_core::ids;

    let dir = std::env::temp_dir().join(format!("sp500_mfc_remove_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let m = MockScanner::mfc_10ar();
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.settle_ms = 40;
    cf.af_mode = scanflow::AfMode::EachFilm;
    let opts = StartupOptions { scan: cf.clone(), calibrate: false, auto_start_app: true, listen_ms: 60 };
    assert!(c.startup(&opts, &mut |_| {}).initialized);

    let sh = scanflow::new_pipeline(0);
    let align = scanflow::new_frame_align();
    let sh_op = sh.clone();
    let al_op = align.clone();

    let op = std::thread::spawn(move || {
        while !al_op.0.lock().unwrap().active {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        scanflow::align_confirm(&al_op);
        while sh_op.0.lock().unwrap().waiting_for != Some(1) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(scanflow::confirm(&sh_op, 1, sp500_core::render::Adjust::default()));
    });

    let mut saw_removed_warn = false;
    let mut saved_frames = Vec::new();
    let saved = {
        c.run_mfc_roll(&cf, &sh, Some(&align), false, &mut |e| {
            match &e {
                scanflow::Event::Saved { frame, .. } => saved_frames.push(*frame),
                scanflow::Event::Warn(msg) if msg.contains("carrier removed") => saw_removed_warn = true,
                scanflow::Event::FrameAlignRequired { reason, .. } if reason.contains("F02") => {
                    scanflow::request_cancel(&sh);
                }
                _ => {}
            }
        })
        .unwrap()
    };
    op.join().unwrap();
    assert_eq!(saved, 1);
    assert!(!saved_frames.is_empty() && saved_frames.iter().all(|&f| f == 1));

    // Queue carrier-removed fault in state_history and verify worker exits cleanly with Ok(0) and warning.
    let mut msg = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x01];
    msg.extend_from_slice(&0x14b4u16.to_be_bytes());
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, msg));
    let mut st = vec![0u8; 0x44];
    st[4..0x20].copy_from_slice(&[
        0, 0, 0, 0, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    c.scanner.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
    let sh2 = scanflow::new_pipeline(0);
    let align2 = scanflow::new_frame_align();
    let res2 = scanflow::mfc_manual_roll_worker(&mut c.scanner, &cf, &sh2, Some(&align2), false, &mut |e| {
        if let scanflow::Event::Warn(msg) = e {
            if msg.contains("carrier removed") { saw_removed_warn = true; }
        }
    });
    assert_eq!(res2.unwrap(), 0);
    assert!(saw_removed_warn, "expected carrier-removed auto-finish warning");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "export")]
#[test]
fn nc100ar_carrier_removed_during_grading_auto_finishes_fine_worker() {
    let dir = std::env::temp_dir().join(format!("sp500_nc100ar_remove_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let m = MockScanner::app().with_frames_on_strip(1);
    let mut c = ctl(m, Arming { allow_hw: true, start_app: true });
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.settle_ms = 40;
    let opts = StartupOptions { scan: cf.clone(), calibrate: false, auto_start_app: true, listen_ms: 60 };
    assert!(c.startup(&opts, &mut |_| {}).initialized);

    let sh = scanflow::new_pipeline(1);
    sh.0.lock().unwrap().prescan_done = true;
    sh.0.lock().unwrap().frames[0].state = scanflow::FrameState::Prescanned;

    // Emit carrier removal (0xb105 uninitialized+comm_error + 0xb129 0x14b4) before entering fine_worker.
    c.scanner.c.link.t.simulate_carrier_error(0x14b4);

    let mut saw_warn = false;
    let mut saw_done = false;
    let saved = scanflow::fine_worker(&mut c.scanner, &cf, &sh, &mut |e| match e {
        scanflow::Event::Warn(w) if w.contains("carrier removed") => saw_warn = true,
        scanflow::Event::Done { .. } => saw_done = true,
        _ => {}
    })
    .unwrap();

    assert_eq!(saved, 0);
    assert!(saw_warn, "expected fine_worker to auto-finish on 0x14b4 carrier removal");
    assert!(!saw_done, "fine_worker must not emit Done when aborted by carrier removal");
    assert!(sh.0.lock().unwrap().finished);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mfc_10ar_resumed_session_queries_carrier_status_and_calibrates_with_mode_2() {
    // Case 1: holder removed (0x00) -> resumes, queries 0x3493 (no 0x3440), detects MFC, calibrates mode 2.
    let mut m1 = MockScanner::mfc_already_initialized();
    m1.mfc_mask_raw = 0x00;
    m1.carrier_block = m1.build_mfc_carrier_block(false);
    let mut c1 = ctl(m1, Arming { allow_hw: true, start_app: true });
    let rep1 = c1.startup(
        &StartupOptions { scan: cfg(), calibrate: true, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep1.initialized && rep1.resumed && rep1.calibrated, "{}", rep1.summary);
    assert!(c1.scanner.is_mfc(), "expected resumed MFC session to detect MFC via 0x3493");
    assert_eq!(c1.scanner.c.link.t.scanner_correct, vec![2], "expected MFC calibration mode 2");
    assert!(
        c1.scanner.c.link.t.carrier_requests.iter().any(|(ec_, _)| *ec_ == ec::CY_VERSION_TABLE),
        "expected non-invasive 0x3493 carrier status query on resumed startup"
    );
    assert!(
        c1.scanner.c.link.t.carrier_requests.iter().all(|(ec_, _)| *ec_ != ec::CY_AFC_FEED),
        "must not send AFC 0x3440 on MFC-10AR"
    );

    // Case 2: 135F holder installed (0x10) -> detects MFC via 0x3493 and skips calibration cleanly.
    let mut m2 = MockScanner::mfc_already_initialized();
    m2.mfc_mask_raw = 0x10;
    m2.carrier_block = m2.build_mfc_carrier_block(false);
    let mut c2 = ctl(m2, Arming { allow_hw: true, start_app: true });
    let rep2 = c2.startup(
        &StartupOptions { scan: cfg(), calibrate: true, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep2.initialized && rep2.resumed && !rep2.calibrated, "{}", rep2.summary);
    assert!(c2.scanner.is_mfc());
    assert!(c2.scanner.c.link.t.scanner_correct.is_empty(), "must skip calibration when MFC holder installed");
    let calib_step = rep2.steps.iter().find(|s| s.id == "CALIB").expect("expected CALIB step");
    assert_eq!(calib_step.outcome, sp500_core::handshake::Outcome::Skipped);
    assert!(calib_step.detail.contains("MFC-10AR"), "{}", calib_step.detail);
}

#[test]
fn calibrate_recovers_from_stuck_m0_4_state_via_filmeject() {
    // Case 1: fallback resume (RUNNINGLOG & PWRON return 0x3201 while gmb_main stuck in m0_4).
    let mut m1 = MockScanner::mfc_already_initialized();
    m1.mfc_mask_raw = 0x00;
    m1.carrier_block = m1.build_mfc_carrier_block(false);
    m1.gmb_stuck_in_m0_4 = true;
    let mut c1 = ctl(m1, Arming { allow_hw: true, start_app: true });
    let rep1 = c1.startup(
        &StartupOptions { scan: cfg(), calibrate: true, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep1.initialized && rep1.resumed && rep1.calibrated, "{}", rep1.summary);
    assert_eq!(count(&sent(&c1), ec::FILMEJECT), 1, "fallback resume must send FILMEJECT 0x3119");
    assert_eq!(c1.scanner.c.link.t.scanner_correct, vec![2]);

    // Case 2: direct apply_mask_and_calibrate when gmb_main becomes stuck in m0_4.
    let mut m2 = MockScanner::mfc_already_initialized();
    m2.mfc_mask_raw = 0x00;
    m2.carrier_block = m2.build_mfc_carrier_block(false);
    let mut c2 = ctl(m2, Arming { allow_hw: true, start_app: true });
    let rep2 = c2.startup(
        &StartupOptions { scan: cfg(), calibrate: false, auto_start_app: true, listen_ms: 50 },
        &mut |_| {},
    );
    assert!(rep2.initialized && rep2.resumed);
    c2.scanner.c.link.t.gmb_stuck_in_m0_4 = true;
    c2.apply_mask_and_calibrate(sp500_core::payload::ScanMask::Full135, true)
        .expect("calibrate should recover from 0x3201 stuck m0_4 via FILMEJECT");
    assert_eq!(count(&sent(&c2), ec::FILMEJECT), 1);
    assert_eq!(c2.scanner.c.link.t.scanner_correct, vec![2, 2]);
}

#[test]
fn dx_and_per_frame_fns_labels_decoded_and_exported() {
    use sp500_core::scanflow::{Event, Format, Resolution};
    let dir = std::env::temp_dir().join(format!("sp500-dx-fns-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut m = MockScanner::app().with_upload_demo().with_frames_on_strip(3);
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    let mut c = ctl(m, Arming { allow_hw: true, start_app: false });
    assert!(connect(&mut c));

    let mut scfg = cfg();
    scfg.out_dir = dir.clone();
    scfg.roll = "dx_roll".into();
    scfg.frames = 3;
    scfg.resolution = Resolution::Mode0;
    scfg.format = Format::Jpeg;
    scfg.write_sidecar = true;
    scfg.meta.film_stock.clear();

    let rep = c.prepare(
        &ProbeOptions {
            listen_ms: 50,
            stage_wait_ms: 200,
            query_timeout_ms: 500,
            app_wait_ms: 300,
            followup_ms: 50,
            scan: scfg.clone(),
            watch_ms: 0,
            ..Default::default()
        },
        &mut |_| {},
    );
    assert!(rep.initialized, "prepare failed: {:?}", rep.steps);

    let sh = scanflow::new_pipeline(scfg.frames);
    let mut dx_events = vec![];
    let mut fns_events = vec![];
    c.prescan_roll(&scfg, &sh, &mut |ev| match ev {
        Event::DxDetected(dx) => dx_events.push(dx),
        Event::Prescan { frame, fns_label, .. } => fns_events.push((frame, fns_label)),
        _ => {}
    })
    .expect("prescan_roll with DX + FNS");

    assert_eq!(dx_events.len(), 1, "expected 1 Event::DxDetected, got {dx_events:?}");
    assert_eq!(dx_events[0].badge_text(), "DX 95-7 · Kodak UltraMax 400");
    assert_eq!(
        sh.0.lock().unwrap().roll_dx.as_ref().map(|d| d.badge_text()),
        Some("DX 95-7 · Kodak UltraMax 400".to_string())
    );

    fns_events.sort_by_key(|(f, _)| *f);
    // MockScanner emits real-capture FNS codes starting at 0x8015 ("0"), step +6 per full frame.
    assert_eq!(
        fns_events,
        vec![
            (1, Some("0".to_string())),
            (2, Some("1".to_string())),
            (3, Some("2".to_string())),
        ]
    );

    assert_eq!(scanflow::confirm_all(&sh), 3);
    let mut saved_paths = vec![];
    let saved = scanflow::fine_worker(&mut c.scanner, &scfg, &sh, &mut |ev| {
        if let Event::Saved { path, .. } = ev {
            saved_paths.push(path);
        }
    })
    .expect("fine_worker export");
    assert_eq!(saved, 3);

    let json_path = saved_paths
        .iter()
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .expect("expected JSON sidecar");
    let raw = std::fs::read_to_string(json_path).expect("read sidecar");
    assert!(raw.contains("\"edge_frame_number\""), "sidecar missing edge_frame_number: {raw}");
    assert!(raw.contains("\"dx\""), "sidecar missing dx: {raw}");
    assert!(raw.contains("Kodak UltraMax 400"), "sidecar missing DX film stock: {raw}");
    let _ = std::fs::remove_dir_all(&dir);
}





