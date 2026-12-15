# Fujifilm Frontier SP500 ("Luke"): USB protocol specification (Phase 0, updated in Phase 1)

This was reconstructed from the Frontier XP software and the scanner firmware image found in the Frontier VM. None of those binaries are in this repo. The sources are listed in §0.

Every statement carries one tag:

- **[CODE]** means it was read from disassembly or decompilation. The function or address is cited.
- **[DATA]** means it was read from a file. The file is cited.
- **[ESTIMATE]** means it is inferred and must be confirmed on hardware. Each one has a validation step in ARCHITECTURE.md §6.

UNKNOWN means we could not determine it at all. The entry then says how to find out.

## 0. Sources (referenced by path only, never committed)

| Artifact | Path in VM image | md5 |
|---|---|---|
| ScanMain.exe | `C:\Fujifilm\...\ScanMain.exe` (`$SP500_SCANMAIN`) | 4f645a6101ac2e76260b912691e84964 |
| LukeUsbDrv.sys (WDM bulk driver, "NcBulk", 2005‑09‑05) | `D:\Fujifilm\Frontier\TOOL\UsbForScanner\` | a642ef763aefe842ddf1dbd2a95ce2ac |
| LukeUsbDp.exe (lch dispatcher) | Frontier bin | ad775b5fbe71b5c8e9af206cb252f796 |
| LukeUsbApi.dll (client API) | Frontier bin | 54e8185d0a1ce8ba10310e8e2aabbab3 |
| nnSystem_PC.exe (nn router, USB gateway, scansdlt) | Frontier bin | 79654403238ced83944e01dc6c51c254 |
| Ez2DtmApp.exe (bulk data transfer manager) | Frontier bin | 4e2fbfada1f201bb01d9327c6e3c2cd8 |
| Ez2LoaderPc.dll (firmware download client) | Frontier bin | 7e65dbbbd1a5fd8d02b7e58e160cc47a |
| PPC25 firmware `.cbf`, unpacked to a VxWorks 5.4.2 PowerPC image loaded at 0x10000 (`fw` below) | `D:\Fujifilm\...\PPC25*.cbf` | n/a (see findings FIRMWARE_CBF.md) |
| LUKEUSBDRV.INF | `C:\WINDOWS\inf\` | n/a |
| SYSTEM registry hive | `C:\WINDOWS\system32\config\SYSTEM` | n/a |

Firmware addresses (`fw 0x…`) are virtual addresses in the unpacked PPC image. The symbol names come from the VxWorks symbol table embedded in the image.

## 1. Transport

| Item | Value | Tag |
|---|---|---|
| Bus | USB 2.0, **High‑Speed required** | [CODE] LukeUsbDp FUN_004044c0 returns 480 only if pipe‑1 wMaxPacketSize = 512; FUN_00401740 logs error 0x1c26 otherwise |
| VID / PID | **0x04CB / 0x6121** | [DATA] INF `USB\VID_04CB&PID_6121`; hive `Enum\USB\Vid_04cb&Pid_6121` (4 instances); fw device descriptor @ fw 0x167428 |
| bcdDevice | 0x0100 | [DATA] hive `Rev_0100`, descriptor |
| Re‑enumeration after firmware load | **none**: the only PID ever seen | [DATA] hive |
| Device class | FF/00/FF; interface FF/00/00 | [DATA] descriptor, hive CompatibleIDs `USB\Class_ff&SubClass_00&Prot_00` |
| EP0 max packet | 64 | [DATA] descriptor |
| String descriptors | none (iManufacturer = iProduct = iSerial = 0); LangID 0x0409 present | [DATA] |
| Config | 1 configuration, total length 0x35, self‑powered (0xC0), bMaxPower = 1 (2 mA) | [DATA] fw 0x167428 (HS), 0x167484 (FS) |
| Setup class GUID | {EB40A4CF-0404-44CE-AD40-C749C227E3F9}, "USB Scanner Devices (SP500)" | [DATA] INF; [CODE] same GUID used as the device‑interface GUID, LukeUsbDp VA 0x4055f8 |
| XP driver | LukeUsbDrv.sys 1.5.4.22 (DriverVer 09/05/2005), MaximumTransferSize 0x4000 | [DATA] INF |
| Scanner‑side USB controller | PCI 0x136B:0xFF03 on the PPC's PCI bus | [CODE] fw PCI probe |
| Number of scanners per PC | 2 (`FilmScannerLUKE_1/_2`) | [DATA] LUKEON.reg |

The FireWire strings (`1394LchOpen`, 1394Setting.exe) are leftovers from the EZ2/printer code base. They are not part of the SP500 path. [CODE]

### 1.1 Endpoints (interface 0, alt 0)

The pipe index equals the order of the endpoint descriptors. LukeUsbDrv opens `\\?\<devpath>\INTERFACE_0x00\PIPE_0x0N`.

| Pipe | EP | Type | HS / FS max packet | Use | Tag |
|---|---|---|---|---|---|
| 0 | 0x01 | bulk OUT | 512 / 64 | large payload OUT (after lch type‑2 announce) | [DATA] desc, [CODE] LukeUsbDp FUN_00401bb0 |
| 1 | 0x82 | bulk IN | 512 / 64 | large payload IN, read in 1 MiB chunks | [CODE] FUN_00401f90 |
| 2 | 0x03 | bulk OUT | 512 / 64 | lch headers and inline messages OUT | [CODE] |
| 3 | 0x84 | bulk IN | 512 / 64 | lch headers and inline messages IN; reader thread FUN_004029a0 reads ≤ 0x1008 bytes with INFINITE timeout | [CODE] |
| 4 | 0x85 | interrupt IN | 8 / 8, bInterval 8 | **not opened by LukeUsbDp**; purpose UNKNOWN (capture it, see H3) | [DATA]/[CODE] |

**Zero-length packets** [CODE]: at open, LukeUsbDp enables IOCTL 0x220018(1). LukeUsbDrv then appends a ZLP after any OUT transfer whose length is a non-zero multiple of wMaxPacketSize (LukeUsbDrv ~line 1497 of the decompile). The native backend (`src/usb.rs`) does the same.

### 1.2 XP kernel driver IOCTLs (for reference only; WinUSB replaces them)

These are [CODE], from LukeUsbDrv dispatch near 0x12268. Device type is 0x22.

| IOCTL | Meaning |
|---|---|
| 0x220000 | driver version (0x01050905) |
| 0x220004 | GET_DESCRIPTOR (URB function 0x0B; 4‑byte input: type, index, langid) |
| 0x220008 | reset device [ESTIMATE] |
| 0x22000c | abort/reset pipe, by index |
| 0x220010 | get value |
| 0x220018 | zero‑length‑OUT flag / buffer allocation |
| 0x22001c | version string |
| 0x220020 | USBDI version |
| 0x220024 | 1‑byte op |
| 0x220028 | 2‑byte op |
| 0x220030 | device state |
| 0x222100 + 0x222104 | vendor control transfer: an 8‑byte setup packet followed by data |

The logical protocol never needs vendor control requests. [CODE] No control‑transfer call appears on the LukeUsbDp lch path. Whether the firmware download uses them is UNKNOWN; see §4.

## 2. Layer 1: logical channels ("lch")

Four logical channels (0–3) are multiplexed over pipes 0–3. [CODE] PC side: LukeUsbDp FUN_00401bb0 (write) and FUN_00401f90 (read). Device side: fw gCtlUsbInit 0x236b8 and gCtlUsbTask 0x23be4, which use the same 0x1008 buffer, 4 lch and header types 1/2/3.

### 2.1 Header (8 bytes, on pipe 2 / pipe 3)

```
byte 0   lch index 0..3
byte 1   type
byte 2   sequence number (per channel, incremented by the sender for each message, wraps at 8 bits)
byte 3   0
byte 4-7 length, big-endian u32
```

| Type | Meaning | Tag |
|---|---|---|
| 1 | Inline: payload (≤ 0x1000 bytes) follows the header in the **same** bulk transfer | [CODE] |
| 2 | Large announce: payload of `length` bytes follows on the data pipe once the peer acks | [CODE] |
| 3 | Ack: `length` echoes the accepted byte count; `seq` echoes the message | [CODE] |
| 4 | Ack, receiver buffer smaller than the message (truncated); the PC maps it to 0x21200014 | [CODE] |
| 5 | "waiting": an internal LukeUsbDp state; whether it is seen on the wire is UNKNOWN | [CODE]/[ESTIMATE] |
| 6 | handled in the LukeUsbDp switch; meaning UNKNOWN | [CODE] |

### 2.2 Sequences [CODE]

These come from FUN_00401bb0 / FUN_00401f90.

- **Write, len ≤ 0x1000:** send `hdr(type 1)+payload` on pipe 2, then wait on pipe 3 for `hdr(type 3, same lch, same seq)`.
- **Write, len > 0x1000** (maximum 0x2000000): send `hdr(type 2)` on pipe 2, wait for the type‑3 ack, then send the payload raw on pipe 0.
- **Read:** the pipe‑3 reader gets a header.
  - On type 1 it copies the payload and answers type 3 (or type 4 if the buffer is smaller), echoing the length.
  - On type 2 it answers with an ack, then reads `length` bytes from pipe 1 in chunks of 0x100000.
  - The timeout is `len/((speed·0x4000)/480) + 0x1450` ms, with speed = 480.

### 2.3 Channel assignment [CODE]

| lch | Use | PC opener | Device opener |
|---|---|---|---|
| 0 | EDB messages (§3) | nnSystem_PC FUN_0040aa60 `LUKE_USBLchOpen(0,…)` | fw myDevOpen 0x299dc (UsbGway) |
| 1 | DTM control (§6) | Ez2DtmApp `LUKE_USBLchOpen(1,…)` | fw GDTM_Initialize 0x497c0 (+0x238 = 1) |
| 2 | DTM data, "low" | Ez2DtmApp `LUKE_USBLchOpen(2,…)` | fw GDTM (+0x398 = 2) |
| 3 | DTM data, "high" | not opened by Ez2DtmApp | fw GDTM (+0x4c4 = 3) |

### 2.4 PC API error codes [CODE] (LukeUsbApi / LukeUsbDp)

| Code | Meaning |
|---|---|
| 0x21200001 | bad lch |
| 0x21200003 | already open |
| 0x21200004 | disconnected |
| 0x21200005 | not open |
| 0x21200009 | short read |
| 0x2120000c | cancelled |
| 0x2120000d | timeout |
| 0x21200014 | short ack (type 4) |
| 0x21200016 | parameter error |

`LUKE_USBDpIsTargetStartup(lch, ms)` polls whether the device has opened its side of the channel.

## 3. Layer 2: EDB messages ("nn system v2.1") on lch 0

### 3.1 Frame [CODE]

```
u16 sid   source object id
u16 did   destination object id
u16 ec    event code
u16 len   payload length
u8  vp[len]
padding to a multiple of 4: total = (len + 0xb) & ~3
```

- **Byte order: big‑endian on the wire.** [CODE] On the PC, nnSystem_PC FUN_0040aaf0 copies the EDB and calls FUN_0040a280(buf, 8), a 16‑bit swap of the 8‑byte header, before `LUKE_USBLchWrite`. FUN_0040ac30 swaps the header back after `LUKE_USBLchRead`. On the device, fw myDevWrite 0x29b40 and argwUsbGway_receive 0x296e0 read ≤ 0x1000 bytes and use them natively.
- **The payload is not swapped by the gateway.** [CODE] Application payloads are swapped per ec inside ScanMain (§5.1). The nn‑router payloads (ec 0x1020, 0x1021, 0x9020, 0x9021) are swapped as u16 arrays by the gateway (FUN_0040a2f0).
- **Response:** `ec_resp = (ec_req & 0x3fff) | 0x4000`. [CODE] fw repedb
- **Indication:** `(ec & 0xc000) == 0x8000`. [CODE] fw; PC FUN_0040a2b0
- ec 0x0001 means task start and 0x0002 means task terminate. [CODE] nnSystem FUN_00409220; fw nn objects

### 3.2 Gateway / routing ECs

| ec | Meaning | Tag |
|---|---|---|
| 0x1020 | resolve route: payload is a 0‑terminated u16 list of oids; the receiving gateway handles it in nnRoute_resolveRoute | [CODE] fw argwUsbGway_receive; PC FUN_0040a7b0 / FUN_00409220 |
| 0x1021 | notify route (nnRoute_notifyRoute) | [CODE] |
| 0x1022 | route‑internal; filtered out by PC FUN_0040a2b0 | [CODE] |
| 0x3061 → 0x7061 | USBGW ENTRY: register for connection state; ScanMain sends `(did 0x1053, len 0xc)` | [CODE] ScanMain; fw UsbGway |
| 0xb062 / 0xb063 | USB connection state indication | [CODE] |
| 0x8001 / 0x8002 | PC gateway open / close (local only) | [CODE] |
| 0x9020 / 0x9021 | forward with u16‑swapped payload | [CODE] |
| 0x9022 | forward a referenced EDB (pointer in vp); sent only if its did is not local | [CODE] |
| 0x8020 | nn send error notification | [CODE] fw edb_notifySendError |

### 3.2a Link-up (Phase 1 result)

- **There is no lch-level USB handshake.** `LUKE_USBDpIsTargetStartup` is purely local: LukeUsbDp FUN_00404490 checks the device handle and DeviceIoControl 0x220030 (device state). Opening an lch (IOCTL 0x310000) sends nothing on the wire. [CODE]
- **USBGW ENTRY 0x3061 is local to the PC gateway** (did 0x1053). Payload +4 u32 mode (1 = register), +8 u16 oid. The PC gateway answers locally with 0xb062 {gw oid, oid, u32 state}. It is never sent over USB. [CODE] nnSystem_PC FUN_0040a590
- **nn routing on the wire** [CODE]:
  - The PC router sends **0x9020** (indication form of 0x1020, "resolve route") with payload `{u16 oid, u16 0}` to gateways when it does not know a destination.
  - **0x9021** (0x1021, "notify route") carries `{u16 oid, 0}` or a 0-terminated oid list.
  - The PC gateway (FUN_0040a2f0) u16-swaps the payload (so BE on the wire) and writes the EDB as is.
  - Firmware argwUsbGway_receive 0x296e0 masks the indication bit. 0x1020 → nnRoute_resolveRoute (sedb(gw, 2, 0x9010, list)). 0x1021 → nnRoute_notifyRoute (edb 0x9011 to router oid 2). Anything else is delivered locally. argwUsbGway_dispatch 0x28f9c writes outgoing 0x9020/0x9021 to USB and unwraps 0x9022.
- **Host link-up used by sp500-probe (0.2.2)** — see §3.4/§3.5 for the evidence:
  1. listen passively; the scanner announces its objects by itself (0x9021, 0002 → 3053) only on the first
     connection after power-on [DATA §3.4, §3.7];
  2. send 0x9021 notify {0x3101, 0} (sid 0x0002 = router, did 0x1053 = PC usbgway) [CODE format, DATA: acked];
  3. answer an incoming 0x9020/0x1020 resolve **only for oids the host owns** (0x3101) with 0x9021 {oid,0};
     a resolve for 0xffff is answered with all host oids; everything else (notably 0x1021) gets no answer,
     which is what the fw router itself does when no gateway has the oid [CODE fw FUN_000c2418];
  4. decide the firmware stage (§3.6, §3.7): from the announcement if there was one, otherwise ask
     actively with 0x9020 {ffff}/{3030}/{3201} and the read-only 0x1090;
  5. loader stage: optional read-only 0x1090 to 0x3030 (versions), opt-in 0x1077 to 0x3031 (start app);
  6. application stage: requests 0x3101 → 0x3201.

### 3.3 Object ids (oid) [DATA] fw object table 0x166db0–0x167044

**PC side** [CODE] nnSystem_PC.exe object table 0x40c160 (node prefix 0x10xx) plus ScanMain:

| oid | Object | Notes |
|---|---|---|
| 0x0002 | router | exists on every node; sid of all 0x9020/0x9021 [CODE] |
| 0x1012 / 0x1013 / 0x1014 | adam12 / eve / pingserv | |
| 0x1020 | trcserv | |
| 0x1021 | rtcsrv | **RTC master**; the scanner's rtcsrv (0x3021, args `-rtc=a-w- -master=0x1021`) resolves it periodically [CODE] |
| 0x1033 | scansdlt | firmware download (only on version mismatch) |
| 0x1051 | ipcgway | ScanMain attaches to the router through it |
| 0x1053 | usbgway | PC USB gateway, did of host routing messages |
| 0x3101 | ScanMain (normal) | sid of every request to gmb_main [CODE] |
| 0x3102 | ScanMain maintenance | |

sp500-native implements only 0x3101 (and the router behaviour of 0x0002). It does not implement the
RTC master, so scanner resolves for 0x1021 stay unanswered; they do not block scanning [ESTIMATE, strong:
rtcsrv is a clock-sync service with no reference from gmb_main].

**Scanner side:**

| oid | Object | Role |
|---|---|---|
| 0x3201 | gmb_main | **application entry for all requests** |
| 0x3202 | GMB_IMCR | |
| 0x3c01 | GMB_GTLM | |
| 0x3301 | sk0_main | scan engine |
| 0x3302 | sk0_gia | DSP |
| 0x3303 | sk0_log | |
| 0x3304 | sk0_brg | |
| 0x3305 | Rsc_Satu | |
| 0x3401 | CyMain | carrier |
| 0x3402 | Rsc_Cy | |
| 0x3030 | loader_load | `-b1 -a0xffc00000`, flash at 0xFFC00000 |
| 0x3031 | loader_boot | `-w0`: does not auto-start the application, waits for 0x1077 from the host [CODE] |
| 0x3032 | Cxx_load | |
| 0x3053 | UsbGway | |
| 0x3012 | adam12 | |
| 0x3013 | eve | |
| 0x3014 | pingserv | |
| 0x3020 | trcserv | |
| 0x3021 | rtcsrv | |
| 0x3040 | TestTsk | |

### 3.4 First hardware run (sp500-probe 0.2.0, Dec 2026) [DATA]

Source: the 0.2.0 capture log of the owner's unit (not in the repo). Recorded facts:

- Enumeration as 04CB:6121 at High Speed; WinUSB claim OK. Endpoints: 0x01 bulk OUT 512, 0x82 bulk IN 512,
  0x03 bulk OUT 512, 0x84 bulk IN 512, 0x85 interrupt IN 8 bytes, bInterval 8. **EP 0x85 delivered nothing.**
- lch framing, acks and sequence numbers work in both directions (§2).
- Without any host message, the scanner sends **0x9021, sid 0x0002 → did 0x3053**, listing
  `3020 3021 3305 3032 3012 3013 3014 3031 3030 3040 3c01`, then keeps sending **0x9020 {0x1021,0}**.
- Our 0x9021 {3101} and 0x9020 {3201} (0002 → 1053) are acked. No 0x9021 for 0x3201 ever comes back.
- POFFCHK 0x3103 and RUNNINGLOG 0x3104 (3101 → 3201): the scanner sends 0x9020 {0x3201} about **4 times,
  1 s apart**, then **0x8020 sid 0x3201 → did 0x3101, payload `00 02 31 03 00 01`** (resp. `00 02 31 04 00 01`),
  about **4 s** after the request.

### 3.5 Routing semantics (explains §3.4) [CODE] fw_ppc.bin router, edb_send, edb_notifySendError

- Full announce (FUN_000c21d4): the router sends 0x9021 to each gateway with all its type‑0 (application)
  and type‑2 (system) objects, sid = router 0x0002, did = the gateway (0x3053). Matches §3.4.
- Incoming resolve (FUN_000c2418): `{0xffff}` → full announce; oid local → 0x9021 {oid,0}; oid known via
  another gateway → notify; otherwise forward 0x9020 to the other gateways (there are none on the scanner,
  so our resolve for an absent object is simply never answered).
- EDB to an unknown did (FUN_000c2724/FUN_000c28c8): queue the EDB, send 0x9020 {did,0} to all gateways,
  arm a 1000 ms timer with 3 retries, re-send the resolve on each expiry; after the last one call
  `edb_notifySendError(edb, router, reason 1)`. = 4 resolves, error after ~4 s (§3.4).
- **0x8020 NN_SEND_ERROR**: header sid = did of the failed EDB, did = its sid; payload
  `{u16 reporter oid (0x0002 router), u16 original ec, u16 reason}`; reason 1 = no route / undeliverable.
  sp500-native decodes it (`nn::SendError`) and ends the wait for the response immediately.
- The host answers a scanner resolve with 0x9021 {oid,0} (0002 → 1053) **only for oids it owns**, like
  nnSystem_PC (same nn library) [CODE].
- oid layout: 0x10xx = PC node, 0x30xx–0x3cxx = scanner node, 0x0001/0x0002 = per-node sytimm/router;
  0x1053 / 0x3053 = the two ends of the USB gateway [CODE object tables].

### 3.6 Firmware stage: loader vs application

- The application image (PPC25 / fw_ppc.bin) registers gmb_main 0x3201, GMB_IMCR 0x3202, sk0_* 0x3301–0x3304,
  CyMain 0x3401 and Rsc_Cy 0x3402 in addition to the system/loader objects [CODE nnApConfig].
- §3.4's announcement lacks all of them, so the unit was running its **loader/boot stage** and gmb_main did
  not exist. That alone explains why POFFCHK/RUNNINGLOG could not be routed. [ESTIMATE, strong: CODE + DATA]
- loader_boot 0x3031 is started with `-w0`: FUN_0002f194 reads `-w` (default 3 s auto-start) and with 0 never
  arms the auto-start timer, so the application only starts when the host asks. [CODE]
- **What ScanMain does** (SSStart, FUN_0043f9b0 / FUN_0043f030) [CODE]:
  1. `0x1090` 3101 → 0x3030, len 0. Reply `0x5090`, 100 bytes: `u32 mode`, `char[32]` PPC version (flash
     header at 0xFFC00000), `char[32]` DSP version (0xFFD70000), `char[32]` H8S version (asked from
     Rsc_Satu 0x3305 with ec 0x33e8). Read-only. [CODE fw FUN_00032d8c]
  2. Versions compared with the installed .cbf files (FUN_0043eb40). Equal and mode == 0 → step 3.
     mode != 0 → PWRON straight away (application already running) [CODE; meaning of mode ESTIMATE].
     Different → firmware download (§4.1), not implemented here.
  3. `0x1077` 3101 → 0x3031, len 0. loader_boot cancels its timer, asks loader_load for
     startupTarget (0x1071 {u16 1}), replies `0x5077`. loader_load replies 0x5071, sleeps 700 ms, calls
     FUN_00025e78(0) and jumps to the application entry. [CODE]
  4. The USB device is then expected to drop and re-enumerate [ESTIMATE]; after that the application's
     announcement should include 0x3201.
- sp500-probe 0.2.1: S5 detects the stage, S5b sends 0x1090 (read-only, allowed by default), S5c sends
  0x1077 only with `--start-app`, then reconnects and repeats the steps. 0x1077/0x1071 are in safety class
  `Boot`. Whether starting the application moves the carrier or lights the lamp is UNKNOWN (the legacy
  software sends PWRON only afterwards, which suggests not); stay at the machine the first time.

### 3.7 Later sessions (sp500-probe 0.2.1 probe + GUI, Dec 2026) [DATA]

- **No object announcement.** In both logs the scanner sent no 0x9021. The probe log starts with scanner
  lch seq **0x34 = 52** (0x9020 {0x1021} burst, 4 frames within 1 ms, a backlog); the 0.2.0 log started at
  seq 1–2. So the scanner keeps its lch state across host sessions, and it announces its objects only once,
  on the first host connection after power-on/plug-in. [DATA; the "only once" part is inferred from these
  two sessions, ESTIMATE]
- The GUI log contains no scanner message at all (only the lch acks of our two routing EDBs).
- Our 0x9021 {3101} and 0x9020 {3201} were acked; no answer to the 0x3201 resolve within 1.5 s.
- Consequence for 0.2.1: `remote_oids` stayed empty → stage Unknown → S5b (0x1090) and S5c were skipped.
- **0.2.2 active stage detection** (S5): send 0x9020 `{ffff,0}` (announce all), `{3030,0}`, `{3201,0}` and
  listen 2.5 s; then, unless 0x3201 is known, send the read-only 0x1090 → 0x3030 (wait up to 6 s, longer
  than the ~4 s send-error cycle). Stage rules (`nn::StageEvidence`):
  - 0x3201 known → APPLICATION;
  - else loader_load 0x3030 / loader_boot 0x3031 known, or 0x5090 reply → LOADER (S5c available with `--start-app`);
  - else UNKNOWN (S5c skipped with an explanation; power-cycle for a clean slate).
  - 0x8020 for 0x1090 → loader_load not running.
  Whether the scanner answers a host resolve for an object it hosts (0x3030) or `{ffff}` is [CODE fw 0xc2418]
  but **not yet observed on hardware**; the 0x1090 reply is the second, independent check.


### 3.8 Hardware run of sp500-probe 0.2.2 (`probe --start-app --listen 5`, Dec 2026) [DATA]

Timeline (capture `hw_run_0.2.2.log`):

| t (s) | Direction | Message | Result |
|---|---|---|---|
| 0–5 | — | S3 passive listen | nothing unsolicited |
| 5.0 | P→S | 0x9021 {3101} | acked |
| 6.0 | P→S | 0x9020 `{ffff,0}` (announce all), `{3030,0}` | scanner re-sent its loader object list (11 oids: 3020 3021 3305 3032 3012 3013 3014 3031 3030 3040 3c01) and `{3030}` |
| 6.0 | P→S | 0x9020 `{3201,0}` | no answer (gmb_main not running) → stage LOADER |
| 8.51 | P→S | 0x1090 3101→3030 | 0x5090, 100 bytes |
| 8.53 | P→S | 0x1077 3101→3031 | 0x5077 immediately |
| 9.23 | — | IN EP 0x84 STALL, USB device gone | re-enumerated at +14.26 (address 18 → 19), ~5 s |
| 14.30 | S→P | 0x9021, 19 oids incl. **3201 gmb_main, 3202 GMB_IMCR, 3301–3304 sk0_*, 3305 Rsc_Satu, 3401 CyMain, 3402 Rsc_Cy** | stage APPLICATION; scanner lch seq restarted at 1 |
| 20.29 | P→S | 0x3103 POFFCHK `31 01 32 01` | 0x7103 `32 01 31 01 00 00 00 01`, then 0xb129 `32 01 31 01 32 01 32 01` |
| 20.29 | P→S | 0x3104 RUNNINGLOG `31 01 32 01` | 0x7104 (176 bytes) `32 01 31 01 00 00 00 01` + zeros, then 0xb129 (same payload) |

Confirmed on hardware [DATA]: the `{ffff}` announce-all resolve (§3.7), the active loader query 0x1090,
the application start 0x1077 with the USB drop and re-enumeration, and the application's own announcement
after re-enumeration.

**0x5090 loader info** (100 bytes) [CODE fw FUN_00032d8c; DATA values]:

| Offset | Size | Field | 0.2.2 value |
|---|---|---|---|
| +0x00 | u32 | mode | 0 (= loader stage; ScanMain then sends 0x1077 [CODE]) |
| +0x04 | char[32] | PPC firmware | `00000001` + `2006/01/20 10:57:02` (id and date concatenated, no separator) |
| +0x24 | char[32] | DSP firmware | `Luke SST2 2006/01/20 14:46:44` |
| +0x44 | char[32] | H8S firmware | `H8S060113222335` |

**0x7103 POFFCHK reply** (8 bytes): `u16 src 0x3201, u16 dst 0x3101, u32 status`. The status is
`(arg != 0)` of the sender [CODE fw Gsgb_SendSpRes_POFFCHK 0x713b8]. The observed **status 1** comes from
the firmware's error responder: when a request is not handled by the state machine in the current state,
`Gsgb_RcvMesError` (0x6e010) calls `Gsgb_SendErrorRes(msg, 1)`, which for 0x3103/0x3104 sends the reply with
status 1 and then `Gsgb_SevdSsInd_Error(0x3201)` = 0xb129 [CODE].

Why POFFCHK was "not handled" [CODE, state tables 0x17dbd4 / 0x17e45c / 0x17e534]:
- Root state machine m0, state 0 (freshly started application) + event 0 (0x3101 PWRON / 0x3102
  INITIALIZE / 0x3103 POFFCHK) → sub-machine m0_1. m0_1 maps 0x3101 → PWRON action (m0_1e0s0p); any other
  ec → "other" event (m0_1e8s*) → Gsgb_RcvMesError.
- Root state 1 (after PWRON) + event 0 → sub-machine m0_2, which maps 0x3103 → Cy END 0x3403 + Sk END
  0x330f (**power-off sequence**) in its state 0.
- RUNNINGLOG 0x3104 is root event 2; in root state 0 → Gsgb_RcvMesError.

So status 1 means "the application is running but has not been powered on (PWRON) yet". It is **not** a
power-state bit, and it does not mean PWRON should be skipped. The next step stays PWRON → INITIALIZE.

**0xb129 IND_MSG_DISPLAY** (8 bytes): `+0 source task (0x3201 gmb_main)`, `+2 0x3101`, `+4 source task
again (gmb variant)`, `+6 message id` [CODE fw Gsgb_SevdSsInd_Error 0x6e858]. Observed message id
**0x3201** = "request not handled", sent only by the error responder [CODE]. Other ids 0x3202–0x3204 are
power-off progress messages of the state machine, 0x3205/0x3206 image-area/tag problems [CODE sender;
text ESTIMATE].

**0x7104 RUNNINGLOG reply** (0xb0 = 176 bytes) [CODE fw Gsgb_SendSpRes_RUNNINGLOG 0x71434]:
`+0x00 src, +0x02 dst, +0x04 u32 status` (same rule as POFFCHK), `+0x08 4 bytes`, `+0x0c 0x80 bytes carrier
log` (from CyMain log), `+0x8c 0x24 bytes scan-engine run log` (sk0 RUNLOG, 8 u32 at +0x90). Block offsets
[ESTIMATE from the stack layout]. Observed: status 1, everything else zero — plausible, the logs are
empty right after the application starts (and the state actions clear them after sending).

**Application objects** (announced after re-enumeration) [CODE nnApConfig; DATA]: 0x3201 gmb_main (scan
request entry, receives all PC requests), 0x3202 GMB_IMCR (image/Gs part, target of Gs INIT 0x3201),
0x3301 sk0_main (scan engine), 0x3302 sk0_gia (DSP/GIA), 0x3303 sk0_log, 0x3304 sk0_brg, 0x3305 Rsc_Satu
(H8S resource), 0x3401 CyMain (film carrier), 0x3402 Rsc_Cy, plus the loader/system objects 3020, 3021,
3030, 3031, 3032, 3012–3014, 3040, 3c01.

### 3.9 S7 plan: PWRON + INITIALIZE (`probe --allow-hw`) [CODE unless marked]

Sequence sent by the probe, only when S6 ran (application stage):

1. **S7a PWRON** `0x3101`, 3101→3201, payload `31 01 32 01` (4 bytes = oids only, same as ScanMain
   FUN_0043f9f0 [CODE]). Wait up to 60 s for `0x7101` (0x4c = 76 bytes: src, dst, u32 status, version
   fields). Firmware (root state 0, m0_1e0s0p, FUN_0007b740): sets LedLevel 1, sends the power
   indication to the log task (0x3c01, ec 0x3001), CyMain PWRON 0x3401 (carrier power), sk0 PWRON 0x3301
   (scan engine power), Gs INIT 0x3201 → 0x3202; replies 0x7101 when all three are done (flag 7). The
   reply builder also sends 0xb2ff and LED_STATE to sk0 (0xb38b). Moves to root state 1.
2. **S7b INITIALIZE** `0x3102`, 3101→3201, 0x24 = 36 bytes: `31 01 32 01` + 32 zero bytes. Firmware
   (FUN_0007bd60 / Gsgb_RecvSpReq_INITIAL): LED_STATE(0,2), CyMain INI 0x3402 if the carrier is not
   initialised, sk0 INIT 0x3302 (gets the 0x24-byte parameter block), upload step; replies 0x7102
   (8 bytes, u32 status). ScanMain fills the 32 parameter bytes from `ScannerSS\PintOffset` and a
   control-board file (calibration / date data) [CODE ScanMain FUN_0043fb00]. **Our zeros differ from the
   legacy content** [ESTIMATE: probably offsets/calibration; effect UNKNOWN]. `--payload-file` can supply
   a captured payload.
3. S8 FIRST_PRESCAN only with `--prescan`.

Physical expectations [ESTIMATE unless marked]:
- PWRON: power relays/supplies of the carrier and the scan engine switch on; the status LED/LED level
  changes (LedLevel 1 [CODE]); fans of the LED/CCD (sk0 has `ledfan`/`ccdfan` control) may start. Carrier
  motion not expected but UNKNOWN.
- INITIALIZE: scan LED (lamp) turned on [CODE LED_STATE]; carrier initialisation (probably homing of the
  carrier drive) [ESTIMATE]; scan-engine initialisation/calibration.
- No film transport (load/eject) is requested by PWRON or INITIALIZE [CODE: LOD_FLM / FLM_EJC are other ECs].

Precautions: stay at the machine; carrier attached and latched; film path empty (no film loaded) so a
possible carrier homing cannot drag film; keep hands clear of the carrier. Abort: Ctrl+C stops the probe
(sends nothing more); the scanner power switch is the safe stop for any motion. Do not send POFFCHK as an
"abort": after PWRON (root state 1) POFFCHK starts the Cy/Sk END (power-off) sequence [CODE].

`--start-app` stays explicit: `--allow-hw` alone never sends 0x1077. In the LOADER stage the probe stops
after S5b (S5c/S6/S7 skipped). Use `probe --start-app` first (read-only otherwise), then
`probe --allow-hw` once the scanner is in the APPLICATION stage.

### 3.10 Hardware run of sp500-probe 0.2.3 (`probe --listen 5 --allow-hw`, Dec 2026) and the scanner's UPLOAD request [DATA + CODE]

Observed on hardware [DATA] (log `tests/data/hw_run_0.2.3_allowhw.log`, not committed):

| t (s) | Dir | Message | Notes |
|---|---|---|---|
| 9.574 | P→S | PWRON 0x3101 | 4-byte payload |
| 9.6–12.7 | S→P | 0x9020 resolves for 0x1021 (many) and **0x3800 (4×, 1 s apart)** | not answered; PWRON still succeeded |
| 15.042 | S→P | 0x7101 PWRON_RES, 76 B, **status 0** | after ~5.5 s |
| 15.057 | P→S | INITIALIZE 0x3102 (36 B, zeros) | |
| 20.651 | S→P | 0xb105 IND_STATE | gmb state 1, carrier block all zero, sk0 block `3301 3201 0001 0003 0 0 0001 0001 0 0 0 0` |
| **37.727** | S→P | **0x3128 UPLOAD** 3201→3101 "Luke_U_idfile.bin" | **unanswered** |
| 52.737 | S→P | 0xb129 message **0x3210** (exactly 15.0 s later), 0xb105, then **0x7102 status 1** | INITIALIZE failed |

**Meaning [CODE unless marked].** The scanner firmware (`Gsgb_SendSpReq_UPLOAD` 0x770e8, called from the INITIALIZE action
once its carrier / scan-engine sub-requests answered; the request came ~17 s after INITIALIZE [ESTIMATE: that is how long
those sub-requests took]) asks the host to **fetch the unit's own ID file** and acknowledge it. Without the acknowledgement a
15 s timer expires, the scanner reports 0xb129 0x3210 and answers INITIALIZE with status 1. The scanner then stays in gmb
state 1 (both IND_STATE frames say 1). The 0.2.3 host simply ignored the request. 0.2.4 services it (below).

**0x3128 UPLOAD request (S→P, 0x3c = 60 bytes)** [CODE fw 0x770e8; DATA layout confirmed]:

| Offset | Size | Field | Observed |
|---|---|---|---|
| +0 | u16 | src (gmb_main) | 0x3201 |
| +2 | u16 | dst (ScanMain) | 0x3101 |
| +4 | char[32] | file name, NUL padded | `Luke_U_idfile.bin` |
| +0x24 | u32 | CMM block descriptor word 0: **tag** | 0x01000001 |
| +0x28 | u32 | word 1: size in bytes | 0x1bc8 = 7112 |
| +0x2c | u32 | word 2 | 0x1bc8 |
| +0x30 | u32 | word 3: block count | 1 |
| +0x34, +0x38 | u32 | 0 | 0, 0 |

The file data is **not** in this message. The firmware copied its own 0x1bc8-byte copy of the ID file (firmware global
`DAT_0031bfe4 = 0x1bc8`) into a CMM block and passes the block descriptor. ScanMain (`CScnEvsUpDlListUpGm`, state machine
`FUN_00450a70`) then:

1. sends a DTM read job to Ez2DtmApp (`FUN_0044d770`; local message 0x48 bytes, copies tag, size, count, memory name),
2. Ez2DtmApp (`FUN_00401bd0` / `FUN_00401d40`) performs, per block: **type 4 on lch 1** `{4, tx, 0, 0x18, tag, size, nblocks, 1, 2, flag}`
   → reads `size` bytes from the data lch (**lch 2**, 180 s timeout) → **type 6 on lch 1** `{6, tx, 0, 0x10, tag, nblocks, 1, 2}`
   → expects **type 5** `{5, tx, 0, ...}` from the scanner (fw `GDTM_DataReadReqFunc` 0x49a38 / `GDTM_DataReadEvtFunc` 0x49c40;
   word 5 is the size the firmware compares with the block size, word 7 the 1-based block number, word 8 the data lch, 2 = low;
   `flag` is 1 or 2, meaning UNKNOWN, 1 is sent),
3. writes the file under the configured "LoadFilePath" (`FUN_0044e1e0`),
4. replies **0x7128**, then (if the name is `Luke_U_idfile.bin`) hands the file to `CScnCnFileCtrlBoard`
   (`FUN_00461f50`, `FUN_004620b0`), which accepts exactly 0x1bc8 bytes, byte-swaps big-endian fields (u32 at +0, +0x14, …;
   u16 at +4, +0x18, … and 100 × 8-byte records at +0x38), validates them and writes per-unit tables to disk. What the fields
   mean is UNKNOWN. The same class family also handles `SK1CTB23_IDFILE_U.BIN`, `SK2CLE23_IDFILE_U.BIN`, `SK3CPZ23_IDFILE_U.BIN`
   and `SK4CCD23_IDFILE_U.BIN`; the file is also *downloaded* back in `CScnEvsUpDlListDlGm/DlPc` flows (ULEnd/DLEnd events, 0x3129–0x312c
   codes) [CODE strings; flows not traced]. Nothing is known about whether the INITIALIZE parameter block (0x24 bytes from
   `PintOffset` + a control-board file) is derived from it [ESTIMATE: likely].

**0x7128 reply (P→S, 0x2c = 44 bytes)** [CODE ScanMain `FUN_0044dd90`]: `u16 0x3101 | u16 0x3201 | u32 status | char[32] file name (echo) | u32 tag`
(status 0 = file stored; the firmware compares 17 name bytes and passes the status to its state machine).
Sent by 0.2.4 after the block arrived and was saved.

**Confidence.** 0x3128 layout: high (decoded, matches the 60-byte frame). 0x7128 layout: high [CODE]; whether the firmware wants
exactly this echo of the name and the tag: medium-high. The DTM sequence (type 4 → data on lch 2 → type 6 → type 5): medium-high [CODE of both
ends agree] but **never seen on hardware**; DTM data on lch 2 could still reveal framing surprises (large-message announce on lch 2, as
the scanner uses the lch layer for it). If the block does not arrive in 12 s the host answers 0x7128 with status 1.

**Other messages in this run.**
- **0x7101 PWRON reply** [CODE fw 0x71168, offsets fixed in 0.2.4]: +0 src, +2 dst, +4 u32 status, **+8 four bytes = the first 4 bytes of the unit's
  ID file** (= the unit serial, big-endian u32; value not recorded here, see docs/UNIT_IDFILE.md), +0xc u16 `ScanSS_Version` (0), then seven 8-byte `%07d` strings at +0x14, +0x1c, +0x24, +0x2c, +0x34, +0x3c, +0x44
  (all `0000000`: sub-system version numbers not reported yet) [ESTIMATE meaning]. 0.2.3 mis-placed the strings; the decode is fixed.
- **0xb105 IND_STATE** (0x44 bytes) [CODE fw 0x714d8]: +4 0x1c bytes carrier (CyMain) status block (**all zero** here), +0x20 0x18 bytes sk0 SKSTS block
  (`3301 3201 0001 0003 …`), +0x38 u32 gmb root state (1), +0x3c/+0x40 two more state words (0). The carrier block being all zero in both frames means
  CyMain had not reported a state; whether the carrier moved is UNKNOWN (the user heard nothing).
- **0xb129 message 0x3210**: not one of the firmware's literal error codes (0x3201/05/06/08/09); the timing (15.0 s after the UPLOAD request) makes it the
  upload/INITIALIZE timeout [ESTIMATE].
- **0x3800** (resolved 4×, unanswered): not in the host oid table or the scanner's object list. In the PC software the constant 0x3800 is the source id of
  messages built inside `Ez2Pc2App.exe` (a separate Fujifilm PC process; destination 0x3c01), so it is probably that helper's object [CODE constant, role UNKNOWN].
  Harmless: PWRON returned 0.
- **LED**. `Gsgb_SendSk_Led_STATE(index, state)` → sk0 `0xb38b {src,dst,c,a}` (fw 0x774f8). Seven priority slots (`LedLevel[7]`), the highest wins:
  state 0 → off (a = 0), state 2 → (c=0, a=1), state 1 → (c=1, a=1), state 5 → (c=1, a=2), state 6 → (c=0, a=2). PWRON reply builder: `Led_STATE(1,0)`;
  INITIALIZE start: `Led_STATE(0,2)` (colour/pattern 1 steady on); INITIALIZE reply builder: `Led_STATE(0,0)` (clear). So the front-panel/scan indicator changes at PWRON and
  again at the INITIALIZE reply even when it failed. Which colour is "red" and what it meant before PWRON is UNKNOWN; "dark after the run" is consistent with
  `Led_STATE(.,0)` having cleared every slot [ESTIMATE]. It is not a fault indication by itself.

### 3.11 Hardware run of sp500-probe 0.2.4 (INITIALIZE OK) and the S8 prescan plan [DATA + CODE]

**Runs (Dec 2026):**
- `probe --start-app --listen 5`: the application started.
- `probe --allow-hw`: S3–S7b all OK.

Timeline of the second run [DATA], seconds from start:

| t | dir | message |
|---|---|---|
| 9.56 | P→S | PWRON 0x3101 |
| 9.66–12.69 | S→P | 0x9020 resolve for **0x3800**, four times about 1 s apart, **only during PWRON** (not answered; harmless) |
| 15.03 | S→P | 0x7101 status 0; +8 = first 4 bytes of the ID file (the unit serial) |
| 15.04 | P→S | INITIALIZE 0x3102 (32 zero parameter bytes) |
| 20.63 | S→P | 0xb105: gmb state 1, carrier block all zero, sk0 block `3301 3201 0001 0003 0 0 0001 0001 0 0 0 0` |
| 37.85 | S→P | **0x3128 UPLOAD** `Luke_U_idfile.bin`, 22.8 s after INITIALIZE |
| 37.86 | P↔S | DTM type 4 → 7112 bytes on lch 2 → type 6 → type 5 status 0 (≈ 8 ms in total) |
| 37.89 | P→S | 0x7128 status 0 |
| 37.89 | S→P | 0xb105 (unchanged: state 1, carrier zero), then **0x7102 status 0** |

Conclusions:
- INITIALIZE completes as soon as the upload is acknowledged.
- The carrier block of 0xb105 stayed zero throughout. Neither 0xb11e nor 0xb11f arrived, so the carrier had not reported a status or film by the end of INITIALIZE.
- The firmware's only *request* to the PC is 0x3128 UPLOAD [CODE: the 0x3101-addressed `sedb` calls in the gmb firmware are the 0x71xx replies, the indications b105/b10e/b114/b115/b11e/b11f/b129/b12a, and 0x3128].
- The firmware accepts only the name `Luke_U_idfile.bin` in 0x7128 (it compares 17 bytes; any other name gives result 8) [CODE fw 0x6b4xx].
- So during a prescan no further UPLOAD/DOWNLOAD requests are expected from gmb. 0x3124/0x3125 (ScanMain's swap table) would come from the carrier or sk0, if ever. The session logs any unknown request loudly and does not answer it.

**ID file:** decoded in docs/UNIT_IDFILE.md. INITIALIZE's 32 parameter bytes are `u32 A, u32 B, u32 ope[4], u32 flag, date`:
- the firmware passes them to the scan engine (SK INIT 0x3302);
- ScanMain echoes the unit's operation counters and setup date [CODE FUN_00463f90].

The zero payload worked. After it the unit's counters were intact, but its SetDate reads zero, which may or may not come from the zero payload [ESTIMATE]. `--init-from-idfile <saved upload>` sends the ScanMain-style echo instead (opt-in).

**Prescan completion and the image block [CODE]:**
- 0xb10e and 0xb115 carry CMM **tag areas** of 7 u32, `{tag, blk+0xc, blk+4 = block size, blk+8, hdr+0x68, hdr+0x64, hdr+0x60}`:
  - area A at +0x10 and area B at +0x2c;
  - b115 adds area C at +0x174 and area D at +0x190;
  - status at +4 (1 = tag lookup failed), frame at +0xc (−1/−2 = slots 98/99).
- The DTM read must ask for exactly `blk+4` bytes; the firmware refuses a larger request (error 0x20130008) and sends nothing for size 0.
- `blk+0xc` is very probably the number of blocks [ESTIMATE].
- Image blocks are allocated as `ceil(x/3)*4*y*planes` bytes for the 3×10-bit packed modes [CODE Gsgb_GetGazoArea], which matches the SCcore input format.
- The geometry (x, y) is in the firmware's block header, **not** in the indication. On the host it is still UNKNOWN: blocks are saved raw and decoded later with `--geom`.
- 0x7110 (FINESCAN reply, 0x4c bytes) carries **two** 7-word CMM tag areas (`+0x10` Area A = Rectify, `+0x2c` Area B = Image; corrected in §3.23 [CODE + DATA]).

**S8 plan (prescan of one frame):**

1. Preconditions (operator):
   - S7 passed on this power cycle.
   - The **135 strip carrier (NC)** is attached and latched.
   - A short negative strip (2–6 frames, emulsion side as the SP500 manual shows) is inserted until the carrier takes it.
   - Hands clear. Stay at the machine.
   - Know the abort: Ctrl+C, then the scanner's power switch. The carrier's eject button returns the film.
2. Read-only watch after INITIALIZE (S7c, always with `--allow-hw`):
   - listen 8 s (`--settle`), then wait up to 30 s (`--film-wait`) for a carrier status in 0xb105 or a film indication 0xb11e/0xb11f;
   - every 0xb105 / 0xb129 / film indication is decoded into the step detail.
3. Gate: with `--prescan`, S8 is sent **only** if S7c saw a carrier status or a film indication. Otherwise S8 is SKIPPED with the reason. `--prescan-force` overrides; it is not recommended for the first try.
4. Request: FIRST_PRESCAN 0x3112 for frame 1 (0xd4 bytes; oids, frame at +4 [ESTIMATE], the rest zero unless `--payload-file` gives a captured payload).
   - Reply 0x7112 status ≠ 0 means the error responder answered (0xb129 0x3201 follows). Nothing started, so S8 FAILED with no cancel needed.
5. Wait up to 120 s for 0xb115 (0xb114 FIRST_BASEDENSITY may come first). On timeout, FIRST_PRESCAN_CANCEL 0x3113 is sent to stop the job (safe abort [CODE ec; effect ESTIMATE]).
6. Image: decode the tag areas, then pull area A (or the first plausible one) with DTM: type 4 `{tag, size=blk+4, nblocks, block+1, 2, 1}` → lch 2 data → type 6 → type 5. Save it as `sp500-logs/upload-prescan_F01_tag<tag>.bin`.
7. No eject and no further frames. The carrier keeps the film; press the carrier's eject button, or run the GUI later.

Physical expectations [ESTIMATE]:
- During the watch, the carrier may pull the inserted film to its start position, and a 0xb11e (DX code) may arrive.
- During the prescan, the film moves forward one frame window, the LEDs flash R/G/B/IR in sequence, and the CCD fan runs. Expect roughly 5–20 s.
- Then 0xb115 arrives and the block pull takes well under a second.
- If nothing moves and only b129 messages arrive, the payload was rejected. That is harmless; send the log.

### 3.12 Hardware run of sp500-probe 0.2.5 (`probe --listen 5 --allow-hw --prescan`): carrier link error, and the missing carrier power-on [DATA + CODE]

**What the user saw:** the green "ready" lamp never came on, the red lamp stayed on the whole run (on the 0.2.4 run it went off), and the carrier made no sound.

**Timeline [DATA]** (seconds from probe start; there was no reconnect, the scanner was already in the Application stage at S5, i.e. not power-cycled since the 0.2.4 run):

| t (s) | dir | what |
|---|---|---|
| 8.5 | S→P | S6 POFFCHK / RUNNINGLOG answered status 1 + 0xb129 0x3201 (request not handled before PWRON; harmless) |
| 9.54 | P→S | PWRON 0x3101 |
| 9.5–12.7 | S→P | unanswered resolves for 0x1021 (RTC master) and 0x3800 (log receiver, see below) |
| 13.576 | S→P | from CyMain 0x3401 via gmb: 0xb12a clear 0x15ee, 0xb12a clear 0x15ed, **0xb105** (gmb state 0, carrier block `00 00 00 00 00 40 00 00 00 30 00 00 ff ff 00 0e` + zeros), **0xb129 display 0x14b4** |
| 15.005 | S→P | 0x7101 PWRON OK |
| 15.007 | P→S | INITIALIZE (zero parameters) |
| 15.0 / 20.6 / 30.8 | S→P | 0xb105 gmb state 1, same carrier block each time |
| 37.8 | both | UPLOAD 0x3128 of the ID file serviced; 0x7102 INITIALIZE status 0 |
| 46.39 | P→S | S8 FIRST_PRESCAN 0x3112 (0.2.5 wrongly counted the non-zero carrier block as "carrier reported") |
| 46.39 | S→P | 0x7112 status 1 + 0xb129 0x3201 (request not handled in this state) |

No film indication (0xb11e/0xb11f) was seen.

**0x14b4 = serial communication error between the scan controller and the film carrier [CODE].** Cy_Cmn_SipRcvResErr sets CmnFgComErr = 1, sends the carrier status (Cy EV_STS 0xb430 → gmb → 0xb105) and calls ErrMyMesDisplay(0x14b4) (0xb433 → gmb → 0xb129). It runs from CyMan state m0 e3 when Rsc_Cy 0x3402 answers CyMain's own SIP power-on request (sent by CyMain when gmb forwards PWRON, before any carrier command from the PC) with an error. The preceding Cy_Cmn_NonBtnMesClr clears 0x15ee/0x15ed. That order (clear, clear, status, 0x14b4) is exactly what the log shows. The Rsc_Cy error strings include "start code response packet not received" and "receive timeout". In the manual this is probably the E-SP-7074/7075 family "communication error between CTL CB and carrier / carrier not installed correctly" [ESTIMATE mapping].

**Carrier block (0xb105 +4, 0x1c bytes) [CODE Cy_Cmn_BseParSet / Cy_Cmn_StsSave]:** 16 bytes of carrier base parameters, then the carrier version words (Cy_Ver, 0 until the carrier answered its version request). As big-endian words w0..w7:
- `w2 >> 12` = carrier type: 1 = 135 auto film carrier (AFC), 2 = manual carrier with mask (MFC), 0 = none / not identified, 0xf = power-up placeholder.
- `w2 & 0xc0 == 0x40` = carrier not initialised.
- `(w4 >> 4) & 0xf == 3` = link error (set when CmnFgComErr = 1).
- The 0.2.5 block decodes as **type 0, not initialised, link error, version 0** [DATA + CODE]. The 0.2.4 block was all zero (CyMain never reported).

**The lamps [CODE + ESTIMATE colours]:** gmb keeps one LED level per source (Gsgb_SendSk_Led_STATE(index, param) → LedLevel[7]) and sends the highest level to sk0 as 0xb38b {c, a}. Param → level: 0→0, 2→1, 1→2, 5→3, 6→4. Level → (c, a): 0 = off, 1 = (0,1), 2 = (1,1), 3 = (1,2), 4 = (0,2). Read as a = 1 red, a = 2 green, c = 1 blinking [ESTIMATE; fits both runs and the manual: "red blinks on a film loading error", "green lights during scanning"]. Sources: 0 = INITIALIZE, 1 = USB/PWRON, 2 = scan-engine startup, 4 = carrier (Cy_Cmn_EvLed via 0xb438), 6 = mask. The carrier's error state zCyMan_0_m0Es3 calls EvLed(2) → level 1 = **red steady** and nothing clears it until the carrier recovers. That is why the red lamp stayed on in 0.2.5. In 0.2.4 the carrier never set a level, so after INITIALIZE all levels were 0 and the lamp went off. **The zero INITIALIZE parameters did not cause the red lamp** [CODE].

**What the Fujifilm software sends between PWRON OK and INITIALIZE [CODE ScanMain CScnEvsSSStart, FUN_0043f030…f640]:**
1. PWRON 0x3101.
2. On 0x7101 OK: **CY_VERSION_TABLE 0x3493** (0x54 bytes) to gmb 0x3201, payload oids {0x3101, 0x3401}.
3. On 0x7493: **CY_AFC_FEED 0x3440** (0xc bytes) {0x3101, 0x3401, u16 135AfcFeedFull, u16 135AfcFeedHalf, 0, 0}, clamped to 3600..4000 / 1900..2000. The Frontier controller's registry has 3810 / 1940 [DATA].
4. On the reply: an internal job, then INITIALIZE 0x3102, then 0x7102.

gmb passes both requests through to CyMain (payload destination ≠ gmb) and passes CyMain's replies back [CODE dispatch; ESTIMATE forward detail]. **sp500-native up to 0.2.5 never sent 0x3493.**

**Why that matters [CODE fw CyMan m0_1]:**
- CyMain switches carrier power on only when 0x3493 arrives (state s1 e12).
- It first checks Cy_Cmn_GetCySet (carrier DSR line and lock line both 1 = carrier seated and latched). If not set, it replies 0x7493 at once, without power.
- Otherwise: Cy_Cmn_CyPowerOn, sleep 1 s, 0x3400 to the carrier → 0x7400 → version check → 0x3401 → 0x7401. Then CyVerSet, StsSave(2) (carrier status → 0xb105), CyFgPwrOn = 1, reply **0x7493** {0x3401, 0x3101, base parameters with bytes +4..+8 zeroed}.
- Without 0x3493 the carrier is never powered, never identified and never homes. That explains the 0.2.4 symptoms: no movement, carrier block zero.

**0x3493 payload and firmware-update safety [CODE]:**
- Layout: {0x3101, 0x3401}, then 4 entries × {u16 carrier type, u16 sub type, char[16] version}, copied into Cy_CmnVerStr.
- Cy_Cmn_CmpVerStr reports "same version" when no entry matches the carrier's type/subtype or the string is empty.
- ScanMain fills one entry {1, 1, version string from CYA25.CBF}. On a mismatch, CyMain asks the PC for the carrier firmware (0x3125, file "CYA25.CBF") and flashes it.
- **sp500-native 0.2.6 sends an all-zero table**, so the update path cannot be entered. It also never answers a 0x3125; we have no Fuji files.

**0x3800 = the PC-side log receiver of the scanner's GTLM log task [CODE GTLM_Init / GTLM_RequestUpload: 0x7001, 0x3128 uploads of logs to 0x3800].** Unanswered resolves only mean that the scanner's logs are not uploaded. Harmless. **0x1021** = RTC master, harmless (§3.3).

**0.2.6 changes:**
- **S7a2 (new, default under `--allow-hw`):** after PWRON OK, listen 1.5 s.
  - If CyMain already reported the link error (0x14b4 or the error bits), send **nothing** to the carrier and report "switch off, re-seat the carrier, switch on".
  - Otherwise send 0x3493 (zero table), wait ≤ 60 s for 0x7493 and decode the carrier status.
  - Then send 0x3440 (3810/1940, `--afc-feed`), wait ≤ 10 s; a timeout is not fatal.
  - `--no-carrier-init` skips the step.
- **Readiness:** the carrier counts as ready only if its type is 1 or 2, it is initialised and there is no link error. With a link error, S8 / the GUI prescan are refused even with `--prescan-force`.
- **S7w `--watch <s>`:** a read-only listen that logs every state / carrier / message indication. It sends nothing and never powers off.

## 4. Initialisation and firmware download

### 4.1 Observed host sequence (ScanMain / Ez2LoaderPc) [CODE]

1. Open lch 0 (nnSystem_PC) and wait for `LUKE_USBDpIsTargetStartup(0, …)`.
2. Send `(0x3101 → 0x1053) ec 0x3061 len 0xc` (USBGW ENTRY) and wait for 0x7061.
3. Version check: 0x1090 to loader_load 0x3030 returns mode + PPC/DSP/H8S version strings; ScanMain FUN_0043eb40 compares them with the installed `.cbf` files. If equal and mode == 0, 0x1077 to loader_boot 0x3031 starts the application. [CODE] details in §3.6.
4. If a version differs, run LukeLoaderPcDownLoad. The **download order is PPC25 → DSP25 → H8S25** [CODE] (ScanMain). CYA25, the AF unit firmware, is handled separately.
   - Send a local IPC EDB `{0x3801, did 0x1033, ec 0x3000, len 0x82}` with payload `{u16 kind, char path[128]}`. `kind` = 0x3032 if the file name starts with 'H' (H8S), else 0x3030. [CODE] Ez2LoaderPc FUN_10001630
   - Wait for ec 0x7000 with status 0. The timeout is 1,200,000 ms. [CODE]
   - The **transfer itself is done by scansdlt inside nnSystem_PC** (`loader_CIF_cmm.cpp`). It talks to the device's loader_load (0x3030) or Cxx_load (0x3032), whose functions are erase / startDownload / loadProg / endDownload / startupTarget / getVerStr.
   - **The wire format of that transfer is UNKNOWN.** Determine it from a USBPcap trace of a forced re‑download (H6), or by decompiling nnSystem_PC `loader_*`.
5. LukeLoaderPcTargetStart sends `did 0x3030, ec 0x1071, len 0x90`, with the first u16 = 0x0100. It waits for 0x5071 with status 0 (timeout 60 s). [CODE] **Note:** 0x5071 = 0x1071 | 0x4000 confirms the response rule.
6. The firmware is stored in flash on the scanner, at 0xFFC00000 for loader_load. A **native driver does not need to download firmware** as long as the flash is intact. [ESTIMATE, strong] The PID never changes and the download only runs on a version mismatch.
7. Application power‑on: PWRON (§5) → INITIALIZE.

## 5. Layer 3: application ECs (PC 0x3101 ↔ gmb_main 0x3201)

### 5.1 Payload byte order and field widths: [CODE], full coverage

ScanMain converts every payload with two per‑ec dispatchers:

- send side: `0x004035c0(ec, data)`
- receive side: `0x00401fd0(ec, &logid, &lvl, &cat, data)`

Each case calls a field‑swapping routine. Examples: `0x403c50` swaps the leading u16 pair, `0x401f90` = bswap32, and `0x403ce0` swaps a 4×u32 block.

We **emulated both dispatchers** (Unicorn, `tools/payload_layout_emu.py`) on every ec from 0x1000 to 0xBFFF. The resulting field maps are in `tools/payload_layouts.txt` and `src/layouts.rs`: 54 send‑side and 54 receive‑side ECs. Bytes that are not swapped are byte arrays (strings and tables). So:

- **All payloads are big‑endian.** [CODE]
- **Every application payload starts with `u16 src_oid, u16 dst_oid`.** For example, PRESCAN is built as `{0x3101, 0x3201, u32 …}` (ScanMain FUN_0041d430). The firmware handlers read u32 fields from EDB+0x0c, which is payload+4. [CODE]
- Responses start with `u16, u16, u32 result`. The result is presumably 0 = OK. [ESTIMATE] The PC compares it with 0 before using the rest.

### 5.2 Request table (PC → 0x3201)

In the table below, **Layout** is the payload offset:width list from the emulation [CODE], and "u32×N @a" means N consecutive u32 starting at a. Lengths come from the ScanMain `FUN_0040a630(ec, logid, len, data)` call sites [CODE]. Names come from the firmware symbols `Gsgb_RcvSpReq_<NAME>` and the zSGB state classifiers 0x77ed0 / 0x77fd0 / 0x782b4. [CODE]

| ec | Name | Req len | Layout | Resp ec / len | Resp layout |
|---|---|---|---|---|---|
| 0x3101 | PWRON | 4 | u16 u16 | 0x7101 / 0x4c (fw also sends 0xb2ff) | u16 u16 u32 u32 (rest bytes) |
| 0x3102 | INITIALIZE | 0x24 | u16 u16 u32×7 @4, u16 @0x20 | 0x7102 / 8 | u16 u16 u32 |
| 0x3103 | POFFCHK | 4 | u16 u16 | 0x7103 / 8 | u16 u16 u32 |
| 0x3104 | RUNNINGLOG | 4 | u16 u16 | 0x7104 / 0xb0 | mixed u32/u16, see layouts.rs |
| 0x3106 | AF_EXECUTION | 0x1c | u16 u16 u32×6 | 0x7106 / 0xc | u16 u16 u32 u32 |
| 0x3107 | RTSCAN_EXECUTION | 0x28 | u16 u16 u32×9 | 0x7107 / 8 | |
| 0x3108 | RTSCAN_DENSCHG | 0xc | u16 u16 u32×2 | 0x7108 / 8 | |
| 0x3109 | GET_RTSCAN | 4 | u16 u16 | 0x7109 / 0x24 | u16 u16 u32×8 |
| 0x310a | RTSCAN_COMPLETION | 4 | u16 u16 | 0x710a / 8 | |
| 0x310b | MAG_MOVE | 8 | u16 u16 u32 | 0x710b / 8 | |
| 0x310c | **PRESCAN_EXECUTION** | 0x40 | u16 u16 u32×15 | 0x710c / 0x14 | u16 u16 u32×4 |
| 0x310d | PRESCAN_CANCEL | 4 | u16 u16 | 0x710d / 8 | |
| 0x310f | REPRESCAN_EXECUTION | 0x38 | u16 u16 u32×13 | 0x710f / 0x16c | u32×18 @4, bytes 0x4c–0x163, u32×2 @0x164 |
| 0x3110 | **FINESCAN_EXECUTION** | 100 | u16 u16 u32×24 | 0x7110 / 0x4c | u16 u16 u32×18 |
| 0x3111 | FINESCAN_CANCEL | 0x10 | u16 u16 u32×3 | 0x7111 / 0x14 | |
| 0x3112 | FIRST_PRESCAN_EXECUTION | 0xd4 | u16 u16 u32×52 | 0x7112 / 0x14 | |
| 0x3113 | FIRST_PRESCAN_CANCEL | 4 | u16 u16 | 0x7113 / 8 | |
| 0x3116 | FIRST_REPRESCAN_EXECUTION | 0x80 | u16 u16 u32×31 | 0x7116 / 0x1a4 | |
| 0x3117 | FIRST_PRESCAN_COMPLETION | 0x10 | u16 u16 u32×3 | 0x7117 / 0x24 | |
| 0x3118 | FIRST_FINESCAN_CANCEL | 4 | u16 u16 | 0x7118 / 8 | |
| 0x3119 | FILMEJECT | 4 | u16 u16 | 0x7119 / 8 | |
| 0x311a | **SCANNERCORRECT** (calibration) | 8 | u16 u16 u16 u16 | 0x711a / 8 | |
| 0x311b | FRAME_EXECUTION | 4 | u16 u16 | 0x711b / 0x1c | u16 u16 u32×6 |
| 0x311c | FRAME_CANCEL | 4 | u16 u16 | 0x711c / 8 | |
| 0x311d | FRAME_DECISION | 4 | u16 u16 | 0x711d / 0x14 | |
| 0x3120 | FRAME_MAGNET (MAGNET_INFO) | 0xc | u16 u16 u32 u16 u16 | 0x7120 / 8 (fw handler mentions 0x120) | |
| 0x3121 | MEMORY_REF | 4 | u16 u16 | 0x7121 / 0x10 | |
| 0x3122 | (unnamed) | 0x28 | u16 u16, bytes 4–0x23, u32 @0x24 | 0x7122 / 8 | |
| 0x3126 | (unnamed) | 4 per swap table (0x24 at a call site) | u16 u16 | 0x7126 / 8 | |
| 0x312b | CHANGE_MODE | 8 | u16 u16 u32 | 0x712b / 8 | |
| 0x3130 | WRT_MODE | 0x10 | u16×8 | 0x7130 / 8 | |
| 0x3134 | REPRESCAN_CANCEL | 0xc | u16 u16 u32×2 | 0x7134 / 0x10 | |
| 0x3135 | FIRST_REPRESCAN_CANCEL | 0xc | u16 u16 u32×2 | 0x7135 / 0x10 | |

The **maintenance object** (0x3102 → 0x3201) has these ECs [CODE]: 0x312c, 0x312e, 0x312f, 0x3131 SINGLESCAN, 0x3132 MNT_PRESCAN (0x44), 0x3133 MNT_FINESCAN and 0x3137 MNT_SN. The firmware handlers are Gsgb_RcvSpReq_MNT_* at 0x74db8–0x75ffc. They are not in ScanMain's swap table, because the maintenance tool converts them itself. [ESTIMATE]

**Pass‑through ECs** are ECs ScanMain sends via 0x3201 that are routed to the carrier or sk0 [CODE swap table; ESTIMATE on routing]: 0x3390, 0x33c6, 0x340b (CY_FLM_PRS), 0x3440, 0x3493, 0x7124/0x7125/0x7128 (replies to scanner requests), 0xb123, 0xb127, 0xb136, 0xb138, 0xb139, 0xb387 (BT_CANCEL), 0xb389, 0xb38a, 0xb411 (MODE_SET_INF) and 0xb440.

### 5.3 Scanner → PC

| ec | Name | Len | Layout [CODE] | Notes |
|---|---|---|---|---|
| 0xb105 | STATE | 0x44 | u16×4, bytes 8–0x13, u16×17 @0x14, u32×3 @0x38 | state broadcast |
| 0xb10e | **PRESCAN_COMPLETION** | 0x188 | u32×18 @4; **bytes 0x4c–0x163 (280 bytes, opaque)**; u16 u16 @0x164; u32×6 @0x168; u16 u16 @0x184 | per‑frame prescan result; +4 status, +0xc frame, tag areas A @0x10 / B @0x2c (§3.11) [CODE] |
| 0xb114 | FIRST_BASEDENSITY | 0x2c | u32×10 @4 | film base density [ESTIMATE on meaning]; compare ScanMain `dwBaseDensityR/G/B` + `Src` |
| 0xb115 | FIRST_PRESCAN_COMPLETION | 0x1b4 | like 0xb10e, plus u32×17 @0x168 | tag areas A @0x10, B @0x2c, C @0x174, D @0x190 (§3.11) [CODE] |
| 0xb11e | FILM_135 | 8 | u16×4 | DX/135 film detected [ESTIMATE] |
| 0xb11f | FILM_240 | 0x18 | u16 u16 u32 u32 u16×6 | IX240 magnetic info [ESTIMATE] |
| 0xb129 / 0xb12a | MESSAGE display / clear | 8 | u16×4 | |
| 0xb305, 0xb494 | (unnamed) | 8 | u16×4 | |
| 0x3124 | scanner request | 4 | u16 u16 | the PC answers 0x7124 |
| 0x3125 | scanner request | 0x34 | u16 u16, bytes, u32×4 @0x24 | the PC answers 0x7125 |
| 0x3128 | **UPLOAD** request | 0x3c | u16 u16, bytes 4–0x23 (file‑name‑like), u32×6 @0x24 | the PC answers 0x7128; fw Gsgb_SendSpReq_UPLOAD 0x770e8 builds a name from 3‑char codes and sizes 0x184/0x30 |
| 0x3119 | interrupt film eject | 4 | | |

### 5.4 Known field semantics

**PRESCAN_EXECUTION (0x310c)** [CODE builder ScanMain FUN_0041d430 + fw parser 0x6fde0]. Offsets are payload offsets.

| Off | Source (ScanMain) | Destination (fw) | Meaning |
|---|---|---|---|
| 0x00 / 0x02 | 0x3101 / 0x3201 | n/a | src / dst oid |
| 0x04 | cond[0] | not read by the parser | frame / job id [ESTIMATE] |
| 0x08 | cond[0x12] | DAT_0031bfa2 (also written by AF_EXECUTION +0x0c) | UNKNOWN |
| 0x0c–0x18 | cond[1..4] | DAT_0031bf54..5a | area / rectangle? [ESTIMATE] |
| 0x1c–0x28 | cond[9..12] | DAT_0031bf5c..62 | UNKNOWN |
| 0x2c | `(g_499b18 << 5) \| g_499b64` | DAT_0031bf0a | packed mode bits; UNKNOWN |
| 0x30–0x3c | ScanCond +0x24..+0x30 | DAT_0031bf64..6a | UNKNOWN |

**FINESCAN_EXECUTION (0x3110)** [CODE fw 0x7001c / 0x70120]:

- The whole 100‑byte payload is stored in a per‑frame table: base 0x2f61a0, 0x530 bytes per frame, 2 sub‑slots of 0x298.
- +0x08 is the frame number (−1 → slot 98, −2 → slot 99).
- +0x60 is the sub‑slot.
- +0x0c is a flag word. Bits 0x400 / 0x800 / 0x1000 / 0x2000 select internal mode 0 / 1 / 2 / 3 (DAT_0031bf80). This is **probably the resolution or scan mode** [ESTIMATE].
- +0x14..0x20 and +0x28..0x34 are two groups of 4×u32, probably rectangles [ESTIMATE].
- +0x24 ∈ {1, 2, 3} maps to 0 / 1 / 2.
- +0x10, +0x3c, +0x44..+0x5c are copied to sk0 (SK_FINSCAN 0x3309, len 0x20, and SK_H_FINSCAN 0x330a, len 0x38).

**AF_EXECUTION (0x3106)** [CODE fw 0x6fb84]:

| Off | Destination | Notes |
|---|---|---|
| +0x04 | Gsgb_SkSendInf | |
| +0x08 | DAT_0031bf0a | same global as PRESCAN +0x2c |
| +0x0c | DAT_0031bfa2 | |
| +0x10 | frame | 0 = none, −1/−2 special |
| +0x14 | DAT_0031a3a8 | |
| +0x18 | DAT_0031bffe | |

**INITIALIZE (0x3102)** [CODE fw 0x77000]:

- First, the firmware turns the LED state on (Gsgb_SendSk_Led_STATE(0, 2) → sk0 ec 0xb38b).
- +0x04 → DAT_0031bffc.
- +0x08 → DAT_0031c000.
- +0x0c..+0x1b: 16 bytes copied raw. Note that the layout swaps them as u32, so they are four u32.
- +0x1c..+0x23: 8 bytes raw. The layout swaps +0x1c as u32 and +0x20 as u16.

**SCANNERCORRECT (0x311a)**: `u16 src, u16 dst, u16 a, u16 b`. It triggers the dark/bright calibration path in sk0, which uses GIA 0x40B/0x40E (dark), 0x40C/0x40F (bright) and 0x40D/0x415 (DC offset). The meaning of a/b is UNKNOWN. [CODE layout; ESTIMATE purpose]

## 6. Layer 3b: DTM bulk data (lch 1 control, lch 2/3 data)

- **Control messages** on lch 1 are arrays of **big‑endian u32**. [CODE] Ez2DtmApp FUN_00403360 swaps every u32; fw GDTM_ControlCommandRecv 0x491f8 reads 0x28 bytes.
- **Common header:** `[type, txid, status, body_len, body…]`. [CODE] Ez2DtmApp builders set w0 = type, w1 = FUN_00404370() (txid) and w3 = body length. Replies are checked for the expected type, the echoed txid and status == 0.

| Type | Dir | Size | Content [CODE] | Meaning [ESTIMATE] |
|---|---|---|---|---|
| 1 | S→P | 0x14 | fw GDTM_DataWriteReqFunc: {1, id, 0, 4, channel} | ready to receive (PC→scanner write) |
| 2 | P→S | 0x1c | {2, txid, 0, 0xc, tag, x, 2} | open / announce transfer |
| 3 | S→P | 0x14 | fw GDTM_DataWriteEvtFunc: {3, id, status, 4, x} | write complete |
| 4 | P→S | 0x28 | {4, txid, 0, 0x18, tag, **size**, **nblocks**, block+1, 2, flag} (fields identified in 0.2.4, see §3.10) | read block request |
| 5 | S→P | 0x14 | the PC waits for it after type 6 | read complete |
| 6 | P→S | 0x20 | {6, txid, 0, 0x10, tag, **nblocks**, block+1, 2} | release / commit block (fw frees the CMM block when nblocks == block+1) |
| 7 | P→S | 0x1c | {7, txid, 0, 0xc, a, b, c} | query; reply type 8, result at +0x14 |
| 8 | S→P | 0x14 | reply to 7 | |
| 10, 12 | S→P | 0x10 | | UNKNOWN |

- The data blocks are raw contents of firmware "CMM" memory blocks, addressed by tag and size. [CODE] fw GCMM_TagGet in GDTM_DataReadReqFunc 0x49a38: it checks that the requested size ≤ the block size, else error 0x20130008.
- A block is sent on lch 2 ("low", fw task 0x2133) or lch 3 ("high", task 0x2134), selected by `channel − 2`. [CODE] The PC uses channel 2 only. [CODE]
- **Image block format (host side) [CODE] SCcore.dll** (`doChidori_1plane` 0x10001000, FUN_10002980, FUN_10003d30):
  - input packinfo = {ptr, xsize, ysize, dummysize, ichn}; ichn must be 4 and xsize % 3 == 0;
  - **3 × 10-bit samples per 32-bit word** (bits 0–9, 10–19, 20–29; `& 0x3fffffff`);
  - row = ceil((xsize − dummy)/3) words; 4 consecutive planes: plane 0 → IR, planes 3/2/1 → output channels 0/1/2;
  - the honeycomb step outputs (x − dummy − 1) × (2y − 1), u16 × 3, holding 10-bit values.
  - [ESTIMATE] output channel 0 = R; words are little-endian as the PC sees them (no swap found).
  - UNKNOWN: whether a DTM block is exactly this buffer (H5). The earlier note "16-bit × 3 holding 12-bit" describes ScanMain frames **after** ExpCorrUtil's PreFine LUT (10 → 12 bit), not the wire format.
  - Implemented in `src/packed.rs`.

## 7. Lamp/LED, carrier, focus, exposure

There are no direct host commands for these. All of them are driven inside the firmware by the high‑level ECs. The exception is the carrier power-on: the host must send 0x3493 (and 0x3440) after PWRON, see §3.12. [CODE] gmb_main sends the internal ECs below, which never appear on USB:

**To sk0_main 0x3301:**

| ec | Name | Len |
|---|---|---|
| 0x3301 | PWRON | |
| 0x3302 | INIT | 0x24 |
| 0x3303 | STARTUP | 0xc |
| 0x3304 | MAGMOV | |
| 0x3306 / 0x3307 | RTSCAN start / end | 0x34 / 4 |
| 0x3308 | PRESCAN | 0x50 |
| 0x3309 | FINSCAN | 0x20 |
| 0x330a | H_FINSCAN | 0x38 |
| 0x330b | H_REFSCAN | 0x38 |
| 0x330c | SINGLESCAN | 0x1c |
| 0x330e | AF | 0x28 |
| 0x330f | END | |
| 0xb38b | LED_STATE | 8 |
| 0xb385 | SCAN_CANCEL | |
| 0x33c2 | SN_MEASURE | |
| 0x33c5 | MING_COMPENSATION | |

**To CyMain 0x3401 (carrier):**

| ec | Name | Len |
|---|---|---|
| 0x3401 | PWRON | 0xc |
| 0x3402 | INI | |
| 0x3405 | WRT_MOD | 0x14 |
| 0x3407 | LOD_FLM (load film) | 0xc |
| 0x3408 | DTC_FRM (detect frame) | |
| 0x3409 | NXT_PRS (next prescan) | |
| 0x340a | RES_PRS | 0x14 |
| 0x340b | FLM_PRS | |
| 0x340d | FLM_EJC (eject) | 10 |
| 0x340e | RED_MAG (read magnetic) | |

What this means on the host side:

- **Lamp/LED:** switched on by INITIALIZE (LED_STATE). LED currents are per‑unit factory values stored on the unit (findings unit_led_cur.csv: for example unit 3163563 has R 67, G 150, B 135, IR 127). [DATA] There is no host‑side LED‑current command in the normal path. The maintenance "LED light‑level adjustment" uses MNT ECs [ESTIMATE].
- **Carrier:** the firmware drives it. The host uses FRAME_EXECUTION / FRAME_DECISION / FILMEJECT / MAG_MOVE. The carrier type comes from LukeCtrl `updateCarrierKey` / `isExistCarrierKeyIf` [CODE export names].
- **Focus:** AF_EXECUTION (0x3106) → sk0 SK_AF 0x330e. The CYA25 firmware belongs to the AF unit. [CODE]
- **Exposure / gain:** computed in the firmware from the prescan (GIA 0x41A AD time, 0x421 high density). The host gets them back in the PRESCAN_COMPLETION fields. The PC‑side `PreFineInfo` names LightexpR/G/B, AdScale, … (findings prefineinfo_layout.csv) are probably derived from those fields [ESTIMATE].

## 8. Calibration

- **Dark:** the shutter closes and GIA 0x40B / 0x40E run. [CODE] (FIRMWARE_CBF.md, REPORT.md)
- **White/bright:** GIA 0x40C / 0x40F with the diffusion box. [CODE]
- **DC offset:** 0x40D / 0x415. [CODE]
- **Host trigger:** SCANNERCORRECT 0x311a. [CODE name]
- **PC‑side correction switches**: registry `…\Scanner\ScannerSS\{DarkRev, PixelRev, DensityRev, LightRev}`, bits 0–3. [CODE] ScanMain FUN_0045b940; findings darkrev_flag_bits.csv. These flags go into a request payload; which field is [ESTIMATE]. The PRESCAN packed word +0x2c is a candidate. **Turning them off is the route to linear raw data** (H7).

## 9. Prescan vs fine scan, resolution

- **Order per roll:** prescan all frames forward, then fine scans in reverse (host-driven, pipelined; no direction field in FINESCAN). See docs/SCAN_FLOW.md.
- **Operator C/M/Y/D corrections are host-side only.** They are PC image tags (`imgCorr/setup/.../tpCMY`) applied by the PC pipeline stage DCMY (offset −key·10000/4296 12-bit codes, negated for negatives). No field for them is known in FINESCAN 0x3110 or any other scanner request; neither ScanMain nor the firmware has a CMY symbol. Step sizes and signs: docs/SCAN_FLOW.md "Adjustments". [CODE absence]
- **Prescan:** PRESCAN_EXECUTION 0x310c (ScanMain `NSearchPI`) or FIRST_PRESCAN_EXECUTION 0x3112 (the "fast" prescan, `HSearchPI`; longer, 0xd4, also produces FIRST_BASEDENSITY). Which one a normal roll uses is UNKNOWN (earlier text said "first frame of a roll": that was an [ESTIMATE]). The result arrives as indication 0xb10e (0xb115), and the image arrives through DTM. [CODE]
- **Fine scan:** FINESCAN_EXECUTION. The mode bits in +0x0c select among 4 internal modes. [CODE] Their mapping to the SP500 output sizes (for example S/M/L sizes; GetPreScanPpch and ConvGiaPIXtoMM in ScanLib) is [ESTIMATE].
- The firmware has a honeycomb **pixel‑shift** path (H_FINSCAN 0x330a / H_REFSCAN 0x330b; SCcore `doChidori_*` assembles the planes on the PC). So a "fine" scan may arrive as **several sub‑frames that the host must interleave** (UNKNOWN; H5).

## 10. Status / error codes

| Source | Codes |
|---|---|
| lch / API | §2.4 [CODE] |
| DTM | 0x20130008 (size mismatch), 0x20130009 [CODE] |
| EDB response | `u32 result` at payload +4 [CODE position; ESTIMATE that 0 = OK] |
| Timeouts | nn ec 0x32fe [CODE] |
| ScanMain log IDs | the receive dispatcher returns a log id (0x515–0x56a), level and category per ec, see `tools/payload_layouts.txt` / `swapemu` meta; usable for matching against the XP logs |

## 11. Completeness summary

| Area | Status |
|---|---|
| USB identity and endpoints | **complete** [DATA] |
| lch framing | **complete** [CODE, both sides] |
| EDB framing and byte order | **complete** [CODE] |
| App EC numbers, names, lengths, field widths | **complete for everything ScanMain uses** [CODE] (54 send + 54 receive) |
| Field semantics | partial: PRESCAN / FINESCAN / AF / INITIALIZE offsets traced into firmware globals; human meaning mostly [ESTIMATE] |
| DTM control | header and types [CODE]; field meaning [ESTIMATE] |
| Image wire format | UNKNOWN (H5) |
| Link‑up route handshake (0x1020/0x1021) | wire format [CODE]; no lch handshake [CODE]; host sequence §3.2a [ESTIMATE] (H2) |
| Firmware download wire protocol | UNKNOWN; probably unnecessary (H6) |
| Interrupt EP 0x85 | UNKNOWN (H3) |

### 3.13 Wireshark/USBPcap captures of the Fujifilm software: import, and what the first capture shows [DATA]

**Tool (0.2.8):** `sp500-probe decode-pcap <file.pcapng> [--device <addr>] [--pcap-out <capture.log>] [--timeline <file.txt>]`
- Reads USBPcap pcapng (link type 249) or classic pcap, in pure Rust.
- Converts the scanner's bulk/interrupt transfers to our capture-log format: OUT data from the URB submission, IN data from the completion.
- Then runs the same analysis as `decode`.
- Default device selection: every address whose device descriptor says 04CB:6121. This follows the scanner across the re-enumeration after 0x1077, when it gets a new address. `--device` restricts it to one address.
- Captures of the Fujifilm software can contain unit data. Keep them, and the converted logs, out of the repo.

**First capture (VM with USB passthrough, Dec 2026):**
- 126 packets, all on bus 1, device address 17. Snaplen 65535, no truncated packets, every bulk payload complete.
- Only message endpoints 0x03 OUT / 0x84 IN carry data. There is no traffic on the DTM endpoints 0x01/0x82.
- The file holds only:
  - enumeration at t = 0: descriptors, SET CONFIGURATION;
  - nothing for 754 s;
  - the loader-stage routing exchange.
- Loader-stage exchange [DATA]:
  - The scanner announces its 11 loader objects (0x9021, 0002→3053) and polls for the PC RTC master (0x9020 {1021}).
  - The PC sends 0x9021 {3101}, then 0x9020 {ffff}, {3030}, {3201}. The scanner answers with its loader list and {3030}; nothing answers for 0x3201, so the stage is LOADER.
  - About 2.5 s later: 0x1090 → 0x3030, answered by 0x5090 with mode 0.
- The same PC sequence is repeated about 49 s later, after the pending reads on 0x84/0x85 were cancelled. The host lch sequence restarted at 0, which suggests the PC software reopened the device [ESTIMATE].
- **No 0x1077, no PWRON, no carrier commands, no INITIALIZE** are in the file. The capture therefore confirms the routing/loader part of our sequence, but not the start-up sequence.

Comparison with our sequence [DATA]: the PC side of the Fujifilm software sends exactly what our S4/S5/S5b send: 0x9021 {3101,0}, 0x9020 {ffff}, {3030}, {3201}, then 0x1090 3101→3030. Our 0.2.2 hardware run showed the same order (§3.8).

**Capturing the start-up sequence:**
- Start USBPcap before the VM connects the scanner.
- Enable capture of newly connected devices, so the address after re-enumeration is recorded.
- Save the whole capture as pcapng with all packets.
- If trimming is needed, filter with `usb.device_address in {<old> <new>}`.

### 3.14 Hardware run with the carrier power-on (0.2.8): the carrier initialises [DATA]

The run was `sp500-probe probe --listen 5 --allow-hw --watch 60` on crate 0.2.8. The user confirmed that the carrier moved and that the red light went off. Times are seconds from the start of the log.

| t (s) | Event | Finding |
|---|---|---|
| 8.55 | S6 POFFCHK / RUNNINGLOG status 1 + 0xb129 0x3201 | normal before PWRON, same as earlier runs |
| 9.57–15.04 | S7a PWRON → 0x7101 status 0 | OK |
| 15.04–16.55 | listen after PWRON | **no 0x14b4**, and no link-error bits in any carrier block: the 0.2.5 serial link error is gone |
| 16.55 | S7a2 0x3493 CY_VERSION_TABLE (all-zero table, 0x54 bytes) | acked |
| 18.537 | 0xb105, carrier block `0000 0000 0241 1000 0020 0000 ffff 000e`, version 0x1060/0x5006 | type nibble 0, bits 6..7 = 01 ("not initialised"), no link error (0.2.5 had nibble 3 here) |
| 18.538 | 0x7493 reply, same 16-byte block | same |
| 18.538–18.574 | 0x3440 CY_AFC_FEED (3810/1940) → 0x7440, 24 bytes | status word 0; +4..+0x14 = the same carrier block except byte +8 = 0x02 (UNKNOWN); 4 trailing bytes (UNKNOWN) |
| 18.575 | S7b INITIALIZE | |
| 19.634 | 0xb12a clear 0x15ee from CyMain | carrier prompt cleared (non-button message) [CODE] |
| 45.22 | 0x3128 UPLOAD **carrier file `CyA<ver>Aj.dat`**, 388 = 0x184 bytes | fetched over DTM, saved, 0x7128 status 0 |
| 45.23 | 0x3128 UPLOAD **carrier file `CyA<ver>Err.dat`**, 2272 = 0x8e0 bytes | fetched, saved, status 0 |
| 45.244 | 0xb105 carrier block `0000 0000 1201 1004 0210 0000 ffff 000e`; sk0 block filled; mask word 1 | **type 1 = 135 AFC, initialised, no link error, version read** |
| 46.23 | 0x3128 UPLOAD `Luke_U_idfile.bin`, 7112 bytes | as in earlier runs |
| 46.27 | 0x7102 INITIALIZE status 0 | OK |
| 54.79 | S7c | "carrier ready (type 1 …); film no film indication" |
| 54.8–114.8 | S7w watch, 60 s | one 0xb105 at 106.79 with the same carrier block; sk0 block word +6 changed 0x0003 → 0x0002 (UNKNOWN). No film, no messages. |

**Why the 0x7493 reply shows "type 0 / not initialised" [CODE]:** every carrier reply copies the base parameters through `Cy_Cmn_BseParSet(dst, src, CmnFgCyIni)`. When `CmnFgCyIni == 0`, it clears the type nibble and sets bits 6..7 = 01. `CmnFgCyIni` is set to 1 only when the carrier initialisation completes (`zCyMan_0_m0_7e4s0p`, which also calls `Cy_Cmn_EvAFC_Act(2)` and `StsSave(2)`). It is cleared again by `Cy_Cmn_InitInit` and `Cy_Cmn_CyaRemoveSet`. On this run the initialisation finished during INITIALIZE, about 26 s after the request [DATA]. So the 0x7493 block is **not** a readiness verdict. In 0.2.8 it made S7a2 report PARTIAL even though the carrier went on to become ready.

**Carrier data files [CODE fw `Cy_Cmn_GetFileName` 0x69978]:** the name is `"%s%08x%s.dat"`:
- prefix "CyA" or "CyM";
- the 8-hex carrier version;
- kind: 0x1000 Run, 0x1100 Pro, 0x1200 Err, 0x1300 LngEcd, 0x1500 LngJam, 0x1600 Aj.

The file header is +0 u32 size, +4 u16 0x20, +6 u16 kind, +8 label (`Cy_Cmn_FilIniFilData`) [CODE]. Both uploaded files match this layout [DATA]. The Aj / Err contents are unit- and carrier-specific. What "Aj" holds is [ESTIMATE] adjustment data, and "Err" an error log or counters. These files were not uploaded in the 0.2.4/0.2.5 runs, where the carrier never initialised [DATA].

**Changes in 0.2.9:**
- S7a2 = OK when the 0x7493 block is the masked "answered before carrier init" form (not all zero, no link error, type 0, not-initialised bits). The detail says readiness is judged at S7c. A link error or an all-zero block still gives PARTIAL, and the 0x14b4 refusal is unchanged.
- The 0x7440 reply is decoded with its carrier block.
- UPLOAD summaries depend on the file name. The ID-file checks (7112 bytes, PWRON id-bytes cross-check) apply only to `Luke_U_idfile.bin`. Carrier files get a carrier-file header summary.
- ScannerController, the CLI flow and the bridge needed no logic change: `prepare` decides from S7b and S7c, not from S7a2.

**S8 readiness:** after this run the S7c gate is open: the carrier is ready and there is no link error. Nothing in the protocol blocks an S8 prescan. What remains untested on hardware is the prescan itself, and it needs film: no film indication was seen, because no film was loaded [DATA]. With no film, a prescan would have nothing to feed [ESTIMATE].

### 3.15 0.2.9 prescan attempt, and the per-roll order (0.2.10)

**The 0.2.9 attempt** (`probe --listen 5 --allow-hw --start-app`, no `--prescan`) [DATA]:
loader stage, 0x1077 at 8.5 s, USB re-enumeration, application at 14.3 s, S6 at 20.3 s, PWRON at 21.3 s.
At 25.4 s the scanner sent 0xb12a (clear 0x15ee, 0x15ed), 0xb105 with carrier block
`0000 0000 0040 0000 0030 0000 ffff 000e` (type 0, "not initialised", link-error nibble 3, version 0)
and 0xb129 0x14b4 (carrier serial link error). This is the 0.2.5 pattern, about 4 s after PWRON.
S7a2 (0x3493 / 0x3440) was therefore **not sent** (FAILED). INITIALIZE still completed (S7b OK, only
`Luke_U_idfile.bin` uploaded, no carrier files). S7c FAILED on the link error, S8 SKIPPED.
The carrier never communicated, so the log has no film state: no 0xb11e / 0xb11f, and the carrier
block carries no film bits. Whether film loaded before power-on caused the link error cannot be
shown from this log [ESTIMATE]: 0.2.5 had the same error, 0.2.8 worked without film. Film before the
insert slot, a carrier that is not latched, or a transient link fault are all possible.

**The Fujifilm order** (owner description, pt131u): carrier ready, a wait of several minutes with an
optional recalibration, tasks screen, scanning screen, output formats, scan settings, and only then
"insert film" with the state light green. No film before that slot.

**Static mapping of the steps after carrier ready** (labels: [CODE] read in the decompiled code,
[DATA] seen in a log, [ESTIMATE] inferred):

| Step | What the Fuji software does | Label |
|---|---|---|
| Warm-up / recalibration | Recalibration is SCANNERCORRECT 0x311a (CScnEvsCalibrate `FUN_00442b40`); its reply 0xf7e is handled by `FUN_00442810`. The several-minute wait is not traced to a specific message; sk0 has `pzrwarmup` responses, so lamp/LED warm-up is plausible. No host message was found that says "warm-up done"; our flow uses a read-only wait (`--warmup`) instead. | [CODE] 0x311a; [ESTIMATE] warm-up |
| Output formats / scan settings | Export format, quality and file names are host-side. The resolution is carried in the scan requests themselves (mode bits 0x400..0x2000 of the fine-scan / prescan flags; FIRST_PRESCAN 0x3112 stores its flag words in `Gsgb_KenInf`, `Gsgb_RcvSpReq_FIRST_PRESCAN_EXECUTION` 0x7031c). CHANGE_MODE 0x312b (`FUN_0040dd10`) and WRT_MODE 0x3130 belong to mode switching / calibration, not to export settings. No scanner command that sets export modes before the prescan was found. | [CODE]; [ESTIMATE] "none needed" |
| Green light / insert film | The state LED is driven inside the scanner: gmb sends 0xb38b to sk0 (`Gsgb_SendSk_Led_STATE` 0x774f8; level from the highest of 7 sources). The carrier forwards its own LED state (source 4, states `m0_8e3s*`). These are internal gmb/carrier/sk0 messages and never reach the PC, and no log contains them. The host therefore cannot observe "green"; it prompts the operator and waits for the film report. | [CODE] LED path; [ESTIMATE] colours |
| Film insertion detected | Carrier status (STS) is decoded by `Gsgb_RcvCyInd_STS` 0x70cd0: for the 135 auto carrier, (block+6 & 0xf000) == 0x2000 is the film-loaded flag; a change of the high nibble of block+8 to 3 sends FLMIN 0xb383 to sk0. The carrier's film info FLM_INF135 makes gmb send FILM_135 0xb11e to the PC (`Gsgb_SendSpInd_FILM_135` 0x71a38; 240: 0xb11f). ScanMain computes a film status from the b105 carrier block (`FUN_0045e540`: 0 if (block+4 & 0xc000) == 0). | [CODE] |
| Intake | `Gsgb_SendCyReq_LOD_FLM` 0x735d8 sends LOD_FLM 0x3407 gmb -> carrier (states `m0_2e3s0p`, `m0_3e0s0p`); reply `Gsgb_RcvCyRes_LOD_FLM`; `Gsgb_SendCyInd_STP_LOD` 0xb420 stops loading. Internal, not sent by the PC. | [CODE] |
| Intake prescan (frame search) | The UI's PI search (`SCN_PI_SEARCH_REQ`, ScanMain CScnEvsHSearchPI `FUN_00414860`) sends 0xb138 first, then AF 0x3106 or FIRST_PRESCAN_EXECUTION 0x3112 (0xd4 bytes, `FUN_004169c0`). Later frames use PRESCAN_EXECUTION 0x310c. Completions: FIRST_PRESCAN_COMPLETION / PRESCAN_COMPLETION indications, then the image block over DTM. In state 3, after frame detection (DTC_FRM), gmb sends FLM_PRS 0x340b to the carrier (`m0_3e13s1p`). `Gsgb_SearchFilmEnd` 0x74cfc finds the end of the film in the frame table. `FUN_0044b3d0` posts internal event 0x310c when a status field changes to 2 (film-state change) [ESTIMATE on the exact trigger]. | [CODE] |
| Eject | FILMEJECT 0x3119 -> gmb `Gsgb_SendCyReq_FLM_EJC`; FLMOUT 0xb383-family to sk0. | [CODE] sender |

Our 0.2.10 flow follows the order: prepare -> configure (host-side, nothing sent) -> "INSERT FILM NOW"
(read-only wait for 0xb11e / 0xb11f or the carrier block film bits) -> intake prescan of the roll
forward with FIRST_PRESCAN_EXECUTION 0x3112 for frame 1 and PRESCAN_EXECUTION 0x310c for frames 2..N
-> reverse-order fine scans N..1 as frames are confirmed -> eject. Whether the firmware starts
LOD_FLM on its own when the film is inserted, or only when the first prescan request arrives, is not
established [ESTIMATE]; the next hardware run's log (carrier motion and the timing of 0xb11e after
insertion) will show it.

### 3.16 Hardware run of 0.2.10 `roll` (no film): init stops at the carrier power-on again; 0.2.11 sends 0x3493 anyway [DATA + CODE]

Run: `sp500-probe roll --listen 5 --allow-hw --start-app --warmup 180 --frames 3 --insert-timeout 180`, scanner in the loader stage, no film.

| Step | 0.2.8 (worked) | 0.2.9 (failed) | 0.2.10 (failed) |
|---|---|---|---|
| stage at start | Application, no `--start-app` | loader, `--start-app` 0x1077 at 8.54 s, reconnect at 14.3 s | loader, `--start-app` 0x1077 at 8.55 s, reconnect at 14.3 s |
| S6 POFFCHK / RUNNINGLOG | 8.55 / 9.06 | 20.30 / 20.82 | 20.29 / 20.80 |
| PWRON sent | 9.571 | 21.338 | 21.314 |
| during PWRON | no carrier message | 25.37: 0xb12a x2, 0xb105 `0040 … 0030`, 0xb129 **0x14b4** (+4.04 s) | 25.35: same (+4.04 s) |
| PWRON reply 0x7101 | 15.039 (+5.47 s) | 26.807 (+5.47 s) | 26.783 (+5.47 s) |
| 0x3493 | 16.550 (+1.51 s after reply) | **not sent** | **not sent** |
| 0x3440 | 18.538 | not sent | not sent |
| INITIALIZE | 18.575 | 28.319 | 28.292 |
| INITIALIZE done | 46.27, carrier files uploaded, carrier type 1 ready | 51.18, only ID file | 50.92, only ID file |
| S7c | carrier ready | link error | link error; warmup watch to 239 s, block unchanged |

Findings:
- The host messages are byte-identical across the three runs (PWRON `{3101,3201}`, INITIALIZE all-zero parameters) [DATA].
- The git diff 36fdd01..059ffcc changes nothing in the PWRON -> 0x3493 path except the S7a2 result text/outcome for the pre-initialisation 0x7493 block [DATA git].
- The only behavioural difference is that 0x14b4 arrived during PWRON in 0.2.9/0.2.10 and not in 0.2.8, and since 0.2.6 `carrier_power_on` refused to send 0x3493 once 0x14b4 had been seen [CODE].
- The race hypothesis does not hold: 0x14b4 came ~1.4 s **before** the PWRON reply, and 0x3493 is only sent after that reply, so no host timing could put 0x3493 before 0x14b4 [DATA].
- `--start-app` is not the cause by itself: 0.2.5 had the same 0x14b4 with the scanner already in the Application stage and no `--start-app` [DATA]. 0.2.3 / 0.2.4b (Application stage) showed no 0x14b4 [DATA]. Whether the carrier link comes up depends on the carrier / its power state, not on the host sequence [ESTIMATE].
- Firmware: CyMain asks Rsc_Cy to power on (0x34f0, `Cy_Cmn_SipPwrOnReq`) when PWRON is forwarded; an error answer raises 0x14b4 (`Cy_Cmn_SipRcvResErr`, CmnFgComErr = 1) [CODE]. `CmnFgComErr` is cleared by `Cy_Cmn_CyaRemoveSet` (carrier removal) [CODE]. No host command that resets the carrier link was found [ESTIMATE].
- ScanMain sends 0x3493 on PWRON OK (after an optional PWRON retry when the reply status is not 0) without checking 0x14b4 [CODE FUN_0043f030 / FUN_0043f220 / FUN_0043fa20].

**0.2.11:** the carrier power-on (0x3493, then 0x3440) is sent after PWRON OK even if 0x14b4 was reported during PWRON, as ScanMain does. If the carrier answers 0x7493 and becomes ready during INITIALIZE, the roll continues; if it still reports the link error at S7c, the roll stops before configure / INSERT FILM as before. POFFCHK is never sent after PWRON. Whether 0x3493 recovers the 0x14b4 state is unknown until the next hardware run [ESTIMATE].

### 3.17 Hardware run of 0.2.11 `roll`: nothing received after INSERT FILM; S6 POFFCHK powers off a powered scanner (0.2.12) [DATA + CODE]

Run: `sp500-probe roll --listen 5 --allow-hw --start-app --warmup 180 --frames 3 --insert-timeout 180`. The carrier initialised, the roll
reached "INSERT FILM NOW", the film was inserted and taken in automatically, and the green light came on. The intake prescan never started,
and the wait timed out after 180 s.

What the log shows [DATA]:
- The scanner was already in the Application stage (no 0x1077, no reconnect).
- 8.53 s: S6 sent POFFCHK 0x3103. The reply 0x7103 had **status 0** (+70 ms) and no 0xb129 followed. Every earlier run got status 1 plus 0xb129 0x3201.
- 9.11 s: RUNNINGLOG 0x3104 was sent.
- 15.11 s: PWRON was acknowledged in ~2 ms (earlier runs took ~5.5 s). The carrier files were uploaded, then 0xb105 reported carrier type 1.
- 16.6 s: 0x3493 → 0x7493, then 0x3440 → OK. INITIALIZE → 0x7102 OK at 17.9 s.
- Warm-up 0xb105 blocks: 36.8 s `1201 1004 0210`, 43.8 s `1201 1014 1210`, 44.2 s `1201 1014 3210`. The block+8 high nibble went 0 → 1 → 3. Neither film decode flags film: ScanMain film status is 0 because block+4 & 0xc000 = 0, and the firmware flag is not set because block+6 high nibble = 1.
- 54.1 s: 0xb129 **0x3203**, then the RUNNINGLOG reply 0x7104 with status 1. That is 45.0 s after the request.
- 58.8–61.8 s: the scanner polled for the RTC route (0x9020 {1021}). Nothing more arrived until USB closed at 386.8 s.
- 206.4 s: configure (nothing sent), then "INSERT FILM NOW". **No** 0xb105, 0xb11e, 0xb11f, 0xb129 or any other scanner message arrived in the 180 s wait.

Why [CODE]: POFFCHK is a power-off command once the scanner is powered. In root state 1 it goes to sub-machine m0_2. m0_2 state 0 sends Cy END 0x3403 and Sk END 0x330f. When both replies arrive it answers POFFCHK with status 0. Before PWRON (root state 0), POFFCHK goes to the error responder, which answers status 1 plus 0xb129 0x3201. ScanMain sends POFFCHK only in its shutdown path (`CScnEvsSSStartEnd`). 0x3203 is sent by `m0_9e4s1p` when the scan engine does not answer RUNLOG within the timeout.
Interpretation [ESTIMATE, strong]: the scanner was still powered from the previous session. S6 POFFCHK ended the carrier and the scan engine. PWRON was then acknowledged without a real power-on. The scan engine did not answer RUNLOG, and after ~62 s the scanner stopped reporting. The carrier still took the film in locally, but nothing reached the PC, and the intake prescan needs the scan engine.

Film wait in the Fuji software [CODE]: after carrier ready, ScanMain only listens. 0xb105 (carrier status) and 0xb11e/0xb11f (film indications) are unsolicited and are stored by `CScnEvsSuperviseStatus`. No host request that returns the carrier block was found. GET_RTSCAN 0x3109 returns real-time-scan tag data, not carrier status. The PC starts the intake prescan when the operator starts PI search: 0xb138 first (firmware `Gsgb_RcvSpInd_EjectMode` only stores the mode word), then AF 0x3106 or FIRST_PRESCAN_EXECUTION 0x3112, and PRESCAN_EXECUTION 0x310c for later frames.

**0.2.12:**
- S6 no longer sends POFFCHK. It reports POFFCHK as skipped and queries RUNNINGLOG only.
- `await_film_insert` still sends nothing (no safe poll request exists). Film counts as in when any of these happens:
  - a 0xb11e/0xb11f indication arrives;
  - the carrier block film bits are set;
  - the 135 carrier block+8 high nibble changes to 3 (the firmware's FLMIN condition);
  - the operator confirms: Enter in the CLI, or the desktop command `confirm_film_loaded`.
- `--force-prescan-on-timeout` treats a timeout as film in.
- No automatic eject on timeout. FILMEJECT 0x3119 has a {src,dst}-only payload [CODE layouts], but it has never been tried on hardware.
- The ordered replay skips a recorded S6 POFFCHK exchange when the new host does not send POFFCHK.

### 3.18 Hardware run of 0.2.12 `roll`: film detected, FIRST_PRESCAN refused; FRAME_EXECUTION 0x311b is missing (0.2.13) [DATA + CODE]

Run: `sp500-probe roll --listen 5 --allow-hw --start-app --warmup 180 --frames 3 --insert-timeout 180` (plus `--prescan`).
The user reported: "got this, but the film haven't moved forward past first frame."

- **Start-up:** the scanner was in the loader stage. 0x1077 started the application, the link dropped, and the probe reconnected.
  S6 sent no POFFCHK. RUNNINGLOG 0x3104 was answered in ~0.4 ms with status 1, the normal "not handled before PWRON" answer [DATA].
- **PWRON** was sent at 20.83 s and answered OK at 26.30 s, so it took **5.47 s**. That is a real power-on, as in the earlier good runs,
  not the ~2 ms bogus acknowledgement of 0.2.11 [DATA]. Removing POFFCHK fixed the silence: the scanner kept reporting throughout.
- The carrier power-on (0x3493 / 0x3440) and INITIALIZE succeeded. The carrier was ready at 66.3 s. The RTC route polls continued
  (78, 140, 202 s), unlike 0.2.11.
- **INSERT FILM NOW** at 246.3 s. At 249.74 s, 0xb105 reported `1201 1014 1210`. At 250.10 s it reported `1201 1014 3210`:
  block+8 high nibble → 3. At 250.23 s the controller logged "film detected by carrier block+8 high nibble -> 3".
  No 0xb11e/0xb11f arrived, and no operator confirmation was used [DATA]. So the 0.2.12 nibble detection works.
- **Intake prescan:** FIRST_PRESCAN_EXECUTION 0x3112 (0xd4 bytes) was sent at 258.24 s. The reply 0x7112 had **status 1**, followed by
  0xb129 0x3201 ("request not handled"). No 0xb138, 0x3106 or 0x310c was sent, and no image data came back [DATA].
  The 0.2.5 prescan attempt was refused in exactly the same way [DATA].

**Why** [CODE]:
- After INITIALIZE the firmware root state machine is in state 1. Root event 0 in state 1 goes to sub-machine m0_2 (`m0e0s1p`).
  m0_2 does not map 0x3112 or 0x310c, so it ignores them.
- The reply comes from the error path: status 1 plus 0xb129 0x3201.
- m0_2 state 0 maps **FRAME_EXECUTION 0x311b** to event 3. `m0_2e3s0p` sends LOD_FLM 0x3407 to the carrier and sets the root to **state 2**.
- In root state 2, requests go to m0_3 (`m0e0s2p`). m0_3 maps 0x3112 to event 10 and 0x310c to event 9, both handled in its state 0.
- The carrier's LOD_FLM reply 0x7407 (m0_3 event 12, `m0_3e12s1p`) produces the FRAME_EXECUTION reply 0x711b
  (0x1c bytes, status at +4; `Gsgb_SendSpRes_FRAME_EXECUTION` 0x716a8).
- ScanMain's frame search (`CScnEvsSearchFrame`, `FUN_0043c030` / `FUN_0043ca10`) sends 0x311b (payload {src, dst}) and waits up to 180 s
  for the reply [CODE].

**Conclusion** [ESTIMATE, strong]: the film was taken in by the carrier, but the prescan never started because 0x311b was never sent.
So the film did not advance past the first frame.

**Whole-roll sequence** (corrected later in 0.2.13, see 3.19) [CODE ScanMain + fw]:
1. FRAME_EXECUTION 0x311b once, then wait for 0x711b. It loads the film (carrier LOD_FLM) and is not repeated per frame.
2. One prescan request for the whole roll: PRESCAN_EXECUTION 0x310c (normal prescan). The firmware advances the film itself
   (carrier NXT_PRS) and sends one completion indication 0xb10e per frame.
3. End of roll: the last frame's completion carries the film-end flag 1; the reply 0x710c (status 0) follows.
4. Fine scans FINESCAN 0x3110 in reverse order N..1.

FRAME_DECISION 0x311d (m0_3 event 2 → carrier DTC_FRM) belongs to `ScnEvsDecideFrame`. Its exact place in the sequence is not traced [ESTIMATE].

**0.2.13:** `Scanner::frame_execution()` sends 0x311b and requires 0x711b status 0. It is sent before the prescan loop in
`prescan_roll_after_init`, in `prescan_roll`, and in probe S8. The mock models the root state: prescans before 0x311b are refused
with status 1 plus 0xb129 0x3201.

### 3.19 0.2.13: per-frame sequence after 0x311b, end of roll, reverse fine scans, and the calibration request [CODE + DATA]

**Per frame** [CODE]:
- There is no host loop of "0x311b, prescan, image, 0x311b". `CScnEvsSearchFrame` sends FRAME_EXECUTION 0x311b once
  (event 0x457, `FUN_0043c030`) and waits up to 180 s for 0x711b. 0x311b makes gmb send carrier LOD_FLM and move the root
  from state 1 to state 2 (`m0_2e3s0p`). In state 2 a further 0x311b only loads the film again (`m0_3e0s0p`).
- The search PI then sends **one** prescan request: `CScnEvsHSearchPI::RequestFastPreScan2Gmb` (`FUN_004169c0`) sends
  FIRST_PRESCAN_EXECUTION 0x3112; `CScnEvsNSearchPI::RequestPreScan2Gmb` (`FUN_0041d430`) sends PRESCAN_EXECUTION 0x310c.
  Neither request carries a frame number.
- 0x310c in root state 2 (`m0_3e9s0p`) starts the normal prescan and moves the root to state 3 (m0_4). 0x3112
  (`m0_3e10s0p`) starts the fast prescan and moves the root to state 4 (m0_5).
- **Film advance between frames** is done by the firmware, with carrier NXT_PRS: normal prescan `m0_4e12s1p` sends
  NXT_PRS(1) unless the current frame is the film end; fast prescan `m0_5e14s1p` sends NXT_PRS(0) when
  `Gsgb_SearchFilmEnd()` returns 100. The host sends nothing between frames.
- Each frame is reported by one completion indication: 0xb10e (normal) or 0xb115 (fast). ScanMain maps them to internal
  events 0x548 / 0x54a (`FUN_00401fd0`) and creates one PI object per frame (`FUN_0041aba0`, `FUN_00415a20`).

**End of roll** [CODE]:
- The firmware marks the last frame with koma +0xe == 1. That flag is copied into the completion: u32 at **0xb10e +0x180**
  and **0xb115 +0x1ac**.
- The prescan reply (0x710c / 0x7112, status 0) is sent only at the end (`m0_4e16s1p`, `m0_5e18s1p` / `m0_5e19s1p`,
  `m0_5e7s1p`). ScanMain treats the reply (internal 0x51f / 0x524) as the end of the prescan pass and stores the frame count.
- If the reply has a non-zero status and no frame was found, ScanMain requests auto rewind.

**SearchFrame / DecideFrame** [CODE]: `CScnEvsSearchFrame::OnEvent` (`FUN_0043b910`) dispatches destination 0x1f to the
search part (0x311b, and 0x311c FRAME_CANCEL) and 0x20 to `ScnEvsDecideFrame` (event 0x459 → FRAME_DECISION 0x311d →
carrier DTC_FRM, `m0_3e2s0p`; reply 0x711d stores a position). The frame decision stores the film position
(`FUN_0043cf30`). It is not part of the per-frame loop.

**Reverse fine scans and return of the roll** [CODE]:
- FINESCAN 0x3110 is handled in the normal-prescan state m0_4 (`m0_4e2s0p`: `Gsgb_Han_SearchFaineReq`, carrier RES_PRS
  0x340a to the stored frame position). m0_5 (fast prescan) does not map 0x3110.
- In the fast-prescan path the per-frame PI (`CScnEvsPIHi::RequestFineScan`, `FUN_00425aa0`) sends 0x3117. The firmware names
  it FIRST_FINESCAN_EXECUTION but only stores tags and answers FIRST_PRESCAN_COMPLETION (`m0_5e2s0p`). Re-positioning to a
  frame in m0_5 is done by FIRST_REPRESCAN 0x3116 (`m0_5e1s0p`, RES_PRS). How the fast path reaches the normal fine scan is
  not fully traced [ESTIMATE].
- After the frames are processed, the search PI objects request auto rewind (`DeletePiObject` "request auto rewind" →
  event 0xf71 to `CScnEvsRewind`), which sends FILMEJECT 0x3119 (carrier FLM_EJC) and returns the root to state 1.
  Whether the 135 AFC ejects the film or winds it back is not settled [ESTIMATE].

**0.2.13 roll flow:** after 0x311b it sends one 0x310c (or 0x3112 with `--prescan-kind fast`), pulls each completion's
image, numbers the frames 1..N in arrival order, stops at the film-end flag or the reply, and sizes the fine-scan pipeline
to the N frames found (`--frames` no longer sets the count). On timeout or cancel it sends PRESCAN_CANCEL 0x310d /
FIRST_PRESCAN_CANCEL 0x3113, never POFFCHK. `--prescan-kind fast` prints a warning because 0x3110 is not handled in m0_5.

**Calibration ("white adjustment")** [CODE ScanMain + fw]:
- The scanner reports the need through the sk0 status block inside 0xb105 IND_STATE. ScanMain `FUN_0044b3d0` computes
  level 2 if u16 +0x2c == 2 or u16 +0x28 == 2, level 1 if both are 1, else 0. On a change to level 2 it reports message
  0x310c and posts the calibration notice 0xf7f; `CScnEvsCalibrate` (`FUN_00442190`) then sends **SCANNERCORRECT 0x311a**
  (8 bytes, u16 mode at +4, `FUN_00442b40`) unless the level is 2 in its own state, and waits up to 240 s for 0x711a.
- Firmware: 0x311a is handled in root state 1 (`m0_2e2s0p`) and restarts the sk0 startup sequence (`Gsgb_SendSkReq_STARTUP`).
- What makes sk0 set the words to 2 (frame count, roll count, time, temperature) was not found [UNKNOWN].
- Film out: ScanMain's checks compare carrier kind and lower-mask kind; no explicit "film must be out" check was found
  [ESTIMATE: unsettled]. The firmware may eject film after the correction (`m0_2e14s3p`).
- Data: in the 0.2.4–0.2.12 hardware logs +0x2c and +0x28 stay 0001 / 0000 or become 0001; level 2 never appears [DATA].
- 0.2.13 decodes the level from every 0xb105, reports "calibration (white adjustment) is needed" in the roll flow, never
  runs it automatically, and adds `sp500-probe calibrate --allow-hw`, which sends 0x311a mode 1 only with --allow-hw and only
  if the latest carrier status has none of the film bits (block+4 & 0xc000) set and no film indication came after it.

### 3.20 0.2.14: hardware run of 0.2.13 `roll`: 0x311b loaded the film, PRESCAN_EXECUTION 0x310c refused with status 1 and no 0xb129 [DATA + CODE]

**Run** (user: "the film further advanced (before this the film wasn't advanced into the frame), but no scanning was conducted"):

- INSERT FILM NOW at 245.55 s. 0xb105 carrier block `1201 1014 1210` at 250.95 s, then `1201 1014 3210` at 251.39 s
  (block+8 high nibble -> 3). "film detected by carrier block+8 high nibble -> 3" at 251.56 s [DATA].
- FRAME_EXECUTION 0x311b sent at 259.58 s. 0xb105 at 259.92 s: gmb root state **2**, carrier block `1201 1014 5210`
  (block+8 high nibble 3 -> **5**). 0x711b at 259.925 s, 28 bytes, **status 0** [DATA]. So 0x311b worked: the firmware
  root moved to state 2 and the carrier loaded the film (the user saw the film advance into the frame).
- PRESCAN_EXECUTION 0x310c (64 bytes, all fields zero) sent at 259.93 s. 0x710c at 259.930 s (**~2 ms** later),
  status **1**, position words 0. No 0xb10e, no 0xb115, no 0xb129, no further 0xb105. USB closed at 260.14 s [DATA].
  Nothing stalled or timed out: the prescan was refused immediately.

**Firmware paths that answer a prescan with status 1** [CODE fw]:
- Not handled in the current state: `Gsgb_RcvMesError` 0x6e010 -> `Gsgb_SendErrorRes` -> 0x710c status 1 **and**
  0xb129 0x3201 (the 0x310c case of `Gsgb_SendErrorRes` does not set the "answered" flag). In m0_3, 0x310c in
  sub-state 1 or 2 (`m0_3e9s1p` / `m0_3e9s2p`) takes this path. This is what 0.2.5 and 0.2.12 got in root state 1.
- Explicit refusal in root state 2, sub-state 0: `m0_3e9s0p` 0x89130 (0x310c) and `m0_3e10s0p` 0x892a0 (0x3112):
  if `(DAT_0034d4e4 >> 28) == 1 && ((DAT_0034d4e8 >> 20) & 0xf) != 1` -> reply status 1, root -> 1, no 0xb129.
  DAT_0034d4e4 / e8 = u32 at carrier block +4 / +8, the copy of the last carrier status (`Gsgb_RcvCyInd_STS`
  copies it to 0x34d4e0; 0xb105 +4 carries the same copy, `Gsgb_SendSpInd_STATE`). The masks were checked in the
  raw instructions (rlwinm MB/ME 0..3 and 8..11).
- Otherwise, if `Gsgb_FlgRealTimeScan` != 0 -> `Gsgb_RcvMesError` (0xb129).

**Evaluation on the 0.2.13 run** [DATA + CODE]: carrier block `1201 1014 5210`: type nibble 1 (AFC), block+9 = 0x10,
high nibble 1, so the refusal condition is **false**. No 0xb129 followed. So the refusal is the explicit kind
(status 1, no 0xb129), but its documented condition does not explain it. The cause of the 0.2.13 refusal is
therefore **not established** [UNKNOWN].

**Between 0x711b and the prescan** [CODE]:
- Nothing is required from the host. ScanMain `CScnEvsSearchFrame` sends 0x311b and, on 0x711b, only reports back
  to its caller (`FUN_0043c250` -> `FUN_0043d7b0`). No scanner command is sent in between.
- FRAME_DECISION 0x311d is sent only on the separate UI request 0x1c0340 (event 0x459, `FUN_0043ce20`). 0x311d sets
  m0_3 sub-state 1 (`m0_3e2s0p`, carrier DTC_FRM), where 0x310c would be "not handled" (+ 0xb129). So 0x311d is not
  a precondition of the prescan.
- The LOD_FLM reply handler `m0_3e12s1p` sets m0_3 sub-state back to 0 before sending 0x711b, so 0x310c reached
  sub-state 0.
- 0x311b = carrier LOD_FLM (load). The prescan itself moves the film on with carrier NXT_PRS. The carrier block+8
  nibble 5 after the load is a new value (3 = film inserted); its meaning is UNKNOWN.
- Prescan parameters: ScanMain `FUN_0041d430` fills the 0x310c fields from the scan conditions; the firmware parser
  `Gsgb_RcvSpReq_PRESCAN_EXECUTION` 0x6fde0 only stores them and does not reject them. The all-zero payload is
  unlikely to be the reason [ESTIMATE].
- Which request the Fuji software uses for the intake prescan of a 135 roll (0x3112 from `HSearchPI`, or 0x310c from
  `NSearchPI`) is still UNKNOWN. Both share the same refusal test in root state 2.

**0.2.14 change: diagnostics only** (no change to the commands sent):
- `DIAG after FRAME_EXECUTION 0x711b`, `DIAG before <prescan>`: gmb root state and carrier block, with type nibble,
  block+6 / +8 / +9 high nibbles and the firmware refusal condition (TRUE / false).
- The prescan payload is logged as all zero or not.
- After a prescan reply with status != 0 and no frame: listen (read-only) for up to 1.5 s, then
  `DIAG <prescan> refusal: ...` classifies it: "0xb129 followed ... request not handled" or "no 0xb129 followed ...
  refused explicitly", plus whether the carrier condition is TRUE. The error returned to the caller carries the same text.
- To capture: the 0.2.14 log of the same `roll` run. A USB capture of the Fuji software scanning a 135 roll would
  show which prescan request and payload it sends after 0x311b.

### 3.21 0.2.15: hardware run of 0.2.14 `roll`: PRESCAN_EXECUTION 0x310c refused again; deeper check of the refusal paths [DATA + CODE]

**Run** (0.2.14, af17856, `roll --listen 5 --allow-hw --start-app --warmup 180 --insert-timeout 180`) [DATA]:

- INSERT FILM NOW at 251.57 s; film detected (block+8 high nibble -> 3) at 257.99 s.
- FRAME_EXECUTION 0x311b at 266.007 s. 0xb105 at 266.350 s: gmb root state **2**, carrier block `1201 1014 5210`.
  0x711b status 0 at 266.352 s.
- PRESCAN_EXECUTION 0x310c (64 bytes, all fields zero) at 266.356 s. 0x710c status **1** at 266.357 s (~1 ms).
  Then only RTC route polls (0x9020) until USB closed at 268.09 s: no 0xb10e, no 0xb129, no further 0xb105.
- The DIAG lines printed "block+9 high nibble 2". That was a display bug: `(w[4] >> 8) & 0xf` is the **low** nibble of
  block+8. The real block+9 is 0x10, high nibble **1**. The condition itself used `(d4e8 >> 20) & 0xf` and its
  result "false" was correct. Fixed in 0.2.15.
- Host requests in the run: loader, RUNNINGLOG, PWRON, 0x3493, 0x3440, INITIALIZE, three 0x7128 answers, 0x311b,
  0x310c. Nothing else.

**Every status-1 path for 0x310c in root state 2** [CODE fw, raw disassembly of `m0_3e9s0p` 0x89130]:

| sub-state (0x34f080) | path | reply | 0xb129 |
|---|---|---|---|
| 0 | AFC (d4e4 top nibble 1) and block+9 high nibble != 1 | 0x710c status 1, root -> 1, 0x34f074 = 0 | no |
| 0 | else `Gsgb_FlgRealTimeScan` (0x1edbcc) != 0 | 0x710c status 1 | yes |
| 0 | else start prescan: parse payload, FlgPreScan = 1, GetGazo, root -> 3 | no immediate reply | - |
| 1 or 2 | `m0_3e9s1p` / `m0_3e9s2p` = `Gsgb_RcvMesError` | 0x710c status 1 | yes |

- The handler reads only the carrier block copy and `Gsgb_FlgRealTimeScan`. It does not read the payload, the
  0x3128 upload state, scan-condition globals or any "prescan parameter received" flag. The payload parser
  `Gsgb_RcvSpReq_PRESCAN_EXECUTION` 0x6fde0 runs only on the start path and only stores fields [CODE].
- `Gsgb_FlgRealTimeScan` is 0 in the image and is set only by the real-time-scan paths (0x3107 / RTSCAN replies).
  We never sent 0x3107, and that path would add 0xb129 anyway [CODE].
- Sub-state: 0x311b sets it to 1; the LOD_FLM reply handler `m0_3e12s1p` sets it back to 0 and then sends 0x711b.
  So after 0x711b status 0 the sub-state is 0 [CODE].
- Root routing: in root state 2, `m0e0s2p` sends 0x7128 to m0_8 and everything else to `m0_3if`; 0x310c is m0_3
  event 9 [CODE]. The 0xb105 +0x38 word is `Gsgb_GetGmbState` = root state, 2 in the run [CODE + DATA].
- The only writers of the carrier block copy are `Gsgb_RcvCyInd_STS` (and init). The copy is what 0xb105 +4 shows,
  sent 6 ms before 0x310c [CODE + DATA].
- The only sender of 0x710c status 1 without 0xb129 that can run in root state 2 sub-state 0 is the carrier
  refusal branch. The carrier block says that branch is false. **The cause is still not established** [UNKNOWN].
  Possibilities that the logs cannot rule out: the unit runs firmware that differs from the analysed image, or the
  carrier block copy inside gmb differed from the 0xb105 copy [ESTIMATE].

**ScanMain** [CODE]:
- `CScnEvsNSearchPI::RequestPreScan2Gmb` `FUN_0041d430` builds 0x310c, 0x40 bytes: +4 cond[0], +8 cond[0x12],
  +0xc..+0x18 cond[1..4], +0x1c..+0x28 cond[9..12], +0x2c `(DAT_00499b18 << 5) | DAT_00499b64`, +0x30..+0x3c from
  the scan-condition object (+0x24..+0x30). Its callers are `FUN_0041a8f0` and `FUN_0041aa50`.
- PI search `CScnEvsHSearchPI` `FUN_00414860` sends **0xb138** (8 bytes, mode 0) first, then AF 0x3106 or
  FIRST_PRESCAN_EXECUTION 0x3112 (`FUN_004169c0`, 0xd4 bytes, +4 = 1 or 2). 0xb138 is only stored by
  `Gsgb_RcvSpInd_EjectMode` 0x75218 [CODE fw]. 0x310c is used for later frames.
- So our sequence (0x311b, 0x310c all zero) differs from the Fuji intake sequence (0x311b, then later 0xb138 and
  0x3112 / 0x3106) [CODE]. But 0x3112 has the same carrier test and the same payload-independent start, so this
  does not explain a status-1 refusal by itself [ESTIMATE]. No capture of the Fuji software scanning a roll is
  available to confirm the real intake request.

**0.2.15 changes**:
- DIAG label fixed: "block+9 high nibble" now prints `(w[4] >> 4) & 0xf`.
- After a refused prescan, listen (read-only) for 3 s instead of 1.5 s. The refusal text lists the messages that
  followed and the root state of any new 0xb105: root 1 would fit the carrier refusal branch (root -> 1) [CODE].
- Opt-in experiment `--exp-intake 3112`: after 0x311b, send 0xb138 (mode 0) and then FIRST_PRESCAN_EXECUTION
  0x3112 with +4 = 1 (as the 0.2.12 run sent it) instead of 0x310c. Without the flag the sequence is unchanged.
  The fast-prescan state (root 4) does not handle FINESCAN 0x3110, so this flag is for finding the cause, not for
  a full roll [CODE].

### 3.22 0.2.16: Fujifilm S2 USB trace decoded; scanning sequence & prescan image format fixed [DATA]

A full USB capture of Fujifilm S2 software driving the SP500 through boot, carrier power-on, INITIALIZE, warm-up,
calibration, film insertion, 6-frame prescan, fine scans and eject was decoded in
[VMWARE_LOG_TRACE_DECODED.md](VMWARE_LOG_TRACE_DECODED.md) (`199/199` control frames, `217/217` bulk URBs) [DATA].
This resolved every difference between our 0.2.15 sequence and the working Fujifilm sequence:

- **Init / ready mode setup (Cycles 6-8)** [DATA]:
  - After `0x3440` (`3810`/`1940`), S2 sends **`WRT_MODE 0x3130`** (`31 01 32 01 | 00000000 00000001 0001 0000`, 16 B)
    -> `0x7130` (`status 0`) before `0x3102 INITIALIZE`.
  - Immediately after `0x7102` (`status 0`), S2 sends **`0xb38a`** (`31 01 33 01 | 0001 0000`, 8 B, pass-through to `sk0`,
    no reply).
  - Before scanning (after warm-up/calibration), S2 sends **`WRT_MODE 0x3130`** with `mode = 1`
    (`31 01 32 01 | 00000001 00000001 0001 0000`, 16 B) -> `0x7130` (`status 0`).
- **Working intake -> prescan sequence (Cycles 9-11)** [DATA]:
  1. Film inserted: `0xb105` `cy = [12 01 10 14 12 10]` -> `[12 01 10 14 32 10]`.
  2. **`RTSCAN_EXECUTION 0x3107`** (40 B: `0x110, 1, 4, 6, 121, 181, 58, 7, 0`) -> `0x7107` (`status 0`).
  3. **`FRAME_EXECUTION 0x311b`** (4 B) while polling **`GET_RTSCAN 0x3109`** (pulling `121 x 181` 8-bit strip chunks,
     `21,904` B allocated / `21,901` B actual, via DTM) -> `0xb105` `gmb_root = 2, cy = [12 01 10 14 52 10]` -> `0x711b` (`status 0`).
  4. **`FRAME_DECISION 0x311d`** (4 B) -> `0xb105` `cy = [12 01 10 14 72 10]` then **`[12 01 10 18 72 10]`**
     (`+0x0b: 14 -> 18`, `+0x0c: 52 -> 72`) -> `0x711d` (`status 0, a=1, b=1, pos=0x4d`).
  5. **`RTSCAN_COMPLETION 0x310a`** (4 B) -> `0x710a` (`status 0`, clears `Gsgb_FlgRealTimeScan`).
  6. **`PRESCAN_EXECUTION 0x310c`** (64 B, **populated non-zero S2 payload**):
     `job=0x207, w1=1, w2=8, w3=0, width=241 (0xf1), height=384 (0x180), 148, 30, 1752, 325, mode_bits=0x0f, 571, 30, 906, 325`.
  7. Scanner immediately produces `N` x **`0xb10e IND_PRESCAN_COMPLETION`** (`555,264` B = `0x87900` each; `is_last_frame = 1`
     at `+0x180` on the final frame) + `0xb11e IND_FILM_135` + `0x710c` (`status 0`).
- **Real prescan image wire format & DTM `flag`** [DATA]:
  - Every `0xb10e` DTM image block is raw **interleaved 16-bit little-endian RGB** holding **10-bit** values (`0..=1023`),
    `241 x 384 x 6 = 555,264` bytes exact, with **no file header** (`+0x4c..+0x163` of `0xb10e` is 280 zero bytes).
  - Every `DTM_READ_REQ` (`op = 4`) sent by S2 uses **`flag = 2`** (and never waits for a pre-read DTM type-1 packet).

**0.2.16 changes**:
- `payload::prescan::s2_default_135()`, `payload::s2::{wrt_mode, sk_start_ind, rtscan_execution, af_execution}` add the
  verified S2 wire payloads.
- `Scanner::carrier_power_on` sends `WRT_MODE (0)` after `0x3440`; `Scanner::initialize_raw` sends `0xb38a` after `0x7102` OK;
  `Scanner::intake_prepare_film` executes `WRT_MODE (1)` -> `RTSCAN_EXECUTION` -> `FRAME_EXECUTION` (draining `GET_RTSCAN`) ->
  `FRAME_DECISION` -> `RTSCAN_COMPLETION` (guaranteed even on error), followed by `PRESCAN_EXECUTION` with the S2 payload.
- DTM reads (`session::handle_upload`, `Scanner::pull_block_sized`, `Scanner::pull_tagged`) use `flag = 2` without pre-read stalls.
- `packed::unpack_u16le_rgb` and `Block::decode_frame` decode real `241 x 384` hardware prescan blocks into `Frame10` thumbnails.
- CLI flags `--prescan-only` (save decoded prescan thumbnails to `--out` and stop before fine scans), `--no-rtscan`, and
  `--no-s2-mode` added to `sp500-probe`.

### 3.23 0.2.17: Hardware-verified 0.2.16 prescan + complete Fine Scan (`0x3110`/`0x7110`), AF (`0x3106`), `SCcore` honeycomb decode & Eject (`0x3119`) [DATA + CODE]

**Hardware verification of 0.2.16 prescan (`sp500-roll-20261215-072130Z.log`)** [DATA]:
- The 0.2.16 sequence (`WRT_MODE 0` -> `INITIALIZE` -> `0xb38a` -> `WRT_MODE 1` -> `RTSCAN_EXECUTION 0x3107` ->
  `FRAME_EXECUTION 0x311b` -> `FRAME_DECISION 0x311d` -> `RTSCAN_COMPLETION 0x310a` -> `PRESCAN_EXECUTION 0x310c`)
  succeeded cleanly on real SP500 hardware with 0 errors.
- All 6 frames of a 135 negative strip completed (`0xb10e` x 6, `555,264` B each, `is_last_frame = 1` on F06),
  `0xb11e IND_FILM_135` arrived, `0x710c` returned `status 0`, and all 6 decoded into `241 x 384` JPEGs.

**Binary reverse-engineering of Fujifilm S2 (`ScanMain.exe`, `SCcore.dll`, `Ez2DtmApp.exe`)** [CODE + DATA]:
- **`0x3106 AF_EXECUTION` (8 B)** (`ScanMain.exe` `0x41e66a`):
  - Sent once after prescan completes and before reverse fine scans (`N..1`), matching `vmware.log` `#185`:
    `[u16 src=0x3101, u16 dst=0x3201, u16 magni=58 (0x3a), u16 frames]`.
  - Reply `0x7106` (12 B): `w[1]` (`+0x04`) = status, `w[2]` (`+0x08`) = focus result/value.
