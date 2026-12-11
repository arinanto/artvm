# ArtISA & ArtVM

> **Stale where it describes the ISA: the v2 port is in progress.** `main` still runs ArtISA
> **v0**, which is what the tables and the "ISA at a glance" section below describe. The v2
> port removes the implicit accumulator: explicit destinations everywhere, `lda` and `sta`
> collapsed into one `mov rd, rs`, and narrower immediates. [`FUTURE.md`](FUTURE.md) is the
> design record for that work. The VM, the memory model and the device layer are not changing
> in the port; the instruction encoding is.

A toy ISA and its virtual machine, written in Rust as a hands-on study of instruction
encoding, machine state, and the execution loop. Learning project, not a product.

The ISA specification lives in the module docs at the top of `src/instruction.rs`, the
assembler's opcode table in `asm/artisa.ruleset.asm`, and the ISA developer guide — encoding,
semantics, memory model, control flow, assembler usage — in `asm/README.md`. Working and
teaching conventions live in `AGENTS.md`.

If you are writing ArtISA programs and running them on the `artvm` binary, start with
[`MANUAL.md`](MANUAL.md) — command line, ISA reference, memory map, devices, assembler and
debugging from the user's side.

## Status

**It runs real programs end to end, memory included.** Four examples assemble and run
against the current ISA, and those four are the whole set: the other programs written for
this machine now live in their own project. `stdout.asm` is the smallest `StdoutDevice`
program; `call.asm` checks the call machinery against itself — a leaf call, a call through
a register, a frame in `r31` with a two-deep nesting — and prints one letter per passing
check; `validation.asm` is the instruction-set smoke test, one numbered test per
instruction class, reporting through `r30` in the state dump; and `fileprint.asm` streams a
file to stdout through the `FileMapDevice` and `StdoutDevice` windows, stopping at the first
byte that is not basic ASCII.

- `Cpu`: `ACC` + `r0`–`r31` (all `u64`), `PC`, `LR`, an interval timer `it` and a halted
  flag. `step` reads the word at `PC` — bounds-checked, little-endian — executes it, and
  returns `Result<NextStep, Trap>`. `run` commits that result: `NextStep::Continue` adds 4
  to `PC`, `NextStep::Jump(addr)` loads `addr` verbatim. `PC` therefore holds the address
  of the instruction being executed, never the next one. There is no stack pointer:
  `Cpu::new` seeds `r31` with one past the top of RAM, and a stack is a convention a
  program keeps in a register. Calls are `jlw` (immediate target) and `jlr` (register
  target), both of which write `PC + 4` into `LR`; `rtl` returns through `LR` and clears
  it. Nesting is `wlr`/`rlr`, which move `LR` through memory with a pre/post-index flag.
- `decode` covers all 59 assigned opcodes and `step` implements all of them; the match has
  no catch-all arm, so an unimplemented variant would not compile. An unassigned opcode is
  a `Trap::IllegalInstruction` with no payload yet — no panic. There is no `encode`:
  going from instructions back to bytes is customasm's job.
- `Memory` is a region-tagged 64-bit address space: 64 MiB read-only ROM at region `0x00`
  (the image is loaded at offset 0), RAM at `0x01` (256 MiB in `main`), MMIO at `0x02`
  (one slot so far, the `StdoutDevice`), and a random source at `0xFF` (one 64-bit port at
  offset 0: every read draws host entropy, a store traps `BusFault`). ROM rejects stores
  with `BusFault`; only the two lowest tags execute — `Cpu::fetch_and_decode` refuses a `PC`
  at or above `0x0200_0000_0000_0000` with `Trap::NoExecuteAddress` *before* it reads, so
  nothing is fetched, no device is called and no entropy is drawn, and MMIO and `0xFF` are
  data-only. Otherwise a fetch takes the same path as a load, and that path also checks
  alignment: an access must sit on a multiple of its own width, and the check runs before
  the region is dispatched — for a fetch, after the executability gate. MMIO adds one more
  gate ahead of dispatch: an offset at or past the device's `size()` is `OutOfBoundAccess`,
  so a device is only ever handed addresses it claims.
