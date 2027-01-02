# DX Edge Codes, Per-Frame FNS, Film Channels, and Clear-Base (`FlmKnd = 3`)

Verified from a clean Fujifilm Frontier S2 / SP500 VM image (`FUJI SP500.vmdk`), `BackPrnt.dll`,
`Cy_AlgFna.dll`, `FilmChLib.dll`, `JudgeFilm.dll`, `ErrorScn.tbl`, and real SP500 hardware traces.

## 1. Extracted Film Channel Tables & Presets (Clean Stock VM)

| File | Format / Size | Stock VM Contents |
| --- | --- | --- |
| `filmch-nega.dat` | `FMCH` v1, 7,208 B (40 B header + 128 × 56 B) | **All 128 slots blank (zeroed)** — operator-populated via Menu `[427] Special Film CH Setup` |
| `filmch-rv.dat` | `FMCH` v1, 7,208 B | **All 128 slots blank (zeroed)** |
| `dxcode.dat` | `DXCD`, 36 B | **0 registered DX codes** |
| `link-dx-filmch.dat` | `LKCH`, 36 B | **0 DX → Film CH links** |
| `Cd_Rvch.dat` + `Cd_RvchName.csv` | `CHRV`, 45 B | 1 default reversal channel: `0, 標準` (Standard) |
| `JF-FPC-FujiLF.csv` | CSV | Fujifilm DX Part 1 product-group IDs: `[8, 10, 12, 32, 33, 34, 35, 36, 37, 38, 39, 42]` |
| `corrch-sys.dat` | `CCMS` v5, 2,408 B (8 × 296 B) | Neutral master defaults, CMY step width = `8`, Density step width = `15` |
| `corrch-usr.dat` | `CCUS` v5, 75,780 B (166 B/entry) | 2 lab-saved presets: `"Test New Default"` (`0x5fa`, steps `[15,15,15,8,8,8]`) and `"Soft Scan"` (`0x6a0`, softer gradation) |

`sp500-native` already matches the master step widths (`STEP_WIDTH_CMY = 8`, `STEP_WIDTH_D = 15`)
and covers softer gradation with `TonePreset::Soft` / `AllSoft`. `src/dx.rs` incorporates the
verified Fujifilm DX product-group list alongside a clean-room ISO 1007 lookup table.

## 2. Roll DX Code (`0xb11e IND_FILM_135`)

Verified from `BackPrnt.dll` (`0x100062e0`, `0x10007370`, `0x100073a0`):

- 8-byte payload: `+0x00` src (`0x3201`), `+0x02` dst (`0x3101`), `+0x04` `w0: u16 BE`, `+0x06` `w1: u16 BE`.
- Emitted mid-prescan during `PRESCAN_EXECUTION (0x310c)` when `FlmKnd == 1`.
- Valid iff `(w0 & 0x8000) != 0 && (w0 & 0x0fff) != 0 && w0 != 0xffff`.
- `product_group` (DX Part 1, 7-bit) = bit-reverse of `w0` bits `0..=6`.
- Bit 7 (`0x0080`) = ISO 1007 edge separator bit.
- `specified_film` (DX Part 2, 4-bit) = bit-reverse of `w0` bits `8..=11`.
- Hardware example (`vmware.log #177`): `32 01 31 01 8e 7d 00 02` → `rev7(0x7d) = 95`, `rev4(0x0e) = 7` → **DX `95-7` · Kodak UltraMax 400**.

## 3. Per-Frame Edge Number Barcode (`Fns`, `0xb10e` / `0xb115` `+0x164`)

Verified from `BackPrnt.dll` (`0x100063b0`, `0x10006950`, `0x100070a0`, `0x100071a0`, `0x1000ccf0`):

- Bit layout of `u16 BE` at `+0x164`:
  - `0x8000`: valid flag
  - `0x4000`: end-of-film `"E"` marker
  - `0x2000`: interpolated / near-end flag
  - `0x1000`: reverse/sign flag
  - `0x0800`: invalid / unreadable flag (must be `0`)
  - `0x07ff`: 1-based FNS position code (`6` units per full frame, `3` per half-step `A`)
- Formula: `c = (raw & 0x07ff) - 1`, `frm_no = (c / 6) - 3`, `frm_offset = c % 6`.
- Base labels: `-3 => "XX"`, `-2 => "X"`, `-1 => "00"`, `0 => "0"`, `1..=39 => "{frm_no}"`.
- Full-frame: `frm_offset >= 3` appends `"A"`; `0x4000` renders `"E"`.
- Half-frame: `0 => base`, `1|2 => "{base}-{base}A"`, `3|4 => "{base}A"`, `5 => "{base}A-{next}"` (or `"{base}A-E"`).
- Hardware capture check: `0x8015 => "0"`, `0x801b => "1"`, `0x8021 => "2"`, `0x8027 => "3"`, `0x802d => "4"`, `0x8033 => "5"`.

## 4. Clear-Base Film Mode (ECN-2 / Aerocolor)

- `WRT_MODE (0x3130 +0x06)` sets `CYA25`'s carrier border-detection `FlmKnd` (latched once on film
  insertion from empty `state 0 -> 1`).
- `RTSCAN (0x3107)`, `PRESCAN (0x310c)`, `FIRST_PRESCAN (0x3112)`, and `AF (0x3106)` overwrite
  `PPC25 0x0031bfa2` independently (used by `FINESCAN 0x3110`) without altering `CYA25`.
- Sending `WRT_MODE = 3` while keeping scan-engine `film_mode = 1` (`ColorNeg`), IR dust removal,
  and host C-41 rendering lets clear-base / remjet-stripped films (ECN-2, Aerocolor) pass optical
  border detection without losing color or IR scanning.
- Optical detection failure `0x151b` (`W-SP-7091`, `ErrorScn.tbl [5403]`) and related `FlmKnd = 1`
  film-detection faults trigger automatic fallback to Clear-Base mode (`FlmKnd = 3`) in the desktop
  host; Clear-Base mode auto-resets to standard C-41 (`FlmKnd = 1`) for the next roll and suppresses
  DX/FNS passback because respooled motion film carries no valid frame numbers.