- **`0x3110 FINESCAN_EXECUTION` (100 B = 25 u32)** (`CScnEvsPISend::RequestFineScan` `0x434be0`, `0x455520`, `0x458b70`, `0x45bb60`, `0x45bc10`):
  - Optical geometry constants from `ScanMain.exe` `.rdata`: default magnification `0.584` (`magni = 58 = 0x3a`),
    CCD center `(1024, 768)` on a `2048 x 1536` honeycomb sensor (`X = 131.5485 px/mm`, `Y = 65.7681 px/mm`, 2:1 pitch).
  - Default 135 full-frame CCD ROI `(x0=148, y0=118, w=1752, h=1300)` matches `0x310c` (`148, 30*4, 1752, 325*4`):
    - `+0x04`: `1` (135 carrier/kind)
    - `+0x08`: `frame` (1-based, scanned in reverse `N..1`)
    - `+0x0c`: `mode_bits = (1 << (10 + mode)) | 0x0f`:
      - Mode 0 (`0x040f`): 1 shot, output `1751 x 2599`
      - Mode 1 (`0x080f`): 2 shots, output `1751 x 2600`
      - Mode 2 (`0x100f`): 4 shots, output `3502 x 5198` (matches `vmware.log` Cycle 12!)
      - Mode 3 (`0x200f`): 8 shots, output `3502 x 5199`
    - `+0x10`: `0` (crop/trim flag)
    - `+0x14..+0x20`: `ccd_x0=148, ccd_y0=118, ccd_w=1752, ccd_h=1300`
    - `+0x24`: `1` (full-frame)
    - `+0x28..+0x48`: `0` (ICE/dust-removal off; optional ROI/LUT fields unused in standard full-frame)
    - `+0x4c`: `round(1023.5 - x0) = 876` (offset X)
    - `+0x50`: `round(1536.0 - 2*y0) = 1300` (offset Y)
    - `+0x54..+0x58`: `out_w, out_h` (e.g. `1751, 2599` for mode 0; `3502, 5198` for mode 2)
    - `+0x5c`: `magni = 58` (`0x3a`)
    - `+0x60`: `0`
