//! Minimal baseline TIFF writer: 16-bit/channel RGB, uncompressed, little-endian, with full EXIF 2.32 metadata.
use crate::exif::{build_exif_subifd_entries, write_ifd_block, ExifInfo, IfdEntry};
use std::io::Write;

pub fn write_rgb16<W: Write>(mut w: W, width: u32, height: u32, rgb: &[u16], description: &str) -> std::io::Result<()> {
    assert_eq!(rgb.len(), (width * height * 3) as usize);
    let mut desc = description.as_bytes().to_vec(); desc.push(0);
    let n_tags: u16 = 12;
    let ifd_off: u32 = 8;
    let ifd_len = 2 + n_tags as u32 * 12 + 4;
    let bps_off = ifd_off + ifd_len;           // 3 x u16
    let desc_off = bps_off + 6;
    let data_off = (desc_off + desc.len() as u32 + 1) & !1;
    let data_len = width * height * 6;
    let mut out = Vec::with_capacity((data_off + data_len) as usize);
    out.extend_from_slice(b"II*\0"); out.extend_from_slice(&ifd_off.to_le_bytes());
    out.extend_from_slice(&n_tags.to_le_bytes());
    let mut tag = |t: u16, ty: u16, cnt: u32, val: u32| {
        out.extend_from_slice(&t.to_le_bytes()); out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&cnt.to_le_bytes()); out.extend_from_slice(&val.to_le_bytes());
    };
    tag(256, 4, 1, width); tag(257, 4, 1, height); tag(258, 3, 3, bps_off); tag(259, 3, 1, 1);
    tag(262, 3, 1, 2); tag(270, 2, desc.len() as u32, desc_off); tag(273, 4, 1, data_off);
    tag(277, 3, 1, 3); tag(278, 4, 1, height); tag(279, 4, 1, data_len); tag(284, 3, 1, 1);
    tag(339, 3, 1, 1); // SampleFormat unsigned
    out.extend_from_slice(&0u32.to_le_bytes());
    for _ in 0..3 { out.extend_from_slice(&16u16.to_le_bytes()); }
    out.extend_from_slice(&desc);
    out.resize(data_off as usize, 0);
    for v in rgb { out.extend_from_slice(&v.to_le_bytes()); }
    w.write_all(&out)
}

/// Write a 16-bit RGB uncompressed TIFF with full IFD0 + Exif Sub-IFD metadata (`Make`, `Model`,
/// `Software`, `DateTime`, `LensMake`, `LensModel`, `UserComment`, `FileSource = 1`, etc.).
pub fn write_rgb16_with_exif<W: Write>(
    mut w: W,
    width: u32,
    height: u32,
    rgb: &[u16],
    exif: &ExifInfo,
) -> std::io::Result<()> {
    assert_eq!(rgb.len(), (width * height * 3) as usize);
    let data_len = width * height * 6;

    let mut ifd0 = vec![
        IfdEntry::long(256, width),
        IfdEntry::long(257, height),
        IfdEntry::shorts(258, &[16, 16, 16]),
        IfdEntry::short(259, 1), // Uncompressed
        IfdEntry::short(262, 2), // RGB
        IfdEntry::ascii(270, &exif.description),
        IfdEntry::ascii(271, &exif.make),
        IfdEntry::ascii(272, &exif.model),
        IfdEntry::long(273, 0), // StripOffsets placeholder (patched below)
        IfdEntry::short(274, 1), // Orientation = Top-left
        IfdEntry::short(277, 3), // SamplesPerPixel
        IfdEntry::long(278, height),
        IfdEntry::long(279, data_len),
        IfdEntry::rational(282, exif.dpi.max(1), 1),
        IfdEntry::rational(283, exif.dpi.max(1), 1),
        IfdEntry::short(284, 1), // PlanarConfiguration = Chunky
        IfdEntry::short(296, 2), // ResolutionUnit = inches
        IfdEntry::ascii(305, &exif.software),
        IfdEntry::ascii(306, &exif.datetime),
        IfdEntry::short(339, 1), // SampleFormat = unsigned
        IfdEntry::long(0x8769, 0), // ExifIFDPointer placeholder (patched below)
    ];
    if let Some(a) = &exif.artist {
        ifd0.push(IfdEntry::ascii(0x013B, a));
    }
    if let Some(c) = &exif.copyright {
        ifd0.push(IfdEntry::ascii(0x8298, c));
    }
    ifd0.sort_by_key(|e| e.tag);

    let mut hdr = Vec::with_capacity(2048);
    hdr.extend_from_slice(b"II*\0");
    hdr.extend_from_slice(&8u32.to_le_bytes());

    let ifd0_start = write_ifd_block(&mut hdr, ifd0.clone()) as usize;
    let sub_entries = build_exif_subifd_entries(exif, false);
    let exif_off = write_ifd_block(&mut hdr, sub_entries);
    while hdr.len() % 4 != 0 { hdr.push(0); }
    let data_off = hdr.len() as u32;

    for (idx, e) in ifd0.iter().enumerate() {
        let val_pos = ifd0_start + 2 + idx * 12 + 8;
        if e.tag == 273 {
            hdr[val_pos..val_pos + 4].copy_from_slice(&data_off.to_le_bytes());
        } else if e.tag == 0x8769 {
            hdr[val_pos..val_pos + 4].copy_from_slice(&exif_off.to_le_bytes());
        }
    }

    w.write_all(&hdr)?;
    // Stream pixel rows in chunks to avoid duplicating a 109 MB buffer in RAM
    let mut row_buf = Vec::with_capacity(width as usize * 6);
    for chunk in rgb.chunks(width as usize * 3) {
        row_buf.clear();
        for &v in chunk { row_buf.extend_from_slice(&v.to_le_bytes()); }
        w.write_all(&row_buf)?;
    }
    Ok(())
}

/// Read an uncompressed little-endian 16-bit RGB baseline TIFF (such as `*_raw.tif` written by `sp500-native`).
pub fn read_rgb16(bytes: &[u8]) -> Result<(usize, usize, Vec<u16>), String> {
    if bytes.len() < 16 || &bytes[0..4] != b"II*\0" {
        return Err("not a little-endian baseline TIFF".into());
    }
    let le16 = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
    let le32 = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let ifd = le32(4) as usize;
    if ifd + 2 > bytes.len() { return Err("truncated TIFF IFD".into()); }
    let n = le16(ifd) as usize;
    let (mut w, mut h, mut strip_off, mut comp, mut spp) = (0usize, 0usize, 0usize, 1u32, 3u32);
    for i in 0..n {
        let e = ifd + 2 + i * 12;
        if e + 12 > bytes.len() { break; }
        let tag = le16(e);
        let ty = le16(e + 2);
        let val = if ty == 3 { le16(e + 8) as u32 } else { le32(e + 8) };
        match tag {
            256 => w = val as usize,
            257 => h = val as usize,
            259 => comp = val,
            273 => strip_off = val as usize,
            277 => spp = val,
            _ => {}
        }
    }
    if comp != 1 || spp != 3 || w == 0 || h == 0 {
        return Err(format!("unsupported TIFF layout (w={w} h={h} comp={comp} spp={spp})"));
    }
    let need = w * h * 6;
    if strip_off + need > bytes.len() {
        return Err(format!("truncated TIFF pixel data (need {need} at {strip_off}, len={})", bytes.len()));
    }
    let mut out = Vec::with_capacity(w * h * 3);
    for chunk in bytes[strip_off..strip_off + need].chunks_exact(2) {
        out.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    Ok((w, h, out))
}
