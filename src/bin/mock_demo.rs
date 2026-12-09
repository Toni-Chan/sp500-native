//! End-to-end demo against the mock: USBGW entry, PWRON, INITIALIZE, PRESCAN, read one DTM block,
//! decode and write `out/mock_prescan.tiff` + `.json`.
use sp500_core::{calib::Calibration, decode, ec, ids, mock::MockScanner, payload::Builder, session::EdbClient, tiff};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut c = EdbClient::new(MockScanner::new());
    let o = ids::oid::PC_SCANMAIN; let g = ids::oid::GMB_MAIN;
    let r = c.request(ids::oid::USB_GWAY, ec::USBGW_ENTRY, vec![0; 0xc])?; println!("{} ok", ec::name(r.ec));
    let r = c.request(g, ec::PWRON, Builder::new(o, g).finish())?; println!("{} len={}", ec::name(r.ec), r.payload.len());
    let i = c.recv()?; println!("indication {} len={}", ec::name(i.ec), i.payload.len());
    let r = c.request(g, ec::INITIALIZE, Builder::new(o, g).pad_to(0x24).finish())?; println!("{} len={}", ec::name(r.ec), r.payload.len());
    let r = c.request(g, ec::PRESCAN_EXECUTION, Builder::new(o, g).pad_to(0x40).finish())?; println!("{} len={}", ec::name(r.ec), r.payload.len());
    let i = c.recv()?; println!("indication {} len={}", ec::name(i.ec), i.payload.len());
    let blk = c.link.recv(ids::lch_index::DTM_DATA_LOW)?;
    let (w, h) = (64, 48);
    let f = decode::unpack(&blk, w, h, decode::ByteOrder::Big, decode::Layout::Interleaved, true)?;
    let px: Vec<u16> = f.rgb.iter().map(|&v| decode::to_u16_full(v)).collect();
    std::fs::create_dir_all("out")?;
    tiff::write_rgb16(std::fs::File::create("out/mock_prescan.tiff")?, w as u32, h as u32, &px, "sp500-native mock prescan (synthetic)")?;
    let cal = Calibration { unit_serial: "MOCK".into(), mode: "prescan".into(), width: w as u32, height: h as u32, bit_depth_source: 12,
        encoding: "unknown".into(), byte_order: "big".into(), notes: vec!["synthetic data from MockScanner".into()], ..Default::default() };
    std::fs::write("out/mock_prescan.json", cal.to_json())?;
    println!("wrote out/mock_prescan.tiff ({} bytes block)", blk.len());
    Ok(())
}
