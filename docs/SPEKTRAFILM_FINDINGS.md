# What the native‑driver work tells us about simulating the SP500 in spektrafilm

Tags: [CODE] / [DATA] / [ESTIMATE]. Earlier VM findings live in `/workspace/frontier-vm/findings/` and are cited by file name. This document does not modify `/workspace/spektrafilm`.

## 1. Signal chain as the hardware sees it

1. **Light source:** R/G/B/IR LED arrays (R 15, G 20, B 20, IR 38 LEDs) behind a diffusion box, temperature‑controlled to 40 °C. Each channel is exposed separately (field‑sequential) onto a **monochrome** Super CCD Honeycomb area sensor (3.2 MP) with piezo pixel shift. [DATA] REPORT.md (service manual)
   - → In spektrafilm, model the scanner as **4 narrow‑band LED spectra × film transmittance × one mono sensor spectral response**, not as an RGB‑filter camera.
   - Channel crosstalk comes only from LED spectral width and the film dyes' overlap, not from a Bayer CFA.
2. **Per‑unit LED drive currents** are stored on the unit. The three units seen are:

   | Unit | R | G | B | IR |
   |---|---|---|---|---|
   | 3160040 | 71 | 105 | 140 | 112 |
   | 3163030 | 78 | 140 | 170 | 135 |
   | 3163563 | 67 | 150 | 135 | 127 |

   [DATA] unit_led_cur.csv, sp500_units.json. The drive is set at the factory to balance the channels. → Unit‑to‑unit color differences are real and per‑unit. The simulation should expose a per‑unit "LED balance" parameter rather than one fixed scanner.
3. **On‑device dark and bright (shading) correction** before any data leaves the scanner: GIA 0x40B/0x40E dark with the shutter closed, 0x40C/0x40F bright, 0x40D/0x415 DC offset. [CODE] FIRMWARE_CBF.md; PROTOCOL §8
4. **On‑device log conversion** (dsp25): `code = clamp(round(-1024·log10(n) + 4623.21), 0, 4095)`. [CODE] FIRMWARE_CBF.md
   - That is **1024 codes per decade of transmittance = 1024 codes per 1.0 D**, 12‑bit.
   - The offset 4623.21 puts n = 10^(4623.21/1024) ≈ 32,730 at code 0. So the linear stage is a ~15‑bit count domain, and code 4095 corresponds to n ≈ 3.28.
   - Total log range ≈ 4.0 D. [CODE‑derived]
   - → In the simulation, quantise **in density space at 1/1024 D per code**, clipping at ≈ 4.0 D above the brightest point. This step is in our decoder (`src/decode.rs`, `dsp_log` / `dsp_log_inv`).
5. **Host frames:** 16‑bit × 3, treated as 12‑bit (PrePre / FineKoryo), with the PreFine analysis at 10 bits. [CODE] SCANMAIN_DENSITY.md
6. **Prescan‑driven exposure:**
   - The firmware returns per‑frame results in PRESCAN_COMPLETION (0xb10e): 18 u32 fields, a 280‑byte opaque block, and 2+6+2 trailing fields. [CODE] layout from the emulation, PROTOCOL §5.3
   - For the first frame of a roll it also sends FIRST_BASEDENSITY (0xb114, 10 u32). [CODE]
   - These are the hardware's own **film‑base (orange mask) density** and **exposure** decisions [ESTIMATE on meaning]. The PC uses them as `dwBaseDensityR/G/B` and `PreFineInfo` LightexpR/G/B and AdScale. [CODE names] SCANMAIN_DENSITY.md
   - → Once captured (H4), these give ground truth for how the SP500 sets exposure per frame. Today spektrafilm has to guess that.
7. **The PC look pipeline** (FILM_END → GRAY_BALANCE → … → 12TO10 → STDTONE / COLOR3D) runs on top. It is already decoded in findings AUTO_EXPOSURE.md, BUS_SCALE_AND_12TO10.md and DRIVER_AND_UI.md.

## 2. New findings from this phase

