# Backend API for the desktop UI (0.2.7)

This is the contract between the Tauri desktop app (`desktop/src-tauri/src/bridge.rs`, `commands.rs`) and the scanner backend (`src/**`).
Labels: **[CODE]** = read from the firmware / ScanMain disassembly, **[DATA]** = seen in hardware logs or files, **[ESTIMATE]** = inferred, not yet confirmed on hardware.

## 1. One session API: `sp500_core::controller::ScannerController`

Since 0.2.7, `sp500-probe` (CLI) and the desktop bridge both drive the scanner through `ScannerController<T>` (`src/controller.rs`). The gates live there, so the two front ends cannot drift apart. The controller wraps `Scanner` (`pub scanner`) and adds a session `phase` and the operator's `Arming`.

```rust
pub struct Arming { pub allow_hw: bool, pub start_app: bool }   // default: both false (read-only)
pub enum Phase { Open, NotReady, Connected, Powered, Initialized }
```

| UI action | Core call | CLI equivalent | Sends | Gate |
|---|---|---|---|---|
| Connect | `connect(&ProbeOptions, on_step) -> ConnectReport` | `probe --listen 5` | S3 listen, S4 route notify, S5 active resolves, S5b 0x1090, S6 POFFCHK/RUNNINGLOG (read-only) | always forces `allow_hw=false`; **refused once PWRON was sent in this session** (S6 is POFFCHK, never sent after PWRON) |
| Connect with "Start scanner application" | same, `ProbeOptions.start_app = true` | `probe --start-app --listen 5` | + S5c 0x1077 → loader_boot | only if `Arming.start_app` **and** stage = LOADER; **never at UNKNOWN stage** [DATA 0.2.1] |
| (after 0x1077 the USB link drops) | caller reopens USB, creates a new controller, `connect` again with `start_app=false`; then `ScannerController::confirm_start_app(&mut first, &second, gmb_seen)` | same code in `probe.rs` | – | – |
| Power on + carrier init + initialize (+ watch) | `prepare(&ProbeOptions { scan, watch_ms, .. }, on_step) -> PrepareReport` | `probe --listen 5 --allow-hw [--watch N]` | S7a PWRON → S7a2 **0x3493 (all-zero version table)** → **0x3440 (3810/1940)** → S7b INITIALIZE (UPLOAD 0x3128 serviced) → S7c readiness → S7w watch | needs phase `Connected` and `Arming.allow_hw` (+ `policy.allow_hw`); S7a2 sends nothing to the carrier if 0x14b4 was seen [CODE/DATA §3.12] |
| Read-only watch | `watch(ms) -> (Vec<String>, Readiness)` | `--watch N` (S7w) | nothing | none |
| Start roll (prescan all frames forward) | `prescan_roll(&cfg, &sh, emit)` | `scan --allow-hw` (non-interactive) | if not initialised: PWRON → 0x3493 → 0x3440 → INITIALIZE; then readiness gate; then prescans 1..N | `Arming.allow_hw`; refuses on carrier link error **even with `prescan_force`**; refuses if PWRON was sent but INITIALIZE failed; **does not power on again if `prepare` already initialised** |
| Fine scan (reverse order, as frames are confirmed) | `fine_worker(&cfg, &sh, emit)` (feature `export`) | part of `scan` | FINESCAN 0x3110 per confirmed frame | `Arming.allow_hw` |
| Confirm / adjust frame | `scanflow::confirm`, `mark_adjusting`, `confirm_all` (pipeline `Shared`) | – | nothing | – |
| Cancel roll | `ScannerController::stop(&sh)` (= `scanflow::request_cancel`) | Ctrl+C is not wired; the power switch stops motion | nothing; stops between frames | – |
| Eject | `eject()` | – | FILMEJECT 0x3119 [ESTIMATE payload, never tried on hardware] | `Arming.allow_hw`, phase `Initialized`, no link error |
| Disconnect | `disconnect()` (drops the link) | process exit | nothing | – |

`ConnectReport { steps: Vec<StepResult>, stage, ready /* S6 OK */, needs_reconnect /* S5c PARTIAL */ }`
`PrepareReport { steps, initialized /* S7b OK */, readiness: Option<Readiness>, ready_for_prescan }` with `step(id)`.

### Step ids (same as the CLI summary)
S3 passive listen · S4 route notify · S5 stage · S5b loader info · S5c start application · S6 POFFCHK/RUNNINGLOG · S7a PWRON · **S7a2 carrier power-on** · S7b INITIALIZE · S7c readiness · S7w watch · S8 single-frame prescan (only `probe --prescan`).
`StepResult { id, title, confidence, outcome: OK|PARTIAL|FAILED|SKIPPED, detail }`; the desktop maps it to `StepResultDto`.

