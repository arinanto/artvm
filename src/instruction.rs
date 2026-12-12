// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! --- Arinanto Toy ISA (ArtISA) v2 ---
//! Inspired by TIS-100 and RISC
//!
//! 32 general-purpose 64-bit registers r0..r31 and nothing else. Every
//! instruction names its destination: there is no accumulator, no implicit
//! operand, and no instruction that reads or writes a register it was not
//! given. No register is hardwired. r31 is ordinary; the VM seeds it with one
//! past the end of RAM, and a stack is a convention built on that by programs,
//! not a mechanism this ISA knows about.
//!
//! This module is the ground truth for the encoding. `asm/artisa.ruleset.asm`
//! is transcribed from it and `Instruction::decode()` is the referee between
//! the two: a mismatch surfaces as `Trap::IllegalInstruction` at run time, never
//! as a wrong answer. `src/cpu.rs` is the ground truth for behaviour -- what a
//! word does rather than how it is spelled.
//!
//! Registers and memory values are 64-bit (i64/u64); memory is byte-addressable.
//! Instructions are 32-bit words: an 8-bit opcode and 24 operand bits, filled as
//! one of
//!
//!     immediate ALU        op:8  rd:5   imm19                      signed
//!     conditional jump     op:8  rs:5   offset19                   signed words
//!     unconditional jump   op:8  offset24                          signed words
//!     register jump        op:8  rs:5   -:19
//!     load                 op:8  rd:5   rs:5  pre:1  wb:1  imm12   signed bytes
//!     store                op:8  src:5  rs:5  pre:1  wb:1  imm12   signed bytes
//!     LR memory op         op:8  rs:5   pre:1  wb:1  imm17         signed bytes
//!     reg-reg              op:8  rd:5   rs:5  -:14
//!     reg-reg-reg          op:8  rd:5   rs1:5 rs2:5  -:9
//!     single register      op:8  rd:5   -:19
//!     zero-operand         op:8
//!
//! `rd` is written and `rs` is only read, unless an instruction says otherwise.
//! rd is bits 23..19, the first operand field of every form that has one; rs is
//! bits 18..14 and rs2 bits 13..9. The ALU forms are two-address: `add rd, rs`
//! is a read-modify-write of rd, and the destination is also the left operand.
//! Naming one register in both a rd and a rs slot is legal and means exactly
//! what it reads as. A store does not write its first field, so the spelling
//! there is `src` -- the value, with the address register inside the brackets.
//!
//! The explicit destination is what cost the fields their width: 24 -> 19 bits
//! of ALU immediate (so `ldi rd, #label` reaches a 256 KiB image, not 8 MiB),
//! and 17 -> 12 bits of memory offset. rlr and wlr write LR and need no
//! destination, so both keep 17 bits. FUTURE.md §3-§4 is the record.
//!
//! Machine state is r0..r31, PC and LR, all u64, plus the memory bus. LR starts
//! at 0 and is the one place a return address can live without memory: jlw and
//! jlr write `PC + 4` into it, rtl reads it and clears it, so a nonzero value
//! means a link is pending. 0 is a sound sentinel because a fetched PC is at
//! least 0, so no real link can be 0.
//!
//! Control flow has three shapes:
//!   * jez..jmp: 19-bit signed WORD offset, relative to the jump itself.
//!   * jmp and jlw: the full 24-bit signed word offset; jlw also links.
//!   * jtr/jlr: an absolute BYTE address taken from a register; jlr links.
//! plus rtl, which is not a jump so much as the return half of the two that
//! link. Nothing here jumps to an address it was not given by a label, an
//! instruction word or a register; no register is consumed by a jump except by
//! being read, which is what lets a call carry an argument through unchanged.
//!
//! LR is one slot and every linking jump overwrites it unconditionally, so a
//! routine that calls anything must move its own incoming link somewhere first.
//! rlr and wlr are that somewhere: they read and write LR as a double at a
//! register, so a frame is `wlr [r31, #-8]!` on entry and `rlr [r31], #8` on the
//! way out. llr and slr move LR through a general register instead, which costs
//! no memory traffic and is enough for nesting that stays shallow.
//!
//! The links are not equally safe, and the difference is what each can detect.
//! rtl traps `JumpLinkEmpty` when LR is 0, so a link that was never armed or was
//! already spent is caught at the return instead of jumped through. jlr has
//! nothing to test: it overwrites LR and jumps to whatever its register held.
//! Nesting depth is the programmer's stack; the ISA checks the slot's emptiness,
//! never its depth.
//!
//! The memory operand is {rd or src, rs, pre, wb, imm12} for loads and stores:
//! rs holds the address, and the 12-bit signed immediate is a byte count applied
//! to that register. Post (pre=0: access at the register, then move it) and pre
//! (pre=1, wb=1: move it, then access where it now points) both commit the move.
//! The third code, pre=1 with wb=0, is offset: the address is rs + imm and rs is
//! left alone. All three have an assembler spelling: `[rN, #imm]` is offset,
//! `[rN, #imm]!` is pre and `[rN], #imm` is post. A pre-decrement store is a
//! push, a post-increment load is a walk, and because the immediate is a byte
//! count on the register rather than a scaled displacement, no field ever needed
//! scaling. Multi-byte accesses must be aligned to their own width -- byte 1,
//! half 2, word 4, double 8 -- or the VM traps `MisalignedAccess`.
//!
//! rlr and wlr take the same flags with a 17-bit byte count and no destination
//! register, because LR is the destination. Everything else about them matches
//! the loads and stores, including the move-before-fault behaviour.
//!
//! The ISA does not say when PC advances or what it holds while an instruction
//! runs; that is the VM's step contract, documented at the top of `src/cpu.rs`.
//! It holds the address of the instruction being executed, which is why a
//! relative jump and `lpc` can both count from it with no bias.
//!
//! Executable memory is almost not a special case: the instruction word is read
//! through the same region-tagged path as any load, so PC may point into RAM, and
//! that path applies the same alignment rule -- a 4-byte access on a multiple of
//! 4 -- so a fetch at an address that is not word-aligned traps `MisalignedAccess`
//! before anything is decoded. What fetch does add is a region gate: a PC at or
//! above `0x0200_0000_0000_0000` -- MMIO, the random source at 0xFF, or an
//! unassigned tag -- traps `NoExecuteAddress` before the read, so only ROM and RAM
//! execute and those regions cannot be run into whatever their bytes decode to.
//! ROM (region 0x00) rejects stores, so a program's own image is immutable; RAM
//! does not, which is the only reason self-modifying code is possible.
//!
//! lpc is the only instruction that reads PC: it yields the address of the lpc
//! itself, which is what makes position-independent code possible and what a
//! hand-built relative offset counts from. It is the only way to learn an
//! address without being handed a label. slr reads LR into a register and llr
//! writes LR from one, both through the register file rather than memory. hlt
//! stops the run; nop is the identity, one word of PC for nothing, which is what
//! makes a patched-out instruction cheap to leave in place.
//!
//! Three instructions here are v2 additions rather than a re-encoding: shli,
//! shri and shrsi (0x06..0x08) take the shift count from the instruction word
//! instead of a register. They are A4 from FUTURE.md §7, landed early, and the
//! count must still be 0..=63 at run time or the VM traps `IllegalOperand`.
use crate::error::Trap;
use crate::register::RegId;

