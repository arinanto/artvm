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
//! Only post and pre have an assembler spelling so far, so offset is decoded and
//! executed but cannot be written yet. A pre-decrement store is a push, a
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

// Using a type alias makes the code self-documenting.
// A register index only needs to be 0-31, which fits perfectly in a u8.
pub type RegId = u8;

// A 24-bit immediate fits inside a 32-bit integer.
// We use i32 so it can be sign-extended to 64-bit during execution.
pub type Imm24 = i32;

// The same representation as Imm24, and the same reason for i32. What differs is
// the window: a signed 17-bit field, -65,536..=65,535, because the writeback flag
// came out of the immediate's top bit.
pub type Imm17 = i32;

// The memory operand: register, then the two flag bits in the order `decode_ri`
// reads them, then the byte count. `pre` false is post (access at the register,
// then move it); `pre` true with `wb` false is offset (access at register +
// byte count, register untouched); `pre` true with `wb` true is pre (move the
// register, then access at it).
//
// Four pieces fill one 24-bit field -- 5 + 1 + 1 + 17 -- and two bools rather
// than a three-variant mode enum because the word really is two adjacent bits:
// reading them out in place is the shape the decoder already has, and `(false,
// false)` is never produced, since decode forces writeback on for post.
pub type RegIdImm17 = (RegId, bool, bool, Imm17);

pub type RegIdRegId = (RegId, RegId);

#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    // --- I-Type (8-bit Opcode, 24-bit Immediate) ---
    // Note: A 24-bit immediate can only hold values from -8,388,608 to 8,388,607.
    // To load a full 64-bit value, the assembler must use a pseudo-instruction
    // (e.g., multiple ldi shifts/adds), but the decoded VM instruction only holds i32.
    ldi(Imm24),  // [0x01] Load Immediate into ACC (sign-extended to 64-bit)
    addi(Imm24), // [0x02] Wrapping add Immediate to ACC
    subi(Imm24), // [0x03] Wrapping subtract Immediate from ACC
    muli(Imm24), // [0x04] Wrapping multiply Immediate with ACC
    divi(Imm24), // [0x05] Wrapping divide ACC by Immediate

    // Jump targets are also 24-bit immediates
    jez(Imm24), // [0x20] Jump relative word if ACC == 0
    jnz(Imm24), // [0x21] Jump relative word if ACC != 0
    jgz(Imm24), // [0x22] Jump relative word if ACC > 0
    jlz(Imm24), // [0x23] Jump relative word if ACC < 0
    jmp(Imm24), // [0x24] Unconditional Jump relative word
    jlw(Imm24), // [0x25] Unconditional relative word jump, LR = PC + 4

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
    rmb(RegIdImm17),  // [0x30] Read memory byte (8-bit) to ACC
    rmbs(RegIdImm17), // [0x31] Read memory byte (8-bit) to ACC sign extended
    rmh(RegIdImm17),  // [0x32] Read memory half (16-bit) to ACC
    rmhs(RegIdImm17), // [0x33] Read memory half (16-bit) to ACC sign extended
    rmw(RegIdImm17),  // [0x34] Read memory word (32-bit) to ACC
    rmws(RegIdImm17), // [0x35] Read memory word (32-bit) to ACC sign extended
    rmd(RegIdImm17),  // [0x36] Read memory double (64-bit) to ACC
    wmb(RegIdImm17),  // [0x37] Store from ACC to memory byte (8-bit)
    wmh(RegIdImm17),  // [0x38] Store from ACC to memory half (16-bit)
    wmw(RegIdImm17),  // [0x39] Store from ACC to memory word (32-bit)
    wmd(RegIdImm17),  // [0x3A] Store from ACC to memory double (64-bit)

    // Special register based control flow (no ACC clobbering). The target is
    // read out of Rs1, so ACC is untouched and may carry an argument in or a
    // result out. jlr also writes PC + 4 into LR -- overwriting the previous
    // link without complaint, which is why a routine entered this way that calls
    // again has to save LR first; jtr links nothing at all.
    jtr(RegId), // [0x40] Jump to address at register
    jlr(RegId), // [0x41] Jump and link to address at register

    // --- R-Type ---
    // Two shapes in this block. Everything below unless noted takes one
    // register in bits 23..19 and leaves 19 bits unused. The four two-result
    // ops take two, in bits 23..19 and 18..14, and leave 14 unused.
    lda(RegId),  // [0x50] Load ACC from Register
    sta(RegId),  // [0x51] Store ACC into Register
    and(RegId),  // [0x52] Bitwise ACC and Rs1
    or(RegId),   // [0x53] Bitwise ACC or Rs1
    xor(RegId),  // [0x54] Bitwise ACC xor Rs1
    shl(RegId),  // [0x55] Logical/Arithmetic shift left
    shr(RegId),  // [0x56] Logical shift right (unsigned)
    shrs(RegId), // [0x57] Arithmetic shift right (signed)
    add(RegId),  // [0x58] Add Register to ACC
    sub(RegId),  // [0x59] Subtract Register from ACC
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
    mul(RegIdRegId),  // [0x5A] Unsigned multiply (low -> ACC, high -> Rs2; Rs1 kept)
    muls(RegIdRegId), // [0x5B] Signed multiply (low -> ACC, high -> Rs2)
    div(RegIdRegId),  // [0x5C] Unsigned divide (quotient -> ACC, rem -> Rs2)
    divs(RegIdRegId), // [0x5D] Signed divide (quotient -> ACC, rem -> Rs2)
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
    fcld(RegId),     // [0x5E] ACC = f64(unsigned Rs1)
    fclsd(RegId),    // [0x5F] ACC = f64(signed Rs1)
    fcdl(RegId),     // [0x60] ACC = u64(f64 bits in Rs1), truncated, saturating
    fcdls(RegId),    // [0x61] ACC = i64(f64 bits in Rs1), truncated, saturating
    feq(RegIdRegId), // [0x62] ACC = (f64(Rs1) == f64(Rs2)) as 1/0
    flt(RegIdRegId), // [0x63] ACC = (f64(Rs1) <  f64(Rs2)) as 1/0
    fle(RegIdRegId), // [0x64] ACC = (f64(Rs1) <= f64(Rs2)) as 1/0
    fadd(RegId),     // [0x65] ACC = f64(ACC) + f64(Rs1)
    fsub(RegId),     // [0x66] ACC = f64(ACC) - f64(Rs1)
    fmul(RegId),     // [0x67] ACC = f64(ACC) * f64(Rs1)
    fdiv(RegId),     // [0x68] ACC = f64(ACC) / f64(Rs1)

    // LR specific ops. rlr/wlr take the same {register, pre, writeback, imm17}
    // operand as the memory ops, and adjust the register the same way.
    llr(RegId),      // [0xE0] Load LR from register
    slr(RegId),      // [0xE1] Store LR to register
    rlr(RegIdImm17), // [0xE2] Load LR from memory address at register with immediate increment or decrement
    wlr(RegIdImm17), // [0xE3] Write LR to memory address at register with immediate increment or decrement

    // --- Zero-Operand ---
    // No operand fields. zero and not rewrite ACC in place; lpc is the only PC
    // reader and rtl the only return; the module docs cover what rtl tests and
    // what LR means when it holds 0.
    zero, // [0xF0] Zero out ACC (ACC = 0)
    not,  // [0xF1] Bitwise ACC not
    lpc,  // [0xF2] ACC = address of this lpc instruction (PC while it executes)
    rtl,  // [0xF3] Jump to LR and clear it; LR == 0 traps JumpLinkEmpty
    nop,  // [0xFE] PC += 4 and nothing else
    hlt,  // [0xFF] Halt
}

