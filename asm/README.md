# ArtISA — developer documentation

> **Stale during the v2 port.** The encoding below describes ArtISA **v0**, which is what
> `main` runs. The v2 port gives every instruction an explicit destination, collapses
> `lda`/`sta` into `mov rd, rs`, and narrows the immediate fields to pay for it — 24 to 19
> bits for immediates, 17 to 12 for memory offsets. `FUTURE.md` at the repository root is the
> design record for that work. On this branch `src/instruction.rs` is the ground truth and
> `artisa.ruleset.asm` is transcribed from it afterwards, never ahead of it.

The ISA itself: encoding, instruction semantics, memory model, control flow, and how
to write and assemble it. For the VM's Rust internals, the CLI and the project's
history, see the [root README](../README.md).

Three files are normative, in this order:

| File                     | What it settles                                                     |
| ------------------------ | ------------------------------------------------------------------- |
| `src/instruction.rs`     | the ISA (module docs), the `Instruction` enum, `decode`             |
| `src/cpu.rs`             | what each instruction *does* — `step` is the referee for semantics  |
| `asm/artisa.ruleset.asm` | the assembler's copy of the opcode table: mnemonics and encodings    |

`artisa.ruleset.asm` and `instruction.rs` must agree bit for bit. When one changes, the other
changes with it, and a stale image does not produce a wrong answer by accident — it
decodes to a different instruction, because `decode` is what the VM actually consults.

---

## 1. Machine model

| State    | Width | Notes                                                              |
| -------- | ----- | ------------------------------------------------------------------ |
| `ACC`    | 64    | the accumulator: every ALU result lands here, and it is implicit    |
| `r0`–`r31` | 64  | general purpose; the only operands instructions can name            |
| `PC`     | 64    | address of the instruction *being executed*, not the next one       |
| `LR`     | 64    | link register: 0 when empty, `jlw`/`jlr` write `PC + 4`, `rtl` clears it |
| `it`     | 64    | instruction budget for the run; no instruction can read or write it |
| halted   | 1     | set by `hlt`, cleared by the driver before a run                    |

All of it is plain `u64`. There is no flags register, no status word, no exception
mode and **no stack pointer**: signedness is a property of individual instructions
(§4), and faults end the run.

`r31` is not special. `Cpu::new` seeds it with one past the end of RAM, and that is
the entire extent of the machine's opinion about stacks — an address register that
starts where a descending stack would begin. A stack exists because a program keeps
one in a register and moves it with the memory instructions, which is what `wlr`/
`rlr` and their pre/post flag are for (§3, §6). Nothing checks the depth, nothing
reserves the space, and a program's stack and its data share RAM with the machine
having no opinion about which wins.

`ACC` is the destination of almost everything and the implicit first operand of most ALU
ops, so most instructions are 2-address with `ACC` fixed. The float compares at the end of
the register block are the exception: they read two registers and only write `ACC`.

```
lda r3      ; ACC = r3
add r5      ; ACC = ACC + r5
sta r3      ; r3 = ACC
```

Arithmetic is 64-bit and there is no narrower mode. Code that needs 32-bit wraparound
(ChaCha20, everywhere) masks after each add: `add rX` then `and rMask`, with `rMask`
holding `0xFFFF_FFFF` — two operands below 2³² cannot overflow 64 bits, so the mask *is*
the mod-2³² reduction.

---

## 2. Encoding

Instructions are 32-bit words, stored little-endian, fetched as a 4-byte read at `PC`.
The top 8 bits are always the opcode; the remaining 24 bits are one of five shapes.

```
R-type           31      24 23   19 18                          0
                 +---------+-------+-----------------------------+
                 | opcode  |  Rs1  |  0 ... 0  (19 bits, unused)  |
                 +---------+-------+-----------------------------+

R2-type  (mul, muls, div, divs, feq, flt, fle)
                 31      24 23   19 18   14 13                    0
                 +---------+-------+-------+----------------------+
                 | opcode  |  Rs1  |  Rs2  |  0 ... 0 (14 unused) |
                 +---------+-------+-------+----------------------+

I-type           31      24 23                                 0
                 +---------+------------------------------------+
                 | opcode  |  imm24: signed, sign-extended to 64 |
                 +---------+------------------------------------+

memory op        31      24 23   19 18 17 16                   0
                 +---------+-------+---+---+--------------------+
                 | opcode  |  Rs1  | p | w | imm17: signed byte |
                 |         |       |   |   | count for Rs1      |
                 +---------+-------+---+---+--------------------+
                                     ^   ^ pre/post, writeback

zero-operand     31      24 23                                 0
                 +---------+------------------------------------+
                 | opcode  |  0 ... 0  (24 bits, unused)        |
                 +---------+------------------------------------+
```

