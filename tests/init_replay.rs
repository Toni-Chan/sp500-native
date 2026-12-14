//! 0.2.11: prepare on the three hardware logs. 0.2.8 worked (0x3493 / 0x3440 sent, carrier ready);
//! 0.2.9 and 0.2.10 reported the carrier link error 0x14b4 during PWRON, and 0.2.10 then skipped
//! 0x3493. With 0.2.11 the carrier power-on is sent anyway. Private logs, git-ignored: skipped if absent.
use sp500_core::capture::CaptureLog;
use sp500_core::controller::{Arming, ScannerController};
use sp500_core::ec;
use sp500_core::handshake::ProbeOptions;
use sp500_core::replay::{DtmServer, OrderedReplay};
use sp500_core::safety::Policy;
use sp500_core::scanflow::{QuickScanConfig, Scanner};
use sp500_core::session::EdbClient;

type Ctl = ScannerController<DtmServer<OrderedReplay>>;

fn data(name: &str) -> Option<String> {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)).ok()
}
fn host_edbs(w: &[Vec<u8>]) -> Vec<u16> {
    w.iter().filter(|w| w.len() > 8 && w[1] == 1).filter_map(|w| sp500_core::edb::Edb::decode(&w[8..]).ok()).map(|e| e.ec).collect()
}
fn ctl(text: &str, start_app: bool) -> Ctl {
    let t = DtmServer::new(OrderedReplay::from_log(text));
    let pol = Policy { allow_hw: true, allow_boot: start_app, dry_run: false };
    let mut c = ScannerController::new(Scanner::new(EdbClient::with(t, pol, CaptureLog::memory())), Arming { allow_hw: true, start_app });
    c.scanner.c.upload_dir = Some(std::env::temp_dir().join(format!("sp500-init-{}", std::process::id())));
    c
}
fn opts(start_app: bool) -> ProbeOptions {
    ProbeOptions { listen_ms: 50, stage_wait_ms: 200, query_timeout_ms: 500, app_wait_ms: 300, followup_ms: 50, start_app,
        scan: QuickScanConfig { settle_ms: 100, film_wait_ms: 100, carrier_timeout_ms: 1500, ..Default::default() }, ..Default::default() }
}
/// connect, reconnecting (second session = log after the USB stall) if 0x1077 dropped the link
fn connect(text: &str, start_app: bool) -> Ctl {
    let mut c = ctl(text, start_app);
    let r = c.connect(&opts(start_app), &mut |_| {});
    if r.needs_reconnect {
        let after = text.find("Stall").map(|i| &text[i..]).unwrap_or(text);
        let mut c2 = ctl(after, false);
        c2.scanner.c.upload_dir = c.scanner.c.upload_dir.clone();
        let r2 = c2.connect(&opts(false), &mut |_| {});
        assert!(r2.ready, "reconnect");
        return c2;
    }
    assert!(r.ready, "connect");
    c
}
fn prepare(c: &mut Ctl) -> Vec<(&'static str, sp500_core::handshake::Outcome)> {
    c.prepare(&opts(false), &mut |_| {}).steps.iter().map(|s| (s.id, s.outcome)).collect()
}

#[test]
fn hw_0_2_8_working_run_sends_carrier_power_on() {
    let Some(t) = data("hw_run_0.2.8_carrier.log") else { eprintln!("skipped"); return };
    let mut c = connect(&t, false);
    let steps = prepare(&mut c);
    let sent = host_edbs(&c.scanner.c.link.t.inner.written);
    eprintln!("0.2.8 {steps:?} sent {sent:x?}");
    let p = |e| sent.iter().position(|&x| x == e);
    assert!(p(ec::CY_VERSION_TABLE).is_some() && p(ec::CY_AFC_FEED).is_some(), "{sent:x?}");
    assert!(p(ec::PWRON) < p(ec::CY_VERSION_TABLE) && p(ec::CY_VERSION_TABLE) < p(ec::CY_AFC_FEED) && p(ec::CY_AFC_FEED) < p(ec::INITIALIZE));
}

fn link_error_run(name: &str) {
    let Some(t) = data(name) else { eprintln!("skipped {name}"); return };
    let mut c = connect(&t, true);
    let steps = prepare(&mut c);
    let sent = host_edbs(&c.scanner.c.link.t.inner.written);
    eprintln!("{name} {steps:?} sent {sent:x?}");
    assert!(sent.contains(&ec::CY_VERSION_TABLE), "0.2.11 must send 0x3493 even after 0x14b4: {sent:x?}");
    let pw = sent.iter().position(|&x| x == ec::PWRON).unwrap();
    assert!(!sent[pw..].contains(&ec::POFFCHK), "never POFFCHK after PWRON");
    assert_eq!(sent.iter().filter(|&&x| x == ec::PWRON).count(), 1);
}

#[test]
fn hw_0_2_9_link_error_run_now_sends_carrier_power_on() { link_error_run("hw_run_0.2.9_prescan_attempt.log"); }

#[test]
fn hw_0_2_10_link_error_run_now_sends_carrier_power_on() { link_error_run("hw_run_0.2.10_roll.log"); }
