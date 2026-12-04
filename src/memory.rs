// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use crate::error::{Trap, VmError};

const ROM_SIZE: usize = 64 * 1024 * 1024;

const REGION_SHIFT: u32 = 56;
const REGION_ROM: u8 = 0x00;
const REGION_RAM: u8 = 0x01;
const REGION_DEV: u8 = 0x02;

const OFFSET_MASK: u64 = (1 << REGION_SHIFT) - 1;

const DEV_SLOT_SHIFT: u32 = 48;
const DEV_SLOT_MASK: u64 = 0xFF;
const DEV_OFFSET_MASK: u64 = (1 << DEV_SLOT_SHIFT) - 1;

pub trait MmioDevice {
    fn size(&self) -> u64;
    fn read(&mut self, offset: u64, width: usize) -> Result<u64, Trap>;
    fn write(&mut self, offset: u64, width: usize, val: u64) -> Result<(), Trap>;
}

pub struct Memory {
    rom: Box<[u8]>, // [0x0000_0000_0000_0000 .. 0x0000_0000_03FF_FFFF] 64 MiB read-only memory where the first program is loaded on VM start
    ram: Box<[u8]>, // [0x0100_0000_0000_0000 .. + ram.len()] Main memory configurable up to 64 PiB address wise (almost impossible on real machine) during startup
    mmio: Vec<Box<dyn MmioDevice>>, // [0x02nn_0000_0000_0000 .. 0x02nn_FFFF_FFFF_FFFF] Attachable devices where [nn] is the index such as IO and the likes for the future
}

impl Memory {
    pub fn init(rom_image: &[u8], ram_size: usize) -> Result<Self, VmError> {
        if rom_image.len() > ROM_SIZE {
            return Err(VmError::InitializationFailure(format!(
                "ROM image is too large: {} bytes > {} bytes",
                rom_image.len(),
                ROM_SIZE
            )));
        }

        // Allocates directly on the heap instead of the stack
        let mut rom_init = vec![0u8; ROM_SIZE].into_boxed_slice();
        rom_init[..rom_image.len()].copy_from_slice(rom_image);

        Ok(Memory {
            rom: rom_init,
            ram: vec![0; ram_size].into_boxed_slice(),
            mmio: Vec::new(),
        })
    }

    fn region(addr: u64) -> u8 {
        (addr >> REGION_SHIFT) as u8
    }

    fn offset(addr: u64) -> u64 {
        addr & OFFSET_MASK
    }

    pub fn read(&mut self, addr: u64, len: u64) -> Result<Vec<u8>, Trap> {
        let len_usize = usize::try_from(len).map_err(|_| Trap::OutOfBoundAccess { addr, len })?;
        let offset = Self::offset(addr);
        let end = offset
            .checked_add(len)
            .ok_or(Trap::OutOfBoundAccess { addr, len })?;
        let end_usize = usize::try_from(end).map_err(|_| Trap::OutOfBoundAccess { addr, len })?;
        let off_usize =
            usize::try_from(offset).map_err(|_| Trap::OutOfBoundAccess { addr, len })?;

        match Self::region(addr) {
            REGION_ROM => {
                if end_usize > self.rom.len() {
                    return Err(Trap::OutOfBoundAccess { addr, len });
                }
                Ok(self.rom[off_usize..end_usize].to_vec())
            }
            REGION_RAM => {
                if end_usize > self.ram.len() {
                    return Err(Trap::OutOfBoundAccess { addr, len });
                }
                Ok(self.ram[off_usize..end_usize].to_vec())
            }
            REGION_DEV => Err(Trap::UnimplementedFeature(String::from(
                "mmio device dispatch",
            ))),
            _ => Err(Trap::BusFault {
                addr,
                width: len_usize,
            }),
        }
    }

    pub fn write(&mut self, addr: u64, data: &[u8]) -> Result<(), Trap> {
        let len_u64 = u64::try_from(data.len()).map_err(|_| Trap::BusFault {
            addr,
            width: data.len(),
        })?;
        let offset = Self::offset(addr);
        let end = offset
            .checked_add(len_u64)
            .ok_or(Trap::OutOfBoundAccess { addr, len: len_u64 })?;
        let end_usize =
            usize::try_from(end).map_err(|_| Trap::OutOfBoundAccess { addr, len: len_u64 })?;
        let off_usize =
            usize::try_from(offset).map_err(|_| Trap::OutOfBoundAccess { addr, len: len_u64 })?;

        match Self::region(addr) {
            REGION_ROM => Err(Trap::BusFault {
                addr,
                width: data.len(),
            }),
            REGION_RAM => {
                if end_usize > self.ram.len() {
                    return Err(Trap::OutOfBoundAccess { addr, len: len_u64 });
                }
                self.ram[off_usize..end_usize].copy_from_slice(data);
                Ok(())
            }
            REGION_DEV => Err(Trap::UnimplementedFeature(String::from(
                "mmio device dispatch",
            ))),
            _ => Err(Trap::BusFault {
                addr,
                width: data.len(),
            }),
        }
    }
}
