; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; The instruction-set smoke test: one numbered test per instruction class,
; immediate arithmetic through memory, ending in a marker the state dump shows.
; What it leaves out is in "Not covered" below.
;
; Reporting protocol. r30 is set at the start of each test and holds that test's
; number for the rest of it, so a halt that is not the pass marker says exactly
; where the run stopped:
;
;     r30 = 1..13   the run reached fail, and test <r30> is the one that failed
;     r30 = 0x7FFF  all thirteen passed
;
; Both exits are hlt, so nothing is printed and the exit code is 0 either way:
; read the dump. Every check computes actual - expected into r15 and branches on
; the zero test, and r29 holds the expected value, so a failure leaves both the
; difference (r15) and what it should have been (r29) in the dump. That
; difference is the first thing to look at -- it says which comparison inside
; the test failed, where r30 only says which test. In v0 this register pair was
; ACC and r29; the destination moved from the implicit ACC to a named register
; and nothing else about the protocol changed.
;
; Registers, by convention:
;
;     r30        the test number, or the pass marker
;     r29        expected value, loaded immediately before each comparison
;     r15        actual - expected: the difference, and the zero test's operand
;     r10, r11   actual value, and the operand the two-result ops must not touch
;     r12        test 2's lpc delta, then the actual value of a float check
;     r13        the second result of a two-result op, or a float operand
;     r14        saved link (test 8), ROM pointer for float/code constants
;     r16        feq/flt/fle result: 1 or 0, where no comparison wants a copy
;     r17        test 9's float scratch page, RAM base + 0x200
;     r1         shift counts, for the register forms of shl/shr/shrs
;     r20..r24   RAM base and addresses, save/restore scratch, random source
;     r31        untouched, except for test 6's frame, which restores it
;     f10..f15   test 9's float operands: 1.5, 2.25, actual, operand, expected, +0.0
;
; Tests, in the order they run:
;
;   1  immediate arithmetic, including a negative immediate: (100+25-30)*3/5-7
;      = 50, where `addi #-7` only lands on 50 if the 19-bit field sign-extends
;   2  lpc: two plain ones with a nop between, 8 bytes apart, which pins the word
;      size at 4 and proves nop really is one word (v0 read 12 here only because
;      an `sta` sat between the two lpc); then the immediate form in both
;      directions, checked against `ldi rd, #label` rather than another lpc, so
;      a base off by a word cannot cancel itself out; then
;      zero/not and and/or/xor on one value, and the same three bitwise results
;      again through andi/ori/xori, plus the sign-extended edges where the
;      immediate is really a 64-bit mask
;   3  all six shifts. shl, shr (logical) and shrs (arithmetic) take their count
;      from a register, and the last two run on the same negative value so the
;      difference between them shows; then shli, shri and shrsi on the same
;      inputs with the count as an immediate, which must give the same results
;      with no count register at all
;   4  mul/muls, div/divs, and division by zero: the second result -- high half
;      of the product, or the remainder -- in an explicit destination register
;      while the operand survives, checked after every operation; signed
;      division truncating toward zero; 0 in the destination and 0 in r13 when
;      the divisor is 0, and 0 in the destination for divi; then the aliased
;      spelling `mul r11, r11, r11`, where the factor is read before anything is
;      written and r11 ends up holding the high half
;   5  each conditional jump taken on its own condition (jez, jgz, jlz, jnz),
;      then jmp
;   6  the call machinery: jlw/rtl as a leaf, then the same frame with an inner
;      call nested inside it, so wlr/rlr have to save and restore LR; then jtr
;      and jlr with a target computed at runtime from lpc. All of those check the
;      link, and that the argument register came through the jump untouched
;   7  memory: the RAM base built as 1 << 56, then stores and loads at 8, 16, 32
;      and 64 bits, the sign-extending loads (rmbs/rmhs/rmws) and zero-extending
;      counterparts (rmb/rmh) on negative values, and the writeback flag moving
;      r20 on both sides of the access
;   8  slr/llr: a link saved in a register across a nested jlw call, then put
;      back and returned through -- the argument register rides across unchanged
;   9  floats, both banks: rmf brings the constants in bit-exactly, fmov copies
;      inside the f-bank without converting, fadd/fsub/fmul/fdiv and the
;      comparisons, fcld/fclsd/fcdl/fcdls including unsigned input, truncation
;      and saturation, a NaN payload that survives rmf and fmov but not
;      arithmetic, -0.0 kept bit-exact through memory, and wmf/rmd showing the
;      f-bank's bits and reading them back
;  10  offset addressing, the third pre/writeback code: written as
;      `[r20, #8]` with no `!`, read and written at Rs1 + imm, and Rs1 has to
;      come through untouched
;  11  self-modifying code and the instruction cache: two words written into RAM,
;      called through jlr, then rewritten and called again -- the second call must
;      see the new word, not the cached one
;  12  the random source at region 0xFF: two 64-bit draws that must differ (a
;      repeat is a 2^-64 event and a failure), then the scratch is cleared
;  13  the seeded random source at offset 8: the same two-draw disagreement for
;      the machine's own stream, then byte, half and word reads that must each
;      be a zero-extended prefix of a draw of their own -- seed-agnostic by
;      construction, since the guest cannot see what `--seed` was
;
; What a passing run looks like:
;
;     r30 = 0x7FFF   Halted: true
;     LR  = 0        test 11's rtl cleared the last link
;     r31 = 0x0100000010000000   one past the end of RAM, as Cpu::new left it
;     r20 = 0x0100000000000000   RAM base, rebuilt by test 11
;     r21 = 0x0100000000000000   the same base, kept by test 10's offset check
;     r22 = 0x0100000000000100   the RAM code page test 11 used
;     r29 = 0x2B     the last expected value loaded (43, from test 11)
;     r15 = 0        test 13's last comparison, zeroed on the way out
;     r1  = 60       the last shift count the register forms used (test 3)
;     r13 = 0xFFFFFFFFFFFFFFFF   -1, the last integer conversion input (test 9)
;     r12 = 0        the last fcdl saturated to u64::MAX, and `not` zeroed it
;     r17 = 0x0100000000000200   test 9's float scratch page
;     f10 = 0x3FF8000000000000   1.5, test 9's first operand
;     f11 = 0x4002000000000000   2.25
;     f12 = 0x43F0000000000000   2^64, the last fcld
;     f13 = 0x7FF0000000000000   +inf, the last rmf
;     f14 = 0x43F0000000000000   2^64, the last expected constant
;     f15 = 0x0000000000000000   +0.0
;
; The contract is r30 and Halted. The rest are consequences of what the last
; tests happened to leave, so they move if a test is edited; PC and LR move if
; instructions are inserted anywhere.
;
; Not covered, each needing its own image because a trap ends the run:
; MisalignedAccess, BusFault, IllegalInstruction and JumpLinkEmpty, the -c
; instruction budget, and MMIO/stdout, which needs a device and not a dump.
; Nothing here checks the it counter either: no instruction can read it.
;
; Two v0 sub-tests do not survive the port, both because the instruction they
; measured no longer exists. The one-register `mul r11` / `div r11` spelling is
; gone -- with an explicit destination there is no canonical place for the second
; result -- so test 4 checks the aliased three-register form instead, which is
; the behaviour that spelling used to document. And every `lda`/`sta` pair around
; a value is gone, so the "is it still in ACC" shuffling is gone with it.
;
; Assemble and run:
;     cargo run --release -- asm asm/examples/validation.asm --run