- **`0x7110 FINESCAN_EXECUTION_RES` (76 B = 19 u32)** (`Event_S963_R314` `0x433880`, `Event_S964_R202` `0x433f70`, `Event_S965_I956` `0x434300`):
  - `+0x04`: `status` (0 = OK)
  - `+0x08`: `w08`
  - `+0x0c`: `frame`
  - `+0x10..+0x2b` (**Area A — Rectify**): standard 7-u32 CMM `TagArea`, `nblocks = 1`, size `(ccd_w/8) * (ccd_h/4) * 6`
    (for `1752 x 1300`: `219 * 325 * 6` or `218 * 324 * 6 = 423,792 B = 25*16384 + 14192`, matching `vmware.log` `L221325` final URB!).
  - `+0x2c..+0x47` (**Area B — Image**): standard 7-u32 CMM `TagArea`, `nblocks = shots` (`1/2/4/8`), `size` = **per-block**
    size (`ceil(ccd_w / 3) * ccd_h * 16` B; for `1752 x 1300`: `584 * 1300 * 16 = 12,147,200 B` per shot).
  - `+0x48`: `w48`
  - Explains `vmware.log` Cycle 12's 30 DTM transfers across 6 frames: `4 Image shots + 1 Rectify = 5 DTM pulls/frame`.
