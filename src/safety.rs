//! Safety policy: read-only by default. Anything that can move hardware (carrier, lamp/LED,
//! shutter, piezo, scan) or write to the scanner requires `allow_hw`.
//! Classification is conservative: unknown ECs are treated as hardware-moving.
use crate::ec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Infrastructure on the wire with no device action (nn routing). [CODE]
    Routing,
    /// Response built from memory only. [CODE] fw Gsgb_SendSpRes_POFFCHK 0x713b8 / _RUNNINGLOG 0x71434;
    /// absence of side effects in the request state machine is [ESTIMATE].
    ReadOnly,
    /// Moves or energises hardware, or changes device state.
    Hardware,
    /// Starts the application firmware from the loader (0x1077 / 0x1071). Needs `--start-app`.
    Boot,
}

pub fn classify(ec_: u16) -> Class {
    match ec_ {
        0x1020 | 0x1021 | 0x9020 | 0x9021 => Class::Routing,
        ec::POFFCHK | ec::RUNNINGLOG => Class::ReadOnly,
        // loader_load 0x1090: reads version strings from flash headers and asks Rsc_Satu for the H8S
        // version; no writes [CODE fw FUN_00032d8c case 0x1090].
        ec::LDR_1090 => Class::ReadOnly,
        ec::LDR_1077 | ec::LDR_TARGET_START => Class::Boot,
        // replies to scanner-initiated requests carry no action themselves [ESTIMATE]
        // 0x5120 / 0x5126 = PC rtcsrv (0x1021) wall-clock replies to 0x1120 / 0x1126 [DATA vmware.log]
        0x5120 | 0x5126 | 0x7124 | 0x7125 | 0x7128 => Class::ReadOnly,
        _ => Class::Hardware,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Policy { pub allow_hw: bool, pub dry_run: bool, pub allow_boot: bool }

impl Policy {
    pub fn read_only() -> Self { Self { allow_hw: false, dry_run: false, allow_boot: false } }
    pub fn check(&self, ec_: u16) -> Result<(), String> {
        match classify(ec_) {
            Class::Hardware if !self.allow_hw => Err(format!(
                "refused {} (ec {ec_:#06x}): may move/energise hardware; re-run with --allow-hw", ec::name(ec_))),
            Class::Boot if !self.allow_boot => Err(format!(
                "refused {} (ec {ec_:#06x}): starts the scanner application firmware; re-run with --start-app", ec::name(ec_))),
            _ => Ok(()),
        }
    }
}
