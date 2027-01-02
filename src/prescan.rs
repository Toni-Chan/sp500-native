//! Prescan completion indications 0xb10e (PRESCAN_COMPLETION, 0x188 bytes) and 0xb115
//! (FIRST_PRESCAN_COMPLETION, 0x1b4 bytes) and the CMM "tag areas" inside them that tell the host which
//! firmware memory block holds the image, so it can be read with DTM.
//!
//! Layout [CODE fw: the b10e and b115 builders (sedb calls at lines ~4586 / ~4940 of the decompiled
//! ppc_gsgb.c), Gsgb_SetTagArea_Sp 0x6ea68]:
//! ```text
//! +0x00 u16 src  +0x02 u16 dst(0x3101)
//! +0x04 u32 status   0 = OK, 1 = a CMM tag lookup failed (fw also sends error 0x3206)
//! +0x08 u32          DAT_0034d344 (UNKNOWN)
//! +0x0c u32 frame    koma index; 0xffffffff / 0xfffffffe for the special slots 98 / 99
//! +0x10 tag area A   7 x u32 (koma +0x168)
//! +0x2c tag area B   7 x u32 (koma +0x170)
//! +0x4c 280 bytes    copy of koma +0x42 (opaque)
//! +0x164 u16, +0x168 u32, +0x16c u32, +0x170 u32 (1/2/3 from koma +0xc)
//! b10e: +0x174..+0x17c three u32, **+0x180 u32 film-end flag** (koma +0xe), +0x184 u16
//! b115: +0x174 tag area C (koma +0x174), +0x190 tag area D (koma +0x178), **+0x1ac u32 film-end flag**
//!       (koma +0xe), +0x1b0 u16
//! ```
//! Film-end flag [CODE fw Gsgb_SendSpInd_PRESCAN_COMPLETION 0x71d6c / Gsgb_SendSpInd_FIRST_PRESCAN_COMPLETION
//! 0x726b0: `lhz r0,0xe(koma)` -> payload +0x180 / +0x1ac]. The prescan state machines treat koma+0xe == 1
//! as "end of film" and then answer the prescan request (0x710c / 0x7112) with status 0 instead of
//! advancing to the next frame (`m0_4e16s1p`, `m0_4e8s1p`, `m0_5e7s1p`, `m0_5e18s1p`) [CODE].
//! Tag area = `{tag, blk+0xc, blk+4, blk+8, hdr+0x68, hdr+0x64, hdr+0x60}` where `blk` is the CMM block
//! descriptor. `blk+4` is the **block size** that the DTM read handler checks the request against
//! [CODE fw GDTM_DataReadReqFunc 0x49a38]; `blk+0xc` is very probably the block count (the per-block
//! addresses follow it at blk+0x10+4*i) [ESTIMATE]. A zero tag means "no block".
//! Which area holds the visible image (A?) and what C/D hold is [ESTIMATE]/UNKNOWN.
//! Image geometry (x, y, dummy columns, planes) is **not** in the tag area; the firmware image header
//! has it at +8/+0xc but that header is not sent here [CODE Gsgb_GetGazoArea]. UNKNOWN on the host side.

use crate::ec;