- **Multi-block DTM transfer (`Ez2DtmApp.exe` `0x401bd0`, `0x401d40`)** [CODE]:
  - `TagArea.size` (`+0x08`) is the **per-block** byte size. For each `block = 1..=nblocks`, the host sends
    `DTM_READ_REQ (op=4, flag=2)` for `(tag, size, nblocks, block)`, reads `size` bytes from lch 2, sends
    `DTM_RELEASE_REQ (op=6)` for `(tag, block)`, and waits for `DTM_RELEASE_RES (op=5)`.
  - Both Area B (all `nblocks` Image shots) **and** Area A (Rectify) must be pulled and released so the scanner's
    CMM pool does not leak across frames.
- **Fine-scan image wire format (`SCcore.dll` `doChidori_1plane` `0x10001000`, `0x10003d30`, `0x100030f0`)** [CODE]:
  - Each shot block contains 4 sequential planes `[IR, B, G, R]` (each `ceil(ccd_w / 3) * 4 * ccd_h` bytes,
    packed 3 x 10-bit LE pixels per `u32` word, bits `0..10`, `10..20`, `20..30`).
  - `doChidori_1plane` reconstructs the 2:1 honeycomb CCD grid `(ccd_w, ccd_h)` into square pixels
    `(ccd_w - 1, 2 * ccd_h - 1)` (`1751 x 2599` for `1752 x 1300` single shot): even rows interpolate horizontal
    neighbors, odd rows interpolate vertical neighbors, preserving the hexagonal photosite layout.