#include "../artisa.ruleset.asm"

main:
    ; -------------------------------------------------------------------------
    ; 1. Immediate Arithmetic & Negative Immediate Sign Extension (Test 1)
    ; -------------------------------------------------------------------------
    ldi r30, #1

    ldi r10, #100
    addi r10, #25   ; r10 = 125
    subi r10, #30   ; r10 = 95
    muli r10, #3    ; r10 = 285
    divi r10, #5    ; r10 = 57
    addi r10, #-7   ; r10 = 50 (tests negative i19 sign extension)

    ldi r29, #50
    mov r15, r10
    sub r15, r29
    jez r15, test_pc_and_logic
    jmp fail

    ; -------------------------------------------------------------------------
    ; 2. lpc Self-Address, zero, not, and, or, xor (Test 2)
    ; -------------------------------------------------------------------------
test_pc_and_logic:
    ldi r30, #2

    lpc r10         ; r10 = address of this instruction
    nop             ; one word for nothing, so the next lpc is 8 bytes on
    lpc r11         ; r11 = address of this instruction (r10 + 8)
    mov r12, r11
    sub r12, r10    ; r12 should be 8: 2 words of 4 bytes

    ldi r29, #8
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    ; The immediate form, both directions, and deliberately *not* compared
    ; against another lpc: two of them would cancel any constant error in the
    ; base, and the base -- this word, not the next -- is the thing being pinned.
    ; So the reference is the assembler's own label arithmetic, `ldi rd, #label`.
    ; Backwards first: `$` is this lpc's address, so `label - $` is negative here.
lpc_back:
    ldi r10, #lpc_back          ; A, straight from the assembler
    lpc r11, #(lpc_back - $)    ; (A + 4) + (A - (A + 4)) = A
    sub r11, r10
    jnz r11, fail

    ; ...then forwards onto a label, the idiom the form exists for. The nop keeps
    ; the offset longer than a word, so a PC + 4 base would be off by eight.
    lpc r11, #(lpc_target - $)
    nop
