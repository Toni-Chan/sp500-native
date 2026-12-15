# Fujifilm Frontier SP500 (`04CB:6121`) — Complete Chronological USB Trace Decode (`vmware.log`)

> **Purpose:** Zero-omission, chronologically ordered programming reference decoded from a full VMware Workstation USBIO capture (`vmware.log`, 221,859 lines, 33.6 MB) of the original Fujifilm **S2 Software** communicating with a real **SP500** scanner (codename **Luke**) scanning a 6-frame 135 film strip (6 strip prescan chunks + 6 snapshot prescans + 6 fine scans).
>
> **Completeness guarantee:** Every single USB transfer on `ehci:0` in `vmware.log` is accounted for below — **28** `EP0` control transfers, **199** non-ACK frames on `EP 0x03`/`0x84`, **199** matching 8-byte transport ACKs (`typ=03`), **2** `status=4` disconnect/abort URBs during the loader→app reboot, **217** `EP 0x82` bulk-data URBs (13 complete objects), plus the single VMware `<<< file Throttled >>>` gap (`L221324`) and its unthrottled fine-scan tail (`L221325–L221516`). Only large binary data bodies are truncated, with full file-header dissections included.

## 1. Key Findings for `sp500-native` (Directly Resolving Open `PROTOCOL.md` Questions)

1. **Why `0.2.14` got `0x710c status 1` (Missing `0x3107` / `0x311d` / `0x310a` & Non-Zero `0x310c` Payload):**
   - In `PROTOCOL.md` §3.20, `0.2.14` sent `0x311b` (`FRAME_EXECUTION`) and immediately followed with an all-zero `0x310c` (`PRESCAN_EXECUTION`), which was refused with `status=1`.
   - The real Fujifilm S2 software does **not** jump straight from `0x311b` to `0x310c`. Its exact working sequence once film is inserted (`cy=[12 01 10 14 32 10]`) is:
     1. `0x3107` `RTSCAN_EXECUTION` (`121×181` 8-bit strip preview) → `0x7107` (`status=0`)
     2. `0x3109` `GET_RTSCAN` → `0x7109` (`status=1`, not ready yet)
     3. `0x311b` `FRAME_EXECUTION` → carrier advances `3210 → 5210`, `gmb_root: 1 → 2` (while polling `0x3109` 5× to pull 5 strip chunks) → `0x711b` (`status=0`)
     4. One final `0x3109` `GET_RTSCAN` (6th strip chunk)
     5. **`0x311d` `FRAME_DECISION`** → carrier advances **`5210 → 7210`** AND carrier byte `+0x0b` changes **`0x14 → 0x18`** → `0x711d` (`status=0`, `pos=0x4d`)
     6. **`0x310a` `RTSCAN_COMPLETION`** → `0x710a` (`status=0`, clears `Gsgb_FlgRealTimeScan`)
     7. **`0x310c` `PRESCAN_EXECUTION`** with a **populated 64-byte parameter payload** (including `width=241`, `height=384`, `mode_bits=0x0f`, ROI/exposure words) → **succeeds**, emitting 6× `0xb10e` (`PRESCAN_COMPLETION`) followed by `0x710c` (`status=0`).
2. **Confirmed Intake Prescan EC (`PROTOCOL.md` §3.20 open question):** S2 uses **`0x310c` (`PRESCAN_EXECUTION`)** (normal prescan), **not** `0x3112` (`FIRST_PRESCAN_EXECUTION`), for a 135 film strip.
3. **Confirmed Wire Image Formats (`PROTOCOL.md` §6 H5 resolved):**
   - **`GET_RTSCAN` (`0x7109`) DTM blocks:** Raw **8-bit grayscale**, `121` px wide × `181` lines (`21,901` B = `0x558d` actual + 3 B pad = `21,904` B = `0x5590`). **No file header.**
   - **`PRESCAN_COMPLETION` (`0xb10e`) DTM blocks:** Raw **interleaved 16-bit Little-Endian RGB** holding **10-bit** linear sensor values (`0..1023`; zero values > 1023 across all 1.66M samples), **`241` px wide (cross-film CCD) × `384` lines tall (along-film)** (`241 × 384 × 6 = 555,264` B = `0x87900` exact). **No file header, not 3×10-bit packed, not 4-plane.**
   - **Fine-scan unthrottled tail (`L221325–L221516`):** Also **interleaved 16-bit Little-Endian RGB** holding 10-bit values (`57..306`, zero values > 1023).
4. **`INITIALIZE` (`0x3102`) Payload Decoded:** The 32 parameter bytes in `0x3102` are the host's cached usage counters (`0x4b10, 0x1837, 0x60, 0x2b28, 0`) + calibration date (`2011-09-15`) matching the tail of `Luke_U_idfile.bin` (`+0x1ba4..+0x1bb7`).
5. **Post-Prescan & Fine-Scan Stage:** Immediately after Frame #6's `0xb10e` and `0x710c`, S2 sends **`0x3106` (`AF_EXECUTION`)** with `frame=6`. Across the 92.5 s VMware throttle window (`05:53:30.489–05:55:03.006`), the sequence numbers advance by +7 host EDB commands, +8 scanner EDB messages, and **+30 DTM bulk transfers** (`tx 14 → 44`, final handle `0x01000031`), i.e., **5 bulk transfers per full-res picture**. Teardown sends `0x3119` (`FILMEJECT`), `0xb389`, a second `0x3119`, and `0x3103` (`POFFCHK`).

## 2. Wire Protocol Quick Reference

- **USB Device:** `VID=0x04CB` (Fuji Photo Film), `PID=0x6121` (SP500), USB 2.0 High-Speed (`ehci:0`), Config `1`, Interface `0` (`ff/00/00`).
- **Active Bulk Endpoints:** `EP 0x03` OUT (512 B, host→scanner lch frames & ACKs), `EP 0x84` IN (512 B, scanner→host lch frames, ACKs & inline DTM ≤ 4,608 B), `EP 0x82` IN (512 B, scanner→host bulk DTM stream in 16,384 B URBs).
- **Layer 1 (`lch`, 8-byte BE header on `EP 0x03`/`0x84`):** `[ch: u8][typ: u8][seq: u8][flg: u8][plen: u32 BE]`
  - `ch=0`: EDB IPC messages; `ch=1`: DTM bulk control; `ch=2`: DTM bulk data (`typ=1` inline on `EP 0x84`, `typ=2` 8-byte header announcing `plen` bytes on `EP 0x82`).
  - `typ=3`: 8-byte ACK echoing `[ch, 0x03, seq, 0x00, plen]` on the opposite endpoint (**100% 1:1 ACKed** in this capture: 199 frames ↔ 199 ACKs). Sequence counters are independent per `(direction, channel)` starting at `0x01`.
- **Layer 2 (`EDB`, inside `ch=0 typ=1`, 8-byte BE header):** `[src_oid: u16 BE][dst_oid: u16 BE][ec: u16 BE][mlen: u16 BE][body...]`
  - Request: `ec & 0xc000 == 0x0000` (`0x1xxx`/`0x3xxx`). Reply: `req | 0x4000` (`0x5xxx`/`0x7xxx`). Async indication: `ec | 0x8000` (`0x9xxx`/`0xbxxx`).
- **Layer 3b (`DTM` 4-step pull for any `tag` announced via `0x3128`, `0x7109`, or `0xb10e`):**
  1. `HOST→SCAN` (`ch=1, op=4` `DTM_READ_REQ`, 40 B): `{4, txid, 0, 0x18, tag, size, nblocks, block, 2, 2}`
  2. `SCAN→HOST` (`ch=2`): if `size ≤ 4608` → `typ=1` inline on `EP 0x84`; if `size > 4608` → `typ=2` 8-byte header on `EP 0x84` (ACKed with `02 03 ...`), followed by raw data URBs on `EP 0x82` (16,384 B each + remainder).
  3. `HOST→SCAN` (`ch=1, op=6` `DTM_RELEASE_REQ`, 32 B): `{6, txid, 0, 0x10, tag, nblocks, block, 2}`
  4. `SCAN→HOST` (`ch=1, op=5` `DTM_READ_COMPLETE`, 20 B): `{5, txid, 0, 4, 2}`

## 3. Received Binary Data Files & File-Header Dissections

| # | File / Object | Handle (`tag`) | Size (B) | Delivery | Has File Header? | Decoded Structure |
|---|---|---|---:|---|---|---|
| 1 | `CyA10605006Aj.dat` | `0x01000001` | 388 (`0x184`) | Inline `EP 0x84` (`ch=2 typ=1`) | **Yes (32 B BE)** | Carrier adjustment data (`"Aj"`) |
| 2 | `CyA10605006Err.dat` | `0x01000002` | 2,272 (`0x8e0`) | Inline `EP 0x84` (`ch=2 typ=1`) | **Yes (32 B BE)** | Carrier error counts + BCD timestamp ring log (`"Err"`) |
| 3 | `Luke_U_idfile.bin` | `0x01000003` | 7,112 (`0x1bc8`) | Stream `EP 0x82` (1 URB) | **Structured NVRAM** | Unit ID + dates + 2× embedded `FFPF` color profiles + counters |
| 4–9 | 6× `GET_RTSCAN` strip chunks | `0x01000009`–`0d`, `0f` | 21,904 (`0x5590`) each | Stream `EP 0x82` (2 URBs: `16384+5520`) | **No (raw pixels)** | `121×181` 8-bit mono (`21,901` B) + 3 B pad (`c9 9c cc`) |
| 10–15 | 6× `PRESCAN` snapshots | `0x01000016`–`25` (+3) | 555,264 (`0x87900`) each | Stream `EP 0x82` (34 URBs: `33×16384+14592`) | **No (raw pixels)** | `241×384` interleaved 16-bit LE RGB (10-bit values `0..1023`) |
| 16+ | 6× Fine-scan buffers (throttled) | `...` → `0x01000031` | 30 DTM xfers | Stream `EP 0x82` | **No (raw pixels)** | Unthrottled tail (`L221325–L221516`): 16-bit LE RGB (10-bit `57..306`) |

### 3.1 `CyA10605006Aj.dat` (388 B — Carrier Adjustment File)
Shares a **32-byte big-endian file header** with `CyA10605006Err.dat`:
```
0000: 00 00 01 84  00 20  16 00  41 6a 00 00 00 00 00 00  | size=388(0x184), data_off=0x20, ver=0x1600, tag="Aj"
0010: 00 00 00 06  00 01  aa aa  77 3c  00 00 00 00 00 00  | rev/cnt=6, flags=1, magic=0xAAAA, csum=0x773c, rsvd
0020: 10 60 50 06  10 40 50 53  00 52 00 00  00 2f 00 2c  | carrier_id/config + u16 BE sensor calibration tables...
... (324 bytes of u16 BE sensor threshold/gain/position tables truncated) ...
0174: 20 11 04 04  00 02 00 00  00 00 00 00               | BCD date=2011-04-04, trailer
```

### 3.2 `CyA10605006Err.dat` (2,272 B — Carrier Error History File)
Same **32-byte big-endian header**, followed by an error-code counter table (`+0x20`) and a circular 12-byte BCD-timestamped error log (`+0x430`):
```
0000: 00 00 08 e0  00 20  12 00  45 72 72 00 00 00 00 00  | size=2272(0x8e0), data_off=0x20, ver=0x1200, tag="Err"
0010: 00 00 00 4b  00 01  aa aa  18 32  00 00 00 00 00 00  | entries=75(0x4b), flags=1, magic=0xAAAA, csum=0x1832
0020: 15 f7 00 01  15 29 00 0b  13 88 00 3d  14 b5 00 01  | [err_code:u16 BE, count:u16 BE] e.g. 0x1388 x 61
... (zero-padded error summary table +0x6c..+0x42b) ...
042c: 00 0f 00 10                                         | ring pointers (head=15, next=16)
0430: 20 26 06 06  19 03 43 00  13 88 00 00               | 12-byte log record: BCD 2026-06-06 19:03:43, err=0x1388
... (truncated through 0x08df) ...
```

### 3.3 `Luke_U_idfile.bin` (7,112 B — Scanner Unit NVRAM & `FFPF` Color Profiles)
Raw structured NVRAM image (no ASCII magic at `+0x00`; see also `UNIT_IDFILE.md`):
```
0000: 00 30 4b 03  07 db 06 0e  ff ff ff ff  ff ff ff ff  | unit_id=0x00304b03 (echoed in 0x7101), date=2011-06-14
0010: ff ff ff ff  00 00 02 49  07 db 06 0e  07 db 09 0f  | serial/counter=0x249, dates 2011-06-14 & 2011-09-15
0020: ff ff ff ff  00 43 00 6e  00 87 00 78  00 09 00 0b  | optical/LED calibration words + timestamped log entries
... (NVRAM calibration & lookup tables) ...
1490: 46 46 50 46  01 00 00 00  00 00 00 00  08 00 00 00  | Embedded Profile #1: magic="FFPF" (u32 LE, 8 tags:
      DATA, HUBC, DEVC, MAKE="FUJIFILM", MODL="LUKE", DDEP, HDEP, MATR -> INPUT_1DLUT_1, INPUT_MTX, INPUT_1DLUT_2)
181c: 46 46 50 46  01 00 00 00  00 00 00 00  08 00 00 00  | Embedded Profile #2: magic="FFPF" (same 8-tag directory)
... (truncated) ...
1ba4: 00 00 4b 34  00 00 18 37  00 00 00 60  00 00 2b 29  | Usage counters (compare 0x3102: 4b10, 1837, 60, 2b28)
1bb4: 00 00 00 00  00 66 00 a2  07 db 06 0e  00 00 00 a6  | 2011-06-14 + trailer
1bc4: 07 d5 0b 10                                         | date=2005-11-16
```

## 4. Complete Chronological Trace by Interaction Cycle

Notation: Every `EP 0x03`/`0x84` data frame is numbered sequentially (`#1`–`#199`) with its exact paired 8-byte `typ=03` ACK line & timestamp shown in brackets (`ACK: Lxxxx HH:MM:SS.mmm`). Bulk `EP 0x82` streams are consolidated immediately where they occur on the wire with exact URB counts, chunk sizes, and truncated first/last bytes.


### Cycle 0 — Initial USB Enumeration (`EP0`, Loader Stage) (`05:48:33.131` – `05:49:12.616`)

