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

/// A device attachable at region `0x02`. Nothing implements it yet and `Memory`
/// never populates `mmio`, so a device access currently ends in
/// `Trap::UnimplementedFeature` rather than reaching an implementation.
pub trait MmioDevice {
    fn size(&self) -> u64;
    fn read(&mut self, offset: u64, width: usize) -> Result<u64, Trap>;
    fn write(&mut self, offset: u64, width: usize, val: u64) -> Result<(), Trap>;
}

/// Region-tagged 64-bit address space: bits 63..56 pick the region (ROM `0x00`,
/// RAM `0x01`, MMIO `0x02`) and the low 56 bits are the offset inside it. Reads
/// and writes dispatch on the region, so a load and an instruction fetch take
/// the same path — which is what makes RAM executable.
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

    fn read<const LEN_USIZE: usize>(&self, addr: u64) -> Result<&[u8; LEN_USIZE], Trap> {
        // Check guest address alignment (LEN_USIZE is 1, 2, 4, or 8)
        if (addr & (LEN_USIZE as u64 - 1)) != 0 {
            return Err(Trap::MisalignedAccess);
        }

        let offset_u64 = Self::offset(addr);
        let offset_usize = usize::try_from(offset_u64).map_err(|_| Trap::UnsupportedHost)?;

        let region = match Self::region(addr) {
            REGION_ROM => &self.rom,
            REGION_RAM => &self.ram,
            REGION_DEV => {
                return Err(Trap::UnimplementedFeature);
            }
            _ => {
                return Err(Trap::BusFault);
            }
        };

        let slice = region
            .get(offset_usize..)
            .and_then(<[u8]>::first_chunk::<LEN_USIZE>)
            .ok_or(Trap::OutOfBoundAccess)?;

        Ok(slice)
    }

    fn write<const LEN_USIZE: usize>(
        &mut self,
        addr: u64,
        data: &[u8; LEN_USIZE],
    ) -> Result<(), Trap> {
        // Check guest address alignment (LEN_USIZE is 1, 2, 4, or 8)
        if (addr & (LEN_USIZE as u64 - 1)) != 0 {
            return Err(Trap::MisalignedAccess);
        }

        let offset_u64 = Self::offset(addr);
        let offset_usize = usize::try_from(offset_u64).map_err(|_| Trap::UnsupportedHost)?;

        let region = match Self::region(addr) {
            REGION_ROM => return Err(Trap::BusFault),
            REGION_RAM => &mut self.ram,
            REGION_DEV => return Err(Trap::UnimplementedFeature),
            _ => return Err(Trap::BusFault),
        };

        let slice = region
            .get_mut(offset_usize..)
            .and_then(<[u8]>::first_chunk_mut::<LEN_USIZE>)
            .ok_or(Trap::OutOfBoundAccess)?;

        slice.copy_from_slice(data);

        Ok(())
    }

    pub fn top_of_ram(&self) -> u64 {
        return 0x0100_0000_0000_0000 + self.ram.len() as u64;
    }

    pub fn read_byte(&self, addr: u64) -> Result<u8, Trap> {
        Ok(u8::from_le_bytes(*self.read(addr)?))
    }

    pub fn read_half(&self, addr: u64) -> Result<u16, Trap> {
        Ok(u16::from_le_bytes(*self.read(addr)?))
    }

    pub fn read_word(&self, addr: u64) -> Result<u32, Trap> {
        Ok(u32::from_le_bytes(*self.read(addr)?))
    }

    pub fn read_double(&self, addr: u64) -> Result<u64, Trap> {
        Ok(u64::from_le_bytes(*self.read(addr)?))
    }

    pub fn write_byte(&mut self, addr: u64, data: u8) -> Result<(), Trap> {
        self.write(addr, &data.to_le_bytes())
    }

    pub fn write_half(&mut self, addr: u64, data: u16) -> Result<(), Trap> {
        self.write(addr, &data.to_le_bytes())
    }

    pub fn write_word(&mut self, addr: u64, data: u32) -> Result<(), Trap> {
        self.write(addr, &data.to_le_bytes())
    }

    pub fn write_double(&mut self, addr: u64, data: u64) -> Result<(), Trap> {
        self.write(addr, &data.to_le_bytes())
    }
}
