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
;     r30 = 1..12   the run reached fail, and test <r30> is the one that failed
;     r30 = 0x7FFF  all twelve passed
;
; Both exits are hlt, so nothing is printed and the exit code is 0 either way:
; read the dump. ACC is the useful part of it, because every check computes
; actual - expected in ACC and branches on the zero flag, so a failure leaves
; the difference in ACC and the expected value in r29. That difference is the
; first thing to look at -- it says which comparison inside the test failed,
; where r30 only says which test.
;
; Registers, by convention:
;
;     r30        the test number, or the pass marker
;     r29        expected value, loaded immediately before each comparison
;     r10, r11   actual value, and the scratch the comparison uses
;     r12        test 2's lpc delta, then the actual value of a float check
;     r13        the second result of a two-result op, or a float operand
;     r14        saved link (test 8), ROM pointer for float/code constants
;     r1         shift counts, and the shift that builds the RAM base
;     r20..r24   RAM base and addresses, save/restore scratch, random source
;     r31        untouched, except for test 6's frame, which restores it
;
; Tests, in the order they run:
;
;   1  immediate arithmetic, including a negative immediate: (100+25-30)*3/5-7
;      = 50, where `addi #-7` only lands on 50 if the 24-bit field sign-extends
;   2  lpc yields its own address -- two of them with a nop between, 12 bytes
;      apart, which checks the word size and that nop really is one word --
;      then zero/not/and/or/xor on one value
;   3  the three shifts: shl, shr (logical) and shrs (arithmetic), the last two
;      on the same negative value so the difference between them shows, each
;      taking its count from a register rather than an immediate
;   4  mul/muls, div/divs, and division by zero: the second result -- high half
;      of the product, or the remainder -- in an explicit destination register
;      while the operand survives, checked after every operation; signed
;      division truncating toward zero; 0 in ACC and 0 in the destination when
;      the divisor is 0, and 0 in ACC for divi; then the one-register spelling,
;      which still assembles as Rs1 == Rs2 and so still overwrites its operand
;   5  each conditional jump taken on its own condition (jez, jgz, jlz, jnz),
;      then jmp
;   6  the call machinery: jlw/rtl as a leaf, then the same frame with an inner
;      call nested inside it, so wlr/rlr have to save and restore LR; then jtr
;      and jlr with a target computed at runtime. All of those check the link
;      and that ACC came through the jump untouched
;   7  memory: the RAM base built as 1 << 56, then stores and loads at 8, 16, 32
;      and 64 bits, the sign-extending loads (rmbs/rmhs/rmws) and zero-extending
;      counterparts (rmb/rmh) on negative values, and the writeback flag moving
;      r20 on both sides of the access
;   8  slr/llr: a link saved in a register across a nested jlw call, then put
;      back and returned through -- ACC still rides across unchanged
;   9  floats: fcld/fclsd/fcdl/fcdls including unsigned input, truncation and
;      saturation; fadd/fsub/fmul/fdiv; feq/flt/fle both ways; a NaN staying
;      false to itself and canonical through arithmetic; fdiv by zero
;  10  offset addressing, the third pre/writeback code that has no assembler
;      spelling: the word is emitted as data, read and written at Rs1 + imm, and
;      Rs1 has to come through untouched
;  11  self-modifying code and the instruction cache: two words written into RAM,
;      called through jlr, then rewritten and called again -- the second call must
;      see the new word, not the cached one
;  12  the random source at region 0xFF: two 64-bit draws that must differ (a
;      repeat is a 2^-64 event and a failure), then the scratch is cleared
;
; What a passing run looks like:
;
;     r30 = 0x7FFF   Halted: true
;     ACC = 0x7FFF   left there by the marker store
;     LR  = 0        test 11's rtl cleared the last link
;     r1  = 56       the shift count used to build the RAM base
;     r12 = 0x43F0000000000000   2^64, the last float actual stored
;     r13 = 0x7FF0000000000000   +inf, the last float operand
;     r14 = ROM offset of f_inf  the last constant pointer
;     r20 = 0x0100000000000000   RAM base, rebuilt by test 11
;     r21 = 0x0100000000000000   the same base, saved to prove the offset form
;                                left it alone
;     r22 = 0x0100000000000100   the RAM code page test 11 used
;     r29 = 43       the last expected value loaded
;     r31 = 0x0100000010000000   one past the end of RAM, as Cpu::new left it
;     every other register 0
;
; The contract is r30 and Halted. The rest are consequences of what the last
; tests happened to leave, so they move if a test is edited; PC and LR move if
; instructions are inserted anywhere.
;
; Not covered, each needing its own image because a trap ends the run:
; MisalignedAccess, BusFault, IllegalInstruction and JumpLinkEmpty, the -c instruction
; budget, and MMIO/stdout, which needs a device and not a dump. Nothing here checks the it
; counter either: no instruction can read it. Offset addressing (test 10) is exercised
; by hand-encoded words because the assembler still has no syntax for it, so that test
; proves the decoder and VM, not a spelling.
;
; Assemble and run:
;     cargo run --release -- asm asm/examples/validation.asm --run

