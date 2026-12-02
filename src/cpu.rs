use std::fmt;

use crate::error::Trap;
use crate::instruction::Instruction;
use crate::instruction::RegId;
use crate::memory::Memory;

pub struct Cpu<'a> {
    acc: i64,               // The Accumulator
    registers: [i64; 32],   // R0 to R31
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

    #[inline]
    fn acc_u64(&self) -> u64 {
        self.acc as u64
    }

    #[inline]
    fn reg_u64(&self, id: RegId) -> u64 {
        self.registers[id as usize] as u64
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
        let instruction = Instruction::decode(word)
            .map_err(|err| Trap::IllegalInstruction { pc: self.pc - 4, word, err })?;

        match instruction {
            Instruction::LDI(imm) => {
                self.acc = imm as i64;
                Ok(())
            }
            Instruction::ADDI(imm) => {
                self.acc =  self.acc.wrapping_add(imm as i64);
                Ok(())
            }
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
            Instruction::HLT => {
                self.halted = true;
                Ok(())
            }
            _ => Err(Trap::UnimplementedFeature("Nothing is implemented yet")),
        }
    }

    pub fn unpause(&mut self) {
        self.halted = false;
    }

    pub fn run(&mut self, max_cycle: u32) -> Result<(), Trap> {
        let mut cycle = 0;

        while !self.halted {
            if cycle > max_cycle {
                return Err(Trap::MaxAllowedCycleExceeded { max_cycle })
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
