//! Pure-Rust EXIF 2.32 metadata builder for JPEG (`APP1 Exif`) and 16-bit TIFF outputs.
//!
//! Writes authentic Fujifilm Frontier SP-500 scanner provenance (`FileSource = 1` Film Scanner,
//! `FUJI PHOTO FILM CO., LTD.` / `SP-500` when no taking camera is specified, and always preserved
//! in `Software`, `ImageDescription`, and `UserComment`) together with user-supplied taking
//! `Camera`, `Lens` (`LensMake` `0xA433`, `LensModel` `0xA434`), `Film Stock`, roll ID, and
//! Frontier rendering recipe.

/// Metadata embedded into JPEG APP1 EXIF and 16-bit TIFF IFD0 + Exif Sub-IFD.
#[derive(Debug, Clone)]
pub struct ExifInfo {
    pub width: u32,
    pub height: u32,
    /// IFD0 `Make` (`0x010F`): camera make if user supplied a camera, otherwise `"FUJI PHOTO FILM CO., LTD."`.
    pub make: String,
    /// IFD0 `Model` (`0x0110`): camera model if user supplied a camera, otherwise `"SP-500"`.
    pub model: String,
    /// IFD0 `Software` (`0x0131`): `"sp500-native <ver> (FUJIFILM SP-500)"`.
    pub software: String,
    /// `"YYYY:MM:DD HH:MM:SS"` local timestamp written to `DateTime`, `DateTimeOriginal`, `DateTimeDigitized`.
    pub datetime: String,
    /// IFD0 `ImageDescription` (`0x010E`).
    pub description: String,
    /// Exif Sub-IFD `UserComment` (`0x9286`, ASCII prefix).
    pub user_comment: String,
    /// Optional Exif `LensMake` (`0xA433`).
    pub lens_make: Option<String>,
    /// Optional Exif `LensModel` (`0xA434`).
    pub lens_model: Option<String>,
    /// Optional IFD0 `Artist` (`0x013B`) photographer / author name.
    pub artist: Option<String>,
    /// Optional IFD0 `Copyright` (`0x8298`) notice.
    pub copyright: Option<String>,
    /// Print resolution written to `XResolution` / `YResolution` in DPI (default `300`).
    pub dpi: u32,
}

impl ExifInfo {
    /// Build an `ExifInfo` from roll/camera/lens metadata, frame index, dimensions, and render summary.
    pub fn for_scan(
        width: u32,
        height: u32,
        camera: &str,
        lens: &str,
        film_stock: &str,
        film_label: &str,
        roll_label: &str,
        frame: u32,
        renderer_desc: &str,
        datetime: String,
    ) -> Self {
        let cam = camera.trim();
        let lns = lens.trim();
        let stk = film_stock.trim();

        let (make, model) = if cam.is_empty() {
            ("FUJI PHOTO FILM CO., LTD.".to_string(), "SP-500".to_string())
        } else {
            split_make_model(cam)
        };
        let lens_model = if lns.is_empty() { None } else { Some(lns.to_string()) };
        let lens_make = lens_model.as_deref().and_then(infer_lens_make);

        let mut desc_parts: Vec<String> = Vec::new();
        desc_parts.push(format!("{roll_label} F{frame:02}"));
        if !stk.is_empty() {
            desc_parts.push(format!("Film: {stk} ({film_label})"));
        } else {
            desc_parts.push(format!("Film: {film_label}"));
        }
        if !cam.is_empty() {
            desc_parts.push(format!("Camera: {cam}"));
        }
        if !lns.is_empty() {
            desc_parts.push(format!("Lens: {lns}"));
        }
        desc_parts.push("Scanner: FUJIFILM SP-500".to_string());
        let description = desc_parts.join(" | ");

        let user_comment = format!(
            "Scanner=FUJI PHOTO FILM CO., LTD. SP-500; Software=sp500-native {}; Roll={}; Frame=F{:02}; Film={}; Camera={}; Lens={}; Render={}",
            env!("CARGO_PKG_VERSION"),
            roll_label,
            frame,
            if stk.is_empty() { film_label } else { stk },
            if cam.is_empty() { "(unspecified)" } else { cam },
            if lns.is_empty() { "(unspecified)" } else { lns },
            renderer_desc,
        );

        Self {
            width,
            height,
            make,
            model,
            software: format!("sp500-native {} (FUJIFILM SP-500)", env!("CARGO_PKG_VERSION")),
            datetime,
            description,
            user_comment,
            lens_make,
            lens_model,
            artist: None,
            copyright: None,
            dpi: 300,
        }
    }

