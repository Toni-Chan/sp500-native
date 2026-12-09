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

Adjustments (GUI): exposure/density (EV) and R/G/B balance (EV), applied as a gain inside the simple positive
conversion (`src/render.rs`: per-channel auto levels, invert for slides, gain, gamma 2.2) [ESTIMATE]. They are stored
in the JSON; the raw TIFF is unaffected.

The simulator (`mock.rs`) models a carrier: prescan walks forward, a fine scan of a frame beyond the carrier position counts as an order violation (tests assert none). It can emulate slow fine scans (`SP500_MOCK_FINE_MS`, GUI default 3000 ms).

**Skipped on purpose:** legacy temp job folder and output/print job, the Frontier look pipeline, frame detection, firmware download, re-prescan.

## 3. Still unknown for real hardware

- Request payload contents beyond the [CODE] fields (zero-filled payloads may be refused). Fix: capture one XP session (H4) and pass `--payload-file`.
- Where image geometry and DTM tag sit in 0xb10e / 0x7110. The positions used now are **MOCK-DEFINED** (`scanflow::geom`); without them blocks are saved as `.bin` (decode later with `--geom`).
- DTM pull order (type 4 → data → type 6 → type 5) [ESTIMATE]. Data pushed without a request is accepted too.
- Whether the firmware really needs the whole roll prescanned before the first fine scan, and what happens if FINESCAN is sent for frame N−1 while N is still scanning (the queue is designed for it [ESTIMATE]; the tool sends one request at a time and waits for the reply, which is the safe subset).
- Mode-bit → output-size mapping; honeycomb interpolation (rows are kept raw).
