// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use crate::error::{Trap, VmError};
use crate::splitmix::SplitMix64;

const ROM_SIZE: usize = 64 * 1024 * 1024;

const REGION_SHIFT: u32 = 56;
const REGION_ROM: u8 = 0x00;
const REGION_RAM: u8 = 0x01;
const REGION_DEV: u8 = 0x02;
const REGION_RNG: u8 = 0xFF;

const OFFSET_MASK: u64 = (1 << REGION_SHIFT) - 1;

const DEV_SLOT_SHIFT: u32 = 48;
const DEV_OFFSET_MASK: u64 = (1 << DEV_SLOT_SHIFT) - 1;

/// A device attachable at region `0x02`, one per slot. `main` puts a
/// `StdoutDevice` in slot 0; a slot with nothing in it is `OutOfBoundAccess`,
/// not a silent no-op.
///
/// `size()` is what the device claims of its slot, and `Memory` enforces it: an
/// offset at or past `size()` never reaches the device, it traps
/// `OutOfBoundAccess` in `Memory` first. Only the start offset is checked there,
/// so an access wide enough to straddle the end still arrives and the device
/// decides.
pub trait MmioDevice {
    fn size(&self) -> u64;
    fn read(&self, addr: u64, width: usize) -> Result<&[u8], Trap>;
    fn write(&mut self, addr: u64, width: usize, data: &[u8]) -> Result<(), Trap>;
}

/// Region-tagged 64-bit address space: bits 63..56 pick the region (ROM `0x00`,
/// RAM `0x01`, MMIO `0x02`, random source `0xFF`) and the low 56 bits are the
/// offset inside it. Reads and writes dispatch on the region, so a load and an
/// instruction fetch take the same path. Only ROM and RAM can be executed from,
/// though, and that gate is not here: `Cpu::fetch_word` rejects a `PC` at or
/// above `0x0200_0000_0000_0000` with `Trap::NoExecuteAddress` before this type
/// is consulted, so MMIO, the random port and every unassigned tag are data-only.
/// The comparison works because ROM and RAM are the two lowest region tags —
/// executability is a property of the tag, spelled as a numeric bound.
///
/// Both paths share one alignment rule, checked before the region is dispatched:
/// an access must sit on a multiple of its own width. A misaligned store to ROM
/// is therefore `MisalignedAccess` and never `BusFault`, and RAM is not touched.
/// The region tag lives in bits 63..56 and cannot affect the verdict; alignment
/// is a property of the offset alone. Fetching is `read::<4>` at `PC`, so the
/// rule reaches jumps too: a target that is not a multiple of 4 traps on the
/// next step, before anything is decoded — unless the target sits above ROM and
/// RAM, where the executability gate answers first and it is `NoExecuteAddress`.
///
/// Devices live in region `0x02`: the slot is bits 55..48 of the offset and the
/// device sees only the low 48 bits. An access at or past the slot's `size()` is
/// decided here, before the device is called.
///
/// Region `0xFF` is not a device and holds nothing. It answers two offsets at
/// any width: offset 0 draws fresh bytes from the host, offset 8 from the
/// machine's own PRNG, seeded when this type is built (see [`Self::read`]). A
/// store there is `BusFault`, the way a store to ROM is.
pub struct Memory {
    rom: Box<[u8]>, // [0x0000_0000_0000_0000 .. 0x0000_0000_03FF_FFFF] 64 MiB read-only memory where the first program is loaded on VM start
    ram: Box<[u8]>, // [0x0100_0000_0000_0000 .. + ram.len()] Main memory configurable up to 64 PiB address wise (almost impossible on real machine) during startup
    mmio: Box<[Box<dyn MmioDevice>]>, // [0x02nn_0000_0000_0000 .. 0x02nn_FFFF_FFFF_FFFF] Attachable devices where [nn] is the slot index; main attaches StdoutDevice at slot 0
    prng: SplitMix64, // region 0xFF offset 8: seeded at boot, advanced by every read there
}

