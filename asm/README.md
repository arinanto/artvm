# ArtISA — developer documentation

The ISA itself: encoding, instruction semantics, memory model, control flow, and how to
write and assemble it. For the VM's Rust internals, the CLI and the project's history, see
the [root README](../README.md). For what is still missing from the design and the order it
should arrive in, see [FUTURE.md](../FUTURE.md).

This documents ArtISA **v2**, which is what `main` runs. v0, the accumulator machine, is
tagged `v0-frozen`, and its developer documentation lives at that tag.

Four files are normative, in this order:

| File                     | What it settles                                                    |
| ------------------------ | ------------------------------------------------------------------ |
| `src/opcode.rs`          | the opcode numbers, one const per mnemonic — the only copy in Rust |
| `src/instruction.rs`     | the ISA (module docs), the `Instruction` enum, `decode`            |
| `src/cpu.rs`             | what each instruction *does* — `step` is the referee for semantics |
| `asm/artisa.ruleset.asm` | the assembler's copy of the opcode table: mnemonics and encodings   |

`artisa.ruleset.asm` and `opcode.rs` must agree mnemonic by mnemonic and number by number;
a test in `src/instruction.rs` compares them, so a rule that drifts fails `cargo test`
instead of waiting to be noticed. The constants are lower case on purpose — the name *is*
the mnemonic, so the two tables can be read against each other without translating
`SCREAMING_CASE`. A stale image still does not produce a wrong answer by accident: it
decodes to a different instruction, because `decode` is what the VM actually consults.

---

## 1. Machine model

| State    | Width | Notes                                                                    |
| -------- | ----- | ------------------------------------------------------------------------ |
| `r0`–`r31` | 64  | general purpose, all ordinary, all named explicitly by every instruction  |
| `PC`     | 64    | address of the instruction *being executed*, not the next one             |
| `LR`     | 64    | link register: 0 when empty, `jlw`/`jlr` write `PC + 4`, `rtl` clears it  |

All of it is plain `u64`. There is **no accumulator, no flags register, no status word, no
exception mode and no stack pointer**: signedness is a property of individual instructions
(§4), and faults end the run. Every instruction names its destination; nothing is implicit.

The ALU forms are **two-address**: the destination is also the left operand, so
`add r5, r6` is `r5 += r6`, and a copy is needed when the destination is not one of the
sources.

```
mov r7, r3          ; r7 = r3
add r7, r5          ; r7 = r3 + r5
```

That is one instruction worse than a three-address machine when the destination is fresh,
and one instruction *better* than an accumulator machine in every other case, because there
is no `lda`/`sta` pair around the operation. The reason it is not three-address is
arithmetic: `op | rd | ra | rb` leaves 9 bits, and a MIPS-style `addi` needs 26 operand bits.
FUTURE.md §12 records the trade.

`r31` is not special. `Cpu::new` seeds it with one past the end of RAM, and that is the
entire extent of the machine's opinion about stacks — an address register that starts where
a descending stack would begin. A stack exists because a program keeps one in a register
and moves it with the memory instructions, which is what `wlr`/`rlr` and their pre/post flag
are for (§3, §6). Nothing checks the depth, nothing reserves the space, and a program's
stack and its data share RAM with the machine having no opinion about which wins.

Arithmetic is 64-bit and there is no narrower mode. Code that needs 32-bit wraparound
(ChaCha20, everywhere) masks after each add: `add rX, rY` then `and rX, rMask`, with `rMask`
holding `0xFFFF_FFFF` — two operands below 2³² cannot overflow 64 bits, so the mask *is* the
mod-2³² reduction.

---

## 2. Encoding

Instructions are 32-bit words, stored little-endian, fetched as a 4-byte read at `PC`. The
top 8 bits are always the opcode; the remaining 24 bits are one of these shapes. `rd` is
bits 23..19, `rs` bits 18..14, `rs2` bits 13..9.

```
immediate ALU    31      24 23   19 18                             0
                 +---------+-------+--------------------------------+
                 | opcode  |  rd   |  imm19: signed                 |
                 +---------+-------+--------------------------------+

conditional jump 31      24 23   19 18                             0
                 +---------+-------+--------------------------------+
                 | opcode  |  rs   |  offset19: signed words        |
                 +---------+-------+--------------------------------+

unconditional    31      24 23                                   0
                 +---------+--------------------------------------+
                 | opcode  |  offset24: signed words              |
                 +---------+--------------------------------------+

register jump    31      24 23   19 18                             0
                 +---------+-------+--------------------------------+
                 | opcode  |  rs   |  0 ... 0  (19 bits, unused)    |
                 +---------+-------+--------------------------------+

load             31      24 23   19 18   14 13 12 11                0
                 +---------+-------+-------+---+---+-----------------+
                 | opcode  |  rd   |  rs   | p | w | imm12: signed   |
                 +---------+-------+-------+---+---+-----------------+

store            31      24 23   19 18   14 13 12 11                0
                 +---------+-------+-------+---+---+-----------------+
                 | opcode  |  src  |  rs   | p | w | imm12: signed   |
                 +---------+-------+-------+---+---+-----------------+

LR memory op     31      24 23   19 18 17 16                      0
                 +---------+-------+---+---+----------------------------+
                 | opcode  |  rs   | p | w | imm17: signed byte count   |
                 +---------+-------+---+---+----------------------------+

reg-reg          31      24 23   19 18   14 13                      0
                 +---------+-------+-------+--------------------------+
                 | opcode  |  rd   |  rs   |  0 ... 0  (14 unused)    |
                 +---------+-------+-------+--------------------------+

reg-reg-reg      31      24 23   19 18   14 13    9 8               0
                 +---------+-------+-------+-------+------------------+
                 | opcode  |  rd   |  rs1  |  rs2  | 0 ... 0 (9 used) |
                 +---------+-------+-------+-------+------------------+

single register  31      24 23   19 18                             0
                 +---------+-------+--------------------------------+
                 | opcode  |  rd   |  0 ... 0  (19 bits, unused)    |
                 +---------+-------+--------------------------------+
                      ...except `lpc`, which fills those 19 bits:
                 +---------+-------+--------------------------------+
                 | opcode  |  rd   |  imm19: signed byte offset     |
                 +---------+-------+--------------------------------+

zero-operand     31      24 23                                   0
                 +---------+--------------------------------------+
                 | opcode  |  0 ... 0  (24 bits, unused)          |
                 +---------+--------------------------------------+
```