    /// Attach optional persistent author (`Artist` `0x013B`) and copyright (`0x8298`) metadata.
    pub fn with_author(mut self, artist: &str, copyright: &str) -> Self {
        let a = artist.trim();
        let c = copyright.trim();
        self.artist = if a.is_empty() { None } else { Some(a.to_string()) };
        self.copyright = if c.is_empty() { None } else { Some(c.to_string()) };
        self
    }
}

fn split_make_model(camera: &str) -> (String, String) {
    let trimmed = camera.trim();
    // Handle multi-word makes cleanly (e.g. "Fuji Photo Film", "Carl Zeiss", "Konica Minolta")
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["konica minolta", "carl zeiss", "fuji photo film", "asahi pentax"] {
        if lower.starts_with(prefix) && trimmed.len() > prefix.len() {
            return (trimmed[..prefix.len()].to_string(), trimmed.to_string());
        }
    }
    if let Some((first, _rest)) = trimmed.split_once(char::is_whitespace) {
        (first.to_string(), trimmed.to_string())
    } else {
        (trimmed.to_string(), trimmed.to_string())
    }
}

fn infer_lens_make(lens: &str) -> Option<String> {
    let lo = lens.to_ascii_lowercase();
    let brands: &[(&str, &str)] = &[
        ("carl zeiss", "Carl Zeiss"),
        ("zeiss", "Carl Zeiss"),
        ("nikkor", "Nikon"),
        ("nikon", "Nikon"),
        ("leitz", "Leica"),
        ("leica", "Leica"),
        ("summicron", "Leica"),
        ("summilux", "Leica"),
        ("elmarit", "Leica"),
        ("canon", "Canon"),
        ("fujinon", "FUJIFILM"),
        ("fujifilm", "FUJIFILM"),
        ("contax", "Contax"),
        ("planar", "Carl Zeiss"),
        ("biogon", "Carl Zeiss"),
        ("sonnar", "Carl Zeiss"),
        ("distagon", "Carl Zeiss"),
        ("minolta", "Minolta"),
        ("rokkor", "Minolta"),
        ("zuiko", "Olympus"),
        ("olympus", "Olympus"),
        ("pentax", "Pentax"),
        ("takumar", "Pentax"),
        ("voigtlander", "Voigtlander"),
        ("voigtländer", "Voigtlander"),
        ("hexanon", "Konica"),
        ("konica", "Konica"),
        ("mamiya", "Mamiya"),
        ("sekor", "Mamiya"),
        ("hasselblad", "Hasselblad"),
        ("rollei", "Rollei"),
        ("sigma", "Sigma"),
        ("tamron", "Tamron"),
    ];
    for &(needle, make) in brands {
        if lo.contains(needle) {
            return Some(make.to_string());
        }
    }
    None
}

fn to_ascii_nul(s: &str) -> Vec<u8> {
    let mut v: Vec<u8> = s
        .chars()
        .map(|c| if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b' ' })
        .collect();
    v.push(0);
    v
}

#[derive(Clone)]
pub(crate) struct IfdEntry {
    pub tag: u16,
    pub typ: u16,
    pub count: u32,
    /// Raw little-endian bytes for this entry's value.
    pub data: Vec<u8>,
}

