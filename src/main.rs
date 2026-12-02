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
        0x02, 0x00, 0x00, 0x01, // LDI 2
        0x03, 0x00, 0x00, 0x02, // ADDI 3
        0x00, 0x00, 0x08, 0x51, // STA 1
        0x00, 0x00, 0x00, 0xF0, // ZERO
        0x00, 0x00, 0x00, 0xFF, // HLT
    ];
    let ram_size = 65536;
    let mut memory = Memory::init(&rom_image, ram_size).unwrap();
    let mut cpu = Cpu::init(&mut memory);

    // Run VM
    cpu.unpause();
    cpu.run(32).map_err(|e| VmError::Trap(e)).unwrap();
    println!("{cpu}");
}
