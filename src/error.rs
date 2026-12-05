// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug)]
pub enum Trap {
    UnsupportedHost,
    IllegalInstruction,
    IllegalOperand,
    JumpRelativeToBeyondAddress,
    OutOfBoundAccess,
    BusFault,
    MisalignedAccess,
    MaxAllowedCycleExceeded,
    UnimplementedFeature,
}

#[derive(Debug)]
pub enum VmError {
    InitializationFailure(String),
    UnrecoverableExecutionError(Trap),
}