type Imm24 = i32;
type Imm19 = i32;
type Imm17 = i32;
// type Imm14 = i16; // I forgot what this is for
type Imm12 = i16;

type R1 = RegId;
type R1Imm19 = (RegId, Imm19);
// type R1R2Imm14 = (RegId, RegId, Imm14); // I forgot what this is for
type R1PreWbImm17 = (RegId, bool, bool, Imm17);
type R1R2PreWbImm12 = (RegId, RegId, bool, bool, Imm12);

type R1R2 = (RegId, RegId);
type R1R2R3 = (RegId, RegId, RegId);

#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    // --- Immediate ALU (8-bit opcode, 5-bit rd, 19-bit immediate) ---
    // rd is both source and destination. The immediate is signed,
    // -262,144 .. 262,143, and is sign-extended to 64 bits before use, which is
    // why `addi rd, #-7` subtracts. That reach is 256 KiB, so `ldi rd, #label`
    // addresses any image this tree produces; a larger image would need a base
    // register or PC-relative addressing (FUTURE.md §7, A1). A 64-bit constant
    // still takes several instructions -- there is no pseudo-instruction for
    // one. addi/subi/muli wrap silently; divi is signed, yields 0 for 0, and
    // `i64::MIN / -1` wraps to `i64::MIN` rather than trapping.
    //
    // shli/shri/shrsi are the v2 additions: the count comes from the word
    // instead of a register. The count must be 0..=63 at run time or the VM
    // traps IllegalOperand -- the assembler will happily encode one that cannot
    // run.
    ldi(R1Imm19),   // [0x01] Rd = sign-extended immediate
    addi(R1Imm19),  // [0x02] Rd = Rd wrapping_add immediate
    subi(R1Imm19),  // [0x03] Rd = Rd wrapping_sub immediate
    muli(R1Imm19),  // [0x04] Rd = Rd wrapping_mul immediate
    divi(R1Imm19),  // [0x05] Rd = Rd / immediate, signed; 0 divisor -> 0
    shli(R1Imm19),  // [0x06] Rd <<= immediate, 0..=63
    shri(R1Imm19),  // [0x07] Rd >>= immediate, logical
    shrsi(R1Imm19), // [0x08] Rd >>= immediate, arithmetic

    // --- Conditional relative jumps (8-bit opcode, 5-bit rs, 19-bit offset) ---
    // The value tested is the one named: jez/jnz test the 64 bits for zero,
    // jgz/jlz read them as i64. rs is read and left alone. The immediate is a
    // signed WORD count relative to the jump's own address, so the assembler
    // divides by four and -262,144..262,143 words is about +-1 MiB of reach.
    // Untaken is a fall-through; a taken jump is not a Trap.
    jez(R1Imm19), // [0x20] Jump relative if rs == 0
    jnz(R1Imm19), // [0x21] Jump relative if rs != 0
    jgz(R1Imm19), // [0x22] Jump relative if rs > 0, signed
    jlz(R1Imm19), // [0x23] Jump relative if rs < 0, signed

    // --- Unconditional relative jumps (24-bit word offset) ---
    // Same base and scaling as the four above, with the whole field -- about
    // +-32 MiB. jlw links: it writes PC + 4 into LR before branching.
    jmp(Imm24), // [0x24] Unconditional jump relative
    jlw(Imm24), // [0x25] Unconditional jump relative, LR = PC + 4

    // Memory operations. The first field is the destination for a load and the
    // source for a store; the address is rs, either named by the opcode's
    // width or adjusted by the two flags and the 12-bit byte count:
    // post (pre 0) accesses at rs and moves it afterwards; pre (pre 1, wb 1)
    // moves it first and accesses where it now points; offset (pre 1, wb 0)
    // accesses at rs + imm and leaves rs alone. A pre-decrement store is a
    // one-instruction push and a post-increment load a one-instruction walk.
    // pre 0 with an immediate of 0 is the plain case: all-zero flag bits.
    //
    // Multi-byte accesses must be aligned to their own width or the VM traps
    // MisalignedAccess: byte 1, half 2, word 4, double 8. The width comes from
    // the opcode, so the matching alignment is the programmer's to keep. In
    // post and pre the register is written before the access is attempted, so a
    // fault leaves it already moved; offset is the exception.
    rmb(R1R2PreWbImm12),  // [0x30] Rd = mem[rs] byte, zero-extended
    rmbs(R1R2PreWbImm12), // [0x31] Rd = mem[rs] byte, sign-extended
    rmh(R1R2PreWbImm12),  // [0x32] Rd = mem[rs] half, zero-extended
    rmhs(R1R2PreWbImm12), // [0x33] Rd = mem[rs] half, sign-extended
    rmw(R1R2PreWbImm12),  // [0x34] Rd = mem[rs] word, zero-extended
    rmws(R1R2PreWbImm12), // [0x35] Rd = mem[rs] word, sign-extended
    rmd(R1R2PreWbImm12),  // [0x36] Rd = mem[rs] double
    wmb(R1R2PreWbImm12),  // [0x37] mem[rs] = low 8 bits of src
    wmh(R1R2PreWbImm12),  // [0x38] mem[rs] = low 16 bits of src
    wmw(R1R2PreWbImm12),  // [0x39] mem[rs] = low 32 bits of src
    wmd(R1R2PreWbImm12),  // [0x3A] mem[rs] = src (double)

    // Register-based control flow. The target is read out of rs, so no register
    // is consumed and a call can carry its arguments through untouched. jlr
    // also writes PC + 4 into LR, overwriting the previous link without
    // complaint, which is why a routine entered this way that calls again has to
    // save LR first; jtr links nothing at all. Nothing checks the target: an
    // unaligned, unmapped or non-executable one is the next fetch's problem.
    jtr(R1), // [0x40] Jump to the byte address in rs
    jlr(R1), // [0x41] Jump to the byte address in rs, LR = PC + 4

    // --- Register ALU & transfer (8-bit opcode, rd, rs, 14 free bits) ---
    // Two-address in the register file: `add rd, rs` is rd += rs, and rd == rs
    // is legal everywhere. mov is the plain copy and is what replaced lda/sta:
    // with an explicit destination both collapsed into one instruction. It sits
    // at 0x51 (the old sta slot); 0x50, the old lda, is unassigned.
    //
    // Shifts take the count from rs and trap IllegalOperand when it exceeds 63
    // (the u32 conversion and checked_shl both refuse; a value with the top bit
    // set is not masked down to six bits). shl is logical left, shr fills with
    // zeros, shrs replicates the sign bit.
    mov(R1R2),  // [0x51] Rd = Rs
    and(R1R2),  // [0x52] Rd &= Rs
    or(R1R2),   // [0x53] Rd |= Rs
    xor(R1R2),  // [0x54] Rd ^= Rs
    shl(R1R2),  // [0x55] Rd <<= Rs, 0..=63
    shr(R1R2),  // [0x56] Rd >>= Rs, logical
    shrs(R1R2), // [0x57] Rd >>= Rs, arithmetic
    add(R1R2),  // [0x58] Rd = Rd wrapping_add Rs
    sub(R1R2),  // [0x59] Rd = Rd wrapping_sub Rs

    // --- Multiply & divide (8-bit opcode, rd, rs1, rs2, 9 free bits) ---
    // The only three-register shape, because these produce two values: rd gets
    // the low 64 bits of the 128-bit product or the quotient, rs2 gets the high
    // 64 bits or the remainder. rd is also the multiplicand or dividend, so
    // these stay two-address in their first operand. rs1 is the second factor
    // or the divisor and is read and left alone (the VM hoists it into a local
    // before writing anything), so a divisor survives and a loop can keep using
    // it.
    //
    // Aliasing is well defined. rd == rs1 reads the factor before writing rd.
    // rd == rs2 is legal and the second result wins, because rs2 is written
    // last: `mul r11, r11, r11` leaves the high half in r11. A zero divisor
    // traps nothing: rd and rs2 both become 0, which divi does to its single
    // destination. divs uses i64 wrapping_div/wrapping_rem, so it truncates
    // toward zero and `i64::MIN / -1` wraps.
    mul(R1R2R3),  // [0x5A] Unsigned multiply (low -> rd, high -> rs2)
    muls(R1R2R3), // [0x5B] Signed multiply (low -> rd, high -> rs2)
    div(R1R2R3),  // [0x5C] Unsigned divide (quotient -> rd, remainder -> rs2)
    divs(R1R2R3), // [0x5D] Signed divide (quotient -> rd, remainder -> rs2)

    // --- Floating point (f64 only, 0x5E .. 0x68) ---
    // A float is not a new storage class: it is an f64 bit pattern in one of
    // the same 64-bit registers, and `f64::from_bits`/`to_bits` is the whole of
    // the conversion between the two views. There is no FP register file, no
    // status word, no rounding-mode control and no FP trap -- every rule below
    // terminates, and an unrepresentable result is a number (NaN or +/-infinity)
    // rather than a Trap.
    //
    // Two shapes, both reused in place. Conversions and arithmetic take one
    // source register; the comparisons take two. rd is always written, rs is
    // always read and left alone, and in the arithmetic rd is *also* the left
    // operand -- so an integer sitting in rd is reinterpreted as a bit pattern,
    // not converted. The comparisons read two registers and no third, which is
    // the asymmetry to remember: `feq rd, rs1, rs2` never reads rd.
    //
    // Conversions source from rs, never from rd. Integer -> float cannot fail
    // or produce a NaN; float -> integer truncates toward zero and saturates the
    // way Rust's `as` does (NaN -> 0, negatives -> 0 for fcdl, +/-infinity and
    // overflow to the end of the type), so no conversion is the instruction
    // that traps.
    //
    // Arithmetic rounds to nearest, ties to even, with no way to ask otherwise.
    // A NaN result is written in one canonical pattern instead of carrying a
    // payload, so NaN payloads are not observable and a hand-written NaN does
    // not survive an operation. Comparisons follow IEEE: NaN compares false
    // against everything, itself included, and only 1/0 is produced -- no
    // unordered result and no fne/fge. fdiv by zero yields +/-infinity (NaN for
    // 0/0), unlike the integer divi, which yields 0.
    fcld(R1R2),   // [0x5E] Rd = f64(unsigned rs)
    fclsd(R1R2),  // [0x5F] Rd = f64(signed rs)
    fcdl(R1R2),   // [0x60] Rd = u64(f64 bits in rs), truncated, saturating
    fcdls(R1R2),  // [0x61] Rd = i64(f64 bits in rs), truncated, saturating
    feq(R1R2R3),  // [0x62] Rd = (f64(rs1) == f64(rs2)) as 1/0
    flt(R1R2R3),  // [0x63] Rd = (f64(rs1) <  f64(rs2)) as 1/0
    fle(R1R2R3),  // [0x64] Rd = (f64(rs1) <= f64(rs2)) as 1/0
    fadd(R1R2),   // [0x65] Rd = f64(rd) + f64(rs)
    fsub(R1R2),   // [0x66] Rd = f64(rd) - f64(rs)
    fmul(R1R2),   // [0x67] Rd = f64(rd) * f64(rs)
    fdiv(R1R2),   // [0x68] Rd = f64(rd) / f64(rs)
    cmp(R1R2R3),  // [0x69] (u64) rd = -1 if rs1 < rs2; rd =  0 if rs1 == rs2; rd =  1 if rs1 > rs2
    cmps(R1R2R3), // [0x6A] (i64) rd = -1 if rs1 < rs2; rd =  0 if rs1 == rs2; rd =  1 if rs1 > rs2
    fcmp(R1R2R3), // [0x6B] (f64) rd = -1 if rs1 < rs2; rd =  0 if rs1 == rs2; rd =  1 if rs1 > rs2

    // LR specific ops. rlr/wlr take {rs, pre, wb, imm17} and adjust rs the same
    // way the memory ops do; they have no destination field because LR is the
    // destination, which is why they keep all 17 bits of the byte count.
    llr(R1),           // [0xE0] LR = rs
    slr(R1),           // [0xE1] Rd = LR
    rlr(R1PreWbImm17), // [0xE2] LR = mem[rs], with the same three modes
    wlr(R1PreWbImm17), // [0xE3] mem[rs] = LR, with the same three modes

    // Single register (8-bit opcode, rd, 19 free bits). Each writes rd and
    // reads nothing, except lpc which reads PC.
    zero(R1), // [0xF0] Rd = 0
    not(R1),  // [0xF1] Rd = !Rd
    lpc(R1),  // [0xF2] Rd = address of this lpc (PC while it executes)

    // --- Zero-operand (the word is the opcode alone) ---
    // rtl is the only return and the only branch that can fail as a branch; the
    // module docs cover what it tests and what LR holding 0 means. nop is one
    // word of PC and nothing else. hlt stops the run and lets PC fall through
    // one word, which is why a dump ends just past the halt.
    rtl, // [0xF3] Jump to LR and clear it; LR == 0 traps JumpLinkEmpty
    nop, // [0xFE] PC += 4 and nothing else
    hlt, // [0xFF] Halt
}

