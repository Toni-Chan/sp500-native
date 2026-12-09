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
pub struct ProbeOptions { pub listen_ms: u32, pub allow_hw: bool, pub prescan: bool }
impl Default for ProbeOptions { fn default() -> Self { Self { listen_ms: 3000, allow_hw: false, prescan: false } } }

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
        Ok(n) => StepResult { id: "S3", title: "passive listen (nothing sent)", confidence: "high [CODE: no lch-level handshake]", outcome: Outcome::Ok,
                              detail: format!("{n} unsolicited EDB(s) in {} ms\n{}", o.listen_ms, summarize_inbox(c)) },
        Err(e) => StepResult { id: "S3", title: "passive listen (nothing sent)", confidence: "high", outcome: Outcome::Failed, detail: format!("{e:?}") },
    };
    let fatal = r.outcome == Outcome::Failed; push(r, &mut out);
    if fatal { return finish(out, on_step); }

    // S4 route notify
    c.log.note("S4 route notify 0x9021 {0x3101,0}");
    let r = match c.notify_route(me).and_then(|_| c.listen(1000)) {
        Ok(_) => StepResult { id: "S4", title: "route notify 0x9021 {0x3101,0} (nn routing, no device action)", confidence: "medium [CODE format; ESTIMATE sid/did]",
                              outcome: Outcome::Ok, detail: format!("lch ack received for EDB\n{}", summarize_inbox(c)) },
        Err(e) => StepResult { id: "S4", title: "route notify 0x9021", confidence: "medium", outcome: Outcome::Failed,
                               detail: format!("{e:?}  (no lch ack: framing or endpoint problem; see capture log)") },
    };
    let fatal = r.outcome == Outcome::Failed; push(r, &mut out);
    if fatal { return finish(out, on_step); }

    // S5 route resolve
    c.log.note("S5 route resolve 0x9020 {0x3201,0}");
    let r = match c.resolve_route(gmb).and_then(|_| c.listen(2000)) {
        Ok(_) if c.remote_oids.contains(&gmb) => StepResult { id: "S5", title: "route resolve 0x9020 {0x3201,0}", confidence: "medium-low [ESTIMATE reply]", outcome: Outcome::Ok,
            detail: format!("scanner announced oids {:04x?}", c.remote_oids) },
        Ok(_) => StepResult { id: "S5", title: "route resolve 0x9020 {0x3201,0}", confidence: "medium-low [ESTIMATE reply]", outcome: Outcome::Partial,
            detail: { let ro = c.remote_oids.clone(); format!("sent; no notify for 0x3201 seen (non-fatal). remote oids: {ro:04x?}\n{}", summarize_inbox(c)) } },
        Err(e) => StepResult { id: "S5", title: "route resolve 0x9020", confidence: "medium-low", outcome: Outcome::Partial, detail: format!("{e:?} (non-fatal)") },
    };
    push(r, &mut out);

    // S6 read-only queries
    let mut any = false;
    for (ec_, name) in [(ec::POFFCHK, "POFFCHK 0x3103 (read-only)"), (ec::RUNNINGLOG, "RUNNINGLOG 0x3104 (read-only)")] {
        c.log.note(format!("S6 {name}"));
        let p = crate::payload::Builder::new(me, gmb).finish();
        let r = match c.request_timeout(gmb, ec_, p, 5000) {
            Ok(resp) => { any = true; StepResult { id: "S6", title: if ec_ == ec::POFFCHK { "status query POFFCHK 0x3103" } else { "running log RUNNINGLOG 0x3104" },
                confidence: "medium [CODE ec/len; ESTIMATE side-effect free]", outcome: Outcome::Ok,
                detail: format!("{name}: reply ec={:04x} len={} (expected {:?})\npayload={}\n{}", resp.ec, resp.payload.len(),
                                ec::info(ec_).and_then(|i| i.resp_len), short(&resp.payload), summarize_inbox(c)) } }
            Err(e) => StepResult { id: "S6", title: if ec_ == ec::POFFCHK { "status query POFFCHK 0x3103" } else { "running log RUNNINGLOG 0x3104" },
                confidence: "medium", outcome: Outcome::Failed, detail: format!("{name}: {e:?}\n{}", summarize_inbox(c)) },
        };
        push(r, &mut out);
    }
    if !any { return finish(out, on_step); }

    // S7 power on / initialize
    if !o.allow_hw {
        push(StepResult { id: "S7", title: "PWRON + INITIALIZE (moves carrier, lamp/LED)", confidence: "medium", outcome: Outcome::Skipped,
                          detail: "not sent: needs --allow-hw".into() }, &mut out);
        return finish(out, on_step);
    }
    let r = match s.power_on() {
        Ok(resp) => StepResult { id: "S7a", title: "PWRON 0x3101", confidence: "medium [CODE ec/len; ESTIMATE payload = oids only]", outcome: Outcome::Ok,
            detail: format!("reply len={} payload={}\n{}", resp.payload.len(), short(&resp.payload), summarize_inbox(&mut s.c)) },
        Err(e) => StepResult { id: "S7a", title: "PWRON 0x3101", confidence: "medium", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(&mut s.c)) },
    };
    let ok = r.outcome == Outcome::Ok; push(r, &mut out);
    if ok {
        let r = match s.initialize(None) {
            Ok(resp) => StepResult { id: "S7b", title: "INITIALIZE 0x3102", confidence: "medium-low [ESTIMATE zero payload]", outcome: Outcome::Ok,
                detail: format!("reply len={} payload={}\n{}", resp.payload.len(), short(&resp.payload), summarize_inbox(&mut s.c)) },
            Err(e) => StepResult { id: "S7b", title: "INITIALIZE 0x3102", confidence: "medium-low", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(&mut s.c)) },
        };
        let ok2 = r.outcome == Outcome::Ok; push(r, &mut out);
        if ok2 && o.prescan {
            let cfg = crate::scanflow::QuickScanConfig::default();
            let r = match s.prescan(&cfg, 1, true).and_then(|ind| s.fetch(&ind, &cfg, 60_000).map(|b| (ind, b))) {
                Ok((ind, b)) => StepResult { id: "S8", title: "FIRST_PRESCAN 0x3112 + DTM pull", confidence: "low [ESTIMATE payload]", outcome: Outcome::Ok,
                    detail: format!("indication {} len={}; block {} bytes, geometry {:?}", ec::name(ind.ec), ind.payload.len(), b.bytes.len(), b.geom) },
                Err(e) => StepResult { id: "S8", title: "FIRST_PRESCAN 0x3112", confidence: "low", outcome: Outcome::Failed, detail: format!("{e:?}\n{}", summarize_inbox(&mut s.c)) },
            };
            push(r, &mut out);
        }
    }
    finish(out, on_step)
}

fn finish(out: Vec<StepResult>, _on: &mut dyn FnMut(&StepResult)) -> Vec<StepResult> { out }

