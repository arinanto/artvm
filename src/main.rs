// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

mod assemble;
mod cpu;
mod device;
mod error;
mod image;
mod instruction;
mod memory;

use std::fs::OpenOptions;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use crate::cpu::Cpu;
use crate::device::filemap::{FileMapAuthorization, FileMapDevice};
use crate::device::stdout::StdoutDevice;
use crate::memory::{Memory, MmioDevice};

/// Execution budget used when `--max-cycles` is not given. A few thousand
/// instructions covers the heaviest example, so the default sits far above that
/// on purpose: a run is supposed to end at `hlt`, not on the budget, and `-c` is
/// the knob for cutting one short.
const DEFAULT_MAX_CYCLES: u32 = 1_048_576;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run an assembled image on the virtual machine.
    Run(RunArgs),

    /// Assemble ArtISA source into a packed `.artim` image, or run it directly.
    ///
    /// The default emits an image next to the source; `--run` assembles and runs
    /// without writing anything. The instruction set is built into this binary,
    /// so no ruleset file is needed on disk.
    Asm(AsmArgs),
}

#[derive(Debug, Args)]
struct RunArgs {
    /// Assembled ROM image to load.
    #[arg(value_name = "IMAGE")]
    image: PathBuf,

    /// Instruction budget for a single run; the VM faults once it is spent.
    #[arg(
        short = 'c',
        long = "max-cycles",
        value_name = "N",
        default_value_t = DEFAULT_MAX_CYCLES
    )]
    max_cycles: u32,
}

#[derive(Debug, Args)]
struct AsmArgs {
    /// ArtISA assembly source.
    #[arg(value_name = "SOURCE")]
    source: PathBuf,

    /// Emit a packed `.artim` image (the default).
    #[arg(long, conflicts_with = "run")]
    emit: bool,

    /// Assemble and run immediately, writing nothing.
    #[arg(long, conflicts_with_all = ["emit", "output"])]
    run: bool,

    /// Where to write the image. Defaults to the source path with `.artim`.
    #[arg(short = 'o', long, value_name = "PATH")]
    output: Option<PathBuf>,

    /// Instruction budget, used only by `--run`.
    #[arg(
        short = 'c',
        long = "max-cycles",
        value_name = "N",
        default_value_t = DEFAULT_MAX_CYCLES
    )]
    max_cycles: u32,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Run(args) => run(args),
        Command::Asm(args) => assemble_cmd(args),
    }
}

/// `artvm run IMAGE`: load a flat image and execute it.
fn run(args: RunArgs) -> ExitCode {
    let rom = std::fs::read(&args.image).unwrap_or_else(|err| {
        eprintln!("cannot read ROM image {}: {err}", args.image.display());
        eprintln!("assemble one first, e.g.: artvm asm asm/examples/stdout.asm");
        std::process::exit(1);
    });

    println!(
        "Starting ArtVM on {} ({} bytes)...",
        args.image.display(),
        rom.len()
    );

    execute(&rom, args.max_cycles)
}

/// `artvm asm SOURCE [--emit | --run]`: assemble, then either pack to `.artim`
/// or hand the image straight to the VM.
fn assemble_cmd(args: AsmArgs) -> ExitCode {
    // `--emit` is the default, so its only job is to be rejected next to `--run`;
    // clap enforces that and this records the invariant for the reader.
    debug_assert!(!(args.emit && args.run));

    let rom = match assemble::assemble(&args.source) {
        Ok(rom) => rom,
        Err(()) => return ExitCode::FAILURE,
    };

    if args.run {
        println!(
            "Starting ArtVM on {} (assembled, {} bytes)...",
            args.source.display(),
            rom.len()
        );
        return execute(&rom, args.max_cycles);
    }

    let packed = match image::pack(&rom) {
        Ok(packed) => packed,
        Err(err) => {
            eprintln!("cannot pack image: {err}");
            return ExitCode::FAILURE;
        }
    };

    let output = args
        .output
        .unwrap_or_else(|| args.source.with_extension("artim"));

    if let Err(err) = std::fs::write(&output, &packed) {
        eprintln!("cannot write {}: {err}", output.display());
        return ExitCode::FAILURE;
    }

    println!(
        "Assembled {} -> {} ({} byte header, {} byte image)",
        args.source.display(),
        output.display(),
        image::HEADER_LEN,
        rom.len()
    );

    ExitCode::SUCCESS
}

/// Boots a memory and a CPU over `rom`, runs to `hlt` or to a fault, and dumps
/// the final state either way. Exit code is success only for an ordinary halt.
fn execute(rom: &[u8], max_cycles: u32) -> ExitCode {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open("test_file.env")
        .unwrap();

    let ram_size = 256 * 1024 * 1024; // 256 MiB
    let devices: Vec<Box<dyn MmioDevice>> = vec![
        Box::new(StdoutDevice::new()),
        Box::new(
            FileMapDevice::new(file, 1 * 1024 * 1024, FileMapAuthorization::ReadWrite).unwrap(),
        ),
    ];
    let mut memory = Memory::new(rom, ram_size, devices).unwrap();
    let mut cpu = Cpu::new(&mut memory);

    // The budget is re-armed by `run` on every call, so this is a per-run limit
    // rather than a lifetime one; the caller picks it.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Every committed example must still assemble, and must still match the
    /// `.bin` next to it byte for byte. This is the test that catches the two
    /// regressions that would otherwise be silent: the embedded ruleset drifting
    /// from `src/instruction.rs`, and a `customasm` version changing encodings.
    #[test]
    fn committed_examples_assemble_to_their_bin() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples");
        let mut checked = 0;

        for entry in std::fs::read_dir(&examples).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "asm") {
                continue;
            }

            let expected = std::fs::read(path.with_extension("bin")).unwrap_or_else(|err| {
                panic!("no .bin next to {}: {err}", path.display());
            });

            let assembled = assemble::assemble(&path)
                .unwrap_or_else(|()| panic!("{} failed to assemble", path.display()));

            assert_eq!(
                assembled,
                expected,
                "{} assembles to different bytes than {}",
                path.display(),
                path.with_extension("bin").display()
            );

            checked += 1;
        }

        assert!(checked > 0, "no examples found in {}", examples.display());
    }

    /// The packer and the assembler compose: a real example assembles, packs to
    /// `HEADER_LEN + len`, and the length field describes the image alone.
    #[test]
    fn example_packs_into_an_artim_image() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples/stdout.asm");
        let rom = assemble::assemble(&source).unwrap();
        let packed = image::pack(&rom).unwrap();

        assert_eq!(packed.len(), image::HEADER_LEN + rom.len());
        assert_eq!(&packed[0..8], &image::MAGIC);
        assert_eq!(&packed[image::HEADER_LEN..], &rom[..]);

        let length = u32::from_be_bytes(packed[10..14].try_into().unwrap()) as usize;
        assert_eq!(length, rom.len());
    }
}
