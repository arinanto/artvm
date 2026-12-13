; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0

; --- Arinanto Toy ISA (ArtISA) v2 ---
; Inspired by TIS-100 and RISC
;
; A prototype. ArtISA v2 removes the implicit accumulator: every instruction
; names its destination, no register is hardwired and nothing is implicit.
; There are two banks of 32 registers: r0..r31 hold 64-bit integers, f0..f31
; hold 64-bit floats, and every operand field below names one of them. The five
; bits of a field do not say which bank -- the opcode does -- so a word still
; means one thing and one thing only, but which file a `rd`/`rs` refers to is a
; property of the instruction. r31 is a stack pointer *by convention* only --
; Cpu::new seeds it with one past the end of RAM, and the ISA neither knows nor
; checks that anything is a pointer. A frame is something a program builds out
; of r31, the memory ops and the link register below.
;
; Register and memory values are 64-bit wide (i64/u64), memory is
; byte-addressable. Instructions are 32-bit words: an 8-bit opcode and 24
; operand bits, filled as one of
;
;     immediate ALU        op:8  rd:5  imm19                     signed, +-262,144
;     conditional jump     op:8  rs:5  offset19                  signed, in words
;     unconditional jump   op:8  offset24                        signed, in words
;     register jump        op:8  rs:5  -:19
;     load                 op:8  rd:5  rs:5  pre:1  wb:1  imm12  signed, in bytes
;     store                op:8  src:5 rs:5  pre:1  wb:1  imm12  data, then base
;     LR memory op         op:8  rs:5  pre:1  wb:1  imm17        signed, in bytes
;     reg-reg              op:8  rd:5  rs:5  -:14
;     reg-reg-reg          op:8  rd:5  rs1:5 rs2:5  -:9
;     single register      op:8  rd:5  -:19
;     zero-operand         op:8
;
; Both banks use these shapes unchanged: `fmov` and the bit moves
; `fmbrf`/`fmbfr` are the reg-reg one, and `rmf`/`wmf` are the load and store
; ones with the data register in the f-bank.
;
; Naming, and it is the whole of the convention: `rd` is written and `rs` is
; only read, unless an instruction says otherwise. `rd` is bits 23..19, the
; first operand field in every form that has one; `rs` is bits 18..14 and `rs2`
; is bits 13..9. A load writes `rd`; a store does not, and its first field is
; the value rather than the target, which is why the table above calls it `src`.
; Naming one register in both a `rd` and a `rs` slot is legal and means what it
; reads as: a two-address instruction over that one register.
;
; The cost of the explicit destination is five bits out of every immediate:
; 24 -> 19 in the ALU, and 17 -> 12 in the memory operand. FUTURE.md §3 is the
; decision record; §4 is why 19 and 12 are not unusually narrow. The memory
; forms that pay that price are exactly the ones that gained a destination
; field; rlr and wlr write LR instead, so both keep all 17 bits of their byte
; count. (FUTURE.md §3 plans to shrink rlr to 12 -- `rlr rd, [rs, #imm12]` --
; but the prototype decoder still reads it through decode_r1_pre_wb_imm17, so
; this file follows the code: no destination, 17-bit count.)
;
; This file is customasm's copy of the opcode table in src/instruction.rs: same
; mnemonics, same opcodes, same encoding -- every rule in the `#ruledef` blocks
; below is one word. There is exactly one exception, in its own block at the
; bottom: `sxtw` and `uxtw` are assembler-only macros over existing words. They
; spend no opcode, appear in no table and have no arm in Instruction::decode, so
; a program written against them needs this ruleset, not merely this ISA.
; The numbers themselves are written in src/opcode.rs, one lower-case const per
; mnemonic, and a test in src/instruction.rs compares the two tables mnemonic by
; mnemonic -- so a rule whose opcode disagrees with `opcode::<mnemonic>` fails
; `cargo test` rather than waiting to be noticed. When one side changes, the
; other changes with it -- Instruction::decode() is the referee, and a mismatch
; turns into a Trap::IllegalInstruction rather than a wrong answer. src/cpu.rs
; is the authority on what a word *does*; the comments there and here describe
; it, and the code wins if they ever disagree.
;
; `@` concatenates bit fields left to right, so each rule reads as
; opcode-then-operand, the same order as the encoding table in instruction.rs.
; Every word is wrapped in $le() because the VM fetches little-endian
; (u32::from_le_bytes in Memory::read_word) while `@` packs most-significant
; byte first.

; Image bank: 8 bits per output unit, output starts at byte 0. The VM copies
; the whole file into the start of ROM (region 0x00), so a label here is a
; plain byte offset and doubles as a pointer value -- `ldi rd, #label` loads an
; address, which is what jtr/jlr, rlr/wlr and the memory ops consume.
#bankdef rom {
    #bits 8
    #outp 0
}

; Register operands. `u5` is the 5-bit field Instruction::decode_r1() masks out
; with 0x1F -- the first operand field of every rule below -- and further fields
; are Instruction::decode_r1r2() reading bits 18..14 and decode_r1r2r3() reading
; bits 13..9, both masked the same way. r32 and above fail at assembly time
; instead of decoding to a garbage register index at runtime.
;
; Two subrules, one per bank, because the bank is a property of the instruction
; and not of the bits. The float rules name `freg` and everything else names
; `reg`, so `fadd f1, r2` and `mov f1, f2` are match errors here instead of
; words the VM would decode and act on, and the same classes catch a
; transposed bit move (`fmbrf r1, f2`). The field is five bits either way, which
; is why one RegId indexes both files in the VM -- the opcode's arm decides.
#subruledef reg {
    r{n: u5} => n`5
}

#subruledef freg {
    f{n: u5} => n`5
}

