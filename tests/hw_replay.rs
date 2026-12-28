//! Regression tests for the first real-hardware run (sp500-probe 0.2.0, Dec 2026).
//!
//! The original capture log is not in the repo. `first_run_log()` rebuilds its IN/OUT frames from
//! the facts recorded in docs/PROTOCOL.md §3.4 [DATA]: scanner announce 0002->3053 with 11 oids,
//! repeated resolves for 0x1021, our 9021 {3101} / 9020 {3201}, POFFCHK and RUNNINGLOG to 0x3201,
//! 4 resolves for 0x3201 1 s apart, then 0x8020 {0002, ec, 0001} 3201->3101.
//! If `tests/data/hw_run_0.2.0.log` exists (or SP500_HW_LOG points at a log) it is replayed too.
use sp500_core::capture::{hex, CaptureLog};
use sp500_core::edb::Edb;
use sp500_core::handshake::{self, Outcome::*, ProbeOptions};
use sp500_core::lch::{LchHeader, LchType};
use sp500_core::replay::{self, ReplayScanner};
use sp500_core::status;
use sp500_core::{ec, ids, mock, nn, safety, scanflow, session, Error};

struct LogW { s: String, t: f64, seq_in: u8, seq_out: u8 }
impl LogW {
    fn new() -> Self { Self { s: "# synthetic reconstruction of the 0.2.0 hardware run\n".into(), t: 0.5, seq_in: 0, seq_out: 0 } }
    fn line(&mut self, dir: &str, ep: u8, b: &[u8]) { self.s += &format!("+{:011.6}\t{dir}\t{ep:02x}\t{}\tok\t{}\n", self.t, b.len(), hex(b)); }
    fn frame(seq: u8, e: &Edb) -> Vec<u8> {
        let p = e.encode().unwrap();
        let mut m = LchHeader { lch: 0, kind: LchType::Inline, seq, len: p.len() as u32 }.encode().to_vec();
        m.extend_from_slice(&p); m
    }
    fn scanner(&mut self, e: Edb) {
        let f = Self::frame(self.seq_in, &e);
        self.line("IN", 0x84, &f);
        let ack = LchHeader { lch: 0, kind: LchType::Ack, seq: self.seq_in, len: (f.len() - 8) as u32 }.encode();
        self.line("OUT", 0x03, &ack);
        self.seq_in = self.seq_in.wrapping_add(1);
    }
    fn host(&mut self, e: Edb) {
        let f = Self::frame(self.seq_out, &e);
        self.line("OUT", 0x03, &f);
        let ack = LchHeader { lch: 0, kind: LchType::Ack, seq: self.seq_out, len: (f.len() - 8) as u32 }.encode();
        self.line("IN", 0x84, &ack);
        self.seq_out = self.seq_out.wrapping_add(1);
    }
    fn at(&mut self, t: f64) -> &mut Self { self.t = t; self }
}

fn list(o: &[u16]) -> Vec<u8> { nn::encode_list(o) }

fn first_run_log() -> String {
    let mut w = LogW::new();
    w.at(0.6).scanner(Edb::new(2, 0x3053, 0x9021, list(&nn::SEEN_LOADER_ANNOUNCE)));
    for i in 0..3 { w.at(0.7 + i as f64).scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x1021]))); }
    w.at(3.6).host(Edb::new(2, 0x1053, 0x9021, list(&[0x3101])));
    w.at(4.7).host(Edb::new(2, 0x1053, 0x9020, list(&[0x3201])));
    let mut t = 6.7;
    for req in [ec::POFFCHK, ec::RUNNINGLOG] {
        w.at(t).host(Edb::new(0x3101, 0x3201, req, sp500_core::payload::Builder::new(0x3101, 0x3201).finish()));
        for k in 0..4 { w.at(t + 0.01 + k as f64).scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x3201]))); }
        w.at(t + 0.5).scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x1021])));
        let mut p = 2u16.to_be_bytes().to_vec(); p.extend_from_slice(&req.to_be_bytes()); p.extend_from_slice(&1u16.to_be_bytes());
        w.at(t + 4.01).scanner(Edb::new(0x3201, 0x3101, 0x8020, p));
        t += 5.0;
    }
    w.s
}

fn check_first_run(a: &replay::Analysis) {
    assert_eq!(a.scanner_oids, nn::SEEN_LOADER_ANNOUNCE.to_vec());
    assert_eq!(a.stage(), nn::Stage::Loader);
    assert!(!a.scanner_oids.contains(&ids::oid::GMB_MAIN));
    assert!(a.resolves.get(&0x1021).map(|v| v.len()).unwrap_or(0) >= 1, "scanner polls for PC rtcsrv 0x1021");
    let r = &a.resolves[&0x3201];
    assert!(r.len() >= 4, "router resolves 0x3201 at least 4 times");
    let ecs: Vec<u16> = a.send_errors.iter().map(|(_, e)| e.ec).collect();
    assert!(ecs.contains(&ec::POFFCHK) && ecs.contains(&ec::RUNNINGLOG));
    for (_, e) in &a.send_errors {
        assert_eq!((e.unreachable, e.sender, e.reporter, e.reason), (0x3201, 0x3101, nn::ROUTER, 1));
    }
}

#[test]
fn analyse_reconstructed_first_run() {
    let a = replay::analyse(&first_run_log());
    check_first_run(&a);
    // resolve retry period 1 s, error 4 s after the request
    let r = &a.resolves[&0x3201];
    assert!((r[1] - r[0] - 1.0).abs() < 0.01);
    let (t_err, _) = a.send_errors[0];
    assert!((t_err - 6.7 - 4.0).abs() < 0.05);
    let s = a.summary().join("\n");
    assert!(s.contains("Loader") && s.contains("NN_SEND_ERROR") && s.contains("reason 1"), "{s}");
}

#[test]
fn capture_parser_handles_spaces_and_truncation() {
    let t = "+0008.042525    IN     84    28    ok    01 01 0d 00 00 00 00 14\n+0001.0\tIN\t82\t5000\tok\t00 11 ...(+3976 bytes not shown)\nNOTE x\n";
    let v = replay::parse_capture(t);
    assert_eq!(v.len(), 2);
    assert!(v[0].truncated && v[1].truncated);
    assert_eq!(v[0].data[..3], [1, 1, 0x0d]);
}

