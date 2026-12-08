// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! --- Arinanto Toy ISA (ArtISA) ---
//! Inspired by TIS-100 and RISC
//!
//! Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
//! Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
//! Instructions are 32-bit wide: 8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op (R-Type)
//!                          or: 8-bit Opcode, 24-bit Immediate (I-Type)
//!                          or: 8-bit Opcode, 5-bit Rs1, 1-bit pre/post, 18-bit Immediate
//!                              (memory ops and the two LR memory ops)
//!
//! Machine state is ACC, r0..r31, PC, SP and LR, all u64. SP starts at the top
//! of RAM and only CAL and RET move it, 8 bytes per call and per return. LR
//! starts at 0 and only JLP writes it, with `PC + 4`; JLR erases it again, so 0
//! means "no pending link" -- a value JLP can never produce, because a fetched
//! PC is at least 0 and `PC + 4` is therefore at least 4.
//!
//! Control flow has five shapes. The first three do not share units or bases:
//!   * JEZ..JMP: 24-bit signed WORD offset, relative to the jump itself.
//!   * JTA: absolute BYTE address taken from ACC.
//!   * JRA: WORD offset taken from ACC, relative to the jump itself.
//! and the last two are the calls, which differ only in where the link lives:
//!   * CAL/RET: the return address goes on the stack at SP, off by 8 each way.
//!   * JLP/JLR: the return address goes in LR, which JLR then erases.
//!
//! JTA and JRA also link: before transferring control, each overwrites ACC with
//! the byte address of the instruction after itself (PC + 4), which is what
//! makes `LDA rRA; JTA` a return. The target is read out of ACC first and the
//! link written second, so ACC cannot also carry an argument into a call --
//! arguments travel in registers -- and JRA's offset arithmetic, the only part
//! of the two that can fail, runs before the link is written. JTA has nothing to
//! check at all. One slot, overwritten unconditionally: a routine that calls
//! something must save its own incoming link before it does, and a result cannot
//! be handed back in ACC, because the returning jump's link lands there too.
//! CAL/RET and JLP/JLR are the alternatives that do not have those two limits:
//! their target comes from a register, so ACC is free to carry an argument in
//! and a result out, and neither clobbers ACC at all.
//!
//! The three link mechanisms are not equally safe, and the difference is what
//! each can detect. RET traps `ReturnToEmptyStack` when SP is at the top of RAM,
//! JLR traps `JumpLinkEmpty` when LR is 0, and the JTA/JRA link has no such state
//! to test -- a clobbered slot is simply a wrong jump on the next return. CAL and
//! RET nest to any depth because the stack does; LR is one slot, so a routine
//! reached by JLP that calls anything must stash LR itself first.
//!
//! Only JTA can leave a memory region, being the only absolute one. The ISA does
//! not say when PC advances or what it holds while an instruction runs; that is
//! the VM's step contract, documented at the top of `src/cpu.rs`. It holds the
//! address of the instruction being executed, which is why a relative jump and
//! `LPC` can both count from it with no bias.
//!
//! Executable memory is not a special case: the instruction word is read through
//! the same region-tagged path as any load, so PC may point into RAM. That path
//! also applies the same alignment rule -- a 4-byte access on a multiple of 4 --
//! so a fetch at an address that is not word-aligned traps `MisalignedAccess`
//! before anything is decoded. ROM (region 0x00) rejects stores, so a program's
//! own image is immutable; RAM does not, which is the only reason self-modifying
//! code is possible.
//!
//! Two zero-operand instructions read a machine register into ACC: LPC gives
//! the address of the LPC instruction itself, LSP gives the current stack
//! pointer. LPC is what makes position-independent code possible, and its value
//! is the same base the relative jumps count from; `LPC; ADDI #8` was the manual
//! link before the computed jumps linked, and remains the only way to learn an
//! address without being handed a label. LLR is the third reader, giving LR.
//! HLT stops the run; NOP is the identity, one word of PC for nothing, which is
//! what makes a patched-out instruction cheap to leave in place.
use crate::error::Trap;

// Using a type alias makes the code self-documenting.
// A register index only needs to be 0-31, which fits perfectly in a u8.
pub type RegId = u8;

