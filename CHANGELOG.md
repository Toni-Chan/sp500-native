# Changelog

All notable changes to **SP500 Native** are documented in this file.

## [1.7.3] — 2027-01-02

Adds **opt-in official Frontier S2 lookup table loading** (keeping the repository 100% clean-room), fixes `FILM_END` slope re-anchoring and `NegaAe` foreground metering features, adds **parallel multi-frame batch saving with a non-blocking background roll-export queue**, and updates `README.md` with verified color parity comparison renders.

### Frontier Color Parity & Opt-In Official Tables
- **Opt-In Official Frontier S2 Profile Tables & Parallel `FdiaHyperTone` (`9605943`):**
  - Added an opt-in, cross-platform (Windows & macOS) runtime loader (`src/frontier_tables.rs`, `src/frontier_setup.rs`) for user-supplied Frontier S2 data files (`ColorData.dat`, `FS3D_PD2Srgb.prf`, `NegaRefParam.dat`, `NegaAeParam.dat`) stored locally in the app data `frontier-data/` directory (or via `SP500_FRONTIER_DATA_DIR`). Zero proprietary files are embedded in the repository or release packages.
  - Wired an **Official Frontier S2 Profile Tables (Optional)** section into User & Lab Settings with live Import/Clear controls, per-table status chips, and instant darkroom preview switching; falls back seamlessly to the built-in clean-room engine when disabled or absent.
  - Added exact `FdiaPreference.dll` `CHROMA` (`FUN_10007fe4`) and parallelized `FdiaHyperTone` zero-phase 2D exponential IIR blur running at a `<=1300 px` working grid (early-out on zero LUT).
- **`FILM_END` Unclamped Slope Re-Anchoring & `NegaAe` Foreground Features (`ead1353`):**
  - Fixed `compute_film_end_roll` to return unclamped `s_raw` paired with unclamped `o_raw` (clamping `mc * raw_s + raw_o` to `[0.0, 4095.0]` in `compute_film_end_transform_12`), fixing severe Red shifts when roll slope bounds engage.
  - Updated `extract_ae_52_features` `f[24..27]` to compute subject-weighted foreground percentiles (`bw / sqrt(cnt)` reusing `NegaRefParam` 8×8×8 colour-bin + spatial weights) and fixed `f[41] = ((subj_mean - lo) * 100) / span`.
  - Clamped `base_g.clamp(200.0, 500.0)` in `under_over_dippa12_for_base_with_tables` matching `FdiaSetup.dll`.
- **Verified Color Parity Benchmarks:**
  - **9-Roll True Fuji Oracle (`N=84`, `sharp=-3`, `HT=Off`):** Clean-Room `dE76=6.94 / ΔE2000=5.08 / dYstd=15.1` vs Opt-In Official Tables `ΔE2000=4.85 / dYstd=12.6 / G_rat=0.998 / m_dA=+0.11` (`3639` 36f: `dE76 4.28 → 3.58`, `ΔE2000 3.44 → 2.75`; `0015` 6f: `dY50 -9.5 → -0.2`, `dYstd 8.6 → 4.1`).
  - **Real SP-500 Scan (`3642`) vs Genuine Frontier FE (`N=32`, `HT=Auto`):** Clean-Room `dP50=+6.78 (MAE 14.03), dP95=+1.81 (MAE 8.31)` vs Opt-In Official Tables `dP50=-1.16 (MAE 8.84, −37%), dP95=-1.94 (MAE 6.56, −21%)` (`p05=50.2 / p50=155.6 / p95=217.4` vs Frontier FE `47.9 / 156.5 / 218.2`).

### Export Performance & Documentation
- **Parallel Multi-Frame Batch Saving & Background Roll-Export Queue (`de0ea7b`):**
  - Added bounded parallel multi-frame batch saving (with thread-budgeted inner `render.rs`/`export.rs` parallelism, `XPan` capped at 2 workers) and a non-blocking background roll-export queue so finishing a roll immediately frees the scanner for the next roll while saving continues in FIFO order, with footer/banner progress, `Open Folder`, failure cache retention with **Retry Save / Dismiss**, and safe exit waiting.
- **README Color Comparison Renders:**
  - Added upright visual comparison sheets in `docs/images/` comparing Built-In Clean-Room vs Opt-In Official Tables against both the True Fuji S2 Oracle and genuine Frontier FE scans.

## [1.7.2] — 2027-01-01

Ports clean-room Frontier `NegaAe` metering and independent `HYPER_TONE` Auto curves for tighter exposure/highlight parity with Frontier FE, and adds **deferred post-scan grading, reversible PASS / Undo PASS, and a 10-second auto-export countdown** guarded by a User Settings toggle.

