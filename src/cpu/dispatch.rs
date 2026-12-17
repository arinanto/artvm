// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! Machine state and the execution loop.
//!
//! `PC` holds the address of the instruction being executed, not of the next
//! one. `step` reads the word at `PC`, carries it out, and says what should
//! happen next through `NextStep`; `run` commits that decision. Exactly two
//! places write `PC` and both are in the loop, never inside an instruction arm:
//!
//!   * `NextStep::Continue` -> `PC += 4`, the fall-through every instruction but
//!     a taken jump wants.
//!   * `NextStep::Halt` -> `PC += 4` and stop. `hlt` returns this, which is why
//!     the dump ends one word past the halt.
//!   * `NextStep::Jump(addr)` -> `PC = addr` verbatim. `addr` arrives as an
//!     absolute byte address, already scaled from a word offset on the relative
//!     paths. Whether it points at anything sensible is nobody's question here:
//!     the next fetch is what notices a bad target.
//!
//! Because `PC` still points at the instruction while it runs, a relative jump
//! adds its word offset to its own address -- the same base
//! `asm/artisa.ruleset.asm` computes from `$`, so neither side needs a bias. `lpc` reads
//! that same value and adds its own signed immediate to it.
//! Nothing here subtracts 4.
//!
//! "The loop is the only writer of `PC`" is not the same claim as "a step
//! changes nothing else". Three kinds of arm have side effects the loop does not
//! see: the linking jumps (`jlw`, `jlr`) write `LR` with `PC + 4` before they
//! branch, `rtl` clears `LR` as it returns, and every memory op moves its address
//! register through `indexed_addr`. So `NextStep` says only where to go next, and
//! a branch is never a state-free step.
//!
//! jtr, jlr, jlw and rtl branch without touching a general register: the only
//! state they write is `LR` (and `PC`, which the loop owns). That is what lets a
//! call carry its arguments through untouched -- there is no accumulator to
//! preserve and no reserved argument register to save. `LR` is one slot and the
//! only return state there is, so `rtl` tests it before jumping: 0 means no link,
//! which traps `JumpLinkEmpty` rather than jumping to whatever the slot holds.
//! That is the only branch in the ISA that can fail *as* a branch; every other
//! one is unchecked and is caught, if at all, by the next fetch.
//!
//! `LR == 0` is a trustworthy sentinel because `jlw` and `jlr` write `PC + 4` and
//! a fetched `PC` is a ROM or RAM address, so no real link can be 0. There is no
//! equivalent for nesting: `LR` holds one link, the ISA has no stack pointer, and
//! r31 is only a convention -- so depth is the programmer's business, and saving
//! `LR` is `wlr`/`rlr` (through memory) or `slr`/`llr` (through a register).
//!
//! `indexed_addr` is the one place the two memory-operand flags mean anything.
//! It computes the address *and* moves the register, in that order of decision:
//! in post and pre the register is written first, unconditionally, and the
//! returned address is either the old value (post) or the new one (pre), so a
//! faulting access always leaves the pointer already moved. Offset -- pre with
//! writeback clear -- is the third code, and it is the quiet one: it returns
//! base + imm and writes the old value back, so neither a successful access nor
//! a fault moves anything.
//!
//! Control flow and faults travel in separate channels: a taken jump is `Ok`,
//! not a `Trap`, so `Trap` stays a fault type and `?` stays available for
//! memory and decode failures.
//!
//! `it` is the execution budget. `run` arms it from `max_cycle`, `step` refuses
//! to begin a cycle once it has reached zero, and `run` spends exactly one tick
//! per executed instruction, branches included. No instruction can read or
//! write it; only the VM can.

use std::fmt;

use crate::cpu::op;
use crate::cpu::op::NextStep;
use crate::cpu::{CpuState, ICACHE_LEN, ICacheEntry};
use crate::error::{Trap, VmError};
use crate::instruction::{Instruction, PackedInstruction};
use crate::memory::Memory;
use crate::opcode;

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct DispatchCpu {
    state: CpuState,
}

