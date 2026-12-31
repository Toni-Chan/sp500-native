//! Step-by-step bring-up used by `sp500-probe` (and the GUI "Connect" button).
//! Each step has a confidence label and states what it sends. Steps S0-S2 (enumerate/open) live
//! in the USB backend; this module covers S3 onwards on any `Transport`.
use crate::capture::hex;
use crate::session::EdbClient;
use crate::transport::Transport;
use crate::{ec, ids};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome { Ok, Failed, Skipped, Partial }
impl Outcome { pub fn tag(self) -> &'static str { match self { Self::Ok => "OK", Self::Failed => "FAILED", Self::Skipped => "SKIPPED", Self::Partial => "PARTIAL" } } }

#[derive(Debug, Clone)]
pub struct StepResult { pub id: &'static str, pub title: &'static str, pub confidence: &'static str, pub outcome: Outcome, pub detail: String }

#[derive(Debug, Clone)]
pub struct ProbeOptions {
    pub listen_ms: u32,
    pub allow_hw: bool,
    pub prescan: bool,
    /// Send 0x1077 to loader_boot if the scanner is in the loader stage (`--start-app`).
    pub start_app: bool,
    /// How long to wait for the application's route announcement after 0x1077 on the same link.
    pub app_wait_ms: u32,
    /// Reply timeout for the read-only queries (0x1090, RUNNINGLOG). Must exceed the
    /// router's ~4 s resolve/send-error cycle to see a 0x8020.
    pub query_timeout_ms: u32,
    /// How long S5 waits for answers to its active route resolves.
    pub stage_wait_ms: u32,
    /// After an S6 reply, listen this long for following indications (0xb129). [DATA 0.2.2: ~1 ms later]
    pub followup_ms: u32,
    /// Scan settings used by S7b (INITIALIZE payload override) and S8 (prescan kind, preflight timing,
    /// --prescan-force, --geom). Same struct as the GUI / `scan` path so both behave the same.
    pub scan: crate::scanflow::QuickScanConfig,
    /// Where S8 saves the raw prescan block (default: next to the capture log).
    pub out_dir: Option<std::path::PathBuf>,
    /// `--watch <s>`: after S7c, listen read-only this long and log every state / carrier / message
    /// indication (S7w). Nothing is sent; the scanner is left powered (no power-off).
    pub watch_ms: u32,
}
impl Default for ProbeOptions { fn default() -> Self { Self { listen_ms: 3000, allow_hw: false, prescan: false, start_app: false, app_wait_ms: 15000, query_timeout_ms: 6000, stage_wait_ms: 2500, followup_ms: 500,
    scan: Default::default(), out_dir: None, watch_ms: 0 } } }

/// Detail text for the scanner stage.
pub fn stage_text(st: crate::nn::Stage) -> &'static str {
    match st {
        crate::nn::Stage::Application => "APPLICATION firmware running (gmb_main 0x3201 announced)",
        crate::nn::Stage::Loader => "LOADER stage: only loader/system objects announced, gmb_main 0x3201 is not running.\n\
            The legacy software starts the application with 0x1077 -> loader_boot 0x3031 (loader_boot is\n\
            configured '-w0' = wait for the host). Re-run with --start-app to do the same.",
        crate::nn::Stage::Unknown => "no route announcement from the scanner seen",
    }
}

fn routing_notes<T: Transport>(c: &EdbClient<T>) -> String {
    let mut s = String::new();
    for (o, n) in &c.unanswered_resolves {
        s += &format!("scanner asked {n}x for {o:04x} ({}): not a host object we provide{}\n", crate::nn::name(*o),
                      if *o == crate::nn::pc::RTCSRV { " - it is the PC RTC master (clock sync), harmless" } else { "" });
    }
    for e in &c.send_errors { s += &format!("{}\n", e.describe()); }
    s
}

/// `sp500-probe linkup`: S3 listen, S4 announce 0x3101, then log every unsolicited scanner message
/// for `listen_ms`. Sends only nn routing EDBs (0x9021 for 0x3101, answers to resolves for 0x3101).
pub fn linkup<T: Transport>(c: &mut EdbClient<T>, listen_ms: u32, on_step: &mut dyn FnMut(&StepResult)) -> Vec<StepResult> {
    let mut out = vec![];
    c.log.note("L1 passive listen 1500 ms");
    let r = match c.listen(1500) {
        Ok(n) => StepResult { id: "L1", title: "passive listen 1.5 s (nothing sent)", confidence: "high", outcome: Outcome::Ok, detail: format!("{n} non-routing EDB(s)\n{}", summarize_inbox(c)) },
        Err(e) => StepResult { id: "L1", title: "passive listen", confidence: "high", outcome: Outcome::Failed, detail: format!("{e:?}") },
    };
    let bad = r.outcome == Outcome::Failed; on_step(&r); out.push(r);
    if bad { return out; }
    c.log.note("L2 route notify 0x9021 {0x3101,0} + {0x1021,0}  (0002 -> 1053)");
    let r = match c.notify_route(ids::oid::PC_SCANMAIN).and_then(|_| c.notify_route(crate::nn::pc::RTCSRV)) {
        Ok(()) => StepResult { id: "L2", title: "announce host objects 0x3101 + 0x1021 (0x9021, 0002->1053)", confidence: "high [CODE+DATA: acked on hardware]", outcome: Outcome::Ok, detail: String::new() },
        Err(e) => StepResult { id: "L2", title: "announce host objects 0x3101 + 0x1021", confidence: "high", outcome: Outcome::Failed, detail: format!("{e:?}") },
    };
    let bad = r.outcome == Outcome::Failed; on_step(&r); out.push(r);
    if bad { return out; }
    c.log.note("L3 active route resolves 0x9020 {ffff,0}, {3030,0}, {3201,0} (routing only)");
    let _ = c.resolve_routes(&[0xffff]).and_then(|_| c.resolve_route(ids::oid::LOADER_LOAD)).and_then(|_| c.resolve_route(ids::oid::GMB_MAIN));
    c.log.note(format!("L3 logging scanner messages for {listen_ms} ms"));
    let t0 = std::time::Instant::now();
    let mut counts: std::collections::BTreeMap<u16, u32> = Default::default();
    let res = c.listen(listen_ms);
    let mut detail = String::new();
    let announced_seen = !c.remote_oids.is_empty();
    for e in c.inbox.iter() { *counts.entry(e.ec).or_insert(0) += 1; }
    detail += &summarize_inbox(c);
    for (k, n) in counts { detail += &format!("ec {k:04x} {}: {n}x\n", ec::name(k)); }
    detail += &format!("{}\n{}", c.evidence().explain(), routing_notes(c));
    if !announced_seen { detail += &format!("\n{}", crate::nn::ANNOUNCE_ONCE_NOTE); }
    let r = match res {
        Ok(_) => StepResult { id: "L3", title: "listen and log unsolicited scanner messages", confidence: "high", outcome: Outcome::Ok,
                              detail: format!("listened {:.1} s\n{detail}", t0.elapsed().as_secs_f32()) },
        Err(e) => StepResult { id: "L3", title: "listen and log unsolicited scanner messages", confidence: "high", outcome: Outcome::Failed, detail: format!("{e:?}\n{detail}") },
    };
    on_step(&r); out.push(r);
    out
}

pub fn print_step(r: &StepResult) {
    println!("[{:<7}] {} {}  (confidence: {})", r.outcome.tag(), r.id, r.title, r.confidence);
    for l in r.detail.lines() { println!("           {l}"); }
}

/// First 48 bytes for the console; the capture log has everything.
pub fn short(p: &[u8]) -> String { if p.len() > 48 { format!("{} ... ({} bytes, full hex in capture log)", hex(&p[..48]), p.len()) } else { hex(p) } }

fn summarize_inbox<T: Transport>(c: &mut EdbClient<T>) -> String {
    let mut s = String::new();
    while let Some(e) = c.inbox.pop_front() {
        s += &format!("received {:04x}->{:04x} ec={:04x} {} len={} payload={}\n", e.sid, e.did, e.ec, ec::name(e.ec), e.payload.len(), short(&e.payload));
    }
    s
}

/// Run S3..S8. `on_step` is called after each step (for live printing). Stops at the first
/// mandatory failure; later steps are reported as SKIPPED.
pub fn run<T: Transport>(s: &mut crate::scanflow::Scanner<T>, o: &ProbeOptions, on_step: &mut dyn FnMut(&StepResult)) -> Vec<StepResult> {
    let c = &mut s.c;
    let mut out: Vec<StepResult> = vec![];
    let mut push = |r: StepResult, out: &mut Vec<StepResult>| { on_step(&r); out.push(r); };
    let (me, gmb) = (ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);

    // S3 passive listen
    c.log.note("S3 passive listen");
    let r = match c.listen(o.listen_ms) {
        Ok(n) => { let ro = c.remote_oids.clone(); StepResult { id: "S3", title: "passive listen (nothing sent)", confidence: "high [CODE: no lch-level handshake]", outcome: Outcome::Ok,
                              detail: format!("{n} unsolicited non-routing EDB(s) in {} ms; scanner route announcement: {:04x?}\n{}", o.listen_ms, ro, summarize_inbox(c)) } },
        Err(e) => StepResult { id: "S3", title: "passive listen (nothing sent)", confidence: "high", outcome: Outcome::Failed, detail: format!("{e:?}") },
    };
    let fatal = r.outcome == Outcome::Failed; push(r, &mut out);
    if fatal { return finish(out, on_step); }

    // S4 route notify (announce both ScanMain 0x3101 and PC rtcsrv 0x1021 so CyMain's 0x1120 clock
    // request during PWRON resolves immediately without NN_SEND_ERROR -> 0x14b4 [DATA])
    c.log.note("S4 route notify 0x9021 {0x3101,0} + {0x1021,0}");
    let r = match c.notify_route(me).and_then(|_| c.notify_route(crate::nn::pc::RTCSRV)).and_then(|_| c.listen(1000)) {
        Ok(_) => StepResult { id: "S4", title: "route notify 0x9021 {0x3101,0} + {0x1021,0} (nn routing, no device action)", confidence: "high [CODE format; DATA acked on hardware]",
                              outcome: Outcome::Ok, detail: format!("lch ack received for EDB\n{}", summarize_inbox(c)) },
        Err(e) => StepResult { id: "S4", title: "route notify 0x9021", confidence: "medium", outcome: Outcome::Failed,
                               detail: format!("{e:?}  (no lch ack: framing or endpoint problem; see capture log)") },
    };
    let fatal = r.outcome == Outcome::Failed; push(r, &mut out);
    if fatal { return finish(out, on_step); }

    // S5 stage: learn it actively (the scanner announces only once, on the first connection after power-on)
    let ldr = ids::oid::LOADER_LOAD;
    let mut st = c.evidence().stage();
    let announced_seen = !c.remote_oids.is_empty();
    let mut probe_log = String::new();
    if st != crate::nn::Stage::Application {
        c.log.note("S5 route resolves 0x9020 {ffff,0} (announce all), {3030,0}, {3201,0}");
        let r = c.resolve_routes(&[0xffff]).and_then(|_| c.resolve_route(ldr)).and_then(|_| c.resolve_route(gmb))
            .and_then(|_| c.listen(o.stage_wait_ms));
        if let Err(e) = r { probe_log += &format!("route resolve error {e:?}\n"); }
        st = c.evidence().stage();
    }

    // S5b loader version query (read-only) whenever the application is not known to run
    let mut s5b: Option<StepResult> = None;
    if st != crate::nn::Stage::Application {
        c.log.note("S5b loader info 0x1090 -> 0x3030 (read-only)");
        let title = "loader info 0x1090 -> loader_load 0x3030 (read-only)";
        s5b = Some(match c.loader_probe(o.query_timeout_ms) {
            Ok(crate::session::LoaderOutcome::Info(li)) => { let f = |v: &str| { let (id, d) = crate::status::split_version(v); if d.is_empty() { format!("'{id}'") } else { format!("'{id}'  date '{d}'") } };
                StepResult { id: "S5b", title, confidence: "high [CODE fw 0x32d8c]; mode meaning [ESTIMATE]", outcome: Outcome::Ok,
                detail: format!("mode={} (ScanMain: 0 -> start application with 0x1077; non-zero -> application already up)\nPPC firmware: {}\nDSP firmware: {}\nH8S firmware: {}", li.mode, f(&li.ppc), f(&li.dsp), f(&li.h8s)) } },
            Ok(crate::session::LoaderOutcome::NoRoute) => StepResult { id: "S5b", title, confidence: "high [CODE]", outcome: Outcome::Partial,
                detail: format!("not delivered: {}\n{}", c.send_errors.last().map(|x| x.describe()).unwrap_or_default(), summarize_inbox(c)) },
            Ok(_) => StepResult { id: "S5b", title, confidence: "high [CODE]", outcome: Outcome::Partial, detail: format!("no reply within {} ms (non-fatal)\n{}", o.query_timeout_ms, summarize_inbox(c)) },
            Err(e) => StepResult { id: "S5b", title, confidence: "high [CODE]", outcome: Outcome::Partial, detail: format!("{e:?} (non-fatal)\n{}", summarize_inbox(c)) },
        });
        st = c.evidence().stage();
    }
    let mut detail = probe_log + &c.evidence().explain();
    if !announced_seen { detail += &format!("\n{}", crate::nn::ANNOUNCE_ONCE_NOTE); }
    detail += &format!("\n{}{}", routing_notes(c), summarize_inbox(c));
    push(StepResult { id: "S5", title: "scanner firmware stage (announcement, active route resolves, loader query)", confidence: "high for announcement content [DATA+CODE]; active resolves [CODE fw 0xc2418]",
        outcome: if st == crate::nn::Stage::Application { Outcome::Ok } else { Outcome::Partial }, detail }, &mut out);
    if let Some(r) = s5b { push(r, &mut out); }

    // S5c start the application (opt-in)
    if st == crate::nn::Stage::Loader {
        if !o.start_app {
            push(StepResult { id: "S5c", title: "start application 0x1077 -> loader_boot 0x3031", confidence: "medium", outcome: Outcome::Skipped,
                detail: "not sent: needs --start-app. Expect the USB device to disconnect and re-enumerate afterwards [ESTIMATE].".into() }, &mut out);
        } else {
            c.log.note("S5c start application 0x1077 -> 0x3031");
            let r = match c.start_application(o.query_timeout_ms) {
                Ok(reply) => {
                    let got = reply.map(|e| format!("reply {} len={}", ec::name(e.ec), e.payload.len())).unwrap_or_else(|| "no 0x5077 reply within the timeout (the scanner may already be rebooting)".into());
                    c.log.note(format!("S5c waiting up to {} ms for the application's route announcement", o.app_wait_ms));
                    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(o.app_wait_ms as u64);
                    let mut link_err = None;
                    while !c.remote_oids.contains(&gmb) && std::time::Instant::now() < deadline {
                        if let Err(e) = c.listen(500) { link_err = Some(e); break; }
                        if !c.remote_oids.contains(&gmb) { let _ = c.resolve_route(gmb); }
                    }
                    if c.remote_oids.contains(&gmb) { st = crate::nn::Stage::Application;
                        StepResult { id: "S5c", title: "start application 0x1077 -> loader_boot 0x3031", confidence: "medium [CODE]", outcome: Outcome::Ok, detail: format!("{got}\ngmb_main 0x3201 is now announced") } }
                    else { StepResult { id: "S5c", title: "start application 0x1077 -> loader_boot 0x3031", confidence: "medium [CODE]", outcome: Outcome::Partial,
                        detail: format!("{got}\n{}", match link_err { Some(e) => format!("USB link dropped ({e:?}) - expected when the application starts; the probe reconnects"), None => "no announcement of 0x3201 yet".into() }) } }
                }
                Err(e) => StepResult { id: "S5c", title: "start application 0x1077 -> loader_boot 0x3031", confidence: "medium", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(c)) },
            };
            push(r, &mut out);
        }
    } else if st == crate::nn::Stage::Unknown {
        push(StepResult { id: "S5c", title: "start application 0x1077 -> loader_boot 0x3031", confidence: "medium", outcome: Outcome::Skipped,
            detail: "not sent: the scanner stage is UNKNOWN (no object list, no loader reply), so 0x1077 is not sent even with --start-app.\nPower-cycle the scanner (clean slate: it announces its objects again on the first connection) and retry.".into() }, &mut out);
    }