Register fields are 5 bits, so `r0`–`r31` only; the decoder masks with `0x1F`, so a register
field can never name something that does not exist. `rd` is written and `rs` is only read,
with one exception: a store does not write its first field, so the spelling there is `src`.
The opcode decides which shape a word is; the shapes are not interchangeable even though
they share the 24-bit field.

74 opcodes are assigned. The rest are unassigned and decode to `IllegalInstruction`, and
`0x00` is deliberately among them — a zero word is a bug (an unwritten table entry, a jump
into cleared memory), and this machine reports it rather than stepping over it. `nop` is at
`0xFE`, next to `hlt`. `0x50` is free (it was `lda`; `mov` took `0x51`), and `0x0E`–`0x1F`,
`0x26`–`0x2F`, `0x3D`–`0x3F`, `0x42`–`0x4F`, `0x6F`–`0xDF` and `0xF4`–`0xFD` are empty;
the last range is the retired control-flow layout, kept unassigned so old images trap.

---

## 3. Instruction set

### Immediate ALU — `op | rd | imm19`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 01  | `ldi`    | `rd = sext(imm)` |
| 02  | `addi`   | `rd = rd + sext(imm)` (wrapping) |
| 03  | `subi`   | `rd = rd − sext(imm)` (wrapping) |
| 04  | `muli`   | `rd = rd × sext(imm)` (wrapping, low 64 bits) |
| 05  | `divi`   | `rd = (i64)rd ÷ (i64)imm`, signed; **`imm == 0` gives 0** |
| 06  | `shli`   | `rd <<= imm` (count must be 0..=63) |
| 07  | `shri`   | `rd >>= imm`, logical |
| 08  | `shrsi`  | `rd = (i64)rd >> imm`, arithmetic |
| 09  | `andi`   | `rd &= sext(imm)` |
| 0A  | `ori`    | `rd \|= sext(imm)` |
| 0B  | `xori`   | `rd ^= sext(imm)` |

`rd` is both source and destination, so none of these needs a second register. The
instruction can express −262,144 … 262,143, sign-extended, so `ldi rd, #-1` really is all
ones and `addi rd, #-7` subtracts.

`shli`/`shri`/`shrsi` use the whole 19-bit immediate, so the assembler will encode a count
that cannot run: 64 or more, or a negative, traps `IllegalOperand` at run time.

`andi`/`ori`/`xori` take the same sign-extended immediate, and none of them can trap. Sign
extension is what decides how wide a mask is, and it is where this group surprises: `andi rd,
#0xFF` ANDs with **+255** and clears everything above bit 7, while `andi rd, #-8` is
`0xFFFF_FFFF_FFFF_FFF8` and clears only the low three bits. A literal in `0x40000`–`0x7FFFF`
has bit 18 set, so `#0x7FFFF` arrives as −1 — `andi rd, #0x7FFFF` is AND with all ones, not
a 524,287 mask. Masks with bits above `0x3FFFF` must be built in a register and used with
`and`/`or`/`xor`.

**The assembler's window is wider than the instruction's, and that aliases.** customasm's
`{imm: i19}` accepts any literal whose bit pattern fits in 19 bits — −262,144 … 524,287 —
and encodes the low 19 bits, which the VM then sign-extends. So `ldi r1, #0x40000` really is
−262,144 and assembles to the same word as `#-262144`. Anything outside that window is
refused with "argument is out of range for type `i19`". Write negatives as negatives.

A 64-bit constant takes more than one instruction; §7 has the idioms.

### Sign/zero extend — `op | rd | 0:19`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 0C  | `sxtw`   | `rd = sign_extend((i32)(rd & 0xFFFF_FFFF))` |
| 0D  | `uxtw`   | `rd = zero_extend((u32)(rd & 0xFFFF_FFFF))` |

Both are in place: the one operand is read and written back, with bits 63..32 replaced by
copies of bit 31 (`sxtw`) or zeros (`uxtw`). Neither can trap, and the whole 64-bit input is
defined. Before they were instructions they were two-word ruleset macros (`shli rd, #32`
followed by `shrsi` or `shri`); a source that used either spelling now assembles to one word
per site. They are worth writing only where the upper 32 bits are observed — after `add`,
`sub`, `and`, `or`, `xor` or `mul`'s low half, the low 32 bits are already correct mod 2^32.

### Conditional relative jumps — `op | rs | offset19`

| Op  | Mnemonic | Taken when | Links |
| --- | -------- | ---------- | ----- |
| 20  | `jez`    | `rs == 0` | no |
| 21  | `jnz`    | `rs != 0` | no |
| 22  | `jgz`    | `(i64)rs > 0` | no |
| 23  | `jlz`    | `(i64)rs < 0` | no |

The value tested is the one named, and it is read and left alone. Target =
`PC + imm × 4`, where `PC` is the jump's *own* address (it still holds that while the
instruction runs). Reach is −262,144 … 262,143 words, about ±1 MiB. The assembler computes
the same expression from `$`, so neither side needs a bias, and a not-taken jump is an
ordinary fall-through to `PC + 4`.

`jgz`/`jlz` are the only signed tests. `ldi r1, #-1` therefore reads as *less than zero* to
them while `jez`/`jnz` only look at the bits.

### Unconditional relative jumps — `op | offset24`

| Op  | Mnemonic | Taken when | Links |
| --- | -------- | ---------- | ----- |
| 24  | `jmp`    | always | no |
| 25  | `jlw`    | always | **yes**: `LR = PC + 4` |

Same base and word scaling, with the whole 24-bit field: ±8,388,608 words, about ±32 MiB.
That is 32 times the conditional reach, and the reason is that a jump with no register and
no destination has five bits to spare — the same argument that lets `jmp` keep 24 while
`jez r3, target` gets 19.

