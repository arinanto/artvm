// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! CLI-level checks, driven through the binary a user actually runs.
//!
//! These live outside `src/` because the crate is binary-only: a unit test in
//! `main.rs` cannot see `artvm`'s stdout, and `asm --run` is defined by what it
//! prints. `CARGO_BIN_EXE_artvm` is Cargo's path to the binary it built.

use std::path::Path;
use std::process::Command;

/// The `asm --run` path that `validation.asm` is written for: assemble and run
/// in one process, then read the result out of the state dump.
///
/// The exit code is not the signal. Both a pass and a failure end in `hlt`, so
/// Both a pass and a failure end in `hlt`, so
/// both exit 0 and print nothing of their own; the protocol is `r30` in the
/// dump, where `0x7FFF` means all thirteen tests passed and `1..13` names the one
/// that failed. That is why this asserts the register and not just the status.
#[test]
fn validation_example_passes_through_asm_run() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples/validation.asm");

    let output = Command::new(env!("CARGO_BIN_EXE_artvm"))
        .arg("asm")
        .arg(&source)
        .arg("--run")
        .output()
        .expect("failed to spawn artvm");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "artvm asm --run failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    // `run` returns `Ok` only on `NextStep::Halt` (a trap or the budget exits
    // non-zero), so a successful status already means `hlt` was reached; `r30`
    // then says whether every test passed.
    assert!(
        stdout.contains("R30: 0x0000000000007fff"),
        "validation.asm did not reach the pass marker; dump says:\n{stdout}\nstderr:\n{stderr}"
    );
}
