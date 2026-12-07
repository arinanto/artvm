# ArtISA — developer documentation

The ISA itself: encoding, instruction semantics, memory model, control flow, and how
to write and assemble it. For the VM's Rust internals, the CLI and the project's
history, see the [root README](../README.md).

Three files are normative, in this order:

| File                | What it settles                                                     |
| ------------------- | ------------------------------------------------------------------- |
| `src/instruction.rs` | the ISA (module docs), the `Instruction` enum, `decode`             |
| `src/cpu.rs`         | what each instruction *does* — `step` is the referee for semantics  |
| `asm/artisa.inc`     | the assembler's copy of the opcode table: mnemonics and encodings   |

`artisa.inc` and `instruction.rs` must agree bit for bit. When one changes, the other
changes with it; a mismatch does not produce a wrong answer, it produces
`Trap::IllegalInstruction`, because `decode` is what the VM actually consults.

---

## 1. Machine model

| State            | Width | Notes                                                              |
| ---------------- | ----- | ------------------------------------------------------------------ |
| `ACC`            | 64    | the accumulator: every ALU result lands here, and it is implicit    |
| `r0`–`r31`       | 64    | general purpose; the only operands instructions can name            |
| `PC`             | 64    | address of the instruction *being executed*, not the next one       |
| `SP`             | 64    | top of RAM, set at init; **no instruction writes it**               |
| `it`             | 64    | instruction budget for the run; no instruction can read or write it |
| halted           | 1     | set by `HLT`, cleared by the driver before a run                    |

All of it is plain `u64`. There is no flags register, no status word, and no exception
mode: signedness is a property of individual instructions (§4), and faults end the run.

`ACC` is the destination of almost everything and the implicit first operand of
everything, so most instructions are 2-address with `ACC` fixed:

```
LDA r3      ; ACC = r3
ADD r5      ; ACC = ACC + r5
STA r3      ; r3 = ACC
```

Arithmetic is 64-bit and there is no narrower mode. Code that needs 32-bit wraparound
(ChaCha20, everywhere) masks after each add: `ADD rX` then `AND rMask`, with `rMask`
holding `0xFFFF_FFFF` — two operands below 2³² cannot overflow 64 bits, so the mask *is*
the mod-2³² reduction.

---

## 2. Encoding

Instructions are 32-bit words, stored little-endian, fetched as a 4-byte read at `PC`.
The top 8 bits are always the opcode; the remaining 24 bits are either an immediate or a
register field plus zero padding.

```
R-type           31      24 23   19 18                          0
                 +---------+-------+-----------------------------+
                 | opcode  |  Rs1  |  0 ... 0  (19 bits, unused) |
                 +---------+-------+-----------------------------+

I-type           31      24 23                                 0
                 +---------+------------------------------------+
                 | opcode  |  imm24: signed, sign-extended to 64 |
                 +---------+------------------------------------+

zero-operand     31      24 23                                 0
                 +---------+------------------------------------+
                 | opcode  |  0 ... 0  (24 bits, unused)        |
                 +---------+------------------------------------+
```

`Rs1` is a 5-bit register index, so `r0`–`r31` only; the decoder masks with `0x1F`, so a
register field can never name something that does not exist. 42 opcodes are assigned and
214 are free; `0x00` is deliberately unassigned and traps.

---

## 3. Instruction set

### Immediates — `I-type`, signed 24-bit

| Op  | Mnemonic | Encoding        | Semantics |
| --- | -------- | --------------- | --------- |
| 01  | `LDI`    | `01 imm24`      | `ACC = sext(imm)` |
| 02  | `ADDI`   | `02 imm24`      | `ACC = ACC + sext(imm)` (wrapping) |
| 03  | `SUBI`   | `03 imm24`      | `ACC = ACC − sext(imm)` (wrapping) |
| 04  | `MULI`   | `04 imm24`      | `ACC = ACC × sext(imm)` (wrapping, low 64 bits) |
| 05  | `DIVI`   | `05 imm24`      | `ACC = (i64)ACC ÷ (i64)imm`; **`imm == 0` gives 0** |

