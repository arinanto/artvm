; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
; ArtISA VM Validation Suite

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
    lpc             ; ACC = address of this instruction (r10 + 8)
    sta r11
    lda r11
    sub r10         ; ACC should be 8
    sta r12

    ldi #8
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

    ; Signed multiply with negative operands: (-6) * (-7) = 42, high word = 0
    ldi #-7
    sta r11
    ldi #-6
    muls r11        ; ACC = 42, r11 = 0
    sta r10

    ldi #42
    sta r29
    lda r10
    sub r29
    jnz fail

    lda r11         ; check high 64 bits == 0
    jnz fail

    ; Signed division with negative dividend: (-25) / 4 -> q = -6, rem = -1
    ldi #4
    sta r11
    ldi #-25
    divs r11        ; ACC = -6, r11 = -1
    sta r10

    ldi #-6
    sta r29
    lda r10
    sub r29
    jnz fail

    ldi #-1
    sta r29
    lda r11
    sub r29
    jnz fail

    ; Unsigned division: 100 / 6 -> q = 16, rem = 4
    ldi #6
    sta r11
    ldi #100
    div r11         ; ACC = 16, r11 = 4
    sta r10

    ldi #16
    sta r29
    lda r10
    sub r29
    jnz fail

    ldi #4
    sta r29
    lda r11
    sub r29
    jnz fail

    ; Divide by zero: yields 0 in ACC and 0 in Rs1
    zero
    sta r11
    ldi #999
    divs r11        ; ACC = 0, r11 = 0
    jnz fail
    lda r11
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
    addi #24        ; jump ahead to jtr_target (3 words * 4 = 12 bytes past sta r10)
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
    addi #24        ; points to jlr_target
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

    jmp pass

    ; -------------------------------------------------------------------------
    ; Termination States
    ; -------------------------------------------------------------------------
pass:
    ldi #0x7FFF
    sta r30
    hlt

fail:
    ; r30 contains the failing test number (1..7)
    hlt
