// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

/// A fault raised while executing an instruction or reaching memory.
///
/// Control flow does not live here: a taken jump is `Ok(NextStep::Jump(_))` from
/// `cpu::step`, so every variant in this enum means something went wrong. That
/// split is what keeps `?` usable inside `step` for the failure cases that are
/// genuinely unexpected.
///
/// None of them carry the `PC` or the offending word yet, so a report names the
/// kind of failure but not where it happened. `run` promotes each one to
/// `VmError::UnrecoverableExecutionError` because no trap handler exists.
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

/// Why a run did not reach `HLT`.
///
/// `InitializationFailure` comes from `Memory::init`; `UnrecoverableExecutionError`
/// wraps any `Trap` that `run` had nowhere to send. `main` prints the state dump
/// in both cases and differs only in the exit code.
#[derive(Debug)]
pub enum VmError {
    InitializationFailure(String),
    UnrecoverableExecutionError(Trap),
}
