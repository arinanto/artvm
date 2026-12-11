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
//!     a taken jump wants. `hlt` is one of them, which is why the dump ends one
//!     word past the halt.
//!   * `NextStep::Jump(addr)` -> `PC = addr` verbatim. `addr` arrives as an
//!     absolute byte address, already scaled from a word offset on the relative
//!     paths. Whether it points at anything sensible is nobody's question here:
//!     the next fetch is what notices a bad target.
//!
//! Because `PC` still points at the instruction while it runs, a relative jump
//! adds its word offset to its own address -- the same base
//! `asm/artisa.ruleset.asm` computes from `$`, so neither side needs a bias. `lpc` reads
//! that same value.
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

macro_rules! read_mem {
    ($vm:expr, $rpi:expr, $read_fn:ident, $extend:expr) => {{
        let (r1, r2, pre, wb, imm) = $rpi;
        let addr = $vm.indexed_addr(r2, pre, wb, imm as i32)?;
        let data = $vm.memory.$read_fn(addr)?;
        $vm.registers[r1] = $extend(data);
        Ok(NextStep::Continue)
    }};
}
macro_rules! write_mem {
    ($vm:expr, $rpi:expr, $write_fn:ident, $ty:ty) => {{
        let (r1, r2, pre, wb, imm) = $rpi;
        let addr = $vm.indexed_addr(r2, pre, wb, imm as i32)?;
        $vm.memory.$write_fn(addr, $vm.registers[r1] as $ty)?;

        // Only invalidate if the write landed in executable RAM (0x01...)
        if (addr >> 56) == 0x01 {
            $vm.invalidate_icache_range(addr, std::mem::size_of::<$ty>() as u64);
        }

        Ok(NextStep::Continue)
    }};
}

use std::fmt;

use crate::error::{Trap, VmError};
use crate::instruction::Instruction;
use crate::memory::Memory;
use crate::register::{RegFile, RegId};

const ICACHE_LEN: usize = 512;
const EMPTY_ICACHE_ENTRY: ICacheEntry = ICacheEntry {
    addr: u64::MAX,
    inst: Instruction::nop,
};

/// What the loop should do after an instruction ran. Nothing in `step` writes
/// `PC`, so this choice is explicit instead of implied by arithmetic on it.
enum NextStep {
    /// Fall through to the next word: the loop adds 4 to `PC`.
    Continue,
    /// Continue at this absolute byte address: the loop assigns it to `PC`.
    Jump(u64),
}

struct ICacheEntry {
    addr: u64,
    inst: Instruction,
}

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct Cpu<'a> {
    registers: RegFile,                // R0 to R31
    icache: [ICacheEntry; ICACHE_LEN], // 512 entries instruction cache
    memory: &'a mut Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,                // Program Counter: address of the instruction being executed
    lr: u64,                // Link register: 0 when empty, jlw/jlr write PC+4, rtl erases it
    it: u64,                // Interval timer: instructions left in this run's budget
    cycles: u64,            // Instructions retired by the last run(), for the dump
    halted: bool,           // Set by hlt, cleared only by unpause()
}