The instruction can express −8,388,608 … 8,388,607, and `LDI #-1` really is all ones
because the immediate is sign-extended.

**The assembler's window is wider than the instruction's, and that aliases.** customasm's
`{imm: i24}` accepts any literal whose bit pattern fits in 24 bits — −8,388,608 …
16,777,215 — and encodes the low 24 bits, which the VM then sign-extends. So
`LDI #0x800000` really is −8,388,608, and `LDI #0xFFFFFF` is **−1**, not 16,777,215: it
assembles to the same word as `LDI #-1`. Anything outside that window is refused with
"argument is out of range for type `i24`". Write negatives as negatives.

### Relative jumps — `I-type`, signed 24-bit **word** offset

| Op  | Mnemonic | Taken when |
| --- | -------- | ---------- |
| 20  | `JEZ`    | `ACC == 0` |
| 21  | `JNZ`    | `ACC != 0` |
| 22  | `JGZ`    | `(i64)ACC > 0` |
| 23  | `JLZ`    | `(i64)ACC < 0` |
| 24  | `JMP`    | always |

Target = `PC + imm × 4`, where `PC` is the jump's *own* address (it still holds that while
the instruction runs). Reach is −8,388,608 … 8,388,607 words, about ±32 MiB; overflow
traps `JumpRelativeToBeyondAddress`. The assembler computes the same expression from `$`,
so neither side needs a bias, and a not-taken jump is an ordinary fall-through to `PC + 4`.

`JGZ`/`JLZ` are the only signed tests. `LDI #-1` therefore reads as *less than zero* to
them while `JEZ`/`JNZ` only look at the bits.

### Memory — `R-type`, `Rs1` holds the **address**, not the data

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 30  | `RMB`    | `ACC = zero_extend(u8[Rs1])` |
| 31  | `RMBS`   | `ACC = sign_extend(i8[Rs1])` |
| 32  | `RMH`    | `ACC = zero_extend(u16[Rs1])` |
| 33  | `RMHS`   | `ACC = sign_extend(i16[Rs1])` |
| 34  | `RMW`    | `ACC = zero_extend(u32[Rs1])` |
| 35  | `RMWS`   | `ACC = sign_extend(i32[Rs1])` |
| 36  | `RMD`    | `ACC = u64[Rs1]` |
| 37  | `WMB`    | `u8[Rs1]  = ACC & 0xFF` |
| 38  | `WMH`    | `u16[Rs1] = ACC & 0xFFFF` |
| 39  | `WMW`    | `u32[Rs1] = ACC & 0xFFFF_FFFF` |
| 3A  | `WMD`    | `u64[Rs1] = ACC` |

Multi-byte accesses must be aligned to their own width or they trap `MisalignedAccess`
(§5). Loads never sign-extend unless the mnemonic ends in `S`; stores truncate.

### Register ALU and transfers — `R-type`

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| 50  | `LDA`    | `ACC = Rs1` |
| 51  | `STA`    | `Rs1 = ACC` |
| 52  | `AND`    | `ACC &= Rs1` |
| 53  | `OR`     | `ACC = ACC OR Rs1` |
| 54  | `XOR`    | `ACC ^= Rs1` |
| 55  | `SHL`    | `ACC <<= Rs1` (count > 63 traps `IllegalOperand`) |
| 56  | `SHR`    | `ACC >>= Rs1`, logical |
| 57  | `SHRS`   | `ACC = (i64)ACC >> Rs1`, arithmetic (count > 63 traps) |
| 58  | `ADD`    | `ACC = ACC + Rs1` (wrapping) |
| 59  | `SUB`    | `ACC = ACC − Rs1` (wrapping) |
| 5A  | `MUL`    | 128-bit product: `ACC = low`, **`Rs1 = high`** |
| 5B  | `MULS`   | signed 128-bit product: `ACC = low`, **`Rs1 = high`** |
| 5C  | `DIV`    | `ACC = ACC ÷ Rs1`, **`Rs1 = ACC mod Rs1`**; `Rs1 == 0` → both 0 |
| 5D  | `DIVS`   | signed: `ACC = quotient`, **`Rs1 = remainder`**; `Rs1 == 0` → both 0 |

