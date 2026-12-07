# ArtISA & ArtVM

A toy ISA and its virtual machine, written in Rust as a hands-on study of instruction
encoding, machine state, and the execution loop. Learning project, not a product.

The ISA specification lives in the module docs at the top of `src/instruction.rs`, the
assembler's opcode table in `asm/artisa.inc`, and the ISA developer guide — encoding,
semantics, memory model, control flow, assembler usage — in `asm/README.md`. Working and
teaching conventions live in `AGENTS.md`.

## Status

**It runs real programs end to end, memory included.** The image `asm/examples/collatz.asm`
assembles to is Collatz(27) plus a sampler of every instruction class; it loads, executes
1971 instructions, halts, and dumps the machine state. Six more examples cover what the VM
gained next: `romdata.asm` reads 32-bit blobs out of ROM and round-trips a value through
RAM, `matmul.asm` loads two 3x3 matrices from a 64-bit ROM blob, multiplies them with
self-modifying code staged into RAM, and prints all three matrices through the
`StdoutDevice`, `misaligned.asm` runs into `Trap::MisalignedAccess` on purpose because
`Memory` enforces per-width alignment on every access, `stdout.asm` is the smallest program
that touches the device at all, `call.asm` checks the call machinery against itself — stack
frames, two-deep nesting and the link register — and prints one letter per passing check,
and `chacha20.asm` is the largest: RFC 8439's ChaCha20, its block function and its
encryption, both test vectors off one shared block routine, 22847 instructions.

- `Cpu`: `ACC` + `r0`–`r31` (all `u64`), `PC`, `SP`, `LR`, an interval timer `it` and a
  halted flag. `step` reads the word at `PC` — bounds-checked, little-endian — executes it,
  and returns `Result<NextStep, Trap>`. `run` commits that result: `NextStep::Continue` adds
  4 to `PC`, `NextStep::Jump(addr)` loads `addr` verbatim. `PC` therefore holds the address
  of the instruction being executed, never the next one. Calls come in three shapes: `CAL`
  and `RET` move `SP` by 8 and keep the return address on the stack, `JLP` and `JLR` keep it
  in `LR` and erase it on the way back, and `JTA`/`JRA` write it into `ACC` — see
  **Three ways to keep a link** under Open work for why all three exist.
- `decode` covers all 48 assigned opcodes and `step` implements all of them; the match has
  no catch-all arm, so an unimplemented variant would not compile. An unassigned opcode is
  a `Trap::IllegalInstruction` with no payload yet — no panic. There is no `encode`:
  going from instructions back to bytes is customasm's job.
- `Memory` is a region-tagged 64-bit address space: 64 MiB read-only ROM at region `0x00`
  (the image is loaded at offset 0), RAM at `0x01` (256 MiB in `main`), MMIO at `0x02`
  (one slot so far, the `StdoutDevice`). ROM rejects stores with `BusFault`; `step` fetches
  the instruction through the same path as a load, so RAM is executable and the PC may point
  into it. That path also checks alignment: an access must sit on a multiple of its own
  width, and the check runs before the region is dispatched. MMIO adds one more gate ahead
  of dispatch: an offset at or past the device's `size()` is `OutOfBoundAccess`, so a device
  is only ever handed addresses it claims.
- `main` takes a required `<ROM>` positional and an optional `-c/--max-cycles`, loads the
  image, unpauses, runs under that budget (1 Mi instructions by default), then prints
  `Cpu`. A completed run prints the dump and exits 0; a trap prints the dump, then the
  `VmError`'s `Display` on stderr behind a `VM Error -> ` prefix, and exits 1 — for example
  `VM Error -> Unrecoverable execution error: MisalignedAccess`; a usage error exits 2,
  reported by `clap` before the VM is constructed. See **Command line** below.

### Current output

`cargo run -- asm/examples/collatz.bin` from the repo root, with that image assembled:

```
Starting ArtVM on <repo>/asm/examples/collatz.bin (352 bytes)...
CPU State | PC: 0x00000160 (352) | SP: 0x0100000010000000 | LR: 0x0000000000000000 | ACC: 0xffffffffffffffff | Halted: true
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
advances `PC` after it. `SP` is the top of the 256 MiB RAM window and `LR` is 0 here
because `collatz.asm` calls nothing: `CAL` is the only instruction that lowers `SP`, `RET`
the only one that raises it, and only `JLP`/`JLR` touch `LR`. The dump is hex, so negative
values wear their two's complement. The comment block at the top of
`asm/examples/collatz.asm` decodes every number here.

## Layout

```
src/instruction.rs   ISA spec (module docs), Instruction enum, decode
src/cpu.rs           Machine state, NextStep, step, run, interval timer, Display dump
src/memory.rs        Region-tagged address space, ROM/RAM/MMIO, alignment and bounds checks
src/error.rs         Trap and VmError
src/main.rs          CLI (clap derive), load image, run, print state
asm/artisa.inc       customasm rules — the assembler's copy of the opcode table
asm/examples/        hello.asm (smoke test), collatz.asm (register instruction sampler),
                     romdata.asm (ROM blobs, byte and word reads, RAM round-trip),
                     matmul.asm (blob-loaded matrices, RAM-staged self-modifying code),
                     misaligned.asm (per-width alignment, a run that traps on purpose),
                     stdout.asm (the smallest StdoutDevice program: a string to MMIO),
                     call.asm (CAL/RET frames, nesting, JLP/JLR — self-checking),
                     chacha20.asm (RFC 8439 ChaCha20 block function and encryption)
```

## Build

```sh
cargo build
customasm asm/examples/collatz.asm            # writes collatz.bin next to the source
cargo run -- asm/examples/collatz.bin         # the register sampler
cargo run -- asm/examples/matmul.bin          # matrices printed via StdoutDevice
cargo run -- asm/examples/stdout.bin          # smallest StdoutDevice program
cargo run -- asm/examples/call.bin            # prints 123456789ABCDE when the calls work
cargo run -- asm/examples/chacha20.bin        # RFC 8439 ChaCha20, both test vectors
cargo run -- asm/examples/collatz.bin -c 100  # cut the run short, dump a live state
cargo test                                    # 0 tests, still
```

Nothing is defaulted and nothing is anchored to `CARGO_MANIFEST_DIR`: the ROM path is a
required positional, so every run names its image and relative paths resolve against the
working directory. `*.bin` is gitignored — assemble before the first run, or `main` exits
1 with the command you need.

Every example's header states what a run should produce: the dump register by register
(`collatz.asm`, `romdata.asm`, `matmul.asm`, `chacha20.asm`), the bytes on stdout
(`stdout.asm`, `matmul.asm`, `chacha20.asm`), the state at which the run dies
(`misaligned.asm`), or a line of check letters (`call.asm`, which checks itself and prints
`123456789ABCDE`). `hello.asm` is the exception — three instructions and nothing to
compare. Diffing whichever of those a run prints is the only test the project has today.

## Command line

One required positional and one option, so `clap`'s derive covers the whole surface:

```
Run an assembled ArtISA ROM image on the virtual machine

Usage: artvm [OPTIONS] <ROM>

Arguments:
  <ROM>  Assembled ROM image to load, as emitted by `customasm`

Options:
  -c, --max-cycles <N>  Instruction budget for a single run; the VM faults once it is spent [default: 1048576]
  -h, --help            Print help
  -V, --version         Print version