- **`[EP0 #1]`** `L1630` `05:48:33.131Z` `dev=0` setup=`80 06 00 01 00 00 40 00` — `GetDescriptor(DEVICE)` len=64 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #2]`** `L1637` `05:48:33.427Z` `dev=0` setup=`00 05 01 00 00 00 00 00` — `SetAddress(1)`
- **`[EP0 #3]`** `L1642` `05:48:33.516Z` `dev=1` setup=`80 06 00 01 00 00 12 00` — `GetDescriptor(DEVICE)` len=18 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #4]`** `L1649` `05:48:33.518Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #5]`** `L1655` `05:48:33.519Z` `dev=1` setup=`80 06 00 02 00 00 ff 00` — `GetDescriptor(CONFIG)` len=255 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #6]`** `L1667` `05:48:33.581Z` `dev=1` setup=`80 06 00 01 00 00 12 00` — `GetDescriptor(DEVICE)` len=18 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #7]`** `L1674` `05:48:33.582Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #8]`** `L1680` `05:48:33.583Z` `dev=1` setup=`80 06 00 02 00 00 35 00` — `GetDescriptor(CONFIG)` len=53 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #9]`** `L1689` `05:48:33.585Z` `dev=1` setup=`00 09 01 00 00 00 00 00` — `SetConfiguration(1)`
- **`[EP0 #10]`** `L1740` `05:49:12.616Z` `dev=1` setup=`80 06 00 01 00 00 12 00` — `GetDescriptor(DEVICE)` len=18 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #11]`** `L1747` `05:49:12.616Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #12]`** `L1753` `05:49:12.616Z` `dev=1` setup=`80 06 00 02 00 00 35 00` — `GetDescriptor(CONFIG)` len=53 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #13]`** `L1762` `05:49:12.616Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #14]`** `L1768` `05:49:12.616Z` `dev=1` setup=`80 06 00 02 00 00 35 00` — `GetDescriptor(CONFIG)` len=53 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)

### Cycle 1 — Loader Stage Route Discovery (`0x9021` / `0x9020`) (`05:49:12.647` – `05:49:12.839`)

- **`#1`** `L1777` `05:49:12.647Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x01 plen=32`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=24`) | ACK `L1796` `05:49:12.695Z` (`00 03 01 00 00000020`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x3020, 0x3021, 0x3305, 0x3032, 0x3012, 0x3013, 0x3014, 0x3031, 0x3030, 0x3040, 0x3c01]
  - **Hex (40 B):** `00 01 01 00 00 00 00 20 00 02 30 53 90 21 00 18 30 20 30 21 33 05 30 32 30 12 30 13 30 14 30 31 30 30 30 40 3c 01 00 00`
- **`#2`** `L1782` `05:49:12.648Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x02 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1800` `05:49:12.706Z` (`00 03 02 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 02 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#3`** `L1786` `05:49:12.650Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x06 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1803` `05:49:12.709Z` (`00 03 06 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 06 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#4`** `L1790` `05:49:12.694Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x01 plen=24`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=14`) | ACK `L1794` `05:49:12.694Z` (`00 03 01 00 00000018`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1033, 0x1020, 0x1021, 0x1012, 0x1013, 0x1014]
  - **Hex (32 B):** `00 01 01 00 00 00 00 18 00 02 10 53 90 21 00 0e 10 33 10 20 10 21 10 12 10 13 10 14 00 00 00 00`
- **`#5`** `L1806` `05:49:12.709Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x07 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1824` `05:49:12.746Z` (`00 03 07 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 07 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#6`** `L1809` `05:49:12.709Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x02 plen=28`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=20`) | ACK `L1815` `05:49:12.709Z` (`00 03 02 00 0000001c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x2101, 0x3101, 0x3102, 0x3800, 0x3801, 0x5101, 0x5102, 0x5103, 0x1100]
  - **Hex (36 B):** `00 01 02 00 00 00 00 1c 00 02 10 53 90 21 00 14 21 01 31 01 31 02 38 00 38 01 51 01 51 02 51 03 11 00 00 00`