Shift counts travel in a register, so a shift constant costs a register and two
instructions (`LDI #16; STA r1` … `SHL r1`). Four instructions here destroy `Rs1`:
`MUL`, `MULS`, `DIV`, `DIVS`. Plan register allocation around that.

### Zero-operand

| Op  | Mnemonic | Semantics |
| --- | -------- | --------- |
| F0  | `ZERO`   | `ACC = 0` |
| F1  | `NOT`    | `ACC = !ACC` |
| F2  | `JTA`    | jump to absolute byte address `ACC`; **`ACC = PC + 4`** first |
| F3  | `JRA`    | jump by `(i64)ACC` words relative to itself; **`ACC = PC + 4`** |
| F4  | `LPC`    | `ACC = address of this LPC instruction` |
| F5  | `LSP`    | `ACC = SP` (top of RAM) |
| FF  | `HLT`    | stop; `PC` advances past it like any other instruction |

`JTA`/`JRA` link: they write the return address into `ACC` before transferring. That is
the whole calling convention — see §6.

---

## 4. Semantics that bite

- **Signedness is per instruction, not per register.** `JGZ`, `JLZ`, `SHRS`, `MULS`,
  `DIVS` and `DIVI` reinterpret the same bits as `i64`. Everything else is unsigned or
  wrapping. Adding `LDI #-1` then `SUB` leaves bits that `JGZ` reports as negative,
  because in two's complement they are.
- **Arithmetic wraps, silently.** `ADD`/`SUB`/`MUL` and the immediate forms have no
  overflow trap and no flags, so overflow detection is your code's job (compare before
  and after, or widen with `MUL` before truncating).
- **Division by zero is 0, not a trap.** `DIV`/`DIVS` zero *both* `ACC` and `Rs1`; `DIVI`
  zeroes `ACC` only. `DIVS` also follows the host: `i64::MIN / -1` yields `i64::MIN`,
  remainder 0. Check the divisor yourself if either case matters.
- **`MUL`/`DIV` clobber `Rs1`** with the high half or the remainder. The operand is not
  preserved, so a loop that multiplies repeatedly needs a spare register.
- **A shift count above 63 traps** `IllegalOperand` — it is not masked and not saturated.
  Counts are `u64`, so a negative count is unrepresentable; `SHRS` is what makes a value
  negative, not the count.
- **Immediate literals alias past `0x7FFFFF`.** `#`-immediates accept every 24-bit bit
  pattern, so `LDI #0xFFFFFF` is −1 and `LDI #0x800000` is −8,388,608 rather than the
  positive values those hex strings suggest; only above `0xFFFFFF` (or below
  −8,388,608) does the assembler complain. Anything wider has to be built at runtime (§7).
- **An instruction fetch is a 4-byte read at `PC`**, so a jump target that is not a
  multiple of 4 is `MisalignedAccess` on the *next* step, with the jump already taken
  (and, for `JTA`/`JRA`, the link already in `ACC`).
- **`PC` is the current instruction, not the next.** Relative jumps count from it, `LPC`
  reads it, and the link written by `JTA`/`JRA` is `PC + 4`. Nothing anywhere
  compensates with `− 4`.

---

## 5. Memory model

64-bit addresses, region-tagged in the top byte: bits 63..56 select the region, the low
56 bits are the offset inside it.

| Tag  | Region | Size            | Behaviour |
| ---- | ------ | --------------- | --------- |
| 0x00 | ROM    | 64 MiB          | the image is loaded at offset 0; **stores trap `BusFault`** |
| 0x01 | RAM    | 256 MiB (`main`) | read/write, and **executable** — `PC` may point into it |
| 0x02 | MMIO   | device slots    | slot = bits 55..48, device offset = low 48 bits |
| else | —      | —               | `BusFault` |

- **A label is a ROM offset**, i.e. an address with tag 0, so `LDI #msg` produces a value
  the memory instructions accept directly.
- **RAM starts at `0x0100_0000_0000_0000`** and `SP` is its top
  (`0x0100_0000_1000_0000` with the 256 MiB `main` builds). `SP` never moves, so a stack
  is yours to implement in a register if you need one.
