// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use std::fmt;

use crate::error::Trap;
use crate::instruction::Instruction;
use crate::instruction::RegId;
use crate::memory::Memory;

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct Cpu<'a> {
    acc: u64,               // The Accumulator
    registers: [u64; 32],   // R0 to R31
    memory: &'a mut Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,                // Program Counter (instruction pointer)
    sp: u64,                // Stack Pointer (not used for now)
    halted: bool,           // Flag to stop the execution loop
}

impl<'a> Cpu<'a> {
    pub fn init(memory: &'a mut Memory) -> Self {
        Cpu {
            acc: 0,             // The Accumulator
            registers: [0; 32], // R0 to R31
            memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
            pc: 0,  // Program Counter (instruction pointer)
            sp: 0,  // Stack Pointer (not used for now)
            halted: true, // Flag to stop the execution loop
        }
    }

    fn acc_i64(&self) -> i64 {
        self.acc as i64
    }

    fn reg_i64(&self, id: RegId) -> i64 {
        self.registers[id as usize] as i64
    }

    fn jump_relative_if(&mut self, condition: bool, imm: i32) -> Result<(), Trap> {
        if !condition {
            return Ok(());
        }

        let cur_pc = self.pc.checked_sub(4).unwrap(); // Negative 4 because PC is advanced by fetch stage let error here because unlikely to happen since fetch already advances
        let jmp_byte = (imm as i64) * 4; // Jump one word at a time (imm is word not bytes)

        self.pc = cur_pc
            .checked_add_signed(jmp_byte)
            .ok_or(Trap::JumpRelativeToBeyondAddress {
                pc: cur_pc,
                jump: jmp_byte,
            })?;

        Ok(())
    }

    fn fetch_u32(&mut self) -> Result<u32, Trap> {
        let bytes = self.memory.read(self.pc, 4)?;

        // Safe because `.get(pc..pc + 4)` guarantees a slice of length 4
        let array: [u8; 4] = bytes.try_into().unwrap();

        self.pc += 4;
        Ok(u32::from_le_bytes(array))
    }

    fn step(&mut self) -> Result<(), Trap> {
        if self.halted {
            return Ok(());
        }

        let word = self.fetch_u32()?;
        let instruction = Instruction::decode(word).map_err(|err| Trap::IllegalInstruction {
            pc: self.pc - 4,
            word,
            err,
        })?;

        match instruction {
            Instruction::LDI(imm) => {
                self.acc = imm as u64;
                Ok(())
            }
            Instruction::ADDI(imm) => {
                self.acc = self.acc.wrapping_add(imm as u64);
                Ok(())
            }
            Instruction::SUBI(imm) => {
                self.acc = self.acc.wrapping_sub(imm as u64);
                Ok(())
            }
            Instruction::MULI(imm) => {
                self.acc = self.acc.wrapping_mul(imm as u64);
                Ok(())
            }
            Instruction::DIVI(imm) => {
                if imm == 0 {
                    self.acc = 0 // AArch64 style zero on div by zero
                } else {
                    self.acc = self.acc_i64().wrapping_div(imm as i64) as u64;
                }
                Ok(())
            }
            Instruction::JEZ(imm) => self.jump_relative_if(self.acc == 0, imm),
            Instruction::JNZ(imm) => self.jump_relative_if(self.acc != 0, imm),
            Instruction::JGZ(imm) => self.jump_relative_if(self.acc_i64() > 0, imm),
            Instruction::JLZ(imm) => self.jump_relative_if(self.acc_i64() < 0, imm),
            Instruction::JMP(imm) => self.jump_relative_if(true, imm),
            Instruction::LDA(reg_id) => {
                self.acc = self.registers[reg_id as usize];
                Ok(())
            }
            Instruction::STA(reg_id) => {
                self.registers[reg_id as usize] = self.acc;
                Ok(())
            }
            Instruction::ZERO => {
                self.acc = 0;
                Ok(())
            }
            Instruction::JTA => {
                self.pc = self.acc;
                Ok(())
            }
            Instruction::HLT => {
                self.halted = true;
                Ok(())
            }
            _ => Err(Trap::UnimplementedFeature(format!(
                "Instruction: {:?}, PC: {:#018x}, Word: {:#010x}",
                instruction,
                self.pc - 4,
                word
            ))),
        }
    }

    pub fn unpause(&mut self) {
        self.halted = false;
    }

    pub fn run(&mut self, max_cycle: u32) -> Result<(), Trap> {
        let mut cycle = 0;

        while !self.halted {
            if cycle > max_cycle {
                return Err(Trap::MaxAllowedCycleExceeded { max_cycle });
            }

            self.step()?;

            cycle += 1;
        }

        Ok(())
    }
}

impl<'a> fmt::Display for Cpu<'a> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "CPU State | PC: {:#010x} ({}) | SP: {:#010x} ({}) | ACC: {} ({:#x}) | Halted: {}",
            self.pc, self.pc, self.sp, self.sp, self.acc, self.acc, self.halted
        )?;

        for (i, chunk) in self.registers.chunks(4).enumerate() {
            write!(f, " ")?;
            for (j, val) in chunk.iter().enumerate() {
                let reg_idx = i * 4 + j;
                write!(f, "R{reg_idx:<2}: {val:<10}")?;
                if j + 1 < chunk.len() {
                    write!(f, " | ")?;
                }
            }
            writeln!(f)?;
        }

        Ok(())
    }
}
