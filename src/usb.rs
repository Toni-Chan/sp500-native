//! Real USB backend (feature `usb`), built on `nusb`: WinUSB on Windows, IOKit on macOS, usbfs on Linux.
//!
//! * Enumerates 04CB:6121 and refuses Full-Speed links unless overridden (LukeUsbDp requires
//!   High-Speed [CODE] FUN_00401740).
//! * Claims interface 0 and opens EP 0x01/0x82/0x03/0x84 (descriptor order = LukeUsbDrv pipe
//!   index) [DATA].
//! * A reader thread keeps one IN transfer pending on EP 0x84, as LukeUsbDp's reader FUN_004029a0
//!   does [CODE]. Messages are queued for `read(MsgIn)`.
//! * Optionally a read-only poller on interrupt EP 0x85. It only logs, because its purpose is
//!   UNKNOWN.
//! * OUT transfers whose length is a non-zero multiple of wMaxPacketSize get a trailing ZLP.
//!   LukeUsbDp enables this with IOCTL 0x220018(1); LukeUsbDrv appends the ZLP when
//!   `len % maxpkt == 0` [CODE] (LukeUsbDrv ~0x11b9x).
use crate::capture::CaptureLog;
use crate::transport::{Pipe, Transport};
use crate::{ids, Error, Result};
use nusb::transfer::{Buffer, Bulk, In, Interrupt, Out};
use nusb::{Endpoint, MaybeFuture};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct DevSummary {
    pub vid: u16, pub pid: u16, pub bus: String, pub addr: u8,
    pub speed: String, pub usb_version: u16, pub class: u8,
    pub manufacturer: Option<String>, pub product: Option<String>,
    pub is_sp500: bool,
}

fn speed_str(s: Option<nusb::Speed>) -> String { s.map(|s| format!("{s:?}")).unwrap_or_else(|| "unknown".into()) }

/// List every USB device (the SP500 is flagged). Read-only.
pub fn list() -> Result<Vec<DevSummary>> {
    let it = nusb::list_devices().wait().map_err(|e| Error::Io(format!("list_devices: {e}")))?;
    Ok(it.map(|d| DevSummary {
        vid: d.vendor_id(), pid: d.product_id(), bus: d.bus_id().to_string(), addr: d.device_address(),
        speed: speed_str(d.speed()), usb_version: d.usb_version(), class: d.class(),
        manufacturer: d.manufacturer_string().map(str::to_string), product: d.product_string().map(str::to_string),
        is_sp500: d.vendor_id() == ids::USB_VID && d.product_id() == ids::USB_PID,
    }).collect())
}

#[derive(Debug, Clone)]
pub struct OpenOptions { pub allow_full_speed: bool, pub poll_interrupt: bool, pub index: usize }
impl Default for OpenOptions { fn default() -> Self { Self { allow_full_speed: false, poll_interrupt: true, index: 0 } } }

#[derive(Debug, Clone, Default)]
pub struct DeviceReport {
    pub speed: String,
    pub device_descriptor: Vec<u8>,
    pub config_descriptor: Vec<u8>,
    pub endpoints: Vec<(u8, String, usize)>,
    pub warnings: Vec<String>,
}

pub struct UsbScanner {
    _dev: nusb::Device,
    _iface: nusb::Interface,
    ep_data_out: Endpoint<Bulk, Out>,
    ep_data_in: Endpoint<Bulk, In>,
    ep_msg_out: Endpoint<Bulk, Out>,
    msg_rx: Receiver<std::result::Result<Vec<u8>, String>>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    maxpkt: usize,
    log: CaptureLog,
}

/// Short OS-appropriate USB backend label for UI and logs.
pub fn transport_label() -> &'static str {
    #[cfg(target_os = "windows")]
    { "WinUSB" }
    #[cfg(target_os = "macos")]
    { "USB (IOKit)" }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { "USB" }
}

fn not_found_hint() -> &'static str {
    #[cfg(target_os = "windows")]
    { "Is it powered and connected, and is the SP500 WinUSB driver installed? (Use the in-app Install SP500 USB Driver button or the Windows Setup installer.)" }
    #[cfg(target_os = "macos")]
    { "Is it powered and connected via a direct USB 2.0/3.x cable (no unpowered hub), and are USB accessories allowed in macOS System Settings?" }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { "Is it powered and connected, and do udev permissions allow access to 04cb:6121?" }
}

