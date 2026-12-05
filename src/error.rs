// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstructionError {
    DecodeError { word: u32 },
}

#[derive(Debug)]
pub enum Trap {
    UnsupportedHost,
    IllegalInstruction {
        pc: u64,
        word: u32,
        err: InstructionError,
    },
    IllegalOperand {
        pc: u64,
        word: u32,
    },
    JumpRelativeToBeyondAddress {
        pc: u64,
        jump: i64,
    },
    OutOfBoundAccess {
        addr: u64,
        len: u64,
    },
    BusFault {
        addr: u64,
        width: usize,
    },
    InvalidAccessWidth {
        addr: u64,
        width: usize,
    },
    MisalignedAccess {
        addr: u64,
        width: usize,
    },
    MaxAllowedCycleExceeded {
        max_cycle: u32,
    },
    UnimplementedFeature(String),
    // Add device or architectural traps as needed
}

#[derive(Debug)]
pub enum VmError {
    InitializationFailure(String),
    Trap(Trap),
    DeviceError(String),
    Io(std::io::Error),
}

impl From<Trap> for VmError {
    fn from(trap: Trap) -> Self {
        VmError::Trap(trap)
    }
}

impl From<std::io::Error> for VmError {
    fn from(err: std::io::Error) -> Self {
        VmError::Io(err)
    }
}
