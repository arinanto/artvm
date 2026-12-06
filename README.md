# ArtISA & ArtVM

A toy ISA and its virtual machine, written in Rust as a hands-on study of instruction
encoding, machine state, and the execution loop. Learning project, not a product.

The ISA specification lives in the module docs at the top of `src/instruction.rs`, the
assembler's opcode table in `asm/artisa.inc`. Working and teaching conventions live in
`AGENTS.md`.

## Status

**It runs real programs end to end, memory included.** The default image is Collatz(27) plus
a sampler of every instruction class; it assembles, loads, executes 1971 instructions,
halts, and dumps the machine state. Three further examples cover what the VM gained next:
`romdata.asm` reads 32-bit blobs out of ROM and round-trips a value through RAM,
`matmul.asm` loads two 3x3 matrices from a 64-bit ROM blob, multiplies them with
self-modifying code staged into RAM, and prints all three matrices through the
`StdoutDevice`, and `misaligned.asm` runs into
`Trap::MisalignedAccess` on purpose, because `Memory` now enforces per-width alignment on
every access.

- `Cpu`: `ACC` + `r0`–`r31` (all `u64`), `PC`, `SP`, `LR`, an interval timer `it` and a
  halted flag. `step` reads the word at `PC` — bounds-checked, little-endian — executes it,
  and returns `Result<NextStep, Trap>`. `run` commits that result: `NextStep::Continue` adds
  4 to `PC`, `NextStep::Jump(addr)` loads `addr` verbatim. `PC` therefore holds the address
  of the instruction being executed, never the next one. `SP` and `LR` are never written by
  any instruction — see the pending decision below.
- `decode` covers all 43 assigned opcodes and `step` implements all of them; the match has
  no catch-all arm, so an unimplemented variant would not compile. An unassigned opcode is
  a `Trap::IllegalInstruction` with no payload yet — no panic. There is no `encode`:
  going from instructions back to bytes is customasm's job.
- `Memory` is a region-tagged 64-bit address space: 64 MiB read-only ROM at region `0x00`
  (the image is loaded at offset 0), RAM at `0x01` (256 MiB in `main`), MMIO at `0x02`
  (not dispatched yet). ROM rejects stores with `BusFault`; `step` fetches the instruction
  through the same path as a load, so RAM is executable and the PC may point into it.
  That path also checks alignment: an access must sit on a multiple of its own width, and
  the check runs before the region is dispatched.
- `main` loads the image, unpauses, runs with a 64 Ki-instruction budget, then prints
  `Cpu`. A completed run prints the dump and exits 0; a trap prints the dump, then
  `VM Error: UnrecoverableExecutionError(...)` on stderr, and exits 1.

### Current output

`cargo run` from the repo root, with the default image assembled:

```
Starting ArtVM on <repo>/asm/examples/collatz.bin (352 bytes)...
CPU State | PC: 0x00000160 (352) | SP: 0x0100000010000000 | ACC: 0xffffffffffffffff | Halted: true
 R0 : 0x0000000000000001 | R1 : 0x000000000000006f | R2 : 0x0000000000002410 | R3 : 0x0000000000000001
 R4 : 0x0000000000000000 | R5 : 0x0000000000007777 | R6 : 0x0000000000000000 | R7 : 0x0000000000000000
 R8 : 0x0000000000000000 | R9 : 0x0000000000000000 | R10: 0x0000000000000015 | R11: 0x0000000000000000
 R12: 0x0000000000000015 | R13: 0x0000000000000000 | R14: 0x0000000000000000 | R15: 0x0000000000000000
 R16: 0x0000000000000000 | R17: 0x0000000000000000 | R18: 0x0000000000000000 | R19: 0x0000000000000000
 R20: 0x0000000000001234 | R21: 0x00000000deadbeef | R22: 0x000000000000beef | R23: 0x0000000000000010
 R24: 0x0000000000000003 | R25: 0x1fffffffffffffff | R26: 0xffffffffffffffff | R27: 0x0000000000000000
 R28: 0x0000000000000000 | R29: 0x0000000000000000 | R30: 0xfffffffffffffffd | R31: 0xffffffffffffffff
```