| # | Finding | Tag | Use in spektrafilm |
|---|---|---|---|
| F1 | The scanner protocol has **no host‑side LED‑current or integration‑time command** in normal scanning. Exposure is decided in firmware from the prescan. | [CODE] PROTOCOL §7 | Model "scanner auto exposure" as a firmware stage with its own per‑frame gain, separate from the Frontier AE neural net (NegaAeParam). There are two AE layers: the firmware's (hardware light) and the PC's (density shift). |
| F2 | All request/response payload layouts are known (54 + 54 ECs). The prescan result holds ~30 numeric fields plus a 280‑byte table. | [CODE] | One USB capture will reveal the actual per‑channel exposure / base‑density numbers for real negatives, the missing calibration data for the "2‑stop daylight gap" and "residual hue" issues noted in SCANMAIN_DENSITY.md. |
| F3 | The 280‑byte opaque block in PRESCAN_COMPLETION (and REPRESCAN 0x710f / 0x7116) is not byte‑swapped, so it is u8 data. | [CODE] | Probably 8‑bit histograms or density summaries [ESTIMATE]. If so, it shows exactly which statistics the hardware computes for AE. |
| F4 | Fine scan has 4 internal modes, selected by the flag bits 0x400/0x800/0x1000/0x2000. A honeycomb pixel‑shift path exists (H_FINSCAN / H_REFSCAN; host `doChidori_*`). | [CODE] | Resolution modes come from pixel‑shift sub‑frames. Real "sharpness / MTF" depends on mode. Model the MTF per mode (honeycomb sampling + piezo shift), not as a generic Bayer demosaic. |
| F5 | Shading (dark / bright) is done on‑device before the log LUT. | [CODE] | Simulated scans should have **flat field and zero dark offset** in linear space before log. Residual noise is shot / read noise of the mono CCD, quantised at 1/1024 D. LukeFTS.ini sets an S/N limit of 21 dB and ND 0.4/1.0/1.4 linearity tests. [DATA] |
| F6 | IR is a 4th LED channel (38 LEDs), separate from RGB; SCcore `doScratch` uses it. | [DATA]/[CODE] | Optional IR channel for dust simulation. Dye IR transparency matters. |
| F7 | Optical magnification spec 0.581–0.587 (LukeFTS.ini). | [DATA] | Sets the CCD pixel pitch → film‑plane sampling, and therefore grain aliasing at each output size. |
| F8 | Correction flags DarkRev / PixelRev / DensityRev / LightRev exist as host switches. | [CODE] | With these off (H7), the native driver can dump **linear, un‑normalised** data. That is the cleanest way to measure film dye densities on the real light source and fit spektrafilm's scanner spectral model. |

## 2b. Phase 1 findings (native driver work)