- **`0x3119 FILMEJECT` & `0xb389 SK_STOP_IND`** (`ScanMain.exe` `0x43e531`, `0x43e813`):
  - `0x3119` (4 B) -> `0x7119` (8 B, `+0x04` status).
  - `0xb389` (4 B `{0x3101, 0x3301}`) is the optional pass-through stop indication to `sk0` (counterpart to `0xb38a`).

**0.2.17 changes**:
- `payload::finescan::s2_135(frame, mode)` builds the verified 100-byte `0x3110` payload; `payload::s2::sk_stop_ind()` adds `0xb389`.
- `prescan::FineScanReply` decodes `0x7110` (both Area A Rectify and Area B Image tag areas) and is wired into `status::describe_ec` alongside `0x7106`.
- `packed::chidori_1plane` and `packed::unpack_finescan_shot0` decode 4-plane 3x10-bit fine-scan blocks into `(ccd_w - 1) x (2*ccd_h - 1)` `Frame10` images.
- `Scanner::fetch_finescan` pulls & releases every shot block of Area B plus Area A (Rectify); `ScannerController::fine_worker` runs `0x3106 AF_EXECUTION` before reverse fine scans `N..1` (controlled by `QuickScanConfig::af_before_finescan`, default `true`, CLI `--no-af`), decodes shots, optionally writes `.bin` when `--raw` is set, and ejects once when `--eject` is set (fixing a duplicate eject in `probe.rs roll`).

