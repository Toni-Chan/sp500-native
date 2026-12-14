//! Synthetic USBPcap pcapng (no real capture data) for `pcapimport`.
use sp500_core::pcapimport;

fn blk(bt: u32, body: &[u8]) -> Vec<u8> {
    let pad = (4 - body.len() % 4) % 4;
    let len = (12 + body.len() + pad) as u32;
    let mut v = bt.to_le_bytes().to_vec();
    v.extend(len.to_le_bytes());
    v.extend(body);
    v.extend(std::iter::repeat(0).take(pad));
    v.extend(len.to_le_bytes());
    v
}
fn rec(ts_us: u64, dev: u16, ep: u8, transfer: u8, completion: bool, data: &[u8]) -> Vec<u8> {
    let mut h = vec![];
    h.extend(27u16.to_le_bytes());
    h.extend(0u64.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h.extend(9u16.to_le_bytes());
    h.push(if completion { 1 } else { 0 });
    h.extend(1u16.to_le_bytes());
    h.extend(dev.to_le_bytes());
    h.push(ep);
    h.push(transfer);
    h.extend((data.len() as u32).to_le_bytes());
    h.extend(data);
    let mut b = (0u32).to_le_bytes().to_vec();
    b.extend(((ts_us >> 32) as u32).to_le_bytes());
    b.extend((ts_us as u32).to_le_bytes());
    b.extend((h.len() as u32).to_le_bytes());
    b.extend((h.len() as u32).to_le_bytes());
    b.extend(h);
    blk(6, &b)
}
fn frame(seq: u8, sid: u16, did: u16, ec: u16, p: &[u8]) -> Vec<u8> {
    let mut f = vec![0, 1, seq, 0];
    f.extend(((6 + p.len()) as u32).to_be_bytes());
    f.extend(sid.to_be_bytes()); f.extend(did.to_be_bytes()); f.extend(ec.to_be_bytes()); f.extend((p.len() as u16).to_be_bytes());
    f.extend(p);
    f
}

#[test]
fn synthetic_usbpcap_roundtrip() {
    let mut f = blk(0x0a0d_0d0a, &[0x4d, 0x3c, 0x2b, 0x1a, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    let mut idb = vec![249, 0, 0, 0];
    idb.extend(65535u32.to_le_bytes());
    f.extend(blk(1, &idb));
    // device 5 on the bus: device descriptor VID 04cb PID 6121 (completion of control IN)
    let mut dd = vec![18, 1, 0, 2, 0xff, 0, 0xff, 64];
    dd.extend(0x04cbu16.to_le_bytes()); dd.extend(0x6121u16.to_le_bytes()); dd.extend([0, 1, 0, 0, 0, 1]);
    f.extend(rec(0, 5, 0x80, 2, true, &dd));
    // other device 9: bulk traffic that must be left out by default
    f.extend(rec(1000, 9, 0x81, 3, true, &[1, 2, 3, 4, 5, 6, 7, 8]));
    // scanner announce, host ack, host notify, scanner ack
    let ann = frame(1, 2, 0x3053, 0x9021, &[0x30, 0x30, 0, 0]);
    f.extend(rec(2_000_000, 5, 0x84, 3, false, &[]));
    f.extend(rec(2_000_100, 5, 0x84, 3, true, &ann));
    f.extend(rec(2_000_200, 5, 3, 3, false, &[0, 3, 1, 0, 0, 0, 0, 12]));
    f.extend(rec(2_000_300, 5, 3, 3, true, &[]));
    let ntf = frame(0, 2, 0x1053, 0x9021, &[0x31, 0x01, 0, 0]);
    f.extend(rec(3_000_000, 5, 3, 3, false, &ntf));
    f.extend(rec(3_000_100, 5, 3, 3, true, &[]));
    let c = pcapimport::parse(&f).unwrap();
    assert_eq!(c.linktypes, vec![249]);
    assert_eq!(c.packets, 8);
    let im = pcapimport::import(&c, None);
    assert_eq!(im.dev_vidpid.get(&(1, 5)), Some(&(0x04cb, 0x6121)));
    assert_eq!(im.xfers.len(), 3, "{:?}", im.xfers);
    assert!(!im.xfers[0].out && im.xfers[0].data == ann);
    assert!(im.xfers[2].out && im.xfers[2].data == ntf);
    let log = pcapimport::to_capture_log(&c, &im, "synthetic");
    let t = sp500_core::replay::parse_capture(&log);
    assert_eq!(t.len(), 3);
    let tl = pcapimport::timeline(&im).join("\n");
    assert!(tl.contains("ec=9021"), "{tl}");
    // explicit device selection
    let im9 = pcapimport::import(&c, Some(9));
    assert_eq!(im9.xfers.len(), 1);
}