- `main` takes a required `<ROM>` positional and an optional `-c/--max-cycles`, loads the
  image, unpauses, runs under that budget (1 Mi instructions by default), then prints
  `Cpu`. A completed run prints the dump and exits 0; a trap prints the dump, then the
  `VmError`'s `Display` on stderr behind a `VM Error -> ` prefix, and exits 1 — for example
  `VM Error -> Unrecoverable execution error: MisalignedAccess`; a usage error exits 2,
  reported by `clap` before the VM is constructed. See **Command line** below.

### Current output

`cargo run -- asm/examples/call.bin` from the repo root, with that image assembled:

```
Starting ArtVM on <repo>/asm/examples/call.bin (548 bytes)...
123456789AB
CPU State | PC: 0x000000e4 (228) | LR: 0x0000000000000000 | ACC: 0x000000000000000a | Halted: true
 R0 : 0x0200000000000000 | R1 : 0x0000000000000038 | R2 : 0x0000000000000124 | R3 : 0x0000000000000000
 R4 : 0x0000000000000000 | R5 : 0x0000000000001234 | R6 : 0x0000000000004321 | R7 : 0x0000000000000034
 R8 : 0x00000000000000bc | R9 : 0x0000000000000042 | R10: 0x0000000000000000 | R11: 0x0000000000001234
 R12: 0x0000000000000090 | R13: 0x0000000000000000 | R14: 0x0000000000004321 | R15: 0x0000000000000090
 R16: 0x0000000000004321 | R17: 0x00000000000000bc | R18: 0x0000000000000000 | R19: 0x0000000000000000
 R20: 0x0100000010000000 | R21: 0x010000000ffffff8 | R22: 0x010000000ffffff8 | R23: 0x00000000000000bc
 R24: 0x00000000000000bc | R25: 0x0000000000000000 | R26: 0x0000000000000000 | R27: 0x0000000000000000
 R28: 0x0000000000000000 | R29: 0x0000000000000000 | R30: 0x0000000000000000 | R31: 0x0100000010000000
```

`PC` is one word past the `hlt` because `hlt` is an ordinary `Continue` and the loop
advances `PC` after it. `LR` is 0 because `rtl` spent the last link and cleared it. `ACC`
holds `0x0A`, the newline the program prints at the end. The frame arithmetic is visible
in the registers: `r20` is the empty-stack mark exactly as `Cpu::new` seeded `r31`
(`top_of_ram`), `r21`/`r22` are the frame slot one 8-byte word below it, and `r31` is back
on the mark after the epilogue's `rlr [r31], #8`. `r8` and `r17` are equal because check 8
saw the push leave `ACC` alone across the call. The dump is hex, so negative values wear
their two's complement. The comment block at the top of `asm/examples/call.asm` decodes
every number here.

## Layout

```
src/instruction.rs   ISA spec (module docs), Instruction enum, decode
src/cpu.rs           Machine state, NextStep, step, run, indexed_addr, budget, dump
src/memory.rs        Region-tagged address space, ROM/RAM/MMIO/random, alignment, bounds
src/error.rs         Trap and VmError
src/main.rs          CLI (clap derive), load image, run, print state
asm/artisa.ruleset.asm customasm rules — the assembler's copy of the opcode table
asm/examples/        stdout.asm (the smallest StdoutDevice program: a string to MMIO),
                     call.asm (jlw/jlr/rtl, a stack in r31, pre/post memory ops — self-checking),
                     validation.asm (instruction-set smoke test, one numbered test per class),
                     fileprint.asm (FileMapDevice + StdoutDevice: a file streamed to stdout)
```

## Build

```sh
cargo build
customasm asm/examples/call.asm              # writes call.bin next to the source
cargo run -- asm/examples/call.bin           # prints 123456789AB when the calls work
cargo run -- asm/examples/stdout.bin         # smallest StdoutDevice program
cargo run -- asm/examples/validation.bin     # smoke test: r30 = 0x7FFF in the dump means pass
cargo run -- asm/examples/call.bin -c 100    # cut the run short, dump a live state
cargo test                                   # 0 tests, still
```

