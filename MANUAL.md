# ArtISA & ArtVM — User Manual

> **Stale: the v2 port is in progress.** This document describes ArtISA **v0**, which is what
> `main` still runs. The v2 port is removing the implicit accumulator — every instruction gains
> an explicit destination, `lda` and `sta` collapse into one `mov rd, rs`, and the immediate
> widths shrink to pay for it. [`FUTURE.md`](FUTURE.md) is the design record and the truth for
> v2; on this branch `src/instruction.rs` is the truth for encoding. The prose below is updated
> only after the port reaches parity, so treat every encoding table, opcode map and code sample
> here as v0 until this notice is gone.

For people who **write ArtISA programs** and run them on the `artvm` binary. It covers the
toolchain you drive, the machine you program, the memory map, the two MMIO devices, the
assembler's rules, and how to read a failure. It does not explain how the VM is built: that
is `README.md` (project internals) and `asm/README.md` (instruction encoding).

Verified against `artvm 0.5.0` on 10-12-2026. Where this manual and the sources disagree,
the sources win:

| File                     | Settles                                                        |
| ------------------------ | -------------------------------------------------------------- |
| `src/instruction.rs`     | the ISA: opcodes, fields, what decodes to what                 |
| `src/cpu.rs`             | what each instruction *does* through `step`                    |
| `src/memory.rs`          | regions, alignment, device dispatch                            |
| `asm/artisa.ruleset.asm` | the assembler's copy of the same table: mnemonics and syntax   |

---

## 1. What you get

One binary does the whole job:

| Piece              | Where it lives                                              |
| ------------------ | ----------------------------------------------------------- |
| Assembler          | `customasm` linked as a library                             |
| Instruction set    | `include_str!` of `asm/artisa.ruleset.asm`, compiled in     |
| Image packer       | `.artim` container with a SHA3-256 digest                    |
| VM                 | decode, execute, 64 MiB ROM + 256 MiB RAM                    |
| Devices            | `StdoutDevice` (slot 0), `FileMapDevice` (`-f`, slots 1+)    |

Nothing has to be installed beside it, and no ruleset file has to exist on disk. The
embedded copy of the ISA **always wins** over any `artisa.ruleset.asm` on the filesystem, so
a program cannot assemble against a ruleset that disagrees with the VM it is about to run
on. (That filename is therefore reserved — see §9.1.)

### Build it

```sh
cargo build --release          # target/release/artvm
./target/release/artvm --version
artvm 0.5.0
```

`.cargo/config.toml` carries static musl linker settings for `x86_64`/`aarch64`, so a
release build for those targets is a self-contained executable with no libc to match. A
debug build (`cargo build`) is fine too and is what the examples assume below.

---

## 2. Quick start

Save this as `hello.asm`:

```asm
#include "artisa.ruleset.asm"

start:
    ldi #56          ; shift count
    sta r1
    ldi #2           ; MMIO region tag, bits 63..56
    shl r1           ; ACC = 2 << 56 = 0x0200_0000_0000_0000
    sta r0           ; r0 = stdout character register

    ldi #msg         ; ACC = byte address of the string
    sta r2

loop:
    rmb [r2], #1     ; ACC = *r2, then r2 += 1
    jez done         ; ACC == 0: the NUL terminator
    wmb [r0]         ; print ACC's low byte
    jmp loop

done:
    hlt

msg:
    #d "Hello, ArtISA!"
    #d8 10, 0
```

Assemble and run in one step:

```sh
artvm asm hello.asm --run
```

```
Starting ArtVM on hello.asm (assembled, 64 bytes)...
Hello, ArtISA!


----- Final CPU State -----
CPU State | PC: 0x00000030 (48) | LR: 0x0000000000000000 | ACC: 0x0000000000000000 | Halted: true
 R0 : 0x0200000000000000 | R1 : 0x0000000000000038 | R2 : 0x0000000000000040 | R3 : 0x0000000000000000
 ...
 R31: 0x0100000010000000
```

Three things in that transcript are worth noticing immediately:

- **`#include "artisa.ruleset.asm"` is mandatory.** Without it every mnemonic is unknown and
  the assembler prints `no match found for instruction` for each line, plus a note saying
  which include is missing. No file by that name needs to exist.
- **`PC` is 48, not 44.** `hlt` sits at 44, and `hlt` is an ordinary instruction that lets
  `PC` fall through one word. The dump always shows the address *after* the halt.
- **`r2` is 64, not 48.** `rmb [r2], #1` moved the cursor past the 16-byte string before the
  NUL stopped the loop.

The two-step form is the normal workflow, because it produces a file you can run repeatedly
and attach devices to:

```sh
artvm asm hello.asm                 # writes hello.artim next to the source
artvm run hello.artim               # banner, program output, state dump
```

`artvm asm hello.asm` prints:

```
Assembled hello.asm -> hello.artim (46 byte header, 64 byte image)
```

---

## 3. Command line

```
artvm <COMMAND>

Commands:
  run   Run an assembled image on the virtual machine
  asm   Assemble ArtISA source into a packed `.artim` image, or run it directly
```

### 3.1 `artvm run`

```
Usage: artvm run [OPTIONS] <IMAGE>

Arguments:
  <IMAGE>                Assembled image, as emitted by `artvm asm`

Options:
  -c, --max-cycles <N>   Instruction budget for this run [default: 1048576]
  -f, --file <PATH[:rw]> Attach a host file as an MMIO slot (repeatable)
```

- `<IMAGE>` is required and has no default. It must be a packed `.artim` file; a raw `.bin`
  is rejected (§4). `--` ends option parsing, so a filename beginning with `-` is reachable
  as `artvm run -- -weird.artim`.
- `-c/--max-cycles` is a **per-run** budget of instructions, not a time limit. It is
  re-armed on every run, so two runs get two budgets. Exactly `max_cycle` instructions may
  execute; the next attempt traps `MaxAllowedCycleExceeded`. `-c 0` is legal: nothing
  executes, the dump shows the state an image loads into (`PC: 0x00000000`, `Halted:
  false`), and the run exits 1 with that trap. `hlt` still ends a run early.
- `-f/--file` attaches a host file as a device. Slot 0 is always stdout, so the first `-f`
  becomes slot 1, the second slot 2, and so on **in command-line order** — reordering `-f`
  changes what the program sees.
  - `PATH` is opened read-only and **must already exist**.
  - `PATH:rw` is opened read-write and **created when missing**. It is never truncated, so
    an existing file's contents are exactly what the program reads.
  - The suffix is stripped from the right: `a:rw:rw` is the path `a:rw` with write access.
    A path that genuinely ends in `:rw` is therefore not addressable through `-f`, and an
    empty path (`""`, `":rw"`) is refused before anything is opened.

