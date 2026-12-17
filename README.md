# SP500 Native

**Clean-room native host driver & Frontier darkroom desktop application for the Fujifilm Frontier SP500 film scanner (USB 2.0 High-Speed, VID `04CB` / PID `6121`).**

Scan 35mm film natively on **Windows 10/11 (x64)** over **WinUSB** and on **macOS 13+ (Apple Silicon & Intel)** over native **IOKit USB** — no Windows XP virtual machine, no legacy Fujifilm drivers, and no proprietary Fujifilm binaries required.

---

## Highlights (`v1.1.0`)

- **Native Cross-Platform USB SP500 Driver (`sp500-core`, `nusb`):** Direct WinUSB (Windows) and IOKit (macOS — zero driver installation needed) transport with cold-boot from Loader (`0x1077`), carrier power-on (`0x3493`/`0x3440`), Unit ID calibration upload (`0x3128`), optional cold-boot white calibration (`0x311a`), session resume after app restart, 135 Full & Half-Frame (`135H`) mask support, and clean sensor/lamp power-off on Exit (`0xb389` → `0x3103`).
- **Complete SP500 Scan Workflow:**
  - Live read-only idle film detection — **Start** unlocks as soon as film is inserted and auto-starts after a 10-second countdown (with Pause/Resume and zero film-insert timeout).
  - Real-time strip alignment (`RTSCAN` + `0xb440` `Z`/`X`/`C`/`V` shift keys) when Frame 1 needs manual positioning.
  - Whole-roll forward prescan → reverse-order concurrent grading & fine scan (Modes 0–3, 1/2/4/8-shot Super-CCD honeycomb decode), per-frame `FineKoryo` LED exposure + `PreFineLut` reconciliation, and IR dust & scratch removal.
