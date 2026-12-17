//! Transport abstraction over the four bulk pipes. Backends: `mock::MockScanner` (tests),
//! `usb::UsbScanner` via `nusb` (WinUSB on Windows, IOKit on macOS, usbfs on Linux).
use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pipe { DataOut, DataIn, MsgOut, MsgIn, IntIn }
impl Pipe {
    pub fn endpoint(self) -> u8 {
        use crate::ids::ep::*;
        match self { Pipe::DataOut => DATA_OUT, Pipe::DataIn => DATA_IN, Pipe::MsgOut => MSG_OUT, Pipe::MsgIn => MSG_IN, Pipe::IntIn => INT_IN }
    }
}

pub trait Transport {
    fn write(&mut self, pipe: Pipe, data: &[u8], timeout_ms: u32) -> Result<usize>;
    fn read(&mut self, pipe: Pipe, max: usize, timeout_ms: u32) -> Result<Vec<u8>>;
}
