# ArtISA & ArtVM

A toy ISA and its virtual machine, written in Rust as a hands-on study of instruction
encoding, machine state, and the execution loop. Learning project, not a product.

This is **ArtISA v2**, which is what `main` runs: two banks of 32 registers (`r0`–`r31` for
integers, `f0`–`f31` for `f64`), an explicit destination on every instruction, no accumulator. v0, the accumulator machine, is
tagged **`v0-frozen`** and takes critical fixes only; the design record for the fork and
the list of what is left is [`FUTURE.md`](FUTURE.md).

The ISA specification lives in the module docs at the top of `src/instruction.rs`, the
assembler's opcode table in `asm/artisa.ruleset.asm`, and the ISA developer guide — encoding,
semantics, memory model, control flow, assembler usage — in [`asm/README.md`](asm/README.md).
Working and teaching conventions live in `AGENTS.md`.

If you are writing ArtISA programs and running them on the `artvm` binary, start with
[`MANUAL.md`](MANUAL.md) — command line, ISA reference, memory map, devices, assembler and
debugging from the user's side.

## Status

**It runs real programs end to end, memory included.** Five examples assemble and run
against the v2 ISA, and those five are the whole set: the other programs written for this
machine now live in their own project. `stdout.asm` is the smallest `StdoutDevice` program;
`call.asm` checks the call machinery against itself — a leaf call, a call through a
register, a frame in `r31` with a two-deep nesting — and prints one letter per passing
check; `validation.asm` is the instruction-set smoke test, one numbered test per instruction
class, reporting through `r30` in the state dump; `floats.asm` is the f-bank in one screen
of output — arithmetic, conversions, a negative value, and the bit view that shows why
`0.1 + 0.2` is not `0.3`; and `fileprint.asm` streams a file to stdout through the
`FileMapDevice` and `StdoutDevice` windows, stopping at the first byte that is not basic
ASCII.

- `CpuState` (`src/cpu/mod.rs`) holds `r0`–`r31` (all `u64`, `r31` seeded with the top of
  RAM), `f0`–`f31`, the direct-mapped decoded-instruction cache, `PC`, `LR`, and the
  `cycles` counter for the run. `PC` holds the address of the instruction being executed,
  never the next one. Two interchangeable engines run over that state: the default
  tail-call threaded engine (`src/cpu/tail.rs`) maps each opcode to a
  `fn(&mut CpuState, PackedInstruction)` handler whose epilogue commits `PC`/`cycles` and
  tail-calls the next handler; the legacy switch loop (`src/cpu/dispatch.rs`, selectable
  with `--dispatch`) has `step` return `Result<NextStep, Trap>` and `run` commit
  `NextStep::Continue`/`Jump(addr)`/`Halt`. Both engines share the 64 effect-only
  instruction bodies in `src/cpu/op.rs` and retire the same instructions, traps and dumps.
  There is no stack pointer and no accumulator: a stack is a convention a program keeps in
  a register. Calls are `jlw` (immediate target) and `jlr` (register target), both of
  which write `PC + 4` into `LR`; `rtl` returns through `LR` and clears it. Nesting is
  `wlr`/`rlr`, which move `LR` through memory with a pre/post-index flag.
- `decode` covers all 74 assigned opcodes and both engines implement all of them. An
  unassigned opcode is a `Trap::IllegalInstruction` with no payload yet — no panic.
  There is no `encode`: going from instructions back to bytes is the assembler's job.