#[test]
fn replay_first_run_through_probe_steps() {
    // The scanner's recorded frames drive the new probe: it must detect the loader stage, never
    // send POFFCHK/RUNNINGLOG, and never send anything outside routing + the read-only 0x1090.
    let rp = ReplayScanner::from_log(&first_run_log());
    let log = CaptureLog::memory();
    let mut s = scanflow::Scanner::new(session::EdbClient::with(rp, safety::Policy::read_only(), log.clone()));
    let o = ProbeOptions { listen_ms: 300, query_timeout_ms: 200, ..Default::default() };
    let r = handshake::run(&mut s, &o, &mut |_| {});
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    assert_eq!(got, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Partial), ("S5c", Skipped), ("S6", Skipped)]);
    assert!(r[2].detail.contains("LOADER"));
    let c = &s.c;
    assert_eq!(c.remote_oids, nn::SEEN_LOADER_ANNOUNCE.to_vec());
    // 0.2.20: 0x1021 (PC rtcsrv) is now hosted and answered via 0x9021 {1021,0}
    assert!(!c.unanswered_resolves.contains_key(&0x1021));
    // everything we sent: only routing or 0x1090
    for w in &s.c.link.t.written {
        if w.len() > 8 && w[1] == 1 {
            let e = Edb::decode(&w[8..]).unwrap();
            assert!(matches!(e.ec, 0x9020 | 0x9021 | 0x1090), "unexpected {:04x}", e.ec);
            if e.ec == 0x1090 { assert_eq!((e.sid, e.did, e.payload.len()), (0x3101, 0x3030, 0)); }
            if e.ec & 0xfffe == 0x9020 { assert_eq!((e.sid, e.did), (0x0002, 0x1053)); }
        }
    }
    let notes = log.lines().join("\n");
    assert!(notes.contains("PC rtcsrv (RTC master)"), "rtc route answer logged");
}

#[test]
fn replay_old_request_yields_decoded_send_error() {
    // What 0.2.0 did: POFFCHK straight to 0x3201. With 0.2.1 the 0x8020 ends the wait early and decodes.
    let rp = ReplayScanner::from_log(&first_run_log());
    let mut c = session::EdbClient::with(rp, safety::Policy::read_only(), CaptureLog::memory());
    let p = sp500_core::payload::Builder::new(0x3101, 0x3201).finish();
    let e = c.request_timeout(0x3201, ec::POFFCHK, p, 2000).unwrap_err();
    assert_eq!(e, Error::Undeliverable { did: 0x3201, ec: ec::POFFCHK, reason: 1 });
    let se = c.send_errors[0];
    assert!(se.describe().contains("no route"));
}

#[test]
fn mock_loader_behaves_like_hardware() {
    let mut c = session::EdbClient::with(mock::MockScanner::loader(), safety::Policy::read_only(), CaptureLog::memory());
    c.notify_route(0x3101).unwrap();
    let p = sp500_core::payload::Builder::new(0x3101, 0x3201).finish();
    let e = c.request_timeout(0x3201, ec::POFFCHK, p, 1000).unwrap_err();
    assert!(matches!(e, Error::Undeliverable { did: 0x3201, reason: 1, .. }));
    assert_eq!(c.link.t.resolves_sent.iter().filter(|&&o| o == 0x3201).count(), 4);
    assert_eq!(nn::stage(&c.remote_oids), nn::Stage::Loader);
    // 0x1077 refused without --start-app
    assert!(matches!(c.start_application(100), Err(Error::Refused(_))));
    let li = c.loader_info(1000).unwrap();
    assert_eq!(li.mode, 0);
    assert!(li.ppc.starts_with("MOCK"));
}

#[test]
fn probe_on_mock_loader_without_and_with_start_app() {
    let o = ProbeOptions { listen_ms: 100, query_timeout_ms: 1000, app_wait_ms: 1000, ..Default::default() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(mock::MockScanner::loader(), safety::Policy::read_only(), CaptureLog::memory()));
    let r: Vec<_> = handshake::run(&mut s, &o, &mut |_| {}).iter().map(|x| (x.id, x.outcome)).collect();
    assert_eq!(r, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Ok), ("S5c", Skipped), ("S6", Skipped)]);
    assert!(s.c.link.t.log.iter().all(|l| !l.contains("POFFCHK")));
    assert_eq!(s.c.link.t.app_starts, 0);

    let pol = safety::Policy { allow_boot: true, ..safety::Policy::read_only() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(mock::MockScanner::loader(), pol, CaptureLog::memory()));
    let o2 = ProbeOptions { start_app: true, ..o };
    let r: Vec<_> = handshake::run(&mut s, &o2, &mut |_| {}).iter().map(|x| (x.id, x.outcome)).collect();
    assert_eq!(r, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Ok), ("S5c", Ok), ("S6", Skipped), ("S6", Ok), ("S7", Skipped)]);
    assert_eq!(s.c.link.t.app_starts, 1);
    assert!(!s.c.link.t.powered, "no PWRON without --allow-hw");
}

#[test]
fn linkup_only_logs_and_answers_routing() {
    let log = CaptureLog::memory();
    let mut c = session::EdbClient::with(mock::MockScanner::loader(), safety::Policy::read_only(), log.clone());
    let r = handshake::linkup(&mut c, 200, &mut |_| {});
    assert!(r.iter().all(|x| x.outcome == Ok));
    assert!(r[2].detail.contains("LOADER"));
    // 0.2.20: 0x1021 (PC rtcsrv) is hosted and answered, not left unanswered
    assert!(!c.unanswered_resolves.contains_key(&0x1021));
}

#[test]
fn host_answers_resolve_for_its_own_object_only() {
    // scanner router asks for 0x3101 (ours), 0x1021 (ours since 0.2.20), 0x3800 (not ours), and 0xffff (all)
    let mut w = LogW::new();
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x3101])));
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x1021])));
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x3800])));
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0xffff])));
    let mut c = session::EdbClient::with(ReplayScanner::from_log(&w.s), safety::Policy::read_only(), CaptureLog::memory());
    c.listen(100).unwrap();
    let sent: Vec<Edb> = c.link.t.written.iter().filter(|w| w.len() > 8 && w[1] == 1).map(|w| Edb::decode(&w[8..]).unwrap()).collect();
    assert_eq!(sent.len(), 4, "answers for 0x3101, 0x1021, and both on 0xffff; none for 0x3800");
    assert_eq!(sent[0].payload, vec![0x31, 0x01, 0, 0]);
    assert_eq!(sent[1].payload, vec![0x10, 0x21, 0, 0]);
    assert_eq!(sent[2].payload, vec![0x31, 0x01, 0, 0]);
    assert_eq!(sent[3].payload, vec![0x10, 0x21, 0, 0]);
    for e in sent { assert_eq!((e.sid, e.did, e.ec), (2, 0x1053, 0x9021)); }
    assert_eq!(c.unanswered_resolves.get(&0x3800), Some(&1));
}

