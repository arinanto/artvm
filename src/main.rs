// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

mod assemble;
mod cpu;
mod device;
mod error;
mod image;
mod instruction;
mod memory;
mod opcode;
mod register;
mod splitmix;

use std::fs::OpenOptions;
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand};

use crate::cpu::dispatch::DispatchCpu;
use crate::cpu::tail::TailCpu;
use crate::device::filemap::{FileMapAuthorization, FileMapDevice};
use crate::device::stdout::StdoutDevice;
use crate::error::VmError;
use crate::memory::{Memory, MmioDevice};

/// Execution budget used when `--max-cycles` is not given. A few thousand
/// instructions covers the heaviest example, so the default sits far above that
/// on purpose: a run is supposed to end at `hlt`, not on the budget, and `-c` is
/// the knob for cutting one short.
const DEFAULT_MAX_CYCLES: u64 = 1_073_741_824;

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
    /// Assembled ROM image to load, as emitted by `artvm asm`.
    #[arg(value_name = "IMAGE")]
    image: PathBuf,

    #[command(flatten)]
    exec: ExecArgs,
}

/// The options a run needs, shared by `artvm run` and `artvm asm --run`.
///
/// Flattened into both, rather than repeated: `--max-cycles` was already
/// duplicated between the two argument structs, and `--seed` and `-f` would have
/// made three fields to keep in step by hand.
#[derive(Debug, Args)]
struct ExecArgs {
    /// Instruction budget for a single run; the VM faults once it is spent.
    #[arg(
        short = 'c',
        long = "max-cycles",
        value_name = "N",
        default_value_t = DEFAULT_MAX_CYCLES
    )]
    max_cycles: u64,

    /// Seed the PRNG behind region `0xFF` offset 8.
    ///
    /// When omitted, a seed is drawn from the host, so a program that reads that
    /// port is not reproducible across runs. Passing `N` makes every such read
    /// repeat exactly. The host-entropy port at offset 0 is never seeded.
    #[arg(long = "seed", value_name = "N")]
    seed: Option<u64>,

    /// Use the legacy switch-dispatch engine instead of the tail-call engine.
    ///
    /// Both engines are the same VM -- identical state, traps and dump -- and
    /// differ only in how one instruction hands control to the next. The
    /// tail-call engine is the default; this flag exists to compare against the
    /// old loop or to fall back to it.
    #[arg(long = "dispatch")]
    dispatch: bool,

    /// Attach a host file as an MMIO slot, in the order given.
    ///
    /// `PATH` is opened read-only and must already exist. `PATH:rw` is opened
    /// read-write and created when missing, and is never truncated. Slot 0 is
    /// always the stdout device, so the first `-f` lands in slot 1.
    #[arg(short = 'f', long = "file", value_name = "PATH[:rw]")]
    files: Vec<FileArg>,
}

/// A `-f PATH[:rw]` argument, parsed before anything is opened.
///
/// The suffix is the whole of the permission model: no suffix means read-only,
/// which is also the safe default for a typo. Parsing it here rather than at
/// open time keeps `run` from having to guess, and means a bad argument is
/// reported by `clap` before the image is read.
#[derive(Debug, Clone, PartialEq)]
struct FileArg {
    path: PathBuf,
    writable: bool,
}

/// Suffix that upgrades an attachment from read-only to read-write.
const RW_SUFFIX: &str = ":rw";

impl FromStr for FileArg {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // Stripped from the right, so `a:b:rw` keeps the colon in `a:b`. A path
        // that genuinely ends in `:rw` is therefore not addressable through
        // `-f` -- the same trade `scp` makes, and an empty path is refused
        // rather than opened as "".
        let (path, writable) = match s.strip_suffix(RW_SUFFIX) {
            Some(path) => (path, true),
            None => (s, false),
        };

        if path.is_empty() {
            return Err("empty path".to_string());
        }

