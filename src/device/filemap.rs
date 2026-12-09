// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use crate::error::Trap;
use crate::memory::MmioDevice;
use std::fs::File;
use std::io::Error;

use memmap2::MmapMut;

const DATA_END: u64 = 0x0FFF_FFFF_FFFF; // Up to 16 TiB data window
const CTRL_BASE: u64 = 0x1000_0000_0000;
const CTRL_END: u64 = 0x1000_0000_003F; // Small 64-byte control region

#[derive(PartialEq)]
pub enum FileMapAuthorization {
    Read,
    ReadWrite,
}

#[derive(PartialEq)]
pub enum FileMapMode {
    Closed,
    Read,
    ReadWrite,
}

pub struct FileMapDevice {
    max_length: [u8; 8], // Rust complained like a bitch with u64
    authorization: FileMapAuthorization,
    current_mode: FileMapMode,
    file: File,
    mmap: Option<MmapMut>,
}

impl FileMapDevice {
    pub fn new(
        file: File,
        max_size: u64,
        authorization: FileMapAuthorization,
    ) -> Result<Self, Error> {
        // let contents = match authorization {
        //     FileMapAuthorization::Read => MapContents::Read(unsafe { Mmap::map(&file)? }),
        //     FileMapAuthorization::ReadWrite => {
        //         MapContents::ReadWrite(unsafe { MmapMut::map_mut(&file)? })
        //     }
        // };

        Ok(Self {
            max_length: max_size.to_le_bytes(),
            authorization,
            current_mode: FileMapMode::Closed, // Default to read mode
            file: file,
            mmap: const { None },
        })
    }

    fn read_contents(&self, addr: u64, width: usize) -> Result<&[u8], Trap> {
        if addr >= self.file.metadata().unwrap().len() {
            return Err(Trap::OutOfBoundAccess);
        }

        match width {
            1 | 2 | 4 | 8 => {}
            _ => return Err(Trap::BusFault),
        }

        if addr % (width as u64) != 0 {
            return Err(Trap::BusFault);
        }

        let start = usize::try_from(addr).map_err(|_| Trap::BusFault)?;
        let end = start.checked_add(width).ok_or(Trap::BusFault)?;

        let mmap = self.mmap.as_ref().ok_or(Trap::BusFault)?;
        mmap.get(start..end).ok_or(Trap::BusFault)
    }

    fn write_contents(&mut self, addr: u64, width: usize, data: &[u8]) -> Result<(), Trap> {
        if addr >= self.file.metadata().unwrap().len() {
            return Err(Trap::OutOfBoundAccess);
        }

        match width {
            1 | 2 | 4 | 8 if data.len() == width => {}
            _ => return Err(Trap::BusFault),
        }

        if addr % (width as u64) != 0 {
            return Err(Trap::BusFault);
        }

        let start = usize::try_from(addr).map_err(|_| Trap::BusFault)?;
        let end = start.checked_add(width).ok_or(Trap::BusFault)?;

        let mmap = self.mmap.as_mut().ok_or(Trap::BusFault)?;
        let slice = mmap.get_mut(start..end).ok_or(Trap::BusFault)?;
        slice.copy_from_slice(data);

        Ok(())
    }

    fn get_authorization(&self) -> &[u8] {
        match self.authorization {
            FileMapAuthorization::Read => &[0],
            FileMapAuthorization::ReadWrite => &[1],
        }
    }

    fn get_current_mode(&self) -> &[u8] {
        match self.current_mode {
            FileMapMode::Closed => &[0],
            FileMapMode::Read => &[1],
            FileMapMode::ReadWrite => &[2],
        }
    }

    fn close_file(&mut self) -> FileMapMode {
        if let Some(mmap) = self.mmap.take() {
            mmap.flush().unwrap(); // Crude error handling for now
        }
        FileMapMode::Closed
    }

    fn set_current_mode(&mut self, mode_flag: &[u8]) -> Result<(), Trap> {
        if self.current_mode != FileMapMode::Closed {
            return Err(Trap::BusFault); // Must be closed before changing mode
        }

        if mode_flag.len() < 1 {
            return Err(Trap::BusFault);
        }

        if mode_flag[0] == 1 {
            let mmap = unsafe { MmapMut::map_mut(&self.file).unwrap() };
            self.mmap = Some(mmap);
            self.current_mode = FileMapMode::Read;
        }

        self.current_mode = match mode_flag[0] {
            0 => self.close_file(),
            1 => FileMapMode::Read,
            2 => {
                if self.authorization != FileMapAuthorization::ReadWrite {
                    return Err(Trap::BusFault);
                } else {
                    FileMapMode::ReadWrite
                }
            }
            _ => return Err(Trap::BusFault),
        };

        let mmap = unsafe { MmapMut::map_mut(&self.file).unwrap() };
        self.mmap = Some(mmap);

        Ok(())
    }

    fn set_file_len(&mut self, size: &[u8]) -> Result<(), Trap> {
        if self.current_mode != FileMapMode::Closed || !self.mmap.is_none() {
            return Err(Trap::BusFault);
        }

        let target: [u8; 8] = size.try_into().map_err(|_| Trap::BusFault)?;
        let max_length_u64 = u64::from_le_bytes(self.max_length);
        let target_u64 = u64::from_le_bytes(target);
        if target_u64 > max_length_u64 {
            return Err(Trap::OutOfBoundAccess);
        }
        self.file.set_len(target_u64).unwrap();

        Ok(())
    }
}

impl MmioDevice for FileMapDevice {
    /// Tells the main memory bus the total address span owned by this slot.
    /// Must reach the end of the control region so control accesses aren't blocked by the bus.
    fn size(&self) -> u64 {
        CTRL_END + 1 // 0x1000_0000_0040
    }

    fn read(&self, addr: u64, width: usize) -> Result<&[u8], Trap> {
        match addr {
            // 1. Bulk data window (0x0000_0000_0000 ..= 0x0FFF_FFFF_FFFF)
            0..=DATA_END => self.read_contents(addr, width),

            // 2. Small control region (exact 8-byte aligned registers)
            0x1000_0000_0000 => Ok(self.get_authorization()),
            0x1000_0000_0001 => Ok(self.get_current_mode()),
            0x1000_0000_0002 => Ok(&self.max_length), // This is where Rust is bitching with u64
            // 0x1000_0000_0010 => self.read_reg_len(size),
            // 0x1000_0000_0018 => self.read_reg_irq(size),

            // 3. Unaligned offsets inside CTRL_BASE..=CTRL_END or anything above
            _ => Err(Trap::BusFault),
        }
    }

    fn write(&mut self, addr: u64, width: usize, data: &[u8]) -> Result<(), Trap> {
        match addr {
            0..=DATA_END => self.write_contents(addr, width, data),

            0x1000_0000_0000 => Err(Trap::BusFault), // Read-only ID register
            0x1000_0000_0001 => self.set_current_mode(data),
            0x1000_0000_0002 => self.set_file_len(data),
            // 0x1000_0000_0018 => self.write_reg_irq(size, val),

            // Anything above 0x1000_0000_0018 (up to 0xFFFF_FFFF_FFFF) traps
            _ => Err(Trap::BusFault),
        }
    }
}
