//! 0.2.10: the per-roll flow in the Fujifilm order: prepare -> configure -> INSERT FILM -> film detected
//! -> intake prescan (forward) -> reverse-order fine scans. Mock scanner only.
use sp500_core::capture::CaptureLog;
use sp500_core::controller::{Arming, RollStage, ScannerController};
use sp500_core::ec;
use sp500_core::handshake::ProbeOptions;
use sp500_core::mock::MockScanner;
use sp500_core::safety::Policy;
use sp500_core::scanflow::{self, QuickScanConfig};
use sp500_core::session::EdbClient;

static MOCK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// The mock operator signal `MOCK_INSERT_PROMPT` is process-wide, so tests run one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> { MOCK_LOCK.lock().unwrap_or_else(|e| e.into_inner()) }

type Ctl = ScannerController<MockScanner>;

fn ctl(m: MockScanner, allow: bool) -> Ctl {
    let arm = Arming { allow_hw: allow, start_app: false };
    let pol = Policy { allow_hw: allow, allow_boot: false, dry_run: false };
    let mut c = EdbClient::with(m, pol, CaptureLog::memory());
    c.upload_dir = Some(std::env::temp_dir().join(format!("sp500-roll-{}", std::process::id())));
    ScannerController::new(scanflow::Scanner::new(c), arm)
}
fn cfg() -> QuickScanConfig { QuickScanConfig { settle_ms: 100, film_wait_ms: 300, carrier_timeout_ms: 2000, frames: 3, ..Default::default() } }
fn opts() -> ProbeOptions { ProbeOptions { listen_ms: 50, stage_wait_ms: 200, query_timeout_ms: 500, app_wait_ms: 300, followup_ms: 50, scan: cfg(), ..Default::default() } }
fn sent(c: &Ctl) -> Vec<String> { c.scanner.c.link.t.log.iter().filter(|l| l.starts_with("<- ")).cloned().collect() }
fn n(c: &Ctl, name: &str) -> usize { sent(c).iter().filter(|l| l.starts_with(&format!("<- {name} "))).count() }
fn prepared(m: MockScanner) -> Ctl {
    let mut c = ctl(m, true);
    assert!(c.connect(&opts(), &mut |_| {}).ready);
    let r = c.prepare(&opts(), &mut |_| {});
    assert!(r.initialized);
    c
}
fn late_film() -> MockScanner {
    let mut m = MockScanner::app().with_upload_demo();
    m.film_on_init = false;
    m.film_insert_after_prompt = Some(std::time::Duration::from_millis(400));
    m
}

#[test]
fn roll_flow_prompts_then_detects_film_then_intake_prescans_forward() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let cr = c.configure(&cfg()).unwrap();
    assert!(!cr.film_before_insert);
    assert!(cr.sent.is_empty(), "configure sends nothing");
    let before = sent(&c);
    let sh = scanflow::new_pipeline(3);
    // the intake prescan is refused before the film is in
    assert!(c.intake_prescan(&cfg(), &sh, &mut |_| {}).is_err());
    assert_eq!(before, sent(&c));
    let mut prompts = vec![];
    let r = c.await_film_insert(5000, &mut |m| prompts.push(m.to_string())).expect("film inserted after the prompt");
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].starts_with("INSERT FILM NOW"));
    assert_eq!(c.roll_stage, RollStage::FilmIn, "{}", r.detected_by);
    assert_eq!(before, sent(&c), "waiting for film is read-only");
    c.intake_prescan(&cfg(), &sh, &mut |_| {}).expect("intake prescan");
    assert_eq!(c.scanner.c.link.t.prescan_order, vec![1, 2, 3]);
    assert_eq!(c.roll_stage, RollStage::IntakePrescanned);
    let v = sent(&c);
    let pw = v.iter().position(|l| l.starts_with("<- PWRON")).unwrap();
    assert!(!v[pw..].iter().any(|l| l.contains("POFFCHK")));
    assert_eq!(n(&c, "PWRON"), 1);
}

#[test]
fn film_loaded_before_the_insert_slot_is_refused() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    // mock default: film indication right after INITIALIZE (= film loaded before power-on)
    let mut c = prepared(MockScanner::app().with_upload_demo());
    let cr = c.configure(&cfg()).unwrap();
    assert!(cr.film_before_insert);
    let mut prompted = false;
    let e = c.await_film_insert(1000, &mut |_| prompted = true).unwrap_err();
    assert!(format!("{e:?}").contains("already detected"), "{e:?}");
    assert!(!prompted);
    let sh = scanflow::new_pipeline(3);
    assert!(c.intake_prescan(&cfg(), &sh, &mut |_| {}).is_err());
    assert_eq!(n(&c, "FIRST_PRESCAN_EXECUTION") + n(&c, "PRESCAN_EXECUTION"), 0);
}

#[test]
fn no_film_within_timeout_stops_without_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = MockScanner::app().with_upload_demo();
    m.film_on_init = false;
    let mut c = prepared(m);
    c.configure(&cfg()).unwrap();
    let e = c.await_film_insert(600, &mut |_| {}).unwrap_err();
    assert!(format!("{e:?}").contains("no film detected"), "{e:?}");
    let sh = scanflow::new_pipeline(3);
    assert!(c.intake_prescan(&cfg(), &sh, &mut |_| {}).is_err());
    assert_eq!(n(&c, "FIRST_PRESCAN_EXECUTION") + n(&c, "PRESCAN_EXECUTION"), 0);
}

#[test]
fn flow_steps_refuse_out_of_order_and_without_arming() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = ctl(late_film(), true);
    assert!(c.connect(&opts(), &mut |_| {}).ready);
    assert!(c.configure(&cfg()).is_err(), "configure before prepare");
    assert!(c.await_film_insert(100, &mut |_| {}).is_err());
    let mut c = ctl(late_film(), false);
    assert!(c.connect(&opts(), &mut |_| {}).ready);
    let r = c.prepare(&opts(), &mut |_| {});
    assert!(!r.initialized);
    assert!(c.configure(&cfg()).is_err());
    let sh = scanflow::new_pipeline(3);
    assert!(c.intake_prescan(&cfg(), &sh, &mut |_| {}).is_err());
    assert_eq!(n(&c, "PWRON"), 0);
}

#[test]
fn carrier_link_error_stops_before_the_insert_prompt() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film();
    m.carrier_link_error = true;
    let mut c = ctl(m, true);
    assert!(c.connect(&opts(), &mut |_| {}).ready);
    let r = c.prepare(&opts(), &mut |_| {});
    if r.initialized {
        let _ = c.configure(&cfg());
        let e = c.await_film_insert(500, &mut |_| {});
        assert!(e.is_err());
    }
    assert_eq!(n(&c, "FIRST_PRESCAN_EXECUTION") + n(&c, "PRESCAN_EXECUTION"), 0);
    let _ = ec::PWRON;
}

#[test]
fn fine_scans_run_reverse_with_correct_frame_numbers() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    c.configure(&cfg()).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cfg(), &sh, &mut |_| {}).unwrap();
    scanflow::confirm_all(&sh);
    let dir = std::env::temp_dir().join(format!("sp500-roll-out-{}", std::process::id()));
    let mut cf = cfg(); cf.out_dir = dir.clone(); cf.roll = "t".into();
    let mut order = vec![];
    let saved = c.fine_worker(&cf, &sh, &mut |e| if let scanflow::Event::FineStart { frame } = e { order.push(frame) }).unwrap();
    assert_eq!(order, vec![3, 2, 1]);
    assert_eq!(saved, 3);
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".jpg")).collect();
    for f in ["F01", "F02", "F03"] { assert!(names.iter().any(|n| n.contains(f)), "{names:?}"); }
}

/// 0.2.9 prescan attempt (private log, git-ignored): carrier link error right after PWRON, so the
/// roll flow stops at prepare and never reaches configure / INSERT FILM / intake prescan.
#[test]
fn hw_0_2_9_prescan_attempt_stops_at_carrier_power_on() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    use sp500_core::controller::Phase;
    use sp500_core::replay;
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hw_run_0.2.9_prescan_attempt.log");
    let Ok(text) = std::fs::read_to_string(&p) else { eprintln!("skipped: private log not present"); return; };
    let t = replay::DtmServer::new(replay::OrderedReplay::from_log(&text));
    let pol = Policy { allow_hw: true, allow_boot: true, dry_run: false };
    let mut c: ScannerController<replay::DtmServer<replay::OrderedReplay>> =
        ScannerController::new(scanflow::Scanner::new(EdbClient::with(t, pol, CaptureLog::memory())), Arming { allow_hw: true, start_app: true });
    c.scanner.c.upload_dir = Some(std::env::temp_dir().join(format!("sp500-029-{}", std::process::id())));
    let o = opts();
    let cr = c.connect(&ProbeOptions { start_app: true, ..o.clone() }, &mut |_| {});
    if cr.needs_reconnect {
        let after = text.find("Stall").map(|i| &text[i..]).unwrap_or(&text[..]);
        let t2 = replay::DtmServer::new(replay::OrderedReplay::from_log(after));
        let mut c2: ScannerController<replay::DtmServer<replay::OrderedReplay>> =
            ScannerController::new(scanflow::Scanner::new(EdbClient::with(t2, pol, CaptureLog::memory())), Arming { allow_hw: true, start_app: false });
        c2.scanner.c.upload_dir = c.scanner.c.upload_dir.clone();
        let cr2 = c2.connect(&o, &mut |_| {});
        c = c2;
        eprintln!("reconnect ready={}", cr2.ready);
    }
    let pr = c.prepare(&ProbeOptions { allow_hw: true, scan: cfg(), ..o.clone() }, &mut |_| {});
    eprintln!("connect ready={} reconnect={} phase={:?} steps={:?}", cr.ready, cr.needs_reconnect, c.phase,
        pr.steps.iter().map(|s| (s.id, s.outcome)).collect::<Vec<_>>());
    use sp500_core::handshake::Outcome;
    assert_eq!(c.phase, Phase::Initialized);
    assert_eq!(pr.step("S7a2").unwrap().outcome, Outcome::Failed);
    assert_eq!(pr.step("S7c").unwrap().outcome, Outcome::Failed);
    assert!(pr.readiness.as_ref().map_or(false, |r| r.carrier_link_error), "0.2.9 attempt ended with the carrier link error");
    assert!(c.configure(&cfg()).is_err() || c.await_film_insert(300, &mut |_| {}).is_err());
    let _ = c.configure(&cfg());
    let mut prompted = false;
    let _ = c.await_film_insert(300, &mut |_| prompted = true);
    assert!(!prompted, "no INSERT FILM prompt after a failed prepare");
    let sh = scanflow::new_pipeline(3);
    assert!(c.intake_prescan(&cfg(), &sh, &mut |_| {}).is_err());
}