impl Instruction {
    #[inline]
    fn decode_i(word: u32) -> Imm24 {
        // Extract 24-bit immediate (bits 23..0)
        let imm24 = word & 0x00FFFFFF;

        // Sign-extend the 24-bit value to a full 32-bit i32
        // If the 24th bit (sign bit) is 1, this fills the upper bits with 1s.
        (imm24 as i32) << 8 >> 8
    }

    #[inline]
    fn decode_r(word: u32) -> RegId {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        ((word >> 19) & 0x1F) as RegId
    }

    /// Splits the 24-bit operand field of a memory op (and of rlr/wlr) into
    /// four pieces: the 5-bit register index, the pre flag, the writeback flag,
    /// and the 17-bit signed byte count the register is adjusted by.
    ///
    /// The flags are bits 18 and 17, sitting directly under the register field,
    /// which keeps the immediate contiguous in bits 16..0. That placement is
    /// what makes "no immediate, post" encode to all-zero bits below the
    /// register, so a bare memory op keeps the word it has always had. Putting
    /// the flags at bit 0 instead would buy the same information for one more
    /// shift and would break that property.
    #[inline]
    fn decode_ri(word: u32) -> RegIdImm17 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let reg = ((word >> 19) & 0x1F) as u8;

        // Bit 18 is the pre flag, and on its own it means "adjust before the
        // access" rather than after it. It is also what makes bit 17 readable:
        // pre 0 is post, pre 1 splits on the writeback bit below.
        let pre = (word >> 18) & 1 == 1;

        // Bit 17 is the writeback flag, but only when bit 18 asks for it: post
        // always commits the adjustment, so the decoder forces the flag on
        // rather than trusting a bit no post word needs to set.
        let writeback = if pre { (word >> 17) & 1 == 1 } else { true };

        // Extract 17-bit immediate (bits 16..0)
        // 0x0001FFFF is binary 0000_0000_0000_0001_1111_1111_1111_1111 (17 ones)
        let imm17 = word & 0x0001FFFF;

        // Sign-extend the 17-bit value to a full 32-bit i32
        // Shift left by 15 (32 - 17) to put the 17th sign bit at bit 31, then arithmetic shift right
        let offset = ((imm17 as i32) << 15) >> 15;

