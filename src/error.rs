// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

use thiserror::Error;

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
    /// `RET` with nothing on the stack: `SP` is at the top of RAM, which is
    /// where it starts. Rejected before the read, so the trap names the stack
    /// rather than reporting a memory fault at an address one past the end of
    /// RAM. Raised by `Cpu::pop_sp`.
    ReturnToEmptyStack,
    /// `JLR` with no pending link: `LR` is 0, either because no `JLP` has run or
    /// because the link was already spent. `JLP` writes `PC + 4` and a fetched
    /// `PC` is never negative, so 0 cannot be a real return address and is safe
    /// as the sentinel.
    JumpLinkEmpty,
    OutOfBoundAccess,
    BusFault,
    /// `addr & (len - 1) != 0` on a load, a store, or an instruction fetch, which
    /// is a 4-byte load at `PC`. Raised by `Memory::read`/`Memory::write` before
    /// the region is dispatched, so this outranks `BusFault` on a ROM store. A
    /// byte access has no alignment to violate and cannot produce it.
    MisalignedAccess,
    MaxAllowedCycleExceeded,
}

/// Why a run did not reach `HLT`.
///
/// `InitializationFailure` comes from `Memory::new`, before a `Cpu` exists, and
/// `main` unwraps it — so today it never reaches the printer. `UnrecoverableExecutionError`
/// wraps any `Trap` that `run` had nowhere to send; `main` prints the state dump and
/// then this error's `Display`, behind a `VM Error -> ` prefix.
#[derive(Error, Debug)]
pub enum VmError {
    #[error("VM initialization failed: {0}")]
    InitializationFailure(String),

    #[error("Unrecoverable execution error: {0:?}")]
    UnrecoverableExecutionError(Trap),
}