#[test]
fn real_hardware_log_if_present() {
    let p = std::env::var("SP500_HW_LOG").map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hw_run_0.2.0.log"));
    let std::result::Result::Ok(text) = std::fs::read_to_string(&p) else { eprintln!("skipped: {} not present", p.display()); return; };
    let a = replay::analyse(&text);
    check_first_run(&a);
    let rp = ReplayScanner::from_log(&text);
    let mut s = scanflow::Scanner::new(session::EdbClient::with(rp, safety::Policy::read_only(), CaptureLog::memory()));
    let o = ProbeOptions { listen_ms: 300, query_timeout_ms: 200, ..Default::default() };
    let r = handshake::run(&mut s, &o, &mut |_| {});
    assert!(r.iter().any(|x| x.id == "S5" && x.outcome == Partial));
    assert!(r.iter().any(|x| x.id == "S6" && x.outcome == Skipped));
}

// ---------------------------------------------------------------- 0.2.1 runs: scanner silent (already announced earlier)

fn data(name: &str) -> Option<String> {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)).ok()
}

/// Host EDBs written by the host code (lch inline frames on the OUT path are recorded by ReplayScanner).
fn host_edbs(written: &[Vec<u8>]) -> Vec<Edb> {
    written.iter().filter(|w| w.len() > 8 && w[1] == 1).filter_map(|w| Edb::decode(&w[8..]).ok()).collect()
}

fn replay_probe(text: &str, start_app: bool) -> (Vec<(&'static str, handshake::Outcome)>, session::EdbClient<ReplayScanner>, Vec<handshake::StepResult>) {
    let rp = ReplayScanner::from_log(text);
    let pol = safety::Policy { allow_boot: start_app, ..safety::Policy::read_only() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(rp, pol, CaptureLog::memory()));
    let o = ProbeOptions { listen_ms: 100, stage_wait_ms: 300, query_timeout_ms: 300, app_wait_ms: 300, start_app, ..Default::default() };
    let r = handshake::run(&mut s, &o, &mut |_| {});
    let got = r.iter().map(|x| (x.id, x.outcome)).collect();
    (got, s.c, r)
}

#[test]
fn hw_0_2_0_log_replays_with_loader_stage() {
    let Some(text) = data("hw_run_0.2.0.log") else { eprintln!("skipped"); return; };
    let a = replay::analyse(&text);
    check_first_run(&a);
    let (_, c, r) = replay_probe(&text, false);
    assert_eq!(c.evidence().stage(), nn::Stage::Loader);
    assert!(r.iter().any(|x| x.id == "S5c" && x.outcome == Skipped));
}

#[test]
fn hw_0_2_1_logs_are_silent_sessions() {
    for name in ["hw_run_0.2.1_probe.log", "hw_run_0.2.1_gui.log"] {
        let Some(text) = data(name) else { eprintln!("skipped {name}"); continue; };
        let a = replay::analyse(&text);
        assert!(a.scanner_oids.is_empty(), "{name}: no announcement expected");
        assert!(a.send_errors.is_empty());
        // scanner lch sequence continues from an earlier session (0x34 = 52 in the probe log)
        let seqs: Vec<u8> = replay::scanner_frames(&replay::parse_capture(&text)).iter().map(|f| f[2]).collect();
        if name.contains("probe") { assert_eq!(seqs.first(), Some(&0x34)); }
        // host only sent routing
        for (_, e) in &a.host_edbs { assert!(matches!(e.ec, 0x9020 | 0x9021)); }
    }
}

#[test]
fn hw_0_2_1_replay_probe_asks_actively_but_stage_unknown() {
    // Recorded frames contain no answer to our resolves/0x1090 (0.2.1 never sent them), so the
    // replayed session ends UNKNOWN; but 0.2.2 must have asked actively.
    for name in ["hw_run_0.2.1_probe.log", "hw_run_0.2.1_gui.log"] {
        let Some(text) = data(name) else { eprintln!("skipped {name}"); continue; };
        let (got, c, r) = replay_probe(&text, true);
        assert!(got.contains(&("S5", Partial)), "{name}: {got:?}");
        let sent = host_edbs(&c.link.t.written);
        let resolves: Vec<Vec<u16>> = sent.iter().filter(|e| e.ec == 0x9020).map(|e| nn::u16_list(&e.payload)).collect();
        assert!(resolves.contains(&vec![0xffff]), "{name}: announce-all resolve sent");
        assert!(resolves.contains(&vec![0x3030]) && resolves.contains(&vec![0x3201]), "{name}: {resolves:?}");
        assert!(sent.iter().any(|e| e.ec == ec::LDR_1090 && e.did == 0x3030 && e.sid == 0x3101), "{name}: 0x1090 sent");
        assert!(!sent.iter().any(|e| e.ec == ec::LDR_1077), "{name}: no 0x1077 while stage unknown");
        assert!(!sent.iter().any(|e| matches!(e.ec, ec::POFFCHK | ec::RUNNINGLOG)));
        let s5 = r.iter().find(|x| x.id == "S5").unwrap();
        assert!(s5.detail.contains("UNKNOWN") && s5.detail.contains("Power-cycle"), "{}", s5.detail);
    }
}

#[test]
fn mock_silent_loader_is_detected_actively() {
    for start in [false, true] {
        let pol = safety::Policy { allow_boot: start, ..safety::Policy::read_only() };
        let mut s = scanflow::Scanner::new(session::EdbClient::with(mock::MockScanner::loader_silent(), pol, CaptureLog::memory()));
        let o = ProbeOptions { listen_ms: 50, stage_wait_ms: 300, query_timeout_ms: 1000, app_wait_ms: 1000, start_app: start, ..Default::default() };
        let r: Vec<_> = handshake::run(&mut s, &o, &mut |_| {}).iter().map(|x| (x.id, x.outcome)).collect();
        if start {
            assert_eq!(r, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Ok), ("S5c", Ok), ("S6", Skipped), ("S6", Ok), ("S7", Skipped)]);
            assert_eq!(s.c.link.t.app_starts, 1);
        } else {
            assert_eq!(r, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Ok), ("S5c", Skipped), ("S6", Skipped)]);
            assert_eq!(s.c.link.t.app_starts, 0);
        }
        assert!(!s.c.link.t.powered);
    }
}