`jlw` is the whole of a leaf call: it writes the address of the word after itself into
`LR`, then branches. `rtl` is the return (§3, zero-operand). Neither writes a general
register, so a leaf can take its arguments in whatever registers the caller chose and hand
its results back the same way.

### Memory — `op | rd/src | rs | pre | wb | imm12`

`rs` holds the **address**, not the data. Every one of these reaches memory through `rs` and
then applies `imm12` to `rs` — on the side of the access, and only if the writeback bit says
so. The two bits are `pre` (13) and `writeback` (12), and the three codes that have a
spelling are:

- **post** (`pre` 0, the default): access at `rs`, *then* `rs += imm`. The decoder forces
  writeback on whenever `pre` is 0, so bit 12 is not consulted here.
- **pre** (`pre` 1, `writeback` 1, written with a trailing `!`): `rs += imm`, *then* access
  at `rs`.
- **offset** (`pre` 1, `writeback` 0, written with a comma inside the brackets and no `!`):
  access at `rs + imm` and leave `rs` alone. The `!` is the whole difference from pre: it is
  the bit that says the adjustment is written back, so `wmd((src, rs, true, false, imm))` is
  `[rs, #imm]` and `(src, rs, true, true, imm)` is `[rs, #imm]!`.

The fourth bit pattern, `pre` 0 with writeback 0, cannot behave differently from post,
because the bit is forced on there; it is dead rather than missing.

| Op  | Mnemonic | Access |
| --- | -------- | ------ |
| 30  | `rmb`    | `rd = zero_extend(u8[rs])` |
| 31  | `rmbs`   | `rd = sign_extend(i8[rs])` |
| 32  | `rmh`    | `rd = zero_extend(u16[rs])` |
| 33  | `rmhs`   | `rd = sign_extend(i16[rs])` |
| 34  | `rmw`    | `rd = zero_extend(u32[rs])` |
| 35  | `rmws`   | `rd = sign_extend(i32[rs])` |
| 36  | `rmd`    | `rd = u64[rs]` |
| 37  | `wmb`    | `u8[rs]  = src & 0xFF` |
| 38  | `wmh`    | `u16[rs] = src & 0xFFFF` |
| 39  | `wmw`    | `u32[rs] = src & 0xFFFF_FFFF` |
| 3A  | `wmd`    | `u64[rs] = src` |
| 3B  | `rmf`    | `fd = u64[rs]` as `f64` bits |
| 3C  | `wmf`    | `u64[rs] = fs` |

Multi-byte accesses must be aligned to their own width or they trap `MisalignedAccess`
(§5). Loads never sign-extend unless the mnemonic ends in `S`; stores truncate.
`rmf`/`wmf` are `rmd`/`wmd` with the data register in the f-bank — same flags, same
alignment, no conversion — and they are the bit-transparent route between memory and a
float.

The immediate is a *byte* count, not an index and not a scale: `rmd r1, [r5], #1` walks by
one byte even though a double is eight wide, and the stride that matches the width is the
program's to state.

Two things this pair does that a compiler leans on hard:

- **A post-increment load is a walk.** `rmb r1, [r2], #1` reads the byte and advances the
  cursor in one instruction, which is what `stdout.asm` uses to scan a string.
- **A pre-decrement store is a push.** `wlr [r31, #-8]!` is the whole of a stack frame
  prologue.

Five spellings, three of which are one word for a given address:

| Source | Flag | Meaning |
| ------ | ---- | ------- |
| `rmd r1, r21` | post | alias for `rmd r1, [r21]`, kept so a plain access stays terse |
| `rmd r1, [r21]` | post | access at r21, move nothing |
| `rmd r1, [r21], #8` | post | access at r21, then `r21 += 8` |
| `rmd r1, [r21, #-8]!` | pre | `r21 -= 8`, then access at r21 |
| `rmd r1, [r21, #8]` | offset | access at r21 + 8, leave r21 alone |

The brackets and the `!` are the assembler's spelling, borrowed from ARM64's
`[sp, #-16]!` / `[sp], #16`; `!` sets both flag bits, and the post forms leave bit 12 at 0.

### Register-based control flow — `op | rs | 0:19`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 40  | `jtr`    | jump to the byte address in `rs`; no link |
| 41  | `jlr`    | `LR = PC + 4`, then jump to the byte address in `rs` |

The target comes from a register, so neither writes a general register — arguments ride in
the registers the caller chose and come back the same way. `jlr` is a call to a target
computed at runtime (a jump table, a handler, a frame-relative return); `jtr` is the same
jump without the link.

Neither validates its target: a misaligned or non-executable address is caught by the next
fetch, one instruction later, with `LR` already written — `MisalignedAccess`, or
`NoExecuteAddress` for anything at or above `0x0200_0000_0000_0000`. `jlr` overwrites `LR`
unconditionally, so a routine entered this way that calls anything must save `LR` first.

```
        ldi r2, #routine        ; the target lives in a register
        jlr r2                  ; LR = PC+4, jump
```

### Register ALU and transfers — `op | rd | rs | 0:14`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 51  | `mov`    | `rd = rs` |
| 52  | `and`    | `rd &= rs` |
| 53  | `or`     | `rd \|= rs` |
| 54  | `xor`    | `rd ^= rs` |
| 55  | `shl`    | `rd <<= rs` (count > 63 traps `IllegalOperand`) |
| 56  | `shr`    | `rd >>= rs`, logical |
| 57  | `shrs`   | `rd = (i64)rd >> rs`, arithmetic (count > 63 traps) |
| 58  | `add`    | `rd = rd + rs` (wrapping) |
| 59  | `sub`    | `rd = rd − rs` (wrapping) |

`mov` replaces v0's `lda` and `sta` pair: with an explicit destination, `ACC = r3` followed
by `r1 = ACC` *is* `r1 = r3`, so one instruction is the whole of both. It sits at `0x51`,
the old `sta` slot; `0x50`, the old `lda`, is unassigned.

`rd` and `rs` may name the same register, and that is a read-modify-write of it. `mov r5, r5`
is a legal no-op, which is what a patched-out instruction often becomes.

Shift counts travel in a register, so a shift constant costs a register
(`ldi r1, #16` … `shl r5, r1`) unless you use the immediate form, which is why `shli` and
friends exist.