impl<'a> Cpu<'a> {
    pub fn new(memory: &'a mut Memory) -> Self {
        let registers = RegFile::new(memory.top_of_ram());
        Cpu {
            registers, // R0 to R31
            icache: [EMPTY_ICACHE_ENTRY; ICACHE_LEN],
            memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
            pc: 0,  // Program Counter: address of the instruction being executed
            lr: 0,  // no pending link; 0 is unreachable as a real jlw/jlr link
            it: 0,  // armed by run(); unreachable from bytecode
            cycles: 0, // counted by run(); also unreachable from bytecode
            halted: true, // init stays halted until the caller unpauses it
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
    fn fetch_and_decode(&self) -> Result<Instruction, Trap> {
        let addr = self.pc;
        if addr < 0x0200_0000_0000_0000 {
            let word = if addr < 0x0000_0000_03FF_FFFF {
                self.memory.rom_fast_fetch(addr)?
            } else {
                self.memory.read_word(addr)?
            };
            Instruction::decode(word)
        } else {
            Err(Trap::NoExecuteAddress)
        }
    }

    /// A register reinterpreted as signed. Only the instructions the ISA calls
    /// signed (`jgz`, `jlz`, `shrs`, `divs`, and the operand of `divi`) route
    /// through this; every other path treats the same bits as `u64`.
    #[inline]
    fn register_i64(&self, index: RegId) -> i64 {
        self.registers[index] as i64
    }

    /// Computes the target of a `jez..jmp`: a 24-bit signed *word* offset added
    /// to this instruction's own address, which is what `PC` still holds. The
    /// result is the final byte address -- the caller must not add 4 to it.
    #[inline]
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

    /// Computes the address for a memory operand and commits the register
    /// adjustment where the two flags say to. `pre` false is post: return the old
    /// value and move the register afterwards. `pre` true returns the new value,
    /// and `wb` decides whether the register is moved at all, so pre without
    /// writeback is offset addressing -- the address is base + imm and the
    /// register ends where it started. Wrapping in every mode.
    ///
    /// Post and pre write the register before the caller attempts the access, and
    /// write it even when the immediate is 0, so a faulting load or store leaves
    /// the pointer already moved. Offset is the exception: its write-back is the
    /// old value, so a fault leaves the register exactly as it was.
    #[inline]
    fn indexed_addr(&mut self, reg: RegId, pre: bool, wb: bool, imm: i32) -> Result<u64, Trap> {
        let base = self.registers[reg];
        let updated = base.wrapping_add_signed(imm as i64);
        self.registers[reg] = if wb { updated } else { base };

        Ok(match pre {
            false => base,
            true => updated,
        })
    }

    #[inline]
    fn invalidate_icache_range(&mut self, addr: u64, len: u64) {
        let start_pc = addr & !0b11;
        let end_pc = (addr.saturating_add(len.saturating_sub(1))) & !0b11;

        let mut pc = start_pc;
        while pc <= end_pc {
            let cache_idx = ((pc >> 2) as usize) & ICACHE_LEN - 1;
            let entry = &self.icache[cache_idx];
            if entry.addr == pc {
                self.icache[cache_idx] = EMPTY_ICACHE_ENTRY;
            }
            pc += 4;
        }
    }

    /// Puts a NaN result on one canonical bit pattern instead of whatever
    /// payload the host's f64 carried. IEEE leaves the payload
    /// implementation-defined, so without this two runs on two machines could
    /// disagree on the bits a NaN produces, and a hand-written NaN in data
    /// could survive one operation and not the next. 0x7FF8_0000_0000_0000 is
    /// the standard quiet NaN: sign 0, all exponent bits set, quiet bit set,
    /// payload 0. Non-NaN values pass through untouched.
    #[inline]
    fn f64_to_canon_bits(val: f64) -> u64 {
        if val.is_nan() {
            0x7FF8_0000_0000_0000 // Canonical quiet NaN
        } else {
            val.to_bits()
        }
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
            // otherwise execute whatever follows the hlt.
            debug_assert!(!self.halted);
        }

        // Budget spent. `run` owns the count; `step` is where it is enforced, so
        // a caller cannot step past `max_cycle` even if it ignores the flag.
        if self.it == 0 {
            return Err(Trap::MaxAllowedCycleExceeded);
        }

        let idx = ((self.pc >> 2) as usize) & ICACHE_LEN - 1;
        let entry = &self.icache[idx]; // Copy the 12-ish byte entry out
        let instruction = if entry.addr == self.pc {
            entry.inst
        } else {
            let decoded = self.fetch_and_decode()?;
            self.icache[idx] = ICacheEntry {
                addr: self.pc,
                inst: decoded,
            };
            decoded
        };

        match instruction {
            // I-Type
            Instruction::ldi((r1, imm)) => {
                self.registers[r1] = imm as u64;
                Ok(NextStep::Continue)
            }
            Instruction::addi((r1, imm)) => {
                self.registers[r1] = self.registers[r1].wrapping_add(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::subi((r1, imm)) => {
                self.registers[r1] = self.registers[r1].wrapping_sub(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::muli((r1, imm)) => {
                self.registers[r1] = self.registers[r1].wrapping_mul(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::divi((r1, imm)) => {
                if imm == 0 {
                    self.registers[r1] = 0 // AArch64 style zero on div by zero
                } else {
                    self.registers[r1] = self.register_i64(r1).wrapping_div(imm as i64) as u64;
                }
                Ok(NextStep::Continue)
            }
            Instruction::shli((r1, imm)) => {
                let shift = u32::try_from(imm).map_err(|_| Trap::IllegalOperand)?;
                self.registers[r1] = self.registers[r1]
                    .checked_shl(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            Instruction::shri((r1, imm)) => {
                let shift = u32::try_from(imm).map_err(|_| Trap::IllegalOperand)?;
                self.registers[r1] = self.registers[r1]
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            Instruction::shrsi((r1, imm)) => {
                let shift = u32::try_from(imm).map_err(|_| Trap::IllegalOperand)?;
                self.registers[r1] = (self.registers[r1] as i64)
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)? as u64;
                Ok(NextStep::Continue)
            }

            // Jump
            Instruction::jez((r1, imm)) => self.jump_relative_if(self.registers[r1] == 0, imm),
            Instruction::jnz((r1, imm)) => self.jump_relative_if(self.registers[r1] != 0, imm),
            Instruction::jgz((r1, imm)) => self.jump_relative_if(self.register_i64(r1) > 0, imm),
            Instruction::jlz((r1, imm)) => self.jump_relative_if(self.register_i64(r1) < 0, imm),
            Instruction::jmp(imm) => self.jump_relative_if(true, imm),
            Instruction::jlw(imm) => {
                self.lr = self.pc + 4; // Next instruction address before the jump
                self.jump_relative_if(true, imm)
            }

            // Memory
            Instruction::rmb(rpi) => read_mem!(self, rpi, read_byte, u64::from),
            Instruction::rmbs(rpi) => {
                read_mem!(self, rpi, read_byte, |d| i64::from(d as i8) as u64)
            }
            Instruction::rmh(rpi) => read_mem!(self, rpi, read_half, u64::from),
            Instruction::rmhs(rpi) => {
                read_mem!(self, rpi, read_half, |d| i64::from(d as i16) as u64)
            }
            Instruction::rmw(rpi) => read_mem!(self, rpi, read_word, u64::from),
            Instruction::rmws(rpi) => {
                read_mem!(self, rpi, read_word, |d| i64::from(d as i32) as u64)
            }
            Instruction::rmd(rpi) => read_mem!(self, rpi, read_double, u64::from),
            Instruction::wmb(rpi) => write_mem!(self, rpi, write_byte, u8),
            Instruction::wmh(rpi) => write_mem!(self, rpi, write_half, u16),
            Instruction::wmw(rpi) => write_mem!(self, rpi, write_word, u32),
            Instruction::wmd(rpi) => write_mem!(self, rpi, write_double, u64),

            // Register-based control flow (writes LR, never a general register)
            Instruction::jtr(r1) => {
                let target = self.registers[r1];
                Ok(NextStep::Jump(target))
            }
            Instruction::jlr(r1) => {
                let target = self.registers[r1];
                self.lr = self.pc + 4; // Next instruction address before the jump
                Ok(NextStep::Jump(target))
            }

            // R-Type
            Instruction::mov((r1, r2)) => {
                self.registers[r1] = self.registers[r2];
                Ok(NextStep::Continue)
            }
            Instruction::and((r1, r2)) => {
                self.registers[r1] &= self.registers[r2];
                Ok(NextStep::Continue)
            }
            Instruction::or((r1, r2)) => {
                self.registers[r1] |= self.registers[r2];
                Ok(NextStep::Continue)
            }
            Instruction::xor((r1, r2)) => {
                self.registers[r1] ^= self.registers[r2];
                Ok(NextStep::Continue)
            }
            Instruction::shl((r1, r2)) => {
                let shift = u32::try_from(self.registers[r2]).map_err(|_| Trap::IllegalOperand)?;
                self.registers[r1] = self.registers[r1]
                    .checked_shl(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            Instruction::shr((r1, r2)) => {
                let shift = u32::try_from(self.registers[r2]).map_err(|_| Trap::IllegalOperand)?;
                self.registers[r1] = self.registers[r1]
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            Instruction::shrs((r1, r2)) => {
                let shift = u32::try_from(self.registers[r2]).map_err(|_| Trap::IllegalOperand)?;
                self.registers[r1] = (self.registers[r1] as i64)
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)? as u64;
                Ok(NextStep::Continue)
            }
            Instruction::add((r1, r2)) => {
                self.registers[r1] = self.registers[r1].wrapping_add(self.registers[r2]);
                Ok(NextStep::Continue)
            }
            Instruction::sub((r1, r2)) => {
                self.registers[r1] = self.registers[r1].wrapping_sub(self.registers[r2]);
                Ok(NextStep::Continue)
            }
            // The four two-result ops: Rs1 is only ever read, Rs2 only ever
            // written. The operand is hoisted into a local (`rhs`/`divisor`)
            // before anything is stored, which is what makes `rs1 == rs2` legal
            // and well defined -- the register ends up holding the second
            // result, the same thing the old one-register encoding did.
            Instruction::mul((r1, r2, r3)) => {
                let rhs = self.registers[r2] as u128;
                let prod: u128 = (self.registers[r1] as u128) * rhs;
                self.registers[r1] = prod as u64;
                self.registers[r3] = (prod >> 64) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::muls((r1, r2, r3)) => {
                let lhs = (self.registers[r1] as i64) as i128;
                let rhs = (self.registers[r2] as i64) as i128;
                let bits = (lhs * rhs) as u128;
                self.registers[r1] = bits as u64;
                self.registers[r3] = (bits >> 64) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::div((r1, r2, r3)) => {
                let divisor = self.registers[r2];
                if divisor == 0 {
                    self.registers[r1] = 0;
                    self.registers[r3] = 0;
                } else {
                    let dividend = self.registers[r1];
                    self.registers[r1] = dividend / divisor;
                    self.registers[r3] = dividend % divisor;
                }
                Ok(NextStep::Continue)
            }
            Instruction::divs((r1, r2, r3)) => {
                let divisor = self.registers[r2] as i64;
                if divisor == 0 {
                    self.registers[r1] = 0;
                    self.registers[r3] = 0;
                } else {
                    let dividend = self.registers[r1] as i64;
                    self.registers[r1] = dividend.wrapping_div(divisor) as u64;
                    self.registers[r3] = dividend.wrapping_rem(divisor) as u64;
                }
                Ok(NextStep::Continue)
            }
            Instruction::fcld((r1, r2)) => {
                let float_val = self.registers[r2] as f64;
                self.registers[r1] = float_val.to_bits();
                Ok(NextStep::Continue)
            }
            Instruction::fclsd((r1, r2)) => {
                let int_val = self.registers[r2] as i64;
                let float_val = int_val as f64;
                self.registers[r1] = Self::f64_to_canon_bits(float_val);
                Ok(NextStep::Continue)
            }
            Instruction::fcdl((r1, r2)) => {
                let float_val = f64::from_bits(self.registers[r2]);
                self.registers[r1] = float_val as u64;
                Ok(NextStep::Continue)
            }
            Instruction::fcdls((r1, r2)) => {
                let float_val = f64::from_bits(self.registers[r2]);
                self.registers[r1] = (float_val as i64) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::feq((r1, r2, r3)) => {
                let lhs = f64::from_bits(self.registers[r2]);
                let rhs = f64::from_bits(self.registers[r3]);
                self.registers[r1] = u64::from(lhs == rhs);
                Ok(NextStep::Continue)
            }
            Instruction::flt((r1, r2, r3)) => {
                let lhs = f64::from_bits(self.registers[r2]);
                let rhs = f64::from_bits(self.registers[r3]);
                self.registers[r1] = u64::from(lhs < rhs);
                Ok(NextStep::Continue)
            }
            Instruction::fle((r1, r2, r3)) => {
                let lhs = f64::from_bits(self.registers[r2]);
                let rhs = f64::from_bits(self.registers[r3]);
                self.registers[r1] = u64::from(lhs <= rhs);
                Ok(NextStep::Continue)
            }
            Instruction::fadd((r1, r2)) => {
                let lhs = f64::from_bits(self.registers[r1]);
                let rhs = f64::from_bits(self.registers[r2]);
                let res = lhs + rhs;
                self.registers[r1] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            Instruction::fsub((r1, r2)) => {
                let lhs = f64::from_bits(self.registers[r1]);
                let rhs = f64::from_bits(self.registers[r2]);
                let res = lhs - rhs;
                self.registers[r1] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            Instruction::fmul((r1, r2)) => {
                let lhs = f64::from_bits(self.registers[r1]);
                let rhs = f64::from_bits(self.registers[r2]);
                let res = lhs * rhs;
                self.registers[r1] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            Instruction::fdiv((r1, r2)) => {
                let lhs = f64::from_bits(self.registers[r1]);
                let rhs = f64::from_bits(self.registers[r2]);
                let res = lhs / rhs;
                self.registers[r1] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }

            // LR specific ops
            Instruction::llr(r1) => {
                self.lr = self.registers[r1];
                Ok(NextStep::Continue)
            }
            Instruction::slr(r1) => {
                self.registers[r1] = self.lr;
                Ok(NextStep::Continue)
            }
            Instruction::rlr((r1, pre, wb, imm)) => {
                let addr = self.indexed_addr(r1, pre, wb, imm)?;
                self.lr = self.memory.read_double(addr)?;
                Ok(NextStep::Continue)
            }
            Instruction::wlr((r1, pre, wb, imm)) => {
                let addr = self.indexed_addr(r1, pre, wb, imm)?;
                self.memory.write_double(addr, self.lr)?;

                if (addr >> 56) == 0x01 {
                    self.invalidate_icache_range(addr, 8);
                }

                Ok(NextStep::Continue)
            }

            // Single register
            Instruction::zero(r1) => {
                self.registers[r1] = 0;
                Ok(NextStep::Continue)
            }
            Instruction::not(r1) => {
                self.registers[r1] = !self.registers[r1];
                Ok(NextStep::Continue)
            }
            Instruction::lpc(r1) => {
                self.registers[r1] = self.pc;
                Ok(NextStep::Continue)
            }

            // Zero-Operand
            Instruction::rtl => {
                if self.lr > 0 {
                    let target = self.lr;
                    self.lr = 0;
                    Ok(NextStep::Jump(target))
                } else {
                    Err(Trap::JumpLinkEmpty)
                }
            }
            Instruction::nop => Ok(NextStep::Continue),
            Instruction::hlt => {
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

    /// Runs until `hlt` or a fault, executing at most `max_cycle` instructions.
    ///
    /// `it` is re-armed from `max_cycle` on every call, so two calls get two full
    /// budgets. The limit is enforced by `step`, which traps once the budget
    /// reaches zero, so a run executes exactly `max_cycle` instructions and the
    /// attempt after that fails.
    ///
    /// `cycles` is re-armed alongside `it`, so the counter belongs to the last
    /// run and not to the lifetime of the machine. It is advanced in the same
    /// place as the budget, which is what keeps the two in step: a step that
    /// traps never reaches either decrement, so a faulting instruction is
    /// fetched but not counted. `Ok(())` still says nothing about consumption;
    /// the count leaves through the dump.
    pub fn run(&mut self, max_cycle: u64) -> Result<(), VmError> {
        self.it = max_cycle;
        self.cycles = 0;

        loop {
            if self.halted {
                // hlt wins. Placeholder for the eventual interrupt loop, which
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
                self.cycles += 1; // kept in step with `it`; a trap retires nothing
            }
        }

        Ok(())
    }
}

impl<'a> fmt::Display for Cpu<'a> {
    /// The dump order is PC, LR, cycles, halted, then the register file. `LR`
    /// sits next to `PC` because it is the other pointer the machine owns, and
    /// reading the two together is what makes a control-flow fault legible: `LR`
    /// of 0 on a return names the missing link without decoding a single
    /// instruction. `Cycles` is instructions retired by the run that ended, so a
    /// fault shows how far the program got without its having to say so. There
    /// is no `SP` column, because there is no `SP` -- a stack lives in a register
    /// of the program's choosing, and r31 is only a convention.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        println!("\n\n----- Final CPU State -----");
        writeln!(
            f,
            "CPU State | PC: {:#010x} ({}) | LR: {:#018x} | Cycles: {} | Halted: {}",
            self.pc, self.pc, self.lr, self.cycles, self.halted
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

        let mut memory = Memory::new(&rom, 4096, Vec::new()).unwrap();
        let mut cpu = Cpu::new(&mut memory);
        cpu.unpause();
        let result = cpu.run(max_cycle);
        (result, cpu.cycles, cpu.to_string())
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
        assert!(matches!(
            result,
            Err(VmError::UnrecoverableExecutionError(
                Trap::MaxAllowedCycleExceeded
            ))
        ));
        assert_eq!(cycles, 2);
        assert!(dump.contains("Cycles: 2"), "dump was:\n{dump}");
    }
}
