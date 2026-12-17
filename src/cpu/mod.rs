use crate::{
    instruction::PackedInstruction,
    memory::Memory,
    register::{FPRegister, GPRegister},
};

pub mod dispatch;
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
}