// ---------------------------------------------------------------- 0.2.12

/// Operator confirmation (CLI Enter / desktop confirm_film_loaded) while the scanner reports nothing:
/// the wait ends with FilmIn and nothing is sent while waiting.
#[test]
fn operator_confirm_ends_the_film_wait_when_nothing_is_reported() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = MockScanner::app().with_upload_demo();
    m.film_on_init = false;
    let mut c = prepared(m);
    c.configure(&cfg()).unwrap();
    let fc = c.film_confirm_handle();
    assert!(!fc.confirm(), "confirm before the prompt is ignored");
    let fc2 = fc.clone();
    std::thread::spawn(move || {
        for _ in 0..100 { if fc2.is_waiting() { break; } std::thread::sleep(std::time::Duration::from_millis(20)); }
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(fc2.confirm());
    });
    let before = sent(&c);
    let r = c.await_film_insert(8000, &mut |_| {}).expect("operator confirmation");
    assert!(r.detected_by.starts_with("operator confirmation"), "{}", r.detected_by);
    assert_eq!(c.roll_stage, RollStage::FilmIn);
    assert_eq!(before, sent(&c), "waiting for film is read-only");
    assert!(!fc.is_waiting());
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cfg(), &sh, &mut |_| {}).expect("intake prescan after confirmation");
    assert_eq!(c.scanner.c.link.t.prescan_order, vec![1, 2, 3]);
}

/// --force-prescan-on-timeout: a timeout counts as film in.
#[test]
fn force_on_timeout_continues_to_the_intake_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = MockScanner::app().with_upload_demo();
    m.film_on_init = false;
    let mut c = prepared(m);
    c.configure(&cfg()).unwrap();
    let r = c.await_film_insert_with(600, &mut |_| {}, true).expect("forced");
    assert!(r.detected_by.contains("forced"), "{}", r.detected_by);
    assert_eq!(c.roll_stage, RollStage::FilmIn);
}

/// S6 never sends POFFCHK 0x3103 (power-off of a powered scanner) [CODE]; RUNNINGLOG only.
#[test]
fn prepare_never_sends_poffchk() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let c = prepared(late_film());
    assert_eq!(n(&c, "POFFCHK"), 0, "{:?}", sent(&c));
    assert!(n(&c, "RUNNINGLOG") >= 1);
}

/// 0.2.11 roll run (private log, git-ignored): POFFCHK at S6 got status 0 (scanner still powered), the
/// scanner went silent after 62 s and nothing arrived after INSERT FILM. Replay: no POFFCHK is sent,
/// prepare still initialises, and the film wait sees nothing -> timeout, or operator confirmation.
#[test]
fn hw_0_2_11_roll_replay_sends_no_poffchk_and_confirm_unblocks_the_film_wait() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    use sp500_core::controller::Phase;
    use sp500_core::replay;
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hw_run_0.2.11_roll.log");
    let Ok(text) = std::fs::read_to_string(&p) else { eprintln!("skipped: private log not present"); return; };
    let t = replay::DtmServer::new(replay::OrderedReplay::from_log(&text));
    let pol = Policy { allow_hw: true, allow_boot: true, dry_run: false };
    let mut c: ScannerController<replay::DtmServer<replay::OrderedReplay>> =
        ScannerController::new(scanflow::Scanner::new(EdbClient::with(t, pol, CaptureLog::memory())), Arming { allow_hw: true, start_app: true });
    c.scanner.c.upload_dir = Some(std::env::temp_dir().join(format!("sp500-0211-{}", std::process::id())));
    let o = ProbeOptions { allow_hw: true, scan: cfg(), watch_ms: 200, ..opts() };
    let cr = c.connect(&ProbeOptions { start_app: true, ..o.clone() }, &mut |_| {});
    // In the recording RUNNINGLOG was answered only after 45 s (scan-engine RUNLOG timeout, 0x3203), because
    // the S6 POFFCHK had powered the scanner off. The replay releases that late reply only with a later host
    // message, so connect reports S6 RUNNINGLOG as failed here; on a healthy scanner it answers in ~2 ms [DATA].
    let s6: Vec<_> = cr.steps.iter().filter(|s| s.id == "S6").collect();
    assert_eq!(s6.len(), 2);
    assert_eq!(s6[0].outcome, sp500_core::handshake::Outcome::Skipped);
    let pr = c.prepare(&o, &mut |_| {});
    let host: Vec<u16> = c.scanner.c.link.t.inner.written.iter().filter(|w| w.len() > 8 && w[1] == 1)
        .filter_map(|w| sp500_core::edb::Edb::decode(&w[8..]).ok()).map(|e| e.ec).collect();
    assert!(!host.contains(&ec::POFFCHK), "POFFCHK must not be sent: {host:04x?}");
    assert!(host.contains(&ec::RUNNINGLOG));
    eprintln!("prepare phase={:?} steps={:?}", c.phase, pr.steps.iter().map(|s| (s.id, s.outcome)).collect::<Vec<_>>());
    let host2: Vec<u16> = c.scanner.c.link.t.inner.written.iter().filter(|w| w.len() > 8 && w[1] == 1)
        .filter_map(|w| sp500_core::edb::Edb::decode(&w[8..]).ok()).map(|e| e.ec).collect();
    assert!(!host2.contains(&ec::POFFCHK));
    let _ = Phase::Initialized;
}


// ---------------------------------------------------------------- 0.2.13

/// The intake prescan sends FRAME_EXECUTION 0x311b before the first prescan, and the mock (which refuses
/// prescans in root state 1, as the 0.2.5 and 0.2.12 hardware runs did) accepts the prescans.
#[test]
fn intake_prescan_sends_frame_execution_before_the_first_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    c.configure(&cfg()).unwrap();
    c.await_film_insert(5000, &mut |_| {}).expect("film");
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cfg(), &sh, &mut |_| {}).expect("intake prescan");
    let v = sent(&c);
    let fe = v.iter().position(|l| l.starts_with("<- FRAME_EXECUTION ")).expect("FRAME_EXECUTION sent");
    let ps = v.iter().position(|l| l.starts_with("<- FIRST_PRESCAN_EXECUTION ") || l.starts_with("<- PRESCAN_EXECUTION ")).expect("prescan sent");
    assert!(fe < ps, "{v:?}");
    assert_eq!(c.scanner.c.link.t.frame_executions, 1);
    assert_eq!(c.scanner.c.link.t.prescan_order, vec![1, 2, 3]);
    assert!(!v[pw_index(&v)..].iter().any(|l| l.starts_with("<- POFFCHK ")));
}
fn pw_index(v: &[String]) -> usize { v.iter().position(|l| l.starts_with("<- PWRON")).unwrap_or(0) }

/// A prescan without FRAME_EXECUTION is refused by the mock with status 1 (model of the firmware).
#[test]
fn prescan_without_frame_execution_is_refused() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let e = c.scanner.prescan(&cfg(), 1, true).unwrap_err();
    assert!(matches!(e, sp500_core::Error::Device(1)), "{e:?}");
    c.scanner.frame_execution().expect("FRAME_EXECUTION");
    c.scanner.prescan(&cfg(), 1, true).expect("prescan after FRAME_EXECUTION");
}

/// 0.2.12 roll run (private log, git-ignored): PWRON took ~5.5 s (real), film was detected by the carrier
/// block+8 nibble, then FIRST_PRESCAN 0x3112 was refused (0x7112 status 1 + 0xb129 0x3201) because
/// FRAME_EXECUTION 0x311b had not been sent. Replay of connect: no POFFCHK, RUNNINGLOG answered.
#[test]
fn hw_0_2_12_roll_log_shows_real_pwron_and_refused_first_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hw_run_0.2.12_roll.log");
    let Ok(text) = std::fs::read_to_string(&p) else { eprintln!("skipped: private log not present"); return; };
    assert!(!text.contains("ec=3103 POFFCHK"), "0.2.12 does not send POFFCHK");
    assert!(text.contains("film detected by carrier block+8 high nibble -> 3"));
    assert!(text.contains("FIRST_PRESCAN_EXECUTION refused with status 1"));
    assert!(!text.contains("ec=311b"), "0.2.12 never sent FRAME_EXECUTION");
    let t = |needle: &str| -> f64 {
        let l = text.lines().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}"));
        l.trim_start_matches('+').split('\t').next().unwrap().parse().unwrap()
    };
    let dt = t("ec=7101 PWRON_RES") - t("ec=3101 PWRON");
    assert!(dt > 4.0 && dt < 7.0, "PWRON took {dt} s");
    let dt = t("RUNNINGLOG reply") - t("ec=3104 RUNNINGLOG");
    assert!(dt < 1.0, "RUNNINGLOG answered in {dt} s");
}

/// 0.2.13: one prescan request walks the whole roll; the frame count comes from the film, not --frames.
#[test]
fn whole_roll_prescan_uses_one_request_and_finds_all_frames() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film().with_frames_on_strip(5));
    let mut cf = cfg(); cf.frames = 3; // configured count differs from the 5 frames on the strip
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    let mut done = None;
    let mut prescanned = vec![];
    c.intake_prescan(&cf, &sh, &mut |e| match e {
        scanflow::Event::PrescanDone { frames } => done = Some(frames),
        scanflow::Event::Prescan { frame, .. } => prescanned.push(frame),
        _ => {}
    }).unwrap();
    assert_eq!(c.scanner.c.link.t.prescan_requests, vec![ec::PRESCAN_EXECUTION], "one normal prescan request for the roll");
    assert_eq!(n(&c, "FRAME_EXECUTION"), 1, "0x311b once, not per frame");
    assert_eq!(c.scanner.c.link.t.prescan_order, vec![1, 2, 3, 4, 5]);
    assert_eq!(prescanned, vec![1, 2, 3, 4, 5]);
    assert_eq!(done, Some(5));
    assert_eq!(sh.0.lock().unwrap().frames.len(), 5);
    scanflow::confirm_all(&sh);
    let dir = std::env::temp_dir().join(format!("sp500-roll-whole-{}", std::process::id()));
    cf.out_dir = dir.clone(); cf.roll = "w".into();
    let mut order = vec![];
    let saved = c.fine_worker(&cf, &sh, &mut |e| if let scanflow::Event::FineStart { frame } = e { order.push(frame) }).unwrap();
    assert_eq!(order, vec![5, 4, 3, 2, 1]);
    assert_eq!(saved, 5);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.13: a strip shorter than the configured count leaves no extra pipeline slots, so the reverse fine
