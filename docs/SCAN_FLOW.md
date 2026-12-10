# Scan flow: confirmed per-roll process (legacy and Quick scan)

Short on purpose: only what is needed to drive the scanner in the right order.
Labels: **[CODE]** = ScanMain / firmware disassembly, **[DATA]** = file/string data, **[OWNER]** = stated by the owner from daily use,
**[ESTIMATE]** = inferred. MOCK = only what the simulator does.

## 1. The per-roll process

| # | What happens | Evidence |
|---|---|---|
| 1 | **Prescan ("snapshot") pass over the whole roll, frame by frame, going forward** (frame 1 → N). | [OWNER]. [CODE] ScanMain has two prescan sequences, `CScnEvsNSearchPI` (PRESCAN 0x310c, FUN_0041d430) and `CScnEvsHSearchPI` ("RequestFastPreScan2Gmb", FIRST_PRESCAN 0x3112, FUN_004169c0). Each frame has its own PI object and result (0xb10e / 0xb115, per koma). Firmware keeps a per-frame ("koma") table, 100 entries × 0x298 bytes, indexed by frame; prescans fill it (`Gsgb_SetReq_PRESCAN_EXECUTION`). |
| 2 | After the pass the film is **rewound / travels back**; prescans go to the frontend. | [CODE] ScanMain `CScnEvsRewind` sequence (states S03_301/302/303, `NotifyFilmStatus`, `PostRewindEvent2SearchPi/Realtime`), `CScnEvsNSearchPI::DeletePiObject "request auto rewind"` / `AutoRewind` / `BroadcastRewindPi` [DATA strings]. The rewind EC is not a separate host request that we identified; the firmware moves the carrier itself [ESTIMATE]. |
| 3 | **Operator adjusts each frame and confirms it (Enter).** No scanner traffic, except an optional re-prescan (REPRESCAN 0x310f / 0x3116). | [OWNER]; [CODE] `CScnEvsPIHi/Nm::RequestRePreScan`, `IsNeedRePreScan`. |
| 4 | **Each confirmed frame becomes a FINESCAN_EXECUTION 0x3110 request.** The scanner fine-scans **in reverse order, last frame first**, while the operator keeps adjusting. | [OWNER] for the order and the concurrency. [CODE] below. |
| 5 | Legacy only: the job is saved in a **temp folder** and a separate **output/print job** produces files or prints. **Quick scan skips this** and writes straight to the output folder. | [OWNER description]; not traced in code. |

### Evidence for reverse order and pipelining (checked in this phase)