- **`#7`** `L1818` `05:49:12.746Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x03 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1822` `05:49:12.746Z` (`00 03 03 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 03 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#8`** `L1828` `05:49:12.746Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x08 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1832` `05:49:12.753Z` (`00 03 08 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 08 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#9`** `L1835` `05:49:12.753Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x09 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1839` `05:49:12.760Z` (`00 03 09 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 09 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#10`** `L1842` `05:49:12.760Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0a plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1846` `05:49:12.767Z` (`00 03 0a 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0a 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#11`** `L1849` `05:49:12.767Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0b plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1860` `05:49:12.775Z` (`00 03 0b 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0b 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#12`** `L1853` `05:49:12.772Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x04 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1857` `05:49:12.772Z` (`00 03 04 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 04 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#13`** `L1863` `05:49:12.775Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0c plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1873` `05:49:12.784Z` (`00 03 0c 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0c 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#14`** `L1867` `05:49:12.779Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x05 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1871` `05:49:12.779Z` (`00 03 05 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 05 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#15`** `L1877` `05:49:12.784Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0d plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1887` `05:49:12.802Z` (`00 03 0d 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0d 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#16`** `L1881` `05:49:12.801Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x06 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1885` `05:49:12.801Z` (`00 03 06 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 06 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#17`** `L1891` `05:49:12.804Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0e plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1895` `05:49:12.805Z` (`00 03 0e 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0e 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#18`** `L1898` `05:49:12.805Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0f plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1915` `05:49:12.809Z` (`00 03 0f 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0f 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#19`** `L1901` `05:49:12.805Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x07 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1906` `05:49:12.805Z` (`00 03 07 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 07 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#20`** `L1909` `05:49:12.809Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x08 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1913` `05:49:12.809Z` (`00 03 08 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 08 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#21`** `L1919` `05:49:12.809Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x10 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1923` `05:49:12.812Z` (`00 03 10 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 10 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#22`** `L1926` `05:49:12.812Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x11 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L1930` `05:49:12.814Z` (`00 03 11 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 11 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#23`** `L1933` `05:49:12.816Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x09 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1937` `05:49:12.816Z` (`00 03 09 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 09 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#24`** `L1940` `05:49:12.819Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x0a plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1944` `05:49:12.819Z` (`00 03 0a 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0a 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#25`** `L1947` `05:49:12.823Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x0b plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1951` `05:49:12.823Z` (`00 03 0b 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0b 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#26`** `L1954` `05:49:12.825Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x0c plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1958` `05:49:12.825Z` (`00 03 0c 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0c 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#27`** `L1961` `05:49:12.831Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x0d plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1965` `05:49:12.831Z` (`00 03 0d 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0d 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#28`** `L1968` `05:49:12.836Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x0e plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1972` `05:49:12.836Z` (`00 03 0e 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0e 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#29`** `L1975` `05:49:12.839Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x0f plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L1979` `05:49:12.839Z` (`00 03 0f 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 0f 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`

### Cycle 2 — Loader Stage Clock Sync (`0x1126` / `0x5126`) (`05:49:24.993` – `05:49:25.007`)

- **`#30`** `L1992` `05:49:24.993Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x12 plen=16`) | 0x1126 `CLOCK_REQ_1126` | 0x3021 (fw_clock_cli) → 0x1021 (pc_clock_svc) (`mlen=8`) | ACK `L1995` `05:49:25.001Z` (`00 03 12 00 00000010`)
  - **Decoded:** Request local clock; sub_oid=`0x3021`, flag=`0x3000`
  - **Hex (24 B):** `00 01 12 00 00 00 00 10 30 21 10 21 11 26 00 08 30 21 30 00 00 00 00 00`
- **`#31`** `L1999` `05:49:25.007Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x10 plen=28`) | 0x5126 `CLOCK_RES_5126` | 0x1021 (pc_clock_svc) → 0x3021 (fw_clock_cli) (`mlen=20`) | ACK `L2004` `05:49:25.007Z` (`00 03 10 00 0000001c`)
  - **Decoded:** Clock reply; sub_oid=`0x3021`, flag=`0x3000`, time=`2026-12-14 (Mon) 21:49:29`
  - **Hex (36 B):** `00 01 10 00 00 00 00 1c 10 21 30 21 51 26 00 14 30 21 30 00 00 00 00 00 07 ea 0c 0e 01 00 00 00 15 31 1d 00`

### Cycle 3 — Loader Version Query (`0x1090`), Application Boot (`0x1077`) & USB Reboot (`05:49:31.039` – `05:49:31.800`)

- **`#32`** `L2007` `05:49:31.039Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x11 plen=8`) | 0x1090 `LOADER_VERSION_REQ` | 0x3101 (ScanMain) → 0x3030 (loader_load) (`mlen=0`) | ACK `L2010` `05:49:31.039Z` (`00 03 11 00 00000008`)
  - **Decoded:** Query loader/firmware stage & version strings (empty body)
  - **Hex (16 B):** `00 01 11 00 00 00 00 08 31 01 30 30 10 90 00 00`
- **`#33`** `L2013` `05:49:31.058Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x13 plen=108`) | 0x5090 `LOADER_VERSION_RES` | 0x3030 (loader_load) → 0x3101 (ScanMain) (`mlen=100`) | ACK `L2022` `05:49:31.059Z` (`00 03 13 00 0000006c`)
  - **Decoded:** Stage `mode=0` (LOADER); PPC=`"000000012006/01/20 10:57:02"`, App=`"Luke SST2 2006/01/20 14:46:44"`, H8S=`"H8S060113222335"`
  - **Hex (116 B):** `00 01 13 00 00 00 00 6c 30 30 31 01 50 90 00 64 00 00 00 00 30 30 30 30 30 30 30 31 32 30 30 36 2f 30 31 2f 32 30 20 31 30 3a 35 37 3a 30 32 00 00 00 00 00 4c 75 6b 65 20 53 53 54 32 20 32 30 30 36 2f 30 31 2f 32 30 20 31 34 3a 34 36 3a 34 34 00 00 00 48 38 53 30 36 30 31 31 33 32 32 32 33 33 35 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#34`** `L2026` `05:49:31.066Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x12 plen=8`) | 0x1077 `LOADER_START_APP_REQ` | 0x3101 (ScanMain) → 0x3031 (loader_boot) (`mlen=0`) | ACK `L2029` `05:49:31.067Z` (`00 03 12 00 00000008`)
  - **Decoded:** Start scanner application firmware (triggers ~700 ms delayed reboot & USB re-enumeration)
  - **Hex (16 B):** `00 01 12 00 00 00 00 08 31 01 30 31 10 77 00 00`
- **`#35`** `L2032` `05:49:31.069Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x14 plen=8`) | 0x5077 `LOADER_START_APP_RES` | 0x3031 (loader_boot) → 0x3101 (ScanMain) (`mlen=0`) | ACK `L2034` `05:49:31.069Z` (`00 03 14 00 00000008`)
  - **Decoded:** Application start accepted (USB drop follows ~700 ms later)
  - **Hex (16 B):** `00 01 14 00 00 00 00 08 30 31 31 01 50 77 00 00`
- **`[USB ABORT]`** `L2039` `05:49:31.768Z` `SCAN→HOST` `EP 0x84` `len=0` `status=4` — Pending `EP 0x84` read URB cancelled/aborted as scanner drops off USB to reboot (`len=4608` dumps stale host receive buffer).
- **`[USB ABORT]`** `L2042` `05:49:31.770Z` `SCAN→HOST` `EP 0x84` `len=4608` `status=4` — Pending `EP 0x84` read URB cancelled/aborted as scanner drops off USB to reboot (`len=4608` dumps stale host receive buffer).
- **`[USB EVENT]`** `L2331` `05:49:31.800Z` — **Scanner disconnected from host USB (`DevID 1000001f04cb6121`)** while rebooting from Loader into Application firmware.


### Cycle 4 — Application Stage USB Re-Enumeration (`EP0`) (`05:49:36.677` – `05:49:37.218`)

- **`[EP0 #15]`** `L2386` `05:49:36.677Z` `dev=0` setup=`80 06 00 01 00 00 40 00` — `GetDescriptor(DEVICE)` len=64 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #16]`** `L2393` `05:49:36.974Z` `dev=0` setup=`00 05 01 00 00 00 00 00` — `SetAddress(1)`
- **`[EP0 #17]`** `L2398` `05:49:37.038Z` `dev=1` setup=`80 06 00 01 00 00 12 00` — `GetDescriptor(DEVICE)` len=18 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #18]`** `L2405` `05:49:37.039Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #19]`** `L2411` `05:49:37.041Z` `dev=1` setup=`80 06 00 02 00 00 ff 00` — `GetDescriptor(CONFIG)` len=255 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #20]`** `L2420` `05:49:37.046Z` `dev=1` setup=`80 06 00 01 00 00 12 00` — `GetDescriptor(DEVICE)` len=18 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #21]`** `L2427` `05:49:37.047Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #22]`** `L2433` `05:49:37.049Z` `dev=1` setup=`80 06 00 02 00 00 35 00` — `GetDescriptor(CONFIG)` len=53 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #23]`** `L2442` `05:49:37.050Z` `dev=1` setup=`00 09 01 00 00 00 00 00` — `SetConfiguration(1)`
- **`[EP0 #24]`** `L2448` `05:49:37.211Z` `dev=1` setup=`80 06 00 01 00 00 12 00` — `GetDescriptor(DEVICE)` len=18 → VID=`0x04CB` PID=`0x6121` bcdUSB=`2.00` class=`ff/00/ff`
- **`[EP0 #25]`** `L2455` `05:49:37.213Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #26]`** `L2461` `05:49:37.215Z` `dev=1` setup=`80 06 00 02 00 00 35 00` — `GetDescriptor(CONFIG)` len=53 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #27]`** `L2470` `05:49:37.216Z` `dev=1` setup=`80 06 00 02 00 00 09 00` — `GetDescriptor(CONFIG)` len=9 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)
- **`[EP0 #28]`** `L2476` `05:49:37.218Z` `dev=1` setup=`80 06 00 02 00 00 35 00` — `GetDescriptor(CONFIG)` len=53 → total=53 B, 1 iface, 5 EPs (`01` OUT, `82` IN, `03` OUT, `84` IN, `85` INT)

### Cycle 5 — Application Stage Route Discovery, Early `0x1090` & Clock Sync (`05:49:37.308` – `05:49:37.444`)

- **`#36`** `L2484` `05:49:37.308Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x13 plen=8`) | 0x1090 `LOADER_VERSION_REQ` | 0x3101 (ScanMain) → 0x3030 (loader_load) (`mlen=0`) | ACK `L2494` `05:49:37.416Z` (`00 03 13 00 00000008`)
  - **Decoded:** Query loader/firmware stage & version strings (empty body)
  - **Hex (16 B):** `00 01 13 00 00 00 00 08 31 01 30 30 10 90 00 00`
- **`#37`** `L2488` `05:49:37.414Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x01 plen=48`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=40`) | ACK `L2496` `05:49:37.416Z` (`00 03 01 00 00000030`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x3020, 0x3021, 0x3302, 0x3305, 0x3304, 0x3301, 0x3303, 0x3032, 0x3401, 0x3402, 0x3201, 0x3202, 0x3c01, 0x3040, 0x3012, 0x3013, 0x3014, 0x3031, 0x3030]
  - **Hex (56 B):** `00 01 01 00 00 00 00 30 00 02 30 53 90 21 00 28 30 20 30 21 33 02 33 05 33 04 33 01 33 03 30 32 34 01 34 02 32 01 32 02 3c 01 30 40 30 12 30 13 30 14 30 31 30 30 00 00`
- **`#38`** `L2500` `05:49:37.419Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x02 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L2503` `05:49:37.419Z` (`00 03 02 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 02 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#39`** `L2507` `05:49:37.420Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x03 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L2517` `05:49:37.423Z` (`00 03 03 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x3101]
  - **Hex (20 B):** `00 01 03 00 00 00 00 0c 00 02 30 53 90 20 00 04 31 01 00 00`
- **`#40`** `L2511` `05:49:37.423Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x14 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L2515` `05:49:37.423Z` (`00 03 14 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 14 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#41`** `L2521` `05:49:37.425Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x04 plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L2532` `05:49:37.430Z` (`00 03 04 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 04 00 00 00 00 0c 00 02 30 53 90 20 00 04 10 21 00 00`
- **`#42`** `L2524` `05:49:37.425Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x15 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L2529` `05:49:37.427Z` (`00 03 15 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x3101]
  - **Hex (20 B):** `00 01 15 00 00 00 00 0c 00 02 10 53 90 21 00 04 31 01 00 00`
- **`#43`** `L2535` `05:49:37.430Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x05 plen=16`) | 0x1126 `CLOCK_REQ_1126` | 0x3021 (fw_clock_cli) → 0x1021 (pc_clock_svc) (`mlen=8`) | ACK `L2546` `05:49:37.433Z` (`00 03 05 00 00000010`)
  - **Decoded:** Request local clock; sub_oid=`0x3021`, flag=`0x3000`
  - **Hex (24 B):** `00 01 05 00 00 00 00 10 30 21 10 21 11 26 00 08 30 21 30 00 00 00 00 00`
- **`#44`** `L2538` `05:49:37.432Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x16 plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L2543` `05:49:37.432Z` (`00 03 16 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x1021]
  - **Hex (20 B):** `00 01 16 00 00 00 00 0c 00 02 10 53 90 21 00 04 10 21 00 00`
- **`#45`** `L2549` `05:49:37.433Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x06 plen=8`) | 0x1120 `CLOCK_REQ_1120` | 0x3c01 (fw_3c01) → 0x1021 (pc_clock_svc) (`mlen=0`) | ACK `L2559` `05:49:37.435Z` (`00 03 06 00 00000008`)
  - **Decoded:** Request local clock (no body)
  - **Hex (16 B):** `00 01 06 00 00 00 00 08 3c 01 10 21 11 20 00 00`
- **`#46`** `L2551` `05:49:37.435Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x17 plen=28`) | 0x5126 `CLOCK_RES_5126` | 0x1021 (pc_clock_svc) → 0x3021 (fw_clock_cli) (`mlen=20`) | ACK `L2557` `05:49:37.435Z` (`00 03 17 00 0000001c`)
  - **Decoded:** Clock reply; sub_oid=`0x3021`, flag=`0x3000`, time=`2026-12-14 (Mon) 21:49:42`
  - **Hex (36 B):** `00 01 17 00 00 00 00 1c 10 21 30 21 51 26 00 14 30 21 30 00 00 00 00 00 07 ea 0c 0e 01 00 00 00 15 31 2a 00`
- **`#47`** `L2563` `05:49:37.437Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x07 plen=108`) | 0x5090 `LOADER_VERSION_RES` | 0x3030 (loader_load) → 0x3101 (ScanMain) (`mlen=100`) | ACK `L2580` `05:49:37.440Z` (`00 03 07 00 0000006c`)
  - **Decoded:** Stage `mode=1` (APPLICATION); PPC=`"000000012006/01/20 10:57:02"`, App=`"Luke SST2 2006/01/20 14:46:44"`, H8S=`"H8S060113222335"`
  - **Hex (116 B):** `00 01 07 00 00 00 00 6c 30 30 31 01 50 90 00 64 00 00 00 01 30 30 30 30 30 30 30 31 32 30 30 36 2f 30 31 2f 32 30 20 31 30 3a 35 37 3a 30 32 00 00 00 00 00 4c 75 6b 65 20 53 53 54 32 20 32 30 30 36 2f 30 31 2f 32 30 20 31 34 3a 34 36 3a 34 34 00 00 00 48 38 53 30 36 30 31 31 33 32 32 32 33 33 35 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#48`** `L2572` `05:49:37.437Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x18 plen=20`) | 0x5120 `CLOCK_RES_5120` | 0x1021 (pc_clock_svc) → 0x3c01 (fw_3c01) (`mlen=12`) | ACK `L2577` `05:49:37.438Z` (`00 03 18 00 00000014`)
  - **Decoded:** Clock reply; time=`2026-12-14 (Mon) 21:49:42`
  - **Hex (28 B):** `00 01 18 00 00 00 00 14 10 21 3c 01 51 20 00 0c 07 ea 0c 0e 01 00 00 00 15 31 2a 00`
- **`#49`** `L2583` `05:49:37.440Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x08 plen=16`) | 0x1126 `CLOCK_REQ_1126` | 0x3021 (fw_clock_cli) → 0x1021 (pc_clock_svc) (`mlen=8`) | ACK `L2587` `05:49:37.444Z` (`00 03 08 00 00000010`)
  - **Decoded:** Request local clock; sub_oid=`0x3021`, flag=`0x3000`
  - **Hex (24 B):** `00 01 08 00 00 00 00 10 30 21 10 21 11 26 00 08 30 21 30 00 00 00 00 00`

### Cycle 6 — `PWRON` (`0x3101`), Carrier Power-On (`0x3493`/`0x3440`), `WRT_MODE` (`0x3130`) & `INITIALIZE` (`0x3102`) (`05:49:37.445` – `05:49:46.160`)

- **`#50`** `L2590` `05:49:37.445Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x19 plen=12`) | 0x3101 `PWRON_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L2594` `05:49:37.445Z` (`00 03 19 00 0000000c`)
  - **Decoded:** `PWRON`: inner `src=0x3101 dst=0x3201`
  - **Hex (20 B):** `00 01 19 00 00 00 00 0c 31 01 32 01 31 01 00 04 31 01 32 01`
- **`#51`** `L2597` `05:49:37.447Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x09 plen=8`) | 0x1120 `CLOCK_REQ_1120` | 0x3401 (CyMain) → 0x1021 (pc_clock_svc) (`mlen=0`) | ACK `L2604` `05:49:37.448Z` (`00 03 09 00 00000008`)
  - **Decoded:** Request local clock (no body)
  - **Hex (16 B):** `00 01 09 00 00 00 00 08 34 01 10 21 11 20 00 00`
- **`#52`** `L2599` `05:49:37.447Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x1a plen=28`) | 0x5126 `CLOCK_RES_5126` | 0x1021 (pc_clock_svc) → 0x3021 (fw_clock_cli) (`mlen=20`) | ACK `L2608` `05:49:37.448Z` (`00 03 1a 00 0000001c`)
  - **Decoded:** Clock reply; sub_oid=`0x3021`, flag=`0x3000`, time=`2026-12-14 (Mon) 21:49:42`
  - **Hex (36 B):** `00 01 1a 00 00 00 00 1c 10 21 30 21 51 26 00 14 30 21 30 00 00 00 00 00 07 ea 0c 0e 01 00 00 00 15 31 2a 00`
- **`#53`** `L2611` `05:49:37.452Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x1b plen=20`) | 0x5120 `CLOCK_RES_5120` | 0x1021 (pc_clock_svc) → 0x3401 (CyMain) (`mlen=12`) | ACK `L2615` `05:49:37.452Z` (`00 03 1b 00 00000014`)
  - **Decoded:** Clock reply; time=`2026-12-14 (Mon) 21:49:42`
  - **Hex (28 B):** `00 01 1b 00 00 00 00 14 10 21 34 01 51 20 00 0c 07 ea 0c 0e 01 00 00 00 15 31 2a 00`
- **`#54`** `L2618` `05:49:37.548Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0a plen=12`) | 0x9020 `NN_RESOLVE_ROUTE` | 0x0002 (router) → 0x3053 (fw_usbgway) (`mlen=4`) | ACK `L2621` `05:49:37.550Z` (`00 03 0a 00 0000000c`)
  - **Decoded:** Resolve route `NN_RESOLVE_ROUTE`: oids=[0x3800]
  - **Hex (20 B):** `00 01 0a 00 00 00 00 0c 00 02 30 53 90 20 00 04 38 00 00 00`
- **`#55`** `L2625` `05:49:37.552Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0b plen=8`) | 0x1120 `CLOCK_REQ_1120` | 0x3c01 (fw_3c01) → 0x1021 (pc_clock_svc) (`mlen=0`) | ACK `L2634` `05:49:37.558Z` (`00 03 0b 00 00000008`)
  - **Decoded:** Request local clock (no body)
  - **Hex (16 B):** `00 01 0b 00 00 00 00 08 3c 01 10 21 11 20 00 00`
- **`#56`** `L2628` `05:49:37.557Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x1c plen=12`) | 0x9021 `NN_NOTIFY_ROUTE` | 0x0002 (router) → 0x1053 (pc_usbgway) (`mlen=4`) | ACK `L2632` `05:49:37.557Z` (`00 03 1c 00 0000000c`)
  - **Decoded:** Notify route `NN_NOTIFY_ROUTE`: oids=[0x3800]
  - **Hex (20 B):** `00 01 1c 00 00 00 00 0c 00 02 10 53 90 21 00 04 38 00 00 00`
- **`#57`** `L2638` `05:49:37.558Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0c plen=16`) | 0x7001 `IND_7001` | 0x3c01 (fw_3c01) → 0x3800 (pc_3800) (`mlen=8`) | ACK `L2648` `05:49:37.563Z` (`00 03 0c 00 00000010`)
  - **Decoded:** Indication from `0x3c01` to `0x3800`: `0x00000000`, `0x00000000`
  - **Hex (24 B):** `00 01 0c 00 00 00 00 10 3c 01 38 00 70 01 00 08 00 00 00 00 00 00 00 00`
- **`#58`** `L2642` `05:49:37.563Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x1d plen=20`) | 0x5120 `CLOCK_RES_5120` | 0x1021 (pc_clock_svc) → 0x3c01 (fw_3c01) (`mlen=12`) | ACK `L2646` `05:49:37.563Z` (`00 03 1d 00 00000014`)
  - **Decoded:** Clock reply; time=`2026-12-14 (Mon) 21:49:42`
  - **Hex (28 B):** `00 01 1d 00 00 00 00 14 10 21 3c 01 51 20 00 0c 07 ea 0c 0e 01 00 00 00 15 31 2a 00`
- **`#59`** `L2652` `05:49:42.915Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0d plen=84`) | 0x7101 `PWRON_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=76`) | ACK `L2660` `05:49:42.920Z` (`00 03 0d 00 00000054`)
  - **Decoded:** `PWRON` reply: `status=0`, `unit_id=0x00304b03`, 7× zero-string slots (`"0000000"`)
  - **Hex (92 B):** `00 01 0d 00 00 00 00 54 32 01 31 01 71 01 00 4c 32 01 31 01 00 00 00 00 00 30 4b 03 00 00 00 00 00 00 00 00 30 30 30 30 30 30 30 00 30 30 30 30 30 30 30 00 30 30 30 30 30 30 30 00 30 30 30 30 30 30 30 00 30 30 30 30 30 30 30 00 30 30 30 30 30 30 30 00 30 30 30 30 30 30 30 00`
- **`#60`** `L2663` `05:49:42.928Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x1e plen=92`) | 0x3493 `CY_PWRON_3493_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=84`) | ACK `L2672` `05:49:42.928Z` (`00 03 1e 00 0000005c`)
  - **Decoded:** Carrier power-on/init (`0x3101->0x3401`): flags=`0x0001, 0x0001`, host_ver=`"Ver1.00-0J-021"`
  - **Hex (100 B):** `00 01 1e 00 00 00 00 5c 31 01 32 01 34 93 00 54 31 01 34 01 00 01 00 01 56 65 72 31 2e 30 30 2d 30 4a 2d 30 32 31 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#61`** `L2675` `05:49:44.895Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0e plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L2683` `05:49:44.944Z` (`00 03 0e 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[02 41 10 00 00 20]`, `sk0(26/28/2c/2e)=[0000/0000/0000/0000]`, `tail=[0,0]` | Δ: initial
  - **Hex (84 B):** `00 01 0e 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 02 41 10 00 00 20 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00`
- **`#62`** `L2686` `05:49:44.944Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x0f plen=28`) | 0x7493 `CY_PWRON_3493_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=20`) | ACK `L2691` `05:49:44.948Z` (`00 03 0f 00 0000001c`)
  - **Decoded:** Carrier power-on reply (`0x3401->0x3101`): `status=0`, carrier_info=`02 41 10 00 00 20 00 00 ff ff 00 0e`
  - **Hex (36 B):** `00 01 0f 00 00 00 00 1c 32 01 31 01 74 93 00 14 34 01 31 01 00 00 00 00 02 41 10 00 00 20 00 00 ff ff 00 0e`
- **`#63`** `L2694` `05:49:44.955Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x1f plen=20`) | 0x3440 `CY_3440_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=12`) | ACK `L2698` `05:49:44.955Z` (`00 03 1f 00 00000014`)
  - **Decoded:** Carrier param/config (`0x3101->0x3401`): `w0=0x0ee2` (`3810`), `w1=0x0794` (`1940`), `u32=0x00000000`
  - **Hex (28 B):** `00 01 1f 00 00 00 00 14 31 01 32 01 34 40 00 0c 31 01 34 01 0e e2 07 94 00 00 00 00`
