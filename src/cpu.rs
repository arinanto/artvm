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
//!     a taken jump wants. `HLT` is one of them, which is why the dump ends one
//!     word past the halt.
//!   * `NextStep::Jump(addr)` -> `PC = addr` verbatim. `addr` arrives as an
//!     absolute byte address, already scaled from a word offset on the relative
//!     paths and already checked for arithmetic overflow there. Whether it
//!     points at anything sensible is `JTA`'s open question, not this loop's:
//!     the next fetch is what notices a bad target.
//!
//! Because `PC` still points at the instruction while it runs, a relative jump
//! adds its word offset to its own address -- the same base `asm/artisa.inc`
//! computes from `$`, so neither side needs a bias. `LPC` reads that same value.
//! Nothing here subtracts 4.
//!
//! `JTA` and `JRA` are why "the loop is the only writer of `PC`" is not the same
//! claim as "a branch changes nothing else": both write `ACC` themselves, with
//! the address of the instruction after themselves -- `PC + 4`, the address the
//! loop would have reached on a `Continue` -- and then return their branch. So
//! `ACC` is a live output of a branching step, and `NextStep` says only where to
//! go next. The write goes through `+ 4` rather than `checked_add` because `PC`
//! can only hold an address a successful fetch returned, and every region ends
//! far below the top of the address space, so the sum cannot overflow. In `JRA`
//! the offset arithmetic runs first and can trap; that path returns before the
//! link is written, leaving `ACC` holding the offset.
//!
//! CAL, JLP, RET and JLR branch without touching `ACC` at all. What they write
//! is the machine state that owns the link: CAL and RET move `SP` by 8 and go
//! through memory, and JLP and JLR set and erase `LR`. Both returns therefore
//! test their own emptiness before jumping -- `SP` against the top of RAM,
//! `LR` against 0 -- because a return with no link has no sensible target and
//! the alternative is a jump to whatever the slot happens to hold. Those are the
//! only two branches in the ISA that can fail *as* a branch; the others are
//! unchecked and are caught, if at all, by the next fetch.
//!
//! `LR == 0` is a trustworthy sentinel because JLP writes `PC + 4` and a fetched
//! `PC` is a ROM or RAM address, so no real link can be 0. `SP` has no such
//! property, which is why `pop_sp` compares against `Memory::top_of_ram` instead
//! of trusting the value it is about to read.
//!
//! Control flow and faults travel in separate channels: a taken jump is `Ok`,
//! not a `Trap`, so `Trap` stays a fault type and `?` stays available for
//! memory and decode failures.
//!
//! `it` is the execution budget. `run` arms it from `max_cycle`, `step` refuses
//! to begin a cycle once it has reached zero, and `run` spends exactly one tick
//! per executed instruction, branches included. No instruction can read or
//! write it; only the VM can.

macro_rules! reg {
    ($vm:expr, $reg_id:expr, $word:expr) => {
        *$vm.registers
            .get($reg_id as usize)
            .ok_or(Trap::IllegalOperand)?
    };
    (mut $vm:expr, $reg_id:expr, $word:expr) => {
        *$vm.registers
            .get_mut($reg_id as usize)
            .ok_or(Trap::IllegalOperand)?
    };
}
macro_rules! check_shift {
    ($vm:expr, $shift:expr, $word:expr) => {
        if $shift > 63 {
            return Err(Trap::IllegalOperand);
        }
    };
}
macro_rules! read_mem {
    ($vm:expr, $word:expr, $reg_id:expr, $read_fn:ident, $extend:expr) => {{
        let addr = reg!($vm, $reg_id, $word);
        let data = $vm.memory.$read_fn(addr)?;
        $vm.acc = $extend(data);
        Ok(NextStep::Continue)
    }};
}
macro_rules! write_mem {
    ($vm:expr, $word:expr, $reg_id:expr, $write_fn:ident, $ty:ty) => {{
        let addr = reg!($vm, $reg_id, $word);
        $vm.memory.$write_fn(addr, $vm.acc as $ty)?;
        Ok(NextStep::Continue)
    }};
}

use std::fmt;

use crate::error::{Trap, VmError};
use crate::instruction::Instruction;
use crate::memory::Memory;

/// What the loop should do after an instruction ran. Nothing in `step` writes
/// `PC`, so this choice is explicit instead of implied by arithmetic on it.
enum NextStep {
    /// Fall through to the next word: the loop adds 4 to `PC`.
    Continue,
    /// Continue at this absolute byte address: the loop assigns it to `PC`.
    Jump(u64),
}

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct Cpu<'a> {
    acc: u64,               // The Accumulator
    registers: [u64; 32],   // R0 to R31
    memory: &'a mut Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,                // Program Counter: address of the instruction being executed
    sp: u64,                // Stack Pointer: starts at the top of RAM, CAL lowers it 8, RET raises it 8
    lr: u64,                // Link register: 0 when empty, JLP writes PC+4, JLR erases it
    it: u64,                // Interval timer: instructions left in this run's budget
    halted: bool,           // Set by HLT, cleared only by unpause()
}

