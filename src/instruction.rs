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
            0x37 => Ok(Self::SMB(Self::decode_r(word))),
            0x38 => Ok(Self::SMH(Self::decode_r(word))),
            0x39 => Ok(Self::SMW(Self::decode_r(word))),
            0x3A => Ok(Self::SMD(Self::decode_r(word))),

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
            0xFF => Ok(Self::HLT),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(InstructionError::DecodeError { word }),
        }
    }

    fn encode_i(opcode: u8, imm: Imm24) -> u32 {
        ((opcode as u32) << 24) | ((imm as u32) & 0x00FF_FFFF)
    }

    fn encode_r(opcode: u8, rs1: RegId) -> u32 {
        ((opcode as u32) << 24) | (((rs1 as u32) & 0x1F) << 19)
    }

    pub fn encode(&self) -> [u8; 4] {
        let word = match *self {
            // I-Type
            Self::LDI(imm) => Self::encode_i(0x01, imm),
            Self::ADDI(imm) => Self::encode_i(0x02, imm),
            Self::SUBI(imm) => Self::encode_i(0x03, imm),
            Self::MULI(imm) => Self::encode_i(0x04, imm),
            Self::DIVI(imm) => Self::encode_i(0x05, imm),

            // Jump I-Type
            Self::JEZ(imm) => Self::encode_i(0x20, imm),
            Self::JNZ(imm) => Self::encode_i(0x21, imm),
            Self::JGZ(imm) => Self::encode_i(0x22, imm),
            Self::JLZ(imm) => Self::encode_i(0x23, imm),
            Self::JMP(imm) => Self::encode_i(0x24, imm),

            // Memory Operations
            Self::RMB(r) => Self::encode_r(0x30, r),
            Self::RMBS(r) => Self::encode_r(0x31, r),
            Self::RMH(r) => Self::encode_r(0x32, r),
            Self::RMHS(r) => Self::encode_r(0x33, r),
            Self::RMW(r) => Self::encode_r(0x34, r),
            Self::RMWS(r) => Self::encode_r(0x35, r),
            Self::RMD(r) => Self::encode_r(0x36, r),
            Self::SMB(r) => Self::encode_r(0x37, r),
            Self::SMH(r) => Self::encode_r(0x38, r),
            Self::SMW(r) => Self::encode_r(0x39, r),
            Self::SMD(r) => Self::encode_r(0x3A, r),

            // R-Type
            Self::LDA(r) => Self::encode_r(0x50, r),
            Self::STA(r) => Self::encode_r(0x51, r),
            Self::AND(r) => Self::encode_r(0x52, r),
            Self::OR(r) => Self::encode_r(0x53, r),
            Self::XOR(r) => Self::encode_r(0x54, r),
            Self::SHL(r) => Self::encode_r(0x55, r),
            Self::SHR(r) => Self::encode_r(0x56, r),
            Self::SHRS(r) => Self::encode_r(0x57, r),
            Self::ADD(r) => Self::encode_r(0x58, r),
            Self::SUB(r) => Self::encode_r(0x59, r),
            Self::MUL(r) => Self::encode_r(0x5A, r),
            Self::MULS(r) => Self::encode_r(0x5B, r),
            Self::DIV(r) => Self::encode_r(0x5C, r),
            Self::DIVS(r) => Self::encode_r(0x5D, r),

            // Zero-Operand
            Self::ZERO => 0xF0 << 24,
            Self::NOT => 0xF1 << 24,
            Self::JTA => 0xF2 << 24,
            Self::HLT => 0xFF << 24,
        };
        word.to_le_bytes()
    }
}