- **`#64`** `L2701` `05:49:44.991Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x10 plen=32`) | 0x7440 `CY_3440_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=24`) | ACK `L2706` `05:49:45.016Z` (`00 03 10 00 00000020`)
  - **Decoded:** Carrier param reply (`0x3401->0x3101`): `status=0`, carrier_info=`02 41 10 00 02 20 00 00 ff ff 00 0e`, tail=`0xbb6f5af8`
  - **Hex (40 B):** `00 01 10 00 00 00 00 20 32 01 31 01 74 40 00 18 34 01 31 01 00 00 00 00 02 41 10 00 02 20 00 00 ff ff 00 0e bb 6f 5a f8`
- **`#65`** `L2709` `05:49:45.016Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x20 plen=24`) | 0x3130 `WRT_MODE_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=16`) | ACK `L2713` `05:49:45.016Z` (`00 03 20 00 00000018`)
  - **Decoded:** `WRT_MODE`: `u32_a=0`, `u32_b=1`, `u16_c=1`, `u16_d=0`
  - **Hex (32 B):** `00 01 20 00 00 00 00 18 31 01 32 01 31 30 00 10 31 01 32 01 00 00 00 00 00 00 00 01 00 01 00 00`
- **`#66`** `L2716` `05:49:45.027Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x11 plen=16`) | 0x7130 `WRT_MODE_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L2720` `05:49:45.048Z` (`00 03 11 00 00000010`)
  - **Decoded:** `WRT_MODE` reply: `status=0`
  - **Hex (24 B):** `00 01 11 00 00 00 00 10 32 01 31 01 71 30 00 08 32 01 31 01 00 00 00 00`
- **`#67`** `L2723` `05:49:45.093Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x21 plen=44`) | 0x3102 `INITIALIZE_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=36`) | ACK `L2729` `05:49:45.093Z` (`00 03 21 00 0000002c`)
  - **Decoded:** `INITIALIZE`: `mode=0,0`, saved_counters=`[0x4b10, 0x1837, 0x60, 0x2b28, 0x0]` (matches `Luke_U_idfile.bin` +0x1ba4!), cal_date=`2011-09-15`
  - **Hex (52 B):** `00 01 21 00 00 00 00 2c 31 01 32 01 31 02 00 24 31 01 32 01 00 00 00 00 00 00 00 00 00 00 4b 10 00 00 18 37 00 00 00 60 00 00 2b 28 00 00 00 00 07 db 09 0f`
- **`#68`** `L2733` `05:49:46.149Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x12 plen=16`) | 0xb12a `IND_MSG_CLEAR` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L2737` `05:49:46.160Z` (`00 03 12 00 00000010`)
  - **Decoded:** Message clear (`0x3401->0x3101`): `src_sub=0x3400`, `msg_id=0x15ee`
  - **Hex (24 B):** `00 01 12 00 00 00 00 10 32 01 31 01 b1 2a 00 08 34 01 31 01 34 00 15 ee`

### Cycle 7 — Scanner-Initiated Calibration File Uploads (`0x3128` × 3) & `INITIALIZE` Complete (`05:50:11.277` – `05:50:12.353`)

- **`#69`** `L2740` `05:50:11.277Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x13 plen=68`) | 0x3128 `UPLOAD_REQ` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=60`) | ACK `L2746` `05:50:11.281Z` (`00 03 13 00 00000044`)
  - **Decoded:** `UPLOAD` request (scanner→PC): file=`"CyA10605006Aj.dat"`, `tag=0x01000001`, `alloc_sz=388` (`0x184`), `actual_sz=388` (`0x184`), `nblocks=1`
  - **Hex (76 B):** `00 01 13 00 00 00 00 44 32 01 31 01 31 28 00 3c 32 01 31 01 43 79 41 31 30 36 30 35 30 30 36 41 6a 2e 64 61 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 01 00 00 01 84 00 00 01 84 00 00 00 01 00 00 00 00 00 00 00 00`
- **`#70`** `L2750` `05:50:11.285Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x01 plen=40`) | **DTM CTRL** (`op=4`, `tx=0`) | ACK `L2755` `05:50:11.285Z` (`01 03 01 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=0`, `tag=0x01000001`, `size=388` (`0x184`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 01 00 00 00 00 28 00 00 00 04 00 00 00 00 00 00 00 00 00 00 00 18 01 00 00 01 00 00 01 84 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#71`** `L2758` `05:50:11.288Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=1 seq=0x01 plen=388`) | **DTM DATA** (`typ=1`, `len=388`) | ACK `L2784` `05:50:11.290Z` (`02 03 01 00 00000184`)
  - **Decoded:** `DTM_DATA_INLINE` (ch=2, typ=1 on `EP 0x84`): `388` bytes (`0x184`), file magic=`"Aj"` (payload truncated below; header dissected in §3)
  - **Wire Header + File Head (first 48 B of 388 B):** `02 01 01 00 00 00 01 84` | `00 00 01 84 00 20 16 00 41 6a 00 00 00 00 00 00 00 00 00 06 00 01 aa aa 77 3c 00 00 00 00 00 00 10 60 50 06 10 40 50 53 00 52 00 00 00 2f 00 2c ...` (tail: `... 20 11 04 04 00 02 00 00 00 00 00 00 00 00 00 00`)
- **`#72`** `L2788` `05:50:11.293Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x02 plen=32`) | **DTM CTRL** (`op=6`, `tx=0`) | ACK `L2793` `05:50:11.293Z` (`01 03 02 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=0`, `tag=0x01000001`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 02 00 00 00 00 20 00 00 00 06 00 00 00 00 00 00 00 00 00 00 00 10 01 00 00 01 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#73`** `L2796` `05:50:11.295Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x01 plen=20`) | **DTM CTRL** (`op=5`, `tx=0`) | ACK `L2799` `05:50:11.295Z` (`01 03 01 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=0`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 01 00 00 00 00 14 00 00 00 05 00 00 00 00 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#74`** `L2803` `05:50:11.300Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x22 plen=52`) | 0x7128 `UPLOAD_RES` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=44`) | ACK `L2809` `05:50:11.300Z` (`00 03 22 00 00000034`)
  - **Decoded:** `UPLOAD` reply (PC→scanner): `status=0`, file=`"CyA10605006Aj.dat"`, `tag=0x01000001`
  - **Hex (60 B):** `00 01 22 00 00 00 00 34 31 01 32 01 71 28 00 2c 31 01 32 01 00 00 00 00 43 79 41 31 30 36 30 35 30 30 36 41 6a 2e 64 61 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 01`
- **`#75`** `L2812` `05:50:11.301Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x14 plen=68`) | 0x3128 `UPLOAD_REQ` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=60`) | ACK `L2818` `05:50:11.301Z` (`00 03 14 00 00000044`)
  - **Decoded:** `UPLOAD` request (scanner→PC): file=`"CyA10605006Err.dat"`, `tag=0x01000002`, `alloc_sz=2272` (`0x8e0`), `actual_sz=2272` (`0x8e0`), `nblocks=1`
  - **Hex (76 B):** `00 01 14 00 00 00 00 44 32 01 31 01 31 28 00 3c 32 01 31 01 43 79 41 31 30 36 30 35 30 30 36 45 72 72 2e 64 61 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 02 00 00 08 e0 00 00 08 e0 00 00 00 01 00 00 00 00 00 00 00 00`
- **`#76`** `L2822` `05:50:11.306Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x03 plen=40`) | **DTM CTRL** (`op=4`, `tx=1`) | ACK `L2827` `05:50:11.306Z` (`01 03 03 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=1`, `tag=0x01000002`, `size=2272` (`0x8e0`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 03 00 00 00 00 28 00 00 00 04 00 00 00 01 00 00 00 00 00 00 00 18 01 00 00 02 00 00 08 e0 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#77`** `L2830` `05:50:11.307Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=1 seq=0x02 plen=2272`) | **DTM DATA** (`typ=1`, `len=2272`) | ACK `L2975` `05:50:11.311Z` (`02 03 02 00 000008e0`)
  - **Decoded:** `DTM_DATA_INLINE` (ch=2, typ=1 on `EP 0x84`): `2272` bytes (`0x8e0`), file magic=`"Err"` (payload truncated below; header dissected in §3)
  - **Wire Header + File Head (first 48 B of 2272 B):** `02 01 02 00 00 00 08 e0` | `00 00 08 e0 00 20 12 00 45 72 72 00 00 00 00 00 00 00 00 4b 00 01 aa aa 18 32 00 00 00 00 00 00 15 f7 00 01 15 29 00 0b 13 88 00 3d 14 b5 00 01 ...` (tail: `... 13 88 00 00 20 26 06 06 19 03 14 00 15 55 00 00`)
- **`#78`** `L2978` `05:50:11.313Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x04 plen=32`) | **DTM CTRL** (`op=6`, `tx=1`) | ACK `L2983` `05:50:11.313Z` (`01 03 04 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=1`, `tag=0x01000002`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 04 00 00 00 00 20 00 00 00 06 00 00 00 01 00 00 00 00 00 00 00 10 01 00 00 02 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#79`** `L2986` `05:50:11.314Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x02 plen=20`) | **DTM CTRL** (`op=5`, `tx=1`) | ACK `L2990` `05:50:11.316Z` (`01 03 02 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=1`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 02 00 00 00 00 14 00 00 00 05 00 00 00 01 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#80`** `L2993` `05:50:11.319Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x23 plen=52`) | 0x7128 `UPLOAD_RES` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=44`) | ACK `L2999` `05:50:11.319Z` (`00 03 23 00 00000034`)
  - **Decoded:** `UPLOAD` reply (PC→scanner): `status=0`, file=`"CyA10605006Err.dat"`, `tag=0x01000002`
  - **Hex (60 B):** `00 01 23 00 00 00 00 34 31 01 32 01 71 28 00 2c 31 01 32 01 00 00 00 00 43 79 41 31 30 36 30 35 30 30 36 45 72 72 2e 64 61 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 02`
- **`#81`** `L3002` `05:50:11.320Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x15 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3009` `05:50:11.320Z` (`00 03 15 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0003/0000/0001/0001]`, `tail=[0,1]` | Δ: +0x08:02→12, +0x09:41→01, +0x0b:00→04, +0x0c:00→02, +0x0d:20→10, +0x20:00→33, +0x21:00→01, +0x22:00→32, +0x23:00→01, +0x25:00→01, +0x27:00→03, +0x2d:00→01, +0x2f:00→01, +0x43:00→01
  - **Hex (84 B):** `00 01 15 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 03 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#82`** `L3013` `05:50:12.286Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x16 plen=68`) | 0x3128 `UPLOAD_REQ` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=60`) | ACK `L3019` `05:50:12.289Z` (`00 03 16 00 00000044`)
  - **Decoded:** `UPLOAD` request (scanner→PC): file=`"Luke_U_idfile.bin"`, `tag=0x01000003`, `alloc_sz=7112` (`0x1bc8`), `actual_sz=7112` (`0x1bc8`), `nblocks=1`
  - **Hex (76 B):** `00 01 16 00 00 00 00 44 32 01 31 01 31 28 00 3c 32 01 31 01 4c 75 6b 65 5f 55 5f 69 64 66 69 6c 65 2e 62 69 6e 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 03 00 00 1b c8 00 00 1b c8 00 00 00 01 00 00 00 00 00 00 00 00`
- **`#83`** `L3023` `05:50:12.295Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x05 plen=40`) | **DTM CTRL** (`op=4`, `tx=2`) | ACK `L3028` `05:50:12.295Z` (`01 03 05 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=2`, `tag=0x01000003`, `size=7112` (`0x1bc8`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 05 00 00 00 00 28 00 00 00 04 00 00 00 02 00 00 00 00 00 00 00 18 01 00 00 03 00 00 1b c8 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#84`** `L3031` `05:50:12.297Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x03 plen=7112`) | **DTM DATA** (`typ=2`, `len=7112`) | ACK `L3034` `05:50:12.300Z` (`02 03 03 00 00001bc8`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`7112` bytes (`0x1bc8`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 03 00 00 00 1b c8`
- **`[EP 0x82 BULK STREAM]`** `L3038–L3038` `05:50:12.301Z`–`05:50:12.301Z` `SCAN→HOST` **7,112 B (`0x1bc8`)** in **1 URB(s)** (`7112`)
  - Payload truncated: head=`00 30 4b 03 07 db 06 0e ff ff ff ff ff ff ff ff ff ff ff ff 00 00 02 49 07 db 06 0e 07 db 09 0f ...`, tail=`... 00 66 00 a2 07 db 06 0e 00 00 00 a6 07 d5 0b 10`
- **`#85`** `L3484` `05:50:12.306Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x06 plen=32`) | **DTM CTRL** (`op=6`, `tx=2`) | ACK `L3489` `05:50:12.306Z` (`01 03 06 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=2`, `tag=0x01000003`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 06 00 00 00 00 20 00 00 00 06 00 00 00 02 00 00 00 00 00 00 00 10 01 00 00 03 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#86`** `L3492` `05:50:12.308Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x03 plen=20`) | **DTM CTRL** (`op=5`, `tx=2`) | ACK `L3495` `05:50:12.308Z` (`01 03 03 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=2`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 03 00 00 00 00 14 00 00 00 05 00 00 00 02 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#87`** `L3499` `05:50:12.313Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x24 plen=52`) | 0x7128 `UPLOAD_RES` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=44`) | ACK `L3505` `05:50:12.313Z` (`00 03 24 00 00000034`)
  - **Decoded:** `UPLOAD` reply (PC→scanner): `status=0`, file=`"Luke_U_idfile.bin"`, `tag=0x01000003`
  - **Hex (60 B):** `00 01 24 00 00 00 00 34 31 01 32 01 71 28 00 2c 31 01 32 01 00 00 00 00 4c 75 6b 65 5f 55 5f 69 64 66 69 6c 65 2e 62 69 6e 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 03`
- **`#88`** `L3508` `05:50:12.315Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x17 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3515` `05:50:12.316Z` (`00 03 17 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0003/0000/0001/0001]`, `tail=[0,1]` | Δ: unchanged
  - **Hex (84 B):** `00 01 17 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 03 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#89`** `L3519` `05:50:12.316Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x18 plen=16`) | 0x7102 `INITIALIZE_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L3523` `05:50:12.321Z` (`00 03 18 00 00000010`)
  - **Decoded:** `INITIALIZE` reply: `status=0` (sent after all 3 calibration files are uploaded)
  - **Hex (24 B):** `00 01 18 00 00 00 00 10 32 01 31 01 71 02 00 08 32 01 31 01 00 00 00 00`
- **`#90`** `L3526` `05:50:12.353Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x25 plen=16`) | 0xb38a `SK_B38A_START_IND` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=8`) | ACK `L3530` `05:50:12.353Z` (`00 03 25 00 00000010`)
  - **Decoded:** Pass-through to `sk0` (`0x3101->0x3301`): `u16_a=0x0001`, `u16_b=0x0000` (enable/start engine)
  - **Hex (24 B):** `00 01 25 00 00 00 00 10 31 01 32 01 b3 8a 00 08 31 01 33 01 00 01 00 00`

### Cycle 8 — Lamp Warm-Up (`0xb105`), White Calibration (`0x311a SCANNERCORRECT`) & Ready `WRT_MODE` (`05:51:18.779` – `05:53:07.469`)

- **`#91`** `L3533` `05:51:18.779Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x19 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3540` `05:51:18.788Z` (`00 03 19 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0002/0000/0001/0001]`, `tail=[0,1]` | Δ: +0x27:03→02
  - **Hex (84 B):** `00 01 19 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 02 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#92`** `L3544` `05:52:02.209Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x1a plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3551` `05:52:02.227Z` (`00 03 1a 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0000/0000/0001/0001]`, `tail=[0,1]` | Δ: +0x27:02→00
  - **Hex (84 B):** `00 01 1a 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#93`** `L3555` `05:52:02.461Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x1b plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3562` `05:52:02.461Z` (`00 03 1b 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0002/0000/0001/0001]`, `tail=[0,1]` | Δ: +0x27:00→02
  - **Hex (84 B):** `00 01 1b 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 02 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#94`** `L3566` `05:52:02.713Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x1c plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3573` `05:52:02.716Z` (`00 03 1c 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0000/0000/0001/0001]`, `tail=[0,1]` | Δ: +0x27:02→00
  - **Hex (84 B):** `00 01 1c 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#95`** `L3577` `05:52:22.716Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x1d plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3584` `05:52:22.717Z` (`00 03 1d 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[0,1]` | Δ: +0x29:00→01
  - **Hex (84 B):** `00 01 1d 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 01`
- **`#96`** `L3588` `05:52:22.810Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x26 plen=16`) | 0x311a `SCANNERCORRECT_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=8`) | ACK `L3592` `05:52:22.810Z` (`00 03 26 00 00000010`)
  - **Decoded:** `SCANNERCORRECT` (white/dark calibration): `mode=0x0001`, `arg=0x0000`
  - **Hex (24 B):** `00 01 26 00 00 00 00 10 31 01 32 01 31 1a 00 08 31 01 32 01 00 01 00 00`
- **`#97`** `L3595` `05:53:07.334Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x1e plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3602` `05:53:07.345Z` (`00 03 1e 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x3f:00→02
  - **Hex (84 B):** `00 01 1e 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 02 00 00 00 01`
- **`#98`** `L3606` `05:53:07.347Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x1f plen=16`) | 0x711a `SCANNERCORRECT_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L3610` `05:53:07.350Z` (`00 03 1f 00 00000010`)
  - **Decoded:** `SCANNERCORRECT` reply: `status=0` (completed after ~44.5 s)
  - **Hex (24 B):** `00 01 1f 00 00 00 00 10 32 01 31 01 71 1a 00 08 32 01 31 01 00 00 00 00`
- **`#99`** `L3613` `05:53:07.442Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x27 plen=24`) | 0x3130 `WRT_MODE_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=16`) | ACK `L3617` `05:53:07.442Z` (`00 03 27 00 00000018`)
  - **Decoded:** `WRT_MODE`: `u32_a=1`, `u32_b=1`, `u16_c=1`, `u16_d=0`
  - **Hex (32 B):** `00 01 27 00 00 00 00 18 31 01 32 01 31 30 00 10 31 01 32 01 00 00 00 01 00 00 00 01 00 01 00 00`
- **`#100`** `L3620` `05:53:07.466Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x20 plen=16`) | 0x7130 `WRT_MODE_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L3623` `05:53:07.469Z` (`00 03 20 00 00000010`)
  - **Decoded:** `WRT_MODE` reply: `status=0`
  - **Hex (24 B):** `00 01 20 00 00 00 00 10 32 01 31 01 71 30 00 08 32 01 31 01 00 00 00 00`

