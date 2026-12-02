//! --- Arinanto Toy ISA (ArtISA) ---
//! Inspired by TIS-100 and RISC
//!
//! Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
//! Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
//! Instructions are 32-bit wide: 8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op (R-Type)
//!                          or: 8-bit Opcode, 24-bit Immediate (I-Type)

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
    ADDI(Imm24), // [0x02] Add Immediate to ACC
    SUBI(Imm24), // [0x03] Subtract Immediate from ACC
    MULI(Imm24), // [0x04] Multiply Immediate with ACC (traps/flags if overflow)
    DIVI(Imm24), // [0x05] Divide ACC by Immediate (remainder discarded)

    // Jump targets are also 24-bit immediates (usually relative offsets)
    JEZ(Imm24), // [0x20] Jump if ACC == 0
    JNZ(Imm24), // [0x21] Jump if ACC != 0
    JGZ(Imm24), // [0x22] Jump if ACC > 0
    JLZ(Imm24), // [0x23] Jump if ACC < 0
    JMP(Imm24), // [0x24] Unconditional Jump

    // --- R-Type (8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op) ---
    LDA(RegId),   // [0x50] Load ACC from Register (e.g., LDA 0 for R0)
    STA(RegId),   // [0x51] Store ACC into Register
    READ(RegId),  // [0x52] Read ACC from Memory address stored in Register
    WRITE(RegId), // [0x53] Write ACC to Memory address stored in Register
    AND(RegId),   // [0x54] Bitwise ACC AND Rs1
    OR(RegId),    // [0x55] Bitwise ACC OR Rs1
    XOR(RegId),   // [0x56] Bitwise ACC XOR Rs1
    SHL(RegId),   // [0x57] Bitwise ACC shift left Rs1 times
    SHR(RegId),   // [0x58] Bitwise ACC shift right Rs1 times
    ADD(RegId),   // [0x59] Add Register to ACC
    SUB(RegId),   // [0x5A] Subtract Register from ACC
    MUL(RegId),   // [0x5B] Multiply Register with ACC.
    // low part stored in ACC, high part overwrite Rs1
    DIV(RegId), // [0x5C] Divide ACC by Register
    // result stored in ACC, remainder overwrite Rs1

    // --- Zero-Operand ---
    ZERO, // [0xF0] Zero out ACC (ACC = 0)
    NOT,  // [0xF1] Bitwise ACC NOT
    HLT,  // [0xFF] Halt
}

impl Instruction {
    /// Decodes a raw 32-bit word from memory into an Instruction.
    pub fn decode(word: u32) -> Self {
        // Extract the 8-bit opcode (bits 31..24)
        let opcode = (word >> 24) as u8;

        match opcode {
            // --- I-Type Examples (8-bit opcode, 24-bit immediate) ---
            0x01 => {
                // Extract 24-bit immediate (bits 23..0)
                let imm24 = word & 0x00FFFFFF;
                // Sign-extend the 24-bit value to a full 32-bit i32
                // If the 24th bit (sign bit) is 1, this fills the upper bits with 1s.
                let sign_extended_imm = (imm24 as i32) << 8 >> 8;
                Instruction::LDI(sign_extended_imm)
            }
            0x02 => {
                let imm24 = (word & 0x00FFFFFF) as i32;
                let sign_extended_imm = imm24 << 8 >> 8;
                Instruction::ADDI(sign_extended_imm)
            }
            0x24 => {
                // Example opcode for JMP
                let imm24 = (word & 0x00FFFFFF) as i32;
                Instruction::JMP(imm24 << 8 >> 8)
            }

            // --- R-Type Examples (8-bit opcode, 5-bit Rs1, 19-bit unused) ---
            0x50 => {
                // Extract 5-bit register index (bits 23..19)
                // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
                let rs1 = ((word >> 19) & 0x1F) as u8;
                Instruction::LDA(rs1)
            }
            0x5B => {
                let rs1 = ((word >> 19) & 0x1F) as u8;
                Instruction::MUL(rs1)
            }

            // --- Zero-Operand ---
            0xF0 => Instruction::ZERO,
            0xF1 => Instruction::NOT,
            0xFF => Instruction::HLT,

            // Fallback for unimplemented or invalid opcodes
            _ => panic!("Unknown opcode: 0x{:02X}", opcode),
        }
    }
}
