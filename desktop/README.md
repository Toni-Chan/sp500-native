# SP500 Native Desktop (Tauri 2)

Modern Frontier darkroom workstation UI built with **Tauri 2** and a zero-bundler HTML/CSS/ES-module frontend over `sp500-core`.

This directory is completely self-contained (`desktop/src-tauri/Cargo.toml` references `sp500-core` via path dependency `../..`) so UI iterations never touch backend protocol files in `src/`.

## Features

- **Calibrated Darkroom Workspace**: Neutral surfaces with **18% neutral gray (`#777777`) as the default viewing background** (plus Darkroom Charcoal and Obsidian surround toggles) for accurate color balance judgment.
- **Frontier Dual Views**:
  - **Loupe (1-Up)**: Fit / 100% / 200% zoom with drag-to-pan, preview rotation, live **Before / After** toggle (`Space` or `\`), draggable vertical **Split Curtain** (`S`), and highlight/shadow **Clipping Overlay** (`X`).
  - **6-Up Light Table (`G`)**: Paginated Frontier MS01-style 2×3 contact sheet in reverse scan order (`F0N → F01`) with live grading right on the grid.
- **Reverse-Order 35mm Filmstrip**: Live prescan streaming, status stripe, active fine-scan highlight, waiting-frame jump alert, and inline `C/M/Y/D` badges.
- **Optical C/M/Y/D Grading Inspector**:
  - Real-time 256-bin **RGB + Luminance histogram** computed directly from the 10-bit `Frame10` buffer (with shadow/highlight clip percentages).
  - Custom bipolar center-zero C/M/Y/D gradient sliders (`−10..+10`) + exact optical density readout (`ΔD` R/G/B).
  - Tactile **interactive Frontier Keypad** (`4/7 C`, `5/8 M`, `6/9 Y`, `3/1 D`, `2 = D 0`, `Enter`) with live keypress highlight, plus **Copy / Paste / Apply to Remaining**.
- **Hardware Safety & Diagnostics**:
  - Read-only by default; explicit Safety Popover for Loader boot (`0x1077`), Hardware Arming (`PWRON`/carrier/lamp/scan), and Preflight Override (`prescan_force`).
  - Built-in **Mock Scenarios** (Normal App + Unit ID, Loader Stage, Carrier Link Error `0x14b4`) to test UI states without hardware.
  - Collapsible bottom drawer with filterable **Capture Log**, **S3–S6 Handshake + Decoded `Luke_U_idfile.bin` Unit ID Calibration**, **Read-Only Watch (5 s)**, and **Saved Outputs** browser.

## Build & Run (No Node.js Required)

Because the frontend uses native ES modules with Tauri 2 asset embedding, only Rust / Cargo (plus WebView2 on Windows, built into Windows 10/11, or WKWebView built into macOS) is needed:

```bash
cd desktop/src-tauri

# Run against the simulated SP500 scanner
SP500_GUI_BACKEND=mock cargo run

# Auto-connect + prescan + pre-confirm demo frames for quick UI testing
SP500_GUI_BACKEND=mock SP500_GUI_AUTOSCAN=1 cargo run

# Run unit tests (binary RGBA + histogram renderer + bridge state)
cargo test

# Release build (Windows 10/11 x64 or macOS 11+ Big Sur and newer)
cargo build --release
```

### Packaging for macOS (`.app` + `.dmg`)

From the repository root on macOS (Apple Silicon or Intel):

```bash
./scripts/build-macos.sh             # Native arch: dist/SP500 Native.app + .dmg + .tar.gz
./scripts/build-macos.sh --universal # Universal (arm64 + x86_64) via lipo
```

macOS runtime paths:
- **Logs:** `~/Library/Logs/SP500Native/`
- **Settings:** `~/Library/Application Support/SP500Native/settings.json`
- **Default scan output:** `~/Pictures/SP500/`
- **USB transport:** Native macOS IOKit via `nusb` (no Zadig or driver install required).
- **Safe Quit:** `Cmd+Q` and window close prompt to power off the SP500 sensor/LED lamp (`0xb389 → 0x3103`) whenever a scanner session is active.

### Packaging for Windows (Setup Wizard with Automatic WinUSB Driver)

On Windows 10/11 x64 (`tauri.windows.conf.json` is automatically merged on Windows):

```powershell
# Generate drivers\windows\sp500_winusb.cat (uses WDK Inf2Cat or Windows SDK makecat)
.\scripts\build-winusb-cat.ps1

# Build the NSIS Setup Wizard (runs per-machine and automatically installs SP500 WinUSB driver)
cd desktop\src-tauri
cargo tauri build
```

Windows runtime paths & driver UX:
- **Automatic Setup:** The NSIS Setup Wizard runs `driver\Install-SP500Driver.ps1` automatically during install (works whether the SP500 is plugged in now or later).
- **In-App One-Click Setup:** If the driver is missing or overridden (e.g., Portable ZIP), Stage 1 shows a one-click **Install SP500 USB Driver** card (also available anytime in the Safety popover).
- **Logs:** `%LOCALAPPDATA%\SP500Native\logs\` when installed under `Program Files`, or `sp500-logs\` beside the `.exe` when running portable.
- **Settings:** `%LOCALAPPDATA%\SP500Native\settings.json`

## Backend Integration Contract (Ready for Real USB Probing)

All interaction with `sp500-core` is isolated inside [src-tauri/src/bridge.rs](src-tauri/src/bridge.rs) and [src-tauri/src/commands.rs](src-tauri/src/commands.rs):

| Backend Surface (`sp500-core`) | Desktop Bridge Integration | Notes |
| --- | --- | --- |
| `usb::UsbScanner::open` / `handshake::run` | `AppState::spawn_connect` | Streams `S3`–`S6` steps live, handles `0x1077` Loader → Application USB re-enumeration (up to 60 s). |
| `scanflow::prescan_roll` / `fine_worker` | `AppState::spawn_start_roll` | Mirrors `FrameState`, `waiting_for`, `scanning`, and outputs in `BridgeInner` (never nests `inner` and `sh.0` locks). |
| `status::CarrierStatus` / `idfile::IdFile` | `AppState::extract_telemetry_from_scanner` | Decodes carrier status, `0x14b4` link-error safety lock, and `Luke_U_idfile.bin` calibration uploaded during `INITIALIZE`. |
| `Scanner::watch` | `AppState::spawn_watch` | Non-invasive read-only diagnostic watch (`Watch 5 s`). |
| `render::Adjust` / `export::renderer_for` | `imaging::render_binary` | Matches `export::write_frame` pixel-for-pixel (including B&W luminance) + 256-bin R/G/B/Luma histogram over raw binary IPC. |

### Pending Hardware Setting Panels

The sidebar includes a collapsible **Scanner Settings (Pending USB)** staging section ready to be promoted into live interactive panels once the backend USB probing agent confirms the real SP500 wire commands:
1. **Light Source & LED Currents** (R/G/B/IR drive tuning & lamp warm-up status)
2. **ScannerCorrect Calibration** (`0x311a` dark/white shading & flat-field capture)
3. **Carrier Gate & Frame Crop** (NC/SC/IX masks, frame registration, and advance nudging)
4. **IR Dust Removal & Honeycomb Chidori** (4-plane IR mask preview & row interpolation toggle)
5. **Film Channels & Base Density** (`0xb114` roll base density & `spektrafilm` look presets)
