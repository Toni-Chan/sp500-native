# Scan flow: legacy vs. Quick scan

Brief on purpose. It records only what the native app needs to drive the scanner in the right
order. Labels: [CODE] = from ScanMain / firmware disassembly, [ESTIMATE] = inferred, MOCK = only
what the simulator does.

## 1. Legacy ScanMain flow (XP)

1. **Start-up**: the LukeUsbDp service opens the lchs. The nn router exchanges routes (0x1020 / 0x1021 on the wire as 0x9020 / 0x9021). ScanMain registers with the PC gateway (USBGW ENTRY 0x3061; local only, never sent over USB) [CODE]. If versions differ, firmware is downloaded first (PPC25 → DSP25 → H8S25) [CODE]. We never do this.
2. **PWRON 0x3101** → 0x7101 + IND_STATE 0xb105 (and 0xb2ff). The firmware also powers the carrier (0x3401 internally) [CODE].
3. **INITIALIZE 0x3102** (0x24 bytes) → 0x7102. The LED/lamp and carrier get ready [CODE ec; ESTIMATE effect].
4. **Carrier and film select** (operator). The scanner reports film with IND_FILM_135 0xb11e / IND_FILM_240 0xb11f [CODE].
5. **First frame**: FIRST_PRESCAN_EXECUTION 0x3112 (0xd4 bytes) → 0x7112. Then IND_FIRST_BASEDENSITY 0xb114 (film base density for the roll) and IND_FIRST_PRESCAN_COMPLETION 0xb115. The prescan image comes over DTM [CODE].
6. **Every further frame**: PRESCAN_EXECUTION 0x310c (0x40) → 0x710c, then IND_PRESCAN_COMPLETION 0xb10e (0x188, per-frame AE/density result). Prescan image via DTM [CODE]. Optional frame detection: FRAME_EXECUTION / FRAME_DECISION 0x311b / 0x311d.
7. **Operator adjusts** density/colour per frame on the PC (Frontier look pipeline; no scanner traffic, except REPRESCAN 0x310f / 0x3116 if re-prescanned) [CODE].
8. **Fine scan** per frame: FINESCAN_EXECUTION 0x3110 (100 bytes; frame @+0x08, mode bits 0x400/0x800/0x1000/0x2000 @+0x0c) → 0x7110, image via DTM [CODE]. SCcore `doChidori_*` assembles the 4-plane 10-bit honeycomb data [CODE].
9. **Job and output**: ScanMain saves the order/job (images + conditions) into a **temp job folder**, and a separate **output/print job** (Frontier output server, ColorData / print profiles) produces the files or prints. [ESTIMATE: from the owner's description of the legacy workflow; not traced in code in this repo]
10. FILMEJECT 0x3119 at the end of the roll [CODE ec].

## 2. Quick scan (this app)

One button. The order is the same on the scanner side, simplified on the PC side:

| Step | Sent | Notes |
|---|---|---|
| link-up | 0x9021 notify {0x3101}, 0x9020 resolve {0x3201} | routing only. Format [CODE], sid/did [ESTIMATE] |
| power | PWRON | needs "allow hardware" |
| init | INITIALIZE (zero payload [ESTIMATE], or a payload captured from XP) | |
| film | wait ≤ 5 s for 0xb11e / 0xb11f | not fatal if missing |
| per frame | FIRST_PRESCAN (frame 1) / PRESCAN, then DTM pull → thumbnail | the prescan is still run because the firmware sets exposure from it [CODE F1] |
| per frame | FINESCAN with the chosen mode bit, then DTM pull → **write the file straight to the output folder** | |
| end | FILMEJECT (optional) | |

**Skipped on purpose:** the legacy temp job folder and the output/print job, all per-frame operator
adjustment, the Frontier look pipeline, frame detection, and firmware download.

**Output:** `<roll>_<YYYYMMDD>_F<NN>.jpg|tif|png` (never overwrites; adds `_2`). The optional raw output is
`..._raw.tif` (unscaled 10-bit codes in 16-bit) plus `..._raw.json`. The positive conversion is a
simple, isolated renderer (`src/render.rs`): per-channel 0.5/99.5 % auto levels, inversion for slides,
gamma 2.2 [ESTIMATE]. It is meant to be replaced (for example by spektrafilm).

## 3. What is still unknown for real hardware

- Request payload contents beyond the fields marked [CODE]. Zero-filled payloads may be rejected. Fix: capture one XP session (H4) and pass `--payload-file`.
- Where the image geometry and DTM tag sit in 0xb10e / 0x7110. The positions used now are **MOCK-DEFINED** (`scanflow::geom`). Without them, blocks are saved as `.bin` and can be decoded later with `--geom`.
- The DTM pull order (type 4 → data → type 6 → type 5) is [ESTIMATE]. Data pushed without a request is accepted too.
- The mapping of mode bits to output sizes, and the honeycomb interpolation (not done; raw rows are kept).
