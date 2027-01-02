//! sp500-probe: bring-up and diagnostics for the Fujifilm Frontier SP500 over USB (WinUSB/IOKit/usbfs).
//! Read-only by default. Every USB transfer is hex-logged to a capture file.
use sp500_core::capture::{CaptureLog, Logged};
use sp500_core::handshake::{self, Outcome, ProbeOptions};
use sp500_core::safety::Policy;
use sp500_core::scanflow::{self, Event, Format, FilmType, QuickScanConfig, Resolution, Scanner};
use sp500_core::session::EdbClient;
use sp500_core::transport::Transport;
use sp500_core::{capture, controller, ids, mock, packed, usb};
use std::path::PathBuf;

const HELP: &str = "sp500-probe - Fujifilm Frontier SP500 (USB 04CB:6121) bring-up tool

USAGE:
  sp500-probe list                     list USB devices (read-only, opens nothing)
  sp500-probe info   [opts]            open the scanner, print descriptors/speed (sends nothing)
  sp500-probe linkup [opts]            link-up only: announce host object 0x3101, ask for the scanner's
                                       object list (routing only), then log every
                                       unsolicited scanner message for --listen seconds (default 10)
  sp500-probe probe  [opts]            step-by-step handshake: listen, routing, firmware stage,
                                       loader version query, read-only status
  sp500-probe decode <capture.log>     analyse a capture log offline (opens no USB device)
  sp500-probe decode-pcap <file.pcapng> [--device <addr>] [--pcap-out <capture.log>] [--timeline <file.txt>]
                                       convert a Wireshark/USBPcap capture (link type 249) of the scanner
                                       into our capture-log format, then analyse it like `decode`.
                                       --device picks one USB device address (default: every address
                                       whose device descriptor says 04CB:6121, else all). Offline.
  sp500-probe idfile <upload-Luke_U_idfile.bin> [--compare <other.bin>]
                                       decode the unit ID file the scanner uploads during INITIALIZE
                                       (offline; the file is unit-specific - do not publish it)
  sp500-probe rerender <scan.bin> [--out <dir>] [--format jpg|tif|png] [--raw] [--film neg|pos|bw]
                                       re-render a saved raw fine-scan (.bin) or prescan (.bin) offline
                                       using the current rendering pipeline (opens no USB device)
  sp500-probe calibrate [opts]         scanner white calibration (SCANNERCORRECT 0x311a, mode 1 for 135F
                                       or mode 3 for --mask 135h). Auto-resumes if initialized; refused if film loaded.
  sp500-probe scan   [opts] --allow-hw quick scan: prescan roll forward, then fine scan N..1 (moves hardware)
  sp500-probe roll   [opts]            unified Frontier SP500 roll workflow:
                                       1) Connects cleanly from scratch (auto-boots Loader if needed),
                                       2) Automatically resumes if already initialized (e.g. after accidental close),
                                          otherwise powers on carrier & initializes,
                                       3) Optionally runs white calibration if --calibrate is passed (carrier empty),
                                       4) Configures roll settings & folder (locked after prescan until export ends),
                                       5) Prompts \"INSERT FILM NOW\" -> whole-roll intake prescan -> reverse fine
                                          scans N..1 -> eject (default on --loop, or pass --eject).
  --calibrate           (roll) run Frontier startup white calibration (SCANNERCORRECT 0x311a) on connect
                        (keep carrier empty; safely skipped if film is detected)
  --insert-timeout <sec> (roll) how long to wait for the film after INSERT FILM NOW (default 180)
  (roll) while waiting, press Enter once the film has been taken in to start the intake prescan
                                       even if the scanner did not report the film
  --force-prescan-on-timeout (roll) if no film was reported and Enter was not pressed before
                                       --insert-timeout, start the intake prescan anyway
  --warmup <sec>        (roll) read-only wait after readiness, like the Fujifilm warm-up (default 0;
                        or use --watch)
  --prescan-only        (roll) stop cleanly after the intake prescan (saves decoded prescan thumbnails to
                        --out and skips fine scans; optionally ejects with --eject)
  --no-rtscan           (roll/scan/probe) skip the S2 RTSCAN bracket (0x3107/0x3109/0x310a) around 0x311b+0x311d
  --no-s2-mode          (roll/scan/probe) skip the S2 mode setup (0x3130 WRT_MODE and 0xb38a sk0 start)
  --no-af               (roll/scan) skip post-prescan AF_EXECUTION (0x3106) before reverse fine scans
  --af each-film|each-frame|off   Menu 0323 autofocus mode (default each-film)
  --mag <50..200>       Menu 0241 print magnification rate in percent (default 100; 85 = Bobach/wide border)
  --loop                (roll) stay connected after each roll (no re-init) and loop for the next strip
                        (implies --eject; names rolls <roll>_1, <roll>_2, ... until Ctrl+C)