        Ok(Self {
            path: PathBuf::from(path),
            writable,
        })
    }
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

    // The run options are shared with `artvm run` itself, so `--seed` and `-f`
    // mean the same thing on both paths. They are refused without `--run`,
    // because an emitted image attaches nothing and seeds nothing.
    #[command(flatten)]
    exec: ExecArgs,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Run(args) => run(args),
        Command::Asm(args) => assemble_cmd(args),
    }
}

/// `artvm run IMAGE`: load a packed image and execute it.
fn run(args: RunArgs) -> ExitCode {
    let bytes = match std::fs::read(&args.image) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("cannot read image {}: {err}", args.image.display());
            eprintln!("assemble one first, e.g.: artvm asm asm/examples/stdout.asm");
            return ExitCode::FAILURE;
        }
    };

    // `unpack` borrows `bytes`, so the image runs straight out of the file
    // buffer; `Memory::new` copies it into ROM when it boots.
    let rom = match image::unpack(&bytes) {
        Ok(rom) => rom,
        Err(err) => {
            eprintln!("cannot load {}: {err}", args.image.display());
            if matches!(err, image::LoadError::BadMagic) {
                eprintln!("a raw image is not runnable; pack one with: artvm asm <SOURCE>");
            }
            return ExitCode::FAILURE;
        }
    };

    println!(
        "Starting ArtVM on {} ({} byte image)...",
        args.image.display(),
        rom.len()
    );

    execute(rom, &args.exec)
}

/// `artvm asm SOURCE [--emit | --run]`: assemble, then either pack to `.artim`
/// or hand the image straight to the VM.
fn assemble_cmd(args: AsmArgs) -> ExitCode {
    // `--emit` is the default, so its only job is to be rejected next to `--run`;
    // clap enforces that and this records the invariant for the reader.
    debug_assert!(!(args.emit && args.run));

    // clap cannot express this on a flattened field: `requires = "run"` would
    // have to sit on the shared struct, where it would also constrain plain
    // `artvm run`, which has no `--run` to require. So it is decided here,
    // before the source is read rather than after the image is written.
    if !args.run && (!args.exec.files.is_empty() || args.exec.seed.is_some()) {
        eprintln!("--seed and -f only apply to --run; nothing is emitted with a seed or a device");
        eprintln!("drop them, or pass --run to execute the image instead");
        return ExitCode::FAILURE;
    }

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
        // `--run` hands the assembler's output over directly: it is already a
        // flat ROM image, so packing and unpacking it first would only prove
        // that the packer works, not that the file on disk does.
        return execute(&rom, &args.exec);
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

/// The two interchangeable execution engines. `--dispatch` selects the legacy
/// switch loop; everything else gets the tail-call engine. They are the same
/// machine state, traps and dump, so the CLI only has to pick one.
enum Engine {
    Dispatch(DispatchCpu),
    Tail(TailCpu),
}

impl Engine {
    fn new(memory: Memory, dispatch: bool) -> Self {
        if dispatch {
            Engine::Dispatch(DispatchCpu::new(memory))
        } else {
            Engine::Tail(TailCpu::new(memory))
        }
    }

    fn run(&mut self, max_cycle: u64) -> Result<(), VmError> {
        match self {
            Engine::Dispatch(cpu) => cpu.run(max_cycle),
            Engine::Tail(cpu) => cpu.run(max_cycle),
        }
    }
}

impl std::fmt::Display for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Engine::Dispatch(cpu) => cpu.fmt(f),
            Engine::Tail(cpu) => cpu.fmt(f),
        }
    }
}

