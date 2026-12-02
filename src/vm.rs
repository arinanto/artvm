use super::instruction::Instruction;

#[derive(Debug)]
enum VmError {
    OutOfBounds { pc: usize },
    UnknownOpcode(u8),
}

pub struct VM {
    acc: i64,             // The Accumulator
    registers: [i64; 32], // R0 to R31
    memory: Box<[u8]>, // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
    pc: usize,         // Program Counter (instruction pointer)
    sp: usize,         // Stack Pointer (not used for now)
    halted: bool,      // Flag to stop the execution loop
}

impl VM {
    pub fn init(mem_size: usize) -> Self {
        VM {
            acc: 0,                                       // The Accumulator
            registers: [0; 32],                           // R0 to R31
            memory: vec![0; mem_size].into_boxed_slice(), // Byte-addressable main memory (e.g., initialized to a fixed size like 65536)
            pc: 0,                                        // Program Counter (instruction pointer)
            sp: 0,                                        // Stack Pointer (not used for now)
            halted: true,                                 // Flag to stop the execution loop
        }
    }

    fn fetch_u32(&mut self) -> Result<u32, VmError> {
        let bytes = self
            .memory
            .get(self.pc..self.pc + 4)
            .ok_or(VmError::OutOfBounds { pc: self.pc })?;

        // Safe because `.get(pc..pc + 4)` guarantees a slice of length 4
        let array: [u8; 4] = bytes.try_into().unwrap();

        self.pc += 4;
        Ok(u32::from_le_bytes(array))
    }

    fn step(&mut self) -> Result<(), VmError> {
        if self.halted {
            return Ok(());
        }

        let instruction = Instruction::decode(self.fetch_u32()?);

        // Do nothing for now

        Ok(())
    }

    pub fn unpause(&mut self) {
        self.halted = false;
    }

    pub fn run(&mut self) {
        while !self.halted {
            self.step().unwrap();
        }
    }
}