#include "../artisa.ruleset.asm"

main:
    ; -------------------------------------------------------------------------
    ; 1. I-Type Arithmetic & Negative Immediate Sign Extension (Test 1)
    ; -------------------------------------------------------------------------
    ldi #1
    sta r30

    ldi #100
    addi #25        ; ACC = 125
    subi #30        ; ACC = 95
    muli #3         ; ACC = 285
    divi #5         ; ACC = 57
    addi #-7        ; ACC = 50 (tests negative i24 sign extension)
    sta r10

    ldi #50
    sta r29
    lda r10
    sub r29
    jez test_pc_and_logic
    jmp fail

    ; -------------------------------------------------------------------------
    ; 2. lpc Self-Address, zero, not, and, or, xor (Test 2)
    ; -------------------------------------------------------------------------
test_pc_and_logic:
    ldi #2
    sta r30

    lpc             ; ACC = address of this instruction
    sta r10
    nop             ; one word for nothing, so the next lpc is 12 bytes on
    lpc             ; ACC = address of this instruction (r10 + 12)
    sta r11
    lda r11
    sub r10         ; ACC should be 12
    sta r12

    ldi #12
    sta r29
    lda r12
    sub r29
    jnz fail

    zero            ; ACC = 0
    jnz fail
    not             ; ACC = -1 (all 1s)
    sta r10
    ldi #0x0F0F
    and r10         ; ACC = 0x0F0F
    sta r11
    ldi #0x00FF
    or r11          ; ACC = 0x0FFF
    sta r11
    ldi #0x0FF0
    xor r11         ; ACC = 0x000F
    sta r12

    ldi #15
    sta r29
    lda r12
    sub r29
    jez test_shifts
    jmp fail

    ; -------------------------------------------------------------------------
    ; 3. Shifts: shl, shr (logical), shrs (arithmetic) (Test 3)
    ; -------------------------------------------------------------------------
test_shifts:
    ldi #3
    sta r30

    ldi #1
    sta r10
    ldi #4
    sta r1          ; shift count = 4
    lda r10
    shl r1          ; ACC = 16
    sta r11

    ldi #16
    sta r29
    lda r11
    sub r29
    jnz fail

    ldi #-16        ; negative value to distinguish shr vs shrs
    sta r10
    ldi #2
    sta r1          ; shift count = 2
    lda r10
    shrs r1         ; arithmetic shift right -> -4
    sta r11

    ldi #-4
    sta r29
    lda r11
    sub r29
    jnz fail

    ldi #60
    sta r1          ; logical shift right by 60 -> 0x0F (15)
    lda r10         ; ACC = -16 (0xFFFF_FFFF_FFFF_FFF0)
    shr r1
    sta r11

    ldi #15
    sta r29
    lda r11
    sub r29
    jez test_mul_div
    jmp fail

    ; -------------------------------------------------------------------------
    ; 4. mul, muls, div, divs & Divide-by-Zero Behavior (Test 4)
    ; -------------------------------------------------------------------------