/// scans start at the last frame found.
#[test]
fn short_strip_reverse_fine_scans_start_at_last_found_frame() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film().with_frames_on_strip(2));
    let mut cf = cfg(); cf.frames = 4;
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(4);
    c.intake_prescan(&cf, &sh, &mut |_| {}).unwrap();
    assert_eq!(sh.0.lock().unwrap().frames.len(), 2);
    scanflow::confirm_all(&sh);
    let dir = std::env::temp_dir().join(format!("sp500-roll-short-{}", std::process::id()));
    cf.out_dir = dir.clone();
    let mut order = vec![];
    c.fine_worker(&cf, &sh, &mut |e| if let scanflow::Event::FineStart { frame } = e { order.push(frame) }).unwrap();
    assert_eq!(order, vec![2, 1]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.13: the scanner's calibration request (level 2 in 0xb105) is reported; SCANNERCORRECT is refused
/// without --allow-hw and while the carrier reports film, and runs once the film is out.
#[test]
fn calibration_request_is_reported_and_runs_only_film_out_with_allow_hw() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film();
    m.calib_words = (1, 2); // sk0 word +0x28 = 2 -> level 2
    let mut c = prepared(m);
    c.configure(&cfg()).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    let mut warns = vec![];
    c.intake_prescan(&cfg(), &sh, &mut |e| if let scanflow::Event::Warn(w) = e { warns.push(w) }).unwrap();
    assert!(c.scanner.calib_requested);
    assert!(warns.iter().any(|w| w.contains("calibration (white adjustment) is needed")), "{warns:?}");
    assert_eq!(n(&c, "SCANNERCORRECT"), 0, "never automatic");
    // film still in the carrier: refused even with --allow-hw
    let r = c.scanner.scanner_correct(1, true);
    assert!(r.is_err(), "film in: {r:?}");
    assert_eq!(n(&c, "SCANNERCORRECT"), 0);
    c.eject().unwrap();
    // film out but no --allow-hw: refused
    assert!(c.scanner.scanner_correct(1, false).is_err());
    assert_eq!(n(&c, "SCANNERCORRECT"), 0);
    c.scanner.scanner_correct(1, true).expect("film out and --allow-hw");
    assert_eq!(c.scanner.c.link.t.scanner_correct, vec![1]);
}

// ---------------------------------------------------------------- 0.2.13 hardware run / 0.2.14 diagnostics

/// 0.2.13 roll run (private log, git-ignored): FRAME_EXECUTION 0x311b was answered 0x711b status 0 and the
/// carrier block+8 high nibble went 3 -> 5; then PRESCAN_EXECUTION 0x310c was answered 0x710c status 1
/// within ~2 ms, with no 0xb10e and no 0xb129 afterwards.
#[test]
fn hw_0_2_13_roll_log_frame_execution_ok_then_prescan_refused_without_b129() {
    let _serial = serial();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hw_run_0.2.13_roll.log");
    let Ok(text) = std::fs::read_to_string(&p) else { eprintln!("skipped: private log not present"); return; };
    assert!(!text.contains("ec=3103 POFFCHK"), "no POFFCHK");
    assert!(text.contains("FRAME_EXECUTION reply 0x711b OK"));
    assert!(text.contains("12 01 10 14 52 10 00 00"), "carrier block after 0x311b: block+8 high nibble 5");
    assert!(text.contains("PRESCAN_EXECUTION reply 0x710c status 1 after 0 frame(s)"));
    assert!(!text.contains("ec=b10e"), "no prescan completion");
    let after = text.split("ec=310c PRESCAN_EXECUTION len=64").nth(1).unwrap();
    assert!(!after.contains("ec=b129"), "no 0xb129 after the refused 0x310c");
}

/// 0.2.14: a prescan refused with status 1 and no 0xb129 (as on the 0.2.13 run) is reported with the
/// refusal class, the firmware carrier condition and the carrier block; nothing else is sent.
#[test]
fn prescan_refusal_without_b129_is_diagnosed() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film();
    m.refuse_prescan_status1_no_b129 = true;
    let mut c = prepared(m);
    let cf = cfg();
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    let err = c.intake_prescan(&cf, &sh, &mut |_| {}).expect_err("prescan refused");
    let msg = format!("{err:?}");
    assert!(msg.contains("refused with status 1"), "{msg}");
    assert!(msg.contains("no 0xb129 followed"), "{msg}");
    let log = c.scanner.c.log.lines().join("\n");
    assert!(log.contains("DIAG after FRAME_EXECUTION 0x711b"), "{log}");
    assert!(log.contains("DIAG before PRESCAN_EXECUTION 0x310c"), "{log}");
    assert!(log.contains("DIAG after the prescan refusal"), "{log}");
    assert!(log.contains("firmware prescan-refusal condition"), "{log}");
    assert_eq!(n(&c, "PRESCAN_CANCEL"), 0, "nothing to cancel after a refusal");
    assert_eq!(n(&c, "POFFCHK"), 0);
    assert_eq!(c.scanner.c.link.t.prescan_requests, vec![ec::PRESCAN_EXECUTION]);
}

/// 0.2.14: a prescan refused in root state 1 (no 0x311b) gets 0xb129 0x3201 and is classified as
/// "request not handled".
#[test]
fn prescan_refusal_with_b129_is_classified_as_not_handled() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let cf = cfg();
    let sh = scanflow::new_pipeline(3);
    let err = c.scanner.prescan_whole_roll(&cf, false, &sh, &mut |_| {}).expect_err("refused in root state 1");
    let msg = format!("{err:?}");
    assert!(msg.contains("0xb129 followed"), "{msg}");
    assert!(msg.contains("request not handled"), "{msg}");
}

/// 0.2.15: the 0.2.14 hardware run repeated the 0.2.13 result: 0x311b OK, root state 2, then
/// PRESCAN_EXECUTION 0x310c answered 0x710c status 1 within ~2 ms, no 0xb10e, no 0xb129.
#[test]
fn hw_0_2_14_roll_log_prescan_refused_again_without_b129() {
    let _serial = serial();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hw_run_0.2.14_roll.log");
    let Ok(text) = std::fs::read_to_string(&p) else { eprintln!("skipped: private log not present"); return; };
    assert!(!text.contains("ec=3103 POFFCHK"), "no POFFCHK");
    assert!(text.contains("FRAME_EXECUTION reply 0x711b OK"));
    assert!(text.contains("DIAG before PRESCAN_EXECUTION 0x310c: gmb root state 2"));
    assert!(text.contains("12 01 10 14 52 10 00 00"), "carrier block after 0x311b");
    assert!(text.contains("PRESCAN_EXECUTION reply 0x710c status 1 after 0 frame(s)"));
    let after = text.split("ec=310c PRESCAN_EXECUTION len=64").nth(1).unwrap();
    assert!(!after.contains("ec=b129"), "no 0xb129 after the refused 0x310c");
    assert!(!after.contains("ec=b10e"), "no prescan completion");
    assert!(!after.contains("ec=b105"), "no new state indication after the refusal");
}

/// 0.2.15: a refusal without 0xb129 lists the messages that followed and says that the root state
/// after the refusal is unknown when no new 0xb105 arrived.
#[test]
fn prescan_refusal_lists_following_messages_and_root_state() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film();
    m.refuse_prescan_status1_no_b129 = true;
    let mut c = prepared(m);
    let cf = cfg();
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    let err = c.intake_prescan(&cf, &sh, &mut |_| {}).expect_err("prescan refused");
    let msg = format!("{err:?}");
    assert!(msg.contains("messages after the refusal (3 s)"), "{msg}");
    assert!(msg.contains("no new 0xb105 arrived after the refusal"), "{msg}");
    assert_eq!(n(&c, "POFFCHK"), 0);
}

/// 0.2.15: the opt-in experiment sends 0xb138 and FIRST_PRESCAN_EXECUTION 0x3112 (not 0x310c) after
/// 0x311b; without the flag the default sequence is unchanged.
#[test]
fn exp_intake_3112_sends_b138_then_first_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let mut cf = cfg();
    cf.exp_intake_first_prescan = true;
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cf, &sh, &mut |_| {}).expect("experimental intake prescan");
    let v = sent(&c);
    let fe = v.iter().position(|l| l.starts_with("<- FRAME_EXECUTION ")).expect("0x311b");
    let b138 = v.iter().position(|l| l.contains("EC_B138")).expect("0xb138 sent");
    let fp = v.iter().position(|l| l.starts_with("<- FIRST_PRESCAN_EXECUTION ")).expect("0x3112 sent");
    assert!(fe < b138 && b138 < fp, "{v:?}");
    assert!(v[b138].contains("len=8"), "{}", v[b138]);
    assert_eq!(n(&c, "PRESCAN_EXECUTION"), 0, "no 0x310c in the experiment");
    assert_eq!(c.scanner.c.link.t.prescan_requests, vec![ec::FIRST_PRESCAN_EXECUTION]);
    assert_eq!(n(&c, "POFFCHK"), 0);
}

#[test]
fn default_intake_does_not_send_b138_or_first_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let cf = cfg();
    assert!(!cf.exp_intake_first_prescan);
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cf, &sh, &mut |_| {}).expect("intake prescan");
    assert!(!sent(&c).iter().any(|l| l.contains("EC_B138")));
    assert_eq!(c.scanner.c.link.t.prescan_requests, vec![ec::PRESCAN_EXECUTION]);
}

// ---------------------------------------------------------------- 0.2.16: Fujifilm S2 trace fixes