| # | Finding | Tag | Use in spektrafilm |
|---|---|---|---|
| F9 | **Image transport is 10-bit, not 16-bit.** SCcore `doChidori_*` consumes 4 planes of 3 × 10-bit samples per 32-bit word (bits 0–9/10–19/20–29). Plane 0 = IR, planes 3/2/1 = output channels 0/1/2. xsize % 3 == 0, plus "dummy" columns. | [CODE] SCcore FUN_10002980 / FUN_10003d30 | Quantise the simulated scanner output to **10 bits** before the PC pipeline, not 12. The IR plane is a real fourth channel (dust). |
| F10 | **Resolution of the factor-2 discrepancy** (firmware log 1024 codes/D vs host hub 512 codes/D). ExpCorrUtil `_PreFineUtil` clamps input samples to 0x3ff (10-bit) and builds 1024-bin histograms. Its LUT slope is `s = (AdScale << 14) / Rela`, with 12-bit output. Rela = 256 (Normal) / 384 (Hi) and Abso = 512 (ScanMain FUN_0045e3c0 / e410). | [CODE]; AdScale = 512 [ESTIMATE] | Chain: firmware 12-bit at **1024/D** → **÷4 to 10-bit = 256/D** (= Rela Nm) → PreFine LUT ×(512/256) = **×2** → 12-bit hub at **512/D**. Both numbers are right; they belong to different stages. In the simulation: density → 10-bit at 256 codes/D (Normal) → ×2 → hub. The 4× loss of precision (1/256 D steps) is real and visible in smooth gradients. |
| F11 | **Hi mode** uses Rela = 384: the scanner sends 384 codes/D (1.5× Normal), and PreFine scales by 512/384. | [CODE] Rela values; [ESTIMATE] interpretation | Hi mode = finer density quantisation (1/384 D) over a smaller density range (1023/384 ≈ 2.66 D vs 4.0 D). Use it to model "thin negative / high-contrast" behaviour. |
| F12 | The resolution modes are honeycomb data: the output is (x − dummy − 1) × (2y − 1), so rows are interpolated from a staggered (chidori) grid. | [CODE] | The sampling grid is hexagonal-like. The vertical resolution is half the nominal line count before interpolation. Model MTF and grain aliasing on that grid. |
| F13 | **Per-roll order**: the whole roll is prescanned first (forward), the operator adjusts, then fine scans run in reverse order, pipelined with the adjustment (docs/SCAN_FLOW.md). The firmware decides exposure per frame from its prescan (F1). | [OWNER]/[CODE] | Any per-frame "scanner exposure" in the simulation should depend on that frame's prescan statistics, not on a fixed gain. Fine-scan order does not change a frame's data; but the film travels back, so carrier hysteresis (if any) differs between prescan (forward) and fine scan (reverse) [ESTIMATE]. |
| F14 | **C/M/Y/D keys**: one C/M/Y click = 8 key units = 18.6 hub codes = 0.0364 D; one D click = 15 units = 34.9 codes = 0.0682 D (512 codes/D). + = darker print; +C adds cyan (removes red); D shifts R, G, B equally. Host-side PC stage DCMY, not sent to the scanner. | step widths [DATA], unit and sign [CODE], D scale [ESTIMATE-strong] | spektrafilm's DCMY key unit of 10000/4296 codes [CODE] needs the click → key-unit factor 8 (C/M/Y) or 15 (D); the app stores the integer clicks in its JSON sidecar. |

Still open: where in the firmware the 12 → 10 bit reduction happens (DSP output stage vs GSGB packing) [ESTIMATE], and whether a DTM block is exactly the SCcore input buffer (H5).

## 2c. Unit ID file and factory input profiles (0.2.5)

Source: the ID file the scanner uploads during INITIALIZE (layout: docs/UNIT_IDFILE.md), compared with the per-unit files of three other SP500 units and the generic profiles. No unit values are given here.