- **Alignment is per access width**, checked before the region is dispatched:
  `addr & (width − 1)` must be 0 for widths 1, 2, 4 and 8. A byte access can never trap
  this way. Because the check precedes dispatch, a misaligned store to ROM reports
  `MisalignedAccess`, not `BusFault`.
- **MMIO is device-dispatched.** Slot 0 is the `StdoutDevice`: a byte stored to offset 0
  of slot 0 — address `0x02_00_0000_0000_0000` — is printed as a character. Reads always
  trap `BusFault`, an access at or past the device's `size()` traps `OutOfBoundAccess` in
  `Memory` before the device is called, and an empty slot is `OutOfBoundAccess` too.
- **ROM is immutable, RAM is not**, which is the only reason self-modifying code works:
  stage instructions into RAM and `JTA` to them.

---

## 6. Control flow

Three families, three different units and bases. Mixing them up is the most common
source of mystery jumps.

| Family        | Opcodes       | Unit       | Base                          | Source of the target |
| ------------- | ------------- | ---------- | ----------------------------- | -------------------- |
| relative      | `JEZ`–`JMP`   | words      | the jump's own address        | instruction immediate |
| absolute      | `JTA`         | bytes      | —                             | `ACC` |
| computed rel. | `JRA`         | words      | the `JRA`'s own address       | `ACC` |

Only `JTA` can leave a memory region, because only it carries a full byte address.

### Call and return

`JTA` and `JRA` write `PC + 4` into `ACC` before transferring, so:

```
        LDI #routine            ; call
        JTA                     ; ACC = return address, jump

routine:
        STA r27                 ; save the link FIRST: ACC is the return address
        ...
        LDA r27                 ; return
        JTA
```

Four consequences, all load-bearing:

1. **The target leaves `ACC` first**, then the link overwrites it — so `ACC` cannot carry
   an argument into a call. Arguments travel in registers (`LDI #7; STA r21`).
2. **The link is written unconditionally** and there is one slot, no stack. A routine
   that calls another must save its own incoming link before it does.
3. **A result cannot come back in `ACC`**: every return path is `LDA rLink; JTA`, and that
   `JTA` writes a fresh link into `ACC`. Return values in registers or in RAM.
4. **The link is a byte address even for `JRA`**, whose offset is in words. A return is
   always `JTA`.

`JTA` validates nothing: a bad target is caught by the next fetch, one instruction later,
with the link already in `ACC`. `JRA` checks its multiplication and addition first, so an
overflowing offset traps with `ACC` untouched.

### Position independence

`LPC` is the only way to read `PC`, and its value is the address of the `LPC` itself — the
same base the relative jumps use. `LPC; ADDI #8` is the manual link, which is what
`JTA`/`JRA` replaced. There is no other way to learn an address without being handed a
label.

---

## 7. Loading constants and addresses

`LDI` can express 24 bits signed (−8,388,608 … 8,388,607). Anything wider is assembled:

```
; ACC = 0x0200_0000_0000_0000  (the StdoutDevice character register)
    LDI #56                 ; ACC = 56, a shift count
    STA r1
    LDI #2                  ; ACC = 2
    SHL r1                  ; ACC = 2 << 56
```

or read out of a `#d64` blob, which costs three instructions and no register:

```
    LDI #dev_reg            ; label of the constant, aligned to 8
    STA r31
    RMD r31                 ; ACC = 0x0200_0000_0000_0000
```

Cheap idioms worth remembering:

| Want | Do |
| ---- | -- |
| all ones | `LDI #-1` (sign extension) |
| `0xFFFF_FFFF` | `LDI #-1` then `SHR` by a register holding 32 |
| any small negative | `LDI #-n` — immediates sign-extend, so `ADDI #-1` decrements |
| a 64-bit address | shift into place, or `RMD` a `#d64` from ROM |
| `RAM base + off` | build the base once, `ADDI #off` (offsets are small and positive) |

---

## 8. Writing assembly with customasm

