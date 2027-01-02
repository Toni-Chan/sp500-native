//! sp500-core: clean-room protocol core for the Fujifilm Frontier SP500 scanner.
//!
//! Layering (see docs/PROTOCOL.md):
//!   USB bulk pipes -> `lch` (logical channel framing) -> `edb` (nn-system messages)
//!   -> application event codes (`ec`) ; bulk image data via `dtm` on lch 1/2.
//!
//! Every constant here carries a provenance tag in its doc comment:
//! [CODE] = read from disassembly/decompilation, [DATA] = read from a file,
//! [ESTIMATE] = inferred, must be confirmed on hardware.
pub mod ids;
pub mod lch;
pub mod edb;
pub mod ec;
pub mod layouts;
pub mod payload;
pub mod dtm;
pub mod transport;
pub mod mock;
pub mod decode;
pub mod dx;
pub mod expcorr;
pub mod exif;
pub mod tiff;
pub mod calib;
pub mod session;
pub mod capture;
pub mod safety;
pub mod handshake;
pub mod packed;
pub mod frontier_setup;
pub mod frontier_tables;
pub mod render;
pub mod scanflow;
pub mod nn;
pub mod replay;
pub mod status;
pub mod upload;
pub mod idfile;
pub mod prescan;
pub mod stitch;
pub mod controller;
pub mod pcapimport;
#[cfg(feature = "usb")]
pub mod usb;
#[cfg(feature = "export")]
pub mod export;
#[cfg(feature = "export")]
pub mod contact_sheet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Short { need: usize, got: usize },
    BadHeader(&'static str),
    TooLarge(usize),
    UnknownEc(u16),
    Timeout,
    Device(u32),
    Io(String),
    Refused(String),
    /// The scanner router reported 0x8020 NN_SEND_ERROR for our request (see nn::SendError).
    Undeliverable { did: u16, ec: u16, reason: u16 },
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{self:?}") }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