`Rs1` is a 5-bit register index, so `r0`–`r31` only; the decoder masks with `0x1F`, so a
register field can never name something that does not exist. `Rs2` is the same 5 bits one
field lower, at 18..14 — that is where a memory op keeps its two flags and the top of its
immediate, so the two shapes are not interchangeable even though both fit in 24 bits; the
opcode decides which shape a word is. 59 opcodes are assigned and 197 are free; `0x00`
is deliberately unassigned and traps — a zero word is a bug (an
unwritten table entry, a jump into cleared memory), and this machine reports it rather
than stepping over it. `nop` is at `0xFE`, next to `hlt`.

---

## 3. Instruction set

### Immediates — `I-type`, signed 24-bit

| Op  | Mnemonic | Encoding        | Semantics |
| --- | -------- | --------------- | --------- |
| 01  | `ldi`    | `01 imm24`      | `ACC = sext(imm)` |
| 02  | `addi`   | `02 imm24`      | `ACC = ACC + sext(imm)` (wrapping) |
| 03  | `subi`   | `03 imm24`      | `ACC = ACC − sext(imm)` (wrapping) |
| 04  | `muli`   | `04 imm24`      | `ACC = ACC × sext(imm)` (wrapping, low 64 bits) |
| 05  | `divi`   | `05 imm24`      | `ACC = (i64)ACC ÷ (i64)imm`; **`imm == 0` gives 0** |

The instruction can express −8,388,608 … 8,388,607, and `ldi #-1` really is all ones
because the immediate is sign-extended.

**The assembler's window is wider than the instruction's, and that aliases.** customasm's
`{imm: i24}` accepts any literal whose bit pattern fits in 24 bits — −8,388,608 …
16,777,215 — and encodes the low 24 bits, which the VM then sign-extends. So
`ldi #0x800000` really is −8,388,608, and `ldi #0xFFFFFF` is **−1**, not 16,777,215: it
assembles to the same word as `ldi #-1`. Anything outside that window is refused with
"argument is out of range for type `i24`". Write negatives as negatives.

### Relative jumps — `I-type`, signed 24-bit **word** offset

| Op  | Mnemonic | Taken when | Links |
| --- | -------- | ---------- | ----- |
| 20  | `jez`    | `ACC == 0` | no |
| 21  | `jnz`    | `ACC != 0` | no |
| 22  | `jgz`    | `(i64)ACC > 0` | no |
| 23  | `jlz`    | `(i64)ACC < 0` | no |
| 24  | `jmp`    | always | no |
| 25  | `jlw`    | always | **yes**: `LR = PC + 4` |

Target = `PC + imm × 4`, where `PC` is the jump's *own* address (it still holds that while
the instruction runs). Reach is −8,388,608 … 8,388,607 words, about ±32 MiB. The assembler
computes the same expression from `$`, so neither side needs a bias, and a not-taken jump
is an ordinary fall-through to `PC + 4`.

`jgz`/`jlz` are the only signed tests. `ldi #-1` therefore reads as *less than zero* to
them while `jez`/`jnz` only look at the bits.

`jlw` is the whole of a leaf call: it writes the address of the word after itself into
`LR`, then branches. `rtl` is the return (§3, zero-operand). Neither touches `ACC`, so a
leaf can take its argument in `ACC` and hand its result back the same way.

### Memory — two flag bits and a 17-bit immediate

`Rs1` holds the **address**, not the data. Every one of these reaches memory through `Rs1`
and then applies `imm17` to `Rs1` — on the side of the access, and only if the writeback
bit says so. The two bits are `pre` (18) and `writeback` (17), and the three codes that
have a spelling are:

- **post** (`pre` 0, the default): access at `Rs1`, *then* `Rs1 += imm`. The decoder
  forces writeback on whenever `pre` is 0, so bit 17 is not consulted here.
- **pre** (`pre` 1, `writeback` 1, written with a trailing `!`): `Rs1 += imm`, *then*
  access at `Rs1`.
- **offset** (`pre` 1, `writeback` 0, written with a comma inside the brackets and no
  `!`): access at `Rs1 + imm` and leave `Rs1` alone. The `!` is the whole difference from
  pre: it is the bit that says the adjustment is written back, so `Instruction::wmd((r,
  true, false, imm))` is `[rN, #imm]` and `(r, true, true, imm)` is `[rN, #imm]!`.

The fourth bit pattern, `pre` 0 with writeback 0, cannot behave differently from post,
because the bit is forced on there; it is dead rather than missing.

| Op  | Mnemonic | Access |
| --- | -------- | ------ |
| 30  | `rmb`    | `ACC = zero_extend(u8[Rs1])` |
| 31  | `rmbs`   | `ACC = sign_extend(i8[Rs1])` |
| 32  | `rmh`    | `ACC = zero_extend(u16[Rs1])` |
| 33  | `rmhs`   | `ACC = sign_extend(i16[Rs1])` |
| 34  | `rmw`    | `ACC = zero_extend(u32[Rs1])` |
| 35  | `rmws`   | `ACC = sign_extend(i32[Rs1])` |
| 36  | `rmd`    | `ACC = u64[Rs1]` |
| 37  | `wmb`    | `u8[Rs1]  = ACC & 0xFF` |
| 38  | `wmh`    | `u16[Rs1] = ACC & 0xFFFF` |
| 39  | `wmw`    | `u32[Rs1] = ACC & 0xFFFF_FFFF` |
| 3A  | `wmd`    | `u64[Rs1] = ACC` |