`PC` is one word past the `HLT` because `HLT` is an ordinary `Continue` and the loop
advances `PC` after it. `SP` is the top of the 256 MiB RAM window, set at init and never
written. The dump is hex, so negative values wear their two's complement. The comment block
at the top of `asm/examples/collatz.asm` decodes every number here.

## Layout

```
src/instruction.rs   ISA spec (module docs), Instruction enum, decode
src/cpu.rs           Machine state, NextStep, step, run, interval timer, Display dump
src/memory.rs        Region-tagged address space, ROM/RAM/MMIO, alignment and bounds checks
src/error.rs         Trap and VmError
src/main.rs          Entry point: load image, run, print state
asm/artisa.inc       customasm rules — the assembler's copy of the opcode table
asm/examples/        hello.asm (smoke test), collatz.asm (register instruction sampler),
                     romdata.asm (ROM blobs, byte and word reads, RAM round-trip),
                     matmul.asm (blob-loaded matrices, RAM-staged self-modifying code),
                     misaligned.asm (per-width alignment, a run that traps on purpose)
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

Every example's header states the exact machine state `cargo run` should print, register by
register — and `misaligned.asm`, which is meant to fail, states the trap it dies on. That
comparison is the only test the project has today.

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
| Zero-operand | `0xF0`–`0xF6`, `0xFF`  | 8-bit opcode, 24 bits unused                       |

43 assigned, 213 free. `0x00` is deliberately unassigned and traps.

Semantics that are decided now, and easy to get wrong:

- **Signedness is per instruction, not per register.** `ACC` and the registers hold bits;
  `JGZ`/`JLZ`/`SHRS`/`MULS`/`DIVS` reinterpret them as `i64`, everything else is unsigned
  or wrapping. This is why `ZERO` followed by `SUB` leaves a bit pattern `JGZ` calls negative.
- **Immediates are 24-bit sign-extended**, so the range is −8 388 608 to 8 388 607. Anything
  wider must be assembled from shifts and ORs (`collatz.asm` builds `0xDEADBEEF` this way).
- **Relative jumps count words, relative to the jump itself** — its own address, not the
  following instruction. `PC` still holds that address while the jump executes, and
  `artisa.inc` computes the same base from `$`, so no bias appears on either side. `JTA`
  is the exception: it takes an absolute byte address from `ACC`. `JRA` keeps the unit and
  the base but takes the offset from `ACC`, so it can be computed at runtime; being
  relative, it cannot leave a memory region — only `JTA` can.
- **Arithmetic wraps.** `ADD`/`SUB`/`MUL` and their immediate forms use wrapping ops; there
  is no flags register and no overflow trap.
- **Division by zero yields 0**, AArch64 style, rather than trapping. `DIV`/`DIVS` leave the
  remainder in `Rs1`, `MUL`/`MULS` leave the high half there, and `DIVI` throws the
  remainder away.
- **`SHR` is logical, `SHRS` is arithmetic, `SHL` is logical.** A shift count above 63 is
  `Trap::IllegalOperand`; counts are `u64`, so negative is unrepresentable.
- **`JTA` is unvalidated** at jump time; a misaligned or out-of-range target is caught by
  the next `step`, one instruction later. `JRA` validates its arithmetic (`checked_mul`,
  `checked_add_signed`) but not the target's shape: an `ACC` that lands mid-word is caught
  by the next `step` too.
- **Alignment is per access width, and checked before the region.** `Memory::read` and
  `Memory::write` reject `addr & (len - 1) != 0` for lengths of 1, 2, 4 and 8 with
  `Trap::MisalignedAccess`, ahead of any region dispatch — so a misaligned store to ROM
  reports `MisalignedAccess`, not `BusFault`, and RAM is never touched on a bad store. A
  byte access has mask 0 and so can never trap. Because fetch is a 4-byte read of `PC`, the
  same rule covers instruction fetch: a jump to a non-multiple of 4 is accepted by the jump
  and then traps on the next `step`, before anything is decoded. `MisalignedAccess` is
  therefore not confined to `RM*`/`WM*`. Nothing enforces alignment at assembly time —
  `#align` in the examples is the programmer's own discipline. See
  `asm/examples/misaligned.asm` for the width table and a run that dies on it.