Nothing is defaulted and nothing is anchored to `CARGO_MANIFEST_DIR`: the ROM path is a
required positional, so every run names its image and relative paths resolve against the
working directory. `*.bin` is gitignored — assemble before the first run, or `main` exits
1 with the command you need.

Every example's header states what a run should produce: the bytes on stdout
(`stdout.asm`, `fileprint.asm`), a marker in the state dump (`validation.asm`, whose `r30`
reads `0x7FFF` only if all twelve tests passed), or a line of check letters (`call.asm`,
which checks itself and prints `123456789AB`). Diffing whichever of those a run prints is
the only test the project has today.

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
- **The budget bounds a run, it does not extend one.** `hlt` still ends the run early, and
  exhausting the limit is `MaxAllowedCycleExceeded`, never a hang. `call.asm` needs a few
  hundred instructions; the 1 Mi default is sized so that a run ends at `hlt` rather than
  on the budget, where you would be looking at a truncated dump. It remains a `u32`
  because that is what `run` takes.
- **Exit codes**: 0 completed, 1 trap or unreadable image, 2 usage error. The last is
  `clap`'s, reported before any VM state exists — with the offending value named, a range
  for a number that does not fit, and a suggestion for a near miss such as `--max-cycle`.

## ISA at a glance

32-bit instructions, 8-bit opcode. 32 registers (`r0`–`r31`) plus a single accumulator
`ACC`; all 33 are stored as `u64`. Memory is byte-addressable and little-endian; addresses
are 64-bit and region-tagged (bits 63..56 select ROM, RAM, MMIO or the random port).

| Block           | Opcodes                 | Format                                                        |
| --------------- | ----------------------- | ------------------------------------------------------------- |
| Immediate       | `0x01`–`0x05`           | 8-bit opcode, 24-bit sign-extended immediate                  |
| Jumps           | `0x20`–`0x25`           | 8-bit opcode, 24-bit signed **word** offset (`jlw` links)     |
| Memory          | `0x30`–`0x3A`           | 8-bit opcode, 5-bit `Rs1`, **1-bit pre, 1-bit writeback**, 17-bit signed byte count |
| Register jumps  | `0x40`–`0x41`           | 8-bit opcode, 5-bit `Rs1` (`jlr` links)                       |
| Register + float | `0x50`–`0x68`           | 8-bit opcode, 5-bit `Rs1`, 19 bits unused (5-bit `Rs2` + 14 unused for `mul`/`muls`/`div`/`divs`/`feq`/`flt`/`fle`) |
| Link register   | `0xE0`–`0xE3`           | `llr`/`slr` take a register; `rlr`/`wlr` take the memory operand |
| Zero-operand    | `0xF0`, `0xF1`, `0xF2`, `0xF3`, `0xFE`, `0xFF` | 8-bit opcode, 24 bits unused |

The register block runs `0x50`–`0x5D` and is uniform except for its last four opcodes:
`mul`, `muls`, `div` and `divs` take a second register in bits 18..14 and leave 14 unused,
because they produce two results and `ACC` holds one. `Rs1` is the operand and survives;
`Rs2` is where the second result goes. The float block at `0x5E`–`0x68` reuses both shapes:
the conversions and the four arithmetic ops take one register, and `feq`/`flt`/`fle` take
two — they compare `Rs1` against `Rs2` and write `1`/`0` to `ACC`.

59 assigned, 197 free. `0x00` is deliberately unassigned and traps — a zero word is a bug,
not a no-op, which is why `nop` sits at `0xFE` next to `hlt` rather than at 0. `0xF4`–`0xFD`
are unassigned for the same reason: they belonged to the retired
control-flow layout, so a stale image that reaches one traps instead of executing as
something else, and a stale source fails to assemble.

Semantics that are decided now, and easy to get wrong:

- **Signedness is per instruction, not per register.** `ACC` and the registers hold bits;
  `jgz`/`jlz`/`shrs`/`muls`/`divs` reinterpret them as `i64`, everything else is unsigned
  or wrapping. This is why `zero` followed by `sub` leaves a bit pattern `jgz` calls negative.