Multi-byte accesses must be aligned to their own width or they trap `MisalignedAccess`
(§5). Loads never sign-extend unless the mnemonic ends in `S`; stores truncate.

The immediate is a *byte* count, not an index and not a scale: `rmd [r5], #1` walks by one
byte even though a double is eight wide, and the stride that matches the width is the
program's to state. Five spellings, and three of them are one word:

| Source | Flag | Meaning |
| ------ | ---- | ------- |
| `rmd r21` | post | alias for `rmd [r21]`, kept so a plain access stays terse |
| `rmd [r21]` | post | access at r21, move nothing |
| `rmd [r21], #8` | post | access at r21, then `r21 += 8` |
| `rmd [r21, #-8]!` | pre | `r21 -= 8`, then access at r21 |
| `rmd [r21, #8]` | offset | access at r21 + 8, leave r21 alone |

The brackets and the `!` are the assembler's spelling, borrowed from ARM64's
`[sp, #-16]!` / `[sp], #16`; `!` sets both flag bits, and the post forms leave bit 17 at
0. This is the instruction pair that makes a stack cheap:

```
        wlr [r31, #-8]!         ; push: r31 -= 8, then mem[r31] = LR
        rlr [r31], #8           ; pop:  LR = mem[r31], then r31 += 8
```

### Register-based control flow — `R-type`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 40  | `jtr`    | jump to the byte address in `Rs1`; no link |
| 41  | `jlr`    | `LR = PC + 4`, then jump to the byte address in `Rs1` |

The target comes from a register, so **neither touches `ACC`** — an argument can ride in
and a result can ride out. `jlr` is a call to a target computed at runtime (a jump table,
a handler, a frame-relative return); `jtr` is the same jump without the link.

Neither validates its target: a misaligned or non-executable address is caught by the next
fetch, one instruction later, with `LR` already written — `MisalignedAccess`, or
`NoExecuteAddress` for anything at or above `0x0200_0000_0000_0000`. `jlr` overwrites `LR`
unconditionally, so a routine entered this way that calls anything must save `LR` first.

```
        ldi #routine            ; the target has to live in a register
        sta r2
        jlr r2                  ; LR = PC+4, jump
```

### Register ALU and transfers — `R-type`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 50  | `lda`    | `ACC = Rs1` |
| 51  | `sta`    | `Rs1 = ACC` |
| 52  | `and`    | `ACC &= Rs1` |
| 53  | `or`     | `ACC = ACC or Rs1` |
| 54  | `xor`    | `ACC ^= Rs1` |
| 55  | `shl`    | `ACC <<= Rs1` (count > 63 traps `IllegalOperand`) |
| 56  | `shr`    | `ACC >>= Rs1`, logical |
| 57  | `shrs`   | `ACC = (i64)ACC >> Rs1`, arithmetic (count > 63 traps) |
| 58  | `add`    | `ACC = ACC + Rs1` (wrapping) |
| 59  | `sub`    | `ACC = ACC − Rs1` (wrapping) |
| 5A  | `mul`    | 128-bit product: `ACC = low`, **`Rs2 = high`** |
| 5B  | `muls`   | signed 128-bit product: `ACC = low`, **`Rs2 = high`** |
| 5C  | `div`    | `ACC = ACC ÷ Rs1`, **`Rs2 = ACC mod Rs1`**; `Rs1 == 0` → both 0 |
| 5D  | `divs`   | signed: `ACC = quotient`, **`Rs2 = remainder`**; `Rs1 == 0` → both 0 |

Shift counts travel in a register, so a shift constant costs a register and two
instructions (`ldi #16; sta r1` … `shl r1`).

The last four are the only mnemonics here spelled with two registers, because they are the
only ones with two results. `Rs1` is the operand and is left alone; `Rs2` is where the
second result lands, so it is destroyed. A loop that divides by a fixed register can now
keep that register across iterations — that is the whole point of the second field.

`Rs1` and `Rs2` may name the same register. `mul r11, r11` is not an error: `Rs1` is read
before `Rs2` is written, so `r11` ends up holding the high half or the remainder, which is
what this instruction always did before `Rs2` existed. The one-register spelling
`mul r11` is that same word — the assembler writes `Rs1` into both fields — so sources
written against the old form still assemble. Old **images** do not: a `mul r11` word
emitted by the previous ruleset has `Rs2 = r0` in those bits, and the VM now writes `r0`,
so rebuild rather than trust anything already assembled.

### Floating point — `R-type` (one register) and `R2-type` (two)

A float is not a new storage class. An `f64` is 8 bytes of bit pattern in an ordinary
register or in `ACC`, and `f64::from_bits` is the entire conversion between the two views:
there is no FP register file, no status word, no rounding-mode control and no FP trap.