impl IfdEntry {
    pub fn ascii(tag: u16, s: &str) -> Self {
        let data = to_ascii_nul(s);
        Self { tag, typ: 2, count: data.len() as u32, data }
    }
    pub fn short(tag: u16, v: u16) -> Self {
        Self { tag, typ: 3, count: 1, data: v.to_le_bytes().to_vec() }
    }
    pub fn shorts(tag: u16, vals: &[u16]) -> Self {
        let mut data = Vec::with_capacity(vals.len() * 2);
        for &v in vals { data.extend_from_slice(&v.to_le_bytes()); }
        Self { tag, typ: 3, count: vals.len() as u32, data }
    }
    pub fn long(tag: u16, v: u32) -> Self {
        Self { tag, typ: 4, count: 1, data: v.to_le_bytes().to_vec() }
    }
    pub fn rational(tag: u16, num: u32, den: u32) -> Self {
        let mut data = Vec::with_capacity(8);
        data.extend_from_slice(&num.to_le_bytes());
        data.extend_from_slice(&den.to_le_bytes());
        Self { tag, typ: 5, count: 1, data }
    }
    pub fn undef(tag: u16, bytes: Vec<u8>) -> Self {
        Self { tag, typ: 7, count: bytes.len() as u32, data: bytes }
    }
}

pub(crate) fn build_exif_subifd_entries(info: &ExifInfo, is_jpeg: bool) -> Vec<IfdEntry> {
    let mut sub = Vec::new();
    sub.push(IfdEntry::undef(0x9000, b"0232".to_vec())); // ExifVersion 2.32
    sub.push(IfdEntry::ascii(0x9003, &info.datetime)); // DateTimeOriginal
    sub.push(IfdEntry::ascii(0x9004, &info.datetime)); // DateTimeDigitized
    if is_jpeg {
        sub.push(IfdEntry::undef(0x9101, vec![1, 2, 3, 0])); // ComponentsConfiguration = YCbCr
    }
    let mut uc = b"ASCII\0\0\0".to_vec();
    for c in info.user_comment.chars() {
        uc.push(if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b' ' });
    }
    sub.push(IfdEntry::undef(0x9286, uc)); // UserComment
    sub.push(IfdEntry::undef(0xA000, b"0100".to_vec())); // FlashpixVersion
    sub.push(IfdEntry::short(0xA001, 1)); // ColorSpace = sRGB
    sub.push(IfdEntry::long(0xA002, info.width)); // PixelXDimension
    sub.push(IfdEntry::long(0xA003, info.height)); // PixelYDimension
    sub.push(IfdEntry::undef(0xA300, vec![1])); // FileSource = 1 (Film Scanner)
    sub.push(IfdEntry::short(0xA401, 0)); // CustomRendered = Normal
    if let Some(lm) = &info.lens_make {
        sub.push(IfdEntry::ascii(0xA433, lm));
    }
    if let Some(lm) = &info.lens_model {
        sub.push(IfdEntry::ascii(0xA434, lm));
    }
    sub.sort_by_key(|e| e.tag);
    sub
}

/// Serialize a complete IFD (sorted entries + trailing value blobs) into `buf` starting at `buf.len()`,
/// returning the TIFF-relative start offset of the IFD.
pub(crate) fn write_ifd_block(buf: &mut Vec<u8>, mut entries: Vec<IfdEntry>) -> u32 {
    if buf.len() % 2 != 0 { buf.push(0); }
    entries.sort_by_key(|e| e.tag);
    let ifd_start = buf.len() as u32;
    let n = entries.len() as u16;
    buf.extend_from_slice(&n.to_le_bytes());

    let dir_bytes = 2 + entries.len() * 12 + 4;
    let mut val_cursor = (ifd_start as usize + dir_bytes + 1) & !1;
    let mut blobs: Vec<(usize, Vec<u8>)> = Vec::new();

    for e in entries {
        buf.extend_from_slice(&e.tag.to_le_bytes());
        buf.extend_from_slice(&e.typ.to_le_bytes());
        buf.extend_from_slice(&e.count.to_le_bytes());
        if e.data.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..e.data.len()].copy_from_slice(&e.data);
            buf.extend_from_slice(&inline);
        } else {
            buf.extend_from_slice(&(val_cursor as u32).to_le_bytes());
            let end = (val_cursor + e.data.len() + 1) & !1;
            blobs.push((val_cursor, e.data));
            val_cursor = end;
        }
    }
    buf.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

    for (off, data) in blobs {
        if buf.len() < off { buf.resize(off, 0); }
        buf.extend_from_slice(&data);
    }
    if buf.len() % 2 != 0 { buf.push(0); }
    ifd_start
}