### Frontier Color & Highlight Parity
- **Clean-Room `NegaAe` Metering & `HYPER_TONE` Auto (`999560b`):**
  - Ported Frontier `NegaAe` metering and independent `HYPER_TONE` Auto curves in `src/render.rs`.
  - 9-roll `FdiaSetup.dll` oracle (`N=84`, `HypertoneLevel::Off`): `dE76` `7.73 → 6.94`, `dY50` `+9.8 → +3.8`, `dYstd` `21.5 → 15.1` (−30%), `G_rat` `0.976 → 0.992`, `HP4rat` `0.982 → 0.990`.
  - `3642.bin` vs `FdiaSetup.dll` VM oracle (`N=36`, `HYPER_TONE / 4`): `dP50 = +2.5` (`MAE=10.2`), `dP95 = -3.3`.
  - `3642` vs genuine Frontier FE `bak\00571` (`N=35`, ZNCC `z ≥ 0.72`): `dP50` `-13.8 (MAE 22.7) → +8.7 (MAE 16.0)`, `dP95` `-8.9 (MAE 11.9) → +4.2 (MAE 11.2)`.

### Deferred Post-Scan Grading & Auto-Export
- **Editable & Passable Scanned Frames (`39c640f`):**
  - Added `SP5C0001` packed `Frame10` caching (`src/export.rs`, `src/scanflow.rs`) so fine-scanned frames remain live-editable (tone/color/rotation) and **PASS / Undo PASS** reversible (including on queued/scanning frames) before final disk export, using a parallel 1280 px proxy in the desktop darkroom UI.
  - Entering `Reviewing` after a roll finishes scanning starts a **10-second auto-export countdown** (reset on edits or PASS toggles) with **Pause/Resume Auto-Save**, **Finish Roll & Save**, and **Discard** controls; exports filter out post-passed frames and cleanly handle all-passed rolls.
  - Added **Post-Scan Grading & Export** toggle (`deferred_export`, enabled by default) in User Settings, persisted across sessions, with automatic temporary cache cleanup on finish, discard, reset, carrier swap, or USB release.

## [1.7.1] — 2027-01-01

Fixes the SP-500 fine-scan `384/D → 256/D` density scale mismatch, applies signed `0xB10E`/`0xB115`/`0x710F` prescan LED exposure offsets, aligns `CONTRAST` damping and color/tone parity with Frontier FE, and adds **135 DX barcode & per-frame FNS edge number decoding**.

### Frontier S2 Color Parity & Hardware Scale Fixes
- **SP-500 `384` codes/D → `256` codes/D Reconciliation (`5a2fdb1`):**
  - Updated `PreFineLut` (`src/expcorr.rs`) with `fit_fixed_slope` matching `ExpCorrUtil.dll!_PreFineUtil@152` Mode 3 (`256/384 = 0.6667` for C-41/B&W negative, `1.0` for Slide) and added `from_scale_and_exp` direct physical fallback when no prescan signature is available.
  - Ensured hardware fine scans (`finescan_ccd.is_some()`) always reconcile to the `256/D` prescan scale across Regular, XPan, and MFC-10AR exports — even when `auto_lightexp` is off or `Lightexp == 0`.
- **Signed `0xB10E`/`0xB115`/`0x710F` Prescan LED Exposure Offset (`5a2fdb1`):**
  - Decoded signed `dwCoeff` (`[h60, h64, h68]` in `0.001 D`) from `TagArea A` (`src/prescan.rs`) and applied it in-place (`ScanMain!DENSITY_ConvertLut`) across Regular, XPan, Re-Prescan, and MFC-10AR prescans after raw centering/clipping/border checks, feeding true absolute optical density into `FineKoryo` and `RollBaseDensity`.
  - Expanded the `RollBaseDensity` clear inter-frame film-base upper bound (`460 → 560`) so `0xB10E`-shifted C-41 clear base stays inside the gap filter.
- **`CONTRAST` Base Subtraction & Chroma Damping (`5a2fdb1`):**
  - Fixed `CONTRAST` to subtract post-`UNDER_OVER` `base_uo[1]` instead of double-subtracting `base_uo_g`, and mirrored `FdiaSetup.dll` (`0x10030ed8` / `0x3004c`) chromatic-pixel damping (`(r-g)² + (g-b)² + (b-r)² >= 95²`), eliminating the `~1.18×` global contrast overshoot against Frontier FE (`3642` vs `bak\00571` `std(Y)`: `64.40 → 57.39` vs Frontier `55.92`).
- **Clean-Room Frontier Color/Tone Models (`50231b3`):**
  - Added neutral-anchored Frontier color/tone MLPs, RMA film-end slope, and oracle-verified setup alignment.

### 135 DX Film Stock & FNS Edge Number Decoding
- **DX & Per-Frame FNS Decoding (`4686ed3`):**
  - Added `src/dx.rs` to decode 135 DX film-stock barcodes (`0x3440` / `0xb10e`) and per-frame FNS edge numbers across Full, Half, and XPan modes.
  - Surfaced DX/FNS badges in the darkroom filmstrip, loupe, and contact sheet, and wrote film-stock / frame-number metadata into EXIF and JSON sidecars (see `docs/DX_AND_FILM_CHANNELS.md`).