| Op  | Mnemonic | Encoding     | Semantics |
| --- | -------- | ------------ | --------- |
| 5E  | `fcld`   | `5E rs1`     | `ACC = f64(unsigned Rs1)` |
| 5F  | `fclsd`  | `5F rs1`     | `ACC = f64(signed Rs1)` |
| 60  | `fcdl`   | `60 rs1`     | `ACC = u64(f64 bits in Rs1)`, truncated, saturating |
| 61  | `fcdls`  | `61 rs1`     | `ACC = i64(f64 bits in Rs1)`, truncated, saturating |
| 62  | `feq`    | `62 rs1 rs2` | `ACC = (f64(Rs1) == f64(Rs2))` as 1/0 |
| 63  | `flt`    | `63 rs1 rs2` | `ACC = (f64(Rs1) <  f64(Rs2))` as 1/0 |
| 64  | `fle`    | `64 rs1 rs2` | `ACC = (f64(Rs1) <= f64(Rs2))` as 1/0 |
| 65  | `fadd`   | `65 rs1`     | `ACC = f64(ACC) + f64(Rs1)` |
| 66  | `fsub`   | `66 rs1`     | `ACC = f64(ACC) − f64(Rs1)` |
| 67  | `fmul`   | `67 rs1`     | `ACC = f64(ACC) × f64(Rs1)` |
| 68  | `fdiv`   | `68 rs1`     | `ACC = f64(ACC) ÷ f64(Rs1)`; divisor `0` → ±∞, or NaN for `0/0` |

The four conversion and arithmetic mnemonics take one register and reuse the `R-type`
field; `feq`/`flt`/`fle` take two and reuse the `R2-type` field, exactly as `mul`/`div` do.
`Rs1` is read and left alone in every one of them, and `ACC` is always the destination.

Three things to keep straight, because the block is not uniform:

- **Arithmetic reads `ACC` as the left operand.** `fadd r1` is `ACC = ACC + r1`, with the
  bits on both sides reinterpreted as `f64`. Integer bits sitting in `ACC` are therefore a
  bit pattern, not a number — the ISA never converts implicitly.
- **The compares do not read `ACC`.** `feq r1, r2` tests `r1` against `r2` and overwrites
  `ACC` with 1 or 0. To compare what is in `ACC`, `sta` it to a register first.
- **Conversions source from a register, never from `ACC`.** `fcdl r1` converts the bits in
  `r1`; converting `ACC` costs `sta rN` first, and the result comes back in `ACC`.

Rounding is round-to-nearest, ties-to-even, with no control over it. Float → integer
truncates toward zero and saturates instead of trapping: NaN → 0, negatives → 0 for `fcdl`,
±∞ and overflow → the end of the type. Integer → float cannot fail. Every arithmetic result
that is NaN is written as the canonical `0x7FF8_0000_0000_0000` rather than carrying a
payload, and comparisons are IEEE — a NaN is false against everything, itself included, so
`feq`, `flt` and `fle` all answer 0 for it. There is no unordered result: `flt; not` (a
hand-rolled `>=`) answers 1 for a NaN where IEEE says false, and `feq; not` is exactly `!=`,
true for a NaN and indistinguishable there from a genuine difference. `fdiv` by zero is
±∞ / NaN, not the integer `divi`'s 0.

There is no float immediate: a literal is a `#d64` in ROM read with `rmd` (§7), or bits
built in a register.

### Link register ops — `R-type` (two of them) and the same memory operand

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| E0  | `llr`    | `LR = Rs1` |
| E1  | `slr`    | `Rs1 = LR` |
| E2  | `rlr`    | `LR = u64[Rs1]`, with the pre/post/writeback operand |
| E3  | `wlr`    | `u64[Rs1] = LR`, with the pre/post/writeback operand |

Read the mnemonics as load-LR and store-LR: `llr` loads `LR` *from* `Rs1`, `slr` stores
`LR` *into* `Rs1`. `Rs1` is the source of the first and the destination of the second.
`rlr`/`wlr` take the same `{Rs1, pre, writeback, imm17}` operand as the memory ops, and a
double needs an 8-aligned address.

These four exist for exactly one job: `LR` is a single slot, so a routine that calls
anything has to move its incoming link somewhere. `slr`/`llr` do it through a register,
which costs nothing and covers shallow nesting. `wlr`/`rlr` do it through memory, which
is what makes a real stack (§6).

```
        slr r30                 ; save the incoming link in a register
        jlw inner               ; this clobbers LR
        llr r30                 ; put it back
        rtl
```

### Zero-operand

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| F0  | `zero`   | `ACC = 0` |
| F1  | `not`    | `ACC = !ACC` |
| F2  | `lpc`    | `ACC = address of this lpc instruction` |
| F3  | `rtl`    | jump to `LR`, then `LR = 0`; `LR == 0` traps `JumpLinkEmpty` |
| FE  | `nop`    | `PC += 4` and nothing else |
| FF  | `hlt`    | stop; `PC` advances past it like any other instruction |

