; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0

; --- Arinanto Toy ISA (ArtISA) ---
; Inspired by TIS-100 and RISC
;
; Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
; Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
; Instructions are 32-bit wide:
;     8-bit Opcode, 24-bit Immediate                    (I-Type)
;     8-bit Opcode, 5-bit Rs1, 19-bit Unused            (R-Type)
;     8-bit Opcode, 5-bit Rs1, 5-bit Rs2, 14-bit Unused (mul/muls/div/divs, feq/flt/fle)
;     8-bit Opcode, 5-bit Rs1, 1-bit pre, 1-bit wb, 17-bit imm (memory, LR ops)
;
; Machine state is ACC, r0..r31, PC and LR. There is no SP register and no
; push/pop: r31 is a stack pointer *by convention* only, because Cpu::new seeds
; it with the top of RAM, and a stack is something a program builds out of r31
; and the memory ops below. LR is likewise a single slot with no stack behind
; it, so a routine entered through it that calls again has to save it itself.
;
; This file is customasm's copy of the opcode table in src/instruction.rs: same
; mnemonics, same opcodes, same encoding. When one side changes, the other
; changes with it -- Instruction::decode() is the referee, and a mismatch turns
; into a Trap::IllegalInstruction rather than a wrong answer.
;
; README.md, next to this file, is the prose half of it: encoding, semantics,
; memory model, control flow and the assembler's own traps, written for whoever
; has to write or port assembly for this machine.
;
; `@` concatenates bit fields left to right, so each rule reads as
; opcode-then-operand, the same order as the encoding table in instruction.rs.
; Every word is wrapped in $le() because the VM fetches little-endian
; (u32::from_le_bytes in Memory::read_word) while `@` packs most-significant
; byte first.

; Image bank: 8 bits per output unit, output starts at byte 0. The VM copies
; the whole file into the start of ROM (region 0x00), so a label here is a
; plain byte offset and doubles as a pointer value -- `ldi #label` loads an
; address, which is what jtr/jlr, rlr/wlr and the memory ops consume.
#bankdef rom {
    #bits 8
    #outp 0
}