### 3.24 0.2.18: Hardware-verified `0x3106` AF + `0x3110`/`0x7110` Fine Scan + USB 2.0 Bulk-IN ZLP fix & multi-roll loop [DATA]

**Hardware run of 0.2.17 (`sp500-roll-20261215-080524Z.log`)** [DATA]:
- `0x3106 AF_EXECUTION` on frame 6 succeeded in 3.07 s (`0x7106 status 0, w08=0xfd`).
- `0x3110 FINESCAN_EXECUTION` (100 B, Mode 0 1-shot) succeeded in 1.71 s:
  - `0x7110 status 0, frame 6`:
    - **Area A (Rectify):** `tag 0x01000023`, `size = 427,052` B (`0x6842c`, padded from `219 x 325 x 6 = 427,050` = `0x6842a`).
    - **Area B (Image):** `tag 0x01000022`, `size = 12,147,200` B (`0xb95a00` = `584 x 1300 x 16`, exact byte match; 3x10-bit LE pixels verified directly from captured `EP 0x82` payload).
- **Root cause of stop after Frame 6 Area B:** `12,147,200 = 23,725 * 512` is an exact multiple of the USB 2.0 High-Speed
  Bulk `wMaxPacketSize` (512 B). The SP500 hardware terminated the transfer on `EP 0x82` with a **Zero-Length Packet (ZLP)**.
  Because `LchLink::read_one` stopped reading once `body.len() == h.len`, that trailing ZLP stayed queued in `EP 0x82` and
  arrived as `IN 82 0 ok` on the first read of Area A (`427,052` B), where `chunk.is_empty()` aborted with `Error::Short`.