### 3.2 `artvm asm`

```
Usage: artvm asm [OPTIONS] <SOURCE>

Options:
      --emit             Emit a packed `.artim` image (the default)
      --run              Assemble and run immediately, writing nothing
  -o, --output <PATH>    Where to write the image [default: SOURCE with .artim]
  -c, --max-cycles <N>   Budget, used only by `--run` [default: 1048576]
```

- `--run` conflicts with `--emit` and `--output`. Nothing is written to disk.
- `--run` **cannot attach files**: there is no `-f` here. A program that uses slot 1 or
  above must be assembled first, then run with `artvm run ... -f ...`.
- The default output replaces the source's extension: `foo.asm` → `foo.artim`. The source is
  never touched.
- Diagnostics from the assembler go to **stderr**, with the absolute source path, the
  offending line and an excerpt.

### 3.3 Exit codes and streams

| Code | Meaning                                                              |
| ---- | -------------------------------------------------------------------- |
| 0    | the run reached `hlt`, or the assembly succeeded                     |
| 1    | assembly error, unreadable/invalid image, device attach failure, trap |
| 2    | usage error, reported by `clap` before any VM state exists           |

stdout carries the banner, the program's own output and the state dump. stderr carries
assembler diagnostics, image-load errors and the single `VM Error -> ...` line. When the two
streams are redirected separately they can appear out of order, because the dump is written
before the error but through a different buffer.

---

## 4. Images: the `.artim` container

`artvm run` accepts only the packed format. It is a fixed 46-byte header followed by the
flat image exactly as the assembler emitted it:

| Offset | Size | Field                                          |
| ------ | ---- | ---------------------------------------------- |
| 0      | 8    | magic, the ASCII bytes `ARTISAIM`              |
| 8      | 2    | format version, currently `1` (big-endian)     |
| 10     | 4    | image length in bytes (big-endian)             |
| 14     | 32   | SHA3-256 of the image bytes                    |
| 46     | N    | the image itself                               |

Numeric header fields are big-endian, unlike everything ArtISA executes: this is a container
read by a loader, not an instruction stream, and big-endian makes a hexdump readable.

The loader checks in this order, and stops at the first failure:

1. length ≥ 46, else `Truncated`
2. magic, else `BadMagic` (a raw `.bin` lands here)
3. version == 1, else `UnsupportedVersion`
4. declared length == bytes actually present, else `LengthMismatch`
5. SHA3-256 digest, else `DigestMismatch`

Only after that does the VM boot. The image is copied to **ROM offset 0**, which is why a
label in the source is a byte offset into the image and also a valid address (§7).

---

## 5. Programming model

### 5.1 State

| State      | Width | Notes                                                              |
| ---------- | ----- | ------------------------------------------------------------------ |
| `ACC`      | 64    | the accumulator; the implicit destination and left operand          |
| `r0`–`r31` | 64    | general-purpose registers; the only operands instructions can name  |
| `PC`       | 64    | address of the instruction **being executed**, not the next one     |
| `LR`       | 64    | one link slot: 0 means empty, linking jumps write `PC + 4`          |
| halted     | 1     | set by `hlt`                                                        |
| budget     | 64    | instructions left in this run; no instruction can read or write it  |

There are no flags, no status register, no privilege levels, no interrupts, and no stack
pointer. Signedness is a property of individual instructions, not of a register. Arithmetic
is 64-bit only and wraps silently.

### 5.2 `PC` is the current instruction

`PC` holds the address of the word being executed. Consequences:

- A relative jump adds its word offset to **its own address**, not to the following one.
  `asm/artisa.ruleset.asm` computes `(target - $) / 4` from the same base, so a label needs
  no bias on either side.
- `lpc` loads that same address into `ACC`. It is the only way to learn an address without
  being handed a label.
- `jlw`/`jlr` write `PC + 4` — the word after the call — into `LR`.
- `hlt` is an ordinary instruction, so the dump ends one word past the halt.

### 5.3 The ACC-centric style

Most instructions are two-address with `ACC` fixed as destination and left operand:

```asm
lda r3      ; ACC = r3
add r5      ; ACC = ACC + r5
sta r3      ; r3 = ACC
```

`lda`/`sta` are the general-purpose transfers; every ALU result lands in `ACC`. The four
two-result ops (`mul`, `muls`, `div`, `divs`) also write one register directly, and the
link-register ops move `LR`. Floats follow the same shape (§6.5), with one exception:
`feq`/`flt`/`fle` take both operands from registers and use `ACC` only as the 1/0
destination.

### 5.4 `r31` and the stack convention

`r31` is not special to the ISA. `Cpu::new` seeds it with one past the end of RAM —
`0x0100_0000_1000_0000` with the 256 MiB `main` builds — and that is the entire extent of
the machine's opinion about stacks. That value is an address no access can touch, which
makes it a usable *empty* mark: a descending stack starts there and the first push moves
before it stores.

A frame is two instructions, neither of which touches `ACC`:

```asm
routine:
    wlr [r31, #-8]!     ; push: r31 -= 8, then mem[r31] = LR
    ; ... body, may call other routines ...
    rlr [r31], #8       ; pop:  LR = mem[r31], then r31 += 8
    rtl
```

Nothing checks depth. Popping past what was pushed reads a slot nothing wrote (zeros in
fresh RAM), and the `rtl` after it traps `JumpLinkEmpty` — the same fault as an empty link,
one instruction later. Pushing below the base of RAM wraps the address into the ROM tag,
so the store traps `BusFault`.

### 5.5 Calls and returns

| Instruction | What it does                                              |
| ----------- | --------------------------------------------------------- |
| `jlw label` | `LR = PC + 4`, then jump to the label (relative word)     |
| `jlr rN`    | `LR = PC + 4`, then jump to the byte address in `rN`      |
| `rtl`       | jump to `LR` and clear it; `LR == 0` traps `JumpLinkEmpty` |

None of the three reads or writes `ACC`, so an argument can ride in and a result can ride
out. `LR` is a **single slot**: every linking jump overwrites it unconditionally, so a
routine that calls anything must save its own incoming link first — through memory with
`wlr`/`rlr` (above), or through a register with `slr`/`llr` for shallow nesting:

```asm
outer:
    slr r5              ; r5 = LR
    jlw inner
    llr r5              ; LR = r5
    rtl
```

There is no calling convention the machine enforces. The examples use `ACC` for arguments
and results, `r0`-`r3` as scratch, and `r31` as the stack pointer; a callee may clobber any
register, so save what you need.