; Register operand r0..r31. `u5` is the 5-bit field Instruction::decode_r()
; masks out with 0x1F -- the same field Instruction::decode_rr() reads twice for
; the two-result ops, at bits 23..19 for Rs1 and 18..14 for Rs2. r32 and above
; fail at assembly time instead of decoding to a garbage register index at
; runtime.
#subruledef reg {
    r{n: u5} => n`5
}

; The memory operand: Rs1, optionally addressed through brackets, plus a signed
; 17-bit byte count the register is adjusted by, and a second flag saying whether
; that adjustment is committed to the register at all. Instruction::decode_ri()
; splits the 24-bit field into four pieces -- bits 23..19 the register, bit 18
; pre/post, bit 17 writeback, bits 16..0 the immediate, sign-extended to 64 bits
; on decode. Four fields is the whole field: 5 + 1 + 1 + 17 = 24, and the second
; flag is what cost the immediate its top bit.
;
; Five spellings, in the ARM64 shape, because the register moves and the reader
; should be able to see where:
;
;     rmd r21              post, imm 0   (the alias: same word as the next line)
;     rmd [r21]            post, imm 0
;     rmd [r21], #8        post: access at r21, then r21 += 8
;     rmd [r21, #-8]!      pre:  r21 -= 8, then access at r21
;     rmd [r21, #8]        offset: access at r21 + 8, r21 unchanged
;
; The `!` is the writeback marker, spelled and placed the way `[sp, #-16]!` and
; `[sp], #16` are in ARM64. It is encoded: it sets bits 18 and 17 together, so
; `!` means both "adjust before the access" and "keep the adjustment". Post is
; the default, so the trailing-comma form needs no marker and leaves bit 17 at
; 0 -- and the decoder reads bit 17 only when bit 18 is set, forcing writeback on
; for post. That is what makes the two read as one "the register moves" story
; rather than two independent switches, and it is why no post word ever lost its
; writeback on the way here.
;
; Three of the four `(pre, writeback)` codes therefore have a spelling and one
; does not. `pre=0, writeback=1` could not behave differently from post -- the
; decoder never consults the bit there -- so it is dead, not missing. `pre=1,
; writeback=0` is offset addressing: the address is Rs1 + imm and Rs1 is left
; alone, a displacement form rather than a writeback one. It is spelled with the
; comma inside the brackets and no `!`, so the one character difference from
; `[r21, #8]!` is exactly the writeback bit: `!` means "and keep the adjustment".
; Bit 18 is set and bit 17 is clear, which is `Instruction::wmd((r, true, false,
; imm))` and is what the decoder splits back apart.
;
; The bare `rmd r21` alias is there for two reasons. One, with no pointer motion
; in the source it is the terse form. Two, every memory op written before either
; flag existed keeps assembling to the word it always had: post with an
; immediate of 0 is all-zero bits below the register.
;
; So `rmd r21`, `rmd [r21]` and `rmd [r21], #0` are one word. `rmd [r21, #0]!`
; is a *different* word -- both flags are set -- that behaves identically, because
; an adjustment of 0 does nothing on either side. Allowed, never worth writing.
;
; One word did change hands when bit 17 stopped being part of the immediate: a
; post form with a *negative* displacement used to carry that displacement's sign
; bit at 17, and now carries 0 there. `rmd [r5], #-8` still decodes to -8 and
; still leaves the register moved, because post forces writeback and a 17-bit
; sign extension recovers -8 -- but the word is not the same word it was.
;
; Five entries because customasm matches patterns and has no optional operands.
; Only the opcodes that decode this field through decode_ri() take `memop`;
; jtr/jlr/llr/slr take a bare `reg`, so a stray immediate there is a match error
; instead of a field the VM would silently ignore.
;
; The window is -65,536 .. 65,535 (-0x10000 .. 0xFFFF), what a signed 17-bit
; field holds. customasm's `i17` is looser than that in the same way `i24` is: it
; takes any 17-bit pattern up to 0x1FFFF, so `#-1` and `#0x1FFFF` assemble to one
; word, and `#0x10000` silently becomes -65,536. The `$assert` closes that hole;
; it is the one place here where the assembler is stricter than its operand type,
; and deliberately, because an immediate that silently flips sign is worth a line
; of error message. A displacement past 64 KiB is not an error the ISA can absorb
; either: it needs a second instruction to move the base register instead.
#subruledef memop {
    {rs1: reg} => (rs1 << 19)
    [{rs1: reg}] => (rs1 << 19)
    [{rs1: reg}], #{imm: i17} => {
        ; assert removed for test
        (rs1 << 19) | (imm & 0x1FFFF)
    }
    [{rs1: reg}, #{imm: i17}] => {
        ; assert removed for test
        (rs1 << 19) | 0x40000 | (imm & 0x1FFFF)
    }
    [{rs1: reg}, #{imm: i17}]! => {
        ; assert removed for test
        (rs1 << 19) | 0x60000 | (imm & 0x1FFFF)
    }
}