impl<'a> Cpu<'a> {
    pub fn new(memory: &'a mut Memory) -> Self {
        let top_of_ram = memory.top_of_ram();
        Cpu {
            acc: 0,             // The Accumulator
            registers: [0; 32], // R0 to R31
            memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
            pc: 0,  // Program Counter: address of the instruction being executed
            sp: top_of_ram, // empty stack is exactly this value; RET tests against it
            lr: 0,          // no pending link; 0 is unreachable as a real JLP link
            it: 0,        // armed by run(); unreachable from bytecode
            halted: true, // init stays halted until the caller unpauses it
        }
    }

    /// ACC reinterpreted as signed. Only the instructions the ISA calls signed
    /// (`JGZ`, `JLZ`, `SHRS`, `MULS`, `DIVS`) should route through this; every
    /// other path treats the same bits as `u64`.
    fn acc_i64(&self) -> i64 {
        self.acc as i64
    }

    /// Computes the target of a `JEZ..JMP`: a 24-bit signed *word* offset added
    /// to this instruction's own address, which is what `PC` still holds. The
    /// result is the final byte address -- the caller must not add 4 to it.
    fn jump_relative_if(&mut self, condition: bool, imm: i32) -> Result<NextStep, Trap> {
        if !condition {
            return Ok(NextStep::Continue);
        }

        let jmp_byte = (imm as i64) * 4; // Jump one word at a time (imm is word not bytes)

        let target = self
            .pc
            .checked_add_signed(jmp_byte)
            .ok_or(Trap::JumpRelativeToBeyondAddress)?;

        Ok(NextStep::Jump(target))
    }

    /// Push `value` onto the stack: move `SP` down 8 bytes and store it there.
    ///
    /// The store comes before `SP` moves, so a refused push leaves the stack
    /// exactly as it was -- which is what makes the state dump after the trap
    /// readable. A push that would leave RAM is not detected here: the base is
    /// `Memory`'s business, so the write is what refuses, reporting whichever
    /// region (or `BusFault`) the address fell into.
    fn push_sp(&mut self, value: u64) -> Result<(), Trap> {
        // Grow stack downward by 8 bytes to preserve 64-bit alignment
        let next_sp = self.sp.checked_sub(8).ok_or(Trap::OutOfBoundAccess)?;

        // Write 64-bit value to RAM
        self.memory.write_double(next_sp, value)?;
        self.sp = next_sp;
        Ok(())
    }

    /// Pop the stack: read the double at `SP`, raise `SP` by 8, return what was
    /// read. The caller jumps to it.
    ///
    /// An empty stack is `SP` at the top of RAM, and it is rejected *before* the
    /// read, so the fault reports the stack rather than whatever `Memory` would
    /// have said about the address. `>=` because `SP` above the top is just as
    /// empty and should not read memory; `SP` cannot get there through this pair,
    /// so it is there for whatever writes `SP` next.
    fn pop_sp(&mut self) -> Result<u64, Trap> {
        if self.sp >= self.memory.top_of_ram() {
            return Err(Trap::ReturnToEmptyStack);
        }

        // Read 64-bit return address from RAM, then shrink stack back up
        let value = self.memory.read_double(self.sp)?;
        self.sp = self.sp.checked_add(8).ok_or(Trap::OutOfBoundAccess)?;
        Ok(value)
    }

