// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! CLI-level checks, driven through the binary a user actually runs.
//!
//! These live outside `src/` because the crate is binary-only: a unit test in
//! `main.rs` cannot see `artvm`'s stdout, and `asm --run` is defined by what it
//! prints. `CARGO_BIN_EXE_artvm` is Cargo's path to the binary it built.
//!
//! Two halves, kept apart because they fail for different reasons: the emit path
//! has to write a container that validates on its own, and the run path is the
//! one `validation.asm` is written for.

use std::path::Path;
use std::process::Command;

use sha3::{Digest, Sha3_256};

/// The container, restated rather than imported from `image.rs`.
///
/// A test that takes its expectations from the code under test cannot notice a
/// change in either, and this one runs the CLI, so the format is pinned here the
/// way a second implementation would have to know it: an 8-byte magic, a 2-byte
/// version, a 4-byte big-endian length and a 32-byte digest, then the image.
const MAGIC: &[u8; 8] = b"ARTISAIM";
const VERSION: u16 = 3;
const HEADER_LEN: usize = 46;

/// The emit path, before the run one: `asm` writes a `.artim` at the path `-o`
/// names, and the header it writes describes the bytes that follow.
///
/// Nothing here needs the VM, which is the point of covering it separately from
/// `asm --run`: a broken packer and a broken CPU are different bugs, and the run
/// test below would report either as "did not reach the pass marker".
#[test]
fn validation_example_assembles_through_the_cli() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples/validation.asm");
    let image =
        std::env::temp_dir().join(format!("artvm-cli-assemble-{}.artim", std::process::id()));

    // Cleared first, so a leftover file from an interrupted earlier run cannot
    // stand in for one this run failed to write.
    let _ = std::fs::remove_file(&image);

    let output = Command::new(env!("CARGO_BIN_EXE_artvm"))
        .arg("asm")
        .arg(&source)
        .arg("-o")
        .arg(&image)
        .output()
        .expect("failed to spawn artvm");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "artvm asm failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );

    // The file is read before the assertion on its size, so a missing image
    // reports the path rather than a panic from slicing an empty vector.
    let packed = std::fs::read(&image).unwrap_or_else(|err| {
        panic!(
            "asm reported success but wrote no {}: {err}",
            image.display()
        )
    });
    let _ = std::fs::remove_file(&image);

    assert!(
        packed.len() > HEADER_LEN,
        "{} is {} bytes, which is not even a header plus an image",
        image.display(),
        packed.len()
    );

    assert_eq!(&packed[0..8], MAGIC, "wrong magic");
    assert_eq!(
        u16::from_be_bytes(packed[8..10].try_into().unwrap()),
        VERSION,
        "the container version changed; every .artim on disk is now suspect"
    );

    let declared = u32::from_be_bytes(packed[10..14].try_into().unwrap()) as usize;
    let body = &packed[HEADER_LEN..];
    assert_eq!(
        declared,
        body.len(),
        "the header declares {declared} image bytes and {} follow it",
        body.len()
    );
    assert_eq!(
        declared % 4,
        0,
        "an assembled image is whole 4-byte instructions, so {declared} is wrong"
    );
    assert_eq!(
        &packed[14..HEADER_LEN],
        &Sha3_256::digest(body)[..],
        "the header digest does not cover the image that follows it"
    );

    // And the report has to describe the bytes the file actually holds, or a
    // user has no way to tell which artifact a log line refers to.
    assert!(
        stdout.contains(&format!("{HEADER_LEN} byte header, {declared} byte image")),
        "the report does not match the file on disk:\n{stdout}"
    );
}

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

/// The legacy engine behind `--dispatch` must pass the same validation
/// program: it is the fallback, so it can never be allowed to rot.
#[test]
fn validation_example_passes_on_the_dispatch_engine() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("asm/examples/validation.asm");

    let output = Command::new(env!("CARGO_BIN_EXE_artvm"))
        .arg("asm")
        .arg(&source)
        .arg("--run")
        .arg("--dispatch")
        .output()
        .expect("failed to spawn artvm");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "artvm asm --run --dispatch failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains("R30: 0x0000000000007fff"),
        "dispatch engine did not pass validation.asm:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}