lpc_target:
    ldi r10, #lpc_target
    sub r11, r10
    jnz r11, fail

    zero r10        ; r10 = 0
    jnz r10, fail
    not r10         ; r10 = -1 (all 1s)
    ldi r11, #0x0F0F
    and r10, r11    ; r10 = 0x0F0F
    ldi r11, #0x00FF
    or r10, r11     ; r10 = 0x0FFF
    ldi r11, #0x0FF0
    xor r10, r11    ; r10 = 0x000F
    mov r12, r10

    ldi r29, #15
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    ; The same three results from the immediate forms, one instruction and no
    ; operand register each -- the same contrast test 3 draws for the shifts.
    ldi r10, #-1
    andi r10, #0x0F0F   ; 0x0F0F: a positive mask keeps only those bits
    ori r10, #0x00FF    ; 0x0FFF
    xori r10, #0x0FF0   ; 0x000F

    ldi r29, #15
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; Sign extension is where the immediate forms differ from a mask, so both
    ; ends are pinned. A negative immediate is a 64-bit mask: andi #-8 clears
    ; the low three bits and nothing else, so adding 8 back gives 0 again.
    ldi r10, #-1
    andi r10, #-8       ; 0xFFFF_FFFF_FFFF_FFF8
    addi r10, #8
    jnz r10, fail

    ; ori with a negative immediate sets everything but the low bits.
    zero r10
    ori r10, #-8        ; 0xFFFF_FFFF_FFFF_FFF8
    addi r10, #8
    jnz r10, fail

    ; The raw-pattern edge: 0x40000..0x7FFFF has bit 18 set, so #0x7FFFF is -1.
    ; Reading it as +524,287 would leave r10 = 0x7FFFF and the addi would miss.
    ldi r10, #-1
    andi r10, #0x7FFFF  ; -1 & -1 = -1, the identity
    addi r10, #1
    jnz r10, fail

    ldi r10, #-1
    xori r10, #0x7FFFF  ; -1 ^ -1 = 0
    jnz r10, fail

    zero r10
    jez r10, test_shifts
    jmp fail

    ; -------------------------------------------------------------------------
    ; 3. Shifts: register counts, then immediate counts (Test 3)
    ; -------------------------------------------------------------------------
test_shifts:
    ldi r30, #3

    ldi r10, #1
    ldi r1, #4      ; shift count = 4
    shl r10, r1     ; r10 = 16

    ldi r29, #16
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r10, #-16   ; negative value to distinguish shr vs shrs
    ldi r1, #2      ; shift count = 2
    shrs r10, r1    ; arithmetic shift right -> -4

    ldi r29, #-4
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r10, #-16   ; 0xFFFF_FFFF_FFFF_FFF0
    ldi r1, #60     ; logical shift right by 60 -> 0x0F (15)
    shr r10, r1

    ldi r29, #15
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; The immediate forms: same three results, one instruction each, no count
    ; register. shli/shri/shrsi take their count from the instruction word, so
    ; r1 is not touched by anything below.
    ldi r10, #1
    shli r10, #4    ; 16

    ldi r29, #16
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r10, #-16
    shrsi r10, #2   ; arithmetic shift right -> -4

    ldi r29, #-4
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r10, #-16
    shri r10, #60   ; logical shift right -> 15

    ldi r29, #15
    mov r15, r10
    sub r15, r29
    jez r15, test_mul_div
    jmp fail

    ; -------------------------------------------------------------------------
    ; 4. mul, muls, div, divs & Divide-by-Zero Behavior (Test 4)
    ; -------------------------------------------------------------------------