/// Boots a memory and a CPU over `rom`, runs to `hlt` or to a fault, and dumps
/// the final state either way. Exit code is success only for an ordinary halt.
///
/// Device slots are deterministic and allocated the same way on every run: slot
/// 0 is the stdout device and the `-f` arguments fill the rest in command-line
/// order. A program addresses a device by slot number, so reordering `-f`
/// changes what the program sees; that is a property of the CLI, not of the VM.
///
/// `seed` is the one source of run-to-run variation: it seeds the PRNG behind
/// region `0xFF` offset 8, and `None` draws a fresh one from the host. The
/// host-entropy port at offset 0 bypasses the seed entirely, so a program that
/// reads it is unreproducible whatever `--seed` says.
fn execute(rom: &[u8], exec: &ExecArgs) -> ExitCode {
    let mut devices: Vec<Box<dyn MmioDevice>> = Vec::with_capacity(1 + exec.files.len());
    devices.push(Box::new(StdoutDevice::new()));

    for spec in &exec.files {
        match open_file(spec) {
            Ok(device) => devices.push(Box::new(device)),
            Err(err) => {
                eprintln!("cannot attach {}: {err}", spec.path.display());
                return ExitCode::FAILURE;
            }
        }
    }

    let seed = match exec.seed {
        Some(seed) => seed,
        None => match host_seed() {
            Ok(seed) => seed,
            Err(err) => {
                eprintln!("cannot seed the PRNG from the host: {err}");
                eprintln!("pass --seed N to run with a fixed seed instead");
                return ExitCode::FAILURE;
            }
        },
    };

    let ram_size = 256 * 1024 * 1024; // 256 MiB
    let memory = match Memory::new(rom, ram_size, devices, seed) {
        Ok(memory) => memory,
        Err(err) => {
            eprintln!("cannot boot: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut cpu = Engine::new(memory, exec.dispatch);

    match cpu.run(exec.max_cycles) {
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

/// Draws the PRNG seed the host provides when `--seed` is absent.
///
/// A failed draw is fatal rather than quietly substituted with a constant: a
/// fixed fallback would make runs reproducible by accident, which is the one
/// property `--seed` exists to control on purpose.
fn host_seed() -> Result<u64, getrandom::Error> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

/// Opens one `-f` attachment with the options its suffix asks for.
///
/// The two branches differ by more than a flag: a read-write attachment may
/// create the file, so a program that only writes can start from nothing, and
/// it never truncates, so an existing file's contents survive to be read back.
/// A read-only attachment must already exist -- creating it would hand the VM a
/// silent empty file where the user pointed at a typo.
///
/// `FileMapDevice::new` records the length it sees now; a zero-length file is
/// legal to attach and the program grows it through the length register before
/// mapping anything.
fn open_file(spec: &FileArg) -> std::io::Result<FileMapDevice> {
    let mut options = OpenOptions::new();
    options.read(true);

    let authorization = if spec.writable {
        options.write(true).create(true);
        FileMapAuthorization::ReadWrite
    } else {
        options.create(false);
        FileMapAuthorization::Read
    };

    let file = options.open(&spec.path)?;
    FileMapDevice::new(file, authorization)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Every committed example must still assemble, and must still match the
    /// `.artim` next to it. This is the test that catches the two regressions that
    /// would otherwise be silent: the embedded ruleset drifting from
    /// `src/instruction.rs`, and a `customasm` version changing encodings. The
    /// artifact is `artvm asm`'s own output, so the test also proves the packed
    /// container a user actually runs is the one the source describes: it is
    /// unpacked first, which validates the magic, version, length and digest
    /// before the ROM inside is compared byte for byte.
    #[test]
    fn committed_examples_assemble_to_their_artim() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples");
        let mut checked = 0;

        for entry in std::fs::read_dir(&examples).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "asm") {
                continue;
            }

            let artifact = path.with_extension("artim");
            let bytes = std::fs::read(&artifact).unwrap_or_else(|err| {
                panic!("no .artim next to {}: {err}", path.display());
            });

            let expected = image::unpack(&bytes).unwrap_or_else(|err| {
                panic!("{} is not a valid .artim: {err}", artifact.display())
            });

            let assembled = assemble::assemble(&path)
                .unwrap_or_else(|()| panic!("{} failed to assemble", path.display()));

            assert_eq!(
                assembled,
                expected,
                "{} assembles to different bytes than {}",
                path.display(),
                artifact.display()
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

    /// A plain path attaches read-only: the safe default, and the one a typo
    /// should get.
    #[test]
    fn file_argument_defaults_to_read_only() {
        let spec = FileArg::from_str("test_file.env").unwrap();

        assert_eq!(spec.path, PathBuf::from("test_file.env"));
        assert!(!spec.writable);
    }

    /// `:rw` is a suffix on the argument, not part of the path, and it is what
    /// turns on both `write` and `create` at open time.
    #[test]
    fn file_argument_rw_suffix_grants_write() {
        let spec = FileArg::from_str("test_file.env:rw").unwrap();

        assert_eq!(spec.path, PathBuf::from("test_file.env"));
        assert!(spec.writable);
    }

    /// Colons that do not end the argument belong to the path, including one
    /// immediately before a `rw` that is not preceded by a colon.
    #[test]
    fn file_argument_keeps_colons_that_are_not_the_suffix() {
        let spec = FileArg::from_str("dir/with:colon/rw").unwrap();
        assert_eq!(spec.path, PathBuf::from("dir/with:colon/rw"));
        assert!(!spec.writable);

        let nested = FileArg::from_str("a:rw:rw").unwrap();
        assert_eq!(nested.path, PathBuf::from("a:rw"));
        assert!(nested.writable);
    }

    /// `asm` carries the run options too, so a program that reads region `0xFF`
    /// or needs a device can be executed straight from source.
    #[test]
    fn asm_accepts_the_run_flags() {
        let cli = Cli::try_parse_from([
            "artvm",
            "asm",
            "a.asm",
            "--run",
            "-f",
            "data.txt:rw",
            "--seed",
            "7",
            "-c",
            "99",
            "--dispatch",
        ])
        .unwrap();
        let Command::Asm(args) = cli.command else {
            panic!("expected the asm subcommand")
        };

        assert!(args.run);
        assert_eq!(args.exec.seed, Some(7));
        assert_eq!(args.exec.max_cycles, 99);
        assert_eq!(args.exec.files.len(), 1);
        assert!(args.exec.files[0].writable);
        assert!(args.exec.dispatch);
    }

    /// The tail-call engine is the default; `--dispatch` is what asks for the
    /// legacy loop, on `run` as well as on `asm --run`.
    #[test]
    fn dispatch_flag_is_opt_in_on_both_paths() {
        let cli = Cli::try_parse_from(["artvm", "run", "a.artim"]).unwrap();
        let Command::Run(args) = cli.command else {
            panic!("expected the run subcommand")
        };
        assert!(!args.exec.dispatch);

        let cli = Cli::try_parse_from(["artvm", "run", "a.artim", "--dispatch"]).unwrap();
        let Command::Run(args) = cli.command else {
            panic!("expected the run subcommand")
        };
        assert!(args.exec.dispatch);
    }

    /// `--seed` is optional and, when given, is the decimal value `Memory` is
    /// handed. Omitting it is what asks for a host seed, so the two cases have
    /// to stay distinguishable rather than collapsing into a default.
    #[test]
    fn run_seed_is_optional_and_parsed_as_decimal() {
        let cli = Cli::try_parse_from(["artvm", "run", "a.artim"]).unwrap();
        let Command::Run(args) = cli.command else {
            panic!("expected the run subcommand")
        };
        assert_eq!(args.exec.seed, None);

        let cli = Cli::try_parse_from(["artvm", "run", "a.artim", "--seed", "4321"]).unwrap();
        let Command::Run(args) = cli.command else {
            panic!("expected the run subcommand")
        };
        assert_eq!(args.exec.seed, Some(4321));
    }

    #[test]
    fn file_argument_rejects_an_empty_path() {
        assert_eq!(FileArg::from_str("").unwrap_err(), "empty path");
        assert_eq!(FileArg::from_str(":rw").unwrap_err(), "empty path");
    }

    /// The loader and the packer round-trip a real assembled program, so a
    /// packed example is runnable without a second code path.
    #[test]
    fn packed_example_loads_back_to_the_same_rom() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples/stdout.asm");
        let rom = assemble::assemble(&source).unwrap();
        let packed = image::pack(&rom).unwrap();

        assert_eq!(image::unpack(&packed).unwrap(), &rom[..]);
    }
}
