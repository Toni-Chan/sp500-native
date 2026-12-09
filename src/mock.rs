//! In-memory mock of the scanner side of the link: lch framing, EDB, nn routing, a few ECs and
//! DTM image blocks. Framing, ec numbers and lengths follow the reverse-engineered protocol.
//! **Payload values and the image-geometry fields are MOCK-DEFINED** (see `scanflow::geom`):
//! they let the host code run end to end, and are not claims about the real firmware.
use crate::edb::{self, Edb};
use crate::lch::{self, LchHeader, LchType};
use crate::packed::{self, Frame10, PackInfo};
use crate::transport::{Pipe, Transport};
use crate::{dtm, ec, ids, scanflow::geom, Error, Result};
use std::collections::{HashMap, VecDeque};

pub struct MockScanner {
    msg_in: VecDeque<Vec<u8>>,
    data_in: VecDeque<Vec<u8>>,
    seq: [u8; 4],
    expect_large: Option<LchHeader>,
    pub log: Vec<String>,
    /// Prescan geometry (xsize includes `dummy` columns).
    pub prescan: PackInfo,
    pub frames_on_strip: u32,
    pub routes_known: bool,
    pub powered: bool,
    blocks: HashMap<u32, Vec<u8>>,
    next_tag: u32,
    /// Simulated fine-scan duration (the real one is slow). Default 0.
    pub fine_delay_ms: u64,
    /// Frames prescanned / fine-scanned, in request order (for tests).
    pub prescan_order: Vec<u32>,
    pub fine_order: Vec<u32>,
    /// MOCK carrier model: prescan walks forward, then the film travels back. A fine scan of a
    /// frame *beyond* the carrier position counts as a violation (and is still served).
    pub carrier_pos: u32,
    pub order_violations: u32,
}

impl Default for MockScanner { fn default() -> Self { Self::new() } }

/// Fine-scan geometry per FINESCAN mode bit (mock values). [MOCK]
pub fn fine_geom(mode: u32) -> PackInfo {
    let (x, y) = match mode { 0 => (603, 400), 1 => (903, 600), 2 => (1503, 1000), _ => (2103, 1400) };
    PackInfo { xsize: x, ysize: y, dummy: 3, planes: 4 }
}

impl MockScanner {
    pub fn new() -> Self {
        Self { msg_in: VecDeque::new(), data_in: VecDeque::new(), seq: [0; 4], expect_large: None, log: vec![],
               prescan: PackInfo { xsize: 303, ysize: 200, dummy: 3, planes: 4 }, frames_on_strip: 6,
               routes_known: false, powered: false, blocks: HashMap::new(), next_tag: 0x100,
               fine_delay_ms: 0, prescan_order: vec![], fine_order: vec![], carrier_pos: 0, order_violations: 0 }
    }

    fn queue(&mut self, lch_i: u8, payload: Vec<u8>) {
        let seq = self.seq[lch_i as usize];
        self.seq[lch_i as usize] = seq.wrapping_add(1);
        if payload.len() <= lch::MAX_INLINE {
            let mut m = LchHeader { lch: lch_i, kind: LchType::Inline, seq, len: payload.len() as u32 }.encode().to_vec();
            m.extend_from_slice(&payload);
            self.msg_in.push_back(m);
        } else {
            self.msg_in.push_back(LchHeader { lch: lch_i, kind: LchType::LargeAnnounce, seq, len: payload.len() as u32 }.encode().to_vec());
            for c in payload.chunks(lch::LARGE_CHUNK) { self.data_in.push_back(c.to_vec()); }
        }
    }

    fn send_edb(&mut self, e: Edb) {
        self.log.push(format!("-> {} len={}", ec::name(e.ec), e.payload.len()));
        self.queue(ids::lch_index::EDB, e.encode().unwrap());
    }

