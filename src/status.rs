//! Decoders for the status/log replies seen on the 0.2.2 hardware run (after the application
//! firmware was started): 0x7103 POFFCHK, 0x7104 RUNNINGLOG, 0xb129 IND_MSG_DISPLAY, and the
//! 0x5090 loader info. Every response payload starts with `{u16 src, u16 dst}` [CODE].

fn u16_at(p: &[u8], o: usize) -> Option<u16> { p.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])) }
fn u32_at(p: &[u8], o: usize) -> Option<u32> { p.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }

/// Common response prefix: payload +0 src, +2 dst, +4 u32 status. [CODE] fw Gsgb_SendSpRes_*
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RespHead { pub src: u16, pub dst: u16, pub status: u32 }
impl RespHead {
    pub fn decode(p: &[u8]) -> Option<Self> { Some(Self { src: u16_at(p, 0)?, dst: u16_at(p, 2)?, status: u32_at(p, 4)? }) }
}

/// 0x7103 POFFCHK reply, 8 bytes. `status` = (arg != 0) of the sender [CODE fw 0x713b8].
/// The error responder Gsgb_SendErrorRes (called by Gsgb_RcvMesError for a request the current
/// state does not handle) passes 1 and then also sends 0xb129 {.., 0x3201}. Normal state-machine
/// actions pass 0 or an accumulated end-of-power-off status. [CODE]
pub fn poffchk(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let m = match h.status {
        0 => "status 0 = normal reply".to_string(),
        1 => "status 1 = the request was answered by the firmware's error responder (request not handled in the current scanner state; a 0xb129 message 0x3201 usually follows). Not a power-state value".to_string(),
        n => format!("status {n:#x} = accumulated status (meaning UNKNOWN)"),
    };
    Some(format!("POFFCHK reply {:04x}->{:04x}: {m}", h.src, h.dst))
}

/// 0x7104 RUNNINGLOG reply, 0xb0 = 176 bytes [CODE fw Gsgb_SendSpRes_RUNNINGLOG 0x71434]:
/// +0x00 src, +0x02 dst, +0x04 u32 status (as POFFCHK), +0x08 4 bytes (not written),
/// +0x0c 0x80 bytes carrier log (from CyMain log response, Gsgb_RcvCyRes_LOG),
/// +0x8c 0x24 bytes scan-engine run log (from sk0 RUNLOG response; first 4 bytes unused,
/// then 8 u32 at 0x90..0xb0). Offsets of the two blocks [ESTIMATE from stack layout].
pub fn runninglog(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let cy = p.get(0x0c..0x8c).unwrap_or(&[]);
    let sk = p.get(0x90..).unwrap_or(&[]);
    let cy_nz = cy.iter().filter(|&&b| b != 0).count();
    let sk_words: Vec<u32> = sk.chunks_exact(4).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(format!("RUNNINGLOG reply {:04x}->{:04x}: status {} ({}); carrier log 0x80 bytes: {}; scan-engine log: [{}]",
        h.src, h.dst, h.status, if h.status == 1 { "error-responder reply" } else if h.status == 0 { "normal" } else { "UNKNOWN" },
        if cy_nz == 0 { "all zero".to_string() } else { format!("{cy_nz} non-zero bytes") },
        sk_words.iter().map(|w| format!("{w}")).collect::<Vec<_>>().join(", ")))
}

/// 0xb129 IND_MSG_DISPLAY / 0xb12a IND_MSG_CLEAR, 8 bytes: +0 source task (0x3201 gmb, 0x3301 sk0,
/// 0x3401 carrier), +2 0x3101, +4 source task again (gmb variant) or a parameter, +6 message id.
/// [CODE] fw Gsgb_SevdSsInd_Error 0x6e858, Gsgb_Message_Disp_Sk/Cy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsgDisplay { pub src: u16, pub dst: u16, pub p4: u16, pub msg: u16 }
impl MsgDisplay {
    pub fn decode(p: &[u8]) -> Option<Self> { Some(Self { src: u16_at(p, 0)?, dst: u16_at(p, 2)?, p4: u16_at(p, 4)?, msg: u16_at(p, 6)? }) }
    pub fn describe(&self) -> String {
        let m = match self.msg {
            0x3201 => "0x3201 = request not handled (sent by Gsgb_RcvMesError) [CODE]",
            0x3202..=0x3204 => "0x3202..0x3204 = power-off progress messages of the state machine [CODE sender; ESTIMATE text]",
            0x3205 | 0x3206 => "0x3205/0x3206 = image-area / tag allocation problem [CODE sender; ESTIMATE text]",
            0x3210 => "0x3210 = seen on the 0.2.3 hardware run exactly 15 s after the scanner's UPLOAD request 0x3128 went unanswered, just before INITIALIZE finished with status 1 [DATA]. The literal 0x3210 is not in the firmware's static error calls (0x3201/05/06/08/09 only), so it is computed; read it as 'upload/initialise timed out' [ESTIMATE]",
            _ => "meaning UNKNOWN",
        };
        format!("message display from {:04x} ({}): id {:04x} - {m}", self.src, crate::nn::name(self.src), self.msg)
    }
}

/// Split a loader version string "<id><yyyy/mm/dd hh:mm:ss>" (PPC string on the 0.2.2 run:
/// "000000012006/01/20 10:57:02"). Returns (id, date) ; date empty if no date found. [DATA]
pub fn split_version(s: &str) -> (String, String) {
    let b = s.as_bytes();
    let is_date = |i: usize| b.len() >= i + 10 && b[i + 4] == b'/' && b[i + 7] == b'/'
        && b[i..i + 4].iter().all(|c| c.is_ascii_digit());
    for i in 0..b.len() {
        if is_date(i) { return (s[..i].trim().to_string(), s[i..].trim().to_string()); }
    }
    (s.trim().to_string(), String::new())
}