---

## 6. Instruction reference

32-bit instructions, 8-bit opcode. `imm24` is a signed 24-bit immediate
(−8,388,608 … 8,388,607), sign-extended to 64 bits. `imm17` is a signed 17-bit byte count
(−65,536 … 65,535).

Operand syntax:

| Written              | Means                                                        |
| -------------------- | ------------------------------------------------------------ |
| `#expr`              | immediate; `#-1`, `#0x40`, `#label` all work                 |
| `rN`                 | register, `r0`–`r31`; `r32` is an assembly error              |
| `rN` / `[rN]`        | memory operand, post-index, byte count 0                     |
| `[rN], #imm`         | post-index: access at `rN`, then `rN += imm`                 |
| `[rN, #imm]`         | offset: access at `rN + imm`, `rN` untouched                 |
| `[rN, #imm]!`        | pre-index: `rN += imm`, then access at `rN`                  |

The `!` is the writeback marker, borrowed from ARM64, and it is the only thing that
distinguishes pre-index from offset: with it the adjustment is committed to `rN`, without
it `rN` is read and never written. `[rN], #imm` and `[rN, #imm]!` move the register before
the access is attempted; offset never moves it at all.

### 6.1 Immediate and accumulator ops

| Opcode | Mnemonic  | Effect                                                    |
| ------ | --------- | --------------------------------------------------------- |
| `0x01` | `ldi #imm`  | `ACC = imm` (sign-extended)                             |
| `0x02` | `addi #imm` | `ACC = ACC wrapping_add imm`                            |
| `0x03` | `subi #imm` | `ACC = ACC wrapping_sub imm`                            |
| `0x04` | `muli #imm` | `ACC = ACC wrapping_mul imm`                            |
| `0x05` | `divi #imm` | `ACC = ACC / imm` (signed); divisor 0 yields 0; remainder discarded |

### 6.2 Relative jumps

The target is a **word** offset relative to the jump's own address. The assembler divides
by 4, so you write a label or a byte address and the encoding counts words.

| Opcode | Mnemonic    | Taken when                                  |
| ------ | ----------- | ------------------------------------------- |
| `0x20` | `jez target` | `ACC == 0` (bit pattern)                   |
| `0x21` | `jnz target` | `ACC != 0`                                 |
| `0x22` | `jgz target` | `ACC` as `i64` > 0                         |
| `0x23` | `jlz target` | `ACC` as `i64` < 0                         |
| `0x24` | `jmp target` | always                                     |
| `0x25` | `jlw target` | always, and `LR = PC + 4` before jumping   |

A taken jump is not a fault: it arrives as an ordinary step that loads `PC` with the target.
An untaken jump falls through to `PC + 4`. The jump itself never validates its target: a bad
one is reported by the fetch that follows, as `NoExecuteAddress` (target at or above
`0x0200_0000_0000_0000`), `MisalignedAccess` (target not a multiple of 4), or
`IllegalInstruction` (a word that does not decode).

### 6.3 Memory operations

`rN` holds the **address**, not the data. The immediate is a **byte** count applied to that
register, so the stride matching the width is yours to state: `rmd [r5], #1` walks
overlapping doubles and traps `MisalignedAccess` on the second one.

| Opcode | Mnemonic | Effect                                                     |
| ------ | -------- | ---------------------------------------------------------- |
| `0x30` | `rmb`    | `ACC = u8` zero-extended                                   |
| `0x31` | `rmbs`   | `ACC = i8` sign-extended                                   |
| `0x32` | `rmh`    | `ACC = u16` zero-extended                                  |
| `0x33` | `rmhs`   | `ACC = i16` sign-extended                                  |
| `0x34` | `rmw`    | `ACC = u32` zero-extended                                  |
| `0x35` | `rmws`   | `ACC = i32` sign-extended                                  |
| `0x36` | `rmd`    | `ACC = u64`                                                |
| `0x37` | `wmb`    | store low 8 bits of `ACC`                                  |
| `0x38` | `wmh`    | store low 16 bits                                          |
| `0x39` | `wmw`    | store low 32 bits                                          |
| `0x3A` | `wmd`    | store all 64 bits                                          |

Every one of them moves its address register *before* the access is attempted in post and
pre mode, and does so wrapping. A faulting load or store therefore leaves the pointer
already moved — visible in the dump after the trap. The move happens even when the immediate
is 0.

### 6.4 Register ALU and transfers

| Opcode | Mnemonic   | Effect                                                        |
| ------ | ---------- | ------------------------------------------------------------- |
| `0x50` | `lda rN`   | `ACC = rN`                                                    |
| `0x51` | `sta rN`   | `rN = ACC`                                                    |
| `0x52` | `and rN`   | `ACC &= rN`                                                   |
| `0x53` | `or rN`    | `ACC = ACC OR rN`                                             |
| `0x54` | `xor rN`   | `ACC ^= rN`                                                   |
| `0x55` | `shl rN`   | `ACC <<= rN`; count > 63 traps `IllegalOperand`               |
| `0x56` | `shr rN`   | logical shift right                                           |
| `0x57` | `shrs rN`  | arithmetic shift right (sign fill)                            |
| `0x58` | `add rN`   | `ACC = ACC wrapping_add rN`                                   |
| `0x59` | `sub rN`   | `ACC = ACC wrapping_sub rN`                                   |

The four two-result ops take a second register:

| Opcode | Mnemonic        | Effect                                                          |
| ------ | --------------- | --------------------------------------------------------------- |
| `0x5A` | `mul rS1, rS2`  | `ACC` = low 64 bits of the unsigned product, `rS2` = high 64    |
| `0x5B` | `muls rS1, rS2` | same for the signed 128-bit product                             |
| `0x5C` | `div rS1, rS2`  | `ACC` = quotient, `rS2` = remainder; divisor 0 gives 0 in both  |
| `0x5D` | `divs rS1, rS2` | signed quotient/remainder                                       |

`rS1` is read and left alone; `rS2` is where the second result goes and is destroyed.
Naming the same register twice — `mul r11, r11` — is legal and puts the second result there,
which is what the one-register spelling `mul r11` assembles to. Division by zero is not a
trap: `div`/`divs` zero both destinations, `divi` zeroes `ACC` only.

### 6.5 Floating point (`f64`)

Floats are not a separate register class: a value is a raw `f64` bit pattern in one of the
same 64-bit slots. `fcld`/`fclsd` convert an integer register to a float, `fcdl`/`fcdls`
convert a float register back, and the four arithmetic ops take the left operand from `ACC`
and the right from a register. Everything writes `ACC`.