    fn reply(&mut self, req: &Edb, ec_: u16, len: usize, fill: impl Fn(&mut Vec<u8>)) {
        let mut p = Vec::with_capacity(len);
        p.extend_from_slice(&ids::oid::GMB_MAIN.to_be_bytes());
        p.extend_from_slice(&req.sid.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes()); // result 0 = OK [ESTIMATE]
        p.resize(len.max(8), 0);
        fill(&mut p);
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, req.sid, ec_, p));
    }

    /// Synthetic negative: a colourful scene converted to density codes with an orange mask,
    /// 10-bit at 256 codes/D (the transport scale derived in SPEKTRAFILM_FINDINGS §F2). [MOCK]
    pub fn with_fine_delay(mut self, ms: u64) -> Self { self.fine_delay_ms = ms; self }

    pub fn synthetic_negative(w: usize, h: usize, frame: u32) -> Frame10 {
        let mut rgb = Vec::with_capacity(w * h * 3);
        let mut ir = Vec::with_capacity(w * h);
        let base = [0.30f32, 0.65, 0.95]; // R,G,B base+fog density (orange mask) [MOCK]
        let ph = frame as f32 * 0.7;
        for y in 0..h { for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            // sky gradient, ground, a sun disc and a few coloured patches
            let mut s = if v < 0.55 { [0.35 + 0.3 * v, 0.55 + 0.2 * v, 0.95 - 0.3 * v] } else { [0.35 + 0.2 * u, 0.45 + 0.1 * (u * 9.0 + ph).sin().abs(), 0.18] };
            let (dx, dy) = (u - 0.7 + 0.05 * ph.sin(), v - 0.28);
            if dx * dx + dy * dy * 2.25 < 0.012 { s = [1.0, 0.92, 0.7]; }
            // frame-number marker: `frame` white squares along the top edge [MOCK]
            if v < 0.08 { let k = (u * 20.0) as u32; if k < frame * 2 && k % 2 == 0 { s = [1.0, 1.0, 1.0]; } }
            let bx = ((u * 6.0) as usize).min(5);
            if v > 0.82 && v < 0.95 { let pal = [[0.8, 0.1, 0.1], [0.1, 0.7, 0.1], [0.1, 0.2, 0.8], [0.9, 0.8, 0.1], [0.8, 0.3, 0.7], [0.5, 0.5, 0.5]]; s = pal[bx]; }
            for c in 0..3 {
                let d = base[c] + 0.65 * (s[c].max(0.005) * 100.0).log10(); // gamma 0.65 negative
                rgb.push((d * 256.0).round().clamp(0.0, 1023.0) as u16);
            }
            ir.push(if (x / 37 + y / 23) % 17 == 0 { 300 } else { 120 }); // IR: a few "dust" specks [MOCK]
        }}
        Frame10 { w, h, rgb, ir: Some(ir) }
    }

    fn stage_block(&mut self, pi: PackInfo, frame: u32) -> u32 {
        let f = Self::synthetic_negative(pi.width(), pi.ysize, frame);
        let tag = self.next_tag; self.next_tag += 1;
        self.blocks.insert(tag, packed::pack(&f, &pi, true));
        // DTM type 1 "data ready" {1, id, 0, 4, ch} [CODE format: fw GDTM_DataWriteReqFunc]
        self.queue(ids::lch_index::DTM_CTRL, dtm::encode(&[1, tag, 0, 4, 2]));
        tag
    }

    fn put_geom(p: &mut [u8], pi: PackInfo, tag: u32, frame: u32) {
        for (off, v) in [(geom::XSIZE, pi.xsize as u32), (geom::YSIZE, pi.ysize as u32), (geom::DUMMY, pi.dummy as u32),
                         (geom::PLANES, pi.planes as u32), (geom::TAG, tag), (geom::FRAME, frame)] {
            p[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }
    }

    fn handle_edb(&mut self, e: Edb) {
        self.log.push(format!("<- {} len={}", ec::name(e.ec), e.payload.len()));
        let resp = edb::response_ec;
        let base = if edb::is_indication(e.ec) { e.ec & 0x3fff } else { e.ec };
        match base {
            0x1021 => { self.routes_known = true; return; }
            0x1020 => { // resolve: answer with notify of what we host
                let mut p = vec![];
                for o in [ids::oid::GMB_MAIN, ids::oid::GMB_IMCR, ids::oid::CY_MAIN, 0] { p.extend_from_slice(&o.to_be_bytes()); }
                self.send_edb(Edb::new(2, ids::oid::USB_GWAY, ec::NN_NOTIFY_ROUTE_IND, p));
                return;
            }
            _ => {}
        }
        match e.ec {
            ec::POFFCHK => self.reply(&e, resp(e.ec), 8, |_| {}),
            ec::RUNNINGLOG => self.reply(&e, resp(e.ec), 0xb0, |p| { p[4..8].copy_from_slice(&1u32.to_be_bytes()); p[8..16].copy_from_slice(b"MOCKLOG\0"); }),
            ec::PWRON => {
                self.powered = true;
                self.reply(&e, resp(e.ec), 0x4c, |_| {});
                self.reply(&e, ec::IND_STATE, 0x44, |_| {});
            }
            ec::INITIALIZE => {
                self.reply(&e, resp(e.ec), 8, |_| {});
                self.reply(&e, ec::IND_FILM_135, 8, |_| {});
            }
            ec::PRESCAN_EXECUTION | ec::FIRST_PRESCAN_EXECUTION => {
                let frame = u32::from_be_bytes(e.payload.get(4..8).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                self.prescan_order.push(frame);
                self.carrier_pos = frame;
                self.reply(&e, resp(e.ec), 0x14, |_| {});
                if e.ec == ec::FIRST_PRESCAN_EXECUTION { self.reply(&e, ec::IND_FIRST_BASEDENSITY, 0x2c, |_| {}); }
                let pi = self.prescan;
                let tag = self.stage_block(pi, frame);
                let ind = if e.ec == ec::PRESCAN_EXECUTION { (ec::IND_PRESCAN_COMPLETION, 0x188) } else { (ec::IND_FIRST_PRESCAN_COMPLETION, 0x1b4) };
                self.reply(&e, ind.0, ind.1, |p| Self::put_geom(p, pi, tag, frame));
            }
            ec::FINESCAN_EXECUTION => {
                let rd = |o: usize| u32::from_be_bytes(e.payload.get(o..o + 4).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                let frame = rd(crate::payload::finescan::FRAME);
                if frame > self.carrier_pos { self.order_violations += 1; self.log.push(format!("MOCK order violation: fine {frame} > carrier {}", self.carrier_pos)); }
                self.carrier_pos = frame;
                self.fine_order.push(frame);
                if self.fine_delay_ms > 0 { std::thread::sleep(std::time::Duration::from_millis(self.fine_delay_ms)); }
                let flags = rd(crate::payload::finescan::MODE_FLAGS);
                let mode = [0x400, 0x800, 0x1000, 0x2000].iter().position(|b| flags & b != 0).unwrap_or(1) as u32;
                let pi = fine_geom(mode);
                let tag = self.stage_block(pi, frame);
                self.reply(&e, resp(e.ec), 0x4c, |p| Self::put_geom(p, pi, tag, frame));
            }
            ec::FILMEJECT => self.reply(&e, resp(e.ec), 8, |_| {}),
            other if other & 0xc000 == 0 => self.reply(&e, resp(other), 8, |_| {}),
            _ => {}
        }
    }

    fn on_dtm(&mut self, body: &[u8]) {
        let w = dtm::decode(body);
        self.log.push(format!("<- DTM {w:x?}"));
        match w.first().copied() {
            Some(4) if w.len() >= 8 => { // read request: tag at word 4
                if let Some(b) = self.blocks.get(&w[4]).cloned() { self.queue(ids::lch_index::DTM_DATA_LOW, b); }
            }
            Some(6) if w.len() >= 5 => { // release: reply type 5 "read done"
                self.blocks.remove(&w[4]);
                self.queue(ids::lch_index::DTM_CTRL, dtm::encode(&[5, w[1], 0, 4, w[4]]));
            }
            _ => {}
        }
    }

    fn on_message(&mut self, h: LchHeader, body: Vec<u8>) {
        match h.lch {
            0 => if let Ok(e) = Edb::decode(&body) { self.handle_edb(e); },
            1 => self.on_dtm(&body),
            _ => self.log.push(format!("<- lch{} {} bytes", h.lch, body.len())),
        }
    }
}

impl Transport for MockScanner {
    fn write(&mut self, pipe: Pipe, data: &[u8], _t: u32) -> Result<usize> {
        match pipe {
            Pipe::MsgOut => {
                let h = LchHeader::decode(data)?;
                match h.kind {
                    LchType::Inline => {
                        self.msg_in.push_back(lch::ack_for(&h, h.len).to_vec());
                        self.on_message(h, data[lch::HEADER_LEN..].to_vec());
                    }
                    LchType::LargeAnnounce => {
                        self.msg_in.push_back(lch::ack_for(&h, h.len).to_vec());
                        self.expect_large = Some(h);
                    }
                    LchType::Ack | LchType::AckShort => {}
                    _ => return Err(Error::BadHeader("mock: unexpected type")),
                }
            }
            Pipe::DataOut => {
                let h = self.expect_large.take().ok_or(Error::BadHeader("data without announce"))?;
                self.on_message(h, data.to_vec());
            }
            _ => return Err(Error::Io("write to IN pipe".into())),
        }
        Ok(data.len())
    }
    fn read(&mut self, pipe: Pipe, max: usize, t: u32) -> Result<Vec<u8>> {
        if pipe == Pipe::MsgIn && self.msg_in.is_empty() { std::thread::sleep(std::time::Duration::from_millis(t.min(5) as u64)); }
        let q = match pipe { Pipe::MsgIn => &mut self.msg_in, Pipe::DataIn => &mut self.data_in, _ => return Err(Error::Io("read from OUT pipe".into())) };
        let mut b = q.pop_front().ok_or(Error::Timeout)?;
        if b.len() > max { let rest = b.split_off(max); q.push_front(rest); }
        Ok(b)
    }
}