OPTIONS:
  --listen <sec>        passive listen time (probe S3 default 3, linkup default 10)
  --start-app           (probe) if the scanner is in its loader stage, send 0x1077 to loader_boot
                        0x3031 to start the application firmware (what the legacy software does),
                        then reconnect. No carrier/lamp command is sent by this step.
  --allow-hw            allow commands that move/energise hardware (PWRON, INITIALIZE, scans)
  --prescan             (probe) after INITIALIZE, if the carrier reports ready (identified, powered,
                        no link error) or film is detected, prescan frame 1 and pull the image over
                        DTM (needs --allow-hw). Never sent while the carrier reports a link error.
  --prescan-force       prescan even if no carrier/film report was seen (not recommended; still
                        refused on a carrier link error)
  --no-carrier-init     (probe/scan) do NOT send the carrier power-on 0x3493 + feed lengths 0x3440
                        between PWRON and INITIALIZE (0.2.5 behaviour; the carrier then stays unpowered)
  --afc-feed <full,half> 135 auto-carrier feed lengths for 0x3440 (default 3810,1940 = the Frontier
                        controller's registry; clamped to 3600..4000 / 1900..2000 like ScanMain)
  --watch <sec>         (probe) read-only diagnostic: after S7c (or after S6 without --allow-hw) log
                        every state / carrier / message / film indication for <sec> seconds. Sends
                        nothing and never powers the scanner off; stop any time with Ctrl+C.
  --settle <sec>        after INITIALIZE listen this long, read-only (default 8)
  --film-wait <sec>     then wait up to this long for a carrier/film report (default 30)
  --init-from-idfile <f> INITIALIZE parameters as ScanMain builds them from a saved ID file of THIS
                        unit (operation-time counters + SetDate echoed). Default: all zero (0.2.4 behaviour)
  --dry-run             log the EDBs that would be sent, send nothing (after link-up steps)
  --payload-file <f>    payloads captured from XP: lines '<ec hex> <payload hex>'
  --log-dir <dir>       capture log folder (default: ~/Library/Logs/SP500Native on macOS, sp500-logs next to exe elsewhere)
  --allow-full-speed    do not refuse a Full-Speed (USB 1.1) link
  --no-int              do not poll interrupt endpoint 0x85
  --index <n>           pick the n-th SP500 if several are connected (default 0)
  --mock                use the built-in simulated scanner instead of USB
  --mock-resumed        simulated scanner already powered & initialized (tests crash-restart resume)
  --mock-loader         simulated scanner that starts in its loader stage (like the first hardware run)
  --mock-silent         simulated loader-stage scanner that already announced in an earlier session
                        and sends no announcement (like the 0.2.1 hardware runs)
  --quiet               do not echo the capture log to the console
 scan options:
  --out <dir> (default ./scans)  --roll <name>  --frames <n> (default 6)
  --format jpg|tif|png (default jpg)  --quality <1-100> (default 92)  --raw
  --mode 0|1|2|3 (FINESCAN mode bit, default 1; used when --def native)  --def native|1base|4base|16base|10x15|12x18 (default native)  --film neg|pos|bw  --mask 135f|135h|135xpan (default 135f)  --eject
  --ir off|low|normal|high   IR dust & scratch removal strength (default normal; auto-off for bw)
  --no-auto-exp              disable per-frame FineKoryo LED exposure in 0x3110 & PreFine LUT reconciliation
  --scene normal|cloudy|backlight|strobe   Frontier light-weighting / subject metering preset (default normal)
  --tone standard|all-soft|soft|hard|all-hard|highlight-soft|highlight-hard|shadow-soft|shadow-hard|rp
  --highlight <-10..10>      manual highlight contrast/rolloff (negative = recover/soft, default 0)
  --shadow <-10..10>         manual shadow contrast/lift (negative = lift shadows, default 0)
  --hypertone auto|off|low|normal|high     Image Intelligence local shadow/highlight recovery (default auto)
  --sharpness <-3..3>        luminance-only Hyper-Sharpness (Frontier Low3..Normal(0)..High3; -3 = off)
  --grain-suppress <0..3>    Hyper-Sharpness film-grain deadzone (default 2)
  --saturation <-9..9>       Frontier VividLevel saturation adjustment (default 0)
  --over-under off|low|normal|high         automatic over/under-exposure recovery (default normal)
  --awb-high                 high AWB neutralization for mixed tungsten/fluorescent lighting
  --no-skin-weight           disable skin-tone exposure weighting and warm skin rolloff
  --channel fuji|kodak|standard|slide|bw   Frontier film channel color palette (default fuji)
  --monotone off|bw|sepia1|sepia2|C,M,Y    monotone / sepia / custom CMY (-99..99) toning
  --rotate 0|90|180|270      lossless clockwise image rotation (default 0)
  --cmyd <C,M,Y,D>           operator Frontier C/M/Y/D keys in -10..10 (e.g. 0,0,0,-1)
  --camera <name>            taking camera body for EXIF & default roll folder (e.g. 'Contax G2')
  --lens <name>              taking lens for EXIF & default roll folder (e.g. 'Planar 45mm f/2')
  --film-stock <name>        film stock name for EXIF & default roll folder (e.g. 'Portra 400')
  --roll-folder <name>       custom output subfolder name for this roll (overrides R001_YYYYMMDD_...)
  --roll-id <n>              starting incrementing roll ID (default: auto-detected next R001.. in --out)
  --no-roll-subfolder        write frames directly into --out instead of --out/<roll_folder>/
  --prescan-kind first-then-normal|normal|fast   which prescan request (default first-then-normal)
  --exp-intake 3112     experiment: after 0x311b send 0xb138 then FIRST_PRESCAN 0x3112 (+4 = 1) instead of 0x310c
  --geom <xsize,ysize,dummy,planes>   image geometry override for decoding blocks
";

struct Args { mock_silent: bool, mock_loader: bool, mock_resumed: bool, calibrate: bool, cmd: String, file: Option<PathBuf>, start_app: bool, listen: Option<u32>, allow_hw: bool, prescan: bool, dry_run: bool, payload_file: Option<PathBuf>, log_dir: Option<PathBuf>,
              allow_fs: bool, no_int: bool, index: usize, mock: bool, quiet: bool, out: PathBuf, roll: String, frames: u32, format: Format,
              quality: u8, raw: bool, mode: Resolution, output_def: scanflow::OutputDefinition, film: FilmType, mask: sp500_core::payload::ScanMask, eject: bool, geom: Option<packed::PackInfo>, pk: scanflow::PrescanKind,
              compare: Option<PathBuf>, settle: u32, film_wait: u32, prescan_force: bool, init_from: Option<PathBuf>,
              no_carrier_init: bool, afc_feed: (u16, u16), watch: u32, insert_timeout: u32, warmup: u32, force_timeout: bool, exp_intake: bool,
              prescan_only: bool, no_rtscan: bool, no_s2_mode: bool, no_af: bool, af_mode: scanflow::AfMode, mag_rate_pct: u16, loop_rolls: bool,
              ir: packed::IrScratchStrength, no_auto_exp: bool,
              frontier: sp500_core::render::FrontierParams, adjust: sp500_core::render::Adjust,
              camera: String, lens: String, film_stock: String, roll_folder: Option<String>,
              roll_id: Option<u32>, no_roll_subfolder: bool }

fn parse() -> Result<Args, String> {
    let mut a = Args { mock_silent: false, mock_loader: false, mock_resumed: false, calibrate: false, cmd: String::new(), file: None, start_app: false, listen: None, allow_hw: false, prescan: false, dry_run: false, payload_file: None, log_dir: None, allow_fs: false,
                       no_int: false, index: 0, mock: false, quiet: false, out: PathBuf::from("scans"), roll: "roll".into(), frames: 6, format: Format::Jpeg,
                       quality: 92, raw: false, mode: Resolution::Mode1, output_def: scanflow::OutputDefinition::Native, film: FilmType::ColorNeg, mask: sp500_core::payload::ScanMask::Full135, eject: false, geom: None, pk: scanflow::PrescanKind::FirstThenNormal, exp_intake: false,
                       compare: None, settle: 8, film_wait: 30, prescan_force: false, init_from: None,
                       no_carrier_init: false, afc_feed: (3810, 1940), watch: 0, insert_timeout: 180, warmup: 0, force_timeout: false,
                       prescan_only: false, no_rtscan: false, no_s2_mode: false, no_af: false, af_mode: scanflow::AfMode::EachFilm, mag_rate_pct: 100, loop_rolls: false,
                       ir: packed::IrScratchStrength::Normal, no_auto_exp: false,
                       frontier: sp500_core::render::FrontierParams::default(), adjust: sp500_core::render::Adjust::default(),
                       camera: String::new(), lens: String::new(), film_stock: String::new(), roll_folder: None,
                       roll_id: None, no_roll_subfolder: false };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        let mut val = |n: &str| it.next().ok_or(format!("{n} needs a value"));
        match x.as_str() {
            "-h" | "--help" | "help" => { print!("{HELP}"); std::process::exit(0); }
            "--listen" => a.listen = Some(val("--listen")?.parse().map_err(|_| "bad --listen")?),
            "--start-app" => a.start_app = true,
            "--allow-hw" => a.allow_hw = true,
            "--calibrate" => a.calibrate = true,
            "--prescan" => a.prescan = true,
            "--dry-run" => a.dry_run = true,
            "--prescan-force" => a.prescan_force = true,
            "--force-prescan-on-timeout" => a.force_timeout = true,
            "--prescan-only" => a.prescan_only = true,
            "--no-rtscan" => a.no_rtscan = true,
            "--no-s2-mode" => a.no_s2_mode = true,
            "--no-af" => { a.no_af = true; a.af_mode = scanflow::AfMode::Off; }
            "--af" => a.af_mode = scanflow::AfMode::parse(&val("--af")?)
                .ok_or_else(|| "unknown --af mode (use each-film|each-frame|off)".to_string())?,
            "--mag" => {
                let m: u16 = val("--mag")?.parse().map_err(|_| "bad --mag (expected 50..200)")?;
                a.mag_rate_pct = m.clamp(50, 200);
            }
            "--no-auto-exp" => a.no_auto_exp = true,
            "--ir" => {
                let s = val("--ir")?;
                a.ir = packed::IrScratchStrength::from_str_opt(&s).ok_or_else(|| format!("unknown --ir strength {s} (use off|low|normal|high)"))?;
            }
            "--scene" => a.frontier.scene = sp500_core::render::SceneMode::parse(&val("--scene")?)?,
            "--tone" => a.frontier.tone = sp500_core::render::TonePreset::parse(&val("--tone")?)?,
            "--highlight" => a.frontier.highlight = val("--highlight")?.parse::<i32>().map_err(|_| "bad --highlight")?.clamp(-10, 10) as i8,
            "--shadow" => a.frontier.shadow = val("--shadow")?.parse::<i32>().map_err(|_| "bad --shadow")?.clamp(-10, 10) as i8,
            "--hypertone" => a.frontier.hypertone = sp500_core::render::HypertoneLevel::parse(&val("--hypertone")?)?,
            "--sharpness" => a.frontier.sharpness = val("--sharpness")?.parse::<i32>().map_err(|_| "bad --sharpness")?.clamp(-3, 3) as i8,
            "--grain-suppress" => a.frontier.grain_suppress = val("--grain-suppress")?.parse::<u8>().map_err(|_| "bad --grain-suppress")?.min(3),
            "--saturation" => a.frontier.saturation = val("--saturation")?.parse::<i32>().map_err(|_| "bad --saturation")?.clamp(-9, 9) as i8,
            "--over-under" => a.frontier.over_under = sp500_core::render::ExposureCorrection::parse(&val("--over-under")?)?,
            "--awb-high" => a.frontier.awb_high = true,
            "--no-skin-weight" => a.frontier.skin_weight = false,
            "--green-shift" => a.frontier.green_shift = true,
            "--no-green-shift" => a.frontier.green_shift = false,
            "--channel" => a.frontier.film_channel = sp500_core::render::FilmChannel::parse(&val("--channel")?)?,
            "--monotone" => a.frontier.monotone = sp500_core::render::MonotoneMode::parse(&val("--monotone")?)?,
            "--rotate" => a.frontier.orientation = sp500_core::render::Orientation::from_degrees(val("--rotate")?.parse().map_err(|_| "bad --rotate")?)?,
            "--cmyd" => {
                let v: Vec<f32> = val("--cmyd")?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() != 4 { return Err("--cmyd needs C,M,Y,D (4 numbers in -10..10)".into()); }
                a.adjust = sp500_core::render::Adjust::from_f32(v[0], v[1], v[2], v[3]);
            }
            "--camera" => a.camera = val("--camera")?,
            "--lens" => a.lens = val("--lens")?,
            "--film-stock" => a.film_stock = val("--film-stock")?,
            "--roll-folder" => a.roll_folder = Some(val("--roll-folder")?),
            "--roll-id" => a.roll_id = Some(val("--roll-id")?.parse().map_err(|_| "bad --roll-id")?),
            "--no-roll-subfolder" => a.no_roll_subfolder = true,
            "--loop" => { a.loop_rolls = true; a.eject = true; }
            // 0.2.15 experiment: intake with 0xb138 + FIRST_PRESCAN_EXECUTION 0x3112 instead of 0x310c
            "--exp-intake" => a.exp_intake = match val("--exp-intake")?.as_str() { "3112" => true, f => return Err(format!("unknown --exp-intake value {f} (only 3112)")) },
            "--no-carrier-init" => a.no_carrier_init = true,
            "--watch" => a.watch = val("--watch")?.parse().map_err(|_| "bad --watch")?,
            "--insert-timeout" => a.insert_timeout = val("--insert-timeout")?.parse().map_err(|_| "bad --insert-timeout")?,
            "--warmup" => a.warmup = val("--warmup")?.parse().map_err(|_| "bad --warmup")?,
            "--afc-feed" => { let v: Vec<u16> = val("--afc-feed")?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                              if v.len() != 2 { return Err("--afc-feed needs full,half".into()); }
                              a.afc_feed = (v[0], v[1]); }
            "--settle" => a.settle = val("--settle")?.parse().map_err(|_| "bad --settle")?,
            "--film-wait" => a.film_wait = val("--film-wait")?.parse().map_err(|_| "bad --film-wait")?,
            "--init-from-idfile" => a.init_from = Some(val("--init-from-idfile")?.into()),
            "--compare" => a.compare = Some(val("--compare")?.into()),
            // decode-pcap options: read again from std::env::args() by the decode-pcap command
            "--device" | "--timeline" => { let _ = val("--device")?; }
            "--pcap-out" => { let _ = val("--device")?; }
            "--payload-file" => a.payload_file = Some(val("--payload-file")?.into()),
            "--log-dir" => a.log_dir = Some(val("--log-dir")?.into()),
            "--allow-full-speed" => a.allow_fs = true,
            "--no-int" => a.no_int = true,
            "--index" => a.index = val("--index")?.parse().map_err(|_| "bad --index")?,
            "--mock" => a.mock = true,
            "--mock-resumed" => { a.mock = true; a.mock_resumed = true; }
            "--mock-loader" => { a.mock = true; a.mock_loader = true; }
            "--mock-silent" => { a.mock = true; a.mock_loader = true; a.mock_silent = true; }
            "--quiet" => a.quiet = true,
            "--out" => a.out = val("--out")?.into(),
            "--roll" => a.roll = val("--roll")?,
            "--frames" => a.frames = val("--frames")?.parse().map_err(|_| "bad --frames")?,
            "--format" => a.format = match val("--format")?.as_str() { "jpg" | "jpeg" => Format::Jpeg, "tif" | "tiff" => Format::Tiff16, "png" => Format::Png, f => return Err(format!("unknown format {f}")) },
            "--quality" => a.quality = val("--quality")?.parse().map_err(|_| "bad --quality")?,
            "--raw" => a.raw = true,
            "--mode" => a.mode = Resolution::ALL[val("--mode")?.parse::<usize>().map_err(|_| "bad --mode")?.min(3)],
            "--def" => a.output_def = scanflow::OutputDefinition::parse(&val("--def")?)
                .ok_or_else(|| "unknown --def (use native|1base|4base|16base|10x15|12x18)".to_string())?,
            "--full-gate" => {
                eprintln!("warning: --full-gate is deprecated and ignored (use Format Management mag_rate_pct instead)");
            }
            "--film" => a.film = match val("--film")?.as_str() { "neg" => FilmType::ColorNeg, "pos" => FilmType::ColorPos, "bw" => FilmType::BwNeg, f => return Err(format!("unknown film {f}")) },
            "--mask" => a.mask = sp500_core::payload::ScanMask::parse(&val("--mask")?)
                .ok_or_else(|| "unknown --mask (use 135f, 135h, or 135xpan)".to_string())?,
            "--eject" => a.eject = true,
            "--prescan-kind" => a.pk = match val("--prescan-kind")?.as_str() { "first-then-normal" => scanflow::PrescanKind::FirstThenNormal, "normal" => scanflow::PrescanKind::AllNormal, "fast" => scanflow::PrescanKind::AllFast, f => return Err(format!("unknown prescan kind {f}")) },
            "--geom" => { let v: Vec<usize> = val("--geom")?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                          if v.len() != 4 { return Err("--geom needs xsize,ysize,dummy,planes".into()); }
                          a.geom = Some(packed::PackInfo { xsize: v[0], ysize: v[1], dummy: v[2], planes: v[3] }); }
            c if !c.starts_with('-') && a.cmd.is_empty() => a.cmd = c.to_string(),
            c if !c.starts_with('-') && a.file.is_none() => a.file = Some(c.into()),
            o => return Err(format!("unknown argument {o} (see --help)")),
        }
    }
    if a.cmd.is_empty() { a.cmd = "probe".into(); }
    Ok(a)
}