1. **The FINESCAN request has no direction / order flag.** The builder (`CScnEvsPISend::RequestFineScan`, FUN_00434be0) fills {film id @+4, **frame id @+8**, rectangle/size fields, mode flags @+0x0c [0x400/0x800/0x1000/0x2000], sub-slot @+0x60, ...} (100 bytes) [CODE]. The firmware parser `Gsgb_RcvSpReq_FINESCAN_EXECUTION` (0x7001c) stores the whole request in the table entry for that frame (indexed `[frame][sub-slot]`) and sets a "fine scan pending" flag [CODE]. So **order is decided by the order and timing of requests, plus the firmware's search**, not by a field.
2. **The firmware serves pending fine-scan requests from the highest frame index downwards.** `Gsgb_Han_SearchFaineReq` / `Gsgb_Han_CoSearchFaineReq` / `Gsgb_Han_SearchRepreReq` scan indices **99 → 0** [CODE]. The generic `Gsgb_SearchFaineReq(state, dir)` / `Gsgb_SearchRepreReq` take a direction argument (1 = ascending 0 → 99, otherwise descending 99 → 0) [CODE]. Which one the main state machine calls for a normal fine scan is [ESTIMATE]: the state-machine callers are not in the decompiled subset. It matches the owner's description.
3. **Reverse order also guards re-prescans.** `Gsgb_Han_SearchWaitRepreReq(n)` refuses (returns "wait") a re-prescan of frame n while any frame with a higher index still has a pending fine-scan or re-scan flag [CODE]. This is consistent with "fine scans run top-down".
4. **The carrier is steered by the frame's stored table entry**, not by a direction command. `Gsgb_SetSpReq_FINESCAN_EXECUTION` (0x70120) copies the koma's stored position words (`Gsgb_CySendInf`, `DAT_0031a39e/a0/a2`) for the carrier [CODE]. No "reverse" flag exists in the carrier hand-off as far as the decompiled code shows.
5. **Requests are asynchronous and several can be outstanding.** `CScnClIpc` keeps a list of outstanding requests and `DelFinescan` (FUN_0040bf20) removes the one matching *(ec | 0x4000, film id +4, frame id +8, sub-slot/scan id +0x60)* when the reply arrives [CODE]. Each FINESCAN gets its own reply per frame (`Gsgb_SendSpRes_FINESCAN_EXECUTION(status, koma, sub)`). ScanMain queues fine-scan requests per PI object (`CScnEvsPINm::ReqFineScanInQueue`, FUN_0042f680, a FIFO list popped from the head [CODE]) and cancels individually (FINESCAN_CANCEL 0x3111, 0x10 bytes: film + frame). That is a pipelined design: the UI stays live while queued scans run. The "scan waits for the next frame to be confirmed" behaviour follows from the FIFO: a request exists only after confirmation [ESTIMATE].
6. **FIRST_ = "fast".** FIRST_PRESCAN (0x3112, 0xd4 bytes) comes from the `HSearchPI::RequestFastPreScan2Gmb` path and the firmware's `Gsgb_FastPreScanCont` / `FastScanEnd` loop; PRESCAN (0x310c, 0x40) from `NSearchPI`. **This corrects the earlier note** "FIRST_PRESCAN is for the first frame of a roll". Which one a normal roll uses (or both: fast for frame 1 and its base density 0xb114, normal afterwards) is UNKNOWN. The tool has `--prescan-kind first-then-normal|normal|fast` (default first-then-normal [ESTIMATE]) to try each on hardware.
7. **Frame numbering base** on the wire (0 or 1) is UNKNOWN. Firmware table indices run 0..99, 98/99 are special (frame field −1 → 98, −2 → 99) [CODE]. The tool uses 1..N [ESTIMATE]. Check with the XP capture (H4).

### What was wrong in the earlier version

The first Quick scan did **prescan frame 1, fine scan frame 1, prescan frame 2, fine scan frame 2 ...** (per-frame interleaving, forward order). The real process is **prescan all (forward) → adjust → fine scan all (reverse, pipelined with adjustment)**, as in the table above. SCAN_FLOW.md of commit 9955c9da described the per-frame order and is replaced by this file.

## 2. Quick scan (this app)

```
Phase 1  PWRON, INITIALIZE, film indication, then PRESCAN frame 1..N (forward)   -> thumbnails arrive one by one
Phase 2  adjust view lists frames N..1; Enter = confirm -> frame joins the queue
Phase 3  worker: FINESCAN N, N-1, ... 1 (reverse), waits if the next frame is not confirmed yet,
         writes <roll>_<date>_F<frame>.<ext> + .json straight to the output folder when each scan finishes
```

Per-frame states: **prescanned → adjusting → confirmed/queued → scanning → done** (or failed).
The worker runs on its own thread, so the GUI stays responsive and shows "scanner waiting for frame N" when it
has caught up with the operator. "Accept all remaining as-is" confirms everything left (highest frame first).
The command-line `scan` accepts every frame as-is.

Output: `<roll>_<YYYYMMDD>_F<NN>.jpg|tif|png` (NN = original frame number, never overwritten; `_2`, `_3` ... on repeat),
the sidecar `<same name>.json` (frame number, adjustments, renderer, geometry) and, if selected, `..._raw.tif`
(unscaled 10-bit codes in 16-bit).