- **Immediates are sign-extended, at two widths.** `I-type` carries 24 bits (−8,388,608 …
  8,388,607); the memory operand carries 17 (−65,536 … 65,535). Anything wider must be
  assembled from shifts and ORs.
- **Relative jumps count words, relative to the jump itself** — its own address, not the
  following instruction. `PC` still holds that address while the jump executes, and
  `artisa.ruleset.asm` computes the same base from `$`, so no bias appears on either side.
- **The memory operand moves its own pointer.** `rmd [r5], #8` is "read at `r5`, then
  `r5 += 8`"; `wmd [r31, #-8]!` is "`r31 -= 8`, then write at `r31`". The `!` is the
  assembler's marker for the move-before-access form, borrowed from ARM64, and it sets both
  mode bits. Two bits are encoded — `pre` at 18 and writeback at 17 — because the decoder
  keeps a third code for offset addressing, where the address is `Rs1 + imm` and `Rs1` is
  left alone. It is spelled `[rN, #imm]` — the same brackets and comma as pre-index, with
  the `!` omitted, so the marker alone decides whether the adjustment is written back. In
  post and pre the adjustment happens before the access is attempted, so a faulting
  access leaves the pointer already moved; offset never writes the register at all.
- **`LR` is the only link, and only `rtl` checks it.** `jlw` and `jlr` write `PC + 4` into
  `LR` before branching; `rtl` jumps there and clears it, trapping `JumpLinkEmpty` when
  `LR == 0`. 0 is a sound sentinel because a fetched `PC` is a ROM or RAM address, so no
  real link can be 0. Nothing else validates anything: `jtr` and `jlr` accept any target,
  and a clobbered `LR` is a wrong jump on the next return, not a fault.
- **Nesting is the programmer's stack.** There is no stack instruction and no `SP`
  register: `r31` starts at the top of RAM and a frame is `wlr [r31, #-8]!` on entry and
  `rlr [r31], #8` before the return. Neither touches `ACC`, so arguments and results can
  still ride in the accumulator across the call. `slr`/`llr` save the link through a
  register instead, which is enough for shallow nesting and costs no memory traffic. Depth
  is never checked.
- **Arithmetic wraps.** `add`/`sub`/`mul` and their immediate forms use wrapping ops; there
  is no flags register and no overflow trap.
- **Division by zero yields 0**, AArch64 style, rather than trapping. `div`/`divs` write the
  remainder to `Rs2`, `mul`/`muls` the high half of the 128-bit product there, and `divi`
  throws the remainder away. `Rs1` is the operand and is not written — that second register
  field exists so the operand survives — while naming `Rs1` twice restores the old
  destructive form.
- **Floats are `f64` bit patterns in the same slots, not a second register file.** `fcld`/
  `fclsd` convert a register from an integer, `fcdl`/`fcdls` convert one back (truncating
  toward zero, saturating on overflow and NaN → 0, so no conversion traps), and
  `fadd`/`fsub`/`fmul`/`fdiv` read `ACC` as the left operand and a register as the right.
  `feq`/`flt`/`fle` are the exception in the other direction: they read two registers and
  ignore `ACC` as an input, writing 1/0 to it. Arithmetic rounds to nearest, ties to even;
  `fdiv` by zero gives ±∞ (NaN for `0/0`) where integer division gives 0; every arithmetic
  NaN is canonicalised to `0x7FF8_0000_0000_0000`; and IEEE comparisons make any NaN false
  against everything, itself included. There is no float immediate, no rounding-mode
  control, no FP status and no FP trap — an unrepresentable result is a number.
- **`shr` is logical, `shrs` is arithmetic, `shl` is logical.** A shift count above 63 is
  `Trap::IllegalOperand`; counts are `u64`, so negative is unrepresentable.
- **Jump targets are unvalidated.** `jtr`, `jlr` and `jlw` accept any address; a
  misaligned target, or one outside ROM and RAM, is caught by the next `step`, one
  instruction later, with `LR` already written — `MisalignedAccess` or
  `NoExecuteAddress`. Only `rtl` can fail as a branch.
