// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! --- Arinanto Toy ISA (ArtISA) ---
//! Inspired by TIS-100 and RISC
//!
//! Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
//! Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
//! Instructions are 32-bit wide: 8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op (R-Type)
//!                          or: 8-bit Opcode, 24-bit Immediate (I-Type)
//!
//! Machine state is ACC, r0..r31, PC and SP, all u64. Of those four, SP is the
//! only one no instruction writes: it is set once at init to the top of RAM and
//! nothing moves it. There is no link register -- the return address of a call
//! is ACC's, and the computed jumps are what put it there.
//!
//! Control flow has three shapes and they do not share units or bases:
//!   * JEZ..JMP: 24-bit signed WORD offset, relative to the jump itself.
//!   * JTA: absolute BYTE address taken from ACC.
//!   * JRA: WORD offset taken from ACC, relative to the jump itself.
//!
//! JTA and JRA link: before transferring control, each overwrites ACC with the
//! byte address of the instruction after itself (PC + 4), which is what makes
//! `LDA rRA; JTA` a return. The target is read out of ACC first and the link
//! written second, so ACC cannot also carry an argument into a call -- arguments
//! travel in registers -- and JRA's offset arithmetic, the only part of the two
//! that can fail, runs before the link is written. JTA has nothing to check at
//! all. One slot, overwritten unconditionally: a routine that calls something
//! must save its own incoming link before it does, and a result cannot be handed
//! back in ACC, because the returning jump's link lands there too.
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
//! the address of the LPC instruction itself, LSP gives the initial stack
//! pointer. LPC is what makes position-independent code possible, and its value
//! is the same base the relative jumps count from; `LPC; ADDI #8` was the manual
//! link before the computed jumps linked, and remains the only way to learn an
//! address without being handed a label.
use crate::error::Trap;

// Using a type alias makes the code self-documenting.
// A register index only needs to be 0-31, which fits perfectly in a u8.
pub type RegId = u8;

// A 24-bit immediate fits inside a 32-bit integer.
// We use i32 so it can be sign-extended to 64-bit during execution.
pub type Imm24 = i32;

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

    // Memory operations (R-Type only). Rs1 holds the address, not the data, and
    // multi-byte accesses must be aligned to their own width or the VM traps
    // MisalignedAccess: byte 1, half 2, word 4, double 8. The width comes from
    // the opcode, so the matching alignment is the programmer's to keep.
    RMB(RegId),  // [0x30] Read memory byte (8-bit) to ACC
    RMBS(RegId), // [0x31] Read memory byte (8-bit) to ACC sign extended
    RMH(RegId),  // [0x32] Read memory half (16-bit) to ACC
    RMHS(RegId), // [0x33] Read memory half (16-bit) to ACC sign extended
    RMW(RegId),  // [0x34] Read memory word (32-bit) to ACC
    RMWS(RegId), // [0x35] Read memory word (32-bit) to ACC sign extended
    RMD(RegId),  // [0x36] Read memory double (64-bit) to ACC
    WMB(RegId),  // [0x37] Store from ACC to memory byte (8-bit)
    WMH(RegId),  // [0x38] Store from ACC to memory half (16-bit)
    WMW(RegId),  // [0x39] Store from ACC to memory word (32-bit)
    WMD(RegId),  // [0x3A] Store from ACC to memory double (64-bit)

    // Special register based control flow (no ACC clobbering)
    CAL(RegId), // [0x40] Jump to address in register and push to SP
    JLP(RegId), // [0x41] Jump link to address in register and update LR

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

    // --- Zero-Operand ---
    // No operand fields. JTA/JRA are the two computed jumps and both link,
    // LPC/LSP the two machine-register reads; the module docs cover their units,
    // what the link writes into ACC, and why nothing else can write SP.
    ZERO, // [0xF0] Zero out ACC (ACC = 0)
    NOT,  // [0xF1] Bitwise ACC NOT
    JTA,  // [0xF2] Jump to the absolute byte address in ACC; ACC = next address
    JRA,  // [0xF3] Jump by ACC words, relative to this JRA; ACC = next address
    LPC,  // [0xF4] ACC = address of this LPC instruction (PC while it executes)
    LSP,  // [0xF5] ACC = SP
    RET,  // [0xF6] Return to where SP is pointing
    LLR,  // [0xF7] ACC = LR
    JLR,  // [0xF8] Jump to address in LR without clobbering ACC
    NOP,  // [0xFE] No-op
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

            // --- Memory operations (8-bit opcode, 5-bit Rs1, 19-bit unused) ---
            0x30 => Ok(Self::RMB(Self::decode_r(word))),
            0x31 => Ok(Self::RMBS(Self::decode_r(word))),
            0x32 => Ok(Self::RMH(Self::decode_r(word))),
            0x33 => Ok(Self::RMHS(Self::decode_r(word))),
            0x34 => Ok(Self::RMW(Self::decode_r(word))),
            0x35 => Ok(Self::RMWS(Self::decode_r(word))),
            0x36 => Ok(Self::RMD(Self::decode_r(word))),
            0x37 => Ok(Self::WMB(Self::decode_r(word))),
            0x38 => Ok(Self::WMH(Self::decode_r(word))),
            0x39 => Ok(Self::WMW(Self::decode_r(word))),
            0x3A => Ok(Self::WMD(Self::decode_r(word))),

            // Special register based control flow (no ACC clobbering)
            0x40 => Ok(Self::CAL(Self::decode_r(word))),
            0x41 => Ok(Self::JLP(Self::decode_r(word))),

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

            // --- Zero-Operand ---
            0xF0 => Ok(Self::ZERO),
            0xF1 => Ok(Self::NOT),
            0xF2 => Ok(Self::JTA),
            0xF3 => Ok(Self::JRA),
            0xF4 => Ok(Self::LPC),
            0xF5 => Ok(Self::LSP),
            0xF6 => Ok(Self::RET),
            0xF7 => Ok(Self::LLR),
            0xF8 => Ok(Self::JLR),
            0xFE => Ok(Self::NOP),
            0xFF => Ok(Self::HLT),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(Trap::IllegalInstruction),
        }
    }
}