- **`LPC` reads the PC and nothing else does.** It yields the address of the `LPC`
  instruction itself — the same base `JRA` and the assembler use. `LSP` yields `SP`,
  the top of RAM as set at init; `LLR` yields `LR`. Neither of those two is ever written
  by an instruction, so `LLR` reads 0 and a software stack has to live in a general
  register — see the pending decision below.
- **RAM is executable.** The instruction word is read through the same region-tagged path
  as a load, so the PC may point into region `0x01`. ROM stores trap, which keeps a
  program's own image immutable; RAM has no such protection, which is what makes
  self-modifying code possible at all.
- **A step either advances or branches, never both.** `NextStep::Continue` adds 4 to `PC`,
  `NextStep::Jump(addr)` assigns it, and nothing else writes `PC` — no `-4` compensation
  anywhere. A taken jump is `Ok`, not a `Trap`: control flow and faults travel in separate
  channels, so `?` inside `step` stays reserved for memory and decode failures.
- **`it` is the budget, and it is spent per instruction.** `run(max_cycle)` arms it, `step`
  refuses to begin a cycle once it reaches 0 (`Trap::MaxAllowedCycleExceeded`), and `run`
  spends one tick per instruction — branches included, so an infinite `JMP #0` is caught
  rather than escaped. No instruction can read or write it, and each `run` call re-arms it
  from `max_cycle`.

## Open work

### Implementation