### Multiply and divide — `op | rd | rs1 | rs2 | 0:9`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 5A  | `mul`    | 128-bit product: `rd = low`, **`rs2 = high`** (unsigned) |
| 5B  | `muls`   | signed 128-bit product: `rd = low`, **`rs2 = high`** |
| 5C  | `div`    | `rd = rd ÷ rs1`, **`rs2 = rd mod rs1`**; `rs1 == 0` → both 0 |
| 5D  | `divs`   | signed: `rd = quotient`, **`rs2 = remainder`**; `rs1 == 0` → both 0 |

The only three-register shape that produces two results (`feq`/`flt`/`fle` and
`cmp`/`cmps`/`fcmp` also take three registers, but read two sources and write one).
`rd` is also the multiplicand or dividend, so they stay two-address in their first operand;
`rs1` is the second factor or the divisor and is **read and left alone**, which means a loop
that divides by a fixed register can keep that register across iterations. `rs2` receives
the second result and is destroyed.

Aliasing is well defined. `rd == rs1` reads the factor before anything is written. `rd == rs2`
is legal and the second result wins, because `rs2` is written last: `mul r11, r11, r11`
leaves the high half in `r11`. There is no one-register spelling in v2 — with an explicit
destination there is no canonical register for the second result, so the assembler requires
all three.

`div`/`divs` leave the divisor intact, so `div rd, rs1, rs2` followed by another division by
`rs1` needs no reload. A zero divisor writes 0 to both destinations rather than trapping;
`divi` has no second field and only zeroes its destination. `divs` follows the host:
`i64::MIN / -1` yields `i64::MIN`, remainder 0.

### Floating point — the f-bank (`op | fd | fs`), plus the compares and moves

`f0`–`f31` are a second bank of 64 bits per register, and a float value lives in one of
them. The five operand bits are the same as for `r0`–`r31`, so `f3` and `r3` are the same
bits in different files; the opcode says which file a field names. `f64::from_bits` is the
only reinterpretation in the machine, and it happens only in the instructions that move bits
or convert. There is no FP status word, no rounding-mode control and no FP trap.

| Op  | Mnemonic | Encoding     | Semantics |
| --- | -------- | ------------ | --------- |
| 5E  | `fcld`   | `5E fd rs`   | `fd = f64(unsigned rs)` |
| 5F  | `fclsd`  | `5F fd rs`   | `fd = f64(signed rs)` |
| 60  | `fcdl`   | `60 rd fs`   | `rd = u64(f64 in fs)`, truncated, saturating |
| 61  | `fcdls`  | `61 rd fs`   | `rd = i64(f64 in fs)`, truncated, saturating |
| 62  | `feq`    | `62 rd r1 r2` | `rd = (fs1 == fs2)` as 1/0 |
| 63  | `flt`    | `63 rd r1 r2` | `rd = (fs1 <  fs2)` as 1/0 |
| 64  | `fle`    | `64 rd r1 r2` | `rd = (fs1 <= fs2)` as 1/0 |
| 65  | `fadd`   | `65 fd fs`   | `fd = fd + fs` |
| 66  | `fsub`   | `66 fd fs`   | `fd = fd − fs` |
| 67  | `fmul`   | `67 fd fs`   | `fd = fd × fs` |
| 68  | `fdiv`   | `68 fd fs`   | `fd = fd ÷ fs`; divisor `0` → ±∞, or NaN for `0/0` |
| 6C  | `fmov`   | `6C fd fs`   | `fd = fs`, bits only, inside the bank |
| 6D  | `fmbrf`  | `6D fd rs`   | `fd` = the 64 bits of a GP register |
| 6E  | `fmbfr`  | `6E rd fs`   | `rd` = the 64 bits of `fs` |

Things to keep straight, because the block is not uniform:

- **Arithmetic is two-address in `fd`.** `fadd fd, fs` is `fd = fd + fs`, so a value needed
  twice is copied first with `fmov`.
- **The compares do not read `fd`.** `feq rd, fs1, fs2` reads two f registers and overwrites
  a GP register with 1 or 0, because the conditional jumps only test GP registers.
- **The boundary is crossed only by name.** `fcld`/`fclsd` convert in, `fcdl`/`fcdls` convert
  out, `fmbrf`/`fmbfr` move bits either way, and `rmf`/`wmf` do the same through memory. The
  bit moves are exact — no canonicalisation, no trap, source untouched — so a NaN payload or
  a `−0.0` survives them even though arithmetic would rewrite the first one.

Conversions read a GP register at `rs` and write `fd`, or read `fs` and write a GP register
at `rd` — one instruction better than v0, where the source had to be loaded into the
accumulator first.

Rounding is round-to-nearest, ties-to-even, with no control over it. Float → integer
truncates toward zero and saturates instead of trapping: NaN → 0, negatives → 0 for `fcdl`,
±∞ and overflow → the end of the type. Integer → float cannot fail. Every arithmetic result
that is NaN is written as the canonical `0x7FF8_0000_0000_0000` rather than carrying a
payload, and comparisons are IEEE — a NaN is false against everything, itself included, so
`feq`, `flt` and `fle` all answer 0 for it. There is no unordered result: `flt; not` (a
hand-rolled `>=`) answers 1 for a NaN where IEEE says false, and `feq; not` is exactly `!=`,
true for a NaN and indistinguishable there from a genuine difference. `fdiv` by zero is
±∞ / NaN, not the integer `divi`'s 0.

There is no float immediate: a literal is a `#d64` in ROM read with `rmf` (§7), or bits
built in a GP register and moved in with `fmbrf`. That is also the only way to write a
constant with no integer equivalent — `fcld` can only produce what an integer converts to.

### Compare — `op | rd | rs1 | rs2 | 0:9`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 69  | `cmp`    | `rd = −1/0/+1` for `u64(rs1) <=> u64(rs2)` |
| 6A  | `cmps`   | same, over `i64` |
| 6B  | `fcmp`   | same, over `f64` (both sources are f registers) |

Both sources are read and left alone; only `rd` is written, and it may alias either source.
The value is a full-width `−1`, `0` or `+1`, which makes `−1` a mask (`cmp` then `shrsi #63`
is the branchless condition with no `cmov`) and gives each outcome a one-instruction test:
`jlz` for less, `jez` for equal, `jgz` for greater.

