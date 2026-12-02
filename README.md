# ArtISA & ArtVM

A toy ISA and its virtual machine, written in Rust as a hands-on study of instruction
encoding, machine state, and the execution loop. Learning project, not a product.

The ISA specification lives in the module docs at the top of `src/instruction.rs`.
Working and teaching conventions live in `AGENTS.md`.

## Status

**Scaffolding only — nothing executes yet.**

- `VM::init`, `fetch_u32` (bounds-checked, little-endian, PC += 4), `step`, `run` exist.
  `step` decodes the instruction and then discards it.
- `Instruction` enum is complete and numbered; `decode` covers 7 of its 26 opcodes.
- `main` builds a VM, never loads a program, never unpauses — so it does nothing.

## Layout

```
src/instruction.rs   Instruction enum, encoding notes, decode
src/vm.rs            Machine state, fetch, step, run
src/main.rs          Entry point (currently a no-op)
```

## Build

```sh
cargo build
cargo run      # prints nothing useful
cargo test     # no tests yet
```

## ISA at a glance

32-bit instructions, 8-bit opcode. 32 registers (`r0`–`r31`), single accumulator `ACC`,
both interpreted as `i64`. Memory is byte-addressable and little-endian.

| Block            | Opcodes            | Format                                    |
| ---------------- | ------------------ | ----------------------------------------- |
| Immediate        | `0x01`–`0x05`      | 8-bit opcode, 24-bit sign-extended imm    |
| Jumps            | `0x20`–`0x24`      | 8-bit opcode, 24-bit sign-extended imm    |
| Register         | `0x50`–`0x5C`      | 8-bit opcode, 5-bit `Rs1`, 19-bit spare   |
| Zero-operand     | `0xF0`, `0xF1`, `0xFF` | 8-bit opcode                          |

26 assigned, 230 free. `0x00` is deliberately unassigned.

## TODO

### Before the VM can run a program

- [ ] Implement `step`: match arms for all 26 opcodes.
- [ ] Program loading — a way to place words in `memory` and set `PC` (a test-only helper
      is enough at first); `unpause` is currently never called.
- [ ] Settle `decode`'s error contract: it `panic!`s on unknown opcodes while
      `VmError::UnknownOpcode` is never constructed.
- [ ] Reserve `0x00` as an explicit ILLEGAL instruction so uninitialised memory traps with
      a `pc` instead of panicking.
- [ ] Fill in the remaining 19 `decode` arms.
- [ ] Step budget in `run()`, so a non-halting program can't hang the process forever.

### ISA decisions still open

- [ ] Jump offsets: relative or absolute — and relative to *which* PC, given `fetch_u32`
      advances `PC` by 4 before `decode` sees the word? Off-by-4 risk.
- [ ] Jump target alignment: `fetch` steps by 4, so a target that isn't 4-aligned currently
      isn't an error at all (only out-of-range is).
- [ ] `SHR` dialect: arithmetic (`-7 >> 1 == -4`) or logical (`9223372036854775804`)? The two
      are not inter-derivable, so one opcode makes the other permanently unreachable.
      Splitting into `SRA`/`SRL` costs 2 of the free R-type slots.
- [ ] Shift amount is a full `i64` register: negative and ≥ 64 are undefined. In Rust
      `1 << 64` panics in debug and yields `1` in release, so this must be specified rather
      than inherited from the host language.
- [ ] `SHL`/`SHR` treat `Rs1` as a *count* while every other R-type op treats it as *data* —
      document the asymmetry.
- [ ] `MUL`/`DIV` clobber `Rs1` (high half / remainder). That was an opcode-budget
      compromise; with 230 opcodes unassigned, `MULH`/`MOD` cost nothing and would make the
      operand non-destructive.
- [ ] `DIVI` discards the remainder while `DIV` keeps it in `Rs1` — the same operation losing
      different information depending on operand form.
- [ ] Division semantics: divisor 0, and `i64::MIN / -1` (panics in debug *and* release).
      Remainder sign follows the dividend (`-7 % 2 == -1`).
- [ ] Overflow policy for `ADD`/`MUL`, and what `MULI`'s "traps/flags if overflow" means when
      there is no flags register.

### Housekeeping

- [ ] The opcode table exists twice (variant comments and `match` literals) and has drifted
      twice already. An `opcode()` encoder gives it one home and enables a
      `decode(encode(op)) == op` round-trip test.
- [ ] Write down the block reservations and what the spare ranges are held for
      (`ANDI`/`ORI`/`XORI` near `0x06`, `SRA`/`SRL` at `0x5D`), so future additions have a rule.
- [ ] `sp` is unused until there's a `CALL`/`RET` — drop it or justify it.
- [ ] 6 dead-code warnings are expected scaffolding, except `UnknownOpcode is never
      constructed`, which is a real signal (see the error contract above).
- [ ] `tests/` integration tests are impossible from a binary-only crate; they'd need
      `src/lib.rs` plus a thin `main.rs`.
- [ ] Drop the placeholder `println!` from `main` once it loads something.

## License

AGPL-3.0-only. See `LICENSE`.
