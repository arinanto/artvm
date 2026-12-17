// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! The opcode table: the only place an opcode number is written in Rust.
//!
//! Four sites used to carry a literal: `Instruction::decode` (number ->
//! variant), `PackedInstruction::from` (number -> word), `Cpu::step` (number ->
//! behaviour) and the ruleset. All three Rust sites now name a constant from
//! here, so an instruction's number is written once in this crate and the
//! remaining copy is the one in `asm/artisa.ruleset.asm`, which a test compares
//! against this file by mnemonic.
//!
//! The names are the mnemonics, lower case, on purpose: they are the spelling
//! in the ruleset and in the assembly, so `opcode::cmps` and the `cmps` rule
//! are the same string and the two tables can be read against each other
//! without translating `CMPS` back to `cmps` in your head. The cost is that a
//! constant reads like a function at a distance -- `opcode::cmp(...)` is the
//! mistake to make -- but it is a value, and every use is either a `match`
//! pattern or an argument, which makes it plain at the point of reading.
//!
//! `#![allow(non_upper_case_globals)]` below is what buys that. rustc wants
//! `SCREAMING_SNAKE_CASE` for every `const`, which would reintroduce exactly
//! the second spelling this file exists to remove. The opt-out is scoped to
//! this module, not to the crate, and it is the only lint silenced here.
//!
//! Consts and not a `#[repr(u8)] enum`: a const path is allowed as a `match`
//! pattern, an enum variant is not. `decode` matches the raw `u8` out of the
//! word and `step` matches `inst.op()`, which is also a `u8`; with an enum both
//! would need a cast or a `try_from` first, and the hot one would have to go
//! back to `u8` for its jump table anyway.
//!
//! Unassigned opcodes are absent on purpose: no constant, no rule in the
//! ruleset, no arm in `decode`, so a word there traps `IllegalInstruction`
//! instead of decoding to something the ISA does not have. `0x00` is the
//! deliberate case -- a zero word is a bug, not a `nop`.

#![allow(non_upper_case_globals)]

// --- Immediate ALU: op | rd | imm19, signed ---
pub(crate) const ldi: u8 = 0x01;
pub(crate) const addi: u8 = 0x02;
pub(crate) const subi: u8 = 0x03;
pub(crate) const muli: u8 = 0x04;
pub(crate) const divi: u8 = 0x05;
pub(crate) const shli: u8 = 0x06;
pub(crate) const shri: u8 = 0x07;
pub(crate) const shrsi: u8 = 0x08;
pub(crate) const andi: u8 = 0x09;
pub(crate) const ori: u8 = 0x0A;
pub(crate) const xori: u8 = 0x0B;

// --- Sign/zero extend: op | rd | 0:19 ---
pub(crate) const sxtw: u8 = 0x0C;
pub(crate) const uxtw: u8 = 0x0D;

// --- Conditional jumps: op | rs | offset19, signed, in words ---
pub(crate) const jez: u8 = 0x20;
pub(crate) const jnz: u8 = 0x21;
pub(crate) const jgz: u8 = 0x22;
pub(crate) const jlz: u8 = 0x23;

// --- Unconditional jumps: op | offset24, signed, in words ---
pub(crate) const jmp: u8 = 0x24;
pub(crate) const jlw: u8 = 0x25;

// --- Memory loads: op | rd | rs | pre | wb | imm12, signed, in bytes ---
pub(crate) const rmb: u8 = 0x30;
pub(crate) const rmbs: u8 = 0x31;
pub(crate) const rmh: u8 = 0x32;
pub(crate) const rmhs: u8 = 0x33;
pub(crate) const rmw: u8 = 0x34;
pub(crate) const rmws: u8 = 0x35;
pub(crate) const rmd: u8 = 0x36;

// --- Memory stores: same operand, source first ---
pub(crate) const wmb: u8 = 0x37;
pub(crate) const wmh: u8 = 0x38;
pub(crate) const wmw: u8 = 0x39;
pub(crate) const wmd: u8 = 0x3A;

// --- Floating point memory
pub(crate) const rmf: u8 = 0x3B;
pub(crate) const wmf: u8 = 0x3C;

// --- Register jumps: op | rs ---
pub(crate) const jtr: u8 = 0x40;
pub(crate) const jlr: u8 = 0x41;

// --- Register ALU: op | rd | rs (rd is also the left operand) ---
pub(crate) const mov: u8 = 0x51;
pub(crate) const and: u8 = 0x52;
pub(crate) const or: u8 = 0x53;
pub(crate) const xor: u8 = 0x54;
pub(crate) const shl: u8 = 0x55;
pub(crate) const shr: u8 = 0x56;
pub(crate) const shrs: u8 = 0x57;
pub(crate) const add: u8 = 0x58;
pub(crate) const sub: u8 = 0x59;

// --- Two-result arithmetic: op | rd | rs1 | rs2 ---
pub(crate) const mul: u8 = 0x5A;
pub(crate) const muls: u8 = 0x5B;
pub(crate) const div: u8 = 0x5C;
pub(crate) const divs: u8 = 0x5D;

// --- Floating point: one source, or two for the compares ---
pub(crate) const fcld: u8 = 0x5E;
pub(crate) const fclsd: u8 = 0x5F;
pub(crate) const fcdl: u8 = 0x60;
pub(crate) const fcdls: u8 = 0x61;
pub(crate) const feq: u8 = 0x62;
pub(crate) const flt: u8 = 0x63;
pub(crate) const fle: u8 = 0x64;
pub(crate) const fadd: u8 = 0x65;
pub(crate) const fsub: u8 = 0x66;
pub(crate) const fmul: u8 = 0x67;
pub(crate) const fdiv: u8 = 0x68;

// --- Compare: op | rd | rs1 | rs2, result is -1, 0 or 1 ---
pub(crate) const cmp: u8 = 0x69;
pub(crate) const cmps: u8 = 0x6A;
pub(crate) const fcmp: u8 = 0x6B;

// --- Floating-point register moves: copy inside the bank, bits across it ---
pub(crate) const fmov: u8 = 0x6C;
pub(crate) const fmbrf: u8 = 0x6D;
pub(crate) const fmbfr: u8 = 0x6E;

// --- Link register: op | rs/rd | 0:19, or the 17-bit memory operand ---
pub(crate) const llr: u8 = 0xE0;
pub(crate) const slr: u8 = 0xE1;
pub(crate) const rlr: u8 = 0xE2;
pub(crate) const wlr: u8 = 0xE3;

// --- Single register: op | rd ---
pub(crate) const zero: u8 = 0xF0;
pub(crate) const not: u8 = 0xF1;
pub(crate) const lpc: u8 = 0xF2;

// --- No operand fields: the word is the opcode alone ---
pub(crate) const rtl: u8 = 0xF3;
pub(crate) const nop: u8 = 0xFE;
pub(crate) const hlt: u8 = 0xFF;
