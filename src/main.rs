// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

mod cpu;
mod device;
mod error;
mod instruction;
mod memory;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use crate::cpu::Cpu;
use crate::device::stdout::StdoutDevice;
use crate::memory::{Memory, MmioDevice};

/// Execution budget used when `--max-cycles` is not given. A few thousand
/// instructions covers the heaviest example, so the default sits far above that
/// on purpose: a run is supposed to end at `hlt`, not on the budget, and `-c` is
/// the knob for cutting one short.
const DEFAULT_MAX_CYCLES: u32 = 1_048_576;

/// Run an assembled ArtISA ROM image on the virtual machine.
#[derive(Debug, Parser)]
#[command(version)]
struct Args {
    /// Assembled ROM image to load, as emitted by `customasm`.
    #[arg(value_name = "ROM")]
    rom_path: PathBuf,

    /// Instruction budget for a single run; the VM faults once it is spent.
    #[arg(
        short = 'c',
        long = "max-cycles",
        value_name = "N",
        default_value_t = DEFAULT_MAX_CYCLES
    )]
    max_cycles: u32,
}

fn main() -> ExitCode {
    let Args {
        rom_path,
        max_cycles,
    } = Args::parse();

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

    // Run VM. The budget is re-armed by `run` on every call, so this is a
    // per-run limit rather than a lifetime one; the caller picks it.
    cpu.unpause();

    match cpu.run(max_cycles) {
        Ok(()) => {
            println!("{cpu}\n");
            ExitCode::SUCCESS
        }
        Err(mve) => {
            println!("{cpu}");
            eprintln!("VM Error -> {mve}");
            ExitCode::FAILURE
        }
    }
}
