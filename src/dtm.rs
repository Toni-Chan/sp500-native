//! DTM (data transfer manager) control messages on lch 1; bulk blocks on lch 2 (and 3).
//!
//! Control messages are arrays of big-endian u32. PC swaps every u32 (Ez2DtmApp FUN_00403360)
//! and the fw reads them natively. Common header: `[type, txid, status, body_len, body...]`. [CODE]
//! Ez2DtmApp builders at ~0x4027xx-0x403xxx set word0=type, word1=FUN_00404370() (txid),
//! word3=body length; replies are checked for type, echoed txid and status==0.
//! Field meanings beyond the header are [ESTIMATE].

pub const CTRL_RECV_LEN: usize = 0x28; // fw GDTM_ControlCommandRecv reads 0x28 bytes [CODE]

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtmType {
    /// scanner->PC, 0x14 bytes. fw GDTM_DataWriteReqFunc sends {1, id, 0, 4, ch}. [CODE] "write request ack/ready" [ESTIMATE]
    ScnReady = 1,
    /// PC->scanner, 0x1c bytes (body 0xc): {.., tag=+0x40, .., +0x3c, ch=2}. [CODE] "open/announce transfer" [ESTIMATE]
    PcOpen = 2,
    /// scanner->PC, 0x14 bytes: fw GDTM_DataWriteEvtFunc {3, id, status, 4, x}. [CODE] "write done" [ESTIMATE]
    ScnWriteDone = 3,
    /// PC->scanner, 0x28 bytes (body 0x18): `{4, txid, 0, 0x18, tag, size, nblocks, block+1, 2, flag}`.
    /// [CODE] Ez2DtmApp FUN_00401d40 (job fields +0x40 tag, +0x48 block size, +0x44 block count, +0x50 flag)
    /// and fw GDTM_DataReadReqFunc 0x49a38 (word 5 is compared with the CMM block size, word 7 is the
    /// 1-based block number, word 8 selects the data lch: 2 = low = lch 2). `flag` = ScanMain's
    /// `(FUN_0044f130() != 0) + 1` (1 or 2; meaning UNKNOWN, value 1 or 2 only).
    PcReadReq = 4,
    /// scanner->PC, 0x14 bytes; PC waits for this after type 6. [CODE] "read done" [ESTIMATE]
    ScnReadDone = 5,
    /// PC->scanner, 0x20 bytes (body 0x10): `{6, txid, 0, 0x10, tag, nblocks, block+1, 2}`. [CODE] Ez2DtmApp
    /// FUN_00401d40 and fw GDTM_DataReadEvtFunc 0x49c40: when word 5 == word 6 (last block) the fw frees
    /// (MemFree) or locks the CMM block, then answers type 5. "release/commit" [ESTIMATE name]
    PcRelease = 6,
    /// PC->scanner, 0x1c bytes (body 0xc): {7, txid, 0, 0xc, a, b, c}; expects reply type 8 w/ same txid, status 0, result at +0x14. [CODE]
    PcQuery = 7,
    /// scanner->PC reply to 7, 0x14 bytes. [CODE]
    ScnQueryRes = 8,
    /// scanner->PC, 0x10 bytes. [CODE] meaning UNKNOWN
    Scn10 = 10,
    /// scanner->PC, 0x10 bytes. [CODE] meaning UNKNOWN
    Scn12 = 12,
}

/// Expected length of scanner->PC control messages by type. [CODE] Ez2DtmApp FUN_00402f30.
pub fn expected_len(t: u32) -> Option<usize> {
    match t { 1 | 3 | 5 | 8 => Some(0x14), 10 | 12 => Some(0x10), _ => None }
}

pub fn encode(words: &[u32]) -> Vec<u8> { words.iter().flat_map(|w| w.to_be_bytes()).collect() }
pub fn decode(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// Build a type-4 read request exactly as Ez2DtmApp lays it out [CODE]: `size` is the block size
/// in bytes (the fw rejects a request larger than the CMM block), `nblocks` the number of blocks of
/// the transfer, `block` the 0-based block index, `flag` 1 or 2 (see `DtmType::PcReadReq`).
pub fn read_req(txid: u32, tag: u32, size: u32, nblocks: u32, block: u32, flag: u32) -> Vec<u8> {
    encode(&[DtmType::PcReadReq as u32, txid, 0, 0x18, tag, size, nblocks, block + 1, 2, flag])
}

/// Build the type-6 release that follows the data of block `block` [CODE Ez2DtmApp FUN_00401d40].
pub fn release_req(txid: u32, tag: u32, nblocks: u32, block: u32) -> Vec<u8> {
    encode(&[DtmType::PcRelease as u32, txid, 0, 0x10, tag, nblocks, block + 1, 2])
}

/// Firmware-internal DTM task ids (msgQ), for reading fw logs. [CODE] GDTM_Initialize.
pub mod task { pub const MAIN: u16 = 0x2130; pub const CTRL_RECV: u16 = 0x2131; pub const CTRL_SEND: u16 = 0x2132;
               pub const LOW: u16 = 0x2133; pub const HIGH: u16 = 0x2134; }
