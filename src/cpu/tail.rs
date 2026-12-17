// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! Tail-call threaded interpreter over the same `CpuState` and `op::*` bodies
//! as `dispatch`.
//!
//! Shape of one instruction, in place of `dispatch`'s loop:
//!
//!   * a handler is `fn(&mut TailCpu, PackedInstruction)`; it calls the shared
//!     `op::*` body, then `finish(next)` to commit `PC`/`cycles`, then
//!     tail-calls `dispatch`;
//!   * `dispatch` checks the cycle budget, probes the icache, and tail-calls
//!     the handler for the fetched opcode. `HANDLERS` maps opcode to handler;
//!     an unassigned opcode lands on `h_illegal`;
//!   * control stops by returning: `h_hlt` and the trap paths set `stop` and
//!     return `()`, which with every call in tail position returns straight to
//!     `run` without unwinding a chain.
//!
//! The 64 effect-only opcodes share their bodies with `dispatch` through the
//! `op::*` functions; the 10 control-flow opcodes (`jez`..`rtl`, `hlt`) are
//! written per engine because their content *is* the control decision.
//!
//! Rust has no stable `become`, so the tail calls rely on LLVM's sibling-call
//! optimisation. That is not a language guarantee: the generated code must be
//! checked for `jmp *` rather than `call *` at every dispatch site, or the
//! stack grows per guest instruction. `#[inline(always)]` on `dispatch`,
//! `finish`, `retire` and `step_result` is what folds the epilogue into each
//! handler and leaves one indirect jump at the end of it with no stack frame
//! on the hot path.

use std::fmt;

use crate::cpu::op::{self, NextStep};
use crate::cpu::{CpuState, ICACHE_LEN};
use crate::error::{Trap, VmError};
use crate::instruction::PackedInstruction;
use crate::memory::Memory;
use crate::opcode;

pub struct TailCpu {
    state: CpuState,
    max_cycle: u64,
    stop: Stop,
}

/// Why the handler chain returned. Every exit goes through one of these: the
/// chain has no loop to break out of, so "stopped" is state, not a return value
/// the handlers would have to carry (a `Result` in the signature would give
/// every handler a return slot to set, and on this ABI `VmError` is too wide
/// for registers anyway).
enum Stop {
    Running,
    Halted,
    Trap(Trap),
    BudgetExhausted,
}

type Handler = fn(&mut TailCpu, PackedInstruction);

impl TailCpu {
    pub fn new(memory: Memory) -> Self {
        TailCpu {
            state: CpuState::new(memory),
            max_cycle: u64::MAX,
            stop: Stop::Running,
        }
    }

    /// Runs until `hlt` or a fault, executing at most `max_cycle` instructions.
    /// Same contract as `DispatchCpu::run`: `cycles` is re-armed to 0, a
    /// faulting instruction retires nothing, and `hlt` is counted and advances
    /// `PC` by 4 before stopping.
    pub fn run(&mut self, max_cycle: u64) -> Result<(), VmError> {
        self.state.cycles = 0;
        self.max_cycle = max_cycle;
        self.stop = Stop::Running;

        dispatch(self);

        match std::mem::replace(&mut self.stop, Stop::Running) {
            Stop::Halted => Ok(()),
            Stop::Trap(trap) => Err(VmError::UnrecoverableExecutionError(trap)),
            Stop::BudgetExhausted => Err(VmError::MaxAllowedCycleExceeded(self.state.cycles)),
            Stop::Running => unreachable!("handler chain returned without a stop"),
        }
    }

    /// Commits where the instruction says to go next, retires it, and hands
    /// control to the next handler. The `match` is free for the effect ops:
    /// `op::*` returns `Ok(NextStep::Continue)` as a constant, and inlining
    /// folds the arm down to `pc += 4`.
    #[inline(always)]
    fn finish(&mut self, next: NextStep) {
        match next {
            NextStep::Continue => {
                self.state.pc += 4;
                self.retire();
            }
            NextStep::Jump(addr) => {
                self.state.pc = addr;
                self.retire();
            }
            NextStep::Halt => {
                self.state.pc += 4;
                self.state.cycles += 1;
                self.stop = Stop::Halted;
            }
        }
    }