#[test]
fn stage_evidence_rules() {
    use nn::{LoaderQuery::*, Stage::*, StageEvidence};
    let ev = |oids: &[u16], q| StageEvidence { remote_oids: oids.to_vec(), loader_query: q };
    assert_eq!(ev(&[], NotTried).stage(), Unknown);
    assert_eq!(ev(&[], Replied).stage(), Loader);
    assert_eq!(ev(&[0x3030], NotTried).stage(), Loader);
    assert_eq!(ev(&nn::SEEN_LOADER_ANNOUNCE, NotTried).stage(), Loader);
    assert_eq!(ev(&[0x3201], NotTried).stage(), Application);
    assert_eq!(ev(&[0x3201, 0x3030], Replied).stage(), Application);
    assert_eq!(ev(&[], NoRoute).stage(), Unknown);
}

// ---------------------------------------------------------------- 0.2.2 run: loader -> start app -> reconnect -> application -> S6

#[test]
fn hw_0_2_2_log_decodes_status_replies() {
    let Some(text) = data("hw_run_0.2.2.log") else { eprintln!("skipped"); return; };
    let a = replay::analyse(&text);
    let find = |ec: u16| a.scanner_edbs.iter().find(|(_, e)| e.ec == ec).map(|(_, e)| e.clone()).unwrap();
    let li = nn::LoaderInfo::decode(&find(0x5090).payload).unwrap();
    assert_eq!(li.mode, 0);
    assert_eq!(status::split_version(&li.ppc), ("00000001".to_string(), "2006/01/20 10:57:02".to_string()));
    assert_eq!(status::split_version(&li.dsp), ("Luke SST2".to_string(), "2006/01/20 14:46:44".to_string()));
    assert_eq!(li.h8s, "H8S060113222335");
    let p = status::RespHead::decode(&find(0x7103).payload).unwrap();
    assert_eq!((p.src, p.dst, p.status), (0x3201, 0x3101, 1));
    assert!(status::poffchk(&find(0x7103).payload).unwrap().contains("error responder"));
    let r = find(0x7104);
    assert_eq!(r.payload.len(), 176);
    assert!(r.payload[0x0c..].iter().all(|&b| b == 0));
    let b: Vec<_> = a.scanner_edbs.iter().filter(|(_, e)| e.ec == 0xb129).collect();
    assert_eq!(b.len(), 2);
    let m = status::MsgDisplay::decode(&b[0].1.payload).unwrap();
    assert_eq!((m.src, m.dst, m.p4, m.msg), (0x3201, 0x3101, 0x3201, 0x3201));
    let joined = a.lines.join("\n");
    assert!(joined.contains("PPC=id '00000001', built '2006/01/20 10:57:02'"), "{joined}");
    assert!(joined.contains("POFFCHK reply 3201->3101: status 1"));
    assert!(joined.contains("carrier log 0x80 bytes: all zero"));
}

#[test]
fn hw_0_2_2_ordered_replay_keeps_replies_for_their_requests() {
    let Some(text) = data("hw_run_0.2.2.log") else { eprintln!("skipped"); return; };
    let split = text.find("ERR\tIN ep84 Stall").expect("stall line");
    let (before, after) = text.split_at(split);
    let run = |t: &str, start_app: bool| {
        let pol = safety::Policy { allow_boot: start_app, ..safety::Policy::read_only() };
        let mut s = scanflow::Scanner::new(session::EdbClient::with(replay::OrderedReplay::from_log(t), pol, CaptureLog::memory()));
        let o = ProbeOptions { listen_ms: 100, stage_wait_ms: 300, query_timeout_ms: 300, app_wait_ms: 300, start_app, ..Default::default() };
        let r = handshake::run(&mut s, &o, &mut |_| {});
        (r, s)
    };
    // session 1: loader stage -> 0x1090 answered 0x5090 -> 0x1077 answered 0x5077 -> USB drops
    let (r, s) = run(before, true);
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    assert_eq!(s.c.evidence().stage(), nn::Stage::Loader);
    assert!(got.contains(&("S5b", Ok)) && got.contains(&("S5c", Partial)), "{got:?}");
    let s5b = r.iter().find(|x| x.id == "S5b").unwrap();
    assert!(s5b.detail.contains("DSP firmware: 'Luke SST2'  date '2006/01/20 14:46:44'"), "{}", s5b.detail);
    let sent = host_edbs(&s.c.link.t.written);
    assert!(sent.iter().any(|e| e.ec == ec::LDR_1077 && e.did == 0x3031));
    // session 2: application announced after re-enumeration; S6 POFFCHK/RUNNINGLOG answered (status 1)
    let (r2, s2) = run(after, false);
    let got2: Vec<_> = r2.iter().map(|x| (x.id, x.outcome)).collect();
    assert_eq!(s2.c.evidence().stage(), nn::Stage::Application);
    // 0.2.12: S6 sends RUNNINGLOG only; POFFCHK is reported as skipped and never sent
    assert_eq!(got2.iter().filter(|x| x.0 == "S6" && x.1 == Ok).count(), 1, "{got2:?}");
    let s6: Vec<_> = r2.iter().filter(|x| x.id == "S6").collect();
    assert_eq!(s6[0].outcome, Skipped, "{}", s6[0].detail);
    assert!(s6[1].detail.contains("carrier log 0x80 bytes: all zero"), "{}", s6[1].detail);
    assert!(!host_edbs(&s2.c.link.t.written).iter().any(|e| e.ec == ec::POFFCHK), "POFFCHK must not be sent");
    assert!(s6.iter().any(|x| x.detail.contains("id 3201 - 0x3201 = request not handled")), "{}", s6[0].detail);
    let sent2 = host_edbs(&s2.c.link.t.written);
    assert!(!sent2.iter().any(|e| matches!(e.ec, ec::LDR_1077 | ec::PWRON | ec::INITIALIZE)), "read-only after reconnect");
}

// ---------------------------------------------------------------- 0.2.3 run: PWRON ok, INITIALIZE failed (UPLOAD never answered)

