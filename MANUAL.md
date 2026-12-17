# ArtISA & ArtVM — User Manual

> **This documents ArtISA v2**, which is what `main` runs. v0, the accumulator machine, is
> tagged **`v0-frozen`** and its manual lives at that tag. In v2 every instruction names its
> destination, `lda`/`sta` are one `mov rd, rs`, and the immediate fields are narrower to pay
> for it. [`FUTURE.md`](FUTURE.md) records what is still missing from the design.

For people who **write ArtISA programs** and run them on the `artvm` binary. It covers the
toolchain you drive, the machine you program, the memory map, the two MMIO devices, the
assembler's rules, and how to read a failure. It does not explain how the VM is built: that
is `README.md` (project internals) and `asm/README.md` (instruction encoding).

Verified against `artvm 3.0.0` on 13-12-2026. Where this manual and the sources disagree,
the sources win:

| File                     | Settles                                                        |
| ------------------------ | -------------------------------------------------------------- |
| `src/instruction.rs`     | the ISA: opcodes, fields, what decodes to what                 |
| `src/cpu/{op,dispatch,tail}.rs` | what each instruction *does*: shared op bodies, then the switch loop and tail-call engine |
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
artvm 3.0.0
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
    ldi r0, #2
    shli r0, #56        ; r0 = 2 << 56 = 0x0200_0000_0000_0000, the stdout port

    ldi r2, #msg        ; r2 = cursor into the string

loop:
    rmb r1, [r2], #1    ; r1 = *cursor, then cursor += 1
    jez r1, done        ; r1 == 0: the NUL terminator
    wmb r1, [r0]        ; print r1's low byte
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
Starting ArtVM on hello.asm (assembled, 48 bytes)...
Hello, ArtISA!


----- Final CPU State -----
CPU State | PC: 0x00000020 (32) | LR: 0x0000000000000000 | Cycles: 66
 R0 : 0x0200000000000000 | R1 : 0x0000000000000000 | R2 : 0x0000000000000030 | R3 : 0x0000000000000000
 ...
 R31: 0x0100000010000000
```

Three things in that transcript are worth noticing immediately:

- **`#include "artisa.ruleset.asm"` is mandatory.** Without it every mnemonic is unknown and
  the assembler prints `no match found for instruction` for each line, plus a note saying
  which include is missing. No file by that name needs to exist — it resolves to the copy
  inside the binary (§9.1).
- **`PC` is 32, not 28.** `hlt` sits at 28, and `hlt` is an ordinary instruction that lets
  `PC` fall through one word. The dump always shows the address *after* the halt.
- **`r2` is 48, not 32.** `rmb r1, [r2], #1` moved the cursor past the 14-byte string and
  its newline before the NUL stopped the loop; `r1` is 0 because that NUL is the last thing
  read.
- **`Cycles` is 66.** One per instruction retired, branches and `hlt` included: three to
  build the port and point the cursor at the string, four per character for the loop's
  load/test/store/jump over the 15 bytes before the NUL, two for the final load/test that sees
  that NUL, and one for the `hlt`. It resets on each run, so it is this run's count, not the
  machine's (§10.4).

Three things the source shows about the v2 shape: `ldi` names a register, `shli` takes the
shift count from the instruction word so no count register is needed, and the loop's cursor
bump is folded into the load rather than being a separate `addi`.

The two-step form is the normal workflow, because it produces a file you can run repeatedly
and attach devices to:

```sh
artvm asm hello.asm                 # writes hello.artim next to the source
artvm run hello.artim               # banner, program output, state dump
```

`artvm asm hello.asm` prints:

```
Assembled hello.asm -> hello.artim (46 byte header, 48 byte image)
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
  -c, --max-cycles <N>   Instruction budget for this run [default: 1073741824]
      --seed <N>         Seed the PRNG behind region 0xFF offset 8
      --dispatch         Use the legacy switch-dispatch engine instead of the tail-call engine
  -f, --file <PATH[:rw]> Attach a host file as an MMIO slot (repeatable)
```

- `<IMAGE>` is required and has no default. It must be a packed `.artim` file; a raw `.bin`
  is rejected (§4). `--` ends option parsing, so a filename beginning with `-` is reachable
  as `artvm run -- -weird.artim`.
- `-c/--max-cycles` is a **per-run** budget of instructions, not a time limit. It is
  re-armed on every run, so two runs get two budgets. Exactly `max_cycle` instructions may
  execute; the next attempt traps `MaxAllowedCycleExceeded`. `-c 0` is legal: nothing
  executes, the dump shows the state an image loads into (`PC: 0x00000000`, `Cycles: 0`),
  and the run exits 1 with that trap. `hlt` still ends a run early.
- `-f/--file` attaches a host file as a device. Slot 0 is always stdout, so the first `-f`
  becomes slot 1, the second slot 2, and so on **in command-line order** — reordering `-f`
  changes what the program sees.
  - `PATH` is opened read-only and **must already exist**.
  - `PATH:rw` is opened read-write and **created when missing**. It is never truncated, so
    an existing file's contents are exactly what the program reads.
  - The suffix is stripped from the right: `a:rw:rw` is the path `a:rw` with write access.
    A path that genuinely ends in `:rw` is therefore not addressable through `-f`, and an
    empty path (`""`, `":rw"`) is refused before anything is opened.
- `--seed N` seeds the machine's PRNG, which is the source behind region `0xFF` **offset 8**
  (§7.3). Omitting it draws a seed from the host, so the default is not reproducible: a run
  that reads that port differs each time until one is passed. Offset 0 of the same region is
  the OS pool and ignores the flag.
- `--dispatch` runs the program on the legacy switch-dispatch interpreter instead of the
  default tail-call engine. Both are the same VM — identical state, traps, `Cycles:` counts
  and dump — and differ only in how one instruction hands control to the next. It exists to
  compare the engines; nothing a program can observe changes.

### 3.2 `artvm asm`

