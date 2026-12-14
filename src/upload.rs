//! Scanner-initiated file UPLOAD (0x3128 request, 0x7128 reply) and the DTM block read behind it.
//!
//! What the 0.2.3 hardware run showed [DATA]: after INITIALIZE (0x3102) the scanner sends a *request*
//! `0x3128 UPLOAD 3201->3101` for `Luke_U_idfile.bin` (7112 bytes). The host never answered, the
//! firmware's 15 s timer expired and INITIALIZE finished with status 1.
//!
//! Contract [CODE]:
//! * request payload (0x3c bytes), fw `Gsgb_SendSpReq_UPLOAD` 0x770e8:
//!   `u16 src(0x3201) u16 dst(0x3101) char[32] filename u32 tag u32 size u32 size2 u32 count u32 0 u32 0`.
//!   The four words after the file name are the firmware CMM block descriptor (`GCMM_MemGet`); observed
//!   `0x01000001, 0x1bc8, 0x1bc8, 1`. The data itself is **not** in the message: the host fetches it with
//!   a DTM read of that tag (ScanMain `FUN_0044d770` asks Ez2DtmApp, which sends the type-4 control message
//!   on lch 1, reads the block from lch 2 and releases it with type 6, see `dtm.rs`).
//! * reply payload (0x2c bytes), ScanMain `FUN_0044dd90`: `u16 0x3101 u16 0x3201 u32 status char[32]
//!   filename u32 tag`; status 0 = file received and stored. The firmware compares 17 file-name bytes and
//!   returns the status to its state machine (`Gsgb_RecvSpRes_UPLOAD`).
//!
//! ScanMain stores the file under its "LoadFilePath"; here it is saved into the log directory.
//! **The file is unit-specific data: never commit it.**
use crate::capture::hex;
use std::path::{Path, PathBuf};

pub const REQ_LEN: usize = 0x3c;
pub const RES_LEN: usize = 0x2c;
/// The firmware's own copy of the ID file is 0x1bc8 bytes (`DAT_0031bfe4`). [CODE]
pub const IDFILE_LEN: u32 = 0x1bc8;

fn u16_at(p: &[u8], o: usize) -> Option<u16> { p.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])) }
fn u32_at(p: &[u8], o: usize) -> Option<u32> { p.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadReq {
    pub src: u16, pub dst: u16,
    pub filename: String,
    /// CMM block word 0 (observed 0x01000001); used as the DTM read tag [CODE ScanMain FUN_0044d770].
    pub tag: u32,
    /// Block size in bytes (observed 0x1bc8), word 1.
    pub size: u32,
    /// Word 2 (observed equal to `size`).
    pub size2: u32,
    /// Word 3 (observed 1): number of blocks [CODE: ScanMain passes it as the block count].
    pub count: u32,
    pub tail: [u32; 2],
    raw_name: [u8; 32],
}

impl UploadReq {
    pub fn decode(p: &[u8]) -> Option<Self> {
        if p.len() < REQ_LEN { return None; }
        let mut raw_name = [0u8; 32];
        raw_name.copy_from_slice(&p[4..36]);
        let e = raw_name.iter().position(|&c| c == 0).unwrap_or(32);
        Some(Self {
            src: u16_at(p, 0)?, dst: u16_at(p, 2)?,
            filename: String::from_utf8_lossy(&raw_name[..e]).to_string(),
            tag: u32_at(p, 0x24)?, size: u32_at(p, 0x28)?, size2: u32_at(p, 0x2c)?, count: u32_at(p, 0x30)?,
            tail: [u32_at(p, 0x34)?, u32_at(p, 0x38)?], raw_name,
        })
    }
    pub fn describe(&self) -> String {
        format!("UPLOAD request {:04x}->{:04x}: scanner wants the host to fetch file '{}' (tag {:#010x}, block size {:#x} = {} bytes, size2 {:#x}, block count {}, tail words {:x?}) and acknowledge with 0x7128",
            self.src, self.dst, self.filename, self.tag, self.size, self.size, self.size2, self.count, self.tail)
    }
    /// The 0x7128 reply payload. `status` 0 = received and stored, 1 = error. [CODE ScanMain FUN_0044dd90]
    /// The file name is echoed byte for byte (32 bytes), the last word is the tag.
    pub fn reply(&self, status: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity(RES_LEN);
        v.extend_from_slice(&self.dst.to_be_bytes()); // 0x3101 = us
        v.extend_from_slice(&self.src.to_be_bytes()); // 0x3201 = gmb_main
        v.extend_from_slice(&status.to_be_bytes());
        v.extend_from_slice(&self.raw_name);
        v.extend_from_slice(&self.tag.to_be_bytes());
        v
    }
}

/// Decode of a 0x7128 reply (ours) for logs and tests.
pub fn describe_reply(p: &[u8]) -> Option<String> {
    if p.len() < RES_LEN { return None; }
    let e = p[8..40].iter().position(|&c| c == 0).unwrap_or(32);
    let st = u32_at(p, 4)?;
    Some(format!("UPLOAD reply {:04x}->{:04x}: status {} ({}), file '{}', tag {:#010x}",
        u16_at(p, 0)?, u16_at(p, 2)?, st, if st == 0 { "received and stored" } else { "error" },
        String::from_utf8_lossy(&p[8..8 + e]), u32_at(p, 0x28)?))
}

/// Keep a scanner-supplied name safe as a local file name (never a path).
pub fn safe_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c } else { '_' }).collect();
    let s = s.trim_start_matches('.').to_string();
    if s.is_empty() { "unnamed.bin".into() } else { s }
}