| Opcode | Mnemonic       | Effect                                                       |
| ------ | -------------- | ------------------------------------------------------------ |
| `0x5E` | `fcld rN`      | `ACC = (rN as u64 as f64)`                                   |
| `0x5F` | `fclsd rN`     | `ACC = (rN as i64 as f64)`                                   |
| `0x60` | `fcdl rN`      | `ACC = (f64 bits in rN) as u64` — truncating, saturating     |
| `0x61` | `fcdls rN`     | same, as `i64`                                               |
| `0x62` | `feq rS1, rS2` | `ACC = (f64(rS1) == f64(rS2))` as 1/0                        |
| `0x63` | `flt rS1, rS2` | `ACC = (f64(rS1) <  f64(rS2))` as 1/0                        |
| `0x64` | `fle rS1, rS2` | `ACC = (f64(rS1) <= f64(rS2))` as 1/0                        |
| `0x65` | `fadd rN`      | `ACC = f64(ACC) + f64(rN)`                                   |
| `0x66` | `fsub rN`      | `ACC = f64(ACC) − f64(rN)`                                   |
| `0x67` | `fmul rN`      | `ACC = f64(ACC) × f64(rN)`                                   |
| `0x68` | `fdiv rN`      | `ACC = f64(ACC) ÷ f64(rN)`; divisor `0` gives ±∞, or NaN for `0/0` |

Four asymmetries are worth memorizing:

- **The comparisons do not read `ACC`.** `feq`/`flt`/`fle` read two registers and overwrite
  `ACC` with `1` or `0`, unlike `fadd`, which uses `ACC` as its left operand. To compare the
  value already in `ACC`, `sta` it to a register first.
- **Conversions source from a register, not `ACC`.** `fcdl`/`fcdls` read the bits in `rN`, so
  converting `ACC` is `sta rN` then `fcdl rN`, with the result landing back in `ACC`. `fcld`
  reads its bits as *unsigned*, so `0xFFFF_FFFF_FFFF_FFFF` converts to 1.8e19 rather than
  −1; `fclsd` is the signed form.
- **Truncation, not rounding.** `fcdl`/`fcdls` round toward zero. Out-of-range and NaN
  saturate rather than trap: NaN → 0, negatives → 0 for `fcdl`, ±∞ and overflow → the end of
  the type.
- **NaN is canonical.** Every arithmetic result that is NaN is stored as
  `0x7FF8_0000_0000_0000`, so a hand-written NaN payload does not survive an operation.
  IEEE comparison rules apply: a NaN compares false to everything, itself included, so
  `feq`, `flt` and `fle` all answer 0 for it. There is no unordered result to test, so a
  hand-rolled `>=` built as `flt; not` answers 1 for a NaN — IEEE says false — and `feq; not`
  is exactly `!=`, which is true for a NaN and cannot be told apart from a real difference.

Arithmetic rounds to nearest, ties to even, with no way to change it. There is no float
immediate and no pseudo-instruction for one: load a `#d64` constant with `rmd` (§9.3), or
build the bits in a register.

### 6.6 Link register operations

| Opcode | Mnemonic   | Effect                                                |
| ------ | ---------- | ----------------------------------------------------- |
| `0xE0` | `llr rN`   | `LR = rN` (load LR **from** a register)               |
| `0xE1` | `slr rN`   | `rN = LR` (store LR **into** a register)              |
| `0xE2` | `rlr memop`| `LR = mem64`                                          |
| `0xE3` | `wlr memop`| `mem64 = LR`                                          |

`rlr`/`wlr` take the same `{register, pre, writeback, imm17}` operand as the memory ops and
adjust the register the same way. These four are the only instructions that move `LR` other
than the linking jumps and `rtl`.

### 6.7 Register jumps and zero-operand ops

| Opcode | Mnemonic | Effect                                                          |
| ------ | -------- | --------------------------------------------------------------- |
| `0x40` | `jtr rN` | `PC = rN`; no link, `ACC` untouched                             |
| `0x41` | `jlr rN` | `LR = PC + 4`, then `PC = rN`                                   |
| `0xF0` | `zero`   | `ACC = 0`                                                       |
| `0xF1` | `not`    | `ACC = !ACC`                                                    |
| `0xF2` | `lpc`    | `ACC =` address of this `lpc`                                   |
| `0xF3` | `rtl`    | `PC = LR`, `LR = 0`; traps `JumpLinkEmpty` when `LR == 0`       |
| `0xFE` | `nop`    | `PC += 4`, nothing else                                         |
| `0xFF` | `hlt`    | stop the run                                                    |

### 6.8 Opcode map

Assigned: 59 of 256.

```
0x01 ldi   0x02 addi  0x03 subi  0x04 muli  0x05 divi
0x20 jez   0x21 jnz   0x22 jgz   0x23 jlz   0x24 jmp   0x25 jlw
0x30 rmb   0x31 rmbs  0x32 rmh   0x33 rmhs  0x34 rmw   0x35 rmws
0x36 rmd   0x37 wmb   0x38 wmh   0x39 wmw   0x3A wmd
0x40 jtr   0x41 jlr
0x50 lda   0x51 sta   0x52 and   0x53 or    0x54 xor
0x55 shl   0x56 shr   0x57 shrs  0x58 add   0x59 sub
0x5A mul   0x5B muls  0x5C div   0x5D divs
0x5E fcld  0x5F fclsd 0x60 fcdl  0x61 fcdls 0x62 feq
0x63 flt   0x64 fle   0x65 fadd  0x66 fsub  0x67 fmul  0x68 fdiv
0xE0 llr   0xE1 slr   0xE2 rlr   0xE3 wlr
0xF0 zero  0xF1 not   0xF2 lpc   0xF3 rtl   0xFE nop   0xFF hlt
```

Everything else is unassigned and traps `IllegalInstruction`. `0x00` is deliberately
unassigned — a zero word is a bug, not a no-op, which is why `nop` sits next to `hlt` at
`0xFE`. `0xF4`–`0xFD` belonged to a retired control-flow layout and also trap, so a stale
image fails instead of executing as something else.

### 6.9 Semantics that bite

- **Signedness is per instruction.** `jgz`, `jlz`, `shrs`, `muls`, `divs` and `divi` read
  the same bits as `i64`; everything else is unsigned or wrapping. `ldi #-1` then `sub`
  leaves bits that `jgz` calls negative.
- **Arithmetic wraps, silently.** No flags, no overflow trap. Detect overflow by comparing
  before and after, or widen with `mul` before truncating.