```
Usage: artvm asm [OPTIONS] <SOURCE>

Options:
      --emit             Emit a packed `.artim` image (the default)
      --run              Assemble and run immediately, writing nothing
  -o, --output <PATH>    Where to write the image [default: SOURCE with .artim]
  -c, --max-cycles <N>   Instruction budget for a run [default: 1073741824]
      --seed <N>         Seed the PRNG behind region 0xFF offset 8
      --dispatch         Use the legacy switch-dispatch engine instead of the tail-call engine
  -f, --file <PATH[:rw]> Attach a host file as an MMIO slot (repeatable)
```

- `--run` conflicts with `--emit` and `--output`. Nothing is written to disk.
- `--run` takes the same `-c`, `-f`, `--seed` and `--dispatch` as `artvm run` (§3.1), so a
  program that needs a device or a pinned random stream runs straight from source:
  `artvm asm fileprint.asm --run -f notes.txt`. Without `--run` those are refused rather than
  ignored, since an emitted image attaches nothing and seeds nothing.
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
| 8      | 2    | format version, currently `3` (big-endian)     |
| 10     | 4    | image length in bytes (big-endian)             |
| 14     | 32   | SHA3-256 of the image bytes                    |
| 46     | N    | the image itself                               |

Numeric header fields are big-endian, unlike everything ArtISA executes: this is a container
read by a loader, not an instruction stream, and big-endian makes a hexdump readable.

The loader checks in this order, and stops at the first failure:

1. length ≥ 46, else `Truncated`
2. magic, else `BadMagic` (a raw `.bin` lands here)
3. version == 3, else `UnsupportedVersion`
4. declared length == bytes actually present, else `LengthMismatch`
5. SHA3-256 digest, else `DigestMismatch`

Only after that does the VM boot. The image is copied to **ROM offset 0**, which is why a
label in the source is a byte offset into the image and also a valid address (§7).

---

## 5. Programming model

### 5.1 State

| State      | Width | Notes                                                              |
| ---------- | ----- | ------------------------------------------------------------------ |
| `r0`–`r31` | 64    | the integer bank; named by every non-float instruction              |
| `f0`–`f31` | 64    | the float bank; named only by float instructions (`fd`/`fs`)        |
| `PC`       | 64    | address of the instruction **being executed**, not the next one     |
| `LR`       | 64    | one link slot: 0 means empty, linking jumps write `PC + 4`          |
| budget     | 64    | instructions left in this run; no instruction can read or write it  |

There is no accumulator either: every instruction names its destination, so nothing is
implicit. There are no flags, no status register, no privilege levels, no interrupts, and no
stack pointer. Signedness is a property of individual instructions, not of a register. Arithmetic
is 64-bit only and wraps silently.

The two banks share the operand encoding: `r3` and `f3` are the same five bits in different
files, and the instruction — not the field — says which file is read or written. A GP
register never becomes a float value on its own; `fcld`/`fclsd` convert, `fmbrf`/`fmbfr`
move bits, and `rmf`/`wmf` do the same through memory (§6.6).

### 5.2 `PC` is the current instruction

`PC` holds the address of the word being executed. Consequences:

- A relative jump adds its word offset to **its own address**, not to the following one.
  `asm/artisa.ruleset.asm` computes `(target - $) / 4` from the same base, so a label needs
  no bias on either side.
- `lpc rd, #imm` loads that same address plus a signed byte offset into a register, so
  `lpc rd` (offset 0) is the address of that word. It is the only way to learn an address
  without being handed a label, and `#(label - $)` produces another one.
- `jlw`/`jlr` write `PC + 4` — the word after the call — into `LR`.
- `hlt` is an ordinary instruction, so the dump ends one word past the halt.

### 5.3 Two-address in the register file

Every ALU instruction names a destination, and the destination is also the left operand:

```asm
mov r7, r3          ; r7 = r3
add r7, r5          ; r7 = r3 + r5
```

That is one instruction more than a three-address machine when the destination is fresh, and
one instruction better than the accumulator machine v0 was in every other case, because
there is no `lda`/`sta` pair around the operation. A copy is needed only when the
destination is not one of the sources:

```asm
add r3, r5          ; r3 += r5          -- when the destination is a source
mov r7, r3
add r7, r5          ; r7 = r3 + r5      -- when it is not
```

`mul`/`muls`/`div`/`divs` take a third register because they produce two results: `rd` gets
the low half or the quotient, `rs2` the high half or the remainder, and `rs1` — the factor
or the divisor — is read and left alone. The three-register forms that read two sources and
write one are `feq`/`flt`/`fle` — two f registers in, one GP register out — and
`cmp`/`cmps`/`fcmp`. Everything else is `rd, rs`, or `fd, fs` in the float arithmetic.

Naming one register in both slots is legal and means what it reads as: `add r5, r5` doubles
`r5`, `mov r5, r5` does nothing.

The float arithmetic is two-address in `fd` for the same reason, and the copy it needs is a
move rather than a conversion: `fmov fd, fs` copies inside the f-bank, `fmbrf` brings bits
in from a GP register and `fmbfr` takes them out (§6.6).

### 5.4 `r31` and the stack convention

`r31` is not special to the ISA. `CpuState::new` seeds it with one past the end of RAM —
`0x0100_0000_1000_0000` with the 256 MiB `main` builds — and that is the entire extent of
the machine's opinion about stacks. That value is an address no access can touch, which
makes it a usable *empty* mark: a descending stack starts there and the first push moves
before it stores.

A frame is two instructions, and neither writes a general register:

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

None of the three writes a general register, so arguments can ride in whatever registers the
caller and callee agree on and come back untouched — there is no accumulator to preserve and
no reserved argument register to save. `LR` is a **single slot**: every linking jump overwrites it unconditionally, so a
routine that calls anything must save its own incoming link first — through memory with
`wlr`/`rlr` (above), or through a register with `slr`/`llr` for shallow nesting:

```asm
outer:
    slr r5              ; r5 = LR
    jlw inner
    llr r5              ; LR = r5
    rtl
```

There is no calling convention the machine enforces. The bundled examples agreed on one by
convention, and a future ABI would plausibly keep it: **r0** is the status/result register,
**r10** carries arguments and returns across calls, **r15** holds a comparison difference,
**r31** is the stack pointer. A callee may clobber anything else, so save what you need.

---

## 6. Instruction reference