fn default_log_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Logs").join("SP500Native");
        }
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("sp500-logs"))).unwrap_or_else(|| PathBuf::from("sp500-logs"))
}

fn open(a: &Args, log: &CaptureLog) -> Result<Box<dyn Transport + Send>, String> {
    let is_probe = a.cmd == "probe" || a.cmd == "linkup" || a.cmd == "info";
    if a.mock {
        log.note("backend: MOCK (simulated scanner, no USB)");
        if is_probe {
            println!("[OK     ] S0-S2 mock backend (no USB)");
        } else {
            println!("[OK     ] Connected simulated SP500 backend");
        }
        let mut m = if a.mock_resumed {
            mock::MockScanner::app_already_initialized().with_upload_demo()
        } else if a.mock_silent {
            mock::MockScanner::loader_silent()
        } else if a.mock_loader {
            mock::MockScanner::loader().with_upload_demo()
        } else {
            mock::MockScanner::app().with_upload_demo()
        };
        if a.cmd == "roll" {
            m.film_on_init = false;
            m.film_insert_after_prompt = Some(std::time::Duration::from_millis(1500));
        }
        return Ok(Box::new(Logged::new(m, log.clone())));
    }
    let opts = usb::OpenOptions { allow_full_speed: a.allow_fs, poll_interrupt: !a.no_int, index: a.index };
    match usb::UsbScanner::open(&opts, log.clone()) {
        Ok((s, rep)) => {
            if is_probe {
                println!("[OK     ] S0 enumerate 04CB:6121  (confidence: high [DATA])");
                println!("[OK     ] S1 open + claim interface 0, speed {}  (confidence: high)", rep.speed);
                for w in &rep.warnings { println!("           WARNING: {w}"); }
                for (ep, t, mp) in &rep.endpoints { println!("           endpoint {ep:#04x} {t} maxpkt {mp}"); }
                println!("[OK     ] S2 reader on EP 0x84{}  (confidence: high [CODE])", if a.no_int { "" } else { " + read-only poller on EP 0x85" });
            } else {
                println!("[OK     ] USB SP500 (04CB:6121) opened ({})", rep.speed);
                for w in &rep.warnings { println!("           WARNING: {w}"); }
            }
            Ok(Box::new(s))
        }
        Err(e) => {
            println!("[FAILED ] open SP500 USB device: {e:?}");
            Err(format!("{e:?}"))
        }
    }
}