`lpc` is the only instruction that reads `PC`, and it yields its own address — the same
base the relative jumps count from, which is what makes position-independent code
possible (§6). `rtl` is the return half of `jlw` and `jlr`: it jumps to the byte address
in `LR` and then clears it, so one link buys exactly one return. 0x00 is unassigned, and
`0xF4`–`0xFD` are unassigned now too — they belonged to a previous
control-flow layout, and a source that still says `JTA` or `RET` fails to assemble rather
than building something else.

`nop` costs one word and one tick; it is what you leave behind when a patch removes an
instruction but not its slot.

---

## 4. Semantics that bite

- **Signedness is per instruction, not per register.** `jgz`, `jlz`, `shrs`, `muls`,
  `divs` and `divi` reinterpret the same bits as `i64`. Everything else is unsigned or
  wrapping. Adding `ldi #-1` then `sub` leaves bits that `jgz` reports as negative,
  because in two's complement they are.
- **Arithmetic wraps, silently.** `add`/`sub`/`mul` and the immediate forms have no
  overflow trap and no flags, so overflow detection is your code's job (compare before
  and after, or widen with `mul` before truncating).
- **Division by zero is 0, not a trap.** `div`/`divs` zero *both* `ACC` and `Rs2`; `divi`
  zeroes `ACC` only. `divs` also follows the host: `i64::MIN / -1` yields `i64::MIN`,
  remainder 0. Check the divisor yourself if either case matters. Floating point is the
  opposite: `fdiv` by zero gives ±∞, or NaN for `0/0`, and nothing traps.
- **The two-result ops destroy `Rs2`, not `Rs1`.** `mul`/`muls` write the high half of the
  product to `Rs2` and `div`/`divs` the remainder, leaving the operand intact. `divi` is
  the exception with nowhere to put a remainder and throws it away. Writing `Rs1` twice
  (`mul r11, r11`) is legal and reinstates the old clobber, which is what the one-register
  spelling assembles to.
- **A shift count above 63 traps** `IllegalOperand` — it is not masked and not saturated.
  Counts are `u64`, so a negative count is unrepresentable; `shrs` is what makes a value
  negative, not the count.
- **Only `rtl` can fail as a branch.** It tests `LR` against 0 before jumping, so an
  never-armed or already-spent link traps `JumpLinkEmpty`. Nothing else tests anything:
  `jtr`, `jlr` and `jlw` accept any target, and a bad one is caught by the next fetch,
  one instruction later. `jlr`/`jlw` also overwrite `LR` without looking at it, so a
  clobbered link is not a fault — it is a wrong jump on the next return.
- **The register is written before the access is attempted**, in the post and pre
  spellings above, and wrapping. A faulting load or store therefore leaves the pointer
  already moved, which is
  what the state dump after the trap shows. With `pre` that move is the only thing that
  happened; with `post` it is the access that failed and the pointer moved anyway. The
  third code, offset, never writes `Rs1` at all, so nothing has moved when it faults.
- **Immediate literals alias past the signed maximum.** `#`-immediates accept every bit
  pattern of their field, so `ldi #0xFFFFFF` is −1 and `ldi #0x800000` is −8,388,608. The
  memory operand is worse: `#0x1FFFF` is −1 and `#0x10000` is −65,536, and
  `artisa.ruleset.asm` asserts the window (−65,536 … 65,535) precisely because 17 bits is
  small enough to overrun by accident; the `i24` window is not asserted and is documented instead.
  Anything wider than a field has to be built at runtime (§7).
- **An instruction fetch is a 4-byte read at `PC`**, so a jump target that is not a
  multiple of 4 is `MisalignedAccess` on the *next* step, with the jump already taken.
- **`PC` is the current instruction, not the next.** Relative jumps count from it, `lpc`
  reads it, and the link written by `jlw`/`jlr` is `PC + 4`. Nothing anywhere compensates
  with `− 4`.
- **Floats have no trap and no second register file.** `fcdl`/`fcdls` saturate on NaN and
  overflow instead of trapping, every arithmetic NaN is rewritten to
  `0x7FF8_0000_0000_0000`, and every compare answers 0 for a NaN — so `flt; not`, a
  hand-rolled `>=`, answers 1 where IEEE says false. The storage class is still `u64`; only
  the instruction decides that the bits are an `f64`.
- **The float block is not uniform about `ACC`.** Arithmetic takes `ACC` as the left
  operand, the compares ignore it as an input, and the conversions read a register. A
  value only becomes a float where a float instruction says so; nothing converts on the
  way in or out.

---

## 5. Memory model

64-bit addresses, region-tagged in the top byte: bits 63..56 select the region, the low
56 bits are the offset inside it.

| Tag  | Region | Size            | Behaviour |
| ---- | ------ | --------------- | --------- |
| 0x00 | ROM    | 64 MiB          | the image is loaded at offset 0; **stores trap `BusFault`** |
| 0x01 | RAM    | 256 MiB (`main`) | read/write — `PC` may point into it |
| 0x02 | MMIO   | device slots    | slot = bits 55..48, device offset = low 48 bits |
| 0xFF | RNG    | one port        | offset 0 only: every read draws host entropy, stores trap |
| else | —      | —               | `BusFault` |