/// The 4 id bytes (= unit serial) the unit put in its PWRON reply in a recorded log. Read from the log at
/// test time so that no unit value is stored in this repository.
fn pwron_id4(text: &str) -> [u8; 4] {
    let a = replay::analyse(text);
    let r = a.scanner_edbs.iter().find(|(_, e)| e.ec == 0x7101).map(|(_, e)| e.clone()).expect("0x7101 in log");
    [r.payload[8], r.payload[9], r.payload[10], r.payload[11]]
}
fn hex4(b: [u8; 4]) -> String { b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ") }

/// Synthetic stand-in for the unit ID file (layout-correct, made-up values) carrying the id bytes the
/// unit put in its PWRON reply. The real file is unit-specific data and is never stored in this repository.
fn fake_idfile(text: &str) -> Vec<u8> {
    let mut v = sp500_core::idfile::synthetic();
    v[..4].copy_from_slice(&pwron_id4(text));
    v
}

#[test]
fn hw_0_2_3_log_decodes_pwron_state_upload_and_failure() {
    let Some(text) = data("hw_run_0.2.3_allowhw.log") else { eprintln!("skipped"); return; };
    let a = replay::analyse(&text);
    let j = a.lines.join("\n");
    // PWRON reply: id bytes + seven zero version strings (layout fixed in 0.2.4: strings start at +0x14)
    assert!(j.contains(&format!("unit id bytes (= start of the ID file) {}", hex4(pwron_id4(&text)))), "{j}");
    assert!(j.contains("version numbers [0000000, 0000000, 0000000, 0000000, 0000000, 0000000, 0000000]"), "{j}");
    // IND_STATE
    assert!(j.contains("gmb state 1 = after PWRON") && j.contains("carrier block all zero"), "{j}");
    // scanner-initiated UPLOAD
    let up = a.scanner_edbs.iter().find(|(_, e)| e.ec == ec::UPLOAD).map(|(_, e)| e.clone()).expect("3128 in log");
    let rq = sp500_core::upload::UploadReq::decode(&up.payload).unwrap();
    assert_eq!((rq.filename.as_str(), rq.tag, rq.size, rq.size2, rq.count), ("Luke_U_idfile.bin", 0x0100_0001, 0x1bc8, 0x1bc8, 1));
    assert!(j.contains("scanner wants the host to fetch file 'Luke_U_idfile.bin'"), "{j}");
    // the failure: message 0x3210 and INITIALIZE status 1
    assert!(j.contains("id 3210 - 0x3210 = seen on the 0.2.3 hardware run"), "{j}");
    assert!(j.contains("INITIALIZE reply 3201->3101: status 1 = INITIALIZE FAILED"), "{j}");
}

#[test]
fn hw_0_2_3_ordered_replay_host_services_the_upload() {
    let Some(text) = data("hw_run_0.2.3_allowhw.log") else { eprintln!("skipped"); return; };
    let dir = std::env::temp_dir().join(format!("sp500-upload-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let blob = fake_idfile(&text);
    let t = replay::DtmServer::new(replay::OrderedReplay::from_log(&text)).with_blob(0x0100_0001, blob.clone());
    let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(t, pol, CaptureLog::memory()));
    s.c.upload_dir = Some(dir.clone());
    let mut o = ProbeOptions { listen_ms: 100, stage_wait_ms: 300, query_timeout_ms: 300, app_wait_ms: 300, allow_hw: true, followup_ms: 50, ..Default::default() };
    o.scan.carrier_init = false; // recorded with 0.2.3 (no 0x3493)
    let r = handshake::run(&mut s, &o, &mut |_| {});
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    // S7a OK; S7b is FAILED because the recorded 0x7102 says status 1 (history cannot change), and it says why
    assert!(got.contains(&("S7a", Ok)), "{got:?}");
    assert!(got.contains(&("S7b", Failed)), "INITIALIZE status 1 must be FAILED: {got:?}");
    let s7b = r.iter().find(|x| x.id == "S7b").unwrap();
    assert!(s7b.detail.contains("scanner UPLOAD serviced: 'Luke_U_idfile.bin' 7112 bytes, reply status 0"), "{}", s7b.detail);
    assert!(s7b.detail.contains("INITIALIZE FAILED"), "{}", s7b.detail);
    // the file was fetched through DTM exactly as ScanMain/Ez2DtmApp lay it out, and saved
    let dtm_seen = &s.c.link.t.dtm_seen;
    assert_eq!(dtm_seen.len(), 2, "{dtm_seen:x?}");
    assert_eq!(dtm_seen[0][0], 4);
    assert_eq!(&dtm_seen[0][2..], &[0, 0x18, 0x0100_0001, 0x1bc8, 1, 1, 2, 1]);
    assert_eq!(dtm_seen[1][0], 6);
    assert_eq!(&dtm_seen[1][2..], &[0, 0x10, 0x0100_0001, 1, 1, 2]);
    assert_eq!(dtm_seen[0][1], dtm_seen[1][1], "same transaction id");
    assert_eq!(s.c.uploads.len(), 1);
    let saved = s.c.uploads[0].saved.clone().expect("saved");
    assert!(saved.ends_with("upload-Luke_U_idfile.bin"), "{saved:?}");
    assert_eq!(std::fs::read(&saved).unwrap(), blob);
    // the host's 0x7128 reply: 44 bytes {3101, 3201, status 0, name[32], tag}
    let sent = host_edbs(&s.c.link.t.inner.written);
    let rep: Vec<_> = sent.iter().filter(|e| e.ec == 0x7128).collect();
    assert_eq!(rep.len(), 1, "exactly one 0x7128 reply");
    let p = &rep[0].payload;
    assert_eq!((rep[0].sid, rep[0].did, p.len()), (0x3101, 0x3201, 0x2c));
    assert_eq!(&p[..8], &[0x31, 0x01, 0x32, 0x01, 0, 0, 0, 0]);
    assert_eq!(&p[8..25], b"Luke_U_idfile.bin");
    assert!(p[25..40].iter().all(|&b| b == 0));
    assert_eq!(&p[0x28..], &[0x01, 0, 0, 0x01]);
    // order: the reply was sent after the UPLOAD request arrived, i.e. after INITIALIZE
    let pos = |ec_: u16| sent.iter().position(|e| e.ec == ec_).unwrap();
    assert!(pos(ec::INITIALIZE) < pos(0x7128));
    // cross-check against the PWRON reply id bytes was logged as consistent
    let log = s.c.log.lines().join("\n");
    assert!(log.contains("same bytes (consistent)"), "{log}");
    assert!(log.contains(&format!("UPLOAD-HEX 0000: {}", hex4(pwron_id4(&text)))), "hex dump in log");
    assert!(s.c.unhandled_requests.is_empty(), "{:?}", s.c.unhandled_requests);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- 0.2.4 run: UPLOAD serviced, INITIALIZE OK

fn fast_opts(prescan: bool) -> ProbeOptions {
    let scan = scanflow::QuickScanConfig { settle_ms: 300, film_wait_ms: 300, ..Default::default() };
    ProbeOptions { listen_ms: 100, stage_wait_ms: 300, query_timeout_ms: 300, app_wait_ms: 300, allow_hw: true, followup_ms: 50, prescan, scan, ..Default::default() }
}

#[test]
fn hw_0_2_4_log_decodes_successful_initialize() {
    let Some(text) = data("hw_run_0.2.4_b.log") else { eprintln!("skipped"); return; };
    let a = replay::analyse(&text);
    let j = a.lines.join("\n");
    assert!(j.contains("PWRON reply 3201->3101: status 0 = OK"), "{j}");
    assert!(j.contains("scanner wants the host to fetch file 'Luke_U_idfile.bin'"), "{j}");
    assert!(j.contains("INITIALIZE reply 3201->3101: status 0 = OK"), "{j}");
    // the host's DTM read and release are in the log, and the scanner's type 5 answer had status 0
    assert!(text.contains("DTM words [4, 1, 0, 18, 1000001, 1bc8]"), "host DTM read recorded");
    assert!(text.contains("DTM release answer words [5, 1, 0, 4, 2]: type 5, same tx, status 0 = OK"), "scanner type 5 status 0 recorded");
    // the scanner never reported its carrier during this run [DATA]
    assert!(j.contains("carrier block all zero"), "{j}");
    // no film indication in this run
    assert!(!a.scanner_edbs.iter().any(|(_, e)| e.ec == ec::IND_FILM_135 || e.ec == ec::IND_FILM_240));
}

#[test]
fn hw_0_2_4_ordered_replay_initialize_ok_then_s8_gated() {
    let Some(text) = data("hw_run_0.2.4_b.log") else { eprintln!("skipped"); return; };
    for prescan in [false, true] {
        let dir = std::env::temp_dir().join(format!("sp500-024-{}-{prescan}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t = replay::DtmServer::new(replay::OrderedReplay::from_log(&text)).with_blob(0x0100_0001, fake_idfile(&text));
        let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
        let mut s = scanflow::Scanner::new(session::EdbClient::with(t, pol, CaptureLog::memory()));
        s.c.upload_dir = Some(dir.clone());
        let mut o = fast_opts(prescan);
        o.scan.carrier_init = false; // recorded with 0.2.4, which sent no 0x3493: replay the same requests
        let r = handshake::run(&mut s, &o, &mut |_| {});
        let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
        assert!(got.contains(&("S7a", Ok)) && got.contains(&("S7b", Ok)), "{got:?}\n{}", r.iter().map(|x| format!("{} {}", x.id, x.detail)).collect::<Vec<_>>().join("\n"));
        // S7c observes: no carrier report and no film -> with --prescan the step is PARTIAL and S8 is not sent
        let s7c = r.iter().find(|x| x.id == "S7c").expect("S7c");
        assert!(s7c.detail.contains("has not reported"), "{}", s7c.detail);
        assert_eq!(s7c.outcome, if prescan { Partial } else { Ok });
        let s8 = r.iter().find(|x| x.id == "S8").expect("S8");
        assert_eq!(s8.outcome, Skipped, "{}", s8.detail);
        let sent = host_edbs(&s.c.link.t.inner.written);
        assert!(!sent.iter().any(|e| e.ec == ec::FIRST_PRESCAN_EXECUTION || e.ec == ec::PRESCAN_EXECUTION), "no prescan request may be sent");
        // the saved upload decodes with the ID-file decoder (synthetic values)
        let f = sp500_core::idfile::IdFile::decode(&std::fs::read(s.c.uploads[0].saved.as_ref().unwrap()).unwrap()).unwrap();
        assert_eq!(f.serial.to_be_bytes(), pwron_id4(&text));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn mock_probe_prescan_pulls_the_block_named_in_the_tag_area() {
    let dir = std::env::temp_dir().join(format!("sp500-mock-s8-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(mock::MockScanner::app().with_upload_demo(), pol, CaptureLog::memory()));
    s.c.upload_dir = Some(dir.clone());
    let mut o = fast_opts(true);
    o.out_dir = Some(dir.clone());
    let r = handshake::run(&mut s, &o, &mut |_| {});
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    assert!(got.contains(&("S7b", Ok)) && got.contains(&("S7c", Ok)), "{got:?}");
    let s8 = r.iter().find(|x| x.id == "S8").expect("S8");
    assert_eq!(s8.outcome, Ok, "{}", s8.detail);
    assert!(s8.detail.contains("area A: tag"), "{}", s8.detail);
    let saved: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("upload-prescan_F01")).collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    let _ = std::fs::remove_dir_all(&dir);

    // same scanner without any carrier/film report: S8 is skipped, nothing is sent
    let mut m = mock::MockScanner::app().with_upload_demo();
    m.film_on_init = false;
    let mut s = scanflow::Scanner::new(session::EdbClient::with(m, pol, CaptureLog::memory()));
    s.c.upload_dir = Some(dir.clone());
    let mut o = fast_opts(true);
    o.scan.carrier_init = false; // 0.2.5 behaviour: carrier never powered -> no carrier report
    let r = handshake::run(&mut s, &o, &mut |_| {});
    assert_eq!(r.iter().find(|x| x.id == "S7a2").unwrap().outcome, Skipped);
    assert_eq!(r.iter().find(|x| x.id == "S8").unwrap().outcome, Skipped);
    assert!(!s.c.link.t.prescan_order_nonempty());
    // and the scan path refuses as well
    let cfg = scanflow::QuickScanConfig { settle_ms: 100, film_wait_ms: 100, ..Default::default() };
    match s.prescan_preflight(&cfg) { Err(Error::Refused(m)) => assert!(m.contains("not prescanning"), "{m}"), x => panic!("{x:?}") }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- 0.2.5 run: carrier serial link error at PWRON

#[test]
fn hw_0_2_5_log_decodes_carrier_link_error() {
    let Some(text) = data("hw_run_0.2.5_prescan.log") else { eprintln!("skipped"); return; };
    let a = replay::analyse(&text);
    // CyMain (0x3401) displayed 0x14b4 shortly after PWRON, and the b105 carrier block carries the error bits [DATA]
    let msg = a.scanner_edbs.iter().filter(|(_, e)| e.ec == ec::IND_MSG_DISPLAY).filter_map(|(_, e)| status::MsgDisplay::decode(&e.payload)).find(|m| m.msg == 0x14b4).expect("0x14b4");
    assert_eq!(msg.src, 0x3401);
    assert!(msg.describe().contains("carrier"), "{}", msg.describe());
    let st: Vec<_> = a.scanner_edbs.iter().filter(|(_, e)| e.ec == ec::IND_STATE && e.payload.len() >= 0x20)
        .map(|(_, e)| status::CarrierStatus::decode(&e.payload[4..0x20]).unwrap()).collect();
    assert!(!st.is_empty());
    for c in &st { assert!(c.comm_error() && c.not_initialised() && !c.ready() && c.kind() == 0, "{}", c.describe()); }
    // the scanner never sent a carrier power-on reply (no 0x3493 was sent by 0.2.5)
    assert!(!a.scanner_edbs.iter().any(|(_, e)| e.ec == 0x7493));
}

#[test]
fn hw_0_2_5_ordered_replay_link_error_blocks_carrier_init_and_s8() {
    let Some(text) = data("hw_run_0.2.5_prescan.log") else { eprintln!("skipped"); return; };
    let dir = std::env::temp_dir().join(format!("sp500-025-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let t = replay::DtmServer::new(replay::OrderedReplay::from_log(&text)).with_blob(0x0100_0001, fake_idfile(&text));
    let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(t, pol, CaptureLog::memory()));
    s.c.upload_dir = Some(dir.clone());
    let mut o = fast_opts(true);
    o.scan.prescan_force = true; // even forced, a link error must stop S8
    let r = handshake::run(&mut s, &o, &mut |_| {});
    let dump = r.iter().map(|x| format!("{} {:?} {}", x.id, x.outcome, x.detail)).collect::<Vec<_>>().join("\n");
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    assert!(got.contains(&("S7a", Ok)), "{dump}");
    // 0.2.11: 0x3493 is now sent even after 0x14b4 (as ScanMain does); the recorded 0.2.5 run has no
    // 0x7493 reply, so S7a2 ends FAILED on the timeout. S7c / S8 still stop on the link error.
    assert!(got.contains(&("S7a2", Failed)), "{dump}");
    // the recording has no answer to 0x3493, and the extra request shifts the ordered replay, so
    // INITIALIZE's recorded reply is not delivered here (replay limitation, not scanner behaviour)
    if let Some(s7c) = r.iter().find(|x| x.id == "S7c") { assert_eq!(s7c.outcome, Failed, "{}", s7c.detail); }
    let sent = host_edbs(&s.c.link.t.inner.written);
    assert!(!sent.iter().any(|e| matches!(e.ec, ec::FIRST_PRESCAN_EXECUTION | ec::PRESCAN_EXECUTION | ec::CY_AFC_FEED)),
        "no prescan / feed-length request may be sent: {:?}", sent.iter().map(|e| e.ec).collect::<Vec<_>>());
    assert_eq!(sent.iter().filter(|e| e.ec == ec::CY_VERSION_TABLE).count(), 1, "0x3493 recovery attempt sent once");
    // POFFCHK only before PWRON (S6), never after
    let pw = sent.iter().position(|e| e.ec == ec::PWRON).unwrap();
    assert!(!sent[pw..].iter().any(|e| e.ec == ec::POFFCHK));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mock_carrier_power_on_sequence() {
    let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
    let mut m = mock::MockScanner::app().with_upload_demo();
    m.film_on_init = false;
    let mut s = scanflow::Scanner::new(session::EdbClient::with(m, pol, CaptureLog::memory()));
    let dir = std::env::temp_dir().join(format!("sp500-mock-cy-{}", std::process::id()));
    s.c.upload_dir = Some(dir.clone());
    let mut o = fast_opts(false);
    o.watch_ms = 200;
    let r = handshake::run(&mut s, &o, &mut |_| {});
    let dump = r.iter().map(|x| format!("{} {:?} {}", x.id, x.outcome, x.detail)).collect::<Vec<_>>().join("\n");
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    assert!(got.contains(&("S7a2", Ok)) && got.contains(&("S7b", Ok)) && got.contains(&("S7c", Ok)) && got.contains(&("S7w", Ok)), "{dump}");
    let s7c = r.iter().find(|x| x.id == "S7c").unwrap();
    assert!(s7c.detail.contains("ready (type 1"), "{}", s7c.detail);
    // order on the wire: PWRON, 0x3493, 0x3440, INITIALIZE; payloads as ScanMain builds them (zero version table)
    let names = [ec::PWRON, ec::CY_VERSION_TABLE, ec::CY_AFC_FEED, ec::INITIALIZE].map(|x| format!("<- {} len=", ec::name(x)));
    let order: Vec<usize> = names.iter().map(|n| s.c.link.t.log.iter().position(|l| l.starts_with(n.as_str())).unwrap_or_else(|| panic!("{n} not sent"))).collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "order {order:?}");
    let req = &s.c.link.t.carrier_requests;
    assert_eq!(req.len(), 2);
    assert_eq!(req[0].0, ec::CY_VERSION_TABLE);
    assert_eq!(req[0].1.len(), 0x54);
    assert_eq!(&req[0].1[..4], &[0x31, 0x01, 0x34, 0x01]);
    assert!(req[0].1[4..].iter().all(|&b| b == 0), "version table must be all zero (no carrier fw update)");
    assert_eq!(req[1].1, vec![0x31, 0x01, 0x34, 0x01, 0x0e, 0xe2, 0x07, 0x94, 0, 0, 0, 0]); // 3810 / 1940
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mock_link_error_refuses_carrier_init_and_prescan() {
    let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
    let mut m = mock::MockScanner::app().with_upload_demo();
    m.carrier_link_error = true;
    let mut s = scanflow::Scanner::new(session::EdbClient::with(m, pol, CaptureLog::memory()));
    let dir = std::env::temp_dir().join(format!("sp500-mock-cyerr-{}", std::process::id()));
    s.c.upload_dir = Some(dir.clone());
    let r = handshake::run(&mut s, &fast_opts(true), &mut |_| {});
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    assert!(got.contains(&("S7a2", Failed)) && got.contains(&("S8", Skipped)), "{got:?}");
    // 0.2.11: 0x3493 is sent as a recovery attempt; the mock link stays down, so no reply and no 0x3440
    assert!(s.c.link.t.carrier_requests.iter().all(|(e, _)| *e == ec::CY_VERSION_TABLE), "{:?}", s.c.link.t.carrier_requests);
    assert!(!s.c.link.t.prescan_order_nonempty());
    let cfg = scanflow::QuickScanConfig { settle_ms: 100, film_wait_ms: 100, prescan_force: true, ..Default::default() };
    match s.prescan_preflight(&cfg) { Err(Error::Refused(m)) => assert!(m.contains("Communication error between CTL CB and carrier"), "{m}"), x => panic!("{x:?}") }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn carrier_payload_clamps_like_scanmain() {
    let p = scanflow::Scanner::<mock::MockScanner>::cy_afc_feed_payload(9999, 10);
    assert_eq!(&p[4..8], &[0x0f, 0xa0, 0x07, 0x6c]); // 4000 / 1900
}

// ---------------------------------------------------------------- 0.2.8 run: carrier power-on worked (carrier moved)

/// Rebuild the uploaded blocks from the log's "UPLOAD-HEX" dump lines (inline frames over 1024 bytes
/// are truncated in the transfer lines unless SP500_FULL_HEX=1).
fn uploaded_blocks(text: &str) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = vec![];
    for line in text.lines() {
        let Some(i) = line.find("UPLOAD hex dump of ") else {
            if let Some(j) = line.find("UPLOAD-HEX ") {
                let body = line[j + 11..].split("  |").next().unwrap_or("");
                let hexpart = body.split_once(':').map(|x| x.1).unwrap_or("");
                if let Some(last) = out.last_mut() {
                    for h in hexpart.split_whitespace() { if let std::result::Result::Ok(b) = u8::from_str_radix(h, 16) { last.push(b); } }
                }
            }
            continue;
        };
        let _ = i;
        out.push(vec![]);
    }
    out
}

#[test]
fn hw_0_2_8_log_decodes_carrier_ready_without_link_error() {
    let Some(text) = data("hw_run_0.2.8_carrier.log") else { eprintln!("skipped"); return; };
    let a = replay::analyse(&text);
    // no 0x14b4 anywhere in this run [DATA]
    assert!(!a.scanner_edbs.iter().any(|(_, e)| e.ec == ec::IND_MSG_DISPLAY
        && status::MsgDisplay::decode(&e.payload).map_or(false, |m| m.msg == 0x14b4)));
    // 0x7493 before INITIALIZE: type masked, "not initialised", no link error [DATA] [CODE BseParSet]
    let r7493 = a.scanner_edbs.iter().find(|(_, e)| e.ec == 0x7493).expect("0x7493");
    let c = status::CarrierStatus::decode(&r7493.1.payload[4..0x14]).unwrap();
    assert!(c.answered_before_carrier_init() && !c.ready() && !c.comm_error(), "{}", c.describe());
    // 0x7440 reply carries the same carrier block [DATA]
    let r7440 = a.scanner_edbs.iter().find(|(_, e)| e.ec == 0x7440).expect("0x7440");
    assert_eq!(r7440.1.payload.len(), 0x18);
    // same block except byte +8, which is 0x02 in 0x7440 and 0x00 in 0x7493 (meaning UNKNOWN) [DATA]
    assert_eq!(&r7440.1.payload[4..12], &r7493.1.payload[4..12]);
    assert_eq!(&r7440.1.payload[13..0x14], &r7493.1.payload[13..0x14]);
    let c40 = status::CarrierStatus::decode(&r7440.1.payload[4..0x14]).unwrap();
    assert!(c40.answered_before_carrier_init() && !c40.comm_error());
    assert!(status::cy_afc_feed_reply(&r7440.1.payload).unwrap().contains("carrier block"));
    // carrier identified during INITIALIZE: type 1, initialised, no link error, version read [DATA]
    let st: Vec<_> = a.scanner_edbs.iter().filter(|(_, e)| e.ec == ec::IND_STATE && e.payload.len() >= 0x20)
        .map(|(_, e)| status::CarrierStatus::decode(&e.payload[4..0x20]).unwrap()).collect();
    let ready: Vec<_> = st.iter().filter(|c| c.ready()).collect();
    assert!(ready.len() >= 3, "{} ready blocks", ready.len());
    for c in ready { assert_eq!(c.kind(), 1); assert!(c.version_known()); }
    // uploads: two carrier data files, then the ID file [DATA]
    let names: Vec<String> = a.scanner_edbs.iter().filter(|(_, e)| e.ec == ec::UPLOAD)
        .filter_map(|(_, e)| sp500_core::upload::UploadReq::decode(&e.payload).map(|r| r.filename)).collect();
    let kinds: Vec<_> = names.iter().map(|n| sp500_core::upload::upload_kind(n)).collect();
    assert_eq!(kinds.len(), 3);
    assert!(matches!(kinds[0], sp500_core::upload::UploadKind::CarrierData { .. }));
    assert!(matches!(kinds[1], sp500_core::upload::UploadKind::CarrierData { .. }));
    assert_eq!(kinds[2], sp500_core::upload::UploadKind::IdFile);
    let blocks = uploaded_blocks(&text);
    assert_eq!(blocks.iter().map(|b| b.len()).collect::<Vec<_>>(), vec![388, 2272, 7112]);
    for (n, b) in names.iter().zip(&blocks).take(2) {
        let s = sp500_core::upload::file_summary(n, b).join("\n");
        assert!(!s.contains("MISMATCH") && s.contains("= file size"), "{s}");
    }
}

#[test]
fn hw_0_2_8_ordered_replay_s7a2_ok_and_carrier_ready() {
    let Some(text) = data("hw_run_0.2.8_carrier.log") else { eprintln!("skipped"); return; };
    let dir = std::env::temp_dir().join(format!("sp500-028-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let blocks = uploaded_blocks(&text);
    let mut t = replay::DtmServer::new(replay::OrderedReplay::from_log(&text));
    for (i, b) in blocks.iter().enumerate() { t = t.with_blob(0x0100_0001 + i as u32, b.clone()); }
    let pol = safety::Policy { allow_hw: true, ..safety::Policy::read_only() };
    let mut s = scanflow::Scanner::new(session::EdbClient::with(t, pol, CaptureLog::memory()));
    s.c.upload_dir = Some(dir.clone());
    let r = handshake::run(&mut s, &fast_opts(false), &mut |_| {});
    let dump = r.iter().map(|x| format!("{} {:?} {}", x.id, x.outcome, x.detail)).collect::<Vec<_>>().join("\n");
    let got: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    for id in ["S7a", "S7a2", "S7b", "S7c"] { assert!(got.contains(&(id, Ok)), "{dump}"); }
    let s7a2 = r.iter().find(|x| x.id == "S7a2").unwrap();
    assert!(s7a2.detail.contains("carrier answered the power-on"), "{}", s7a2.detail);
    let s7c = r.iter().find(|x| x.id == "S7c").unwrap();
    assert!(s7c.detail.contains("carrier ready (type 1"), "{}", s7c.detail);
    assert_eq!(s.c.uploads.len(), 3, "{dump}");
    let notes = s.c.log.lines().join("\n");
    assert!(!notes.contains("MISMATCH") && !notes.contains("DIFFERENT"), "carrier files must not be judged as the ID file");
    let _ = std::fs::remove_dir_all(&dir);
}
