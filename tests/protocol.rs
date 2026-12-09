use sp500_core::*;
use sp500_core::lch::{LchHeader, LchType, Wire};

#[test]
fn ids_match_descriptor() {
    assert_eq!((ids::USB_VID, ids::USB_PID), (0x04CB, 0x6121));
    // Device descriptor bytes as found at fw VA 0x167428 (12 01 0002 ff 00 ff 40 cb04 2161 0001 ...)
    let d: [u8; 18] = [0x12, 0x01, 0x00, 0x02, 0xff, 0x00, 0xff, 0x40, 0xcb, 0x04, 0x21, 0x61, 0x00, 0x01, 0, 0, 0, 1];
    assert_eq!(u16::from_le_bytes([d[8], d[9]]), ids::USB_VID);
    assert_eq!(u16::from_le_bytes([d[10], d[11]]), ids::USB_PID);
    assert_eq!(u16::from_le_bytes([d[12], d[13]]), ids::USB_BCD_DEVICE);
}

#[test]
fn lch_header_roundtrip() {
    let h = LchHeader { lch: 2, kind: LchType::LargeAnnounce, seq: 0x7f, len: 0x0012_3456 };
    let b = h.encode();
    assert_eq!(b, [2, 2, 0x7f, 0, 0x00, 0x12, 0x34, 0x56]);
    assert_eq!(LchHeader::decode(&b).unwrap(), h);
    assert!(LchHeader::decode(&[4, 1, 0, 0, 0, 0, 0, 0]).is_err());
}

#[test]
fn lch_plan_inline_vs_large() {
    let p = lch::plan_write(0, 5, &[1u8; 0x1000]).unwrap();
    assert_eq!(p.len(), 2);
    match &p[0] { Wire::MsgOut(b) => { assert_eq!(b.len(), 0x1008); assert_eq!(b[1], 1); } _ => panic!() }
    let p = lch::plan_write(1, 0, &[0u8; 0x1001]).unwrap();
    assert_eq!(p.len(), 3);
    assert!(matches!(p[2], Wire::DataOut(ref d) if d.len() == 0x1001));
    assert!(lch::plan_write(0, 0, &vec![0u8; lch::MAX_MESSAGE + 1]).is_err());
}

#[test]
fn large_timeout_formula() {
    // len / ((480*0x4000)/480) + 0x1450
    assert_eq!(lch::large_read_timeout_ms(0x4000 * 10, 480), 10 + 0x1450);
}

#[test]
fn edb_encode_padding_and_flags() {
    let e = edb::Edb::new(0x3101, 0x3201, ec::PWRON, payload::Builder::new(0x3101, 0x3201).finish());
    let w = e.encode().unwrap();
    assert_eq!(&w[..8], &[0x31, 0x01, 0x32, 0x01, 0x31, 0x01, 0x00, 0x04]);
    assert_eq!(w.len(), (4 + 0xb) & !3);
    let e2 = edb::Edb::new(1, 2, 3, vec![9; 5]);
    assert_eq!(e2.encode().unwrap().len(), 16);
    assert_eq!(edb::Edb::decode(&e2.encode().unwrap()).unwrap(), e2);
    assert_eq!(edb::response_ec(0x3110), 0x7110);
    assert!(edb::is_indication(0xb105));
    assert!(!edb::is_indication(0x7105));
}

#[test]
fn layouts_cover_request_table() {
    for e in ec::TABLE.iter().filter(|e| (0x3101..=0x3135).contains(&e.ec) && e.ec & 0xff00 == 0x3100) {
        if let (Some(l), Some(n)) = (payload::layout(e.ec, payload::Dir::ToScanner), e.req_len) {
            let last = l.iter().map(|&(o, w)| o as usize + w as usize).max().unwrap_or(0);
            assert!(last <= n as usize, "{} layout end {last:#x} > req_len {n:#x}", e.name);
        }
    }
    // PRESCAN: 2 x u16 + 15 x u32 = 0x40
    let l = payload::layout(ec::PRESCAN_EXECUTION, payload::Dir::ToScanner).unwrap();
    assert_eq!(l.len(), 17);
    assert_eq!(l[0], (0, 2));
    assert_eq!(*l.last().unwrap(), (0x3c, 4));
}

