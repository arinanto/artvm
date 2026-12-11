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
    /// `rtl` with no pending link: `LR` is 0, either because no `jlw`/`jlr` has
    /// run or because `rtl` already spent it. `jlw` and `jlr` write `PC + 4` and
    /// a fetched `PC` is never negative, so 0 cannot be a real return address and
    /// is safe as the sentinel. Nothing else tests for an empty link: `jlr`
    /// overwrites `LR` without looking at it, so a clobbered link is a wrong jump
    /// on the next return rather than a fault.
    JumpLinkEmpty,
    OutOfBoundAccess,
    BusFault,
    /// A host call the VM depends on failed: `mmap`/`flush`/`set_len` behind a
    /// `FileMapDevice`, or the OS entropy source behind memory region `0xFF`.
    /// The underlying error is dropped, so the trap names the category only.
    IOFault,
    /// `addr & (len - 1) != 0` on a load, a store, or an instruction fetch, which
    /// is a 4-byte load at `PC`. Raised by `Memory::read`/`Memory::write` before
    /// the region is dispatched, so this outranks `BusFault` on a ROM store. A
    /// byte access has no alignment to violate and cannot produce it. On a fetch
    /// `Cpu::fetch_and_decode` checks executability first, so a `PC` that is both
    /// out of the executable regions and misaligned reports `NoExecuteAddress`.
    MisalignedAccess,
    /// `PC` is not in an executable region: at or above `0x0200_0000_0000_0000`,
    /// which covers MMIO (`0x02`), the random source (`0xFF`) and every unassigned
    /// tag. Raised by `Cpu::fetch_and_decode` before `Memory` is consulted, so
    /// nothing is read and no device or entropy source is touched. Data access is
    /// unaffected: `0xFF` still answers reads at offset 0, and a store there is
    /// `BusFault`.
    NoExecuteAddress,
}

/// Why a run did not reach `hlt`.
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

    #[error("Maximum allowed cycle spent: {0:?}")]
    MaxAllowedCycleExceeded(u64),
}
