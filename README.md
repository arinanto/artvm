# ArtISA & ArtVM

A toy ISA and its virtual machine, written in Rust as a hands-on study of instruction
encoding, machine state, and the execution loop. Learning project, not a product.

The ISA specification lives in the module docs at the top of `src/instruction.rs`, the
assembler's opcode table in `asm/artisa.inc`. Working and teaching conventions live in
`AGENTS.md`.

## Status

**It runs real programs end to end.** The default image is Collatz(27) plus a sampler of
every instruction class; it assembles, loads, executes 1971 instructions, halts, and dumps
the machine state.

- `Cpu`: `ACC` + `r0`–`r31` (both stored as `u64`), `PC`, `SP` (unused), halted flag.
  `fetch` is bounds-checked, little-endian, and advances `PC` by 4 before decode.
- `decode` + `encode` cover all 39 assigned opcodes and are inverse operations. An
  unassigned opcode is a `Trap::IllegalInstruction` carrying `pc` and `word` — no panic.
- `step` implements 28 of those 39. The 11 memory opcodes (`0x30`–`0x3A`) decode but hit
  the catch-all `Trap::UnimplementedFeature`, so every program today is register-only.
- `Memory` is a region-tagged 64-bit address space: 64 MiB read-only ROM at region `0x00`
  (the image is loaded at offset 0), RAM at `0x01` (256 MiB in `main`), MMIO at `0x02`
  (not dispatched yet).
- `main` loads the image, unpauses, runs with a 64 Ki-step budget, then prints `Cpu`.

### Current output

`cargo run` from the repo root, with the default image assembled:

```
Starting ArtVM on <repo>/asm/examples/collatz.bin (352 bytes)...
CPU State | PC: 0x00000160 (352) | SP: 0x00000000 (0) | ACC: 0xffffffffffffffff | Halted: true
 R0 : 0x0000000000000001 | R1 : 0x000000000000006f | R2 : 0x0000000000002410 | R3 : 0x0000000000000001
 R4 : 0x0000000000000000 | R5 : 0x0000000000007777 | R6 : 0x0000000000000000 | R7 : 0x0000000000000000
 R8 : 0x0000000000000000 | R9 : 0x0000000000000000 | R10: 0x0000000000000015 | R11: 0x0000000000000000
 R12: 0x0000000000000015 | R13: 0x0000000000000000 | R14: 0x0000000000000000 | R15: 0x0000000000000000
 R16: 0x0000000000000000 | R17: 0x0000000000000000 | R18: 0x0000000000000000 | R19: 0x0000000000000000
 R20: 0x0000000000001234 | R21: 0x00000000deadbeef | R22: 0x000000000000beef | R23: 0x0000000000000010
 R24: 0x0000000000000003 | R25: 0x1fffffffffffffff | R26: 0xffffffffffffffff | R27: 0x0000000000000000
 R28: 0x0000000000000000 | R29: 0x0000000000000000 | R30: 0xfffffffffffffffd | R31: 0xffffffffffffffff
```

`PC` is one word past the `HLT` because fetch advances before execute. The dump is hex, so
negative values wear their two's complement. The comment block at the top of
`asm/examples/collatz.asm` decodes every number here.

## Layout

```
src/instruction.rs   ISA spec (module docs), Instruction enum, decode, encode
src/cpu.rs           Machine state, fetch, step, run, Display dump
src/memory.rs        Region-tagged address space, ROM/RAM/MMIO, bounds checks
src/error.rs         InstructionError and Trap
src/main.rs          Entry point: load image, run, print state
asm/artisa.inc       customasm rules — the assembler's copy of the opcode table
asm/examples/        hello.asm (smoke test), collatz.asm (instruction sampler)
```

## Build

```sh
cargo build
customasm asm/examples/collatz.asm      # writes collatz.bin next to the source
cargo run                               # loads asm/examples/collatz.bin
cargo run -- asm/examples/hello.bin     # any assembled image
cargo test                              # 0 tests, still
```

The default image path is anchored to `CARGO_MANIFEST_DIR`, so `cargo run` works from any
directory. `*.bin` is gitignored — assemble before the first run, or `main` exits 1 with
the command you need.

## ISA at a glance

32-bit instructions, 8-bit opcode. 32 registers (`r0`–`r31`) plus a single accumulator
`ACC`; all 33 are stored as `u64`. Memory is byte-addressable and little-endian; addresses
are 64-bit and region-tagged (bits 63..56 select ROM, RAM or MMIO).

| Block        | Opcodes                | Format                                             |
| ------------ | ---------------------- | -------------------------------------------------- |
| Immediate    | `0x01`–`0x05`          | 8-bit opcode, 24-bit sign-extended immediate       |
| Jumps        | `0x20`–`0x24`          | 8-bit opcode, 24-bit signed **word** offset        |
| Memory       | `0x30`–`0x3A`          | 8-bit opcode, 5-bit register, 19 bits unused       |
| Register     | `0x50`–`0x5D`          | 8-bit opcode, 5-bit `Rs1`, 19 bits unused          |
| Zero-operand | `0xF0`–`0xF2`, `0xFF`  | 8-bit opcode, 24 bits unused                       |

