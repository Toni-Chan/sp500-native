//! Device identity and USB topology.

/// USB vendor ID, Fuji Photo Film. [DATA] LUKEUSBDRV.INF `USB\VID_04CB&PID_6121`; firmware device descriptor @ fw VA 0x167428.
pub const USB_VID: u16 = 0x04CB;
/// USB product ID (SP500 "Luke"). [DATA] same sources; only PID seen in the XP SYSTEM hive (no re-enumeration).
pub const USB_PID: u16 = 0x6121;
/// bcdDevice. [DATA] hive HardwareID `Rev_0100`; descriptor bytes `00 01`.
pub const USB_BCD_DEVICE: u16 = 0x0100;
/// Vendor-specific interface class/subclass/protocol. [DATA] descriptor + CompatibleIDs `USB\Class_ff&SubClass_00&Prot_00`.
pub const USB_IF_CLASS: (u8, u8, u8) = (0xFF, 0x00, 0x00);
/// Original setup class / device-interface GUID. [DATA] INF ClassGUID; [CODE] LukeUsbDp.exe VA 0x4055f8.
pub const LUKE_CLASS_GUID: &str = "{EB40A4CF-0404-44CE-AD40-C749C227E3F9}";
/// Original kernel driver max transfer size. [DATA] INF `MaximumTransferSize` = 0x4000.
pub const LUKE_MAX_TRANSFER: usize = 0x4000;
/// Scanner-side USB device controller on the PPC PCI bus. [CODE] fw PCI probe (vendor 0x136B, device 0xFF03).
pub const FW_USB_CTRL_PCI: (u16, u16) = (0x136B, 0xFF03);

/// Bulk/interrupt endpoints, in descriptor order (= LukeUsbDrv pipe index). [DATA] fw VA 0x167428.
pub mod ep {
    /// Pipe 0: large data OUT (host->scanner). bulk, 512 B HS.
    pub const DATA_OUT: u8 = 0x01;
    /// Pipe 1: large data IN (scanner->host). bulk, 512 B HS.
    pub const DATA_IN: u8 = 0x82;
    /// Pipe 2: lch header / short message OUT. bulk, 512 B HS.
    pub const MSG_OUT: u8 = 0x03;
    /// Pipe 3: lch header / short message IN. bulk, 512 B HS.
    pub const MSG_IN: u8 = 0x84;
    /// Pipe 4: interrupt IN, 8 B, bInterval 8. Not opened by LukeUsbDp. [CODE] purpose UNKNOWN.
    pub const INT_IN: u8 = 0x85;
}

/// High-speed is mandatory: LukeUsbDp FUN_00401740 raises error 0x1c26 unless pipe-1 wMaxPacketSize==512. [CODE]
pub const REQUIRE_HIGH_SPEED: bool = true;
pub const HS_MAX_PACKET: u16 = 512;

/// nn-system object IDs (oid). [DATA] fw object table 0x166db0..0x167044 unless noted.
pub mod oid {
    pub const PC_SCANMAIN: u16 = 0x3101;      // [CODE] ScanMain EDB sid (FUN_0040a660 writes 0x3101)
    pub const PC_SCANMAIN_MNT: u16 = 0x3102;  // [CODE] maintenance object
    pub const PC_USBGWAY: u16 = 0x1053;       // [CODE] PC USB gateway (nnSystem_PC)
    pub const PC_SCANSDLT: u16 = 0x1033;      // [CODE] PC firmware loader (scansdlt)
    pub const GMB_MAIN: u16 = 0x3201;         // Gsgb_Main: application entry for all scan requests
    pub const GMB_IMCR: u16 = 0x3202;
    pub const SK0_MAIN: u16 = 0x3301;
    pub const SK0_GIA: u16 = 0x3302;
    pub const SK0_LOG: u16 = 0x3303;
    pub const SK0_BRG: u16 = 0x3304;
    pub const RSC_SATU: u16 = 0x3305;
    pub const CY_MAIN: u16 = 0x3401;          // carrier
    pub const RSC_CY: u16 = 0x3402;
    pub const GMB_GTLM: u16 = 0x3c01;
    pub const LOADER_LOAD: u16 = 0x3030;
    pub const LOADER_BOOT: u16 = 0x3031;
    pub const CXX_LOAD: u16 = 0x3032;
    pub const USB_GWAY: u16 = 0x3053;
    pub const ADAM12: u16 = 0x3012;
    pub const EVE: u16 = 0x3013;
    pub const PINGSERV: u16 = 0x3014;
    pub const TRCSERV: u16 = 0x3020;
    pub const RTCSRV: u16 = 0x3021;
    pub const TESTTSK: u16 = 0x3040;
}

/// Logical channel indices. [CODE] fw myDevOpen 0x299dc (lch 0), GDTM_Initialize 0x497c0 (1,2,3);
/// PC nnSystem_PC FUN_0040aa60 opens 0, Ez2DtmApp opens 1 and 2.
pub mod lch_index {
    pub const EDB: u8 = 0;
    pub const DTM_CTRL: u8 = 1;
    pub const DTM_DATA_LOW: u8 = 2;
    pub const DTM_DATA_HIGH: u8 = 3; // opened by fw; not opened by Ez2DtmApp [CODE]
}