// A 24-bit immediate fits inside a 32-bit integer.
// We use i32 so it can be sign-extended to 64-bit during execution.
pub type Imm24 = i32;

// Technically the same as Imm24.
// The label here just because it's not confusing.
pub type Imm18 = i32;

// The memory operand: register, then which side of the access the register is
// adjusted on, then the byte count it is adjusted by. `false` is post (access at
// the register, then move it), `true` is pre (move the register, then access at
// it). Three pieces in one 24-bit field, which is why this is still a tuple of
// three rather than a struct with a name nobody would type twice.
pub type RegIdImm18 = (RegId, bool, Imm18);

#[derive(Debug, Clone, PartialEq)]
pub enum Instruction {
    // --- I-Type (8-bit Opcode, 24-bit Immediate) ---
    // Note: A 24-bit immediate can only hold values from -8,388,608 to 8,388,607.
    // To load a full 64-bit value, the assembler must use a pseudo-instruction
    // (e.g., multiple LDI shifts/adds), but the decoded VM instruction only holds i32.
    LDI(Imm24),  // [0x01] Load Immediate into ACC (sign-extended to 64-bit)
    ADDI(Imm24), // [0x02] Wrapping add Immediate to ACC
    SUBI(Imm24), // [0x03] Wrapping subtract Immediate from ACC
    MULI(Imm24), // [0x04] Wrapping multiply Immediate with ACC
    DIVI(Imm24), // [0x05] Wrapping divide ACC by Immediate

    // Jump targets are also 24-bit immediates
    JEZ(Imm24), // [0x20] Jump relative word if ACC == 0
    JNZ(Imm24), // [0x21] Jump relative word if ACC != 0
    JGZ(Imm24), // [0x22] Jump relative word if ACC > 0
    JLZ(Imm24), // [0x23] Jump relative word if ACC < 0
    JMP(Imm24), // [0x24] Unconditional Jump relative word
    JLW(Imm24), // [0x25] Jump link immediate relative word

    // Memory operations (R-Type only). Rs1 holds the address, not the data, and
    // multi-byte accesses must be aligned to their own width or the VM traps
    // MisalignedAccess: byte 1, half 2, word 4, double 8. The width comes from
    // the opcode, so the matching alignment is the programmer's to keep.
    // Each memory operation carries a register, a pre/post flag and a signed
    // 18-bit immediate. The flag says which side of the access the register is
    // adjusted on: post (0) accesses at the register and moves it afterwards,
    // pre (1) moves it first and accesses where it now points. A pre-decrement
    // store is therefore a one-instruction push, and a post-increment load is a
    // one-instruction walk. Flag 0 with an immediate of 0 is the plain case, and
    // it is the same word a bare memory op has always encoded to.
    RMB(RegIdImm18),  // [0x30] Read memory byte (8-bit) to ACC
    RMBS(RegIdImm18), // [0x31] Read memory byte (8-bit) to ACC sign extended
    RMH(RegIdImm18),  // [0x32] Read memory half (16-bit) to ACC
    RMHS(RegIdImm18), // [0x33] Read memory half (16-bit) to ACC sign extended
    RMW(RegIdImm18),  // [0x34] Read memory word (32-bit) to ACC
    RMWS(RegIdImm18), // [0x35] Read memory word (32-bit) to ACC sign extended
    RMD(RegIdImm18),  // [0x36] Read memory double (64-bit) to ACC
    WMB(RegIdImm18),  // [0x37] Store from ACC to memory byte (8-bit)
    WMH(RegIdImm18),  // [0x38] Store from ACC to memory half (16-bit)
    WMW(RegIdImm18),  // [0x39] Store from ACC to memory word (32-bit)
    WMD(RegIdImm18),  // [0x3A] Store from ACC to memory double (64-bit)

    // Special register based control flow (no ACC clobbering). The target is
    // read out of Rs1, so ACC is untouched and may carry an argument in or a
    // result out -- the two limits the JTA/JRA link imposes. CAL pushes PC + 4
    // onto the stack at SP and traps OutOfBoundAccess if that write leaves RAM;
    // JLP writes PC + 4 into LR instead, overwriting the previous link without
    // complaint.
    JTR(RegId), // [0x40] Jump to address at register
    JLR(RegId), // [0x41] Jump and link to address at register