/// One-line decode of a status/log/loader reply, if `ec` is one of them.
pub fn describe_ec(ec: u16, p: &[u8]) -> Option<String> {
    match ec {
        0x7103 => poffchk(p),
        0x7101 => power_reply("PWRON", p),
        0x7102 => power_reply("INITIALIZE", p),
        0x7104 => runninglog(p),
        0xb129 | 0xb12a => MsgDisplay::decode(p).map(|m| m.describe()),
        0xb105 => ind_state(p),
        0x3128 => crate::upload::UploadReq::decode(p).map(|r| r.describe()),
        0x7128 => crate::upload::describe_reply(p),
        0x5090 => crate::nn::LoaderInfo::decode(p).map(|li| {
            let f = |v: &str| { let (a, b) = split_version(v); if b.is_empty() { format!("'{a}'") } else { format!("id '{a}', built '{b}'") } };
            format!("loader info: mode={} PPC={} DSP={} H8S={}", li.mode, f(&li.ppc), f(&li.dsp), f(&li.h8s))
        }),
        _ => None,
    }
}

/// 0x7101 PWRON reply (0x4c = 76 bytes) / 0x7102 INITIALIZE reply (8 bytes): +0 src, +2 dst,
/// +4 u32 status [CODE fw Gsgb_SendSpRes_PWRON 0x71168 / Gsgb_SendSpRes_INITIALIZE 0x7132c].
/// The builder writes (arg != 0), and the state actions pass Gsgb_SpResStatus_Normal, the OR of the
/// end statuses of the carrier / scan-engine / Gs sub-requests. 0 = OK [CODE]; **1 on INITIALIZE =
/// failed** (hardware 0.2.3: the UPLOAD of the ID file was not serviced) [DATA].
/// PWRON only, from the builder's stack layout [CODE]: +8 four bytes copied from the firmware's own
/// copy of the unit ID file (the first 4 bytes of `Luke_U_idfile.bin`; = the unit serial, big-endian),
/// +0x0c u16 `ScanSS_Version` (0 on the 0.2.3 run), then seven 8-byte "%07d" strings at +0x14, +0x1c,
/// +0x24, +0x2c, +0x34, +0x3c, +0x44: sub-system version numbers, all "0000000" on the 0.2.3 run
/// (the sub-systems had not reported yet) [ESTIMATE meaning].
pub fn power_reply(name: &str, p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let m = if h.status == 0 { "status 0 = OK".to_string() }
        else if name == "INITIALIZE" && h.status == 1 { "status 1 = INITIALIZE FAILED (on the 0.2.3 run: the scanner's file UPLOAD 0x3128 had not been answered)".to_string() }
        else { format!("status {:#x} = sub-request reported an error (meaning UNKNOWN)", h.status) };
    let mut s = format!("{name} reply {:04x}->{:04x}: {m}", h.src, h.dst);
    if name == "PWRON" && p.len() >= 0x4c {
        let txt = |o: usize| { let b = &p[o..o + 8]; let e = b.iter().position(|&c| c == 0).unwrap_or(8); String::from_utf8_lossy(&b[..e]).trim().to_string() };
        s += &format!("; unit id bytes (= start of the ID file) {}; ScanSS_Version {:#06x}", crate::capture::hex(&p[8..12]), u16_at(p, 0x0c).unwrap_or(0));
        let vs: Vec<String> = (0..7).map(|i| { let t = txt(0x14 + 8 * i); if t.is_empty() { "(empty)".into() } else { t } }).collect();
        s += &format!("; version numbers [{}]", vs.join(", "));
    }
    Some(s)
}

/// 0xb105 IND_STATE (0x44 = 68 bytes) [CODE fw Gsgb_SendSpInd_STATE 0x714d8]: +0 src, +2 dst 0x3101,
/// +4 0x1c bytes = last carrier (CyMain 0x3401) status block, +0x20 0x18 bytes = last scan-engine (sk0)
/// SKSTS block (begins with 3301 3201 on the 0.2.3 run), +0x38 u32 = gmb root state (0 before PWRON,
/// 1 after PWRON, still 1 in both indications of the 0.2.3 run (before and after the unanswered upload), 2.. later [meaning UNKNOWN]), +0x3c u32 and +0x40 u32 = two more state words
/// (UNKNOWN). Field meanings inside the carrier / sk0 blocks are UNKNOWN.
pub fn ind_state(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    if p.len() < 0x44 { return None; }
    let cy = &p[4..0x20];
    let cy_s = if cy.iter().all(|&b| b == 0) { "all zero (carrier has not reported)".to_string() } else { crate::capture::hex(cy) };
    let w16 = |b: &[u8]| b.chunks_exact(2).map(|c| format!("{:04x}", u16::from_be_bytes([c[0], c[1]]))).collect::<Vec<_>>().join(" ");
    let st = u32_at(p, 0x38)?;
    let sn = match st { 0 => "0 = before PWRON", 1 => "1 = after PWRON (also while INITIALIZE runs; still 1 in the b105 just before the 0x7102 OK on the 0.2.4 run)", 2 => "2 = next state after 1 [meaning UNKNOWN]", n => return Some(format!("state indication {:04x}->{:04x}: gmb state {n} (UNKNOWN); carrier block {cy_s}; sk0 block [{}]", h.src, h.dst, w16(&p[0x20..0x38]))) };
    Some(format!("state indication {:04x}->{:04x}: gmb state {sn}; carrier block {cy_s}; sk0 block [{}]; words {:#x} {:#x}",
        h.src, h.dst, w16(&p[0x20..0x38]), u32_at(p, 0x3c)?, u32_at(p, 0x40)?))
}