- **Alignment is per access width, and checked before the region.** `Memory::read` and
  `Memory::write` reject `addr & (len - 1) != 0` for lengths of 1, 2, 4 and 8 with
  `Trap::MisalignedAccess`, ahead of any region dispatch — so a misaligned store to ROM
  reports `MisalignedAccess`, not `BusFault`, and RAM is never touched on a bad store. A
  byte access has mask 0 and so can never trap. Because fetch is a 4-byte read of `PC`, the
  same rule covers instruction fetch: a jump to a non-multiple of 4 is accepted by the jump
  and then traps on the next `step`, before anything is decoded — unless the target is
  outside ROM and RAM, in which case `NoExecuteAddress` is decided before the read.
  `MisalignedAccess` is therefore not confined to the memory instructions. Nothing enforces
  alignment at assembly time — `#align` in the examples is the programmer's own discipline.
- **`lpc` reads the PC and nothing else does.** It yields the address of the `lpc`
  instruction itself — the same base the relative jumps and the assembler use, and the only
  way to learn an address without being handed a label. `slr` and `llr` are the other two
  machine-register accesses: they move `LR` to and from a general register, and `rlr`/`wlr`
  do the same through memory. Nothing else in the ISA can write `LR`.
- **Only ROM and RAM are executable, and the region tag decides.** The instruction word is
  read through the same region-tagged path as a load, so the PC may point into region `0x01`
  and self-modifying code works. Everything else is data-only: `Cpu::fetch_and_decode`
  rejects a `PC` at or above `0x0200_0000_0000_0000` with `Trap::NoExecuteAddress` before
  the word is read, so a `jtr` into MMIO or `0xFF` executes nothing, calls no device and
  draws no entropy. The bound is a numeric one because ROM and RAM are the two lowest tags;
  the tag is what makes RAM executable, not the contents. ROM stores trap, which keeps a
  program's own image immutable.
- **Region `0xFF` is a source, not storage.** Offset 0 is the only address it answers, at
  any width, and every read draws fresh bytes from the host's OS entropy source. Reads do
  not address: two reads of the same address never agree, and a `rmb` there is unrelated to
  the `rmd` before it. A value worth keeping goes into a register or RAM. There is no seed,
  so no program that reads `0xFF` is reproducible.
- **A step either advances or branches, never both.** `NextStep::Continue` adds 4 to `PC`,
  `NextStep::Jump(addr)` assigns it, and nothing else writes `PC` — no `-4` compensation
  anywhere. A branch is not a state-free step, though: `jlw`/`jlr` write `LR` before
  returning their branch, `rtl` clears it, and every memory instruction writes its address
  register. A taken jump is `Ok`, not a `Trap`: control flow and faults travel in separate
  channels, so `?` inside `step` stays reserved for memory and decode failures — with the
  `rtl`/`JumpLinkEmpty` exception, which has to report the bad return rather than jump
  through it.
- **`it` is the budget, and it is spent per instruction.** `run(max_cycle)` arms it, `step`
  refuses to begin a cycle once it reaches 0 (`Trap::MaxAllowedCycleExceeded`), and `run`
  spends one tick per instruction — branches included, so an infinite `jmp #0` is caught
  rather than escaped. No instruction can read or write it, and each `run` call re-arms it
  from `max_cycle`.

## Open work

### Implementation