impl Instruction {
    #[inline]
    fn decode_imm24(word: u32) -> Imm24 {
        ((word & 0x00FFFFFF) as i32) << 8 >> 8
    }

    #[inline]
    fn decode_r1(word: u32) -> R1 {
        RegId::new(word >> 19)
    }

    #[inline]
    fn decode_r1r2(word: u32) -> R1R2 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let r1 = Self::decode_r1(word);
        let r2 = RegId::new(word >> 14);

        (r1, r2)
    }

    #[inline]
    fn decode_r1r2r3(word: u32) -> R1R2R3 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let (r1, r2) = Self::decode_r1r2(word);
        let r3 = RegId::new(word >> 9);

        (r1, r2, r3)
    }

    #[inline]
    fn decode_r1_imm19(word: u32) -> R1Imm19 {
        let r1 = Self::decode_r1(word);
        let imm19 = ((word as Imm19) << 13) >> 13;
        (r1, imm19)
    }

    #[inline]
    fn decode_r1_pre_wb_imm17(word: u32) -> R1PreWbImm17 {
        let r1 = Self::decode_r1(word);

        // Bit 18: pre flag (1 = pre-indexed, 0 = post-indexed)
        let pre = ((word >> 18) & 1) == 1;

        // Bit 17: writeback flag (forced true when post-indexed)
        let writeback = if pre { ((word >> 17) & 1) == 1 } else { true };

        // Bits 16..0: 17-bit signed immediate (32 - 17 = 15)
        let imm17 = ((word as Imm17) << 15) >> 15;

        (r1, pre, writeback, imm17)
    }

    #[inline]
    fn decode_r1r2_pre_wb_imm12(word: u32) -> R1R2PreWbImm12 {
        let (r1, r2) = Self::decode_r1r2(word);

        // Bit 13: pre flag (1 = pre-indexed, 0 = post-indexed)
        let pre = ((word >> 13) & 1) == 1;

        // Bit 12: writeback flag (forced true when post-indexed)
        let writeback = if pre { ((word >> 12) & 1) == 1 } else { true };

        // Bits 11..0: 12-bit signed immediate (32 - 12 = 20)
        let imm12 = ((word as Imm12) << 4) >> 4;

        (r1, r2, pre, writeback, imm12)
    }

    /// Decodes a raw 32-bit word from memory into an Instruction.
    #[inline]
    pub fn decode(word: u32) -> Result<Self, Trap> {
        // Extract the 8-bit opcode (bits 31..24)
        let opcode = (word >> 24) as u8;

        match opcode {
            // --- Immediate ALU (8-bit opcode, rd, 19-bit immediate) ---
            0x01 => Ok(Self::ldi(Self::decode_r1_imm19(word))),
            0x02 => Ok(Self::addi(Self::decode_r1_imm19(word))),
            0x03 => Ok(Self::subi(Self::decode_r1_imm19(word))),
            0x04 => Ok(Self::muli(Self::decode_r1_imm19(word))),
            0x05 => Ok(Self::divi(Self::decode_r1_imm19(word))),
            0x06 => Ok(Self::shli(Self::decode_r1_imm19(word))),
            0x07 => Ok(Self::shri(Self::decode_r1_imm19(word))),
            0x08 => Ok(Self::shrsi(Self::decode_r1_imm19(word))),

            // --- Conditional jumps (8-bit opcode, rs, 19-bit word offset) ---
            0x20 => Ok(Self::jez(Self::decode_r1_imm19(word))),
            0x21 => Ok(Self::jnz(Self::decode_r1_imm19(word))),
            0x22 => Ok(Self::jgz(Self::decode_r1_imm19(word))),
            0x23 => Ok(Self::jlz(Self::decode_r1_imm19(word))),
            0x24 => Ok(Self::jmp(Self::decode_imm24(word))),
            0x25 => Ok(Self::jlw(Self::decode_imm24(word))),

            // --- Memory operations (8-bit opcode, rd/src, rs, pre, wb, 12-bit imm) ---
            0x30 => Ok(Self::rmb(Self::decode_r1r2_pre_wb_imm12(word))),
            0x31 => Ok(Self::rmbs(Self::decode_r1r2_pre_wb_imm12(word))),
            0x32 => Ok(Self::rmh(Self::decode_r1r2_pre_wb_imm12(word))),
            0x33 => Ok(Self::rmhs(Self::decode_r1r2_pre_wb_imm12(word))),
            0x34 => Ok(Self::rmw(Self::decode_r1r2_pre_wb_imm12(word))),
            0x35 => Ok(Self::rmws(Self::decode_r1r2_pre_wb_imm12(word))),
            0x36 => Ok(Self::rmd(Self::decode_r1r2_pre_wb_imm12(word))),
            0x37 => Ok(Self::wmb(Self::decode_r1r2_pre_wb_imm12(word))),
            0x38 => Ok(Self::wmh(Self::decode_r1r2_pre_wb_imm12(word))),
            0x39 => Ok(Self::wmw(Self::decode_r1r2_pre_wb_imm12(word))),
            0x3A => Ok(Self::wmd(Self::decode_r1r2_pre_wb_imm12(word))),

            // Register-based control flow (reads a register, writes none but LR)
            0x40 => Ok(Self::jtr(Self::decode_r1(word))),
            0x41 => Ok(Self::jlr(Self::decode_r1(word))),

            // --- Register ALU (rd, rs; the two-result ops add rs2) ---
            0x51 => Ok(Self::mov(Self::decode_r1r2(word))),
            0x52 => Ok(Self::and(Self::decode_r1r2(word))),
            0x53 => Ok(Self::or(Self::decode_r1r2(word))),
            0x54 => Ok(Self::xor(Self::decode_r1r2(word))),
            0x55 => Ok(Self::shl(Self::decode_r1r2(word))),
            0x56 => Ok(Self::shr(Self::decode_r1r2(word))),
            0x57 => Ok(Self::shrs(Self::decode_r1r2(word))),
            0x58 => Ok(Self::add(Self::decode_r1r2(word))),
            0x59 => Ok(Self::sub(Self::decode_r1r2(word))),
            0x5A => Ok(Self::mul(Self::decode_r1r2r3(word))),
            0x5B => Ok(Self::muls(Self::decode_r1r2r3(word))),
            0x5C => Ok(Self::div(Self::decode_r1r2r3(word))),
            0x5D => Ok(Self::divs(Self::decode_r1r2r3(word))),
            0x5E => Ok(Self::fcld(Self::decode_r1r2(word))),
            0x5F => Ok(Self::fclsd(Self::decode_r1r2(word))),
            0x60 => Ok(Self::fcdl(Self::decode_r1r2(word))),
            0x61 => Ok(Self::fcdls(Self::decode_r1r2(word))),
            0x62 => Ok(Self::feq(Self::decode_r1r2r3(word))),
            0x63 => Ok(Self::flt(Self::decode_r1r2r3(word))),
            0x64 => Ok(Self::fle(Self::decode_r1r2r3(word))),
            0x65 => Ok(Self::fadd(Self::decode_r1r2(word))),
            0x66 => Ok(Self::fsub(Self::decode_r1r2(word))),
            0x67 => Ok(Self::fmul(Self::decode_r1r2(word))),
            0x68 => Ok(Self::fdiv(Self::decode_r1r2(word))),
            0x69 => Ok(Self::cmp(Self::decode_r1r2r3(word))),
            0x6A => Ok(Self::cmps(Self::decode_r1r2r3(word))),
            0x6B => Ok(Self::fcmp(Self::decode_r1r2r3(word))),

            // LR specific ops
            0xE0 => Ok(Self::llr(Self::decode_r1(word))),
            0xE1 => Ok(Self::slr(Self::decode_r1(word))),
            0xE2 => Ok(Self::rlr(Self::decode_r1_pre_wb_imm17(word))),
            0xE3 => Ok(Self::wlr(Self::decode_r1_pre_wb_imm17(word))),

            // Single register
            0xF0 => Ok(Self::zero(Self::decode_r1(word))),
            0xF1 => Ok(Self::not(Self::decode_r1(word))),
            0xF2 => Ok(Self::lpc(Self::decode_r1(word))),

            // --- Zero-Operand ---
            0xF3 => Ok(Self::rtl),
            0xFE => Ok(Self::nop),
            0xFF => Ok(Self::hlt),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(Trap::IllegalInstruction),
        }
    }
}