- `Memory` is a region-tagged 64-bit address space: 64 MiB read-only ROM at region `0x00`
  (the image is loaded at offset 0), RAM at `0x01` (256 MiB in `main`), MMIO at `0x02`
  (the `StdoutDevice` in slot 0, a `FileMapDevice` per `-f` after it), and a random source
  at `0xFF` (two 64-bit ports: offset 0 draws host entropy on every read, offset 8 the
  machine's own seeded PRNG, and a store traps `BusFault`). ROM rejects stores with
  `BusFault`; only the two lowest tags execute —
  `CpuState::fetch_word` refuses a `PC` at or above `0x0200_0000_0000_0000` with
  `Trap::NoExecuteAddress` *before* it reads, so nothing is fetched, no device is called and
  no entropy is drawn, and MMIO and `0xFF` are data-only. Otherwise a fetch takes the same
  path as a load, and that path also checks alignment: an access must sit on a multiple of
  its own width, and the check runs before the region is dispatched — for a fetch, after
  the executability gate. MMIO adds one more gate ahead of dispatch: an offset at or past
  the device's `size()` is `OutOfBoundAccess`, so a device is only ever handed addresses it
  claims.
- `assemble` embeds `asm/artisa.ruleset.asm` by `include_str!` and runs customasm
  in-process, so `artvm` is the whole toolchain: one binary, no `PATH` lookup and no
  version skew between the assembler on the machine and the decoder in `instruction.rs`.
  The embedded copy wins over one on disk, which is the guarantee and the catch — editing
  the ruleset has no effect until the binary is rebuilt.
- `image` packs and unpacks `.artim`: magic `ARTISAIM`, a 2-byte format version (currently
  3), a 4-byte image length and a SHA3-256 of the image, all big-endian, then the flat ROM
  image. The loader validates all four before returning a byte.
- `main` is two subcommands. `artvm run IMAGE [-f PATH[:rw]] [-c N] [--seed N] [--dispatch]`
  loads a packed image, attaches devices, runs under the budget, then prints the final
  state. `artvm asm SOURCE [-o PATH] [--run]` assembles and either writes the image or runs
  it immediately, with the same `-c`/`-f`/`--seed`/`--dispatch` when `--run` is given.
  The tail-call engine is the default; `--dispatch` selects the legacy switch loop on
  either path. A
  completed run prints the dump and exits 0; a trap prints the dump, then the `VmError`'s
  `Display` on stderr behind a `VM Error -> ` prefix, and exits 1; a usage error exits 2,
  reported by `clap` before the VM is constructed. See **Command line** below.

### Current output

`cargo run -- asm asm/examples/call.asm -o /tmp/call.artim` then
`cargo run -- run /tmp/call.artim`:

```
Starting ArtVM on /tmp/call.artim (340 byte image)...
123456789AB


----- Final CPU State -----
CPU State | PC: 0x00000084 (132) | LR: 0x0000000000000000 | Cycles: 81
 R0 : 0x0200000000000000 | R1 : 0x0000000000000000 | R2 : 0x00000000000000ac | R3 : 0x0000000000000000
 R4 : 0x0000000000000000 | R5 : 0x0000000000000000 | R6 : 0x0000000000000000 | R7 : 0x0000000000000018
 R8 : 0x0000000000000000 | R9 : 0x000000000000000a | R10: 0x0000000000000000 | R11: 0x0000000000000000
 R12: 0x0000000000000000 | R13: 0x0000000000000000 | R14: 0x0000000000000000 | R15: 0x0000000000000048
 R16: 0x0000000000000000 | R17: 0x0000000000000064 | R18: 0x0000000000000000 | R19: 0x0000000000000000
 R20: 0x0100000010000000 | R21: 0x010000000ffffff8 | R22: 0x0000000000000000 | R23: 0x0000000000000000
 R24: 0x0000000000000000 | R25: 0x0000000000000000 | R26: 0x0000000000000000 | R27: 0x0000000000000000
 R28: 0x0000000000000000 | R29: 0x0000000000000000 | R30: 0x0000000000000000 | R31: 0x0100000010000000
```

The dump also prints the float bank, `F0`–`F31`; it is all zero here and trimmed from the
excerpt.

`PC` is one word past the `hlt` because `hlt` retires, adds 4 to `PC` and stops in both
engines. `LR` is 0 because `rtl` spent the last link and cleared it. The
frame arithmetic is visible in the registers: `r20` is the empty-stack mark exactly as
`CpuState::new` seeded `r31` (`top_of_ram`), `r21` is the frame slot one 8-byte word below it,
and `r31` is back on the mark after the epilogue's `rlr [r31], #8`. `r9` is the last check
letter the program printed. The dump is hex, so negative values wear their two's
complement. The comment block at the top of `asm/examples/call.asm` labels every register.

### Performance

`perf stat` on one machine (AMD Ryzen 7 5800X3D, LXC container, pinned to one core),
per dispatched instruction, start-up removed. Cycles are the noisy column and move with
core frequency and container noise; the instruction count is the stable one.

| Engine | host insn / dispatch | host cycles / dispatch |
|---|---|---|
| V8 Ignition (`node --jitless`), Smi loop | 18.4 | 5.3 |
| **ArtVM v3 tail-call** (default), 2-instruction spinner | 26.5 | ~7.4–8.4 |
| **ArtVM v3 tail-call** (default), `benchmark` workload | 29.5 | ~9.2 |
| CPython 3.15.2, `i += 1` | 34.8 | 10.8 |
| **ArtVM v3 dispatch** (`--dispatch`), 2-instruction spinner | 34.5 | ~8.9 |
| **ArtVM v3 dispatch** (`--dispatch`), `benchmark` workload | 37.5 | ~10.0 |

The `benchmark` workload is the deterministic C benchmark in the companion
`artisa-c` project (`examples/benchmark.c`): fixed data and loop counts, no
devices, and 5,408,058,589 guest instructions on every run.

It ranks interpreters, not applications: an ArtISA instruction is a raw register
op, a CPython or V8 bytecode carries type dispatch and reference counting. The tail-call
engine threads the dispatch into the end of each handler the way Ignition does — every
one of its 75 handlers ends in an indirect `jmp` — and its instruction count now sits
below CPython 3.15.2's and above Ignition's. Ignition is still ahead per dispatch because
it reads the bytecode stream directly, while ArtVM pays for a separate decoded-instruction
cache probe, a cycle-budget check and `PC`/`cycles` bookkeeping on every instruction.
Per unit of work the ordering reverses.

## Layout

```
src/instruction.rs    ISA spec (module docs), Instruction enum, decode, opcode()
src/opcode.rs         The opcode table: one lower-case const per mnemonic, the only
                      place an opcode number is written in Rust
src/cpu/mod.rs        CpuState, decoded-instruction cache and probe, budget, dump (Display)
src/cpu/op.rs         NextStep, shared body for every effect opcode, indexed_addr, writeback
src/cpu/dispatch.rs   Legacy switch-loop engine (--dispatch): NextStep, step, run
src/cpu/tail.rs       Default tail-call threaded engine: handler table, dispatch, run
src/register.rs       RegId, GPRegister and FPRegister: the two 32-register banks, indexed
                      with no bounds check
src/memory.rs         Region-tagged address space, ROM/RAM/MMIO/random, alignment, bounds
src/image.rs          The `.artim` container: pack, unpack, header validation
src/assemble.rs       customasm as a library, ruleset embedded, diagnostics rendered
src/error.rs          Trap and VmError
src/device/           MmioDevice trait, StdoutDevice, FileMapDevice
src/main.rs           CLI (clap derive), load, run, print state
asm/artisa.ruleset.asm customasm rules — the assembler's copy of the opcode table
asm/examples/         stdout.asm (the smallest StdoutDevice program: a string to MMIO),
                      call.asm (jlw/jlr/rtl, a stack in r31, pre/post memory ops — self-checking),
                      validation.asm (instruction-set smoke test, one numbered test per class),
                      floats.asm (the f-bank end to end, ending in fmbfr bit output),
                      fileprint.asm (FileMapDevice + StdoutDevice: a file streamed to stdout)
```

## Build

```sh
cargo build
cargo run -- asm asm/examples/call.asm --run        # assembles and runs, writes nothing
cargo run -- asm asm/examples/stdout.asm --run      # smallest StdoutDevice program
cargo run -- asm asm/examples/validation.asm --run  # smoke test: r30 = 0x7FFF in the dump means pass
cargo run -- asm asm/examples/call.asm -o /tmp/c.artim && cargo run -- run /tmp/c.artim -c 40
cargo test
```

Nothing is defaulted and nothing is anchored to `CARGO_MANIFEST_DIR`: the source or image
path is a required positional, so every run names its file and relative paths resolve
against the working directory. `.artim` and `.bin` are gitignored — assemble before the
first run, or `artvm` exits 1 with the command you need. `artvm asm` needs no ruleset on
disk, because the ruleset is in the binary.

Every example's header states what a run should produce: the bytes on stdout
(`stdout.asm`, `fileprint.asm`), a marker in the state dump (`validation.asm`, whose `r30`
reads `0x7FFF` only if all thirteen tests passed), or a line of check letters (`call.asm`,
which checks itself and prints `123456789AB`). Diffing whichever of those a run prints is
the only test the project has for the examples; `cargo test` covers the image container, the
CLI's argument parsing and the examples' assembly, and runs `validation.asm` end to end
through `asm --run`.

## Command line

Two subcommands, `run` and `asm`:

```
Usage: artvm <COMMAND>

Commands:
  run   Run an assembled image on the virtual machine
  asm   Assemble ArtISA source into a packed `.artim` image, or run it directly
  help  Print this message or the help of the given subcommand(s)
```

**`artvm run IMAGE [-f PATH[:rw]] [-c N] [--seed N]`**

- **`<IMAGE>` is required and has no default.** It is a `PathBuf`, so a non-UTF8 filename is
  legal, and `--` still ends option parsing if the file itself begins with a `-`.
- **`-c/--max-cycles` feeds the engine's `run`**, which re-arms the counter on every call: this is a
  per-run budget, not a lifetime one. `-c 0` is legal and useful — it executes nothing and
  dumps the state an image loads into, without a second code path for "load only". The type
  is `u64`; the default is 1 Gi instructions, sized so that a run ends at `hlt` rather than
  on the budget, where you would be looking at a truncated dump.
- **`-f PATH[:rw]` attaches a host file** as the next MMIO slot. Slot 0 is always the
  `StdoutDevice`, so the first `-f` is slot 1. A bare path is opened read-only and must
  exist; `:rw` opens it read-write, creates it when missing and never truncates it. The
  suffix is the whole permission model, and a typo therefore fails safe.
- **`--seed N` pins the PRNG** behind region `0xFF` offset 8. Without it the seed comes
  from the host, so a program that reads that port differs on every run; with it, two runs
  agree exactly. Offset 0 of the same region is the host's entropy pool and ignores the
  flag, so offset 8 is the only reproducible port.
- **Exit codes**: 0 completed, 1 trap or unreadable image, 2 usage error.

**`artvm asm SOURCE [-o PATH] [--emit|--run] [-c N] [-f PATH[:rw]] [--seed N]`** — the
default writes a `.artim` next to the source; `--run` assembles and runs without writing
anything; `-o` names the output. `--run` takes the same `-c`, `-f` and `--seed` as
`artvm run`, so a program that needs a file, a device or a pinned random stream runs
straight from source; `-f` or `--seed` without `--run` is refused, because an emitted image
attaches nothing and seeds nothing. The instruction set is built in, so there is no
`--ruleset` flag and no include path to get wrong for the ISA file itself.

## ISA at a glance

32-bit instructions, 8-bit opcode. 32 general registers `r0`–`r31`, all `u64`, all ordinary,
all named explicitly — there is no accumulator. Memory is byte-addressable and
little-endian; addresses are 64-bit and region-tagged (bits 63..56 select ROM, RAM, MMIO or
the random port).

| Block           | Opcodes                 | Format                                                        |
| --------------- | ----------------------- | ------------------------------------------------------------- |
| Immediate ALU   | `0x01`–`0x0B`           | 8-bit opcode, 5-bit `rd`, 19-bit sign-extended immediate      |
| Extend          | `0x0C`–`0x0D`           | 8-bit opcode, 5-bit `rd`, 19 bits unused (`sxtw`/`uxtw`)      |
| Conditional jumps | `0x20`–`0x23`         | 8-bit opcode, 5-bit `rs`, 19-bit signed **word** offset       |
| Unconditional jumps | `0x24`–`0x25`       | 8-bit opcode, 24-bit signed **word** offset (`jlw` links)     |
| Memory          | `0x30`–`0x3A`           | 8-bit opcode, `rd`/`src`, `rs`, **1-bit pre, 1-bit writeback**, 12-bit signed byte count |
| Register jumps  | `0x40`–`0x41`           | 8-bit opcode, 5-bit `rs` (`jlr` links)                        |
| Register ALU    | `0x51`–`0x59`           | 8-bit opcode, 5-bit `rd`, 5-bit `rs` (`mov` took `0x51`)      |
| Multiply/divide | `0x5A`–`0x5D`           | 8-bit opcode, `rd`, `rs1`, `rs2` — two results                |
| Floating point  | `0x5E`–`0x68`           | one source register, or two for `feq`/`flt`/`fle`             |
| Compare         | `0x69`–`0x6B`           | 8-bit opcode, `rd`, `rs1`, `rs2` — result is −1, 0 or +1        |
| Link register   | `0xE0`–`0xE3`           | `llr`/`slr` take a register; `rlr`/`wlr` take the memory operand at 17-bit reach |
| Single register | `0xF0`–`0xF2`           | 8-bit opcode, 5-bit `rd`; `lpc` also takes an `imm19`          |
| Zero-operand    | `0xF3`, `0xFE`, `0xFF`  | 8-bit opcode, 24 bits unused                                  |

The ALU is **two-address**: `add rd, rs` is `rd += rs`, so the destination is also the left
operand and a copy is needed when it is not one of the sources. Three-register forms come in
two kinds: `mul`/`muls`/`div`/`divs` write two results, and `feq`/`flt`/`fle` together with
`cmp`/`cmps`/`fcmp` read two sources and write one. `rd` is bits 23..19, `rs` bits 18..14,
`rs2` bits 13..9. A store's first register field is `src`, not a destination.

74 assigned, 182 free. `0x00` is deliberately unassigned and traps — a zero word is a bug,
not a no-op, which is why `nop` sits at `0xFE` next to `hlt` rather than at 0. `0x50` is
free (it was `lda`; `mov` took `0x51`), the remaining gaps are `0x0E`–`0x1F`, `0x26`–`0x2F`,
`0x3D`–`0x3F`, `0x42`–`0x4F`, `0x6F`–`0xDF` and `0xF4`–`0xFD`; the last range belonged to
the retired control-flow layout, so a stale image that reaches one traps instead of
executing as something else, and a stale source fails to assemble.

Semantics that are decided now, and easy to get wrong:

- **Signedness is per instruction, not per register.** The registers hold bits;
  `jgz`/`jlz`/`shrs`/`shrsi`/`sxtw`/`muls`/`divs`/`divi`/`cmps` reinterpret them as `i64`,
  everything else is unsigned or wrapping. This is why `zero r1; subi r1, #1` leaves all
  ones, which `jgz` reads as negative. It is also why ordering has three mnemonics rather
  than one: `cmp`, `cmps` and `fcmp` differ only in how they read the same bits.
- **Immediates are sign-extended, at three widths.** The ALU forms carry 19 bits (−262,144 …
  262,143), the memory operand 12 (−2,048 … 2,047), and `rlr`/`wlr` 17 (−65,536 … 65,535).
  Sign extension decides what a mask in `andi`/`ori`/`xori` means: `#0xFF` is +255, while a
  literal in `0x40000`–`0x7FFFF` has bit 18 set and arrives negative, so `#0x7FFFF` is AND
  with all ones rather than a 524,287 mask. Anything wider has to be built from shifts and
  the register forms.
- **Ordering has its own instruction; equality does not need one.** `cmp`/`cmps`/`fcmp`
  write −1/0/+1 into a third register, so `jlz`/`jez`/`jgz` each test one outcome, and −1 is
  a mask for a branchless select. `sub` plus `jez` is still exact for equality under
  wrapping — which is why the four ported examples never missed a compare, while `sub` plus
  `jlz` answered wrongly at the sign boundary.
- **Relative jumps count words, relative to the jump itself** — its own address, not the
  following instruction. `PC` still holds that address while the jump executes, and
  `artisa.ruleset.asm` computes the same base from `$`, so no bias appears on either side.
  Conditional jumps reach ±1 MiB; `jmp`/`jlw` ±32 MiB.
- **The memory operand moves its own pointer.** `rmd r1, [r5], #8` is "read at `r5`, then
  `r5 += 8`"; `wmd r1, [r31, #-8]!` is "`r31 -= 8`, then write at `r31`". The `!` is the
  assembler's marker for the move-before-access form, borrowed from ARM64, and it sets both
  mode bits. Two bits are encoded — `pre` at 13 and writeback at 12 — because the decoder
  keeps a third code for offset addressing, where the address is `rs + imm` and `rs` is left
  alone. It is spelled `[rN, #imm]`, so the marker alone decides whether the adjustment is
  written back. In post and pre the adjustment happens before the access is attempted, so a
  faulting access leaves the pointer already moved; offset never writes the register at all.
- **`LR` is the only link, and only `rtl` checks it.** `jlw` and `jlr` write `PC + 4` into
  `LR` before branching; `rtl` jumps there and clears it, trapping `JumpLinkEmpty` when
  `LR == 0`. 0 is a sound sentinel because a fetched `PC` is a ROM or RAM address, so no
  real link can be 0. Nothing else validates anything: `jtr` and `jlr` accept any target,
  and a clobbered `LR` is a wrong jump on the next return, not a fault.
- **Nesting is the programmer's stack.** There is no stack instruction and no `SP`
  register: `r31` starts at the top of RAM and a frame is `wlr [r31, #-8]!` on entry and
  `rlr [r31], #8` before the return. Neither writes a general register, so arguments ride
  through the call untouched — there is no accumulator to preserve and no argument register
  to save. `slr`/`llr` save the link through a register instead, which is enough for shallow
  nesting and costs no memory traffic. Depth is never checked.
- **Arithmetic wraps.** `add`/`sub`/`mul` and their immediate forms use wrapping ops; there
  is no flags register and no overflow trap.
- **Division by zero yields 0**, AArch64 style, rather than trapping. `div`/`divs` write the
  remainder to `rs2`, `mul`/`muls` the high half of the 128-bit product there, and `divi`
  throws the remainder away. `rs1` is the factor or divisor and is not written — that second
  register field exists so the operand survives.
- **Floats live in their own bank, `f0`–`f31`, and a value is still an `f64` bit pattern.** `fcld`/
  `fclsd` convert a GP register in, `fcdl`/`fcdls` convert one out (truncating toward zero,
  saturating on overflow and NaN → 0, so no conversion traps), `fmbrf`/`fmbfr` move the 64
  bits without converting, and `fadd`/`fsub`/`fmul`/`fdiv` are two-address in `fd`. `feq`/
  `flt`/`fle` read two f registers and write 1/0 to a GP register, because the conditional
  jumps only test GP registers. Arithmetic rounds to nearest, ties to even; `fdiv` by zero
  gives ±∞ (NaN for `0/0`) where integer division gives 0; every arithmetic NaN is
  canonicalised to `0x7FF8_0000_0000_0000`; and IEEE comparisons make any NaN false against
  everything, itself included. There is no float immediate, no rounding-mode control, no FP
  status and no FP trap — an unrepresentable result is a number.
- **`shr` is logical, `shrs` is arithmetic, `shl` is logical**, and the `i` forms take the
  count from the instruction word. A shift count above 63 is `Trap::IllegalOperand`, from a
  register or an immediate; counts are `u64`, so negative is unrepresentable.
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
  and then traps on the next `step`, before anything is decoded.
- **`lpc` reads the PC and nothing else does.** It adds its own signed `imm19` to the
  address of the `lpc` instruction itself — the same base the relative jumps and the
  assembler use — so `lpc rd` (offset 0) is that word and `lpc rd, #(label - $)` is another
  address, obtained without being handed a label. The result is data: nothing is
  dereferenced or checked. `slr` and `llr` are the other two
  machine-register accesses: they move `LR` to and from a general register, and `rlr`/`wlr`
  do the same through memory. Nothing else in the ISA can write `LR`.
- **Only ROM and RAM are executable, and the region tag decides.** The instruction word is
  read through the same region-tagged path as a load, so the PC may point into region `0x01`
  and self-modifying code works — a store into RAM invalidates the instruction cache for the
  bytes it covers, which is what makes a rewritten word re-decode. Everything else is
  data-only: `CpuState::fetch_word` rejects a `PC` at or above `0x0200_0000_0000_0000` with
  `Trap::NoExecuteAddress` before the word is read.
- **Region `0xFF` is a source, not storage.** It answers two 64-bit ports, offset 0 and
  offset 8, at any width, and every read draws. Offset 0 is the host's OS entropy source
  and has no seed; offset 8 is the machine's own SplitMix64, seeded at boot, which
  `--seed N` pins. Reads do not address: two `rmd`s at the same port do not agree, and a
  `rmb` there is unrelated to the `rmd` before it. Without `--seed` nothing that reads
  `0xFF` is reproducible; through offset 8 with a pinned seed, it is.
- **A step advances, branches, or stops, never more than one.** In the dispatch loop
  `NextStep::Continue` adds 4 to `PC`, `NextStep::Jump(addr)` assigns it,
  `NextStep::Halt` adds 4 and ends the run; in the tail engine `finish` makes the same
  three commits before retiring the instruction and tail-calling the next handler. No
  engine compensates by `-4` anywhere. A branch is not a state-free step, though:
  `jlw`/`jlr` write `LR` before returning their branch, `rtl` clears it, and every memory
  instruction writes its address register. A taken jump is `Ok`, not a `Trap`, with the
  `rtl`/`JumpLinkEmpty` exception.
- **The budget is the retired-instruction count.** `run(max_cycle)` re-arms `cycles = 0`,
  refuses to begin another instruction once it reaches `max_cycle`
  (`Trap::MaxAllowedCycleExceeded`), and counts one tick per instruction that ran, branches
  and `hlt` included — so an infinite loop is caught rather than escaped. No instruction can
  read or write the counter, and each `run` call re-arms it. A trapping instruction is
  fetched but never counted, because the increment sits in the success arm, and the same
  count is printed as `Cycles` in the dump.

## Open work

Design-level work — A1 through A5, the ABI, parity prerequisites, the backend stages — is
listed and ranked in [`FUTURE.md`](FUTURE.md) §10. This section is the VM-side list.

- [ ] **Cycle reporting is print-only.** The dump reports retired instructions, so a human
  or a golden-output diff can read the count, but `run` still returns `()` and `CpuState::cycles`
  is private: a harness cannot assert an instruction count without parsing stdout. Return
  the spent count (or the remaining budget) from `run` for the v0-vs-v2 comparison.
- [ ] **Tests for step.** `cargo test` runs 31 unit cases plus three CLI integration cases
  (`tests/cli.rs`, `validation.asm` through `asm --run` on both engines); most of the unit cases are
  image-container, CLI-parsing or example-assembly checks, and two cover `run`'s cycle
  count. Decoding is now pinned: one test walks all 256 opcodes and checks each decodable one
  encodes under the number it decoded from, and another compares the opcode table with the
  ruleset mnemonic by mnemonic. What still has no direct test is `step`:
  a taken jump landing on its label, a not-taken one on `PC + 4`, `hlt` leaving `PC` one word
  past itself, `jlw`/`jlr` leaving `LR = PC + 4`, `rtl` clearing it and trapping
  `JumpLinkEmpty` on a second return, and `indexed_addr` in all three modes including the
  move-on-fault rule. `NextStep` is private, so those belong in a `#[cfg(test)] mod tests`
  inside `src/cpu/dispatch.rs` (and the matching handler cases in `src/cpu/tail.rs`);
  decode cases can live beside `Instruction::decode`. The crate is
  binary-only, so a test outside `src/` can only drive the CLI — decode and step cases need
  `#[cfg(test)]` modules in the relevant source file, or a `lib.rs` to reach them from
  `tests/`.
- [ ] **The example artifacts are gitignored.** `committed_examples_assemble_to_their_artim`
  reads the `.artim` next to each source, and those are ignored build output — so the test
  passes only after `artvm asm` has run, and a fresh clone fails it. Either track the five
  images or have the test pack-and-compare in memory.
- [ ] **Validate jump targets at transfer time rather than on the next `step`.** `jtr`, `jlr`
  and `jlw` all accept any address; a misaligned or non-executable one is reported by the
  fetch that follows, one instruction later, with `LR` already written.
  `jump_relative_if` already returns a `Result` and already holds the final byte address, so
  both checks fit there. Pick one behaviour and state why, because it also decides what the
  state dump shows at the fault.
- [ ] **Nothing checks alignment at assembly time.** `#align` in the examples is discipline,
  not enforcement, and the mask arithmetic assumes `Memory::read`/`write` are instantiated
  only at widths 1, 2, 4 and 8: the const generic accepts 3 as happily as 4, where the mask
  stops meaning anything. Either constrain the width or check data placement in the
  assembler.
- [ ] **Faults carry no context.** `Trap` variants have no `pc` and no offending `word`, so
  `VM Error -> Unrecoverable execution error: IllegalInstruction` names the kind of failure
  but not where it happened. Until then the state dump printed alongside the message is the
  only location information.
- [ ] **The budget is per-run and unreported.** Two `run` calls get two full budgets and
  neither reports consumption.

## License

AGPL-3.0-only for the VM; `src/instruction.rs` (the ISA itself) is MPL-2.0. See
`LICENSE` and `LICENSES/`.