pub fn crc32(b: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &x in b { c ^= x as u32; for _ in 0..8 { c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 }; } }
    !c
}

/// `offset: 16 hex bytes  |ascii|` lines.
pub fn hexdump(b: &[u8]) -> Vec<String> {
    b.chunks(16).enumerate().map(|(i, c)| {
        let a: String = c.iter().map(|&x| if (0x20..0x7f).contains(&x) { x as char } else { '.' }).collect();
        format!("{:04x}: {:<47}  |{a}|", i * 16, hex(c))
    }).collect()
}

/// Save `<dir>/upload-<name>`; returns the path. Never overwrites silently: an existing file gets a
/// numeric suffix so earlier runs stay available.
pub fn save(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let base = format!("upload-{}", safe_name(name));
    let mut p = dir.join(&base);
    let mut n = 1;
    while p.exists() { p = dir.join(format!("{base}.{n}")); n += 1; }
    std::fs::write(&p, bytes)?;
    Ok(p)
}

/// Summary of an ID-file-shaped blob. ScanMain's `CScnCnFileCtrlBoard` (FUN_00461f50 / FUN_00462350)
/// requires exactly 0x1bc8 bytes and byte-swaps fields at the offsets below from big-endian [CODE].
/// Field meanings: `idfile.rs` / docs/UNIT_IDFILE.md.
pub fn idfile_summary(b: &[u8]) -> Vec<String> {
    let mut out = vec![];
    let nz = b.iter().filter(|&&c| c != 0).count();
    out.push(format!("size {} bytes (ScanMain requires {} = {:#x}: {}), {} non-zero bytes, crc32 {:08x}",
        b.len(), IDFILE_LEN, IDFILE_LEN, if b.len() as u32 == IDFILE_LEN { "OK" } else { "MISMATCH" }, nz, crc32(b)));
    if b.len() >= 0x38 {
        let u32s: Vec<String> = [0usize, 0x14].iter().filter_map(|&o| u32_at(b, o).map(|v| format!("u32@{o:#x}={v:#x}"))).collect();
        let u16s: Vec<String> = [0x04usize, 0x18, 0x1c, 0x20, 0x24, 0x26, 0x28, 0x2a, 0x2c, 0x2e, 0x30, 0x32, 0x34].iter()
            .filter_map(|&o| u16_at(b, o).map(|v| format!("u16@{o:#x}={v:#x}"))).collect();
        out.push(format!("header fields (big-endian, as ScanMain byte-swaps them; meaning UNKNOWN): {}; {}", u32s.join(" "), u16s.join(" ")));
    }
    if b.len() >= 0x38 + 800 {
        let used = b[0x38..0x38 + 800].chunks(8).filter(|c| c.iter().any(|&x| x != 0)).count();
        out.push(format!("table of 100 x 8-byte records at 0x38 (ScanMain swaps u16 words 0 and 3 of each): {used} non-empty"));
    }
    if let Ok(f) = crate::idfile::IdFile::decode(b) {
        out.push(format!("decoded (docs/UNIT_IDFILE.md): serial {}, ShipDate {}, SetDate {}, StartDate {}, OptMag {}, LedCur R/G/B/IR {:?}, ScanOpeTime {:?}, error-log entries {}, Nega profile {}, Posi profile {}",
            f.serial, f.ship_date.show(), f.set_date.show(), f.start_date.show(), f.opt_mag, &f.led_cur[..4], f.scan_ope_time, f.error_log.len(),
            if f.nega.is_some() { "OK" } else { "unparseable" }, if f.posi.is_some() { "OK" } else { "unparseable" }));
        out.push("full decode: sp500-probe idfile <saved file>".into());
    }
    out
}

/// Kind of file the scanner asks the host to fetch with 0x3128.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadKind {
    /// `Luke_U_idfile.bin` (7112 bytes): the unit ID file.
    IdFile,
    /// `Cy<A|M><ver8hex><kind>.dat`: carrier data files, named by `Cy_Cmn_GetFileName`
    /// ("%s%08x%s.dat", prefix "CyA" / "CyM", kind Run / Pro / Err / LngEcd / LngJam / Aj) [CODE fw 0x69978].
    /// The 0.2.8 hardware run uploaded `...Aj.dat` (388 = 0x184 bytes) and `...Err.dat`
    /// (2272 = 0x8e0 bytes, the size Cy_Cmn_FilIniFilData gives an Err file) during INITIALIZE [DATA].
    CarrierData { prefix: String, kind: String },
    Other,
}

