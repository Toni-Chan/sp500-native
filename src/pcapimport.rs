//! Import a USBPcap capture (pcapng, link type 249 = DLT_USBPCAP, or classic pcap) and convert the
//! scanner's bulk / interrupt transfers into the sp500-native capture-log format, so that
//! `sp500-probe decode` and the replay tests can read a Wireshark capture of the Fujifilm software.
//!
//! USBPcap writes two records per transfer: the submission (IRP info bit 0 = 0) and the completion
//! (bit 0 = 1). OUT data is taken from the submission, IN data from the completion (the same rule
//! Wireshark uses to attach `usb.capdata`). Control transfers (enumeration, descriptors) are only
//! counted. Pure Rust, no tshark needed.

use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct Record {
    pub ts: f64,
    pub bus: u16,
    pub dev: u16,
    pub ep: u8,
    /// 0 = isochronous, 1 = interrupt, 2 = control, 3 = bulk
    pub transfer: u8,
    pub completion: bool,
    pub status: u32,
    pub data_len: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Default, Clone)]
pub struct Capture {
    pub records: Vec<Record>,
    pub linktypes: Vec<u16>,
    pub snaplen: Vec<u32>,
    /// Packets whose captured length is below the original length (snaplen truncation).
    pub truncated_packets: usize,
    pub packets: usize,
}

fn u16_at(b: &[u8], o: usize, le: bool) -> Option<u16> { let s: [u8; 2] = b.get(o..o + 2)?.try_into().ok()?; Some(if le { u16::from_le_bytes(s) } else { u16::from_be_bytes(s) }) }
fn u32_at(b: &[u8], o: usize, le: bool) -> Option<u32> { let s: [u8; 4] = b.get(o..o + 4)?.try_into().ok()?; Some(if le { u32::from_le_bytes(s) } else { u32::from_be_bytes(s) }) }

fn usbpcap(ts: f64, p: &[u8]) -> Option<Record> {
    let hl = u16::from_le_bytes(p.get(0..2)?.try_into().ok()?) as usize;
    if hl < 27 || p.len() < hl { return None; }
    Some(Record {
        ts,
        status: u32::from_le_bytes(p[10..14].try_into().ok()?),
        bus: u16::from_le_bytes(p[17..19].try_into().ok()?),
        dev: u16::from_le_bytes(p[19..21].try_into().ok()?),
        ep: p[21],
        transfer: p[22],
        data_len: u32::from_le_bytes(p[23..27].try_into().ok()?),
        completion: p[16] & 1 == 1,
        data: p[hl..].to_vec(),
    })
}