    #[inline(always)]
    fn retire(&mut self) {
        self.state.cycles += 1;
        dispatch(self);
    }

    /// Commit an `op::*`/branch result: finish on success, or record the trap
    /// and return to `run`.
    #[inline(always)]
    fn step_result(&mut self, result: Result<NextStep, Trap>) {
        match result {
            Ok(next) => self.finish(next),
            Err(trap) => self.fail(trap),
        }
    }

    #[inline(always)]
    fn fail(&mut self, trap: Trap) {
        self.stop = Stop::Trap(trap);
    }
}

impl fmt::Display for TailCpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.state, f)
    }
}

/// The single dispatch point each handler tail-calls into. `#[inline(always)]`
/// copies this into every handler, so each opcode has its own indirect jump
/// site instead of one shared by the whole interpreter.
///
/// The icache miss is a *tail call* to `dispatch_miss`, not a `call`: a call on
/// the hot path would force a stack frame (and callee-saved registers) into
/// every handler even though the miss branch is cold, costing a push/pop pair
/// per guest instruction.
#[inline(always)]
fn dispatch(cpu: &mut TailCpu) {
    if cpu.state.cycles >= cpu.max_cycle {
        cpu.stop = Stop::BudgetExhausted;
        return;
    }

    let pc = cpu.state.pc;
    let idx = ((pc >> 2) as usize) & ICACHE_LEN - 1;
    if cpu.state.icache[idx].addr == pc {
        let inst = cpu.state.icache[idx].inst;
        HANDLERS[inst.op() as usize](cpu, inst)
    } else {
        dispatch_miss(cpu)
    }
}

/// Cold half of `dispatch`: decode the missed word, fill the cache entry, and
/// tail into the handler. A decode failure traps without caching the entry.
#[cold]
#[inline(never)]
fn dispatch_miss(cpu: &mut TailCpu) {
    match cpu.state.fetch_decoded() {
        Ok(inst) => HANDLERS[inst.op() as usize](cpu, inst),
        Err(trap) => cpu.fail(trap),
    }
}

/// Wraps a shared effect body: run it, then either commit its `NextStep` or
/// record the trap and return.
macro_rules! effect {
    ($name:ident, $op:path) => {
        fn $name(cpu: &mut TailCpu, inst: PackedInstruction) {
            let result = $op(&mut cpu.state, inst);
            cpu.step_result(result);
        }
    };
}

macro_rules! load {
    ($name:ident, $read:path, $extend:expr) => {
        fn $name(cpu: &mut TailCpu, inst: PackedInstruction) {
            let result = op::read_mem(&mut cpu.state, inst, $read, $extend);
            cpu.step_result(result);
        }
    };
}

macro_rules! store {
    ($name:ident, $write:path, $trunc:expr) => {
        fn $name(cpu: &mut TailCpu, inst: PackedInstruction) {
            let result = op::write_mem(&mut cpu.state, inst, $write, $trunc);
            cpu.step_result(result);
        }
    };
}

// --- Immediate ALU ---
effect!(h_ldi, op::ldi);
effect!(h_addi, op::addi);
effect!(h_subi, op::subi);
effect!(h_muli, op::muli);
effect!(h_divi, op::divi);
effect!(h_shli, op::shli);
effect!(h_shri, op::shri);
effect!(h_shrsi, op::shrsi);
effect!(h_andi, op::andi);
effect!(h_ori, op::ori);
effect!(h_xori, op::xori);
effect!(h_sxtw, op::sxtw);
effect!(h_uxtw, op::uxtw);

// --- Memory ---
load!(h_rmb, Memory::read_byte, u64::from);
load!(h_rmbs, Memory::read_byte, |d| i64::from(d as i8) as u64);
load!(h_rmh, Memory::read_half, u64::from);
load!(h_rmhs, Memory::read_half, |d| i64::from(d as i16) as u64);
load!(h_rmw, Memory::read_word, u64::from);
load!(h_rmws, Memory::read_word, |d| i64::from(d as i32) as u64);
load!(h_rmd, Memory::read_double, u64::from);
store!(h_wmb, Memory::write_byte, |v| v as u8);
store!(h_wmh, Memory::write_half, |v| v as u16);
store!(h_wmw, Memory::write_word, |v| v as u32);
store!(h_wmd, Memory::write_double, std::convert::identity::<u64>);
effect!(h_rmf, op::rmf);
effect!(h_wmf, op::wmf);