32-bit instructions, 8-bit opcode. Fields: `rd` at bits 23..19, `rs` at 18..14, `rs2` at
13..9. `imm19` is a signed 19-bit immediate (−262,144 … 262,143); `imm12` is a signed 12-bit
byte count (−2,048 … 2,047); `imm17` is the 17-bit form the LR memory ops use (−65,536 …
65,535). Immediates are sign-extended to 64 bits.

Operand syntax:

| Written              | Means                                                        |
| -------------------- | ------------------------------------------------------------ |
| `#expr`              | immediate; `#-1`, `#0x40`, `#label`, `#(label - $)` all work |
| `rN`                 | register, `r0`–`r31`; `r32` is an assembly error              |
| `rN` / `[rN]`        | memory operand, post-index, byte count 0                     |
| `[rN], #imm`         | post-index: access at `rN`, then `rN += imm`                 |
| `[rN, #imm]`         | offset: access at `rN + imm`, `rN` untouched                 |
| `[rN, #imm]!`        | pre-index: `rN += imm`, then access at `rN`                  |

The `!` is the writeback marker, borrowed from ARM64, and it is the only thing that
distinguishes pre-index from offset: with it the adjustment is committed to `rN`, without
it `rN` is read and never written. `[rN], #imm` and `[rN, #imm]!` move the register before
the access is attempted; offset never moves it at all.

### 6.1 Immediate ALU — `rd, #imm19`

| Opcode | Mnemonic        | Effect                                                    |
| ------ | --------------- | --------------------------------------------------------- |
| `0x01` | `ldi rd, #imm`  | `rd = imm` (sign-extended)                                |
| `0x02` | `addi rd, #imm` | `rd = rd wrapping_add imm`                                |
| `0x03` | `subi rd, #imm` | `rd = rd wrapping_sub imm`                                |
| `0x04` | `muli rd, #imm` | `rd = rd wrapping_mul imm`                                |
| `0x05` | `divi rd, #imm` | `rd = rd / imm` (signed); divisor 0 yields 0; remainder discarded |
| `0x06` | `shli rd, #imm` | `rd <<= imm`, logical                                     |
| `0x07` | `shri rd, #imm` | `rd >>= imm`, logical                                     |
| `0x08` | `shrsi rd, #imm`| `rd = (i64)rd >> imm`, arithmetic                         |
| `0x09` | `andi rd, #imm` | `rd &= imm` (sign-extended)                               |
| `0x0A` | `ori rd, #imm`  | `rd |= imm` (sign-extended)                               |
| `0x0B` | `xori rd, #imm` | `rd ^= imm` (sign-extended)                               |

Two single-register opcodes follow the immediate group, with the 19-bit tail unused:

| Opcode | Mnemonic  | Effect                                                    |
| ------ | --------- | --------------------------------------------------------- |
| `0x0C` | `sxtw rd` | `rd` = low 32 bits of `rd`, sign-extended to 64           |
| `0x0D` | `uxtw rd` | `rd` = low 32 bits of `rd`, zero-extended to 64           |

Both are in place and defined for every 64-bit input, with no trap. They used to be
two-word assembler macros (`shli` + `shrsi`, `shli` + `shri`); each is now one word.

The shift immediates take the count from the instruction word instead of a register. A count
outside 0..=63 traps `IllegalOperand` at run time, so the assembler will happily encode a
shift that cannot run.

The bitwise three take the same signed immediate as everything else in this group, and sign
extension is what decides how wide a mask is: `andi rd, #0xFF` ANDs with **+255** and clears
everything above bit 7, while `andi rd, #-8` is `0xFFFF_FFFF_FFFF_FFF8` and clears only the
low three bits. The raw-pattern edge is the one to watch — a literal in `0x40000`–`0x7FFFF`
has bit 18 set, so `#0x7FFFF` arrives as −1, and `andi rd, #0x7FFFF` is AND with all ones
rather than a 524,287 mask. A mask with bits set above `0x3FFFF` has to be built in a
register and used with `and`/`or`/`xor`.

### 6.2 Conditional relative jumps — `rs, target`

The target is a **word** offset relative to the jump's own address. The assembler divides
by 4, so you write a label or a byte address and the encoding counts words. Reach is
−262,144 … 262,143 words, about ±1 MiB.

| Opcode | Mnemonic          | Taken when                              |
| ------ | ----------------- | --------------------------------------- |
| `0x20` | `jez rs, target`  | `rs == 0` (bit pattern)                 |
| `0x21` | `jnz rs, target`  | `rs != 0`                               |
| `0x22` | `jgz rs, target`  | `rs` as `i64` > 0                       |
| `0x23` | `jlz rs, target`  | `rs` as `i64` < 0                       |

The value tested is the one named, and it is read and left alone.

### 6.3 Unconditional relative jumps — `target`

| Opcode | Mnemonic       | Effect                                          |
| ------ | -------------- | ----------------------------------------------- |
| `0x24` | `jmp target`   | always                                          |
| `0x25` | `jlw target`   | always, and `LR = PC + 4` before jumping        |

The full 24-bit offset: −8,388,608 … 8,388,607 words, about ±32 MiB.

A taken jump is not a fault: it arrives as an ordinary step that loads `PC` with the target.
An untaken jump falls through to `PC + 4`. The jump itself never validates its target: a bad
one is reported by the fetch that follows, as `NoExecuteAddress` (target at or above
`0x0200_0000_0000_0000`), `MisalignedAccess` (target not a multiple of 4), or
`IllegalInstruction` (a word that does not decode).

### 6.4 Memory operations — `rd, memop` / `src, memop`

`rs` holds the **address**, not the data. The immediate is a **byte** count applied to that
register, so the stride matching the width is yours to state: `rmd r1, [r5], #1` walks
overlapping doubles and traps `MisalignedAccess` on the second one.