Three mnemonics because signedness is per instruction and there is no flags word. This is
the case a wrapping `sub` plus `jlz` gets *wrong* rather than merely long — unsigned `0 <
0x8000_0000_0000_0001` and `i64::MIN < 1` both compute a positive difference. Equality was
always exact under wrapping, so `sub` plus `jez` is still fine and needs no compare.

`fcmp` is the exception to the IEEE rules above. It tests float equality first, so `+0.0`
and `−0.0` compare equal, and otherwise orders by the host's `total_cmp`: a positive NaN is
greater than `+inf`, and one whose sign bit is set is less than `−inf`. So `fcmp; jgz` is
true for a NaN where `flt`/`fle`/`feq` answer 0, and it is the only float instruction whose
answer depends on a NaN payload.

### Link register ops — `op | rs/rd | 0:19` and the wider memory operand

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| E0  | `llr`    | `LR = rs` |
| E1  | `slr`    | `rd = LR` |
| E2  | `rlr`    | `LR = u64[rs]`, with the pre/post/writeback operand, imm17 |
| E3  | `wlr`    | `u64[rs] = LR`, with the pre/post/writeback operand, imm17 |

Read the mnemonics as load-LR and store-LR: `llr` loads `LR` *from* `rs`, `slr` stores `LR`
*into* `rd`. `rlr`/`wlr` take the same `{rs, pre, wb, imm12}` shape as the loads and stores
except that the immediate is 17 bits, because they have no destination field to spend — LR
is the destination. A double needs an 8-aligned address.

These four exist for exactly one job: `LR` is a single slot, so a routine that calls
anything has to move its incoming link somewhere. `slr`/`llr` do it through a register,
which costs nothing and covers shallow nesting. `wlr`/`rlr` do it through memory, which is
what makes a real stack (§6).

```
        slr r14                 ; save the incoming link in a register
        jlw inner               ; this clobbers LR
        llr r14                 ; put it back
        rtl
```

### Single register — `op | rd | 0:19`, or `op | rd | imm19` for `lpc`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| F0  | `zero`   | `rd = 0` |
| F1  | `not`    | `rd = !rd` |
| F2  | `lpc`    | `rd = PC + sext(imm)`, wrapping — the address of this word plus an offset |

`lpc` is the only instruction that reads `PC`, and it adds its own signed immediate to it,
so `lpc rd` (offset 0) is the address of that word — the same base the relative jumps count
from, which is what makes position-independent code possible (§6). Nothing is dereferenced
or checked: an unaligned or unmapped result is a number until something uses it.

`lpc rd` is an alias rule for `lpc rd, #0` and emits the same word, so sources written
before the immediate existed assemble unchanged.
`zero rd` is the cheapest way to clear a register without spending an immediate, and `not`
complements all 64 bits.

### Zero-operand — `op`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| F3  | `rtl`    | jump to `LR`, then `LR = 0`; `LR == 0` traps `JumpLinkEmpty` |
| FE  | `nop`    | `PC += 4` and nothing else |
| FF  | `hlt`    | stop; `PC` advances past it like any other instruction |

`rtl` is the return half of `jlw` and `jlr`: it jumps to the byte address in `LR` and then
clears it, so one link buys exactly one return. `0x00` is unassigned, and `0xF4`–`0xFD` are
unassigned too — `0xF4`–`0xFD` belonged to a previous control-flow layout, and a source that
still says `JTA` or `RET` fails to assemble rather than building something else.

`nop` costs one word and one tick; it is what you leave behind when a patch removes an
instruction but not its slot.

---

## 4. Semantics that bite

- **Signedness is per instruction, not per register.** `jgz`, `jlz`, `shrs`, `shrs`-family
  immediates, `muls`, `divs` and `divi` reinterpret the same bits as `i64`. Everything else
  is unsigned or wrapping. `ldi r1, #-1` then `sub r1, r2` leaves bits that `jgz` reports as
  negative, because in two's complement they are.
- **There is no comparison instruction.** `<` has to be built, and the obvious way is
  wrong at the sign boundary: `mov t, a; sub t, b; jlz t` fails when `a − b` wraps past the
  sign bit (`0 < 0x8000_0000_0000_0001` and `i64::MIN < 1` both compute a positive
  difference). Equality is exact under wrapping and safe. FUTURE.md A2 is the fix; until
  then, ordering comparisons need a case analysis or a helper.
- **Arithmetic wraps, silently.** `add`/`sub`/`mul` and the immediate forms have no
  overflow trap and no flags, so overflow detection is your code's job (compare before and
  after, or widen with `mul` before truncating).
- **Division by zero is 0, not a trap.** `div`/`divs` zero *both* `rd` and `rs2`; `divi`
  zeroes `rd` only. `divs` also follows the host: `i64::MIN / -1` yields `i64::MIN`,
  remainder 0. Check the divisor yourself if either case matters. Floating point is the
  opposite: `fdiv` by zero gives ±∞, or NaN for `0/0`, and nothing traps.
- **The two-result ops destroy `rs2`, not `rs1`.** `mul`/`muls` write the high half of the
  product to `rs2` and `div`/`divs` the remainder, leaving the factor and the divisor intact.
  `divi` is the exception with nowhere to put a remainder and throws it away. Naming one
  register in all three fields (`mul r11, r11, r11`) is legal: `rs2` is written last, so the
  second result wins.
- **A shift count above 63 traps** `IllegalOperand` — it is not masked and not saturated.
  That applies to the immediate forms too: a count of 64 or a negative immediate fails the
  `u32` conversion and traps.
- **Only `rtl` can fail as a branch.** It tests `LR` against 0 before jumping, so a
  never-armed or already-spent link traps `JumpLinkEmpty`. Nothing else tests anything:
  `jtr`, `jlr` and `jlw` accept any target, and a bad one is caught by the next fetch,
  one instruction later. `jlr`/`jlw` also overwrite `LR` without looking at it, so a
  clobbered link is not a fault — it is a wrong jump on the next return.
