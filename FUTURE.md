# FUTURE.md — ArtISA v2 and the compiler

Decision record and design notes for what comes after `artvm 0.5.x`. Written 11-12-2026,
after two weeks of building the ISA, the VM and three working assembly harnesses.

**Status: nothing in this document is implemented.** The v0 design described in `README.md`,
`MANUAL.md` and `asm/README.md` is frozen and remains the truth for `main` until v2 reaches
parity.

**Numbering.** `main` runs ArtISA **v0**, the accumulator machine, and the `.artim` container
format is version 1. The fork is called **v2** and not v1 because 1 is already spoken for by
that container version, and one number doing two jobs is how a reader ends up debugging the
wrong layer. Whether a v2 image bumps the container version to 2 or carries a separate
`isa_version` field is still open — see §11.

---

## 1. What is decided

| # | Decision | Status |
| - | -------- | ------ |
| D1 | ArtISA v2 removes the implicit accumulator. Every instruction names its destination. | decided |
| D2 | 32 general registers `r0`–`r31` and nothing else; `r31` is the stack pointer **by convention**, exactly as today. No register is hardwired. The `rN` spelling stands — no `xN` rename. | decided |
| D3 | The v2 encoding is a 1-to-1 port of v0 semantics. **No new instructions, no new features, no new semantics** in the port. | decided |
| D4 | `lda` and `sta` are both replaced by `mov rd, rs`. `0x51` is retired; 59 assigned opcodes become 58. `ldi` keeps its name and its meaning: load an immediate into a named register. | decided |
| D5 | Work happens on a branch; `main` stays frozen until v2 reaches parity against the three harnesses and the example programs. | decided |
| D6 | Parity means **identical program output**, not identical instruction counts. Instruction counts are expected to differ, and the difference is the fork's measurement. | decided |
| D7 | A v0 decoder is retained after the merge, and the `.artim` container records the ISA version — either by bumping `VERSION` or by adding a field — so v0 images keep running. | decided |
| D8 | The first Rust backend is a `rustc_codegen_*` dylib emitting **customasm text**, not an LLVM target and not a linker-based toolchain. | recommendation, not yet decided |

The reason D3 exists: the fork's only job is to change operand shape. Every new feature
deferred to §7 is deferred on purpose, so that when something breaks during the port there is
exactly one hypothesis.

---

## 2. Why the accumulator goes

v0 is an accumulator machine: `ACC` is the implicit destination and left operand of most
instructions. That shape taught the right lessons — it is the 6502/8051 world, it makes
`lda`/`sta` explicit, and its 2-bit memory operand with pre/post-index and writeback is the
best part of the design. Two weeks of writing real programs against it, however, produced a
consistent tax:

```
lda r3          ; ACC = r3
add r5          ; ACC = ACC + r5
sta r7          ; r7  = ACC
```

Three instructions for `r7 = r3 + r5`, and two of them exist only because the destination is
fixed. The same reason makes every conditional need its value moved into `ACC` first, makes
`select`/`cmov` unexpressible, and forces the multi-result ops (`mul`, `div`) to spend a
second register field on the result `ACC` cannot hold.

**The honest accounting.** With an allocator, explicit-destination two-address is never worse
and usually better:

| Case | v0 (ACC) | v2 (explicit `rd`) |
| ---- | -------- | ------------------ |
| `c = a + b`, `c == a` (the common case) | 2 (`lda`, `add`) | **1** (`add c, b`) |
| `c = a + b`, `c != a` | 2 (`lda`, `add`)… `sta` = 3 | 2 (`mov c, a`; `add c, b`) |
| Branch on a computed value | needs `sta`/`lda` shuffle | `jez rN, target` |

So the fork does **not** cost the allocator-free bootstrap: a correct first backend can still
spill every local to a stack slot and use `mov` as its only bridge, exactly as it used `sta`
and `lda`. It simply stops paying for a fixed destination. Expect 1.5–2× fewer ALU
instructions on compiler output — a projection, not a measurement, until §11 stage 2.

What is genuinely lost: the accumulator was the *distinctive* part of ArtISA, and losing it
moves the machine toward generic RISC. Given `AGENTS.md`'s stated purpose — genuine mental
models, not shipping speed — that is the right trade: the ACC ceiling has been felt and
learned, and keeping the design past that point costs more than it teaches.