## [1.7.0] — 2026-12-31

Adds **MFC-10AR manual film carrier** support with bidirectional hot-swap recovery, aligns C-41 color science with the Frontier S2 12-bit DippA pipeline, and fixes resumed-session white calibration and CMM buffer cleanup.

### Features & Improvements
- **Frontier S2 Color Science Overhaul (`af12e5a`, `648e365`):**
  - Aligned the C-41 negative pipeline with Frontier S2 12-bit DippA `CNegaSetup` / `FdiaSetup` / `IceScript`.
  - Recalibrated `DENSITY` target offset (`+10` vs `+38`) and right-skew/high-key clamps to stop midtone darkening on bright outdoor frames.
  - Tightened underexposure `CONTRAST` boost to genuinely thin frames (`<250` DippA above base) with extreme-pixel scene-contrast damping.
  - Moved `HYPER_TONE` into 10-bit DippA density space before `STDTONE` with base/highlight protection and shared additive `delta_d10`, preserving pure blacks and chromatic hue without halo or banding.
  - Parsed per-unit negative input matrix and gain (`NegaInputProfile`) from `IdFile` (`0x18..0x1f`) and threaded it through prescan base estimation, preview, fine export, and contact sheet rendering (also fixing contact-sheet `border_inset_pct` parity).
- **MFC-10AR Manual Film Carrier Support (`a15bef4`):**
  - Added 5-bit optical mask detection (`135F`, `135H`, `135 Mount`, `Calibration Plate`, `none`) and automatic `NoticeMask2Gmb (0xb38a)` / `WRT_MODE (0x3130)` synchronization while skipping AFC-only `CY_AFC_FEED (0x3440)`.
  - Implemented the manual multi-frame capture loop (`RTSCAN` live gate → `FRAME_DECISION 0x311D` → `PRESCAN` → `AF` → `FINESCAN`), matching `PPC25_vxworks.bin` so `Gsgb_FirstKomaID` initializes cleanly before prescan.
  - Locked NC-100AR mask selection controls when an MFC-10AR carrier is attached, gated mode-2 white calibration on holder removal or calibration plate insertion, and added bidirectional `MFC-10AR ↔ NC-100AR` hot-swap handling with automatic scan finish and return to the Start Scanning screen.
- **Session Resume & Carrier Recovery (`c7bc670`, `a15bef4`):**
  - Added non-invasive live carrier status querying via all-zero `CY_VERSION_TABLE (0x3493)` on resumed sessions (`0x7493` decoded in core and desktop UI).
  - Automatically resets stuck `gmb_main` states (`m0_3`/`m0_4 → m0_2`) via `FILMEJECT (0x3119)` on fallback resume and `0x3201` calibration rejection, surfacing decoded `0xb129` fault descriptions instead of raw `Device(1)`.
  - Released leaked CMM buffers on prescan abort and unblocked `0x14b4` / `W-SP-7001` carrier recovery.

## [1.6.2] — 2026-12-29

Fixes custom and edited output format sizing in Format Manager (`#2`), lands scanner initialization/recovery and UI fixes (`#1` Tier 1), and updates the repository license.

### Fixes & Changes
- **Format Management & Custom Output Sizing (`#2`):**
  - Updated `BridgeInner::apply_active_format()` so every preset's `target_short`, `target_long`, and `scan_mode` are always honored — including custom presets (`2100×1400`, `3600×2400`, `4500×3000`, etc.) and built-in presets edited in Format Manager (such as `4-Base`) even if `output_def` still references a legacy built-in code.
  - Normalized swapped `W < H` dimensions before `OutputTarget::Exact`, treated `0×0` custom presets as `Native` instead of falling back to `16-Base`, and re-applied `custom_target` whenever the scan mask changes (`135F` / `135H` / `XPan`).
  - Removed the `!p.builtin` guard in Format Manager, cancelled pending debounced `update_config` calls when selecting a preset (and prevented `update_config` from overwriting active preset/mode state), and updated the Insert Film summary pill to display the active custom/edited preset label and dimensions.
- **Scanner Init, Carrier Recovery & Darkroom UI Fixes (`#1` Tier 1):**
  - Preserved scanner `SetDate` on `INITIALIZE (0x3107)` and added unit profile import/comparison (`src/idfile.rs`).
  - Enabled Tauri `ipc:` / `http://ipc.localhost` CSP and async `render_frame_buffer`.
  - Cleared stale `IND_MSG_DISPLAY (0xb129)` after film jams, decoded LED fault codes (`src/status.rs`), and fixed `Space` key-repeat and Loupe frame-switch rotation.
- **License:**
  - Adopted the MIT + NO CLAUDE License (`MITNC-1.0`).

## [1.6.1] — 2026-12-29