The toolchain is [customasm](https://github.com/hlorenzi/customasm) driven by
`asm/artisa.inc`. It emits a flat binary with no header or metadata, and the VM copies
that whole file to ROM offset 0 — so a label is a byte offset into the image and doubles
as an address.

```sh
customasm asm/examples/collatz.asm              # writes collatz.bin next to the source
customasm foo.asm -f binary -o out.bin          # explicit form, same result
cargo run --release -- asm/examples/collatz.bin # run it
```

### File skeleton

```
; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; What this program computes, and what a run should produce: the dump register by
; register, the exact stdout bytes, or the trap it dies on.

#include "../artisa.inc"        ; path is relative to this file

start:
    LDI #1
    HLT

; --- data ---
#align 32                       ; #align counts BITS: 32 bits = 4 bytes
table:
    #d32 $le(0x11223344`32)
```

### Directives and rules in `artisa.inc`

| Rule | Effect |
| ---- | ------ |
| `#bankdef rom { #bits 8; #outp 0 }` | 8-bit output units from address 0: labels are byte offsets |
| ``#subruledef reg { r{n: u5} => n`5 }`` | `r0`–`r31` in the 5-bit field; `r32` is an assembly error |
| ``LDI #{imm: i24} => $le(0x01`8 @ imm`24)`` | opcode then immediate, little-endian |
| ``JMP {target: u32} => offset = (target - $) / 4`` | word offset from `$`, via a `$assert`ed range |

`$` is the address of the instruction being assembled. Jumps are emitted as
`(target - $) / 4`, which is exactly what the VM computes at runtime.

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
- **Widen an immediate.** `LDI #0x01000000` is an error ("argument is out of range for type
  `i24`"), never a truncation; values between `0x800000` and `0xFFFFFF` assemble and turn
  negative, which §3 and §4 explain.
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

Without `$le`, `#d32 0x04030201` stores `04 03 02 01` and `RMW` hands back `0x01020304` —
a byte-swapped value that still looks like data. Strings (`#d "…"`) need no wrapper.

### Macros

`#ruledef` with an `asm { … }` body expands to several instructions inline — no call, no
link, no runtime cost:

```
#ruledef {
    load32 {r: reg}, {v: u32} => asm {
        LDI #{v}            ; #{capture} substitutes a number into an immediate
        STA {r}
    }
}

    load32 r3, 0x1000       ; expands to LDI #0x1000 / STA r3
    load32 r4, table+2      ; expressions are fine at the call site
```

Two limits, both verified against customasm 0.14: `#{…}` is a *substitution*, not an
expression — `#{v + 4}` does not parse, and `#{label}` is read as the name of a capture
that does not exist — so anything the macro cannot derive from its arguments is computed
at the call site. customasm itself matches mnemonics without regard to case (`ldi #1`
assembles the same word); the examples keep ISA mnemonics uppercase and macros lowercase
to make the difference visible at a glance.

---

## 9. Faults

| Trap | Raised by |
| ---- | --------- |
| `IllegalInstruction` | an unassigned opcode (including `0x00`) |
| `IllegalOperand` | a shift count above 63 (also a malformed register index, unreachable via the assembler) |
| `JumpRelativeToBeyondAddress` | a relative jump whose target overflows the address space |
| `OutOfBoundAccess` | past the end of ROM or RAM, past the last device slot, or at/past a device's `size()` |
| `BusFault` | an unassigned region, a store into ROM, or a device that refuses |
| `MisalignedAccess` | a load, store or instruction fetch off its width boundary |
| `MaxAllowedCycleExceeded` | the `-c` budget ran out |

Nothing recovers: the run ends, `main` prints the state dump, then the error on stderr,
and exits 1. `Trap` carries no `PC` and no offending word, so the dump is the only clue
about where it happened — which is why an example's header states the exact state a
failing run should reach.

---

## 10. Verifying a program

There is no test harness. The convention, and the only check the project has, is that
every example's header states what a run must produce, and the run is compared against it.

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
- **Budget, not time.** Every instruction costs exactly one tick, branches and `HLT`
  included, so a taken `JMP #0` burns the budget instead of hanging. There is no cycle
  model per instruction — the budget is the only measure.
