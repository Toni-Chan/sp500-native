//! Minimal baseline TIFF writer: 16-bit/channel RGB, uncompressed, little-endian. No dependencies.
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
