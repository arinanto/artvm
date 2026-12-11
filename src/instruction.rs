// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! --- Arinanto Toy ISA (ArtISA) ---
//! Inspired by TIS-100 and RISC
//!
//! Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
//! Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
//! Instructions are 32-bit wide: 8-bit Opcode, 24-bit Immediate (I-Type)
//!                          or: 8-bit Opcode, 5-bit Rs1, 19-bit Unused (R-Type)
//!                          or: 8-bit Opcode, 5-bit Rs1, 5-bit Rs2, 14-bit Unused
//!                              (mul, muls, div, divs and the float compares
//!                               feq, flt, fle)
//!                          or: 8-bit Opcode, 5-bit Rs1, 1-bit pre, 1-bit writeback,
//!                              17-bit Immediate (memory ops and the two LR memory ops)
//!
//! Machine state is ACC, r0..r31, PC and LR, all u64. There is no SP: r31 is an
//! ordinary register that the VM seeds with one past the end of RAM, and a stack
//! is something a program builds out of it plus the memory ops below. That is a
//! convention, not a mechanism -- the ISA neither knows nor checks that anything
//! is a stack pointer.
//!
//! LR starts at 0 and is the one place a return address can live without memory:
//! jlw and jlr write `PC + 4` into it, rtl reads it and clears it, so a nonzero
//! value means a link is pending. 0 is a sound sentinel because a fetched PC is
//! at least 0, so no real link can be 0.
//!
//! Control flow has three shapes:
//!   * jez..jmp: 24-bit signed WORD offset, relative to the jump itself.
//!   * jlw: that same offset, and it links.
//!   * jtr/jlr: an absolute BYTE address taken from a register; jlr links.
//! plus rtl, which is not a jump so much as the return half of the two that
//! link. Nothing here jumps to an address it did not get from a label, an
//! instruction word or a register: ACC is never a target source, which is what
//! frees the accumulator to carry an argument in and a result out at the same
//! time.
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
//! Memory ops take {Rs1, pre, writeback, imm17}: the register holds the address,
//! and the 17-bit signed immediate is a byte count applied to that register.
//! Post (pre=0: access at the register, then move it) and pre (pre=1, writeback=1:
//! move it, then access where it now points) both commit the move -- ARM64's
//! post-index and pre-index. The third code, pre=1 with writeback=0, is offset:
//! the address is Rs1 + imm and Rs1 is left alone, ARM64's plain offset form.
//! All three have an assembler spelling: `[rN, #imm]` is offset, `[rN, #imm]!`
//! is pre and `[rN], #imm` is post. A pre-decrement store is a push, a
//! post-increment load is a walk, and because the immediate is a byte count on
//! the register rather than a scaled displacement, no field ever needed scaling.
//!
//! The ISA does not say when PC advances or what it holds while an instruction
//! runs; that is the VM's step contract, documented at the top of `src/cpu.rs`.
//! It holds the address of the instruction being executed, which is why a
//! relative jump and `lpc` can both count from it with no bias.
//!
//! Executable memory is almost not a special case: the instruction word is read
//! through the same region-tagged path as any load, so PC may point into RAM, and
//! that path applies the same alignment rule -- a 4-byte access on a multiple of 4
//! -- so a fetch at an address that is not word-aligned traps `MisalignedAccess`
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
//! address without being handed a label. slr reads LR and llr writes it, both
//! through a general register rather than through memory. hlt stops the run; nop
//! is the identity, one word of PC for nothing, which is what makes a
//! patched-out instruction cheap to leave in place.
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
    // --- I-Type (8-bit Opcode, 24-bit Immediate) ---
    // Note: A 24-bit immediate can only hold values from -8,388,608 to 8,388,607.
    // To load a full 64-bit value, the assembler must use a pseudo-instruction
    // (e.g., multiple ldi shifts/adds), but the decoded VM instruction only holds i32.
    ldi(R1Imm19),   // [0x01] Load Immediate into ACC (sign-extended to 64-bit)
    addi(R1Imm19),  // [0x02] Wrapping add Immediate to ACC
    subi(R1Imm19),  // [0x03] Wrapping subtract Immediate from ACC
    muli(R1Imm19),  // [0x04] Wrapping multiply Immediate with ACC
    divi(R1Imm19),  // [0x05] Wrapping divide ACC by Immediate
    shli(R1Imm19),  // [0x06] Logical/Arithmetic shift left Immediate
    shri(R1Imm19),  // [0x07] Logical shift right (unsigned) Immediate
    shrsi(R1Imm19), // [0x08] Arithmetic shift right (signed) Immediate

    // Jump targets are also 24-bit immediates
    jez(R1Imm19), // [0x20] Jump relative word if ACC == 0
    jnz(R1Imm19), // [0x21] Jump relative word if ACC != 0
    jgz(R1Imm19), // [0x22] Jump relative word if ACC > 0
    jlz(R1Imm19), // [0x23] Jump relative word if ACC < 0
    jmp(Imm24),   // [0x24] Unconditional Jump relative word
    jlw(Imm24),   // [0x25] Unconditional relative word jump, LR = PC + 4

    // Memory operations (R-Type only). Rs1 holds the address, not the data, and
    // multi-byte accesses must be aligned to their own width or the VM traps
    // MisalignedAccess: byte 1, half 2, word 4, double 8. The width comes from
    // the opcode, so the matching alignment is the programmer's to keep.
    // Each memory operation carries a register, the pre and writeback flags and
    // a signed 17-bit immediate. The flags pick the mode: post (pre 0) accesses
    // at the register and moves it afterwards; pre (pre 1, writeback 1) moves it
    // first and accesses where it now points; offset (pre 1, writeback 0)
    // accesses at register + immediate and leaves the register alone. A
    // pre-decrement store is therefore a one-instruction push, and a
    // post-increment load a one-instruction walk. pre 0 with an immediate of 0
    // is the plain case, and it is the same word a bare memory op has always
    // encoded to.
    rmb(R1R2PreWbImm12),  // [0x30] Read memory byte (8-bit) to ACC
    rmbs(R1R2PreWbImm12), // [0x31] Read memory byte (8-bit) to ACC sign extended
    rmh(R1R2PreWbImm12),  // [0x32] Read memory half (16-bit) to ACC
    rmhs(R1R2PreWbImm12), // [0x33] Read memory half (16-bit) to ACC sign extended
    rmw(R1R2PreWbImm12),  // [0x34] Read memory word (32-bit) to ACC
    rmws(R1R2PreWbImm12), // [0x35] Read memory word (32-bit) to ACC sign extended
    rmd(R1R2PreWbImm12),  // [0x36] Read memory double (64-bit) to ACC
    wmb(R1R2PreWbImm12),  // [0x37] Store from ACC to memory byte (8-bit)
    wmh(R1R2PreWbImm12),  // [0x38] Store from ACC to memory half (16-bit)
    wmw(R1R2PreWbImm12),  // [0x39] Store from ACC to memory word (32-bit)
    wmd(R1R2PreWbImm12),  // [0x3A] Store from ACC to memory double (64-bit)

    // Special register based control flow (no ACC clobbering). The target is
    // read out of Rs1, so ACC is untouched and may carry an argument in or a
    // result out. jlr also writes PC + 4 into LR -- overwriting the previous
    // link without complaint, which is why a routine entered this way that calls
    // again has to save LR first; jtr links nothing at all.
    jtr(R1), // [0x40] Jump to address at register
    jlr(R1), // [0x41] Jump and link to address at register

    // --- R-Type ---
    // Two shapes in this block. Everything below unless noted takes one
    // register in bits 23..19 and leaves 19 bits unused. The four two-result
    // ops take two, in bits 23..19 and 18..14, and leave 14 unused.
    mov(R1R2),  // [0x51] Store ACC into Register
    and(R1R2),  // [0x52] Bitwise ACC and Rs1
    or(R1R2),   // [0x53] Bitwise ACC or Rs1
    xor(R1R2),  // [0x54] Bitwise ACC xor Rs1
    shl(R1R2),  // [0x55] Logical/Arithmetic shift left
    shr(R1R2),  // [0x56] Logical shift right (unsigned)
    shrs(R1R2), // [0x57] Arithmetic shift right (signed)
    add(R1R2),  // [0x58] Add Register to ACC
    sub(R1R2),  // [0x59] Subtract Register from ACC
    // Two registers because these produce two values and ACC only holds one.
    // Rs1 is the operand and is never written -- the VM reads it into a local
    // before Rs2 is stored, so a divisor survives the instruction and a loop can
    // keep using it. Rs2 is the destination of the second result (the high 64
    // bits of the 128-bit product, or the remainder) and is destroyed. Naming
    // Rs1 twice is legal and reproduces the old destructive behaviour exactly;
    // the assembler's one-register spelling `mul r11` encodes that same word.
    // A zero divisor traps nothing: ACC and Rs2 both become 0. `divi` has no
    // field for a second register and discards its remainder -- the one place
    // a result is still lost.
    mul(R1R2R3),  // [0x5A] Unsigned multiply (low -> ACC, high -> Rs2; Rs1 kept)
    muls(R1R2R3), // [0x5B] Signed multiply (low -> ACC, high -> Rs2)
    div(R1R2R3),  // [0x5C] Unsigned divide (quotient -> ACC, rem -> Rs2)
    divs(R1R2R3), // [0x5D] Signed divide (quotient -> ACC, rem -> Rs2)
    // --- Floating point (f64 only, 0x5E .. 0x68) ---
    // A float is not a new storage class: it is an f64 bit pattern in one of
    // the same 64-bit slots, and `f64::from_bits`/`to_bits` is the whole of the
    // conversion between the two views. There is no FP register file, no status
    // word, no rounding-mode control and no FP trap -- every rule below
    // terminates, and an unrepresentable result is a number (NaN or +/-infinity)
    // rather than a Trap.
    //
    // Both R-type shapes are reused in place: the conversions and arithmetic
    // take one register through decode_r(), the comparisons take two through
    // decode_rr(), the same field split mul/div use. Rs1 is always read and left
    // alone; ACC is always the destination. ACC is an *input* for fadd/fsub/
    // fmul/fdiv only, where it is the left operand -- so an integer left there is
    // reinterpreted as a bit pattern, not converted. The comparisons read two
    // registers and no ACC, which is the asymmetry to remember.
    //
    // Conversions source from Rs1, never from ACC, so converting ACC itself costs
    // a `sta` first. Integer -> float cannot fail or produce a NaN; float ->
    // integer truncates toward zero and saturates the way Rust's `as` does
    // (NaN -> 0, negatives -> 0 for fcdl, +/-infinity and overflow to the end of
    // the type), so no conversion is the instruction that traps.
    //
    // Arithmetic rounds to nearest, ties to even, with no way to ask otherwise.
    // A NaN result is written in one canonical pattern instead of carrying a
    // payload, so NaN payloads are not observable and a hand-written NaN does not
    // survive an operation. Comparisons follow IEEE: NaN compares false against
    // everything, itself included, and only 1/0 is produced -- no unordered
    // result and no fne/fge. fdiv by zero yields +/-infinity (NaN for 0/0),
    // unlike the integer divi, which yields 0.
    fcld(R1R2),  // [0x5E] ACC = f64(unsigned Rs1)
    fclsd(R1R2), // [0x5F] ACC = f64(signed Rs1)
    fcdl(R1R2),  // [0x60] ACC = u64(f64 bits in Rs1), truncated, saturating
    fcdls(R1R2), // [0x61] ACC = i64(f64 bits in Rs1), truncated, saturating
    feq(R1R2R3), // [0x62] ACC = (f64(Rs1) == f64(Rs2)) as 1/0
    flt(R1R2R3), // [0x63] ACC = (f64(Rs1) <  f64(Rs2)) as 1/0
    fle(R1R2R3), // [0x64] ACC = (f64(Rs1) <= f64(Rs2)) as 1/0
    fadd(R1R2),  // [0x65] ACC = f64(ACC) + f64(Rs1)
    fsub(R1R2),  // [0x66] ACC = f64(ACC) - f64(Rs1)
    fmul(R1R2),  // [0x67] ACC = f64(ACC) * f64(Rs1)
    fdiv(R1R2),  // [0x68] ACC = f64(ACC) / f64(Rs1)

    // LR specific ops. rlr/wlr take the same {register, pre, writeback, imm17}
    // operand as the memory ops, and adjust the register the same way.
    llr(R1),           // [0xE0] Load LR from register
    slr(R1),           // [0xE1] Store LR to register
    rlr(R1PreWbImm17), // [0xE2] Load LR from memory address at register with immediate increment or decrement
    wlr(R1PreWbImm17), // [0xE3] Write LR to memory address at register with immediate increment or decrement

    // Single register
    zero(R1), // [0xF0] Zero out ACC (ACC = 0)
    not(R1),  // [0xF1] Bitwise ACC not
    lpc(R1),  // [0xF2] ACC = address of this lpc instruction (PC while it executes)

    // --- Zero-Operand ---
    // No operand fields. zero and not rewrite ACC in place; lpc is the only PC
    // reader and rtl the only return; the module docs cover what rtl tests and
    // what LR means when it holds 0.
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
            // --- I-Type (8-bit opcode, 24-bit immediate) ---
            0x01 => Ok(Self::ldi(Self::decode_r1_imm19(word))),
            0x02 => Ok(Self::addi(Self::decode_r1_imm19(word))),
            0x03 => Ok(Self::subi(Self::decode_r1_imm19(word))),
            0x04 => Ok(Self::muli(Self::decode_r1_imm19(word))),
            0x05 => Ok(Self::divi(Self::decode_r1_imm19(word))),
            0x06 => Ok(Self::shli(Self::decode_r1_imm19(word))),
            0x07 => Ok(Self::shri(Self::decode_r1_imm19(word))),
            0x08 => Ok(Self::shrsi(Self::decode_r1_imm19(word))),

            // --- Jump I-Type (8-bit opcode, 24-bit immediate) ---
            0x20 => Ok(Self::jez(Self::decode_r1_imm19(word))),
            0x21 => Ok(Self::jnz(Self::decode_r1_imm19(word))),
            0x22 => Ok(Self::jgz(Self::decode_r1_imm19(word))),
            0x23 => Ok(Self::jlz(Self::decode_r1_imm19(word))),
            0x24 => Ok(Self::jmp(Self::decode_imm24(word))),
            0x25 => Ok(Self::jlw(Self::decode_imm24(word))),

            // --- Memory operations (8-bit opcode, 5-bit Rs1, 1-bit pre, 1-bit wb, 17-bit imm) ---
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

            // Special register based control flow (no ACC clobbering)
            0x40 => Ok(Self::jtr(Self::decode_r1(word))),
            0x41 => Ok(Self::jlr(Self::decode_r1(word))),

            // --- R-Type (one register, except the two-result ops) ---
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
