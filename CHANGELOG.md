# Changelog

All notable changes to **SP500 Native** are documented in this file.

## [1.1.0] — 2026-12-17

Adds full **macOS 13+ (Apple Silicon & Intel)** native support, **135 Half-Frame (`135H`)** scanning mask & calibration support, plus full **carrier removal / film jam detection and re-identification** using the decoded Frontier `ErrorScn.tbl` and `ScanMain` mask-change protocols.

### Automatic Windows WinUSB Driver Setup (Zero Zadig)
- **Clean-Room Inbox WinUSB Package (`drivers/windows/`)**: Added `sp500_winusb.inf` (universal Windows 10/11 INF binding Microsoft's inbox `winusb.sys` to `USB\VID_04CB&PID_6121` with `DeviceInterfaceGUIDs={EB40A4CF-0404-44CE-AD40-C749C227E3F9}` and `PnpLockdown=1`), `sp500_winusb.cdf` + `scripts/build-winusb-cat.ps1` (`Inf2Cat` / Windows SDK `makecat`), idempotent elevated `Install-SP500Driver.ps1` (ephemeral per-machine signing key destroyed immediately after catalog signing, `pnputil /add-driver /install` for pre-staging + live plug-in, and `UpdateDriverForPlugAndPlayDevicesW` force-switch if another driver was bound), `Uninstall-SP500Driver.ps1`, and double-clickable `Install-SP500-Driver.cmd`.
- **Integrated Windows Setup Wizard (`tauri.windows.conf.json` + NSIS hook)**: Configures `perMachine` NSIS setup wizard with `NSIS_HOOK_POSTINSTALL` running native 64-bit `Install-SP500Driver.ps1` automatically so users can connect immediately after clicking Finish; `log_dir()` automatically falls back to `%LOCALAPPDATA%\SP500Native\logs` when installed under read-only `Program Files`.
- **In-App One-Click Driver Status & Setup (`win_driver.rs` + Stage 1 UI)**: Detects Windows `04CB:6121` WinUSB readiness without UAC and surfaces a one-click **Install SP500 USB Driver** card on Stage 1 (and **Install / Repair** in Safety popover) for Portable ZIP users or driver overrides, localized across `en`, `zh-CN`, `ja`, and `es`.

### macOS Support (Apple Silicon & Intel)
- **Native IOKit USB Backend (`sp500-core`)**: Hardened `nusb` USB open path for macOS IOKit — automatically selects USB configuration 1 when vendor-specific `04CB:6121` enumerates unconfigured, retries briefly while IOKit registers interface 0 after configuration/re-enumeration, exits reader threads cleanly on USB disconnect, and surfaces macOS-specific troubleshooting hints (no Zadig or driver install needed).
- **Native macOS Desktop Integration (`sp500-desktop`)**:
  - Uses standard macOS paths (`~/Library/Logs/SP500Native` for logs, `~/Library/Application Support/SP500Native/settings.json` for persistent settings, `~/Pictures/SP500` for default scan output) so `.app` bundles stay read-only and signed.
  - Switched native folder/file pickers to non-blocking `rfd::AsyncFileDialog` sheet modals for macOS WKWebView safety.
  - Intercepts `Cmd+Q` / Quit menu and window close (`Cmd+W` / red button) when an SP500 session is active to prompt for clean sensor & LED lamp power-off (`0xb389 → 0x3103`), and always releases the USB interface on exit.
  - WebKit/WKWebView frontend polish (`-webkit-backdrop-filter`, `-webkit-user-select`, `<dialog closedby="any">` fallback light-dismiss, platform-aware USB and `⌘`/`⌥` shortcut labels).
- **Packaging & Release CI**: Added full multi-resolution Retina `icon.icns`, `bundle.macOS` config in `tauri.conf.json`, standalone `./scripts/build-macos.sh` builder (producing signed `SP500 Native.app`, drag-to-Applications `.dmg`, portable `.tar.gz`, and `SHA256SUMS` for native or `--universal` arm64+x86_64 builds without Node.js), and a Universal macOS release job in `docs/github-release-workflow.yml`.

### 135 Half-Frame (`135H`) Support
- **Hardware Mask & Calibration Protocol (`sp500-core`)**: Added `ScanMask` (`Full135` / `Half135`) implementing the exact `WRT_MODE (0x3130)` mask word (`0x0000` vs `0x0003`), `NoticeMask2Gmb (0xb38a)` mask ID (`1` vs `2`), and `SCANNERCORRECT (0x311a)` calibration mode (`1` for `135F`, `3` for `135H`).
- **Exact Half-Frame Geometry**:
  - `RTSCAN (0x3107)`: `(4, 48, 121, 97)` (vs `121×181` for `135F`).
  - `PRESCAN (0x310c)`: `241×212` (`306,552` bytes, `cond(8, 86)`, `rect_a=(169, 116, 1711, 153)`), active preview crop `213×154`, and half-frame inter-frame clear-strip sampling for `RollBaseDensity`.
  - `FINESCAN (0x3110)`: CCD window `(172, 462, 1704, 612)` yielding `~1703×1224` (Mode 1) and `~3406×2446` (Mode 2) output dimensions.
- **Mask Safety & Locking**: Mask switching is only permitted during roll setup while the carrier is empty and locks automatically once prescan starts. Detects missing physical half-frame mask (`0xb129 0x0fb8` / `W-SP-4424`) during calibration.
- **Desktop & CLI Controls**: Added Stage 2 **135 Scanning Mask** selector (`135 Full` / `135 Half`) with **Apply Mask & Calibrate**, dynamic resolution labels, sidebar mask toggle, and `--mask 135f|135h` in `sp500-probe`.

### Carrier Removal, Film Jam & Re-Identification Recovery
- **Decoded `ErrorScn.tbl` Table (`sp500-core::status`)**: Categorized lookup for carrier removal/missing (`0x1388`, `0x13c8`, `0x14b4`, `0x1518`, `0x1519`, `0x15e7`), upper cover/lock (`0x13cc`, `0x145b`), film jam/feed/remains (`0x13ba`, `0x13ee..0x13ff`, `0x1526..0x1566`, `0x15e2..0x15e6`), mask mismatch (`0x0fb8..0x0fba`, `0x1451`, `0x1452`, `0x1ba6`), calibration (`0x1392`, `0x15e0`, `0x15e1`), carrier data sync (`0x15ed`, `0x15ee`), and CMM/protocol errors (`0x3201..0x3210`).
- **Live Carrier Recovery (`reidentify_carrier`)**: Idle monitor automatically services `0x3128` carrier calibration/error-log uploads (`CyA...Aj.dat` / `CyA...Err.dat`) on tray reseat, detects `0xb105` ready (`kind=1`, `not_initialised=false`, `comm_error=false`), and re-applies `0x3130` → `0xb38a` → optional `0x311a` calibration without restarting the app or scanner.
- **Desktop UI & Mock Testing**: Added Live Carrier Health & Jam Recovery card with `ErrorScn.tbl` error badge, recovery guidance, live `0x15ee` sync indicator, **Re-identify & Calibrate Carrier** / **Re-identify Only** buttons, plus Mock mode buttons to simulate carrier removal, film jam, and carrier reinstall.

### Debug Mode & Internationalization (`sp500-desktop`)
- **Debug Mode Toggle (Bottom-Right Corner)**: Off by default in regular mode so the UI stays clean and fast:
  - Per-packet USB logging (`OUT`/`IN`/`DECODE` hex & decoded EDB filters), Mock simulator controls, JSON sidecar export (`.json`), and refined initialization handshake step badges (`LINK`/`STATE`/`S7a`..`S7c`) are active **only in Debug Mode**.
  - Regular mode keeps error/warning logging, live hardware state telemetry, carrier recovery cards, and defaults **White Calibration on Connect (`0x311a`)** to enabled.
- **Internationalization (i18n)**: Added instant language switching in the top bar for **English (`en`)**, **Simplified Chinese (`简体中文`)**, **Japanese (`日本語`)**, and **Spanish (`Español`)**, persisted across sessions.

## [1.0.0] — 2026-12-16

First public production release for Windows 10/11 (x64, WinUSB) with full Fujifilm Frontier SP500 hardware support.

### Hardware & USB Protocol (`sp500-core`)
- Native WinUSB driver (`nusb`, VID `04CB` / PID `6121`) — no Windows XP VM, virtual machine passthrough, or legacy Fujifilm drivers required.
- Seamless startup & session resume (`RUNNINGLOG 0x3104` check): cold-boots from Loader (`0x1077`), powers carrier (`0x3493`/`0x3440`), services Unit ID calibration upload (`0x3128`), and resumes transparently if the app restarts while the scanner is still powered on.
- Optional cold-boot white calibration (`SCANNERCORRECT 0x311a`, gated on empty carrier) and clean sensor/lamp power-off on explicit Exit (`FILMEJECT 0x3119` → `0xb389` → `POFFCHK 0x3103`).
- Real-time strip intake (`RTSCAN 0x3107`/`0x3109`/`0x310a`) with automatic + interactive manual first-frame alignment (`CY_FILM_ADJUST 0xb440`, `Z`/`X`/`C`/`V` + arrow keys).
- Multi-roll stability: pulls & releases auxiliary dual-exposure prescan CMM SDRAM buffers (`Area B`) to prevent `0x3205` (`I-SP-4396`) memory exhaustion across rolls, and discards stray leading short packets on `EP 0x82` to prevent channel-shifted false colors.
- Fine-scan Modes 0–3 (1/2/4/8-shot Super-CCD honeycomb decode), per-frame `FineKoryo` LED exposure (`Lightexp R/G/B`) + `PreFineLut` reconciliation, and IR dust & scratch removal (`Off / Low / Normal / High`).
- Read-only idle film insertion monitor with indefinite wait (no artificial film-insert timeout).

### Frontier Color Science & Export
- Clean-room Frontier S2 negative pipeline: `SP500_NEGA_MTX`/`GAIN` density matrix, roll-level `RollBaseDensity` (`CalculateBaseDensity`), `NegaAe` exposure baseline, `STDTONE` Hurter–Driffield paper curve, and Fujicolor Crystal Archive subtractive paper gamut (`EZ2PD → sRGB`).
- Full host-side **Frontier Look & Tone** controls: Scene Light-Weighting (`Normal / Cloudy / Backlight / Strobe`), Tone Curves, independent Highlight & Shadow contrast, Saturation, Hyper-Tone, grain-protected Hyper-Sharpness, Monotone (`B&W / Sepia`), High AWB, Skin Weight, **Fuji Green** tint (default ON, optional toggle), and lossless orientation rotation.
- Exports JPEG (8-bit with full EXIF including camera, lens, film stock, and scanner metadata), TIFF 16-bit, PNG 8-bit, optional unscaled 16-bit raw TIFF, and JSON sidecars into auto-incrementing per-roll folders (`R001_YYYYMMDD_...`).

### Desktop Darkroom UI (`sp500-desktop`)
- Tauri 2 darkroom interface with 1-Frame Loupe, 6-Up Light Table, reverse-order filmstrip, live RGB histogram, Before/After & Split Curtain compare, and automatic high-res preview swap when fine scans complete.
- Authentic Fujifilm Frontier SP500 ANSI keyboard bindings (`Enter` Confirm, `Space` PASS, `F2` Rotate, `F3` Next Frame, `F4` Auto Reset, `F5` Sharpness / `Alt+F5` Monotone, `F6`/`F12` 6-Up ↔ Loupe, `F7` Apply Grade to Remaining, `F8` Rotate All Remaining, `F9` PASS All Remaining, `F10`/`\` Before/After, `F11` Tone Preset, `Z`/`X`/`C`/`V` first-frame shift, Top-row & Numpad `0`–`9` CMYD keypad).
- Sticky Look/Tone/Effects/Fuji Green settings carry automatically onto the next frame, plus **Apply to After** to propagate look settings to all subsequent frames without overwriting per-frame DCMY or rotation.
- Stage 2 auto-detects film insertion: **Start** stays disabled while the carrier is empty, activates immediately on film insertion, and auto-starts after a 10-second countdown (with Pause/Resume).
