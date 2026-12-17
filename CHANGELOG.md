# Changelog

All notable changes to **SP500 Native** are documented in this file.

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