fn be16(p: &[u8], o: usize) -> Option<u16> { p.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])) }
fn be32(p: &[u8], o: usize) -> Option<u32> { p.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TagArea { pub tag: u32, pub nblocks: u32, pub size: u32, pub w3: u32, pub h68: u32, pub h64: u32, pub h60: u32 }
impl TagArea {
    pub fn decode(p: &[u8], o: usize) -> Option<Self> {
        Some(Self { tag: be32(p, o)?, nblocks: be32(p, o + 4)?, size: be32(p, o + 8)?, w3: be32(p, o + 12)?, h68: be32(p, o + 16)?, h64: be32(p, o + 20)?, h60: be32(p, o + 24)? })
    }
    pub fn present(&self) -> bool { self.tag != 0 && self.size != 0 }
    /// Sanity limits before asking the scanner for it: at most 16 blocks of at most 256 MiB.
    pub fn plausible(&self) -> bool { self.present() && self.size <= 256 << 20 && self.nblocks.max(1) <= 16 }
    /// Signed hardware LED exposure offset `[R, G, B]` in `0.001 D` from `hdr+0x60 / +0x64 / +0x68`
    /// (`ScanMain!DENSITY_ConvertLut` `dwCoeff` in `0xb10e`/`0xb115`/`0x710f`, and fine-scan readback
    /// in `0x7110`). Returns `None` when unpopulated (all zero) or outside sane `-500..=3500` bounds.
    pub fn exposure_offset_rgb(&self) -> Option<[i32; 3]> {
        let rgb = [self.h60 as i32, self.h64 as i32, self.h68 as i32];
        if rgb == [0, 0, 0] {
            return None;
        }
        if rgb.iter().all(|&v| (-500..=3500).contains(&v)) {
            Some(rgb)
        } else {
            None
        }
    }
    pub fn describe(&self) -> String {
        if !self.present() { return format!("empty (tag {:#x}, size {})", self.tag, self.size); }
        format!("tag {:#010x}, size {} bytes (blk+4) [CODE], blocks {} (blk+0xc) [ESTIMATE], w3 {:#x}, hdr60/64/68 {:#x}/{:#x}/{:#x}",
            self.tag, self.size, self.nblocks, self.w3, self.h60, self.h64, self.h68)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion { pub ec: u16, pub status: u32, pub w08: u32, pub frame: i32, pub areas: Vec<(&'static str, TagArea)>, pub mode_170: u32,
    /// koma +0xe as sent at +0x180 (0xb10e) / +0x1ac (0xb115); 1 = end of film [CODE]. None if the payload is short.
    pub film_end: Option<u32>,
    /// DX edge code at +0x164 (u16 BE) for 0xb10e/0xb115 (0x8000 valid bit + code); None for 0x710f or short payloads.
    pub dx_code: Option<u16>,
    /// Carrier skipped-frame count (`Pas`) at +0x168 (u32 BE) for 0xb10e/0xb115; None for 0x710f or short payloads.
    pub pass_count: Option<u32>,
    /// Carrier `DensInfo` at +0x16c (u32 BE) for 0xb10e/0xb115 (0=normal, 2=dense, 3=overexposed/fogged); None for 0x710f or short payloads.
    pub dens_info: Option<u32>,
    /// Exact physical carrier strip position (`FrmPos`, stepper pulses) at +0x184 (0xb10e) / +0x1b0 (0xb115); None for 0x710f or short payloads.
    pub frm_pos: Option<u16>,
}

impl Completion {
    pub fn decode(ec_: u16, p: &[u8]) -> Option<Self> {
        let offs: &[(&'static str, usize)] = match ec_ {
            ec::IND_PRESCAN_COMPLETION => &[("A", 0x10), ("B", 0x2c)],
            ec::IND_FIRST_PRESCAN_COMPLETION => &[("A", 0x10), ("B", 0x2c), ("C", 0x174), ("D", 0x190)],
            // REPRESCAN_EXECUTION_RES (0x710f, 0x16c bytes): identical TagArea A (+0x10) & B (+0x2c) layout
            // [CODE ScanMain CScnEvsPINm::Event_S942_R313 0x42af18..0x42b108].
            e if e == (ec::REPRESCAN_EXECUTION | 0x4000) => &[("A", 0x10), ("B", 0x2c)],
            _ => return None,
        };
        let mut areas = vec![];
        for (n, o) in offs { areas.push((*n, TagArea::decode(p, *o).unwrap_or_default())); }
        let is_ind = matches!(ec_, ec::IND_PRESCAN_COMPLETION | ec::IND_FIRST_PRESCAN_COMPLETION);
        let dx_code = if is_ind { be16(p, 0x164) } else { None };
        let pass_count = if is_ind { be32(p, 0x168) } else { None };
        let dens_info = if is_ind { be32(p, 0x16c) } else { None };
        let (film_end, frm_pos) = match ec_ {
            ec::IND_PRESCAN_COMPLETION => (be32(p, 0x180), be16(p, 0x184)),
            ec::IND_FIRST_PRESCAN_COMPLETION => (be32(p, 0x1ac), be16(p, 0x1b0)),
            _ => (None, None),
        };
        Some(Self { ec: ec_, status: be32(p, 4)?, w08: be32(p, 8)?, frame: be32(p, 0xc)? as i32, areas, mode_170: be32(p, 0x170).unwrap_or(0),
            film_end, dx_code, pass_count, dens_info, frm_pos })
    }
    /// This frame is the last one on the film (film-end flag 1) [CODE].
    pub fn is_film_end(&self) -> bool { self.film_end == Some(1) }
    /// The block to pull as the prescan image: area A if present, else the first present area [ESTIMATE].
    pub fn image_area(&self) -> Option<TagArea> { self.areas.iter().map(|a| a.1).find(|a| a.plausible()) }
    /// Signed hardware prescan LED exposure offset `[R, G, B]` in `0.001 D` from the image TagArea
    /// (`0xb10e` / `0xb115` / `0x710f` Area A `h60/h64/h68`) [CODE ScanMain `DENSITY_ConvertLut` 0x45ddc0].
    pub fn prescan_exposure_rgb(&self) -> Option<[i32; 3]> {
        self.image_area().and_then(|a| a.exposure_offset_rgb())
    }
    pub fn describe(&self) -> String {
        let mut s = format!("{} status {} ({}), frame {}, w08 {:#x}, +0x170 = {}, film-end flag {}", ec::name(self.ec), self.status,
            if self.status == 0 { "OK" } else { "a firmware memory-block lookup failed" }, self.frame, self.w08, self.mode_170,
            self.film_end.map(|f| format!("{f}{}", if f == 1 { " = END OF FILM" } else { "" })).unwrap_or_else(|| "?".into()));
        if let Some(pos) = self.frm_pos { s += &format!(", pos {pos}"); }
        if let Some(pas) = self.pass_count { s += &format!(", pas {pas}"); }
        if let Some(dx) = self.dx_code { s += &format!(", dx {dx:#06x}"); }
        if let Some(dens) = self.dens_info { s += &format!(", dens {dens}"); }
        for (n, a) in &self.areas { s += &format!("; area {n}: {}", a.describe()); }
        s
    }
}

/// Decoded `FINESCAN_EXECUTION_RES` (0x7110, 76 bytes = `0x4c`) [CODE ScanMain `CScnEvsPISend::Event_S963_R314` 0x433880].
///
/// Layout (big-endian on wire, 19 x u32 = 76 bytes):
/// ```text
/// +0x00 u16 src (0x3201) +0x02 u16 dst (0x3101)
/// +0x04 u32 status       0 = OK
/// +0x08 u32 w08
/// +0x0c u32 frame        frame number
/// +0x10 TagArea A (28 B) "Rectify" / PreFineCorrectImage ((ccd_w/8) x (ccd_h/4) x 6 u16le RGB, 1 block)
/// +0x2c TagArea B (28 B) "Image" (4-plane 3x10-bit packed fine-scan image, nblocks = 1/2/4/8 shots)
/// +0x48 u32 w48
/// ```
/// Both CMM tag areas must be pulled and released via DTM (`flag = 2`) so firmware CMM buffers do not leak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FineScanReply {
    pub status: u32,
    pub w08: u32,
    pub frame: i32,
    pub rectify: TagArea,
    pub image: TagArea,
    pub w48: u32,
}

impl FineScanReply {
    pub const LEN: usize = 0x4c;

    pub fn decode(p: &[u8]) -> Option<Self> {
        if p.len() < Self::LEN { return None; }
        Some(Self {
            status: be32(p, 4)?,
            w08: be32(p, 8)?,
            frame: be32(p, 0x0c)? as i32,
            rectify: TagArea::decode(p, 0x10)?,
            image: TagArea::decode(p, 0x2c)?,
            w48: be32(p, 0x48)?,
        })
    }

    /// True when the reply carries a real-hardware Image TagArea B at `+0x2c` (vs legacy mock `geom` offsets).
    pub fn has_tag_areas(&self) -> bool { self.image.plausible() }

    /// Hardware LED exposure readback `[R, G, B]` echoed in `0x7110` (`+0x28, +0x24, +0x20` = `Lightexp - 97`)
    /// [DATA vmware_recovery.log]. Note wire order in TagArea is B, G, R (`h68, h64, h60`).
    pub fn exposure_readback_rgb(&self) -> [i32; 3] {
        [self.image.h60 as i32, self.image.h64 as i32, self.image.h68 as i32]
    }

    pub fn describe(&self) -> String {
        let exp = self.exposure_readback_rgb();
        format!(
            "FINESCAN_EXECUTION_RES 0x7110 status {} ({}), frame {}, exp_rgb [{}, {}, {}], w08 {:#x}, w48 {:#x}; area A (Rectify): {}; area B (Image): {}",
            self.status,
            if self.status == 0 { "OK" } else { "error" },
            self.frame,
            exp[0], exp[1], exp[2],
            self.w08,
            self.w48,
            self.rectify.describe(),
            self.image.describe()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_tag_areas() {
        let mut p = vec![0u8; 0x1b4];
        p[0..4].copy_from_slice(&[0x32, 0x01, 0x31, 0x01]);
        p[0xc..0x10].copy_from_slice(&1u32.to_be_bytes());
        p[0x10..0x14].copy_from_slice(&0x0200_0005u32.to_be_bytes());
        p[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
        p[0x18..0x1c].copy_from_slice(&123_456u32.to_be_bytes());
        let c = Completion::decode(ec::IND_FIRST_PRESCAN_COMPLETION, &p).unwrap();
        assert_eq!(c.areas.len(), 4);
        assert_eq!(c.image_area().unwrap().size, 123_456);
        assert_eq!(c.frame, 1);
        assert!(c.describe().contains("area A: tag 0x02000005"));
        assert!(Completion::decode(ec::IND_PRESCAN_COMPLETION, &p[..0x188]).unwrap().areas.len() == 2);
        p[0x18..0x1c].copy_from_slice(&0u32.to_be_bytes());
        assert!(Completion::decode(ec::IND_FIRST_PRESCAN_COMPLETION, &p).unwrap().image_area().is_none());
    }
}

#[cfg(test)]
mod film_end_tests {
    use super::*;
    #[test]
    fn film_end_flag_offsets() {
        let mut p = vec![0u8; 0x1b4];
        p[0x1ac..0x1b0].copy_from_slice(&1u32.to_be_bytes());
        let c = Completion::decode(ec::IND_FIRST_PRESCAN_COMPLETION, &p).unwrap();
        assert!(c.is_film_end());
        assert!(c.describe().contains("END OF FILM"));
        let mut q = vec![0u8; 0x188];
        q[0x180..0x184].copy_from_slice(&1u32.to_be_bytes());
        assert!(Completion::decode(ec::IND_PRESCAN_COMPLETION, &q).unwrap().is_film_end());
        q[0x180..0x184].copy_from_slice(&0u32.to_be_bytes());
        assert!(!Completion::decode(ec::IND_PRESCAN_COMPLETION, &q).unwrap().is_film_end());
        // truncated 0xb10e without the flag
        assert_eq!(Completion::decode(ec::IND_PRESCAN_COMPLETION, &q[..0x180]).unwrap().film_end, None);
    }

    #[test]
    fn carrier_metadata_fields() {
        let mut p = vec![0u8; 0x188];
        p[0x164..0x166].copy_from_slice(&0x8044u16.to_be_bytes());
        p[0x168..0x16c].copy_from_slice(&1u32.to_be_bytes());
        p[0x16c..0x170].copy_from_slice(&3u32.to_be_bytes());
        p[0x184..0x186].copy_from_slice(&5394u16.to_be_bytes());
        let c = Completion::decode(ec::IND_PRESCAN_COMPLETION, &p).unwrap();
        assert_eq!(c.dx_code, Some(0x8044));
        assert_eq!(c.pass_count, Some(1));
        assert_eq!(c.dens_info, Some(3));
        assert_eq!(c.frm_pos, Some(5394));
        assert!(c.describe().contains("pos 5394"));
        assert!(c.describe().contains("pas 1"));
        assert!(c.describe().contains("dx 0x8044"));
        assert!(c.describe().contains("dens 3"));

        // 0xb115 FIRST_PRESCAN_COMPLETION places frm_pos at +0x1b0
        let mut q = vec![0u8; 0x1b4];
        q[0x164..0x166].copy_from_slice(&0x801au16.to_be_bytes());
        q[0x168..0x16c].copy_from_slice(&2u32.to_be_bytes());
        q[0x16c..0x170].copy_from_slice(&2u32.to_be_bytes());
        q[0x1b0..0x1b2].copy_from_slice(&2990u16.to_be_bytes());
        let c2 = Completion::decode(ec::IND_FIRST_PRESCAN_COMPLETION, &q).unwrap();
        assert_eq!(c2.dx_code, Some(0x801a));
        assert_eq!(c2.pass_count, Some(2));
        assert_eq!(c2.dens_info, Some(2));
        assert_eq!(c2.frm_pos, Some(2990));

        // truncated before +0x164 yields None safely
        let ct = Completion::decode(ec::IND_PRESCAN_COMPLETION, &p[..0x164]).unwrap();
        assert_eq!((ct.dx_code, ct.pass_count, ct.dens_info, ct.frm_pos), (None, None, None, None));

        // 0x710f REPRESCAN_EXECUTION_RES never carries these fields
        let r = Completion::decode(ec::REPRESCAN_EXECUTION | 0x4000, &p[..0x16c]).unwrap();
        assert_eq!((r.dx_code, r.pass_count, r.dens_info, r.frm_pos), (None, None, None, None));
    }

    #[test]
    fn prescan_exposure_offset_rgb_decodes_signed_area_a() {
        let make_0xb10e = |r: i32, g: i32, b: i32| {
            let mut p = vec![0u8; 0x188];
            p[0x10..0x14].copy_from_slice(&0x0200_0001u32.to_be_bytes());
            p[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
            p[0x18..0x1c].copy_from_slice(&555_264u32.to_be_bytes());
            p[0x20..0x24].copy_from_slice(&(b as u32).to_be_bytes()); // h68 = B
            p[0x24..0x28].copy_from_slice(&(g as u32).to_be_bytes()); // h64 = G
            p[0x28..0x2c].copy_from_slice(&(r as u32).to_be_bytes()); // h60 = R
            p
        };
        // Real C-41 roll: R=-3, G=+298, B=+496 (0.001 D)
        let c41 = Completion::decode(ec::IND_PRESCAN_COMPLETION, &make_0xb10e(-3, 298, 496)).unwrap();
        assert_eq!(c41.prescan_exposure_rgb(), Some([-3, 298, 496]));

        // Real B&W/Slide roll: negative offsets
        let bw = Completion::decode(ec::IND_PRESCAN_COMPLETION, &make_0xb10e(-98, -101, -101)).unwrap();
        assert_eq!(bw.prescan_exposure_rgb(), Some([-98, -101, -101]));

        // 0x710f REPRESCAN_EXECUTION_RES uses the exact same Area A layout
        let rp_buf = make_0xb10e(1, 296, 495);
        let rp = Completion::decode(ec::REPRESCAN_EXECUTION | 0x4000, &rp_buf[..0x16c]).unwrap();
        assert_eq!(rp.prescan_exposure_rgb(), Some([1, 296, 495]));

        // Unpopulated (mock) all-zero -> None
        let zero = Completion::decode(ec::IND_PRESCAN_COMPLETION, &make_0xb10e(0, 0, 0)).unwrap();
        assert_eq!(zero.prescan_exposure_rgb(), None);

        // Out-of-range garbage -> None
        let bad = Completion::decode(ec::IND_PRESCAN_COMPLETION, &make_0xb10e(0x1234_5678, 298, 496)).unwrap();
        assert_eq!(bad.prescan_exposure_rgb(), None);
    }
}