### Cycle 9 — Film Insertion & Real-Time Strip Scan (`0x3107`, `0x311b`, 6× `0x3109 GET_RTSCAN`) (`05:53:20.990` – `05:53:23.095`)

- **`#101`** `L3627` `05:53:20.990Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x21 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3634` `05:53:20.994Z` (`00 03 21 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 14 12 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0b:04→14, +0x0c:02→12
  - **Hex (84 B):** `00 01 21 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 14 12 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 02 00 00 00 01`
- **`#102`** `L3638` `05:53:21.783Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x22 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L3645` `05:53:21.786Z` (`00 03 22 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 14 32 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0c:12→32
  - **Hex (84 B):** `00 01 22 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 14 32 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 02 00 00 00 01`
- **`#103`** `L3649` `05:53:22.577Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x28 plen=48`) | 0x3107 `RTSCAN_EXECUTION_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=40`) | ACK `L3655` `05:53:22.577Z` (`00 03 28 00 00000030`)
  - **Decoded:** `RTSCAN_EXECUTION`: `w0=0x110` (272), `w1=1`, `w2=4`, `w3=6`, `width=121` (0x79), `height=181` (0xb5), `w6=58` (0x3a), `w7=7`, `w8=0` → `121×181=21,901` B/chunk
  - **Hex (56 B):** `00 01 28 00 00 00 00 30 31 01 32 01 31 07 00 28 31 01 32 01 00 00 01 10 00 00 00 01 00 00 00 04 00 00 00 06 00 00 00 79 00 00 00 b5 00 00 00 3a 00 00 00 07 00 00 00 00`
- **`#104`** `L3658` `05:53:22.580Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x23 plen=16`) | 0x7107 `RTSCAN_EXECUTION_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L3661` `05:53:22.580Z` (`00 03 23 00 00000010`)
  - **Decoded:** `RTSCAN_EXECUTION` reply: `status=0`
  - **Hex (24 B):** `00 01 23 00 00 00 00 10 32 01 31 01 71 07 00 08 32 01 31 01 00 00 00 00`
