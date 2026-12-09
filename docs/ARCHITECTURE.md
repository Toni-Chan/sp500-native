# SP500 native driver: architecture and plan (Windows 10/11)

The tags are the same as in PROTOCOL.md: [CODE] / [DATA] / [ESTIMATE].

## 1. Goal

The goal is to run a Frontier SP500 from a modern Windows 10/11 x64 PC without the XP ScanMain / Frontier stack. The output is **scanner‑native raw data**: 16‑bit linear (or log‑coded, flagged) RGB(+IR) per frame, with a calibration sidecar. That data serves two purposes:

- a personal scanning workflow;
- measurements that make the spektrafilm SP500 simulation physically grounded.

What this project is not:

- **We do not replace the scanner firmware.** The PPC / DSP / H8 firmware in the unit's flash keeps running. "Native firmware" in the user's request means **native host software + driver**. Reflashing is neither needed nor advisable. [ESTIMATE, strong] The firmware is persistent in flash at 0xFFC00000 and the PID never re‑enumerates (PROTOCOL §4).
- We do not reimplement the Frontier image pipeline. That is spektrafilm's job.

## 2. Recommended stack

| Layer | Choice | Why |
|---|---|---|
| Kernel driver | **WinUSB (inbox, Microsoft‑signed)** bound to `USB\VID_04CB&PID_6121` | Device class FF, 4 bulk + 1 interrupt EP, no isochronous, no vendor control on the main path [CODE], so WinUSB covers everything. No kernel code and **no EV / attestation signing needed**. |
| Binding | (a) dev: Zadig "WinUSB" on 04CB:6121; (b) release: a small INF (`Include=winusb.inf`, `Needs=WINUSB.NT`, DeviceInterfaceGUIDs = a new GUID or reuse {EB40A4CF‑…}) in a catalog | An INF that only references inbox winusb.sys still needs a signed catalog for a clean install. Options: a self‑signed test cert, `pnputil /add-driver` with test‑signing, or an MS OS 2.0 descriptor. The latter is impossible here because we cannot change the firmware. Zadig/libwdi generates and self‑signs the catalog locally, which is the pragmatic route. |
| Protocol core | **Rust** crate `sp500-core` (this repo) | Memory‑safe, no runtime, cross‑compiles to `x86_64-pc-windows-msvc`, and the same code runs against the mock on Linux CI. C++ is an acceptable alternative; the module boundaries carry over 1:1. |
| USB backend | Windows: `windows` crate → `WinUsb_Initialize / WinUsb_ReadPipe / WritePipe / SetPipePolicy` (PIPE_TRANSFER_TIMEOUT, RAW_IO on EP 0x82 for throughput). Cross‑platform alternative: `nusb` (pure Rust, WinUSB + Linux usbfs) | `nusb` also lets the same binary run on Linux for capture‑replay testing. |
| Threads | 1 reader on EP 0x84 (as LukeUsbDp does) + 1 bulk reader on EP 0x82 + a dispatcher | Mirrors LukeUsbDp [CODE] and avoids deadlocks: acks must be answered while a large transfer is pending. |
| CLI | `sp500 status / prescan / scan --frame N --mode M --out dir` | First UI, scriptable. |
| GUI (P5) | Tauri or egui front end over the core | |
| Output | 16‑bit TIFF + JSON sidecar (§3); optional DNG later | TIFF is readable by numpy / tifffile / spektrafilm without extra dependencies. |

## 3. Raw export format

- `frame_NNN.tiff`:
  - baseline TIFF, RGB, 16 bits per sample, uncompressed, little‑endian (`src/tiff.rs`);
  - values = scanner codes scaled `v12 → (v12<<4)|(v12>>8)`, with no tone curve;
  - IR, if available, goes into `frame_NNN_ir.tiff`.
- `frame_NNN.json` (`src/calib.rs`, schema `sp500-native/calib/v0`). Fields:
  - unit serial and the firmware versions reported by the unit;
  - mode, frame, width/height;
  - `encoding`: `linear` | `dsp_log12` | `unknown`;
  - byte order;
  - LED currents (R, G, B, IR);
  - exposure values from PRESCAN_COMPLETION;
  - dark / white levels;
  - per‑unit INPUT_MTX;
  - the raw request and response EDB payloads (hex), for later re‑interpretation.
- **Rule: never bake corrections into pixels.** Every correction is either recorded in the JSON or applied in a separate, versioned step.

## 4. Milestones

