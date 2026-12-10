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
    assert!(c.unanswered_resolves.get(&0x1021).copied().unwrap_or(0) >= 1);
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
    assert!(notes.contains("PC RTC master"), "rtc note logged");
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
    assert_eq!(r, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Ok), ("S5c", Ok), ("S6", Ok), ("S6", Ok), ("S7", Skipped)]);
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
    assert!(c.unanswered_resolves.contains_key(&0x1021));
}

#[test]
fn host_answers_resolve_for_its_own_object_only() {
    // scanner router asks for 0x3101 (ours) and 0x1021 (not ours)
    let mut w = LogW::new();
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x3101])));
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0x1021])));
    w.scanner(Edb::new(2, 0x3053, 0x9020, list(&[0xffff])));
    let mut c = session::EdbClient::with(ReplayScanner::from_log(&w.s), safety::Policy::read_only(), CaptureLog::memory());
    c.listen(100).unwrap();
    let sent: Vec<Edb> = c.link.t.written.iter().filter(|w| w.len() > 8 && w[1] == 1).map(|w| Edb::decode(&w[8..]).unwrap()).collect();
    assert_eq!(sent.len(), 2, "one answer for 0x3101, one for the full-announce request");
    for e in sent { assert_eq!((e.sid, e.did, e.ec, e.payload), (2, 0x1053, 0x9021, vec![0x31, 0x01, 0, 0])); }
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
            assert_eq!(r, vec![("S3", Ok), ("S4", Ok), ("S5", Partial), ("S5b", Ok), ("S5c", Ok), ("S6", Ok), ("S6", Ok), ("S7", Skipped)]);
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
    assert_eq!(got2.iter().filter(|x| x.0 == "S6" && x.1 == Ok).count(), 2, "{got2:?}");
    let s6: Vec<_> = r2.iter().filter(|x| x.id == "S6").collect();
    assert!(s6[0].detail.contains("status 1 = the request was answered by the firmware's error responder"), "{}", s6[0].detail);
    assert!(s6[1].detail.contains("carrier log 0x80 bytes: all zero"), "{}", s6[1].detail);
    assert!(s6.iter().any(|x| x.detail.contains("id 3201 - 0x3201 = request not handled")), "{}", s6[0].detail);
    let sent2 = host_edbs(&s2.c.link.t.written);
    assert!(!sent2.iter().any(|e| matches!(e.ec, ec::LDR_1077 | ec::PWRON | ec::INITIALIZE)), "read-only after reconnect");
}