// --- Dispatch form -----------------------------------------------------------
//
// `Instruction` is organised for *representing* an instruction: 60 variants,
// each with its own payload shape. That is the right type for decoding and for
// tests, but the wrong type for dispatch. A 12-byte enum has to be
// reconstructed field by field before the `match`, because the variant -- and
// so the layout -- is not known until after the jump table; that costs 11 host
// instructions on every cache hit.
//
// `Inst` is the dispatch form, packed into one `u64`. It is deliberately a
// *scalar* and not a struct: LLVM eagerly decomposes a struct (or an enum) into
// its fields before the jump table, which is the very cost this is meant to
// avoid. A `u64` stays in one register, the opcode is a shift, and each arm
// shifts out only the field it needs. Fields are pre-positioned at fill time,
// so the arm's extraction is a shift/and with no masking of widths.
//
// Layout (bit positions):
//
//     imm   0..32    sign-extended i32
//     rd   32..37
//     rs   37..42
//     rs2  42..47    (three-register ops)
//     pre  47        (memory / LR ops)
//     wb   48        (memory / LR ops)
//     op   56..64

const RD_SHIFT: u32 = 32;
const RS_SHIFT: u32 = 37;
const RS2_SHIFT: u32 = 42;
const PRE_BIT: u32 = 47;
const WB_BIT: u32 = 48;
const OP_SHIFT: u32 = 56;

