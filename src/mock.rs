//! In-memory mock of the scanner side of the link (lch framing + EDB + a few ECs + one DTM block).
//! Response payload *contents* are synthetic. Only framing, ec numbers and lengths follow the
//! reverse-engineered protocol. [ESTIMATE] for all payload values.
use crate::edb::{self, Edb};
use crate::lch::{self, LchHeader, LchType};
use crate::transport::{Pipe, Transport};
use crate::{ec, ids, Error, Result};
use std::collections::VecDeque;

pub struct MockScanner {
    msg_in: VecDeque<Vec<u8>>,
    data_in: VecDeque<Vec<u8>>,
    seq: [u8; 4],
    expect_large: Option<LchHeader>,
    pub log: Vec<String>,
    pub frame_w: usize,
    pub frame_h: usize,
}

impl Default for MockScanner { fn default() -> Self { Self::new() } }

impl MockScanner {
    pub fn new() -> Self {
        Self { msg_in: VecDeque::new(), data_in: VecDeque::new(), seq: [0; 4], expect_large: None, log: vec![], frame_w: 64, frame_h: 48 }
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

    fn reply(&mut self, req: &Edb, ec_: u16, len: usize, fill: impl Fn(&mut Vec<u8>)) {
        let mut p = Vec::with_capacity(len);
        p.extend_from_slice(&ids::oid::GMB_MAIN.to_be_bytes());
        p.extend_from_slice(&req.sid.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes()); // status 0 = OK [ESTIMATE]
        p.resize(len.max(8), 0);
        fill(&mut p);
        let e = Edb::new(ids::oid::GMB_MAIN, req.sid, ec_, p);
        self.log.push(format!("-> {} len={}", ec::name(ec_), e.payload.len()));
        self.queue(ids::lch_index::EDB, e.encode().unwrap());
    }

    /// Synthetic 16-bit x 3 interleaved frame, values in 12-bit range (host frames are 16-bit/ch
    /// carrying 12-bit data [CODE prior SCANMAIN_DENSITY]). Big-endian on the wire [ESTIMATE].
    pub fn synthetic_frame(w: usize, h: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 6);
        for y in 0..h { for x in 0..w {
            for c in 0..3u32 {
                let val = ((x as u32 * 4095 / w.max(1) as u32) + c * 100 + y as u32) & 0x0fff;
                v.extend_from_slice(&(val as u16).to_be_bytes());
            }
        }}
        v
    }

    fn handle_edb(&mut self, e: Edb) {
        self.log.push(format!("<- {} len={}", ec::name(e.ec), e.payload.len()));
        let resp = |c| edb::response_ec(c);
        match e.ec {
            ec::USBGW_ENTRY => self.reply(&e, resp(e.ec), 8, |_| {}),
            ec::PWRON => {
                self.reply(&e, resp(e.ec), 0x4c, |_| {});
                self.reply(&e, ec::IND_STATE, 0x44, |_| {});
            }
            ec::INITIALIZE => self.reply(&e, resp(e.ec), 8, |_| {}),
            ec::PRESCAN_EXECUTION => {
                self.reply(&e, resp(e.ec), 0x14, |_| {});
                self.reply(&e, ec::IND_PRESCAN_COMPLETION, 0x188, |_| {});
                let f = Self::synthetic_frame(self.frame_w, self.frame_h);
                self.queue(ids::lch_index::DTM_DATA_LOW, f);
            }
            ec::FINESCAN_EXECUTION => {
                self.reply(&e, resp(e.ec), 0x4c, |_| {});
                let f = Self::synthetic_frame(self.frame_w * 4, self.frame_h * 4);
                self.queue(ids::lch_index::DTM_DATA_LOW, f);
            }
            other if other & 0xc000 == 0 => self.reply(&e, resp(other), 8, |_| {}),
            _ => {}
        }
    }

    fn on_message(&mut self, h: LchHeader, body: Vec<u8>) {
        if h.lch == ids::lch_index::EDB {
            if let Ok(e) = Edb::decode(&body) { self.handle_edb(e); }
        } else {
            self.log.push(format!("<- lch{} {} bytes", h.lch, body.len()));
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
                        let ack = lch::ack_for(&h, h.len);
                        self.msg_in.push_back(ack.to_vec());
                        self.on_message(h, data[lch::HEADER_LEN..].to_vec());
                    }
                    LchType::LargeAnnounce => {
                        self.msg_in.push_back(lch::ack_for(&h, h.len).to_vec());
                        self.expect_large = Some(h);
                    }
                    LchType::Ack | LchType::AckShort => {} // host acked our message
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
    fn read(&mut self, pipe: Pipe, max: usize, _t: u32) -> Result<Vec<u8>> {
        let q = match pipe { Pipe::MsgIn => &mut self.msg_in, Pipe::DataIn => &mut self.data_in, _ => return Err(Error::Io("read from OUT pipe".into())) };
        let mut b = q.pop_front().ok_or(Error::Timeout)?;
        if b.len() > max { let rest = b.split_off(max); q.push_front(rest); }
        Ok(b)
    }
}