- **`#105`** `L3665` `05:53:22.652Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x29 plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L3669` `05:53:22.652Z` (`00 03 29 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 29 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#106`** `L3672` `05:53:22.657Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x24 plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L3678` `05:53:22.662Z` (`00 03 24 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=1` (no strip buffer ready yet)
  - **Hex (52 B):** `00 01 24 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#107`** `L3681` `05:53:22.669Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x2a plen=12`) | 0x311b `FRAME_EXECUTION_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L3685` `05:53:22.669Z` (`00 03 2a 00 0000000c`)
  - **Decoded:** `FRAME_EXECUTION`: trigger carrier `LOD_FLM` (loads film into gate; moves gmb root state 1 → 2)
  - **Hex (20 B):** `00 01 2a 00 00 00 00 0c 31 01 32 01 31 1b 00 04 31 01 32 01`
- **`#108`** `L3688` `05:53:22.709Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x2b plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L3692` `05:53:22.709Z` (`00 03 2b 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 2b 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#109`** `L3695` `05:53:22.713Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x25 plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L3700` `05:53:22.713Z` (`00 03 25 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=0`, `tag=0x01000009`, `nblocks=1`, `alloc_sz=21904` (`0x5590`), `actual_sz=21901` (`0x558d` = `121×181`)
  - **Hex (52 B):** `00 01 25 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 00 01 00 00 09 00 00 00 01 00 00 55 90 00 00 55 8d 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#110`** `L3704` `05:53:22.719Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x07 plen=40`) | **DTM CTRL** (`op=4`, `tx=3`) | ACK `L3709` `05:53:22.719Z` (`01 03 07 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=3`, `tag=0x01000009`, `size=21904` (`0x5590`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 07 00 00 00 00 28 00 00 00 04 00 00 00 03 00 00 00 00 00 00 00 18 01 00 00 09 00 00 55 90 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#111`** `L3712` `05:53:22.728Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x04 plen=21904`) | **DTM DATA** (`typ=2`, `len=21904`) | ACK `L3714` `05:53:22.728Z` (`02 03 04 00 00005590`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`21904` bytes (`0x5590`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 04 00 00 00 55 90`
- **`[EP 0x82 BULK STREAM]`** `L3719–L4745` `05:53:22.730Z`–`05:53:22.736Z` `SCAN→HOST` **21,904 B (`0x5590`)** in **2 URB(s)** (`16384+5520`)
  - Payload truncated: head=`ef ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ...`, tail=`... f8 fb fc ff ff ff ff ff f4 d2 d1 ff ff c9 9c cc`
- **`#112`** `L5091` `05:53:22.739Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x08 plen=32`) | **DTM CTRL** (`op=6`, `tx=3`) | ACK `L5096` `05:53:22.739Z` (`01 03 08 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=3`, `tag=0x01000009`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 08 00 00 00 00 20 00 00 00 06 00 00 00 03 00 00 00 00 00 00 00 10 01 00 00 09 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#113`** `L5099` `05:53:22.742Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x04 plen=20`) | **DTM CTRL** (`op=5`, `tx=3`) | ACK `L5103` `05:53:22.749Z` (`01 03 04 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=3`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 04 00 00 00 00 14 00 00 00 05 00 00 00 03 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#114`** `L5106` `05:53:22.772Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x2c plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L5110` `05:53:22.772Z` (`00 03 2c 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 2c 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#115`** `L5113` `05:53:22.773Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x26 plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L5118` `05:53:22.774Z` (`00 03 26 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=0`, `tag=0x0100000a`, `nblocks=1`, `alloc_sz=21904` (`0x5590`), `actual_sz=21901` (`0x558d` = `121×181`)
  - **Hex (52 B):** `00 01 26 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 00 01 00 00 0a 00 00 00 01 00 00 55 90 00 00 55 8d 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#116`** `L5122` `05:53:22.776Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x09 plen=40`) | **DTM CTRL** (`op=4`, `tx=4`) | ACK `L5127` `05:53:22.776Z` (`01 03 09 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=4`, `tag=0x0100000a`, `size=21904` (`0x5590`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 09 00 00 00 00 28 00 00 00 04 00 00 00 04 00 00 00 00 00 00 00 18 01 00 00 0a 00 00 55 90 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#117`** `L5130` `05:53:22.778Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x05 plen=21904`) | **DTM DATA** (`typ=2`, `len=21904`) | ACK `L5132` `05:53:22.778Z` (`02 03 05 00 00005590`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`21904` bytes (`0x5590`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 05 00 00 00 55 90`
- **`[EP 0x82 BULK STREAM]`** `L5137–L6163` `05:53:22.779Z`–`05:53:22.785Z` `SCAN→HOST` **21,904 B (`0x5590`)** in **2 URB(s)** (`16384+5520`)
  - Payload truncated: head=`ef ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ...`, tail=`... f3 f8 fc ff ff ff ff ff f4 d2 d1 ff ff c9 9c cc`
- **`#118`** `L6509` `05:53:22.790Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x0a plen=32`) | **DTM CTRL** (`op=6`, `tx=4`) | ACK `L6514` `05:53:22.790Z` (`01 03 0a 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=4`, `tag=0x0100000a`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 0a 00 00 00 00 20 00 00 00 06 00 00 00 04 00 00 00 00 00 00 00 10 01 00 00 0a 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#119`** `L6517` `05:53:22.791Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x05 plen=20`) | **DTM CTRL** (`op=5`, `tx=4`) | ACK `L6520` `05:53:22.791Z` (`01 03 05 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=4`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 05 00 00 00 00 14 00 00 00 05 00 00 00 04 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#120`** `L6524` `05:53:22.868Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x2d plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L6528` `05:53:22.868Z` (`00 03 2d 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 2d 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#121`** `L6531` `05:53:22.871Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x27 plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L6536` `05:53:22.874Z` (`00 03 27 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=0`, `tag=0x0100000b`, `nblocks=1`, `alloc_sz=21904` (`0x5590`), `actual_sz=21901` (`0x558d` = `121×181`)
  - **Hex (52 B):** `00 01 27 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 00 01 00 00 0b 00 00 00 01 00 00 55 90 00 00 55 8d 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#122`** `L6540` `05:53:22.882Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x0b plen=40`) | **DTM CTRL** (`op=4`, `tx=5`) | ACK `L6545` `05:53:22.882Z` (`01 03 0b 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=5`, `tag=0x0100000b`, `size=21904` (`0x5590`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 0b 00 00 00 00 28 00 00 00 04 00 00 00 05 00 00 00 00 00 00 00 18 01 00 00 0b 00 00 55 90 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#123`** `L6548` `05:53:22.885Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x06 plen=21904`) | **DTM DATA** (`typ=2`, `len=21904`) | ACK `L6550` `05:53:22.885Z` (`02 03 06 00 00005590`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`21904` bytes (`0x5590`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 06 00 00 00 55 90`
- **`[EP 0x82 BULK STREAM]`** `L6555–L7581` `05:53:22.887Z`–`05:53:22.893Z` `SCAN→HOST` **21,904 B (`0x5590`)** in **2 URB(s)** (`16384+5520`)
  - Payload truncated: head=`ee ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ...`, tail=`... f7 fb fc ff ff ff ff ff f5 d2 d0 ff ff c9 9c cc`
- **`#124`** `L7927` `05:53:22.901Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x0c plen=32`) | **DTM CTRL** (`op=6`, `tx=5`) | ACK `L7932` `05:53:22.901Z` (`01 03 0c 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=5`, `tag=0x0100000b`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 0c 00 00 00 00 20 00 00 00 06 00 00 00 05 00 00 00 00 00 00 00 10 01 00 00 0b 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#125`** `L7935` `05:53:22.904Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x06 plen=20`) | **DTM CTRL** (`op=5`, `tx=5`) | ACK `L7938` `05:53:22.906Z` (`01 03 06 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=5`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 06 00 00 00 00 14 00 00 00 05 00 00 00 05 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#126`** `L7942` `05:53:22.916Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x2e plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L7946` `05:53:22.916Z` (`00 03 2e 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 2e 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#127`** `L7949` `05:53:22.918Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x28 plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L7954` `05:53:22.919Z` (`00 03 28 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=0`, `tag=0x0100000c`, `nblocks=1`, `alloc_sz=21904` (`0x5590`), `actual_sz=21901` (`0x558d` = `121×181`)
  - **Hex (52 B):** `00 01 28 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 00 01 00 00 0c 00 00 00 01 00 00 55 90 00 00 55 8d 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#128`** `L7958` `05:53:22.923Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x0d plen=40`) | **DTM CTRL** (`op=4`, `tx=6`) | ACK `L7963` `05:53:22.923Z` (`01 03 0d 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=6`, `tag=0x0100000c`, `size=21904` (`0x5590`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 0d 00 00 00 00 28 00 00 00 04 00 00 00 06 00 00 00 00 00 00 00 18 01 00 00 0c 00 00 55 90 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#129`** `L7966` `05:53:22.926Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x07 plen=21904`) | **DTM DATA** (`typ=2`, `len=21904`) | ACK `L7968` `05:53:22.927Z` (`02 03 07 00 00005590`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`21904` bytes (`0x5590`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 07 00 00 00 55 90`
- **`[EP 0x82 BULK STREAM]`** `L7973–L8999` `05:53:22.929Z`–`05:53:22.935Z` `SCAN→HOST` **21,904 B (`0x5590`)** in **2 URB(s)** (`16384+5520`)
  - Payload truncated: head=`f0 ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ...`, tail=`... ff ff ff ff ff ff ff ff ff ff ff ff ff c9 9c cc`
- **`#130`** `L9345` `05:53:22.938Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x0e plen=32`) | **DTM CTRL** (`op=6`, `tx=6`) | ACK `L9350` `05:53:22.938Z` (`01 03 0e 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=6`, `tag=0x0100000c`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 0e 00 00 00 00 20 00 00 00 06 00 00 00 06 00 00 00 00 00 00 00 10 01 00 00 0c 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#131`** `L9353` `05:53:22.941Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x07 plen=20`) | **DTM CTRL** (`op=5`, `tx=6`) | ACK `L9356` `05:53:22.942Z` (`01 03 07 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=6`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 07 00 00 00 00 14 00 00 00 05 00 00 00 06 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#132`** `L9360` `05:53:22.975Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x2f plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L9364` `05:53:22.975Z` (`00 03 2f 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 2f 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#133`** `L9367` `05:53:22.977Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x29 plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L9372` `05:53:22.977Z` (`00 03 29 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=0`, `tag=0x0100000d`, `nblocks=1`, `alloc_sz=21904` (`0x5590`), `actual_sz=21901` (`0x558d` = `121×181`)
  - **Hex (52 B):** `00 01 29 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 00 01 00 00 0d 00 00 00 01 00 00 55 90 00 00 55 8d 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#134`** `L9376` `05:53:22.980Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x0f plen=40`) | **DTM CTRL** (`op=4`, `tx=7`) | ACK `L9381` `05:53:22.980Z` (`01 03 0f 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=7`, `tag=0x0100000d`, `size=21904` (`0x5590`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 0f 00 00 00 00 28 00 00 00 04 00 00 00 07 00 00 00 00 00 00 00 18 01 00 00 0d 00 00 55 90 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#135`** `L9384` `05:53:22.982Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x08 plen=21904`) | **DTM DATA** (`typ=2`, `len=21904`) | ACK `L9386` `05:53:22.982Z` (`02 03 08 00 00005590`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`21904` bytes (`0x5590`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 08 00 00 00 55 90`
- **`[EP 0x82 BULK STREAM]`** `L9391–L10417` `05:53:22.984Z`–`05:53:22.991Z` `SCAN→HOST` **21,904 B (`0x5590`)** in **2 URB(s)** (`16384+5520`)
  - Payload truncated: head=`f4 ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ...`, tail=`... ff ff ff ff ff ff ff ff ff ff ff ff ff c9 9c cc`
- **`#136`** `L10763` `05:53:22.994Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x10 plen=32`) | **DTM CTRL** (`op=6`, `tx=7`) | ACK `L10768` `05:53:22.994Z` (`01 03 10 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=7`, `tag=0x0100000d`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 10 00 00 00 00 20 00 00 00 06 00 00 00 07 00 00 00 00 00 00 00 10 01 00 00 0d 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#137`** `L10771` `05:53:22.996Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x08 plen=20`) | **DTM CTRL** (`op=5`, `tx=7`) | ACK `L10774` `05:53:22.996Z` (`01 03 08 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=7`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 08 00 00 00 00 14 00 00 00 05 00 00 00 07 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#138`** `L10778` `05:53:22.996Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x2a plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L10785` `05:53:22.998Z` (`00 03 2a 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=2`, `cy=[12 01 10 14 52 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0c:32→52, +0x3b:01→02
  - **Hex (84 B):** `00 01 2a 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 14 52 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 02 00 00 00 02 00 00 00 01`
- **`#139`** `L10789` `05:53:22.998Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x2b plen=36`) | 0x711b `FRAME_EXECUTION_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=28`) | ACK `L10794` `05:53:23.001Z` (`00 03 2b 00 00000024`)
  - **Decoded:** `FRAME_EXECUTION` reply: `status=0`, `u32=[0, 1, 0, 0, 0]`
  - **Hex (44 B):** `00 01 2b 00 00 00 00 24 32 01 31 01 71 1b 00 1c 32 01 31 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#140`** `L10797` `05:53:23.046Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x30 plen=12`) | 0x3109 `GET_RTSCAN_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L10801` `05:53:23.046Z` (`00 03 30 00 0000000c`)
  - **Decoded:** `GET_RTSCAN`: poll for next 121×181 real-time strip buffer
  - **Hex (20 B):** `00 01 30 00 00 00 00 0c 31 01 32 01 31 09 00 04 31 01 32 01`
- **`#141`** `L10804` `05:53:23.049Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x2c plen=44`) | 0x7109 `GET_RTSCAN_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=36`) | ACK `L10810` `05:53:23.052Z` (`00 03 2c 00 0000002c`)
  - **Decoded:** `GET_RTSCAN` reply: `status=0`, `tag=0x0100000f`, `nblocks=1`, `alloc_sz=21904` (`0x5590`), `actual_sz=21901` (`0x558d` = `121×181`)
  - **Hex (52 B):** `00 01 2c 00 00 00 00 2c 32 01 31 01 71 09 00 24 32 01 31 01 00 00 00 00 01 00 00 0f 00 00 00 01 00 00 55 90 00 00 55 8d 00 00 00 00 00 00 00 00 00 00 00 00`
- **`#142`** `L10813` `05:53:23.055Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x11 plen=40`) | **DTM CTRL** (`op=4`, `tx=8`) | ACK `L10818` `05:53:23.055Z` (`01 03 11 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=8`, `tag=0x0100000f`, `size=21904` (`0x5590`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 11 00 00 00 00 28 00 00 00 04 00 00 00 08 00 00 00 00 00 00 00 18 01 00 00 0f 00 00 55 90 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#143`** `L10821` `05:53:23.058Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x09 plen=21904`) | **DTM DATA** (`typ=2`, `len=21904`) | ACK `L10823` `05:53:23.058Z` (`02 03 09 00 00005590`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`21904` bytes (`0x5590`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 09 00 00 00 55 90`
- **`[EP 0x82 BULK STREAM]`** `L10828–L11854` `05:53:23.060Z`–`05:53:23.066Z` `SCAN→HOST` **21,904 B (`0x5590`)** in **2 URB(s)** (`16384+5520`)
  - Payload truncated: head=`ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ...`, tail=`... ff ff ff ff ff ff ff ff ff ff ff ff ff c9 9c cc`
- **`#144`** `L12200` `05:53:23.084Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x12 plen=32`) | **DTM CTRL** (`op=6`, `tx=8`) | ACK `L12205` `05:53:23.084Z` (`01 03 12 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=8`, `tag=0x0100000f`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 12 00 00 00 00 20 00 00 00 06 00 00 00 08 00 00 00 00 00 00 00 10 01 00 00 0f 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#145`** `L12208` `05:53:23.089Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x09 plen=20`) | **DTM CTRL** (`op=5`, `tx=8`) | ACK `L12212` `05:53:23.095Z` (`01 03 09 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=8`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 09 00 00 00 00 14 00 00 00 05 00 00 00 08 00 00 00 00 00 00 00 04 00 00 00 02`

### Cycle 10 — Frame Decision (`0x311d`) & Stop Real-Time Scan (`0x310a`) — Critical Pre-Prescan Transition (`05:53:23.117` – `05:53:23.333`)

- **`#146`** `L12215` `05:53:23.117Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x31 plen=12`) | 0x311d `FRAME_DECISION_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L12219` `05:53:23.117Z` (`00 03 31 00 0000000c`)
  - **Decoded:** `FRAME_DECISION`: lock frame position (`DTC_FRM` -> carrier `5210→7210`, `+0x0b: 14→18`)
  - **Hex (20 B):** `00 01 31 00 00 00 00 0c 31 01 32 01 31 1d 00 04 31 01 32 01`
- **`#147`** `L12222` `05:53:23.175Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x2d plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L12230` `05:53:23.183Z` (`00 03 2d 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=2`, `cy=[12 01 10 14 72 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0c:52→72
  - **Hex (84 B):** `00 01 2d 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 14 72 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 02 00 00 00 02 00 00 00 01`
- **`#148`** `L12233` `05:53:23.283Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x2e plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L12241` `05:53:23.285Z` (`00 03 2e 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=2`, `cy=[12 01 10 18 72 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0b:14→18
  - **Hex (84 B):** `00 01 2e 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 18 72 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 02 00 00 00 02 00 00 00 01`
- **`#149`** `L12244` `05:53:23.285Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x2f plen=28`) | 0x711d `FRAME_DECISION_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=20`) | ACK `L12249` `05:53:23.286Z` (`00 03 2f 00 0000001c`)
  - **Decoded:** `FRAME_DECISION` reply: `status=0`, `a=1`, `b=1`, `pos=0x4d` (`77`)
  - **Hex (36 B):** `00 01 2f 00 00 00 00 1c 32 01 31 01 71 1d 00 14 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 01 00 00 00 4d`
- **`#150`** `L12252` `05:53:23.296Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x32 plen=12`) | 0x310a `RTSCAN_COMPLETION_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L12256` `05:53:23.296Z` (`00 03 32 00 0000000c`)
  - **Decoded:** `RTSCAN_COMPLETION`: stop real-time strip scan (clears `Gsgb_FlgRealTimeScan`)
  - **Hex (20 B):** `00 01 32 00 00 00 00 0c 31 01 32 01 31 0a 00 04 31 01 32 01`
- **`#151`** `L12259` `05:53:23.330Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x30 plen=16`) | 0x710a `RTSCAN_COMPLETION_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L12262` `05:53:23.333Z` (`00 03 30 00 00000010`)
  - **Decoded:** `RTSCAN_COMPLETION` reply: `status=0`
  - **Hex (24 B):** `00 01 30 00 00 00 00 10 32 01 31 01 71 0a 00 08 32 01 31 01 00 00 00 00`

### Cycle 11 — 6-Frame Prescan / Snapshot Sequence (`0x310c` → 6× `0xb10e` + 555,264 B Pulls → `0x710c`) & `0x3106 AF_EXECUTION` (`05:53:23.653` – `05:53:27.527`)

- **`#152`** `L12266` `05:53:23.653Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x33 plen=72`) | 0x310c `PRESCAN_EXECUTION_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=64`) | ACK `L12273` `05:53:23.653Z` (`00 03 33 00 00000048`)
  - **Decoded:** `PRESCAN_EXECUTION`: `job=0x207` (519), `w1=1`, `w2=8`, `w3=0`, `width=241` (0xf1), `height=384` (0x180), `w6=148`, `w7=30`, `w8=1752`, `w9=325`, `mode_bits=0xf` (15), `w11=571`, `w12=30`, `w13=906`, `w14=325` → `241×384×6 = 555,264` B/frame
  - **Hex (80 B):** `00 01 33 00 00 00 00 48 31 01 32 01 31 0c 00 40 31 01 32 01 00 00 02 07 00 00 00 01 00 00 00 08 00 00 00 00 00 00 00 f1 00 00 01 80 00 00 00 94 00 00 00 1e 00 00 06 d8 00 00 01 45 00 00 00 0f 00 00 02 3b 00 00 00 1e 00 00 03 8a 00 00 01 45`
- **`#153`** `L12276` `05:53:24.065Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x31 plen=400`) | 0xb10e `IND_PRESCAN_COMPLETION` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=392`) | ACK `L12303` `05:53:24.070Z` (`00 03 31 00 00000190`)
  - **Decoded:** `PRESCAN_COMPLETION` **Frame #1**: `status=0`, `tag=0x01000016`, `nblocks=1`, `size=555264` (`0x87900` B), `ref=(496, 299, -2)`, `slot_id=0x8015`, `is_last_frame=0`, `film_pos=1647` (`0x066f`)
  - **Hex (408 B, 280-byte zero block compressed):** `00 01 31 00 00 00 01 90` | `32 01 31 01 b1 0e 01 88 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 01 01 00 00 16 00 00 00 01 00 08 79 00 00 08 79 00 00 00 01 f0 00 00 01 2b ff ff ff fe 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` ... `[280× 0x00]` ... `80 15 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 06 6f 00 00`
- **`#154`** `L12307` `05:53:24.076Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x13 plen=40`) | **DTM CTRL** (`op=4`, `tx=9`) | ACK `L12312` `05:53:24.076Z` (`01 03 13 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=9`, `tag=0x01000016`, `size=555264` (`0x87900`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 13 00 00 00 00 28 00 00 00 04 00 00 00 09 00 00 00 00 00 00 00 18 01 00 00 16 00 08 79 00 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#155`** `L12315` `05:53:24.078Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x0a plen=555264`) | **DTM DATA** (`typ=2`, `len=555264`) | ACK `L12317` `05:53:24.078Z` (`02 03 0a 00 00087900`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`555264` bytes (`0x87900`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 0a 00 00 08 79 00`
- **`[EP 0x82 BULK STREAM]`** `L12322–L46180` `05:53:24.080Z`–`05:53:24.290Z` `SCAN→HOST` **555,264 B (`0x87900`)** in **34 URB(s)** (`33×16384+14592`)
  - Payload truncated: head=`4b 03 54 03 5f 03 63 03 b3 03 a1 03 36 03 7c 03 dc 03 55 03 7e 03 8c 03 57 03 36 03 66 03 52 03 ...`, tail=`... 56 02 a0 02 36 02 48 02 96 02 42 02 51 02 a2 02`