test_mul_div:
    ldi r30, #4

    ; rd is the multiplicand or the dividend; rs1 is the second factor or the
    ; divisor and is never written; rs2 takes the second result. So nothing
    ; needs reloading between the operations below and r11 can be checked after
    ; each one -- that is the whole difference from the clobbering form, where
    ; every mul/div destroyed the register it had just read.

    ; Signed multiply with negative operands: (-6) * (-7) = 42, high word = 0
    ldi r11, #-7
    ldi r10, #-6
    muls r10, r11, r13  ; r10 = 42, r13 = 0

    ldi r29, #42
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    jnz r13, fail       ; check high 64 bits == 0

    ldi r29, #-7        ; and the operand is still -7
    mov r15, r11
    sub r15, r29
    jnz r15, fail

    ; Signed division with negative dividend: (-25) / 4 -> q = -6, rem = -1
    ldi r11, #4
    ldi r10, #-25
    divs r10, r11, r13  ; r10 = -6, r13 = -1

    ldi r29, #-6
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r29, #-1        ; remainder now lands in r13
    mov r15, r13
    sub r15, r29
    jnz r15, fail

    ldi r29, #4         ; divisor untouched
    mov r15, r11
    sub r15, r29
    jnz r15, fail

    ; Unsigned division: 100 / 6 -> q = 16, rem = 4
    ldi r11, #6
    ldi r10, #100
    div r10, r11, r13   ; r10 = 16, r13 = 4

    ldi r29, #16
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r29, #4
    mov r15, r13
    sub r15, r29
    jnz r15, fail

    ; Divide by zero: yields 0 in the destination and 0 in rs2
    zero r11
    ldi r10, #999
    divs r10, r11, r13  ; r10 = 0, r13 = 0
    jnz r10, fail
    jnz r13, fail

    ; divi has no second register, so a zero divisor only has rd to zero
    ldi r10, #999
    divi r10, #0
    jnz r10, fail

    ; Aliasing: rd == rs1 == rs2 is legal, and the documented order decides the
    ; result. Both factors are read before anything is written, and rs2 is
    ; written last, so r11 ends up holding the high half. The value is 2^32
    ; squared, which puts the *whole* product in the high word (low 0, high 1),
    ; so a wrong write order would leave 0 behind and be caught -- a product
    ; that fits in 64 bits would not distinguish the two orders at all.
    ldi r11, #1
    shli r11, #32
    mul r11, r11, r11   ; low 0 to r11, then high 1 over it
    subi r11, #1
    jnz r11, fail

    jmp test_jumps

    ; -------------------------------------------------------------------------
    ; 5. Conditional & Unconditional Relative Jumps (Test 5)
    ; -------------------------------------------------------------------------
test_jumps:
    ldi r30, #5

    zero r10
    jez r10, j_gtz
    jmp fail

j_gtz:
    ldi r10, #1
    jgz r10, j_jlz
    jmp fail

j_jlz:
    ldi r10, #-1
    jlz r10, j_jnz
    jmp fail

j_jnz:
    ldi r10, #7
    jnz r10, j_jmp
    jmp fail

j_jmp:
    jmp test_call_and_indirect

    ; -------------------------------------------------------------------------
    ; 6. jlw/rtl, Nested LR Stack Save/Restore, jtr & jlr (Test 6)
    ; -------------------------------------------------------------------------
test_call_and_indirect:
    ldi r30, #6

    ldi r10, #10        ; pass the argument in r10
    jlw outer_fn        ; LR = return address, r10 untouched

    ldi r29, #25        ; outer adds 5, calls inner which adds 10 -> 10 + 5 + 10
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; Test jtr (indirect jump without link, touches no register). The target is
    ; computed from lpc: $ is the address of the addi, and the lpc is one word
    ; before it, so the difference needs that word added back. Writing it as a
    ; label difference instead of a word count keeps it right when a test is
    ; edited.
    lpc r10
    addi r10, #(jtr_target - $ + 4)
    ldi r15, #77
    jtr r10             ; r15 stays 77
    jmp fail

jtr_target:
    mov r11, r15
    ldi r29, #77
    mov r15, r11
    sub r15, r29
    jnz r15, fail

    ; Test jlr (indirect jump with link, touches no register but LR)
    lpc r10
    addi r10, #(jlr_target - $ + 4)
    ldi r16, #88
    jlr r10             ; LR = address of the jmp fail below, r16 stays 88
    jmp fail

jlr_target:
    mov r11, r16
    ldi r29, #88
    mov r15, r11
    sub r15, r29
    jnz r15, fail

    jmp test_memory

