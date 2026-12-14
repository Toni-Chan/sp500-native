# sp500-native

This is clean‑room host software for the **Fujifilm Frontier SP500** film scanner. USB 2.0 HS, VID 04CB / PID 6121. It targets Windows 10/11 (WinUSB) and builds and tests on Linux against a mock device.

The project is at **Phase 1**: a WinUSB/libusb backend (nusb), the `sp500-probe` bring-up CLI with hex capture logs, and a minimal Quick-scan GUI (`sp500-gui`). Everything is tested against a simulator. **First hardware contact (0.2.0):** USB, framing and nn routing work; the unit was in its loader stage, so 0.2.1 adds stage detection, the read-only loader version query, opt-in application start (`probe --start-app`), a `linkup` logger, offline `decode` of capture logs and replay tests (`tests/hw_replay.rs`). **0.2.1 runs:** the scanner announced its objects only on the first connection after power-on, so 0.2.2 learns the stage actively (0x9020 {ffff}/{3030}/{3201} resolves + read-only 0x1090). **0.2.2 run:** loader → application start → reconnect → application → S6 worked on hardware; 0.2.3 decodes the 0x5090 / 0x7103 / 0x7104 / 0xb129 replies and labels the summary before/after the reconnect (PROTOCOL.md §3.8–3.9). **0.2.3 run:** PWRON worked; INITIALIZE failed because the scanner asks the host to fetch its ID file (0x3128 UPLOAD) and the host did not answer; 0.2.4 services the upload (PROTOCOL.md §3.10). **0.2.4 run:** INITIALIZE OK. 0.2.5 decodes the uploaded unit ID file (`sp500-probe idfile`, docs/UNIT_IDFILE.md), adds the read-only S7c watch and a gated single-frame S8 prescan that pulls the image block named in the completion's tag area (PROTOCOL.md §3.11), and the GUI can start the scanner application itself. **0.2.5 run:** the scanner reported a serial link error with the film carrier (0x14b4, red lamp stays on), and the log showed that the host never sent the carrier power-on that the Fujifilm software sends between PWRON and INITIALIZE. 0.2.6 adds that step (0x3493 with an empty version table + 0x3440 feed lengths, `--no-carrier-init` to skip), refuses carrier commands and prescans on a carrier link error, and adds a read-only `--watch <s>` diagnostic (PROTOCOL.md §3.12). **0.2.7:** the repo is on GitHub; the desktop app `desktop/` (Tauri 2) and `sp500-probe` now share one session API, `controller::ScannerController` (connect, prepare = power on + carrier init + initialize + watch, watch, roll, eject), with all gates in one place. The desktop gets a `prepare_scanner` command (docs/BACKEND_API.md). See [`README_HARDWARE_TEST.md`](README_HARDWARE_TEST.md).

## Docs
- [`docs/BACKEND_API.md`](docs/BACKEND_API.md): UI action → core call mapping, gates, desktop bridge (0.2.7)

- [`docs/PROTOCOL.md`](docs/PROTOCOL.md) covers the USB transport, logical channels, EDB messages, every application event code with its payload layout, DTM bulk transfer, and init / firmware download. Every item is tagged [CODE] / [DATA] / [ESTIMATE].
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) covers the Windows stack (WinUSB + Rust), the raw export format, signing, milestones P1–P5, the hardware list and the ordered hardware validation steps H1–H10.
- [`docs/SCAN_FLOW.md`](docs/SCAN_FLOW.md) gives the confirmed per-roll order (prescan forward → adjust → fine scan in reverse, pipelined), with evidence, and the Quick-scan simplification.
- [`docs/UNIT_IDFILE.md`](docs/UNIT_IDFILE.md) gives the layout of the unit ID file the scanner uploads during INITIALIZE (no unit values).
- [`docs/SPEKTRAFILM_FINDINGS.md`](docs/SPEKTRAFILM_FINDINGS.md) lists what the protocol tells us about modelling the SP500 in spektrafilm.

