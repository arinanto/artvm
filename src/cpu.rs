// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

macro_rules! reg {
    ($vm:expr, $reg_id:expr, $word:expr) => {
        *$vm.registers
            .get($reg_id as usize)
            .ok_or(Trap::IllegalOperand {
                pc: $vm.pc - 4,
                word: $word,
            })?
    };
    (mut $vm:expr, $reg_id:expr, $word:expr) => {
        *$vm.registers
            .get_mut($reg_id as usize)
            .ok_or(Trap::IllegalOperand {
                pc: $vm.pc - 4,
                word: $word,
            })?
    };
}
macro_rules! check_shift {
    ($vm:expr, $shift:expr, $word:expr) => {
        if $shift > 63 {
            return Err(Trap::IllegalOperand {
                pc: $vm.pc.saturating_sub(4),
                word: $word,
            });
        }
    };
}
macro_rules! read_mem {
    ($vm:expr, $word:expr, $reg_id:expr, $read_fn:ident, $extend:expr) => {{
        let addr = reg!($vm, $reg_id, $word);
        let data = $vm.memory.$read_fn(addr)?;
        $vm.acc = $extend(data);
        Ok(())
    }};
}
macro_rules! write_mem {
    ($vm:expr, $word:expr, $reg_id:expr, $write_fn:ident, $ty:ty) => {{
        let addr = reg!($vm, $reg_id, $word);
        $vm.memory.$write_fn(addr, $vm.acc as $ty)?;
        Ok(())
    }};
}

use std::fmt;

use crate::error::Trap;
use crate::instruction::Instruction;
use crate::memory::Memory;

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct Cpu<'a> {
    acc: u64,               // The Accumulator
    registers: [u64; 32],   // R0 to R31
    memory: &'a mut Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,                // Program Counter (instruction pointer)
    sp: u64,                // Stack Pointer (not used for now)
    lr: u64,                // Link Register (not used for now)
    halted: bool,           // Flag to stop the execution loop
}

impl<'a> Cpu<'a> {
    pub fn init(memory: &'a mut Memory) -> Self {
        let top_of_ram = memory.top_of_ram();
        Cpu {
            acc: 0,             // The Accumulator
            registers: [0; 32], // R0 to R31
            memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
            pc: 0,  // Program Counter (instruction pointer)
            sp: top_of_ram, // Stack Pointer init to top of RAM (not used for now)
            lr: 0,  // Link Register (not used for now)
            halted: true, // Flag to stop the execution loop
        }
    }