outer_fn:
    wlr [r31, #-8]!     ; push outer return LR onto stack
    addi r10, #5        ; r10 = arg + 5
    jlw inner_fn        ; calls inner (overwrites LR)
    rlr [r31], #8       ; pop outer return LR
    rtl

inner_fn:
    addi r10, #10       ; r10 = (arg + 5) + 10
    rtl

    ; -------------------------------------------------------------------------
    ; 7. RAM Load/Store Widths, Sign Extension & Writeback (Test 7)
    ; -------------------------------------------------------------------------
test_memory:
    ldi r30, #7

    ; Build region 0x01 (RAM) base address 0x0100_0000_0000_0000 in r20
    ldi r20, #1
    shli r20, #56       ; r20 = RAM base (8-byte aligned)

    ; Write byte 0xFE (-2) at [r20], advance r20 by 8 bytes via post-increment
    ldi r10, #-2
    wmb r10, [r20], #8  ; mem[base+0] = 0xFE, r20 = base + 8

    ; Read back from base+0 through r21. The read is post with imm 0, so r21
    ; comes through every load below untouched and is set once per slot.
    mov r21, r20
    subi r21, #8
    rmb r10, [r21]      ; unsigned -> 0xFE (254)
    ldi r29, #254
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    rmbs r10, [r21]     ; signed -> -2
    ldi r29, #-2
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; Write halfword -300 at [r20] (base+8, 2-byte aligned), advance r20 by 8
    ldi r10, #-300
    wmh r10, [r20], #8  ; mem[base+8] = 0xFED4, r20 = base + 16

    mov r21, r20
    subi r21, #8
    rmhs r10, [r21]     ; signed halfword -> -300
    ldi r29, #-300
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; ...and the same bytes without the sign fill: 0xFED4 = 65236
    rmh r10, [r21]      ; unsigned halfword -> 65236
    ldi r29, #0xFED4
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; Write word -12345 at [r20] (base+16, 4-byte aligned), advance r20 by 8
    ldi r10, #-12345
    wmw r10, [r20], #8  ; r20 = base + 24

    mov r21, r20
    subi r21, #8
    rmws r10, [r21]     ; signed word -> -12345
    ldi r29, #-12345
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ; The unsigned read of that word must leave the top 32 bits zero; rmws
    ; would leave them all ones. Shifting the result right by 32 is the cheap
    ; discriminator, since 0xFFFF_CFC7 itself is too wide for ldi -- and the
    ; immediate form does it without spending a count register.
    rmw r10, [r21]
    shri r10, #32
    jnz r10, fail

    ; Write 64-bit double with pre-increment [r20, #8]! -> r20 becomes base+32,
    ; writes at base+32
    ldi r10, #4321
    wmd r10, [r20, #8]! ; r20 = base + 32, mem[base+32] = 4321
    rmd r10, [r20]      ; r10 = 4321
    ldi r29, #4321
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    jmp test_lr_ops

    ; -------------------------------------------------------------------------
    ; 8. slr/llr: a link saved and restored through a register (Test 8)
    ; -------------------------------------------------------------------------
    ; A routine entered by jlw that calls again has to park its own link
    ; somewhere. slr/llr do it through a general register, with no memory
    ; traffic: the inner call is what overwrites LR, and llr puts the outer
    ; link back before the outer rtl uses it.
test_lr_ops:
    ldi r30, #8

    ldi r10, #5
    jlw lr_outer        ; LR = address after this call, r10 = 5

    ldi r29, #16        ; r10 = 5 + 1 + 10
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    jmp test_floats

lr_outer:
    slr r14             ; save the incoming link before the call clobbers LR
    addi r10, #1        ; r10 = 6
    jlw lr_inner        ; LR = address of the llr below
    llr r14             ; put the outer link back
    rtl

lr_inner:
    addi r10, #10       ; r10 = 16
    rtl

    ; -------------------------------------------------------------------------
    ; 9. Floating point: two banks, conversions, arithmetic, comparisons (Test 9)
    ; -------------------------------------------------------------------------
    ; The float constants live in ROM and enter the f-bank with rmf, which is
    ; bit-transparent. 1.5 has no integer equivalent, so fcld could not produce
    ; it without a second conversion and a divide, and a NaN payload or a -0.0
    ; could not be produced at all.
    ;
    ; The ordinary arithmetic checks use feq against an expected constant loaded
    ; the same way. That is exact once both sides are normal numbers: equality on
    ; f64 is bit equality there. The NaN and -0.0 checks cannot use it -- a NaN
    ; is false against itself, which would make the check vacuous, and -0.0
    ; equals +0.0, which would hide a lost sign bit. Those compare raw bits
    ; instead: store the f register with wmf, read the double back into a GP
    ; register with rmd, and subtract.
    ;
    ; r14 is the ROM pointer for a constant, r17 the RAM scratch page.
test_floats:
    ldi r30, #9

    ; r17 = RAM base + 0x200: 8-aligned, clear of the offsets tests 7 and 11 use,
    ; so the f-bank can be stored and reloaded without touching r31 (test 6's
    ; frame owns the stack and restores it).
    ldi r17, #1
    shli r17, #56
    addi r17, #0x200

    ; f10 = 1.5, f11 = 2.25 -- the two operands most checks use
    ldi r14, #f_1_5
    rmf f10, [r14]
    ldi r14, #f_2_25
    rmf f11, [r14]

    ; f15 = +0.0 without a constant: zero in a GP register, then convert
    zero r13
    fcld f15, r13

    ; fadd: 1.5 + 2.25 = 3.75. The arithmetic is two-address in fd and there is
    ; no free source field, so the left operand is copied with fmov first.
    fmov f12, f10
    fadd f12, f11
    ldi r14, #f_3_75
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fsub: 1.5 - 2.25 = -0.75
    fmov f12, f10
    fsub f12, f11
    ldi r14, #f_neg_0_75
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fmul: 1.5 * 2.25 = 3.375
    fmov f12, f10
    fmul f12, f11
    ldi r14, #f_3_375
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fdiv: 3.0 / 1.5 = 2.0
    ldi r14, #f_3
    rmf f12, [r14]
    fdiv f12, f10
    ldi r14, #f_2
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fdiv by zero: 1.5 / 0.0 = +inf, where divi would say 0
    fmov f12, f10
    fdiv f12, f15
    ldi r14, #f_inf
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; 0.0 / 0.0 = NaN, and it lands canonical. Bits, not feq: a NaN is false
    ; against everything, so feq could not tell it from a wrong answer.
    fmov f12, f15
    fdiv f12, f15
    wmf f12, [r17]
    rmd r12, [r17]
    ldi r14, #f_nan
    rmd r29, [r14]
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    ; NaN + 1.5 stays the canonical NaN
    ldi r14, #f_nan
    rmf f12, [r14]
    fadd f12, f10
    wmf f12, [r17]
    rmd r12, [r17]
    ldi r14, #f_nan
    rmd r29, [r14]
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    ; A NaN with a payload reaches the f-bank through rmf unchanged, and fmov
    ; keeps it unchanged too: a copy is not an operation, so nothing
    ; canonicalises it. The arithmetic below does rewrite it. The payload,
    ; 0x7FF8_0000_0000_0123, is built in a GP register and stored with wmd, so
    ; the expectation does not come from the memory the f-bank read.
    ldi r29, #0x7FF8
    shli r29, #48
    ldi r12, #0x123
    or r29, r12             ; r29 = 0x7FF8_0000_0000_0123
    wmd r29, [r17]          ; ... into RAM ...
    rmf f13, [r17]          ; ... into the f-bank, unchanged ...
    wmf f13, [r17]          ; ... and back out
    rmd r12, [r17]
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    fmov f14, f13           ; fmov copied those bits ...
    wmf f14, [r17]
    rmd r12, [r17]
    mov r15, r12
    sub r15, r29            ; r29 is still the payload
    jnz r15, fail

    fadd f14, f10           ; ... and arithmetic did not keep them
    wmf f14, [r17]
    rmd r12, [r17]
    ldi r14, #f_nan
    rmd r29, [r14]
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    ; -0.0 is reachable only through memory, and its sign bit must survive rmf:
    ; 0x8000_0000_0000_0000, not zero. feq still calls it equal to +0.0,
    ; because IEEE equality does not separate the zeros.
    ldi r14, #f_neg_zero
    rmf f13, [r14]
    wmf f13, [r17]
    rmd r12, [r17]
    ldi r29, #0x8000
    shli r29, #48           ; 0x8000_0000_0000_0000: the sign bit alone, built
    mov r15, r12            ; here so a wrong table entry cannot agree with it
    sub r15, r29
    jnz r15, fail

    feq r16, f13, f15
    subi r16, #1
    jnz r16, fail

    ; wmf writes the bits as they are, and rmf reloads a value feq agrees with.
    ldi r14, #f_3_75
    rmf f12, [r14]
    wmf f12, [r17]
    rmd r12, [r17]
    ldi r14, #f_3_75
    rmd r29, [r14]
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    rmf f14, [r17]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; wmf takes the same flags as wmd, and the register it moves is the address
    ; one in the r-bank: this stores at r17 + 8 and leaves r17 moved, which is
    ; what `!` means on a store.
    ldi r14, #f_3_75
    rmf f12, [r14]
    wmf f12, [r17, #8]!     ; r17 += 8, mem[r17] = 3.75
    subi r17, #8            ; put the page pointer back
    rmd r12, [r17, #8]      ; the double is at the old r17 + 8
    ldi r14, #f_3_75
    rmd r29, [r14]
    mov r15, r12
    sub r15, r29
    jnz r15, fail

    ; feq: false for 1.5 vs 2.25, true for a value against itself. The result
    ; goes to r16: the compares name three registers, none of them a destination
    ; shared with the operands.
    feq r16, f10, f11
    jnz r16, fail
    feq r16, f10, f10
    subi r16, #1
    jnz r16, fail

    ; flt: true for 1.5 < 2.25, false the other way round
    flt r16, f10, f11
    subi r16, #1
    jnz r16, fail
    flt r16, f11, f10
    jnz r16, fail

    ; fle: true for 2.25 <= 2.25
    fle r16, f11, f11
    subi r16, #1
    jnz r16, fail

    ; a NaN is false against itself, even for feq
    ldi r14, #f_nan
    rmf f13, [r14]
    feq r16, f13, f13
    jnz r16, fail

    ; fcld: unsigned 7 -> 7.0. The integer stays in the r-bank, the result lands
    ; in fd, and neither is destroyed.
    ldi r13, #7
    fcld f12, r13
    ldi r14, #f_7
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fclsd: signed -7 -> -7.0
    ldi r13, #-7
    fclsd f12, r13
    ldi r14, #f_neg_7
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fcld reads the bits unsigned: all ones is 2^64, not -1
    ldi r13, #-1
    fcld f12, r13
    ldi r14, #f_2p64
    rmf f14, [r14]
    feq r16, f12, f14
    subi r16, #1
    jnz r16, fail

    ; fcdl truncates toward zero: 2.9 -> 2
    ldi r14, #f_2_9
    rmf f13, [r14]
    fcdl r12, f13
    subi r12, #2
    jnz r12, fail

    ; fcdls truncates toward zero too: -2.9 -> -2
    ldi r14, #f_neg_2_9
    rmf f13, [r14]
    fcdls r12, f13
    subi r12, #-2
    jnz r12, fail

    ; fcdl saturates rather than trapping: -1.5 -> 0
    ldi r14, #f_neg_1_5
    rmf f13, [r14]
    fcdl r12, f13
    jnz r12, fail

    ; fcdls keeps the sign and truncates: -1.5 -> -1
    ldi r14, #f_neg_1_5
    rmf f13, [r14]
    fcdls r12, f13
    subi r12, #-1
    jnz r12, fail

    ; NaN converts to 0 rather than trapping
    ldi r14, #f_nan
    rmf f13, [r14]
    fcdl r12, f13
    jnz r12, fail

    ; +inf saturates to u64::MAX, so `not` leaves 0
    ldi r14, #f_inf
    rmf f13, [r14]
    fcdl r12, f13
    not r12
    jnz r12, fail

    jmp test_offset

    ; -------------------------------------------------------------------------
    ; 10. Offset addressing: pre=1, writeback=0 (Test 10)
    ; -------------------------------------------------------------------------
    ; This is the third code of the two flag bits: `[rN, #imm]` with no `!`, so
    ; pre=1 and writeback=0. The address is r20 + 8 and r20 must come through
    ; untouched, unlike both indexed forms.
test_offset:
    ldi r30, #10

    ; rebuild the RAM base 0x0100_0000_0000_0000 in r20
    ldi r20, #1
    shli r20, #56
    mov r21, r20        ; r21 remembers the base, to prove r20 does not move

    ldi r10, #777
    wmd r10, [r20, #8]  ; offset: mem[r20 + 8] = 777, r20 unchanged

    mov r15, r20
    sub r15, r21        ; 0 only if the offset form left r20 alone
    jnz r15, fail

    rmd r10, [r20, #8]  ; offset: r10 = mem[r20 + 8], r20 unchanged
    ldi r29, #777
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    jmp test_icache

    ; -------------------------------------------------------------------------
    ; 11. Self-modifying code and instruction-cache invalidation (Test 11)
    ; -------------------------------------------------------------------------
    ; Two words -- `ldi r10, #42` and `rtl` -- are written into RAM and called
    ; through jlr, which returns through the rtl. The immediate word is then
    ; rewritten to `ldi r10, #43` and the call repeated. If the store failed to
    ; invalidate the cached decode, the second call re-runs the old word and r10
    ; still says 42.
test_icache:
    ldi r30, #11

    ; rebuild the RAM base in r20, then use base + 0x100 as the code page
    ldi r20, #1
    shli r20, #56
    mov r22, r20
    addi r22, #0x100

    ldi r14, #ram_code_42
    rmd r10, [r14]      ; r10 = the two words, packed little-endian
    wmd r10, [r22]      ; mem[code] = ldi r10, #42 ; rtl

    jlr r22             ; the rtl in RAM returns here, r10 = 42
    ldi r29, #42
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    ldi r14, #ram_code_43
    rmd r10, [r14]
    wmd r10, [r22]      ; rewrite the same page

    jlr r22             ; must be 43, not the cached 42
    ldi r29, #43
    mov r15, r10
    sub r15, r29
    jnz r15, fail

    jmp test_random

    ; -------------------------------------------------------------------------
    ; 12. The random source at region 0xFF (Test 12)
    ; -------------------------------------------------------------------------
    ; Offset 0 draws from the host and every read is fresh, so two 64-bit reads
    ; must disagree. A repeat is a 2^-64 event, and treating it as a failure is
    ; what keeps this test deterministic enough to read a dump from. Offset 8 is
    ; a different source with a test of its own; this one is the host's.
test_random:
    ldi r30, #12

    ldi r24, #-1
    shli r24, #56       ; r24 = 0xFF00_0000_0000_0000, region 0xFF offset 0

    rmd r10, [r24]
    rmd r11, [r24]
    mov r15, r10
    sub r15, r11
    jez r15, fail

    ; leave no entropy in the dump
    zero r10
    zero r11
    zero r24

    jmp test_seeded_prng

    ; -------------------------------------------------------------------------
    ; 13. The seeded random source, region 0xFF offset 8 (Test 13)
    ; -------------------------------------------------------------------------
    ; Offset 8 draws from the machine's own SplitMix64 instead of the host, so
    ; the stream is a function of `--seed N`, or of a host seed when the flag is
    ; absent. That is what constrains the test: the guest cannot know the seed,
    ; so nothing here may compare a draw against an expected value -- a
    ; hardcoded one would pass under one seed, and the default is random. The
    ; shape of the port is what is checkable, and it is checkable under any
    ; seed.
    ;
    ; First the 64-bit width, the one the flag exists for: the state advances on
    ; every draw, so two reads at the same address must differ. A repeat is the
    ; same 2^-64 event test 12 treats as failure, and it is the property that
    ; makes `--seed` worth having -- pin the seed and this comparison sees the
    ; same pair on every run.
    ;
    ; Then the narrower widths, which are a path of their own in `Memory`: each
    ; draws a fresh 64-bit value and hands back a prefix of it, so a byte read
    ; carries nothing above bit 7, a halfword nothing above 15, a word nothing
    ; above 31. A whole draw leaking through a narrow read, or sign fill on it,
    ; would show up here. Shifting right by the width is the discriminator, the
    ; same one test 7 uses on `rmw`; it branches on the shifted value rather
    ; than through r15 and r29 because the expected value is zero.
test_seeded_prng:
    ldi r30, #13

    ldi r24, #-1
    shli r24, #56       ; r24 = 0xFF00_0000_0000_0000, region 0xFF offset 0
    addi r24, #8        ; ...and offset 8, the seeded port

    rmd r10, [r24]
    rmd r11, [r24]
    mov r15, r10
    sub r15, r11
    jez r15, fail

    rmb r10, [r24]
    shri r10, #8        ; a byte draw carries nothing above bit 7
    jnz r10, fail

    rmh r10, [r24]
    shri r10, #16       ; nor a halfword above bit 15
    jnz r10, fail

    rmw r10, [r24]
    shri r10, #32       ; nor a word above bit 31
    jnz r10, fail

    ; Leave no draw in the dump, r15 included: the shift above already reduced
    ; the last word read to zero, and a zero difference is what a reader of the
    ; dump should see from a test that compares nothing against an expectation.
    zero r10
    zero r11
    zero r24
    zero r15

    jmp pass

    ; -------------------------------------------------------------------------
    ; Termination States
    ; -------------------------------------------------------------------------
pass:
    ldi r30, #0x7FFF
    hlt

fail:
    ; r30 contains the failing test number (1..13)
    hlt

; ----------------------------------------------------------------------------
; Data: f64 bit patterns, and the RAM code test 11 copies and rewrites.
; Nothing below is executed from ROM; #align 64 keeps every #d64 8-aligned so a
; single rmd can read it.
; ----------------------------------------------------------------------------
#align 64

f_1_5:        #d64 $le(0x3FF8_0000_0000_0000)   ;  1.5
f_2_25:       #d64 $le(0x4002_0000_0000_0000)   ;  2.25
f_3:          #d64 $le(0x4008_0000_0000_0000)   ;  3.0
f_2:          #d64 $le(0x4000_0000_0000_0000)   ;  2.0
f_3_75:       #d64 $le(0x400E_0000_0000_0000)   ;  3.75
f_neg_0_75:   #d64 $le(0xBFE8_0000_0000_0000)   ; -0.75
f_3_375:      #d64 $le(0x400B_0000_0000_0000)   ;  3.375
f_7:          #d64 $le(0x401C_0000_0000_0000)   ;  7.0
f_neg_7:      #d64 $le(0xC01C_0000_0000_0000)   ; -7.0
f_2p64:       #d64 $le(0x43F0_0000_0000_0000)   ;  2^64
f_2_9:        #d64 $le(0x4007_3333_3333_3333)   ;  2.9
f_neg_2_9:    #d64 $le(0xC007_3333_3333_3333)   ; -2.9
f_neg_1_5:    #d64 $le(0xBFF8_0000_0000_0000)   ; -1.5
f_inf:        #d64 $le(0x7FF0_0000_0000_0000)   ; +inf
f_nan:        #d64 $le(0x7FF8_0000_0000_0000)   ; canonical NaN
f_neg_zero:   #d64 $le(0x8000_0000_0000_0000)   ; -0.0

; ldi r10, #42 ; rtl, and the same pair with 43 -- low word first, as wmd
; stores it. The first word is op 0x01 | rd=10<<19 | 42 = 0x0150_002A; the
; second is 0xF300_0000. rd=10 is why the caller reads r10 after the call.
ram_code_42:  #d64 $le(0xF300_0000_0150_002A)
ram_code_43:  #d64 $le(0xF300_0000_0150_002B)