#[test]
fn swap_is_involution() {
    let mut b: Vec<u8> = (0..0x40u8).collect();
    let orig = b.clone();
    assert!(payload::swap_in_place(ec::PRESCAN_EXECUTION, payload::Dir::ToScanner, &mut b));
    assert_eq!(&b[..4], &[1, 0, 3, 2]);
    assert_eq!(&b[4..8], &[7, 6, 5, 4]);
    payload::swap_in_place(ec::PRESCAN_EXECUTION, payload::Dir::ToScanner, &mut b);
    assert_eq!(b, orig);
}

#[test]
fn dtm_words() {
    let r = dtm::read_req(7, 0x1234, 1, 2, 0, 3);
    assert_eq!(r.len(), 0x28);
    let w = dtm::decode(&r);
    assert_eq!(w[0], 4); assert_eq!(w[3], 0x18); assert_eq!(w[7], 1); assert_eq!(w[8], 2);
    assert_eq!(dtm::expected_len(5), Some(0x14));
}

#[test]
fn dsp_log_lut() {
    assert_eq!(decode::dsp_log(1), 4095.min(4623) as u16); // clamps at 4095
    assert_eq!(decode::dsp_log(10), (4623.21f64 - 1024.0).round() as u16);
    for n in [5u32, 50, 1000, 30000] {
        let c = decode::dsp_log(n);
        let back = decode::dsp_log_inv(c);
        assert!((back / n as f64 - 1.0).abs() < 0.002, "n={n} back={back}");
    }
}

#[test]
fn mock_end_to_end() {
    let mut c = session::EdbClient::new(mock::MockScanner::new());
    let (o, g) = (ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
    let r = c.request(g, ec::PWRON, payload::Builder::new(o, g).finish()).unwrap();
    assert_eq!(r.ec, 0x7101);
    assert_eq!(r.payload.len(), 0x4c);
    assert_eq!(c.recv().unwrap().ec, ec::IND_STATE);
    let r = c.request(g, ec::PRESCAN_EXECUTION, payload::Builder::new(o, g).pad_to(0x40).finish()).unwrap();
    assert_eq!(r.ec, 0x710c);
    assert_eq!(c.recv().unwrap().ec, ec::IND_PRESCAN_COMPLETION);
    let blk = c.link.recv(ids::lch_index::DTM_DATA_LOW).unwrap();
    assert_eq!(blk.len(), 64 * 48 * 6);
    let f = decode::unpack(&blk, 64, 48, decode::ByteOrder::Big, decode::Layout::Interleaved, true).unwrap();
    assert!(f.rgb.iter().all(|&v| v <= 0x0fff));
    // fine scan is > 0x1000 bytes so it exercises the large path
    let _ = c.request(g, ec::FINESCAN_EXECUTION, payload::Builder::new(o, g).pad_to(100).finish()).unwrap();
    let blk = c.link.recv(ids::lch_index::DTM_DATA_LOW).unwrap();
    assert_eq!(blk.len(), 256 * 192 * 6);
}

#[test]
fn tiff_and_json() {
    let px = vec![1000u16; 4 * 3 * 3];
    let mut v = Vec::new();
    tiff::write_rgb16(&mut v, 4, 3, &px, "t").unwrap();
    assert_eq!(&v[..4], b"II*\0");
    assert!(v.len() >= 4 * 3 * 6);
    let j = calib::Calibration { unit_serial: "x\"y".into(), ..Default::default() }.to_json();
    assert!(j.contains("\\\"") && j.contains("sp500-native/calib/v0"));
}