- [ ] Confirm the fetch consequence of the alignment policy, or mask it. `MisalignedAccess`
  covers instruction fetch as well, because fetch is a 4-byte `Memory::read` at `PC`: a
  jump to a non-multiple of 4 traps on the *next* step instead of decoding half of two
  instructions. That fell out of routing fetch through the same function and was not stated
  as a decision, so either accept it (today's behaviour) or have the fetch path mask the
  low bits.
- [ ] Nothing checks alignment at assembly time. `#align` in the examples is discipline, not
  enforcement, and the mask arithmetic assumes `Memory::read`/`write` are instantiated
  only at widths 1, 2, 4 and 8: the const generic accepts 3 as happily as 4, where the
  mask stops meaning anything. Either constrain the width or check data placement in the
  assembler.
- [ ] Validate jump targets at transfer time rather than on the next `step`. `jtr`, `jlr`
  and `jlw` all accept any address; a misaligned or non-executable one is reported by the
  fetch that follows, one instruction later, with `LR` already written. `jump_relative_if`
  already returns a `Result` and already holds the final byte address, so both the
  alignment check (`MisalignedAccess`) and the executability check (`NoExecuteAddress`) fit
  there. Pick one behaviour and state why, because it also decides what the state dump
  shows at the fault.
- [ ] Tests. `cargo test` runs zero, partly because the crate is binary-only — integration
  tests need `src/lib.rs` plus a thin `main.rs`. Without an `encode` the cheap check is
  no longer a round trip: it is a table of `word -> Instruction` cases over all 59
  opcodes, plus the example dumps as golden values. The control-flow unit matters more
  today: a taken `Jxx` must land exactly on its label and a not-taken one on `pc + 4`
  (the off-by-one-word bug this loop already had), `jmp #0` must burn the budget rather
  than escape it, and `hlt` must leave `PC` one word past the end. The links need the same
  treatment: `jlw` and `jlr` must each land on their target with `LR` equal to their own
  address + 4, `rtl` must clear `LR` and must trap `JumpLinkEmpty` on a second return, and
  `indexed_addr` must be pinned in all three modes — post reads at the old address and
  moves after, pre moves first and reads at the new one, offset reads at `Rs1 + imm` and
  writes nothing, and post and pre both leave the pointer moved when the access faults.
  `call.asm` covers the success half of that from the outside; the traps
  need the harness. `NextStep` is private, so these belong in `#[cfg(test)] mod tests`
  inside `cpu.rs`.

### Decided: one link register, a stack by convention, two bits for pre/post and writeback

The ISA has been through three control-flow layouts, and this one is deliberately the
smallest. The link is `LR`, one slot, written by `jlw` and `jlr` with `PC + 4` and cleared
by `rtl`; nothing writes `ACC` to carry a return address, so the accumulator is free for an
argument or a result across every call. There is no stack instruction and no `SP` register:
`r31` is seeded with the top of RAM and the memory instructions move it, which means the
stack is a program's data structure rather than machine state the ISA has to check. Depth
is the programmer's bookkeeping; only emptiness is detectable, and only `rtl` detects it.

Two things were retired for that reason, not for want of opcodes. `JTA`/`JRA` wrote the
return address into `ACC`, which forbade the two things a call most wants — a value in and
a value out — and had no way to notice a clobbered link. `CAL`/`RET` and `LSP` made the
stack machine state, which bought a nesting check (`ReturnToEmptyStack`) at the price of a
special-purpose instruction the ISA could never make safe against the other end of RAM.
`wlr [r31, #-8]!` plus `rlr [r31], #8` is a frame in two instructions with none of that:
the same `LR` slot, and a general-purpose pointer.

**Why flag bits rather than a block of pre-index opcodes.** Opcodes were never the
constraint (197 are free), so the choice came down to where the state lives.
`{Rs1, pre, writeback, imm17}` keeps one `decode_ri` and one `indexed_addr` for all 13
memory-touching instructions, and every future memory op inherits the addressing modes for
free. The cost is two bits of immediate reach and two flag bits in `decode_ri`; the
alternative would cost 13 opcodes and a duplicated `match` arm per instruction. AArch64
resolves the same question the other way round because its 32-bit word is fully allocated —
the writeback forms there share a 9-bit signed immediate (LDUR / pre / post / unprivileged in
bits 11..10) while the plain offset form gets a 12-bit scaled one, and it pays for that by
using a whole instruction family per addressing shape. ArtISA has neither the pressure nor
the opcode shortage, so it takes the cheaper decode path and keeps one field layout instead
of two.

What that decision means for later, and what it already cost: the field reached its limit
at one flag bit, so the third mode (a non-writeback offset) came out of the immediate —
18 bits down to 17, ±65,536 instead of ±131,072 — which is the trade the field was built to
take rather than a surprise. The remaining option, a new opcode block for offset forms,
would have bought back the bit and the reach at the price of a second instruction family;
that door is still open and nothing is encoded against it.

### Decided: a second register field for the two-result ops

`mul`, `muls`, `div` and `divs` used to write their second result back over their operand,
so the instruction destroyed the value it had just read. `Rs1` is now read and left alone,
and the second result goes to an explicit `Rs2` in bits 18..14, with 14 bits unused. That
is the whole cost: no opcode was spent, `0x69`–`0xDF` stays free, and the other ten
R-type mnemonics keep their single register and their 19 unused bits.

The alternative on the earlier list was new opcodes — `MOD` and `MULH` beside a
non-destructive `MUL`/`DIV` — and it is worse on two counts. It doubles the mnemonics to
remember, and it spends opcodes to encode something the destination register has to say
anyway: a separate `MOD` still has to name where its result goes, so the 5 bits come from
an unused field either way.

The destructive form survives as `Rs1 == Rs2`, which is legal rather than an error. `Rs1`
is read into a local before `Rs2` is stored, so pointing both at one register leaves the
high half or the remainder there — exactly what the old encoding did. The assembler
spells it both ways, `mul r5, r6` and `mul r5`, and the second is that same word with
`Rs2 = Rs1`, so old sources still assemble. Old images do not: a `mul r5` word emitted by
the previous ruleset carries `Rs2 = r0`, and the machine now writes `r0`, so anything
already built has to be reassembled rather than trusted.

`divi` is the leftover asymmetry. It carries an immediate and so has no spare register
field for a remainder, and discards one — the only place a result is still lost
silently.

### Decided: `f64` in the existing registers, no FP state

Floating point reuses the 64-bit slots rather than adding a register file: an `f64` is a
bit pattern in `ACC` or `r0`–`r31`, and only the opcode decides that the bits are a float.
The block spends `0x5E`–`0x68` and reuses the two encodings that already existed — one
register for conversions and arithmetic, two for the compares — so it adds no status
word, no rounding-mode control and no traps.

Three smaller decisions follow from "a float is just bits":

- Conversions source from a register and write `ACC`, so no instruction needs `ACC` as
  both source and destination, and float → integer truncates toward zero.
- Float → integer saturates (NaN → 0) instead of trapping, matching the integer block's
  "divide by zero yields 0" stance: a run does not stop because one operand was odd.
- Every arithmetic NaN is canonicalised to `0x7FF8_0000_0000_0000`, so the `ACC` bits a
  NaN produces are reproducible across hosts instead of carrying a host-chosen payload.

What the block does not have is as deliberate as what it does: no `f32`, no float
immediates, no `fne`/`fge` (a compare plus `not`, with the NaN caveat), and no unordered
comparison result.

### ISA decisions still open

- [ ] `divs` relies on `wrapping_div` for `i64::MIN / -1` (yields `MIN`, remainder 0) while
      division by zero yields 0. Both are accidental consequences of the host language,
      not spec — write them down or replace them with traps.
- [ ] Overflow policy for `add`/`mul`: wrapping is what the code does, but with no flags
      register "traps/flags if overflow" is unexpressible.
- [ ] The shift-count check is `Trap::IllegalOperand` like every register check. It used to
      report a PC to disambiguate and now cannot — fold that into the fault-context item
      below rather than re-adding a field to one variant only.
- [ ] `run(max_cycle)` re-arms `it` on every call, so two calls get two full budgets, and it
      reports nothing about consumption: neither cycles used nor the remaining `it` leaves
      the struct, so a test cannot assert a cycle count. The off-by-one is gone — exactly
      `max_cycle` instructions execute and the next attempt traps — but the counter is still
      private and reset per call.
- [ ] Write down the block reservations and what the free ranges are held for
      (`ANDI`/`ORI`/`XORI` near `0x06`; `0x26`–`0x2F` above the jump block; `0x3B`–`0x3F`
      above memory; `0x42`–`0x4F` above the register jumps; `0x69`–`0xDF` above the float
      block; `0xE4`–`0xEF` above the link register ops; `0xF4`–`0xFD` inside the
      zero-operand block), so future additions have a rule. `0x00` is not free in that
      sense: it is held unassigned on purpose, so a zero word traps instead of executing
      as a `nop`. That is why `nop` went to `0xFE`.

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