- **Immediates alias past their signed maximum.** `ldi #0xFFFFFF` is −1, and `#0x800000` is
  −8,388,608. Only above `0xFFFFFF` is a literal an assembly error. The memory operand is
  the same one bit lower: `#0x1FFFF` is −1 and `#0x10000` is −65,536. The ruleset's `$assert`
  guarding that 17-bit window is currently commented out, so an out-of-window byte count
  **silently wraps** instead of failing.
- **Shift counts above 63 trap**, they are not masked. Counts are `u64`, so a negative count
  is unrepresentable.
- **`PC` is the current instruction.** Relative jumps and `lpc` count from it; `LR` is
  `PC + 4`. Nothing compensates with −4.
- **Only `rtl` can fail as a branch.** `jtr`, `jlr` and `jlw` accept any target; a
  misaligned or unmapped one is caught by the next fetch, one instruction later, with `LR`
  already written.
- **A fetched instruction is a 4-byte read at `PC`.** Alignment is therefore enforced on
  code too (§7.2).
- **`hlt` falls through one word.** `PC` in the dump is `hlt`'s address plus 4.
- **`LR` is one slot.** Nothing checks nesting depth; only emptiness is detectable, and only
  by `rtl`.
- **Floating point is `f64` on raw bits, and the register shapes are not uniform.**
  `fadd`/`fsub`/`fmul`/`fdiv` read `ACC` as the left operand, but `feq`/`flt`/`fle` read two
  registers and ignore `ACC` as an input; conversions read `rN` and never `ACC`. A value is
  only a float by convention — put integer bits where a float op expects them and you get
  a reinterpretation, not a conversion.
- **No float trap ever fires, and NaN is canonical.** `fdiv` by zero gives ±∞ (NaN for
  `0/0`) where `divi` gives 0, float→int saturates (NaN → 0) instead of trapping, and every
  arithmetic NaN is rewritten to `0x7FF8_0000_0000_0000`. IEEE comparisons make a NaN false
  against itself, so every compare answers 0 for a NaN — but a hand-built `>=` from
  `flt; not` answers 1, where IEEE says false.

---

## 7. Memory map

Addresses are 64-bit and region-tagged: bits 63..56 select the region, the low 56 bits are
the offset inside it.

| Tag  | Region | Size                       | Behaviour                                               | Executable |
| ---- | ------ | -------------------------- | ------------------------------------------------------- | ---------- |
| 0x00 | ROM    | 64 MiB                     | image at offset 0; **stores trap `BusFault`**           | yes        |
| 0x01 | RAM    | 256 MiB                    | read/write                                              | yes        |
| 0x02 | MMIO   | device slots               | slot in bits 55..48, device offset in the low 48 bits   | no         |
| 0xFF | RNG    | one 64-bit port            | offset 0 only; reads are random; **stores trap**        | no         |
| else | —      | —                          | `BusFault` on any load or store                         | no         |

Handy constants:

```
ROM  base   0x0000_0000_0000_0000     image loaded at offset 0; labels are offsets
RAM  base   0x0100_0000_0000_0000
RAM  last   0x0100_0000_0FFF_FFFF     (256 MiB)
r31 initial 0x0100_0000_1000_0000     one past RAM: the empty-stack mark
MMIO base   0x0200_0000_0000_0000     slot 0, offset 0 = stdout character register
RNG  port   0xFF00_0000_0000_0000     offset 0 only: reads are entropy, stores trap
```

- **Only ROM and RAM execute.** Executability is the region tag, not the contents: `PC` at
  or above `0x0200_0000_0000_0000` traps `NoExecuteAddress` **before** the word is read, so
  nothing is fetched, no device is called and no entropy is drawn. MMIO and `0xFF` are
  therefore data-only, and a `jtr` into them cannot run whatever the bytes would decode to.
  This gate is the one check that runs ahead of the alignment rule of §7.2: a `PC` that is
  both out of region and misaligned reports `NoExecuteAddress`.
- **A label is a ROM offset**, i.e. an address with tag 0, so `ldi #msg` produces a value the
  memory ops accept directly. That only works while the address fits 24 signed bits, so a
  label must sit below 8 MiB — room no image in this tree comes close to using.
- **RAM addresses are not loadable by `ldi`** — the tag byte is above the immediate window.
  Build them: `ldi #2; shl (56)` for MMIO, or read a `#d64` constant out of ROM (§9.3).
- **ROM is immutable, RAM is not.** Store to ROM traps `BusFault`; staging instructions into
  RAM and `jtr`-ing to them is how self-modifying code works. Region `0xFF` refuses stores
  the same way, but nothing executes from it (§7.3).

### 7.1 Devices are addressed by slot

```
0x02_ss_oooo_oooo_oooo
  |   |  └─ device offset, 48 bits
  |   └──── slot, 8 bits (bits 55..48)
  └──────── region tag 0x02
```

Slot 0 is the stdout character port: `0x0200_0000_0000_0000`. The first `-f` lands in slot 1:
`0x0201_0000_0000_0000`. The second in slot 2: `0x0202_0000_0000_0000`. An access to a slot
that was never attached is `OutOfBoundAccess`, not a silent no-op.

### 7.2 Alignment

Every load, store **and instruction fetch** requires `addr & (width − 1) == 0`:

| Access  | Width | Required alignment |
| ------- | ----- | ------------------ |
| `rmb`/`wmb` | 1 | any address        |
| `rmh`/`wmh` | 2 | multiple of 2      |
| `rmw`/`wmw`, fetch | 4 | multiple of 4 |
| `rmd`/`wmd`, `rlr`/`wlr` | 8 | multiple of 8 |

The check runs **before** the region is dispatched, so a misaligned store to ROM is
`MisalignedAccess`, not `BusFault`. Because fetch is a 4-byte read, a jump to an address that
is not a multiple of 4 is accepted by the jump and traps on the *next* step, with the jump
already taken. For a fetch this is the second check, not the first: executability (§7) is
decided ahead of it, so a misaligned `PC` above `0x0200_0000_0000_0000` reports
`NoExecuteAddress` instead. Nothing checks alignment at assembly time; `#align` is
discipline (§9.4).

### 7.3 The random source

Region `0xFF` is the one region that is not memory. It answers a single address,
offset 0 — `0xFF00_0000_0000_0000` — and every read there returns fresh bytes from the
host's OS entropy source (`getrandom`). The ISA's four read widths all work, and the width
decides how many bytes come back:

| Access at offset 0          | Result                                               |
| --------------------------- | ---------------------------------------------------- |
| `rmb`                       | 1 fresh byte, zero-extended into `ACC`               |
| `rmh`, `rmhs`               | 2 fresh bytes                                        |
| `rmw`, `rmws`               | 4 fresh bytes                                        |
| `rmd`                       | 8 fresh bytes                                        |
| any store, any width        | `BusFault`                                           |
| any load at offset ≠ 0      | `OutOfBoundAccess` (a misaligned load traps first)   |
| a fetch (`jtr`/`jlw` there) | `NoExecuteAddress` — decided before anything is read |

Reads **draw**, they do not address. Two reads of offset 0 never agree, and the low byte of a
`rmd` shares nothing with an `rmb` taken at the same address — each access is its own draw
from the OS. A random value worth keeping has to be moved into a register or RAM. There is
no seeding and no repeatable sequence, so a program that reads `0xFF` cannot be reproduced
run to run.

Building the address is the usual two steps, since the tag byte is above `ldi`'s window
(§9.3):

```asm
    ldi #56                     ; shift count
    sta r1
    ldi #-1                     ; 0xFFFF_FFFF_FFFF_FFFF
    shl r1                      ; ACC = 0xFF00_0000_0000_0000
```

When the host call fails — a sandbox that filters `getrandom`, a kernel before the pool is
initialised — the read traps `IOFault` instead of returning bytes. Nothing recovers, as
with every other trap.

---

## 8. Devices

Two MMIO devices exist: a write-only character port in slot 0, and a file mapper attachable
with `-f`.

### 8.1 `StdoutDevice` — slot 0

One address: `0x0200_0000_0000_0000` (slot 0, offset 0). A store of any width there prints
the **first byte** of the value as a character. It adds no line ending; `#d8 10` is how you
print one.

| Access                       | Result                                  |
| ---------------------------- | --------------------------------------- |
| write at offset 0, width 1–8 | prints the low byte as ASCII            |
| byte write at offset 1–7     | `BusFault`                              |
| write at offset ≥ 8          | `OutOfBoundAccess` (raised by `Memory`) |
| any read                     | `BusFault` — the port holds no state    |

There is no flushing control. Output is buffered by the host and flushed when the process
exits, so a program that traps still prints everything it wrote before the fault.

### 8.2 `FileMapDevice` — slots 1, 2, …

Attached with `-f PATH[:rw]` in command-line order. A file is mapped in full at offset 0 of
its slot's data window, so device offset *n* is file byte *n*.

Slot `k` (k ≥ 1) base: `0x0200_0000_0000_0000 + (k << 48)`.

| Offset (within slot) | Size | Access | Meaning                                      |
| -------------------- | ---- | ------ | -------------------------------------------- |
| `0x0000_0000_0000` … `0x0FFF_FFFF_FFFF` | up to 16 TiB | R/W byte only | file data window |
| `0x1000_0000_0000`   | 1    | read   | authorization: `1` = read, `2` = read-write   |
| `0x1000_0000_0001`   | 1    | R/W    | mode: `0` closed, `1` read, `2` read-write    |
| `0x1000_0000_0008`   | 8    | R/W    | file length, 8-byte little-endian             |

The authorization and mode registers answer **1-byte** reads (`rmb`) and nothing wider: the
device hands back a 1-byte slice, and `Memory` refuses to widen it, so an `rmd` of the mode
register is `BusFault`. The length register is a real 64-bit value and answers any width up
to 8 — but only the 8-byte read (`rmd`) yields all of it. Any offset in the control region
other than these three is `BusFault`.

**The mode is a state machine**, starting `Closed`:

- `1` (read) and `2` (read-write) may only be written while `Closed`. Writing either on an
  already-open device is `BusFault` — close first with `0`.
- Mode `2` additionally requires a `:rw` attachment; a read-only device refuses it.
- Writing `0` closes the mapping; for a writable device it also flushes.
- Data-window accesses require mode `1` or `2`. Writes require mode `2` **and** `:rw`.
- The data window is byte-addressable only: `rmb`/`wmb`. Wider accesses are `BusFault`.
- The length register can be written only while mode is `Closed` and `:rw` is in effect. It
  resizes the file and updates what a subsequent read returns.

**Opening a file to read** (mode 1), given the control base in `r3`:

```asm
    lda r3
    sta r4
    ldi #1
    wmb [r4, #1]!       ; r4 += 1, then write 1 to the mode register
```

**Reading the length** (8-byte LE) and computing the one-past-the-end address:

```asm
    lda r3
    sta r4
    rmd [r4, #8]!       ; ACC = file length; r4 += 8
    add r2              ; ACC = data base + length
    sta r7              ; r7 = end
```

**Walking bytes**, one instruction per byte:

```asm
    rmb [r8], #1        ; ACC = *cursor, then cursor += 1
```

Pitfalls worth knowing before they cost you a run:

- Attaching without `:rw` gives a read-only device; writing mode `2` or resizing is then
  `BusFault`.
- `:rw` **never truncates**. An old file's contents are what the program sees. Delete or
  write the file yourself if you want a clean slate.
- A zero-length file is legal to attach, but the data window is unusable until you grow it
  through the length register — which requires `:rw`, mode `Closed`, and therefore before
  opening.
- The length register is whatever the device saw at attach and whatever was last written. It
  does not notice the host extending or shrinking the file behind its back.
- There is no stdin device; a program cannot read the terminal or a pipe.

A complete, working example of both devices is `asm/examples/fileprint.asm`:

```sh
printf 'Hello, ASCII!\n' > hello.txt
artvm asm asm/examples/fileprint.asm -o fileprint.artim
artvm run fileprint.artim -f hello.txt:rw
# prints: Hello, ASCII!
```

---

## 9. Assembler reference

`artvm asm` is `customasm` with the ISA built in. You write one `.asm` file; includes and
`#incbin` resolve relative to the including file.

### 9.1 The ruleset include

```asm
#include "artisa.ruleset.asm"     ; or "../artisa.ruleset.asm", etc.
```

- The include is **required**. Without it, every mnemonic is a match error and the assembler
  adds a note telling you which line is missing.
- The **last path component** is matched: `artisa.ruleset.asm`,
  `../artisa.ruleset.asm`, `asm/artisa.ruleset.asm` all resolve to the embedded copy,
  whatever directory the including file is in.
- The embedded copy wins. Editing `asm/artisa.ruleset.asm` changes nothing for `artvm asm`
  until the binary is rebuilt — that is the price of the guarantee that the assembler and
  the VM agree.
- Any *other* `#include` or `#incbin` goes to the real filesystem. A project file named
  `artisa.ruleset.asm` is shadowed, because that name is reserved.

### 9.2 Directives

