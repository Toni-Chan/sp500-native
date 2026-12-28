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
    let r = dtm::read_req(7, 0x1234, 0x1bc8, 1, 0, 2);
    assert_eq!(r.len(), 0x28);
    let w = dtm::decode(&r);
    assert_eq!(w[0], 4); assert_eq!(w[3], 0x18); assert_eq!(w[4], 0x1234); assert_eq!(w[5], 0x1bc8); assert_eq!(w[6], 1); assert_eq!(w[7], 1); assert_eq!(w[8], 2); assert_eq!(w[9], 2);
    let rl = dtm::decode(&dtm::release_req(7, 0x1234, 1, 0));
    assert_eq!(rl, vec![6, 7, 0, 0x10, 0x1234, 1, 1, 2]);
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
    // 0.2.13: FRAME_EXECUTION 0x311b first (root state 1 -> 2); a prescan before it is refused
    let r = c.request(g, ec::FRAME_EXECUTION, payload::Builder::new(o, g).finish()).unwrap();
    assert_eq!((r.ec, r.payload.len()), (0x711b, 0x1c));
    // 0.2.13: one PRESCAN request walks the whole roll: one completion per frame, the reply 0x710c last
    c.send(g, ec::PRESCAN_EXECUTION, payload::Builder::new(o, g).pad_to(0x40).finish()).unwrap();
    let ind = c.recv().unwrap();
    assert_eq!(ind.ec, ec::IND_PRESCAN_COMPLETION);
    let pi = scanflow::pgeom_from(&ind.payload).unwrap();
    assert_eq!((pi.xsize, pi.dummy, pi.planes), (303, 3, 4));
    // tag area A of the completion [CODE layout]: tag, nblocks, size
    let comp = sp500_core::prescan::Completion::decode(ind.ec, &ind.payload).unwrap();
    let a = comp.image_area().unwrap();
    assert_eq!(a.size as usize, pi.total_bytes());
    let mut s = scanflow::Scanner::new(c);
    let blk = s.pull_tagged(a.tag, a.size, a.nblocks, 0, 1000).unwrap();
    assert_eq!(blk.len(), pi.total_bytes()); // > 0x1000: exercises the large-message path
    let f = packed::unpack(&blk, &pi, true).unwrap();
    assert!(f.rgb.iter().all(|&v| v <= 0x3ff));
}

#[test]
fn packed10_roundtrip_and_layout() {
    let pi = packed::PackInfo { xsize: 9, ysize: 2, dummy: 1, planes: 4 };
    assert_eq!(pi.width(), 8);
    assert_eq!(pi.words_per_row(), 3);
    let n = pi.width() * pi.ysize;
    let f = packed::Frame10 { w: 8, h: 2, rgb: (0..n * 3).map(|i| (i * 37 % 1024) as u16).collect(), ir: Some((0..n).map(|i| (1000 - i) as u16).collect()) };
    let b = packed::pack(&f, &pi, true);
    assert_eq!(b.len(), 4 * 3 * 4 * 2);
    let g = packed::unpack(&b, &pi, true).unwrap();
    assert_eq!(g.rgb, f.rgb);
    assert_eq!(g.ir, f.ir);
    // plane 0 = IR, word 0 holds samples 0..2 in bits 0-9, 10-19, 20-29 (SCcore FUN_10003d30)
    let w0 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    assert_eq!(w0 & 0x3ff, 1000);
    assert_eq!((w0 >> 10) & 0x3ff, 999);
    assert_eq!((w0 >> 20) & 0x3ff, 998);
    // plane 3 = output channel 0
    let o = 3 * pi.plane_bytes();
    let w = u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    assert_eq!((w & 0x3ff) as u16, f.rgb[0]);
}

#[test]
fn u16le_rgb_roundtrip_matches_real_prescan_size() {
    let (w, h) = (payload::prescan::DEFAULT_WIDTH, payload::prescan::DEFAULT_HEIGHT);
    let rgb: Vec<u16> = (0..w * h * 3).map(|i| (i % 1024) as u16).collect();
    let f = packed::Frame10 { w, h, rgb: rgb.clone(), ir: None };
    let bytes = packed::pack_u16le_rgb(&f);
    assert_eq!(bytes.len(), payload::prescan::DEFAULT_BYTES);
    assert_eq!(bytes.len(), 555_264);
    let dec = packed::unpack_u16le_rgb(&bytes, w, h).unwrap();
    assert_eq!((dec.w, dec.h, dec.ir), (w, h, None));
    assert_eq!(dec.rgb, rgb);
}

#[test]
fn routing_and_policy() {
    let mut c = session::EdbClient::with(mock::MockScanner::new(), safety::Policy::read_only(), capture::CaptureLog::memory());
    c.resolve_route(ids::oid::GMB_MAIN).unwrap();
    c.listen(50).unwrap();
    assert!(c.remote_oids.contains(&ids::oid::GMB_MAIN));
    // read-only query allowed, hardware refused without --allow-hw
    let r = c.request(ids::oid::GMB_MAIN, ec::RUNNINGLOG, payload::Builder::new(0x3101, 0x3201).finish()).unwrap();
    assert_eq!(r.payload.len(), 0xb0);
    let e = c.request(ids::oid::GMB_MAIN, ec::PWRON, payload::Builder::new(0x3101, 0x3201).finish()).unwrap_err();
    assert!(matches!(e, Error::Refused(_)));
    assert_eq!(safety::classify(ec::FINESCAN_EXECUTION), safety::Class::Hardware);
    assert_eq!(safety::classify(0x9021), safety::Class::Routing);
    // route notify wire format: {oid, 0} big-endian, ec 0x9021
    let e = edb::Edb::new(session::PC_ROUTER_OID, ids::oid::PC_USBGWAY, ec::NN_NOTIFY_ROUTE_IND, vec![0x31, 0x01, 0, 0]).encode().unwrap();
    assert_eq!(e, vec![0x00, 0x02, 0x10, 0x53, 0x90, 0x21, 0x00, 0x04, 0x31, 0x01, 0, 0]);
}

#[test]
fn probe_steps_on_mock() {
    let mut s = scanflow::Scanner::new(session::EdbClient::with(mock::MockScanner::app(), safety::Policy::read_only(), capture::CaptureLog::memory()));
    let r = handshake::run(&mut s, &handshake::ProbeOptions { listen_ms: 50, allow_hw: false, prescan: false, ..Default::default() }, &mut |_| {});
    let ids: Vec<_> = r.iter().map(|x| (x.id, x.outcome)).collect();
    use handshake::Outcome::*;
    assert_eq!(ids, vec![("S3", Ok), ("S4", Ok), ("S5", Ok), ("S6", Skipped), ("S6", Ok), ("S7", Skipped)]);
}