/// Build the raw TIFF payload (`II*\0...`) for a JPEG `APP1 Exif\0\0` segment.
pub fn build_jpeg_exif_tiff(info: &ExifInfo) -> Vec<u8> {
    let mut ifd0 = vec![
        IfdEntry::ascii(0x010E, &info.description),
        IfdEntry::ascii(0x010F, &info.make),
        IfdEntry::ascii(0x0110, &info.model),
        IfdEntry::short(0x0112, 1), // Orientation = Top-left (pixels already rotated)
        IfdEntry::rational(0x011A, info.dpi.max(1), 1),
        IfdEntry::rational(0x011B, info.dpi.max(1), 1),
        IfdEntry::short(0x0128, 2), // ResolutionUnit = inches
        IfdEntry::ascii(0x0131, &info.software),
        IfdEntry::ascii(0x0132, &info.datetime),
        IfdEntry::short(0x0213, 1), // YCbCrPositioning = Centered
        IfdEntry::long(0x8769, 0),  // ExifIFDPointer placeholder (patched below)
    ];
    if let Some(a) = &info.artist {
        ifd0.push(IfdEntry::ascii(0x013B, a));
    }
    if let Some(c) = &info.copyright {
        ifd0.push(IfdEntry::ascii(0x8298, c));
    }
    ifd0.sort_by_key(|e| e.tag);

    let mut buf = Vec::with_capacity(1024);
    buf.extend_from_slice(b"II*\0");
    buf.extend_from_slice(&8u32.to_le_bytes());

    let ifd0_start = write_ifd_block(&mut buf, ifd0.clone()) as usize;
    let exif_entries = build_exif_subifd_entries(info, true);
    let exif_off = write_ifd_block(&mut buf, exif_entries);

    // Patch ExifIFDPointer (0x8769) inside IFD0
    for (idx, e) in ifd0.iter().enumerate() {
        if e.tag == 0x8769 {
            let val_pos = ifd0_start + 2 + idx * 12 + 8;
            buf[val_pos..val_pos + 4].copy_from_slice(&exif_off.to_le_bytes());
            break;
        }
    }
    buf
}