### Adjustments: legacy C / M / Y / D keys (integers −10..+10)

The adjust view has four integer controls **C, M, Y, D**, each −10..+10, step 1: a slider that snaps to integers, − / + buttons, and the legacy keypad
(Frontier key table `Message/Us/keyctrltbl.csv`, same as the manual's keyboard picture: **4 = +C, 5 = +M, 6 = +Y, 7 = −C, 8 = −M, 9 = −Y,
3 = +D, 1 = −D, 2 = N** (density 0); Enter confirms) [DATA]. The legacy manual allows up to 20 colour and 50 density steps; the range here is the owner's ±10.

| Item | Value | Evidence |
|---|---|---|
| Key step width, negative master channel | C/M/Y = **8**, density Dc/Dm/Dy = **15** key units per click (reversal 4 / 8) | [DATA] SP500 condition setup manual ("Multiply each of the correction values by the Key Step Width Setup value", example 8 × 2 = 16); `Param/imgp/corrch-sys.dat` holds `15,15,15,8,8,8` |
| Key unit → 12-bit hub code | offset = key · 10000 / K, K = 4296 (negative) ⇒ **2.328 codes per key unit** | [CODE] FdiaSetup FUN_100048f0 / FUN_10004444 |
| Codes per 1.0 D | 12-bit hub **512**/D (negative); 10-bit scanner domain 256/D Normal (384 Hi) | [CODE] ScanMain FUN_0045ddc0 / FUN_0045e3c0; [ESTIMATE-strong] that the hub is 512/D |
| **One C/M/Y click** | 8 · 2.328 = 18.6 hub codes = **0.0364 D** | step width [DATA] × unit [CODE]; D scale [ESTIMATE-strong] |
| **One D click** | 15 · 2.328 = 34.9 hub codes = **0.0682 D** | same |
| Channel mapping | C → R, M → G, Y → B (cyan dye absorbs red, …); per channel key = 8·(C/M/Y) + 15·D | [ESTIMATE] (complementary dyes; the DCMY array is summed per channel index 0/1/2 in FUN_100048f0, channel 0 = R elsewhere [CODE]) |
| Sign | The key sum is **negated for Scnrng (negative)** before scaling [CODE, string at 0x1029c070 = "Scnrng"]. The hub carries negative density: higher code = denser negative = brighter print [ESTIMATE-strong]. So **+ = darker print**; **+C adds cyan to the print, i.e. removes red** [ESTIMATE from [CODE] sign + hub polarity; agrees with the manual's "+C: cyan is increased by 1 step"] |
| D affects all channels? | **Yes, equally**: D is stored as three equal density components Dc/Dm/Dy added to C/M/Y per channel. So D = +1 shifts R, G and B by the same −0.068 D | [DATA] Dc/Dm/Dy step widths 15,15,15; [CODE] v_c = k[c] + k[c+3] (+k[c+6]) |
| Sent to the scanner? | **No, host-side only.** The corrections live in PC image tags (`/LI/ImageEdit/current/imgCorr/setup/{balance/color, corrColor/color, corrColor/density}/tpCMY/{c,m,y}`, read by ImgSysMgr `SetFdiaDcmyCorr` → `CFdiaSetupUserPrm::SetDcmyCorrection(9 shorts)`) and are applied by the PC pipeline stage **DCMY**, a per-channel offset after DENSITY/BLSL and before CONTRAST. Neither the ScanMain FINESCAN builder (`CScnEvsPISend::RequestFineScan`) nor the firmware has a CMY/DCMY field or symbol | [CODE] tags/setter/stage; absence in ScanMain + firmware [CODE, searched strings/symbols] |

Tag → argument order in `SetDcmyCorrection` (which of the three triplets is balance, colour correction, density correction) is still [ESTIMATE]; it does not matter here because
the triplets are summed per channel. For slides the legacy step widths and K differ (reversal 4/8, K = 3187) and DCMY is not negated; the app uses the negative
numbers for all film types and flips the sign for inverted (slide) output so that +D is still darker [ESTIMATE].

In the app (`src/render.rs`): the offset is **additive in the density-code domain**, added to the 10-bit code (hub offset × 256/512) *after* the auto-levels
are computed from the unadjusted histogram (so the levels do not cancel it) and before gamma 2.2. With auto levels the code span of one frame is
image-dependent, so one step is exactly 0.0364 D of hub code but a slightly varying fraction of the displayed range [ESTIMATE].

JSON sidecar (`<stem>.json`): `"adjust": {"c": 3, "m": -2, "y": 1, "d": 2, "range": [-10, 10], "key_units_rgb": [...], "hub_offset_codes_rgb": [...], "density_D_rgb": [...], "sent_to_scanner": false}`.
The raw TIFF is unaffected.

The simulator (`mock.rs`) models a carrier: prescan walks forward, a fine scan of a frame beyond the carrier position counts as an order violation (tests assert none). It can emulate slow fine scans (`SP500_MOCK_FINE_MS`, GUI default 3000 ms).

**Skipped on purpose:** legacy temp job folder and output/print job, the Frontier look pipeline, frame detection, firmware download, re-prescan.

## 3. Still unknown for real hardware

- Request payload contents beyond the [CODE] fields (zero-filled payloads may be refused). Fix: capture one XP session (H4) and pass `--payload-file`.
- Where image geometry and DTM tag sit in 0xb10e / 0x7110. The positions used now are **MOCK-DEFINED** (`scanflow::geom`); without them blocks are saved as `.bin` (decode later with `--geom`).
- DTM pull order (type 4 → data → type 6 → type 5) [ESTIMATE]. Data pushed without a request is accepted too.
- Whether the firmware really needs the whole roll prescanned before the first fine scan, and what happens if FINESCAN is sent for frame N−1 while N is still scanning (the queue is designed for it [ESTIMATE]; the tool sends one request at a time and waits for the reply, which is the safe subset).
- Mode-bit → output-size mapping; honeycomb interpolation (rows are kept raw).

## Start sequence (0.2.6) [CODE ScanMain CScnEvsSSStart]

PWRON 0x3101 → **carrier power-on CY_VERSION_TABLE 0x3493** (all-zero version table, so a carrier firmware update can never be triggered) → **CY_AFC_FEED 0x3440** (135 feed lengths 3810/1940) → INITIALIZE 0x3102 (with ID-file UPLOAD servicing) → preflight. The GUI / `scan` and the probe (S7a2) use the same code (`Scanner::carrier_power_on`). If the scanner already reported the carrier link error 0x14b4 after PWRON, nothing is sent to the carrier and the run stops before any prescan (PROTOCOL.md §3.12). `--no-carrier-init` skips the carrier step.

## Preflight and image retrieval (0.2.5, gate tightened in 0.2.6)

- Before the first prescan, `prescan_preflight` watches the scanner read-only:
  - settle 8 s, then up to 30 s for film;
  - it refuses to prescan unless the carrier is ready (0xb105 / 0x7493 carrier block: type 1 or 2, initialised, no link error; 0.2.5 accepted any non-zero block, which let a prescan through on a link error) or a film indication (0xb11e/0xb11f) arrived.
  - `--prescan-force` / the GUI tick box overrides, **except** on a carrier link error (0x14b4), which always refuses.
  - The probe (S8, one frame) and the GUI / `scan` (whole roll) share this gate and the same INITIALIZE path, including the ID-file upload servicing.
- Prescan completions (0xb10e/0xb115) name the image block in a tag area. The host reads exactly `blk+4` bytes per block over DTM (PROTOCOL.md §3.11).
- The image geometry is not in the message. Frames are saved raw until the block header layout is known (`--geom` decodes them).
- If no completion arrives in time, the host sends PRESCAN_CANCEL (0x310d) or FIRST_PRESCAN_CANCEL (0x3113).
