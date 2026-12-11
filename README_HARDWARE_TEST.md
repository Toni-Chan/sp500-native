# SP500 prototype: hardware test instructions (Windows 10/11 x64)

This is a **prototype**. It has only been tested against the built-in simulator. The goal of the
first hardware run is to **collect capture logs**, not to scan film. Defaults are read-only:
nothing that moves the carrier or switches the lamp is sent unless you add `--allow-hw`.

Package contents: `sp500-probe.exe` (command line), `sp500-gui.exe` (Quick scan window), this file,
`docs/`. No Fujifilm software or data files are included or needed.

## 0. Before you start

- Use a Windows 10/11 x64 PC. Do **not** do this on the XP Frontier PC. That one keeps its original driver.
- Connect the SP500 **directly** to a USB 2.0 or 3.x port (no hub, short cable). The scanner must run at High-Speed (480 Mbit/s); the probe refuses Full-Speed.
- Power the SP500 on and wait until it has finished its own start-up (fans and lamp self-test).
- Do not load film for steps 1–3.

## 1. Bind WinUSB to the scanner (Zadig)

1. Download Zadig from https://zadig.akeo.ie (a single exe, no installation).
2. Run it. Menu **Options → List All Devices**.
3. In the drop-down, pick the device whose USB ID is **04CB 6121**. It has no name strings, so it may appear as "Unknown Device" or similar. **Check that the USB ID boxes show `04CB` `6121`** before continuing.
4. In the target-driver box, choose **WinUSB**, then click **Install Driver** (or **Replace Driver**). Wait for "successful".
5. Check: Device Manager → *Universal Serial Bus devices* now lists it, using WinUSB.

### How to revert (remove WinUSB again)

- Device Manager → find the device (View → *Devices by connection* helps) → right-click → **Uninstall device** → tick **"Attempt to remove the driver for this device"** (or **"Delete the driver software…"**) → Uninstall. Unplug and replug the scanner.
- Windows 10/11 has no driver for this device (the original LukeUsbDrv.sys is a 32-bit XP driver), so after reverting it appears as an unknown device. That is the original state on this PC.
- Optional clean-up: `pnputil /enum-drivers` in an admin prompt lists the `oemNN.inf` Zadig created (provider "libwdi"). `pnputil /delete-driver oemNN.inf /uninstall` removes it.
- Your XP Frontier PC is not affected by any of this.

## 2. Step 1: list (opens nothing)

Open a command prompt in the unzipped folder:

```
sp500-probe.exe list
```

Look for the line marked `*SP500*` with `04cb:6121` and `speed High`. If it says `Full`, change port or cable. If it is missing, check Zadig step 4.

## 3. Step 2: info (opens the device, sends nothing)

```
sp500-probe.exe info
```

This prints the endpoint list (expect 0x01, 0x82, 0x03, 0x84 bulk with max packet 512, and 0x85 interrupt) and writes the raw descriptors to the log.

## 4. Step 3: read-only probe (the important one)

First run the link-up logger. It announces the host object, asks the scanner for its object list (routing only) and records what the scanner says:

```
sp500-probe.exe linkup --listen 30
```

Then the probe:

```
sp500-probe.exe probe --listen 10
```

| Step | What is sent | Moves hardware? |
|---|---|---|
| S0–S2 | nothing (open, claim, start readers on EP 0x84 and 0x85) | no |
| S3 | nothing: listens for anything the scanner sends by itself | no |
| S4 | route notify 0x9021 {0x3101}; answers scanner route requests for 0x3101 | no (routing table only) |
| S5 | route resolves 0x9020 {ffff} (announce all), {3030}, {3201}; reports the firmware stage: APPLICATION, LOADER or UNKNOWN | no (routing only) |
| S5b | loader version query 0x1090 to 0x3030 (reads version strings); a reply also proves LOADER | no |
| S5c | **only with `--start-app`**: 0x1077 to 0x3031 = start the application firmware, then reconnect | not expected (UNKNOWN) |
| S6 | POFFCHK 0x3103, RUNNINGLOG 0x3104 to gmb_main 0x3201; skipped in LOADER stage | no [ESTIMATE: believed safe] |
| S7 | skipped unless `--allow-hw` | — |

**First run result (0.2.0):** the scanner was in its LOADER stage (gmb_main 0x3201 not running), so S6
could not be delivered. **0.2.1 runs:** the scanner did not announce its objects again (it does so only on
the first connection after power-on), so 0.2.1 could not tell the stage. 0.2.2 asks actively instead. If S5 says LOADER again, start the application the same way the Fuji software does:

```
sp500-probe.exe probe --start-app --listen 5
```

If S5 says **UNKNOWN**, nothing answered: power-cycle the scanner (switch it off and on) and run
`probe` again; it then announces its objects on the first connection.

