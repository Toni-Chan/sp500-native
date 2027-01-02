//! Clean-room decoders for SP500 135 film DX barcode (`0xb11e IND_FILM_135`) and per-frame
//! edge Frame Number Barcode (`Fns`, `0xb10e` / `0xb115` `+0x164`).
//!
//! Bit layouts verified against Fujifilm Frontier S2 `BackPrnt.dll` (`0x100062e0`, `0x10007370`,
//! `0x100073a0`, `0x100063b0`, `0x10006950`, `0x100070a0`, `0x100071a0`, `0x1000ccf0`) and real
//! SP500 hardware captures (`docs/DX_AND_FILM_CHANNELS.md`).
//!
//! `FUJI_LF_PRODUCT_GROUP_CODES` contains the ISO 1007 DX Part 1 product-group IDs listed in
//! Frontier S2's `JF-FPC-FujiLF.csv` (protocol interoperability facts; no proprietary LUTs).

use crate::render::FilmChannel;

/// Fujifilm ISO 1007 DX Part 1 product-group codes from Frontier S2 `JF-FPC-FujiLF.csv`.
pub const FUJI_LF_PRODUCT_GROUP_CODES: &[u8] = &[8, 10, 12, 32, 33, 34, 35, 36, 37, 38, 39, 42];

/// True when `product_group` (DX Part 1, 7-bit) belongs to Fujifilm.
pub fn is_fuji_dx(product_group: u8) -> bool {
    FUJI_LF_PRODUCT_GROUP_CODES.contains(&product_group)
}

/// Bit-reverse the lowest `bits` bits of `val`.
fn rev_bits(val: u16, bits: u32) -> u8 {
    let mut out = 0u8;
    for i in 0..bits {
        out = (out << 1) | (((val >> i) & 1) as u8);
    }
    out
}

/// Decoded roll-level 135 DX edge-barcode identity from `0xb11e` (`IND_FILM_135`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DxFilm135 {
    pub raw_w0: u16,
    pub raw_w1: u16,
    pub product_group: u8,
    pub specified_film: u8,
    pub code: String,
    pub brand: Option<String>,
    pub film_name: Option<String>,
    pub is_fuji: bool,
    pub suggested_channel: FilmChannel,
}

impl DxFilm135 {
    /// Decode `(w0, w1)` from an `0xb11e` (`IND_FILM_135`) indication using the exact
    /// `BackPrnt.dll` validity check and bit-reversal algorithm:
    /// - Valid iff `(w0 & 0x8000) != 0 && (w0 & 0x0fff) != 0 && w0 != 0xffff`.
    /// - `product_group` (DX Part 1, 7-bit `0..=127`) = `rev7(w0 & 0x007f)`.
    /// - Bit 7 (`0x0080`) = ISO 1007 edge separator bit.
    /// - `specified_film` (DX Part 2, 4-bit `0..=15`) = `rev4((w0 >> 8) & 0x000f)`.
    pub fn decode_words(w0: u16, w1: u16) -> Option<Self> {
        if (w0 & 0x8000) == 0 || (w0 & 0x0fff) == 0 || w0 == 0xffff {
            return None;
        }
        let product_group = rev_bits(w0 & 0x007f, 7);
        let specified_film = rev_bits((w0 >> 8) & 0x000f, 4);
        let code = format!("{product_group}-{specified_film}");
        let is_fuji = is_fuji_dx(product_group);
        let (brand, film_name, suggested_channel) = match lookup_dx(product_group, specified_film) {
            Some((b, name, ch)) => (Some(b.to_string()), Some(name.to_string()), ch),
            None if is_fuji => (Some("Fujifilm".to_string()), None, FilmChannel::Fuji),
            None => (None, None, FilmChannel::Standard),
        };
        Some(Self {
            raw_w0: w0,
            raw_w1: w1,
            product_group,
            specified_film,
            code,
            brand,
            film_name,
            is_fuji,
            suggested_channel,
        })
    }

    /// Decode an 8-byte `0xb11e` (`IND_FILM_135`) wire payload (`+0x04 w0 BE`, `+0x06 w1 BE`).
    pub fn decode_payload(p: &[u8]) -> Option<Self> {
        if p.len() < 8 {
            return None;
        }
        let w0 = u16::from_be_bytes([p[4], p[5]]);
        let w1 = u16::from_be_bytes([p[6], p[7]]);
        Self::decode_words(w0, w1)
    }