// --- Register ALU ---
effect!(h_mov, op::mov);
effect!(h_and, op::and);
effect!(h_or, op::or);
effect!(h_xor, op::xor);
effect!(h_shl, op::shl);
effect!(h_shr, op::shr);
effect!(h_shrs, op::shrs);
effect!(h_add, op::add);
effect!(h_sub, op::sub);

// --- Two-result arithmetic ---
effect!(h_mul, op::mul);
effect!(h_muls, op::muls);
effect!(h_div, op::div);
effect!(h_divs, op::divs);

// --- Floating point ---
effect!(h_fcld, op::fcld);
effect!(h_fclsd, op::fclsd);
effect!(h_fcdl, op::fcdl);
effect!(h_fcdls, op::fcdls);
effect!(h_feq, op::feq);
effect!(h_flt, op::flt);
effect!(h_fle, op::fle);
effect!(h_fadd, op::fadd);
effect!(h_fsub, op::fsub);
effect!(h_fmul, op::fmul);
effect!(h_fdiv, op::fdiv);
effect!(h_fmov, op::fmov);
effect!(h_fmbrf, op::fmbrf);
effect!(h_fmbfr, op::fmbfr);

// --- Comparisons ---
effect!(h_cmp, op::cmp);
effect!(h_cmps, op::cmps);
effect!(h_fcmp, op::fcmp);

// --- LR ops ---
effect!(h_llr, op::llr);
effect!(h_slr, op::slr);
effect!(h_rlr, op::rlr);
effect!(h_wlr, op::wlr);

// --- Single register ---
effect!(h_zero, op::zero);
effect!(h_not, op::not);
effect!(h_lpc, op::lpc);

// --- Zero-operand effects ---
effect!(h_nop, op::nop);

// --- Control flow: per engine, because the control decision is the body ---

fn h_jez(cpu: &mut TailCpu, inst: PackedInstruction) {
    let condition = cpu.state.gprs[inst.rd()] == 0;
    let result = op::jump_relative_if(&cpu.state, condition, inst.imm());
    cpu.step_result(result);
}

fn h_jnz(cpu: &mut TailCpu, inst: PackedInstruction) {
    let condition = cpu.state.gprs[inst.rd()] != 0;
    let result = op::jump_relative_if(&cpu.state, condition, inst.imm());
    cpu.step_result(result);
}

fn h_jgz(cpu: &mut TailCpu, inst: PackedInstruction) {
    let condition = (cpu.state.gprs[inst.rd()] as i64) > 0;
    let result = op::jump_relative_if(&cpu.state, condition, inst.imm());
    cpu.step_result(result);
}

fn h_jlz(cpu: &mut TailCpu, inst: PackedInstruction) {
    let condition = (cpu.state.gprs[inst.rd()] as i64) < 0;
    let result = op::jump_relative_if(&cpu.state, condition, inst.imm());
    cpu.step_result(result);
}

fn h_jmp(cpu: &mut TailCpu, inst: PackedInstruction) {
    let result = op::jump_relative_if(&cpu.state, true, inst.imm());
    cpu.step_result(result);
}

/// jlw: LR = PC + 4, then jump. LR is written before the offset is resolved,
/// so an overflowing offset traps with LR already set, as in `dispatch`.
fn h_jlw(cpu: &mut TailCpu, inst: PackedInstruction) {
    cpu.state.lr = cpu.state.pc + 4;
    let result = op::jump_relative_if(&cpu.state, true, inst.imm());
    cpu.step_result(result);
}

fn h_jtr(cpu: &mut TailCpu, inst: PackedInstruction) {
    let target = cpu.state.gprs[inst.rd()];
    cpu.finish(NextStep::Jump(target));
}

