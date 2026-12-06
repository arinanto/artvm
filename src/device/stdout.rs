use crate::error::Trap;
use crate::memory::MmioDevice; // adjust module path to match your crate layout

/// Minimal write-only MMIO character/register device backed by a fixed byte buffer.
/// Writing to `addr == 0` emits bytes to stdout; reading returns a zero-padded slice
/// backed by `read_buf` with lifetime `'self`.
pub struct StdoutDevice {}

impl StdoutDevice {
    pub const fn new() -> Self {
        Self {}
    }
}

impl MmioDevice for StdoutDevice {
    fn size(&self) -> u64 {
        8 // Support u64 even if it's useless and discarded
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
                    // For wider writes, emit the low byte (or iterate bytes depending on device spec).
                    print!("{}", slice[0] as char);
                }
            }
            _ => return Err(Trap::BusFault),
        }

        Ok(())
    }
}
