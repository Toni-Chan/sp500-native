# sp500-native

This is clean‑room host software for the **Fujifilm Frontier SP500** film scanner. USB 2.0 HS, VID 04CB / PID 6121. It targets Windows 10/11 (WinUSB) and builds and tests on Linux against a mock device.

The project is at **Phase 0**: protocol spec, skeleton and mock. It has not yet been run against real hardware.

## Docs

- [`docs/PROTOCOL.md`](docs/PROTOCOL.md) covers the USB transport, logical channels, EDB messages, every application event code with its payload layout, DTM bulk transfer, and init / firmware download. Every item is tagged [CODE] / [DATA] / [ESTIMATE].
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) covers the Windows stack (WinUSB + Rust), the raw export format, signing, milestones P1–P5, the hardware list and the ordered hardware validation steps H1–H10.
- [`docs/SPEKTRAFILM_FINDINGS.md`](docs/SPEKTRAFILM_FINDINGS.md) lists what the protocol tells us about modelling the SP500 in spektrafilm.

## Build and test

```
cargo test                      # unit + mock end-to-end tests
cargo run --bin sp500-mock-demo # PWRON/INITIALIZE/PRESCAN against the mock, writes out/mock_prescan.tiff/.json
```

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
| `src/mock.rs` | Scanner mock (framing‑accurate; synthetic payload values) |
| `src/decode.rs` | Raw decoder stub: 16‑bit×3 unpack, 12‑bit mask, dsp25 log LUT and its inverse, flat field |
| `src/tiff.rs`, `src/calib.rs` | 16‑bit TIFF writer and calibration JSON sidecar |
| `tools/payload_layout_emu.py` | Re‑derives `payload_layouts.txt` from a local ScanMain.exe (`SP500_SCANMAIN=…`) |
| `tools/gen_layouts.py` | `payload_layouts.txt` → `src/layouts.rs` |

## IP hygiene

No Fujifilm binaries, firmware or parameter files are in this repository, and none may be added (see `.gitignore`). Tools read them from paths you supply in environment variables. The repo holds only facts: IDs, offsets and widths, derived by analysis for interoperability.