fn h_jlr(cpu: &mut TailCpu, inst: PackedInstruction) {
    let target = cpu.state.gprs[inst.rd()];
    cpu.state.lr = cpu.state.pc + 4;
    cpu.finish(NextStep::Jump(target));
}

/// rtl: jump to LR and clear it; an empty LR traps `JumpLinkEmpty`.
fn h_rtl(cpu: &mut TailCpu, _inst: PackedInstruction) {
    if cpu.state.lr > 0 {
        let target = cpu.state.lr;
        cpu.state.lr = 0;
        cpu.finish(NextStep::Jump(target));
    } else {
        cpu.fail(Trap::JumpLinkEmpty);
    }
}

/// hlt: retire it, advance past it, and stop.
fn h_hlt(cpu: &mut TailCpu, _inst: PackedInstruction) {
    cpu.state.pc += 4;
    cpu.state.cycles += 1;
    cpu.stop = Stop::Halted;
}

/// Opcodes with no assignment in the ISA (and the `0x00` zero word).
fn h_illegal(cpu: &mut TailCpu, _inst: PackedInstruction) {
    cpu.fail(Trap::IllegalInstruction);
}

const HANDLERS: [Handler; 256] = {
    let mut table: [Handler; 256] = [h_illegal; 256];
    table[opcode::ldi as usize] = h_ldi;
    table[opcode::addi as usize] = h_addi;
    table[opcode::subi as usize] = h_subi;
    table[opcode::muli as usize] = h_muli;
    table[opcode::divi as usize] = h_divi;
    table[opcode::shli as usize] = h_shli;
    table[opcode::shri as usize] = h_shri;
    table[opcode::shrsi as usize] = h_shrsi;
    table[opcode::andi as usize] = h_andi;
    table[opcode::ori as usize] = h_ori;
    table[opcode::xori as usize] = h_xori;
    table[opcode::sxtw as usize] = h_sxtw;
    table[opcode::uxtw as usize] = h_uxtw;

    table[opcode::jez as usize] = h_jez;
    table[opcode::jnz as usize] = h_jnz;
    table[opcode::jgz as usize] = h_jgz;
    table[opcode::jlz as usize] = h_jlz;
    table[opcode::jmp as usize] = h_jmp;
    table[opcode::jlw as usize] = h_jlw;

    table[opcode::rmb as usize] = h_rmb;
    table[opcode::rmbs as usize] = h_rmbs;
    table[opcode::rmh as usize] = h_rmh;
    table[opcode::rmhs as usize] = h_rmhs;
    table[opcode::rmw as usize] = h_rmw;
    table[opcode::rmws as usize] = h_rmws;
    table[opcode::rmd as usize] = h_rmd;
    table[opcode::wmb as usize] = h_wmb;
    table[opcode::wmh as usize] = h_wmh;
    table[opcode::wmw as usize] = h_wmw;
    table[opcode::wmd as usize] = h_wmd;
    table[opcode::rmf as usize] = h_rmf;
    table[opcode::wmf as usize] = h_wmf;

    table[opcode::jtr as usize] = h_jtr;
    table[opcode::jlr as usize] = h_jlr;

    table[opcode::mov as usize] = h_mov;
    table[opcode::and as usize] = h_and;
    table[opcode::or as usize] = h_or;
    table[opcode::xor as usize] = h_xor;
    table[opcode::shl as usize] = h_shl;
    table[opcode::shr as usize] = h_shr;
    table[opcode::shrs as usize] = h_shrs;
    table[opcode::add as usize] = h_add;
    table[opcode::sub as usize] = h_sub;

    table[opcode::mul as usize] = h_mul;
    table[opcode::muls as usize] = h_muls;
    table[opcode::div as usize] = h_div;
    table[opcode::divs as usize] = h_divs;

    table[opcode::fcld as usize] = h_fcld;
    table[opcode::fclsd as usize] = h_fclsd;
    table[opcode::fcdl as usize] = h_fcdl;
    table[opcode::fcdls as usize] = h_fcdls;
    table[opcode::feq as usize] = h_feq;
    table[opcode::flt as usize] = h_flt;
    table[opcode::fle as usize] = h_fle;
    table[opcode::fadd as usize] = h_fadd;
    table[opcode::fsub as usize] = h_fsub;
    table[opcode::fmul as usize] = h_fmul;
    table[opcode::fdiv as usize] = h_fdiv;

    table[opcode::cmp as usize] = h_cmp;
    table[opcode::cmps as usize] = h_cmps;
    table[opcode::fcmp as usize] = h_fcmp;

    table[opcode::fmov as usize] = h_fmov;
    table[opcode::fmbrf as usize] = h_fmbrf;
    table[opcode::fmbfr as usize] = h_fmbfr;

    table[opcode::llr as usize] = h_llr;
    table[opcode::slr as usize] = h_slr;
    table[opcode::rlr as usize] = h_rlr;
    table[opcode::wlr as usize] = h_wlr;

    table[opcode::zero as usize] = h_zero;
    table[opcode::not as usize] = h_not;
    table[opcode::lpc as usize] = h_lpc;

    table[opcode::rtl as usize] = h_rtl;
    table[opcode::nop as usize] = h_nop;
    table[opcode::hlt as usize] = h_hlt;

    table
};