| Directive | Effect |
| --------- | ------ |
| `#include "file"` | splice another source file |
| `#incbin "file"`  | splice a binary file's bytes |
| `#d "text"`       | one 8-bit unit per character, no terminator |
| `#d8 1, 2, 0`     | bytes |
| `#d32 …` / `#d64 …` | 4- and 8-byte values |
| `#align N`        | pad to a multiple of **N bits** |
| `$assert(expr)`   | fail the assembly when `expr` is false |
| `#ruledef { … }`  | define mnemonics and macros |
| `$`               | address of the current instruction or datum |
| `label:`          | a name for the current address |

`#d32`/`#d64` are **big-endian**, while the VM is little-endian. Every multi-byte literal
must be wrapped:

```asm
    #d32 $le(0x11223344`32)
    #d64 $le(0x0200_0000_0000_0000`64)
```

Without `$le`, `#d32 0x04030201` stores `04 03 02 01` and `rmw` hands back `0x01020304`.
Strings (`#d "…"`) need no wrapper.

### 9.3 Constants, labels, and addresses

`ldi` reaches only 24 signed bits. For anything wider, build it at runtime or read it from a
`#d64` table:

```asm
    ldi #56                     ; shift count
    sta r1
    ldi #2                      ; region tag 0x02
    shl r1                      ; ACC = 0x0200_0000_0000_0000
```

```asm
#align 64                       ; 64 bits = 8 bytes
addrs:
    #d64 $le(0x0201_0000_0000_0000`64)
    #d64 $le(0x0201_1000_0000_0000`64)
```

```asm
    ldi #addrs                  ; ROM offset, fits in 24 bits
    sta r14
    rmd [r14], #8               ; ACC = first constant, r14 += 8
    rmd [r14]                   ; ACC = second constant
```

Useful idioms:

| Want              | Do                                                        |
| ----------------- | --------------------------------------------------------- |
| all ones          | `ldi #-1`                                                 |
| `0xFFFF_FFFF`     | `ldi #-1` then `shr` by a register holding 32             |
| any small negative| `ldi #-n`; immediates sign-extend, so `addi #-1` decrements |
| RAM base + offset | build the base once, `addi #offset`                        |

A float literal comes in the same way, because there is no float immediate: write the
`f64` bit pattern as a `#d64` (`1.0` is `0x3FF0_0000_0000_0000`, `−2.5` is
`0xC004_0000_0000_0000`) and `rmd` it, or build the pattern with integer ops and put it in
a register for `fadd`/`fmul`/… and the compares.

### 9.4 Alignment

`#align` counts **bits**, not bytes: on this 8-bit bank, `#align 32` pads to 4 bytes and
`#align 64` to 8. `#align 4` pads to half a byte and therefore does nothing — a silent
no-op. Unaligned data is not an assembly error; it is a `MisalignedAccess` at run time.

### 9.5 Macros

`#ruledef` with an `asm { … }` body expands inline — no call, no link, no runtime cost:

```asm
#ruledef {
    load32 {r: reg}, {v: u32} => asm {
        ldi #{v}
        sta {r}
    }
}

    load32 r3, 0x1000       ; ldi #0x1000 / sta r3
```

`#{…}` is a substitution, not an expression: `#{v + 4}` does not parse, so compute at the
call site (`load32 r3, table+2`).

Mnemonics are case-insensitive to `customasm`, but everything in this tree is lowercase so
that case never has to distinguish an instruction from a macro.

### 9.6 What the assembler will not do

- **Align code or data for you.** `#align` is yours to place, and counts bits.
- **Check that a jump target is word-aligned.** `(target - $) / 4` truncates, so an
  unaligned label silently assembles a jump into the middle of a word, which the next fetch
  then traps on.
- **Widen an immediate.** `ldi #0x1000000` is `argument is out of range for type i24`, never
  a truncation. Values from `0x800000` to `0xFFFFFF` assemble and become negative.
- **Enforce the 17-bit memory window.** The `$assert` is currently disabled, so
  `[r5], #0x10000` assembles and means −65,536.
- **Provide pseudo-instructions, a stack, register allocation, or a 64-bit load.** What you
  write is what the machine gets.

---

## 10. Debugging

### 10.1 Reading the dump

```
CPU State | PC: 0x00000030 (48) | LR: 0x0000000000000000 | ACC: 0x0000000000000000 | Halted: true
 R0 : 0x0200000000000000 | R1 : 0x0000000000000038 | ...
```

- `PC` is decimal and hex, because it is the number you compare against labels and dumps.
- `LR` sits next to `PC`: `LR: 0` on a return names the missing link without decoding an
  instruction.
- `ACC` and every register are 64-bit hex. Negative values wear their two's-complement form,
  so `-1` reads `0xffffffffffffffff`.
- `Halted: false` means the run ended on something other than `hlt` — a trap or the budget.
- There is no `SP` column, because there is no `SP`. `r31` is only a convention.

A trap prints the dump on stdout, then one line on stderr:

```
VM Error -> Unrecoverable execution error: MisalignedAccess
```

and exits 1. The trap carries **no `PC` and no offending word**, so the dump is the only
location information you get: `PC` is where execution stopped, and the register file is what
the last instruction left behind — including a pointer a faulting memory op already moved.

### 10.2 Traps

| Trap                          | Raised by                                                        |
| ----------------------------- | ---------------------------------------------------------------- |
| `IllegalInstruction`          | an unassigned opcode: `0x00`, `0xF4`–`0xFD`, or any free code     |
| `IllegalOperand`              | a shift count above 63 (also a malformed register index, unreachable through the assembler) |
| `JumpRelativeToBeyondAddress` | a relative jump whose target overflows 64-bit address space — needs a `PC` near the top, so only after an unchecked `jtr` |
| `JumpLinkEmpty`               | `rtl` with `LR == 0`: no link was armed, or it was already spent  |
| `OutOfBoundAccess`            | past the end of ROM or RAM, an unattached device slot, at/past a device's `size()`, or a `0xFF` offset other than 0 |
| `BusFault`                    | an unassigned region tag, a store into ROM or `0xFF`, or a device refusal |
| `MisalignedAccess`            | a load, store or instruction fetch off its width boundary         |
| `NoExecuteAddress`            | a fetch whose `PC` is at or above `0x0200_0000_0000_0000` — MMIO, `0xFF`, or an unassigned tag; decided before the word is read |
| `IOFault`                     | the host could not map or resize the file behind a `FileMapDevice`, or refused entropy to region `0xFF` |
| `MaxAllowedCycleExceeded`     | the `-c` budget ran out                                          |

Nothing recovers: the first trap ends the run. There is no handler, no trap-and-continue,
and no way to inspect state mid-run except by halting earlier.