    fn acc_i64(&self) -> i64 {
        self.acc as i64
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

    fn fetch(&mut self) -> Result<u32, Trap> {
        let bytes = self.memory.read_word(self.pc)?;
        self.pc += 4;

        Ok(bytes)
    }

    fn step(&mut self) -> Result<(), Trap> {
        if self.halted {
            return Ok(());
        }

        let word = self.fetch()?;
        let instruction = Instruction::decode(word).map_err(|err| Trap::IllegalInstruction {
            pc: self.pc - 4,
            word,
            err,
        })?;

        match instruction {
            // I-Type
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

            // Jump
            Instruction::JEZ(imm) => self.jump_relative_if(self.acc == 0, imm),
            Instruction::JNZ(imm) => self.jump_relative_if(self.acc != 0, imm),
            Instruction::JGZ(imm) => self.jump_relative_if(self.acc_i64() > 0, imm),
            Instruction::JLZ(imm) => self.jump_relative_if(self.acc_i64() < 0, imm),
            Instruction::JMP(imm) => self.jump_relative_if(true, imm),

            // Memory
            Instruction::RMB(r) => read_mem!(self, word, r, read_byte, |d| d as u64),
            Instruction::RMBS(r) => {
                read_mem!(self, word, r, read_byte, |d| i64::from(d as i8) as u64)
            }
            Instruction::RMH(r) => read_mem!(self, word, r, read_half, |d| d as u64),
            Instruction::RMHS(r) => {
                read_mem!(self, word, r, read_half, |d| i64::from(d as i16) as u64)
            }
            Instruction::RMW(r) => read_mem!(self, word, r, read_word, |d| d as u64),
            Instruction::RMWS(r) => {
                read_mem!(self, word, r, read_word, |d| i64::from(d as i32) as u64)
            }
            Instruction::RMD(r) => read_mem!(self, word, r, read_double, |d| d),

            Instruction::WMB(r) => write_mem!(self, word, r, write_byte, u8),
            Instruction::WMH(r) => write_mem!(self, word, r, write_half, u16),
            Instruction::WMW(r) => write_mem!(self, word, r, write_word, u32),
            Instruction::WMD(r) => write_mem!(self, word, r, write_double, u64),

            // R-Type
            Instruction::LDA(reg_id) => {
                self.acc = reg!(self, reg_id, word);
                Ok(())
            }
            Instruction::STA(reg_id) => {
                reg!(mut self, reg_id, word) = self.acc;
                Ok(())
            }
            Instruction::AND(reg_id) => {
                self.acc &= reg!(self, reg_id, word);
                Ok(())
            }
            Instruction::OR(reg_id) => {
                self.acc |= reg!(self, reg_id, word);
                Ok(())
            }
            Instruction::XOR(reg_id) => {
                self.acc ^= reg!(self, reg_id, word);
                Ok(())
            }
            Instruction::SHL(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc <<= reg!(self, reg_id, word);
                Ok(())
            }
            Instruction::SHR(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc >>= reg!(self, reg_id, word);
                Ok(())
            }
            Instruction::SHRS(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc = ((self.acc as i64) >> shift_by) as u64;
                Ok(())
            }
            Instruction::ADD(reg_id) => {
                self.acc = self.acc.wrapping_add(reg!(self, reg_id, word));
                Ok(())
            }
            Instruction::SUB(reg_id) => {
                self.acc = self.acc.wrapping_sub(reg!(self, reg_id, word));
                Ok(())
            }
            Instruction::MUL(reg_id) => {
                let rhs = reg!(self, reg_id, word) as u128;
                let prod: u128 = (self.acc as u128) * rhs;
                self.acc = prod as u64;
                reg!(mut self, reg_id, word) = (prod >> 64) as u64;
                Ok(())
            }
            Instruction::MULS(reg_id) => {
                let lhs = (self.acc as i64) as i128;
                let rhs = (reg!(self, reg_id, word) as i64) as i128;
                let bits = (lhs * rhs) as u128;
                self.acc = bits as u64;
                reg!(mut self, reg_id, word) = (bits >> 64) as u64;
                Ok(())
            }
            Instruction::DIV(reg_id) => {
                let divisor = reg!(self, reg_id, word);
                if divisor == 0 {
                    self.acc = 0;
                    reg!(mut self, reg_id, word) = 0;
                } else {
                    let dividend = self.acc;
                    self.acc = dividend / divisor;
                    reg!(mut self, reg_id, word) = dividend % divisor;
                }
                Ok(())
            }
            Instruction::DIVS(reg_id) => {
                let divisor = reg!(self, reg_id, word) as i64;
                if divisor == 0 {
                    self.acc = 0;
                    reg!(mut self, reg_id, word) = 0;
                } else {
                    let dividend = self.acc as i64;
                    self.acc = dividend.wrapping_div(divisor) as u64;
                    reg!(mut self, reg_id, word) = dividend.wrapping_rem(divisor) as u64;
                }
                Ok(())
            }

            // Zero-Operand
            Instruction::ZERO => {
                self.acc = 0;
                Ok(())
            }
            Instruction::NOT => {
                self.acc = !self.acc;
                Ok(())
            }
            Instruction::JTA => {
                self.pc = self.acc;
                Ok(())
            }
            Instruction::JRA => {
                let cur_pc = self.pc.checked_sub(4).unwrap(); // Negative 4 because PC is advanced by fetch stage let error here because unlikely to happen since fetch already advances
                let jmp_byte =
                    self.acc_i64()
                        .checked_mul(4)
                        .ok_or(Trap::JumpRelativeToBeyondAddress {
                            pc: cur_pc,
                            jump: self.acc_i64(),
                        })?; // Jump one word at a time (acc is word not bytes)

                self.pc = cur_pc.checked_add_signed(jmp_byte).ok_or(
                    Trap::JumpRelativeToBeyondAddress {
                        pc: cur_pc,
                        jump: jmp_byte,
                    },
                )?;
                Ok(())
            }
            Instruction::LPC => {
                self.acc = self.pc.checked_sub(4).unwrap();
                Ok(())
            }
            Instruction::LSP => {
                self.acc = self.sp;
                Ok(())
            }
            Instruction::LLR => {
                self.acc = self.lr;
                Ok(())
            }
            Instruction::HLT => {
                self.halted = true;
                Ok(())
            }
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
            "CPU State | PC: {:#010x} ({}) | SP: {:#018x} | ACC: {:#018x} | Halted: {}",
            self.pc, self.pc, self.sp, self.acc, self.halted
        )?;

        for (i, chunk) in self.registers.chunks(4).enumerate() {
            write!(f, " ")?;
            for (j, val) in chunk.iter().enumerate() {
                let reg_idx = i * 4 + j;
                write!(f, "R{reg_idx:<2}: {val:#018x}")?;
                if j + 1 < chunk.len() {
                    write!(f, " | ")?;
                }
            }
            writeln!(f)?;
        }

        Ok(())
    }
}
