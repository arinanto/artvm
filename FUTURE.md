# FUTURE.md — ArtISA v2, what shipped, and what is left

Decision record and work list for the v2 line. Started 11-12-2026; rewritten after the
encoding port landed, and again after v2 became `main` on 11-12-2026.

**Status: v2 is `main`**, merged as a fast-forward on 11-12-2026; v0 is frozen at the
`v0-frozen` tag. Stage 1 is done: the ruleset, the decoder, the step function and all four
in-tree examples are v2. Everything from stage 0 and stages 2–8 is still open, and §10 is
the list. The parity gate was retired rather than passed — §5 records what was checked and
why the gate could not be run.

**Numbering.** `main` runs ArtISA **v2**. v0, the accumulator machine, is tagged
**`v0-frozen`** and takes nothing but critical fixes. The fork is **v2** and not **v1**
because 1 is spoken for by the `.artim` container version, and one number doing two jobs
is how a reader ends up debugging the wrong layer. The
prototype answered the "where does the ISA number live" question by bumping the
container `VERSION` to 2 rather than adding an `isa_version` field; §11 records
that this is now code, not a proposal. The crate is 2.1.0.

---

## 1. What was decided, and what the code does now

| # | Decision | State |
| - | -------- | ----- |
| D1 | Remove the implicit accumulator; every instruction names its destination. | **done** |
| D2 | 32 general registers `r0`–`r31` and nothing else; `r31` is the SP by convention. No register hardwired. | **done** |
| D3 | The v2 encoding is a 1-to-1 port of v0 semantics — no new instructions, no new features, no new semantics. | **broken, deliberately** — `shli`/`shri`/`shrsi` are new (§2) |
| D4 | `lda` and `sta` become `mov rd, rs`; `ldi` keeps its name and meaning. | **done, at the other opcode** — `mov` is `0x51`, not `0x50` (§2) |
| D5 | Work happens on a branch; `main` stays frozen until parity. | **retired** — merged into `main` as a fast-forward without the gate (§5) |
| D6 | Parity means identical program output, not identical instruction counts; the count difference is the measurement. | **half done** — output verified, counts not measurable yet (§5) |
| D7 | A v0 decoder is retained and images record their ISA version. | **open** — `VERSION` is 2, but there is no v0 decoder, so old images do not run |
| D8 | The first Rust backend is a `rustc_codegen_*` dylib emitting customasm text. | recommendation, untouched |

---

## 2. Where the code and this record disagree

Four things shipped differently from the plan. The code wins; this section is what
the next reader needs so the difference is not mistaken for a bug.

1. **Three new instructions.** `shli`, `shri` and `shrsi` (`0x06`–`0x08`) take the
   shift count from the instruction word. That is A4 (§4) delivered *inside* the
   port, which D3 and the old §5 forbade. They use the full 19-bit immediate, so
   the count is 0..=63 at run time and anything else traps `IllegalOperand`; the
   backlog wanted `imm6`. The one consolation is that `validation.asm` test 3 runs
   the register and immediate forms on the same inputs, so a divergence between the
   two spellings fails loudly.
2. **`mov` is `0x51`, not `0x50`.** The prototype reused the retired `sta` slot and
   left `0x50` free, so the port assigned 61 mnemonics rather than the projected 58.
3. **`rlr` has no destination register and keeps its 17-bit byte count.** §3's
   "one deliberate wart" assumed `rlr rd, [rs, #imm12]` next to a wide `wlr`. The
   prototype made both memory forms identical instead: LR is the destination, so
   neither needs the field. The asymmetry to document is gone, not accepted.
4. **`validation.asm` test 2's lpc delta is 8, not 12.** v0 read 12 because an `sta`
   sat between the two `lpc`s; `lpc rd` removes that word.

---

## 3. What the port produced, by the numbers