#[cfg(test)]
mod tests {
    use super::*;

    const THREE_INSTRUCTIONS: &str = r#"
#include "artisa.ruleset.asm"

start:
    ldi r1, #1
    addi r1, #2
    hlt
"#;

    fn run_source(source: &str, max_cycle: u64) -> (Result<(), VmError>, u64, String) {
        let path = std::env::temp_dir().join(format!(
            "artvm_tail_{}_{}.asm",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        std::fs::write(&path, source).unwrap();
        let rom = crate::assemble::assemble(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        let memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
        let mut cpu = TailCpu::new(memory);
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

    /// Parity against the dispatch engine on the validation program: same
    /// outcome, same register dump, same retired count. That program exercises
    /// every instruction class and the traps it declares.
    #[test]
    fn matches_dispatch_on_validation_example() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples/validation.asm");
        let rom = crate::assemble::assemble(&path).unwrap();

        let budget = 1_000_000_000;
        let dispatch_memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
        let mut dispatch = crate::cpu::dispatch::DispatchCpu::new(dispatch_memory);
        let dispatch_result = dispatch.run(budget);

        let tail_memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
        let mut tail = TailCpu::new(tail_memory);
        let tail_result = tail.run(budget);

        assert_eq!(
            format!("{dispatch_result:?}"),
            format!("{tail_result:?}"),
            "result differs"
        );
        assert_eq!(dispatch.to_string(), tail.to_string(), "dump differs");
    }

    /// A trap path parity check: `rtl` with an empty link, and a store to ROM.
    #[test]
    fn matches_dispatch_on_fault_paths() {
        let cases = [
            r#"
#include "artisa.ruleset.asm"
start:
    rtl
"#,
            r#"
#include "artisa.ruleset.asm"
start:
    ldi r1, #8
    ldi r2, #1
    wmb r2, [r1, #0]
    hlt
"#,
            r#"
#include "artisa.ruleset.asm"
start:
    ldi r1, #65
    jtr r1
"#,
        ];

        for source in cases {
            let path = std::env::temp_dir().join(format!(
                "artvm_tail_parity_{}_{}.asm",
                std::process::id(),
                std::thread::current().name().unwrap_or("test")
            ));
            std::fs::write(&path, source).unwrap();
            let rom = crate::assemble::assemble(&path).unwrap();
            std::fs::remove_file(&path).unwrap();

            let budget = 64;
            let dispatch_memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
            let mut dispatch = crate::cpu::dispatch::DispatchCpu::new(dispatch_memory);
            let dispatch_result = dispatch.run(budget);

            let tail_memory = Memory::new(&rom, 4096, Vec::new(), 1234).unwrap();
            let mut tail = TailCpu::new(tail_memory);
            let tail_result = tail.run(budget);

            assert_eq!(
                format!("{dispatch_result:?}"),
                format!("{tail_result:?}"),
                "result differs for:\n{source}"
            );
            assert_eq!(
                dispatch.to_string(),
                tail.to_string(),
                "dump differs for:\n{source}"
            );
        }
    }
}