/// Inject an `APP1 Exif\0\0` segment into an encoded JPEG buffer (right after SOI or APP0 JFIF).
pub fn inject_jpeg_exif(jpeg: &[u8], info: &ExifInfo) -> Vec<u8> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return jpeg.to_vec();
    }
    let tiff = build_jpeg_exif_tiff(info);
    let payload_len = 6 + tiff.len(); // "Exif\0\0" + tiff
    if payload_len + 2 > u16::MAX as usize {
        return jpeg.to_vec();
    }
    let seg_len = (payload_len + 2) as u16;

    // Place APP1 immediately after APP0 JFIF if present, otherwise right after SOI
    let mut insert_pos = 2usize;
    if jpeg.len() >= 6 && jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        let app0_len = u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
        if 2 + 2 + app0_len <= jpeg.len() {
            insert_pos = 4 + app0_len;
        }
    }

    let mut out = Vec::with_capacity(jpeg.len() + 2 + seg_len as usize);
    out.extend_from_slice(&jpeg[..insert_pos]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(&tiff);
    out.extend_from_slice(&jpeg[insert_pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_le16(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o + 1]]) }
    fn read_le32(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }

    #[test]
    fn exif_defaults_to_frontier_sp500_when_camera_empty() {
        let info = ExifInfo::for_scan(
            3502, 5198, "", "", "", "Colour negative", "R001_20261215", 1, "frontier-v2",
            "2026:12:15 02:30:00".into(),
        );
        assert_eq!(info.make, "FUJI PHOTO FILM CO., LTD.");
        assert_eq!(info.model, "SP-500");
        assert!(info.lens_model.is_none());
        let tiff = build_jpeg_exif_tiff(&info);
        assert_eq!(&tiff[0..4], b"II*\0");
        let ifd0 = read_le32(&tiff, 4) as usize;
        let cnt = read_le16(&tiff, ifd0) as usize;
        assert!(cnt >= 10);
        // Verify tags are strictly sorted ascending and ExifIFDPointer resolves
        let mut prev = 0u16;
        let mut exif_ptr = 0usize;
        for k in 0..cnt {
            let e = ifd0 + 2 + k * 12;
            let tag = read_le16(&tiff, e);
            assert!(tag > prev, "IFD0 tags must be ascending");
            prev = tag;
            if tag == 0x8769 { exif_ptr = read_le32(&tiff, e + 8) as usize; }
        }
        assert!(exif_ptr > ifd0 && exif_ptr < tiff.len());
        let sub_cnt = read_le16(&tiff, exif_ptr) as usize;
        assert!(sub_cnt >= 9);
    }

    #[test]
    fn exif_embeds_camera_lens_and_injects_valid_jpeg_app1() {
        let info = ExifInfo::for_scan(
            5198, 3502, "Contax G2", "Planar 45mm f/2", "Portra 400", "Colour negative",
            "R002_20261215_Contax_G2_Planar_45mm_f2", 3, "frontier-v2",
            "2026:12:15 02:31:00".into(),
        );
        assert_eq!(info.make, "Contax");
        assert_eq!(info.model, "Contax G2");
        assert_eq!(info.lens_make.as_deref(), Some("Carl Zeiss"));
        assert_eq!(info.lens_model.as_deref(), Some("Planar 45mm f/2"));

        // Minimal synthetic JPEG with APP0 JFIF + EOI
        let fake_jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xD9];
        let out = inject_jpeg_exif(&fake_jpg, &info);
        // APP1 must sit right after APP0 (offset 8)
        assert_eq!(&out[8..10], &[0xFF, 0xE1]);
        assert_eq!(&out[12..18], b"Exif\0\0");
        assert_eq!(&out[out.len() - 2..], &[0xFF, 0xD9]);
        // Must contain camera, lens, and scanner provenance strings
        let ascii = String::from_utf8_lossy(&out);
        assert!(ascii.contains("Contax G2"));
        assert!(ascii.contains("Planar 45mm f/2"));
        assert!(ascii.contains("Carl Zeiss"));
        assert!(ascii.contains("FUJIFILM SP-500"));
    }

    #[test]
    fn exif_embeds_artist_and_copyright_tags() {
        let info = ExifInfo::for_scan(
            1751, 2600, "Contax G2", "Planar 45mm f/2", "Portra 400", "Colour negative",
            "R001_20261217", 1, "frontier-s2", "2026:12:17 02:30:00".into(),
        )
        .with_author("S. Chen", "Copyright 2026 S. Chen");
        let tiff = build_jpeg_exif_tiff(&info);
        let n = read_le16(&tiff, 8) as usize;
        let tags: Vec<u16> = (0..n).map(|i| read_le16(&tiff, 10 + i * 12)).collect();
        assert!(tags.contains(&0x013B), "IFD0 must contain Artist tag 0x013B: {tags:#x?}");
        assert!(tags.contains(&0x8298), "IFD0 must contain Copyright tag 0x8298: {tags:#x?}");
        let raw_str = String::from_utf8_lossy(&tiff);
        assert!(raw_str.contains("S. Chen"));
        assert!(raw_str.contains("Copyright 2026 S. Chen"));
    }
}