pub fn upload_kind(name: &str) -> UploadKind {
    if name.eq_ignore_ascii_case("Luke_U_idfile.bin") { return UploadKind::IdFile; }
    let stem = name.strip_suffix(".dat").or_else(|| name.strip_suffix(".DAT"));
    if let Some(stem) = stem {
        for p in ["CyA", "CyM"] {
            if let Some(rest) = stem.strip_prefix(p) {
                if rest.len() > 8 && rest[..8].chars().all(|c| c.is_ascii_hexdigit()) {
                    return UploadKind::CarrierData { prefix: p.into(), kind: rest[8..].into() };
                }
            }
        }
    }
    UploadKind::Other
}

fn carrier_kind_text(k: &str) -> &'static str {
    match k {
        "Aj" => "carrier adjustment data [ESTIMATE from the name 'Aj']",
        "Err" => "carrier error log / counters [ESTIMATE from the name 'Err']",
        "Run" => "carrier run data [ESTIMATE from the name 'Run']",
        _ => "role UNKNOWN",
    }
}

/// Summary of an uploaded file, chosen by file name: the ID-file checks (7112 bytes, ID-file header
/// layout) only apply to `Luke_U_idfile.bin`. Before 0.2.9 every upload was summarised as an ID file,
/// so the carrier files of the 0.2.8 run were logged as "MISMATCH" / "DIFFERENT" although they were
/// complete and acknowledged with status 0 [DATA].
pub fn file_summary(name: &str, b: &[u8]) -> Vec<String> {
    match upload_kind(name) {
        UploadKind::IdFile => idfile_summary(b),
        UploadKind::CarrierData { prefix, kind } => {
            let mut out = vec![];
            let nz = b.iter().filter(|&&c| c != 0).count();
            out.push(format!("carrier data file '{}' ({}, {}): size {} bytes (announced by the scanner; not the ID file), {} non-zero bytes, crc32 {:08x}",
                name, prefix, carrier_kind_text(&kind), b.len(), nz, crc32(b)));
            if b.len() >= 8 {
                let size = u32_at(b, 0).unwrap_or(0);
                let hdr = u16_at(b, 4).unwrap_or(0);
                let fkind = u16_at(b, 6).unwrap_or(0);
                let label: String = b[8..b.len().min(16)].iter().take_while(|&&c| c != 0).map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '?' }).collect();
                out.push(format!("carrier file header [CODE fw Cy_Cmn_FilIniFilData: +0 u32 size, +4 u16 0x20, +6 u16 file kind]: size {size:#x} ({}), header size {hdr:#x}, kind {fkind:#06x}, label '{label}'",
                    if size as usize == b.len() { "= file size" } else { "differs from file size" }));
            }
            out
        }
        UploadKind::Other => {
            let nz = b.iter().filter(|&&c| c != 0).count();
            vec![format!("file '{}': size {} bytes (unknown file type; not the ID file), {} non-zero bytes, crc32 {:08x}", name, b.len(), nz, crc32(b))]
        }
    }
}

/// Whether the PWRON id-bytes cross-check applies (only the ID file starts with those bytes).
pub fn is_idfile_name(name: &str) -> bool { upload_kind(name) == UploadKind::IdFile }

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Vec<u8> {
        let mut p = vec![0x32, 0x01, 0x31, 0x01];
        let mut n = b"Luke_U_idfile.bin".to_vec(); n.resize(32, 0); p.extend(n);
        for w in [0x0100_0001u32, 0x1bc8, 0x1bc8, 1, 0, 0] { p.extend(w.to_be_bytes()); }
        p
    }
    #[test]
    fn decode_and_reply() {
        let r = UploadReq::decode(&sample()).unwrap();
        assert_eq!((r.src, r.dst, r.tag, r.size, r.size2, r.count), (0x3201, 0x3101, 0x0100_0001, 0x1bc8, 0x1bc8, 1));
        assert_eq!(r.filename, "Luke_U_idfile.bin");
        let p = r.reply(0);
        assert_eq!(p.len(), RES_LEN);
        assert_eq!(&p[..8], &[0x31, 0x01, 0x32, 0x01, 0, 0, 0, 0]);
        assert_eq!(&p[8..25], b"Luke_U_idfile.bin");
        assert_eq!(&p[0x28..], &[1, 0, 0, 1]);
        assert!(describe_reply(&p).unwrap().contains("received and stored"));
    }
    #[test]
    fn names_are_sanitised() {
        assert_eq!(safe_name("../../evil name.bin"), "_.._evil_name.bin");
        assert!(!safe_name("a/b\\c").contains('/'));
        assert_eq!(safe_name(""), "unnamed.bin");
    }
}