- **`#156`** `L47093` `05:53:24.296Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x14 plen=32`) | **DTM CTRL** (`op=6`, `tx=9`) | ACK `L47098` `05:53:24.296Z` (`01 03 14 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=9`, `tag=0x01000016`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 14 00 00 00 00 20 00 00 00 06 00 00 00 09 00 00 00 00 00 00 00 10 01 00 00 16 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#157`** `L47101` `05:53:24.298Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x0a plen=20`) | **DTM CTRL** (`op=5`, `tx=9`) | ACK `L47104` `05:53:24.298Z` (`01 03 0a 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=9`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 0a 00 00 00 00 14 00 00 00 05 00 00 00 09 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#158`** `L47108` `05:53:24.708Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x32 plen=400`) | 0xb10e `IND_PRESCAN_COMPLETION` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=392`) | ACK `L47135` `05:53:24.711Z` (`00 03 32 00 00000190`)
  - **Decoded:** `PRESCAN_COMPLETION` **Frame #2**: `status=0`, `tag=0x01000019`, `nblocks=1`, `size=555264` (`0x87900` B), `ref=(496, 299, -2)`, `slot_id=0x801b`, `is_last_frame=0`, `film_pos=1991` (`0x07c7`)
  - **Hex (408 B, 280-byte zero block compressed):** `00 01 32 00 00 00 01 90` | `32 01 31 01 b1 0e 01 88 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 02 01 00 00 19 00 00 00 01 00 08 79 00 00 08 79 00 00 00 01 f0 00 00 01 2b ff ff ff fe 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` ... `[280× 0x00]` ... `80 1b 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 07 c7 00 00`
- **`#159`** `L47139` `05:53:24.716Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x15 plen=40`) | **DTM CTRL** (`op=4`, `tx=10`) | ACK `L47144` `05:53:24.716Z` (`01 03 15 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=10`, `tag=0x01000019`, `size=555264` (`0x87900`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 15 00 00 00 00 28 00 00 00 04 00 00 00 0a 00 00 00 00 00 00 00 18 01 00 00 19 00 08 79 00 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#160`** `L47147` `05:53:24.717Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x0b plen=555264`) | **DTM DATA** (`typ=2`, `len=555264`) | ACK `L47150` `05:53:24.719Z` (`02 03 0b 00 00087900`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`555264` bytes (`0x87900`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 0b 00 00 08 79 00`
- **`[EP 0x82 BULK STREAM]`** `L47154–L81012` `05:53:24.721Z`–`05:53:24.927Z` `SCAN→HOST` **555,264 B (`0x87900`)** in **34 URB(s)** (`33×16384+14592`)
  - Payload truncated: head=`34 03 89 03 b4 03 87 03 c8 03 98 03 68 03 99 03 c1 03 55 03 76 03 63 03 4c 03 ac 03 7e 03 38 03 ...`, tail=`... 4e 02 87 02 3b 02 48 02 88 02 45 02 56 02 9c 02`
- **`#161`** `L81925` `05:53:24.932Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x16 plen=32`) | **DTM CTRL** (`op=6`, `tx=10`) | ACK `L81930` `05:53:24.932Z` (`01 03 16 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=10`, `tag=0x01000019`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 16 00 00 00 00 20 00 00 00 06 00 00 00 0a 00 00 00 00 00 00 00 10 01 00 00 19 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#162`** `L81933` `05:53:24.934Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x0b plen=20`) | **DTM CTRL** (`op=5`, `tx=10`) | ACK `L81937` `05:53:24.935Z` (`01 03 0b 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=10`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 0b 00 00 00 00 14 00 00 00 05 00 00 00 0a 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#163`** `L81940` `05:53:25.350Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x33 plen=400`) | 0xb10e `IND_PRESCAN_COMPLETION` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=392`) | ACK `L81967` `05:53:25.355Z` (`00 03 33 00 00000190`)
  - **Decoded:** `PRESCAN_COMPLETION` **Frame #3**: `status=0`, `tag=0x0100001c`, `nblocks=1`, `size=555264` (`0x87900` B), `ref=(496, 299, -2)`, `slot_id=0x8021`, `is_last_frame=0`, `film_pos=2337` (`0x0921`)
  - **Hex (408 B, 280-byte zero block compressed):** `00 01 33 00 00 00 01 90` | `32 01 31 01 b1 0e 01 88 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 03 01 00 00 1c 00 00 00 01 00 08 79 00 00 08 79 00 00 00 01 f0 00 00 01 2b ff ff ff fe 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` ... `[280× 0x00]` ... `80 21 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 09 21 00 00`
- **`#164`** `L81971` `05:53:25.360Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x17 plen=40`) | **DTM CTRL** (`op=4`, `tx=11`) | ACK `L81976` `05:53:25.360Z` (`01 03 17 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=11`, `tag=0x0100001c`, `size=555264` (`0x87900`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 17 00 00 00 00 28 00 00 00 04 00 00 00 0b 00 00 00 00 00 00 00 18 01 00 00 1c 00 08 79 00 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#165`** `L81979` `05:53:25.361Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x0c plen=555264`) | **DTM DATA** (`typ=2`, `len=555264`) | ACK `L81982` `05:53:25.363Z` (`02 03 0c 00 00087900`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`555264` bytes (`0x87900`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 0c 00 00 08 79 00`
- **`[EP 0x82 BULK STREAM]`** `L81986–L115844` `05:53:25.364Z`–`05:53:25.572Z` `SCAN→HOST` **555,264 B (`0x87900`)** in **34 URB(s)** (`33×16384+14592`)
  - Payload truncated: head=`3b 03 6e 03 89 03 2d 03 77 03 ab 03 52 03 63 03 a7 03 42 03 7a 03 62 03 28 03 7e 03 80 03 18 03 ...`, tail=`... 55 02 a5 02 36 02 48 02 93 02 49 02 5a 02 a6 02`
- **`#166`** `L116757` `05:53:25.577Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x18 plen=32`) | **DTM CTRL** (`op=6`, `tx=11`) | ACK `L116762` `05:53:25.577Z` (`01 03 18 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=11`, `tag=0x0100001c`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 18 00 00 00 00 20 00 00 00 06 00 00 00 0b 00 00 00 00 00 00 00 10 01 00 00 1c 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#167`** `L116765` `05:53:25.579Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x0c plen=20`) | **DTM CTRL** (`op=5`, `tx=11`) | ACK `L116768` `05:53:25.579Z` (`01 03 0c 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=11`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 0c 00 00 00 00 14 00 00 00 05 00 00 00 0b 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#168`** `L116772` `05:53:25.994Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x34 plen=400`) | 0xb10e `IND_PRESCAN_COMPLETION` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=392`) | ACK `L116799` `05:53:25.999Z` (`00 03 34 00 00000190`)
  - **Decoded:** `PRESCAN_COMPLETION` **Frame #4**: `status=0`, `tag=0x0100001f`, `nblocks=1`, `size=555264` (`0x87900` B), `ref=(496, 299, -2)`, `slot_id=0x8027`, `is_last_frame=0`, `film_pos=2683` (`0x0a7b`)
  - **Hex (408 B, 280-byte zero block compressed):** `00 01 34 00 00 00 01 90` | `32 01 31 01 b1 0e 01 88 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 04 01 00 00 1f 00 00 00 01 00 08 79 00 00 08 79 00 00 00 01 f0 00 00 01 2b ff ff ff fe 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` ... `[280× 0x00]` ... `80 27 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 0a 7b 00 00`
- **`#169`** `L116803` `05:53:26.002Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x19 plen=40`) | **DTM CTRL** (`op=4`, `tx=12`) | ACK `L116808` `05:53:26.002Z` (`01 03 19 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=12`, `tag=0x0100001f`, `size=555264` (`0x87900`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 19 00 00 00 00 28 00 00 00 04 00 00 00 0c 00 00 00 00 00 00 00 18 01 00 00 1f 00 08 79 00 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#170`** `L116811` `05:53:26.004Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x0d plen=555264`) | **DTM DATA** (`typ=2`, `len=555264`) | ACK `L116813` `05:53:26.005Z` (`02 03 0d 00 00087900`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`555264` bytes (`0x87900`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 0d 00 00 08 79 00`
- **`[EP 0x82 BULK STREAM]`** `L116818–L150676` `05:53:26.007Z`–`05:53:26.214Z` `SCAN→HOST` **555,264 B (`0x87900`)** in **34 URB(s)** (`33×16384+14592`)
  - Payload truncated: head=`19 03 25 03 34 03 1f 03 40 03 84 03 27 03 13 03 da 03 f2 02 2d 03 77 03 2c 03 1d 03 4d 03 01 03 ...`, tail=`... 2b 02 68 02 16 02 27 02 66 02 24 02 35 02 72 02`
- **`#171`** `L151589` `05:53:26.220Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x1a plen=32`) | **DTM CTRL** (`op=6`, `tx=12`) | ACK `L151594` `05:53:26.220Z` (`01 03 1a 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=12`, `tag=0x0100001f`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 1a 00 00 00 00 20 00 00 00 06 00 00 00 0c 00 00 00 00 00 00 00 10 01 00 00 1f 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#172`** `L151597` `05:53:26.221Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x0d plen=20`) | **DTM CTRL** (`op=5`, `tx=12`) | ACK `L151601` `05:53:26.223Z` (`01 03 0d 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=12`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 0d 00 00 00 00 14 00 00 00 05 00 00 00 0c 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#173`** `L151604` `05:53:26.639Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x35 plen=400`) | 0xb10e `IND_PRESCAN_COMPLETION` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=392`) | ACK `L151631` `05:53:26.642Z` (`00 03 35 00 00000190`)
  - **Decoded:** `PRESCAN_COMPLETION` **Frame #5**: `status=0`, `tag=0x01000022`, `nblocks=1`, `size=555264` (`0x87900` B), `ref=(496, 299, -2)`, `slot_id=0x802d`, `is_last_frame=0`, `film_pos=3030` (`0x0bd6`)
  - **Hex (408 B, 280-byte zero block compressed):** `00 01 35 00 00 00 01 90` | `32 01 31 01 b1 0e 01 88 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 05 01 00 00 22 00 00 00 01 00 08 79 00 00 08 79 00 00 00 01 f0 00 00 01 2b ff ff ff fe 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` ... `[280× 0x00]` ... `80 2d 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 0b d6 00 00`
- **`#174`** `L151635` `05:53:26.647Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x1b plen=40`) | **DTM CTRL** (`op=4`, `tx=13`) | ACK `L151640` `05:53:26.647Z` (`01 03 1b 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=13`, `tag=0x01000022`, `size=555264` (`0x87900`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 1b 00 00 00 00 28 00 00 00 04 00 00 00 0d 00 00 00 00 00 00 00 18 01 00 00 22 00 08 79 00 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#175`** `L151643` `05:53:26.648Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x0e plen=555264`) | **DTM DATA** (`typ=2`, `len=555264`) | ACK `L151645` `05:53:26.648Z` (`02 03 0e 00 00087900`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`555264` bytes (`0x87900`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 0e 00 00 08 79 00`
- **`[EP 0x82 BULK STREAM]`** `L151650–L182430` `05:53:26.651Z`–`05:53:26.841Z` `SCAN→HOST` **507,904 B (`0x7c000`)** in **31 URB(s)** (`30×16384+16384`)
  - Payload truncated: head=`16 03 3a 03 6e 03 55 03 36 03 9a 03 32 03 47 03 70 03 12 03 28 03 81 03 1c 03 1c 03 84 03 1a 03 ...`, tail=`... a6 00 b7 00 e8 00 be 00 d9 00 f7 00 b9 00 dc 00`
- **`#176`** `L183455` `05:53:26.842Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x36 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L185514` `05:53:26.858Z` (`00 03 36 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=3`, `cy=[12 01 10 18 62 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0c:72→62, +0x3b:02→03
  - **Hex (84 B):** `00 01 36 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 18 62 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 03 00 00 00 02 00 00 00 01`
- **`[EP 0x82 BULK STREAM]`** `L183463–L185518` `05:53:26.847Z`–`05:53:26.859Z` `SCAN→HOST` **47,360 B (`0xb900`)** in **3 URB(s)** (`16384+16384+14592`)
  - Payload truncated: head=`ef 00 b0 00 d3 00 e3 00 b5 00 d9 00 f1 00 a6 00 c6 00 ed 00 97 00 af 00 d4 00 a3 00 c5 00 d6 00 ...`, tail=`... 43 02 5f 02 21 02 36 02 58 02 2d 02 46 02 64 02`
- **`#177`** `L186432` `05:53:26.863Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x37 plen=16`) | 0xb11e `IND_FILM_135` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L186435` `05:53:26.864Z` (`00 03 37 00 00000010`)
  - **Decoded:** `FILM_135` indication: `w0=0x8e7d`, `w1=0x0002` (DX/135 film strip end/code info)
  - **Hex (24 B):** `00 01 37 00 00 00 00 10 32 01 31 01 b1 1e 00 08 32 01 31 01 8e 7d 00 02`
- **`#178`** `L186439` `05:53:26.866Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x1c plen=32`) | **DTM CTRL** (`op=6`, `tx=13`) | ACK `L186444` `05:53:26.866Z` (`01 03 1c 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=13`, `tag=0x01000022`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 1c 00 00 00 00 20 00 00 00 06 00 00 00 0d 00 00 00 00 00 00 00 10 01 00 00 22 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#179`** `L186447` `05:53:26.868Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x0e plen=20`) | **DTM CTRL** (`op=5`, `tx=13`) | ACK `L186450` `05:53:26.868Z` (`01 03 0e 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=13`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 0e 00 00 00 00 14 00 00 00 05 00 00 00 0d 00 00 00 00 00 00 00 04 00 00 00 02`
- **`#180`** `L186454` `05:53:26.880Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x38 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L186461` `05:53:26.881Z` (`00 03 38 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=3`, `cy=[12 01 10 18 72 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0c:62→72
  - **Hex (84 B):** `00 01 38 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 18 72 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 03 00 00 00 02 00 00 00 01`
- **`#181`** `L186465` `05:53:27.291Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x39 plen=400`) | 0xb10e `IND_PRESCAN_COMPLETION` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=392`) | ACK `L186492` `05:53:27.296Z` (`00 03 39 00 00000190`)
  - **Decoded:** `PRESCAN_COMPLETION` **Frame #6**: `status=0`, `tag=0x01000025`, `nblocks=1`, `size=555264` (`0x87900` B), `ref=(496, 299, -2)`, `slot_id=0x8033`, `is_last_frame=1`, `film_pos=3377` (`0x0d31`)
  - **Hex (408 B, 280-byte zero block compressed):** `00 01 39 00 00 00 01 90` | `32 01 31 01 b1 0e 01 88 32 01 31 01 00 00 00 00 00 00 00 01 00 00 00 06 01 00 00 25 00 00 00 01 00 08 79 00 00 08 79 00 00 00 01 f0 00 00 01 2b ff ff ff fe 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00` ... `[280× 0x00]` ... `80 33 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 0d 31 00 00`
- **`#182`** `L186496` `05:53:27.296Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x3a plen=28`) | 0x710c `PRESCAN_EXECUTION_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=20`) | ACK `L186501` `05:53:27.301Z` (`00 03 3a 00 0000001c`)
  - **Decoded:** `PRESCAN_EXECUTION` reply (end of prescan pass): `status=0`, `strip_len=0x5909` (`22793`), `w2=0x4d` (`77`), `w3=0x4d` (`77`)
  - **Hex (36 B):** `00 01 3a 00 00 00 00 1c 32 01 31 01 71 0c 00 14 32 01 31 01 00 00 00 00 00 00 59 09 00 00 00 4d 00 00 00 4d`
- **`#183`** `L186504` `05:53:27.303Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x1d plen=40`) | **DTM CTRL** (`op=4`, `tx=14`) | ACK `L186509` `05:53:27.303Z` (`01 03 1d 00 00000028`)
  - **Decoded:** `DTM_READ_REQ` (op=4): `tx=14`, `tag=0x01000025`, `size=555264` (`0x87900`), `nblocks=1`, `block=1`, `lch=2`, `flag=2`
  - **Hex (48 B):** `01 01 1d 00 00 00 00 28 00 00 00 04 00 00 00 0e 00 00 00 00 00 00 00 18 01 00 00 25 00 08 79 00 00 00 00 01 00 00 00 01 00 00 00 02 00 00 00 02`
- **`#184`** `L186512` `05:53:27.303Z` `SCAN→HOST` `EP 0x84` (`ch=2 typ=2 seq=0x0f plen=555264`) | **DTM DATA** (`typ=2`, `len=555264`) | ACK `L186515` `05:53:27.308Z` (`02 03 0f 00 00087900`)
  - **Decoded:** `DTM_DATA_STREAM_HDR` (ch=2, typ=2 on `EP 0x84`): announces **`555264` bytes (`0x87900`)** streaming next on `EP 0x82`
  - **Hex (8 B):** `02 02 0f 00 00 08 79 00`
- **`#185`** `L186518` `05:53:27.308Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x34 plen=36`) | 0x3106 `AF_EXECUTION_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=28`) | ACK `L186524` `05:53:27.308Z` (`00 03 34 00 00000024`)
  - **Decoded:** `AF_EXECUTION`: `sk_inf=0x3a` (58), `mode_bits=0xf` (15), `w2=1`, `frame=6`, `w4=0`, `w5=0`
  - **Hex (44 B):** `00 01 34 00 00 00 00 24 31 01 32 01 31 06 00 1c 31 01 32 01 00 00 00 3a 00 00 00 0f 00 00 00 01 00 00 00 06 00 00 00 00 00 00 00 00`
- **`[EP 0x82 BULK STREAM]`** `L186526–L203969` `05:53:27.310Z`–`05:53:27.421Z` `SCAN→HOST` **294,912 B (`0x48000`)** in **18 URB(s)** (`17×16384+16384`)
  - Payload truncated: head=`fb 02 00 03 1c 03 07 03 2c 03 5c 03 f4 02 0d 03 63 03 06 03 0b 03 69 03 fd 02 f8 02 2b 03 ef 02 ...`, tail=`... a6 00 c5 00 ac 00 b3 00 d7 00 94 00 a1 00 ba 00`
- **`#186`** `L204994` `05:53:27.422Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x3b plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L205002` `05:53:27.427Z` (`00 03 3b 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=3`, `cy=[12 01 10 18 92 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0c:72→92
  - **Hex (84 B):** `00 01 3b 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 18 92 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 03 00 00 00 02 00 00 00 01`
- **`[EP 0x82 BULK STREAM]`** `L205006–L220396` `05:53:27.427Z`–`05:53:27.518Z` `SCAN→HOST` **260,352 B (`0x3f900`)** in **16 URB(s)** (`15×16384+14592`)
  - Payload truncated: head=`8f 00 9a 00 b3 00 8e 00 99 00 b8 00 96 00 9e 00 bc 00 a4 00 b4 00 e4 00 ac 00 c5 00 e5 00 d9 00 ...`, tail=`... 29 02 3d 02 0a 02 21 02 34 02 19 02 2c 02 40 02`
- **`#187`** `L221309` `05:53:27.526Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x1e plen=32`) | **DTM CTRL** (`op=6`, `tx=14`) | ACK `L221314` `05:53:27.526Z` (`01 03 1e 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=14`, `tag=0x01000025`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 1e 00 00 00 00 20 00 00 00 06 00 00 00 0e 00 00 00 00 00 00 00 10 01 00 00 25 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#188`** `L221317` `05:53:27.527Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x0f plen=20`) | **DTM CTRL** (`op=5`, `tx=14`) | ACK `L221320` `05:53:27.527Z` (`01 03 0f 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=14`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 0f 00 00 00 00 14 00 00 00 05 00 00 00 0e 00 00 00 00 00 00 00 04 00 00 00 02`

### Cycle 12 — VMware Throttle Window (6 Full-Resolution Fine Scans) & Final Bulk Release (`05:53:30.489` – `05:55:03.010`)

- **`[VMWARE LOG THROTTLED]`** `L221324` `05:53:30.489Z` → `05:55:03.006Z` (**92.5 s gap**): VMware suppressed `vmware.log` writes during high-rate USB bulk transfers for the **6 full-resolution fine scans**.
  - **Deduced traffic across gap (from sequence counters):** `ch=0` host `seq 0x34→0x3b` (**+7** EDB messages, e.g., 6× `0x3110 FINESCAN_EXECUTION` + `0x3106` completion/control); `ch=0` scanner `seq 0x3b→0x43` (**+8** messages); `ch=1` DTM `tx 0x0e→0x2c` (**+30 bulk transfers** = 5 transfers/frame; final handle `0x01000031`).
- **`[EP 0x82 UNTHROTTLED TAIL]`** `L221325–L221516` `05:55:03.006Z` `SCAN→HOST` — Logging resumed mid-URB at offset `0x2b70..0x376f` (**3,072 B** captured of final `14,192 B` URB for handle `0x01000031`); 16-bit LE RGB values `57..306` (`0` values > 1023, identical 10-bit-in-u16-LE format).
- **`#189`** `L221517` `05:55:03.009Z` `HOST→SCAN` `EP 0x03` (`ch=1 typ=1 seq=0x5a plen=32`) | **DTM CTRL** (`op=6`, `tx=44`) | ACK `L221522` `05:55:03.009Z` (`01 03 5a 00 00000020`)
  - **Decoded:** `DTM_RELEASE_REQ` (op=6): `tx=44`, `tag=0x01000031`, `nblocks=1`, `block=1`, `lch=2` (commits & frees CMM buffer)
  - **Hex (40 B):** `01 01 5a 00 00 00 00 20 00 00 00 06 00 00 00 2c 00 00 00 00 00 00 00 10 01 00 00 31 00 00 00 01 00 00 00 01 00 00 00 02`
- **`#190`** `L221525` `05:55:03.010Z` `SCAN→HOST` `EP 0x84` (`ch=1 typ=1 seq=0x2d plen=20`) | **DTM CTRL** (`op=5`, `tx=44`) | ACK `L221528` `05:55:03.010Z` (`01 03 2d 00 00000014`)
  - **Decoded:** `DTM_READ_COMPLETE` (op=5): `tx=44`, `status=0`, `val=2`
  - **Hex (28 B):** `01 01 2d 00 00 00 00 14 00 00 00 05 00 00 00 2c 00 00 00 00 00 00 00 04 00 00 00 02`

### Cycle 13 — Film Eject (`0x3119` × 2, `0xb389`) & Session Close (`0x3103 POFFCHK`) (`05:55:03.021` – `05:55:50.441`)

- **`#191`** `L221532` `05:55:03.021Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x3b plen=12`) | 0x3119 `FILMEJECT_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L221536` `05:55:03.021Z` (`00 03 3b 00 0000000c`)
  - **Decoded:** `FILMEJECT`: eject/rewind film strip (`FLM_EJC`; returns gmb root state → 1)
  - **Hex (20 B):** `00 01 3b 00 00 00 00 0c 31 01 32 01 31 19 00 04 31 01 32 01`
- **`#192`** `L221539` `05:55:03.626Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x43 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L221546` `05:55:03.628Z` (`00 03 43 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 14 b2 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0b:18→14, +0x0c:92→b2, +0x3b:03→01
  - **Hex (84 B):** `00 01 43 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 14 b2 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 02 00 00 00 01`
- **`#193`** `L221550` `05:55:03.629Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x44 plen=16`) | 0x7119 `FILMEJECT_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L221554` `05:55:03.631Z` (`00 03 44 00 00000010`)
  - **Decoded:** `FILMEJECT` reply: `status=0`
  - **Hex (24 B):** `00 01 44 00 00 00 00 10 32 01 31 01 71 19 00 08 32 01 31 01 00 00 00 00`
- **`#194`** `L221565` `05:55:09.872Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x3c plen=12`) | 0xb389 `SK_B389_STOP_IND` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L221569` `05:55:09.873Z` (`00 03 3c 00 0000000c`)
  - **Decoded:** Pass-through to `sk0` (`0x3101->0x3301`): idle/stop engine
  - **Hex (20 B):** `00 01 3c 00 00 00 00 0c 31 01 32 01 b3 89 00 04 31 01 33 01`
- **`#195`** `L221572` `05:55:09.879Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x3d plen=12`) | 0x3119 `FILMEJECT_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L221576` `05:55:09.879Z` (`00 03 3d 00 0000000c`)
  - **Decoded:** `FILMEJECT`: eject/rewind film strip (`FLM_EJC`; returns gmb root state → 1)
  - **Hex (20 B):** `00 01 3d 00 00 00 00 0c 31 01 32 01 31 19 00 04 31 01 32 01`
- **`#196`** `L221579` `05:55:09.900Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x45 plen=16`) | 0x7119 `FILMEJECT_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L221582` `05:55:09.903Z` (`00 03 45 00 00000010`)
  - **Decoded:** `FILMEJECT` reply: `status=0`
  - **Hex (24 B):** `00 01 45 00 00 00 00 10 32 01 31 01 71 19 00 08 32 01 31 01 00 00 00 00`
- **`#197`** `L221586` `05:55:10.305Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x46 plen=76`) | 0xb105 `IND_STATE` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=68`) | ACK `L221593` `05:55:10.307Z` (`00 03 46 00 0000004c`)
  - **Decoded:** `IND_STATE`: `gmb_root=1`, `cy=[12 01 10 04 02 10]`, `sk0(26/28/2c/2e)=[0000/0001/0001/0001]`, `tail=[2,1]` | Δ: +0x0b:14→04, +0x0c:b2→02
  - **Hex (84 B):** `00 01 46 00 00 00 00 4c 32 01 31 01 b1 05 00 44 32 01 31 01 00 00 00 00 12 01 10 04 02 10 00 00 ff ff 00 0e 10 60 50 06 00 52 00 00 ff ff 00 00 33 01 32 01 00 01 00 00 00 01 00 00 00 01 00 01 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 02 00 00 00 01`
- **`#198`** `L221597` `05:55:50.356Z` `HOST→SCAN` `EP 0x03` (`ch=0 typ=1 seq=0x3e plen=12`) | 0x3103 `POFFCHK_REQ` | 0x3101 (ScanMain) → 0x3201 (gmb_main) (`mlen=4`) | ACK `L221601` `05:55:50.356Z` (`00 03 3e 00 0000000c`)
  - **Decoded:** `POFFCHK`: power-off / close scanner session (`Cy END` + `Sk END`)
  - **Hex (20 B):** `00 01 3e 00 00 00 00 0c 31 01 32 01 31 03 00 04 31 01 32 01`
- **`#199`** `L221604` `05:55:50.439Z` `SCAN→HOST` `EP 0x84` (`ch=0 typ=1 seq=0x47 plen=16`) | 0x7103 `POFFCHK_RES` | 0x3201 (gmb_main) → 0x3101 (ScanMain) (`mlen=8`) | ACK `L221607` `05:55:50.441Z` (`00 03 47 00 00000010`)
  - **Decoded:** `POFFCHK` reply: `status=0`
  - **Hex (24 B):** `00 01 47 00 00 00 00 10 32 01 31 01 71 03 00 08 32 01 31 01 00 00 00 00`

## 5. Coverage Verification Summary

- `EP0` Control transfers documented: **28 / 28**
- `EP 0x03`/`0x84` Non-ACK frames documented: **199 / 199**
- `EP 0x03`/`0x84` Transport ACKs (`typ=03`) matched 1:1: **199 / 199**
- `EP 0x84` USB-reboot abort URBs (`status=4`) documented: **2 / 2**
- `EP 0x82` Bulk data URBs accounted for: **217 / 217** (13 complete objects + 1 unthrottled tail)