### 10.3 Symptoms and causes

| Symptom                                                     | Likely cause                                                        |
| ----------------------------------------------------------- | ------------------------------------------------------------------- |
| `no match found for instruction` for every line              | missing `#include "artisa.ruleset.asm"`                             |
| `argument is out of range for type i24`                      | literal wider than 24 signed bits; build it at run time              |
| `[rN, #imm]` leaves `rN` unmoved                            | that is offset by design; add `!` for pre-index                     |
| `BadMagic` / `truncated` on `run`                            | running a raw `.bin`; pack it with `artvm asm`                       |
| `IllegalInstruction` with `PC: 0x0`                          | the entry word is zero — empty/wrong image, or code not at offset 0  |
| `MisalignedAccess` right after a jump                        | jump target not a multiple of 4; the assembler truncated it          |
| `MisalignedAccess` on a data access                          | wrong `#align` (bits!) or a stride that does not match the width     |
| `BusFault` on a store to a label                             | labels are ROM; stage data in RAM instead                            |
| `BusFault` reading the stdout address                        | the stdout port is write-only                                        |
| `BusFault` writing the file mode to `2`                      | attached without `:rw`, or the device is already open                |
| `OutOfBoundAccess` on a device address                       | slot never attached with `-f`, or wrong slot number                  |
| `OutOfBoundAccess` on a pop                                  | popping an empty stack: `r31` still holds the one-past-RAM mark       |
| `JumpLinkEmpty`                                              | `rtl` with no `jlw`/`jlr`, a second return, or a clobbered `LR`      |
| `MaxAllowedCycleExceeded`                                    | infinite loop, `jmp` with offset 0, or a budget too small            |
| `NoExecuteAddress` after a jump                              | the target is at or above `0x0200_…`: MMIO, `0xFF`, a mistyped region tag, or an uninitialised register in a `jtr` — `PC` in the dump is the target |
| `IOFault`                                                    | the host refused entropy (sandbox/seccomp) or a file mapping          |
| program prints nothing and halts                             | wrote to a wrong address (e.g. `2` instead of `0x0200_…`), or the cursor is wrong |

### 10.4 Counting instructions

There is no cycle counter exposed and no per-instruction cost model: one instruction is one
tick, branches and `hlt` included. Bisect `-c` to find how many instructions a program runs:

```sh
artvm run prog.artim -c 100     # traps if more than 100 are needed
artvm run prog.artim -c 200     # completes
```

The smallest `N` that completes is the exact instruction count, because a program that
halts at instruction `N` never attempts `N + 1`.

### 10.5 Debug recipes

- **Inspect the loaded state:** `artvm run prog.artim -c 0` executes nothing and dumps
  `PC: 0`, `Halted: false`. Useful when you suspect the image itself.
- **Cut a run short:** `-c N` with a small `N`, then read the dump. This is the only
  breakpoint the toolchain has.
- **Report through registers:** `validation.asm` writes a code to `r30` and halts; the dump
  is the assertion. Copy that convention: `ldi #code; sta r30; hlt`.
- **Check yourself from inside the program:** `call.asm` prints one letter per passing check
  and `!` plus the failing letter otherwise, so a run produces `123456789AB` or names the
  break point.
- **Diff stdout:** the banner is line 1, so `tail -n +2` strips it.

---

## 11. Bundled examples

All four live in `asm/examples/`. Their header comments were written for the older
`customasm` + `.bin` workflow; the commands below are the current ones.

| Source           | Demonstrates                                          | Run and expect                                  |
| ---------------- | ----------------------------------------------------- | ----------------------------------------------- |
| `stdout.asm`     | smallest `StdoutDevice` program                       | `Hello from StdoutDevice!`                      |
| `call.asm`       | `jlw`/`jlr`/`rtl`, a frame in `r31`, pre/post ops     | `123456789AB`, self-checking                    |
| `validation.asm` | one numbered test per instruction class               | `r30 = 0x7fff` in the dump means all passed      |
| `fileprint.asm`  | `FileMapDevice` + `StdoutDevice`, file streamed out   | the attached file's ASCII prefix                |

```sh
artvm asm asm/examples/stdout.asm --run
artvm asm asm/examples/call.asm --run
artvm asm asm/examples/validation.asm --run
artvm asm asm/examples/fileprint.asm -o fileprint.artim
printf 'Hello, ASCII!\n' > hello.txt
artvm run fileprint.artim -f hello.txt:rw
```

`cargo test` re-assembles every example and compares it byte for byte with the `.artim`
beside it — the packed container `artvm asm` writes, not a raw image. The test unpacks the
artifact first, so a wrong magic, version, length or digest fails with its own message
before any bytes are compared. Those `.artim` files are gitignored build artifacts, not
tracked sources, so generate them first with `artvm asm <source>` — and a stale copy, left
over from an older ruleset, fails the test.

The float block (`0x5E`–`0x68`), offset addressing, self-modifying code and the random
source are all exercised by `validation.asm`. Faults are not: each one needs its own image,
because the first trap ends the run.

---

## 12. Limits and known gaps

Things that are not there, so you do not go looking:

- **No stdin, no console.** Output only; input requires `-f`.
- **No system calls, no handler table, no interrupts.** The first fault ends the run.
- **Floating point is `f64` only**: no `f32` or narrower type, no float immediate or
  pseudo-instruction, no rounding-mode control, no FP status or traps, and no 128-bit
  arithmetic beyond the two-word products of `mul`/`muls`. A float constant is a `#d64`
  in ROM read with `rmd`.
- **No 64-bit immediate and no pseudo-instructions.** Build wide constants by hand.
- **No assembly-time alignment or jump-target checks.**
- **No disassembler, no debugger, no breakpoints.** `-c` and the final dump are the surface.
- **No cycle count reported.** `run` returns nothing about budget consumption; bisect `-c`.
- **A trap carries no `PC` or offending word.** The dump is the only location clue.
- **One link register**, no stack instruction, no depth checking.
- **RAM (256 MiB) and ROM (64 MiB) are fixed in `main`.** No flag changes them.
- **Device set is fixed:** stdout plus file mappers. No timer, no network. The random
  port in region `0xFF` is not a device — it needs no slot and holds no state.
- **No seed for the random port**, so a program that reads it cannot be reproduced.
- **A zero word is illegal on purpose**, so cleared memory is never executable.

---

## License

AGPL-3.0-only for the VM; `src/instruction.rs` and `asm/artisa.ruleset.asm` (the ISA itself)
are MPL-2.0. See `LICENSE` and `LICENSES/`.