| Opcode | Mnemonic | Effect                                                     |
| ------ | -------- | ---------------------------------------------------------- |
| `0x30` | `rmb rd, memop`  | `rd = u8` zero-extended                            |
| `0x31` | `rmbs rd, memop` | `rd = i8` sign-extended                            |
| `0x32` | `rmh rd, memop`  | `rd = u16` zero-extended                           |
| `0x33` | `rmhs rd, memop` | `rd = i16` sign-extended                           |
| `0x34` | `rmw rd, memop`  | `rd = u32` zero-extended                           |
| `0x35` | `rmws rd, memop` | `rd = i32` sign-extended                           |
| `0x36` | `rmd rd, memop`  | `rd = u64`                                         |
| `0x37` | `wmb src, memop` | store low 8 bits of `src`                          |
| `0x38` | `wmh src, memop` | store low 16 bits                                  |
| `0x39` | `wmw src, memop` | store low 32 bits                                  |
| `0x3A` | `wmd src, memop` | store all 64 bits                                  |
| `0x3B` | `rmf fd, memop`  | `fd` = the 64 bits at the address, as `f64`        |
| `0x3C` | `wmf fs, memop`  | store all 64 bits of `fs`                          |

A load writes its first operand; a store only reads it, which is why the manual spells that
one `src`. Every one of them moves its address register *before* the access is attempted in
post and pre mode, and does so wrapping. A faulting load or store therefore leaves the
pointer already moved — visible in the dump after the trap. The move happens even when the
immediate is 0.

`rmf`/`wmf` are `rmd`/`wmd` with the data register in the f-bank: same operand, same flags,
same alignment rule, same writeback, and no conversion — the value goes in and out as the
same 64 bits. They are the bit-transparent route between memory and a float (§6.6).

Two idioms come straight out of this: `rmb r1, [r2], #1` is a one-instruction string walk,
and `wmd r1, [r31, #-8]!` is a one-instruction push.

### 6.5 Register ALU and transfers — `rd, rs`

| Opcode | Mnemonic       | Effect                                                        |
| ------ | -------------- | ------------------------------------------------------------- |
| `0x51` | `mov rd, rs`   | `rd = rs`                                                     |
| `0x52` | `and rd, rs`   | `rd &= rs`                                                    |
| `0x53` | `or rd, rs`    | `rd = rd OR rs`                                               |
| `0x54` | `xor rd, rs`   | `rd ^= rs`                                                    |
| `0x55` | `shl rd, rs`   | `rd <<= rs`; count > 63 traps `IllegalOperand`                |
| `0x56` | `shr rd, rs`   | logical shift right                                           |
| `0x57` | `shrs rd, rs`  | arithmetic shift right (sign fill)                            |
| `0x58` | `add rd, rs`   | `rd = rd wrapping_add rs`                                     |
| `0x59` | `sub rd, rs`   | `rd = rd wrapping_sub rs`                                     |

`mov` replaces v0's `lda`/`sta` pair: with an explicit destination, loading into the
accumulator and storing it back *is* one register-to-register move. It lives at `0x51` (the
old `sta` slot); `0x50` is free.

The four two-result ops take a third register:

| Opcode | Mnemonic         | Effect                                                          |
| ------ | ---------------- | --------------------------------------------------------------- |
| `0x5A` | `mul rd, rs1, rs2`  | `rd` = low 64 bits of the unsigned product, `rs2` = high 64    |
| `0x5B` | `muls rd, rs1, rs2` | same for the signed 128-bit product                            |
| `0x5C` | `div rd, rs1, rs2`  | `rd` = quotient, `rs2` = remainder; divisor 0 gives 0 in both  |
| `0x5D` | `divs rd, rs1, rs2` | signed quotient/remainder                                      |

`rd` is also the multiplicand or dividend, so these stay two-address in their first operand.
`rs1` is the factor or divisor and is read and left alone; `rs2` is where the second result
goes and is destroyed. Naming one register in all three fields is legal — `mul r11, r11, r11`
leaves the high half in `r11`, because `rs2` is written last. Division by zero is not a trap:
`div`/`divs` zero both destinations, `divi` zeroes `rd` only.

### 6.6 Floating point (`f64`)

`f0`–`f31` are a second bank of 64-bit registers, and a float value lives in one of them. The
five operand bits are shared with `r0`–`r31`: `f3` and `r3` are the same bits in different
files, and the instruction decides which file a field names. Nothing converts implicitly, so
an integer in an f register is not a float-shaped integer — it *is* a float, and moving a
value across the boundary takes an instruction that says which of the two things it does.

| Opcode | Mnemonic | Effect |
| ------ | -------- | ------ |
| `0x5E` | `fcld fd, rs` | `fd = (rs as u64 as f64)` |
| `0x5F` | `fclsd fd, rs` | `fd = (rs as i64 as f64)` |
| `0x60` | `fcdl rd, fs` | `rd = (f64 in fs) as u64` — truncating, saturating |
| `0x61` | `fcdls rd, fs` | same, as `i64` |
| `0x62` | `feq rd, fs1, fs2` | `rd = (fs1 == fs2)` as 1/0 |
| `0x63` | `flt rd, fs1, fs2` | `rd = (fs1 <  fs2)` as 1/0 |
| `0x64` | `fle rd, fs1, fs2` | `rd = (fs1 <= fs2)` as 1/0 |
| `0x65` | `fadd fd, fs` | `fd = fd + fs` |
| `0x66` | `fsub fd, fs` | `fd = fd − fs` |
| `0x67` | `fmul fd, fs` | `fd = fd × fs` |
| `0x68` | `fdiv fd, fs` | `fd = fd ÷ fs`; divisor `0` gives ±∞, or NaN for `0/0` |
| `0x6C` | `fmov fd, fs` | `fd = fs`, bits only, inside the bank |
| `0x6D` | `fmbrf fd, rs` | `fd` = the 64 bits of a GP register, unconverted |
| `0x6E` | `fmbfr rd, fs` | `rd` = the 64 bits of `fs`, unconverted |

The bank is crossed explicitly, in three ways and no others: numerically (`fcld`/`fclsd` in,
`fcdl`/`fcdls` out), as bits (`fmbrf`/`fmbfr`), and as bits through memory (`rmf`/`wmf`,
§6.4). The bit moves are exact — no conversion, no canonicalisation, no trap, source left
alone — so a NaN payload, a denormal or a `−0.0` can be moved and stored even though
arithmetic would rewrite the first one.

Four asymmetries are worth memorizing:

- **Arithmetic reads `fd` as the left operand.** `fadd fd, fs` is `fd = fd + fs`, so a value
  needed twice is copied first with `fmov`.
- **The comparisons do not read `fd` at all.** They read `fs1` and `fs2` and write a GP
  register, because the conditional jumps test GP registers, there is no float branch, and a
  predicate is only a mask when `and`/`shl`/`shr` can reach it.
- **Conversions cross the bank with one GP side each.** `fcld`/`fclsd` read `rs` and write
  `fd`; `fcdl`/`fcdls` read `fs` and write `rd`. `fcld` reads its input as *unsigned*, so
  `0xFFFF_FFFF_FFFF_FFFF` converts to 1.8e19 rather than −1; `fclsd` is the signed form.
- **`b` in `fmbrf`/`fmbfr` means all 64 bits**, not a bit count and not a boolean: the whole
  register, with no NaN-boxing, no zeroed upper half and no undefined lane, because both
  banks are exactly 64 bits wide.

Truncation, not rounding: `fcdl`/`fcdls` round toward zero. Out-of-range and NaN saturate
rather than trap: NaN → 0, negatives → 0 for `fcdl`, ±∞ and overflow → the end of the type.

NaN is canonical: every arithmetic result that is NaN is stored as
`0x7FF8_0000_0000_0000`, so a hand-written NaN payload does not survive an operation —
though it survives `fmbrf`, `fmbfr`, `fmov`, `rmf` and `wmf` intact. IEEE comparison rules
apply: a NaN compares false to everything, itself included, so `feq`, `flt` and `fle` all
answer 0 for it. There is no unordered result to test, so a hand-rolled `>=` built as
`flt; not` answers 1 for a NaN — IEEE says false — and `feq; not` is exactly `!=`, which is
true for a NaN and cannot be told apart from a real difference.

Arithmetic rounds to nearest, ties to even, with no way to change it. There is no float
immediate and no pseudo-instruction for one: load a `#d64` constant with `rmf` (§9.3), or
build the bits in a GP register and move them in with `fmbrf`.

### 6.7 Compare — `rd, rs1, rs2`

Three registers: two sources read and left alone, one separate destination written. The
result is a full-width `−1`, `0` or `+1`.

| Opcode | Mnemonic            | Compares the bits as |
| ------ | ------------------- | -------------------- |
| `0x69` | `cmp rd, rs1, rs2`  | `u64`                |
| `0x6A` | `cmps rd, rs1, rs2` | `i64`                |
| `0x6B` | `fcmp rd, fs1, fs2` | `f64`                |

`−1` is also a mask: `cmp r1, r2, r3` followed by `shrsi r1, #63` leaves all ones exactly
when `r2 < r3`, which is how a branchless select is written with no `cmov`. The sign of the
result is what makes each outcome testable in one instruction — `jlz` for less, `jez` for
equal, `jgz` for greater — instead of comparing twice.

Signedness is the reason there are three: `<` written as a wrapping `sub` plus a branch is
*wrong* where the difference crosses the sign bit — unsigned `0 < 0x8000_0000_0000_0001` and
signed `i64::MIN < 1` both compute a positive difference. Equality was always safe, so `sub`
plus `jez` is still exact and needs no compare.

There is no compare-with-immediate: a constant costs an `ldi` into a scratch register, or one
register held for the length of a loop. None of the three can trap.

`fcmp` is the exception to the IEEE rules in §6.6: it tests float equality first, so `+0.0`
and `−0.0` compare equal, and otherwise orders by the host's total order, which puts a
positive NaN above `+inf` — and below `−inf` when the NaN's sign bit is set. So `fcmp; jgz`
is true for a NaN where `flt`, `fle` and `feq` all answer 0, and it is the only float
instruction whose answer depends on a NaN payload.

### 6.8 Link register operations

| Opcode | Mnemonic      | Effect                                                |
| ------ | ------------- | ----------------------------------------------------- |
| `0xE0` | `llr rs`      | `LR = rs` (load LR **from** a register)               |
| `0xE1` | `slr rd`      | `rd = LR` (store LR **into** a register)              |
| `0xE2` | `rlr memop17` | `LR = mem64`                                          |
| `0xE3` | `wlr memop17` | `mem64 = LR`                                          |

`rlr`/`wlr` take the same brackets, flags and spellings as the memory ops but with a 17-bit
byte count, because they have no destination register to spend — `LR` is the destination.
These four are the only instructions that move `LR` other than the linking jumps and `rtl`.

### 6.9 Register jumps, single-register and zero-operand ops

| Opcode | Mnemonic   | Effect                                                          |
| ------ | ---------- | --------------------------------------------------------------- |
| `0x40` | `jtr rs`   | `PC = rs`; no link, no register written                          |
| `0x41` | `jlr rs`   | `LR = PC + 4`, then `PC = rs`                                    |
| `0xF0` | `zero rd`  | `rd = 0`                                                        |
| `0xF1` | `not rd`   | `rd = !rd`                                                      |
| `0xF2` | `lpc rd, #imm` | `rd = PC + imm`, wrapping; `lpc rd` is the alias for `#0`   |
| `0xF3` | `rtl`      | `PC = LR`, `LR = 0`; traps `JumpLinkEmpty` when `LR == 0`        |
| `0xFE` | `nop`      | `PC += 4`, nothing else                                         |
| `0xFF` | `hlt`      | stop the run                                                    |

`lpc` is the only instruction that reads `PC`, and it adds a signed byte offset to it, so
`lpc rd` (offset 0) yields the address of that word and `lpc rd, #(somewhere - $)` yields
another one — this is the position-independent address, obtained without being handed a
label. Nothing is dereferenced or checked: an unaligned or unmapped result is just a number
until something fetches or accesses it.

### 6.10 Opcode map

Assigned: 74 of 256.