```

- **`<ROM>` is required and has no default.** It is a `PathBuf`, so a non-UTF8 filename is
  legal, and `--` still ends option parsing if the file itself begins with a `-`.
- **`-c/--max-cycles` feeds `Cpu::run`**, which re-arms `it` on every call: this is a
  per-run budget, not a lifetime one. `-c 0` is legal and useful — it executes nothing and
  dumps the state an image loads into, without a second code path for "load only".
- **The budget bounds a run, it does not extend one.** `HLT` still ends the run early, and
  exhausting the limit is `MaxAllowedCycleExceeded`, never a hang. Collatz needs 1971
  instructions, so the old 64 Ki budget was never the binding constraint; the 1 Mi default
  is sized for `matmul.asm` and its successors, and remains a `u32` because that is what
  `run` takes.
- **Exit codes**: 0 completed, 1 trap or unreadable image, 2 usage error. The last is
  `clap`'s, reported before any VM state exists — with the offending value named, a range
  for a number that does not fit, and a suggestion for a near miss such as `--max-cycle`.

## ISA at a glance

32-bit instructions, 8-bit opcode. 32 registers (`r0`–`r31`) plus a single accumulator
`ACC`; all 33 are stored as `u64`. Memory is byte-addressable and little-endian; addresses
are 64-bit and region-tagged (bits 63..56 select ROM, RAM or MMIO).

| Block        | Opcodes                | Format                                             |
| ------------ | ---------------------- | -------------------------------------------------- |
| Immediate    | `0x01`–`0x05`          | 8-bit opcode, 24-bit sign-extended immediate       |
| Jumps        | `0x20`–`0x24`          | 8-bit opcode, 24-bit signed **word** offset        |
| Memory       | `0x30`–`0x3A`          | 8-bit opcode, 5-bit register, 19 bits unused       |
| Calls        | `0x40`–`0x41`          | 8-bit opcode, 5-bit register, 19 bits unused       |
| Register     | `0x50`–`0x5D`          | 8-bit opcode, 5-bit `Rs1`, 19 bits unused          |
| Zero-operand | `0xF0`–`0xF8`, `0xFE`, `0xFF` | 8-bit opcode, 24 bits unused                |

48 assigned, 208 free. `0x00` is deliberately unassigned and traps — a zero word is a bug,
not a no-op, which is why `NOP` sits at `0xFE` next to `HLT` rather than at 0.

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
- **The two computed jumps link.** `JTA` and `JRA` write the address of the following
  instruction (`PC + 4`, a byte address) into `ACC` before transferring control, so
  `LDI #routine; JTA` is a call and `LDA rRA; JTA` is the return. Four things follow:
  the target is read out of `ACC` first, so an argument cannot ride in `ACC`; the link is
  written unconditionally, so a routine that calls something must save its own incoming
  link before it does; a function cannot return a result in `ACC`, because the returning
  `JTA` overwrites it with a fresh link; and the link is a byte address even for `JRA`,
  whose offset is in words, so a return is `JTA`. One slot, and nothing detects a clobber —
  nesting depth is still the programmer's registers. `matmul.asm` uses this convention.
- **The calls that do not touch `ACC`.** `CAL` pushes `PC + 4` at `SP -= 8` and jumps to the
  address in a register; `RET` reads the double at `SP`, raises `SP` by 8 and jumps there.
  `JLP` writes `PC + 4` into `LR` instead, and `JLR` jumps to `LR` and then erases it. Both
  pairs read their target from a register rather than from `ACC`, so an argument can ride in
  and a result can ride out — the two things the `JTA` link forbids. `CAL`/`RET` is the one
  that nests, because the stack does. `chacha20.asm` uses both.
- **A return with no link traps, and only a return can.** `RET` with `SP` at the top of RAM
  is `ReturnToEmptyStack`; `JLR` with `LR == 0` is `JumpLinkEmpty`, which is a sound test
  only because `JLP` writes `PC + 4` and a fetched `PC` is never negative, so 0 cannot be a
  real return address. Both are decided before the jump, so a fault leaves `PC`, `SP` and
  `LR` describing the bad call. Every other branch is unchecked: `JTA`, `JRA`, `CAL` and
  `JLP` accept any target and are caught by the next fetch if it is a bad one.
- **Arithmetic wraps.** `ADD`/`SUB`/`MUL` and their immediate forms use wrapping ops; there
  is no flags register and no overflow trap.
- **Division by zero yields 0**, AArch64 style, rather than trapping. `DIV`/`DIVS` leave the
  remainder in `Rs1`, `MUL`/`MULS` leave the high half there, and `DIVI` throws the
  remainder away.
- **`SHR` is logical, `SHRS` is arithmetic, `SHL` is logical.** A shift count above 63 is
  `Trap::IllegalOperand`; counts are `u64`, so negative is unrepresentable.
- **`JTA` is unvalidated** at jump time; a misaligned or out-of-range target is caught by
  the next `step`, one instruction later — with the link already written, so the fault
  leaves `ACC` holding the return address rather than the bad target. `JRA` validates its
  arithmetic (`checked_mul`, `checked_add_signed`) before writing its link, so an overflow
  trap there leaves `ACC` holding the offset, and not the target's shape either way: an
  `ACC` that lands mid-word is caught by the next `step` too.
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
  instruction itself — the same base `JRA` and the assembler use, and the manual link
  (`LPC; ADDI #8`) that the computed jumps replaced. `LSP` and `LLR` are the other two
  machine-register reads: `SP` is the top of RAM while the stack is empty and 8 bytes lower
  per outstanding `CAL`, and `LR` is 0 until a `JLP` arms it and 0 again once a `JLR` has
  spent it. Nothing else in the ISA can write either — only `CAL`/`RET` move `SP`, only
  `JLP`/`JLR` touch `LR`.