- **Only ROM and RAM are executable.** A fetch whose `PC` is at or above
  `0x0200_0000_0000_0000` — MMIO, `0xFF`, any unassigned tag — traps `NoExecuteAddress`
  before the word is read, so nothing is fetched, no device is called and no entropy is
  drawn. A `jtr` into those tags therefore cannot execute whatever the bytes would decode
  to.

- **A label is a ROM offset**, i.e. an address with tag 0, so `ldi #msg` produces a value
  the memory instructions accept directly.
- **RAM starts at `0x0100_0000_0000_0000`** and `r31` arrives holding one past its end
  (`0x0100_0000_1000_0000` with the 256 MiB `main` builds). That address traps
  `OutOfBoundAccess` on first touch — it is the first byte *past* the window — so a program
  that wants a stack either steps `r31` down once, or starts every frame with a `pre` push
  such as `wlr [r31, #-8]!`, which moves before it stores and therefore lands the first
  slot just inside RAM. Nothing checks the other end: a frame that walks below the RAM base
  is refused by `Memory`, so deep recursion dies as `BusFault` (the address wraps into ROM's
  tag) rather than as a stack-specific trap.
- **Alignment is per access width**, checked before the region is dispatched:
  `addr & (width − 1)` must be 0 for widths 1, 2, 4 and 8. A byte access can never trap
  this way. Because the check precedes dispatch, a misaligned store to ROM reports
  `MisalignedAccess`, not `BusFault`.
- **MMIO is device-dispatched.** Slot 0 is the `StdoutDevice`: a byte stored to offset 0
  of slot 0 — address `0x02_00_0000_0000_0000` — is printed as a character. Reads always
  trap `BusFault`, an access at or past the device's `size()` traps `OutOfBoundAccess` in
  `Memory` before the device is called, and an empty slot is `OutOfBoundAccess` too.
- **ROM is immutable, RAM is not**, which is the only reason self-modifying code works:
  stage instructions into RAM and `jtr` to them.
- **Region `0xFF` is a source, not storage.** Offset 0 is the only address it answers, at
  any width; each read draws fresh bytes from the host's OS entropy source, and a store
  there traps `BusFault` the way a store to ROM does. Reads draw rather than address, so two
  reads of the same address never agree and no sequence is reproducible.

---

## 6. Control flow

Five families, and only the first two share a unit and a base. Mixing them up is the most
common source of mystery jumps.

| Family            | Opcodes       | Unit  | Base                    | Target comes from     |
| ----------------- | ------------- | ----- | ----------------------- | --------------------- |
| relative          | `jez`–`jmp`   | words | the jump's own address  | instruction immediate |
| relative, linking | `jlw`         | words | the jump's own address  | instruction immediate |
| register          | `jtr`         | bytes | —                       | a register            |
| register, linking | `jlr`         | bytes | —                       | a register            |
| return            | `rtl`         | bytes | —                       | `LR`                  |

No jump takes its target from `ACC`. That is the deliberate part: the accumulator stays
free to carry an argument in and a result out, which is what the previous `JTA`/`JRA`
design could not do because it overwrote `ACC` with the return address.

### Call and return

There is one link register and no stack instruction, so a call is a choice of *where the
link goes* rather than a choice of instruction:

| Routine is… | Call | Save the incoming link | Return |
| ----------- | ---- | ---------------------- | ------ |
| a leaf (calls nothing) | `jlw f` / `jlr r2` | nothing to save | `rtl` |
| shallow-nested | `jlw f` / `jlr r2` | `slr r30`, restore with `llr r30` | `rtl` |
| arbitrarily nested | `jlw f` / `jlr r2` | `wlr [r31, #-8]!`, restore with `rlr [r31], #8` | `rtl` |

```
        ; leaf
        ldi #0x1234
        jlw putc                ; ACC carries the argument; LR = PC+4
putc:
        wmb [r0]                ; print it
        rtl                     ; back to the word after the jlw
```

```
        ; nested: the push is one instruction and does not touch ACC
outer:
        wlr [r31, #-8]!         ; r31 -= 8, then mem[r31] = LR
        ...
        jlw inner               ; clobbers LR, which is why the push exists
        ...
        rlr [r31], #8           ; LR = mem[r31], then r31 += 8
        rtl
```

Both halves of the frame are one instruction, and neither touches `ACC`, so an argument
or a result can still ride in the accumulator across the call. The `pre` flag does the
push: it moves `r31` before storing, which is exactly what makes `r31`'s initial
"one past the end of RAM" value usable as an empty-stack mark.

What the ISA does *not* do: check depth. An unbalanced pop reads a slot the stack never
wrote — zeros in a fresh RAM — and the `rtl` after it traps `JumpLinkEmpty`, which is the
same fault an empty `LR` produces, one instruction later. A push below the base of RAM is
refused by `Memory` as `BusFault`. Deep recursion is the programmer's bookkeeping, not the
machine's.