Delivers nearly **2× faster fine scanning** by decoupling host post-processing from the SP-500 USB loop, parallelizing CPU rendering across cores, and removing a redundant first-frame Auto-Focus pass — reaching the SP-500's physical Mode 2 hardware+USB ceiling with zero protocol risk.

### Performance Improvements
- **Async FIFO Background Export Pipeline (`src/scanflow.rs`):**
  - Decoupled raw frame decoding, shot alignment, IR dust/scratch removal, XPan two-half stitching, `PreFineLut`, Frontier v4 rendering, EXIF JPEG/TIFF encoding, preview downsampling, and optional raw dump onto a bounded 2-frame FIFO background worker (`sp500-export`), overlapping host work with the next frame's hardware capture and overlapping final-frame export with `FILMEJECT`.
  - Flushes in-flight exports automatically before entering operator wait (`Event::Waiting`) or servicing `REPRESCAN_EXECUTION (0x310f)`, preserves exact reverse-order completion and lock discipline, and always joins the worker cleanly on completion, cancel, or error.
- **Multi-Core Parallel Rendering & Export (`src/render.rs`, `src/export.rs`):**
  - Parallelized Pass 2 color/tone render, 2-stage anti-aliased resizer (`resize_aa_rgb16` Stage H & monotonic-band Stage V), `apply_hypertone`, `apply_hyper_sharp` (with pre-split boundary halo snapshots), tiled `rotate_rgb16`, and `downsample_rgb16_to_rgb8` using `std::thread::scope` (capped at 8 threads, zero new dependencies, bit-for-bit identical output).
  - Overlapped the 1440 px UI preview downsample with image encoding in `write_frame_with_base_and_preview` (both borrowing `&px` immutably).
- **Deduplicated First-Frame Auto-Focus (`src/scanflow.rs`):**
  - Tracks `af_focused_frame` so `AfMode::EachFilm` skips the redundant `+0x3c = 1` AF pass on the first fine-scan frame immediately after `AF_EXECUTION (0x3106)` focused that same slot (still refocuses if a frame is represcanned or skipped via PASS).
- **Hardware-Verified Benchmarks (SP-500 Mode 2 + ICE):**
  - **135F (`5400×3600`, 37 frames):** `12.61 s → 6.59 s/frame` median (`7.68 min → 3.94 min`, **1.95× faster** mean, `36/36` frames under `7 s`).
  - **135 XPan (`9750×3600`, 35.1 MP, 20 frames):** `24.10 s → 13.10 s/frame` median (`7.62 min → 4.24 min`, **1.84× faster** even at **2.6× higher pixel count** than previous `6067×2240` scans).

## [1.6.0] — 2026-12-27

Adds **135 XPan panoramic dual-scan stitching (`65×24 mm`)**, **4-step film-stuck / carrier-jam firmware recovery lockout**, **prominent optical / debris recalibration buttons**, and **configurable 3–6 digit Order IDs with shift-register / USB barcode input**.

### New Features & Fixes
- **135 XPan Panoramic Mode (`65×24 mm`, Dual-Scan `135F` Stitching):**
  - Added `135 XPan (24×65)` scanning mode using the standard `135F` physical mask with dual left/right capture and seamless panoramic stitching (`src/stitch.rs`) for both prescan previews and high-res fine scans, sharing identical per-frame LED `Lightexp` across both halves and supporting 24-frame panoramic contact sheets.
  - Switched XPan framing to native optical detection with exact `FrmPos` anchoring, `+32.5 mm` phase probe, half-reuse, metal-mask-free `65:24` aspect cropping (eliminating height drift and right-border intrusion), and gradient-correlation sub-pixel seam alignment.
  - Added **Shift All** (`Apply Shift to All`) for bulk prescan framing shifts across remaining editable frames.
- **Film-Stuck / Carrier Jam Firmware Recovery & 4-Step Lockout:**
  - Expanded `ErrorScn.tbl` / `PPC25_vxworks.bin` `Cy_Cmn_ErrMsgView` decoding (`W-SP-7040`, `W-SP-7185`, `W-SP-7218`, `W-SP-7128`) and added `ErrorInfo::is_film_stuck()`.
  - Latched film-stuck / carrier-jam state (`film_jam_active`, `carrier_removed_since_jam`) so seated `0xb105` ready ticks or `0xb12a` clears cannot mask an active jam; locks next-roll start, 10 s auto-start, 30 s auto-next, motor eject, calibration, and mask changes until the carrier tray is physically removed, cleared of film, reinstalled empty, synced (`0x3128`), and explicitly confirmed normal.
  - Added the live 4-step Carrier Recovery guidance strip (`1. Remove Carrier & Film` → `2. Reinstall Empty` → `3. Sync` → `4. Confirm Normal`) on Stage 2 and Stage 3 across all 4 locales (`en`, `zh-CN`, `ja`, `es`).