- **The address register is written before the access is attempted**, in the post and pre
  spellings above, and wrapping. A faulting load or store therefore leaves the pointer
  already moved, which is what the state dump after the trap shows. The third code, offset,
  never writes `rs` at all, so nothing has moved when it faults.
- **Immediate literals alias past the signed maximum.** `#`-immediates accept every bit
  pattern of their field, so `ldi r1, #0x40000` is −262,144 and `rmd r1, [r5], #0x800` is
  −2,048. The ruleset intentionally does **not** assert the memory window (v0 asserted it,
  and it was removed during testing), so an offset past +2,047 or +65,535 silently flips
  sign — write the negative you mean. The jump offsets *are* asserted.
- **An instruction fetch is a 4-byte read at `PC`**, so a jump target that is not a
  multiple of 4 is `MisalignedAccess` on the *next* step, with the jump already taken.
- **`PC` is the current instruction, not the next.** Relative jumps count from it, `lpc`
  reads it, and the link written by `jlw`/`jlr` is `PC + 4`. Nothing anywhere compensates
  with `− 4`.
- **Floats have no trap, and `f0`–`f31` is a real second bank.** `fcdl`/`fcdls` saturate on
  NaN and overflow instead of trapping, every arithmetic NaN is rewritten to
  `0x7FF8_0000_0000_0000`, and every compare answers 0 for a NaN — so `flt; not`, a
  hand-rolled `>=`, answers 1 where IEEE says false. The boundary is crossed only by
  `fcld`/`fclsd`, `fcdl`/`fcdls`, `fmbrf`/`fmbfr` or `rmf`/`wmf`; no instruction reinterprets
  silently.
- **The float block is not uniform about its operands.** Arithmetic is two-address in `fd`,
  the compares read two f sources and write a GP destination, and the conversions and bit
  moves cross the bank with one GP side each. A value only becomes a number where an
  instruction says "convert", and only becomes bits where one says "move".

---

## 5. Memory model

64-bit addresses, region-tagged in the top byte: bits 63..56 select the region, the low 56
bits are the offset inside it.

| Tag  | Region | Size            | Behaviour |
| ---- | ------ | --------------- | --------- |
| 0x00 | ROM    | 64 MiB          | the image is loaded at offset 0; **stores trap `BusFault`** |
| 0x01 | RAM    | 256 MiB (`main`) | read/write — `PC` may point into it |
| 0x02 | MMIO   | device slots    | slot = bits 55..48, device offset = low 48 bits |
| 0xFF | RNG    | two ports       | offsets 0 (host entropy) and 8 (seeded PRNG); stores trap |
| else | —      | —               | `BusFault` |

- **Only ROM and RAM are executable.** A fetch whose `PC` is at or above
  `0x0200_0000_0000_0000` — MMIO, `0xFF`, any unassigned tag — traps `NoExecuteAddress`
  before the word is read, so nothing is fetched, no device is called and no entropy is
  drawn. A `jtr` into those tags therefore cannot execute whatever the bytes would decode
  to.
- **A label is a ROM offset**, i.e. an address with tag 0, so `ldi rd, #msg` produces a value
  the memory instructions accept directly. It also means the label must be within the
  19-bit window: an image larger than 256 KiB cannot be addressed by `ldi` at all, and needs
  a base register or the PC-relative form that FUTURE.md A1 would add.
- **RAM starts at `0x0100_0000_0000_0000`** and `r31` arrives holding one past its end
  (`0x0100_0000_1000_0000` with the 256 MiB `main` builds). That address traps
  `OutOfBoundAccess` on first touch — it is the first byte *past* the window — so a program
  that wants a stack either steps `r31` down once, or starts every frame with a `pre` push
  such as `wlr [r31, #-8]!`, which moves before it stores and therefore lands the first slot
  just inside RAM. Nothing checks the other end: a frame that walks below the RAM base is
  refused by `Memory`, so deep recursion dies as `BusFault` (the address wraps into ROM's
  tag) rather than as a stack-specific trap.
- **Alignment is per access width**, checked before the region is dispatched:
  `addr & (width − 1)` must be 0 for widths 1, 2, 4 and 8. A byte access can never trap this
  way. Because the check precedes dispatch, a misaligned store to ROM reports
  `MisalignedAccess`, not `BusFault`.
- **MMIO is device-dispatched.** Slot 0 is the `StdoutDevice`: a byte stored to offset 0 of
  slot 0 — address `0x02_00_0000_0000_0000` — is printed as a character. Reads always trap
  `BusFault`, an access at or past the device's `size()` traps `OutOfBoundAccess` in
  `Memory` before the device is called, and an empty slot is `OutOfBoundAccess` too.
- **ROM is immutable, RAM is not**, which is the only reason self-modifying code works:
  stage instructions into RAM, `jlr` into it, and rewriting the word invalidates the
  instruction cache for that address range.
- **Region `0xFF` is a source, not storage.** It answers two offsets, 0 and 8, at any
  width; each read draws, and a store there traps `BusFault` the way a store to ROM does.
  Offset 0 is the host's OS entropy source and repeats under no seed; offset 8 is the
  machine's own PRNG, which `--seed N` pins. Reads draw rather than address, so two reads of
  the same port do not agree and only offset 8 with a pinned seed is reproducible.

---

## 6. Control flow

Five families, and only the first three share a unit and a base. Mixing them up is the most
common source of mystery jumps.

| Family            | Opcodes       | Unit  | Base                    | Target comes from     |
| ----------------- | ------------- | ----- | ----------------------- | --------------------- |
| conditional relative | `jez`–`jlz` | words (19 bits) | the jump's own address | instruction immediate |
| unconditional relative | `jmp` | words (24 bits) | the jump's own address | instruction immediate |
| relative, linking | `jlw`         | words (24 bits) | the jump's own address  | instruction immediate |
| register          | `jtr`         | bytes | —                       | a register            |
| register, linking | `jlr`         | bytes | —                       | a register            |
| return            | `rtl`         | bytes | —                       | `LR`                  |

No jump writes a general register, and no jump reads an implicit one. That is the deliberate
part: every register stays available to carry arguments in and results out, and a call site
does not have to reserve anything. The old `JTA`/`JRA` design could not do that — it wrote
the return address into the accumulator, which is exactly the value an argument would have
used.

