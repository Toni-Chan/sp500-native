# Unit ID file `Luke_U_idfile.bin`: layout

During INITIALIZE the scanner **uploads** this file (UPLOAD 0x3128, then a DTM read, then the 0x7128 reply; see PROTOCOL §3.10).
- It holds the unit's factory identity and calibration.
- ScanMain checks it, byte-swaps it, and splits it into the per-unit files under `Param\SCAN\Luke<serial>\`.
- `sp500-probe idfile <file>` decodes it (`src/idfile.rs`).

> **The file is unit-specific.** It must never be committed or shipped. This page describes the layout only and contains no unit values. Keep real values next to the saved upload, outside the repository.

Sources:
- [CODE] ScanMain `CScnCnFileCtrlBoard` (object offset − 0x11c = file offset):
  - FUN_00461f50: length check. Exactly 0x1bc8 bytes, otherwise rejected.
  - FUN_00462350: big-endian → little-endian swap list.
  - FUN_00462ab0 … FUN_00463d70: per-table `Check…()` / save. The log strings name each table.
  - FUN_00463f90 `GetInitializeReqData`.
- [DATA] The per-unit files of three other SP500 units match the ID file field for field.
- [CODE] Firmware `Gsgb_RecvSpReq_INITIAL` / `Gsgb_SendSkReq_INIT` (INITIALIZE payload).

## 1. Map (7112 = 0x1bc8 bytes, header big-endian)

| Off | Size | Field (ScanMain name) | Format | Becomes (ScanMain) | Notes |
|---|---|---|---|---|---|
| 0x0000 | 4 | serial | u32 | `SETUP_INFO.BIN` +0; folder name `Luke<serial>` | [CODE+DATA] The PWRON reply (0x7101) carries these same 4 bytes at +8 [DATA 0.2.4]. |
| 0x0004 | 4 | ShipDate | u16 year, u8 month, u8 day | `SETUP_INFO.BIN` +4 | [CODE CheckShipDate FUN_00462ab0] |
| 0x0008 | 12 | reserved | 0xFF | none | [DATA] |
| 0x0014 | 4+4 | OptMag + date | u32 magnification × 1000 [ESTIMATE from the 0.581–0.587 spec] + date | `OPT_MAG.BIN` (u32 + date) | [CODE CheckOptMag FUN_00462d80]. Spec 0.581–0.587 (LukeFTS.ini) [DATA]. |
| 0x001C | 4 | SetDate | date; 0 / FF = not set | `SETUP_INFO.BIN` +8 | [CODE SetSetupInfo FUN_00462650] installation date |
| 0x0020 | 4 | StartDate | date | `SETUP_INFO.BIN` +0xc | [CODE] |
| 0x0024 | 14 | LedCur | 7 × u16: R, G, B, IR, x1, x2, x3 | `LED_CUR.BIN` (9 × u16 LE + 2 pad) | [CODE CheckLedCur FUN_00462f50 compares 9 u16]. The R/G/B/IR order matches findings `unit_led_cur.csv` [DATA]. x1..x3 UNKNOWN (G-largest pattern like RGB; maybe a second current set [ESTIMATE]). |
| 0x0032 | 4 | LedCur date | u16 year, u16 (month << 8 \| day) | (in LED_CUR.BIN) | Updated when the LEDs are re-adjusted in maintenance [DATA: one unit has a later date]. |
| 0x0036 | 2 | pad | | | 0x0000 or 0xFFFF |
| 0x0038 | 800 | ErrorLog | 100 × {u16 year, u8 mon, u8 day, u8 hour, u8 min, u16 code} | `ERROR_LOG.BIN` (800 B) | [CODE FUN_00463d70 writes 0x320 bytes; swap list swaps words 0 and 3 of each record]. Empty slots are 0xFF. Codes are 0xf0xx / 0xf4xx, meaning UNKNOWN. |
| 0x0358 | 4 | GrayPix date | u16 year, u16 (month << 8 \| day) | `GRAY_PIX.BIN` +0 | [CODE CheckGrayPix FUN_00463230] |
| 0x035C | 0x1130 | GrayPix | 1100 × {u16, u16}; 3 lists of 500 / 300 / 300 slots; 0xFFFFFFFF = empty | `GRAY_PIX.BIN` +4 (copied raw, 4404 B in total) | [CODE size; DATA list boundaries]. Sorted (row, column) pairs within about 1550 × 2100 → **defective / gray pixel map of the area CCD**, three defect classes [ESTIMATE]. Used with `Recover_defect.bin` by defect correction. |
| 0x148C | 4 | Nega BunkoCalib date | u16 year, u16 (m << 8 \| d) | `NEGA_BUNKO.BIN` +0 | [CODE CheckBunkoCalib FUN_004633e0] (分光 bunkō = spectral) |
| 0x1490 | 0x388 | Nega profile | FFPF (§2), DEVC `Scnrng`, hub `DippA` | `NEGA_BUNKO.BIN` +4; converted to the negative input profile (`NegaInput_RD3.prf`) and also saved as the **B&W** input profile | [CODE log strings "Nega data convert / save / storage save / BW storage data save"] |
| 0x1818 | 4 | Posi BunkoCalib date | as above | `POSI_BUNKO.BIN` +0 | [CODE FUN_004636b0] |
| 0x181C | 0x388 | Posi profile | FFPF, DEVC `Scnrrv`, hub `StatusM` | `POSI_BUNKO.BIN` +4; reversal input profile (`RevInput_RD3.prf`) | [CODE] |
| 0x1BA4 | 16 | ScanOpeTime | 4 × u32 counters | `SCAN_OPE_TIME.BIN` (16 B LE) | [CODE CScnScanOperate FUN_0045d980/dc60; DATA match]. Units UNKNOWN (operating time / counts). **Sent back to the scanner in INITIALIZE** (§3). |
| 0x1BB4 | 4 | pad | 0 | | |
| 0x1BB8 | 8 | OfdVolt | 2 × u16 + date (u16, u16) | `OFD_VOLT.BIN` | [CODE CheckOfdVolt FUN_00463b10]. CCD overflow-drain voltage codes. |
| 0x1BC0 | 8 | AdTiming | 2 × u16 + date | `AD_TIMING.BIN` | [CODE CheckAdTiming FUN_00463940]. ADC sampling timing. Same on all units seen (design value). |

Date formats [DATA]:
- Header dates (0x04, 0x18, 0x1C, 0x20) are `u16 year, u8 month, u8 day`.
- Table dates are `u16 year, u16 month*256+day`.
- Both give the same bytes in big-endian. They differ in the little-endian per-unit files.

## 2. FFPF colour profile (little-endian)

```
"FFPF"  u32 version(1)  u32 0  u32 nchunks(8)
nchunks x { char[4] tag, u32 offset, u32 size }       DATA HUBC DEVC MAKE MODL DDEP HDEP MATR
HUBC = hub colour space (DippA = negative hub, StatusM = reversal hub)
DEVC = device (Scnrng = scanner negative, Scnrrv = scanner reversal)
MAKE = FUJIFILM  MODL = LUKE (SP500)  DDEP/HDEP = device/hub bit depth "12"  MATR = None
DATA = u32 head(1)
       3 x stage { u32 a, u32 b, u32 namelen, char name[namelen], u32 in_cs, u32 out_cs, 36 reserved bytes, f64 data }
       u32 tail(2)