    // S6 read-only queries (only meaningful when gmb_main exists)
    if st != crate::nn::Stage::Application {
        push(StepResult { id: "S6", title: "POFFCHK 0x3103 / RUNNINGLOG 0x3104 -> gmb_main 0x3201", confidence: "high", outcome: Outcome::Skipped,
            detail: if st == crate::nn::Stage::Unknown { "not sent: scanner stage UNKNOWN, gmb_main 0x3201 not confirmed (see S5)".into() }
                else { "not sent: gmb_main 0x3201 is not running (see S5); the scanner router would answer with 0x8020 NN_SEND_ERROR after ~4 s".into() } }, &mut out);
        return finish(out, on_step);
    }
    let mut any = false;
    // 0.2.12: POFFCHK 0x3103 is NOT sent any more. It is a power-off command once the scanner is powered
    // [CODE firmware root state 1 -> m0_2: 0x3103 sends Cy END 0x3403 + Sk END 0x330f and answers 0x7103 status 0].
    // In the 0.2.11 roll run (scanner still powered from the previous session) S6 POFFCHK got status 0, the
    // scan engine was ended, PWRON was acknowledged in ~2 ms without a real power-on, RUNNINGLOG timed out
    // (0xb129 0x3203) and the scanner reported nothing after the film was inserted [DATA 0.2.11].
    push(StepResult { id: "S6", title: "status query POFFCHK 0x3103", confidence: "high [CODE]", outcome: Outcome::Skipped,
        detail: "not sent (0.2.12): POFFCHK 0x3103 powers off an already powered scanner (ends the carrier and the scan engine, reply status 0) [CODE]. Only RUNNINGLOG 0x3104 is queried.".into() }, &mut out);
    for (ec_, name) in [(ec::RUNNINGLOG, "RUNNINGLOG 0x3104 (read-only)")] {
        c.log.note(format!("S6 {name}"));
        let p = crate::payload::Builder::new(me, gmb).finish();
        let r = match c.request_timeout(gmb, ec_, p, o.query_timeout_ms) {
            Ok(resp) => { any = true;
                let dec = if ec_ == ec::POFFCHK { crate::status::poffchk(&resp.payload) } else { crate::status::runninglog(&resp.payload) }.unwrap_or_default();
                let _ = c.listen(o.followup_ms); // collect indications that follow the reply (0xb129) [DATA 0.2.2]
                let mut extra = String::new();
                if !dec.is_empty() { extra += &format!("\ndecode: {dec}"); }
                let msgs: Vec<String> = c.inbox.iter().filter(|e| e.ec == ec::IND_MSG_DISPLAY || e.ec == ec::IND_MSG_CLEAR)
                    .filter_map(|e| crate::status::MsgDisplay::decode(&e.payload).map(|m| format!("{} {}", if e.ec == ec::IND_MSG_DISPLAY { "0xb129" } else { "0xb12a" }, m.describe()))).collect();
                for m in msgs { extra += &format!("\n{m}"); }
                let mut r = StepResult { id: "S6", title: if ec_ == ec::POFFCHK { "status query POFFCHK 0x3103" } else { "running log RUNNINGLOG 0x3104" },
                confidence: "medium [CODE ec/len; ESTIMATE side-effect free]", outcome: Outcome::Ok,
                detail: format!("{name}: reply ec={:04x} len={} (expected {:?})\npayload={}\n{}", resp.ec, resp.payload.len(),
                                ec::info(ec_).and_then(|i| i.resp_len), short(&resp.payload), extra) };
                r.detail += &format!("\n{}", summarize_inbox(c));
                r }
            Err(e) => { let d = match &e { crate::Error::Undeliverable { .. } => c.send_errors.last().map(|x| x.describe()).unwrap_or_default(), _ => format!("{e:?}") };
                StepResult { id: "S6", title: if ec_ == ec::POFFCHK { "status query POFFCHK 0x3103" } else { "running log RUNNINGLOG 0x3104" },
                confidence: "medium", outcome: Outcome::Failed, detail: format!("{name}: {d}\n{}", summarize_inbox(c)) } }
        };
        push(r, &mut out);
    }
    if !any { return finish(out, on_step); }