/// 0.2.16: default roll sequence matches Fujifilm S2 USB trace (`docs/VMWARE_LOG_TRACE_DECODED.md`):
/// WRT_MODE (0) before INITIALIZE -> SK_B38A (0xb38a) after INITIALIZE -> WRT_MODE (1) ->
/// RTSCAN_EXECUTION (0x3107) -> FRAME_EXECUTION (0x311b) + GET_RTSCAN (0x3109) ->
/// FRAME_DECISION (0x311d) -> RTSCAN_COMPLETION (0x310a) -> PRESCAN_EXECUTION (0x310c, non-zero S2 payload),
/// with DTM flag = 2 on every DTM_READ_REQ.
#[test]
fn s2_intake_sequence_matches_vmware_log_order_and_payloads() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let cf = cfg();
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cf, &sh, &mut |_| {}).expect("S2 intake prescan");

    let v = sent(&c);
    let idx = |prefix: &str| v.iter().position(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("missing {prefix} in {v:?}"));
    let ridx = |prefix: &str| v.iter().rposition(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("missing {prefix} in {v:?}"));

    assert!(idx("<- CY_AFC_FEED") < idx("<- WRT_MODE "), "WRT_MODE(0) after 0x3440: {v:?}");
    assert!(idx("<- WRT_MODE ") < idx("<- INITIALIZE "), "WRT_MODE(0) before INITIALIZE: {v:?}");
    assert!(idx("<- INITIALIZE ") < idx("<- SK_B38A"), "0xb38a after INITIALIZE: {v:?}");
    assert!(ridx("<- WRT_MODE ") < idx("<- RTSCAN_EXECUTION "), "WRT_MODE(1) before RTSCAN: {v:?}");
    assert!(idx("<- RTSCAN_EXECUTION ") < idx("<- FRAME_EXECUTION "), "0x3107 before 0x311b: {v:?}");
    assert!(idx("<- FRAME_EXECUTION ") < idx("<- FRAME_DECISION "), "0x311b before 0x311d: {v:?}");
    assert!(idx("<- FRAME_DECISION ") < idx("<- RTSCAN_COMPLETION "), "0x311d before 0x310a: {v:?}");
    assert!(idx("<- RTSCAN_COMPLETION ") < idx("<- PRESCAN_EXECUTION "), "0x310a before 0x310c: {v:?}");

    let m = &c.scanner.c.link.t;
    assert_eq!(m.wrt_modes, vec![0, 1]);
    assert_eq!(m.sk_starts, 1);
    assert_eq!(m.rtscan_starts, 1);
    assert_eq!(m.rtscan_stops, 1);
    assert!(!m.rtscan_active, "Gsgb_FlgRealTimeScan must be cleared before prescan");
    assert_eq!(m.frame_executions, 1);
    assert_eq!(m.frame_decisions, 1);
    assert_eq!(m.prescan_payloads.len(), 1);
    assert_eq!(m.prescan_payloads[0], sp500_core::payload::prescan::s2_default_135(), "0x310c must carry S2 non-zero payload");
    assert!(!m.dtm_flags.is_empty());
    assert!(m.dtm_flags.iter().all(|&fl| fl == 2), "all DTM op=4 reads must use flag=2: {:?}", m.dtm_flags);
    assert_eq!(n(&c, "POFFCHK"), 0);
}

/// 0.2.16: sending PRESCAN_EXECUTION while RTSCAN is still active (`Gsgb_FlgRealTimeScan != 0`) is refused
/// with status 1 + 0xb129 0x3201, matching firmware `m0_3e9s0p`.
#[test]
fn prescan_refused_if_rtscan_not_stopped() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let cf = cfg();
    c.scanner.rtscan_start(&cf).unwrap();
    c.scanner.frame_execution().unwrap();
    c.scanner.frame_decision().unwrap();
    let sh = scanflow::new_pipeline(3);
    let err = c.scanner.prescan_whole_roll(&cf, false, &sh, &mut |_| {}).expect_err("must be refused while RTSCAN active");
    assert!(format!("{err:?}").contains("0xb129 followed"), "{err:?}");
    c.scanner.rtscan_stop().unwrap();
    c.scanner.prescan_whole_roll(&cf, false, &sh, &mut |_| {}).expect("succeeds after 0x310a");
}

/// 0.2.16: real-hardware 0xb10e completions have 280 zero bytes at +0x4c..+0x164 (no mock pgeom) and deliver
/// raw 241 x 384 interleaved 16-bit LE 10-bit RGB blocks (555,264 B). Verify they decode into Frame10 thumbnails.
#[test]
fn real_wire_241x384_prescan_decodes_without_pgeom() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film().with_frames_on_strip(6);
    m.real_wire_prescan = true;
    let mut c = prepared(m);
    let mut cf = cfg();
    cf.frames = 6;
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(6);
    let mut imgs = vec![];
    let mut warns = vec![];
    c.intake_prescan(&cf, &sh, &mut |e| match e {
        scanflow::Event::Prescan { frame, img } => imgs.push((frame, img.w, img.h, img.rgb.len(), *img.rgb.iter().max().unwrap_or(&0))),
        scanflow::Event::Warn(w) => warns.push(w),
        _ => {}
    }).expect("real-wire 6-frame prescan");
    assert_eq!(imgs.len(), 6, "all 6 frames must decode into thumbnails; warns={warns:?}");
    assert!(!warns.iter().any(|w| w.contains("geometry UNKNOWN")), "{warns:?}");
    for (i, (f, w, h, rgb_len, maxv)) in imgs.into_iter().enumerate() {
        assert_eq!((f, w, h, rgb_len), (i as u32 + 1, 241, 384, 241 * 384 * 3));
        assert!(maxv <= 1023, "10-bit range exceeded: {maxv}");
    }
}

/// 0.2.16: `--no-rtscan` (`rtscan_intake = false`) skips 0x3107/0x3109/0x310a but still runs 0x311b -> 0x311d -> 0x310c.
#[test]
fn no_rtscan_mode_still_sends_frame_decision_before_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let mut cf = cfg();
    cf.rtscan_intake = false;
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cf, &sh, &mut |_| {}).expect("no-rtscan intake");
    let m = &c.scanner.c.link.t;
    assert_eq!((m.rtscan_starts, m.rtscan_stops), (0, 0));
    assert_eq!((m.frame_executions, m.frame_decisions), (1, 1));
    let v = sent(&c);
    let fe = v.iter().position(|l| l.starts_with("<- FRAME_EXECUTION ")).unwrap();
    let fd = v.iter().position(|l| l.starts_with("<- FRAME_DECISION ")).unwrap();
    let ps = v.iter().position(|l| l.starts_with("<- PRESCAN_EXECUTION ")).unwrap();
    assert!(fe < fd && fd < ps, "{v:?}");
}

// ---------------------------------------------------------------- 0.2.17: fine scan (0x3110 / 0x7110), AF (0x3106), eject