#[test]
fn payload_file_and_naming() {
    let m = scanflow::load_payload_file("# comment\n3102 31013201 00000000\n0x3110 31 01 32 01\n").unwrap();
    assert_eq!(m[&0x3102], vec![0x31, 0x01, 0x32, 0x01, 0, 0, 0, 0]);
    assert_eq!(m[&0x3110].len(), 4);
    assert!(scanflow::load_payload_file("3102 abc").is_err());
    let d = std::env::temp_dir().join(format!("sp500-name-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let s1 = scanflow::output_stem(&d, "My Roll/1", "20261209", 3, "jpg");
    assert_eq!(s1.file_name().unwrap(), "My_Roll_1_20261209_F03");
    std::fs::write(s1.with_extension("jpg"), b"x").unwrap();
    let s2 = scanflow::output_stem(&d, "My Roll/1", "20261209", 3, "jpg");
    assert_eq!(s2.file_name().unwrap(), "My_Roll_1_20261209_F03_2");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn quick_scan_on_mock_writes_files() {
    let d = std::env::temp_dir().join(format!("sp500-qs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let mut s = scanflow::Scanner::new(session::EdbClient::new(mock::MockScanner::new()));
    for fmt in [scanflow::Format::Jpeg, scanflow::Format::Png, scanflow::Format::Tiff16] {
        let cfg = scanflow::QuickScanConfig { out_dir: d.clone(), frames: 3, format: fmt, also_raw: fmt == scanflow::Format::Tiff16,
                                              resolution: scanflow::Resolution::Mode0, roll: "t".into(), settle_ms: 200, film_wait_ms: 2000, ..Default::default() };
        let n = scanflow::quick_scan(&mut s, &cfg, &mut |_| {}).unwrap();
        assert_eq!(n, 3);
    }
    let names: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert!(names.iter().any(|n| n.ends_with(".jpg")));
    assert!(names.iter().any(|n| n.ends_with(".png")));
    assert!(names.iter().any(|n| n.ends_with("_raw.tif")));
    assert_eq!(names.iter().filter(|n| n.ends_with(".json")).count(), 9); // sidecar per frame (3 frames x 3 runs)
    assert_eq!(names.len(), 3 * (3 + 3 + 1));
    assert!(names.iter().any(|n| n.contains("_F01_3"))); // no overwrite across runs
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn roll_order_prescan_forward_then_fine_reverse() {
    let d = std::env::temp_dir().join(format!("sp500-ord-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let mut s = scanflow::Scanner::new(session::EdbClient::new(mock::MockScanner::new().with_frames_on_strip(5)));
    let cfg = scanflow::QuickScanConfig { out_dir: d.clone(), frames: 5, resolution: scanflow::Resolution::Mode0, roll: "r".into(), settle_ms: 200, film_wait_ms: 2000, ..Default::default() };
    let mut events = vec![];
    let n = scanflow::quick_scan(&mut s, &cfg, &mut |e| events.push(e)).unwrap();
    assert_eq!(n, 5);
    assert_eq!(s.c.link.t.prescan_order, vec![1, 2, 3, 4, 5]);
    assert_eq!(s.c.link.t.fine_order, vec![5, 4, 3, 2, 1]);
    assert_eq!(s.c.link.t.order_violations, 0);
    // every prescan event precedes the first fine scan; saved files carry the original frame numbers
    let first_fine = events.iter().position(|e| matches!(e, scanflow::Event::FineStart { .. })).unwrap();
    assert_eq!(events[..first_fine].iter().filter(|e| matches!(e, scanflow::Event::Prescan { .. })).count(), 5);
    let saved: Vec<u32> = events.iter().filter_map(|e| match e { scanflow::Event::FrameDone { frame } => Some(*frame), _ => None }).collect();
    assert_eq!(saved, vec![5, 4, 3, 2, 1]);
    for f in 1..=5 { assert!(std::fs::read_dir(&d).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains(&format!("_F{f:02}.jpg")))); }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn pipeline_scans_while_operator_still_adjusting() {
    use scanflow::{FrameState, Event};
    use std::sync::mpsc::channel;
    let d = std::env::temp_dir().join(format!("sp500-pipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let cfg = scanflow::QuickScanConfig { out_dir: d.clone(), frames: 4, resolution: scanflow::Resolution::Mode0, roll: "p".into(), settle_ms: 200, film_wait_ms: 2000, ..Default::default() };
    let sh = scanflow::new_pipeline(4);
    let (tx, rx) = channel();
    let (sh2, cfg2) = (sh.clone(), cfg.clone());
    let h = std::thread::spawn(move || {
        let mut s = scanflow::Scanner::new(session::EdbClient::new(mock::MockScanner::new().with_fine_delay(150).with_frames_on_strip(4)));
        scanflow::prescan_roll(&mut s, &cfg2, &sh2, &mut |e| { let _ = tx.send(e); }).unwrap();
        let r = scanflow::fine_worker(&mut s, &cfg2, &sh2, &mut |e| { let _ = tx.send(e); }).unwrap();
        (r, s.c.link.t.fine_order.clone(), s.c.link.t.order_violations)
    });
    // wait for the prescan, then confirm out of the worker's way: 4 first, then others later
    loop { if let Event::PrescanDone { .. } = rx.recv().unwrap() { break; } }
    assert!(!scanflow::confirm(&sh, 4, render::Adjust::default()) == false); // roll prescanned: confirm allowed
    // frame 4 is being scanned (or about to) while 3 is not confirmed: worker must report waiting for 3
    let mut saw_wait3 = false; let mut done4_before_confirm3 = false;
    for _ in 0..200 {
        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(Event::FrameDone { frame: 4 }) => done4_before_confirm3 = true,
            Ok(Event::Waiting { frame: 3 }) => { saw_wait3 = true; break; }
            _ => {}
        }
    }
    assert!(saw_wait3 && done4_before_confirm3, "worker should finish 4 and then wait for 3");
    assert_eq!(sh.0.lock().unwrap().frames[2].state, FrameState::Prescanned);
    let adj = render::Adjust::new(2, 0, -1, 3);
    assert!(scanflow::confirm(&sh, 3, adj));
    assert!(!scanflow::confirm(&sh, 3, adj)); // already queued
    assert_eq!(scanflow::confirm_all(&sh), 2); // 2 and 1
    let (n, order, viol) = h.join().unwrap();
    assert_eq!((n, order, viol), (4, vec![4, 3, 2, 1], 0));
    let j = std::fs::read_to_string(d.join(std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).find(|n| n.contains("_F03") && n.ends_with(".json")).unwrap())).unwrap();
    assert!(j.contains("\"frame\": 3") && j.contains("\"c\": 2") && j.contains("\"d\": 3") && j.contains("\"y\": -1"), "{j}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn adjust_changes_render() {
    let pi = packed::PackInfo { xsize: 33, ysize: 8, dummy: 0, planes: 4 };
    let f = mock::MockScanner::synthetic_negative(pi.width(), pi.ysize, 1);
    let sum = |v: &[u16]| v.iter().map(|&x| x as u64).sum::<u64>();
    let base = render::Renderer::render(&render::SimplePositive::for_negative(), &f);
    // +D = darker print (all channels), legacy sign
    let dark = render::Renderer::render(&render::SimplePositive::for_negative().with_adjust(render::Adjust::new(0, 0, 0, 5)), &f);
    assert!(sum(&dark) < sum(&base));
    let light = render::Renderer::render(&render::SimplePositive::for_negative().with_adjust(render::Adjust::new(0, 0, 0, -5)), &f);
    assert!(sum(&light) > sum(&base));
    // +C removes red from the print, leaves G and B unchanged
    let cyan = render::Renderer::render(&render::SimplePositive::for_negative().with_adjust(render::Adjust::new(6, 0, 0, 0)), &f);
    let ch = |v: &[u16], c: usize| v.iter().skip(c).step_by(3).map(|&x| x as u64).sum::<u64>();
    assert!(ch(&cyan, 0) < ch(&base, 0));
    assert_eq!(ch(&cyan, 1), ch(&base, 1));
    assert_eq!(ch(&cyan, 2), ch(&base, 2));
}

#[test]
fn cmyd_step_sizes_and_clamp() {
    let a = render::Adjust::new(1, 0, 0, 1);
    let k = a.key_units_rgb();
    assert_eq!(k, [8 + 15, 15, 15]);
    let d = a.density_rgb();
    // one C click = 8 * 10000/4296 / 512 D = 0.0364 D; one D click = 15 * ... = 0.0682 D
    assert!(((-d[0]) - (23.0 * 10000.0 / 4296.0 / 512.0)).abs() < 1e-6);
    assert!(((-d[1]) - 0.0681957).abs() < 1e-5, "{}", d[1]);
    assert!(((-render::Adjust::new(1, 0, 0, 0).density_rgb()[0]) - 0.0363710).abs() < 1e-5);
    let mut c = render::Adjust::new(10, -10, 0, 0);
    c.bump(0, 1); c.bump(1, -1); c.bump(3, 25);
    assert_eq!((c.c, c.m, c.d), (10.0, -10.0, 10.0));
    assert_eq!(render::Adjust::new(99, 0, 0, -99), render::Adjust { c: 10.0, m: 0.0, y: 0.0, d: -10.0 });
    // scanner 10-bit offset = half the 12-bit hub offset (256 vs 512 codes/D)
    let h = a.hub_offset_rgb(); let sc = a.scanner_offset_rgb();
    assert!((sc[0] * 2.0 - h[0]).abs() < 1e-4);
}

#[test]
fn fractional_adjust_is_continuous() {
    let half = render::Adjust::from_f32(0.5, 0.0, 0.0, 0.0);
    let one = render::Adjust::new(1, 0, 0, 0);
    assert!((half.density_rgb()[0] * 2.0 - one.density_rgb()[0]).abs() < 1e-6);

    let pi = packed::PackInfo { xsize: 33, ysize: 8, dummy: 0, planes: 4 };
    let f = mock::MockScanner::synthetic_negative(pi.width(), pi.ysize, 1);
    let red_sum = |adj: render::Adjust| {
        render::Renderer::render(&render::SimplePositive::for_negative().with_adjust(adj), &f)
            .iter()
            .step_by(3)
            .map(|&x| x as u64)
            .sum::<u64>()
    };
    let r0 = red_sum(render::Adjust::default());
    let r05 = red_sum(half);
    let r1 = red_sum(one);
    assert!(r05 < r0 && r05 > r1, "expected r1 ({r1}) < r0.5 ({r05}) < r0 ({r0})");

    let mut b = render::Adjust::from_f32(1.4, 0.0, 0.0, 0.0);
    b.bump(0, 1);
    assert!((b.c - 2.4).abs() < 1e-6);
    b.bump(0, 20);
    assert_eq!(b.c, 10.0);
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

// ---------------------------------------------------------------- scanner-initiated UPLOAD (0.2.4)

fn idfile_like() -> Vec<u8> {
    sp500_core::idfile::synthetic()
}

#[test]
fn mock_initialize_waits_for_upload_and_host_services_it() {
    let dir = std::env::temp_dir().join(format!("sp500-mock-upload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut blob = idfile_like();
    let mut m = mock::MockScanner::app();
    m.upload = Some(("Luke_U_idfile.bin".into(), blob.clone()));
    blob[sp500_core::idfile::off::SET_DATE..][..4].fill(0); // `initialize(None)` sends zeros
    let mut s = scanflow::Scanner::new(session::EdbClient::new(m));
    s.c.upload_dir = Some(dir.clone());
    s.power_on().unwrap();
    let r = s.initialize(None).expect("INITIALIZE succeeds once the upload is serviced");
    assert_eq!(r.ec, 0x7102);
    assert_eq!(u32::from_be_bytes(r.payload[4..8].try_into().unwrap()), 0);
    assert_eq!(s.c.uploads.len(), 1);
    assert_eq!(s.c.uploads[0].status, 0);
    assert_eq!(std::fs::read(s.c.uploads[0].saved.as_ref().unwrap()).unwrap(), blob);
    assert_eq!(s.c.link.t.upload_replies, vec![(0, "Luke_U_idfile.bin".to_string(), 0x0100_0001)]);
    assert!(s.c.log.lines().iter().any(|l| l.contains("same bytes (consistent)")));
    // IND_STATE arrived first and stayed in the inbox
    assert!(s.c.inbox.iter().any(|e| e.ec == ec::IND_STATE));
    // a second run does not overwrite the first file
    let p2 = sp500_core::upload::save(&dir, "Luke_U_idfile.bin", b"x").unwrap();
    assert!(p2.to_string_lossy().ends_with("upload-Luke_U_idfile.bin.1"), "{p2:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mock_upload_failure_is_reported_to_the_scanner_and_to_the_caller() {
    let mut m = mock::MockScanner::app();
    m.upload = Some(("Luke_U_idfile.bin".into(), idfile_like()));
    m.upload_withhold_data = true; // the scanner never sends the block
    let mut c = session::EdbClient::new(m);
    c.upload_timeout_ms = 150;
    let mut s = scanflow::Scanner::new(c);
    s.power_on().unwrap();
    let r = s.initialize(None);
    assert_eq!(r.unwrap_err(), Error::Device(1), "INITIALIZE status 1 is an error for callers");
    assert_eq!(s.c.link.t.upload_replies.len(), 1);
    assert_eq!(s.c.link.t.upload_replies[0].0, 1, "host answered 0x7128 with status 1 (error)");
    assert!(s.c.uploads[0].error.is_some() && s.c.uploads[0].saved.is_none());
}

#[test]
fn unknown_scanner_request_is_logged_loudly_not_answered() {
    let mut c = session::EdbClient::new(mock::MockScanner::app());
    // inject a scanner-initiated request the host does not know (ec 0x3199 from 0x3201)
    let e = sp500_core::edb::Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, 0x3199, vec![1, 2, 3, 4]);
    let enc = e.encode().unwrap();
    let mut m = sp500_core::lch::LchHeader { lch: 0, kind: sp500_core::lch::LchType::Inline, seq: 0x40, len: enc.len() as u32 }.encode().to_vec();
    m.extend_from_slice(&enc);
    c.link.t.inject_msg(m);
    let got = c.recv_timeout(300).unwrap();
    assert_eq!(got.ec, 0x3199, "delivered to the caller, not swallowed");
    assert_eq!(c.unhandled_requests, vec![(0x3201, 0x3101, 0x3199)]);
    assert!(c.log.lines().iter().any(|l| l.contains("!!! UNHANDLED scanner-initiated request 3201->3101 ec=3199")));
}

#[test]
fn finescan_s2_135_payload_and_7110_reply_and_chidori_decode() {
    use sp500_core::payload::{finescan, Reader};
    use sp500_core::prescan::FineScanReply;

    // Verify all 4 modes of 0x3110 s2_135 match ScanMain 0x434be0 / 0x45bb60 / 0x45bc10
    for (mode, want_flags, want_shots, want_ow, want_oh) in [
        (0u32, 0x040fu32, 1usize, 1751u32, 2599u32),
        (1, 0x080f, 2, 1751, 2600),
        (2, 0x100f, 4, 3502, 5198),
        (3, 0x200f, 8, 3502, 5199),
    ] {
        let p = finescan::s2_135(6, mode);
        assert_eq!(p.len(), finescan::LEN);
        let r = Reader { b: &p };
        assert_eq!(r.u16(0), Some(0x3101));
        assert_eq!(r.u16(2), Some(0x3201));
        assert_eq!(r.u32(finescan::FRAME), Some(6));
        assert_eq!(r.u32(finescan::MODE_FLAGS), Some(want_flags));
        assert_eq!(finescan::ccd_dims_from_payload(&p), Some((1752, 1300)));
        assert_eq!(finescan::mode_from_payload(&p), Some(mode));
        assert_eq!(finescan::shots_for_mode(mode), want_shots);
        assert_eq!(r.u32(finescan::SEL_24), Some(1));
        assert_eq!(r.i32(finescan::F4C), Some(876));
        assert_eq!(r.i32(finescan::F50), Some(1300));
        assert_eq!(r.u32(finescan::F54), Some(want_ow));
        assert_eq!(r.u32(finescan::F58), Some(want_oh));
        assert_eq!(r.u32(finescan::MAGNI), Some(58));
        assert_eq!(r.u32(finescan::SUBSLOT), Some(0));
    }

    // Verify 76-byte 0x7110 FineScanReply decodes both TagArea A (Rectify) and TagArea B (Image)
    let mut rep = vec![0u8; 0x4c];
    rep[0..4].copy_from_slice(&[0x32, 0x01, 0x31, 0x01]);
    rep[0x0c..0x10].copy_from_slice(&6u32.to_be_bytes());
    rep[0x10..0x14].copy_from_slice(&0x0100_0031u32.to_be_bytes());
    rep[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
    rep[0x18..0x1c].copy_from_slice(&423_792u32.to_be_bytes());
    rep[0x2c..0x30].copy_from_slice(&0x0100_0030u32.to_be_bytes());
    rep[0x30..0x34].copy_from_slice(&4u32.to_be_bytes());
    rep[0x34..0x38].copy_from_slice(&12_147_200u32.to_be_bytes());
    let fs = FineScanReply::decode(&rep).unwrap();
    assert!(fs.has_tag_areas());
    assert_eq!((fs.frame, fs.rectify.tag, fs.rectify.size, fs.image.tag, fs.image.nblocks, fs.image.size),
               (6, 0x0100_0031, 423_792, 0x0100_0030, 4, 12_147_200));

    // Verify 4-plane 3x10-bit fine-scan shot0 + chidori_1plane square-pixel reconstruction
    let pi = packed::PackInfo { xsize: 12, ysize: 8, dummy: 0, planes: 4 };
    let src = mock::MockScanner::synthetic_negative(12, 8, 2);
    let raw = packed::pack(&src, &pi, true);
    let out = packed::unpack_finescan_shot0(&raw, 12, 8, true).unwrap();
    assert_eq!((out.w, out.h), (11, 15));
    assert_eq!(out.rgb.len(), 11 * 15 * 3);
    assert!(out.rgb.iter().all(|&v| v <= 1023));
}

#[test]
fn lch_large_read_skips_trailing_zlp_from_512_aligned_transfer() {
    use sp500_core::lch::{LchHeader, LchType};
    use sp500_core::transport::{Pipe, Transport};
    use std::collections::VecDeque;

    struct ZlpTransport {
        msg_in: VecDeque<Vec<u8>>,
        data_in: VecDeque<Vec<u8>>,
    }
    impl Transport for ZlpTransport {
        fn write(&mut self, _pipe: Pipe, data: &[u8], _timeout_ms: u32) -> sp500_core::Result<usize> { Ok(data.len()) }
        fn read(&mut self, pipe: Pipe, max: usize, _timeout_ms: u32) -> sp500_core::Result<Vec<u8>> {
            let q = match pipe { Pipe::MsgIn => &mut self.msg_in, Pipe::DataIn => &mut self.data_in, _ => unreachable!() };
            let mut v = q.pop_front().ok_or(Error::Timeout)?;
            v.truncate(max);
            Ok(v)
        }
    }

    // Transfer 1: exact multiple of 512 B (1024 B), followed by a USB 2.0 Bulk-IN ZLP (0 bytes)
    // queued on EP 0x82, followed by Transfer 2 (500 B). Matches hardware 0.2.17 log line 1485.
    let p1 = vec![0x5au8; 1024];
    let p2 = vec![0x3cu8; 500];
    let t = ZlpTransport {
        msg_in: VecDeque::from([
            LchHeader { lch: 2, kind: LchType::LargeAnnounce, seq: 14, len: p1.len() as u32 }.encode().to_vec(),
            LchHeader { lch: 2, kind: LchType::LargeAnnounce, seq: 15, len: p2.len() as u32 }.encode().to_vec(),
            LchHeader { lch: 2, kind: LchType::LargeAnnounce, seq: 16, len: 100 }.encode().to_vec(),
        ]),
        data_in: VecDeque::from([
            p1.clone(),
            vec![],     // trailing ZLP from Transfer 1
            p2.clone(),
            vec![],     // two consecutive 0-byte reads on Transfer 3 must still fail with Error::Short
            vec![],
        ]),
    };
    let mut link = session::LchLink::new(t);
    assert_eq!(link.recv_timeout(2, 1000).unwrap(), p1);
    assert_eq!(link.recv_timeout(2, 1000).unwrap(), p2);
    assert!(matches!(link.recv_timeout(2, 1000), Err(Error::Short { need: 100, got: 0 })));
}

#[test]
fn lch_large_read_discards_leading_stray_2byte_short_packet() {
    use sp500_core::lch::{LchHeader, LchType};
    use sp500_core::transport::{Pipe, Transport};
    use std::collections::VecDeque;

    struct StrayTransport {
        msg_in: VecDeque<Vec<u8>>,
        data_in: VecDeque<Vec<u8>>,
    }
    impl Transport for StrayTransport {
        fn write(&mut self, _pipe: Pipe, data: &[u8], _timeout_ms: u32) -> sp500_core::Result<usize> { Ok(data.len()) }
        fn read(&mut self, pipe: Pipe, max: usize, _timeout_ms: u32) -> sp500_core::Result<Vec<u8>> {
            let q = match pipe { Pipe::MsgIn => &mut self.msg_in, Pipe::DataIn => &mut self.data_in, _ => unreachable!() };
            let mut v = q.pop_front().ok_or(Error::Timeout)?;
            v.truncate(max);
            Ok(v)
        }
    }

    // Reproduces live SP500 Frame 22 bug: a stray 2-byte FIFO packet (`72 00`) arrived on EP 0x82
    // right before the real 555,264-byte prescan frame, previously shifting all pixels by +2 B = (B,R,G).
    let real_frame = vec![0xA5u8; 555_264];
    let t = StrayTransport {
        msg_in: VecDeque::from([
            LchHeader { lch: 2, kind: LchType::LargeAnnounce, seq: 182, len: real_frame.len() as u32 }.encode().to_vec(),
        ]),
        data_in: VecDeque::from([
            vec![0x72, 0x00],    // stray 2-byte short packet
            real_frame.clone(),  // actual 555,264-byte frame
        ]),
    };
    let mut link = session::LchLink::new(t);
    let got = link.recv_timeout(2, 1000).unwrap();
    assert_eq!(got.len(), real_frame.len());
    assert_eq!(got, real_frame);
}

#[test]
fn rtc_1021_timestamp_encoding_and_clock_replies() {
    use sp500_core::capture::CaptureLog;
    use sp500_core::edb::Edb;
    use sp500_core::lch::{LchHeader, LchType};
    use sp500_core::nn;
    use sp500_core::replay::ReplayScanner;

    // Cross-check exact wire bytes against vmware.log #48/#53 (2026-12-14 Mon 21:49:42)
    // and vmware_recovery.log L2022 (2026-12-15 Tue 00:29:15) [DATA].
    let unix_mon: u64 = 1_797_284_982; // 2026-12-14 21:49:42 UTC
    assert_eq!(
        session::encode_rtc_timestamp_unix(unix_mon),
        [0x07, 0xea, 0x0c, 0x0e, 0x01, 0x00, 0x00, 0x00, 0x15, 0x31, 0x2a, 0x00]
    );
    let unix_tue: u64 = 1_797_294_555; // 2026-12-15 00:29:15 UTC
    assert_eq!(
        session::encode_rtc_timestamp_unix(unix_tue),
        [0x07, 0xea, 0x0c, 0x0f, 0x02, 0x00, 0x00, 0x00, 0x00, 0x1d, 0x0f, 0x00]
    );

    // Feed scanner 0x9020 [1021], CyMain 0x1120 -> 0x1021, and rtcsrv 0x1126 -> 0x1021 under read_only policy.
    let wrap = |seq: u8, e: Edb| {
        let enc = e.encode().unwrap();
        let mut f = LchHeader { lch: 0, kind: LchType::Inline, seq, len: enc.len() as u32 }.encode().to_vec();
        f.extend_from_slice(&enc);
        f
    };
    let frames = vec![
        wrap(1, Edb::new(nn::ROUTER, ids::oid::USB_GWAY, ec::NN_RESOLVE_ROUTE_IND, nn::encode_list(&[nn::pc::RTCSRV]))),
        wrap(2, Edb::new(ids::oid::CY_MAIN, nn::pc::RTCSRV, ec::RTC_GET_TIME, vec![])),
        wrap(3, Edb::new(ids::oid::RTCSRV, nn::pc::RTCSRV, ec::RTC_SYNC, vec![0x30, 0x21, 0x30, 0x00, 0, 0, 0, 0])),
    ];
    let mut c = session::EdbClient::with(ReplayScanner::new(frames), safety::Policy::read_only(), CaptureLog::memory());
    c.listen(100).unwrap();
    assert_eq!(c.rtc_replies, 2);
    assert!(c.unhandled_requests.is_empty());

    let sent: Vec<Edb> = c.link.t.written.iter()
        .filter(|w| w.len() > 8 && w[1] == 1)
        .map(|w| Edb::decode(&w[8..]).unwrap())
        .collect();
    assert_eq!(sent.len(), 3);
    assert_eq!((sent[0].sid, sent[0].did, sent[0].ec, sent[0].payload.as_slice()),
               (nn::ROUTER, nn::pc::USBGWAY, ec::NN_NOTIFY_ROUTE_IND, &[0x10, 0x21, 0, 0][..]));
    assert_eq!((sent[1].sid, sent[1].did, sent[1].ec, sent[1].payload.len()),
               (nn::pc::RTCSRV, ids::oid::CY_MAIN, 0x5120, 12));
    assert_eq!((sent[2].sid, sent[2].did, sent[2].ec, sent[2].payload.len()),
               (nn::pc::RTCSRV, ids::oid::RTCSRV, 0x5126, 20));
    assert_eq!(&sent[2].payload[..8], &[0x30, 0x21, 0x30, 0x00, 0, 0, 0, 0]);
}

#[test]
fn raw_tiff_scales_10bit_to_full_16bit_and_negative_curve_has_rich_blacks() {
    let mut rgb = Vec::with_capacity(64 * 3);
    for i in 0..64u16 {
        let v = (i * 1023) / 63;
        rgb.extend_from_slice(&[v, v, v]);
    }
    let f = packed::Frame10 { w: 8, h: 8, rgb, ir: None };
    let pi = packed::PackInfo { xsize: 8, ysize: 8, dummy: 0, planes: 3 };
    let mut fp = render::FrontierParams::default();
    assert_eq!(fp.orientation, render::Orientation::Rot90Cw, "default orientation must be 90° CW horizontal");
    fp.orientation = render::Orientation::Rot0;
    let out = render::Renderer::render(&render::SimplePositive::for_negative().with_frontier(fp), &f);
    // Low density (~10% of span) must stay rich/dark (not washed out to >30% like naive t^(1/2.2) on log data)
    let low = out[6 * 3] as f32 / 65535.0;
    let mid = out[32 * 3] as f32 / 65535.0;
    let hi = out[62 * 3] as f32 / 65535.0;
    assert!(low < 0.22, "shadow too lifted/washy: {low:.3}");
    assert!((0.40..=0.65).contains(&mid), "midtone out of range: {mid:.3}");
    assert!(hi > 0.92, "highlight too dim: {hi:.3}");

    // Export raw TIFF and verify 10-bit values are scaled to full 16-bit (0..65535) and lossless via >> 6
    let dir = std::env::temp_dir().join("sp500_raw_tiff_scale_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = scanflow::QuickScanConfig { format: scanflow::Format::Png, also_raw: true, out_dir: dir.clone(), ..Default::default() };
    let paths = sp500_core::export::write_frame(&f, &cfg, &dir.join("test_F01"), &pi, 1, render::Adjust::default()).unwrap();
    let raw_tif = paths.iter().find(|p| p.to_string_lossy().ends_with("_raw.tif")).unwrap();
    let tif_bytes = std::fs::read(raw_tif).unwrap();
    let pixel_bytes = &tif_bytes[tif_bytes.len() - 64 * 6..];
    let first = u16::from_le_bytes([pixel_bytes[0], pixel_bytes[1]]);
    let last = u16::from_le_bytes([pixel_bytes[63 * 6], pixel_bytes[63 * 6 + 1]]);
    assert_eq!(first, 0);
    assert_eq!(last, 65535);
    assert_eq!(last >> 6, 1023);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pass_frame_skips_finescan_and_finishes_roll() {
    let dir = std::env::temp_dir().join(format!("sp500_pass_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mock = mock::MockScanner::app();
    let mut s = scanflow::Scanner::new(session::EdbClient::with(mock, safety::Policy { allow_hw: true, ..safety::Policy::read_only() }, capture::CaptureLog::memory()));
    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 3,
        settle_ms: 50,
        film_wait_ms: 100,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(3);
    let mut events = vec![];
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |e| events.push(format!("{e:?}"))).unwrap();

    // Confirm frame 3, PASS frame 2, confirm frame 1
    assert!(scanflow::confirm(&sh, 3, render::Adjust::default()));
    assert!(scanflow::pass_frame(&sh, 2));
    assert!(!scanflow::confirm(&sh, 2, render::Adjust::default()), "passed frame cannot be confirmed");
    assert!(scanflow::confirm(&sh, 1, render::Adjust::default()));

    let mut passed_frames = vec![];
    let mut done_frames = vec![];
    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |e| match e {
        scanflow::Event::FramePassed { frame } => passed_frames.push(frame),
        scanflow::Event::FrameDone { frame } => done_frames.push(frame),
        _ => {}
    }).unwrap();

    assert_eq!(saved, 2);
    assert_eq!(passed_frames, vec![2]);
    assert_eq!(done_frames, vec![3, 1]);
    let st = sh.0.lock().unwrap();
    assert_eq!(st.frames[0].state, scanflow::FrameState::Done);
    assert_eq!(st.frames[1].state, scanflow::FrameState::Skipped);
    assert_eq!(st.frames[2].state, scanflow::FrameState::Done);
    assert!(st.frames[1].outputs.is_empty(), "passed frame must export zero files");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn represcan_payload_and_finescan_shift_match_scanmain() {
    use sp500_core::payload::{finescan, represcan, Reader, ScanMask};

    // Full-frame 135F REPRESCAN_EXECUTION (0x310f, 56 bytes) with +1.50 mm shift (+150 -> wire -150)
    let p_full = represcan::s2_for_mask(ScanMask::Full135, 7, 150);
    assert_eq!(p_full.len(), represcan::LEN);
    let r = Reader { b: &p_full };
    assert_eq!(r.u16(0x00), Some(0x3101));
    assert_eq!(r.u16(0x02), Some(0x3201));
    assert_eq!(r.u32(represcan::JOB_ID), Some(1));
    assert_eq!(r.u32(represcan::FRAME), Some(7));
    assert_eq!(r.u32(represcan::COND_0), Some(0x0207));
    assert_eq!(r.u32(represcan::COND_X0), Some(8));
    assert_eq!(r.u32(represcan::COND_Y0), Some(0));
    assert_eq!(r.u32(represcan::WIDTH), Some(241));
    assert_eq!(r.u32(represcan::HEIGHT), Some(384));
    assert_eq!(r.u32(represcan::RECT_X0), Some(148));
    assert_eq!(r.u32(represcan::RECT_Y0), Some(30));
    assert_eq!(r.u32(represcan::RECT_W), Some(1752));
    assert_eq!(r.u32(represcan::RECT_H), Some(325));
    assert_eq!(r.i32(represcan::SHIFT), Some(150)); // un-negated; Roll 0024 verified (+shift -> Frame N+1 / raw y=383)
    assert_eq!(r.u32(represcan::MAGNI), Some(58));
    assert_eq!(represcan::dims_from_payload(&p_full), Some((241, 384)));
    assert_eq!(represcan::shift_from_payload(&p_full), Some(150));

    // Half-frame 135H now allows full strip-safe shifts beyond ±9/±18 mm (CYA25 clamps to strip bounds)
    let p_half = represcan::s2_for_mask(ScanMask::Half135, 12, -2500);
    assert_eq!(represcan::dims_from_payload(&p_half), Some((241, 212)));
    assert_eq!(represcan::shift_from_payload(&p_half), Some(-2500));

    // FINESCAN_EXECUTION (0x3110 +0x10) carries the exact same un-negated shift (Roll 0024 verified)
    let fs = finescan::s2_with_mask_exp_and_shift(ScanMask::Full135, 7, 1, [100, 200, 300], 1, 150);
    assert_eq!(fs.len(), finescan::LEN);
    let rf = Reader { b: &fs };
    assert_eq!(rf.i32(finescan::F10), Some(150));
    assert_eq!(finescan::shift_from_payload(&fs), Some(150));

    // REPRESCAN_EXECUTION_RES (0x710f, 364 bytes) decodes TagArea A (+0x10) & B (+0x2c)
    let mut rep = vec![0u8; 0x16c];
    rep[0..4].copy_from_slice(&[0x32, 0x01, 0x31, 0x01]);
    rep[0x0c..0x10].copy_from_slice(&7u32.to_be_bytes());
    rep[0x10..0x14].copy_from_slice(&0x0200_0042u32.to_be_bytes());
    rep[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
    rep[0x18..0x1c].copy_from_slice(&555_264u32.to_be_bytes());
    let dec = sp500_core::prescan::Completion::decode(sp500_core::ec::REPRESCAN_EXECUTION | 0x4000, &rep)
        .expect("0x710f must decode as prescan completion");
    assert_eq!(dec.frame, 7);
    assert_eq!(dec.film_end, None);
    assert_eq!(dec.image_area().unwrap().tag, 0x0200_0042);
    assert_eq!(dec.image_area().unwrap().size, 555_264);
}

#[test]
fn v140_mag_0241_roi_auto_center_and_border_inset() {
    use sp500_core::payload::{finescan, ScanMask};
    assert_eq!(finescan::ccd_rect_for_mag(ScanMask::Full135, 85, 0, 0), (16, 16, 2016, 1504));
    assert_eq!(finescan::ccd_rect_for_mag(ScanMask::Full135, 100, 0, 0), (148, 118, 1752, 1300));
    assert_eq!(sp500_core::render::border_inset_for_mag(100), 4);
    assert_eq!(sp500_core::render::border_inset_for_mag(95), 7);
    assert_eq!(sp500_core::render::border_inset_for_mag(85), 10);

    // Off-center active window inside opaque metal mask (> 900) shifted +4 px right, +5 px down
    let (w, h) = (241usize, 384usize);
    let mut rgb = vec![980u16; w * h * 3];
    let (ax0, ay0, aw, ah) = packed::Frame10::prescan_rect_for_ccd_rect(
        ScanMask::Full135,
        ScanMask::Full135.finescan_ccd_rect(),
        w,
        h,
    );
    let dx = 4usize;
    let dy = 5usize;
    for y in (ay0 + dy)..(ay0 + dy + ah).min(h) {
        for x in (ax0 + dx)..(ax0 + dx + aw).min(w) {
            let i = (y * w + x) * 3;
            rgb[i] = 350;
            rgb[i + 1] = 400;
            rgb[i + 2] = 450;
        }
    }
    let f = packed::Frame10 { w, h, rgb, ir: None };
    let (ox, oy) = f.detect_frame_center_offset(ScanMask::Full135);
    assert_eq!(ox, 32, "expected +4px * 8 = +32 CCD X offset, got {ox}");
    assert_eq!(oy, 20, "expected +5px * 4 = +20 CCD Y offset, got {oy}");
}

#[test]
fn v140_af_mode_and_focus_offset_payloads() {
    use sp500_core::payload::{finescan, s2, Reader};
    assert_eq!(scanflow::AfMode::parse("each-film"), Some(scanflow::AfMode::EachFilm));
    assert_eq!(scanflow::AfMode::parse("each-frame"), Some(scanflow::AfMode::EachFrame));
    assert_eq!(scanflow::AfMode::parse("off"), Some(scanflow::AfMode::Off));

    let af_p = s2::af_execution_with_offset(12, -25);
    let r = Reader { b: &af_p };
    assert_eq!(r.i32(0x18), Some(-25));

    let fs_p = finescan::s2_with_rect_exp_shift_af_focus(
        12, 2, (16, 16, 2016, 1504), [400, 700, 1000], 0, 50, true, 15,
    );
    let rf = Reader { b: &fs_p };
    assert_eq!(rf.u32(finescan::F3C), Some(1));
    assert_eq!(rf.i32(finescan::F40), Some(15));
    assert_eq!(rf.i32(finescan::F10), Some(50));
}

#[test]
fn per_frame_shift_is_absolute_without_carryover() {
    let dir = std::env::temp_dir().join(format!("sp500_abs_shift_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let log = capture::CaptureLog::memory();
    let mock = mock::MockScanner::app();
    let mut s = scanflow::Scanner::new(session::EdbClient::with(
        mock,
        safety::Policy { allow_hw: true, ..safety::Policy::read_only() },
        log.clone(),
    ));
    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 3,
        settle_ms: 50,
        film_wait_ms: 100,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(3);
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |_| {}).unwrap();

    // Shift frame 3 by +6.00 mm (+600), leave frame 2 at 0.00 mm, shift frame 1 by -3.00 mm (-300).
    // CYA25 computes Frame_Table[frame].pos + KrmOffSet on every RES_PRS, so each frame must receive
    // its OWN absolute offset with zero cross-frame subtraction/carryover.
    assert!(scanflow::set_frame_shift(&sh, 3, 600));
    assert!(scanflow::set_frame_shift(&sh, 1, -300));
    assert!(scanflow::confirm(&sh, 3, render::Adjust::default()));
    assert!(scanflow::confirm(&sh, 2, render::Adjust::default()));
    assert!(scanflow::confirm(&sh, 1, render::Adjust::default()));

    let mut steps = vec![];
    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |e| {
        if let scanflow::Event::Step(m) = e {
            steps.push(m);
        }
    }).unwrap();
    assert_eq!(saved, 3);
    assert_eq!(
        s.c.link.t.finescan_shifts,
        vec![(3, 600), (2, 0), (1, -300)],
        "CYA25 expects independent per-frame offsets from Frame_Table[frame].pos"
    );
    let f3_step = steps.iter().find(|m| m.contains("Fine scan frame 3")).expect("frame 3 step");
    let f2_step = steps.iter().find(|m| m.contains("Fine scan frame 2")).expect("frame 2 step");
    let f1_step = steps.iter().find(|m| m.contains("Fine scan frame 1")).expect("frame 1 step");
    assert!(f3_step.contains("shift +6.00mm"), "got: {f3_step}");
    assert!(f2_step.contains("shift +0.00mm"), "frame 2 must NOT inherit frame 3 offset, got: {f2_step}");
    assert!(f1_step.contains("shift -3.00mm"), "got: {f1_step}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn large_frame_shift_beyond_18mm_allowed_within_i16_wire_range() {
    use sp500_core::payload::{finescan, represcan, ScanMask};
    for mask in [ScanMask::Full135, ScanMask::Half135] {
        assert_eq!(represcan::max_shift_for_mask(mask), 30_000);
        let rp_pos = represcan::s2_for_mask(mask, 2, 3_800);
        assert_eq!(represcan::shift_from_payload(&rp_pos), Some(3_800));
        let rp_neg = represcan::s2_for_mask(mask, 2, -5_500);
        assert_eq!(represcan::shift_from_payload(&rp_neg), Some(-5_500));
        let rp_clamp = represcan::s2_for_mask(mask, 2, 99_999);
        assert_eq!(represcan::shift_from_payload(&rp_clamp), Some(30_000));
    }
    let fs_pos = finescan::s2_with_rect_exp_shift_af_focus(
        2, 2, (16, 16, 1824, 1368), [400, 700, 1000], 0, 3_800, false, 0,
    );
    assert_eq!(finescan::shift_from_payload(&fs_pos), Some(3_800));
    let fs_neg = finescan::s2_with_rect_exp_shift_af_focus(
        2, 2, (16, 16, 1824, 1368), [400, 700, 1000], 0, -5_500, false, 0,
    );
    assert_eq!(finescan::shift_from_payload(&fs_neg), Some(-5_500));
    let fs_clamp = finescan::s2_with_rect_exp_shift_af_focus(
        2, 2, (16, 16, 1824, 1368), [400, 700, 1000], 0, -99_999, false, 0,
    );
    assert_eq!(finescan::shift_from_payload(&fs_clamp), Some(-30_000));
}

#[test]
fn slide_mode_propagates_film_mode_2_across_all_scanner_commands() {
    use sp500_core::payload::{prescan, s2, Reader};
    let dir = std::env::temp_dir().join(format!("sp500_slide_mode_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut mock = mock::MockScanner::app();
    mock.frames_on_strip = 2;
    let mut s = scanflow::Scanner::new(session::EdbClient::with(
        mock,
        safety::Policy { allow_hw: true, ..safety::Policy::read_only() },
        capture::CaptureLog::memory(),
    ));
    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        film: scanflow::FilmType::ColorPos,
        frames: 2,
        settle_ms: 50,
        film_wait_ms: 100,
        s2_mode_init: true,
        rtscan_intake: true,
        af_before_finescan: true,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(2);
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |_| {}).unwrap();
    assert!(scanflow::confirm(&sh, 2, render::Adjust::default()));
    assert!(scanflow::confirm(&sh, 1, render::Adjust::default()));
    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |_| {}).unwrap();
    assert_eq!(saved, 2);

    // WRT_MODE (0x3130): final entry carries film_mode = 2 (lower u16)
    let wrt_film_modes: Vec<u16> = s.c.link.t.wrt_modes.iter().map(|&w| (w & 0xffff) as u16).collect();
    assert!(wrt_film_modes.contains(&2), "WRT_MODE must include film_mode=2 for ColorPos, got: {:?}", wrt_film_modes);
    assert_eq!(s.c.link.t.rtscan_film_modes, vec![2], "RTSCAN_EXECUTION 0x3107 +0x08 must send 2");
    assert_eq!(s.c.link.t.af_film_modes, vec![2], "AF_EXECUTION 0x3106 +0x0c must send 2");
    let pre = s.c.link.t.prescan_payloads.last().expect("prescan payload");
    assert_eq!(prescan::film_mode_from_payload(pre), Some(2), "PRESCAN_EXECUTION 0x310c +0x08 must send 2");

    // Also verify B&W negative uses wire mode 3
    let rt_bw = s2::rtscan_execution_for_mask_and_film(sp500_core::payload::ScanMask::Full135, scanflow::FilmType::BwNeg.wire_mode());
    assert_eq!(Reader { b: &rt_bw }.u32(0x08), Some(3));
    let af_bw = s2::af_execution_with_film_and_offset(1, scanflow::FilmType::BwNeg.wire_mode(), 0);
    assert_eq!(Reader { b: &af_bw }.u32(0x0c), Some(3));
    let pre_bw = prescan::s2_for_mask_and_film(sp500_core::payload::ScanMask::Half135, scanflow::FilmType::BwNeg.wire_mode());
    assert_eq!(prescan::film_mode_from_payload(&pre_bw), Some(3));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn controller_apply_film_mode_persists_across_mask_switch() {
    use sp500_core::{controller::{Arming, ScannerController, StartupOptions}, payload::ScanMask};
    let mut mock = mock::MockScanner::app();
    mock.film_on_init = false;
    let mut ctl = ScannerController::from_transport(
        mock,
        safety::Policy { allow_hw: true, ..safety::Policy::read_only() },
        capture::CaptureLog::memory(),
        Arming { allow_hw: true, start_app: false },
    );
    let opts = StartupOptions {
        listen_ms: 20,
        calibrate: false,
        ..Default::default()
    };
    let rep = ctl.startup(&opts, &mut |_| {});
    assert!(rep.initialized, "startup failed: {:?}", rep.summary);

    ctl.arming.allow_hw = true;
    ctl.scanner.c.policy.allow_hw = true;
    ctl.apply_film_mode(ScanMask::Full135, scanflow::FilmType::ColorPos).unwrap();
    assert_eq!(ctl.active_film, scanflow::FilmType::ColorPos);
    assert_eq!(ctl.scanner.c.link.t.wrt_modes.last().map(|&w| (w & 0xffff) as u16), Some(2));

    // Switching mask afterward must NOT clobber active_film back to 1 (ColorNeg)
    ctl.apply_mask_and_calibrate(ScanMask::Half135, false).unwrap();
    let last = *ctl.scanner.c.link.t.wrt_modes.last().unwrap();
    assert_eq!((last >> 16) as u16, ScanMask::Half135.wrt_mode_mask_word());
    assert_eq!((last & 0xffff) as u16, 2);
}

#[test]
fn v140_reversible_pass_and_confirm_batch() {
    let dir = std::env::temp_dir().join(format!("sp500_rev_pass_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mock = mock::MockScanner::app();
    let mut s = scanflow::Scanner::new(session::EdbClient::with(
        mock,
        safety::Policy { allow_hw: true, ..safety::Policy::read_only() },
        capture::CaptureLog::memory(),
    ));
    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 3,
        settle_ms: 50,
        film_wait_ms: 100,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(3);
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |_| {}).unwrap();

    // Reversible pass before worker skips past it
    assert!(scanflow::pass_frame(&sh, 2));
    assert_eq!(sh.0.lock().unwrap().frames[1].state, scanflow::FrameState::Passed);
    assert!(scanflow::unpass_frame(&sh, 2));
    assert_eq!(sh.0.lock().unwrap().frames[1].state, scanflow::FrameState::Adjusting);

    // Atomic batch commit: F3 confirm, F2 pass, F1 confirm
    let (q, p) = scanflow::confirm_batch(&sh, &[
        (3, render::Adjust::default(), None, false),
        (2, render::Adjust::default(), None, true),
        (1, render::Adjust::default(), None, false),
    ]);
    assert_eq!((q, p), (2, 1));
    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |_| {}).unwrap();
    assert_eq!(saved, 2);
    // Once worker committed F2 to Skipped, unpass_frame must refuse
    assert_eq!(sh.0.lock().unwrap().frames[1].state, scanflow::FrameState::Skipped);
    assert!(!scanflow::unpass_frame(&sh, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v140_force_cancel_ejects_film() {
    let dir = std::env::temp_dir().join(format!("sp500_cancel_eject_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mock = mock::MockScanner::app();
    let mut s = scanflow::Scanner::new(session::EdbClient::with(
        mock,
        safety::Policy { allow_hw: true, ..safety::Policy::read_only() },
        capture::CaptureLog::memory(),
    ));
    let cfg = scanflow::QuickScanConfig {
        out_dir: dir.clone(),
        frames: 3,
        settle_ms: 50,
        film_wait_ms: 100,
        ..Default::default()
    };
    let sh = scanflow::new_pipeline(3);
    scanflow::prescan_roll(&mut s, &cfg, &sh, &mut |_| {}).unwrap();
    scanflow::request_cancel(&sh);
    let mut steps = vec![];
    let saved = scanflow::fine_worker(&mut s, &cfg, &sh, &mut |e| {
        if let scanflow::Event::Step(m) = e {
            steps.push(m);
        }
    }).unwrap();
    assert_eq!(saved, 0);
    assert!(
        steps.iter().any(|m| m.contains("FILMEJECT")),
        "expected FILMEJECT on cancel, steps: {steps:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wrt_mode_fixed_feed_and_split_vertical_centering() {
    let p_auto = payload::s2::wrt_mode_for_mask_and_feed(payload::ScanMask::Full135, 1, false);
    assert_eq!(p_auto.len(), 16);
    assert_eq!(u16::from_be_bytes([p_auto[8], p_auto[9]]), 0);
    let p_fixed = payload::s2::wrt_mode_for_mask_and_feed(payload::ScanMask::Half135, 2, true);
    assert_eq!(p_fixed.len(), 16);
    assert_eq!(u16::from_be_bytes([p_fixed[4], p_fixed[5]]), 3);
    assert_eq!(u16::from_be_bytes([p_fixed[6], p_fixed[7]]), 2);
    assert_eq!(u16::from_be_bytes([p_fixed[8], p_fixed[9]]), 1);

    // 100% (16base) absorbs explicit Menu 0420 offset in CCD ROI (ScanMain 0x45be20 subtracts offset),
    // while keeping STD_SCAN_RANGE immune to auto-centering (auto residual routes cleanly to motor).
    let mut cfg100 = scanflow::QuickScanConfig::default();
    cfg100.mag_rate_pct = 100;
    cfg100.mask_offset_y_001mm = -125; // -(-1.25 mm) -> +48 CCD Y lines
    let (abs_m, mot_m) = cfg100.split_vertical_centering((0, 0));
    assert_eq!(abs_m, 48);
    assert_eq!(mot_m, 0);

    cfg100.mask_offset_y_001mm = 0;
    cfg100.auto_center_frame = true;
    let (abs100, mot100) = cfg100.split_vertical_centering((0, 48));
    assert_eq!(abs100, 0);
    assert_eq!(mot100, 125); // 48 / 0.3840855 = 124.97 -> 125 (1.25 mm)

    // 85% (Bobach) has y0 pinned at 16..=16, so 100% of dy_ccd routes cleanly to motor shift
    let mut cfg85 = scanflow::QuickScanConfig::default();
    cfg85.mag_rate_pct = 85;
    cfg85.auto_center_frame = true;
    let (abs85, mot85) = cfg85.split_vertical_centering((0, 40));
    assert_eq!(abs85, 0);
    // 40 / 38.4 * 100 = 104 (1.04 mm)
    assert_eq!(mot85, 104);
    let (abs85_neg, mot85_neg) = cfg85.split_vertical_centering((0, -40));
    assert_eq!(abs85_neg, 0);
    assert_eq!(mot85_neg, -104);

    // With auto_center_frame disabled, detected offset is ignored
    cfg85.auto_center_frame = false;
    assert_eq!(cfg85.split_vertical_centering((0, 40)), (0, 0));
}

#[test]
fn lch_large_read_data_in_timeout_fails_fast_instead_of_spinning() {
    use sp500_core::lch::{LchHeader, LchType};
    use sp500_core::transport::{Pipe, Transport};
    use std::collections::VecDeque;
    use std::time::Instant;

    struct DataInTimeoutTransport {
        msg_in: VecDeque<Vec<u8>>,
    }
    impl Transport for DataInTimeoutTransport {
        fn write(&mut self, _pipe: Pipe, data: &[u8], _timeout_ms: u32) -> sp500_core::Result<usize> {
            Ok(data.len())
        }
        fn read(&mut self, pipe: Pipe, _max: usize, _timeout_ms: u32) -> sp500_core::Result<Vec<u8>> {
            match pipe {
                Pipe::MsgIn => self.msg_in.pop_front().ok_or(Error::Timeout),
                Pipe::DataIn => Err(Error::Timeout),
                _ => unreachable!(),
            }
        }
    }

    let t = DataInTimeoutTransport {
        msg_in: VecDeque::from([
            LchHeader { lch: 2, kind: LchType::LargeAnnounce, seq: 9, len: 21_904 }.encode().to_vec(),
        ]),
    };
    let mut link = session::LchLink::new(t);
    let t0 = Instant::now();
    let res = link.recv_timeout(2, 10_000);
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 1_000,
        "DataIn timeout after LargeAnnounce ACK must fail fast, took {elapsed:?}"
    );
    match res {
        Err(Error::Io(msg)) => assert!(
            msg.contains("EP 0x82 DataIn timeout"),
            "unexpected error message: {msg}"
        ),
        other => panic!("expected Err(Error::Io(\"EP 0x82 DataIn timeout...\")), got {other:?}"),
    }
}