### Position independence

`lpc` is the only way to read `PC`, and its value is the address of the `lpc` itself — the
same base the relative jumps use. `lpc; subi #8` gives the word before the `lpc`,
`lpc; addi #12` the word after. There is no other way to learn an address without being
handed a label.

---

## 7. Loading constants and addresses

`ldi` can express 24 bits signed (−8,388,608 … 8,388,607). Anything wider is assembled:

```
; ACC = 0x0200_0000_0000_0000  (the StdoutDevice character register)
    ldi #56                 ; ACC = 56, a shift count
    sta r1
    ldi #2                  ; ACC = 2
    shl r1                  ; ACC = 2 << 56
```

or read out of a `#d64` blob, which costs three instructions and no register:

```
    ldi #dev_reg            ; label of the constant, aligned to 8
    sta r31
    rmd [r31]               ; ACC = 0x0200_0000_0000_0000
```

Cheap idioms worth remembering:

| Want | Do |
| ---- | -- |
| all ones | `ldi #-1` (sign extension) |
| `0xFFFF_FFFF` | `ldi #-1` then `shr` by a register holding 32 |
| any small negative | `ldi #-n` — immediates sign-extend, so `addi #-1` decrements |
| a 64-bit address | shift into place, or `rmd [r31]` a `#d64` from ROM |
| a float literal | `#d64` its bit pattern (`1.0` = `0x3FF0_0000_0000_0000`) and `rmd` it |
| `RAM base + off` | build the base once, `addi #off` (offsets are small and positive) |

---

## 8. Writing assembly with customasm

The toolchain is [customasm](https://github.com/hlorenzi/customasm) driven by
`asm/artisa.ruleset.asm`. It emits a flat binary with no header or metadata, and the VM copies
that whole file to ROM offset 0 — so a label is a byte offset into the image and doubles
as an address.

```sh
customasm asm/examples/stdout.asm              # writes stdout.bin next to the source
customasm foo.asm -f binary -o out.bin         # explicit form, same result
cargo run --release -- asm/examples/stdout.bin # run it
```

### File skeleton

```
; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; What this program computes, and what a run should produce: the dump register by
; register, the exact stdout bytes, or the trap it dies on.

#include "../artisa.ruleset.asm"   ; path is relative to this file

start:
    ldi #1
    hlt

; --- data ---
#align 32                       ; #align counts BITS: 32 bits = 4 bytes
table:
    #d32 $le(0x11223344`32)
```

### Directives and rules in `artisa.ruleset.asm`

| Rule | Effect |
| ---- | ------ |
| `#bankdef rom { #bits 8; #outp 0 }` | 8-bit output units from address 0: labels are byte offsets |
| ``#subruledef reg { r{n: u5} => n`5 }`` | `r0`–`r31` in the 5-bit field; `r32` is an assembly error |
| ``#subruledef memop`` | the five memory spellings: `rN`, `[rN]`, `[rN], #imm`, `[rN, #imm]`, `[rN, #imm]!` |
| ``ldi #{imm: i24} => $le(0x01`8 @ imm`24)`` | opcode then immediate, little-endian |
| ``jmp {target: u32} => offset = (target - $) / 4`` | word offset from `$`, via a `$assert`ed range |

`$` is the address of the instruction being assembled. Jumps are emitted as
`(target - $) / 4`, which is exactly what the VM computes at runtime, and the memory
operand is `(Rs1 << 19) | (pre << 18) | (wb << 17) | imm17`, which is exactly what
`decode_ri` splits.

### Things the assembler will not do for you

- **Align anything, or count in bytes.** Multi-byte values land wherever the location
  counter is. A word instruction after `#d8` starts on an odd offset unless you `#align 32`,
  and the fetch then traps `MisalignedAccess`. And `#align` counts **bits**, not bytes: on
  this 8-bit bank `#align 4` pads to half a byte and therefore does nothing, while 4 bytes
  is `#align 32` and 8 bytes is `#align 64`. A silent no-op is the failure mode to watch
  for, because whether the block happened to land aligned already depends on the length of
  the code above it. `#align` in the examples is discipline, not enforcement.
- **Check that a jump target is a multiple of 4.** `(target - $) / 4` truncates with
  integer division, so an unaligned label silently assembles a jump into the middle of a
  word — usually an `IllegalInstruction` or `MisalignedAccess` at the next fetch. Only the
  −8,388,608 … 8,388,607-word range is asserted.