**0.2.18 changes**:
- `session::LchLink::read_one` (`LchType::LargeAnnounce`) consumes at most one leading 0-byte USB Bulk-IN ZLP on `Pipe::DataIn`
  when `body.is_empty()` (leaving real short reads / double-empty errors intact).
- `controller::ScannerController::film_present_now` evaluates `state_history` chronologically so a post-eject `0xb105` film-out
  clears an earlier roll's `0xb11e IND_FILM_135`; added `ScannerController::await_film_removed` and `sp500-probe roll --loop`
  for multi-roll scanning on a single open session without re-sending `PWRON`/`INITIALIZE`.

### 3.25 0.2.19: Hot-seat carrier link-error (`0x14b4`) recovery & full unthrottled S2 `0x3110`/`0x7110` capture [DATA]

A second Fujifilm S2 USB trace (`vmware_recovery.log`, 98 MB, 0 throttled lines) captured both:
1. **Hot-seat carrier recovery from `0x14b4` (`CmnFgComErr`) without power-cycling** [DATA]:
   - On startup with `0x14b4` (`words [0000 0000 0040 0000 0030 0000 ffff 000e]`), S2 still runs `PWRON` ->
     `0x3493` -> `0x3440` (`status 0x10`) -> `0x3130 WRT_MODE (0)` -> `0x3102 INITIALIZE` (`Luke_U_idfile.bin` -> `0x7102 status 0`).
   - S2 does **not** send `0xb38a` yet and does **not** close USB; it stays connected and keeps reading lch 0.
   - When the operator removes and re-seats the film carrier, the scanner automatically sends `0xb12a` (`0x15ee`),
     then initiates two inline `0x3128 UPLOAD` requests (`CyA10605006Aj.dat` 388 B and `CyA10605006Err.dat` 2,272 B).
   - **The host must stay connected to service those two `0x3128` uploads (`0x7128 status 0`)**; immediately after
     the second `0x7128`, the scanner sends `0xb105` with `cy = [12 01 10 04 02 10]` (carrier ready, red error lamp
     cleared), and S2 sends `0xb38a` (sk0 start) and proceeds normally.