/// Parse pcapng (USBPcap) or classic pcap with a USBPcap link type.
pub fn parse(bytes: &[u8]) -> Result<Capture, String> {
    let mut cap = Capture::default();
    if bytes.len() < 12 { return Err("file too short".into()); }
    let magic = &bytes[0..4];
    if magic == [0x0a, 0x0d, 0x0d, 0x0a] {
        let mut le = true;
        let mut ifs: Vec<(u16, u32, f64)> = vec![]; // linktype, snaplen, ts resolution (s)
        let mut o = 0;
        while o + 12 <= bytes.len() {
            let bt_raw = &bytes[o..o + 4];
            if bt_raw == [0x0a, 0x0d, 0x0d, 0x0a] {
                le = match &bytes[o + 8..o + 12] { [0x4d, 0x3c, 0x2b, 0x1a] => true, [0x1a, 0x2b, 0x3c, 0x4d] => false, _ => return Err("bad pcapng byte-order magic".into()) };
                ifs.clear();
            }
            let bt = u32_at(bytes, o, le).unwrap();
            let bl = u32_at(bytes, o + 4, le).unwrap() as usize;
            if bl < 12 || o + bl > bytes.len() { return Err(format!("bad block length {bl} at offset {o}")); }
            let body = &bytes[o + 8..o + bl - 4];
            match bt {
                1 => { // IDB
                    let lt = u16_at(body, 0, le).unwrap_or(0);
                    let sl = u32_at(body, 4, le).unwrap_or(0);
                    let mut res = 1e-6;
                    let mut p = 8;
                    while p + 4 <= body.len() {
                        let (c, l) = (u16_at(body, p, le).unwrap(), u16_at(body, p + 2, le).unwrap() as usize);
                        if c == 0 { break; }
                        if c == 9 { if let Some(&v) = body.get(p + 4) { res = if v & 0x80 != 0 { 2f64.powi(-((v & 0x7f) as i32)) } else { 10f64.powi(-(v as i32)) }; } }
                        p += 4 + ((l + 3) & !3);
                    }
                    ifs.push((lt, sl, res));
                    cap.linktypes.push(lt); cap.snaplen.push(sl);
                }
                6 | 2 => { // EPB / obsolete packet block
                    let (iface, th, tl, cl, ol, doff) = if bt == 6 {
                        (u32_at(body, 0, le).unwrap_or(0) as usize, u32_at(body, 4, le).unwrap_or(0), u32_at(body, 8, le).unwrap_or(0),
                         u32_at(body, 12, le).unwrap_or(0) as usize, u32_at(body, 16, le).unwrap_or(0) as usize, 20)
                    } else {
                        (u16_at(body, 0, le).unwrap_or(0) as usize, u32_at(body, 4, le).unwrap_or(0), u32_at(body, 8, le).unwrap_or(0),
                         u32_at(body, 12, le).unwrap_or(0) as usize, u32_at(body, 16, le).unwrap_or(0) as usize, 20)
                    };
                    cap.packets += 1;
                    if cl < ol { cap.truncated_packets += 1; }
                    let (lt, _, res) = ifs.get(iface).copied().unwrap_or((0, 0, 1e-6));
                    if lt != 249 { return Err(format!("interface {iface} has link type {lt}, not USBPcap (249). Capture with USBPcap, not usbmon/other")); }
                    let ts = (((th as u64) << 32) | tl as u64) as f64 * res;
                    if let Some(p) = body.get(doff..doff + cl) { if let Some(r) = usbpcap(ts, p) { cap.records.push(r); } }
                }
                3 => { cap.packets += 1; } // simple packet block: no timestamp; ignored
                _ => {}
            }
            o += bl;
        }
        return Ok(cap);
    }
    // classic pcap
    let (le, nano) = match magic { [0xd4, 0xc3, 0xb2, 0xa1] => (true, false), [0xa1, 0xb2, 0xc3, 0xd4] => (false, false),
        [0x4d, 0x3c, 0xb2, 0xa1] => (true, true), [0xa1, 0xb2, 0x3c, 0x4d] => (false, true), _ => return Err("not a pcapng or pcap file".into()) };
    let lt = u32_at(bytes, 20, le).unwrap() & 0xffff;
    if lt != 249 { return Err(format!("link type {lt} is not USBPcap (249)")); }
    cap.linktypes.push(lt as u16); cap.snaplen.push(u32_at(bytes, 16, le).unwrap());
    let mut o = 24;
    while o + 16 <= bytes.len() {
        let s = u32_at(bytes, o, le).unwrap() as f64;
        let us = u32_at(bytes, o + 4, le).unwrap() as f64;
        let cl = u32_at(bytes, o + 8, le).unwrap() as usize;
        let ol = u32_at(bytes, o + 12, le).unwrap() as usize;
        cap.packets += 1;
        if cl < ol { cap.truncated_packets += 1; }
        let Some(p) = bytes.get(o + 16..o + 16 + cl) else { break };
        if let Some(r) = usbpcap(s + us / if nano { 1e9 } else { 1e6 }, p) { cap.records.push(r); }
        o += 16 + cl;
    }
    Ok(cap)
}

/// One converted transfer line.
#[derive(Debug, Clone)]
pub struct Xfer { pub t: f64, pub out: bool, pub ep: u8, pub dev: u16, pub data: Vec<u8>, pub data_len: u32 }

#[derive(Debug, Default)]
pub struct Import {
    pub xfers: Vec<Xfer>,
    /// (bus, dev) -> packet count
    pub devices: BTreeMap<(u16, u16), usize>,
    /// device -> (first, last) time
    pub dev_span: BTreeMap<(u16, u16), (f64, f64)>,
    /// device -> GET DESCRIPTOR(device) responses carrying a VID/PID
    pub dev_vidpid: BTreeMap<(u16, u16), (u16, u16)>,
    pub control_records: usize,
    /// IN/OUT payload records whose captured data is shorter than the URB data length
    pub short_payloads: usize,
    pub cancelled: usize,
    pub endpoints: BTreeMap<u8, usize>,
}