    // --- R-Type (8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op) ---
    LDA(RegId),  // [0x50] Load ACC from Register
    STA(RegId),  // [0x51] Store ACC into Register
    AND(RegId),  // [0x52] Bitwise ACC AND Rs1
    OR(RegId),   // [0x53] Bitwise ACC OR Rs1
    XOR(RegId),  // [0x54] Bitwise ACC XOR Rs1
    SHL(RegId),  // [0x55] Logical/Arithmetic shift left
    SHR(RegId),  // [0x56] Logical shift right (unsigned)
    SHRS(RegId), // [0x57] Arithmetic shift right (signed)
    ADD(RegId),  // [0x58] Add Register to ACC
    SUB(RegId),  // [0x59] Subtract Register from ACC
    MUL(RegId),  // [0x5A] Unsigned multiply (low -> ACC, high -> Rs1)
    MULS(RegId), // [0x5B] Signed multiply (low -> ACC, high -> Rs1)
    DIV(RegId),  // [0x5C] Unsigned divide (quotient -> ACC, rem -> Rs1)
    DIVS(RegId), // [0x5D] Signed divide (quotient -> ACC, rem -> Rs1)

    // LR specific ops. RLR/WLR take the same {register, pre/post, imm18} operand
    // as the memory ops, and adjust the register the same way.
    LLR(RegId),     // [0xE0] Load LR from register
    SLR(RegId),     // [0xE1] Store LR to register
    RLR(RegIdImm18), // [0xE2] Load LR from memory address at register with immediate increment or decrement
    WLR(RegIdImm18), // [0xE3] Write LR to memory address at register with immediate increment or decrement

    // --- Zero-Operand ---
    // No operand fields. JTA/JRA are the two computed jumps and both link,
    // LPC/LSP/LLR the three machine-register reads; the module docs cover their
    // units, what the link writes into ACC, and what moves SP and LR.
    ZERO, // [0xF0] Zero out ACC (ACC = 0)
    NOT,  // [0xF1] Bitwise ACC NOT
    LPC,  // [0xF2] ACC = address of this LPC instruction (PC while it executes)
    RTL,  // [0xF3] Return to link register and clear it
    NOP,  // [0xFE] PC += 4 and nothing else
    HLT,  // [0xFF] Halt
}

impl Instruction {
    fn decode_i(word: u32) -> i32 {
        // Extract 24-bit immediate (bits 23..0)
        let imm24 = word & 0x00FFFFFF;

        // Sign-extend the 24-bit value to a full 32-bit i32
        // If the 24th bit (sign bit) is 1, this fills the upper bits with 1s.
        (imm24 as i32) << 8 >> 8
    }

