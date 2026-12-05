// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

macro_rules! reg {
    ($vm:expr, $reg_id:expr, $word:expr) => {
        *$vm.registers
            .get($reg_id as usize)
            .ok_or(Trap::IllegalOperand)?
    };
    (mut $vm:expr, $reg_id:expr, $word:expr) => {
        *$vm.registers
            .get_mut($reg_id as usize)
            .ok_or(Trap::IllegalOperand)?
    };
}
macro_rules! check_shift {
    ($vm:expr, $shift:expr, $word:expr) => {
        if $shift > 63 {
            return Err(Trap::IllegalOperand);
        }
    };
}
macro_rules! read_mem {
    ($vm:expr, $word:expr, $reg_id:expr, $read_fn:ident, $extend:expr) => {{
        let addr = reg!($vm, $reg_id, $word);
        let data = $vm.memory.$read_fn(addr)?;
        $vm.acc = $extend(data);
        Ok(NextStep::Continue)
    }};
}
macro_rules! write_mem {
    ($vm:expr, $word:expr, $reg_id:expr, $write_fn:ident, $ty:ty) => {{
        let addr = reg!($vm, $reg_id, $word);
        $vm.memory.$write_fn(addr, $vm.acc as $ty)?;
        Ok(NextStep::Continue)
    }};
}

use std::fmt;

use crate::error::{Trap, VmError};
use crate::instruction::Instruction;
use crate::memory::Memory;

enum NextStep {
    Continue,
    Jump(u64),
}

// Everything is plain unsigned on the CPU, only instructions have signess.
pub struct Cpu<'a> {
    acc: u64,               // The Accumulator
    registers: [u64; 32],   // R0 to R31
    memory: &'a mut Memory, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: u64,                // Program Counter (instruction pointer)
    sp: u64,                // Stack Pointer (not used for now)
    lr: u64,                // Link Register (not used for now)
    it: u64,                // Interval timer (set by the VM for now)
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
            it: 0, // decrement to zero for every cycle (can't be set for now by bytecode because no execution level)
            halted: true, // Flag to stop the execution loop
        }
    }

    fn acc_i64(&self) -> i64 {
        self.acc as i64
    }

    fn jump_relative_if(&mut self, condition: bool, imm: i32) -> Result<NextStep, Trap> {
        if !condition {
            return Ok(NextStep::Continue);
        }

        let jmp_byte = (imm as i64) * 4; // Jump one word at a time (imm is word not bytes)

        let target = self
            .pc
            .checked_add_signed(jmp_byte)
            .ok_or(Trap::JumpRelativeToBeyondAddress)?;

        Ok(NextStep::Jump(target))
    }

    fn step(&mut self) -> Result<NextStep, Trap> {
        if self.halted {
            debug_assert!(!self.halted);
        }

        if self.it <= 0 {
            return Err(Trap::MaxAllowedCycleExceeded);
        }

        let word = self.memory.read_word(self.pc)?;
        let instruction = Instruction::decode(word).map_err(|_| Trap::IllegalInstruction)?;

        match instruction {
            // I-Type
            Instruction::LDI(imm) => {
                self.acc = imm as u64;
                Ok(NextStep::Continue)
            }
            Instruction::ADDI(imm) => {
                self.acc = self.acc.wrapping_add(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::SUBI(imm) => {
                self.acc = self.acc.wrapping_sub(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::MULI(imm) => {
                self.acc = self.acc.wrapping_mul(imm as u64);
                Ok(NextStep::Continue)
            }
            Instruction::DIVI(imm) => {
                if imm == 0 {
                    self.acc = 0 // AArch64 style zero on div by zero
                } else {
                    self.acc = self.acc_i64().wrapping_div(imm as i64) as u64;
                }
                Ok(NextStep::Continue)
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
                Ok(NextStep::Continue)
            }
            Instruction::STA(reg_id) => {
                reg!(mut self, reg_id, word) = self.acc;
                Ok(NextStep::Continue)
            }
            Instruction::AND(reg_id) => {
                self.acc &= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::OR(reg_id) => {
                self.acc |= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::XOR(reg_id) => {
                self.acc ^= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::SHL(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc <<= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::SHR(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc >>= reg!(self, reg_id, word);
                Ok(NextStep::Continue)
            }
            Instruction::SHRS(reg_id) => {
                let shift_by = reg!(self, reg_id, word);
                check_shift!(self, shift_by, word);
                self.acc = ((self.acc as i64) >> shift_by) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::ADD(reg_id) => {
                self.acc = self.acc.wrapping_add(reg!(self, reg_id, word));
                Ok(NextStep::Continue)
            }
            Instruction::SUB(reg_id) => {
                self.acc = self.acc.wrapping_sub(reg!(self, reg_id, word));
                Ok(NextStep::Continue)
            }
            Instruction::MUL(reg_id) => {
                let rhs = reg!(self, reg_id, word) as u128;
                let prod: u128 = (self.acc as u128) * rhs;
                self.acc = prod as u64;
                reg!(mut self, reg_id, word) = (prod >> 64) as u64;
                Ok(NextStep::Continue)
            }
            Instruction::MULS(reg_id) => {
                let lhs = (self.acc as i64) as i128;
                let rhs = (reg!(self, reg_id, word) as i64) as i128;
                let bits = (lhs * rhs) as u128;
                self.acc = bits as u64;
                reg!(mut self, reg_id, word) = (bits >> 64) as u64;
                Ok(NextStep::Continue)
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
                Ok(NextStep::Continue)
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
                Ok(NextStep::Continue)
            }

            // Zero-Operand
            Instruction::ZERO => {
                self.acc = 0;
                Ok(NextStep::Continue)
            }
            Instruction::NOT => {
                self.acc = !self.acc;
                Ok(NextStep::Continue)
            }
            Instruction::JTA => Ok(NextStep::Jump(self.acc)),
            Instruction::JRA => {
                let jmp_byte = self
                    .acc_i64()
                    .checked_mul(4)
                    .ok_or(Trap::JumpRelativeToBeyondAddress)?; // Jump one word at a time (acc is word not bytes)

                let target = self
                    .pc
                    .checked_add_signed(jmp_byte)
                    .ok_or(Trap::JumpRelativeToBeyondAddress)?;

                Ok(NextStep::Jump(target))
            }
            Instruction::LPC => {
                self.acc = self.pc;
                Ok(NextStep::Continue)
            }
            Instruction::LSP => {
                self.acc = self.sp;
                Ok(NextStep::Continue)
            }
            Instruction::LLR => {
                self.acc = self.lr;
                Ok(NextStep::Continue)
            }
            Instruction::HLT => {
                self.halted = true;
                Ok(NextStep::Continue)
            }
        }
    }

    pub fn unpause(&mut self) {
        self.halted = false;
    }

    pub fn run(&mut self, max_cycle: u32) -> Result<(), VmError> {
        self.it = max_cycle as u64;

        loop {
            if self.halted {
                // placeholder so that halt exits
                // in the future the interrupt loop still run when halted
                break;
            }

            if !self.halted {
                match self.step() {
                    Ok(next) => match next {
                        NextStep::Continue => {
                            self.pc += 4;
                        }
                        NextStep::Jump(addr) => {
                            self.pc = addr;
                        }
                    },
                    Err(trap) => match trap {
                        // For now throw every traps here as unrecoverable
                        // In the future, some traps will be given to proper handler
                        _ => return Err(VmError::UnrecoverableExecutionError(trap)),
                    },
                }

                self.it -= 1; // decrement interval so program can't run forever
            }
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