---

## 3. The v2 encoding

32-bit words, 8-bit opcode, so 24 operand bits. Every form below fills the word exactly.

| Family | Layout | Immediate | Reach |
| ------ | ------ | --------- | ----- |
| Immediate | `op \| rd:5 \| imm:19` | 19-bit signed | ±262,144 |
| Register (one source) | `op \| rd:5 \| rs:5 \| 14 free` | — | — |
| Register (two sources) | `op \| rd:5 \| rs1:5 \| rs2:5 \| 9 free` | — | — |
| Conditional jump | `op \| rs:5 \| offset:19` (words) | 19-bit signed | ±524,288 words = ±2 MiB |
| Unconditional jump | `op \| offset:24` (words) | 24-bit signed | ±8,388,608 words = ±32 MiB |
| Register jump | `op \| rs:5 \| 19 free` | — | — |
| Memory (load/store) | `op \| rd:5 \| rs:5 \| pre:1 \| wb:1 \| imm:12` | 12-bit signed bytes | ±2048 |
| `wlr` only | `op \| rs:5 \| pre:1 \| wb:1 \| imm:17` | 17-bit signed bytes | ±65,536 |
| Link register | `op \| rd:5 \| 19 free` (or 5 + 5 for the memory forms) | — | — |
| Zero-operand | `op` (`rtl`, `nop`, `hlt`) | — | — |

Opcode assignment is unchanged from v0 except: `0x50 lda` becomes `0x50 mov rd, rs`, and
`0x51 sta` is retired. Everything else keeps its opcode and its meaning.

### The three casualties

These are arithmetic, not choices. Removing `ACC` and naming a destination costs five bits per
instruction, and those bits come out of the immediate fields.

1. **24 → 19 bits of immediate.** `ldi #label` therefore reaches a **256 KiB ROM**, not 8 MiB.
   Every image in this tree is kilobytes, so nothing breaks today, but it becomes a hard
   ceiling that must be documented and checked, and it makes a future large-image scheme need
   base-register or PC-relative addressing much earlier than v0 would have.
2. **17 → 12 bits of memory offset.** The memory operand `{rs, pre, wb, imm17}` was already a
   full field; the destination register has nowhere else to come from. ±2048 bytes is *wider
   than AArch64's `LDUR`* (±256) and about RISC-V's `imm12` (also ±2048). Frames and structs
   past 2 KiB need a computed base, which is what every compiler does anyway.
3. **`lda` + `sta` → `mov rd, rs`.** The pair collapses into one instruction, because with an
   explicit destination `ACC = r3` followed by `r1 = ACC` *is* `r1 = r3`. `sta` has nothing
   left to do and `lda` has nothing left to be: both are a register-to-register move.

### One deliberate wart

`wlr [rs, #imm17]` keeps its 17-bit byte count because it writes `LR` and needs no destination
register, while `rlr rd, [rs, #imm12]` must shrink. This asymmetry is accepted for D3
semantics parity. Uniformising it later costs nothing but range.

### What survives the fork untouched

The parts that matter, and that v0 got right:

- `mul`/`muls` writing the **high** 64 bits of the product to `rs2` — cheaper than ARMv7-M for
  `u128`.
- `div`/`divs` writing the **remainder** to `rs2` — fused divmod, so `%` costs the same as `/`.
- `f64` in the ordinary registers, no FP state.
- Pre/post-index with a writeback flag: `wlr [r31,#-8]!` / `rlr [r31],#8` is a
  one-instruction push/pop, matching ARM's `stmdb`/`ldmia` frame convention.
- Byte-addressable, little-endian, region-tagged 64-bit memory; ROM immutable; RAM executable.
- A step either advances or branches, never both; `PC` is the current instruction.

---

## 4. Immediate widths across RISCs

The question that drove this section: is 19 bits (and 12 for memory) unusually narrow? No. The
field width is whatever is left after the opcode, the register fields and the flags:

```
imm_bits = 32 − opcode − 5 × (number of register fields) − flag bits
```

MIPS32 is the clearest case: 6 + 5 + 5 + **16** = 32 exactly. There was no decision to give
`addi` 16 bits. Two-address is why v2 beats it.