- **Prominent Optical / Debris Recalibration (`SCANNERCORRECT 0x311a`) Entry Points:**
  - Surfaced optical white + IR debris recalibration buttons in the Stage 2 Roll Setup header (*Recalibrate (Debris / White)*), the top command bar, and an upgraded icon-badged bottom hardware bar button with 4-locale tooltips, amber attention highlight on calibration request / carrier reseat, and automatic routing through carrier re-identification right after reseat.
- **Configurable 3–6 Digit Order IDs & Shift-Register / USB Barcode Input:**
  - Added **Order ID Digits (3–6)** (`000–999` through `000000–999999`, default `4`) in User & Lab Settings, persisted across restarts and synced across folder templates, file prefixes, EXIF/sidecars, contact sheets, and automatic wrap-around.
  - Implemented Frontier firmware-style shift-register entry on the Order ID input: new digits push in from the right displacing old leading digits without needing Backspace, non-digit barcode prefixes (`ORD-`, `#`, etc.) are ignored cleanly, and trailing `Enter` from USB HID barcode readers commits immediately.

## [1.5.1] — 2026-12-23

Balances the **Frontier v4 toning pipeline** (removing the midtone green overshoot measured on `0028` vs Frontier SP-500 FE `00573`) and wires the **Fuji Green** toggle directly to Frontier v4's per-channel `STDTONE` split-toning.

### Fixes & Improvements
- **Balanced Frontier v4 Toning (`src/render.rs`):**
  - Switched negative span normalization to midtone-centered padding (`span_alpha = 0.60`, `dev_lim = 0.15`, `pad_frac = 0.40` with `green_shift` on) and calibrated per-channel `STDTONE` with `FRONTIER_V4_TONING_BLEND = 0.55`, eliminating the `+8..+12` sRGB midtone green overshoot while keeping `frontier-v4` yellow richness and Crystal Archive paper gamut intact.
  - Removed the redundant artificial sRGB `green_shift` post-bell from `apply_frontier_color`.
- **Fuji Green Toggle Controls Frontier v4 `STDTONE` Toning:**
  - The **Fuji Green** checkbox (`FrontierParams::green_shift`, default **ON**) now directly toggles the calibrated per-channel `STDTONE` split-toning (subtle olive-green shadow toe and rosy-warm highlights when ON; shared-G `STDTONE` with symmetric span equalization `span_alpha = 0.75, pad_frac = 0.45` for a strictly neutral grey ramp when OFF, keeping `COLOR3D` and `OUTPUT_3DLUT` intact).
  - Updated the **Fuji Green** UI tooltip (`desktop/frontend/index.html`) and shadow-crossover trim gating (`Standard` / `B&W` / `Slide` always use `0.32` neutral trim).
  - `Renderer::name()` and EXIF `UserComment` / sidecars now record `green=on|off`.
  - Updated `docs/FRONTIER_COLOR_SCIENCE.md` with the v4.1 toning balance calibration notes.

## [1.5.0] — 2026-12-22

Delivers the **Frontier v4 clean-room color & tone pipeline** (fixing washed-out yellows, cyan-green shadows, and warm-scene AWB failures), authentic **E-6 slide rendering**, **Bobach 85% / fixed 100% framing alignment**, the **2-column no-scroll darkroom UI**, and **resumed-session reconnect reliability**.

### New Features & Fixes
- **Frontier v4 Clean-Room Color & Tone Pipeline (`src/render.rs`) & Reference Doc (`docs/FRONTIER_COLOR_SCIENCE.md`):**
  - Replaced single-curve `STDTONE` with per-channel Richards asymmetric H&D curves (`R`, `G`, `B`) on `[0.242, 0.808]` matching Frontier S2 C-41 Mode 0 dye-gamma balance (`FilmChannel::Fuji | Kodak`; `FilmChannel::Standard` and monotone modes keep bit-independent per-channel C/M/Y adjustments).
  - Added clean-room Stage 23 `COLOR3D` (`EZ2PD → EZ2PD`) and upgraded Stage 25 Crystal Archive `OUTPUT_3DLUT` (`EZ2PD → sRGB`) using a shared 5-term neutral + 31-feature opponent-polynomial & selective-color hue-lobe model (0 neutral monotonicity violations, eliminating saturated-yellow Blue overshoot).
  - Aligned `DEFAULT_NEGA_COLOR_BOOST = 1.0` to `NegaInput_RD3.prf`, replaced power-law `t^γ` AE/AWB with `FdiaSetup`-style additive log-density `scene_shift` / `wb_shift[3]` plus color-failure suppression on yellow/red-dominant scenes, tightened per-channel `eff_span` divergence, and re-tuned `green_shift` to a crisp olive-green shadow toe + clean rosy highlight.
  - Added `docs/FRONTIER_COLOR_SCIENCE.md` documenting the pipeline stages, physical film/paper dye model, empirical `00573` vs `0027` benchmarks, and clean-room parametric equations for physical film simulation.