    /// Executes the instruction at `PC` and reports what the loop should do
    /// next. `PC` itself is not touched here: the caller decides, from the
    /// returned `NextStep`, whether to advance it or load a branch target.
    ///
    /// Precondition: `!self.halted`. `run` checks that before every call, and any
    /// other driver of `step` has to do the same.
    fn step(&mut self) -> Result<NextStep, Trap> {
        if self.halted {
            // Unreachable from `run`, which breaks out on the halted flag first.
            // This catches a driver that steps a halted CPU anyway -- it would
            // otherwise execute whatever follows the HLT.
            debug_assert!(!self.halted);
        }

        // Budget spent. `run` owns the count; `step` is where it is enforced, so
        // a caller cannot step past `max_cycle` even if it ignores the flag.
        if self.it <= 0 {
            return Err(Trap::MaxAllowedCycleExceeded);
        }

        let word = self.memory.read_word(self.pc)?;
        let instruction = Instruction::decode(word).map_err(|_| Trap::IllegalInstruction)?;

        match instruction {
            // I-Type
            Instruction::LDI(imm) => {
                self.acc = imm as u64;
                Ok(NextStep::Continue)
            }
            Instruction::ADDI(imm) => {
                self.acc = self.acc.wrapping_add(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::SUBI(imm) => {
                self.acc = self.acc.wrapping_sub(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::MULI(imm) => {
                self.acc = self.acc.wrapping_mul(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::DIVI(imm) => {
                if imm == 0 {
                    self.acc = 0 // AArch64 style zero on div by zero
                } else {
                    self.acc = self.acc_i64().wrapping_div(imm as i64) as u64;
                }
                Ok(NextStep::Continue)
            }

            // Jump
            Instruction::JEZ(imm) => self.jump_relative_if(self.acc == 0, imm),
            Instruction::JNZ(imm) => self.jump_relative_if(self.acc != 0, imm),
            Instruction::JGZ(imm) => self.jump_relative_if(self.acc_i64() > 0, imm),
            Instruction::JLZ(imm) => self.jump_relative_if(self.acc_i64() < 0, imm),
            Instruction::JMP(imm) => self.jump_relative_if(true, imm),

            // Memory
            Instruction::RMB(r) => read_mem!(self, word, r, read_byte, |d| d as u64),
            Instruction::RMBS(r) => {
                read_mem!(self, word, r, read_byte, |d| i64::from(d as i8) as u64)
            }
            Instruction::RMH(r) => read_mem!(self, word, r, read_half, |d| d as u64),
            Instruction::RMHS(r) => {
                read_mem!(self, word, r, read_half, |d| i64::from(d as i16) as u64)
            }
            Instruction::RMW(r) => read_mem!(self, word, r, read_word, |d| d as u64),
            Instruction::RMWS(r) => {
                read_mem!(self, word, r, read_word, |d| i64::from(d as i32) as u64)
            }
            Instruction::RMD(r) => read_mem!(self, word, r, read_double, |d| d),

            Instruction::WMB(r) => write_mem!(self, word, r, write_byte, u8),
            Instruction::WMH(r) => write_mem!(self, word, r, write_half, u16),
            Instruction::WMW(r) => write_mem!(self, word, r, write_word, u32),
            Instruction::WMD(r) => write_mem!(self, word, r, write_double, u64),

            // Special register based control flow (no ACC clobbering)
            Instruction::CAL(reg_id) => {
                let target = reg!(self, reg_id, word);
                self.push_sp(self.pc + 4)?; // Next instruction address before the jump
                Ok(NextStep::Jump(target))
            }
            Instruction::JLP(reg_id) => {
                let target = reg!(self, reg_id, word);
                self.lr = self.pc + 4; // Next instruction address before the jump
                Ok(NextStep::Jump(target))
            }

            // R-Type
            Instruction::LDA(reg_id) => {
                self.acc = reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::STA(reg_id) => {
                reg!(mut self, reg_id, word) = self.acc;
                Ok(NextStep::Continue)
            }
            Instruction::AND(reg_id) => {
                self.acc &= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::OR(reg_id) => {
                self.acc |= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::XOR(reg_id) => {
                self.acc ^= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::SHL(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc <<= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::SHR(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc >>= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::SHRS(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc = ((self.acc as i64) >> shift_by) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::ADD(reg_id) => {
                self.acc = self.acc.wrapping_add(reg!(self, reg_id, word));
                Ok(NextStep::Continue)
            }
            Instruction::SUB(reg_id) => {
                self.acc = self.acc.wrapping_sub(reg!(self, reg_id, word));
                Ok(NextStep::Continue)
            }
            Instruction::MUL(reg_id) => {
                let rhs = reg!(self, reg_id, word) as u128;
                let prod: u128 = (self.acc as u128) * rhs;
                self.acc = prod as u64;
                reg!(mut self, reg_id, word) = (prod >> 64) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::MULS(reg_id) => {
                let lhs = (self.acc as i64) as i128;
                let rhs = (reg!(self, reg_id, word) as i64) as i128;
                let bits = (lhs * rhs) as u128;
                self.acc = bits as u64;
                reg!(mut self, reg_id, word) = (bits >> 64) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::DIV(reg_id) => {
                let divisor = reg!(self, reg_id, word);
                if divisor == 0 {
                    self.acc = 0;
                    reg!(mut self, reg_id, word) = 0;
                } else {
                    let dividend = self.acc;
                    self.acc = dividend / divisor;
                    reg!(mut self, reg_id, word) = dividend % divisor;
                }
                Ok(NextStep::Continue)
            }
            Instruction::DIVS(reg_id) => {
                let divisor = reg!(self, reg_id, word) as i64;
                if divisor == 0 {
                    self.acc = 0;
                    reg!(mut self, reg_id, word) = 0;
                } else {
                    let dividend = self.acc as i64;
                    self.acc = dividend.wrapping_div(divisor) as u64;
                    reg!(mut self, reg_id, word) = dividend.wrapping_rem(divisor) as u64;
                }
                Ok(NextStep::Continue)
            }

            // Zero-Operand
            Instruction::ZERO => {
                self.acc = 0;
                Ok(NextStep::Continue)
            }
            Instruction::NOT => {
                self.acc = !self.acc;
                Ok(NextStep::Continue)
            }
            Instruction::JTA => {
                let target = self.acc;
                self.acc = self.pc + 4; // Next instruction address before the jump
                Ok(NextStep::Jump(target))
            }
            Instruction::JRA => {
                let jmp_byte = self
                    .acc_i64()
                    .checked_mul(4)
                    .ok_or(Trap::JumpRelativeToBeyondAddress)?; // Jump one word at a time (acc is word not bytes)

                let target = self
                    .pc
                    .checked_add_signed(jmp_byte)
                    .ok_or(Trap::JumpRelativeToBeyondAddress)?;

                self.acc = self.pc + 4; // Next instruction address before the jump

                Ok(NextStep::Jump(target))
            }
            Instruction::LPC => {
                self.acc = self.pc;
                Ok(NextStep::Continue)
            }
            Instruction::LSP => {
                self.acc = self.sp;
                Ok(NextStep::Continue)
            }
            Instruction::RET => {
                let target = self.pop_sp()?;
                Ok(NextStep::Jump(target))
            }
            Instruction::LLR => {
                self.acc = self.lr;
                Ok(NextStep::Continue)
            }
            Instruction::JLR => {
                if self.lr > 0 {
                    let target = self.lr;
                    self.lr = 0;
                    Ok(NextStep::Jump(target))
                } else {
                    Err(Trap::JumpLinkEmpty)
                }
            }
            Instruction::NOP => Ok(NextStep::Continue),
            Instruction::HLT => {
                self.halted = true;
                Ok(NextStep::Continue)
            }
        }
    }

    /// Clears the halted flag. `init` leaves the CPU halted so the caller can
    /// inspect or re-image state before the first instruction runs.
    pub fn unpause(&mut self) {
        self.halted = false;
    }

    /// Runs until `HLT` or a fault, executing at most `max_cycle` instructions.
    ///
    /// `it` is re-armed from `max_cycle` on every call, so two calls get two full
    /// budgets. The limit is enforced by `step`, which traps once the budget
    /// reaches zero, so a run executes exactly `max_cycle` instructions and the
    /// attempt after that fails. On success this returns `Ok(())` without
    /// reporting consumption: neither the cycles used nor `it` remaining leaves
    /// the struct.
    pub fn run(&mut self, max_cycle: u32) -> Result<(), VmError> {
        self.it = max_cycle as u64;

        loop {
            if self.halted {
                // HLT wins. Placeholder for the eventual interrupt loop, which
                // will keep ticking the timer and servicing handlers while the
                // CPU is halted rather than leaving here.
                break;
            }

            if !self.halted {
                match self.step() {
                    Ok(next) => match next {
                        NextStep::Continue => {
                            self.pc += 4; // fall through to the next word
                        }
                        NextStep::Jump(addr) => {
                            self.pc = addr; // absolute byte address, already scaled
                        }
                    },
                    Err(trap) => match trap {
                        // No handler table and no return-to-trap state exist yet,
                        // so every fault ends the run. When they do, this arm
                        // becomes a dispatcher instead of a one-way exit.
                        _ => return Err(VmError::UnrecoverableExecutionError(trap)),
                    },
                }

                self.it -= 1; // one instruction spent, branch or not
            }
        }

        Ok(())
    }
}

impl<'a> fmt::Display for Cpu<'a> {
    /// The dump order is PC, SP, LR, ACC, halted, then the register file. `SP`
    /// and `LR` sit next to `PC` because they are the other two pointers the
    /// machine owns, and reading them together is what makes a call-related
    /// fault legible: `SP` above the top of RAM or an `LR` of 0 names the
    /// missing link without decoding a single instruction.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "CPU State | PC: {:#010x} ({}) | SP: {:#018x} | LR: {:#018x} | ACC: {:#018x} | Halted: {}",
            self.pc, self.pc, self.sp, self.lr, self.acc, self.halted
        )?;

        for (i, chunk) in self.registers.chunks(4).enumerate() {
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

        Ok(())
    }
}
