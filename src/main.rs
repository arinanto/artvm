// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

mod cpu;
mod error;
mod instruction;
mod memory;

use crate::cpu::Cpu;
use crate::error::VmError;
use crate::memory::Memory;

fn main() {
    println!("Starting ArtVM...");

    // Init VM
    let rom_image = [
        0x02, 0x00, 0x00, 0x01, // #00 LDI 2
        0x03, 0x00, 0x00, 0x02, // #04 ADDI 3
        0x00, 0x00, 0x08, 0x51, // #08 STA 1
        0x1C, 0x00, 0x00, 0x01, // #12 LDI 28
        0x00, 0x00, 0x00, 0xF2, // #16 JTA
        0x00, 0x00, 0x00, 0xF0, // #20 ZERO
        0x10, 0x00, 0x00, 0x01, // #24 LDI 16
        0x1F, 0x00, 0x00, 0x03, // #28 SUBI 31
        0x00, 0x00, 0x00, 0x51, // #32 STA 0
        0x00, 0x00, 0x00, 0xF0, // #36 ZERO
        0x00, 0x00, 0x00, 0xFF, // #40 HLT
    ];
    let ram_size = 256 * 1024 * 1024; // 256 MiB
    let mut memory = Memory::init(&rom_image, ram_size).unwrap();
    let mut cpu = Cpu::init(&mut memory);

    // Run VM
    cpu.unpause();
    cpu.run(1024).map_err(|e| VmError::Trap(e)).unwrap();
    println!("{cpu}");
}