### Call and return

There is one link register and no stack instruction, so a call is a choice of *where the
link goes* rather than a choice of instruction:

| Routine is… | Call | Save the incoming link | Return |
| ----------- | ---- | ---------------------- | ------ |
| a leaf (calls nothing) | `jlw f` / `jlr r2` | nothing to save | `rtl` |
| shallow-nested | `jlw f` / `jlr r2` | `slr r14`, restore with `llr r14` | `rtl` |
| arbitrarily nested | `jlw f` / `jlr r2` | `wlr [r31, #-8]!`, restore with `rlr [r31], #8` | `rtl` |

```
        ; leaf: r10 is the argument by convention, r0 the result in the examples
        ldi r10, #0x1234
        jlw putc                ; LR = PC+4, r10 untouched
putc:
        wmb r10, [r0]           ; print the low byte
        rtl                     ; back to the word after the jlw
```

```
        ; nested: the push is one instruction and touches no general register
outer:
        wlr [r31, #-8]!         ; r31 -= 8, then mem[r31] = LR
        ...
        jlw inner               ; clobbers LR, which is why the push exists
        ...
        rlr [r31], #8           ; LR = mem[r31], then r31 += 8
        rtl
```

Both halves of the frame are one instruction, and neither writes a general register, so
arguments ride through the call untouched. The `pre` flag does the push: it moves `r31`
before storing, which is exactly what makes `r31`'s initial "one past the end of RAM" value
usable as an empty-stack mark.

What the ISA does *not* do: check depth. An unbalanced pop reads a slot the stack never
wrote — zeros in a fresh RAM — and the `rtl` after it traps `JumpLinkEmpty`, which is the
same fault an empty `LR` produces, one instruction later. A push below the base of RAM is
refused by `Memory` as `BusFault`. Deep recursion is the programmer's bookkeeping, not the
machine's.

### Position independence

`lpc` is the only way to read `PC`, and it is relative to the `lpc`'s own address — the
same base the relative jumps use. The immediate does the arithmetic, so a label is one
instruction and no bias:

```
        lpc r10, #(target - $)          ; r10 = address of target
```

`$` is the address of the `lpc` itself, so the difference needs no correction for the word
the instruction occupies. `lpc r1, #-4` is the word before the `lpc`, and `lpc r1, #8` the
word after the next one; the two-instruction `lpc r1; subi r1, #4` spelling still works and
is the same result.

---

## 7. Loading constants and addresses

`ldi` can express 19 bits signed (−262,144 … 262,143). Anything wider is built in a
register with the immediate shifts:

```
; r0 = 0x0200_0000_0000_0000  (the StdoutDevice character register)
    ldi r0, #2              ; r0 = 2
    shli r0, #56            ; r0 = 2 << 56
```

That is two instructions and no scratch register, where v0 needed a shift-count register
and three. Larger or irregular constants can still come out of a `#d64` blob in ROM:

```
    ldi r1, #const          ; label of the constant, aligned to 64 bits
    rmd r2, [r1]            ; r2 = the 64-bit value
```

Cheap idioms worth remembering:

| Want | Do |
| ---- | -- |
| all ones | `ldi r1, #-1` (sign extension) |
| `0xFFFF_FFFF` | `ldi r1, #-1` then `shri r1, #32` |
| any small negative | `ldi rN, #-n` — immediates sign-extend, so `addi rN, #-1` decrements |
| a region base | `ldi rN, #region` then `shli rN, #56` |
| a 64-bit address | shift into place, or `rmd` a `#d64` from ROM |
| a float literal | `#d64` its bit pattern (`1.0` = `0x3FF0_0000_0000_0000`) and `rmf` it, or `fmbrf` bits built in a GP register |
| `RAM base + off` | build the base once, then `addi rN, #off` or `[rN, #off]` |
| a code address | `lpc rN, #(label - $)` — one instruction, no bias |

---

## 8. Writing assembly with customasm

The assembler is [customasm](https://github.com/hlorenzi/customasm) driven by
`asm/artisa.ruleset.asm`, and it is **embedded in `artvm`** — the binary carries the ruleset
by `include_str!`, so `artvm asm` needs no external tool and cannot drift from the VM it
will run on. The embedded copy wins over one on disk, which is the guarantee and the
catch: editing `asm/artisa.ruleset.asm` has no effect until `artvm` is rebuilt.

```sh
cargo run -- asm asm/examples/stdout.asm            # write stdout.artim next to the source
cargo run -- asm asm/examples/stdout.asm --run      # assemble and run, write nothing
cargo run -- asm foo.asm -o /tmp/foo.artim          # explicit output path
cargo run -- run /tmp/foo.artim -f data.txt:rw      # run a packed image, attach a file
```

`artvm asm` emits a `.artim` container (magic, version, length, SHA3-256, then the flat
image); `artvm run` takes that container. The image itself is copied to ROM offset 0, so a
label is a byte offset into it and doubles as an address.

Standalone `customasm` still works if you include the ruleset by path — `customasm
asm/examples/stdout.asm` — but the resulting `.bin` is a raw image that `artvm run` will
not accept, and the two toolchains can disagree about the ruleset version. Prefer `artvm`.

### File skeleton

```
; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; What this program computes, and what a run should produce: the dump register by
; register, the exact stdout bytes, or the trap it dies on.

#include "../artisa.ruleset.asm"   ; path is relative to this file

start:
    ldi r1, #1
    hlt

; --- data ---
#align 32                       ; #align counts BITS: 32 bits = 4 bytes
table:
    #d32 $le(0x11223344`32)
```

`#include` with a path whose last component is `artisa.ruleset.asm` resolves to the embedded
copy, wherever the file actually lives.

### Directives and rules in `artisa.ruleset.asm`

