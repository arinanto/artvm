// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use crate::error::Trap;
use crate::memory::MmioDevice;

/// The VM's one MMIO device: a write-only character port.
///
/// Its whole surface is offset 0 of slot 0 — the 64-bit address
/// `0x02_00_0000_0000_0000`. A write there prints the low byte of whatever
/// value and width arrived, so one `WMB` emits one character and nothing adds
/// line breaks on its own. Every read traps `BusFault`, and so does a write to
/// any other offset below `size()`: the device holds no state, so there is
/// nothing to read back. Offsets at or past `size()` never arrive — `Memory`
/// refuses those before dispatch.
pub struct StdoutDevice {}

impl StdoutDevice {
    pub const fn new() -> Self {
        Self {}
    }
}

impl MmioDevice for StdoutDevice {
    fn size(&self) -> u64 {
        8 // the port is 64-bit wide, but `write` accepts offset 0 only
    }

    fn read(&self, _addr: u64, _width: usize) -> Result<&[u8], Trap> {
        Err(Trap::BusFault)
    }

    fn write(&mut self, addr: u64, width: usize, data: &[u8]) -> Result<(), Trap> {
        if width == 0 || data.len() < width {
            return Err(Trap::BusFault);
        }
        let end = addr
            .checked_add(width as u64)
            .ok_or(Trap::OutOfBoundAccess)?;
        if end > 8 {
            return Err(Trap::OutOfBoundAccess);
        }

        match addr {
            0 => {
                let slice = &data[..width];
                if width == 1 {
                    print!("{}", slice[0] as char);
                } else {
                    // Still one character: a wider write is a caller's
                    // convenience, not a second output channel.
                    print!("{}", slice[0] as char);
                }
            }
            _ => return Err(Trap::BusFault),
        }

        Ok(())
    }
}