const R0: RegId = RegId::new(0);

#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct PackedInstruction(u64);

impl PackedInstruction {
    pub const NOP: PackedInstruction = PackedInstruction(0xFEu64 << OP_SHIFT);

    // --- constructors, used once per icache fill ---

    #[inline]
    fn i(op: u8, rd: RegId, imm: i32) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (imm as u32 as u64),
        )
    }

    #[inline]
    fn rr(op: u8, rd: RegId, rs: RegId) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (((rs.raw() & 0x1F) as u64) << RS_SHIFT),
        )
    }

    #[inline]
    fn rrr(op: u8, rd: RegId, rs: RegId, rs2: RegId) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (((rs.raw() & 0x1F) as u64) << RS_SHIFT)
                | (((rs2.raw() & 0x1F) as u64) << RS2_SHIFT),
        )
    }

    #[inline]
    fn mem(op: u8, rd: RegId, rs: RegId, pre: bool, wb: bool, imm: i32) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (((rs.raw() & 0x1F) as u64) << RS_SHIFT)
                | ((pre as u64) << PRE_BIT)
                | ((wb as u64) << WB_BIT)
                | (imm as u32 as u64),
        )
    }

    /// One register, no second operand (single-register ops, jtr/jlr, llr/slr).
    #[inline]
    fn r(op: u8, rd: RegId) -> PackedInstruction {
        PackedInstruction::rr(op, rd, R0)
    }

    /// Opcode only (rtl, nop, hlt).
    #[inline]
    fn bare(op: u8) -> PackedInstruction {
        PackedInstruction((op as u64) << OP_SHIFT)
    }

    // --- accessors, used on every hit ---

    #[inline]
    pub fn op(self) -> u8 {
        (self.0 >> OP_SHIFT) as u8
    }

    #[inline]
    pub fn rd(self) -> RegId {
        RegId::new(((self.0 >> RD_SHIFT) & 0x1F) as u32)
    }

    #[inline]
    pub fn rs(self) -> RegId {
        RegId::new(((self.0 >> RS_SHIFT) & 0x1F) as u32)
    }

    #[inline]
    pub fn rs2(self) -> RegId {
        RegId::new(((self.0 >> RS2_SHIFT) & 0x1F) as u32)
    }

    #[inline]
    pub fn pre(self) -> bool {
        (self.0 >> PRE_BIT) & 1 != 0
    }

    #[inline]
    pub fn wb(self) -> bool {
        (self.0 >> WB_BIT) & 1 != 0
    }

    #[inline]
    pub fn imm(self) -> i32 {
        self.0 as u32 as i32
    }
}