; The memory operand, address half only: the address register, then the two
; flag bits, then a signed 12-bit byte count. 5 + 1 + 1 + 12 = 19 bits, which is
; what is left of the 24-bit operand field once the destination has taken its
; five. Instruction::decode_r1r2_pre_wb_imm12() splits it back apart: bits
; 18..14 the register, bit 13 pre, bit 12 writeback, bits 11..0 the immediate,
; sign-extended to 64 bits on decode. The rules read `{rd: reg}, {op: memop}`
; and paste the 5-bit register in front, giving the word
; `op | rd | rs | pre | wb | imm12`.
;
; Five spellings, in the ARM64 shape, because the register moves and the reader
; should be able to see where:
;
;     rmd r21, r22              post, imm 0   (the alias: same word as the next)
;     rmd r21, [r22]            post, imm 0
;     rmd r21, [r22], #8        post: access at r22, then r22 += 8
;     rmd r21, [r22, #-8]!      pre:  r22 -= 8, then access at r22
;     rmd r21, [r22, #8]        offset: access at r22 + 8, r22 unchanged
;
; The `!` is the writeback marker, spelled and placed the way `[sp, #-16]!`
; and `[sp], #16` are in ARM64. It is encoded: it sets bits 13 and 12 together,
; so `!` means both "adjust before the access" and "keep the adjustment". Post
; is the default, so the trailing-comma form needs no marker and leaves bit 12
; at 0 -- and the decoder reads bit 12 only when bit 13 is set, forcing
; writeback on for post. That is what makes the two read as one "the register
; moves" story rather than two independent switches.
;
; Three of the four `(pre, writeback)` codes therefore have a spelling and one
; does not. `pre=0, writeback=1` could not behave differently from post -- the
; decoder never consults the bit there -- so it is dead, not missing. `pre=1,
; writeback=0` is offset addressing: the address is rs + imm and rs is left
; alone, a displacement form rather than a writeback one. It is spelled with the
; comma inside the brackets and no `!`, so the one character difference from
; `[r22, #8]!` is exactly the writeback bit: `!` means "and keep the adjustment".
; Bit 13 is set and bit 12 is clear, which is `rmd((rd, rs, true, false, imm))`
; and is what the decoder splits back apart.
;
; The bare alias exists for the same reason it did in v0: with no pointer motion
; in the source it is the terse form, and post with an immediate of 0 is all-zero
; bits below the two register fields. So `rmd r1, r2`, `rmd r1, [r2]` and
; `rmd r1, [r2], #0` are one word. `rmd r1, [r2, #0]!` is a *different* word --
; both flags set -- that behaves identically, because an adjustment of 0 does
; nothing on either side. Allowed, never worth writing.
;
; Five entries because customasm matches patterns and has no optional operands;
; lpc below has two for the same reason. Only the memory ops take `memop`;
; jtr/jlr/llr/slr/zero/not take a bare `reg` and lpc takes a `reg` with or
; without an immediate, so a stray bracket is a match error instead of a field
; the VM would silently ignore.
;
; The window is -2,048 .. 2,047 bytes (RISC-V's imm12, and eight times AArch64
; LDUR's reach), which is why a frame or struct past 2 KiB needs a computed base
; register. customasm's `i12` is looser than that in the same way `i24` is: it
; takes any 12-bit pattern, 0 .. 0xFFF as well as the negatives, so `#0xFFF`
; assembles to the same word as `#-1` and `#2048` silently becomes -2,048.
; Masking with 0xFFF is what accepts both halves. There is no $assert here (it
; was removed during v0 testing and never put back), so an immediate past +2,047
; flips sign without a diagnostic. A stride past 2 KiB is not an error the ISA
; can absorb either: it needs a second instruction to move the base register
; instead.
#subruledef memop {
    {rs: reg} => rs`5 @ 0`1 @ 0`1 @ 0`12
    [{rs: reg}] => rs`5 @ 0`1 @ 0`1 @ 0`12
    [{rs: reg}], #{imm: i12} => rs`5 @ 0`1 @ 0`1 @ (imm & 0xFFF)`12
    [{rs: reg}, #{imm: i12}] => rs`5 @ 1`1 @ 0`1 @ (imm & 0xFFF)`12
    [{rs: reg}, #{imm: i12}]! => rs`5 @ 1`1 @ 1`1 @ (imm & 0xFFF)`12
}

; The same operand at full width for the two LR memory ops, which have no
; destination field to spend: 5 + 1 + 1 + 17 = 24. Instruction's
; decode_r1_pre_wb_imm17() reads bit 18 pre, bit 17 writeback and bits 16..0 the
; immediate; the rules paste the opcode in front, giving
; `op | rs | pre | wb | imm17`. The same five spellings, and the same -1 means
; 0x1FFFF hole in customasm's `i17`, now with a 65,536-byte window instead of
; 2,048. These are the two immediates the port did not narrow.
#subruledef lrop {
    {rs: reg} => rs`5 @ 0`1 @ 0`1 @ 0`17
    [{rs: reg}] => rs`5 @ 0`1 @ 0`1 @ 0`17
    [{rs: reg}], #{imm: i17} => rs`5 @ 0`1 @ 0`1 @ (imm & 0x1FFFF)`17
    [{rs: reg}, #{imm: i17}] => rs`5 @ 1`1 @ 0`1 @ (imm & 0x1FFFF)`17
    [{rs: reg}, #{imm: i17}]! => rs`5 @ 1`1 @ 1`1 @ (imm & 0x1FFFF)`17
}

#ruledef {
    ; --- Immediate ALU (8-bit Opcode, 5-bit rd, 19-bit Immediate) ---
    ; `rd` is both source and destination: this is two-address arithmetic with
    ; an immediate for the right operand, and the only way to write one operand
    ; is to put it in the register first. The immediate is signed,
    ; -262,144 .. 262,143, and the VM sign-extends bits 18..0 to 64 bits on
    ; decode, so `ldi r1, #-1` really is all ones. That reach is 256 KiB, so
    ; `ldi rd, #label` addresses any image this tree produces; a larger image
    ; would need base-register or PC-relative addressing rather than a wider
    ; immediate (FUTURE.md §7, A1).
    ;
    ; customasm's `i19` is looser than the instruction is: it accepts any 19-bit
    ; pattern, 0 .. 0x7FFFF as well as the negatives, so `ldi r1, #262144`
    ; emits the same word as `#-262144` and the VM sees a negative. Only above
    ; 0x7FFFF (or below -262,144) is a literal an assembly error, so an
    ; over-eager positive constant is not caught for you -- write negatives as
    ; negatives. A 64-bit constant still needs several instructions (there is no
    ; pseudo-instruction for one yet).
    ;
    ; The arithmetic is wrapping: addi/subi/muli carry no overflow trap, and
    ; their immediate is sign-extended to 64 bits before the operation.
    ; divi is signed, truncates toward zero, yields 0 for an immediate of 0
    ; (AArch64 style, not a trap), and `i64::MIN / -1` wraps to `i64::MIN`.
    ;
    ; shli/shri/shrsi take their count from the immediate, not a register, and
    ; the VM traps IllegalOperand at run time rather than assembly time when the
    ; count is outside 0..=63 -- a negative immediate fails the u32 conversion,
    ; and 64 or more fails checked_shl. So the assembler will happily encode a
    ; shift that cannot run; the range is the programmer's to keep.
    ;
    ; andi/ori/xori are the bitwise three: same shape, same sign-extended
    ; immediate, and none of them can trap. Sign extension decides how far a
    ; mask reaches: `andi rd, #0xFF` ANDs with +255 and therefore clears
    ; everything above bit 7, while `andi rd, #-8` is 0xFFFF_FFFF_FFFF_FFF8 and
    ; clears only the low three bits. The raw-pattern edge is the one to watch --
    ; 0x40000..0x7FFFF in the field has bit 18 set, so `#0x7FFFF` is AND with
    ; -1, the identity, rather than a 524,287 mask. A mask that needs bits set
    ; above 0x3FFFF has to be built in a register and used with and/or/xor.
    ldi {rd: reg}, #{imm: i19}   => $le(0x01`8 @ rd @ (imm & 0x7FFFF)`19)
    addi {rd: reg}, #{imm: i19}  => $le(0x02`8 @ rd @ (imm & 0x7FFFF)`19)
    subi {rd: reg}, #{imm: i19}  => $le(0x03`8 @ rd @ (imm & 0x7FFFF)`19)
    muli {rd: reg}, #{imm: i19}  => $le(0x04`8 @ rd @ (imm & 0x7FFFF)`19)
    divi {rd: reg}, #{imm: i19}  => $le(0x05`8 @ rd @ (imm & 0x7FFFF)`19)
    shli {rd: reg}, #{imm: i19}  => $le(0x06`8 @ rd @ (imm & 0x7FFFF)`19)
    shri {rd: reg}, #{imm: i19}  => $le(0x07`8 @ rd @ (imm & 0x7FFFF)`19)
    shrsi {rd: reg}, #{imm: i19} => $le(0x08`8 @ rd @ (imm & 0x7FFFF)`19)
    andi {rd: reg}, #{imm: i19}  => $le(0x09`8 @ rd @ (imm & 0x7FFFF)`19)
    ori {rd: reg}, #{imm: i19}   => $le(0x0A`8 @ rd @ (imm & 0x7FFFF)`19)
    xori {rd: reg}, #{imm: i19}  => $le(0x0B`8 @ rd @ (imm & 0x7FFFF)`19)

    ; --- Conditional Relative Word Jumps (5-bit rs, 19-bit word offset) ---
    ; The value tested is named: `jez r3, target` branches on r3, not on a
    ; register the reader has to remember. jez/jnz test the 64 bits for zero;
    ; jgz/jlz read the same bits as a signed i64, so jgz is > 0 and jlz is < 0,
    ; and a value with the top bit set is negative, not huge. The tested
    ; register is read and left alone.
    ;
    ; The immediate is a signed *word* count, and the VM multiplies it by four
    ; (Cpu::jump_relative_if) while a label here is a byte address, so the
    ; assembler divides by four. `$` is the address of the jump instruction
    ; itself, and the VM uses that same base: while a jump executes its PC still
    ; holds the jump's own address, so the offset needs no bias on either side.
    ; The assertion is documentation as much as a check: the field counts words,
    ; so -262,144 .. 262,143 of them, about +-1 MiB of reach -- 1/32 of what v0
    ; had, because five of the immediate's bits became the register field. jmp
    ; and jlw below keep the full 24 bits and do not pay that, which is the
    ; rationale in FUTURE.md §4 (branches get more bits than ALU ops because
    ; they need no destination).
    ;
    ; Nothing checks that `target - $` is a multiple of 4, and the division
    ; truncates, so an unaligned label silently assembles a jump into the middle
    ; of a word -- which the next fetch then traps on. Keep code word-aligned.
    jez {rs: reg}, {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x40000 && offset <= 0x3FFFF)
        $le(0x20`8 @ rs @ (offset & 0x7FFFF)`19)
    }
    jnz {rs: reg}, {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x40000 && offset <= 0x3FFFF)
        $le(0x21`8 @ rs @ (offset & 0x7FFFF)`19)
    }
    jgz {rs: reg}, {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x40000 && offset <= 0x3FFFF)
        $le(0x22`8 @ rs @ (offset & 0x7FFFF)`19)
    }
    jlz {rs: reg}, {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x40000 && offset <= 0x3FFFF)
        $le(0x23`8 @ rs @ (offset & 0x7FFFF)`19)
    }

    ; --- Unconditional Relative Word Jumps (24-bit word offset) ---
    ; Same base and same word scaling as the four above, with the whole 24-bit
    ; field -- -8,388,608 .. 8,388,607 words, about +-32 MiB. jlw links: before
    ; branching it writes PC + 4, the address of the word after itself, into LR.
    ; So `jlw routine` / `rtl` is a call-and-return pair that costs no stack slot
    ; and no general register -- the target is the label and the return address is
    ; LR. LR is one slot, so a routine entered this way that calls anything must
    ; save LR first (slr into a register, or wlr/rlr into memory).
    jmp {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x24`8 @ offset`24)
    }
    jlw {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x25`8 @ offset`24)
    }

    ; --- Register Based Control Flow (8-bit Opcode, 5-bit rs, 19-bit 0) ---
    ; jtr jumps to the byte address in rs and links nothing. jlr jumps the same
    ; way and first writes PC + 4 -- the word after itself -- into LR. Neither
    ; reads nor writes anything else, so no argument registers are sacrificed to
    ; the call. The immediate jumps cannot reach a computed target; these can,
    ; and they are how a returned address or a table entry becomes a branch.
    ;
    ; Nothing here checks the target: whether it is aligned, executable, mapped
    ; or even a word is the next fetch's problem, so a bad jtr surfaces one
    ; instruction later as NoExecuteAddress (target in MMIO, 0xFF or an
    ; unassigned region), MisalignedAccess or IllegalInstruction, not as a failed
    ; branch.
    ;
    ; jlr overwrites LR unconditionally and LR holds one link. A routine entered
    ; by jlr or jlw that calls anything must save LR first -- slr to a register,
    ; wlr/rlr to memory -- and restore it with llr before its own return.
    jtr {rs: reg} => $le(0x40`8 @ rs @ 0`19)
    jlr {rs: reg} => $le(0x41`8 @ rs @ 0`19)

    ; --- Memory Loads (8-bit Opcode, rd, address register, pre, wb, imm12) ---
    ; rd is the destination and is written from memory; the register inside the
    ; brackets holds the address and is moved by the flags. Widths are byte (8),
    ; half (16), word (32) and double (64); the S suffix on a load reads
    ; sign-extended, while the WM* stores write the low 8/16/32/64 bits of their
    ; source register. Memory is byte-addressed and region-tagged: ROM at 0x00 is
    ; read-only, RAM at 0x01 is readable, writable and executable, 0x02 is
    ; device slots (slot in bits 55..48, offset in the low 48; slot 0 is the
    ; StdoutDevice's character port at offset 0), and 0xFF is a random source. A
    ; store to a ROM address traps with BusFault instead of quietly doing
    ; nothing, and an access at or past a device's size() traps OutOfBoundAccess
    ; in Memory before the device is called.
    ;
    ; Region 0xFF answers two offsets, 0 and 8, at any width. Offset 0 draws
    ; fresh bytes from the host's OS entropy source on every read, and offset 8
    ; from the machine's own PRNG, seeded at boot (--seed N pins it). A store to
    ; either port traps BusFault the way a store to ROM does. Reads draw rather
    ; than address, so two reads of the same port do not agree and a byte read is
    ; unrelated to the double read before it.
    ;
    ; Only ROM and RAM can be executed from. A fetch whose PC is at or above
    ; 0x0200_0000_0000_0000 (MMIO, 0xFF, or an unassigned tag) traps
    ; NoExecuteAddress before the word is read, so nothing is fetched, no device
    ; is called and no entropy is drawn -- a jtr into those regions cannot run
    ; whatever the bytes there would decode to.
    ;
    ; The VM does enforce alignment, per access width and before it dispatches
    ; on the region: `addr & (len - 1)` must be 0, or the access traps
    ; MisalignedAccess. A byte op's mask is 0 and so never traps; a double needs
    ; an 8-aligned address, and since fetch is a 4-byte read, a jump target that
    ; is not a multiple of 4 fails on the next step rather than at the jump.
    ; The ISA does not align data or pick addresses for you; an unaligned
    ; multi-byte access is a trap, not a subtle wrong answer.
    ;
    ; The immediate is a byte count on the address register, applied on whichever
    ; side of the access the flag selects -- `memop` above spells out the five
    ; forms. A table walk and a stack frame are therefore one instruction per
    ; access, not two or four:
    ;
    ;     rmd r1, [r5], #8     ; r1 = mem[r5] as a double, then r5 += 8
    ;     wlr [r31, #-8]!      ; r31 -= 8, then mem[r31] = LR     (a push)
    ;     rlr [r31], #8        ; LR = mem[r31], then r31 += 8     (a pop)
    ;
    ; Two things to keep in mind. It is a *byte* count, so the stride matching
    ; the width is the program's to state -- a `rmd r1, [r5], #1` walk reads
    ; overlapping doubles and traps MisalignedAccess on the second one, not on
    ; the first, and the width being walked is not what the immediate means. And
    ; the register is written *before* the access is attempted, in both spellings
    ; above, wrapping -- so a faulting access leaves the pointer already moved,
    ; visible in the CPU dump main prints after the trap, and in pre mode the move
    ; is the only thing that happened before the trap. Offset mode, the third
    ; code, is the exception: it computes rs + imm, accesses there and leaves rs
    ; untouched, so nothing has moved when it faults.
    rmb {rd: reg}, {op: memop}  => $le(0x30`8 @ rd @ op)
    rmbs {rd: reg}, {op: memop} => $le(0x31`8 @ rd @ op)
    rmh {rd: reg}, {op: memop}  => $le(0x32`8 @ rd @ op)
    rmhs {rd: reg}, {op: memop} => $le(0x33`8 @ rd @ op)
    rmw {rd: reg}, {op: memop}  => $le(0x34`8 @ rd @ op)
    rmws {rd: reg}, {op: memop} => $le(0x35`8 @ rd @ op)
    rmd {rd: reg}, {op: memop}  => $le(0x36`8 @ rd @ op)

    ; --- Memory Stores (8-bit Opcode, source register, address register) ---
    ; Same operand, same flags, same memory rules as the loads; the difference is
    ; direction. The first register is the *source* -- what gets written -- and is
    ; only read, so `wmd r1, [r5], #8` stores r1 and moves r5. There is no
    ; destination field in a store; the address register inside the brackets is
    ; the one that moves, exactly as in a load.
    ;
    ; A store that faults (BusFault in ROM or at 0xFF, OutOfBoundAccess past a
    ; device, MisalignedAccess off its width) has still moved the address
    ; register in post and pre mode, because Cpu::indexed_addr commits the
    ; adjustment before the access is attempted.
    wmb {src: reg}, {op: memop} => $le(0x37`8 @ src @ op)
    wmh {src: reg}, {op: memop} => $le(0x38`8 @ src @ op)
    wmw {src: reg}, {op: memop} => $le(0x39`8 @ src @ op)
    wmd {src: reg}, {op: memop} => $le(0x3A`8 @ src @ op)

    ; --- Floating-point memory (0x3B .. 0x3C) ---
    ; rmf and wmf are the same load and store as rmd and wmd -- same operand,
    ; same flags and spellings, same 8-byte alignment rule (MisalignedAccess
    ; otherwise), same writeback-before-fault and BusFault -- with the data
    ; register in the f-bank while the address register stays in the r-bank.
    ; Address arithmetic is integer as always, so a float table walk is
    ; `rmf f1, [r5], #8` all the same.
    ;
    ; Nothing is converted on the way, which is the point. rmf is the only
    ; bit-transparent way into the f-bank -- how -0.0, a denormal or a
    ; hand-written NaN gets in -- and wmf is how a result is inspected bit by
    ; bit (rmd it back and sub it) where comparing with feq would be vacuous.
    rmf {fd: freg}, {op: memop} => $le(0x3B`8 @ fd @ op)
    wmf {fs: freg}, {op: memop} => $le(0x3C`8 @ fs @ op)

    ; --- Register ALU & Transfer (8-bit Opcode, rd, rs, 14-bit 0) ---
    ; Two-address in the register file: `add r5, r6` is r5 += r6. rd is both
    ; source and destination, rs is only read, and rd == rs is legal everywhere --
    ; it means the same register on both sides. `mov rd, rs` is the plain copy and
    ; is what replaced lda and sta: with an explicit destination, ACC = r3
    ; followed by r1 = ACC *is* r1 = r3, so one instruction is the whole of both.
    ; mov sits at 0x51, the old sta slot; 0x50, the old lda, is unassigned for
    ; now. (FUTURE.md §3 plans the opposite -- mov at 0x50, 0x51 retired -- but
    ; the prototype decoder is what exists, and it decodes 0x51 as mov.)
    ;
    ; Shifts take the count from the second register, and the VM traps
    ; IllegalOperand when it exceeds 63 (the u32 conversion and checked_shl both
    ; refuse; a value with the top bit set is not masked down to six bits). shl
    ; is plain logical shift left, shr fills with zeros, shrs replicates the sign
    ; bit. For a constant count, shli/shri/shrsi above save naming a register.
    mov {rd: reg}, {rs: reg}  => $le(0x51`8 @ rd @ rs @ 0`14)
    and {rd: reg}, {rs: reg}  => $le(0x52`8 @ rd @ rs @ 0`14)
    or {rd: reg}, {rs: reg}   => $le(0x53`8 @ rd @ rs @ 0`14)
    xor {rd: reg}, {rs: reg}  => $le(0x54`8 @ rd @ rs @ 0`14)
    shl {rd: reg}, {rs: reg}  => $le(0x55`8 @ rd @ rs @ 0`14)
    shr {rd: reg}, {rs: reg}  => $le(0x56`8 @ rd @ rs @ 0`14)
    shrs {rd: reg}, {rs: reg} => $le(0x57`8 @ rd @ rs @ 0`14)
    add {rd: reg}, {rs: reg}  => $le(0x58`8 @ rd @ rs @ 0`14)
    sub {rd: reg}, {rs: reg}  => $le(0x59`8 @ rd @ rs @ 0`14)

    ; --- Multiply & Divide (8-bit Opcode, rd, rs1, rs2, 9-bit 0) ---
    ; The only three-register shape in the ISA, and it exists because these
    ; produce two values: rd receives the low 64 bits of the 128-bit product (or
    ; the quotient) and rs2 receives the high 64 bits (or the remainder). The
    ; dividend, or the multiplicand, is the *old* rd -- these are still
    ; two-address in their first operand, with rs2 as the second result.
    ;
    ; rs1 is the second factor, or the divisor, and is read and left alone
    ; (Cpu hoists it into a local before writing anything), so a divisor survives
    ; the instruction and a loop can keep using it. The fusion is the point of
    ; div/divs: `%` costs the same as `/`, one instruction.
    ;
    ; Aliasing is well defined, which is worth knowing before using these:
    ;
    ;   rd == rs1   reads rs1 before writing rd, so the factor/divisor is the
    ;               original value.
    ;   rd == rs2   legal; rs2 is written second, so the quotient/high half lands
    ;               and is then overwritten by the remainder/low half. The second
    ;               result wins.
    ;
    ; A zero divisor traps nothing: rd and rs2 both become 0 (divi does the same
    ; to its single destination). divs uses i64 wrapping_div/wrapping_rem, so it
    ; truncates toward zero and `i64::MIN / -1` wraps to `i64::MIN`. There is no
    ; one-operand shorthand: with an explicit destination there is no canonical
    ; register to put the second result in, so the assembler requires all three.
    mul {rd: reg}, {rs1: reg}, {rs2: reg}  => $le(0x5A`8 @ rd @ rs1 @ rs2 @ 0`9)
    muls {rd: reg}, {rs1: reg}, {rs2: reg} => $le(0x5B`8 @ rd @ rs1 @ rs2 @ 0`9)
    div {rd: reg}, {rs1: reg}, {rs2: reg}  => $le(0x5C`8 @ rd @ rs1 @ rs2 @ 0`9)
    divs {rd: reg}, {rs1: reg}, {rs2: reg} => $le(0x5D`8 @ rd @ rs1 @ rs2 @ 0`9)

    ; --- Floating Point (0x5E .. 0x68) ---
    ; Two banks, one set of fields. f0..f31 hold f64 values and r0..r31 hold
    ; integers; the five operand bits mean the same thing in both, and the opcode
    ; decides which bank a field names. Here the fields are written `fd` and `fs`,
    ; and the two instructions that cross name both: fcld and fclsd read a GP
    ; register at rs and write an f register at fd, while fcdl and fcdls read fs
    ; and write an integer at rd.
    ;
    ; There is no FP status word, no rounding-mode control and no
    ; floating-point trap: an instruction produces a number or a NaN. Arithmetic
    ; rounds to nearest, ties to even -- the host's default -- and that is the
    ; only rounding the machine has.
    ;
    ; Two shapes, both inside the f-bank:
    ;
    ;   fadd/fsub/fmul/fdiv, fmov          -- one source register.
    ;       fs is read and left alone; fd is the destination.
    ;   feq/flt/fle                        -- two source registers.
    ;       The compare reads fs1 and fs2 and writes rd = 1 or 0. Neither source
    ;       is destroyed, so `feq r7, f7, f7` is "is f7 equal to itself" and a
    ;       NaN there still answers 0. Three registers cost nine unused bits, the
    ;       same word shape mul uses.
    ;
    ; The comparisons are the one intentional crossing: the result lands in a GP
    ; register, because the conditional jumps test GP registers and there is no
    ; float branch, and because a predicate is only useful as a mask when and,
    ; shl and shr can reach it. A float result would cost an fcdl before every
    ; branch. So `feq rd, fs1, fs2` names rd from the r-bank and both sources
    ; from the f-bank.
    ;
    ; Conversions are the numeric crossing, and the only one. fcld reads rs as an
    ; *unsigned* integer and fclsd as a signed one; both write the resulting f64
    ; into fd, and neither can fail or produce a NaN -- every integer converts,
    ; and above 2^53 the odd ones round rather than trap. The reverse pair reads
    ; fs, truncating toward zero rather than rounding; out-of-range and NaN
    ; saturate the way Rust's `as` does -- NaN to 0, negatives to 0 for fcdl,
    ; +/-infinity and overflow to the end of the type -- so a bad conversion is a
    ; number, never a trap. No conversion can produce a NaN, so canonicalisation
    ; never comes up on this path: float -> integer maps a NaN to 0, and
    ; integer -> float cannot be one.
    ;
    ; NaN. Every arithmetic result that is NaN is written as one canonical
    ; pattern, 0x7FF8_0000_0000_0000, rather than carrying a payload, so a NaN
    ; produced by hand in data does not survive an operation. Comparisons are
    ; IEEE: a NaN compares false against everything, itself included, so feq, flt
    ; and fle all answer 0 for it. There is no unordered result to test, and no
    ; fne/fge: `feq rd, a, b` then a logical not is exactly IEEE `!=` -- true for
    ; a NaN, and unable to tell a NaN from a real difference -- while `flt` then
    ; not is a hand-rolled `>=` that answers 1 for a NaN where IEEE says false.
    ; flt and fle are fs1 < fs2 and fs1 <= fs2 in that order.
    ;
    ; fadd/fsub/fmul/fdiv are two-address in fd: the left operand is the old fd
    ; and fs is the right one, so a value needed twice is copied with fmov first
    ; -- there is no free source field. A zero divisor is not a trap: fdiv gives
    ; +/-infinity, or NaN for 0/0, where divi quietly yields 0.
    ;
    ; There is no float immediate and no pseudo-instruction for one. An integer
    ; constant is an ldi followed by fcld; a constant with no integer equivalent
    ; -- -0.0, a denormal, a NaN payload -- is a #d64 in ROM read with rmf, or
    ; built in a GP register and moved in with fmbrf. Those two are also the
    ; only bit-transparent ways into the bank (0x3B and 0x6D below), so no
    ; conversion ever sees such a pattern.
    fcld {fd: freg}, {rs: reg}               => $le(0x5E`8 @ fd @ rs @ 0`14)
    fclsd {fd: freg}, {rs: reg}              => $le(0x5F`8 @ fd @ rs @ 0`14)
    fcdl {rd: reg}, {fs: freg}               => $le(0x60`8 @ rd @ fs @ 0`14)
    fcdls {rd: reg}, {fs: freg}              => $le(0x61`8 @ rd @ fs @ 0`14)
    feq {rd: reg}, {fs1: freg}, {fs2: freg}  => $le(0x62`8 @ rd @ fs1 @ fs2 @ 0`9)
    flt {rd: reg}, {fs1: freg}, {fs2: freg}  => $le(0x63`8 @ rd @ fs1 @ fs2 @ 0`9)
    fle {rd: reg}, {fs1: freg}, {fs2: freg}  => $le(0x64`8 @ rd @ fs1 @ fs2 @ 0`9)
    fadd {fd: freg}, {fs: freg}              => $le(0x65`8 @ fd @ fs @ 0`14)
    fsub {fd: freg}, {fs: freg}              => $le(0x66`8 @ fd @ fs @ 0`14)
    fmul {fd: freg}, {fs: freg}              => $le(0x67`8 @ fd @ fs @ 0`14)
    fdiv {fd: freg}, {fs: freg}              => $le(0x68`8 @ fd @ fs @ 0`14)

    ; --- Compare (0x69 .. 0x6B) ---
    ; Two sources and one destination, with both sources left alone: `cmp rd, rs1,
    ; rs2` reads rs1 and rs2, writes rd, and may name the same register for rd and
    ; either source -- the VM reads both into locals before it writes anything. The
    ; word is the mul shape (rd, rs1, rs2, nine unused bits), which is also what feq,
    ; flt and fle use: three registers, and no room left for anything else.
    ;
    ; The result is a full-width -1, 0 or +1 in rd: all sixty-four bits set for
    ; less, zero for equal, one for greater. -1 is the part that matters, because it
    ; doubles as a mask -- `cmp r1, r2, r3` then `shrsi r1, #63` leaves all ones
    ; exactly when r2 < r3 and zero otherwise, which is how a branchless select is
    ; written with no cmov. +1 rather than a second -1 for greater keeps the three
    ; outcomes distinguishable, so each has a one-instruction test on the value the
    ; compare already produced -- jlz for less, jez for equal, jgz for greater --
    ; instead of needing the comparison twice.
    ;
    ; Three mnemonics because signedness is per instruction and this machine has no
    ; flags: cmp reads the bits as u64, cmps as i64, fcmp as f64. This is the case a
    ; `sub` plus jlz gets *wrong* rather than merely long -- 0 minus
    ; 0x8000_0000_0000_0001 wraps to a positive number, and i64::MIN - 1 wraps too,
    ; so both branch as if the left side were the larger one. Equality was always
    ; safe under wrapping, which is why these are worth having for the ordering only
    ; and why the four ported examples never seemed to need them.
    ;
    ; No compare-with-immediate, matching the rest of the table: a constant costs an
    ; ldi into a scratch register, or one register held for the length of a loop.
    ; None of the three can trap; they answer for every input.
    ;
    ; fcmp is the odd one, worth reading its row before trusting it. Float equality
    ; is tested first, so +0.0 and -0.0 compare equal (0) even though the total
    ; order separates them; anything else falls through to the host's total_cmp.
    ; That order is not IEEE's partial order, and the difference lands on
    ; NaN: flt, fle and feq answer 0 for a NaN against anything, while fcmp answers
    ; +1, because a positive NaN sorts above +infinity -- and -1 for a NaN whose sign
    ; bit is set, which puts that one below -infinity. It is also the only float
    ; instruction that can tell NaNs apart at all: the arithmetic canonicalises to
    ; 0x7FF8_0000_0000_0000 and the three compares fold their answer to 0, while
    ; total_cmp orders the raw bits, so two NaN payloads are not equal to fcmp. Read
    ; `fcmp; jgz` as "greater or unordered" and jlz/jez as false for a NaN.
    cmp {rd: reg}, {rs1: reg}, {rs2: reg}  => $le(0x69`8 @ rd @ rs1 @ rs2 @ 0`9)
    cmps {rd: reg}, {rs1: reg}, {rs2: reg} => $le(0x6A`8 @ rd @ rs1 @ rs2 @ 0`9)
    fcmp {rd: reg}, {fs1: freg}, {fs2: freg} => $le(0x6B`8 @ rd @ fs1 @ fs2 @ 0`9)

    ; --- Floating-point copy and bit moves (0x6C .. 0x6E) ---
    ; fmov copies inside the f-bank: fd = fs, no conversion and no
    ; canonicalisation, so every pattern survives -- a NaN payload or a -0.0
    ; moved this way is still that pattern. It exists because the arithmetic is
    ; two-address: `fadd fd, fs` destroys fd, so a value needed twice is copied
    ; first, and a result is parked the same way while another is computed.
    ; fd == fs is legal and does nothing.
    ;
    ; fmbrf and fmbfr are the register half of the rmf/wmf pair: the same 64
    ; bits moved straight between a GP register and an f register instead of
    ; through memory. `b` is the whole 64-bit pattern -- not a bit count, not a
    ; boolean -- and nothing is converted or canonicalised on the way, so a NaN
    ; payload or a -0.0 survives one intact and neither instruction can trap.
    ; They are total where other ISAs are not: ARM64 undefines a mismatched
    ; width, RISC-V NaN-boxes a 32-bit write, x86 zeroes the unused lane and
    ; LoongArch calls the untouched half "uncertain" -- here both sides are 64
    ; bits, so none of those rules exist and the copy is exact by construction.
    ;
    ; Direction is in the name, source bank first: fmbrf is r -> f -- a GP
    ; register becomes a float pattern -- and fmbfr is f -> r. A transposed
    ; mnemonic is caught by the operand classes rather than by luck:
    ; `fmbrf r1, f2` and `fmbfr f1, r2` are match errors, so the pair cannot be
    ; swapped at assembly time and then run on the wrong bank.
    ;
    ; With these the f-bank is crossed explicitly, in three ways and no others:
    ; number (fcld/fclsd and fcdl/fcdls), bits (fmbrf/fmbfr), memory (rmf/wmf).
    ; fmov is the fourth move and stays inside the bank.
    fmov {fd: freg}, {fs: freg}  => $le(0x6C`8 @ fd @ fs @ 0`14)
    fmbrf {fd: freg}, {rs: reg}  => $le(0x6D`8 @ fd @ rs @ 0`14)
    fmbfr {rd: reg}, {fs: freg}  => $le(0x6E`8 @ rd @ fs @ 0`14)

    ; --- Link Register Ops (0xE0 .. 0xE3) ---
    ; LR is a single 64-bit slot, seeded to 0, written by jlr and jlw with
    ; PC + 4 and cleared by rtl. These four are the only instructions that move
    ; it by any other route. Read the mnemonics as load-LR and store-LR:
    ; llr loads LR *from* rs, overwriting whatever link was there and complaining
    ; about nothing, while slr stores LR *into* rd. The operand field means source
    ; in the first and destination in the second, which is worth reading twice:
    ; `slr r5` is "copy LR to r5", not "copy r5 to LR".
    ;
    ; rlr and wlr are that same pair through memory, and they take the wider
    ; {rs, pre, writeback, imm17} operand because there is no destination field
    ; to pay for: rlr writes LR, so its only register is the address. The double
    ; is read or written at the address the flags select, and rs is adjusted on
    ; the chosen side and only if writeback is set. Together they are the whole
    ; of a call frame:
    ;
    ;     wlr [r31, #-8]!     ; push: r31 -= 8, then mem[r31] = LR
    ;     rlr [r31], #8       ; pop:  LR = mem[r31], then r31 += 8
    ;
    ; A double needs an 8-aligned address (MisalignedAccess otherwise), so a
    ; stack pointer has to stay 8-aligned; a store into ROM traps BusFault,
    ; exactly as wmd does. Both take the 17-bit byte count, so a frame's reach is
    ; the same as v0's -- the destination field is what shrank the loads and
    ; stores, and neither of these has one.
    llr {rs: reg}  => $le(0xE0`8 @ rs @ 0`19)
    slr {rd: reg}  => $le(0xE1`8 @ rd @ 0`19)
    rlr {op: lrop} => $le(0xE2`8 @ op)
    wlr {op: lrop} => $le(0xE3`8 @ op)

    ; --- Single Register (8-bit Opcode, 5-bit rd, imm19 or 0) ---
    ; zero and not write rd and read nothing. These were ACC-only in v0 and now
    ; name their destination like everything else, which is why none of them is
    ; in the zero-operand group below. zero sets rd = 0 without spending an
    ; immediate or a load from ROM, and not complements all 64 bits.
    ;
    ; lpc is the one that spends the field, which turns it from padding into a
    ; displacement: rd = PC + imm19, the same shape and the same signed window as
    ; ldi (-262,144 .. 262,143), and the same `i19` looseness -- a literal above
    ; 0x7FFFF assembles to a negative one without a diagnostic. PC holds the
    ; address of the instruction being executed, not the next one, so the offset
    ; counts from the lpc itself, which is the base the relative jumps use too.
    ;
    ; Nothing is checked and nothing is dereferenced: the result is a number, so
    ; an unaligned or unmapped address is caught by whatever fetch or access uses
    ; it later, and `lpc rd, #-8` at an address below 8 wraps to the top of the
    ; space. The add is wrapping, like every other immediate ALU op.
    ;
    ; It is the only way to learn an address without being handed a label, which
    ; is what position-independent code needs. The immediate usually saves the
    ; instruction the old spelling needed: `lpc r1, #-4` is the word before the
    ; lpc where `lpc r1; subi r1, #4` was, and `lpc r1, #8` the word after the
    ; next one. Sources written either way still assemble.
    ;
    ; Two rules for one opcode, which customasm resolves by operand shape: the
    ; one-argument form is an alias for an immediate of 0, so a source that says
    ; `lpc r1` emits the same word it always did and no image changes meaning.
    zero {rd: reg} => $le(0xF0`8 @ rd @ 0`19)
    not {rd: reg}  => $le(0xF1`8 @ rd @ 0`19)
    lpc {rd: reg}, #{imm: i19} => $le(0xF2`8 @ rd @ (imm & 0x7FFFF)`19)
    lpc {rd: reg} => $le(0xF2`8 @ rd @ 0`19)

    ; --- Zero-Operand ---
    ; No operand fields: the word is the opcode alone, so the 24-bit tail is
    ; zero. hlt stops the run loop and lets PC fall through one word, which is
    ; why a dump ends just past the halt.
    ;
    ; rtl is the return half of jlr and jlw: it jumps to the byte address in LR,
    ; then clears LR to 0, so one link buys exactly one return. 0 is the empty
    ; sentinel and rtl traps JumpLinkEmpty when it sees it -- trustworthy because
    ; jlr and jlw write PC + 4 and no fetched PC can make that 0. That makes rtl
    ; the only branch here that can fail *as* a branch; every other jump is
    ; unchecked and is caught, if at all, by the fetch that follows it.
    ;
    ; nop is the identity: PC advances one word and nothing else changes. It sits
    ; at 0xFE next to hlt, leaving 0x00 unassigned on purpose, so a zero word is
    ; IllegalInstruction rather than a silent no-op -- a whole ROM or RAM page of
    ; zeros is a bug, and this machine says so. Every opcode with no mnemonic here
    ; is unassigned for that reason (0x00, 0x0C..0x1F, 0x26..0x2F, 0x3D..0x3F,
    ; 0x42..0x4F, 0x50, 0x6F..0xDF, 0xF4..0xFD): no rule here and no arm in
    ; Instruction::decode, so a word there is IllegalInstruction rather than
    ; something invented.
    rtl => $le(0xF3`8 @ 0`24)
    nop => $le(0xFE`8 @ 0`24)
    hlt => $le(0xFF`8 @ 0`24)
}

; --- Macros (assembler-only, no opcode) ---
; The exception the header opens with. sxtw and uxtw are *spellings*, expanded
; inline by customasm into two instructions each -- no call, no link, no runtime
; dispatch, and nothing for the decoder to know about: a program assembled by
; anything else does not have these names, and a dump or a single-step trace
; shows the shifts, not the macro.
;
; Each is the shift pair that is the only way to do it with the current ISA:
; move the wanted half to the top, then bring it back down with the right shift
; that fills the vacated bits the way the extension does -- shrsi replicates the
; sign bit, shri fills with zeros. The counts are constants, so neither shift
; can raise IllegalOperand, and the result is defined for every 64-bit input.
;
; The shape is in place, like not and zero: one register, named once.
;
;     sxtw r1     ; r1 = (r1 as u32 as i32) as i64 as u64   sign-extend low 32
;     uxtw r1     ; r1 = (r1 as u32) as u64                zero-extend low 32
;
; Deriving into a different register is one word more -- `mov rd, rs` first --
; and is deliberately not a spelling here: a three-word form would hide the cost
; of the copy behind a one-line call site.
;
; Two words and two cycles apiece, against one word if the ISA had the
; instruction (it does not: there is no bitfield op, and a 32-bit mask does not
; fit the 19-bit immediate). That makes these sugar for the sites where the
; upper 32 bits are actually *observed* -- unsigned division, a signed 32-bit
; compare, an arithmetic 32-bit shift, a branch on bit 31, the high half of a
; product -- and not something to put after every 32-bit operation: add, sub,
; and, or, xor and mul's low half already leave the low 32 bits correct, mod
; 2^32, with the garbage kept above them.
;
; Two things a future macro must respect. Keep the body free of `$le(0x` --
; ruleset_rules() in src/instruction.rs reads each rule's opcode out of the
; *text* of this file and would attribute a macro-body word to the macro, failing
; `ruleset_matches_the_opcode_table`. And keep it scratch-free: a macro cannot
; invent a register to hold an intermediate, so anything needing one (a masked
; 32-bit shift count, a 32-bit mul whose discarded high half must not land in a
; live operand) is not expressible here and is an ISA question, not an
; assembler one.
#ruledef {
    sxtw {rd: reg} => asm {
        shli {rd}, #32
        shrsi {rd}, #32
    }
    uxtw {rd: reg} => asm {
        shli {rd}, #32
        shri {rd}, #32
    }
}