Expect the scanner to drop off USB for a few seconds after S5c; the probe waits up to 60 s and reconnects
by itself (Windows may play the disconnect/connect sounds). After that S5 should say APPLICATION and S6
should be OK. Stay at the machine for this run.

Any capture log can be analysed offline: `sp500-probe.exe decode sp500-logs\<file>.log`.

## 5. Step 4 (only after step 3 shows S6 OK): power on and initialize

This **moves the carrier and switches the lamp/LED on**. Stay at the machine, make sure the carrier is
attached and latched and that **no film is loaded**, and keep hands clear of the carrier.

```
sp500-probe.exe probe --listen 5 --allow-hw
```

- `--allow-hw` never starts the application firmware. If the scanner is still in its LOADER stage, S5c,
  S6 and S7 are skipped; run `probe --start-app --listen 5` first, then repeat the command above.
- `--dry-run` together with `--allow-hw` logs what would be sent and sends nothing.
- S7 sends only **PWRON 0x3101** (`31 01 32 01`) and then **INITIALIZE 0x3102** (36 bytes: `31 01 32 01`
  + zeros). No prescan, no film transport.
- Expected: PWRON powers the carrier and scan engine (status LED may change, fans may start);
  INITIALIZE switches the scan LED on and initialises the carrier (probably a homing move) [ESTIMATE].
  Each reply is decoded (`status 0 = OK`). Allow up to 60 s per reply.
- **0.2.4: the scanner asks the host to fetch a file during INITIALIZE** (0x3128 UPLOAD of `Luke_U_idfile.bin`,
  7112 bytes, about 15-25 s after INITIALIZE starts). The probe now fetches it over the data channel, saves it as
  `sp500-logs\upload-Luke_U_idfile.bin`, writes a hex dump and summary into the capture log and acknowledges it (0x7128).
  The file is **unit-specific data**: keep it, send it back only if you are comfortable, never publish or commit it.
  S7b now reports **FAILED** whenever INITIALIZE returns a non-zero status (0.2.3 showed `OK` for status 1 by mistake).
  If S7b still fails, send the whole `sp500-logs` folder: the data channel transfer has never been seen on hardware.
  Power-cycle the scanner first (it restarts INITIALIZE from a clean state); after the 0.2.3 run it stayed in its
  "powered, not initialised" state.
- Note: the S6 POFFCHK reply with status 1 seen on the 0.2.2 run is the firmware's "request not handled
  in this state" answer (the application was freshly started, before PWRON). It is not a power-state
  value and does not change this plan.
- Abort: Ctrl+C stops the probe; the scanner power switch stops any motion. Do not use POFFCHK to abort.

- **0.2.4 result:** S7a and S7b were OK on hardware. The upload took about 8 ms, and INITIALIZE answered status 0 straight after the acknowledgement.
- 0.2.5 adds **S7c**, a read-only watch after INITIALIZE. It listens 8 s, then waits up to 30 s for the carrier/film to report, and prints every state / film / message indication. Nothing is sent.

### Decode the uploaded ID file (offline, nothing is sent)

```
sp500-probe.exe idfile sp500-logs\upload-Luke_U_idfile.bin
sp500-probe.exe idfile sp500-logs\upload-Luke_U_idfile.bin --compare sp500-logs\upload-Luke_U_idfile.bin.1
```

- The first command prints serial, dates, LED drive codes, error log, defect-map summary, both factory colour profiles, counters and voltages (layout: `docs/UNIT_IDFILE.md`).
- The second shows what changed between two runs. Each run saves a new numbered copy.

## 5b. Step 5 (only after S7b OK): S8 prescan of ONE frame

This moves **film**. Only try it after step 4 passed on the same power cycle.

**Preconditions:**
1. Power-cycle the scanner, then run step 3 (`probe --start-app --listen 5`) once.
2. The **135 auto film carrier (NC100AY)** is attached and latched. The manual holders are not supported yet.
3. Take a short, expendable **colour-negative strip** (2–6 frames, not your best roll). Insert it the way the SP500 manual shows, until the carrier takes it. If the carrier only accepts film once it is initialised, insert it during the "waiting for carrier/film" phase of S7c.
4. Stay at the machine, hands clear. **Abort:** Ctrl+C stops the probe. If the carrier keeps moving, use the scanner's power switch. The carrier's eject button returns the film.

**Command:**

```
sp500-probe.exe probe --listen 5 --allow-hw --prescan
```

What it does:
- PWRON, then INITIALIZE (the ID-file upload is serviced).
- S7c watches for a **carrier status or film indication**.
- **Only if one was seen**, S8 sends FIRST_PRESCAN 0x3112 for frame 1 and waits up to 120 s for the completion (0xb115).
- It then reads the image block named in that message over the data channel and saves it as `sp500-logs\upload-prescan_F01_tag<…>.bin`.
- Nothing else: no further frames, no eject.

If S7c saw nothing, S8 is **SKIPPED** with the reason. Do not force it on the first try; send the log. `--prescan-force` exists for a later, deliberate test. `--film-wait <s>` and `--settle <s>` change the waits.