- **RAM is executable.** The instruction word is read through the same region-tagged path
  as a load, so the PC may point into region `0x01`. ROM stores trap, which keeps a
  program's own image immutable; RAM has no such protection, which is what makes
  self-modifying code possible at all.
- **A step either advances or branches, never both.** `NextStep::Continue` adds 4 to `PC`,
  `NextStep::Jump(addr)` assigns it, and nothing else writes `PC` — no `-4` compensation
  anywhere. A branch is not a state-free step, though: `JTA`/`JRA` write their link into
  `ACC` before returning it, `CAL`/`JLP` write `SP`/`LR`, and `RET`/`JLR` do so on the way
  out. A taken jump is `Ok`, not a `Trap`: control flow and faults travel in separate
  channels, so `?` inside `step` stays reserved for memory and decode failures — with the
  two exceptions above, which have to report the bad call rather than jump to it.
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
- [ ] Validate call and jump targets at transfer time rather than on the next `step`.
      `JTA`, `JRA`, `CAL` and `JLP` all accept any address; a misaligned or out-of-region one
      is reported by the fetch that follows, one instruction later, with the link already
      written (`CAL` has even moved `SP`). The jump helpers already return a `Result` and
      already hold the final byte address, so both the alignment check (`MisalignedAccess`)
      and a region check fit there. Pick one behaviour and state why, because it also
      decides what the state dump shows at the fault.
- [ ] `JRA` is still prose-only: no example uses it. `call.asm` pins `CAL`, `RET`, `JLP`,
      `LLR` and `JLR`; nothing pins a computed relative jump or its link.
- [ ] Tests. `cargo test` runs zero, partly because the crate is binary-only — integration
      tests need `src/lib.rs` plus a thin `main.rs`. Without an `encode` the cheap check is
      no longer a round trip: it is a table of `word -> Instruction` cases over all 48
      opcodes, plus the example dumps as golden values. The control-flow unit matters more
      today: a taken `Jxx` must land exactly on its label and a not-taken one on `pc + 4`
      (the off-by-one-word bug this loop already had), `JMP #0` must burn the budget rather
      than escape it, and `HLT` must leave `PC` one word past the end. The links need the
      same treatment: `JTA` and `JRA` must each land on their target with `ACC` equal to
      their own address + 4 and `JRA` must leave `ACC` alone when its offset overflows;
      `CAL`/`RET` must nest and must trap `ReturnToEmptyStack` on an empty stack; `JLR` must
      trap `JumpLinkEmpty` both before any `JLP` and on a second return. `call.asm` covers
      the success half of the last two from the outside; the traps need the harness.
      `NextStep` is private, so these belong in `#[cfg(test)] mod tests` inside `cpu.rs`.

### Decided: three ways to keep a link, and the `ACC` one stays

The ISA records `PC + 4` in three different places, and this is deliberate rather than
half-finished: `JTA`/`JRA` write it into `ACC`, `CAL`/`RET` keep it on a stack at `SP`, and
`JLP`/`JLR` keep it in `LR`. Each pair is the cheapest thing that does its job.

- **`CAL`/`RET` is the default.** It is the only one that nests to any depth, the only one
  a nested routine cannot ruin, and it leaves `ACC` free, so an argument can ride in and a
  result can ride out. The price is 8 bytes of RAM and a memory write and read per call.
- **`JLP`/`JLR` is for leaves.** No memory traffic, one slot. A routine reached by `JLP`
  that calls anything must stash `LR` first, which is exactly the `JTA` discipline — so it
  buys `ACC` freedom, not safety.
- **`JTA`/`JRA` keep their link because it costs nothing to have.** The link rides on the
  only two jumps that take a computed address, so it spends no opcode and gives the
  cheapest call site (2 instructions, no register for the target) and a return that can go
  anywhere `ACC` points. It costs `ACC` at both ends, which is why a routine called this
  way has to save the link before it touches `ACC`, cannot take an argument in `ACC`, and
  cannot return one there either.

