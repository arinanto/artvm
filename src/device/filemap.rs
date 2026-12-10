// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use crate::error::Trap;
use crate::memory::MmioDevice;
use std::fs::File;
use std::io::Error;

use memmap2::{Mmap, MmapMut};

const DATA_END: u64 = 0x0FFF_FFFF_FFFF; // Up to 16 TiB data window
// const CTRL_BASE: u64 = 0x1000_0000_0000;
const CTRL_END: u64 = 0x1000_0000_0016; // Small control region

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
    length: u64,           // Rust complained like a bitch with u64
    length_bytes: [u8; 8], // Rust complained like a bitch with u64
    authorization: FileMapAuthorization,
    current_mode: FileMapMode,
    file: File,
    mmap: Option<Mmap>,
    mutable_mmap: Option<MmapMut>,
}

impl FileMapDevice {
    pub fn new(file: File, authorization: FileMapAuthorization) -> Result<Self, Error> {
        let starting_length = file.metadata().unwrap().len(); // unwrap here is fine since this is before VM start

        Ok(Self {
            length: starting_length,
            length_bytes: starting_length.to_le_bytes(),
            authorization,
            current_mode: FileMapMode::Closed, // Default to read mode
            file: file,
            mmap: const { None },
            mutable_mmap: const { None },
        })
    }

    fn read_contents(&self, addr: u64, width: usize) -> Result<&[u8], Trap> {
        if self.current_mode == FileMapMode::Closed || self.mmap.is_none() {
            return Err(Trap::BusFault);
        }

        if addr >= self.length {
            return Err(Trap::OutOfBoundAccess);
        }

        if width != 1 {
            return Err(Trap::BusFault); // only support byte operation for now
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
        if self.authorization != FileMapAuthorization::ReadWrite {
            return Err(Trap::BusFault);
        }

        if self.current_mode != FileMapMode::ReadWrite || self.mutable_mmap.is_none() {
            return Err(Trap::BusFault);
        }

        if addr >= self.length {
            return Err(Trap::OutOfBoundAccess);
        }

        if width != 1 {
            return Err(Trap::BusFault); // only support byte operation for now
        }

        if addr % (width as u64) != 0 {
            return Err(Trap::BusFault);
        }

        let start = usize::try_from(addr).map_err(|_| Trap::BusFault)?;
        let end = start.checked_add(width).ok_or(Trap::BusFault)?;

        let mmap = self.mutable_mmap.as_mut().ok_or(Trap::BusFault)?;
        let slice = mmap.get_mut(start..end).ok_or(Trap::BusFault)?;
        slice.copy_from_slice(data);

        Ok(())
    }

    fn get_authorization(&self) -> &[u8] {
        match self.authorization {
            FileMapAuthorization::Read => &[1],
            FileMapAuthorization::ReadWrite => &[2],
        }
    }

    fn get_current_mode(&self) -> &[u8] {
        match self.current_mode {
            FileMapMode::Closed => &[0],
            FileMapMode::Read => &[1],
            FileMapMode::ReadWrite => &[2],
        }
    }

    fn refresh_state(&mut self) -> Result<(), Trap> {
        match self.current_mode {
            FileMapMode::Closed => {
                drop(self.mmap.take());
                if let Some(mmap) = self.mutable_mmap.take() {
                    mmap.flush().map_err(|_| Trap::IOFault)?; // Crude error handling for now
                }
            }
            FileMapMode::Read | FileMapMode::ReadWrite => {
                if self.mmap.is_some() || self.mutable_mmap.is_some() {
                    return Err(Trap::BusFault); // paranoid checks
                }

                let mmap = unsafe { Mmap::map(&self.file).map_err(|_| Trap::IOFault)? };
                self.mmap = Some(mmap);

                if self.current_mode == FileMapMode::ReadWrite {
                    let mut_mmap =
                        unsafe { MmapMut::map_mut(&self.file).map_err(|_| Trap::IOFault)? };
                    self.mutable_mmap = Some(mut_mmap);
                }
            }
        };

        Ok(())
    }

    fn set_current_mode(&mut self, mode_flag: &[u8]) -> Result<(), Trap> {
        if mode_flag.len() < 1 {
            return Err(Trap::BusFault);
        }

        self.current_mode = match mode_flag[0] {
            0 => FileMapMode::Closed,
            1 | 2 => {
                if self.current_mode != FileMapMode::Closed {
                    return Err(Trap::BusFault);
                } else {
                    match mode_flag[0] {
                        1 => FileMapMode::Read,
                        2 => {
                            if self.authorization != FileMapAuthorization::ReadWrite {
                                return Err(Trap::BusFault);
                            } else {
                                FileMapMode::ReadWrite
                            }
                        }
                        _ => return Err(Trap::BusFault),
                    }
                }
            }
            _ => return Err(Trap::BusFault),
        };

        self.refresh_state()
    }

    fn set_file_len(&mut self, size: &[u8]) -> Result<(), Trap> {
        if self.authorization != FileMapAuthorization::ReadWrite {
            return Err(Trap::BusFault);
        }

        if self.current_mode != FileMapMode::Closed || self.mutable_mmap.is_some() {
            return Err(Trap::BusFault);
        }

        self.length_bytes = size.try_into().map_err(|_| Trap::BusFault)?;
        self.length = u64::from_le_bytes(self.length_bytes);
        self.file.set_len(self.length).map_err(|_| Trap::IOFault)?;

        Ok(())
    }
}

impl MmioDevice for FileMapDevice {
    /// Tells the main memory bus the total address span owned by this slot.
    /// Must reach the end of the control region so control accesses aren't blocked by the bus.
    fn size(&self) -> u64 {
        CTRL_END
    }

    fn read(&self, addr: u64, width: usize) -> Result<&[u8], Trap> {
        match addr {
            // 1. Bulk data window (0x0000_0000_0000 ..= 0x0FFF_FFFF_FFFF)
            0..=DATA_END => self.read_contents(addr, width),

            // 2. Small control region (exact 8-byte aligned registers)
            0x1000_0000_0000 => Ok(self.get_authorization()),
            0x1000_0000_0001 => Ok(self.get_current_mode()),
            0x1000_0000_0008 => Ok(&self.length_bytes), // This is where Rust is bitching with u64

            // 3. Unaligned offsets inside CTRL_BASE..=CTRL_END or anything above
            _ => Err(Trap::BusFault),
        }
    }

    fn write(&mut self, addr: u64, width: usize, data: &[u8]) -> Result<(), Trap> {
        match addr {
            0..=DATA_END => self.write_contents(addr, width, data),

            0x1000_0000_0000 => Err(Trap::BusFault), // Read-only ID register
            0x1000_0000_0001 => self.set_current_mode(data),
            0x1000_0000_0008 => self.set_file_len(data),

            // Anything above 0x1000_0000_0015 (up to 0xFFFF_FFFF_FFFF) traps
            _ => Err(Trap::BusFault),
        }
    }
}