### Readiness (`scanflow::Readiness`)
- `carrier: Option<CarrierStatus>`: `kind()` 1 = 135 AFC, 2 = MFC, 0 = none; `not_initialised()`, `comm_error()`, `version_known()`, `ready()` [CODE, §3.12].
- `carrier_link_error`: 0xb129 message **0x14b4** from CyMain or the link-error bits in the carrier block [CODE + DATA 0.2.5].
- `ready_for_prescan()` = no link error and (film indication or carrier `ready()`).

## 2. Safety gates (all enforced in the core)
1. **Read-only by default.** `safety::Policy` classifies every outgoing EC; unknown ECs count as hardware. Connect never arms hardware. [CODE policy table]
2. **allow-hw equivalence.** Desktop "Allow hardware commands" → `Arming.allow_hw` and `policy.allow_hw` for the duration of `prepare` / roll, then back to false. Mock counts as armed (as before 0.2.7).
3. **Never POFFCHK after PWRON.** POFFCHK is only sent by S6. `connect` and `probe` refuse on a session whose phase is `Powered`/`Initialized`. Disconnect only closes USB.
4. **Carrier link error** blocks 0x3493/0x3440 (S7a2 FAILED), the prescan (probe S8, roll, even forced) and eject.
5. **0x1077** only when armed and the stage is LOADER.
6. **No carrier firmware update:** 0x3493 carries an all-zero version table; a 0x3125 download request is logged, not answered [CODE §3.12].

## 3. Desktop bridge changes in 0.2.7 (for the UI agent)
All mechanical; no frontend change is required for the existing buttons.
- `bridge.rs`: `pub type Dev` is now `ScannerController<Box<dyn Transport + Send>>` (was `Scanner<…>`).
  - `spawn_connect` calls `ScannerController::connect` instead of `handshake::run`. It keeps the steps of both runs and applies `confirm_start_app` after the reconnect, as the CLI does. Before, S5c stayed PARTIAL in the desktop handshake list.
  - `spawn_start_roll` sets `arming.allow_hw` and calls `ctl.prescan_roll` / `ctl.fine_worker`. If `prepare_scanner` ran first, the roll does not send PWRON / 0x3493 / INITIALIZE again.
  - `spawn_watch` calls `ctl.watch`.
  - **New** `spawn_prepare(app, watch_ms)`.
- `commands.rs`:
  - **New command `prepare_scanner(watch_ms: Option<u32>)`**. Default 60000, clamped to 0..600000. It runs power on + carrier power-on + INITIALIZE + readiness, then a read-only watch, and appends S7a/S7a2/S7b/S7c/S7w to `handshake_steps`. The watch lines go to `watch_lines`.
  - `watch_scanner`: the upper clamp went from 30 s to 600 s, so `watch_scanner(60000)` works.
- `lib.rs`: `prepare_scanner` registered in `generate_handler!`.

### Suggested UI wiring (frontend, owned by the UI agent)
- A button "Power on + carrier init (+ watch 60 s)" → `invoke("prepare_scanner", { watchMs: 60000 })`. Enable it when `connected && !busy`, and only after "Allow hardware commands" is armed.
- "Read-Only Watch" → `invoke("watch_scanner", { durationMs: 60000 })` for the 60 s diagnostic.
- The desktop equivalent of the CLI test `probe --start-app --listen 5`, then `probe --listen 5 --allow-hw --watch 60`:
  1. Arm "Start scanner application on Connect", then Connect.
  2. Arm "Allow hardware commands".
  3. `prepare_scanner({watchMs: 60000})`.
- Note: `prepare_scanner` and the watch require `connected` (S6 OK). After `prepare_scanner`, "Start roll" continues from the initialised scanner.