fn open_error_hint() -> &'static str {
    #[cfg(target_os = "windows")]
    { "On Windows this usually means the SP500 WinUSB driver is not bound yet — click “Install SP500 USB Driver” in SP500 Native or re-run the Setup installer" }
    #[cfg(target_os = "macos")]
    { "On macOS, ensure no other app or VM has claimed the SP500 USB interface and allow USB accessories if macOS prompted" }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { "On Linux, check udev permissions for USB device 04cb:6121 and ensure no other process has claimed interface 0" }
}

/// Round up to a non-zero multiple of `m` (nusb requires that for IN transfers).
fn round_up(n: usize, m: usize) -> usize { n.max(1).div_ceil(m) * m }

impl UsbScanner {
    pub fn open(opts: &OpenOptions, log: CaptureLog) -> Result<(Self, DeviceReport)> {
        let mut rep = DeviceReport::default();
        let devs: Vec<_> = nusb::list_devices().wait().map_err(|e| Error::Io(format!("list_devices: {e}")))?
            .filter(|d| d.vendor_id() == ids::USB_VID && d.product_id() == ids::USB_PID).collect();
        log.note(format!("enumerate: {} device(s) with VID {:04x} PID {:04x}", devs.len(), ids::USB_VID, ids::USB_PID));
        let info = devs.get(opts.index).ok_or_else(|| Error::Io(format!(
            "SP500 (04CB:6121) not found ({} matching device(s)). {}", devs.len(), not_found_hint())))?;
        rep.speed = speed_str(info.speed());
        log.note(format!("device bus={} addr={} speed={} bcdUSB={:04x}", info.bus_id(), info.device_address(), rep.speed, info.usb_version()));
        if info.speed() != Some(nusb::Speed::High) {
            let msg = format!("link speed is {} (High-Speed required by the original driver)", rep.speed);
            if opts.allow_full_speed || info.speed().is_none() { rep.warnings.push(msg.clone()); log.note(format!("WARNING {msg}")); }
            else { log.err(&msg); return Err(Error::Io(msg + "; use a direct USB 2.0/3.x port and cable without a hub, or pass --allow-full-speed")); }
        }
        let dev = info.open().wait().map_err(|e| Error::Io(format!(
            "open failed: {e}. {}", open_error_hint())))?;
        rep.device_descriptor = dev.device_descriptor().as_bytes().to_vec();
        log.note(format!("device descriptor: {}", crate::capture::hex(&rep.device_descriptor)));

        // On macOS (IOKit) and Linux, vendor-specific devices (bDeviceClass=0xFF) with no kernel
        // driver may enumerate unconfigured (bConfigurationValue == 0). Select the first
        // configuration before claiming interface 0 so the OS exposes the interface endpoints.
        #[cfg(not(target_os = "windows"))]
        if dev.active_configuration().is_err() {
            let cfg_val = dev.configurations().next().map(|c| c.configuration_value()).unwrap_or(1);
            log.note(format!("device has no active USB configuration; selecting configuration {cfg_val}"));
            match dev.set_configuration(cfg_val).wait() {
                Ok(()) => log.note(format!("selected USB configuration {cfg_val}")),
                Err(e) => {
                    let msg = format!("set_configuration({cfg_val}) failed: {e}");
                    rep.warnings.push(msg.clone());
                    log.note(format!("WARNING {msg}"));
                }
            }
        }

        if let Ok(cfg) = dev.active_configuration() {
            rep.config_descriptor = cfg.as_bytes().to_vec();
            log.note(format!("config descriptor: {}", crate::capture::hex(&rep.config_descriptor)));
            for alt in cfg.interface_alt_settings() {
                for ep in alt.endpoints() {
                    rep.endpoints.push((ep.address(), format!("{:?}", ep.transfer_type()), ep.max_packet_size()));
                }
            }
        } else { rep.warnings.push("could not read active configuration".into()); }

        // On macOS IOKit, interface services can take a few milliseconds to appear in the registry
        // right after set_configuration or Loader->Application USB re-enumeration.
        let iface = {
            let mut last_err = None;
            let mut claimed = None;
            let max_attempts = if cfg!(target_os = "macos") { 10 } else { 1 };
            for attempt in 0..max_attempts {
                match dev.claim_interface(0).wait() {
                    Ok(i) => { claimed = Some(i); break; }
                    Err(e) if attempt + 1 < max_attempts && e.kind() == nusb::ErrorKind::NotFound => {
                        if attempt == 0 {
                            log.note("interface 0 not yet registered in IOKit; waiting briefly…");
                        }
                        std::thread::sleep(Duration::from_millis(50));
                        last_err = Some(e);
                    }
                    Err(e) => { last_err = Some(e); break; }
                }
            }
            match claimed {
                Some(i) => i,
                None => {
                    let e = last_err.unwrap();
                    let extra = if e.kind() == nusb::ErrorKind::Busy {
                        " (another application or VM may already be using the SP500)"
                    } else { "" };
                    return Err(Error::Io(format!("claim interface 0: {e}{extra}")));
                }
            }
        };
        log.note("claimed interface 0");
        let ep_data_out = iface.endpoint::<Bulk, Out>(ids::ep::DATA_OUT).map_err(|e| Error::Io(format!("EP 0x01: {e}")))?;
        let ep_data_in = iface.endpoint::<Bulk, In>(ids::ep::DATA_IN).map_err(|e| Error::Io(format!("EP 0x82: {e}")))?;
        let ep_msg_out = iface.endpoint::<Bulk, Out>(ids::ep::MSG_OUT).map_err(|e| Error::Io(format!("EP 0x03: {e}")))?;
        let mut ep_msg_in = iface.endpoint::<Bulk, In>(ids::ep::MSG_IN).map_err(|e| Error::Io(format!("EP 0x84: {e}")))?;
        let maxpkt = ep_data_in.max_packet_size();
        log.note(format!("endpoints open: 01/82/03/84, wMaxPacketSize(0x82)={maxpkt}"));
        if maxpkt != ids::HS_MAX_PACKET as usize { rep.warnings.push(format!("EP 0x82 max packet {maxpkt} != 512 (not High-Speed?)")); }

        let stop = Arc::new(AtomicBool::new(false));
        let (tx, msg_rx) = channel();
        let mut threads = vec![];
        {
            let stop = stop.clone(); let log = log.clone();
            let req = round_up(crate::lch::MSG_IN_BUF, ep_msg_in.max_packet_size());
            threads.push(std::thread::spawn(move || {
                ep_msg_in.submit(Buffer::new(req));
                while !stop.load(Ordering::Relaxed) {
                    if let Some(c) = ep_msg_in.wait_next_complete(Duration::from_millis(200)) {
                        let st = c.status.clone();
                        let data = c.buffer.into_vec();
                        match st {
                            Ok(()) => { log.transfer("IN", 0x84, &data, "ok"); if tx.send(Ok(data)).is_err() { break; } }
                            Err(nusb::transfer::TransferError::Disconnected) => {
                                log.err("IN ep84 Disconnected");
                                let _ = tx.send(Err("Disconnected".into()));
                                break;
                            }
                            Err(e) => {
                                let is_intentional_cancel = matches!(e, nusb::transfer::TransferError::Cancelled)
                                    && stop.load(Ordering::Relaxed);
                                if !is_intentional_cancel {
                                    log.err(format!("IN ep84 {e:?}"));
                                    let _ = tx.send(Err(format!("{e:?}")));
                                }
                                std::thread::sleep(Duration::from_millis(100));
                            }
                        }
                        if !stop.load(Ordering::Relaxed) { ep_msg_in.submit(Buffer::new(req)); }
                    }
                }
                ep_msg_in.cancel_all();
                while ep_msg_in.pending() > 0 { if ep_msg_in.wait_next_complete(Duration::from_secs(1)).is_none() { break; } }
            }));
        }
        if opts.poll_interrupt {
            match iface.endpoint::<Interrupt, In>(ids::ep::INT_IN) {
                Ok(mut ep85) => {
                    let stop = stop.clone(); let log = log.clone();
                    log.note("polling interrupt EP 0x85 (read-only, log only)");
                    threads.push(std::thread::spawn(move || {
                        let mp = ep85.max_packet_size().max(1);
                        ep85.submit(Buffer::new(mp));
                        while !stop.load(Ordering::Relaxed) {
                            if let Some(c) = ep85.wait_next_complete(Duration::from_millis(200)) {
                                let st = c.status.clone(); let data = c.buffer.into_vec();
                                match st {
                                    Ok(()) => log.transfer("IN", 0x85, &data, "ok"),
                                    Err(nusb::transfer::TransferError::Disconnected) => {
                                        log.err("IN ep85 Disconnected");
                                        break;
                                    }
                                    Err(e) => {
                                        let is_intentional_cancel = matches!(e, nusb::transfer::TransferError::Cancelled)
                                            && stop.load(Ordering::Relaxed);
                                        if !is_intentional_cancel {
                                            log.err(format!("IN ep85 {e:?}"));
                                        }
                                        std::thread::sleep(Duration::from_millis(500));
                                    }
                                }
                                if !stop.load(Ordering::Relaxed) { ep85.submit(Buffer::new(mp)); }
                            }
                        }
                        ep85.cancel_all();
                        while ep85.pending() > 0 { if ep85.wait_next_complete(Duration::from_secs(1)).is_none() { break; } }
                    }));
                }
                Err(e) => { log.note(format!("EP 0x85 not available: {e}")); }
            }
        }
        Ok((Self { _dev: dev, _iface: iface, ep_data_out, ep_data_in, ep_msg_out, msg_rx, stop, threads, maxpkt, log }, rep))
    }