| Program | v0 instructions | v2 instructions | v0 bytes | v2 bytes |
| ------- | --------------- | --------------- | -------- | -------- |
| `stdout.asm` | 17 | 8 | 94 | 58 |
| `fileprint.asm` | 42 | 22 | 184 | 88 |
| `call.asm` | 137 | 85 | 548 | 340 |
| `validation.asm` | 588 | 422 | 2488 | 1824 |

Byte counts include data: 26 bytes of message in `stdout`, 16 bytes of address
table in v0's `fileprint` (gone in v2, the bases are built with `shli`), 136 bytes
of `#d64` constants in `validation`.

Per-program savings are all destination work: `ldi #x; sta rN` collapsing to
`ldi rN, #x`, `lda rA; sub rB; jnz` collapsing to `sub rA, rB; jnz rA`, and the
`sta`/`lda` pairs around every callee disappearing. The call/return machinery is
byte-identical in design to v0; what got cheaper is everything that used to stage
values through ACC.

For `stdout.asm` the loop body went from 7 instructions to 4 (post-index folded the
cursor bump) and setup from 9 to 3. For `validation.asm`, which is equality-heavy,
the gain is smaller — a comparison that needs a copy still costs one.

Two register conventions emerged independently in the examples and happen to agree:
**r0** is the status/result register, **r10** carries arguments and returns across
calls, **r15** holds the comparison difference, **r20** the empty-stack mark, **r31**
the SP. Stage 4 is where that stops being folklore.

---

## 4. The additive backlog, updated

A1, A2, A3, A4 and A5 have landed. The order below is the one they landed
in, which is also the order a compiler needed them: the address first, then the
condition, then the bitwise conveniences.

| # | Addition | State | Why it is still worth it |
| - | -------- | ----- | ------------------------ |
| A1 | `lpc rd, #imm19` — PC-relative address load | **done**, by spending `lpc`'s unused 19 bits instead of a new opcode | Landed as `rd = PC + imm19` on `0xF2`, with `lpc rd` kept as a ruleset alias for an immediate of 0, so no existing image changed. That is the `8+5+19` encoding this row asked for, paid for out of a field `lpc` was not using, which leaves `0x50` free. `lpc rd, #(label - $)` is the position-independent address, and the `lpc rd; addi rd, #(label - $ + 4)` workaround is now one instruction with no hand-computed bias. |
| A2 | `cmp` / `cmps` / `fcmp rd, rs1, rs2` | **done**, as −1/0/+1 at `0x69`–`0x6B` | The mask form won the 0/1-versus-0/−1 question: `−1` is all ones, so `cmp; shrsi #63` is the branchless condition, and `jez`/`jgz`/`jlz` each test one outcome of the value the compare already produced. Signedness is per instruction and there are no flags, so it took three mnemonics rather than the planned two: `cmp` reads u64, `cmps` i64 and `fcmp` f64. `fcmp` is not IEEE — it orders by `total_cmp`, so a positive NaN is greater than `+inf` instead of unordered, which makes `fcmp; jgz` true for NaN where `flt`/`fle`/`feq` answer 0. |
| A3 | `andi` / `ori` / `xori rd, #imm19` | **done**, at `0x09`–`0x0B` | The old README reserved `0x06` for this and the shift immediates took it, so these took the first free opcodes above them. Constant construction and mask tests now cost one instruction each. Sign extension is the trap the row did not anticipate: `#0xFF` is +255, but `0x40000`–`0x7FFFF` has bit 18 set and arrives negative, so `#0x7FFFF` is AND with all ones rather than a 524,287 mask. |
| A4 | `shli` / `shri` / `shrai rd, #imm` | **done**, at `imm19` rather than the planned `imm6` | — |
| A5 | Seeded RNG | **done**, as a second port at offset 8 plus `--seed N` | `0xFF` answers two offsets now. Offset 0 still goes to the OS on every read and repeats under no seed; offset 8 draws from the machine's own SplitMix64, seeded at boot, which `--seed N` pins on both `artvm run` and `artvm asm --run` (a host seed when the flag is absent). The state sits behind a `Cell` so a read advances it without `read` taking `&mut self`. `validation.asm` test 13 covers the new port seed-agnostically — the guest cannot see the seed, so it asserts that two draws differ and that a narrow read is a zero-extended prefix of its own draw, not an expected value. Test 12 keeps offset 0, which stays probabilistic by design. |