| ISA | Opcode | Register fields | Immediate | Effective reach |
| --- | ------ | --------------- | --------- | --------------- |
| MIPS32 I-type | 6 | 2×5 | 16 | ±32,767 |
| MIPS32 J-type | 6 | none | 26 words | 256 MB region |
| ARM A32 | 12 (incl. condition) | 2×4 | 12 | `imm8` rotated — any byte lane |
| ARM Thumb `MOVS` | — | 1×3 | 8 | 0–255 |
| ARM Thumb-2 | — | 3–4×4 | 12 | ±4095, or 8-bit repeated bitmask |
| RISC-V I | 7 | 2×5 + 3 | 12 | ±2048 |
| RISC-V S | 7 | 2×5 + 3 | 12 | ±2048 (split across the word) |
| RISC-V B | 7 | 2×5 + 3 | 13 << 1 | ±4 KiB |
| RISC-V U | 7 | 1×5 | 20 << 12 | upper 20 bits of a constant |
| RISC-V J | 7 | 1×5 | 21 << 1 | ±1 MiB |
| AArch64 `ADD imm` | 11 | 2×5 | 12 (+1 sh) | 4095, or 4095 << 12 |
| AArch64 `LDR` | 11 | 2×5 | 12 scaled | 32 KiB for 8-byte loads |
| AArch64 `LDUR` | 11 | 2×5 | 9 | ±256 |
| AArch64 `MOVZ` | 11 | 1×5 | 16 (+2 sh) | 16 bits at 4 positions |
| AArch64 `ADRP` | 11 | 1×5 | 21 << 12 | ±4 GiB, page-relative |
| x86-64 | — | — | 8/32 (variable length) | full width |
| MSP430 | — | 2×4 | 16 as a second word | full width |
| AVR `LDI` | 4 | 1×4 | 8 | 0–255 |
| **v2 ALU immediate** | 8 | 1×5 | **19** | **±262,144** |
| **v2 memory** | 8 | 2×5 + 2 | **12** | **±2048** |
| **v2 conditional jump** | 8 | 1×5 | **19 words** | **±2 MiB** |

The five techniques every ISA uses to live with narrow fields, and what v2 should take:

1. **Split by family.** Branches get more bits than loads because a jump needs no destination
   (RISC-V `jal` is 21 bits with one register field). v2 already does this.
2. **Scale by alignment** — free compression, since misalignments cannot be represented:
   AArch64 `LDR` ×8, RISC-V branches ×2, ARM's rotate-encode, AArch64 logical immediates.
   **v2 keeps its offsets unscaled on purpose**: a byte count is a byte count, `rmd [r5], #1`
   walking overlapping doubles and trapping on the second is a lesson worth keeping. Scaling
   is the escape hatch if ±2 KiB ever pinches, and it would make the misalignment trap
   impossible instead of merely reached.
3. **Build constants, don't encode them.** MIPS `lui`+`ori`; AArch64 `movz`/`movk` ×4;
   RISC-V `lui`+`addi` chains. v2's idiom is `ldi rd, #imm19` + `shli rd, #k` + `ori rd, #imm19`.
4. **Steal bits where the family needs no registers.** MIPS `jal`, the 6502's 16-bit absolute
   address. v2's `jmp` already keeps all 24 bits. The 8-bit opcode is the cheapest place to
   buy back one bit everywhere — 197 opcodes are free — but it costs a non-byte-aligned
   decode and a full ruleset rewrite, and 19 bits is enough.
5. **Put constants in memory, or address relative to PC.** ARM's literal pool, AArch64
   `ADRP`, RISC-V `auipc`. This is the technique that matters most, and it is not about
   immediates at all: see §7.

**Conclusion: do not widen anything.** v2's fields are at or above industry norms, and the only
constant a compiler emits that never fits is an *address* — which is a PC-relative problem, not
an immediate-width problem.

---

## 5. Decided: no new features in the port

The port is a re-encoding, not a redesign. Instruction set, semantics, traps, memory model,
device map, assembler workflow: all unchanged. Mnemonics keep their names except `lda` and
`sta`, which become the single `mov rd, rs`; operand shapes gain an explicit destination and
nothing else moves.