| Phase | Deliverable | Exit criterion |
|---|---|---|
| **P0** (this) | Spec, skeleton, mock, tests | `cargo test` green; PROTOCOL.md tagged |
| **P1: sniff** | USBPcap / Wireshark captures of the XP stack driving a real SP500. Two ways to get them: (a) XP VM (VirtualBox / VMware with USB 2.0 EHCI pass‑through, or QEMU with `usb-host`) on a Windows / Linux host, capturing on the host (USBPcap / usbmon); or (b) a hardware analyzer (Total Phase Beagle USB 480) between a real XP PC and the scanner. A Wireshark Lua dissector for lch + EDB + DTM (to be written from PROTOCOL.md) | Captures of power‑on, INITIALIZE, prescan, fine scan (each mode), calibration (SCANNERCORRECT), film load/eject, error (no film); every message decodes with zero unknown framing |
| **P2: init + status** | WinUSB backend, lch link, EDB client; USBGW ENTRY → PWRON → INITIALIZE; STATE indications displayed | LED on, STATE stream received, clean shutdown |
| **P3: prescan** | Carrier load, FRAME_EXECUTION, PRESCAN_EXECUTION replayed with captured parameters, DTM block retrieval, decode → TIFF | Prescan image matches the XP prescan dump bit‑exactly |
| **P4: fine scan + shading** | FINESCAN for each mode, honeycomb sub‑frame assembly if needed, SCANNERCORRECT, dark/white capture, DensityRev/LightRev experiments | Fine scan matches the XP output; linear‑raw mode documented |
| **P5: automation + UI** | Roll automation (135 / 240 carriers), IR, GUI, batch export | Whole roll unattended |

## 5. Hardware the user needs

**Required:**

1. The SP500 scanner (the CCD/scan unit). It needs its own mains power, and the **carrier** for the film format you scan (names per the SP500 manual).
2. A Windows 10/11 x64 PC with a native **USB 2.0 High‑Speed** port. A USB 3.x xHCI port works in principle, because xHCI supports HS bulk; use a short, good‑quality A‑B cable without a hub. A high‑speed link is mandatory. [CODE]
3. For P1, **one** of the following:
   - a PC able to run Windows XP in a VM with USB 2.0 pass‑through (VirtualBox + Extension Pack EHCI, or VMware Workstation), using the existing Frontier VM image, with **USBPcap** on the host; or
   - an XP machine (original Frontier PC) plus Wireshark/USBPcap. USBPcap supports XP SP3 only in old versions; the analyzer route is better there.

**Strongly recommended:**

4. A **Total Phase Beagle USB 480** (or a Cynthion / LUNA open‑source analyzer). It captures the original Frontier PC ↔ SP500 traffic passively, including the interrupt EP 0x85 and timing.

**Optional:**

5. An IT8 / step‑wedge target on film (for example a Stouffer T2115 transmission step wedge, plus a Kodak / LaserSoft IT8.7/1 transparency) for linearity and spectral checks. Data from these feeds spektrafilm.

No PCI or FireWire card is needed. The SP500 is USB only. [DATA]

## 6. Ordered hardware validation steps (for the user)

Each step lists what to record. Stop at the first failure and send the capture.

| # | Step | Validates |
|---|---|---|
| **H1** | Plug the SP500 into a Win10/11 PC and power it on. Device Manager → Details → Hardware IDs should show `USB\VID_04CB&PID_6121&REV_0100`. Run `USBView` (Windows SDK) and save the descriptor dump. Check "Speed: High". | PROTOCOL §1 [DATA]: descriptors and HS |
| **H2** | In the XP VM (pass‑through) or with the analyzer, start Frontier normally and capture from power‑on until the scanner is ready. | lch framing, 0x1020/0x1021 handshake, USBGW ENTRY, version query, PWRON/INITIALIZE payloads |
| **H3** | Leave the capture running 2 min idle, then open/close the carrier lid. | Interrupt EP 0x85 traffic (UNKNOWN), STATE (0xb105) contents |
| **H4** | Load a film strip; prescan one frame; fine scan it in each output size. Enable ScanMain logging first: registry `ScnCnImgLogFlag` / `SavePrefineData`. | PRESCAN/FINESCAN payloads and PRESCAN_COMPLETION; mode bits; PreFine log values (AdScale, Lightexp*) |
| **H5** | Correlate the DTM block bytes from H4 with the saved XP image dumps. | Image wire format: byte order, interleave, padding, honeycomb sub‑frames, bit depth (12 vs 16), linear vs log |
| **H6** | Rename one `.cbf` to force a version mismatch (back up first!) and capture a firmware download. **Only do this if H2 showed a download is ever needed.** | scansdlt wire protocol |
| **H7** | Repeat H4 with DarkRev / PixelRev / DensityRev / LightRev = 0 (one at a time). | Which payload field carries these flags; linear raw path |
| **H8** | Run SCANNERCORRECT (calibration) from the Frontier maintenance menu while capturing. | 0x311a parameters, dark/white data path |
| **H9** | Run the native `sp500 status` (P2) on Win10 with WinUSB bound via Zadig. | Native init |
| **H10** | Native prescan / fine scan; compare bit‑exactly with the H4/H5 captures. | P3/P4 |

## 7. Repository layout and IP hygiene

- `src/`: clean‑room Rust core. It contains only facts (numbers and offsets) and none of Fuji's code or data.
- `tools/payload_layout_emu.py` reads ScanMain.exe from `$SP500_SCANMAIN` at runtime. Its output (`tools/payload_layouts.txt`) is a table of offsets only.
- `.gitignore` blocks `*.exe *.dll *.sys *.cbf *.dat *.ini *.reg *.prf *.bin` and the Fuji parameter file names. **Never commit Fuji binaries or data.** Reference them with env vars such as `SP500_SCANMAIN`, `SP500_FW_DIR` and `SP500_COLORDATA`.
