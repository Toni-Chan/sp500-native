# Fujifilm Frontier SP-500 / S2 Color Science & Physical-Simulation Reference

> **Clean-room notice:** This document describes the mathematical architecture, physical film/paper interpretation, empirical measurements, and **parametric analytical approximations** implemented in `sp500-native` (`frontier-v4`). It intentionally contains **no** Fujifilm proprietary binary lookup tables or raw LUT dumps.

---

## 1. Executive Overview & Pipeline Architecture

Fujifilm's Frontier S2 / FE (`IceScript.ini`) image pipeline transforms 10-bit narrowband-LED CCD log optical density (`256 codes/D`) into display `sRGB` by emulating a **physical C-41 negative → optical enlarger → Fujicolor Crystal Archive silver-halide paper** chain.

```mermaid
flowchart LR
    A["SP-500 10-bit CCD Log-Density (0..1023, 256 codes/D)"] --> B["NegaInput: INPUT_MTX + INPUT_1DLUT_2 (DippA)"]
    B --> C["FdiaSetup: Additive ΔD AE + Color-Failure-Guarded AWB + DCMY + CONTRAST_KEY"]
    C --> D["Stage 21 STDTONE: Per-Channel Richards H&D (DippA -> EZ2PD)"]
    D --> E["Stage 22 CHROMA: VividLevel Linear Matrix (EZ2PD)"]
    E --> F["Stage 23 COLOR3D: Neutral S-Curve + Hue-Selective Sculpt (EZ2PD -> EZ2PD)"]
    F --> G["Stage 24 OUTPUT_10TO8: x >> 2 (10-bit -> 8-bit domain)"]
    G --> H["Stage 25 OUTPUT_3DLUT: Crystal Archive Paper Gamut (EZ2PD -> sRGB)"]
    H --> I["Stages 17/18/26: HYPER_TONE -> YMIX_HYPER_SHARP -> ROTATE"]
```

### Stage Summary Table

| Stage | Frontier Module / Profile | Domain | `sp500-native` v4 Implementation |
| --- | --- | --- | --- |
| Input | `NegaInput_RD3.prf` (`INPUT_MTX`, `INPUT_1DLUT_2`) | `CCD → DippA` | `SP500_NEGA_MTX`, `SP500_NEGA_GAIN`, `DEFAULT_NEGA_COLOR_BOOST = 1.0` |
| Setup / AE / AWB | `FdiaSetup.dll` (`CreateCoefProfile`) | `DippA` (additive `ΔD`) | `scene_shift`, `wb_shift[3]` with color-failure suppression, `lo`/`hi` neutral trim |
| Tone Shaping | `CONTRAST_KEY` / `UNDER_OVER` | `DippA` (normalized `t`) | `shape_tone_curve(t, sh_ctrl, mid_ctrl, hi_ctrl)` |
| 21 | `ColorData.dat` `STDTONE` (Mode 0) | `DippA → EZ2PD` | `frontier_stdtone_pd`: `FRONTIER_V4_TONING_BLEND = 0.55` per-channel `FRONTIER_STDTONE_RICHARDS` on `[0.242, 0.808]` when `green_shift` ("Fuji Green", default ON) is enabled; shared-G `STDTONE` when OFF |
| 22 | `CHROMA` (`VividLevel` `-9..+9`) | `EZ2PD` | Linear luma-preserving matrix / vibrance-protected scaling |
| 23 | `ColorData.dat` `COLOR3D` (Mode 0) | `EZ2PD → EZ2PD` | `eval_color_poly31(FRONTIER_COLOR3D_NEUT, FRONTIER_COLOR3D_CHROMA)` |
| 24 | `PD10_8.prf` | `10-bit → 8-bit` | Exact `x >> 2` (implicit in normalized `[0, 1]` floating-point domain) |
| 25 | `FS3D_PD2Srgb.prf` | `EZ2PD → sRGB` | `eval_color_poly31(FRONTIER_FS3D_NEUT, FRONTIER_FS3D_CHROMA)` |
| Toning Toggle ("Fuji Green") | `FrontierParams::green_shift` | `DippA → EZ2PD` | Default `true`: engages calibrated `0.55`-blended per-channel `STDTONE` (`span_alpha = 0.60`, `pad_frac = 0.40`); redundant sRGB post-bell removed |
| 17 / 18 / 26 | `HYPER_TONE` / `YMIX_HYPER_SHARP` / `ROTATE` | `sRGB16` | Scale-invariant local DRC, grain-cored unsharp mask, lossless rotation |