- **E-6 Color Positive (Slide) Protocol & Rendering:**
  - Fixed `WRT_MODE (0x3130)` film-mode syncing (`ColorPos = 2`) and `FRAME_EXECUTION (0x711b)` `w2 = 0` manual first-frame alignment entry for slides.
  - Added clean-room neutral-preserving `SP500_REV_MTX` and physical log-density transparency transmittance (`T = 10^{-0.78 ΔD}` + exact sRGB OETF) with opaque slide-border exclusion.
- **Framing, Bobach 85% Motor Auto-Centering & Unified Format Management:**
  - Restored fixed 100% Frontier framing and aligned prescan-to-finescan CCD geometry, fixed `KrmOffSet` wire shift sign inversion, eliminated shift carryover and the `18 mm` cap, and added motor auto-centering + live `0x3440` carrier pitch for Bobach 85% masks.
  - Unified `0220`/`0241` Format Management in Settings (removed duplicate full-gate option, fixed Settings Format Manager flex collapse and Add Custom Format button).
- **Darkroom UI Ergonomics:**
  - Refactored to a 2-column no-scroll layout (hardware status moved to footer, Cancel/Eject moved to right panel, linear DCMY sliders with integer keyboard/button steps, RGB negative `-C/-M/-Y` indicator dots).
  - Made filmstrip thumbnails square for full rotated-frame visibility and expanded 6-up Light Table tiles to 90% of cell width/height.
- **Resumed-Session Reliability (Powered-On SP-500):**
  - Syncs active mask (`0xb38a`) before first scan and automatically recovers stale `RTSCAN` (`0x310a`) on resumed sessions.
  - Added 2-attempt `RUNNINGLOG (0x3104)` retry with route re-announcement in `ScannerController::startup` and automatic USB reopen + retry in `sp500-desktop` if initial startup times out on a stale host session.

## [1.4.0] — 2026-12-20

Addresses 11 real-world Frontier SP500 workflow, optics, framing, and UI improvements verified against the official Fujifilm SP500 manuals (`0220`, `0241`, `0323`, `0420`, `0441`, and operator §10.10 / §6.1).

### New Features & Fixes
- **Autofocus Control (Menu `0323` & `0441`):** Added `AfMode` (`EachFilm`, `EachFrame`, `Off`), `--af` CLI flag, Stage 2 / Settings AF selector, and Focus Offset (`0441`, `0.01 mm` units) mapped to `0x3106 +0x18` and `0x3110 +0x40`.
- **Finer Frame Positioning:** Added `0.10 mm` (`X`/`C`) and `1.00 mm` (`Z`/`V`) fine-scan shifts (`Shift+X`/`Shift+C` = `0.50 mm`, `Shift+Z`/`Shift+V` = `2.00 mm`), editable `±0.00 mm` exact shift input, `25 ms` pulsed fine-jog buttons (`Fine ◀` / `Fine ▶`), and a dashed center crosshair overlay on the live `RTSCAN` canvas.
- **Menu `0241` Print Magnification & Auto-Centering:** Added `ccd_rect_for_mag` (`50–200%`, e.g., `85%` → `(16, 16, 2016, 1504)` for Bobach/full-border masks), automatic 1D luminance-profile frame centering (`detect_frame_center_offset`), widened metering border insets (`border_inset_for_mag`), narrower `PreFineLut::fit_with_crop` (`0.78` at `<=90%`), and Menu `0420` manual X/Y mask offsets.
- **Fixed Frame Shift Carryover:** `fine_worker` now tracks `applied_shift_001mm` and sends differential `delta_shift = frame_shift - applied_shift_001mm` in `0x3110 +0x10` so shifting one frame never shifts subsequent frames.
- **Fixed Hold Logic (SP500 Manual §10.10):** Hold ON highlights the grading panel and live-couples CMY/D to subsequent frames; Hold OFF resets CMY/D on the current and all subsequent editable frames via `reset_adjust_from`.
- **Eliminated Post-Prescan Wait & Added Live AF Banner:** Reduced trailing `0x710c` grace deadline from `10 s` to `1500 ms` once frames arrive, stopped recomputing `RollBaseDensity` on every incoming prescan frame, prioritized rendering the first editable frame immediately after prescan, and added an inline AF / white-calibration banner.
- **Reversible `PASS` & 1-Up vs 6-Up `Enter` Logic:** Added `FrameState::Skipped` (committed atomically when the worker passes a frame), `unpass_frame`, and `confirm_batch`. In 1-Up Loupe, `Space` toggles PASS/Undo PASS until skipped; in 6-Up Light Table, `Space` stages PASS (`Shift+Space` toggles page) and `Enter` / **Confirm 6-Frame Batch (↵)** commits the 6-frame page atomically and advances.
- **Fixed `Shift + F2` Rotate All Shortcut:** Bound `Shift + F2` (alongside `F8`) to rotate all remaining unconfirmed frames 90° CW (`[` / `]` for single-frame CCW / CW).
- **Force Cancel Ejects Remaining Film:** Cancelling mid-prescan, mid-align, or in `fine_worker` now sends `FILMEJECT (0x3119)` when armed and film is loaded, and resets `roll_stage` to `Idle`.
- **Simplified Start Order Screen (Stage 2):** Moved **Save Destination Folder** and **Folder Name Template** (with token chips) into **User & Lab Settings** (`#author-dialog`), leaving a compact storage path summary + **Settings…** button on Stage 2.
- **Full `0220` / `0241` Format Preset Manager:** Added customizable persistent format presets (6 default visible matching `0220` Simple Setting 1–6 including `Full Border / Bobach (85%)`, plus 11 hidden built-in print sizes `1-Base`, `3R`–`8RW`, `A5`, `A4`, `Full Border 16-Base`) with visibility toggles, `mag_rate_pct`, `auto_center`, scan mode, dimensions, and add/delete custom formats.