test_mul_div:
    ldi #4
    sta r30

    ; The second result goes to r13 and the operand stays in r11, so nothing
    ; needs reloading between the operations below and r11 can be checked after
    ; each one -- that is the whole difference from the clobbering form, where
    ; every mul/div destroyed the register it had just read.

    ; Signed multiply with negative operands: (-6) * (-7) = 42, high word = 0
    ldi #-7
    sta r11
    ldi #-6
    muls r11, r13   ; ACC = 42, r13 = 0
    sta r10

    ldi #42
    sta r29
    lda r10
    sub r29
    jnz fail

    lda r13         ; check high 64 bits == 0
    jnz fail

    ldi #-7         ; and the operand is still -7
    sta r29
    lda r11
    sub r29
    jnz fail

    ; Signed division with negative dividend: (-25) / 4 -> q = -6, rem = -1
    ldi #4
    sta r11
    ldi #-25
    divs r11, r13   ; ACC = -6, r13 = -1
    sta r10

    ldi #-6
    sta r29
    lda r10
    sub r29
    jnz fail

    ldi #-1         ; remainder now lands in r13
    sta r29
    lda r13
    sub r29
    jnz fail

    ldi #4          ; divisor untouched
    sta r29
    lda r11
    sub r29
    jnz fail

    ; Unsigned division: 100 / 6 -> q = 16, rem = 4
    ldi #6
    sta r11
    ldi #100
    div r11, r13    ; ACC = 16, r13 = 4
    sta r10

    ldi #16
    sta r29
    lda r10
    sub r29
    jnz fail

    ldi #4
    sta r29
    lda r13
    sub r29
    jnz fail

    ; Divide by zero: yields 0 in ACC and 0 in the destination
    zero
    sta r11
    ldi #999
    divs r11, r13   ; ACC = 0, r13 = 0
    jnz fail
    lda r13
    jnz fail

    ; divi has no second register, so a zero divisor only has ACC to zero
    ldi #999
    divi #0
    jnz fail

    ; The one-register spelling is still accepted and still destructive: it
    ; assembles as Rs1 == Rs2, so 7 * 3 leaves the low half in ACC and writes the
    ; high half back over the operand, exactly as this instruction did before
    ; the second register field existed.
    ldi #3
    sta r11
    ldi #7
    mul r11         ; ACC = 21, r11 = 0
    sta r10

    ldi #21
    sta r29
    lda r10
    sub r29
    jnz fail

    lda r11         ; overwritten by the high half, by design
    jnz fail

    jmp test_jumps

    ; -------------------------------------------------------------------------
    ; 5. Conditional & Unconditional Relative Jumps (Test 5)
    ; -------------------------------------------------------------------------
test_jumps:
    ldi #5
    sta r30

    zero
    jez j_gtz
    jmp fail

j_gtz:
    ldi #1
    jgz j_jlz
    jmp fail

j_jlz:
    ldi #-1
    jlz j_jnz
    jmp fail

j_jnz:
    ldi #7
    jnz j_jmp
    jmp fail

j_jmp:
    jmp test_call_and_indirect

    ; -------------------------------------------------------------------------
    ; 6. jlw/rtl, Nested LR Stack Save/Restore, jtr & jlr (Test 6)
    ; -------------------------------------------------------------------------
test_call_and_indirect:
    ldi #6
    sta r30

    ldi #10         ; pass argument in ACC
    jlw outer_fn    ; LR = return address, ACC preserved
    sta r10

    ldi #25         ; outer adds 5, calls inner which adds 10 -> 10 + 5 + 10 = 25
    sta r29
    lda r10
    sub r29
    jnz fail

    ; Test jtr (indirect jump without link, preserves ACC)
    lpc             ; address of lpc
    addi #24        ; jump ahead to jtr_target: 6 words from the lpc above
    sta r10
    ldi #77
    jtr r10         ; ACC stays 77
    jmp fail

jtr_target:
    sta r11
    ldi #77
    sta r29
    lda r11
    sub r29
    jnz fail

    ; Test jlr (indirect jump with link, preserves ACC)
    lpc
    addi #24        ; points to jlr_target: 6 words from the lpc above
    sta r10
    ldi #88
    jlr r10         ; LR = address of next instruction (jmp fail), ACC stays 88
    jmp fail