---

## 5. What was verified, and what could not be

Parity was meant to be the merge condition: on the same inputs, v2 produces the same
output as v0 for every program in the table, with instruction counts differing as the
experiment rather than as the criterion. That gate was retired on 11-12-2026 instead of
passed, and this section is the record of which rows were actually checked.

Two reasons it was retired rather than met. The three harnesses are benchmark programs
that now live in another project, so the table cannot be closed in this tree at all. And
the three prerequisites below were never properties of v0 — v0 had no cycle reporting, no
seeded RNG, and being the only machine it never had a second decoder — so waiting for them
bought nothing that merging has now lost.

| Program | Oracle | v2 state |
| ------- | ------ | -------- |
| `asm/examples/validation.asm` | `r30 = 0x7FFF` | **passes** |
| `asm/examples/call.asm` | `123456789AB` | **passes** |
| `asm/examples/stdout.asm`, `fileprint.asm` | stdout text | **passes** |
| AES-128 harness | published test vectors | **not in this repo** |
| ChaCha20 harness | published test vectors | **not in this repo** |
| RSA-2048 keygen | nothing reliable; needs a pinned seed, which `--seed` now gives | **not in this repo** |

The three crypto harnesses were moved out by `3a44c71` ("cleanup examples by moving
other programs outside of this project") on 09-12-2026, along with `matmul`,
`collatz`, `misaligned` and `romdata`. They were benchmarks before that and they are
benchmarks now: nothing in v0 ever tested against them, so stage 2 is a port of programs
to measure, not a correctness gate anyone was holding open.

What the merge did break is the container: a version-1 `.artim` no longer loads, and
`v0-frozen` is where the sources that produce one live.

Three things are still missing, and none of them is a regression — v0 had none of them
either. Together they are what turns "the output matched" into "this is provably the same
program":

1. **Report spent cycles.** `run()` still returns `Ok(())` and drops `it`, so nothing
   can assert an instruction count. D6's measurement has no instrument. This is the
   smallest item here and it unblocks all the others in this list.
2. **A retained v0 decoder.** `VERSION` is 2 and this build reads only v2, so the
   v0 images cannot be run side by side. Without that, every parity claim above is
   argued from the source and the expected output, never demonstrated by two
   machines on one input.

---

## 6. Stage 4 is the cheapest thing left

The ABI is not written down. Four examples independently settled on the conventions
in §3, which is exactly the situation where a written ABI is worth its cost: it is
reviewable without a compiler, it is the one artifact a hand-written call chain can
prove, and stage 5 inherits whatever it says.

It needs, at minimum: which register carries a return value (r0 by current
convention), which carry arguments (r10 first, and then what), which are
caller-saved versus callee-saved (nothing is saved today, because nothing is
shared), the stack pointer register and its alignment rule (r31, 8-byte aligned
because `wlr`/`rlr` move doubles), the frame layout (push LR at `[r31, #-8]!`),
and how a trap is reported to the program (today: it ends the run, so the answer is
"it isn't").

`asm/examples/call.asm` is already the three-function hand-written chain the stage
asks for; the write-up is what is missing.

---

## 7. Stages, with status

| Stage | Deliverable | State |
| ----- | ----------- | ----- |
| 0 | §5 prerequisites: cycle reporting, `isa_version` + dual decoder (seeded RNG landed with A5) | **open** |
| 1 | v2 encoding: ruleset, decoder, `step`, examples | **done** |
| 2 | Port the three crypto harnesses | **blocked** — files are not in this repo |
| 3 | A1–A5 | **done** |
| 4 | ABI written down; a hand-written 3-function call chain as its test | **open** — the chain exists (`call.asm`), the write-up does not |
| 5 | Scalars-only backend: `fn(u64,u64)->u64`, `if`, `loop`, calls | untouched |
| 6 | `core` builds | untouched |
| 7 | `f64` | untouched |
| 8 | `alloc`, `Vec`, `String` | untouched |

Order for what is left: **cycle reporting → ABI → dual decoder when the harnesses
return → stage 5.** A1–A3 have landed, which retires the three
items a scalar backend needed on its first instruction: an address, a condition and
a mask are one instruction each now, so the backend work is no longer blocked on the
encoding.

---

## 8. Is a Rust backend possible?

Unchanged from the original analysis, and the port strengthened it.

| Route | What it is | Size | Verdict |
| ----- | ---------- | ---- | ------- |
| LLVM target in a fork | TableGen description, ISel, MC layer, then rustc rebuilt against a custom LLVM | 15k+ lines; out-of-tree targets are not really supported; rustc's LLVM is pinned | **rejected** |
| `rustc_codegen_artisa` dylib | `CodegenBackend` + `WriteBackendMethods`, entry point `__rustc_codegen_backend`, loaded with `-Zcodegen-backend=…` | 2k for scalars, 6–10k for `core` | **recommended** |
| MIR-text translator | `--emit=mir` / `-Zdump-mir`, parse, emit asm; no `rustc_private` | 2–4k + a parser for an unstable format | viable hedge |
| Own frontend / C path | subset of Rust, or C through a small C compiler | 5k+ | fallback only |

The LLVM route is rejected on one specific ground beyond size: a fixed-destination
form is the one shape LLVM handles badly, which is why `llvm-mos` needed a 2 GB
fork for the 6502. **v2 removes that argument entirely.** What remains is not the
ISA but everything downstream of instruction selection.

### Emission strategy

Emit **customasm text**, not bytes: the assembler is embedded in `artvm`, its syntax
is stable, and it already places labels, `#d64` constants, alignment and banks. The
"linker" is a concatenation of per-crate assembly with duplicate-symbol checking —
legitimate because Rust mangling makes symbols globally unique and
`-Ccodegen-units=1 -Clto` keeps the crate count small.

### Target profile

`#![no_std]` + `core` (+ optional `alloc` over a bump allocator),
`#[no_mangle] extern "C" fn _start()`, `-Cpanic=abort`, `-Ccodegen-units=1`,
`-Clto`. Target spec: `os: none`, `env: none`, `pointer-width: 64`,
`relocation-model: static`, `panic-strategy: abort`, `max-atomic-width: 0`,
`atomic-cas: false`, `single-thread: true`, `eh-frame-registration: false`,
`crt-objects-fallback: none`.

### Toolchain gaps the backend inherits

| Gap | Consequence |
| --- | ----------- |
| No object format, no relocations, no symbol table | whole-program, text-asm model |
| No linker | concatenation + duplicate check; the image ceiling becomes explicit |
| Absolute label reach is 256 KiB (`ldi rd, #label`, 19 bits) | A1 has landed: `lpc rd, #(label - $)` reaches any label relatively, so an image past 256 KiB needs a different spelling, not a wider field |
| No debug info | the state dump is the debugging surface |
| Unaligned access traps | `#[repr(packed)]` and `read_unaligned` must lower to byte loops; never fold 4×`u8` into a `wmw` |
| Tagged pointers | only bits 55..0 are offset; arithmetic that reaches bit 56 changes region instead of trapping |

### Semantics the backend must handle itself

- **Integer division by zero.** Rust panics; the ISA yields 0 silently. Decide and
  document before a backend exists (§11).
- **Overflow checks.** With `-Coverflow-checks=on` every `+`/`-`/`*` needs
  `*_with_overflow`, which is still a sequence of several instructions — A2 landed the
  compare, not a flags register, so the overflow test remains a sign analysis.
- **Ordering comparisons.** A2 landed: `cmp`/`cmps`/`fcmp` write −1/0/+1, so `<` is one
  instruction plus a branch on the sign. The wrapping-subtraction workaround died with it.
- **`f64 as i64`** — `fcdl`/`fcdls` truncate toward zero and saturate with NaN → 0,
  matching Rust's `as` exactly.
- **NaN canonicalisation** to `0x7FF8_0000_0000_0000` makes bitwise float results
  non-portable across platforms; correctness is unaffected, test expectations are.
- **`feq`/`flt`/`fle` have no unordered result**, so `!=`, `>=`, `>` and `is_nan`
  are combinations and a hand-built `flt; not` is wrong for NaN.
- **Variable shifts must be masked to 0..63** before emitting `shl`; the ISA traps
  above 63 and LLVM treats out-of-range shifts as poison.
- **`f32` is absent**; LLVM legalises it by promotion to `f64`, which double-rounds.

---

## 9. Immediate widths across RISCs (unchanged reference)

The question that drove this: is 19 bits (12 for memory) unusually narrow? No — the
field is whatever is left after the opcode, the register fields and the flags:

```
imm_bits = 32 − opcode − 5 × (number of register fields) − flag bits
```

| ISA | Opcode | Register fields | Immediate | Effective reach |
| --- | ------ | --------------- | --------- | --------------- |
| MIPS32 I-type | 6 | 2×5 | 16 | ±32,767 |
| MIPS32 J-type | 6 | none | 26 words | 256 MB region |
| ARM A32 | 12 (incl. condition) | 2×4 | 12 | `imm8` rotated |
| ARM Thumb `MOVS` | — | 1×3 | 8 | 0–255 |
| ARM Thumb-2 | — | 3–4×4 | 12 | ±4095, or an 8-bit bitmask |
| RISC-V I | 7 | 2×5 + 3 | 12 | ±2048 |
| RISC-V S | 7 | 2×5 + 3 | 12 | ±2048 |
| RISC-V B | 7 | 2×5 + 3 | 13 << 1 | ±4 KiB |
| RISC-V U | 7 | 1×5 | 20 << 12 | upper 20 bits of a constant |
| RISC-V J | 7 | 1×5 | 21 << 1 | ±1 MiB |
| AArch64 `ADD imm` | 11 | 2×5 | 12 (+1 sh) | 4095, or 4095 << 12 |
| AArch64 `LDR` | 11 | 2×5 | 12 scaled | 32 KiB for 8-byte loads |
| AArch64 `LDUR` | 11 | 2×5 | 9 | ±256 |
| AArch64 `MOVZ` | 11 | 1×5 | 16 (+2 sh) | 16 bits at 4 positions |
| **v2 ALU immediate** | 8 | 1×5 | **19** | **±262,144** |
| **v2 memory** | 8 | 2×5 + 2 | **12** | **±2048** |
| **v2 conditional jump** | 8 | 1×5 | 19 words | ±1 MiB |
| **v2 unconditional jump** | 8 | none | 24 words | ±32 MiB |

The five techniques every ISA uses to live with narrow fields, and what v2 does:

1. **Split by family.** Branches get more bits than loads because a jump needs no
   destination. v2 does this: `jmp` keeps all 24 bits.
2. **Scale by alignment** — free compression where misalignments cannot be
   represented. **v2 keeps byte counts unscaled on purpose**: `rmd rd, [r5], #1`
   walking overlapping doubles and trapping on the second is a lesson worth
   keeping, and scaling would make the misalignment trap unreachable.
3. **Build constants, don't encode them.** v2's idiom is `ldi rd, #imm19` +
   `shli rd, #k` + `ori rd, #imm19` (all three landed: `andi`/`ori`/`xori` sit at
   `0x09`–`0x0B`).
4. **Steal bits where the family needs no registers.** v2's `jmp` already keeps 24
   bits, and 8-bit opcodes leave 190-odd slots free.
5. **Put constants in memory, or address relative to PC.** ARM's literal pool,
   AArch64 `ADRP`, RISC-V `auipc`. This is the technique that matters most and it
   is not about immediates at all: see A1.

**Conclusion: do not widen anything.** v2's fields are at or above industry norms,
and the only constant a compiler emits that never fits is an *address* — which is a
PC-relative problem, not an immediate-width problem.

---

## 10. What is left, in order

1. **Cycle reporting** (§5.1). Smallest change with the widest effect: it is what
   D6 measures, and without it no port can be compared, only admired.
2. **The ABI** (§6). Cheap, reviewable without a compiler, and stage 5 inherits it.
3. **The v0 decoder** and the harnesses, which unblock stage 2 and the side-by-side
   comparison together, now that A5's seed is not in the way.
4. **Docs**: done, and kept done. `README.md`, `MANUAL.md`, `asm/README.md` and the
   module docs in `src/` describe v2, all three prose files state that v0 is at
   `v0-frozen` rather than that v2 is a branch, and A1/A2/A3 now appear in the
   instruction tables and the opcode maps rather than in the "still missing" list.

A1, A2 and A3 landed together, which retires the compiler blockers that filled the
top of this list: an address, a condition and a mask are now one instruction each.
A5's seed landed after them, so what is left is the tooling around the list.

---

## 11. Open decisions

- **Division by zero and `i64::MIN / -1`.** The VM currently yields 0 for a zero
  divisor (`div`, `divs`, `divi` agree) and wraps `i64::MIN / -1` to `i64::MIN`.
  Rust panics on both. A backend cannot match "silently 0"; decide trap versus 0
  and write it down here and in `instruction.rs`.
- **Faults carry no context.** `Trap` has no `pc` and no offending word, so a
  report names the kind of failure but not where. Worth fixing before a compiler
  produces faults nobody wrote by hand.
- **Cycle counting is per-`run` and reset**, so two calls get two full budgets.
  Whatever reporting D6 needs must survive that.
- **`0x50` is free.** A1 landed inside `lpc` instead of taking this slot, so it is
  still open: `mov` could move there to match the old plan, or it could hold something
  new. Nothing depends on it.
- **The v0 decoder's home** (D7). A second `decode` in the same enum, or a separate
  decoder behind the container version? The second is cleaner and is what keeps
  "one hypothesis" during the remaining stages.

---

## 12. Rejected, and why it stays rejected

- **Three-address register-register.** `op | rd | ra | rb` leaves 9 bits, and a
  MIPS-style `addi rt, rs, imm16` needs 26 operand bits. Two-address with an
  explicit destination is the ceiling of a 24-bit operand field, and it is what v2
  is. Note that `mul`/`div`/`feq`/`flt`/`fle` *do* spend three register fields —
  they can, because they carry no immediate. A three-address `add rd, ra, rb` would
  fit at a free opcode if the copy it saves ever matters; it is a shape change, not
  a new capability, so it still waits behind the tooling.
- **An LLVM target.** §8.
- **Variable-length instructions or multi-word immediates** (MSP430/x86 style). They
  solve the immediate problem by giving up fixed width, one of v0's genuinely good
  properties.
- **A hardwired zero register.** `zero rd` already exists and costs nothing.
- **Scaling memory offsets by access width.** It would make the `MisalignedAccess`
  trap unreachable instead of reachable. Held in reserve if ±2 KiB ever pinches.
- **A separate FP register file or FP status word.** The file landed in v2 anyway
  (`f0`–`f31`, with `fmbrf`/`fmbfr` as the bit-transparent register crossing), because
  the two-bank split turned out to cost one dump section and no encoding; the
  *status word* stays rejected — rounding is fixed and one canonical NaN keeps the
  machine's state list short enough to print.