impl DispatchCpu {
    pub fn new(memory: Memory) -> Self {
        DispatchCpu {
            state: CpuState::new(memory),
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
        let addr = self.state.pc;
        if addr < 0x0200_0000_0000_0000 {
            if addr < 0x0000_0000_03FF_FFFF {
                self.state.memory.rom_fast_fetch(addr)
            } else {
                self.state.memory.read_word(addr)
            }
        } else {
            Err(Trap::NoExecuteAddress)
        }
    }

    /// Executes the instruction at `PC` and reports what the loop should do
    /// next. `PC` itself is not touched here: the caller decides, from the
    /// returned `NextStep`, whether to advance it or load a branch target.
    ///
    /// `run` stops on `NextStep::Halt`, so it never calls `step` again after
    /// `hlt`; any other driver owns the same rule.
    fn step(&mut self) -> Result<NextStep, Trap> {
        let idx = ((self.state.pc >> 2) as usize) & ICACHE_LEN - 1;
        let inst = if self.state.icache[idx].addr == self.state.pc {
            self.state.icache[idx].inst
        } else {
            let decoded = PackedInstruction::from(Instruction::decode(self.fetch_word()?)?);
            self.state.icache[idx] = ICacheEntry {
                addr: self.state.pc,
                inst: decoded,
            };
            decoded
        };

        match inst.op() {
            // --- Immediate ALU: rd, imm19 ---
            opcode::ldi => op::ldi(&mut self.state, inst),
            opcode::addi => op::addi(&mut self.state, inst),
            opcode::subi => op::subi(&mut self.state, inst),
            opcode::muli => op::muli(&mut self.state, inst),
            opcode::divi => op::divi(&mut self.state, inst),
            opcode::shli => op::shli(&mut self.state, inst),
            opcode::shri => op::shri(&mut self.state, inst),
            opcode::shrsi => op::shrsi(&mut self.state, inst),
            opcode::andi => op::andi(&mut self.state, inst),
            opcode::ori => op::ori(&mut self.state, inst),
            opcode::xori => op::xori(&mut self.state, inst),
            opcode::sxtw => op::sxtw(&mut self.state, inst),
            opcode::uxtw => op::uxtw(&mut self.state, inst),

            // --- Conditional jumps: rs, imm19 word offset ---
            opcode::jez => {
                op::jump_relative_if(&self.state, self.state.gprs[inst.rd()] == 0, inst.imm())
            }
            opcode::jnz => {
                op::jump_relative_if(&self.state, self.state.gprs[inst.rd()] != 0, inst.imm())
            }
            opcode::jgz => op::jump_relative_if(
                &self.state,
                (self.state.gprs[inst.rd()] as i64) > 0,
                inst.imm(),
            ),
            opcode::jlz => op::jump_relative_if(
                &self.state,
                (self.state.gprs[inst.rd()] as i64) < 0,
                inst.imm(),
            ),

            // --- Unconditional jumps: imm24 word offset ---
            opcode::jmp => op::jump_relative_if(&self.state, true, inst.imm()),
            opcode::jlw => {
                self.state.lr = self.state.pc + 4; // Next instruction address before the jump
                op::jump_relative_if(&self.state, true, inst.imm())
            }

            // --- Memory: rd/src, rs, pre, wb, imm12 ---
            opcode::rmb => op::read_mem(&mut self.state, inst, Memory::read_byte, u64::from),
            opcode::rmbs => op::read_mem(&mut self.state, inst, Memory::read_byte, |d| {
                i64::from(d as i8) as u64
            }),
            opcode::rmh => op::read_mem(&mut self.state, inst, Memory::read_half, u64::from),
            opcode::rmhs => op::read_mem(&mut self.state, inst, Memory::read_half, |d| {
                i64::from(d as i16) as u64
            }),
            opcode::rmw => op::read_mem(&mut self.state, inst, Memory::read_word, u64::from),
            opcode::rmws => op::read_mem(&mut self.state, inst, Memory::read_word, |d| {
                i64::from(d as i32) as u64
            }),
            opcode::rmd => op::read_mem(&mut self.state, inst, Memory::read_double, u64::from),
            opcode::wmb => op::write_mem(&mut self.state, inst, Memory::write_byte, |v| v as u8),
            opcode::wmh => op::write_mem(&mut self.state, inst, Memory::write_half, |v| v as u16),
            opcode::wmw => op::write_mem(&mut self.state, inst, Memory::write_word, |v| v as u32),
            opcode::wmd => op::write_mem(
                &mut self.state,
                inst,
                Memory::write_double,
                std::convert::identity,
            ),

            // --- Memory float ops ---
            opcode::rmf => op::rmf(&mut self.state, inst),
            opcode::wmf => op::wmf(&mut self.state, inst),

            // --- Register jumps: rs ---
            opcode::jtr => {
                let target = self.state.gprs[inst.rd()];
                Ok(NextStep::Jump(target))
            }
            opcode::jlr => {
                let target = self.state.gprs[inst.rd()];
                self.state.lr = self.state.pc + 4; // Next instruction address before the jump
                Ok(NextStep::Jump(target))
            }

            // --- Register ALU: rd, rs; the two-result ops add rs2 ---
            opcode::mov => op::mov(&mut self.state, inst),
            opcode::and => op::and(&mut self.state, inst),
            opcode::or => op::or(&mut self.state, inst),
            opcode::xor => op::xor(&mut self.state, inst),
            opcode::shl => op::shl(&mut self.state, inst),
            opcode::shr => op::shr(&mut self.state, inst),
            opcode::shrs => op::shrs(&mut self.state, inst),
            opcode::add => op::add(&mut self.state, inst),
            opcode::sub => op::sub(&mut self.state, inst),

            // --- Two-result arithmetic: rd, rs1, rs2 ---
            opcode::mul => op::mul(&mut self.state, inst),
            opcode::muls => op::muls(&mut self.state, inst),
            opcode::div => op::div(&mut self.state, inst),
            opcode::divs => op::divs(&mut self.state, inst),

            // --- Floating point ---
            opcode::fcld => op::fcld(&mut self.state, inst),
            opcode::fclsd => op::fclsd(&mut self.state, inst),
            opcode::fcdl => op::fcdl(&mut self.state, inst),
            opcode::fcdls => op::fcdls(&mut self.state, inst),
            opcode::feq => op::feq(&mut self.state, inst),
            opcode::flt => op::flt(&mut self.state, inst),
            opcode::fle => op::fle(&mut self.state, inst),
            opcode::fadd => op::fadd(&mut self.state, inst),
            opcode::fsub => op::fsub(&mut self.state, inst),
            opcode::fmul => op::fmul(&mut self.state, inst),
            opcode::fdiv => op::fdiv(&mut self.state, inst),
            opcode::fmov => op::fmov(&mut self.state, inst),
            opcode::fmbrf => op::fmbrf(&mut self.state, inst),
            opcode::fmbfr => op::fmbfr(&mut self.state, inst),

            // --- Comparisons ---
            opcode::cmp => op::cmp(&mut self.state, inst),
            opcode::cmps => op::cmps(&mut self.state, inst),
            opcode::fcmp => op::fcmp(&mut self.state, inst),

            // --- LR ops ---
            opcode::llr => op::llr(&mut self.state, inst),
            opcode::slr => op::slr(&mut self.state, inst),
            opcode::rlr => op::rlr(&mut self.state, inst),
            opcode::wlr => op::wlr(&mut self.state, inst),

            // --- Single register ---
            opcode::zero => op::zero(&mut self.state, inst),
            opcode::not => op::not(&mut self.state, inst),
            opcode::lpc => op::lpc(&mut self.state, inst),

            // --- Zero-operand ---
            opcode::rtl => {
                if self.state.lr > 0 {
                    let target = self.state.lr;
                    self.state.lr = 0;
                    Ok(NextStep::Jump(target))
                } else {
                    Err(Trap::JumpLinkEmpty)
                }
            }
            opcode::nop => op::nop(&mut self.state, inst),
            opcode::hlt => Ok(NextStep::Halt),
            // unassigned opcode
            _ => Err(Trap::IllegalInstruction),
        }
    }

    /// Runs until `hlt` or a fault, executing at most `max_cycle` instructions.
    ///
    /// `cycles` is the budget: it is re-armed to 0 on every call, so two calls
    /// get two full budgets, and the loop refuses to begin another instruction
    /// once it reaches `max_cycle`, so a run executes exactly `max_cycle`
    /// instructions and the attempt after that fails.
    ///
    /// The counter also belongs to the last run, not to the lifetime of the
    /// machine, because it is re-armed here. It is advanced only for an
    /// instruction that ran to completion, which is why the increment lives in
    /// the `Ok` arm: a step that traps never reaches it, so a faulting
    /// instruction is fetched but not counted. `hlt` is counted and then stops
    /// the loop, so a program that halts exactly on the budget returns `Ok`.
    /// `Ok(())` still says nothing about consumption; the count leaves through
    /// the dump.
    pub fn run(&mut self, max_cycle: u64) -> Result<(), VmError> {
        self.state.cycles = 0;

        loop {
            if self.state.cycles >= max_cycle {
                return Err(VmError::MaxAllowedCycleExceeded(self.state.cycles));
            }

            match self.step() {
                Ok(next) => {
                    // Counted here, not before `step`, so a faulting instruction
                    // retires nothing; `hlt` is counted, then advances and stops.
                    self.state.cycles += 1;
                    match next {
                        NextStep::Continue => {
                            self.state.pc += 4; // fall through to the next word
                        }
                        NextStep::Jump(addr) => {
                            self.state.pc = addr; // absolute byte address, already scaled
                        }
                        NextStep::Halt => {
                            self.state.pc += 4; // the dump ends one word past the halt
                            break;
                        }
                    }
                }
                Err(trap) => match trap {
                    // No handler table and no return-to-trap state exist yet,
                    // so every fault ends the run. When they do, this arm
                    // becomes a dispatcher instead of a one-way exit.
                    _ => return Err(VmError::UnrecoverableExecutionError(trap)),
                },
            }
        }

        Ok(())
    }
}

impl fmt::Display for DispatchCpu {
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
            self.state.pc, self.state.pc, self.state.lr, self.state.cycles
        )?;

