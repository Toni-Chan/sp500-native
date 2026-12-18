# SP500 Native

**Cross-platform native desktop app and host driver for the Fujifilm Frontier SP500 film scanner.**

Scan 35mm film directly on modern **Windows 10/11** and **macOS 11+ (Apple Silicon & Intel)** computers — no Windows XP virtual machine, no legacy Fujifilm software, and no proprietary binaries required.

---

## Install & Quick Start

Download the latest release (`v1.2.0`) from the **[GitHub Releases page](https://github.com/Toni-Chan/sp500-native/releases/latest)**:

| Platform | Download | How to Install |
|---|---|---|
| **Windows 10 / 11 (64-bit)** | `SP500-Native-v1.2.0-win64-setup.exe` | Run the Setup Wizard — everything (including USB support) is configured automatically. |
| **macOS — Apple Silicon** *(M1 / M2 / M3 / M4)* | `SP500-Native-v1.2.0-macos-arm64.dmg` | Open the `.dmg` and drag **`SP500 Native.app`** into **Applications**. |
| **macOS — Intel 64-bit** *(macOS 11.0 Big Sur & newer)* | `SP500-Native-v1.2.0-macos-x64.dmg` | Open the `.dmg` and drag **`SP500 Native.app`** into **Applications**. |

> **macOS first launch:** No USB drivers are needed on macOS. Because open-source releases are not notarized with a paid Apple Developer account, clear Gatekeeper quarantine once in **Terminal** after copying the app to `/Applications`:
> ```bash
> xattr -dr com.apple.quarantine "/Applications/SP500 Native.app"
> ```

### First Scan
1. Connect your **Fujifilm Frontier SP500** directly to a USB port (avoid unpowered hubs) and power it on with **no film** inside the carrier. *(On Apple Silicon Macs, click **Allow** if macOS asks to allow the USB accessory.)*
2. Open **SP500 Native** and click **Connect & Start SP500**.
3. Choose your roll settings (135 Full or 135 Half-Frame), insert your film strip, grade, and press **`Enter`** on each frame to fine-scan and export.
4. Click **Exit** (or press **`⌘Q`** on macOS) when finished to cleanly power off the scanner's lamp and sensor.

> Want to explore the darkroom interface without a scanner connected? See [Mock Simulator Mode](docs/INSTALLATION.md#trying-without-a-scanner-mock-simulator-mode).

---

## Key Features

- **Cross-Platform Native Support:** Runs natively on Windows 10/11 and macOS 11+ (Apple Silicon & Intel 64-bit) with direct USB communication and automatic session resume.
- **Complete 35mm Film Workflow:** Supports 135 Full-Frame and 135 Half-Frame (`135H`) masks, automatic film insertion detection, real-time first-frame alignment, non-interrupting per-frame framing shifts (`Z`/`X`/`C`/`V`), carrier jam/reseat recovery, and IR dust & scratch removal.
- **Frontier Darkroom Workspace:** 1-Frame Loupe, 6-Up Light Table, reverse-order filmstrip, live RGB histogram, Before/After & Split Curtain compare, Hold live-coupled grading, authentic Frontier SP500 keyboard shortcuts, and full **Frontier Look & Tone** controls (Scene Light-Weighting, Tone Curves, Highlight/Shadow contrast, Hyper-Tone, Hyper-Sharpness, Monotone/Sepia, and Fuji Green).
- **Lab-Ready Exports:** Exports JPEG (with camera, lens, film stock, and author EXIF tags), 16-bit TIFF, PNG, optional 16-bit raw TIFF, and customizable 2:3 vertical Index Prints / Contact Sheets into customizable per-roll folders.
- **Multi-Language Interface:** Built-in English, Simplified Chinese (`简体中文`), Japanese (`日本語`), and Spanish (`Español`).

---

## Guides & Documentation

### User Guides
- **[Installation, Portable Packages & Troubleshooting](docs/INSTALLATION.md)** — Portable ZIP/tarball setup, file locations, macOS Gatekeeper & USB notes, Windows driver repair/uninstall, and Mock simulator mode
- **[Frontier SP500 Keyboard Shortcuts](docs/KEYBOARD_SHORTCUTS.md)** — Complete Frontier ANSI grading, transport, Hold grading, and macOS key reference
- **[Release Notes & Changelog](CHANGELOG.md)** — What's new in `v1.2.0` and full version history

### Developer & Technical Guides
- **[Building & Packaging from Source](docs/BUILDING.md)** — Compiling, testing, and building installers for macOS and Windows (Rust only — no Node.js needed)
- **[Desktop App Overview](desktop/README.md)** — Tauri 2 darkroom frontend architecture and development tips
- **[USB Protocol Reference](docs/PROTOCOL.md)** — SP500 USB transport, logical channels, EDB messages, DTM bulk transfers, and init sequence
- **[Architecture Overview](docs/ARCHITECTURE.md)** — Host driver stack, export format, and bring-up design notes
- **[Scan Flow Design](docs/SCAN_FLOW.md)** — Per-roll forward prescan and pipelined reverse fine-scan architecture
- **[Backend API Reference](docs/BACKEND_API.md)** — `ScannerController` session API, safety gates, and Tauri IPC bridge
- **[Unit ID Calibration Layout](docs/UNIT_IDFILE.md)** — Scanner calibration file layout
- **[Hardware Bring-Up & CLI Guide](README_HARDWARE_TEST.md)** — Diagnostics and testing with the `sp500-probe` CLI

---

## Clean-Room & License

No Fujifilm binaries, firmware images, LUT files, or parameter files are included in this repository. All protocol constants, image processing models, and UI bindings are clean-room implementations created for hardware interoperability. Licensed under the [MIT License](LICENSE).