```
0x01 ldi   0x02 addi  0x03 subi  0x04 muli  0x05 divi
0x06 shli  0x07 shri  0x08 shrsi
0x09 andi  0x0A ori   0x0B xori   0x0C sxtw  0x0D uxtw
0x20 jez   0x21 jnz   0x22 jgz   0x23 jlz   0x24 jmp   0x25 jlw
0x30 rmb   0x31 rmbs  0x32 rmh   0x33 rmhs  0x34 rmw   0x35 rmws
0x36 rmd   0x37 wmb   0x38 wmh   0x39 wmw   0x3A wmd
0x3B rmf   0x3C wmf
0x40 jtr   0x41 jlr
0x51 mov   0x52 and   0x53 or    0x54 xor
0x55 shl   0x56 shr   0x57 shrs  0x58 add   0x59 sub
0x5A mul   0x5B muls  0x5C div   0x5D divs
0x5E fcld  0x5F fclsd 0x60 fcdl  0x61 fcdls 0x62 feq
0x63 flt   0x64 fle   0x65 fadd  0x66 fsub  0x67 fmul  0x68 fdiv
0x69 cmp   0x6A cmps  0x6B fcmp
0x6C fmov  0x6D fmbrf 0x6E fmbfr
0xE0 llr   0xE1 slr   0xE2 rlr   0xE3 wlr
0xF0 zero  0xF1 not   0xF2 lpc   0xF3 rtl   0xFE nop   0xFF hlt
```

Everything else is unassigned and traps `IllegalInstruction`. `0x00` is deliberately
unassigned — a zero word is a bug, not a no-op, which is why `nop` sits next to `hlt` at
`0xFE`. `0x50` is free (it was `lda`; `mov` took `0x51`), `0x0E`–`0x1F`, `0x26`–`0x2F`,
`0x3D`–`0x3F`, `0x42`–`0x4F` and `0x6F`–`0xDF` are empty, and `0xF4`–`0xFD` belonged to a
retired control-flow layout, so a stale image fails instead of executing as something else.

### 6.11 Semantics that bite

- **Signedness is per instruction.** `jgz`, `jlz`, `shrs`, `shrsi`, `sxtw`, `muls`, `divs`,
  `divi` and `cmps` read the same bits as `i64`; everything else is unsigned or wrapping. `ldi r1, #-1`
  then `sub r1, r2` leaves bits that `jgz` calls negative.
- **Ordering has an instruction; equality does not need one.** `cmp`/`cmps`/`fcmp` write
  −1/0/+1 (§6.7), and `−1` doubles as a mask. `sub` plus `jez` is still exact for equality
  under wrapping, which is why the bundled examples never missed a compare. `fcmp` is not
  IEEE: it orders NaNs instead of answering 0 for them.
- **Arithmetic wraps, silently.** No flags, no overflow trap. Detect overflow by comparing
  before and after, or widen with `mul` before truncating.
- **Immediates alias past their signed maximum.** `ldi r1, #0x40000` is −262,144. Only above
  `0x7FFFF` is a literal an assembly error. The memory operand is the same one field lower:
  `#0x800` is −2,048, and the ruleset's window assertion is **disabled**, so an
  out-of-window byte count silently wraps instead of failing.
- **Shift counts above 63 trap**, they are not masked. Counts are `u64`, so a negative count
  is unrepresentable — but a large immediate is encodable and traps at run time.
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
- **The float bank is separate, and its shapes are not uniform.** `fadd`/`fsub`/`fmul`/
  `fdiv` are two-address in `fd`, the compares read two f registers and write a GP register,
  and the boundary is crossed only by name: `fcld`/`fclsd` convert in, `fcdl`/`fcdls` convert
  out, `fmbrf`/`fmbfr` move bits, `fmov` copies inside the bank. Nothing reinterprets
  silently, so no integer bits become a number without an instruction that says "convert".
- **No float trap ever fires, and NaN is canonical.** `fdiv` by zero gives ±∞ (NaN for
  `0/0`) where `divi` gives 0, float→int saturates (NaN → 0) instead of trapping, and every
  arithmetic NaN is rewritten to `0x7FF8_0000_0000_0000` — a payload survives only the
  instructions that move bits.

## 7. Memory map

Addresses are 64-bit and region-tagged: bits 63..56 select the region, the low 56 bits are
the offset inside it.

| Tag  | Region | Size                       | Behaviour                                               | Executable |
| ---- | ------ | -------------------------- | ------------------------------------------------------- | ---------- |
| 0x00 | ROM    | 64 MiB                     | image at offset 0; **stores trap `BusFault`**           | yes        |
| 0x01 | RAM    | 256 MiB                    | read/write                                              | yes        |
| 0x02 | MMIO   | device slots               | slot in bits 55..48, device offset in the low 48 bits   | no         |
| 0xFF | RNG    | two 64-bit ports           | offsets 0 (host) and 8 (seeded); **stores trap**        | no         |
| else | —      | —                          | `BusFault` on any load or store                         | no         |

Handy constants:

```
ROM  base   0x0000_0000_0000_0000     image loaded at offset 0; labels are offsets
RAM  base   0x0100_0000_0000_0000
RAM  last   0x0100_0000_0FFF_FFFF     (256 MiB)
r31 initial 0x0100_0000_1000_0000     one past RAM: the empty-stack mark
MMIO base   0x0200_0000_0000_0000     slot 0, offset 0 = stdout character register
RNG  host   0xFF00_0000_0000_0000     offset 0: host entropy, no seed
RNG  prng   0xFF00_0000_0000_0008     offset 8: the machine's PRNG, `--seed N`
```

- **Only ROM and RAM execute.** Executability is the region tag, not the contents: `PC` at
  or above `0x0200_0000_0000_0000` traps `NoExecuteAddress` **before** the word is read, so
  nothing is fetched, no device is called and no entropy is drawn. MMIO and `0xFF` are
  therefore data-only, and a `jtr` into them cannot run whatever the bytes would decode to.
  This gate is the one check that runs ahead of the alignment rule of §7.2: a `PC` that is
  both out of region and misaligned reports `NoExecuteAddress`.
- **A label is a ROM offset**, i.e. an address with tag 0, so `ldi #msg` produces a value the
  memory ops accept directly. That only works while the address fits 19 signed bits, so a
  label must sit below **256 KiB** — still far more than any image in this tree uses, but a
  hard ceiling that a large image would hit before anything else does.