2. **Unthrottled S2 `0x3110`/`0x7110` (6 frames, Mode 2, 4-shot) verification** [DATA]:
   - Confirms every offset of our 100-byte `0x3110` and 76-byte `0x7110` (Area A Rectify + Area B Image, Image
     blocks `1..4` pulled first, then Area A Rectify).
   - Reveals S2's per-frame RGB LED exposure parameters at `+0x28..+0x30` (e.g. `410, 763, 1138` on F06; `390, 740, 1056`
     on F05) and flags `+0x3c/+0x44/+0x48 = 1`, echoed as exposure readbacks in `0x7110` `hdr60/64/68` (saved for
     Milestone 3 color/exposure tuning).

**0.2.19 changes**:
- `Scanner::initialize_raw` defers `0xb38a` when `carrier_link_error_seen()` is true.
- `ScannerController::await_carrier_ready` keeps the USB session open while servicing `0x3128` uploads until
  `0xb105` reports the carrier ready (`!carrier_link_error && c.ready()`), then sends `0xb38a`.
- `sp500-probe roll` now enters `await_carrier_ready` instead of exiting immediately on `0x14b4`, so removing and
  re-seating the film carrier clears the error live just like Fujifilm S2.

### 3.26 0.2.20: Root cause of intermittent `0x14b4` during `PWRON` — missing PC `rtcsrv` (`0x1021`) [DATA]

Analysis of all 11 hardware `0x14b4` failures across `0.2.5`–`0.2.19` revealed the exact root cause:
- 1–2 ms after `PWRON 0x3101` arrives, `CyMain (0x3401)` sends **`0x1120 RTC_GET_TIME`** to **`0x1021` (PC `rtcsrv`)**
  (captured verbatim in `vmware.log` Cycle 6 `#51`: `3401 -> 1021 ec=1120 mlen=0`, answered 5 ms later by `#53` `1021 -> 3401 ec=5120 mlen=12`).
- Because `sp500-native` up to `0.2.19` did not host `0x1021`, the scanner's NN router broadcast 4× `0x9020 NN_RESOLVE_ROUTE [1021]`
  retries (`r0..r3`, spaced by `1.0100 s`) and timed out `1.0100 s` after `r3`, delivering `0x8020 NN_SEND_ERROR` back to `CyMain`.
- Across **all 11 hardware `0x14b4` logs** (even as `r3` varied across a 10.6 ms RTOS tick-phase spread from `+3.0210 s` to `+3.0316 s`),
  the `CyMain` error burst (`0xb12a 15ee` → `0xb12a 15ed` → `0xb105 CmnFgComErr` → `0xb129 0x14b4`) started at
  **`r3 + 1.0117 s ± 0.0002 s`** (1.7 ms after the `0x8020 NN_SEND_ERROR` timeout).

**0.2.20 changes**:
- `EdbClient` now hosts `0x1021` (`nn::pc::RTCSRV`) alongside `0x3101` (`PC_SCANMAIN`), announces `{0x1021, 0}` in S4 / L2 / `link_up`,
  and answers `0x9020 [0x1021]` immediately.
- `EdbClient::service` answers `0x1120 RTC_GET_TIME` with `0x5120` (12 B big-endian wall-clock timestamp) and `0x1126 RTC_SYNC`
  with `0x5126` (8 B request prefix + 12 B timestamp), matching Fujifilm S2 (`vmware.log` `#31/#46/#48/#52/#53/#58` and
  `vmware_recovery.log` `L2022`) byte-for-byte; classified `Class::ReadOnly` in `safety.rs`.
- `OrderedReplay` ignores unscripted host `0x9021 {0x1021,0}` / `0x5120` / `0x5126` frames so historical log replay tests remain aligned.

### 3.27 0.2.21: Hardware-verified full 6-frame roll + Frontier density rendering & 16-bit raw TIFF scaling [DATA + CODE]

Hardware run `sp500-roll-20261215-085519Z.log` (`0.2.20`) completed the entire roll end-to-end with zero errors:
- `0x1021` RTC sync answered `0x3021`, `0x3c01`, and `0x3401 CyMain` (immediately after `PWRON`); zero `0x14b4` link errors.
- Auto-length prescan (6/6 frames) -> `0x3106` AF -> reverse-order fine scan (`F06..F01`, all 6 × `12,147,200` B Image + `427,052` B Rectify, ZLP cleanly consumed) -> `0x3119` eject.

**0.2.21 rendering & raw export fixes**:
- `src/export.rs`: `*_raw.tif` now scales 10-bit sensor log-density codes (`0..=1023`) to full 16-bit (`(v << 6) | (v >> 4)`, `0..=65535`, lossless recovery via `u16 >> 6`) so raw TIFFs display at proper brightness instead of 6 stops dark (`1023/65535 = 1.56%`).
- `src/render.rs`: Replaced the double-lifted `t^(1/2.2)` curve on log-density data (which caused milky/washed-out shadows) with a Frontier-style density pipeline: generic SP500 Nega `FFPF` matrix + `INPUT_1DLUT_2` in density space, interior `0.3%..99.7%` levels, inverse-chroma-weighted neutral midtone balance, per-channel C/M/Y/D `Adjust`, and a Hurter-Driffield photographic paper curve (`density_span = 2.35`, `shoulder_k = 0.30`) -> sRGB OETF.
- `src/bin/probe.rs`: Added offline `sp500-probe rerender <scan.bin> [--raw]` command to re-render saved fine-scan or prescan `.bin` blocks without re-scanning film.
