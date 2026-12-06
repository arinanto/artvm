// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

mod cpu;
mod device;
mod error;
mod instruction;
mod memory;

use std::path::PathBuf;
use std::process::ExitCode;

use crate::cpu::Cpu;
use crate::device::stdout::StdoutDevice;
use crate::memory::{Memory, MmioDevice};

// Assembled by `customasm` from asm/examples/collatz.asm. The expected
// register dump is documented at the top of that file.
const DEFAULT_ROM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/asm/examples/collatz.bin");

fn main() -> ExitCode {
    let rom_path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ROM));

    let rom_image = std::fs::read(&rom_path).unwrap_or_else(|err| {
        eprintln!("cannot read ROM image {}: {err}", rom_path.display());
        eprintln!("assemble it first, e.g.: customasm asm/examples/collatz.asm");
        std::process::exit(1);
    });

    println!(
        "Starting ArtVM on {} ({} bytes)...",
        rom_path.display(),
        rom_image.len()
    );

    // Init VM
    let ram_size = 256 * 1024 * 1024; // 256 MiB
    let devices: Vec<Box<dyn MmioDevice>> = vec![Box::new(StdoutDevice::new())];
    let mut memory = Memory::new(&rom_image, ram_size, devices).unwrap();
    let mut cpu = Cpu::new(&mut memory);

    // Run VM. The Collatz example executes exactly 1971 instructions
    // (measured by bisecting this budget), so the old 1024 could never have
    // finished it. At ~13 ns per step that is ~27 us of work.
    cpu.unpause();

    match cpu.run(64 * 1024) {
        Ok(()) => {
            println!("{cpu}\n");
            ExitCode::SUCCESS
        }
        Err(mve) => {
            println!("{cpu}");
            eprintln!("VM Error: {mve:?}");
            ExitCode::FAILURE
        }
    }
}