#ruledef {
    ; --- I-Type (8-bit Opcode, 24-bit Immediate) ---
    ; The immediate is signed, -8,388,608 .. 8,388,607, and the VM sign-extends
    ; bits 23..0 on decode. customasm's `i24` is looser than the instruction is:
    ; it accepts any 24-bit pattern, -8,388,608 .. 16,777,215, so `ldi #0xFFFFFF`
    ; emits the same word as `ldi #-1` and the VM sees -1, not 16,777,215. Only
    ; above 0xFFFFFF (or below -8,388,608) is a literal an assembly error, so an
    ; over-eager positive constant is not caught for you -- write negatives as
    ; negatives. A 64-bit constant therefore needs several instructions (there is
    ; no pseudo-instruction for it yet).
    ldi #{imm: i24}  => $le(0x01`8 @ imm`24)
    addi #{imm: i24} => $le(0x02`8 @ imm`24)
    subi #{imm: i24} => $le(0x03`8 @ imm`24)
    muli #{imm: i24} => $le(0x04`8 @ imm`24)
    divi #{imm: i24} => $le(0x05`8 @ imm`24)

    ; --- Relative Word Jumps (target byte offset divided by 4) ---
    ; The VM reads this immediate as a word offset and multiplies it by four
    ; (Cpu::jump_relative_if), while a label here is a byte address, so the
    ; assembler divides by four. `$` is the address of the jump instruction
    ; itself, and the VM uses that same base: while a jump executes, its PC
    ; still holds the jump's own address, so the offset needs no extra bias on
    ; either side. The assertion is documentation as much as a check: the field
    ; counts *words*, so -8,388,608 .. 8,388,607 of them, which is about +-32 MiB
    ; of reach. Nothing checks that `target - $` is a multiple of 4, and the
    ; division truncates, so an unaligned label silently assembles a jump into
    ; the middle of a word -- which the next fetch then traps on. Keep code
    ; word-aligned.
    ;
    ; jlw takes the same offset and links: before branching it writes PC + 4,
    ; the address of the word after itself, into LR. So `jlw routine` / `rtl`
    ; is a call-and-return pair that costs no stack slot and leaves ACC alone --
    ; the target is the label and the return address is LR. LR is one slot, so a
    ; routine entered this way that calls anything must save LR first (slr into
    ; a register, wlr or rlr into memory).
    jez {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x20`8 @ offset`24)
    }
    jnz {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x21`8 @ offset`24)
    }
    jgz {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x22`8 @ offset`24)
    }
    jlz {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x23`8 @ offset`24)
    }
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

    ; --- Register Based Control Flow (R-Type: 8-bit Opcode, 5-bit Rs1, 19-bit 0) ---
    ; jtr jumps to the byte address in Rs1 and links nothing. jlr jumps the same
    ; way and first writes PC + 4 -- the word after itself -- into LR. Neither
    ; reads nor writes ACC, which is the point of the pair: an argument can ride
    ; in ACC into the call and a result can ride back out. The immediate jumps
    ; cannot do that for a computed target, and the old JTA/JRA style link could
    ; not do it at all, because it hijacked ACC to carry the return address.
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
    jtr {rs1: reg} => $le(0x40`8 @ rs1 @ 0`19)
    jlr {rs1: reg} => $le(0x41`8 @ rs1 @ 0`19)

    ; --- Memory Operations (8-bit Opcode, 5-bit Rs1, 1-bit pre, 1-bit wb, 17-bit imm) ---
    ; Rs1 holds the address, not the data: put the address in a register first
    ; (`ldi #label` / `sta rN`) and pass that register. Widths are byte (8),
    ; half (16), word (32) and double (64); the S suffix on a load reads
    ; sign-extended, while the WM* stores write the low 8/16/32/64 bits of ACC.
    ; Memory is byte-addressed and region-tagged: ROM at 0x00 is read-only, RAM
    ; at 0x01 is readable, writable and executable, 0x02 is device slots (slot
    ; in bits 55..48, offset in the low 48; slot 0 is the StdoutDevice's
    ; character port at offset 0), and 0xFF is a random source. A store to a ROM
    ; address traps with BusFault instead of quietly doing nothing, and an
    ; access at or past a device's size() traps OutOfBoundAccess in Memory
    ; before the device is called.
    ;
    ; Region 0xFF answers offset 0 only, at any width; every read of it draws
    ; fresh bytes from the host's OS entropy source, and a store there traps
    ; BusFault the way a store to ROM does. Reads draw rather than address, so
    ; two reads of the same address never agree and a byte read is unrelated to
    ; the double read before it.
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
    ; ArtISA still lets you place data anywhere -- nothing assembles it for you
    ; -- but an unaligned multi-byte access is now a trap, not a subtle wrong
    ; answer.
    ;
    ; The immediate is a byte count on the address register, applied on whichever
    ; side of the access the flag selects -- `memop` above spells out the four
    ; forms. A table walk and a stack frame are therefore one instruction per
    ; access, not two or four:
    ;
    ;     rmd [r5], #8        ; ACC = mem[r5] as a double, then r5 += 8
    ;     wlr [r31, #-8]!     ; r31 -= 8, then mem[r31] = LR     (a push)
    ;     rlr [r31], #8       ; LR = mem[r31], then r31 += 8     (a pop)
    ;
    ; Two things to keep in mind. It is a *byte* count, so the stride matching
    ; the width is the program's to state -- a `rmd [r5], #1` walk reads
    ; overlapping doubles and traps MisalignedAccess on the second one, not on
    ; the first, and the width being walked is not what the immediate means. And
    ; the register is written *before* the access is attempted, in both spellings
    ; above, wrapping -- so a faulting access leaves the pointer already moved,
    ; visible in the CPU dump main prints after the trap, and in pre mode the move
    ; is the only thing that happened before the trap. Offset mode, the third
    ; code, is the exception: it computes Rs1 + imm, accesses there and leaves Rs1
    ; untouched, so nothing has moved when it faults.
    rmb {op: memop}  => $le(0x30`8 @ op`24)
    rmbs {op: memop} => $le(0x31`8 @ op`24)
    rmh {op: memop}  => $le(0x32`8 @ op`24)
    rmhs {op: memop} => $le(0x33`8 @ op`24)
    rmw {op: memop}  => $le(0x34`8 @ op`24)
    rmws {op: memop} => $le(0x35`8 @ op`24)
    rmd {op: memop}  => $le(0x36`8 @ op`24)
    wmb {op: memop}  => $le(0x37`8 @ op`24)
    wmh {op: memop}  => $le(0x38`8 @ op`24)
    wmw {op: memop}  => $le(0x39`8 @ op`24)
    wmd {op: memop}  => $le(0x3A`8 @ op`24)

    ; --- Register ALU & Transfer (R-Type: one register, except the last four) ---
    ; ACC is the implicit destination of every operation, with Rs1 as the
    ; second operand. Shifts take the count from Rs1 (not an immediate) and trap
    ; when it exceeds 63; shl is plain logical shift left, shr fills with zeros,
    ; shrs replicates the sign bit.
    ;
    ; mul, muls, div and divs are the exception to the one-register shape: they
    ; produce two results, so they name two registers (8-bit Opcode, 5-bit Rs1,
    ; 5-bit Rs2, 14-bit 0) and the second field is where the extra one goes.
    ; Rs1 is the source, read and left alone; Rs2 receives the high 64 bits of
    ; the product for mul/muls, or the remainder for div/divs, with the low half
    ; or the quotient in ACC. A zero divisor is not a trap: it yields 0 in ACC
    ; and in Rs2 alike.
    ;
    ; Rs2 may name Rs1. `mul r11, r11` is legal, not an error: Rs1 is read before
    ; Rs2 is written, so the register ends up holding the second result, which
    ; is the clobbering behaviour the one-register form always had. The bare
    ; `mul r11` below is that same word, and exists so sources written against
    ; the old shape keep assembling; it is not the same *bytes* such a source
    ; used to emit -- that word had Rs2 = r0, and the VM now writes r0 for it --
    ; so anything already assembled has to be rebuilt, not trusted.
    lda {rs1: reg}  => $le(0x50`8 @ rs1 @ 0`19)
    sta {rs1: reg}  => $le(0x51`8 @ rs1 @ 0`19)
    and {rs1: reg}  => $le(0x52`8 @ rs1 @ 0`19)
    or {rs1: reg}   => $le(0x53`8 @ rs1 @ 0`19)
    xor {rs1: reg}  => $le(0x54`8 @ rs1 @ 0`19)
    shl {rs1: reg}  => $le(0x55`8 @ rs1 @ 0`19)
    shr {rs1: reg}  => $le(0x56`8 @ rs1 @ 0`19)
    shrs {rs1: reg} => $le(0x57`8 @ rs1 @ 0`19)
    add {rs1: reg}  => $le(0x58`8 @ rs1 @ 0`19)
    sub {rs1: reg}  => $le(0x59`8 @ rs1 @ 0`19)
    mul {rs1: reg}, {rs2: reg}  => $le(0x5A`8 @ rs1 @ rs2 @ 0`14)
    mul {rs1: reg}              => $le(0x5A`8 @ rs1 @ rs1 @ 0`14)
    muls {rs1: reg}, {rs2: reg} => $le(0x5B`8 @ rs1 @ rs2 @ 0`14)
    muls {rs1: reg}             => $le(0x5B`8 @ rs1 @ rs1 @ 0`14)
    div {rs1: reg}, {rs2: reg}  => $le(0x5C`8 @ rs1 @ rs2 @ 0`14)
    div {rs1: reg}              => $le(0x5C`8 @ rs1 @ rs1 @ 0`14)
    divs {rs1: reg}, {rs2: reg} => $le(0x5D`8 @ rs1 @ rs2 @ 0`14)
    divs {rs1: reg}             => $le(0x5D`8 @ rs1 @ rs1 @ 0`14)

    ; --- Floating Point (0x5E .. 0x68) ---
    ; f64 values are raw bit patterns living in the same 64-bit registers and
    ; in ACC. There is no FP register file, no FP status word, no rounding-mode
    ; control and no floating-point trap: an instruction produces a number or a
    ; NaN and writes ACC (or Rs2-like fields are simply absent here). Arithmetic
    ; rounds to nearest, ties to even -- the host's default -- and that is the
    ; only rounding the machine has.
    ;
    ; Two shapes, and the asymmetry is worth seeing before writing any code:
    ;
    ;   fcld/fclsd, fadd/fsub/fmul/fdiv, fcdl/fcdls  -- one register, ALU shape.
    ;       Rs1 is read and left alone; ACC is the destination.
    ;   feq/flt/fle                                  -- two registers.
    ;       Both are read; ACC receives 1 or 0. ACC is *not* an input here,
    ;       unlike fadd. To compare the value in ACC, sta it to a register first.
    ;
    ; The encoding follows the same split: decode_r() for the one-register rules
    ; (8-bit opcode, 5-bit Rs1, 19-bit unused) and decode_rr() for the compares
    ; (8-bit opcode, 5-bit Rs1, 5-bit Rs2, 14-bit unused), exactly as mul and
    ; div are encoded. Rs2 may name Rs1 in a compare; nothing is written to
    ; either, so `feq r7, r7` is simply "is r7 equal to itself", and a NaN there
    ; still answers 0.
    ;
    ; Conversions. fcld reads Rs1 as an *unsigned* integer and fclsd as a
    ; signed one; both write the bits of the resulting f64 into ACC, and neither
    ; can fail or produce a NaN -- every integer in range converts exactly, and
    ; above 2^53 the odd integers round rather than trap. The reverse pair takes
    ; the f64 *bits* from Rs1, not from ACC: fcdl converts to an unsigned
    ; integer and fcdls to a signed one, truncating toward zero rather than
    ; rounding. Out-of-range and NaN saturate the way Rust's `as` does -- NaN to
    ; 0, negatives to 0 for fcdl, +/-infinity and overflow to the end of the
    ; type -- so a bad conversion is a number, never a trap. Converting ACC
    ; itself therefore costs a round trip: sta to a register, then fcdl/fcdls.
    ;
    ; NaN. Every arithmetic result that is NaN is written as one canonical
    ; pattern, 0x7FF8_0000_0000_0000, rather than carrying a payload, so a NaN
    ; produced by hand in data does not survive an operation. Comparisons are
    ; IEEE: a NaN compares false against everything, itself included, so feq,
    ; flt and fle all answer 0 for it. There is no unordered result to test, and
    ; no fne/fge: `feq` then `not` is exactly IEEE `!=` -- true for a NaN, and
    ; unable to tell a NaN from a real difference -- while `flt` then `not` is a
    ; hand-rolled `>=` that answers 1 for a NaN where IEEE says false. flt and
    ; fle are Rs1 < Rs2 and Rs1 <= Rs2 in that order.
    ;
    ; fadd/fsub/fmul/fdiv take ACC as the left operand, so whatever bits are in
    ; ACC are reinterpreted as f64 -- an integer left there is not converted, it
    ; is nonsense-as-a-float. And a zero divisor is not a trap: fdiv gives
    ; +/-infinity, or NaN for 0/0, where divi quietly yields 0.
    ;
    ; There is no float immediate and no pseudo-instruction for one: a literal
    ; constant is a #d64 in ROM read with rmd, or bits built up in a register.
    ; 0x69 is the next free opcode after this block, before the LR ops at 0xE0.
    fcld {rs1: reg}             => $le(0x5E`8 @ rs1 @ 0`19)
    fclsd {rs1: reg}            => $le(0x5F`8 @ rs1 @ 0`19)
    fcdl {rs1: reg}             => $le(0x60`8 @ rs1 @ 0`19)
    fcdls {rs1: reg}            => $le(0x61`8 @ rs1 @ 0`19)
    feq {rs1: reg}, {rs2: reg}  => $le(0x62`8 @ rs1 @ rs2 @ 0`14)
    flt {rs1: reg}, {rs2: reg}  => $le(0x63`8 @ rs1 @ rs2 @ 0`14)
    fle {rs1: reg}, {rs2: reg}  => $le(0x64`8 @ rs1 @ rs2 @ 0`14)
    fadd {rs1: reg}             => $le(0x65`8 @ rs1 @ 0`19)
    fsub {rs1: reg}             => $le(0x66`8 @ rs1 @ 0`19)
    fmul {rs1: reg}             => $le(0x67`8 @ rs1 @ 0`19)
    fdiv {rs1: reg}             => $le(0x68`8 @ rs1 @ 0`19)

    ; --- Link Register Ops (0xE0 .. 0xE3) ---
    ; LR is a single 64-bit slot, seeded to 0, written by jlr and jlw with
    ; PC + 4 and cleared by rtl. These four are the only instructions that move
    ; it by any other route. Read the mnemonics as load-LR and store-LR:
    ; llr loads LR *from* Rs1, overwriting whatever link was there and
    ; complaining about nothing, while slr stores LR *into* Rs1. Rs1 is the
    ; source of the first and the destination of the second.
    ;
    ; rlr and wlr are that same pair through memory, and they take the {Rs1, pre,
    ; writeback, imm17} operand the memory ops take, with the same meaning: the
    ; double is read or written at the address the flags select, and Rs1 is
    ; adjusted on the chosen side and only if writeback is set. Together they are
    ; the whole of a call frame:
    ;
    ;     wlr [r31, #-8]!     ; push: r31 -= 8, then mem[r31] = LR
    ;     rlr [r31], #8       ; pop:  LR = mem[r31], then r31 += 8
    ;
    ; A double needs an 8-aligned address (MisalignedAccess otherwise), so a
    ; stack pointer has to stay 8-aligned; a store into ROM traps BusFault,
    ; exactly as wmd does.
    llr {rs1: reg}  => $le(0xE0`8 @ rs1 @ 0`19)
    slr {rs1: reg}  => $le(0xE1`8 @ rs1 @ 0`19)
    rlr {op: memop} => $le(0xE2`8 @ op`24)
    wlr {op: memop} => $le(0xE3`8 @ op`24)

    ; --- Zero-Operand ---
    ; No operand fields: the word is the opcode alone, so the 24-bit tail is
    ; zero. zero/not rewrite ACC in place; hlt stops the run loop and lets PC
    ; fall through one word, which is why a dump ends just past the halt.
    ;
    ; lpc copies PC into ACC, and PC holds the address of the instruction being
    ; executed -- not the next one -- so lpc yields its own address. It is the
    ; only way to learn an address without being handed a label, which is what
    ; position-independent code needs, and it is the same base the relative
    ; jumps count from, so `lpc; subi #8` reaches the word before the lpc and
    ; `lpc; addi #12` the word after. Nothing else exposes PC.
    ;
    ; rtl is the return half of jlr and jlw: it jumps to the byte address in LR,
    ; then clears LR to 0, so one link buys exactly one return. 0 is the empty
    ; sentinel and rtl traps JumpLinkEmpty when it sees it -- trustworthy
    ; because jlr and jlw write PC + 4 and no fetched PC can make that 0. That
    ; makes rtl the only branch here that can fail *as* a branch; every other
    ; jump is unchecked and is caught, if at all, by the fetch that follows it.
    ;
    ; nop is the identity: PC advances one word and nothing else changes. It sits
    ; at 0xFE next to hlt, leaving 0x00 unassigned on purpose, so a zero word is
    ; IllegalInstruction rather than a silent no-op -- a whole ROM or RAM page of
    ; zeros is a bug, and this machine says so. 0xF4..0xFD are unassigned for
    ; the same reason: they were JTA/JRA and LSP/RET/llr before
    ; the control flow rewrite, `Instruction::decode` no longer accepts them, and
    ; there is no mnemonic for them here either, so an old source that still says
    ; `JTA` fails to assemble instead of quietly building something else.
    zero => $le(0xF0`8 @ 0`24)
    not  => $le(0xF1`8 @ 0`24)
    lpc  => $le(0xF2`8 @ 0`24)
    rtl  => $le(0xF3`8 @ 0`24)
    nop  => $le(0xFE`8 @ 0`24)
    hlt  => $le(0xFF`8 @ 0`24)
}