What you should see [ESTIMATE]:
- The carrier may pull the strip in during S7c.
- During S8 the film advances to frame 1, the LEDs flash and the fans run for roughly 5–20 s.
- If the scanner rejects the (still zero-filled) prescan parameters, S8 reports FAILED with "status 1" and nothing moves. That is harmless and still useful.
- If no completion comes within 120 s, the probe sends FIRST_PRESCAN_CANCEL (0x3113) itself.
- Afterwards press the carrier's eject button to get the film back.

Optional: `--init-from-idfile sp500-logs\upload-Luke_U_idfile.bin` makes INITIALIZE send this unit's counters and setup date back, the way the Fujifilm software does. The default is all zeros, as in 0.2.4. Use the file of **this** scanner only.

## 6. GUI (optional)

`sp500-gui.exe`: choose **Simulated** to try the workflow without hardware, or **SP500 via WinUSB** →
**Connect** (runs the same read-only probe; tick **Start scanner application on Connect** if the scanner
is in its loader stage, which does the same as `probe --start-app` including the reconnect). Scanning on real hardware also needs the
**Allow hardware commands** tick box. Like `probe --prescan`, **Prescan roll** first waits for the carrier/film to
report and refuses otherwise (tick box **Prescan even if no carrier/film is reported** overrides). Try the single-frame
probe S8 (step 5) before the GUI on hardware. If the window does not open, the PC lacks OpenGL 2 (update the
graphics driver); the probe still works.

Quick scan follows the real per-roll order:
1. **Prescan roll**: the whole roll is prescanned forward, thumbnails appear as they arrive.
2. **Adjust**: frames are listed last to first. Pick a frame, set the legacy **C / M / Y / D** corrections (integers −10..+10, slider or − / + buttons;
   legacy keypad: 4/7 = C +/−, 5/8 = M +/−, 6/9 = Y +/−, 3/1 = D +/−, 2 = D 0), press **Enter** to confirm and move on
   (Left/Right arrows move between frames; **Accept all remaining as-is** confirms the rest). Each confirmed frame is queued immediately.
3. **Fine scan** runs at the same time in **reverse order** (last frame first) and writes each file
   (`<roll>_<date>_F<NN>.<ext>` plus `.json` with the adjustments) to the output folder when done. If the
   next frame is not confirmed yet the scanner waits ("waiting for frame N").

Command line: `sp500-probe.exe scan --allow-hw --out <folder>` does the same with all frames accepted as-is
(prescan 1..N, then fine scan N..1). `--prescan-kind first-then-normal|normal|fast` picks which prescan request
(0x3112 / 0x310c) is used; which one the real roll needs is unknown, so if one fails try another.
Frame numbers on the wire are assumed 1-based (unverified). Details and evidence: `docs/SCAN_FLOW.md`.

## 7. Logs: where they are and what to send back

- Every run writes `sp500-logs\sp500-<command>-<UTC time>Z.log` **next to the exe**. Every USB transfer is in it as hex, with a decoded line under each message. Use `--log-dir <folder>` to change the location.
- The GUI writes `sp500-logs\sp500-gui-…Z.log` in the same place.
- Bulk image blocks are logged as the first 1 KiB only. Set `SP500_FULL_HEX=1` to log everything (large).

**Please send back:**
1. All files in `sp500-logs\` (the `upload-Luke_U_idfile*.bin` files hold your scanner's calibration and are optional to send; `upload-prescan_*.bin` are image blocks, please send).
2. The console output of each command (copy and paste, or `sp500-probe.exe probe --listen 10 > probe_console.txt 2>&1`).
3. What you saw or heard (fans, lamp, carrier motion, front-panel messages) and at which step.
4. Windows version, and whether the port was USB 2 or 3.

Most useful for the next step: a USB capture of the **XP software** doing PWRON → INITIALIZE → one
prescan → one fine scan (USBPcap/Wireshark on the XP machine, or a hardware analyser). It provides
the real payloads, which this tool can replay via `--payload-file`.

## Troubleshooting

| Message | Meaning |
|---|---|
| `not found (0 matching device(s))` | not connected or powered, or WinUSB not bound (step 1) |
| `open failed` | another driver owns it. Re-run Zadig |
| `link speed is Full` | use another port or cable, no hub |
| S4 `FAILED ... no lch ack` | the framing is not accepted. The log is exactly what we need |
| S5 `LOADER stage` | application firmware not started yet; use `probe --start-app` |
| `NN_SEND_ERROR ... reason 1` | the scanner had no route to the target object (it is not running) |
| `scanner asks route for 1021` | the scanner looks for the PC clock master; harmless, not answered |
| S5c `USB link dropped` then no reconnect | unplug/replug USB, run `probe` again (without --start-app) and send the logs |
| S6 `Timeout` | link works but the scanner ignores the request. The log tells us why |