    fn decode_r(word: u32) -> u8 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        ((word >> 19) & 0x1F) as u8
    }

    /// Splits the 24-bit operand field of a memory op (and of RLR/WLR) into
    /// three pieces: the 5-bit register index, the pre/post flag, and the
    /// 18-bit signed byte count the register is adjusted by.
    ///
    /// The flag is bit 18, sitting directly under the register field, which
    /// keeps the immediate contiguous in bits 17..0. That placement is what
    /// makes "no immediate, post" encode to all-zero bits below the register,
    /// so a bare memory op keeps the word it has always had. Putting the flag
    /// at bit 0 instead would buy the same information for one more shift and
    /// would break that property.
    fn decode_ri(word: u32) -> RegIdImm18 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let reg = ((word >> 19) & 0x1F) as u8;

        // Bit 18 is the pre/post flag: 0 adjusts after the access, 1 before it.
        let pre = (word >> 18) & 1 == 1;

        // Extract 18-bit immediate (bits 17..0)
        // 0x0003FFFF is binary 0000_0000_0000_0011_1111_1111_1111_1111 (18 ones)
        let imm18 = word & 0x0003FFFF;

        // Sign-extend the 18-bit value to a full 32-bit i32
        // Shift left by 14 (32 - 18) to put the 18th sign bit at bit 31, then arithmetic shift right
        let offset = ((imm18 as i32) << 14) >> 14;

        (reg, pre, offset)
    }

    /// Decodes a raw 32-bit word from memory into an Instruction.
    pub fn decode(word: u32) -> Result<Self, Trap> {
        // Extract the 8-bit opcode (bits 31..24)
        let opcode = (word >> 24) as u8;

        match opcode {
            // --- I-Type (8-bit opcode, 24-bit immediate) ---
            0x01 => Ok(Self::LDI(Self::decode_i(word))),
            0x02 => Ok(Self::ADDI(Self::decode_i(word))),
            0x03 => Ok(Self::SUBI(Self::decode_i(word))),
            0x04 => Ok(Self::MULI(Self::decode_i(word))),
            0x05 => Ok(Self::DIVI(Self::decode_i(word))),

            // --- Jump I-Type (8-bit opcode, 24-bit immediate) ---
            0x20 => Ok(Self::JEZ(Self::decode_i(word))),
            0x21 => Ok(Self::JNZ(Self::decode_i(word))),
            0x22 => Ok(Self::JGZ(Self::decode_i(word))),
            0x23 => Ok(Self::JLZ(Self::decode_i(word))),
            0x24 => Ok(Self::JMP(Self::decode_i(word))),
            0x25 => Ok(Self::JLW(Self::decode_i(word))),

            // --- Memory operations (8-bit opcode, 5-bit Rs1, 1-bit pre/post, 18-bit imm) ---
            0x30 => Ok(Self::RMB(Self::decode_ri(word))),
            0x31 => Ok(Self::RMBS(Self::decode_ri(word))),
            0x32 => Ok(Self::RMH(Self::decode_ri(word))),
            0x33 => Ok(Self::RMHS(Self::decode_ri(word))),
            0x34 => Ok(Self::RMW(Self::decode_ri(word))),
            0x35 => Ok(Self::RMWS(Self::decode_ri(word))),
            0x36 => Ok(Self::RMD(Self::decode_ri(word))),
            0x37 => Ok(Self::WMB(Self::decode_ri(word))),
            0x38 => Ok(Self::WMH(Self::decode_ri(word))),
            0x39 => Ok(Self::WMW(Self::decode_ri(word))),
            0x3A => Ok(Self::WMD(Self::decode_ri(word))),

            // Special register based control flow (no ACC clobbering)
            0x40 => Ok(Self::JTR(Self::decode_r(word))),
            0x41 => Ok(Self::JLR(Self::decode_r(word))),

            // --- R-Type (8-bit opcode, 5-bit Rs1, 19-bit unused) ---
            0x50 => Ok(Self::LDA(Self::decode_r(word))),
            0x51 => Ok(Self::STA(Self::decode_r(word))),
            0x52 => Ok(Self::AND(Self::decode_r(word))),
            0x53 => Ok(Self::OR(Self::decode_r(word))),
            0x54 => Ok(Self::XOR(Self::decode_r(word))),
            0x55 => Ok(Self::SHL(Self::decode_r(word))),
            0x56 => Ok(Self::SHR(Self::decode_r(word))),
            0x57 => Ok(Self::SHRS(Self::decode_r(word))),
            0x58 => Ok(Self::ADD(Self::decode_r(word))),
            0x59 => Ok(Self::SUB(Self::decode_r(word))),
            0x5A => Ok(Self::MUL(Self::decode_r(word))),
            0x5B => Ok(Self::MULS(Self::decode_r(word))),
            0x5C => Ok(Self::DIV(Self::decode_r(word))),
            0x5D => Ok(Self::DIVS(Self::decode_r(word))),

            // LR specific ops
            0xE0 => Ok(Self::LLR(Self::decode_r(word))),
            0xE1 => Ok(Self::SLR(Self::decode_r(word))),
            0xE2 => Ok(Self::RLR(Self::decode_ri(word))),
            0xE3 => Ok(Self::WLR(Self::decode_ri(word))),

            // --- Zero-Operand ---
            0xF0 => Ok(Self::ZERO),
            0xF1 => Ok(Self::NOT),
            0xF4 => Ok(Self::LPC),
            0xF5 => Ok(Self::RTL),
            0xFE => Ok(Self::NOP),
            0xFF => Ok(Self::HLT),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(Trap::IllegalInstruction),
        }
    }
}