/// Pick the transfers of `device` (None = every device that answered a device descriptor with
/// VID 04CB / PID 6121, else every device on the bus).
pub fn import(cap: &Capture, device: Option<u16>) -> Import {
    let mut im = Import::default();
    for r in &cap.records {
        *im.devices.entry((r.bus, r.dev)).or_default() += 1;
        let e = im.dev_span.entry((r.bus, r.dev)).or_insert((r.ts, r.ts));
        e.1 = r.ts;
        // device descriptor response: control completion IN, 18 bytes, type 1
        if r.transfer == 2 && r.completion && r.data.len() >= 12 && r.data[0] == 18 && r.data[1] == 1 {
            let vid = u16::from_le_bytes([r.data[8], r.data[9]]);
            let pid = u16::from_le_bytes([r.data[10], r.data[11]]);
            im.dev_vidpid.insert((r.bus, r.dev), (vid, pid));
        }
    }
    let sp500: Vec<(u16, u16)> = im.dev_vidpid.iter().filter(|(_, v)| **v == (0x04cb, 0x6121)).map(|(k, _)| *k).collect();
    for r in &cap.records {
        if let Some(d) = device { if r.dev != d { continue; } }
        else if !sp500.is_empty() && !sp500.contains(&(r.bus, r.dev)) { continue; }
        if r.transfer == 2 { im.control_records += 1; continue; }
        if !matches!(r.transfer, 1 | 3) { continue; }
        let is_in = r.ep & 0x80 != 0;
        let want = if is_in { r.completion } else { !r.completion };
        if !want { continue; }
        if r.completion && r.status != 0 { im.cancelled += 1; if r.data.is_empty() { continue; } }
        if r.data.is_empty() { continue; } // zero-length completions (reads that returned nothing)
        if (r.data.len() as u32) < r.data_len { im.short_payloads += 1; }
        *im.endpoints.entry(r.ep).or_default() += 1;
        im.xfers.push(Xfer { t: r.ts, out: !is_in, ep: r.ep, dev: r.dev, data: r.data.clone(), data_len: r.data_len });
    }
    im
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ") }

/// Capture-log text (same columns as `CaptureLog`): times relative to the first converted transfer.
pub fn to_capture_log(cap: &Capture, im: &Import, source: &str) -> String {
    let mut s = format!("# sp500-native capture log v1  converted from USBPcap file {source}  crate {}\n", env!("CARGO_PKG_VERSION"));
    s += "# columns: +seconds  DIR(OUT/IN/NOTE/ERR)  endpoint  length  status  hex\n";
    let devs: Vec<String> = im.devices.iter().map(|((b, d), n)| format!("{b}.{d} ({n} records{})",
        im.dev_vidpid.get(&(*b, *d)).map(|(v, p)| format!(", VID {v:04x} PID {p:04x}")).unwrap_or_default())).collect();
    s += &format!("NOTE\timport: {} packets, link type {:?}, snaplen {:?}, {} truncated packet(s); devices: {}\n", cap.packets, cap.linktypes, cap.snaplen, cap.truncated_packets, devs.join(", "));
    s += &format!("NOTE\timport: {} converted transfer(s), {} control record(s) skipped, {} short payload(s), {} failed/cancelled completion(s)\n",
        im.xfers.len(), im.control_records, im.short_payloads, im.cancelled);
    let t0 = im.xfers.first().map(|x| x.t).unwrap_or(0.0);
    let mut last_dev = None;
    for x in &im.xfers {
        if last_dev != Some(x.dev) { s += &format!("NOTE\timport: device address {}\n", x.dev); last_dev = Some(x.dev); }
        let st = if (x.data.len() as u32) < x.data_len { format!("short:{}/{}", x.data.len(), x.data_len) } else { "ok".into() };
        s += &format!("+{:011.6}\t{}\t{:02x}\t{}\t{}\t{}\n", x.t - t0, if x.out { "OUT" } else { "IN " }, x.ep, x.data.len(), st, hex(&x.data));
    }
    s
}

/// Decoded message timeline: one line per lch frame in the converted transfers.
pub fn timeline(im: &Import) -> Vec<String> {
    let mut out = vec![];
    let t0 = im.xfers.first().map(|x| x.t).unwrap_or(0.0);
    let mut last_dev = None;
    for x in &im.xfers {
        if last_dev != Some(x.dev) { out.push(format!("--- device address {} ---", x.dev)); last_dev = Some(x.dev); }
        let dir = if x.out { "PC->scanner" } else { "scanner->PC" };
        let Ok(h) = crate::lch::LchHeader::decode(&x.data) else {
            out.push(format!("+{:9.3} {dir} ep{:02x} {} bytes (no lch header)", x.t - t0, x.ep, x.data.len()));
            continue;
        };
        let body = &x.data[crate::lch::HEADER_LEN.min(x.data.len())..];
        let kind = format!("{:?}", h.kind);
        if !matches!(h.kind, crate::lch::LchType::Inline | crate::lch::LchType::LargeAnnounce) || body.is_empty() {
            out.push(format!("+{:9.3} {dir} ep{:02x} lch{} {kind} seq {:02x} len {}{}", x.t - t0, x.ep, h.lch, h.seq, h.len,
                if body.is_empty() { " (ack / no body)" } else { "" }));
            continue;
        }
        if h.lch == 0 {
            if let Ok(e) = crate::edb::Edb::decode(body) {
                let dec = crate::status::describe_ec(e.ec, &e.payload).map(|d| format!(" | {d}")).unwrap_or_default();
                out.push(format!("+{:9.3} {dir} lch0 EDB {:04x}->{:04x} ec={:04x} {} len {} payload {}{}", x.t - t0, e.sid, e.did, e.ec,
                    crate::ec::name(e.ec), e.payload.len(), hex(&e.payload), dec));
                continue;
            }
        }
        let w = crate::dtm::decode(body);
        out.push(format!("+{:9.3} {dir} ep{:02x} lch{} {kind} seq {:02x} len {} words {w:x?}", x.t - t0, x.ep, h.lch, h.seq, h.len));
    }
    out
}