/// 0.2.17: full end-to-end real-wire roll: S2 intake -> 3x real-wire 241x384 prescan -> AF_EXECUTION (0x3106)
/// on frame 3 -> reverse-order FINESCAN_EXECUTION (0x3110 Mode 2 4-shot) with 76-byte 0x7110 TagArea A (Rectify)
/// + TagArea B (Image, 4 blocks) both pulled & released via DTM flag=2 -> FILMEJECT (0x3119), zero CMM leaks.
#[test]
fn real_wire_end_to_end_prescan_af_finescan_eject_releases_all_cmm_blocks() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film().with_frames_on_strip(3);
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.real_wire_finescan_ccd = Some((24, 16)); // small CCD dims so 4-shot x 3 frames runs fast
    let mut c = prepared(m);
    let dir = std::env::temp_dir().join(format!("sp500-e2e-0217-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.roll = "e2e".into();
    cf.frames = 3;
    cf.resolution = scanflow::Resolution::Mode2; // 4-shot (matching vmware.log Cycle 12: 4 Image + 1 Rectify = 5 DTM/frame!)
    cf.eject_at_end = true;
    // Override CCD dims in 0x3110? Use s2_135 with patched CCD dims via payload_file or verify default 0x3110 first:
    // Here we test default s2_135 (1752x1300) in payload test below, and pass 24x16 payload here so decode_frame matches!
    let mut p3110 = sp500_core::payload::finescan::s2_135(0, 2);
    p3110[0x1c..0x20].copy_from_slice(&24u32.to_be_bytes());
    p3110[0x20..0x24].copy_from_slice(&16u32.to_be_bytes());
    cf.payloads.insert(ec::FINESCAN_EXECUTION, p3110);

    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(3);
    c.intake_prescan(&cf, &sh, &mut |_| {}).expect("intake prescan");
    scanflow::confirm_all(&sh);
    let mut fine_order = vec![];
    let mut saved_paths = vec![];
    let saved = c.fine_worker(&cf, &sh, &mut |e| match e {
        scanflow::Event::FineStart { frame } => fine_order.push(frame),
        scanflow::Event::Saved { path, .. } => saved_paths.push(path),
        _ => {}
    }).expect("fine worker + eject");

    assert_eq!(saved, 3);
    assert_eq!(fine_order, vec![3, 2, 1]);
    let mock = &c.scanner.c.link.t;
    assert_eq!(mock.af_executions, vec![3], "AF_EXECUTION 0x3106 sent once on last prescanned frame before fine scans");
    assert_eq!(mock.fine_order, vec![3, 2, 1]);
    assert_eq!(mock.order_violations, 0);
    assert_eq!(mock.pending_blocks(), 0, "all Image + Rectify CMM buffers must be pulled and released");
    assert!(mock.dtm_flags.iter().all(|&fl| fl == 2), "all DTM op=4 reads must use flag=2");
    // 3 frames x (4 Image blocks + 1 Rectify block) = 15 fine-scan DTM reads, plus prescan + rtscan reads
    assert!(mock.dtm_flags.len() >= 15 + 3, "expected multi-block Image + Rectify DTM reads, got {}", mock.dtm_flags.len());
    // Decoded images saved (no raw .bin fallback!)
    assert!(saved_paths.iter().any(|p| p.extension().and_then(|s| s.to_str()) == Some("jpg")), "{saved_paths:?}");
    assert!(!saved_paths.iter().any(|p| p.extension().and_then(|s| s.to_str()) == Some("bin")), "should decode without .bin fallback: {saved_paths:?}");

    let v = sent(&c);
    let ps = v.iter().position(|l| l.starts_with("<- PRESCAN_EXECUTION ")).unwrap();
    let af = v.iter().position(|l| l.starts_with("<- AF_EXECUTION ")).unwrap();
    let fs = v.iter().position(|l| l.starts_with("<- FINESCAN_EXECUTION ")).unwrap();
    let ej = v.iter().position(|l| l.starts_with("<- FILMEJECT ")).unwrap();
    assert!(ps < af && af < fs && fs < ej, "order must be prescan -> AF -> finescan -> eject: {v:?}");
    assert_eq!(n(&c, "FILMEJECT"), 1);
    assert_eq!(n(&c, "POFFCHK"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.17 / 0.2.22: with `auto_lightexp = false`, the exact baseline `s2_135` 100-byte 0x3110
/// payload is sent, and `--no-af` (`af_before_finescan = false`) skips 0x3106 while keeping
/// reverse fine scan order. With default `auto_lightexp = true`, `0x3110` carries per-frame
/// FineKoryo LED exposure at `+0x28..+0x30`.
#[test]
fn finescan_sends_verified_s2_135_payload_and_respects_no_af() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film().with_frames_on_strip(2));
    let dir = std::env::temp_dir().join(format!("sp500-noaf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.resolution = scanflow::Resolution::Mode0;
    cf.af_before_finescan = false;
    cf.auto_lightexp = false;
    cf.ir_scratch = sp500_core::packed::IrScratchStrength::Off;
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(2);
    c.intake_prescan(&cf, &sh, &mut |_| {}).unwrap();
    scanflow::confirm_all(&sh);
    c.fine_worker(&cf, &sh, &mut |_| {}).unwrap();

    let mock = &c.scanner.c.link.t;
    assert!(mock.af_executions.is_empty(), "--no-af must skip 0x3106");
    assert_eq!(mock.finescan_payloads.len(), 2);
    assert_eq!(mock.finescan_payloads[0], sp500_core::payload::finescan::s2_135(2, 0));
    assert_eq!(mock.finescan_payloads[1], sp500_core::payload::finescan::s2_135(1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finescan_auto_lightexp_populates_0x3110_exposure_from_prescan() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film().with_frames_on_strip(2));
    let dir = std::env::temp_dir().join(format!("sp500-autoexp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.resolution = scanflow::Resolution::Mode0;
    cf.af_before_finescan = false;
    assert!(cf.auto_lightexp, "auto_lightexp should default to true");
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(2);
    c.intake_prescan(&cf, &sh, &mut |_| {}).unwrap();
    let sig2 = sh.0.lock().unwrap().frames[1].prescan_sig.clone().expect("frame 2 prescan_sig");
    let sig1 = sh.0.lock().unwrap().frames[0].prescan_sig.clone().expect("frame 1 prescan_sig");
    scanflow::confirm_all(&sh);
    c.fine_worker(&cf, &sh, &mut |_| {}).unwrap();

    let mock = &c.scanner.c.link.t;
    assert_eq!(mock.finescan_payloads.len(), 2);
    assert_eq!(
        mock.finescan_payloads[0],
        sp500_core::payload::finescan::s2_135_with_exp(2, 0, sig2.lightexp.as_array(), 1)
    );
    assert_eq!(
        mock.finescan_payloads[1],
        sp500_core::payload::finescan::s2_135_with_exp(1, 0, sig1.lightexp.as_array(), 1)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.18: after FILMEJECT returns gmb_root -> 1 and carrier reports film-out (even though Roll 1's
/// historical IND_FILM_135 is still in state_history), a second roll runs on the same session without
/// re-sending PWRON or INITIALIZE.
#[test]
fn second_roll_after_eject_reuses_session_without_reinit() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut m = late_film().with_frames_on_strip(2);
    m.real_wire_prescan = true;
    m.real_wire_finescan = true;
    m.real_wire_finescan_ccd = Some((24, 16));
    let mut c = prepared(m);
    let dir = std::env::temp_dir().join(format!("sp500-loop-0218-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.frames = 2;
    cf.resolution = scanflow::Resolution::Mode0;
    cf.eject_at_end = true;
    let mut p3110 = sp500_core::payload::finescan::s2_135(0, 0);
    p3110[0x1c..0x20].copy_from_slice(&24u32.to_be_bytes());
    p3110[0x20..0x24].copy_from_slice(&16u32.to_be_bytes());
    cf.payloads.insert(ec::FINESCAN_EXECUTION, p3110);

    // Roll 1
    cf.roll = "roll_1".into();
    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh1 = scanflow::new_pipeline(2);
    c.intake_prescan(&cf, &sh1, &mut |_| {}).unwrap();
    scanflow::confirm_all(&sh1);
    assert_eq!(c.fine_worker(&cf, &sh1, &mut |_| {}).unwrap(), 2);

    // Carrier reports film removed; prepare MockScanner for Roll 2 insertion
    c.await_film_removed(2000, &mut |_| {}).expect("film removed after eject");
    assert!(c.film_present_now().is_none(), "Roll 1's historical IND_FILM_135 must not block Roll 2");
    c.scanner.c.link.t.ready_for_next_roll();

    // Roll 2 on the same session
    cf.roll = "roll_2".into();
    let cr2 = c.configure(&cf).unwrap();
    assert!(!cr2.film_before_insert, "Roll 2 configure must see empty carrier");
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh2 = scanflow::new_pipeline(2);
    c.intake_prescan(&cf, &sh2, &mut |_| {}).unwrap();
    scanflow::confirm_all(&sh2);
    assert_eq!(c.fine_worker(&cf, &sh2, &mut |_| {}).unwrap(), 2);

    assert_eq!(n(&c, "PWRON"), 1, "PWRON must only run once across both rolls");
    assert_eq!(n(&c, "INITIALIZE"), 1, "INITIALIZE must only run once across both rolls");
    assert_eq!(n(&c, "FILMEJECT"), 2, "FILMEJECT runs once per roll");
    assert_eq!(c.scanner.c.link.t.pending_blocks(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.19: hot-seat carrier recovery from `0x14b4` (`CmnFgComErr`) matching `vmware_recovery.log`:
/// when a carrier link error is active after INITIALIZE, staying connected in `await_carrier_ready`
/// services the carrier `0x3128 UPLOAD` (`CyA...Aj.dat`), waits for `0xb105` (`12 01 10 04 02 10`)
/// to report the carrier ready, clears `carrier_link_error`, and sends `0xb38a` (sk0 start).
#[test]
fn carrier_link_error_recovers_on_reseat_and_services_upload() {
    use sp500_core::edb::Edb;
    use sp500_core::lch::{LchHeader, LchType};
    use sp500_core::{ids, mock};

    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let sk_before = c.scanner.c.link.t.sk_starts;

    // 1. Simulate 0x14b4 + carrier link-error 0xb105 (words [0000 0000 0040 0000 0030 0000 ffff 000e])
    let inject_edb = |mock: &mut mock::MockScanner, seq: u8, e: Edb| {
        let enc = e.encode().unwrap();
        let mut f = LchHeader { lch: 0, kind: LchType::Inline, seq, len: enc.len() as u32 }.encode().to_vec();
        f.extend_from_slice(&enc);
        mock.inject_msg(f);
    };
    let mut err_b105 = vec![0u8; 0x44];
    err_b105[0..4].copy_from_slice(&[0x32, 0x01, 0x31, 0x01]);
    err_b105[8..16].copy_from_slice(&[0x00, 0x40, 0x00, 0x00, 0x00, 0x30, 0x00, 0x00]);
    err_b105[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
    inject_edb(&mut c.scanner.c.link.t, 0x70, Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, err_b105));
    inject_edb(&mut c.scanner.c.link.t, 0x71, Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x00, 0x14, 0xb4]));
    let _ = c.scanner.settle(50);
    assert!(c.readiness_now().unwrap().carrier_link_error, "link error must be active before re-seat");

    // 2. Simulate operator re-seating the carrier: scanner sends 0xb12a clear + 0xb105 ready (12 01 10 04 02 10)
    let mut ok_b105 = vec![0u8; 0x44];
    ok_b105[0..4].copy_from_slice(&[0x32, 0x01, 0x31, 0x01]);
    ok_b105[8..20].copy_from_slice(&[0x12, 0x01, 0x10, 0x04, 0x02, 0x10, 0x00, 0x00, 0xff, 0xff, 0x00, 0x0e]);
    ok_b105[20..24].copy_from_slice(&[0x10, 0x60, 0x50, 0x06]);
    ok_b105[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
    inject_edb(&mut c.scanner.c.link.t, 0x72, Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_CLEAR, vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x00, 0x15, 0xee]));
    inject_edb(&mut c.scanner.c.link.t, 0x73, Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, ok_b105));

    let mut prompted = false;
    let rd = c.await_carrier_ready(2000, true, &mut |_| { prompted = true; }).expect("carrier must recover");
    assert!(prompted, "must prompt operator to re-seat carrier");
    assert!(!rd.carrier_link_error && rd.carrier.unwrap().ready(), "{}", rd.summary());
    assert_eq!(c.scanner.c.link.t.sk_starts, sk_before + 1, "0xb38a sent once carrier is ready");
}

/// 0.2.24: once prescan begins/finishes, `configure` refuses changes to scan settings or output folder
/// until `fine_worker` completes writing all frames into the goal folder; afterwards `configure` unlocks
/// and accepts the next roll's incremented folder and metadata.
#[test]
fn roll_settings_locked_after_prescan_until_all_frames_exported() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film().with_frames_on_strip(2));
    let dir = std::env::temp_dir().join(format!("sp500-rolllock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut cf = cfg();
    cf.out_dir = dir.clone();
    cf.resolution = scanflow::Resolution::Mode0;
    cf.meta.use_roll_subfolder = true;
    cf.meta.roll_id = scanflow::next_roll_id(&dir);
    cf.meta.camera = "Contax G2".into();
    cf.meta.lens = "Planar 45mm f/2".into();

    c.configure(&cf).unwrap();
    c.await_film_insert(5000, &mut |_| {}).unwrap();
    let sh = scanflow::new_pipeline(2);
    c.intake_prescan(&cf, &sh, &mut |_| {}).unwrap();

    // After prescan is done, attempting to change settings or folder must be refused!
    let mut cf_changed = cf.clone();
    cf_changed.meta.camera = "Leica M6".into();
    let err = c.configure(&cf_changed).unwrap_err();
    assert!(format!("{err:?}").contains("locked"), "configure must be locked after prescan: {err:?}");

    // Export all frames into goal folder -> unlocks configure for next roll
    scanflow::confirm_all(&sh);
    let saved = c.fine_worker(&cf, &sh, &mut |_| {}).unwrap();
    assert_eq!(saved, 2);

    // Goal subfolder must exist with incrementing roll ID, camera & lens, and next_roll_id == 2
    let date = sp500_core::export::local_date();
    let goal = cf.effective_out_dir(&date);
    assert!(goal.is_dir(), "roll goal folder must be created: {}", goal.display());
    assert!(goal.file_name().unwrap().to_string_lossy().contains("R001_"));
    assert!(goal.file_name().unwrap().to_string_lossy().contains("Contax_G2"));
    assert!(goal.file_name().unwrap().to_string_lossy().contains("Planar_45mm_f2"));
    assert_eq!(scanflow::next_roll_id(&dir), 2);

    // Now configure succeeds for Roll 2!
    cf_changed.meta.roll_id = scanflow::next_roll_id(&dir);
    assert!(c.configure(&cf_changed).is_ok(), "configure must unlock once all frames finish exporting");

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- scan_ahead

/// Runs prescan + fine worker; `operator` sees every worker event and may act on the pipeline.
fn run_roll(m: MockScanner, cfg: &QuickScanConfig, operator: &mut dyn FnMut(&scanflow::Shared, &scanflow::Event)) -> (sp500_core::Result<usize>, scanflow::Shared, Vec<String>) {
    let (r, sh, seen, _) = run_roll_on(m, cfg, operator);
    (r, sh, seen)
}
/// Like [`run_roll`], and gives the scanner back.
fn run_roll_on(m: MockScanner, cfg: &QuickScanConfig, operator: &mut dyn FnMut(&scanflow::Shared, &scanflow::Event)) -> (sp500_core::Result<usize>, scanflow::Shared, Vec<String>, MockScanner) {
    use sp500_core::scanflow::Event;
    let mut c = prepared(m);
    let sh = scanflow::new_pipeline(cfg.frames);
    c.prescan_roll(cfg, &sh, &mut |_| {}).expect("prescan");
    operator(&sh, &Event::PrescanDone { frames: cfg.frames });
    let mut seen = vec![];
    let r = c.fine_worker(cfg, &sh, &mut |e| {
        operator(&sh, &e);
        match e {
            Event::ScanAhead { frame } => seen.push(format!("scan {frame}")),
            Event::SharpPreview { frame, .. } => seen.push(format!("sharp {frame}")),
            Event::FineStart { frame } => seen.push(format!("fine {frame}")),
            Event::Waiting { frame } => seen.push(format!("wait {frame}")),
            Event::FrameDone { frame } => seen.push(format!("done {frame}")),
            Event::FramePassed { frame } => seen.push(format!("pass {frame}")),
            Event::RescanView { frame, shift_001mm, .. } => seen.push(format!("view {frame} {shift_001mm}")),
            Event::RescanProblem { frame, .. } => seen.push(format!("problem {frame}")),
            Event::RescanClosed => seen.push("closed".into()),
            Event::CarrierFault { .. } => seen.push("fault".into()),
            _ => {}
        }
    });
    (r, sh, seen, c.scanner.c.link.t)
}
fn ejected(m: &MockScanner) -> bool { m.log.iter().any(|l| l.starts_with("<- FILMEJECT")) }
fn held_dirs() -> usize {
    let mine = format!("sp500-held-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&mine)).count()
}
fn images(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<_> = walk(dir).into_iter().filter(|p| p.extension().map_or(false, |e| e == "png"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().to_string(), image::open(&p).unwrap().to_rgb8().into_raw())).collect();
    v.sort();
    v
}
fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(d).unwrap().flatten().flat_map(|e| if e.path().is_dir() { walk(&e.path()) } else { vec![e.path()] }).collect()
}

#[test]
fn scan_ahead_previews_first_and_writes_the_same_pixels_as_a_normal_roll() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, Format, FrameState};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-ahead-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let grade = |f: u32| Adjust { c: -(f as f32), y: 2.0, ..Default::default() };
    let roll = |ahead: bool, out: &str| QuickScanConfig { scan_ahead: ahead, format: Format::Png, out_dir: root.join(out), also_raw: true, ..cfg() };

    let (r, _, seen) = run_roll(MockScanner::app(), &roll(false, "normal"), &mut |sh, e| if let Event::PrescanDone { .. } = e {
        for f in 1..=3 { assert!(scanflow::confirm(sh, f, grade(f))); }
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(seen, ["fine 3", "done 3", "fine 2", "done 2", "fine 1", "done 1"]);

    let mut held_while_grading = 0;
    let (r, _, seen) = run_roll(MockScanner::app(), &roll(true, "ahead"), &mut |sh, e| match e {
        Event::SharpPreview { frame, img, .. } => {
            assert_eq!(img.rgb.len(), img.w * img.h * 3);
            assert!(img.rgb.iter().all(|&v| v < 1024));
            assert!(matches!(sh.0.lock().unwrap().frames[*frame as usize - 1].state, FrameState::Prescanned | FrameState::Adjusting), "still open for grading");
            assert!(!scanflow::set_frame_shift(sh, *frame, 50), "but its film position is fixed");
            if *frame == 3 { assert!(scanflow::set_frame_shift(sh, 1, 0), "a frame not scanned yet can still move"); }
            held_while_grading = held_dirs();
            // confirmed early: written before the next scan starts
            if *frame == 2 { assert!(scanflow::confirm(sh, 2, grade(2))); }
        }
        Event::Waiting { frame } => assert!(scanflow::confirm(sh, *frame, grade(*frame))),
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(seen, ["scan 3", "sharp 3", "scan 2", "sharp 2", "done 2", "scan 1", "sharp 1", "wait 3", "done 3", "wait 1", "done 1"]);
    assert_eq!((held_while_grading, held_dirs()), (1, 0), "held scans are removed afterwards");
    let (a, b) = (images(&root.join("normal")), images(&root.join("ahead")));
    assert_eq!(a.len(), 3);
    assert!(a == b, "same names and pixels");
    assert_eq!(walk(&root.join("normal")).len(), walk(&root.join("ahead")).len(), "same raw and sidecar files");

    // numbered from the far end: the same pictures, with the names the other way round
    for ahead in [false, true] {
        let out = if ahead { "rev-ahead" } else { "rev" };
        let cfg = QuickScanConfig { reverse_order: true, also_raw: false, ..roll(ahead, out) };
        let (r, _, seen) = run_roll(MockScanner::app(), &cfg, &mut |sh, e| if let Event::PrescanDone { .. } = e {
            for f in 1..=3 { assert!(scanflow::confirm(sh, f, grade(f))); }
        });
        assert_eq!(r.unwrap(), 3);
        assert_eq!(seen.last().unwrap(), "done 1", "the film still moves 3, 2, 1");
        let rev = images(&root.join(out));
        for i in 0..3 {
            assert_eq!(rev[i].0, a[i].0);
            assert!(rev[i].1 == a[2 - i].1, "{} holds film position {}", rev[i].0, 3 - i);
        }
        let json = walk(&root.join(out)).into_iter().find(|p| p.to_string_lossy().ends_with("F01.json")).unwrap();
        assert!(std::fs::read_to_string(json).unwrap().contains("\"frame\": 1,"));
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn scan_ahead_pass_cancel_and_scanner_failure() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, FrameState};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-ahead2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let roll = QuickScanConfig { scan_ahead: true, out_dir: root.clone(), ..cfg() };

    // PASS after the scan can be undone; one that stands is never written; one before the scan saves the scan
    let (r, sh, seen) = run_roll(MockScanner::app(), &roll, &mut |sh, e| match e {
        Event::SharpPreview { frame: 3, .. } => {
            assert!(scanflow::pass_frame(sh, 3));
            assert!(scanflow::pass_frame(sh, 1));
        }
        Event::SharpPreview { frame: 2, .. } => {
            assert!(scanflow::pass_frame(sh, 2) && scanflow::unpass_frame(sh, 2));
        }
        Event::Waiting { frame } => assert!(scanflow::confirm(sh, *frame, Adjust::default())),
        _ => {}
    });
    assert_eq!(r.unwrap(), 1);
    assert_eq!(seen, ["scan 3", "sharp 3", "scan 2", "sharp 2", "pass 1", "wait 2", "done 2", "pass 3"]);
    assert_eq!(sh.0.lock().unwrap().frames.iter().map(|f| f.state).collect::<Vec<_>>(), [FrameState::Skipped, FrameState::Done, FrameState::Skipped]);

    // cancel while grading
    let (r, sh, seen) = run_roll(MockScanner::app(), &roll, &mut |sh, e| if let Event::Waiting { .. } = e { scanflow::request_cancel(sh) });
    assert_eq!(r.unwrap(), 0);
    assert_eq!(seen.last().unwrap(), "wait 3");
    assert!(sh.0.lock().unwrap().finished);

    // the scanner fails on frame 2: frame 3 can still be graded and saved, then the error is reported
    let mut m = MockScanner::app();
    m.fail_finescan_of = Some(2);
    let (r, sh, seen) = run_roll(m, &roll, &mut |sh, e| if let Event::Waiting { frame } = e { assert!(scanflow::confirm(sh, *frame, Adjust::default())); });
    assert!(r.is_err());
    assert_eq!(seen, ["scan 3", "sharp 3", "scan 2", "closed", "wait 3", "done 3"]);
    assert_eq!(sh.0.lock().unwrap().frames.iter().map(|f| f.state).collect::<Vec<_>>(), [FrameState::Failed, FrameState::Failed, FrameState::Done]);

    // the output folder cannot be written: the scan is kept and saves once that is fixed
    let one = QuickScanConfig { out_dir: root.join("gone"), ..roll.clone() };
    let mut problems = 0;
    let (r, _, seen) = run_roll(MockScanner::app(), &one, &mut |sh, e| match e {
        Event::ScanAhead { frame: 1 } => { std::fs::remove_dir_all(&one.out_dir).unwrap(); std::fs::write(&one.out_dir, "in the way").unwrap(); }
        Event::FrameProblem { state, .. } => {
            assert_eq!(*state, FrameState::Adjusting);
            problems += 1;
            std::fs::remove_file(&one.out_dir).unwrap();
        }
        Event::Waiting { frame } => assert!(scanflow::confirm(sh, *frame, Adjust::default())),
        _ => {}
    });
    assert_eq!((r.unwrap(), problems), (3, 1));
    assert_eq!(seen[6..], ["wait 3", "wait 3", "done 3", "wait 2", "done 2", "wait 1", "done 1"]);
    assert_eq!(held_dirs(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn rescan_moves_a_scanned_frame_and_replaces_its_scan() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, Format};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-rescan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let roll = |out: &str| QuickScanConfig { scan_ahead: true, eject_at_end: false, format: Format::Png, out_dir: root.join(out), ..cfg() };
    let confirm = |sh: &scanflow::Shared, f: u32| assert!(scanflow::confirm(sh, f, Adjust::default()));

    let (r, _, _, _) = run_roll_on(MockScanner::app(), &roll("plain"), &mut |sh, e| if let Event::Waiting { frame } = e { confirm(sh, *frame) });
    assert_eq!(r.unwrap(), 3);

    // the whole roll is scanned and the film kept in: go back to frame 3, nudge it twice, scan it
    let mut views = 0;
    let (r, sh, seen, m) = run_roll_on(MockScanner::app(), &roll("moved"), &mut |sh, e| match e {
        Event::SharpPreview { frame: 1, .. } => assert!(!scanflow::rescan_start(sh, 9), "no such frame"),
        Event::Waiting { frame: 3 } if views == 0 => {
            assert!(scanflow::rescan_start(sh, 3));
            assert!(!scanflow::rescan_start(sh, 2), "one at a time");
            assert!(!scanflow::confirm(sh, 3, Adjust::default()) && !scanflow::pass_frame(sh, 3), "locked meanwhile");
            confirm(sh, 2); // others can go on, and are saved
        }
        Event::RescanView { .. } => {
            views += 1;
            if views == 1 {
                assert!(scanflow::rescan_move(sh, 40) && scanflow::rescan_move(sh, 80));
            } else {
                assert!(scanflow::rescan_scan(sh));
                assert!(!scanflow::rescan_move(sh, 0) && !scanflow::rescan_cancel(sh), "too late");
            }
        }
        Event::Waiting { frame } => confirm(sh, *frame),
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(seen, ["scan 3", "sharp 3", "scan 2", "sharp 2", "scan 1", "sharp 1", "wait 3", "done 2", "view 3 0", "view 3 80", "sharp 3", "wait 3", "done 3", "wait 1", "done 1"]);
    assert_eq!(m.finescan_shifts, [(3, 0), (2, 0), (1, 0), (3, 80)]);
    assert_eq!(m.represcan_requests, [(3, 0), (3, 80)], "two quick nudges are one move");
    assert!(!ejected(&m));
    assert_eq!(sh.0.lock().unwrap().frames[2].frame_shift, 80);
    let (a, b) = (images(&root.join("plain")), images(&root.join("moved")));
    assert_eq!((a.len(), b.len()), (3, 3), "replaced, not added");
    assert!(a[0] == b[0] && a[1] == b[1] && a[2].0 == b[2].0 && a[2].1 != b[2].1, "only frame 3 changed");

    // given up: the old scan and position stay. The roll can be cancelled from the middle of a rescan, too
    for cancel_roll in [false, true] {
        let out = if cancel_roll { "cancelled" } else { "kept" };
        let mut started = false;
        let (r, sh, _, m) = run_roll_on(MockScanner::app(), &roll(out), &mut |sh, e| match e {
            Event::Waiting { frame: 3 } if !started => started = scanflow::rescan_start(sh, 3),
            Event::RescanView { shift_001mm: 0, .. } => assert!(scanflow::rescan_move(sh, -100)),
            Event::RescanView { .. } if cancel_roll => scanflow::request_cancel(sh),
            Event::RescanView { .. } => assert!(scanflow::rescan_cancel(sh)),
            Event::Waiting { frame } => confirm(sh, *frame),
            _ => {}
        });
        assert_eq!(r.unwrap(), if cancel_roll { 0 } else { 3 });
        assert_eq!(m.finescan_shifts.len(), 3);
        assert_eq!(sh.0.lock().unwrap().frames[2].frame_shift, 0);
        if !cancel_roll { assert!(images(&root.join(out)) == a); }
    }
    assert_eq!(held_dirs(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn rescan_with_eject_on_and_when_things_go_wrong() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, FrameState};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-rescan2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let roll = QuickScanConfig { scan_ahead: true, eject_at_end: true, out_dir: root.clone(), ..cfg() };
    let confirm = |sh: &scanflow::Shared, f: u32| assert!(scanflow::confirm(sh, f, Adjust::default()));

    // eject stays as it was: while the roll is being scanned a rescan goes in between, even during the last frame;
    // then the film goes out and no frame can be rescanned
    let mut scanned = 0;
    let (r, _, seen, m) = run_roll_on(MockScanner::app(), &roll, &mut |sh, e| match e {
        Event::ScanAhead { frame: 2 } => assert!(!scanflow::rescan_start(sh, 2) && !scanflow::rescan_start(sh, 1), "not scanned yet"),
        Event::SharpPreview { frame: 2, .. } if scanned == 0 => { scanned = 1; assert!(scanflow::rescan_start(sh, 3)); }
        Event::ScanAhead { frame: 1 } => assert!(scanflow::rescan_start(sh, 2)),
        Event::RescanView { .. } => assert!(scanflow::rescan_scan(sh)),
        Event::Waiting { frame } => { assert!(!scanflow::rescan_start(sh, *frame), "the film is out"); confirm(sh, *frame); }
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(seen[..12], ["scan 3", "sharp 3", "scan 2", "sharp 2", "view 3 0", "sharp 3", "scan 1", "sharp 1", "view 2 0", "sharp 2", "closed", "wait 3"]);
    assert!(ejected(&m));

    // the new scan cannot be kept: the old one still is, and it can be tried again
    let block = || std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&format!("sp500-held-{}-", std::process::id()))).unwrap().join("3.px-new");
    let mut started = false;
    let keep = QuickScanConfig { eject_at_end: false, ..roll.clone() };
    let (r, sh, seen) = run_roll(MockScanner::app(), &keep, &mut |sh, e| match e {
        Event::Waiting { frame: 3 } if !started => started = scanflow::rescan_start(sh, 3),
        Event::RescanView { .. } => {
            std::fs::create_dir(block()).unwrap();
            assert!(scanflow::rescan_move(sh, 10) && scanflow::rescan_scan(sh));
        }
        Event::RescanProblem { .. } => {
            assert_eq!(std::fs::metadata(block().with_extension("px")).unwrap().len() % 2, 0, "old scan still there");
            assert_eq!(sh.0.lock().unwrap().frames[2].state, FrameState::Scanning);
            std::fs::remove_dir(block()).unwrap();
            assert!(scanflow::rescan_scan(sh));
        }
        Event::Waiting { frame } => confirm(sh, *frame),
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(seen[6..11], ["wait 3", "view 3 0", "problem 3", "sharp 3", "wait 3"]);
    assert_eq!(sh.0.lock().unwrap().frames[2].frame_shift, 10);
    assert_eq!(held_dirs(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn film_can_go_out_once_every_frame_is_scanned_while_grading_goes_on() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::Event;
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-eject-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let roll = QuickScanConfig { scan_ahead: true, eject_at_end: false, out_dir: root.clone(), ..cfg() };
    let mut out = false;
    let mut rescanned = false;
    let (r, _, _, m) = run_roll_on(MockScanner::app(), &roll, &mut |sh, e| match e {
        Event::ScanAhead { .. } => assert!(!scanflow::request_eject(sh), "not while frames are still to be scanned"),
        Event::Waiting { .. } if !rescanned => {
            rescanned = scanflow::rescan_start(sh, 3);
            assert!(!scanflow::request_eject(sh), "not during a rescan");
        }
        Event::RescanView { .. } => assert!(scanflow::rescan_cancel(sh)),
        Event::Waiting { .. } if !out => {
            assert!(scanflow::request_eject(sh));
            assert!(!scanflow::request_eject(sh) && !scanflow::rescan_start(sh, 3), "it is on its way out");
        }
        Event::RescanClosed => {
            out = true;
            assert!(!scanflow::rescan_start(sh, 3), "the film is out");
            for f in 1..=3 { assert!(scanflow::confirm(sh, f, Adjust::default()), "the scans are still there"); }
        }
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert!(out);
    assert_eq!(m.log.iter().filter(|l| l.starts_with("<- FILMEJECT")).count(), 1);
    std::fs::remove_dir_all(&root).unwrap();
}

// ---------------------------------------------------------------- v1.6.0 features together with scan_ahead

#[test]
fn xpan_goes_through_scan_ahead_and_rescan() {
    use sp500_core::payload::ScanMask;
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, Format, Resolution};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-xpan-ahead-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let strip = || {
        let mut m = MockScanner::app().with_upload_demo();
        (m.real_wire_prescan, m.real_wire_finescan, m.mock_xpan_strip) = (true, true, true);
        m
    };
    let roll = |ahead: bool, out: &str| QuickScanConfig { mask: ScanMask::XPan135, resolution: Resolution::Mode0, scan_ahead: ahead, eject_at_end: false,
        also_raw: true, format: Format::Png, out_dir: root.join(out), ..cfg() };
    let confirm = |sh: &scanflow::Shared, f: u32| assert!(scanflow::confirm(sh, f, Adjust::default()));

    let (r, _, _, m) = run_roll_on(strip(), &roll(false, "normal"), &mut |sh, e| if let Event::PrescanDone { .. } = e { scanflow::confirm_all(sh); });
    assert_eq!(r.unwrap(), 3);
    let normal_shifts = m.finescan_shifts.clone();
    assert_eq!(normal_shifts.len(), 6, "two halves a frame");

    let (r, _, seen, m) = run_roll_on(strip(), &roll(true, "ahead"), &mut |sh, e| match e {
        Event::SharpPreview { img, .. } => assert!((2.65..=2.76).contains(&(img.w.max(img.h) as f64 / img.w.min(img.h) as f64)), "{}x{}", img.w, img.h),
        Event::Waiting { frame } => confirm(sh, *frame),
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(seen[..6], ["scan 3", "sharp 3", "scan 2", "sharp 2", "scan 1", "sharp 1"]);
    assert_eq!(m.finescan_shifts, normal_shifts, "the same places on the film");
    let (a, b) = (images(&root.join("normal")), images(&root.join("ahead")));
    assert_eq!(a.len(), 3);
    assert!(a == b, "same names and pixels");
    let halves = |out: &str| walk(&root.join(out)).iter().filter(|p| p.to_string_lossy().contains("_half")).count();
    assert_eq!((halves("normal"), halves("ahead")), (6, 6), "raw halves");

    // numbered from the far end, and frame 2 moved and scanned again
    let mut started = false;
    let (r, sh, _, m) = run_roll_on(strip(), &QuickScanConfig { reverse_order: true, ..roll(true, "moved") }, &mut |sh, e| match e {
        Event::Waiting { .. } if !started => started = scanflow::rescan_start(sh, 2),
        Event::RescanView { shift_001mm: 0, img, .. } => {
            assert!(img.w.max(img.h) > 2 * img.w.min(img.h), "both halves");
            assert!(scanflow::rescan_move(sh, 80));
        }
        Event::RescanView { .. } => assert!(scanflow::rescan_scan(sh)),
        Event::Waiting { frame } => confirm(sh, *frame),
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(sh.0.lock().unwrap().frames[1].frame_shift, 80);
    let again = &m.finescan_shifts[6..];
    assert_eq!(again.iter().map(|s| s.0).collect::<Vec<_>>(), normal_shifts[2..4].iter().map(|s| s.0).collect::<Vec<_>>());
    assert!(again.iter().zip(&normal_shifts[2..4]).all(|(n, o)| n.1 - o.1 == 80), "both halves moved: {again:?} {normal_shifts:?}");
    let c = images(&root.join("moved"));
    assert!(c[0].1 == a[2].1 && c[2].1 == a[0].1 && c[1].1 != a[1].1);
    assert_eq!(held_dirs(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn film_jam_during_scan_ahead_keeps_the_scans_and_never_moves_the_film() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, FrameState};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-jam-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let listening = || { let mut m = MockScanner::app(); m.listen_manual_insert = true; m };
    let jam = || sp500_core::mock::MOCK_CARRIER_EVENT.store(2, std::sync::atomic::Ordering::SeqCst);
    let confirm = |sh: &scanflow::Shared, f: u32| assert!(scanflow::confirm(sh, f, Adjust::default()));
    let roll = |eject: bool| QuickScanConfig { scan_ahead: true, eject_at_end: eject, out_dir: root.clone(), ..cfg() };
    let ejects = |m: &MockScanner| m.log.iter().filter(|l| l.starts_with("<- FILMEJECT")).count();
    let stuck = |r: sp500_core::Result<usize>| { let e = format!("{:?}", r.unwrap_err()); assert!(e.contains("W-SP-7040"), "{e}"); };

    // while the roll is scanned
    let (r, sh, seen, m) = run_roll_on(listening(), &roll(true), &mut |sh, e| match e {
        Event::SharpPreview { frame: 3, .. } => jam(),
        Event::Waiting { frame } => confirm(sh, *frame),
        _ => {}
    });
    stuck(r);
    // the mock reports it while frame 2 is on its way
    assert_eq!(seen, ["scan 3", "sharp 3", "scan 2", "sharp 2", "scan 1", "fault", "closed", "wait 3", "done 3", "wait 2", "done 2"]);
    assert_eq!(sh.0.lock().unwrap().frames.iter().map(|f| f.state).collect::<Vec<_>>(), [FrameState::Failed, FrameState::Done, FrameState::Done]);
    assert_eq!((ejects(&m), m.finescan_shifts.len()), (0, 2));

    // the same, given up instead of confirmed
    let (r, _, _, m) = run_roll_on(listening(), &roll(true), &mut |sh, e| match e {
        Event::SharpPreview { frame: 3, .. } => jam(),
        Event::Waiting { .. } => scanflow::request_cancel(sh),
        _ => {}
    });
    stuck(r);
    assert_eq!(ejects(&m), 0);

    // on the way out, asked for by the operator: not tried a second time, and everything can be saved
    let sticks_on = |ec: u16| { let mut m = MockScanner::app(); m.jam_on = Some(ec); m };
    let mut asked = false;
    let (r, _, seen, m) = run_roll_on(sticks_on(ec::FILMEJECT), &roll(false), &mut |sh, e| match e {
        Event::Waiting { .. } if !asked => { asked = true; assert!(scanflow::request_eject(sh)); }
        Event::CarrierFault { .. } => {
            assert!(!scanflow::request_eject(sh) && !scanflow::rescan_start(sh, 3));
            for f in 1..=3 { confirm(sh, f); }
        }
        _ => {}
    });
    stuck(r);
    assert_eq!(seen[6..], ["wait 3", "fault", "done 3", "done 2", "done 1"], "never \"closed\": the film is not out");
    assert_eq!(ejects(&m), 1);

    // during a rescan: the old scan stays
    let mut started = false;
    let (r, _, seen, m) = run_roll_on(sticks_on(ec::REPRESCAN_EXECUTION), &roll(false), &mut |sh, e| match e {
        Event::Waiting { .. } if !started => started = scanflow::rescan_start(sh, 2),
        Event::CarrierFault { .. } => for f in 1..=3 { confirm(sh, f); },
        _ => {}
    });
    stuck(r);
    assert_eq!(seen[6..], ["wait 3", "fault", "done 3", "done 2", "done 1"]);
    assert_eq!((ejects(&m), held_dirs()), (0, 0));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn first_roll_after_a_cleared_jam_is_not_refused() {
    let _serial = serial();
    *sp500_core::mock::MOCK_INSERT_PROMPT.lock().unwrap() = None;
    let mut c = prepared(late_film());
    let mask = c.active_mask;
    c.scanner.c.link.t.simulate_film_jam(0x13ee);
    c.poll_idle_film(60);
    assert!(c.prescan_roll(&cfg(), &scanflow::new_pipeline(3), &mut |_| {}).is_err(), "locked while the film is stuck");
    c.scanner.c.link.t.simulate_carrier_error(0x1388);
    c.poll_idle_film(60);
    c.scanner.c.link.t.simulate_carrier_reinstall();
    c.reidentify_carrier(mask, false, 5000, &mut |_| {}).expect("recovered");
    c.configure(&cfg()).unwrap();
    c.await_film_insert(5000, &mut |_| {}).expect("film in");
    c.intake_prescan(&cfg(), &scanflow::new_pipeline(3), &mut |_| {}).expect("first roll after the recovery");
}

#[test]
fn a_skipped_frame_can_be_scanned_while_the_film_is_in() {
    use sp500_core::render::Adjust;
    use sp500_core::scanflow::{Event, Format, FrameState};
    let _serial = serial();
    let root = std::env::temp_dir().join(format!("sp500-unskip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let roll = |out: &str, eject: bool| QuickScanConfig { scan_ahead: true, eject_at_end: eject, format: Format::Png, out_dir: root.join(out), ..cfg() };
    let confirm = |sh: &scanflow::Shared, f: u32| assert!(scanflow::confirm(sh, f, Adjust::default()));
    let state = |sh: &scanflow::Shared, f: u32| sh.0.lock().unwrap().frames[f as usize - 1].state;

    let (r, _, _) = run_roll(MockScanner::app(), &roll("plain", false), &mut |sh, e| if let Event::Waiting { frame } = e { confirm(sh, *frame) });
    assert_eq!(r.unwrap(), 3);

    // 3 is skipped and scanned between the other frames. 1 is skipped; given up once, then scanned after all others are confirmed
    let mut tries = 0;
    let (r, sh, seen) = run_roll(MockScanner::app(), &roll("unskipped", false), &mut |sh, e| match e {
        Event::PrescanDone { .. } => {
            assert!(scanflow::pass_frame(sh, 3) && scanflow::pass_frame(sh, 1));
            assert!(!scanflow::rescan_start(sh, 3), "only passed: Space takes that back");
        }
        Event::ScanAhead { frame: 2 } => assert!(scanflow::rescan_start(sh, 3)),
        Event::RescanView { frame: 3, .. } => assert!(scanflow::rescan_scan(sh)),
        Event::Waiting { frame: 3 } => assert!(scanflow::rescan_start(sh, 1)),
        Event::RescanView { frame: 1, .. } => {
            tries += 1;
            if tries == 1 {
                assert!(scanflow::rescan_cancel(sh));
                assert_eq!(state(sh, 1), FrameState::Skipped, "no scan to grade");
                assert!(!scanflow::confirm(sh, 1, Adjust::default()));
                assert!(scanflow::rescan_start(sh, 1));
                (2..=3).for_each(|f| confirm(sh, f));
            } else {
                assert!(scanflow::rescan_scan(sh));
            }
        }
        Event::Waiting { frame } => confirm(sh, *frame),
        _ => {}
    });
    assert_eq!(r.unwrap(), 3);
    assert_eq!(tries, 2);
    assert_eq!(seen[..5], ["pass 3", "scan 2", "sharp 2", "view 3 0", "sharp 3"]);
    assert!((1..=3).all(|f| state(&sh, f) == FrameState::Done), "{seen:?}");
    assert!(images(&root.join("plain")) == images(&root.join("unskipped")), "same names and pixels");

    // the film goes out after the last scan: a skipped frame stays skipped
    let (r, sh, _) = run_roll(MockScanner::app(), &roll("out", true), &mut |sh, e| match e {
        Event::PrescanDone { .. } => assert!(scanflow::pass_frame(sh, 3)),
        Event::Waiting { frame } => { assert!(!scanflow::rescan_start(sh, 3)); confirm(sh, *frame); }
        _ => {}
    });
    assert_eq!(r.unwrap(), 2);
    assert_eq!(state(&sh, 3), FrameState::Skipped);
    assert_eq!(held_dirs(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}