## Build and test

```
cargo test --features gui                     # unit + mock end-to-end tests (20)
cargo run --bin sp500-mock-demo               # Quick scan of one frame against the mock -> out/
cargo run --features usb --bin sp500-probe -- probe --mock      # step-by-step probe vs mock
cargo run --features usb --bin sp500-probe -- probe --mock-loader --start-app  # mock in loader stage
cargo run --features usb --bin sp500-probe -- decode <capture.log>   # offline log analysis
cargo run --release --features gui --bin sp500-gui              # GUI (choose "Simulated")
# Windows x64 (from Linux): rustup target add x86_64-pc-windows-gnu; apt install gcc-mingw-w64-x86-64
cargo build --release --target x86_64-pc-windows-gnu --features gui --bin sp500-probe --bin sp500-gui
```

Safety: the probe is read-only by default (`src/safety.rs`). Commands that may move or energise
hardware are refused unless `--allow-hw` is given. Unknown commands count as hardware commands.

## Layout

| Path | What |
|---|---|
| `src/ids.rs` | VID/PID, GUID, endpoints, oids, lch indices |
| `src/lch.rs` | 8‑byte logical‑channel framing, ack rules, timeouts, error codes |
| `src/edb.rs` | nn‑system EDB frame (BE header, 4‑byte padding, response / indication rules) |
| `src/ec.rs` | Event‑code table (names, lengths), GIA DSP command IDs, firmware‑internal ECs |
| `src/layouts.rs` | **Generated.** Per‑ec payload field widths (emulated from ScanMain's swap dispatchers) |
| `src/payload.rs` | BE builder / reader, swap by layout, known PRESCAN / FINESCAN offsets |
| `src/dtm.rs` | DTM control messages (bulk image transfer) |
| `src/transport.rs` | Pipe abstraction (WinUSB / nusb / mock backends) |
| `src/session.rs` | Host lch link + EDB request / response client |
| `src/mock.rs` | Scanner mock (framing‑accurate; routing, read-only queries, packed 10-bit DTM blocks; synthetic payload values) |
| `src/usb.rs` | Real backend (feature `usb`): enumerate 04CB:6121, High-Speed check, EP 01/82/03/84 (+0x85 read-only), ZLP rule |
| `src/capture.rs` | Timestamped hex capture log of every transfer, with decode lines |
| `src/safety.rs` | Read-only policy (routing / read-only / hardware classes) |
| `src/handshake.rs` | Probe steps S3–S8 with confidence labels |
| `src/scanflow.rs` | Scan operations, DTM pull, Quick scan flow, file naming |
| `src/packed.rs` | 3×10-bit / 4-plane image block unpack/pack (SCcore format) |
| `src/render.rs`, `src/export.rs` | Simple positive renderer [ESTIMATE]; JPEG/PNG/TIFF16 + raw TIFF/JSON |
| `src/nn.rs`, `src/replay.rs` | nn addressing / send-error / loader-stage logic; capture-log parser + replay transport |
| `src/bin/probe.rs`, `src/bin/gui.rs` | `sp500-probe` CLI, `sp500-gui` (egui) |
| `src/decode.rs` | Raw decoder stub: 16‑bit×3 unpack, 12‑bit mask, dsp25 log LUT and its inverse, flat field |
| `src/tiff.rs`, `src/calib.rs` | 16‑bit TIFF writer and calibration JSON sidecar |
| `tools/payload_layout_emu.py` | Re‑derives `payload_layouts.txt` from a local ScanMain.exe (`SP500_SCANMAIN=…`) |
| `tools/gen_layouts.py` | `payload_layouts.txt` → `src/layouts.rs` |

## IP hygiene

No Fujifilm binaries, firmware or parameter files are in this repository, and none may be added (see `.gitignore`). Tools read them from paths you supply in environment variables. The repo holds only facts: IDs, offsets and widths, derived by analysis for interoperability.