## [1.3.1] — 2026-12-18

Adds full-gate `3646×5470` capture with true Frontier S2 output presets, a clean-room 2-stage anti-aliasing resizer, and sub-pixel inter-shot registration + `0x3110 +0x3c` AF settle handling to eliminate intermittent 800% 45° diagonal artifacts.

### Fixes & Improvements
- **Full-Gate Capture (`3646×5470`) & True Frontier S2 Output Presets (`1-Base` / `4-Base` / `16-Base` / `10×15"` / `Max 12×18"` / `Native 1:1`):**
  - Added `MASK_OPENING_RANGE` full-gate capture (`1824×1368` → Mode 2 `3646×5470` for 135F; `1776×644` → `3550×2574` for 135H) enabling zero-upscale AA (`0.987×`) into `Max 12×18"` (`5400×3600`).
  - Replaced single-pass Lanczos with a clean-room 2-stage separable Hamming-windowed sinc LPF + 4-tap Catmull-Rom bicubic resizer (`resize_aa_rgb16`, matching `FdiaBase.dll!FdiaFilmResize`).
  - Synced the left sidebar Output Settings panel with the Frontier S2 presets and `Full gate` toggle across all 4 locales (`en`, `zh-CN`, `ja`, `es`).
- **Eliminated Intermittent 800% 45° Diagonal Barber-Pole via Sub-Pixel Shot Registration & `0x3110 +0x3c` AF Settle Flag:**
  - Added clean-room Cartesian `(u, v)` diamond-lattice sub-pixel shot registration (`align_mode2_shots`, `align_mode1_shots`, `unpack_finescan_with_stats`) before honeycomb reconstruction and IR dust removal, using geometric medoid reference selection and 4×4 Catmull-Rom resampling (RGB + IR) only when inter-shot film-transport or piezo drift exceeds `0.15` output px (bit-exact no-op on aligned frames).
  - Set Frontier S2's `0x3110 +0x3c = 1` per-frame AF / post-clamp settle flag on the first fine scan after prescan reversal and after multi-frame jumps past passed frames (`ScanMain.asm 0x42e4c0` / `0x434cdc`).

## [1.3.0] — 2026-12-18

Fixes the root causes of aliasing on scanned SP500 images by matching `SCcore.dll`'s exact honeycomb/piezo reconstruction and adding Frontier-style oversampled anti-aliased output definitions.

### Fixes & Improvements
- **Fixed Mode 1 & Mode 2 Piezo Shot Order (`sp500-core`):**
  - Corrected `chidori_2plane_to_1plane` (Mode 1, 2-shot) to order shots `[s1, s0]` matching `SCcore.dll` (`0x100013f2` / `0x10002090` / `0x10002284`), eliminating the ±1.5 px zig-zag sawtooth scramble on every edge in Mode 1 scans.
  - Corrected `chidori_4plane_to_2plane` (Mode 2, 4-shot) to assign Plane A = `{s1, s3}` and Plane B = `{s0, s2}` matching `SCcore.dll` (`0x10001778` / `0x1000240c` / `0x10002728`), fixing 2D pixel scrambling in Mode 2 scans.
- **Exact Diagonal Cubic Honeycomb Reconstruction (`sp500-core`):**
  - Updated `chidori_1plane` (Mode 0) and `compose_2plane` (Mode 2 interior) to use the clean-room 4-tap cubic filter `(-1, +9, +9, -1) / 16` along the ±45° Super CCD honeycomb diagonals (2-tap averaging only on the 1-pixel outer border), matching `SCcore.dll` (`0x100030f0`, `0x10003f40`).
