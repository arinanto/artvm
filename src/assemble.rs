// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! Assembling ArtISA source into a flat ROM image, in-process.
//!
//! `customasm` is linked as a library rather than shelled out to, so `artvm` is
//! the whole toolchain: one binary, no `PATH` lookup, no version skew between the
//! assembler on the machine and the decoder in `instruction.rs`, and no parsing of
//! another program's stdout to find out whether it worked.
//!
//! The instruction set is not read from disk. `asm/artisa.ruleset.asm` is compiled
//! into the binary by `include_str!`, and [`Files`] serves those bytes for any
//! `#include` whose last path component is [`RULESET_NAME`]. Three consequences,
//! all of them deliberate:
//!
//! - The copy on disk becomes optional. `artvm asm` works on a machine that has
//!   only the binary, which is the point of embedding it.
//! - The embedded copy **wins** over the one on disk, so a program cannot assemble
//!   against a ruleset that disagrees with the VM it is about to run on. Editing
//!   `asm/artisa.ruleset.asm` therefore has no effect on `artvm asm` until the
//!   binary is rebuilt, which is the trade for that guarantee.
//! - That filename is reserved. A project with its own different file called
//!   `artisa.ruleset.asm` cannot include it through `artvm`.
//!
//! Everything else -- `$incbin("table.bin")`, a project's own `#include` lines --
//! still goes to the real filesystem, relative to the source file, the same way
//! the `customasm` CLI resolves them.

use std::cell::Cell;
use std::io::IsTerminal;
use std::path::Path;

use customasm::{asm, diagn, util};

/// The ISA definition, compiled into the binary.
pub const RULESET: &str = include_str!("../asm/artisa.ruleset.asm");

/// Filename that resolves to [`RULESET`], whatever directory it is asked for in.
pub const RULESET_NAME: &str = "artisa.ruleset.asm";

/// Assembles `source` and returns the flat ROM image, or `Err(())` after printing
/// the assembler's diagnostics to stderr.
///
/// `(())` rather than an error type on purpose: every failure here has already
/// been rendered to the user by `customasm`'s reporter, spans, excerpts and all,
/// so there is nothing a caller could add except the exit code.
pub fn assemble(source: &Path) -> Result<Vec<u8>, ()> {
    // Absolute, not as-typed. `customasm` resolves `#include` by walking the
    // components of the including filename, so a bare `stdout.asm` has no path to
    // walk: `#include "../artisa.ruleset.asm"` would report "cannot navigate out of
    // project directory" instead of reaching the embedded copy. Anchoring the root
    // at the filesystem gives every `..` something to climb into. Diagnostics print
    // this absolute path, which is a fair trade for that.
    let filename = std::path::absolute(source)
        .unwrap_or_else(|_| source.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let mut files = Files::new();
    let opts = asm::AssemblyOptions::new();
    let mut report = diagn::Report::new();

    let result = asm::assemble(&mut report, &opts, &mut files, &[filename.as_str()]);

    report.print_all(&mut std::io::stderr(), &files, colors());
    if report.stop_at_errors().is_err() {
        // The most likely reason a fresh source fails everywhere at once is that it
        // never pulled in the ruleset, so every mnemonic is unknown. Say that once
        // instead of leaving a wall of "no match found for instruction".
        if !files.ruleset_served() {
            eprintln!(
                "note: no ruleset was included; add `#include \"{RULESET_NAME}\"` at the top \
                 of your source -- it is built into this binary, so no file on disk is needed"
            );
        }
        return Err(());
    }

    // No errors but no output would be a customasm bug; treat it as one rather
    // than emitting an empty image that packs and runs as nothing.
    let Some(output) = result.output else {
        eprintln!("error: assembler produced no output");
        return Err(());
    };

    // `format_binary` reports its own warning when the image is not a whole number
    // of bytes, so it needs a report to write into and a chance to be printed.
    let mut format_report = diagn::Report::new();
    let image = output.format_binary(&mut format_report);
    format_report.print_all(&mut std::io::stderr(), &files, colors());
    format_report.stop_at_errors()?;

    Ok(image)
}

/// Whether to style diagnostics, which is a property of stderr, not of stdout.
fn colors() -> bool {
    std::io::stderr().is_terminal()
}

/// A file server that answers the reserved ruleset name from memory and passes
/// every other request through to the filesystem.
struct Files {
    names: Vec<String>,
    ruleset_served: Cell<bool>,
}

impl Files {
    fn new() -> Files {
        Files {
            names: Vec::new(),
            ruleset_served: Cell::new(false),
        }
    }

    /// Whether the assembly ever asked for the embedded ruleset, which is exactly
    /// the condition under which "you forgot the include" is a useful thing to say.
    fn ruleset_served(&self) -> bool {
        self.ruleset_served.get()
    }

    /// Matches on the final path component so that `artisa.ruleset.asm`,
    /// `../artisa.ruleset.asm` and `asm/artisa.ruleset.asm` all resolve to the
    /// embedded copy, in whatever directory the including file happens to sit.
    fn is_ruleset(filename: &str) -> bool {
        filename.rsplit('/').next() == Some(RULESET_NAME)
    }
}

impl util::FileServer for Files {
    fn get_handle(
        &mut self,
        report: &mut diagn::Report,
        span: Option<diagn::Span>,
        filename: &str,
    ) -> Result<util::FileServerHandle, ()> {
        if let Some(handle) = self.names.iter().position(|name| name == filename) {
            return Ok(handle);
        }

        if !Self::is_ruleset(filename) && !Path::new(filename).exists() {
            error(report, span, format!("file not found: `{filename}`"));
            return Err(());
        }

        self.names.push(filename.to_string());
        Ok(self.names.len() - 1)
    }

    fn get_filename(&self, file_handle: util::FileServerHandle) -> &str {
        &self.names[file_handle]
    }

    fn get_bytes(
        &self,
        report: &mut diagn::Report,
        span: Option<diagn::Span>,
        file_handle: util::FileServerHandle,
    ) -> Result<Vec<u8>, ()> {
        let filename = &self.names[file_handle];

        if Self::is_ruleset(filename) {
            self.ruleset_served.set(true);
            return Ok(RULESET.as_bytes().to_vec());
        }

        std::fs::read(filename).map_err(|err| {
            error(report, span, format!("cannot read `{filename}`: {err}"));
        })
    }

    /// `#include`d files are never written back, and `artvm` has no directive that
    /// would ask for it, so this is unreachable rather than unsupported.
    fn write_bytes(
        &mut self,
        _report: &mut diagn::Report,
        _span: Option<diagn::Span>,
        _filename: &str,
        _data: &Vec<u8>,
    ) -> Result<(), ()> {
        Err(())
    }
}

/// Reports at a span when the caller has one (an `#include` inside a file) and
/// without one when it does not (a root filename from the command line).
fn error(report: &mut diagn::Report, span: Option<diagn::Span>, message: String) {
    match span {
        Some(span) => report.error_span(message, span),
        None => report.error(message),
    }
}