39 assigned, 217 free. `0x00` is deliberately unassigned and traps.

Semantics that are decided now, and easy to get wrong:

- **Signedness is per instruction, not per register.** `ACC` and the registers hold bits;
  `JGZ`/`JLZ`/`SHRS`/`MULS`/`DIVS` reinterpret them as `i64`, everything else is unsigned
  or wrapping. This is why `ZERO` followed by `SUB` leaves a bit pattern `JGZ` calls negative.
- **Immediates are 24-bit sign-extended**, so the range is −8 388 608 to 8 388 607. Anything
  wider must be assembled from shifts and ORs (`collatz.asm` builds `0xDEADBEEF` this way).
- **Relative jumps count words, relative to the jump itself** — `pc - 4` after fetch, not
  the following instruction. `artisa.inc` computes the same base, so no bias appears in
  the source. `JTA` is the exception: it takes an absolute byte address from `ACC`.
- **Arithmetic wraps.** `ADD`/`SUB`/`MUL` and their immediate forms use wrapping ops; there
  is no flags register and no overflow trap.
- **Division by zero yields 0**, AArch64 style, rather than trapping. `DIV`/`DIVS` leave the
  remainder in `Rs1`, `MUL`/`MULS` leave the high half there, and `DIVI` throws the
  remainder away.
- **`SHR` is logical, `SHRS` is arithmetic, `SHL` is logical.** A shift count above 63 is
  `Trap::IllegalOperand`; counts are `u64`, so negative is unrepresentable.
- **`JTA` is unvalidated** at jump time; a misaligned or out-of-range target is caught by
  the next `fetch`, one instruction later.

## Open work

### Implementation

- [ ] Implement the 11 memory opcodes in `step` (`RMB`–`SMD`). They decode, encode and
      assemble already; they just trap `UnimplementedFeature`. Until then no program can
      touch RAM, which also blocks I/O and anything that needs data larger than 32 registers.
- [ ] Pick an alignment policy for `RM*`/`SM*`. `Trap::MisalignedAccess` and
      `Trap::InvalidAccessWidth` exist but are never constructed, and a word read at an odd
      offset currently just succeeds.
- [ ] Dispatch MMIO: region `0x02` returns `UnimplementedFeature` instead of forwarding to
      `Memory.mmio`, which is never populated. `MmioDevice` is a trait with no implementors.
- [ ] Validate `JTA` targets at jump time rather than on the next fetch.
- [ ] Tests. `cargo test` runs zero, partly because the crate is binary-only — integration
      tests need `src/lib.rs` plus a thin `main.rs`. A `decode(encode(x)) == x` round-trip
      over all 39 opcodes is the cheap one, and it is what the four-times-duplicated opcode
      table needs (variant comments, `decode`, `encode`, `asm/artisa.inc`).

### ISA decisions still open

- [ ] `DIVS` relies on `wrapping_div` for `i64::MIN / -1` (yields `MIN`, remainder 0) while
      division by zero yields 0. Both are accidental consequences of the host language,
      not spec — write them down or replace them with traps.
- [ ] Overflow policy for `ADD`/`MUL`: wrapping is what the code does, but with no flags
      register "traps/flags if overflow" is unexpressible.
- [ ] The shift-count trap reports `pc.saturating_sub(4)` while the register macros use
      `pc - 4`. Both work post-fetch; pick one and be consistent.
- [ ] `MUL`/`MULS` clobber `Rs1` with the high half and `DIV`/`DIVS` with the remainder,
      while `DIVI` discards it. That was an opcode-budget compromise made when the space
      looked tight; with 217 opcodes free, `MOD`/`MULH` cost nothing and would make the
      operand non-destructive.
- [ ] `run(max_cycle)` checks `cycle > max_cycle` *before* stepping, so it executes
      `max_cycle + 1` instructions, and the counter resets on every call — two `run` calls
      get two full budgets.
- [ ] No call stack: `sp` is unused and there is no `CALL`/`RET`. Drop `sp` or justify it.
- [ ] Write down the block reservations and what the free ranges are held for
      (`ANDI`/`ORI`/`XORI` near `0x06`, the rest of `0x25`–`0x2F`, `0x3B`–`0x4F`,
      `0x5E`–`0xEF`, `0xF3`–`0xFE`), so future additions have a rule.

### Housekeeping

- [ ] 19 dead-code warnings are expected scaffolding — unused `MmioDevice` trait, unused
      `read_byte`/`read_half`/`read_double`/`write`, unconstructed `Trap` variants and
      `VmError::DeviceError`.

## License

AGPL-3.0-only for the VM; `src/instruction.rs` (the ISA itself) is MPL-2.0. See
`LICENSE` and `LICENSES/`.