- **Frontier-Style Oversampled Output Definitions & Lanczos-3 AA Resizer:**
  - Added `OutputDefinition` presets (`4-Base`, `8-Base`, `16-Base`, `Native 1:1`) that automatically pair oversampled SP500 scan modes with a clean-room separable scaled-support Lanczos-3 windowed-sinc anti-aliasing resizer (modeled on Frontier S2's `CreateFilmResize` / `Lpf9tapf.dat`), applied before Hyper-Tone, Hyper-Sharpness, and rotation for both `135F` and `135H` masks.
  - Added `--def native|4base|8base|16base` to `sp500-probe` (CLI default `native`) and persistent Desktop Output Definition controls (default `16-Base`) across all 4 locales (`en`, `zh-CN`, `ja`, `es`). Removed unsupported `Mode 3` (`KM3 = 0`) from the Desktop UI selector.
- **Contiguous 9-Tap Hyper-Sharpness Kernel on High-Res Scans:**
  - Replaced the sparse `stride = 2` kernel on images ≥ 3000 px with a contiguous 9-tap binomial filter (`[1, 8, 28, 56, 70, 56, 28, 8, 1] / 256`), eliminating the Nyquist spectral-hole artifact on Mode 2 and 16-Base scans.

## [1.2.0] — 2026-12-18

Refines the Frontier SP500 darkroom workflow, per-frame framing safety, Hold grading behavior, first-frame alignment reliability, and lab production features.

### Fixes & Improvements
- **macOS 11+ (Big Sur & Newer) Support for Apple Silicon (`arm64`) & Intel 64-bit (`x64`):**
  - Lowered `MACOSX_DEPLOYMENT_TARGET` / `LSMinimumSystemVersion` from `13.0` to **`11.0`** (`tauri.conf.json` & `scripts/build-macos.sh`) and added dedicated release builds for both **Apple Silicon (`aarch64-apple-darwin`)** and **Intel 64-bit (`x86_64-apple-darwin`)** Macs.
  - Added automatic legacy WKWebView fallbacks for macOS 11 Big Sur & macOS 12 Monterey (Safari 14–16): Popover API toggle/light-dismiss fallback, `<dialog>` `showModal()`/`close()` backdrop fallback, and explicit `top/right/bottom/left` + fixed preview dimensions alongside `aspect-ratio`.
- **Non-Interrupting Per-Frame Positioning (`Z` / `X` / `C` / `V` & Inspector `Frame Pos`):**
  - Per-frame framing shifts now update the **1-Up Loupe, 6-Up Light Table, and Filmstrip preview immediately at 60 fps** (graded first in sensor coordinates so AE/AWB never flicker, shifted along the film-advance axis at `9.60 px/mm` matching `ScanMain 0x458529`, and rotated cleanly with the frame's orientation).
  - **Zero mid-roll scanner interruption:** Instead of sending `REPRESCAN_EXECUTION 0x310f` while the background worker is fine-scanning earlier confirmed frames, each frame's signed `0.01 mm` offset is stored on `FrameSlot` and applied directly on the scanner via **`FINESCAN_EXECUTION 0x3110 +0x10`** when that frame is actually fine-scanned.
  - Added Inspector `Frame Pos` controls (`◀◀ Z`, `◀ X`, `0` reset, `C ▶`, `V ▶▶`) with live `±X.XX mm` readout and 6-Up tile shift badges, plus verified 56-byte `0x310f` / `0x710f` protocol support in `sp500-core`.
- **Fixed Hold Grading Button & `Enter` Confirmation:**
  - Clicking **Hold ON** now immediately applies the selected frame's current CMY + Density (`adjust`) to all subsequent editable frames (`frame < selectedFrame`) and keeps them live-coupled to further CMY/D edits while Hold stays active.
  - Clicking **Hold OFF** immediately decouples future CMY/D changes from subsequent frames without resetting or overwriting them.
  - Fixed i18n label stripping on Hold toggle (separated `<span data-i18n="insp.hold">` from the active dot indicator so `Hold` / `保持` / `ホールド` / `Mantener` always stays localized).
  - Pressing **`Enter`** to confirm a frame no longer overwrites or supersedes singularly adjusted subsequent frames.
- **Restored Reliable First-Frame Manual Alignment Controls:**
  - Restored responsive tap-to-step + hold-to-jog `0xb440` manual alignment buttons (`bindAlignJogButton`) and original RTSCAN polling settle loop (`90 ms`), and fixed a `ReferenceError` (`updateStage2Cards` → `updateRollSetupStage`) in `btnAlignPauseAuto`.
  - Kept sharpened 90° CW upright RTSCAN preview, 5 s auto-start countdown, immediate hide of the alignment card on prescan start, and default horizontal (`90° CW`) frame orientation.
- **Live Prescan Streaming, Contact Sheets & Roll Setup UX:**
  - Real-time prescan streaming into the reverse-order filmstrip as each frame arrives, widened scroll-free Init & Roll Setup panels, capture-phase keyboard binding keeping arrow keys & `Space`/`Enter` locked to the preview panel after side-panel adjustments, 30 s auto-next-roll countdown on roll complete, customizable 2:3 vertical (`1800×2700`) Contact Sheet / Index Print (up to 42 Full / 84 Half per sheet), and 4-digit wrapping Order ID (`0000`–`9999`) with persistent Requested User and customizable folder templates.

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