fn main() {
    let a = match parse() { Ok(a) => a, Err(e) => { eprintln!("error: {e}\n\n{HELP}"); std::process::exit(2); } };
    if a.cmd == "list" {
        match usb::list() {
            Ok(v) => {
                if v.is_empty() { println!("no USB devices visible"); }
                for d in v { println!("{} {:04x}:{:04x} bus {} addr {:3} speed {:<8} usb {:04x} class {:02x} {} {}", if d.is_sp500 { "*SP500*" } else { "       " },
                    d.vid, d.pid, d.bus, d.addr, d.speed, d.usb_version, d.class, d.manufacturer.unwrap_or_default(), d.product.unwrap_or_default()); }
            }
            Err(e) => { eprintln!("list failed: {e:?}"); std::process::exit(1); }
        }
        return;
    }
    if a.cmd == "rerender" {
        let Some(f) = &a.file else { eprintln!("rerender needs a .bin file path"); std::process::exit(2); };
        let bytes = match std::fs::read(f) { Ok(b) => b, Err(e) => { eprintln!("cannot read {}: {e}", f.display()); std::process::exit(1); } };
        let (frame, pi, roll_base) = if bytes.starts_with(b"II*\0") {
            let (w, h, px16) = sp500_core::tiff::read_rgb16(&bytes)
                .unwrap_or_else(|e| { eprintln!("raw TIFF decode failed: {e}"); std::process::exit(1); });
            // Raw SP500 archival TIFFs store 10-bit sensor codes scaled via `(c << 6) | (c >> 4)`;
            // recover exact 10-bit codes via `v >> 6` (or raw if already <= 1023).
            let max_v = px16.iter().copied().max().unwrap_or(0);
            let rgb10: Vec<u16> = if max_v > 1023 { px16.iter().map(|&v| v >> 6).collect() } else { px16 };
            println!("loaded raw 16-bit TIFF {w}x{h} (max_raw={max_v})");
            let fr = packed::Frame10 { w, h, rgb: rgb10, ir: None };
            let pi = packed::PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
            (fr, pi, None)
        } else if bytes.len() == sp500_core::payload::prescan::DEFAULT_BYTES
            || bytes.len() == sp500_core::payload::prescan::HALF_BYTES
        {
            let (pw, ph) = if bytes.len() == sp500_core::payload::prescan::HALF_BYTES {
                (sp500_core::payload::prescan::HALF_WIDTH, sp500_core::payload::prescan::HALF_HEIGHT)
            } else {
                (sp500_core::payload::prescan::DEFAULT_WIDTH, sp500_core::payload::prescan::DEFAULT_HEIGHT)
            };
            let raw = packed::unpack_u16le_rgb(&bytes, pw, ph)
                .unwrap_or_else(|e| { eprintln!("prescan decode failed: {e:?}"); std::process::exit(1); });
            let rb = if a.film == FilmType::ColorNeg {
                sp500_core::render::RollBaseDensity::estimate_from_prescans(&[&raw], true, 1.08)
            } else {
                None
            };
            let fr = raw.crop_135_prescan_active();
            let pi = packed::PackInfo { xsize: fr.w, ysize: fr.h, dummy: 0, planes: 3 };
            (fr, pi, rb)
        } else {
            let (cw, ch) = a.geom.map(|g| (g.xsize, g.ysize)).unwrap_or_else(|| {
                let (_, _, mw, mh) = a.mask.finescan_ccd_rect();
                (mw as usize, mh as usize)
            });
            let shot_bytes = packed::PackInfo { xsize: cw, ysize: ch, dummy: 0, planes: 4 }.total_bytes();
            let avail_shots = if shot_bytes > 0 { bytes.len() / shot_bytes } else { 1 };
            let auto_mode = if std::env::args().any(|x| x == "--mode") {
                a.mode as u32
            } else if avail_shots >= 4 {
                2
            } else if avail_shots >= 2 {
                1
            } else {
                0
            };
            let eff_ir = if a.film == FilmType::BwNeg { packed::IrScratchStrength::Off } else { a.ir };
            let (fr, ir_stats) = packed::unpack_finescan(&bytes, cw, ch, auto_mode, eff_ir, true)
                .unwrap_or_else(|e| { eprintln!("finescan decode ({cw}x{ch}, mode {auto_mode}) failed: {e:?}"); std::process::exit(1); });
            if eff_ir != packed::IrScratchStrength::Off {
                println!(
                    "decoded mode {auto_mode} ({avail_shots} shot(s)) -> {}x{}, IR dust/scratch ({}): cleaned {} / {} px ({:.3}%)",
                    fr.w, fr.h, eff_ir.label(), ir_stats.detected_pixels, ir_stats.total_pixels, ir_stats.fraction_pct
                );
            } else {
                println!("decoded mode {auto_mode} ({avail_shots} shot(s)) -> {}x{} (IR dust removal off)", fr.w, fr.h);
            }
            let pi = packed::PackInfo { xsize: cw, ysize: ch, dummy: 0, planes: 4 };
            (fr, pi, None)
        };
        let out_dir = if std::env::args().any(|x| x == "--out") { a.out.clone() } else { f.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| a.out.clone()) };
        if let Err(e) = std::fs::create_dir_all(&out_dir) { eprintln!("cannot create {}: {e}", out_dir.display()); std::process::exit(1); }
        let stem_name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "rerender".into());
        let stem = out_dir.join(&stem_name);
        let roll_id = a.roll_id.unwrap_or(1);
        let meta = scanflow::RollMeta {
            roll_id,
            camera: a.camera.clone(),
            lens: a.lens.clone(),
            film_stock: a.film_stock.clone(),
            folder_override: a.roll_folder.clone(),
            use_roll_subfolder: false,
            ..Default::default()
        };
        let cfg = QuickScanConfig { format: a.format, jpeg_quality: a.quality, also_raw: a.raw, film: a.film, mask: a.mask, output_def: a.output_def, out_dir, frontier: a.frontier, meta, ..Default::default() };
        match sp500_core::export::write_frame_with_base(&frame, &cfg, &stem, &pi, 1, a.adjust, roll_base) {
            Ok(paths) => { for p in paths { println!("wrote {}", p.display()); } }
            Err(e) => { eprintln!("render failed: {e}"); std::process::exit(1); }
        }
        return;
    }
    if a.cmd == "decode" {
        let Some(f) = &a.file else { eprintln!("decode needs a capture log path"); std::process::exit(2); };
        let text = match std::fs::read_to_string(f) { Ok(t) => t, Err(e) => { eprintln!("cannot read {}: {e}", f.display()); std::process::exit(1); } };
        let an = sp500_core::replay::analyse(&text);
        for l in &an.lines { println!("{l}"); }
        println!("\n=== ANALYSIS ===");
        for l in an.summary() { println!("{l}"); }
        return;
    }
    if a.cmd == "decode-pcap" {
        let args: Vec<String> = std::env::args().collect();
        let opt = |k: &str| args.iter().position(|x| x == k).and_then(|i| args.get(i + 1).cloned());
        let Some(f) = &a.file else { eprintln!("decode-pcap needs a .pcapng/.pcap path"); std::process::exit(2); };
        let bytes = match std::fs::read(f) { Ok(b) => b, Err(e) => { eprintln!("cannot read {}: {e}", f.display()); std::process::exit(1); } };
        let cap = match sp500_core::pcapimport::parse(&bytes) { Ok(c) => c, Err(e) => { eprintln!("{}: {e}", f.display()); std::process::exit(1); } };
        let dev = opt("--device").map(|d| d.trim_start_matches("0x").parse::<u16>().unwrap_or_else(|_| { eprintln!("bad --device"); std::process::exit(2) }));
        let im = sp500_core::pcapimport::import(&cap, dev);
        println!("packets {}  link type {:?}  snaplen {:?}  truncated packets {}", cap.packets, cap.linktypes, cap.snaplen, cap.truncated_packets);
        for ((b, d), n) in &im.devices {
            let (t0, t1) = im.dev_span[&(*b, *d)];
            println!("  bus {b} device {d}: {n} records, +{:.3}..+{:.3} s{}", t0 - cap.records.first().map(|r| r.ts).unwrap_or(0.0), t1 - cap.records.first().map(|r| r.ts).unwrap_or(0.0),
                im.dev_vidpid.get(&(*b, *d)).map(|(v, p)| format!("  VID {v:04x} PID {p:04x}")).unwrap_or_default());
        }
        println!("converted transfers: {}  endpoints: {}  control records skipped: {}  short payloads: {}  failed completions: {}", im.xfers.len(),
            im.endpoints.iter().map(|(e, n)| format!("{e:02x}:{n}")).collect::<Vec<_>>().join(" "), im.control_records, im.short_payloads, im.cancelled);
        let log = sp500_core::pcapimport::to_capture_log(&cap, &im, &f.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default());
        let out = opt("--pcap-out").map(PathBuf::from).unwrap_or_else(|| { let mut p = f.clone(); p.set_extension("log"); p });
        match std::fs::write(&out, &log) { Ok(()) => println!("capture log written to: {}  (keep it private if the capture holds unit data)", out.display()),
            Err(e) => eprintln!("cannot write {}: {e}", out.display()) }
        let tl = sp500_core::pcapimport::timeline(&im);
        println!("\n=== TIMELINE ===");
        for l in &tl { println!("{l}"); }
        if let Some(t) = opt("--timeline") { let _ = std::fs::write(&t, tl.join("\n") + "\n"); }
        println!("\n=== ANALYSIS ===");
        let an = sp500_core::replay::analyse(&log);
        for l in &an.lines { println!("{l}"); }
        for l in an.summary() { println!("{l}"); }
        return;
    }
    if a.cmd == "idfile" {
        let Some(f) = &a.file else { eprintln!("idfile needs a file path"); std::process::exit(2); };
        let load = |p: &PathBuf| -> sp500_core::idfile::IdFile {
            let b = std::fs::read(p).unwrap_or_else(|e| { eprintln!("cannot read {}: {e}", p.display()); std::process::exit(1); });
            sp500_core::idfile::IdFile::decode(&b).unwrap_or_else(|e| { eprintln!("{}: {e}", p.display()); std::process::exit(1); })
        };
        let x = load(f);
        println!("Unit ID file {} (layout: docs/UNIT_IDFILE.md; unit-specific data - do not publish)", f.display());
        for l in x.describe() { println!("{l}"); }
        if let Some(c) = &a.compare {
            let y = load(c);
            let d = x.compare(&y);
            println!("\n=== compare with {} ===", c.display());
            if d.is_empty() { println!("identical field by field"); } else { for l in d { println!("{l}"); } }
        }
        return;
    }
    let init_params = match &a.init_from {
        None => None,
        Some(p) => match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| sp500_core::idfile::IdFile::decode(&b)) {
            Ok(f) => Some(f),
            Err(e) => { eprintln!("--init-from-idfile {}: {e}", p.display()); std::process::exit(2); }
        },
    };
    let dir = a.log_dir.clone().unwrap_or_else(default_log_dir);
    let log = match CaptureLog::create(&dir, &a.cmd) { Ok(l) => l, Err(e) => { eprintln!("cannot create log in {}: {e}", dir.display()); std::process::exit(1); } };
    log.set_echo(!a.quiet);
    log.note(format!("sp500-probe {} cmd={} args={:?}", env!("CARGO_PKG_VERSION"), a.cmd, std::env::args().collect::<Vec<_>>()));
    println!("capture log: {}", log.path().unwrap().display());
    let t = match open(&a, &log) { Ok(t) => t, Err(_) => { finish(&log, false); } };
    if a.cmd == "info" { log.note("info: done (nothing sent)"); drop(t); finish(&log, true); }

    let unified_hw = matches!(a.cmd.as_str(), "roll" | "calibrate");
    let policy = Policy {
        allow_hw: a.allow_hw || unified_hw || (a.mock && a.cmd == "scan"),
        dry_run: a.dry_run,
        allow_boot: a.start_app || unified_hw,
    };
    if a.cmd == "linkup" {
        let mut c = EdbClient::with(t, policy, log.clone());
        let ms = a.listen.unwrap_or(10) * 1000;
        println!("--- link-up only: sends nn routing EDBs (0x9021 {{3101,0}}, 0x9020 resolves for ffff/3030/3201) and answers route resolves for 0x3101; nothing else ---");
        let res = handshake::linkup(&mut c, ms, &mut |r| handshake::print_step(r));
        let ok = res.iter().all(|r| r.outcome != Outcome::Failed);
        log.note(format!("summary: {}", res.iter().map(|r| format!("{}={}", r.id, r.outcome.tag())).collect::<Vec<_>>().join(" ")));
        drop(c); finish(&log, ok);
    }
    let mut client = EdbClient::with(t, policy, log.clone());
    let mut payloads = Default::default();
    if let Some(p) = &a.payload_file {
        match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| scanflow::load_payload_file(&s)) {
            Ok(m) => { log.note(format!("payload file {}: {} entries", p.display(), m.len())); payloads = m; }
            Err(e) => { eprintln!("payload file: {e}"); finish(&log, false); }
        }
    }
    let _ = &mut client;
    if let Some(f) = &init_params {
        let mut p = vec![0x31, 0x01, 0x32, 0x01];
        p.extend_from_slice(&f.initialize_params());
        log.note(format!("INITIALIZE parameters from ID file of unit {} (ScanMain-style echo): {}", f.serial, capture::hex(&p)));
        payloads.insert(sp500_core::ec::INITIALIZE, p);
    }
    let init_roll_id = a.roll_id.unwrap_or_else(|| scanflow::next_roll_id(&a.out));
    let roll_meta = scanflow::RollMeta {
        roll_id: init_roll_id,
        camera: a.camera.clone(),
        lens: a.lens.clone(),
        film_stock: a.film_stock.clone(),
        folder_override: a.roll_folder.clone(),
        use_roll_subfolder: a.cmd == "roll" && !a.no_roll_subfolder,
        ..Default::default()
    };
    let mut scan_cfg = QuickScanConfig { film: a.film, mask: a.mask, resolution: a.mode, output_def: a.output_def, format: a.format, jpeg_quality: a.quality, also_raw: a.raw, out_dir: a.out.clone(),
                                     roll: a.roll.clone(), frames: a.frames, eject_at_end: a.eject, geom_override: a.geom, prescan_kind: a.pk, payloads: payloads.clone(),
                                     settle_ms: a.settle * 1000, film_wait_ms: a.film_wait * 1000, prescan_force: a.prescan_force,
                                     carrier_init: !a.no_carrier_init, afc_feed: a.afc_feed, exp_intake_first_prescan: a.exp_intake,
                                     rtscan_intake: !a.no_rtscan, s2_mode_init: !a.no_s2_mode, af_before_finescan: !a.no_af,
                                     af_mode: a.af_mode, mag_rate_pct: a.mag_rate_pct,
                                     auto_lightexp: !a.no_auto_exp, ir_scratch: a.ir, frontier: a.frontier, meta: roll_meta, ..Default::default() };
    let init_serial = init_params.as_ref().map(|f| f.serial);
    let arming = controller::Arming { allow_hw: policy.allow_hw, start_app: policy.allow_boot };
    let mut ctl = controller::ScannerController::new(Scanner::new(client), arming);
    match a.cmd.as_str() {
        "probe" => {
            if a.prescan && !a.allow_hw { println!("note: --prescan ignored without --allow-hw"); }
            let o = ProbeOptions { listen_ms: a.listen.unwrap_or(3) * 1000, allow_hw: a.allow_hw, prescan: a.prescan, start_app: a.start_app, scan: scan_cfg.clone(), watch_ms: a.watch * 1000, ..Default::default() };
            println!("--- probe steps (nothing that moves hardware is sent{}{}) ---", if a.allow_hw { " except S7/S8, --allow-hw given" } else { "" },
                     if a.start_app { "; --start-app: S5c may start the application firmware" } else { "" });
            let mut res = ctl.probe(&o, &mut |r| handshake::print_step(r));
            let dropped = res.iter().any(|r| r.id == "S5c" && r.outcome == Outcome::Partial);
            let first_len = res.len();
            let mut reconnected = false;
            if dropped && !a.mock {
                drop(ctl);
                println!("\n--- reconnecting after application start (up to 60 s) ---");
                log.note("reconnect after 0x1077");
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let mut t2 = None;
                for _ in 0..60 {
                    if let Ok(t) = open(&a, &log) { t2 = Some(t); break; }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                let Some(t2) = t2 else { println!("[FAILED ] scanner did not come back on USB within 60 s"); finish(&log, false); };
                reconnected = true;
                ctl = controller::ScannerController::new(Scanner::new(EdbClient::with(t2, policy, log.clone())), arming);
                let o2 = ProbeOptions { start_app: false, ..o.clone() };
                res.extend(ctl.probe(&o2, &mut |r| handshake::print_step(r)));
            }
            if reconnected {
                // the application came up after re-enumeration: S5c (start application) succeeded [DATA 0.2.2]
                let second = res[first_len..].to_vec();
                controller::ScannerController::<Box<dyn Transport + Send>>::confirm_start_app(&mut res[..first_len], &second, ctl.scanner.c.remote_oids.contains(&ids::oid::GMB_MAIN));
            }
            println!("\n=== SUMMARY ===");
            let mut lines = vec![];
            for (i, r) in res.iter().enumerate() {
                let phase = if reconnected { if i < first_len { "[before reconnect]" } else { "[after reconnect] " } } else { "" };
                lines.push(format!("{:<8} {:<4} {:<19} {}", r.outcome.tag(), r.id, phase, r.title));
            }
            for l in &lines { println!("{l}"); }
            let last_ok = res.iter().rev().find(|r| r.outcome == Outcome::Ok).map(|r| r.id).unwrap_or("S2");
            let failed = res.iter().find(|r| r.outcome == Outcome::Failed);
            match failed { Some(f) => println!("stopped at {} ({}); last successful step {last_ok}", f.id, f.title),
                           None => println!("all attempted steps completed; last successful step {last_ok}") }
            let note: Vec<String> = res.iter().enumerate().map(|(i, r)| format!("{}={}{}", r.id, r.outcome.tag(),
                if reconnected { if i < first_len { "(before)" } else { "(after)" } } else { "" })).collect();
            log.note(format!("summary: {}", note.join(" | ")));
            let s = &ctl.scanner;
            for u in &s.c.uploads {
                match &u.saved {
                    Some(p) => println!("scanner UPLOAD '{}' ({} bytes, reply status {}) saved to: {}\n  (unit-specific data - keep it, do not publish or commit it; the capture log also holds a hex dump)", u.name, u.bytes.len(), u.status, p.display()),
                    None => println!("scanner UPLOAD '{}' was NOT stored (reply status {}, {})", u.name, u.status, u.error.clone().unwrap_or_default()),
                }
            }
            if let (Some(want), Some(id4)) = (init_serial, s.c.unit_id4) {
                let got = sp500_core::idfile::serial_from_pwron_id4(id4);
                if got != want { println!("WARNING: --init-from-idfile is from unit {want} but this scanner reports {got}"); }
            }
            for (sid, _, e) in &s.c.unhandled_requests { println!("WARNING: scanner request {sid:04x} ec {e:04x} {} was not answered (see capture log)", sp500_core::ec::name(*e)); }
            drop(ctl); finish(&log, failed.is_none());
        }
        "roll" => {
            use std::io::Write;
            let startup_opts = controller::StartupOptions {
                scan: scan_cfg.clone(),
                calibrate: a.calibrate,
                auto_start_app: true,
                listen_ms: a.listen.unwrap_or(2) * 1000,
            };
            println!("--- starting Frontier SP500 (auto-boot / auto-resume{}) ---", if a.calibrate { " + white calibration" } else { "" });
            let mut rep = ctl.startup(&startup_opts, &mut |r| {
                println!("[{:<7}] {:<5} {} — {}", r.outcome.tag(), r.id, r.title, r.detail);
            });
            if rep.needs_reconnect {
                drop(ctl);
                println!("\n--- booting scanner firmware; waiting for USB reconnect (up to 60 s) ---");
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let mut t2 = None;
                for _ in 0..60 { if let Ok(t) = open(&a, &log) { t2 = Some(t); break; } std::thread::sleep(std::time::Duration::from_secs(1)); }
                let Some(t2) = t2 else { println!("[FAILED ] scanner did not reappear on USB within 60 s"); finish(&log, false); };
                ctl = controller::ScannerController::new(Scanner::new(EdbClient::with(t2, policy, log.clone())), arming);
                rep = ctl.startup(&controller::StartupOptions { auto_start_app: false, ..startup_opts }, &mut |r| {
                    println!("[{:<7}] {:<5} {} — {}", r.outcome.tag(), r.id, r.title, r.detail);
                });
            }
            if !rep.initialized {
                println!("startup did not complete: {}", rep.summary);
                drop(ctl); finish(&log, false);
            }
            println!("startup: {}", rep.summary);
            if a.watch.max(a.warmup) > 0 {
                let ms = a.watch.max(a.warmup) * 1000;
                println!("--- warm-up / watch ({} s, read-only) ---", ms / 1000);
                let _ = ctl.watch(ms);
            }
            if let Some(rd) = &rep.readiness { println!("readiness: {}", rd.summary()); }
            if rep.readiness.as_ref().map_or(false, |r| r.needs_carrier_recovery()) {
                println!("\n==================================================");
                let rec = ctl.reidentify_carrier(scan_cfg.mask, true, a.insert_timeout * 1000, &mut |m| {
                    println!("  >>> {m} <<<");
                    println!("  waiting up to {} s for the carrier to be re-seated and recognised...", a.insert_timeout);
                    let _ = std::io::stdout().flush();
                });
                println!("==================================================\n");
                match rec {
                    Ok(rd) => println!("carrier recovered: {}", rd.summary()),
                    Err(e) => {
                        println!("stopped at startup: {e:?}");
                        drop(ctl); finish(&log, false);
                    }
                }
            }
            let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
            let prompting_next = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            {
                // 0.2.12 / 0.2.24: single stdin reader; Enter during film wait confirms film,
                // while lines entered between rolls adjust next-roll settings and folder name.
                let fc = ctl.film_confirm_handle();
                let p_flag = prompting_next.clone();
                std::thread::spawn(move || {
                    use std::io::BufRead;
                    let stdin = std::io::stdin();
                    for line in stdin.lock().lines() {
                        let Ok(s) = line else { break; };
                        if p_flag.load(std::sync::atomic::Ordering::SeqCst) {
                            let _ = line_tx.send(s);
                        } else if fc.confirm() {
                            println!("  film confirmed by Enter");
                            let _ = std::io::Write::flush(&mut std::io::stdout());
                        }
                    }
                });
            }
            let mut ok = true;
            if ctl.scanner.is_mfc() {
                let date = sp500_core::export::local_date();
                let goal_dir = scan_cfg.effective_out_dir(&date);
                println!("\n=== MFC-10AR Manual Film Carrier Mode -> {} ===", goal_dir.display());
                if let Err(e) = ctl.configure(&scan_cfg) {
                    println!("configure failed: {e:?}");
                    drop(ctl);
                    finish(&log, false);
                }
                let sh = scanflow::new_pipeline(scan_cfg.frames);
                let align = scanflow::new_frame_align();
                let al_in = align.clone();
                std::thread::spawn(move || {
                    use std::io::BufRead;
                    let stdin = std::io::stdin();
                    for line in stdin.lock().lines() {
                        let Ok(s) = line else { break; };
                        let t = s.trim();
                        if t.eq_ignore_ascii_case("q") || t.eq_ignore_ascii_case("done") || t.eq_ignore_ascii_case("finish") {
                            scanflow::align_finish_roll(&al_in);
                            break;
                        }
                        scanflow::align_confirm(&al_in);
                    }
                });
                let emit = &mut |e: Event| match e {
                    Event::Step(m) => println!("  {m}"),
                    Event::Warn(m) => println!("  WARNING: {m}"),
                    Event::FrameAlignRequired { reason, .. } => {
                        println!("  >>> {reason} (press Enter to capture, or type 'q' + Enter to finish roll) <<<");
                        let _ = std::io::stdout().flush();
                    }
                    Event::RtScan { .. } => {}
                    Event::DxDetected(dx) => println!("  DX: {}", dx.badge_text()),
                    Event::Prescan { frame, img, .. } => println!("  frame {frame}: MFC prescan {}x{}", img.w, img.h),
                    Event::FineStart { frame } => println!("  fine scan frame {frame} ..."),
                    Event::Saved { frame, path } => println!("  frame {frame}: saved {}", path.display()),
                    Event::Done { saved } => println!("done: {saved} frame(s) saved to {}", goal_dir.display()),
                    Event::Failed(m) => println!("FAILED: {m}"),
                    _ => {}
                };
                if let Err(e) = ctl.run_mfc_roll(&scan_cfg, &sh, Some(&align), true, emit) {
                    println!("MFC-10AR roll stopped: {e:?}");
                    ok = false;
                }
                drop(ctl);
                finish(&log, ok);
            }
            loop {
                let date = sp500_core::export::local_date();
                let goal_dir = scan_cfg.effective_out_dir(&date);
                let cur_cfg = scan_cfg.clone();
                if a.loop_rolls {
                    println!("\n================ ROLL R{:03} -> {} ================", cur_cfg.meta.roll_id.max(1), goal_dir.display());
                }
                println!("--- configure: export / scan settings for this roll (locked once prescan starts) ---");
                let cr = match ctl.configure(&cur_cfg) { Ok(c) => c, Err(e) => { println!("configure failed: {e:?}"); ok = false; break; } };
                for x in &cr.settings { println!("  {x}"); }
                println!("  sent to the scanner: nothing (these settings are applied on the PC)");
                println!("\n==================================================");
                let ins = ctl.await_film_insert_with(a.insert_timeout * 1000, &mut |m| { println!("  >>> {m} <<<"); println!("  waiting up to {} s ... if the film is taken in but nothing happens, press Enter to start the intake prescan", a.insert_timeout); let _ = std::io::stdout().flush(); }, a.force_timeout);
                println!("==================================================\n");
                match ins {
                    Ok(r) => println!("film detected ({}) after {:.1} s", r.detected_by, r.after_ms as f64 / 1000.0),
                    Err(e) => { println!("stopped before the intake prescan: {e:?}"); ok = false; break; }
                }
                let sh = scanflow::new_pipeline(cur_cfg.frames);
                let prescan_only = a.prescan_only;
                let pre_cfg = cur_cfg.clone();
                let pre_date = sp500_core::export::local_date();
                let pre_dir = pre_cfg.effective_out_dir(&pre_date);
                let emit = &mut |e: Event| match e {
                    Event::Step(m) => println!("  {m}"), Event::Warn(m) => println!("  WARNING: {m}"),
                    Event::FrameAlignRequired { reason, .. } => println!("  [ALIGN] {reason}"),
                    Event::RtScan { .. } => {}
                    Event::DxDetected(dx) => println!("  DX: {}", dx.badge_text()),
                    Event::Prescan { frame, img, fns_label, .. } => {
                        let fns_s = fns_label.as_deref().map(|l| format!(" (#{l})")).unwrap_or_default();
                        println!("  frame {frame}{fns_s}: intake prescan {}x{}", img.w, img.h);
                        if prescan_only {
                            let cropped = img.crop_135_prescan_active();
                            let _ = std::fs::create_dir_all(&pre_dir);
                            let stem = scanflow::output_stem(&pre_dir, &format!("{}_prescan", pre_cfg.roll), &pre_date, frame, pre_cfg.format.ext());
                            let pi = packed::PackInfo { xsize: cropped.w, ysize: cropped.h, dummy: 0, planes: 3 };
                            match sp500_core::export::write_frame(&cropped, &pre_cfg, &stem, &pi, frame, a.adjust) {
                                Ok(paths) => for p in paths { println!("    saved prescan {}", p.display()); },
                                Err(err) => println!("    WARNING: could not save prescan frame {frame}: {err}"),
                            }
                        }
                    }
                    Event::RePrescan { frame, shift_001mm, .. } => println!("  frame {frame}: re-prescan shifted to {:+.2} mm", shift_001mm as f32 * 0.01),
                    Event::RePrescanFailed { frame, error } => println!("  WARNING: frame {frame} re-prescan failed: {error}"),
                    Event::PrescanDone { frames } => println!("  intake prescan of {frames} frame(s) done{}", if prescan_only { " (--prescan-only: stopping before fine scans)" } else { "; frames are taken in reverse order" }),
                    Event::Waiting { frame } => println!("  waiting for frame {frame} to be confirmed"),
                    Event::FineStart { frame } => println!("  fine scan frame {frame} ..."),
                    Event::Saved { frame, path } => println!("  frame {frame}: saved {}", path.display()),
                    Event::FrameDone { .. } | Event::FramePassed { .. } | Event::FinePreview { .. } | Event::FineCached { .. } | Event::AfStatus { .. } | Event::CarrierStatus(_) => {}
                    Event::Done { saved } => println!("done: {saved} frame(s) saved to {}", pre_dir.display()), Event::Failed(m) => println!("FAILED: {m}"),
                };
                match ctl.intake_prescan(&cur_cfg, &sh, emit) {
                    Ok(()) => {
                        if !prescan_only {
                            scanflow::confirm_all(&sh);
                            match ctl.fine_worker(&cur_cfg, &sh, emit) { Ok(_) => {}, Err(e) => { println!("fine scan stopped: {e:?}"); ok = false; } }
                        } else if cur_cfg.eject_at_end {
                            match ctl.eject() { Ok(_) => println!("film ejected"), Err(e) => { println!("eject: {e:?}"); ok = false; } }
                        }
                    }
                    Err(e) => { println!("intake prescan stopped: {e:?}"); ok = false; }
                }
                if ctl.scanner.calib_requested {
                    println!("\n*** The scanner reported that a calibration (white adjustment) is needed. ***");
                    println!("Take the film out of the carrier, then run:  sp500-probe calibrate --allow-hw");
                    println!("(the calibration is never started automatically)");
                } else if let Some(c) = ctl.scanner.calibration_status() { println!("{}", c.describe()); }
                if !ok || !a.loop_rolls { break; }
                // Wait for operator to remove the ejected strip before offering next-roll settings
                if let Err(e) = ctl.await_film_removed(a.insert_timeout * 1000, &mut |m| { println!("\n  >>> {m} <<<"); let _ = std::io::stdout().flush(); }) {
                    println!("stopped between rolls: {e:?}");
                    ok = false;
                    break;
                }
                // Advance incrementing roll ID and clear one-off folder override
                scan_cfg.meta.roll_id = scanflow::next_roll_id(&scan_cfg.out_dir).max(scan_cfg.meta.roll_id.saturating_add(1));
                scan_cfg.meta.folder_override = None;
                // Offer the operator a chance to adjust scan settings & output folder name before locking the next roll
                prompting_next.store(true, std::sync::atomic::Ordering::SeqCst);
                while line_rx.try_recv().is_ok() {}
                let mut quit_loop = false;
                loop {
                    let next_date = sp500_core::export::local_date();
                    let next_goal = scan_cfg.effective_out_dir(&next_date);
                    println!("\n--- Next Roll R{:03} Ready (settings unlocked until prescan) ---", scan_cfg.meta.roll_id);
                    println!("  folder : {}", next_goal.display());
                    println!("  camera : {} | lens: {} | film-stock: {}",
                        if scan_cfg.meta.camera.is_empty() { "(none)" } else { &scan_cfg.meta.camera },
                        if scan_cfg.meta.lens.is_empty() { "(none)" } else { &scan_cfg.meta.lens },
                        if scan_cfg.meta.film_stock.is_empty() { "(none)" } else { &scan_cfg.meta.film_stock });
                    println!("  scan   : {} | {} | {} | {} | IR={} | scene={} | rotate={} | raw={}",
                        scan_cfg.film.label(), scan_cfg.mask.label(), scan_cfg.resolution.label(), scan_cfg.format.label(),
                        scan_cfg.ir_scratch.label(), scan_cfg.frontier.scene.as_str(),
                        scan_cfg.frontier.orientation.degrees(), scan_cfg.also_raw);
                    print!("Press Enter to start roll R{:03}, or edit (camera=... lens=... stock=... folder=... mask=135f|135h|135xpan mode=0..3 film=neg|pos|bw format=jpg|tif|png scene=... rotate=0|90|180|270 ir=... raw=on|off, or 'q' to stop): ", scan_cfg.meta.roll_id);
                    let _ = std::io::stdout().flush();
                    let Ok(line) = line_rx.recv() else { quit_loop = true; break; };
                    let t = line.trim();
                    if t.is_empty() { break; }
                    if matches!(t.to_ascii_lowercase().as_str(), "q" | "quit" | "exit") { quit_loop = true; break; }
                    if let Some((k, v)) = t.split_once('=') {
                        let key = k.trim().to_ascii_lowercase();
                        let val = v.trim();
                        match key.as_str() {
                            "camera" => scan_cfg.meta.camera = val.to_string(),
                            "lens" => scan_cfg.meta.lens = val.to_string(),
                            "stock" | "film-stock" => scan_cfg.meta.film_stock = val.to_string(),
                            "folder" => scan_cfg.meta.folder_override = if val.is_empty() { None } else { Some(val.to_string()) },
                            "roll" => scan_cfg.roll = if val.is_empty() { "roll".into() } else { val.to_string() },
                            "mode" => if let Ok(m) = val.parse::<usize>() { scan_cfg.resolution = Resolution::ALL[m.min(3)]; } else { println!("  invalid mode"); },
                            "film" => match val.to_ascii_lowercase().as_str() {
                                "neg" => scan_cfg.film = FilmType::ColorNeg,
                                "pos" => scan_cfg.film = FilmType::ColorPos,
                                "bw" => scan_cfg.film = FilmType::BwNeg,
                                _ => println!("  use film=neg|pos|bw"),
                            },
                            "mask" => match sp500_core::payload::ScanMask::parse(val) {
                                Some(m) => {
                                    println!("  switching scanner mask to {} and calibrating (carrier must be empty)...", m.label());
                                    match ctl.apply_mask_and_calibrate(m, true) {
                                        Ok(()) => { scan_cfg.mask = m; println!("  mask {} active & calibrated", m.label()); }
                                        Err(e) => println!("  mask switch failed: {e:?}"),
                                    }
                                }
                                None => println!("  use mask=135f|135h|135xpan"),
                            },
                            "format" => match val.to_ascii_lowercase().as_str() {
                                "jpg" | "jpeg" => scan_cfg.format = Format::Jpeg,
                                "tif" | "tiff" => scan_cfg.format = Format::Tiff16,
                                "png" => scan_cfg.format = Format::Png,
                                _ => println!("  use format=jpg|tif|png"),
                            },
                            "scene" => match sp500_core::render::SceneMode::parse(val) { Ok(s) => scan_cfg.frontier.scene = s, Err(e) => println!("  {e}") },
                            "rotate" => match val.parse::<i32>().ok().and_then(|d| sp500_core::render::Orientation::from_degrees(d).ok()) { Some(o) => scan_cfg.frontier.orientation = o, None => println!("  use rotate=0|90|180|270") },
                            "ir" => match packed::IrScratchStrength::from_str_opt(val) { Some(s) => scan_cfg.ir_scratch = s, None => println!("  use ir=off|low|normal|high") },
                            "raw" => scan_cfg.also_raw = matches!(val.to_ascii_lowercase().as_str(), "on" | "true" | "1" | "yes"),
                            _ => println!("  unknown key '{key}'"),
                        }
                    } else {
                        println!("  enter key=value (e.g. camera=Contax G2), Enter to start, or q to stop");
                    }
                }
                prompting_next.store(false, std::sync::atomic::Ordering::SeqCst);
                if quit_loop { break; }
            }
            drop(ctl); finish(&log, ok);
        }
        "calibrate" => {
            // Unified startup + white calibration (SCANNERCORRECT 0x311a mode 1).
            // Works on cold boot, Loader stage, AND already-initialized sessions; refuses if film is present.
            let startup_opts = controller::StartupOptions {
                scan: scan_cfg.clone(),
                calibrate: true,
                auto_start_app: true,
                listen_ms: a.listen.unwrap_or(2) * 1000,
            };
            println!("--- starting Frontier SP500 + {} white calibration (keep NO film in carrier) ---", a.mask.label());
            let mut rep = ctl.startup(&startup_opts, &mut |r| {
                println!("[{:<7}] {:<5} {} — {}", r.outcome.tag(), r.id, r.title, r.detail);
            });
            if rep.needs_reconnect {
                drop(ctl);
                println!("\n--- booting scanner firmware; waiting for USB reconnect (up to 60 s) ---");
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let mut t2 = None;
                for _ in 0..60 { if let Ok(t) = open(&a, &log) { t2 = Some(t); break; } std::thread::sleep(std::time::Duration::from_secs(1)); }
                let Some(t2) = t2 else { println!("[FAILED ] scanner did not reappear on USB within 60 s"); finish(&log, false); };
                ctl = controller::ScannerController::new(Scanner::new(EdbClient::with(t2, policy, log.clone())), arming);
                rep = ctl.startup(&controller::StartupOptions { auto_start_app: false, ..startup_opts }, &mut |r| {
                    println!("[{:<7}] {:<5} {} — {}", r.outcome.tag(), r.id, r.title, r.detail);
                });
            }
            println!("result: {}", rep.summary);
            if let Some(c) = ctl.scanner.calibration_status() { println!("{}", c.describe()); }
            let ok = rep.initialized && rep.calibrated;
            drop(ctl); finish(&log, ok);
        }
        "scan" => {
            if !policy.allow_hw { eprintln!("scan moves the film carrier and lamp: re-run with --allow-hw"); finish(&log, false); }
            let cfg = scan_cfg.clone();
            let s = &mut ctl.scanner;
            match s.link_up() { Ok(true) => println!("link-up: scanner announced 0x3201"),
                Ok(false) => { println!("link-up: gmb_main 0x3201 not announced: {}", handshake::stage_text(sp500_core::nn::stage(&s.c.remote_oids)));
                               println!("run `sp500-probe probe --start-app` first"); drop(ctl); finish(&log, false); }
                Err(e) => println!("link-up error {e:?}") }
            let r = scanflow::quick_scan(s, &cfg, &mut |e| match e {
                Event::Step(m) => println!("  {m}"), Event::Warn(m) => println!("  WARNING: {m}"),
                Event::FrameAlignRequired { reason, .. } => println!("  [ALIGN] {reason}"),
                Event::RtScan { .. } => {}
                Event::DxDetected(dx) => println!("  DX: {}", dx.badge_text()),
                Event::Prescan { frame, img, fns_label, .. } => {
                    let fns_s = fns_label.as_deref().map(|l| format!(" (#{l})")).unwrap_or_default();
                    println!("  frame {frame}{fns_s}: prescan {}x{}", img.w, img.h);
                }
                Event::RePrescan { frame, shift_001mm, .. } => println!("  frame {frame}: re-prescan shifted to {:+.2} mm", shift_001mm as f32 * 0.01),
                Event::RePrescanFailed { frame, error } => println!("  WARNING: frame {frame} re-prescan failed: {error}"),
                Event::PrescanDone { frames } => println!("  prescan of {frames} frame(s) done; all accepted as-is; fine scan now runs N..1"),
                Event::Waiting { frame } => println!("  waiting for frame {frame} to be confirmed"),
                Event::FineStart { frame } => println!("  fine scan frame {frame} ..."),
                Event::Saved { frame, path } => println!("  frame {frame}: saved {}", path.display()),
                Event::FrameDone { .. } | Event::FramePassed { .. } | Event::FinePreview { .. } | Event::FineCached { .. } | Event::AfStatus { .. } | Event::CarrierStatus(_) => {}
                Event::Done { saved } => println!("done: {saved} frame(s) saved"), Event::Failed(m) => println!("FAILED: {m}"),
            });
            if let Err(e) = &r { println!("scan stopped: {e:?}"); log.err(format!("scan stopped: {e:?}")); }
            drop(ctl); finish(&log, r.is_ok());
        }
        c => { eprintln!("unknown command {c}\n\n{HELP}"); std::process::exit(2); }
    }
}

fn finish(log: &CaptureLog, ok: bool) -> ! {
    let p = log.path().map(|p| p.display().to_string()).unwrap_or_default();
    println!("\ncapture log written to: {p}");
    println!("Please send this log file back together with the console output.");
    let _ = (ids::USB_VID, capture::utc_stamp());
    std::process::exit(if ok { 0 } else { 1 });
}