    fn out(ep: &mut Endpoint<Bulk, Out>, data: &[u8], timeout_ms: u32, maxpkt: usize, log: &CaptureLog, addr: u8) -> Result<usize> {
        let to = Duration::from_millis(timeout_ms as u64);
        let c = ep.transfer_blocking(Buffer::from(data.to_vec()), to);
        let st = match &c.status { Ok(()) => format!("ok:{}", c.actual_len), Err(e) => format!("err:{e:?}") };
        log.transfer("OUT", addr, data, &st);
        c.status.map_err(|e| match e {
            nusb::transfer::TransferError::Cancelled => {
                log.err(format!("OUT ep{addr:02x} timeout ({} bytes, {timeout_ms} ms)", data.len()));
                Error::Timeout
            }
            e => Error::Io(format!("OUT {addr:02x}: {e:?}")),
        })?;
        if !data.is_empty() && data.len() % maxpkt == 0 {
            let z = ep.transfer_blocking(Buffer::new(0), to);
            log.transfer("OUT", addr, &[], &format!("zlp:{:?}", z.status));
        }
        Ok(c.actual_len)
    }
}

impl Transport for UsbScanner {
    fn write(&mut self, pipe: Pipe, data: &[u8], timeout_ms: u32) -> Result<usize> {
        let (mp, log) = (self.maxpkt, self.log.clone());
        match pipe {
            Pipe::MsgOut => Self::out(&mut self.ep_msg_out, data, timeout_ms, mp, &log, 0x03),
            Pipe::DataOut => Self::out(&mut self.ep_data_out, data, timeout_ms, mp, &log, 0x01),
            _ => Err(Error::Io("write to IN pipe".into())),
        }
    }
    fn read(&mut self, pipe: Pipe, max: usize, timeout_ms: u32) -> Result<Vec<u8>> {
        match pipe {
            Pipe::MsgIn => match self.msg_rx.recv_timeout(Duration::from_millis(timeout_ms as u64)) {
                Ok(Ok(mut d)) => { d.truncate(max); Ok(d) }
                Ok(Err(e)) => Err(Error::Io(format!("EP 0x84: {e}"))),
                Err(RecvTimeoutError::Timeout) => Err(Error::Timeout),
                Err(RecvTimeoutError::Disconnected) => Err(Error::Io("reader thread ended".into())),
            },
            Pipe::DataIn => {
                let req = round_up(max, self.maxpkt);
                let c = self.ep_data_in.transfer_blocking(Buffer::new(req), Duration::from_millis(timeout_ms as u64));
                let st = c.status.clone();
                let mut d = c.buffer.into_vec(); d.truncate(max);
                match st {
                    Ok(()) => { self.log.transfer("IN", 0x82, &d, "ok"); Ok(d) }
                    Err(nusb::transfer::TransferError::Cancelled) => {
                        if !d.is_empty() {
                            self.log.transfer("IN", 0x82, &d, "partial-timeout");
                            Ok(d)
                        } else {
                            self.log.err(format!("IN ep82 timeout (requested {max} bytes, {timeout_ms} ms)"));
                            Err(Error::Timeout)
                        }
                    }
                    Err(e) => { self.log.err(format!("IN ep82 {e:?}")); Err(Error::Io(format!("EP 0x82: {e:?}"))) }
                }
            }
            _ => Err(Error::Io("read from OUT pipe".into())),
        }
    }
}

impl Drop for UsbScanner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) { let _ = t.join(); }
        self.log.note("USB closed");
    }
}