Removing the side effect from `JTA`/`JRA` was on the table and is not free: it is a
breaking ISA change (`matmul.asm` and every example that calls with `JTA` would start
falling through to the next block instead of returning — silently, since nothing would
trap), and it would leave computed jumps as the one control-flow instruction that cannot
express a call. So the link stays, and the convention is a choice the programmer makes per
routine rather than something the ISA forces.

What the three do not share is detectability, and that asymmetry is the real cost of
keeping all three. `RET` with `SP` at the top of RAM is `ReturnToEmptyStack`; `JLR` with
`LR == 0` is `JumpLinkEmpty`, and the sentinel is sound only because `JLP` writes `PC + 4`
and a fetched `PC` is never negative. A clobbered `ACC` slot has no such test — nothing in
the machine can tell a stale return address from a fresh one — so a routine called with
`JTA` that forgets to save its link returns to the wrong place and reports nothing.

The recorded history is worth keeping straight, because the ISA has been both ways: the
first version had an `lr` and no stack, then dropped both and let the computed jumps link,
and now has the stack and `LR` back *without* taking the link away from `JTA`/`JRA`. The
first `LR` was removed for the same reason `CAL`/`RET` is preferred now — one slot with no
stack behind it is a discipline, not a mechanism — and it is only worth having again
because the stack arrived alongside it and covers the nesting case.

Cost check against the code that exists: `matmul.asm` calls two leaf routines from six call
sites with `LDI #ret; STA rRA; LDI #target; JTA`, 8 instructions per invocation. Converting
to `CAL`/`RET` would be *cheaper* — one instruction less per site, because the return
address no longer has to be loaded, and two less per invocation, because there is no
prologue and `RET` replaces `LDA rRA; JTA`. It was left alone anyway: converting moves
`r22`, `r31` and `SP`, so the register dump and the step counts the header documents would
all have to be re-derived, and the file says so where the convention is introduced. The
staged engine is the other shape — 27 entries from a single site, so one `STA r22` in the
driver amortises 27 ways, while those same 27 invocations would each pay a stack write and
read, which is the one cost a register-held link does not have. `chacha20.asm` did convert,
and five call sites plus five invocations left it 5 instructions cheaper. The rule: a link
pays in proportion to call sites per routine, and costs one save per invocation.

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
      looked tight; with 208 opcodes free, `MOD`/`MULH` cost nothing and would make the
      operand non-destructive.
- [ ] `run(max_cycle)` re-arms `it` on every call, so two calls get two full budgets, and it
      reports nothing about consumption: neither cycles used nor the remaining `it` leaves
      the struct, so a test cannot assert a cycle count. The off-by-one is gone — exactly
      `max_cycle` instructions execute and the next attempt traps — but the counter is still
      private and reset per call.
- [ ] Write down the block reservations and what the free ranges are held for
      (`ANDI`/`ORI`/`XORI` near `0x06`, the rest of `0x25`–`0x2F`, `0x3B`–`0x3F`,
      `0x42`–`0x4F`, `0x5E`–`0xEF`, `0xF9`–`0xFD`), so future additions have a rule.
      `0x00` is not free in that sense: it is held unassigned on purpose, so a zero word
      traps instead of executing as a `NOP`. That is why `NOP` went to `0xFE`.

### Housekeeping

`cargo build` is warning-clean. The scaffolding was deleted rather than suppressed:
`Trap::UnimplementedFeature` and `DEV_SLOT_MASK` are gone, `MmioDevice::size` is consulted on
every MMIO access, and `VmError` derives `thiserror`'s `Display`, which reads the two payloads
that dead-code analysis had called unread. `Trap::MisalignedAccess` was never among them —
`Memory::read`/`write` construct it.

- [ ] Faults carry no context. `Trap` variants have no `pc` and no offending `word`, so
      `VM Error -> Unrecoverable execution error: IllegalInstruction` names the kind of
      failure but not where it happened. Restoring it costs one `u64` per variant; until
      then the state dump printed alongside the message is the only location information.

## License

AGPL-3.0-only for the VM; `src/instruction.rs` (the ISA itself) is MPL-2.0. See
`LICENSE` and `LICENSES/`.