`src/instruction.rs` is the ground truth for the port. The ruleset is derived from it
**after** the instruction table changes, never ahead of it — `asm/artisa.ruleset.asm` is a
second copy of that table, not a specification of its own. Do not draft a v2 ruleset to
decide the encoding; decide it in `instruction.rs`, then transcribe.

This is a discipline, not a compromise. Anything below in §7 that lands during the port
doubles the number of hypotheses when a harness changes its output. One axis per pass.

---

## 6. Parity: what "done" means

v2 is merged when, on the same inputs, it produces the same output as v0 for:

| Program | Oracle |
| ------- | ------ |
| `asm/examples/validation.asm` | self-checking; `r30 = 0x7fff` in the dump |
| `asm/examples/call.asm` | self-checking call/return/stack exercise |
| `asm/examples/stdout.asm`, `fileprint.asm` | stdout text |
| AES-128 harness | published test vectors |
| ChaCha20 harness | published test vectors |
| RSA-2048 keygen | **nothing reliable yet — see below** |

Output equality is the gate; **instruction counts will differ and that difference is the
result of the experiment**, to be recorded rather than matched.

Three cheap prerequisites, before the first opcode changes. Together they turn "the vectors
still pass" into "the port is provably the same program":

1. **Report spent cycles.** `run()` currently discards the budget counter, so nothing can
   assert instruction counts. Surface it. Then each ported harness must match output, and its
   count is recorded as the measurement of D1. Without this, a port that silently rewrites
   logic instead of re-encoding it is invisible.
2. **Seed the RNG.** RSA keygen reads region `0xFF`, which has no seed, so the one harness with
   the most complex port cannot be verified by output. A seed is required before the port, not
   after.
3. **`isa_version` in the `.artim` container.** The container version and the ISA version are
   different things; today `VERSION` tracks the container. Add the ISA version, keep a v0
   decoder permanently, and v0 images keep running — which also means both machines can be run
   side by side on the same vectors, the best correctness oracle available.

### Branch workflow

`main` stays frozen at v0 (critical fixes only). Work lands on the fork branch, merges when
§6's parity table is green. The v0 manual remains available at its tag; `MANUAL.md` on the
branch documents v2. `src/instruction.rs` carries both decoders after the merge.

---

## 7. After parity: the additive backlog, ranked

Each of these lands in free opcode space, is individually optional, and none of them is
required for the port. Ordered by payoff per bit of encoding.

| # | Addition | Why | Encoding |
| - | -------- | --- | -------- |
| A1 | `lpc rd, #imm19` — PC-relative address load | Turns every global, string and function-address reference from 3–4 instructions into 1. This is the `ADRP` lesson: addressing, not immediates, is what forces new opcodes on RISCs. It also gives the eventual linker a code model and removes the base-register hack RAM addressing needs | `8 + 5 + 19` |
| A2 | `cmpu` / `cmps` → borrow or less-than into `rd` | There is no carry; every unsigned compare and every `*_with_overflow` is a 5–7 instruction branchless sequence today. The largest single code-size tax on a compiler backend | `8 + 5 + 5 + 5` |
| A3 | `andi` / `ori` / `xori rd, #imm19` | `0x06` is already reserved for this in `README.md`. Constant construction and bitmask tests without a register round-trip | `8 + 5 + 19` |
| A4 | `shli` / `shri` / `shrai rd, #imm6` | A shift by a constant currently costs `ldi #n; shl rT` and a register for the count | `8 + 5 + 6` |
| A5 | Seeded RNG (if not already done in §6) | Reproducibility for every future test | VM change, no ISA change |

All five fit with room to spare. A1 and A4 are the two a compiler notices most.

---

## 8. Is a Rust backend possible?

**Yes.** ArtISA is *more* capable than three targets Rust already ships (`thumbv6m`, `avr`,
`msp430`): 64-bit words, 32 registers, hardware multiply **and** divide with remainder, native
`f64`, pre/post-indexed memory with writeback. What is missing is not the ISA but everything
downstream of instruction selection.

### Routes, costed