stage 1  INPUT_1DLUT_1 : 3 channels x 4 f64  (polynomial a0 + a1 x + a2 x^2 + a3 x^3)
stage 2  INPUT_MTX     : 3 rows x 10 f64     ([c0 c1 c2] linear, const, 6 second-order terms)
stage 3  INPUT_1DLUT_2 : 3 channels x 4 f64  (polynomial)
```

- [DATA] The structure is identical in the generic profiles and in every per-unit profile seen. The names and the 1D-LUT / matrix data sizes are certain.
- The polynomial reading of the 4-coefficient LUT and the order of the 6 second-order terms are [ESTIMATE].
- The stage words (a, b) are (3, 2) for a linear 1D LUT, (2, 4) for the matrix and (10, 2) for the cubic reversal LUT_2. Their meaning is UNKNOWN.
- `in_cs` / `out_cs` = 0x124 everywhere. Meaning UNKNOWN.

Where it acts [CODE ScanMain / DiLab hub, findings `DISASSEMBLY.md`]: the scanner's 12-bit output goes through `INPUT_1DLUT_1` → `INPUT_MTX` → `INPUT_1DLUT_2` → the hub (FILM_END, gray balance, DCMY, …).

Observed structure, generic (no unit values) [DATA]:
- **Negative:** 1DLUT_1 is the identity. The matrix is linear only (const = quadratic = 0) and near-identity, and its row sums are > 1. 1DLUT_2 is a fixed per-channel gain (the same design constants on every unit). Only the 3×3 matrix is per unit.
- **Reversal:** 1DLUT_1 is ×3 on all channels. The matrix has non-zero constant offsets (in code units) and small second-order terms. 1DLUT_2 is cubic, with offsets of a few codes and slopes of about 1. The matrix and 1DLUT_2 are per unit.

## 3. What uses which part

| Part | Consumer | Pipeline role |
|---|---|---|
| serial | PC folder name, PWRON cross-check, file selection | identity |
| ShipDate / SetDate / StartDate | SETUP_INFO; **INITIALIZE** sends `{flag, SetDate}` (flag 1 + today's date when the PC has no setup record) [CODE FUN_00463f90] | warranty / installation bookkeeping |
| OptMag | OPT_MAG.BIN; scan geometry (film-plane mm ↔ CCD pixels) [ESTIMATE] | magnification for framing / crop sizes |
| LedCur | LED_CUR.BIN; the scan engine sets the LED drive from the unit's own copy [ESTIMATE: no host command exists] | per-channel light level, so the raw R/G/B/IR signals are roughly balanced before shading |
| GrayPix | GRAY_PIX.BIN; pixel-defect correction (with `Recover_defect.bin`) [ESTIMATE] | replace defective CCD pixels in prescan and fine scan |
| OfdVolt / AdTiming | the scan engine's CCD drive [ESTIMATE] | sensor operating point; not colour maths |
| Nega / Posi FFPF | PC input profile, the first colour stage after the scanner's 12-bit density output | per-unit spectral (crosstalk) correction, negative vs reversal |
| ScanOpeTime | SCAN_OPE_TIME.BIN; echoed in INITIALIZE | maintenance counters |
| ErrorLog | ERROR_LOG.BIN; maintenance tool | history |

Prescan / fine-scan correction:
- Dark/bright shading and the log LUT run on the device (F5).
- GrayPix defect substitution runs on the host or the device [ESTIMATE].
- The FFPF profile runs on the PC after the image arrives.
- None of the ID-file values needs to be sent back for a scan, except the INITIALIZE echo below.

## 4. INITIALIZE payload (0x3102, 0x24 bytes)

`u16 0x3101, u16 0x3201, u32 A, u32 B, u32 ope[4], u32 flag, u16 year, u8 month, u8 day`

- The firmware stores A/B as u16 and copies the 16 + 8 bytes verbatim to the scan engine (SK INIT 0x3302) [CODE fw 0x77000 / 0x7395c].
- ScanMain fills `ope[4]` from its SCAN_OPE_TIME.BIN (written from the ID file), or 0xFFFFFFFF × 4 if it has none.
- `flag/date`: flag 0 + SetDate when SetupInfo exists, else flag 1 + today's local date [CODE FUN_00463f90].
- A/B come from the PC registry (`PintOffset`?) [ESTIMATE].

sp500-native:
- Default: sends all zeros (works on hardware, 0.2.4).
- `--init-from-idfile <saved upload>`: echoes the counters and SetDate the way ScanMain would.

## 5. Tool

```
sp500-probe idfile sp500-logs\upload-Luke_U_idfile.bin
sp500-probe idfile upload-Luke_U_idfile.bin --compare upload-Luke_U_idfile.bin.1   # what changed between two runs
```
