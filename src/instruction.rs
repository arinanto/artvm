// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! --- Arinanto Toy ISA (ArtISA) ---
//! Inspired by TIS-100 and RISC
//!
//! Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
//! Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
//! Instructions are 32-bit wide: 8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op (R-Type)
//!                          or: 8-bit Opcode, 24-bit Immediate (I-Type)
use crate::error::InstructionError;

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

    // Memory operations (R-Type only)
    RMB(RegId),  // [0x30] Read memory byte (8-bit) to ACC
    RMBS(RegId), // [0x31] Read memory byte (8-bit) to ACC sign extended
    RMH(RegId),  // [0x32] Read memory half (16-bit) to ACC
    RMHS(RegId), // [0x33] Read memory half (16-bit) to ACC sign extended
    RMW(RegId),  // [0x34] Read memory word (32-bit) to ACC
    RMWS(RegId), // [0x35] Read memory word (32-bit) to ACC sign extended
    RMD(RegId),  // [0x36] Read memory double (64-bit) to ACC
    SMB(RegId),  // [0x37] Store from ACC to memory byte (8-bit)
    SMH(RegId),  // [0x38] Store from ACC to memory half (16-bit)
    SMW(RegId),  // [0x39] Store from ACC to memory word (32-bit)
    SMD(RegId),  // [0x3A] Store from ACC to memory double (64-bit)

    // --- R-Type (8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op) ---
    LDA(RegId), // [0x50] Load ACC from Register (e.g., LDA 0 for R0)
    STA(RegId), // [0x51] Store ACC into Register
    AND(RegId), // [0x52] Bitwise ACC AND Rs1
    OR(RegId),  // [0x53] Bitwise ACC OR Rs1
    XOR(RegId), // [0x54] Bitwise ACC XOR Rs1
    SHL(RegId), // [0x55] Bitwise ACC shift left Rs1 times
    SHR(RegId), // [0x56] Bitwise ACC shift right Rs1 times
    ADD(RegId), // [0x57] Add Register to ACC
    SUB(RegId), // [0x58] Subtract Register from ACC
    MUL(RegId), // [0x59] Multiply Register with ACC.
    // low part stored in ACC, high part overwrite Rs1
    DIV(RegId), // [0x5A] Divide ACC by Register
    // result stored in ACC, remainder overwrite Rs1

    // --- Zero-Operand ---
    ZERO, // [0xF0] Zero out ACC (ACC = 0)
    NOT,  // [0xF1] Bitwise ACC NOT
    JTA,  // [0xF2] Jump to absolute address on ACC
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
    pub fn decode(word: u32) -> Result<Self, InstructionError> {
        // Extract the 8-bit opcode (bits 31..24)
        let opcode = (word >> 24) as u8;

        match opcode {
            // --- I-Type (8-bit opcode, 24-bit immediate) ---
            0x01 => Ok(Instruction::LDI(Instruction::decode_i(word))),
            0x02 => Ok(Instruction::ADDI(Instruction::decode_i(word))),
            0x03 => Ok(Instruction::SUBI(Instruction::decode_i(word))),
            0x04 => Ok(Instruction::MULI(Instruction::decode_i(word))),
            0x05 => Ok(Instruction::DIVI(Instruction::decode_i(word))),

            // --- Jump I-Type (8-bit opcode, 24-bit immediate) ---
            0x20 => Ok(Instruction::JEZ(Instruction::decode_i(word))),
            0x21 => Ok(Instruction::JNZ(Instruction::decode_i(word))),
            0x22 => Ok(Instruction::JGZ(Instruction::decode_i(word))),
            0x23 => Ok(Instruction::JLZ(Instruction::decode_i(word))),
            0x24 => Ok(Instruction::JMP(Instruction::decode_i(word))),

            // --- Memory operations (8-bit opcode, 5-bit Rs1, 19-bit unused) ---
            0x30 => Ok(Instruction::RMB(Instruction::decode_r(word))),
            0x31 => Ok(Instruction::RMBS(Instruction::decode_r(word))),
            0x32 => Ok(Instruction::RMH(Instruction::decode_r(word))),
            0x33 => Ok(Instruction::RMHS(Instruction::decode_r(word))),
            0x34 => Ok(Instruction::RMW(Instruction::decode_r(word))),
            0x35 => Ok(Instruction::RMWS(Instruction::decode_r(word))),
            0x36 => Ok(Instruction::RMD(Instruction::decode_r(word))),
            0x37 => Ok(Instruction::SMB(Instruction::decode_r(word))),
            0x38 => Ok(Instruction::SMH(Instruction::decode_r(word))),
            0x39 => Ok(Instruction::SMW(Instruction::decode_r(word))),
            0x3A => Ok(Instruction::SMD(Instruction::decode_r(word))),

            // --- R-Type (8-bit opcode, 5-bit Rs1, 19-bit unused) ---
            0x50 => Ok(Instruction::LDA(Instruction::decode_r(word))),
            0x51 => Ok(Instruction::STA(Instruction::decode_r(word))),
            0x52 => Ok(Instruction::AND(Instruction::decode_r(word))),
            0x53 => Ok(Instruction::OR(Instruction::decode_r(word))),
            0x54 => Ok(Instruction::XOR(Instruction::decode_r(word))),
            0x55 => Ok(Instruction::SHL(Instruction::decode_r(word))),
            0x56 => Ok(Instruction::SHR(Instruction::decode_r(word))),
            0x57 => Ok(Instruction::ADD(Instruction::decode_r(word))),
            0x58 => Ok(Instruction::SUB(Instruction::decode_r(word))),
            0x59 => Ok(Instruction::MUL(Instruction::decode_r(word))),
            0x5A => Ok(Instruction::DIV(Instruction::decode_r(word))),

            // --- Zero-Operand ---
            0xF0 => Ok(Instruction::ZERO),
            0xF1 => Ok(Instruction::NOT),
            0xF2 => Ok(Instruction::JTA),
            0xFF => Ok(Instruction::HLT),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(InstructionError::DecodeError { word }),
        }
    }
}