jlr_target:
    sta r11
    ldi #88
    sta r29
    lda r11
    sub r29
    jnz fail

    jmp test_memory

outer_fn:
    wlr [r31, #-8]! ; push outer return LR onto stack
    addi #5         ; ACC = arg + 5
    jlw inner_fn    ; calls inner (overwrites LR)
    rlr [r31], #8   ; pop outer return LR
    rtl

inner_fn:
    addi #10        ; ACC = (arg + 5) + 10
    rtl

    ; -------------------------------------------------------------------------
    ; 7. RAM Load/Store Widths, Sign Extension & Writeback (Test 7)
    ; -------------------------------------------------------------------------
test_memory:
    ldi #7
    sta r30

    ; Build region 0x01 (RAM) base address 0x0100_0000_0000_0000 in r20
    ldi #1
    sta r10
    ldi #56
    sta r1
    lda r10
    shl r1
    sta r20         ; r20 = RAM base (8-byte aligned)

    ; Write byte 0xFE (-2) at [r20], advance r20 by 8 bytes via post-increment
    ldi #-2
    wmb [r20], #8   ; mem[base+0] = 0xFE, r20 = base + 8

    ; Read back from base+0 using temporary register r21
    lda r20
    subi #8
    sta r21
    rmb [r21]       ; unsigned -> 0xFE (254)
    sta r10
    ldi #254
    sta r29
    lda r10
    sub r29
    jnz fail

    lda r20
    subi #8
    sta r21
    rmbs [r21]      ; signed -> -2
    sta r10
    ldi #-2
    sta r29
    lda r10
    sub r29
    jnz fail

    ; Write halfword -300 at [r20] (base+8, 2-byte aligned), advance r20 by 8
    ldi #-300
    wmh [r20], #8   ; mem[base+8] = 0xFED4, r20 = base + 16

    lda r20
    subi #8
    sta r21
    rmhs [r21]      ; signed halfword -> -300
    sta r10
    ldi #-300
    sta r29
    lda r10
    sub r29
    jnz fail

    ; ...and the same bytes without the sign fill: 0xFED4 = 65236
    lda r20
    subi #8
    sta r21
    rmh [r21]       ; unsigned halfword -> 65236
    sta r10
    ldi #0xFED4
    sta r29
    lda r10
    sub r29
    jnz fail

    ; Write word -12345 at [r20] (base+16, 4-byte aligned), advance r20 by 8
    ldi #-12345
    wmw [r20], #8   ; r20 = base + 24

    lda r20
    subi #8
    sta r21
    rmws [r21]      ; signed word -> -12345
    sta r10
    ldi #-12345
    sta r29
    lda r10
    sub r29
    jnz fail

    ; The unsigned read of that word must leave the top 32 bits zero; rmws
    ; would leave them all ones. Shifting the result right by 32 is the cheap
    ; discriminator, since 0xFFFF_CFC7 itself is too wide for ldi.
    lda r20
    subi #8
    sta r21
    rmw [r21]
    sta r10
    ldi #32
    sta r1
    lda r10
    shr r1
    jnz fail

    ; Write 64-bit double with pre-increment [r20, #8]! -> r20 becomes base+32, writes at base+32
    ldi #4321
    wmd [r20, #8]!  ; r20 = base + 32, mem[base+32] = 4321
    rmd [r20]       ; ACC = 4321
    sta r10
    ldi #4321
    sta r29
    lda r10
    sub r29
    jnz fail

    jmp test_lr_ops

    ; -------------------------------------------------------------------------
    ; 8. slr/llr: a link saved and restored through a register (Test 8)
    ; -------------------------------------------------------------------------
    ; A routine entered by jlw that calls again has to park its own link
    ; somewhere. slr/llr do it through a general register, with no memory
    ; traffic: the inner call is what overwrites LR, and llr puts the outer
    ; link back before the outer rtl uses it.
test_lr_ops:
    ldi #8
    sta r30

    ldi #5
    jlw lr_outer    ; LR = address after this call, ACC = 5
    sta r10         ; ACC = 5 + 1 + 10 = 16

    ldi #16
    sta r29
    lda r10
    sub r29
    jnz fail

    jmp test_floats

lr_outer:
    slr r14         ; save the incoming link before the call clobbers LR
    addi #1         ; ACC = 6
    jlw lr_inner    ; LR = address of the llr below
    llr r14         ; put the outer link back
    rtl

lr_inner:
    addi #10        ; ACC = 16
    rtl

    ; -------------------------------------------------------------------------
    ; 9. Floating point: conversions, arithmetic, comparisons, NaN (Test 9)
    ; -------------------------------------------------------------------------
    ; Every check here compares raw f64 bits with an integer `sub`, not with
    ; feq, so a NaN cannot make a comparison vacuous. The constants are at the
    ; end of the file; r14 is the ROM pointer that reads one.
test_floats:
    ldi #9
    sta r30

    ; r10 = 1.5, r11 = 2.25 -- the two operands most checks use
    ldi #f_1_5
    sta r14
    rmd [r14]
    sta r10
    ldi #f_2_25
    sta r14
    rmd [r14]
    sta r11

    ; fadd: 1.5 + 2.25 = 3.75
    lda r10
    fadd r11
    sta r12
    ldi #f_3_75
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fsub: 1.5 - 2.25 = -0.75
    lda r10
    fsub r11
    sta r12
    ldi #f_neg_0_75
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fmul: 1.5 * 2.25 = 3.375
    lda r10
    fmul r11
    sta r12
    ldi #f_3_375
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fdiv: 3.0 / 1.5 = 2.0
    ldi #f_3
    sta r14
    rmd [r14]
    fdiv r10
    sta r12
    ldi #f_2
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fdiv by zero: 1.5 / 0.0 = +inf, where divi would say 0
    zero
    sta r13
    lda r10
    fdiv r13
    sta r12
    ldi #f_inf
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; 0.0 / 0.0 = NaN, and it lands canonical
    zero
    fdiv r13        ; r13 is still 0.0
    sta r12
    ldi #f_nan
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; NaN + 1.5 stays the same canonical NaN
    ldi #f_nan
    sta r14
    rmd [r14]
    fadd r10
    sta r12
    ldi #f_nan
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; feq: false for 1.5 vs 2.25, true for a value against itself
    feq r10, r11
    jnz fail
    feq r10, r10
    subi #1
    jnz fail

    ; flt: true for 1.5 < 2.25, false the other way round
    flt r10, r11
    subi #1
    jnz fail
    flt r11, r10
    jnz fail

    ; fle: true for 2.25 <= 2.25
    fle r11, r11
    subi #1
    jnz fail

    ; a NaN is false against itself, even for feq
    ldi #f_nan
    sta r14
    rmd [r14]
    sta r13
    feq r13, r13
    jnz fail

    ; fcld: unsigned 7 -> 7.0
    ldi #7
    sta r13
    fcld r13
    sta r12
    ldi #f_7
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fclsd: signed -7 -> -7.0
    ldi #-7
    sta r13
    fclsd r13
    sta r12
    ldi #f_neg_7
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fcld reads the bits unsigned: all ones is 2^64, not -1
    ldi #-1
    sta r13
    fcld r13
    sta r12
    ldi #f_2p64
    sta r14
    rmd [r14]
    sta r29
    lda r12
    sub r29
    jnz fail

    ; fcdl truncates toward zero: 2.9 -> 2
    ldi #f_2_9
    sta r14
    rmd [r14]
    sta r13
    fcdl r13
    subi #2
    jnz fail

    ; fcdls truncates toward zero too: -2.9 -> -2
    ldi #f_neg_2_9
    sta r14
    rmd [r14]
    sta r13
    fcdls r13
    subi #-2
    jnz fail

    ; fcdl saturates rather than trapping: -1.5 -> 0
    ldi #f_neg_1_5
    sta r14
    rmd [r14]
    sta r13
    fcdl r13
    jnz fail

    ; fcdls keeps the sign and truncates: -1.5 -> -1
    ldi #f_neg_1_5
    sta r14
    rmd [r14]
    sta r13
    fcdls r13
    subi #-1
    jnz fail

    ; NaN converts to 0 rather than trapping
    ldi #f_nan
    sta r14
    rmd [r14]
    sta r13
    fcdl r13
    jnz fail

    ; +inf saturates to u64::MAX, so `not` leaves 0
    ldi #f_inf
    sta r14
    rmd [r14]
    sta r13
    fcdl r13
    not
    jnz fail

    jmp test_offset

    ; -------------------------------------------------------------------------
    ; 10. Offset addressing: pre=1, writeback=0 (Test 10)
    ; -------------------------------------------------------------------------
    ; This is the third code of the two flag bits, and the assembler has no
    ; spelling for it, so the words are emitted as data. Fields are
    ; {opcode, Rs1=20, pre=1, wb=0, imm=8}; the address is r20 + 8 and r20 must
    ; come through untouched, unlike both indexed forms.
test_offset:
    ldi #10
    sta r30

    ; rebuild the RAM base 0x0100_0000_0000_0000 in r20
    ldi #1
    sta r10
    ldi #56
    sta r1
    lda r10
    shl r1
    sta r20
    lda r20
    sta r21         ; r21 remembers the base, to prove r20 does not move

    ldi #777
    #d32 $le(0x3AA40008)    ; wmd [r20, #8] in offset mode

    lda r20
    sub r21         ; 0 only if the offset form left r20 alone
    jnz fail

    #d32 $le(0x36A40008)    ; rmd [r20, #8] in offset mode
    sta r10
    ldi #777
    sta r29
    lda r10
    sub r29
    jnz fail

    jmp test_icache

    ; -------------------------------------------------------------------------
    ; 11. Self-modifying code and instruction-cache invalidation (Test 11)
    ; -------------------------------------------------------------------------
    ; Two words -- `ldi #42` and `rtl` -- are written into RAM and called through
    ; jlr, which returns through the rtl. The immediate word is then rewritten to
    ; `ldi #43` and the call repeated. If the store failed to invalidate the
    ; cached decode, the second call re-runs the old word and ACC says 42.
test_icache:
    ldi #11
    sta r30

    ; rebuild the RAM base in r20, then use base + 0x100 as the code page
    ldi #1
    sta r10
    ldi #56
    sta r1
    lda r10
    shl r1
    sta r20
    lda r20
    addi #0x100
    sta r22

    ldi #ram_code_42
    sta r14
    rmd [r14]       ; ACC = the two words, packed little-endian
    wmd [r22]       ; mem[code] = ldi #42 ; rtl

    lda r22
    jlr r22
    sta r10         ; the rtl in RAM returned here, ACC = 42

    ldi #42
    sta r29
    lda r10
    sub r29
    jnz fail

    ldi #ram_code_43
    sta r14
    rmd [r14]
    wmd [r22]       ; rewrite the same page

    lda r22
    jlr r22
    sta r10         ; must be 43, not the cached 42

    ldi #43
    sta r29
    lda r10
    sub r29
    jnz fail

    jmp test_random

    ; -------------------------------------------------------------------------
    ; 12. The random source at region 0xFF (Test 12)
    ; -------------------------------------------------------------------------
    ; Offset 0 is the only address and every read draws fresh bytes, so two
    ; 64-bit reads must disagree. A repeat is a 2^-64 event, and treating it as
    ; a failure is what keeps this test deterministic enough to read a dump from.
test_random:
    ldi #12
    sta r30

    ldi #-1
    sta r24
    ldi #56
    sta r1
    lda r24
    shl r1          ; ACC = 0xFF00_0000_0000_0000, region 0xFF offset 0
    sta r24

    rmd [r24]
    sta r10
    rmd [r24]
    sta r11
    lda r10
    sub r11
    jez fail

    ; leave no entropy in the dump
    zero
    sta r10
    sta r11
    sta r24

    jmp pass

    ; -------------------------------------------------------------------------
    ; Termination States
    ; -------------------------------------------------------------------------
pass:
    ldi #0x7FFF
    sta r30
    hlt

fail:
    ; r30 contains the failing test number (1..12)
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

; ldi #42 ; rtl, and the same pair with 43 -- low word first, as wmd stores it
ram_code_42:  #d64 $le(0xF300_0000_0100_002A)
ram_code_43:  #d64 $le(0xF300_0000_0100_002B)