    out.extend(run_s7(s, o, on_step));
    finish(out, on_step)
}

/// S7 (PWRON, S7a2 carrier power-on, INITIALIZE, S7c, S7w) and S8 of [`run`], for a session whose
/// S6 already answered. Used by `controller::ScannerController::prepare`. Returns the S7/S8 steps.
/// The caller is responsible for the S6 precondition; the gates inside (allow_hw, dry-run, carrier
/// link error, readiness) are the same as in [`run`].
pub fn run_s7<T: Transport>(s: &mut crate::scanflow::Scanner<T>, o: &ProbeOptions, on_step: &mut dyn FnMut(&StepResult)) -> Vec<StepResult> {
    let mut out: Vec<StepResult> = vec![];
    let mut push = |r: StepResult, out: &mut Vec<StepResult>| { on_step(&r); out.push(r); };
    // S7 power on / initialize
    if o.allow_hw && s.c.policy.dry_run {
        push(StepResult { id: "S7", title: "PWRON + INITIALIZE (moves carrier, lamp/LED)", confidence: "medium", outcome: Outcome::Skipped,
                          detail: "not sent: --dry-run (the gate would block PWRON anyway)".into() }, &mut out);
        return finish(out, on_step);
    }
    if !o.allow_hw {
        push(StepResult { id: "S7", title: "PWRON + INITIALIZE (moves carrier, lamp/LED)", confidence: "medium", outcome: Outcome::Skipped,
                          detail: "not sent: needs --allow-hw".into() }, &mut out);
        if o.watch_ms > 0 {
            let r = match s.watch(o.watch_ms) {
                Ok((lines, _)) => StepResult { id: "S7w", title: "diagnostic watch (read-only, nothing sent)", confidence: "n/a", outcome: Outcome::Ok, detail: lines.join("\n") },
                Err(e) => StepResult { id: "S7w", title: "diagnostic watch", confidence: "n/a", outcome: Outcome::Failed, detail: format!("{e:?}") },
            };
            push(r, &mut out);
        }
        return finish(out, on_step);
    }
    let status_of = |resp: &crate::edb::Edb| crate::status::RespHead::decode(&resp.payload).map(|h| h.status);
    let r = match s.power_on_raw() {
        Ok(resp) => {
            let st = status_of(&resp);
            StepResult { id: "S7a", title: "PWRON 0x3101", confidence: "medium-high [CODE ec/len/layout; DATA 0.2.3: status 0 after ~5.5 s]",
                outcome: if st == Some(0) { Outcome::Ok } else { Outcome::Failed },
                detail: format!("reply len={} payload={}\ndecode: {}\n{}", resp.payload.len(), short(&resp.payload), crate::status::power_reply("PWRON", &resp.payload).unwrap_or_default(), summarize_inbox(&mut s.c)) }
        }
        Err(e) => StepResult { id: "S7a", title: "PWRON 0x3101", confidence: "medium", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(&mut s.c)) },
    };
    let ok = r.outcome == Outcome::Ok; push(r, &mut out);
    if ok {
        // S7a2: carrier power-on as ScanMain does between PWRON and INITIALIZE (0x3493 / 0x3440).
        let _ = s.c.listen(o.followup_ms.max(1500)); // CyMain reports a carrier link error within ~1.5 s of PWRON [DATA 0.2.5]
        let title = "carrier power-on 0x3493 (all-zero version table) + 0x3440 feed lengths";
        let r = if !o.scan.carrier_init {
            StepResult { id: "S7a2", title, confidence: "n/a", outcome: Outcome::Skipped, detail: "not sent: --no-carrier-init. Without it the carrier is never powered [CODE fw CyMan m0_1].".into() }
        } else {
            match s.carrier_power_on(&o.scan) {
                Ok((cs, feed)) => {
                    let ready = cs.map_or(false, |c| c.ready());
                    let early = cs.map_or(false, |c| c.answered_before_carrier_init());
                    let mut detail = format!("0x7493 carrier status: {}
", cs.map(|c| c.describe()).unwrap_or_else(|| "not decodable".into()));
                    detail += &format!("0x3440 feed lengths {}/{}: {}\n", o.scan.afc_feed.0, o.scan.afc_feed.1,
                        match feed {
                            Some(true) => "answered",
                            Some(false) => "no reply within 10 s (not fatal)",
                            None if cs.map_or(false, |c| c.is_mfc()) => "skipped (MFC-10AR manual carrier)",
                            None => "not sent",
                        });
                    if early {
                        detail += "carrier answered the power-on; type / initialised are masked in this reply until the carrier initialisation completes (CmnFgCyIni == 0 in BseParSet) [CODE]. Readiness is judged at S7c after INITIALIZE [DATA 0.2.8: type 1 ready at +45.24 s].\n";
                    } else if !ready { detail += "carrier NOT ready: if the block says 'no carrier', the carrier is not seated/latched (CyMain checks the DSR + lock lines before powering it) [CODE].
"; }
                    detail += &summarize_inbox(&mut s.c);
                    StepResult { id: "S7a2", title, confidence: "medium [CODE ScanMain CScnEvsSSStart + fw zCyMan_0_m0_1]",
                        outcome: if ready || early { Outcome::Ok } else { Outcome::Partial }, detail }
                }
                Err(e @ crate::Error::Refused(_)) => StepResult { id: "S7a2", title, confidence: "medium [CODE fw Cy_Cmn_SipRcvResErr -> 0x14b4]", outcome: Outcome::Failed,
                    detail: format!("{e:?}
{}", summarize_inbox(&mut s.c)) },
                Err(e) => StepResult { id: "S7a2", title, confidence: "medium", outcome: Outcome::Failed, detail: format!("{e:?}
{}", summarize_inbox(&mut s.c)) },
            }
        };
        push(r, &mut out); // not a stop condition: INITIALIZE still runs (it did in 0.2.4/0.2.5 without the carrier)
        let r = match s.initialize_raw(Some(&o.scan)) {
            Ok(resp) => {
                let _ = s.c.listen(o.followup_ms); // indications that follow the reply (b105, b129)
                let st = status_of(&resp);
                let mut detail = format!("reply len={} payload={}\ndecode: {}\n", resp.payload.len(), short(&resp.payload), crate::status::power_reply("INITIALIZE", &resp.payload).unwrap_or_default());
                for u in &s.c.uploads {
                    detail += &format!("scanner UPLOAD serviced: '{}' {} bytes, reply status {}{}{}\n", u.name, u.bytes.len(), u.status,
                        u.saved.as_ref().map(|p| format!(", saved to {}", p.display())).unwrap_or_default(),
                        u.error.as_ref().map(|e| format!(", error {e}")).unwrap_or_default());
                }
                for (sid, _did, ec_) in &s.c.unhandled_requests { detail += &format!("UNHANDLED scanner request {sid:04x} ec {ec_:04x} {} (not answered)\n", ec::name(*ec_)); }
                if s.c.uploads.is_empty() && s.c.unhandled_requests.is_empty() { detail += "no scanner-initiated request was seen during INITIALIZE\n"; }
                if st != Some(0) { detail += "INITIALIZE FAILED: status is not 0. On the 0.2.3 run this meant the scanner's file UPLOAD (0x3128) was not answered within its 15 s timer.\n"; }
                detail += &summarize_inbox(&mut s.c);
                StepResult { id: "S7b", title: "INITIALIZE 0x3102", confidence: "medium [CODE; DATA 0.2.3: needs the host to service UPLOAD 0x3128]",
                    outcome: if st == Some(0) { Outcome::Ok } else { Outcome::Failed }, detail }
            }
            Err(e) => StepResult { id: "S7b", title: "INITIALIZE 0x3102", confidence: "medium-low", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(&mut s.c)) },
        };
        let ok2 = r.outcome == Outcome::Ok; push(r, &mut out);
        if ok2 {
            // S7c: read-only observation after INITIALIZE (state / film / messages), also the S8 preflight.
            let mut cfg = o.scan.clone();
            if !o.prescan { cfg.film_wait_ms = 0; }
            let rd = s.observe_readiness(&cfg);
            let ready = matches!(&rd, Ok(r) if r.ready_for_prescan()) || (o.scan.prescan_force && rd.is_ok());
            let mut detail = String::new();
            match &rd {
                Ok(r) => { detail += &format!("{}\n", r.summary()); for n in &r.notes { detail += &format!("{n}\n"); } }
                Err(e) => detail += &format!("{e:?}\n"),
            }
            let link_err = matches!(&rd, Ok(r) if r.carrier_link_error);
            let ready = ready && !link_err;
            if link_err { detail += "CARRIER LINK ERROR: the scanner cannot talk to the film carrier (0x14b4). S8 is never sent in this state, not even with --prescan-force. Switch the scanner off, re-seat the carrier until it latches, switch on, run again.\n"; }
            else if o.prescan && !ready { detail += "S8 preconditions NOT met: carrier not ready and no film indication. Check carrier attached / film loaded (README_HARDWARE_TEST S8); --prescan-force overrides.\n"; }
            if o.scan.prescan_force && !link_err { detail += "--prescan-force given: S8 runs even without a carrier/film report\n"; }
            detail += &summarize_inbox(&mut s.c);
            push(StepResult { id: "S7c", title: "after INITIALIZE: watch state / carrier / film (read-only)", confidence: "medium [CODE b105/b11e layouts]",
                outcome: if rd.is_err() { Outcome::Failed } else if link_err { Outcome::Failed } else if ready || !o.prescan { Outcome::Ok } else { Outcome::Partial }, detail }, &mut out);
            if o.watch_ms > 0 {
                let r = match s.watch(o.watch_ms) {
                    Ok((lines, rd)) => StepResult { id: "S7w", title: "diagnostic watch (read-only, nothing sent, no power-off)", confidence: "n/a",
                        outcome: Outcome::Ok, detail: format!("{}\n{}", lines.join("\n"), if rd.carrier_link_error { "carrier link error still present" } else { "" }) },
                    Err(e) => StepResult { id: "S7w", title: "diagnostic watch", confidence: "n/a", outcome: Outcome::Failed, detail: format!("{e:?}") },
                };
                push(r, &mut out);
            }
            if !o.prescan {
                push(StepResult { id: "S8", title: "prescan", confidence: "n/a", outcome: Outcome::Skipped, detail: "not sent: needs --prescan (see README_HARDWARE_TEST S8)".into() }, &mut out);
            } else if !ready {
                push(StepResult { id: "S8", title: "prescan", confidence: "n/a", outcome: Outcome::Skipped,
                    detail: if link_err { "not sent: carrier link error (see S7c)".into() } else { "not sent: after INITIALIZE the carrier is not ready and no film indication was seen (see S7c)".into() } }, &mut out);
            } else {
                let fast = o.scan.prescan_kind.fast_for(1);
                let title = if fast { "FIRST_PRESCAN 0x3112 frame 1 + DTM image pull" } else { "PRESCAN 0x310c frame 1 + DTM image pull" };
                // 0.2.16: run the verified S2 intake sequence (RTSCAN -> 0x311b -> 0x311d -> RTSCAN_COMPLETION) before prescan
                let fe = s.intake_prepare_film(&o.scan, &mut |_| {});
                let r = match fe.and_then(|_| s.prescan(&o.scan, 1, fast)) {
                    Ok(ind) => {
                        let comp = crate::prescan::Completion::decode(ind.ec, &ind.payload).map(|c| c.describe()).unwrap_or_else(|| format!("{} len {}", ec::name(ind.ec), ind.payload.len()));
                        match s.fetch(&ind, &o.scan, 60_000) {
                            Ok(b) => {
                                let dir = o.out_dir.clone().or_else(|| s.c.log.path().and_then(|p| p.parent().map(|d| d.to_path_buf()))).unwrap_or_else(|| ".".into());
                                let saved = crate::upload::save(&dir, &format!("prescan_F01_tag{:08x}.bin", b.tag), &b.bytes).map(|p| p.display().to_string()).unwrap_or_else(|e| format!("not saved: {e}"));
                                let decoded = b.decode_frame().map(|f| format!("{}x{} (10-bit RGB)", f.w, f.h)).unwrap_or_else(|| "unknown".into());
                                StepResult { id: "S8", title, confidence: "medium [DATA vmware.log + CODE tag area]", outcome: Outcome::Ok,
                                    detail: format!("{comp}\nblock {} bytes saved as {saved}; geometry {:?}; decoded {decoded}\n{}", b.bytes.len(), b.geom, summarize_inbox(&mut s.c)) }
                            }
                            Err(e) => StepResult { id: "S8", title, confidence: "low", outcome: Outcome::Partial,
                                detail: format!("prescan completed but the image pull failed: {e:?}\n{comp}\n{}", summarize_inbox(&mut s.c)) },
                        }
                    }
                    Err(e) => StepResult { id: "S8", title, confidence: "low", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(&mut s.c)) },
                };
                push(r, &mut out);
            }
        }
    }
    out
}


fn finish(out: Vec<StepResult>, _on: &mut dyn FnMut(&StepResult)) -> Vec<StepResult> { out }