- **RAM addresses are not loadable by `ldi`** — the tag byte is above the immediate window.
  Build them: `ldi r0, #2; shli r0, #56` for MMIO, or read a `#d64` constant out of ROM
  (§9.3).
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
| `rmd`/`wmd`, `rmf`/`wmf`, `rlr`/`wlr` | 8 | multiple of 8 |

The check runs **before** the region is dispatched, so a misaligned store to ROM is
`MisalignedAccess`, not `BusFault`. Because fetch is a 4-byte read, a jump to an address that
is not a multiple of 4 is accepted by the jump and traps on the *next* step, with the jump
already taken. For a fetch this is the second check, not the first: executability (§7) is
decided ahead of it, so a misaligned `PC` above `0x0200_0000_0000_0000` reports
`NoExecuteAddress` instead. Nothing checks alignment at assembly time; `#align` is
discipline (§9.4).

### 7.3 The random source

Region `0xFF` is the one region that is not memory. It answers two addresses, both of them
64-bit ports, and both draw on every read:

| Port     | Source                        | Seed                 |
| -------- | ----------------------------- | -------------------- |
| offset 0 | host OS entropy (`getrandom`) | none                 |
| offset 8 | the machine's own SplitMix64  | `--seed N`, or host  |

The ISA's four read widths all work at either port, and the width decides how many bytes
come back:

| Access                       | Result                                               |
| ---------------------------- | ---------------------------------------------------- |
| `rmb rN, [r24]`              | 1 fresh byte, zero-extended into the register         |
| `rmh`, `rmhs`                | 2 fresh bytes                                        |
| `rmw`, `rmws`                | 4 fresh bytes                                        |
| `rmd`                        | 8 fresh bytes                                        |
| any store, any width         | `BusFault`                                           |
| a load at offset ∉ {0, 8}    | `OutOfBoundAccess` (a misaligned load traps first)   |
| a fetch (`jtr`/`jlw` there)  | `NoExecuteAddress` — decided before anything is read |

Reads **draw**, they do not address. Two `rmd`s at the same port do not agree, and the low
byte of a `rmd` shares nothing with an `rmb` taken at the same address — each access is its
own draw. A random value worth keeping has to be moved into a register or RAM, and a value
worth repeating has to come from offset 8 with the seed pinned.

**Offset 0 has no seed.** It is the OS pool behind `getrandom`, so no program that reads it
can be reproduced run to run. That is the port whose value is that it cannot be guessed.

**Offset 8 is the machine's own stream.** `Memory` owns a SplitMix64, seeded when the VM boots
and advanced by every read there. `--seed N` fixes that seed:

```sh
artvm run game.artim --seed 4321
artvm asm game.asm --run --seed 4321
```

Without the flag the seed is drawn from the host, so the default is unreproducible until one
is passed. Two runs with the same `--seed` draw the same sequence; nothing else in the VM
varies between runs.

Building the address is the usual two steps, since the tag byte is above `ldi`'s window
(§9.3), plus an immediate to reach the second port:

```asm
    ldi r24, #-1                ; 0xFFFF_FFFF_FFFF_FFFF
    shli r24, #56               ; r24 = 0xFF00_0000_0000_0000, offset 0
    addi r24, #8                ; r24 = 0xFF00_0000_0000_0008, offset 8
```