        (reg, pre, writeback, offset)
    }

    #[inline]
    fn decode_rr(word: u32) -> RegIdRegId {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let rs1 = ((word >> 19) & 0x1F) as RegId;
        let rs2 = ((word >> 14) & 0x1F) as RegId;

        (rs1, rs2)
    }

    /// Decodes a raw 32-bit word from memory into an Instruction.
    #[inline]
    pub fn decode(word: u32) -> Result<Self, Trap> {
        // Extract the 8-bit opcode (bits 31..24)
        let opcode = (word >> 24) as u8;

        match opcode {
            // --- I-Type (8-bit opcode, 24-bit immediate) ---
            0x01 => Ok(Self::ldi(Self::decode_i(word))),
            0x02 => Ok(Self::addi(Self::decode_i(word))),
            0x03 => Ok(Self::subi(Self::decode_i(word))),
            0x04 => Ok(Self::muli(Self::decode_i(word))),
            0x05 => Ok(Self::divi(Self::decode_i(word))),

            // --- Jump I-Type (8-bit opcode, 24-bit immediate) ---
            0x20 => Ok(Self::jez(Self::decode_i(word))),
            0x21 => Ok(Self::jnz(Self::decode_i(word))),
            0x22 => Ok(Self::jgz(Self::decode_i(word))),
            0x23 => Ok(Self::jlz(Self::decode_i(word))),
            0x24 => Ok(Self::jmp(Self::decode_i(word))),
            0x25 => Ok(Self::jlw(Self::decode_i(word))),

            // --- Memory operations (8-bit opcode, 5-bit Rs1, 1-bit pre, 1-bit wb, 17-bit imm) ---
            0x30 => Ok(Self::rmb(Self::decode_ri(word))),
            0x31 => Ok(Self::rmbs(Self::decode_ri(word))),
            0x32 => Ok(Self::rmh(Self::decode_ri(word))),
            0x33 => Ok(Self::rmhs(Self::decode_ri(word))),
            0x34 => Ok(Self::rmw(Self::decode_ri(word))),
            0x35 => Ok(Self::rmws(Self::decode_ri(word))),
            0x36 => Ok(Self::rmd(Self::decode_ri(word))),
            0x37 => Ok(Self::wmb(Self::decode_ri(word))),
            0x38 => Ok(Self::wmh(Self::decode_ri(word))),
            0x39 => Ok(Self::wmw(Self::decode_ri(word))),
            0x3A => Ok(Self::wmd(Self::decode_ri(word))),

            // Special register based control flow (no ACC clobbering)
            0x40 => Ok(Self::jtr(Self::decode_r(word))),
            0x41 => Ok(Self::jlr(Self::decode_r(word))),

            // --- R-Type (one register, except the two-result ops) ---
            0x50 => Ok(Self::lda(Self::decode_r(word))),
            0x51 => Ok(Self::sta(Self::decode_r(word))),
            0x52 => Ok(Self::and(Self::decode_r(word))),
            0x53 => Ok(Self::or(Self::decode_r(word))),
            0x54 => Ok(Self::xor(Self::decode_r(word))),
            0x55 => Ok(Self::shl(Self::decode_r(word))),
            0x56 => Ok(Self::shr(Self::decode_r(word))),
            0x57 => Ok(Self::shrs(Self::decode_r(word))),
            0x58 => Ok(Self::add(Self::decode_r(word))),
            0x59 => Ok(Self::sub(Self::decode_r(word))),
            0x5A => Ok(Self::mul(Self::decode_rr(word))),
            0x5B => Ok(Self::muls(Self::decode_rr(word))),
            0x5C => Ok(Self::div(Self::decode_rr(word))),
            0x5D => Ok(Self::divs(Self::decode_rr(word))),
            0x5E => Ok(Self::fcld(Self::decode_r(word))),
            0x5F => Ok(Self::fclsd(Self::decode_r(word))),
            0x60 => Ok(Self::fcdl(Self::decode_r(word))),
            0x61 => Ok(Self::fcdls(Self::decode_r(word))),
            0x62 => Ok(Self::feq(Self::decode_rr(word))),
            0x63 => Ok(Self::flt(Self::decode_rr(word))),
            0x64 => Ok(Self::fle(Self::decode_rr(word))),
            0x65 => Ok(Self::fadd(Self::decode_r(word))),
            0x66 => Ok(Self::fsub(Self::decode_r(word))),
            0x67 => Ok(Self::fmul(Self::decode_r(word))),
            0x68 => Ok(Self::fdiv(Self::decode_r(word))),

            // LR specific ops
            0xE0 => Ok(Self::llr(Self::decode_r(word))),
            0xE1 => Ok(Self::slr(Self::decode_r(word))),
            0xE2 => Ok(Self::rlr(Self::decode_ri(word))),
            0xE3 => Ok(Self::wlr(Self::decode_ri(word))),

            // --- Zero-Operand ---
            0xF0 => Ok(Self::zero),
            0xF1 => Ok(Self::not),
            0xF2 => Ok(Self::lpc),
            0xF3 => Ok(Self::rtl),
            0xFE => Ok(Self::nop),
            0xFF => Ok(Self::hlt),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(Trap::IllegalInstruction),
        }
    }
}
