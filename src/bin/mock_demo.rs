//! Runs the Quick scan flow against the in-memory mock scanner and writes one frame to ./out.
use sp500_core::{mock, scanflow, session};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut s = scanflow::Scanner::new(session::EdbClient::new(mock::MockScanner::new()));
    let cfg = scanflow::QuickScanConfig { out_dir: "out".into(), frames: 1, also_raw: true, format: scanflow::Format::Tiff16, roll: "mock".into(), settle_ms: 200, film_wait_ms: 2000, ..Default::default() };
    s.link_up()?;
    let n = scanflow::quick_scan(&mut s, &cfg, &mut |e| match e { scanflow::Event::Prescan { frame, img, .. } => println!("prescan {frame}: {}x{}", img.w, img.h), e => println!("{e:?}") })?;
    println!("{n} frame(s) written to out/");
    Ok(())
}