- **Widen an immediate.** `ldi #0x01000000` is an error ("argument is out of range for type
  `i24`"), never a truncation; values between `0x800000` and `0xFFFFFF` assemble and turn
  negative, which §3 and §4 explain. The memory operand has the same trap one bit lower:
  its window is −65,536 … 65,535, and `artisa.ruleset.asm` asserts it, so
  `rmd [r5], #0x10000` is an assembly error rather than a silent `−65,536`.
- **Provide pseudo-instructions, a stack, or register allocation.** What you write is what
  the machine gets.

### Data

| Directive | Emits |
| --------- | ----- |
| `#d "text"` | one 8-bit unit per character, no terminator |
| `#d8 1, 2, 0` | bytes |
| `#d32 …` / `#d64 …` | 4- and 8-byte values, **most-significant byte first by default** |
| `#align 32` | pad to a multiple of 32 **bits** = 4 bytes (`#align 64` for 8) |
| `#assert(expr)` | fail the assembly when `expr` is false (used for alignment and sizes) |

**The endianness trap:** `#d32`/`#d64` emit big-endian, while the VM reads little-endian,
so every multi-byte literal is wrapped in `$le(...)` with a width suffix:

```
    #d32 $le(0x61707865`32)     ; stored 65 78 70 61, loaded as 0x61707865
    #d64 $le(0x0100000000000000`64)
```

Without `$le`, `#d32 0x04030201` stores `04 03 02 01` and `rmw` hands back `0x01020304` —
a byte-swapped value that still looks like data. Strings (`#d "…"`) need no wrapper, and
the same applies to a raw instruction word: `#d32 0xF8FF2F36` is the word `0x362FFFF8` on
the bus.

### Macros

`#ruledef` with an `asm { … }` body expands to several instructions inline — no call, no
link, no runtime cost:

```
#ruledef {
    load32 {r: reg}, {v: u32} => asm {
        ldi #{v}            ; #{capture} substitutes a number into an immediate
        sta {r}
    }
}

    load32 r3, 0x1000       ; expands to ldi #0x1000 / sta r3
    load32 r4, table+2      ; expressions are fine at the call site
```

Two limits, both verified against customasm 0.14: `#{…}` is a *substitution*, not an
expression — `#{v + 4}` does not parse, and `#{label}` is read as the name of a capture
that does not exist — so anything the macro cannot derive from its arguments is computed
at the call site. customasm itself matches mnemonics without regard to case — `ldi #1` and
`LDI #1` assemble the same word — but the convention here is lowercase throughout, so case
never has to distinguish an instruction from a macro and nobody reaches for Shift.

---

## 9. Faults

| Trap | Raised by |
| ---- | --------- |
| `IllegalInstruction` | an unassigned opcode (including `0x00`, and the retired `0xF4`–`0xFD`) |
| `IllegalOperand` | a shift count above 63 (also a malformed register index, unreachable via the assembler) |
| `JumpRelativeToBeyondAddress` | never, on the current path: `jump_relative_if` uses `checked_add_signed`, and the 24-bit offset cannot reach past a 64-bit address space |
| `JumpLinkEmpty` | `rtl` with `LR == 0`: no `jlw`/`jlr` has run, or the link was already spent |
| `OutOfBoundAccess` | past the end of ROM or RAM, past the last device slot, at/past a device's `size()`, or a `0xFF` offset other than 0 |
| `BusFault` | an unassigned region, a store into ROM or `0xFF`, or a device that refuses |
| `MisalignedAccess` | a load, store or instruction fetch off its width boundary |
| `NoExecuteAddress` | a fetch whose `PC` is at or above `0x0200_0000_0000_0000`: MMIO, `0xFF`, or an unassigned tag — decided before the word is read |
| `IOFault` | a host call the VM needs failed: file map/resize, or entropy for region `0xFF` |
| `MaxAllowedCycleExceeded` | the `-c` budget ran out |

Nothing recovers: the run ends, `main` prints the state dump, then the error on stderr,
and exits 1. `Trap` carries no `PC` and no offending word, so the dump is the only clue
about where it happened — which is why an example's header states the exact state a
failing run should reach.

---

## 10. Verifying a program

There is no test harness. The convention, and the only check the project has, is that
every example's header states what a run must produce, and the run is compared against it.
`call.asm` is the one file that checks itself: it compares links against labels it loaded
before the call and stack depths against the empty mark it recorded at startup, prints one
letter per passing check, and prints `!` plus the failing letter and halts — so a run must
produce `123456789AB`. That shape is worth copying for anything with more than a dump to
compare.

A trap ends the run, so a trap cannot be checked *inside* the program that dies of it: an
example that is supposed to trap documents the state it dies in, and that state is the
comparison. It needs an image of its own, because nothing after a trap executes.

```sh
customasm asm/examples/foo.asm
cargo run --release -- asm/examples/foo.bin      # dump + stdout
```

- **Golden dump**: run and diff the register lines against the header.
- **Golden stdout**: diff the printed lines; `main` prints its banner first, so pick the
  right lines (`sed -n '2,5p'`) or diff the whole transcript.
- **Instruction count**: bisect the budget. `-c N` traps once the Nth instruction has been
  spent, so the smallest `N` that completes is the exact number of instructions executed —
  that is how the counts quoted in the example headers were measured.
- **Budget, not time.** Every instruction costs exactly one tick, branches and `hlt`
  included, so a taken `jmp #0` burns the budget instead of hanging. There is no cycle
  model per instruction — the budget is the only measure.