impl Memory {
    pub fn new(
        rom_image: &[u8],
        ram_size: usize,
        devices: Vec<Box<dyn MmioDevice>>,
        prng_seed: u64,
    ) -> Result<Self, VmError> {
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
            mmio: devices.into_boxed_slice(),
            prng: SplitMix64::new(prng_seed),
        })
    }

    fn memory_region(addr: u64) -> u8 {
        (addr >> REGION_SHIFT) as u8
    }

    fn memory_offset(addr: u64) -> u64 {
        addr & OFFSET_MASK
    }

    fn device_slot(addr: u64) -> u8 {
        (addr >> DEV_SLOT_SHIFT) as u8
    }

    fn device_offset(addr: u64) -> u64 {
        addr & DEV_OFFSET_MASK
    }

    #[inline]
    pub fn rom_fast_fetch(&self, addr: u64) -> Result<u32, Trap> {
        if !addr.is_multiple_of(4) {
            return Err(Trap::MisalignedAccess);
        }

        let offset = addr as usize;

        let slice = self
            .rom
            .get(offset..)
            .and_then(<[u8]>::first_chunk::<4>)
            .ok_or(Trap::OutOfBoundAccess)?;

        Ok(u32::from_le_bytes(*slice))
    }

    /// Reads `LEN_USIZE` bytes at `addr` and returns them by value.
    ///
    /// By value because one region has nothing to loan out: `0xFF` is a live
    /// source, not storage. ROM, RAM and MMIO therefore copy at most 8 bytes per
    /// access, which is all the callers below ever needed.
    ///
    /// # Alignment
    ///
    /// `addr` must be a multiple of `LEN_USIZE`, i.e. `addr & (LEN_USIZE - 1)`
    /// must be 0, or the access traps `MisalignedAccess` before the region is
    /// even looked at. The mask arithmetic assumes a power-of-two width: all
    /// callers use 1, 2, 4 or 8, and nothing here rejects 3.
    ///
    /// # Errors, in the order they are decided
    ///
    /// `MisalignedAccess` first, before the region gets a say. Then, per region:
    /// `UnsupportedHost` (a ROM or RAM offset that does not fit a `usize`),
    /// `OutOfBoundAccess` (past the end of ROM or RAM, past the last device slot,
    /// at or past the device's `size()`, or any `0xFF` offset that is neither 0
    /// nor 8),
    /// `BusFault` (unassigned region, or a device that refuses the read), and
    /// `IOFault` (the host entropy source refused).
    ///
    /// Region `0xFF` draws, it does not store. Offset 0 goes to the host and
    /// offset 8 advances the machine's PRNG, so in both cases a byte read and the
    /// low byte of a double read at the same address are unrelated. Only offset 8
    /// is a function of the seed `Memory` was built with: equal seeds repeat the
    /// same stream, while no seed makes a host read repeat. A value worth keeping
    /// has to be moved into a register or RAM.
    fn read<const LEN_USIZE: usize>(&self, addr: u64) -> Result<[u8; LEN_USIZE], Trap> {
        // Per-width alignment, decided before the region gets a say.
        if (addr & (LEN_USIZE as u64 - 1)) != 0 {
            return Err(Trap::MisalignedAccess);
        }

        let region = Self::memory_region(addr);
        let offset_u64 = Self::memory_offset(addr);

        match region {
            REGION_ROM | REGION_RAM => {
                let offset_usize =
                    usize::try_from(offset_u64).map_err(|_| Trap::UnsupportedHost)?;
                let region_ref = if region == REGION_ROM {
                    &self.rom
                } else {
                    &self.ram
                };

                let slice = region_ref
                    .get(offset_usize..)
                    .and_then(<[u8]>::first_chunk::<LEN_USIZE>)
                    .ok_or(Trap::OutOfBoundAccess)?;

                Ok(*slice)
            }
            REGION_DEV => {
                let dev_slot = Self::device_slot(offset_u64) as usize;
                let dev_offset = Self::device_offset(offset_u64);
                let device_ref = self.mmio.get(dev_slot).ok_or(Trap::OutOfBoundAccess)?;

                if dev_offset + LEN_USIZE as u64 > device_ref.size() {
                    return Err(Trap::OutOfBoundAccess);
                }

                let raw_slice = device_ref.read(dev_offset, LEN_USIZE)?;
                // A device that returns fewer bytes than it was asked for has
                // broken the contract; there is no partial read to hand back.
                let array_ref = raw_slice.first_chunk::<LEN_USIZE>().ok_or(Trap::BusFault)?;

                Ok(*array_ref)
            }
            REGION_RNG => match offset_u64 {
                0 => {
                    let mut buf = [0u8; LEN_USIZE];
                    getrandom::fill(&mut buf).map_err(|_| Trap::IOFault)?;
                    Ok(buf)
                }
                8 => {
                    let rand = self.prng.next().to_le_bytes();
                    let slice = rand
                        .get(0..)
                        .and_then(<[u8]>::first_chunk::<LEN_USIZE>)
                        .ok_or(Trap::OutOfBoundAccess)?;
                    Ok(*slice)
                }
                _ => Err(Trap::OutOfBoundAccess),
            },
            _ => Err(Trap::BusFault),
        }
    }

    /// Writes `LEN_USIZE` bytes over `addr`, in place.
    ///
    /// Same alignment contract and same error order as [`Self::read`], with one
    /// difference in the outcome: ROM is read-only, so a store there is a
    /// `BusFault` — unless the address is also misaligned, in which case
    /// `MisalignedAccess` wins, because alignment is decided first. Region `0xFF`
    /// is read-only in the same way, and it does not even consult the offset: a
    /// store anywhere in it is `BusFault`. A store into region `0x02` is handed to
    /// the device, which accepts or refuses it.
    fn write<const LEN_USIZE: usize>(
        &mut self,
        addr: u64,
        data: &[u8; LEN_USIZE],
    ) -> Result<(), Trap> {
        // Per-width alignment, decided before the region gets a say.
        if (addr & (LEN_USIZE as u64 - 1)) != 0 {
            return Err(Trap::MisalignedAccess);
        }

        let offset_u64 = Self::memory_offset(addr);

        match Self::memory_region(addr) {
            REGION_ROM => Err(Trap::BusFault),
            REGION_RAM => {
                let offset_usize =
                    usize::try_from(offset_u64).map_err(|_| Trap::UnsupportedHost)?;
                let ram = &mut self.ram;

                let slice = ram
                    .get_mut(offset_usize..)
                    .and_then(<[u8]>::first_chunk_mut::<LEN_USIZE>)
                    .ok_or(Trap::OutOfBoundAccess)?;

                slice.copy_from_slice(data);

                Ok(())
            }
            REGION_DEV => {
                let dev_slot = Self::device_slot(offset_u64) as usize;
                let dev_offset = Self::device_offset(offset_u64);
                let device_ref = self.mmio.get_mut(dev_slot).ok_or(Trap::OutOfBoundAccess)?;

                if dev_offset + LEN_USIZE as u64 > device_ref.size() {
                    return Err(Trap::OutOfBoundAccess);
                }

                device_ref.write(dev_offset, LEN_USIZE, data)?;

                Ok(())
            }
            _ => Err(Trap::BusFault),
        }
    }

    /// One past the last byte of RAM, which is what `Cpu::new` seeds r31 with.
    /// That is the whole of the stack-pointer convention on the VM's side: the
    /// register starts one step above any address an access can touch, and a
    /// read or write at exactly this address is `OutOfBoundAccess`, so a program
    /// that wants a stack has to step r31 down onto real memory first.
    pub fn top_of_ram(&self) -> u64 {
        return 0x0100_0000_0000_0000 + self.ram.len() as u64;
    }

    pub fn read_byte(&self, addr: u64) -> Result<u8, Trap> {
        Ok(u8::from_le_bytes(self.read(addr)?))
    }

    pub fn read_half(&self, addr: u64) -> Result<u16, Trap> {
        Ok(u16::from_le_bytes(self.read(addr)?))
    }

    pub fn read_word(&self, addr: u64) -> Result<u32, Trap> {
        Ok(u32::from_le_bytes(self.read(addr)?))
    }

    pub fn read_double(&self, addr: u64) -> Result<u64, Trap> {
        Ok(u64::from_le_bytes(self.read(addr)?))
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