When the host call fails — a sandbox that filters `getrandom`, a kernel before the pool is
initialised — the read traps `IOFault` instead of returning bytes. Nothing recovers, as
with every other trap. A failure to draw the boot seed happens outside the VM, in `main`,
and is an ordinary exit-1 message rather than a trap.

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
    ldi r9, #1
    wmb r9, [r3, #1]    ; write 1 to the mode register; r3 is left alone
```

**Reading the length** (8-byte LE) and computing the one-past-the-end address:

```asm
    rmd r7, [r3, #8]    ; r7 = file length; r3 is left alone
    add r7, r2          ; r7 = data base + length
```

**Walking bytes**, one instruction per byte:

```asm
    rmb r6, [r8], #1    ; r6 = *cursor, then cursor += 1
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

`ldi` reaches only 19 signed bits. For anything wider, build it with the immediate shifts or
read it from a `#d64` table:

```asm
    ldi r5, #2                  ; region tag 0x02
    shli r5, #56                ; r5 = 0x0200_0000_0000_0000
```

```asm
#align 64                       ; 64 bits = 8 bytes
addrs:
    #d64 $le(0x0201_0000_0000_0000`64)
    #d64 $le(0x0201_1000_0000_0000`64)
```

```asm
    ldi r14, #addrs             ; ROM offset, fits in 19 bits
    rmd r5, [r14], #8           ; r5 = first constant, r14 += 8
    rmd r6, [r14]               ; r6 = second constant
```

Useful idioms:

| Want              | Do                                                        |
| ----------------- | --------------------------------------------------------- |
| all ones          | `ldi r1, #-1`                                             |
| `0xFFFF_FFFF`     | `ldi r1, #-1` then `shri r1, #32`                         |
| any small negative| `ldi rN, #-n`; immediates sign-extend, so `addi rN, #-1` decrements |
| a region base     | `ldi rN, #tag` then `shli rN, #56`                        |
| RAM base + offset | build the base once, then `addi rN, #offset` or `[rN, #offset]` |

A float literal comes in the same way, because there is no float immediate: write the
`f64` bit pattern as a `#d64` (`1.0` is `0x3FF0_0000_0000_0000`, `−2.5` is
`0xC004_0000_0000_0000`) and `rmf` it, or build the pattern with integer ops and `fmbrf` it
into an f register for `fadd`/`fmul`/… and the compares.

### 9.4 Alignment

`#align` counts **bits**, not bytes: on this 8-bit bank, `#align 32` pads to 4 bytes and
`#align 64` to 8. `#align 4` pads to half a byte and therefore does nothing — a silent
no-op. Unaligned data is not an assembly error; it is a `MisalignedAccess` at run time.

### 9.5 Macros

`#ruledef` with an `asm { … }` body expands inline — no call, no link, no runtime cost:

```asm
#ruledef {
    basedef {r: reg}, {hi: u32} => asm {
        ldi {r}, #{hi}
        shli {r}, #48
    }
}

    basedef r2, 0x201       ; ldi r2, #0x201 / shli r2, #48
```

`#{…}` is a substitution, not an expression: `#{v + 4}` does not parse, so compute at the
call site (`load32 r3, table+2`).

No macros ship in the ruleset itself. The former `sxtw`/`uxtw` macros are now real
instructions at `0x0C` and `0x0D` (one word and one cycle each instead of two); they are
worth writing where the upper 32 bits are observed (division, a signed 32-bit compare, an
arithmetic 32-bit shift, a branch on bit 31) and wasted after `add`, `sub`, `and`, `or`,
`xor` or `mul`, which already leave the low 32 bits correct under mod 2^32 arithmetic.
Getting the extension into a *different* register still costs one `mov` more.

Mnemonics are case-insensitive to `customasm`, but everything in this tree is lowercase so
that case never has to distinguish an instruction from a macro.

### 9.6 What the assembler will not do

- **Align code or data for you.** `#align` is yours to place, and counts bits.
- **Check that a jump target is word-aligned.** `(target - $) / 4` truncates, so an
  unaligned label silently assembles a jump into the middle of a word, which the next fetch
  then traps on.
- **Widen an immediate.** `ldi r1, #0x80000` is `argument is out of range for type i19`,
  never a truncation. Values from `0x40000` to `0x7FFFF` assemble and become negative.
- **Enforce the memory windows.** The `$assert` was removed during v0 testing, so
  `[r5], #0x800` assembles and means −2,048, and the 17-bit LR forms wrap at ±65,536 with no
  diagnostic at all.
- **Provide pseudo-instructions, a stack, register allocation, or a 64-bit load.** What you
  write is what the machine gets; the ruleset has no macros of its own.

---

## 10. Debugging

### 10.1 Reading the dump

```
CPU State | PC: 0x00000020 (32) | LR: 0x0000000000000000 | Cycles: 66
 R0 : 0x0200000000000000 | R1 : 0x0000000000000038 | ...
```

- `PC` is decimal and hex, because it is the number you compare against labels and dumps.
- `LR` sits next to `PC`: `LR: 0` on a return names the missing link without decoding an
  instruction.
- The registers come in two banks, `R0`–`R31` then `F0`–`F31`, printed to `u64` bits either
  way. The excerpts above are trimmed to the bank the program used; `F` reads all zero until
  something touches the float bank.
- `Cycles` is how many instructions the run retired, branches and `hlt` included. It is the
  `-c` budget's consumption, not a wall-clock measure, and the counter resets on every
  `run` call. An instruction that traps is fetched but not counted, so on a fault the number
  says how much of the program completed.
- Every register is 64-bit hex. Negative values wear their two's-complement form, so `-1`
  reads `0xffffffffffffffff`. There is no accumulator column, because there is no
  accumulator.
- A run that ends on something other than `hlt` — a trap or the budget — exits non-zero and
  prints a `VM Error ->` line on stderr; the dump still shows how far it got.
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
| `argument is out of range for type i19`                      | literal wider than 19 signed bits; build it at run time              |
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

One instruction is one tick, branches and `hlt` included: there is no per-instruction cost
model, so the cycle count *is* the instruction count. The state dump reports it as
`Cycles`, which is the number of instructions the run retired. `hlt` counts as one, and an
instruction that traps counts as none, so a faulted run shows how far it got.

The number is per run: `run` re-arms it alongside the `-c` budget, so two calls report two
counts. Bisecting `-c` gives the same number -- the smallest `N` that completes -- but it is
no longer necessary.

### 10.5 Debug recipes

- **Inspect the loaded state:** `artvm run prog.artim -c 0` executes nothing and dumps
  `PC: 0`, `Cycles: 0`. Useful when you suspect the image itself.
- **Cut a run short:** `-c N` with a small `N`, then read the dump. This is the only
  breakpoint the toolchain has.
- **Report through registers:** `validation.asm` writes a code to `r30` and halts; the dump
  is the assertion. Copy that convention: `ldi r30, #code; hlt`.
- **Check yourself from inside the program:** `call.asm` prints one letter per passing check
  and `!` plus the failing letter otherwise, so a run produces `123456789AB` or names the
  break point.
- **Diff stdout:** the banner is line 1, so `tail -n +2` strips it.

---

## 11. Bundled examples

All four live in `asm/examples/`, ported to v2 and with headers that state what a run must
produce.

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

`tests/cli.rs` covers the other half of an example's contract: it runs `validation.asm`
through `artvm asm --run` and asserts the pass marker in the dump, `r30 = 0x7FFF`, on a
successful exit. The exit status already proves the run reached `hlt` (a trap or the budget
exits non-zero), but a failed test also ends in `hlt` and exits 0, so the marker is the
signal.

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
  in ROM read with `rmf`, or bits moved in with `fmbrf`.
- **No 64-bit immediate and no pseudo-instructions.** Build wide constants by hand.
- **No compare-with-immediate** (`cmpi`/`cmpsi`). The three compares are register-only, so a
  constant costs an `ldi` into a scratch register first.
- **No assembly-time alignment or jump-target checks.**
- **No disassembler, no debugger, no breakpoints.** `-c` and the final dump are the surface.
- **No programmatic cycle count.** `run` returns `()` and `CpuState::cycles` is private, so a
  harness can only read the count out of the dump; returning it from `run` is still open.
- **A trap carries no `PC` or offending word.** The dump is the only location clue.
- **One link register**, no stack instruction, no depth checking.
- **RAM (256 MiB) and ROM (64 MiB) are fixed in `main`.** No flag changes them.
- **Device set is fixed:** stdout plus file mappers. No timer, no network. The random
  port in region `0xFF` is not a device — it needs no slot; offset 8 does hold state, a
  PRNG seeded at boot.
- **No seed for offset 0.** The host port in region `0xFF` cannot be reproduced and
  `--seed` does not reach it; offset 8 is the seeded one (§7.3).
- **A zero word is illegal on purpose**, so cleared memory is never executable.

---

## License

AGPL-3.0-only for the VM; `src/instruction.rs` and `asm/artisa.ruleset.asm` (the ISA itself)
are MPL-2.0. See `LICENSE` and `LICENSES/`.