- [ ] Confirm the fetch consequence of the alignment policy, or mask it. `MisalignedAccess`
      now covers instruction fetch as well, because fetch is a 4-byte `Memory::read` at `PC`:
      a jump to a non-multiple of 4 traps on the *next* step instead of decoding half of two
      instructions. That fell out of routing fetch through the same function and was not
      stated as a decision, so either accept it (today's behaviour) or have the fetch path
      mask the low bits.
- [ ] Nothing checks alignment at assembly time. `#align` in the examples is discipline, not
      enforcement, and the mask arithmetic assumes `Memory::read`/`write` are instantiated
      only at widths 1, 2, 4 and 8: the const generic accepts 3 as happily as 4, where the
      mask stops meaning anything. Either constrain the width or check data placement in the
      assembler.
- [ ] Dispatch MMIO: region `0x02` returns `UnimplementedFeature` instead of forwarding to
      `Memory.mmio`, which is never populated. `MmioDevice` is a trait with no implementors.
- [ ] Validate `JTA`/`JRA` targets at jump time rather than on the next `step`. The jump
      helpers already return a `Result` and already hold the final byte address, so both the
      alignment check (`MisalignedAccess`) and a region check can be reported there instead
      of surfacing one instruction later as a fetch fault.
- [ ] Tests. `cargo test` runs zero, partly because the crate is binary-only — integration
      tests need `src/lib.rs` plus a thin `main.rs`. Without an `encode` the cheap check is
      no longer a round trip: it is a table of `word -> Instruction` cases over all 43
      opcodes, plus the example dumps as golden values. The control-flow unit matters more
      today: a taken `Jxx` must land exactly on its label and a not-taken one on `pc + 4`
      (the off-by-one-word bug this loop already had), `JMP #0` must burn the budget rather
      than escape it, and `HLT` must leave `PC` one word past the end. `NextStep` is private,
      so these belong in `#[cfg(test)] mod tests` inside `cpu.rs`.

### Pending decision: the link register (`lr`)

`lr` exists in `Cpu`, `LLR` copies it into `ACC`, and **nothing writes it**, so `LLR`
always reads 0. The return half of a call/return convention already works — `LLR; JTA`
lands on whatever address LR holds — but the write half does not exist. `sp` is in the same
state: initialised to the top of RAM, never moved. So the ISA carries the dead hardware for
both stock answers to "where does a return address live" (a register, as in ARM `x30` /
RISC-V `ra`; a stack, as in x86's `call`) without committing to either.

The real question is not "when do I set LR" but "where does the return address live, and
what happens to it when a routine calls something else". Options, cheapest first:

1. **Manual links, then delete `lr` and `LLR`.** `LPC` makes it writable by hand:
   `LPC; ADDI #8; STA rRA` is a link and `LDA rRA; JTA` is the return. No new opcode,
   nesting is explicit because the programmer picks the slot, and this is precisely what
   `matmul.asm` already does with `r22`. Costs 3 instructions per call site and one
   register per nesting level.
2. **Add a linking jump.** One opcode that puts the address of the next instruction into
   LR and then jumps; the call becomes 1 instruction and the return stays 2. Requires a
   shape decision: relative like `JRA` (cheap, cannot leave a region) or absolute like
   `JTA` (required to call from RAM back into ROM), or both.
3. **Leave it.** `LLR` keeps returning 0 and every reader has to work out why.

Questions to settle before either:

- Can `STA` write `lr`, i.e. is it addressable like a register, or is a linking jump the
  only way in? Today neither: `reg!` only reaches `r0`–`r31`.
- Does a link overwrite `lr` unconditionally? If it does, a routine that itself calls
  something must save the incoming value first, and nothing can detect the clobber — no
  frame, no stack, and `sp` never moves.
- Is recursion in scope? One register holds one return address, so recursion needs a
  software stack, which needs a writable stack pointer (or a GPR standing in for one).

Cost check from the code that exists: `matmul.asm` calls two routines from six call
sites, and one invocation costs 8 instructions (argument, return address, target, `JTA`,
plus `LDA rRA; JTA` to return). A link makes it 5 — the return-address pair and the
target-plus-`JTA` pair collapse into one instruction — and frees `r22`. Still small
change at six sites; it starts to pay when call sites multiply — dispatch tables,
interpreters, staged routines calling each other.

### ISA decisions still open

- [ ] `DIVS` relies on `wrapping_div` for `i64::MIN / -1` (yields `MIN`, remainder 0) while
      division by zero yields 0. Both are accidental consequences of the host language,
      not spec — write them down or replace them with traps.
- [ ] Overflow policy for `ADD`/`MUL`: wrapping is what the code does, but with no flags
      register "traps/flags if overflow" is unexpressible.
- [ ] The shift-count check is `Trap::IllegalOperand` like every register check. It used to
      report a PC to disambiguate and now cannot — fold that into the fault-context item
      below rather than re-adding a field to one variant only.
- [ ] `MUL`/`MULS` clobber `Rs1` with the high half and `DIV`/`DIVS` with the remainder,
      while `DIVI` discards it. That was an opcode-budget compromise made when the space
      looked tight; with 213 opcodes free, `MOD`/`MULH` cost nothing and would make the
      operand non-destructive.
- [ ] `run(max_cycle)` re-arms `it` on every call, so two calls get two full budgets, and it
      reports nothing about consumption: neither cycles used nor the remaining `it` leaves
      the struct, so a test cannot assert a cycle count. The off-by-one is gone — exactly
      `max_cycle` instructions execute and the next attempt traps — but the counter is still
      private and reset per call.
- [ ] Write down the block reservations and what the free ranges are held for
      (`ANDI`/`ORI`/`XORI` near `0x06`, the rest of `0x25`–`0x2F`, `0x3B`–`0x4F`,
      `0x5E`–`0xEF`, `0xF7`–`0xFE`), so future additions have a rule.

### Housekeeping

- [ ] 7 dead-code warnings are expected scaffolding, now that the memory opcodes use
      `read_byte`/`read_half`/`read_word`/`read_double`/`write`: the unused `MmioDevice` trait
      with its `mmio` field, and the `DEV_*` constants. `Trap::MisalignedAccess` is no longer
      among them — `Memory::read`/`write` construct it. What is gone: `InstructionError`,
      `VmError::Trap`, `VmError::DeviceError`, `VmError::Io` and `Trap::InvalidAccessWidth` —
      `decode` now returns `Trap` directly and every execution failure ends as
      `VmError::UnrecoverableExecutionError`.
- [ ] Faults carry no context. `Trap` variants have no `pc` and no offending `word`, so
      `VM Error: UnrecoverableExecutionError(IllegalInstruction)` names the kind of failure
      but not where it happened. Restoring it costs one `u64` per variant; until then the
      state dump printed alongside the message is the only location information.

## License

AGPL-3.0-only for the VM; `src/instruction.rs` (the ISA itself) is MPL-2.0. See
`LICENSE` and `LICENSES/`.