- **Frontier Darkroom Desktop App (`sp500-desktop`, Tauri 2):**
  - 1-Frame Loupe, 6-Up Light Table, reverse-order filmstrip, live RGB density histogram, Before/After & Split Curtain compare, and automatic swap to high-res preview as each frame finishes.
  - Full host-side **Frontier Look & Tone** controls: Scene Light-Weighting, Tone Curves, independent Highlight/Shadow contrast, Saturation, Hyper-Tone, Hyper-Sharpness, Monotone, High AWB, Skin Weight, **Fuji Green** tint (default ON), and lossless rotation — with automatic sticky Look carry-over to the next frame and **Apply to After**.
  - Authentic **Fujifilm Frontier SP500 ANSI keyboard shortcuts** (`Enter` Confirm, `Space` PASS, `F2` Rotate, `F3` Next Frame, `F4` Auto Reset, `F5` Sharpness / `Alt+F5` Monotone, `F6`/`F12` 6-Up ↔ Loupe, `F7` Apply Grade to Remaining, `F8` Rotate All Remaining, `F9` PASS All Remaining, `F10`/`\` Before/After, `F11` Tone Preset, `Z`/`X`/`C`/`V` first-frame shift, Top-row & Numpad `0`–`9` CMYD keypad).
  - Exports **JPEG** (with EXIF camera, lens, film stock & scanner tags), **TIFF 16-bit**, **PNG**, optional unscaled **16-bit raw TIFF**, and JSON sidecars into auto-incrementing per-roll folders (`R001_YYYYMMDD_...`).

---

## Quick Start (macOS 13+ — Apple Silicon & Intel)

### 1. Plug In the SP500 (No Driver Install Needed)
Because the SP500 exposes a vendor-specific USB interface (`04CB:6121`, class `0xFF`), macOS does not require Zadig, kexts, or third-party USB drivers — `sp500-native` talks to the scanner directly via macOS **IOKit**:
1. Connect the **Fujifilm Frontier SP500** directly to a Mac USB-C / USB-A port using a short USB 2.0/3.x cable (avoid unpowered hubs; High-Speed 480 Mbps is required).
2. Power on the SP500 (keep **no film** inside the carrier on cold boot).
3. On Apple Silicon Macs, if macOS displays **"Allow accessory to connect?"**, click **Allow** (or check *System Settings → Privacy & Security → Allow accessories to connect*).

### 2. Install & Run SP500 Native
1. Download **`SP500-Native-v1.1.0-macos-universal.dmg`** (or build locally with `./scripts/build-macos.sh`) and drag **`SP500 Native.app`** into **Applications**.
   > **First launch (unsigned/ad-hoc builds):** If macOS Gatekeeper warns about an unidentified developer, right-click `SP500 Native.app` → **Open** (or run `xattr -dr com.apple.quarantine "/Applications/SP500 Native.app"`).
2. Launch **SP500 Native**, click **Connect & Start SP500**, configure your roll, insert a film strip, and scan.
3. Press **`⌘Q`** or click **Exit** when done to cleanly power off the SP500 sensor and LED lamp before closing.

- **Logs:** `~/Library/Logs/SP500Native/`
- **Saved preferences:** `~/Library/Application Support/SP500Native/settings.json`
- **Default scan output:** `~/Pictures/SP500/`

---

## Quick Start (Windows 10/11 x64)

### 1. Install the WinUSB Driver (One-Time Setup)
The SP500 must be bound to Microsoft's built-in **WinUSB** driver so `sp500-native` can talk to it directly:
1. Power on your **Fujifilm Frontier SP500** and connect it via USB 2.0.
2. Download and open **[Zadig](https://zadig.akeo.ie/)**.
3. Enable **Options → List All Devices**.
4. Select the Fujifilm SP500 device (**USB ID `04CB 6121`**).
   > **Note:** If the SP500 boots from Loader into Application firmware and enumerates under a second interface/instance, make sure `04CB 6121` is bound to **WinUSB**.
5. Choose **WinUSB** as the target driver and click **Install Driver** (or **Replace Driver**).

### 2. Run SP500 Native
1. Download **`SP500-Native-v1.0.0-win64-portable.zip`** (or the Windows installer) from the Releases page.
2. Extract the entire folder (keep `sp500-desktop.exe` and `WebView2Loader.dll` together in the same folder).
3. Launch **`sp500-desktop.exe`** (ensure **no film** is inside the carrier on cold boot).
4. Click **Connect & Start SP500** (white calibration runs automatically on cold boot with an empty carrier).
5. Configure your roll (Resolution, Film Type, Camera, Lens, Film Stock, Output Folder), insert a film strip, and click **Start Scan Now** (or let the 10-second auto-start countdown launch automatically).
6. When finished scanning, use the top-right **Exit** button to cleanly switch off the SP500 sensor and LED lamp.

> **No scanner attached?** Switch the backend selector to **Mock** to explore the full darkroom workflow with the built-in SP500 simulator.

---

## Frontier SP500 Keyboard Shortcuts

| Key | Action |
|---|---|
| `Enter` / `NumpadEnter` | Confirm current frame & advance (or lock Frame 1 in align mode) |
| `Space` | **PASS** — skip current frame without fine-scanning or exporting |
| `Shift+Space` / `F9` | **ALL PASS** — skip all remaining unconfirmed frames |
| `Z` / `X` / `C` / `V` | First-frame film shift (`Frame ◀◀` / `Micro ◀` / `Micro ▶` / `Frame ▶▶`) |
| `F2` / `Shift+F2` | Rotate frame 90° CW / CCW (`[` / `]` aliases) |
| `F3` / `W` | Jump to waiting / next unconfirmed frame |
| `F4` | Auto Correction — reset CMYD + Frontier Look/Tone to defaults |
| `F5` / `Alt+F5` (`⌥+F5`) | Cycle Hyper-Sharpness / Cycle Monotone (`Off → B&W → Sepia1 → Sepia2`) |
| `F6` / `F12` | Toggle 6-Up Light Table ↔ 1-Frame Loupe (`G` / `L` aliases) |
| `F7` | Apply current frame's full grade to all remaining frames |
| `F8` / `Shift+F8` | Rotate all remaining unconfirmed frames 90° CW / CCW |
| `F10` / Hold `\` | Before / After neutral compare |
| `F11` | Cycle Tone Curve preset |
| `4/7`, `5/8`, `6/9`, `3/1`, `2` | Frontier CMYD keypad (Top row & Numpad: C±, M±, Y±, D±, D=0) |
| `0` / `Backspace` / `R` | Reset CMYD neutral |
| `←` `→` `↑` `↓` / `Tab` | Navigate frames |
| `S` / `K` / `` ` `` / `?` | Split Curtain / Clipping Overlay / Diagnostics Drawer / Shortcuts Help |

> **macOS keyboard note:** Use `⌘C` / `⌘V` to copy & paste frame grades. If macOS intercepts `F3`/`F11`/`F12` for system actions, hold `Fn` (or enable *"Use F1, F2, etc. keys as standard function keys"* in System Settings → Keyboard) or use the single-key aliases `W`, `G`, `\`, and `[` / `]`.

---

## Building from Source

Requires Rust (stable) — no Node.js or frontend bundler needed.

### macOS (Apple Silicon & Intel, macOS 13+)

```bash
# Run core unit + protocol + controller tests
cargo test --manifest-path desktop/src-tauri/Cargo.toml -p sp500-core --lib --test controller --test protocol

# Run desktop bridge & imaging tests
cd desktop/src-tauri
cargo test

# Build & package SP500 Native.app + drag-to-Applications .dmg + sp500-probe CLI
cd ../..
./scripts/build-macos.sh                  # Native host architecture (arm64 or x64)
./scripts/build-macos.sh --universal      # Universal binary (requires both rustup macOS targets)
```

Outputs in `dist/`:
- App bundle: `dist/SP500 Native.app` (ad-hoc signed; pass `--sign-identity "..."` for Developer ID signing)
- Disk image: `dist/SP500-Native-v1.1.0-macos-<arch>.dmg`
- Portable archive: `dist/SP500-Native-v1.1.0-macos-<arch>.tar.gz` (includes `sp500-probe` CLI)

### Windows 10/11 (x64)

Requires Rust (stable) and the WebView2 runtime (pre-installed on Windows 11 and modern Windows 10).

```powershell
# Run core unit + protocol + controller tests
cargo test --features "usb export" --lib --test controller --test protocol

# Run desktop bridge & imaging tests
cd desktop\src-tauri
cargo test

# Build release binaries
cd ..\..
cargo build --release --features "usb export" --bin sp500-probe
cd desktop\src-tauri
cargo build --release
```

Release outputs:
- Desktop app: `desktop\src-tauri\target\release\sp500-desktop.exe` (+ `WebView2Loader.dll`)
- CLI tool: `target\release\sp500-probe.exe`

---

## Documentation

- [`CHANGELOG.md`](CHANGELOG.md) — Release history and `v1.0.0` feature list
- [`docs/PROTOCOL.md`](docs/PROTOCOL.md) — SP500 USB transport, logical channels, EDB messages, DTM bulk transfers, and init sequence
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Windows WinUSB + Rust stack, export format, and hardware bring-up validation
- [`docs/SCAN_FLOW.md`](docs/SCAN_FLOW.md) — Per-roll forward prescan + pipelined reverse fine-scan architecture
- [`docs/BACKEND_API.md`](docs/BACKEND_API.md) — `ScannerController` session API, safety gates, and Tauri IPC bridge
- [`docs/UNIT_IDFILE.md`](docs/UNIT_IDFILE.md) — Unit ID calibration file layout (`0x3128`)

## Clean-Room & IP Hygiene

No Fujifilm binaries, firmware images, LUT files, or parameter files are included in this repository. All protocol constants, image processing models, and UI bindings are clean-room implementations created for hardware interoperability. Licensed under the [MIT License](LICENSE).