    /// Human-readable stock name when known (e.g. `"Kodak UltraMax 400"`), else `"DX 95-7"`.
    pub fn display_name(&self) -> String {
        match (&self.brand, &self.film_name) {
            (Some(b), Some(n)) => format!("{b} {n}"),
            (_, Some(n)) => n.clone(),
            (Some(b), None) => format!("{b} DX {}", self.code),
            (None, None) => format!("DX {}", self.code),
        }
    }

    /// Compact badge label for UI display (e.g. `"DX 95-7 · Kodak UltraMax 400"` or `"DX 95-7"`).
    pub fn badge_text(&self) -> String {
        match (&self.brand, &self.film_name) {
            (Some(_), Some(_)) | (None, Some(_)) => {
                format!("DX {} · {}", self.code, self.display_name())
            }
            (Some(b), None) => format!("DX {} · {b}", self.code),
            (None, None) => format!("DX {}", self.code),
        }
    }
}

/// Clean-room ISO 1007 135 DX film stock lookup table (DX Part 1 product group, DX Part 2 variant).
/// Returns `(brand, film_name, suggested_channel)`.
pub fn lookup_dx(product_group: u8, specified_film: u8) -> Option<(&'static str, &'static str, FilmChannel)> {
    Some(match (product_group, specified_film) {
        // Kodak color negative (verified 95-7 from real SP500 capture vmware.log #177)
        (95, 7) => ("Kodak", "UltraMax 400", FilmChannel::Kodak),
        (95, 4) => ("Kodak", "Gold 200", FilmChannel::Kodak),
        (95, 5) => ("Kodak", "Gold 200 (GB)", FilmChannel::Kodak),
        (95, 6) => ("Kodak", "Gold 400", FilmChannel::Kodak),
        (95, 8) => ("Kodak", "ColorPlus 200", FilmChannel::Kodak),
        (95, 9) => ("Kodak", "Max 800", FilmChannel::Kodak),
        (94, 4) => ("Kodak", "ColorPlus 200", FilmChannel::Kodak),
        (94, 10) => ("Kodak", "Ektar 100", FilmChannel::Kodak),
        (94, 11) => ("Kodak", "Portra 160", FilmChannel::Kodak),
        (94, 12) => ("Kodak", "Portra 400", FilmChannel::Kodak),
        (94, 13) => ("Kodak", "Portra 800", FilmChannel::Kodak),
        (93, 2) => ("Kodak", "ProImage 100", FilmChannel::Kodak),
        (93, 10) => ("Kodak", "Ektar 100", FilmChannel::Kodak),
        (96, 1) => ("Kodak", "Portra 160", FilmChannel::Kodak),
        (96, 4) => ("Kodak", "Portra 400", FilmChannel::Kodak),
        (96, 8) => ("Kodak", "Portra 800", FilmChannel::Kodak),
        // Kodak B&W negative
        (11, 2) => ("Kodak", "T-Max 100", FilmChannel::Bw),
        (11, 4) => ("Kodak", "T-Max 400", FilmChannel::Bw),
        (11, 7) => ("Kodak", "T-Max P3200", FilmChannel::Bw),
        (16, 4) => ("Kodak", "Tri-X 400", FilmChannel::Bw),
        (16, 1) => ("Kodak", "Tri-X 400", FilmChannel::Bw),
        // Kodak slide
        (113, 1) => ("Kodak", "Ektachrome E100", FilmChannel::Slide),
        // Fujifilm color negative (product groups verified in JF-FPC-FujiLF.csv)
        (8, 2) => ("Fujifilm", "Fujicolor 200", FilmChannel::Fuji),
        (8, 4) => ("Fujifilm", "Superia X-TRA 400", FilmChannel::Fuji),
        (10, 4) => ("Fujifilm", "Fujicolor C200", FilmChannel::Fuji),
        (12, 2) => ("Fujifilm", "Fujicolor 100", FilmChannel::Fuji),
        (32, 2) => ("Fujifilm", "Fujicolor C200", FilmChannel::Fuji),
        (33, 4) => ("Fujifilm", "Superia X-TRA 400", FilmChannel::Fuji),
        (34, 4) => ("Fujifilm", "Superia Premium 400", FilmChannel::Fuji),
        (35, 4) => ("Fujifilm", "Pro 400H", FilmChannel::Fuji),
        (36, 4) => ("Fujifilm", "Superia Venus 800", FilmChannel::Fuji),
        (37, 2) => ("Fujifilm", "Natura 1600", FilmChannel::Fuji),
        (38, 1) => ("Fujifilm", "Provia 100F", FilmChannel::Slide),
        (38, 2) => ("Fujifilm", "Velvia 50", FilmChannel::Slide),
        (38, 3) => ("Fujifilm", "Velvia 100", FilmChannel::Slide),
        (39, 1) => ("Fujifilm", "Provia 400X", FilmChannel::Slide),
        (42, 1) => ("Fujifilm", "Neopan Acros 100 II", FilmChannel::Bw),
        // Ilford B&W / chromogenic
        (60, 2) => ("Ilford", "FP4 Plus 125", FilmChannel::Bw),
        (60, 4) => ("Ilford", "HP5 Plus 400", FilmChannel::Bw),
        (61, 1) => ("Ilford", "Delta 100", FilmChannel::Bw),
        (61, 4) => ("Ilford", "Delta 400", FilmChannel::Bw),
        (61, 7) => ("Ilford", "Delta 3200", FilmChannel::Bw),
        (62, 4) => ("Ilford", "XP2 Super 400", FilmChannel::Bw),
        // CineStill
        (100, 1) => ("CineStill", "50D", FilmChannel::Standard),
        (100, 4) => ("CineStill", "400D", FilmChannel::Standard),
        (100, 8) => ("CineStill", "800T", FilmChannel::Standard),
        // AgfaPhoto / Lomography / Fomapan
        (19, 2) => ("AgfaPhoto", "Vista 200", FilmChannel::Standard),
        (19, 4) => ("AgfaPhoto", "Vista 400", FilmChannel::Standard),
        (109, 4) => ("Lomography", "Color Negative 400", FilmChannel::Standard),
        (109, 8) => ("Lomography", "Color Negative 800", FilmChannel::Standard),
        (110, 4) => ("Fomapan", "400 Action", FilmChannel::Bw),
        _ => return None,
    })
}

