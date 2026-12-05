// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

mod cpu;
mod error;
mod instruction;
mod memory;

use crate::cpu::Cpu;
use crate::error::VmError;
use crate::instruction::Instruction;
use crate::memory::Memory;

fn main() {
    println!("Starting ArtVM...");

    // Test program
    let rom_image: Vec<u8> = [
        Instruction::LDI(2),   // #00
        Instruction::ADDI(3),  // #04
        Instruction::STA(1),   // #08
        Instruction::LDI(28),  // #12
        Instruction::JTA,      // #16
        Instruction::ZERO,     // #20
        Instruction::LDI(16),  // #24
        Instruction::SUBI(31), // #28
        Instruction::STA(0),   // #32
        Instruction::ZERO,     // #36
        Instruction::HLT,      // #40
    ]
    .iter()
    .flat_map(Instruction::encode)
    .collect();

    // Init VM
    let ram_size = 256 * 1024 * 1024; // 256 MiB
    let mut memory = Memory::init(&rom_image, ram_size).unwrap();
    let mut cpu = Cpu::init(&mut memory);

    // Run VM
    cpu.unpause();
    cpu.run(1024).map_err(|e| VmError::Trap(e)).unwrap();
    println!("{cpu}");
}