| Rule | Effect |
| ---- | ------ |
| `#bankdef rom { #bits 8; #outp 0 }` | 8-bit output units from address 0: labels are byte offsets |
| ``#subruledef reg { r{n: u5} => n`5 }`` | `r0`–`r31` in the 5-bit field; `r32` is an assembly error |
| ``#subruledef memop`` | 19 bits: `rs pre wb imm12`. The five spellings of the memory operand |
| ``#subruledef lrop`` | 24 bits: `rs pre wb imm17`, for `rlr`/`wlr` only |
| ``ldi {rd: reg}, #{imm: i19} => $le(0x01`8 @ rd @ imm`19)`` | opcode, destination, immediate, little-endian |
| ``jmp {target: u32} => offset = (target - $) / 4`` | word offset from `$`, via a `$assert`ed range |

`$` is the address of the instruction being assembled. Jumps are emitted as
`(target - $) / 4`, which is exactly what the VM computes at runtime, and the memory
operand is `(rs << 14) | (pre << 13) | (wb << 12) | imm12` pasted after the opcode and the
destination register, which is exactly what `decode_r1r2_pre_wb_imm12` splits.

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
  range is asserted: −262,144 … 262,143 words for the conditional jumps, −8,388,608 …
  8,388,607 for `jmp`/`jlw`.
- **Widen an immediate.** `ldi r1, #0x80000` is an error ("argument is out of range for type
  `i19`"), never a truncation; values between `0x40000` and `0x7FFFF` assemble and turn
  negative, which §3 and §4 explain. The memory operand has the same trap one field lower:
  its window is −2,048 … 2,047, and the ruleset does **not** assert it, so
  `rmd r1, [r5], #2048` assembles as −2,048. The 17-bit LR forms are looser still
  (−65,536 … 65,535) and equally unasserted.
- **Provide pseudo-instructions, a stack, or register allocation.** What you write is what
  the machine gets; the ruleset has no macros of its own.

### Data

| Directive | Emits |
| --------- | ----- |
| `#d "text"` | one 8-bit unit per character, no terminator |
| `#d8 1, 2, 0` | bytes |
| `#d32 …` / `#d64 …` | 4- and 8-byte values, **most-significant byte first by default** |
| `#align 32` | pad to a multiple of 32 **bits** = 4 bytes (`#align 64` for 8) |
| `#assert(expr)` | fail the assembly when `expr` is false (used for jump ranges) |

**The endianness trap:** `#d32`/`#d64` emit big-endian, while the VM reads little-endian,
so every multi-byte literal is wrapped in `$le(...)` with a width suffix:

```
    #d32 $le(0x61707865`32)     ; stored 65 78 70 61, loaded as 0x61707865
    #d64 $le(0x0100000000000000`64)
```

Without `$le`, `#d32 0x04030201` stores `04 03 02 01` and `rmw` hands back `0x01020304` —
a byte-swapped value that still looks like data. Strings (`#d "…"`) need no wrapper, and the
same applies to a raw instruction word.

### Macros

`#ruledef` with an `asm { … }` body expands to several instructions inline — no call, no
link, no runtime cost:

```
#ruledef {
    basedef {r: reg}, {hi: u32} => asm {
        ldi {r}, #{hi}          ; #{capture} substitutes a number into an immediate
        shli {r}, #48
    }
}

    basedef r2, 0x201       ; expands to ldi r2, #0x201 / shli r2, #48
                            ; r2 = 0x0201_0000_0000_0000, slot 1's data base
```

No macros ship in `artisa.ruleset.asm` itself. The former `sxtw`/`uxtw` macros are real
instructions now (`0x0C`/`0x0D`), one word each instead of two.

Two limits of customasm macros, both verified against customasm 0.14: `#{…}` is a *substitution*, not an
expression — `#{v + 4}` does not parse, and `#{label}` is read as the name of a capture that
does not exist — so anything the macro cannot derive from its arguments is computed at the
call site. customasm itself matches mnemonics without regard to case — `ldi r1, #1` and
`LDI r1, #1` assemble the same word — but the convention here is lowercase throughout, so
case never has to distinguish an instruction from a macro and nobody reaches for Shift.

---

## 9. Faults

| Trap | Raised by |
| ---- | --------- |
| `IllegalInstruction` | an unassigned opcode (including `0x00`, `0x50`, and the retired `0xF4`–`0xFD`) |
| `IllegalOperand` | a shift count above 63, from a register or an immediate (also a malformed register index, unreachable via the assembler) |
| `JumpRelativeToBeyondAddress` | never, on the current path: `jump_relative_if` uses `checked_add_signed`, and no offset field can reach past a 64-bit address space |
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
failing run should reach. FUTURE.md §11 lists giving faults context as open work.

---

## 10. Verifying a program

There is no test harness. The convention, and the only check the project has, is that every
example's header states what a run must produce, and the run is compared against it.
`call.asm` and `validation.asm` are the two that check themselves: they compare against
addresses taken from labels and stack depths against an empty mark recorded at startup,
print one character per passing check, and print `!` plus the failing check's letter before
halting — so a run must print `123456789AB` (call) or leave `r30 = 0x7FFF` (validation).
That shape is worth copying for anything with more than a dump to compare.

A trap ends the run, so a trap cannot be checked *inside* the program that dies of it: an
example that is supposed to trap documents the state it dies in, and that state is the
comparison. It needs an image of its own, because nothing after a trap executes.

```sh
cargo run -- asm asm/examples/foo.asm --run       # assemble, run, dump
cargo run -- asm asm/examples/foo.asm -o /tmp/foo.artim
cargo run -- run /tmp/foo.artim -f data.txt:rw    # when a device is needed
```

- **Golden dump**: run and diff the register lines against the header.
- **Golden stdout**: diff the printed lines; `main` prints its banner first, so pick the
  right lines (`sed -n '2,5p'`) or diff the whole transcript.
- **Instruction count**: read `Cycles` in the state dump. It counts the instructions retired
  by that run, branches and `hlt` included. Bisecting the budget agrees with it: `-c N` traps
  once the Nth instruction has been spent, so the smallest `N` that completes matches
  `Cycles`. `run()` does not return the count, so a test reads it out of the dump.
- **Budget, not time.** Every instruction costs exactly one tick, branches and `hlt`
  included, so a taken `jmp` back to itself burns the budget instead of hanging. There is no
  per-instruction cost model, so one tick is the whole of a step's cost and the dump's
  `Cycles` is the same count after the fact.