| # | Finding | Evidence | Implication for spektrafilm |
|---|---|---|---|
| F15 | **The factory calibration travels with the scanner.** Every unit carries its own LED drive codes (R, G, B, IR, plus 3 UNKNOWN values), a CCD defect map, OFD voltage, optical magnification, and two colour profiles (negative, reversal). The PC only copies them. | [CODE] ScanMain CScnCnFileCtrlBoard; [DATA] 4 units | An "SP500" model needs a small **unit layer**: per-channel light balance `k_c` (LED codes differ by tens of percent between units, G the most) and the 3×3 input matrix. Everything downstream (log LUT, 10-bit transport, hub, look) is shared. |
| F16 | **Input profile chain:** scanner 12-bit output → `INPUT_1DLUT_1` (per-channel polynomial) → `INPUT_MTX` (3 × [3 linear + constant + 6 second-order]) → `INPUT_1DLUT_2` (per-channel polynomial) → hub. DDEP = HDEP = 12. | [DATA] FFPF structure; [CODE] stage names in the DiLab chain | The matrix acts on the 12-bit **log / density codes** (F10: 512 codes/D at the hub input), not on linear light. In spektrafilm, apply it **in density space** after the scanner log stage, like a masking matrix. Do not apply it to linear RGB. |
| F17 | **Negative profile:** LUT_1 is the identity. The matrix is purely linear and near-identity, its row sums are > 1, and it has a consistent positive leakage of channel 0 into channel 2. LUT_2 is a fixed diagonal gain (ch0 > ch1 > 1 > ch2) that is the same on every unit and in the generic profile. Only the 3×3 matrix is calibrated per unit. | [DATA] 4 units + generic | Model the negative path as `D_hub = G · M_unit · D_scan`, with `G` a global constant (gamma equalisation between the dye layers) and `M_unit` a per-unit crosstalk matrix. Because the row sums are > 1, the result is not neutral-preserving; the hub's gray balance re-neutralises it, so the simulation must too. |
| F18 | **Reversal profile:** LUT_1 is ×3 on all channels (fixed). The matrix has non-zero **constant offsets** (code units) and small **second-order terms**. LUT_2 is **cubic** with offsets of a few codes. All of these are calibrated per unit. | [DATA] | Slides need a **non-linear** scanner model: density-dependent crosstalk (unwanted dye absorptions and flare grow with density) plus an offset. A single 3×3 matrix will not reproduce the Frontier's slide colour. The ×3 means the reversal hub works on a 3× expanded density scale compared with the negative path [ESTIMATE]. |
| F19 | The two profiles target **different hub spaces**: negative → `DippA`, reversal → `StatusM`. | [DATA] HUBC tags | Negative and reversal are separate calibrations, not one scanner model with a switch. Keep two parameter sets. |
| F20 | **B&W uses the negative profile.** ScanMain saves the negative profile a second time as the B&W input profile. | [CODE] "BW storage data save" | B&W film goes through the same per-unit colour matrix before the mono conversion. Channel crosstalk therefore slightly affects B&W tonality. |
| F21 | Unit-to-unit spread of the matrices: single elements differ by a few hundredths (more for reversal). Most of the spread is in the **third row** (the channel-2 output). | [DATA] 4 units | Use the mean matrix for a generic "SP500". Expose the third-row terms as the main unit-variation parameters. The channel order is still R, G, B [ESTIMATE] (H: confirm with one prescan of a known red patch). |
| F22 | Each unit has a factory **defect pixel map** of several hundred pixels in three classes. It is applied before the user sees the image. | [CODE] size/lists; [ESTIMATE] use | Simulated output should be defect-free. No pixel-defect model is needed. |
| F23 | Optical magnification is stored per unit (0.58× class, within the 0.581–0.587 spec). | [DATA] | Film-plane sampling differs by at most ±0.5 % between units. This can be ignored. |

## 3. Proposed spektrafilm "SP500 scanner" model (to fit once hardware data exists)

```
T(λ)  film spectral transmittance (from spektrafilm film model)
S_c   = ∫ LED_c(λ)·T(λ)·Q_ccd(λ) dλ · k_c(unit)        c ∈ {R,G,B,IR}   [ESTIMATE structure]
k_c   from LED_CUR (unit) × exposure from prescan AE (firmware)           [DATA]/[ESTIMATE]
n_c   = flat-field(S_c) + noise(shot, read)                               [CODE: on-device shading]
code  = clamp(round(-1024·log10(n_c) + 4623.21), 0, 4095)                 [CODE]
→ >>2 to 10-bit (256 codes/D, Nm mode)                                   [ESTIMATE location; CODE 10-bit]
→ 3×10-bit packed, 4 planes (IR + 3 colour) over USB                    [CODE SCcore]
→ honeycomb assembly (doChidori) → PreFine LUT ×2 → 12-bit hub 512/D   [CODE]
→ INPUT_1DLUT_1 → INPUT_MTX(unit) → INPUT_1DLUT_2 (density domain)      [DATA F16–F18]
→ Frontier PC pipeline (already modelled)                                [CODE]
```

Hardware data needed to fit it:

- LED spectra: measure with a cheap spectrometer through the diffusion box.
- CCD QE: assume a typical Sony/Fuji interline CCD [ESTIMATE].
- One step‑wedge scan in linear mode (H7).

## 4. Open questions that block the simulation

1. Is the data that leaves the scanner log (dsp LUT applied) or linear when DensityRev = 0? (H5 / H7)
2. What are the field meanings in PRESCAN_COMPLETION / FIRST_BASEDENSITY? (H4)
3. What is the per‑mode sub‑frame structure of fine scans? (H5)