## 4. Capture logs
- The desktop writes `sp500-desktop-<UTC>Z.log` in `sp500-logs\` next to the desktop executable, in the same format as the CLI (`sp500-probe-<UTC>Z.log` / `sp500-scan-…`). The header line names the crate version. Decode offline with `sp500-probe decode <log>` [DATA format].
- Controller actions add `NOTE CONTROLLER …` lines.
- Uploaded unit files (`upload-*.bin`) are unit-specific: never commit or publish them.

## 5. "Pending Hardware Setting Panels" — wire status
| Panel | Status | Notes |
|---|---|---|
| 1. Light source & LED currents | **No host command known** | The scan LED is switched by INITIALIZE inside the firmware (LED_STATE 0xb38b to sk0) [CODE]. LED currents are per-unit factory values in the unit data [DATA]. There is no host LED-current command on the normal path; maintenance uses MNT ECs [ESTIMATE]. "Warm-up status" has no known indication. |
| 2. ScannerCorrect calibration (0x311a) | **EC known, parameters UNKNOWN** | SCANNERCORRECT 0x311a, 8 bytes `u16 src, dst, a, b`; the meaning of a/b is UNKNOWN [CODE layout]. Never sent by this project. It would be a hardware command (allow_hw). |
| 3. Carrier gate & frame crop | **Partly known** | Carrier type comes from the carrier block (§3.12) [CODE]. 135 AFC feed lengths = 0x3440 (full/half, 3810/1940) [CODE + DATA]. Mask / registration / advance-nudge commands: UNKNOWN. |
| 4. IR dust removal & honeycomb | **Host-side only** | The image block has 4 planes (IR + 3) in the packed 10-bit format; honeycomb ("chidori") interpolation is done on the PC by SCcore.dll [CODE]. No scanner command is involved [ESTIMATE]. |
| 5. Film channels & base density | **Indication known, layout partly** | 0xb114 FIRST_BASEDENSITY, 0x2c bytes, u32×10 @4, is the roll base density [ESTIMATE meaning]. Film-channel selection on the wire: UNKNOWN. spektrafilm presets are host-side. |

## 6. 0.2.9: after the first successful carrier power-on (hardware, 0.2.8 run)

- **S7a2 outcome:** OK when the carrier answered the power-on, even though the 0x7493 block still shows "type 0 / not initialised". That reply is masked until the carrier finishes initialising, which happens during INITIALIZE [CODE + DATA, PROTOCOL §3.14]. PARTIAL now means the reply was missing, all zero, or showed a link error. The UI should show carrier readiness from **S7c** (`PrepareReport::readiness`), not from the S7a2 detail.
- `CarrierStatus::answered_before_carrier_init()` is new. `ready()` is unchanged.
- The bridge's carrier snapshot takes the latest block in `state_history`. The masked 0x7493 comes before the 0xb105 blocks sent during INITIALIZE, so after `prepare` the snapshot shows the identified carrier. No bridge change was needed.
- UPLOAD log summaries no longer report carrier data files (`CyA…Aj.dat`, `CyA…Err.dat`) as ID-file "MISMATCH".
- Prescan: `prescan_roll` / `scan --allow-hw --prescan` is allowed once S7c reports the carrier ready. Film must be loaded for a meaningful prescan [ESTIMATE].

## 7. 0.2.10: per-roll flow in the Fujifilm order

Order: **prepare -> configure -> INSERT FILM (green light) -> intake prescan of the whole roll
(automatic once the film is detected) -> reverse-order adjust + pipelined fine scans -> eject.**

New `ScannerController` API (all hardware steps still need `allow_hw`; POFFCHK is never sent after PWRON):

| Method | Sends | Notes |
|---|---|---|
| `prepare(&o, on_step)` | PWRON, 0x3493, 0x3440, INITIALIZE | unchanged. Run with NO film in the carrier. |
| `configure(&cfg) -> ConfigureReport` | nothing | Records export / scan settings (host-side). Checks whether film is already reported; sets `film_before_insert`. Requires `Phase::Initialized`. |
| `await_film_insert(timeout_ms, prompt) -> FilmInsertReport` | nothing | Calls `prompt("INSERT FILM NOW ...")` once, then waits read-only for 0xb11e / 0xb11f or film bits in the b105 carrier block. Refused if film was reported before the prompt, on a carrier link error, or if not configured. Timeout -> error, nothing prescanned. |
| `intake_prescan(&cfg, &sh, emit)` | 0x3112 (frame 1), 0x310c (frames 2..N) | Refused unless film was detected in the insert slot (`RollStage::FilmIn`). Prescans forward 1..N and emits `Prescan { frame }` in order. |
| `fine_worker(&cfg, &sh, emit)` | 0x3110 per frame | unchanged: N..1, waits for each frame to be confirmed (`confirm`), runs while the operator adjusts the next frame. |
| `eject()` | 0x3119 | unchanged. |
| `film_present_now()` | nothing | Current film report, if any. |
| `roll_stage` | - | `Idle / Configured / WaitingForFilm / FilmIn / IntakePrescanned`. |

The legacy `prescan_roll` (used by `sp500-probe scan`) is unchanged.

CLI: `sp500-probe roll --allow-hw [--start-app] [--frames N] [--insert-timeout SEC] [--warmup SEC] [--eject] ...`
runs the whole order. It prints `>>> INSERT FILM NOW ... <<<` and waits up to `--insert-timeout`
(default 180 s). `--mock` simulates an operator who inserts the film 1.5 s after the prompt.

Desktop bridge: `start_roll` now runs this order itself. If the scanner is not initialised it runs
`prepare` (NO film), then `configure`, then shows "INSERT FILM NOW ..." in the status (status kind
`warn`) and waits up to 180 s (20 s on the mock) for the film; the intake prescan starts by itself
when the film is detected. If `prepare_scanner` already initialised the scanner, `start_roll` skips
prepare. After the intake prescan the existing reverse-order adjust / confirm / fine-scan pipeline is
unchanged. No new Tauri command and no frontend change; the UI agent may later add a dedicated
"INSERT FILM" banner from the status text. The desktop mock inserts film 1.5 s after the prompt.
A film loaded before the prompt ends the roll with an error telling the operator to remove it and
power-cycle.

## 8. 0.2.11: carrier power-on after a 0x14b4 during PWRON

`prepare` (and `probe --allow-hw`) now sends the carrier power-on 0x3493 / 0x3440 after PWRON OK even
when the scanner reported the carrier link error 0x14b4 during PWRON. Before, S7a2 was FAILED and
0x3493 was skipped (0.2.9 and 0.2.10 hardware runs). S7a2 is FAILED only if 0x3493 gets no usable
reply. If S7c still sees the link error, `roll` / desktop `start_roll` stop before configure, as
before. No API change.

## 9. 0.2.12: no POFFCHK at S6; operator confirmation while waiting for film

- **S6** no longer sends POFFCHK 0x3103, because it powers off a scanner that is already powered (PROTOCOL 3.17). S6 now reports
  `("S6", Skipped)` for POFFCHK and then the RUNNINGLOG result. `connect` is ready when RUNNINGLOG answers.
- **Waiting for film** (`await_film_insert`) is still read-only. It also ends when the operator confirms the film is in:
  - CLI: press Enter while waiting.
  - Desktop: call the new Tauri command `confirm_film_loaded`. It returns `true` if a film wait was in progress. The frontend does not call it yet.
  - Core: `ScannerController::film_confirm_handle() -> Arc<FilmConfirm>`, then `FilmConfirm::confirm()`.
- `await_film_insert_with(timeout_ms, prompt, force_on_timeout)`: with `force_on_timeout = true`, a timeout counts as film in. CLI: `--force-prescan-on-timeout`.
- A timeout message now says that automatic eject is not done, because FILMEJECT 0x3119 has never been tried on hardware.

## 10. 0.2.13: FRAME_EXECUTION 0x311b before the intake prescan

- The intake prescan (`intake_prescan`, `prescan_roll`, probe `--prescan` S8) now sends **FRAME_EXECUTION 0x311b** first and waits up to
  180 s for 0x711b. If 0x711b has a non-zero status, the prescan is not started and the error is `Device(status)`.
- Why: in the 0.2.12 run, FIRST_PRESCAN 0x3112 was refused (status 1) because the firmware only handles prescans after 0x311b
  (PROTOCOL 3.18).
- No API, CLI or desktop change. No bridge changes in 0.2.13. Hardware moves stay behind `allow_hw`. Eject stays opt-in (`--eject`).

## 11. 0.2.13: whole-roll prescan and calibration reporting

- No bridge change is required. The prescan now runs until the scanner reports the end of the roll; `Event::Prescan`
  arrives once per frame found (numbered 1..N) and `Event::PrescanDone { frames }` carries the number of frames found,
  which may differ from the configured frame count. The desktop already creates frame slots from `Event::Prescan`.
- A scanner calibration request is reported as `Event::Warn` text starting with "The scanner reports that a calibration
  (white adjustment) is needed". Nothing is sent for it. `sp500-probe calibrate --allow-hw` runs it with the film out.

## 12. 0.2.14: prescan refusal diagnostics

- No bridge change. The commands sent to the scanner are unchanged from 0.2.13.
- If the intake prescan is refused (reply status != 0, no frame), the error text now includes the refusal class
  ("no 0xb129 followed" = explicit firmware refusal, "0xb129 followed" = request not handled), whether the firmware
  carrier refusal condition is TRUE, and the gmb root state and carrier block. The log has `DIAG ...` lines after
  0x711b, before the prescan and after a refusal.

## 13. 0.2.15: prescan refusal diagnostics and opt-in intake experiment

- No bridge change. `QuickScanConfig` has a new field `exp_intake_first_prescan` (default false); the desktop
  bridge keeps the default.
- The CLI accepts `--exp-intake 3112` (opt-in): after 0x311b the intake sends 0xb138 and FIRST_PRESCAN 0x3112
  (+4 = 1) instead of 0x310c.
- After a refused prescan the error text also lists the messages that followed (3 s listen) and the root state of
  any new 0xb105. The DIAG "block+9 high nibble" value is corrected.

## 14. 0.2.16: Fujifilm S2 scanning sequence and real prescan image decoding

- No bridge change is required. `QuickScanConfig` adds `rtscan_intake` (default `true`) and `s2_mode_init` (default `true`);
  the desktop bridge inherits both defaults automatically.
- `prepare` / `intake_prescan` now execute the verified Fujifilm S2 sequence from `docs/VMWARE_LOG_TRACE_DECODED.md`:
  `WRT_MODE 0x3130` (mode 0 before INITIALIZE, mode 1 before scan), `0xb38a` after INITIALIZE, and
  `RTSCAN_EXECUTION 0x3107` -> `FRAME_EXECUTION 0x311b` (+ `GET_RTSCAN 0x3109` DTM drain) -> `FRAME_DECISION 0x311d` ->
  `RTSCAN_COMPLETION 0x310a` -> `PRESCAN_EXECUTION 0x310c` (verified 64-byte S2 payload: `241 x 384`, `mode_bits = 0x0f`).
- DTM reads now use `flag = 2` (matching S2) and real hardware `555,264`-byte prescan blocks (`241 x 384` interleaved
  16-bit LE 10-bit RGB) decode directly into `Frame10` thumbnails for both the CLI and desktop UI.
- `sp500-probe roll` adds `--prescan-only` (saves decoded prescan thumbnails to `--out` and stops cleanly before fine scans),
  `--no-rtscan`, and `--no-s2-mode`.

## 15. 0.2.17: complete Fine Scan (`0x3110`/`0x7110`), AF (`0x3106`), `SCcore` honeycomb decode, and single Eject (`0x3119`)

- No bridge change is required. `QuickScanConfig` adds `af_before_finescan` (default `true`); the desktop bridge inherits it.
- `payload::finescan::s2_135(frame, mode)` sends the verified 100-byte `0x3110 FINESCAN_EXECUTION` payload for 135 full-frame
  (ROI `148, 118, 1752 x 1300`, `magni = 58`, modes 0..3 = `1/2/4/8` shots).
- `prescan::FineScanReply` decodes `0x7110` (76 B) including Area A (Rectify, `+0x10`) and Area B (Image, `+0x2c`).
  `Scanner::fetch_finescan` pulls and releases all `nblocks` of Area B plus Area A via DTM (`flag = 2`) so the scanner's
  CMM pool never leaks across frames.
- `packed::chidori_1plane` / `packed::unpack_finescan_shot0` decode 4-plane (`[IR, B, G, R]`) 3x10-bit fine-scan shots into
  `(ccd_w - 1) x (2*ccd_h - 1)` `Frame10` images (`1751 x 2599` for single-shot mode 0).
- `ScannerController::fine_worker` runs `0x3106 AF_EXECUTION` once before reverse fine scans `N..1` (skip with `--no-af`),
  writes `.bin` raw shot dumps alongside decoded outputs when `--raw` is set, and `sp500-probe roll` no longer sends a
  duplicate `0x3119 FILMEJECT` after `fine_worker` already ejected.

## 16. 0.2.18: USB Bulk-IN ZLP fix for 512-aligned fine-scan blocks & multi-roll session reuse

- `session::LchLink::read_one` skips a leading 0-byte USB 2.0 Bulk-IN ZLP on `Pipe::DataIn` left behind by a preceding
  512-byte-aligned transfer (such as `12,147,200`-byte fine-scan shots), fixing the `Error::Short` abort on Area A (Rectify).
- `ScannerController::film_present_now` now tracks `state_history` chronologically so post-eject `0xb105` film-out clears a
  previous roll's `0xb11e`; `ScannerController::await_film_removed` and `sp500-probe roll --loop` allow continuous multi-roll
  scanning on one open session without re-running `PWRON` / `INITIALIZE`.

## 17. 0.2.19: live carrier hot-seat recovery (`0x14b4`) without power-cycling

- Added `ScannerController::await_carrier_ready(timeout_ms, s2_mode_init, prompt)`: when `prepare()` ends with a carrier
  link error (`0x14b4`), keeps the USB link open and services the carrier's `0x3128 UPLOAD` files (`CyA...Aj.dat` /
  `CyA...Err.dat`) when the operator removes and re-seats the carrier, waits for `0xb105` ready, and then sends `0xb38a`.
- `sp500-probe roll` now waits in `await_carrier_ready` on `0x14b4` instead of exiting immediately.
