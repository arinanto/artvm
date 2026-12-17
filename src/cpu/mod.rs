use std::fmt;

use crate::{
    error::Trap,
    instruction::{Instruction, PackedInstruction},
    memory::Memory,
    register::{FPRegister, GPRegister},
};

pub mod dispatch;
// Wired to the CLI once the engine is complete.
#[allow(dead_code)]
pub mod tail;

mod op;

/// Direct-mapped decoded-instruction cache. The index is
/// `(pc >> 2) & (LEN - 1)`, so it distinguishes guest addresses only within a
/// `LEN * 4` byte window, and it costs `LEN * 16` bytes of L1d -- one 16-byte
/// entry per 4-byte guest instruction, so the footprint is always four times
/// the window it covers. 1024 covers a 4 KiB window in 16 KiB, half of a 32 KiB
/// L1d. 512 starved `rsa.artim` (6 KiB of code) of window and cost ~13 % cycles
/// per guest instruction to conflict misses; 2048 and above fill L1d without
/// buying more, and add start-up work to every `Cpu::new`.
const ICACHE_LEN: usize = 1024;
const EMPTY_ICACHE_ENTRY: ICacheEntry = ICacheEntry {
    addr: u64::MAX,
    inst: PackedInstruction::NOP,
};

/// One cache line. `inst` is the packed scalar dispatch form, so a hit copies
/// it with a single register load.
struct ICacheEntry {
    addr: u64,
    inst: PackedInstruction,
}

// Everything is plain unsigned on the CPU, only instructions have signess.
struct CpuState {
    gprs: GPRegister,                  // r0 to r31
    fprs: FPRegister,                  // f0 to f31
    icache: [ICacheEntry; ICACHE_LEN], // direct-mapped decoded-instruction cache
    memory: Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,        // Program Counter: address of the instruction being executed
    lr: u64,        // Link register: 0 when empty, jlw/jlr write PC+4, rtl erases it
    cycles: u64,    // Instructions retired by the last run(), for the dump
}

impl CpuState {
    fn new(memory: Memory) -> Self {
        CpuState {
            gprs: GPRegister::new(memory.top_of_ram()), // r0 to r31
            fprs: FPRegister::new(),                    // f0 to f31
            icache: [EMPTY_ICACHE_ENTRY; ICACHE_LEN],
            memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
            pc: 0,  // Program Counter: address of the instruction being executed
            lr: 0,  // no pending link; 0 is unreachable as a real jlw/jlr link
            cycles: 0, // counted by run(); also unreachable from bytecode
        }
    }

    /// Fetches the word at `PC` and decodes it, after refusing a `PC` that is not
    /// in an executable region.
    ///
    /// Executability is a region-tag test: anything at or above the MMIO base
    /// `0x0200_0000_0000_0000` — devices, the random source at `0xFF`, and every
    /// unassigned tag — is `Trap::NoExecuteAddress`, decided before `Memory` is
    /// asked. A bad jump therefore costs nothing: no word is read, no device is
    /// called, no entropy is drawn, and the dump shows the jump target still in
    /// `PC`. The gate also outranks alignment on a fetch, so `jtr` to
    /// `0xFF00_0000_0000_0001` reports `NoExecuteAddress`, not `MisalignedAccess`;
    /// loads and stores to that same address keep the alignment-first order.
    ///
    /// The bound is numeric because ROM and RAM are the two lowest region tags. A
    /// region added below `0x02` would have to be admitted here, and one added
    /// above would be rejected whatever its intent: the map lives in `memory.rs`,
    /// this literal is the policy that reads it.
    ///
    /// Only reached on an instruction-cache miss, so no cache entry can ever name
    /// a non-executable address — true because this is the only writer of one.
    #[inline]
    fn fetch_word(&self) -> Result<u32, Trap> {
        let addr = self.pc;
        if addr < 0x0200_0000_0000_0000 {
            if addr < 0x0000_0000_03FF_FFFF {
                self.memory.rom_fast_fetch(addr)
            } else {
                self.memory.read_word(addr)
            }
        } else {
            Err(Trap::NoExecuteAddress)
        }
    }

    /// Returns the packed dispatch form of the instruction at `PC`, filling the
    /// direct-mapped decoded-instruction cache on a miss.
    ///
    /// `#[inline(always)]` for the tail engine: its handlers each end in a tail
    /// call to the dispatcher, and a `call` to this probe per instruction would
    /// reintroduce the return stack traffic the tail call exists to avoid. The
    /// miss path is split out-of-line so the hot path stays a load, a compare
    /// and a branch with no frame to set up.
    #[inline(always)]
    fn fetch_decoded(&mut self) -> Result<PackedInstruction, Trap> {
        let idx = ((self.pc >> 2) as usize) & ICACHE_LEN - 1;
        if self.icache[idx].addr == self.pc {
            return Ok(self.icache[idx].inst);
        }
        match self.fill_icache(idx) {
            None => Ok(self.icache[idx].inst),
            Some(trap) => Err(trap),
        }
    }

    /// Fill the icache entry for `PC`. A decode failure is not cached, so the
    /// trap repeats if the same word is fetched again.
    ///
    /// Returns `Option<Trap>` rather than `Result<PackedInstruction, Trap>` so
    /// the cold call needs no stack slot and the hot path of every tail
    /// handler can stay frame-free: a frame forced at function entry is a
    /// push/pop pair per guest instruction.
    #[cold]
    #[inline(never)]
    fn fill_icache(&mut self, idx: usize) -> Option<Trap> {
        match self.fetch_word().and_then(|word| Instruction::decode(word)) {
            Ok(inst) => {
                self.icache[idx] = ICacheEntry {
                    addr: self.pc,
                    inst: PackedInstruction::from(inst),
                };
                None
            }
            Err(trap) => Some(trap),
        }
    }
}

impl fmt::Display for CpuState {
    /// The dump order is PC, LR, cycles, then both register banks, GP first. `LR`
    /// sits next to `PC` because it is the other pointer the machine owns, and
    /// reading the two together is what makes a control-flow fault legible: `LR`
    /// of 0 on a return names the missing link without decoding a single
    /// instruction. `Cycles` is instructions retired by the run that ended, so a
    /// fault shows how far the program got without its having to say so. There
    /// is no `SP` column, because there is no `SP` -- a stack lives in a register
    /// of the program's choosing, and r31 is only a convention.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "\n\n----- Final CPU State -----")?;
        writeln!(
            f,
            "CPU State | PC: {:#010x} ({}) | LR: {:#018x} | Cycles: {}",
            self.pc, self.pc, self.lr, self.cycles
        )?;

        writeln!(f, "--- General Purpose Registers ---")?;
        for (i, chunk) in self.gprs.chunks(4).enumerate() {
            write!(f, " ")?;
            for (j, val) in chunk.iter().enumerate() {
                let reg_idx = i * 4 + j;
                write!(f, "R{reg_idx:<2}: {val:#018x}")?;
                if j + 1 < chunk.len() {
                    write!(f, " | ")?;
                }
            }
            writeln!(f)?;
        }

        writeln!(f, "--- Floating Point Registers ---")?;
        for (i, chunk) in self.fprs.chunks(4).enumerate() {
            write!(f, " ")?;
            for (j, fpval) in chunk.iter().enumerate() {
                let reg_idx = i * 4 + j;
                let val = fpval.to_bits();
                write!(f, "F{reg_idx:<2}: {val:#018x}")?;
                if j + 1 < chunk.len() {
                    write!(f, " | ")?;
                }
            }
            writeln!(f)?;
        }

        Ok(())
    }
}