/// Decoded per-frame edge Frame Number Barcode (`Fns`) from `0xb10e` / `0xb115` `+0x164`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnsCode {
    pub raw: u16,
    pub frame_number: i32,
    pub offset: u8,
    pub is_half_step: bool,
    pub is_end_frame: bool,
    pub is_interpolated: bool,
    pub label: String,
}

fn format_fns_base(frame_number: i32) -> String {
    match frame_number {
        -3 => "XX".to_string(),
        -2 => "X".to_string(),
        -1 => "00".to_string(),
        0 => "0".to_string(),
        n => n.to_string(),
    }
}

/// Decode a raw `u16 BE` FNS code (`Completion.dx_code` at `0xb10e` / `0xb115` `+0x164`) using the
/// exact `BackPrnt.dll` formula:
/// - `0x8000` (bit 15): valid flag
/// - `0x4000` (bit 14): end-of-film `"E"` marker
/// - `0x2000` (bit 13): near-end / interpolated flag
/// - `0x1000` (bit 12): reverse/sign flag
/// - `0x0800` (bit 11): invalid/unreadable flag (rejected)
/// - `0x07ff` (bits 0..10): 1-based position code (`6` units per full frame, `3` per half-step `A`).
pub fn decode_fns(raw: u16, half_frame: bool) -> Option<FnsCode> {
    if (raw & 0x8000) == 0 || (raw & 0x07ff) == 0 || (raw & 0x0800) != 0 {
        return None;
    }
    let is_end_frame = (raw & 0x4000) != 0;
    let is_interpolated = (raw & 0x2000) != 0;
    let c = (raw & 0x07ff) - 1;
    let frame_number = (c / 6) as i32 - 3;
    let offset = (c % 6) as u8;
    let max_frame = if half_frame { 60 } else { 39 };
    if !is_end_frame && !(-3..=max_frame).contains(&frame_number) {
        return None;
    }
    let is_half_step = offset >= 3;
    let base = format_fns_base(frame_number);
    let label = if half_frame {
        match offset {
            0 => base,
            1 | 2 => format!("{base}-{base}A"),
            3 | 4 => format!("{base}A"),
            5 => {
                if is_end_frame {
                    format!("{base}A-E")
                } else {
                    format!("{base}A-{}", format_fns_base(frame_number + 1))
                }
            }
            _ => base,
        }
    } else if is_end_frame {
        "E".to_string()
    } else if is_half_step {
        format!("{base}A")
    } else {
        base
    };
    Some(FnsCode {
        raw,
        frame_number,
        offset,
        is_half_step,
        is_end_frame,
        is_interpolated,
        label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_real_hardware_dx_capture_95_7_kodak_ultramax_400() {
        // Real capture vmware.log #177: 32 01 31 01 8e 7d 00 02
        let payload = [0x32u8, 0x01, 0x31, 0x01, 0x8e, 0x7d, 0x00, 0x02];
        let dx = DxFilm135::decode_payload(&payload).expect("valid 0xb11e payload");
        assert_eq!(dx.raw_w0, 0x8e7d);
        assert_eq!(dx.raw_w1, 0x0002);
        assert_eq!(dx.product_group, 95);
        assert_eq!(dx.specified_film, 7);
        assert_eq!(dx.code, "95-7");
        assert_eq!(dx.brand.as_deref(), Some("Kodak"));
        assert_eq!(dx.film_name.as_deref(), Some("UltraMax 400"));
        assert!(!dx.is_fuji);
        assert_eq!(dx.suggested_channel, FilmChannel::Kodak);
        assert_eq!(dx.badge_text(), "DX 95-7 · Kodak UltraMax 400");
    }

    #[test]
    fn rejects_invalid_dx_words() {
        assert!(DxFilm135::decode_words(0x0000, 0).is_none());
        assert!(DxFilm135::decode_words(0x8000, 0).is_none());
        assert!(DxFilm135::decode_words(0xffff, 0).is_none());
        assert!(DxFilm135::decode_words(0x0e7d, 0).is_none());
        assert!(DxFilm135::decode_payload(&[0x32, 0x01]).is_none());
    }

    #[test]
    fn fuji_lf_product_groups_match_table() {
        for &pg in FUJI_LF_PRODUCT_GROUP_CODES {
            assert!(is_fuji_dx(pg));
        }
        assert!(!is_fuji_dx(95));
        assert!(!is_fuji_dx(0));
    }

    #[test]
    fn decodes_real_hardware_fns_codes_full_frame() {
        let cases = [
            (0x8015u16, "0"),
            (0x801bu16, "1"),
            (0x8021u16, "2"),
            (0x8027u16, "3"),
            (0x802du16, "4"),
            (0x8033u16, "5"),
            // Existing prescan.rs test vectors
            (0x801au16, "1"),
            (0x8044u16, "8"),
            // Special leader / half-step / end codes
            (0x8001u16, "XX"),
            (0x8007u16, "X"),
            (0x800du16, "00"),
            (0x801cu16, "1A"),
            (0x80f0u16, "36A"),
            (0xc0f1u16, "E"),
        ];
        for (raw, expected) in cases {
            let f = decode_fns(raw, false).unwrap_or_else(|| panic!("expected decode for {raw:#06x}"));
            assert_eq!(f.label, expected, "raw={raw:#06x}");
        }
        // Check end-frame & interpolated flags
        let end = decode_fns(0xc0f1, false).unwrap();
        assert!(end.is_end_frame);
        let interp = decode_fns(0xa01b, false).unwrap();
        assert!(interp.is_interpolated);
        assert_eq!(interp.label, "1");
    }

    #[test]
    fn decodes_half_frame_fns_labels_and_rejects_invalid() {
        // c = (raw & 0x07ff) - 1; for frm_no = 1 -> c = 24 + offset
        assert_eq!(decode_fns(0x8019, true).unwrap().label, "1");
        assert_eq!(decode_fns(0x801a, true).unwrap().label, "1-1A");
        assert_eq!(decode_fns(0x801b, true).unwrap().label, "1-1A");
        assert_eq!(decode_fns(0x801c, true).unwrap().label, "1A");
        assert_eq!(decode_fns(0x801d, true).unwrap().label, "1A");
        assert_eq!(decode_fns(0x801e, true).unwrap().label, "1A-2");
        assert_eq!(decode_fns(0xc01e, true).unwrap().label, "1A-E");

        // Invalid codes
        assert!(decode_fns(0x0000, false).is_none());
        assert!(decode_fns(0x8000, false).is_none());
        assert!(decode_fns(0x0815, false).is_none());
        assert!(decode_fns(0x8815, false).is_none());
        assert!(decode_fns(0x0015, false).is_none());
    }
}