> **Per-channel bit-independence contract:** In `SimplePositive::for_negative()` (`FilmChannel::Standard`), C/M/Y adjustments must remain strictly bit-independent across channels. Therefore, per-channel `STDTONE`, Stage 23 `COLOR3D`, and Stage 25 `OUTPUT_3DLUT` only engage when `is_neg && matches!(fp.film_channel, FilmChannel::Fuji | FilmChannel::Kodak) && fp.monotone == MonotoneMode::Off`. Standard and monochrome modes route each channel independently through the G-channel `STDTONE` curve and `frontier_pd_neutral_srgb(1, p)`.

---

## 2. Physical Film & Paper Interpretation

### 2.1 C-41 Emulsion Physics Under Narrowband RGB LEDs

Under Beer–Lambert optical density with SP-500 narrowband RGB LED illumination (`~256 codes/D` in 10-bit capture):

$$D_c(\lambda) = D_{\text{min},c}(\lambda) + \sum_{k \in \{C,M,Y\}} \alpha_{c,k}\, c_k + D_{\text{mask},c}$$

- Real C-41 Cyan, Magenta, and Yellow coupler dyes have **unwanted spectral side-absorptions** (Magenta absorbs some Blue; Cyan absorbs some Green/Blue; Yellow is cleanest but slightly shifts Green).
- **Integral orange masking couplers** intentionally leave a uniform red-orange base density (`D_mask`), creating an elevated clear base offset in `G` and `B` relative to `R`.
- On a real SP-500 prescan (`real_prescan1.bin`, `n = 66,150` active interior pixels), after applying `INPUT_MTX` + `INPUT_1DLUT_2` (`color_boost = 1.0`):

| Channel | Raw 10-bit `[p0.5, p50, p99.5]` | Raw Span | `DippA(1.0)` `[p0.5, p50, p99.5]` | `DippA` Span | Relative to `G` |
| --- | --- | --- | --- | --- | --- |
| **R (Cyan dye)** | `[128, 238, 336]` | `208` | `[158, 293, 415]` | `257` | `0.763×` |
| **G (Magenta dye)** | `[141, 290, 441]` | `300` | `[156, 323, 493]` | `337` | `1.000×` |
| **B (Yellow dye)** | `[187, 323, 498]` | `311` | `[172, 294, 451]` | `279` | `0.828×` |

`NegaInput_RD3.prf` uses `INPUT_1DLUT_1 = identity` (no pre-matrix nonlinearity), `INPUT_MTX = SP500_NEGA_MTX` to decorrelate inter-dye crosstalk, and `INPUT_1DLUT_2 = SP500_NEGA_GAIN` (`[1.1084, 1.0527, 0.8926]`) to equalize dye gammas. **Crucially, there is no `1.08×` pre-boost in Frontier's `DippA` space**; all signature chroma sculpting happens later in `STDTONE`, `COLOR3D`, and `OUTPUT_3DLUT`.

### 2.2 Why Yellow Lives in the Blue Channel (4-Stage Interaction)

In subtractive photography, **yellow intensity is controlled primarily by the absence of Blue**. Previously (`v1.4.0`), `sp500-native` used a shared G-channel `STDTONE` curve and omitted `COLOR3D`, causing systematic yellow/warm wash-out (`+b*` collapsed to `0.769×` of Frontier). In the actual Frontier pipeline, four stages cooperate to create rich golden yellows:

1. **`NegaInput` (`SP500_NEGA_GAIN[2] = 0.892578`):** Blue enters `DippA` at only `0.848×` of Green (`0.8926 / 1.0527`).
2. **Stage 21 `STDTONE` (Per-Channel):** The B curve has both a steeper active slope (`~2.69` peak `dPD/dDippA`, `1.13×` of G's `2.38`) and a **deep shadow toe** (`x = 320`: `R = 154, G = 169, B = 93`, i.e. `B - G = -76` codes!). This suppresses Blue strongly wherever Yellow dye density is present in mid-shadows and lower midtones.
3. **Stage 23 `COLOR3D` (`EZ2PD → EZ2PD`):** Actively boosts Lab `C*` by `+18%–24%` on yellows (pulling Blue down `-18..-36` codes while lifting `L*` by `+5..+7`), and boosts orange/skin by `+22%–25%` (pulling Blue down `-48..-55` codes).
4. **Stage 25 `OUTPUT_3DLUT` (`EZ2PD → sRGB`):** Maps Crystal Archive paper densities cleanly into sRGB without the `+10..20` Blue overshoot that simpler 16-term polynomial fits exhibit on saturated yellows.

### 2.3 Mathematical Origin of the Signature Fuji Frontier Split-Tone

Evaluating the exact C-41 Mode 0 cascade `(v, v, v) → STDTONE → COLOR3D → OUTPUT_3DLUT` reveals that the iconic Frontier **olive-green shadows → neutral-warm midtones → clean rosy-peach highlights** arises organically from the per-channel tone and 3D gamut interaction (with **zero** artificial split-tone filter required):

| Input `DippA` `v` | `STDTONE` `(R, G, B)` | `COLOR3D` `(R, G, B)` | `OUTPUT_3DLUT` `sRGB` `(R, G, B)` | `R - G` | `B - G` | Visual Character |
| --- | --- | --- | --- | --- | --- | --- |
| `256` | `(70, 85, 35)` | `(12, 37, 6)` | `(3.3, 4.1, 1.2)` | `-0.8` | `-2.8` | Deep warm-neutral black toe |
| `320` | `(154, 169, 93)` | `(72, 123, 68)` | `(13.2, 18.0, 12.4)` | `-4.8` | `-5.7` | Subtle olive-green shadow |
| `384` | `(243, 259, 199)` | `(155, 184, 159)` | `(26.3, 30.6, 27.7)` | `-4.3` | `-3.0` | Crisp green-tinted dark grey |
| `448` | `(338, 377, 338)` | `(308, 360, 329)` | `(62.8, 74.1, 69.6)` | `-11.4` | `-4.5` | Cool-olive lower midtone |
| `512` | `(496, 523, 505)` | `(528, 557, 522)` | `(125.5, 129.9, 123.6)` | `-4.4` | `-6.2` | Neutral-warm mid-grey pivot |
| `576` | `(672, 661, 665)` | `(729, 714, 703)` | `(185.7, 179.7, 175.0)` | `+6.1` | `-4.6` | Golden-warm upper midtone |
| `640` | `(801, 767, 778)` | `(848, 811, 820)` | `(222.5, 211.1, 210.3)` | `+11.4` | `-0.8` | Clean rosy-warm highlight |
| `704` | `(874, 843, 862)` | `(920, 894, 913)` | `(240.0, 233.8, 233.5)` | `+6.1` | `-0.3` | Bright airy white (B ≈ G) |
| `768` | `(918, 901, 915)` | `(965, 952, 967)` | `(247.7, 245.3, 245.1)` | `+2.4` | `-0.2` | Near-paper white |
| `832` | `(950, 936, 940)` | `(991, 982, 989)` | `(251.8, 250.6, 249.5)` | `+1.2` | `-1.1` | Pure Crystal Archive highlight |

Compare the **G-only `STDTONE`** vs **per-channel `STDTONE`** both feeding `COLOR3D → OUTPUT_3DLUT`: per-channel `STDTONE` shifts shadows noticeably cleaner and darker (`v=320: R-G=-4.8, B-G=-5.7` vs `-1.8, +2.4`) and opens the rosy highlight separation (`v=640: R-G=+11.4, B-G=-0.8` vs `+3.3, -0.7`).

### 2.4 Subtractive Crystal Archive Paper Gamut (`EZ2PD → sRGB`)

Fujicolor Crystal Archive silver-halide paper dyes produce characteristic cross-channel shifts compared to a 1D display transfer:
- **Greens → Emerald/Jade:** Strong Cyan side-absorption adds Blue and suppresses peak Green.
- **Reds → Warm Terracotta:** Yellow side-absorption lifts Green relative to a pure display red.
- **Blues → Airy Azure:** Softens overly electric blues and keeps sky gradients luminous.
- **Skin & Warm Walls → Golden-Peach:** Clean separation between Red and Yellow with suppressed Blue.
- **Paper-Base Highlight Warmth:** At `PD = 28/32 = 0.875`, neutral paper white sits slightly warm (`sRGB ≈ (234.6, 232.4, 230.0)`, `R > G > B`).

### 2.5 Why `FdiaSetup` Uses Additive `ΔD` Shifts Instead of Power-Law `t^γ`

Disassembly of `FdiaSetup.dll` confirms that `GRAY_BALANCE`, `DENSITY`, `BLSL`, `DCMY`, `CONTRAST_KEY`, and `RTN_UNDER_OVER` all build affine/polynomial profiles via `CreateCoefProfile` in 10-bit `DippA` **log-density** space — **not** power-law `t^γ`.

In normalized log-density `t ∈ [0, 1]`:
- **Additive shift (`t' = t + ΔD`):**
  $$\frac{dt'}{dt} = 1$$
  Local contrast (gamma), shadow/highlight slope balance, and inter-channel density differences (`t_R - t_G`, `t_B - t_G`) remain **strictly invariant** under exposure and white-balance adjustments!
- **Power-law (`t' = t^γ`):**
  $$\frac{dt'}{dt} = \gamma\, t^{\gamma - 1}$$
  Lifting an underexposed frame (`γ < 1`) artificially steepens shadow slope and compresses upper-midtone/highlight contrast — **directly flattening bright yellow walls and golden midtones**. Even worse, applying separate `mid_gamma[c]` per channel twists chromatic contrast across tonal bands and pins highlights at `t = 1`.

**Color-failure suppression (LASC-style AWB gating):** Real scenes dominated by a single strong hue (e.g., golden-yellow street walls or red lacquer shrines) have very few genuinely neutral pixels. Without strict chroma rejection and neutral-fraction confidence gating, gray-world AWB misreads the colored subject as an illuminant cast and pushes the entire frame cyan-blue (turning neutral white glass reflections distinctly blue!).

**Operator CMYD keystep calibration:**
- `1` C/M/Y click = `8` key units = `0.036371 D` (`~9.31` 10-bit CCD codes)
- `1` D click = `15` key units = `0.068196 D` (`~17.46` 10-bit CCD codes)
- E-6 reversal keystep width ratio = `0.52×` of negative master (`REV_ADJUST_SCALE = 0.52`).

---

## 3. Clean-Room Parametric Equations & Coefficients (`frontier-v4`)

All equations below are copied verbatim from `src/render.rs`.

### 3.1 Input Dye-Crosstalk Matrices & Gains (`CCD → DippA`)

```rust
// C-41 Negative (NegaInput_RD3.prf)
const SP500_NEGA_MTX: [[f32; 3]; 3] = [
    [ 1.082_308, -0.001_018,  0.023_330],
    [-0.038_482,  1.126_231, -0.033_277],
    [ 0.116_454, -0.082_564,  1.008_411],
];
const SP500_NEGA_GAIN: [f32; 3] = [1.108_398, 1.052_734, 0.892_578];
pub const DEFAULT_NEGA_COLOR_BOOST: f32 = 1.0;

// E-6 Reversal (neutral-preserving, row sums = 1.000)
const SP500_REV_MTX: [[f32; 3]; 3] = [
    [ 1.071, -0.055, -0.016],
    [-0.007,  1.046, -0.039],
    [ 0.012, -0.154,  1.142],
];
```

### 3.2 Stage 21: Per-Channel Richards Asymmetric H&D `STDTONE` (`DippA → EZ2PD`)

Given normalized exposure `t ∈ [0, 1]` mapped onto the physical active negative density window `[X_LO, X_HI] = [0.242, 0.808]`:

$$x = 0.242 + (0.808 - 0.242)\,\mathrm{clamp}(t, 0, 1)$$

$$\mathrm{PD}_c(x) = \mathrm{PD}_{\min,c} + \frac{\mathrm{PD}_{\max,c} - \mathrm{PD}_{\min,c}}{\left(1 + \exp(-k_c\,(x - x_{0,c}))\right)^{\nu_c}}$$

| Channel | Dye Layer | `pd_min` | `pd_max` | `k` | `x0` | `nu` |
| --- | --- | --- | --- | --- | --- | --- |
| `0 (R)` | Cyan | `0.00000` | `0.95461` | `11.3375` | `0.51855` | `0.8131` |
| `1 (G)` | Magenta | `0.00000` | `0.96828` | `8.2813` | `0.43016` | `1.4281` |
| `2 (B)` | Yellow | `0.01586` | `0.95656` | `9.3281` | `0.37977` | `2.3863` |

*(Contrast scaling adjusts `k_c` by `k_scale = clamp(density_span / 4.65, 0.55, 1.65)` and clamps `k` to `[4.5, 18.0]`.)*

**Calibrated Frontier v4 toning toggle (`FrontierParams::green_shift`, "Fuji Green", default `true`):**
- When `green_shift = true` (and `FilmChannel::Fuji | Kodak` with `MonotoneMode::Off`), `frontier_stdtone_pd` blends `55%` (`FRONTIER_V4_TONING_BLEND = 0.55`) of the per-channel `R`/`B` Richards departure onto the shared `G` base curve, paired with midtone-centered span normalization (`span_alpha = 0.60`, `dev_lim = 0.15`, `pad_frac = 0.40`). The redundant artificial sRGB split-tone post-bell has been removed.
- When `green_shift = false`, `frontier_stdtone_pd` routes all three channels through the shared `G` curve with symmetric span equalization (`span_alpha = 0.75`, `dev_lim = 0.18`, `pad_frac = 0.45`), yielding a strictly neutral grey ramp while keeping Stage 23 `COLOR3D` and Stage 25 `OUTPUT_3DLUT` Crystal Archive colors intact.

### 3.3 Stage 22: `CHROMA` (`VividLevel`, `EZ2PD`)

In Frontier's `CHROMA` module (`L ∈ {-9, …, +9}`), the linear 3×3 matrix in `EZ2PD` space is:

$$M_{\mathrm{chroma}}(L) = \begin{pmatrix} 1 + 0.04L & -0.02L & -0.02L \\ -0.02L & 1 + 0.04L & -0.02L \\ -0.02L & -0.02L & 1 + 0.04L \end{pmatrix}$$

At `L = -9`, every entry equals `1/3` (exact monochrome). In `sp500-native`, user saturation sliders apply an equivalent luma-preserving scale with mild gamut-boundary vibrance damping (`eff = 1 + 0.065·L·(1 - 0.45·sat_est)` for `L > 0`).

### 3.4 Shared 5-Term Neutral + 31-Feature Chroma Basis (Stages 23 & 25)

For normalized `(r, g, b) ∈ [0, 1]³`:

1. **Neutral 5-term pinned diagonal (`p ∈ [0, 1]`, `q = p(1 - p)`):**
   $$N_c(p) = \mathrm{clamp}_{0..1}\!\left(p + q\,(w_0 + w_1 p + w_2 p^2 + w_3 p^3 + w_4 p^4)\right)$$
   Guarantees `N_c(0) = 0`, `N_c(1) = 1`, and **0 monotonicity violations** across `0..1000` for both `COLOR3D` and `OUTPUT_3DLUT`.

2. **31 zero-on-neutral chroma features** (`u = r - g`, `v = b - g`, `y = (r + g + b) / 3`):
   - **25 degree-4 opponent polynomial terms:**
     `[u, v, uy, vy, uy², vy², uy³, vy³, u², v², uv, u²y, v²y, uvy, u²y², v²y², uvy², u³, v³, u²v, uv², u³y, v³y, u²vy, uv²y]`
   - **6 selective-color primary/secondary hue lobes** (all identically `0` when `r = g = b`):
     - `hR = max(0, r - max(g, b))`
     - `hY = max(0, min(r, g) - b)`
     - `hG = max(0, g - max(r, b))`
     - `hC = max(0, min(g, b) - r)`
     - `hB = max(0, b - max(r, g))`
     - `hM = max(0, min(r, b) - g)`

3. **Evaluation:**
   $$\mathrm{out}_c = \mathrm{clamp}_{0..1}\!\left(N_c(\mathrm{in}_c) + \sum_{k=0}^{30} W_{c,k}\, f_k(r, g, b)\right)$$

#### Stage 23 `COLOR3D` Coefficients (`EZ2PD → EZ2PD`, photo-gamut RMS `23.8/1023 = 2.3%`, 0 monotonicity violations)

```rust
const FRONTIER_COLOR3D_NEUT: [[f32; 5]; 3] = [
    [-1.06817, 2.71085, 3.69205, -12.54301, 7.97117],
    [-0.77535, 1.01108, 6.63796, -14.36216, 8.27649],
    [-0.71556, 2.54620, -1.32229, -3.10893, 3.53638],
];
const FRONTIER_COLOR3D_CHROMA: [[f32; 31]; 3] = [
    [0.13815, 0.01248, -1.04533, 0.54327, 1.87465, -1.36851, -1.00507, 0.92526, -0.11055, 0.30871, -0.47250, 1.13307, -0.67484, 0.69985, -1.18881, 0.37792, -0.43621, -0.31214, -0.00309, 0.30580, -0.29085, 0.25094, 0.13103, -0.23974, 0.32548, -0.00100, -0.03172, 0.04181, -0.13050, -0.02789, 0.05046],
    [-0.20675, -0.05689, 2.20896, 0.10559, -5.65194, -0.15909, 3.94912, 0.20586, -0.70585, -0.65606, 0.37684, 2.26226, 1.81468, -0.55699, -2.38520, -1.80539, 0.28685, 0.25138, 0.28199, -0.76946, -0.62122, -0.35499, -0.56284, 1.50331, 1.32654, 0.07625, 0.16255, 0.23992, 0.20546, 0.18320, 0.16238],
    [0.09157, -0.11015, -1.54814, 0.74961, 2.18289, -0.38759, -0.77544, -0.37811, 0.23120, -0.10917, -0.22678, -0.85823, 1.03124, -0.38555, 0.24724, -1.53739, 1.32687, 0.15825, -0.12377, -0.05368, -0.16088, -0.17225, -0.23562, 0.21777, 0.95119, 0.14238, 0.04238, 0.21286, -0.15585, 0.13889, 0.00620],
];
```

#### Stage 25 `OUTPUT_3DLUT` Coefficients (`EZ2PD → sRGB`, photo-gamut RMS `3.87/255 = 1.52%`, 0 monotonicity violations)

```rust
const FRONTIER_FS3D_NEUT: [[f32; 5]; 3] = [
    [-0.41250, 0.13684, 2.84106, -5.72591, 4.03523],
    [-0.48096, 0.55210, 1.87375, -4.93629, 3.75853],
    [-0.50964, 0.87681, 0.50877, -2.50055, 2.17461],
];
const FRONTIER_FS3D_CHROMA: [[f32; 31]; 3] = [
    [-0.22579, 0.08851, 2.22630, -0.89672, -3.68876, 1.21485, 1.69071, -0.36849, 0.69540, 0.54033, -0.69506, -2.49812, -1.16198, 1.90944, 2.25658, 1.04891, -1.08411, -0.52945, 0.01835, 0.30205, 0.51164, 0.66875, 0.12751, -0.30142, -1.36424, -0.20522, -0.15418, -0.14268, -0.05114, 0.00604, -0.21439],
    [0.10914, 0.17175, -0.39360, -0.80998, 1.80986, 1.57419, -1.45680, -0.94704, 0.42219, -0.33682, 0.15617, -0.81400, 0.95538, -1.91784, 0.19776, -0.47451, 2.29053, -0.32282, -0.09922, -0.18222, 0.63564, 0.37974, 0.10258, 0.29679, -1.29528, -0.02703, -0.04655, -0.13950, -0.00003, -0.01093, -0.00337],
    [0.01373, -0.19275, -0.84612, 1.30022, 1.93908, -2.89313, -1.16356, 1.84213, 0.49413, 0.23855, -0.22247, -1.01179, -1.90131, 1.60850, 0.67610, 1.80012, -1.40375, -0.44407, -0.17122, 0.19739, 0.59345, 0.79451, 0.24359, -0.77896, -0.74405, 0.00232, 0.03262, -0.02554, -0.06788, -0.10366, -0.08200],
];
```

### 3.5 Other Film Modes & `ColorData.dat` Structure

- **`ColorData.dat` (`StgLayer`, `BasicColorMode = 0` default):** Stores separate `STDTONE` (`3 × 1024 u16`) and `COLOR3D` (`32³ × 3 u16`) pairs for C-41 Negative Mode 0 (`0x000404` / `0x00DC04`), Mode 1 (`0x001C04` / `0x03DCD0`), E-6 Reversal Mode 0 (`0x003404` / `0x06DD9C`), Mode 1 (`0x004C04` / `0x09DE68`), and B&W (`0x000404` / identity `0x0CDF34`).
- **E-6 Reversal (Slide):** Uses `SP500_REV_MTX` and physical transparency transmittance `T = 10^{-0.78 ΔD}` followed by the exact sRGB OETF (linear-to-display transfer), keeping unified luminance `[lo, hi]` bounds across RGB so slide emulsion color casts remain authentic.
- **B&W / Monotone:** Converts to luminance with Rec. 601 / Frontier `0.30 R + 0.59 G + 0.11 B` weighting and optional Sepia 1/2 or custom CMY toning bells.

---

## 4. Empirical Benchmarks (`00573` Frontier SP-500 FE vs `0027_C41_20261222` v1.4.0)

37 aligned frames (554,112 interior pixels; reverse 1-to-1 order `000002..000012 ↔ F37..F27`, `000039..000064 ↔ F26..F01`). Both rolls matched closely in overall median brightness (`Y p50 = 75`, `R p50 = 72`, `G p50 = 75`, `B p50 = 65`), isolating **color separation and shadow/highlight hue balance** as the root cause:

### 4.1 Roll-Wide Quantitative Deviations (v1.4.0 vs Native Frontier)

| Metric | Frontier SP-500 FE (`00573`) | `sp500-native` v1.4.0 (`0027`) | Ratio / Delta |
| --- | --- | --- | --- |
| Lab `+b*` (warm/yellow, `b* > +8`) | `+19.76` | `+15.20` | **`0.769×` (`-23.1%`)** |
| Opponent slope `(R - G)` | `1.000×` | `0.852×` | `-14.8%` |
| Opponent slope `(B - G)` | `1.000×` | `0.786×` | `-21.4%` |
| Opponent slope `(R - B)` | `1.000×` | `0.810×` | `-19.0%` |
| `Org (15°–45°)` chroma (18.34% px) | `C* = 23.8` `(156,125,93)` | `C* = 19.8` `(154,128,103)` | `0.832×` (`+10` Blue) |
| `Red (345°–15°)` chroma | `C* = 32.3` | `C* = 27.6` | `0.856×` |
| Dark neutrals (`L* < 30, C* < 6`) | `R-G = -3.2, B-G = -1.1` | `R-G = -5.8, B-G = -2.2` | Lifted cyan-green toe |

### 4.2 Luminance-Dependent Chroma Collapse (v1.4.0 vs Native Frontier)

| `L*` Band | `ΔL*` (v1.4.0 − Frontier) | Chroma Ratio `C_rat` | Diagnosis |
| --- | --- | --- | --- |
| `0–10` | `+2.2` | `1.503×` | Shadows lifted with cyan-green chroma |
| `10–20` | `+2.4` | `1.513×` | Missing `COLOR3D` shadow deepening |
| `50–60` | `-2.8` | `0.871×` | Power-law AE flattens midtones |
| `60–70` | `-3.8` | `0.780×` | Missing `COLOR3D` warm midtone lift |
| `70–80` | `-2.6` | `0.715×` | Severe yellow/warm wash-out |
| `80–90` | `-2.5` | `0.748×` | Highlight Blue excess |

### 4.3 Worst Color-Failure Frames in v1.4.0

- **`000048` / `F17` (yellow street):** `b* +12.7 → +7.0` (`Yel_rat = 0.690`)
- **`000049` / `F16` (yellow-warm):** `b* +12.4 → +7.4` (`Yel_rat = 0.616`)
- **`000064` / `F01` (yellow-rich):** `b* +16.0 → +11.0` (`Yel_rat = 0.778`)
- **`000002` / `F37` (red/gold shrine):** `a* +19.1 → +4.4`, `b* +29.4 → +20.1`, neutral window reflection shifted bright cyan-blue due to unguarded gray-world AWB.

### 4.4 `frontier-v4` Clean-Room Verification Results

- **21-patch `DippA → STDTONE → COLOR3D → OUTPUT_3DLUT` cascade:** **Mean `ΔE76 = 3.41`** across neutrals, yellows, orange, skin, reds, greens, cyans, blues, purple, and magenta:
  - Neutrals: `DarkGray ΔE = 2.00`, `MidGray ΔE = 1.47`, `BriGray ΔE = 1.10`, `HiWhite ΔE = 0.27`
  - Yellows: `Yel_Mid ΔE = 4.74 (dB = +1.1)`, `Yel_Bri ΔE = 3.45`, `Yel_Drk ΔE = 4.39`, `Yel_Pale ΔE = 2.96`
  - Key colors: `Grn_Bri ΔE = 0.58`, `Purple ΔE = 1.09`, `Grn_Drk ΔE = 1.96`, `Magenta ΔE = 2.26`, `Red_Bri ΔE = 2.72`
- **`OUTPUT_3DLUT` key-color checks:**
  - Mid-grey `(0.5, 0.5, 0.5)` → `(121.3, 119.9, 119.8)`
  - Paper white `(28/32, 28/32, 28/32)` → `(234.6, 232.4, 230.0)` (warm paper base `R > G > B`)
  - Pure green `(0, 1, 0)` → `(0.0, 180.4, 67.2)` (emerald-jade)
  - Brick red `(22/32, 10/32, 8/32)` → `(174.6, 80.9, 47.0)` (warm terracotta)
  - Saturated yellow `(28/32, 28/32, 8/32)` → `(239.2, 227.7, 43.4)` (clean yellow, zero Blue overshoot)
- **Warm/Red color-failure stress tests (`120×120` synthetic frames):**
  - Yellow wall stayed `(238, 215, 0)` (`Lab = 85.5, -8.9, 85.4`) with neutral highlight `(250, 248, 244)`.
  - Red shrine stayed `(234, 101, 1)` (`Lab = 59.0, 47.6, 67.4`) with neutral glass `(250, 248, 245)` (`B - R = -5`).
- **Real SP-500 prescan (`real_prescan1.bin`):** `R (7, 119, 238)`, `G (9, 140, 243)`, `B (7, 98, 240)`, dark neutrals `R-G = -1.2, B-G = -1.1` (zero cyan-green shadow haze), warm `+b*` mean `27.17`.
- **`0028_C41_20261222` vs `00573` calibration fix (v4.1 toning balance):** On `0028` (36 zero-CMY frames), the initial `frontier-v4` release fixed the yellow wash-out (`+b*` recovered to `~1.12×` Frontier) but exhibited a `+10.1` sRGB green excess (`Δa* = −5.79`) caused by shadow-pinned `lo[c]` span normalization + unblended `100%` per-channel `STDTONE` + the stacked sRGB `green_shift` post-bell. Switching to midtone-centered span normalization (`pad_frac = 0.40`, `span_alpha = 0.60`), `FRONTIER_V4_TONING_BLEND = 0.55` per-channel `STDTONE`, and removing the redundant sRGB post-bell drops the green excess across 10 real SP-500 raw captures from `+8.8` down to `+0.9..+1.0` sRGB (`Δa* ≈ 0`) while preserving rich yellows (`+b*(>8) = 21.0`). The UI `Fuji Green` toggle (`green_shift`, default ON, logged as `green=on|off` in EXIF) now directly controls this Frontier v4 toning stage.

---

## 5. Implementation Blueprint for Physical Film-to-Frontier Simulation

If you are building a physically based spectral film simulator targeting the **Fuji Frontier** look, connect your physics engine directly into `DippA` and run Stages 21–25 identically:

1. **Spectral Scene Exposure (`E(λ)`):** Compute linear scene radiance `L(λ)` (e.g. D55/D65 daylight, tungsten) weighted by the film stock's three emulsion spectral sensitivity curves `S_R(λ), S_G(λ), S_B(λ)` to get log exposure `log10(H_c)`.
2. **Sensitometric H&D Characteristic Curves + DIR Couplers:** Map `log10(H_c)` through per-layer Hurter–Driffield curves into CMY dye concentrations `c_C, c_M, c_Y`. To emulate C-41 **DIR (Development Inhibitor Releasing) interimage effects**, subtract small off-diagonal coupling terms (`c_i' = c_i - Σ k_{ij} c_j`, typically `5–15%`) before Beer–Lambert synthesis.
3. **Beer–Lambert Spectral Transmission:** Compute negative spectral transmittance:
   $$T_{\text{film}}(\lambda) = 10^{-\left(D_{\min}(\lambda) + c_C D_C(\lambda) + c_M D_M(\lambda) + c_Y D_Y(\lambda) + D_{\text{mask}}(\lambda)\right)}$$
4. **Virtual SP-500 Narrowband LED Scan (`CCD`):** Integrate `T_film(λ)` against the narrowband Red (`~640 nm`), Green (`~535 nm`), and Blue (`~460 nm`) scanner LED spectra and CCD response, then convert to 10-bit log optical density (`256 · (-log10 T_c)` scaled to `0..1023`).
5. **Feed into Frontier v4 Print Chain:**
   - Apply `SP500_NEGA_MTX` + `SP500_NEGA_GAIN` (`DippA`, `color_boost = 1.0`).
   - Run **additive** exposure (`ΔD`) & color-failure-protected gray balance (never `t^γ`).
   - Apply per-channel `FRONTIER_STDTONE_RICHARDS` on `[0.242, 0.808]` (or calibrate `X_LO..X_HI` to match your stock's `D_max - D_min` density span).
   - Apply Stage 22 `CHROMA`, Stage 23 `COLOR3D`, and Stage 25 `OUTPUT_3DLUT`.
6. **Per-Stock Tuning Knobs (without modifying `COLOR3D`/`OUTPUT_3DLUT`):**
   - **Fujicolor C200 / Superia / Pro 400H:** Neutral `k_scale = 1.0`, `green_shift = true` (subtle olive shadow + clean rosy highlight).
   - **Kodak Gold / Portra:** `FilmChannel::Kodak` (adds gentle golden midtone/highlight bell `+0.016 R, +0.004 G, -0.014 B`), slightly softer `k_scale = 0.92–0.96` for Portra.
   - **Kodak Vision3 (ECN-2, lower gamma ~0.55–0.60):** Raise `k_scale` to `1.08–1.18` (or tighten `X_HI - X_LO` slightly) while keeping `min_phys_span` protection so shadows stay open.