/// Conversion from the semantic type. Runs once per icache fill; the opcode is
/// recovered from the variant, which is the one place the two types meet.
impl From<Instruction> for PackedInstruction {
    fn from(i: Instruction) -> Self {
        use Instruction::*;
        match i {
            // Immediate ALU: rd, imm19
            ldi((rd, imm)) => PackedInstruction::i(0x01, rd, imm),
            addi((rd, imm)) => PackedInstruction::i(0x02, rd, imm),
            subi((rd, imm)) => PackedInstruction::i(0x03, rd, imm),
            muli((rd, imm)) => PackedInstruction::i(0x04, rd, imm),
            divi((rd, imm)) => PackedInstruction::i(0x05, rd, imm),
            shli((rd, imm)) => PackedInstruction::i(0x06, rd, imm),
            shri((rd, imm)) => PackedInstruction::i(0x07, rd, imm),
            shrsi((rd, imm)) => PackedInstruction::i(0x08, rd, imm),

            // Conditional jumps: register in the r1 field, imm19 word offset
            jez((rd, imm)) => PackedInstruction::i(0x20, rd, imm),
            jnz((rd, imm)) => PackedInstruction::i(0x21, rd, imm),
            jgz((rd, imm)) => PackedInstruction::i(0x22, rd, imm),
            jlz((rd, imm)) => PackedInstruction::i(0x23, rd, imm),
            jmp(imm) => PackedInstruction::i(0x24, R0, imm),
            jlw(imm) => PackedInstruction::i(0x25, R0, imm),

            // Memory: rd/src, rs, pre, wb, imm12
            rmb((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x30, rd, rs, pre, wb, imm as i32)
            }
            rmbs((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x31, rd, rs, pre, wb, imm as i32)
            }
            rmh((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x32, rd, rs, pre, wb, imm as i32)
            }
            rmhs((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x33, rd, rs, pre, wb, imm as i32)
            }
            rmw((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x34, rd, rs, pre, wb, imm as i32)
            }
            rmws((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x35, rd, rs, pre, wb, imm as i32)
            }
            rmd((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x36, rd, rs, pre, wb, imm as i32)
            }
            wmb((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x37, rd, rs, pre, wb, imm as i32)
            }
            wmh((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x38, rd, rs, pre, wb, imm as i32)
            }
            wmw((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x39, rd, rs, pre, wb, imm as i32)
            }
            wmd((rd, rs, pre, wb, imm)) => {
                PackedInstruction::mem(0x3A, rd, rs, pre, wb, imm as i32)
            }

            // Register-based control flow
            jtr(rd) => PackedInstruction::r(0x40, rd),
            jlr(rd) => PackedInstruction::r(0x41, rd),

            // Register ALU: rd, rs
            mov((rd, rs)) => PackedInstruction::rr(0x51, rd, rs),
            and((rd, rs)) => PackedInstruction::rr(0x52, rd, rs),
            or((rd, rs)) => PackedInstruction::rr(0x53, rd, rs),
            xor((rd, rs)) => PackedInstruction::rr(0x54, rd, rs),
            shl((rd, rs)) => PackedInstruction::rr(0x55, rd, rs),
            shr((rd, rs)) => PackedInstruction::rr(0x56, rd, rs),
            shrs((rd, rs)) => PackedInstruction::rr(0x57, rd, rs),
            add((rd, rs)) => PackedInstruction::rr(0x58, rd, rs),
            sub((rd, rs)) => PackedInstruction::rr(0x59, rd, rs),
            // two-result ops: rd, rs, rs2
            mul((rd, rs, rs2)) => PackedInstruction::rrr(0x5A, rd, rs, rs2),
            muls((rd, rs, rs2)) => PackedInstruction::rrr(0x5B, rd, rs, rs2),
            div((rd, rs, rs2)) => PackedInstruction::rrr(0x5C, rd, rs, rs2),
            divs((rd, rs, rs2)) => PackedInstruction::rrr(0x5D, rd, rs, rs2),
            fcld((rd, rs)) => PackedInstruction::rr(0x5E, rd, rs),
            fclsd((rd, rs)) => PackedInstruction::rr(0x5F, rd, rs),
            fcdl((rd, rs)) => PackedInstruction::rr(0x60, rd, rs),
            fcdls((rd, rs)) => PackedInstruction::rr(0x61, rd, rs),
            feq((rd, rs, rs2)) => PackedInstruction::rrr(0x62, rd, rs, rs2),
            flt((rd, rs, rs2)) => PackedInstruction::rrr(0x63, rd, rs, rs2),
            fle((rd, rs, rs2)) => PackedInstruction::rrr(0x64, rd, rs, rs2),
            fadd((rd, rs)) => PackedInstruction::rr(0x65, rd, rs),
            fsub((rd, rs)) => PackedInstruction::rr(0x66, rd, rs),
            fmul((rd, rs)) => PackedInstruction::rr(0x67, rd, rs),
            fdiv((rd, rs)) => PackedInstruction::rr(0x68, rd, rs),
            cmp((rd, rs, rs2)) => PackedInstruction::rrr(0x69, rd, rs, rs2),
            cmps((rd, rs, rs2)) => PackedInstruction::rrr(0x6A, rd, rs, rs2),
            fcmp((rd, rs, rs2)) => PackedInstruction::rrr(0x6B, rd, rs, rs2),

            // LR ops
            llr(rd) => PackedInstruction::r(0xE0, rd),
            slr(rd) => PackedInstruction::r(0xE1, rd),
            rlr((rd, pre, wb, imm)) => PackedInstruction::mem(0xE2, rd, R0, pre, wb, imm),
            wlr((rd, pre, wb, imm)) => PackedInstruction::mem(0xE3, rd, R0, pre, wb, imm),

            // Single register
            zero(rd) => PackedInstruction::r(0xF0, rd),
            not(rd) => PackedInstruction::r(0xF1, rd),
            lpc(rd) => PackedInstruction::r(0xF2, rd),

            // Zero-operand
            rtl => PackedInstruction::bare(0xF3),
            nop => PackedInstruction::bare(0xFE),
            hlt => PackedInstruction::bare(0xFF),
        }
    }
}
