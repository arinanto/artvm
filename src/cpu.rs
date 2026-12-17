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

macro_rules! read_mem {
    ($vm:expr, $rpi:expr, $read_fn:ident, $extend:expr) => {{
        let inst = $rpi;
        let addr = $vm.indexed_addr(inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
        let data = $vm.memory.$read_fn(addr)?;
        $vm.gprs[inst.rd()] = $extend(data);
        Ok(NextStep::Continue)
    }};
}
macro_rules! write_mem {
    ($vm:expr, $rpi:expr, $write_fn:ident, $ty:ty) => {{
        let inst = $rpi;
        let addr = $vm.indexed_addr(inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
        $vm.memory.$write_fn(addr, $vm.gprs[inst.rd()] as $ty)?;

        // Only invalidate if the write landed in executable RAM (0x01...)
        if (addr >> 56) == 0x01 {
            $vm.invalidate_icache_range(addr, std::mem::size_of::<$ty>() as u64);
        }

        Ok(NextStep::Continue)
    }};
}

use std::cmp::Ordering;
use std::fmt;

use crate::error::{Trap, VmError};
use crate::instruction::{Instruction, PackedInstruction};
use crate::memory::Memory;
use crate::opcode as op;
use crate::register::{FPRegister, GPRegister, RegId};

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

/// What the loop should do after an instruction ran. Nothing in `step` writes
/// `PC`, so this choice is explicit instead of implied by arithmetic on it.
enum NextStep {
    /// Fall through to the next word: the loop adds 4 to `PC`.
    Continue,
    /// Continue at this absolute byte address: the loop assigns it to `PC`.
    Jump(u64),
    /// Stop the run. The loop still adds 4 to `PC` first, so the dump ends one
    /// word past the `hlt`.
    Halt,
}

/// One cache line. `inst` is the packed scalar dispatch form, so a hit copies
/// it with a single register load.
struct ICacheEntry {
    addr: u64,
    inst: PackedInstruction,
}

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct Cpu<'a> {
    gprs: GPRegister,                  // r0 to r31
    fprs: FPRegister,                  // f0 to f31
    icache: [ICacheEntry; ICACHE_LEN], // direct-mapped decoded-instruction cache
    memory: &'a mut Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,                // Program Counter: address of the instruction being executed
    lr: u64,                // Link register: 0 when empty, jlw/jlr write PC+4, rtl erases it
    cycles: u64,            // Instructions retired by the last run(), for the dump
}

impl<'a> Cpu<'a> {
    pub fn new(memory: &'a mut Memory) -> Self {
        Cpu {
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

    /// A register reinterpreted as signed. Only the instructions the ISA calls
    /// signed (`jgz`, `jlz`, `shrs`, `divs`, and the operand of `divi`) route
    /// through this; every other path treats the same bits as `u64`.
    #[inline]
    fn register_i64(&self, index: RegId) -> i64 {
        self.gprs[index] as i64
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
        let base = self.gprs[reg];
        let updated = base.wrapping_add_signed(imm as i64);
        self.gprs[reg] = if wb { updated } else { base };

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
    fn f64_to_canon_bits(val: f64) -> f64 {
        if val.is_nan() {
            f64::from_bits(0x7FF8_0000_0000_0000) // Canonical quiet NaN
        } else {
            val
        }
    }

    /// Executes the instruction at `PC` and reports what the loop should do
    /// next. `PC` itself is not touched here: the caller decides, from the
    /// returned `NextStep`, whether to advance it or load a branch target.
    ///
    /// `run` stops on `NextStep::Halt`, so it never calls `step` again after
    /// `hlt`; any other driver owns the same rule.
    fn step(&mut self) -> Result<NextStep, Trap> {
        let idx = ((self.pc >> 2) as usize) & ICACHE_LEN - 1;
        let inst = if self.icache[idx].addr == self.pc {
            self.icache[idx].inst
        } else {
            let decoded = PackedInstruction::from(Instruction::decode(self.fetch_word()?)?);
            self.icache[idx] = ICacheEntry {
                addr: self.pc,
                inst: decoded,
            };
            decoded
        };

        match inst.op() {
            // --- Immediate ALU: rd, imm19 ---
            // ldi rd, #imm                     rd = sign-extended immediate
            op::ldi => {
                self.gprs[inst.rd()] = inst.imm() as u64;
                Ok(NextStep::Continue)
            }
            // addi rd, #imm                    rd wrapping_add imm
            op::addi => {
                self.gprs[inst.rd()] = self.gprs[inst.rd()].wrapping_add(inst.imm() as u64);
                Ok(NextStep::Continue)
            }
            // subi rd, #imm                    rd wrapping_sub imm
            op::subi => {
                self.gprs[inst.rd()] = self.gprs[inst.rd()].wrapping_sub(inst.imm() as u64);
                Ok(NextStep::Continue)
            }
            // muli rd, #imm                    rd wrapping_mul imm
            op::muli => {
                self.gprs[inst.rd()] = self.gprs[inst.rd()].wrapping_mul(inst.imm() as u64);
                Ok(NextStep::Continue)
            }
            // divi rd, #imm                    signed; 0 divisor -> 0
            op::divi => {
                if inst.imm() == 0 {
                    self.gprs[inst.rd()] = 0 // AArch64 style zero on div by zero
                } else {
                    self.gprs[inst.rd()] =
                        self.register_i64(inst.rd()).wrapping_div(inst.imm() as i64) as u64;
                }
                Ok(NextStep::Continue)
            }
            // shli rd, #imm                    rd <<= imm
            op::shli => {
                let shift = u32::try_from(inst.imm()).map_err(|_| Trap::IllegalOperand)?;
                self.gprs[inst.rd()] = self.gprs[inst.rd()]
                    .checked_shl(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            // shri rd, #imm                    rd >>= imm, logical
            op::shri => {
                let shift = u32::try_from(inst.imm()).map_err(|_| Trap::IllegalOperand)?;
                self.gprs[inst.rd()] = self.gprs[inst.rd()]
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            // shrsi rd, #imm                   rd >>= imm, arithmetic
            op::shrsi => {
                let shift = u32::try_from(inst.imm()).map_err(|_| Trap::IllegalOperand)?;
                self.gprs[inst.rd()] = (self.gprs[inst.rd()] as i64)
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)? as u64;
                Ok(NextStep::Continue)
            }

            // andi rd, #imm                    rd &= sign-extended immediate
            op::andi => {
                self.gprs[inst.rd()] &= inst.imm() as u64;
                Ok(NextStep::Continue)
            }
            // ori rd, #imm                     rd |= sign-extended immediate
            op::ori => {
                self.gprs[inst.rd()] |= inst.imm() as u64;
                Ok(NextStep::Continue)
            }
            // xori rd, #imm                    rd ^= sign-extended immediate
            op::xori => {
                self.gprs[inst.rd()] ^= inst.imm() as u64;
                Ok(NextStep::Continue)
            }
            // sxtw rd                          rd = sign-extend low 32 bits
            op::sxtw => {
                self.gprs[inst.rd()] = i64::from(self.gprs[inst.rd()] as u32 as i32) as u64;
                Ok(NextStep::Continue)
            }
            // uxtw rd                          rd = zero-extend low 32 bits
            op::uxtw => {
                self.gprs[inst.rd()] = u64::from(self.gprs[inst.rd()] as u32);
                Ok(NextStep::Continue)
            }

            // --- Conditional jumps: rs, imm19 word offset ---
            // jez rs, target                   if rs == 0
            op::jez => self.jump_relative_if(self.gprs[inst.rd()] == 0, inst.imm()),
            // jnz rs, target                   if rs != 0
            op::jnz => self.jump_relative_if(self.gprs[inst.rd()] != 0, inst.imm()),
            // jgz rs, target                   if rs > 0, signed
            op::jgz => self.jump_relative_if(self.register_i64(inst.rd()) > 0, inst.imm()),
            // jlz rs, target                   if rs < 0, signed
            op::jlz => self.jump_relative_if(self.register_i64(inst.rd()) < 0, inst.imm()),

            // --- Unconditional jumps: imm24 word offset ---
            // jmp target                       imm24 word offset
            op::jmp => self.jump_relative_if(true, inst.imm()),
            // jlw target                       LR = PC + 4, then jump
            op::jlw => {
                self.lr = self.pc + 4; // Next instruction address before the jump
                self.jump_relative_if(true, inst.imm())
            }

            // --- Memory: rd/src, rs, pre, wb, imm12 ---
            // rmb  rd, [rs, ...]               byte, zero-extended
            op::rmb => read_mem!(self, inst, read_byte, u64::from),
            // rmbs rd, [rs, ...]               byte, sign-extended
            op::rmbs => read_mem!(self, inst, read_byte, |d| i64::from(d as i8) as u64),
            // rmh  rd, [rs, ...]               half, zero-extended
            op::rmh => read_mem!(self, inst, read_half, u64::from),
            // rmhs rd, [rs, ...]               half, sign-extended
            op::rmhs => read_mem!(self, inst, read_half, |d| i64::from(d as i16) as u64),
            // rmw  rd, [rs, ...]               word, zero-extended
            op::rmw => read_mem!(self, inst, read_word, u64::from),
            // rmws rd, [rs, ...]               word, sign-extended
            op::rmws => read_mem!(self, inst, read_word, |d| i64::from(d as i32) as u64),
            // rmd  rd, [rs, ...]               double
            op::rmd => read_mem!(self, inst, read_double, u64::from),
            // wmb  [rs, ...], src              low 8 bits
            op::wmb => write_mem!(self, inst, write_byte, u8),
            // wmh  [rs, ...], src              low 16 bits
            op::wmh => write_mem!(self, inst, write_half, u16),
            // wmw  [rs, ...], src              low 32 bits
            op::wmw => write_mem!(self, inst, write_word, u32),
            // wmd  [rs, ...], src              double
            op::wmd => write_mem!(self, inst, write_double, u64),

            // --- Memory float ops
            op::rmf => {
                let addr = self.indexed_addr(inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
                let data = self.memory.read_double(addr)?;
                self.fprs[inst.rd()] = f64::from_bits(data);
                Ok(NextStep::Continue)
            }
            op::wmf => {
                let addr = self.indexed_addr(inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
                let data = self.fprs[inst.rd()].to_bits();
                self.memory.write_double(addr, data)?;

                // Only invalidate if the write landed in executable RAM (0x01...)
                if (addr >> 56) == 0x01 {
                    self.invalidate_icache_range(addr, 8);
                }

                Ok(NextStep::Continue)
            }

            // --- Register jumps: rs ---
            // jtr rs                           jump to byte address in rs
            op::jtr => {
                let target = self.gprs[inst.rd()];
                Ok(NextStep::Jump(target))
            }
            // jlr rs                           LR = PC + 4, jump to rs
            op::jlr => {
                let target = self.gprs[inst.rd()];
                self.lr = self.pc + 4; // Next instruction address before the jump
                Ok(NextStep::Jump(target))
            }

            // --- Register ALU: rd, rs; the two-result ops add rs2 ---
            // mov rd, rs
            op::mov => {
                self.gprs[inst.rd()] = self.gprs[inst.rs()];
                Ok(NextStep::Continue)
            }
            // and rd, rs
            op::and => {
                self.gprs[inst.rd()] &= self.gprs[inst.rs()];
                Ok(NextStep::Continue)
            }
            // or  rd, rs
            op::or => {
                self.gprs[inst.rd()] |= self.gprs[inst.rs()];
                Ok(NextStep::Continue)
            }
            // xor rd, rs
            op::xor => {
                self.gprs[inst.rd()] ^= self.gprs[inst.rs()];
                Ok(NextStep::Continue)
            }
            // shl rd, rs                       rs is the count, 0..=63
            op::shl => {
                let shift =
                    u32::try_from(self.gprs[inst.rs()]).map_err(|_| Trap::IllegalOperand)?;
                self.gprs[inst.rd()] = self.gprs[inst.rd()]
                    .checked_shl(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            // shr rd, rs                       logical
            op::shr => {
                let shift =
                    u32::try_from(self.gprs[inst.rs()]).map_err(|_| Trap::IllegalOperand)?;
                self.gprs[inst.rd()] = self.gprs[inst.rd()]
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)?;
                Ok(NextStep::Continue)
            }
            // shrs rd, rs                      arithmetic
            op::shrs => {
                let shift =
                    u32::try_from(self.gprs[inst.rs()]).map_err(|_| Trap::IllegalOperand)?;
                self.gprs[inst.rd()] = (self.gprs[inst.rd()] as i64)
                    .checked_shr(shift)
                    .ok_or(Trap::IllegalOperand)? as u64;
                Ok(NextStep::Continue)
            }
            // add rd, rs
            op::add => {
                self.gprs[inst.rd()] = self.gprs[inst.rd()].wrapping_add(self.gprs[inst.rs()]);
                Ok(NextStep::Continue)
            }
            // sub rd, rs
            op::sub => {
                self.gprs[inst.rd()] = self.gprs[inst.rd()].wrapping_sub(self.gprs[inst.rs()]);
                Ok(NextStep::Continue)
            }
            // The four two-result ops: Rs1 is only ever read, Rs2 only ever
            // written. The operand is hoisted into a local before anything is
            // stored, which is what makes `rs1 == rs2` legal and well defined.
            // mul rd, rs1, rs2                 rd = low half, rs2 = high half
            op::mul => {
                let rs2 = inst.rs2();
                let rhs = self.gprs[inst.rs()] as u128;
                let prod: u128 = (self.gprs[inst.rd()] as u128) * rhs;
                self.gprs[inst.rd()] = prod as u64;
                self.gprs[rs2] = (prod >> 64) as u64;
                Ok(NextStep::Continue)
            }
            // muls rd, rs1, rs2                signed, two results
            op::muls => {
                let rs2 = inst.rs2();
                let lhs = (self.gprs[inst.rd()] as i64) as i128;
                let rhs = (self.gprs[inst.rs()] as i64) as i128;
                let bits = (lhs * rhs) as u128;
                self.gprs[inst.rd()] = bits as u64;
                self.gprs[rs2] = (bits >> 64) as u64;
                Ok(NextStep::Continue)
            }
            // div rd, rs1, rs2                 rd = quotient, rs2 = remainder
            op::div => {
                let rs2 = inst.rs2();
                let divisor = self.gprs[inst.rs()];
                if divisor == 0 {
                    self.gprs[inst.rd()] = 0;
                    self.gprs[rs2] = 0;
                } else {
                    let dividend = self.gprs[inst.rd()];
                    self.gprs[inst.rd()] = dividend / divisor;
                    self.gprs[rs2] = dividend % divisor;
                }
                Ok(NextStep::Continue)
            }
            // divs rd, rs1, rs2                signed, two results
            op::divs => {
                let rs2 = inst.rs2();
                let divisor = self.gprs[inst.rs()] as i64;
                if divisor == 0 {
                    self.gprs[inst.rd()] = 0;
                    self.gprs[rs2] = 0;
                } else {
                    let dividend = self.gprs[inst.rd()] as i64;
                    self.gprs[inst.rd()] = dividend.wrapping_div(divisor) as u64;
                    self.gprs[rs2] = dividend.wrapping_rem(divisor) as u64;
                }
                Ok(NextStep::Continue)
            }

            // --- Float: rd, rs (the compares take rs2) ---
            // fcld  rd, rs                     int -> float bits
            op::fcld => {
                let float_val = self.gprs[inst.rs()] as f64;
                self.fprs[inst.rd()] = float_val;
                Ok(NextStep::Continue)
            }
            // fclsd rd, rs                     signed int -> float bits
            op::fclsd => {
                let int_val = self.gprs[inst.rs()] as i64;
                let float_val = int_val as f64;
                self.fprs[inst.rd()] = Self::f64_to_canon_bits(float_val);
                Ok(NextStep::Continue)
            }
            // fcdl  rd, rs                     float bits -> int
            op::fcdl => {
                let float_val = self.fprs[inst.rs()];
                self.gprs[inst.rd()] = float_val as u64;
                Ok(NextStep::Continue)
            }
            // fcdls rd, rs                     float bits -> signed int
            op::fcdls => {
                let float_val = self.fprs[inst.rs()];
                self.gprs[inst.rd()] = (float_val as i64) as u64;
                Ok(NextStep::Continue)
            }
            // feq rd, rs1, rs2
            op::feq => {
                let lhs = self.fprs[inst.rs()];
                let rhs = self.fprs[inst.rs2()];
                self.gprs[inst.rd()] = u64::from(lhs == rhs);
                Ok(NextStep::Continue)
            }
            // flt rd, rs1, rs2
            op::flt => {
                let lhs = self.fprs[inst.rs()];
                let rhs = self.fprs[inst.rs2()];
                self.gprs[inst.rd()] = u64::from(lhs < rhs);
                Ok(NextStep::Continue)
            }
            // fle rd, rs1, rs2
            op::fle => {
                let lhs = self.fprs[inst.rs()];
                let rhs = self.fprs[inst.rs2()];
                self.gprs[inst.rd()] = u64::from(lhs <= rhs);
                Ok(NextStep::Continue)
            }
            // fadd rd, rs
            op::fadd => {
                let lhs = self.fprs[inst.rd()];
                let rhs = self.fprs[inst.rs()];
                let res = lhs + rhs;
                self.fprs[inst.rd()] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            // fsub rd, rs
            op::fsub => {
                let lhs = self.fprs[inst.rd()];
                let rhs = self.fprs[inst.rs()];
                let res = lhs - rhs;
                self.fprs[inst.rd()] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            // fmul rd, rs
            op::fmul => {
                let lhs = self.fprs[inst.rd()];
                let rhs = self.fprs[inst.rs()];
                let res = lhs * rhs;
                self.fprs[inst.rd()] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            // fdiv rd, rs
            op::fdiv => {
                let lhs = self.fprs[inst.rd()];
                let rhs = self.fprs[inst.rs()];
                let res = lhs / rhs;
                self.fprs[inst.rd()] = Self::f64_to_canon_bits(res);
                Ok(NextStep::Continue)
            }
            op::fmov => {
                self.fprs[inst.rd()] = self.fprs[inst.rs()];
                Ok(NextStep::Continue)
            }
            // fmbrf fd, rs                     GP register -> f-bank, bits only
            op::fmbrf => {
                self.fprs[inst.rd()] = f64::from_bits(self.gprs[inst.rs()]);
                Ok(NextStep::Continue)
            }
            // fmbfr rd, fs                     f-bank -> GP register, bits only
            op::fmbfr => {
                self.gprs[inst.rd()] = self.fprs[inst.rs()].to_bits();
                Ok(NextStep::Continue)
            }

            // --- comparisons
            // cmp rd, rs1, rs2
            op::cmp => {
                let a = self.gprs[inst.rs()];
                let b = self.gprs[inst.rs2()];
                self.gprs[inst.rd()] = match a.cmp(&b) {
                    Ordering::Less => u64::MAX,
                    Ordering::Equal => 0,
                    Ordering::Greater => 1,
                };
                Ok(NextStep::Continue)
            }
            // cmps rd, rs1, rs2
            op::cmps => {
                let a = self.register_i64(inst.rs());
                let b = self.register_i64(inst.rs2());
                self.gprs[inst.rd()] = match a.cmp(&b) {
                    Ordering::Less => u64::MAX,
                    Ordering::Equal => 0,
                    Ordering::Greater => 1,
                };
                Ok(NextStep::Continue)
            }
            // fcmp rd, rs1, rs2
            op::fcmp => {
                let a = self.fprs[inst.rs()];
                let b = self.fprs[inst.rs2()];
                let ord = if a == b {
                    Ordering::Equal
                } else {
                    a.total_cmp(&b)
                };
                self.gprs[inst.rd()] = match ord {
                    Ordering::Less => u64::MAX,
                    Ordering::Equal => 0,
                    Ordering::Greater => 1,
                };
                Ok(NextStep::Continue)
            }

            // --- LR ops ---
            // llr rs                           LR = rs
            op::llr => {
                self.lr = self.gprs[inst.rd()];
                Ok(NextStep::Continue)
            }
            // slr rd                           rd = LR
            op::slr => {
                self.gprs[inst.rd()] = self.lr;
                Ok(NextStep::Continue)
            }
            // rlr rd, [rs, ...]                LR = mem double
            op::rlr => {
                let addr = self.indexed_addr(inst.rd(), inst.pre(), inst.wb(), inst.imm())?;
                self.lr = self.memory.read_double(addr)?;
                Ok(NextStep::Continue)
            }
            // wlr [rs, ...], LR                mem double = LR
            op::wlr => {
                let addr = self.indexed_addr(inst.rd(), inst.pre(), inst.wb(), inst.imm())?;
                self.memory.write_double(addr, self.lr)?;

                if (addr >> 56) == 0x01 {
                    self.invalidate_icache_range(addr, 8);
                }

                Ok(NextStep::Continue)
            }

            // --- Single register ---
            // zero rd
            op::zero => {
                self.gprs[inst.rd()] = 0;
                Ok(NextStep::Continue)
            }
            // not rd
            op::not => {
                self.gprs[inst.rd()] = !self.gprs[inst.rd()];
                Ok(NextStep::Continue)
            }
            // lpc rd, #imm                     rd = PC + imm, wrapping
            op::lpc => {
                self.gprs[inst.rd()] = self.pc.wrapping_add_signed(inst.imm() as i64);
                Ok(NextStep::Continue)
            }

            // --- Zero-operand ---
            // rtl                              jump to LR and clear it
            op::rtl => {
                if self.lr > 0 {
                    let target = self.lr;
                    self.lr = 0;
                    Ok(NextStep::Jump(target))
                } else {
                    Err(Trap::JumpLinkEmpty)
                }
            }
            // nop
            op::nop => Ok(NextStep::Continue),
            // hlt
            op::hlt => Ok(NextStep::Halt),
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
        self.cycles = 0;

        loop {
            if self.cycles >= max_cycle {
                return Err(VmError::MaxAllowedCycleExceeded(self.cycles));
            }

            match self.step() {
                Ok(next) => {
                    // Counted here, not before `step`, so a faulting instruction
                    // retires nothing; `hlt` is counted, then advances and stops.
                    self.cycles += 1;
                    match next {
                        NextStep::Continue => {
                            self.pc += 4; // fall through to the next word
                        }
                        NextStep::Jump(addr) => {
                            self.pc = addr; // absolute byte address, already scaled
                        }
                        NextStep::Halt => {
                            self.pc += 4; // the dump ends one word past the halt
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

impl<'a> fmt::Display for Cpu<'a> {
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

        let mut memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
        let mut cpu = Cpu::new(&mut memory);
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
