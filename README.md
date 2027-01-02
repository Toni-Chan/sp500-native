# SP500 Native

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

**Cross-platform native desktop app and host driver for the Fujifilm Frontier SP500 film scanner.**

Scan 35mm film directly on modern **Windows 10/11** and **macOS 11+ (Apple Silicon & Intel)** computers — no Windows XP virtual machine, no legacy Fujifilm software, and no proprietary binaries required.

---

## Install & Quick Start

Download the latest release (**`v1.7.3`**) from the **[GitHub Releases page](https://github.com/Toni-Chan/sp500-native/releases/latest)**:

| Platform | Download | How to Install |
|---|---|---|
| **Windows 10 / 11 (64-bit)** | `SP500-Native-v1.7.3-win64-setup.exe` *(or `SP500-Native-v1.7.3-win64-portable.zip`)* | Run the Setup Wizard — everything (including WinUSB support) is configured automatically. |
| **macOS — Apple Silicon** *(M1 / M2 / M3 / M4)* | `SP500-Native-v1.7.0-macos-arm64.dmg` *(latest macOS build on Releases)* | Open the `.dmg` and drag **`SP500 Native.app`** into **Applications**. |
| **macOS — Intel 64-bit** *(macOS 11.0 Big Sur & newer)* | `SP500-Native-v1.7.0-macos-x64.dmg` *(latest macOS build on Releases)* | Open the `.dmg` and drag **`SP500 Native.app`** into **Applications**. |

> **macOS first launch:** No USB drivers are needed on macOS. Because open-source releases are not notarized with a paid Apple Developer account, clear Gatekeeper quarantine once in **Terminal** after copying the app to `/Applications`:
> ```bash
> xattr -dr com.apple.quarantine "/Applications/SP500 Native.app"
> ```

### First Scan
1. Connect your **Fujifilm Frontier SP500** directly to a USB port (avoid unpowered hubs) and power it on with **no film** inside the carrier. *(On Apple Silicon Macs, click **Allow** if macOS asks to allow the USB accessory.)*
2. Open **SP500 Native** and click **Connect & Start SP500**.
3. Choose your roll settings (`135 Full`, `135 Half-Frame`, or `135 XPan 24×65`), insert your film strip, grade, and press **`Enter`** on each frame to fine-scan and export.
4. Click **Exit** (or press **`⌘Q`** on macOS) when finished to cleanly power off the scanner's lamp and sensor.

> Want to explore the darkroom interface without a scanner connected? See [Mock Simulator Mode](docs/INSTALLATION.md#trying-without-a-scanner-mock-simulator-mode).

---

## Inside the Darkroom UI

SP500 Native is built around a fast, keyboard-first 3-stage Frontier lab workflow in a 2-column no-scroll darkroom layout:

```mermaid
flowchart LR
    S1["Stage 1: Connect &amp; Calibrate"] --> S2["Stage 2: Order Setup &amp; Film Insert"]
    S2 --> S3["Stage 3: Frontier Darkroom<br/>(1-Up Loupe / 6-Up Light Table)"]
    S3 --> S4["Async Fine-Scan &amp; Export<br/>+ Contact Sheet"]
```

### Stage 1 — Connect & Initialize
- One-click **Connect & Start SP500** handles both cold-boot initialization and seamless session resume on an already-powered scanner.
- Optional startup **white & IR debris calibration** (`SCANNERCORRECT 0x311a`, enabled by default in regular mode).
- Built-in Windows **WinUSB driver status & one-click repair** card (also accessible anytime from the **Safety** popover).

### Stage 2 — Order Setup & Film Insertion
- **Mask, Carrier & Film Selectors:** `135 Full (24×36)`, `135 Half (24×18)`, and `135 XPan (24×65)` panoramic dual-scan stitching, plus **MFC-10AR Manual Film Carrier** support (5-bit optical mask detection for `135F`, `135H`, `135 Mount`, and `Calibration Plate` with automatic bidirectional `MFC-10AR ↔ NC-100AR` hot-swap recovery); `C-41 Color Negative`, `E-6 Slide / Reversal`, and `B&W Negative` with **135 DX film-stock & per-frame FNS edge number decoding**.
- **Format Management (`0220` / `0241`):** Customizable presets including `16-Base`, `4-Base`, `10×15"`, `Max 12×18"`, `Full Border / Bobach (85%)`, `Native 1:1`, and user-defined custom sizes with per-preset magnification and motor auto-centering.
- **Lab Order Tracking:** Configurable **3–6 digit Order IDs** with Frontier-style shift-register entry (new digits push out old leading digits — great for **USB HID barcode readers**), persistent **Request User**, and camera / lens / film stock EXIF metadata.
- **Recalibrate (Debris / White):** Prominent optical/debris recalibration buttons in the Stage 2 header, top bar, and bottom status bar with amber attention highlight after carrier reseat or calibration requests.
- **Film Insert & Carrier Safety:** Automatic film detection with **10 s auto-start** (or press **Start** immediately), plus a latched **4-step Carrier Jam Recovery** guide (`Remove Carrier & Film → Reinstall Empty → Sync → Confirm Normal`) whenever the scanner reports stuck film.

### Stage 3 — Frontier Darkroom Workspace
- **Dual Viewing Modes:** Switch between **1-Frame Loupe** (zoom/pan, **Before/After** `\`, draggable **Split Curtain** `S`, **Clipping Overlay** `K`) and **6-Up Light Table** (`G`, atomic 6-frame batch confirm `Enter`), over neutral 18% gray, charcoal, or obsidian viewing surrounds.
- **Live Reverse-Order Filmstrip:** Square thumbnails stream in real time during prescan (preserving rotated framing), then automatically swap to sharp high-res fine-scan previews as exports finish in the background.
- **Optical Grading Inspector (Right Panel):**
  - Live 256-bin **RGB + Luminance histogram** computed directly from the 10-bit negative/slide buffer.
  - Linear bipolar **C / M / Y / D** sliders paired with the interactive **Frontier Keypad** (`4/7` `5/8` `6/9` `3/1` `2`, integer steps via keyboard/buttons) and **Hold** live-coupled grading.
  - **Frontier Look & Tone** controls: Scene Light-Weighting (`Normal`, `Cloudy`, `Backlight`, `Strobe`), Tone Curve presets, independent Highlight/Shadow contrast, Hyper-Tone, Hyper-Sharpness & grain suppression, Saturation, Monotone/Sepia, and the **Fuji Green** toggle (`frontier-v4` split-toning).
  - Rotation (`F2` / `[` `]` / `Shift+F2` rotate all), non-interrupting per-frame shifts (`Z` `X` `C` `V` + **Shift All**), and reversible **PASS** (`Space` / `F9`).
- **Automatic Manual First-Frame Alignment:** When `FRAME_EXECUTION (0x311b)` cannot auto-lock Frame 1, the live `RTSCAN` strip viewer opens automatically with a center crosshair and jog controls.
- **Deferred Post-Scan Grading & Parallel Export Queue:** Fine-scanned frames remain live-editable and **PASS / Undo PASS** reversible with a 10 s auto-export countdown, bounded parallel multi-frame batch saving, and a non-blocking background roll-export queue so finishing a roll immediately frees the scanner for the next roll.
- **Settings, Official Tables, Languages & Debug Mode:** Persistent **User & Lab Settings** (save folder, tokenized folder name templates, author/copyright EXIF, customizable 2:3 vertical **Contact Sheets**, deferred export toggle, and **Opt-In Official Frontier S2 Profile Tables**), 4-language UI (`English`, `简体中文`, `日本語`, `Español`), and a bottom-right **Debug Mode** toggle for live USB packet logs and the built-in **Mock Simulator**.

---

## Scanning Speed (`v1.6.1`)

`v1.6.1` decouples host post-processing onto a bounded FIFO background export worker, parallelizes rendering/resizing/sharpening across CPU cores, and removes a redundant first-frame Auto-Focus pass — reaching the SP-500's physical Mode 2 hardware+USB floor:

| Roll (SP-500 Mode 2 + Digital ICE) | Output Resolution | Before (`v1.6.0`) | After (`v1.6.1`) | Speedup |
|---|---|---:|---:|---:|
| **135F** (37 frames) | `5400×3600` (19.4 MP) | `12.61 s/fr` median (`7.68 min`) | **`6.59 s/fr` median (`3.94 min`)** | **1.95× faster** mean (`36/36 < 7 s`) |
| **135 XPan** (20 frames) | `9750×3600` (35.1 MP) | `24.10 s/fr` median (`7.62 min`) | **`13.10 s/fr` median (`4.24 min`)** | **1.84× faster** (at 2.6× more pixels) |

---

## Color Accuracy & Frontier Parity

SP500 Native supports two color processing modes — both sharing the same 12-bit DippA pipeline architecture:

- **Built-In Clean-Room Engine (Default):** Zero proprietary files required; works out of the box on Windows and macOS using clean-room Frontier S2 models (`NegaAe`, `UNDER_OVER`, `CONTRAST`, `HYPER_TONE`, `STDTONE`, `COLOR3D`, and Crystal Archive `OUTPUT_3DLUT`).
- **Opt-In Official Frontier S2 Tables (Optional):** Users who have access to their own Frontier S2 system files can optionally import `ColorData.dat`, `FS3D_PD2Srgb.prf`, `NegaRefParam.dat`, and `NegaAeParam.dat` via **Settings → Official Frontier S2 Profile Tables** (stored locally in `%LOCALAPPDATA%\SP500Native\frontier-data\` on Windows, `~/Library/Application Support/SP500Native/frontier-data/` on macOS, or via `SP500_FRONTIER_DATA_DIR`). **No Fujifilm files are bundled in this repository or in release installers.**

> **Where to find the optional tables:** SP500 Native does not host or distribute Fujifilm files. If you want to enable this optional mode, you will need to supply the 4 tables yourself (`ColorData.dat`, `FS3D_PD2Srgb.prf`, `NegaRefParam.dat`, `NegaAeParam.dat`). Most SP500 owners already have a Frontier S2 / FE workstation beside the scanner or in a Windows XP VM — you can copy them straight out of `Fujifilm\StgLayer\Config\ImgSys\Profile\` (`Preference\Common\ColorData.dat`, `Profiles\Output\FS3D_PD2Srgb.prf`, `Setup\Scnrng\NegaRefParam.dat`, `Setup\Scnrng\NegaAeParam.dat`) and point the Settings importer directly at that folder (or at a flat folder containing the 4 files), or source them independently from external archives if you no longer have the original PC. The same 4 data files work identically on both Windows and macOS.

### 9-Roll True Fuji S2 Oracle (`N=84`, `sharp=-3`, `HT=Off`)

Measured against live 32-bit `FdiaSetup.dll + FdiaPreference.dll + FS3D_PD2Srgb.prf` reference renders:

| Roll (Frames) | Clean-Room `ΔE76` | Clean-Room `ΔE2000` | Clean-Room `dY50 / dYstd` | Official Tables `ΔE76` | Official Tables `ΔE2000` | Official Tables `dY50 / dYstd` |
|---|---:|---:|---:|---:|---:|---:|
| **`3639` (36f)** | `4.28` | `3.44` | `−4.1 / 10.9` | **`3.58`** | **`2.75`** | `+2.2 / 9.9` |
| **`0011` (6f)** | `4.17` | `3.25` | `+10.8 / 8.9` | `4.22` | `3.28` | `+12.0 / 5.6` |
| **`0014` (6f)** | `7.04` | `5.41` | `— / 10.0` | **`6.66`** | **`4.85`** | `— / 6.1` |
| **`0015` (6f)** | `6.67` | `4.85` | `−9.5 / 8.6` | `6.97` | **`4.82`** | **`−0.2 / 4.1`** |
| **`DEV 4` (54f)** | `5.04` | `—` | `+1.2 / 13.6` | **`4.63`** | `—` | `+6.8 / 11.8` |
| **`ALL 9` (84f)** | `6.94` | `5.08` | `+3.8 / 15.1` | `6.99` | **`4.85`** | `+9.0 / 12.6` |

![True Fuji Oracle vs Clean-Room vs Official Tables](docs/images/color_oracle_comparison.jpg)

### Real SP-500 Scan (`3642`) vs Genuine Frontier FE (`N=32`, `HT=Auto`)

Matched against genuine Frontier FE scans (`ZNCC ≥ 0.70`):

| Pipeline (`HT=Auto`) | `p05 / p50 / p95` | `dP50` | `MAE(P50)` | `dP95` | `MAE(P95)` |
|---|---:|---:|---:|---:|---:|
| **Real Frontier FE** *(reference, 36f)* | `47.9 / 156.5 / 218.2` | — | — | — | — |
| **v1.7.3 Clean-Room** *(default)* | `54.8 / 165.4 / 223.3` | `+6.78` | `14.03` | `+1.81` | `8.31` |
| **v1.7.3 Opt-In Official Tables** | **`50.2 / 155.6 / 217.4`** | **`−1.16`** | **`8.84` (−37%)** | `−1.94` | **`6.56` (−21%)** |

![Real Frontier FE vs Clean-Room vs Official Tables](docs/images/color_frontier_fe_comparison.jpg)

---

## Key Features

- **Cross-Platform Native Support:** Runs natively on Windows 10/11 and macOS 11+ (Apple Silicon & Intel 64-bit) with direct USB communication and automatic session resume.
- **Complete 35mm Film Workflow:** Supports `135 Full`, `135 Half-Frame (135H)`, and `135 XPan (24×65)` dual-scan panoramic stitching; `C-41`, `E-6` slide, and `B&W` film modes; automatic film insertion, live `RTSCAN` Frame 1 alignment, per-frame shifts (`Z`/`X`/`C`/`V` + **Shift All**), 4-step carrier jam recovery, and IR dust & scratch removal.
- **Frontier v4.1 Color & Tone Engine:** Clean-room Hurter-Driffield per-channel `STDTONE`, `COLOR3D`, Crystal Archive paper gamut `OUTPUT_3DLUT`, scene light-weighting, Hyper-Tone, grain-protected Hyper-Sharpness, 2-stage anti-aliased resizing, and multi-core parallel execution.
- **High-Speed Async Pipeline:** Bounded FIFO background export overlaps decode/IR/stitch/render/JPEG/preview directly behind hardware capture (`~6.59 s/frame` in Mode 2 `5400×3600`) and overlaps final-frame export with `FILMEJECT`.
- **Lab-Ready Exports & Metadata:** JPEG (with camera, lens, film stock, Order ID, and author/copyright EXIF), 16-bit TIFF, PNG, optional 16-bit raw TIFF, tokenized per-roll folders, and customizable 2:3 vertical Index Prints / Contact Sheets.
- **Multi-Language Interface:** Built-in English, Simplified Chinese (`简体中文`), Japanese (`日本語`), and Spanish (`Español`).

---

## Guides & Documentation

### User Guides
- **[Installation, Portable Packages & Troubleshooting](docs/INSTALLATION.md)** — Portable ZIP/tarball setup, file locations, macOS Gatekeeper & USB notes, Windows driver repair/uninstall, and Mock simulator mode
- **[Frontier SP500 Keyboard Shortcuts](docs/KEYBOARD_SHORTCUTS.md)** — Complete Frontier ANSI grading, transport, Hold grading, and macOS key reference
- **[Release Notes & Changelog](CHANGELOG.md)** — What's new in `v1.7.3` and full version history

### Developer & Technical Guides
- **[Building & Packaging from Source](docs/BUILDING.md)** — Compiling, testing, and building installers for macOS and Windows (Rust only — no Node.js needed)
- **[Desktop App Overview](desktop/README.md)** — Tauri 2 darkroom frontend architecture and development tips
- **[Frontier Color & Tone Science](docs/FRONTIER_COLOR_SCIENCE.md)** — Clean-room `frontier-v4` pipeline stages, film/paper tone model, and calibration benchmarks
- **[USB Protocol Reference](docs/PROTOCOL.md)** — SP500 USB transport, logical channels, EDB messages, DTM bulk transfers, and init sequence
- **[Architecture Overview](docs/ARCHITECTURE.md)** — Host driver stack, export format, and bring-up design notes
- **[Scan Flow Design](docs/SCAN_FLOW.md)** — Per-roll forward prescan and pipelined reverse fine-scan architecture
- **[Backend API Reference](docs/BACKEND_API.md)** — `ScannerController` session API, safety gates, and Tauri IPC bridge
- **[Unit ID Calibration Layout](docs/UNIT_IDFILE.md)** — Scanner calibration file layout
- **[Hardware Bring-Up & CLI Guide](README_HARDWARE_TEST.md)** — Diagnostics and testing with the `sp500-probe` CLI

---

## Clean-Room & License

No Fujifilm binaries, firmware images, LUT files, or parameter files are included in this repository. All protocol constants, image processing models, and UI bindings are clean-room implementations created for hardware interoperability. Licensed under the [MIT + NO CLAUDE License (`MITNC-1.0`)](LICENSE) (`LicenseRef-MITNC-1.0`, source-available) — MIT-style permissions for all non-excluded parties; excludes Anthropic, PBC and its Affiliates, with text-and-data-mining rights reserved.