| Route | What it is | Size | Verdict |
| ----- | ---------- | ---- | ------- |
| LLVM target in a fork | TableGen description, ISel, MC layer, then rustc rebuilt against a custom LLVM | 15k+ lines (the Cpu0 tutorial's minimal backend is ~15k); out-of-tree LLVM targets are not really supported; rustc's LLVM is pinned | **rejected** |
| `rustc_codegen_artisa` dylib | `CodegenBackend` + `WriteBackendMethods`, entry point `__rustc_codegen_backend`, loaded with `-Zcodegen-backend=…` | 2k for scalars, 6–10k for `core` | **recommended** |
| MIR-text translator | `--emit=mir` / `-Zdump-mir`, parse, emit asm; no `rustc_private` | 2–4k + a parser for an unstable text format | viable hedge |
| Own frontend / C path | subset of Rust, or C through a small C compiler | 5k+ | fallback only |

The LLVM route is rejected on one specific ground, beyond size: the fixed-destination form is
the one shape LLVM handles badly. `llvm-mos` needed a 2 GB fork and a "zero page as imaginary
register bank" trick for the 6502, which has the same fixed-accumulator shape. A hand-written
codegen does better here and is two orders of magnitude smaller. **The v2 fork removes this
argument entirely** — which is one more reason it is worth doing before the backend.

### Emission strategy

Emit **customasm text**, not bytes: the assembler exists, its syntax is stable, and it
already handles labels, `#d64` constants, alignment and bank layout. Then the "linker" is a
concatenation of per-crate assembly with duplicate-symbol checking — legitimate, because Rust
mangling already makes symbols globally unique, and `-Ccodegen-units=1 -Clto` keeps the crate
count small.

### Target profile

`#![no_std]` + `core` (+ optional `alloc` over a bump allocator), `#[no_mangle] extern "C" fn
_start()`, `-Cpanic=abort`, `-Ccodegen-units=1`, `-Clto`. Target spec: `os: none`, `env: none`,
`pointer-width: 64`, `relocation-model: static`, `panic-strategy: abort`, `max-atomic-width:
0`, `atomic-cas: false`, `single-thread: true`, `eh-frame-registration: false`,
`crt-objects-fallback: none`. That is the same envelope as a Cortex-M0 with no FPU and no
RTOS: no threads, no files, one entry point. It is a legitimate target shape, not a toy subset
of one.

### Toolchain gaps the backend inherits

| Gap | Consequence |
| --- | ----------- |
| No object format, no relocations, no symbol table | whole-program, text-asm model (above) |
| No linker | concatenation + duplicate check; image-size ceiling becomes explicit |
| Label reach shrinks to 256 KiB (D3) | large images need base-register or `lpc`-relative addressing, i.e. A1 becomes mandatory, not optional |
| No debug info | skip; the state dump is the debugging surface |
| Unaligned access traps | `#[repr(packed)]` and `read_unaligned` must lower to byte-wise loops; never fold 4×`u8` into a `wmw` |
| Tagged pointers | only bits 55..0 are offset; pointer arithmetic that reaches bit 56 changes region instead of trapping |

### Semantics the backend must handle itself

- **Integer division by zero.** Rust panics in every profile; the ISA yields 0 silently. The
  backend must insert the check or document divergence. `i64::MIN / -1` is still an open ISA
  question (`README.md`, "ISA decisions still open").
- **Overflow checks.** With `-Coverflow-checks=on` every `+`/`-`/`*` needs `*_with_overflow`,
  which needs A2 to be anything but enormous.
- **`f64 as i64`** — `fcdl`/`fcdls` truncate toward zero and saturate with NaN → 0, which
  matches Rust's `as` semantics exactly. One of the few places the hardware is already right.
- **NaN canonicalisation** to `0x7FF8_0000_0000_0000` makes bitwise float results
  non-portable across platforms; correctness is unaffected, test expectations are.
- **`feq`/`flt`/`fle` have no unordered result**, so `!=`, `>=`, `>` and `is_nan` are
  combinations and a hand-built `flt; not` is wrong for NaN.
- **Variable shifts must be masked to 0..63** before emitting `shl`; the ISA traps above 63
  and LLVM treats out-of-range shifts as poison.
- **`f32` is absent**; LLVM legalises it by promotion to `f64`, which double-rounds, and
  `f64 → f32` needs a real rounding routine rather than `fcdl`.

---

## 9. Staged plan

| Stage | Deliverable | Gate | Rough size |
| ----- | ----------- | ---- | ---------- |
| 0 | §6 prerequisites: cycle reporting, seeded RNG, `isa_version` + dual decoder | existing programs still pass on v0 | small |
| 1 | v2 encoding: ruleset, decoder, `step`, examples | parity table (§6) green on v0's own programs | medium |
| 2 | Port the three crypto harnesses | identical output on the same vectors | medium |
| 3 | A1–A5 additions | parity still green | small |
| 4 | ABI written down; a hand-written `.asm` 3-function call chain as its test | the asm proves the ABI before a compiler exists | ~0 |
| 5 | Scalars-only backend: `fn(u64,u64)->u64`, `if`, `loop`, calls | a `.artim` from Rust that `artvm run` passes | 1.5–2k lines |
| 6 | `core` builds | `core::fmt` prints numbers through the stdout device | 3–5k lines |
| 7 | `f64` | the existing float validation program as the oracle | 0.5–1k lines |
| 8 | `alloc`, `Vec`, `String` | a Fibonacci/GCD program in real Rust | 0.5k lines |

Stage 4 is worth doing early regardless: the ABI is the cheapest place to be wrong, it is the
one artifact reviewable without a compiler, and everything downstream encodes it.

Stage 2's order matters: `validation.asm` → `call.asm` → `stdout`/`fileprint` → AES-128 →
ChaCha20 → RSA. Each step gated on the previous, so a failure has one candidate cause.

---

## 10. Rejected

- **Three-address register-register.** Does not fit: `op | rd | ra | rb` leaves 9 bits of
  immediate, and a MIPS-style `addi rt, rs, imm16` needs 26 operand bits. Two-address with an
  explicit destination is the ceiling of a 24-bit operand field, and it is what v2 is.
- **An LLVM target.** §8.
- **Variable-length instructions or multi-word immediates** (MSP430/x86 style). They solve the
  immediate problem by giving up fixed width, which is one of v0's genuinely good properties.
- **A hardwired zero register.** `zero rd` already exists and costs nothing; RISC-style `x0`
  would spend a register and change the trap surface for no gain.
- **Scaling memory offsets by access width.** Rejected for now: it would make the
  `MisalignedAccess` trap unreachable instead of reachable, and it removes the byte count that
  makes `rmd [r5], #1` a teachable trap. Held in reserve if ±2 KiB ever pinches.

---

## 11. Open decisions

- **Where the ISA number lives.** Either the `.artim` container `VERSION` goes to 2 (one number,
  easy, but a byte-layout change and an ISA change now share a version), or the container keeps
  version 1 and gains an `isa_version` field (independent, but two versions to keep straight).
  The numbers were chosen as v0/v2 for the ISA exactly so this stays a separate question.
- **Division by zero and `i64::MIN / -1`.** Currently accidental consequences of host
  `wrapping_div`. A compiler cannot match "silently 0"; decide trap versus 0 and write it
  down. (Pre-existing open item in `README.md`.)
- **Faults carry no context.** `Trap` has no `pc` and no offending word. Worth fixing before a
  compiler starts producing faults nobody wrote by hand.
- **`wlr`'s 17-bit asymmetry** — accept for parity (current plan) or uniformise at the port.
- **Cycle counting** is per-`run` and reset, so two calls get two full budgets. Whatever
  reporting D6 needs must survive that.

---

## 12. Summary of the argument

The ISA is not the obstacle to a compiler; the missing toolchain is, and the fix is a
`rustc_codegen_*` dylib that emits assembly text. v2's job is to make that backend *small* —
by removing the fixed destination that makes LLVM miserable and hand-written codegen pleasant.
The encoding pays for it with 5 immediate bits per instruction, which puts ArtISA above MIPS
and ARM on ALU immediates, above AArch64 `LDUR` on memory offsets, and 500× past RISC-V on
branch reach.

If any of that turns out to be wrong, the fix is one encoder and one set of ISel patterns —
which is exactly why the shape of the ISA should be settled *before* the backend, and exactly
why the port is worth two weeks of re-encoding.