        writeln!(f, "--- General Purpose Registers ---")?;
        for (i, chunk) in self.state.gprs.chunks(4).enumerate() {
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
        for (i, chunk) in self.state.fprs.chunks(4).enumerate() {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `ldi`, `addi`, `hlt`: `hlt` is an ordinary instruction, so the count is
    /// three and the dump is where it is read.
    const THREE_INSTRUCTIONS: &str = r#"
#include "artisa.ruleset.asm"

start:
    ldi r1, #1
    addi r1, #2
    hlt
"#;

    /// Boots a CPU over a freshly assembled source, runs it, and hands back
    /// everything a test wants: the result, the count and the dump. The dump is
    /// rendered even when the run faulted, because that is the case worth
    /// reading it in.
    fn run_source(source: &str, max_cycle: u64) -> (Result<(), VmError>, u64, String) {
        let path = std::env::temp_dir().join(format!(
            "artvm_cycles_{}_{}.asm",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        std::fs::write(&path, source).unwrap();
        let rom = crate::assemble::assemble(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        let memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
        let mut cpu = DispatchCpu::new(memory);
        let result = cpu.run(max_cycle);
        (result, cpu.state.cycles, cpu.to_string())
    }

    #[test]
    fn run_reports_retired_instructions() {
        let (result, cycles, dump) = run_source(THREE_INSTRUCTIONS, 16);
        result.unwrap();
        assert_eq!(cycles, 3);
        assert!(dump.contains("Cycles: 3"), "dump was:\n{dump}");
    }

    /// Two instructions fit; the third never begins, so it is not counted, and
    /// the counter is the same one the budget came out of.
    #[test]
    fn budget_exhaustion_does_not_retire_the_failing_instruction() {
        let (result, cycles, dump) = run_source(THREE_INSTRUCTIONS, 2);
        assert!(matches!(result, Err(VmError::MaxAllowedCycleExceeded(2))));
        assert_eq!(cycles, 2);
        assert!(dump.contains("Cycles: 2"), "dump was:\n{dump}");
    }

    #[test]
    fn sxtw_and_uxtw_extend_the_low_word_in_place() {
        let source = r#"
#include "artisa.ruleset.asm"

start:
    ldi r1, #-1
    uxtw r1             ; low word of -1 zero-extends to 0xffffffff

    ldi r2, #1
    shli r2, #31
    sxtw r2             ; 0x80000000 sign-extends to 0xffffffff80000000

    ldi r3, #1
    shli r3, #32
    ldi r4, #1
    shli r4, #31
    or r3, r4           ; high garbage above a 0x80000000 low word
    mov r4, r3
    sxtw r3             ; sign extension discards the high garbage
    uxtw r4             ; zero extension discards it too

    ldi r5, #1
    shli r5, #32
    sxtw r5             ; low word 0 with sign bit clear clears the high word
    hlt
"#;
        let (result, _, dump) = run_source(source, 32);
        result.unwrap();
        for expected in [
            "R1 : 0x00000000ffffffff",
            "R2 : 0xffffffff80000000",
            "R3 : 0xffffffff80000000",
            "R4 : 0x0000000080000000",
            "R5 : 0x0000000000000000",
        ] {
            assert!(
                dump.contains(expected),
                "missing {expected} in dump:\n{dump}"
            );
        }
    }
}
