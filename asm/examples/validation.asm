; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
; ArtISA VM Validation Suite

#include "../artisa.ruleset.asm"

main:
    ; -------------------------------------------------------------------------
    ; 1. I-Type Arithmetic & Negative Immediate Sign Extension (Test 1)
    ; -------------------------------------------------------------------------
    LDI #1
    STA r30

    LDI #100
    ADDI #25        ; ACC = 125
    SUBI #30        ; ACC = 95
    MULI #3         ; ACC = 285
    DIVI #5         ; ACC = 57
    ADDI #-7        ; ACC = 50 (tests negative i24 sign extension)
    STA r10

    LDI #50
    STA r29
    LDA r10
    SUB r29
    JEZ test_pc_and_logic
    JMP fail

    ; -------------------------------------------------------------------------
    ; 2. LPC Self-Address, ZERO, NOT, AND, OR, XOR (Test 2)
    ; -------------------------------------------------------------------------
test_pc_and_logic:
    LDI #2
    STA r30

    LPC             ; ACC = address of this instruction
    STA r10
    LPC             ; ACC = address of this instruction (r10 + 8)
    STA r11
    LDA r11
    SUB r10         ; ACC should be 8
    STA r12

    LDI #8
    STA r29
    LDA r12
    SUB r29
    JNZ fail

    ZERO            ; ACC = 0
    JNZ fail
    NOT             ; ACC = -1 (all 1s)
    STA r10
    LDI #0x0F0F
    AND r10         ; ACC = 0x0F0F
    STA r11
    LDI #0x00FF
    OR r11          ; ACC = 0x0FFF
    STA r11
    LDI #0x0FF0
    XOR r11         ; ACC = 0x000F
    STA r12

    LDI #15
    STA r29
    LDA r12
    SUB r29
    JEZ test_shifts
    JMP fail

    ; -------------------------------------------------------------------------
    ; 3. Shifts: SHL, SHR (logical), SHRS (arithmetic) (Test 3)
    ; -------------------------------------------------------------------------
test_shifts:
    LDI #3
    STA r30

    LDI #1
    STA r10
    LDI #4
    STA r1          ; shift count = 4
    LDA r10
    SHL r1          ; ACC = 16
    STA r11

    LDI #16
    STA r29
    LDA r11
    SUB r29
    JNZ fail

    LDI #-16        ; negative value to distinguish SHR vs SHRS
    STA r10
    LDI #2
    STA r1          ; shift count = 2
    LDA r10
    SHRS r1         ; arithmetic shift right -> -4
    STA r11

    LDI #-4
    STA r29
    LDA r11
    SUB r29
    JNZ fail

    LDA r10         ; ACC = -16 (0xFFFF_FFFF_FFFF_FFF0)
    LDI #60
    STA r1          ; logical shift right by 60 -> 0x0F (15)
    SHR r1
    STA r11

    LDI #15
    STA r29
    LDA r11
    SUB r29
    JEZ test_mul_div
    JMP fail

    ; -------------------------------------------------------------------------
    ; 4. MUL, MULS, DIV, DIVS & Divide-by-Zero Behavior (Test 4)
    ; -------------------------------------------------------------------------
test_mul_div:
    LDI #4
    STA r30

    ; Signed multiply with negative operands: (-6) * (-7) = 42, high word = 0
    LDI #-7
    STA r11
    LDI #-6
    MULS r11        ; ACC = 42, r11 = 0
    STA r10

    LDI #42
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    LDA r11         ; check high 64 bits == 0
    JNZ fail

    ; Signed division with negative dividend: (-25) / 4 -> q = -6, rem = -1
    LDI #4
    STA r11
    LDI #-25
    DIVS r11        ; ACC = -6, r11 = -1
    STA r10

    LDI #-6
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    LDI #-1
    STA r29
    LDA r11
    SUB r29
    JNZ fail

    ; Unsigned division: 100 / 6 -> q = 16, rem = 4
    LDI #6
    STA r11
    LDI #100
    DIV r11         ; ACC = 16, r11 = 4
    STA r10

    LDI #16
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    LDI #4
    STA r29
    LDA r11
    SUB r29
    JNZ fail

    ; Divide by zero: yields 0 in ACC and 0 in Rs1
    ZERO
    STA r11
    LDI #999
    DIVS r11        ; ACC = 0, r11 = 0
    JNZ fail
    LDA r11
    JNZ fail

    JMP test_jumps

    ; -------------------------------------------------------------------------
    ; 5. Conditional & Unconditional Relative Jumps (Test 5)
    ; -------------------------------------------------------------------------
test_jumps:
    LDI #5
    STA r30

    ZERO
    JEZ j_gtz
    JMP fail

j_gtz:
    LDI #1
    JGZ j_jlz
    JMP fail

j_jlz:
    LDI #-1
    JLZ j_jnz
    JMP fail

j_jnz:
    LDI #7
    JNZ j_jmp
    JMP fail

j_jmp:
    JMP test_call_and_indirect

    ; -------------------------------------------------------------------------
    ; 6. JLW/RTL, Nested LR Stack Save/Restore, JTR & JLR (Test 6)
    ; -------------------------------------------------------------------------
test_call_and_indirect:
    LDI #6
    STA r30

    LDI #10         ; pass argument in ACC
    JLW outer_fn    ; LR = return address, ACC preserved
    STA r10

    LDI #25         ; outer adds 5, calls inner which adds 10 -> 10 + 5 + 10 = 25
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    ; Test JTR (indirect jump without link, preserves ACC)
    LPC             ; address of LPC
    ADDI #24        ; jump ahead to jtr_target (3 words * 4 = 12 bytes past STA r10)
    STA r10
    LDI #77
    JTR r10         ; ACC stays 77
    JMP fail

jtr_target:
    STA r11
    LDI #77
    STA r29
    LDA r11
    SUB r29
    JNZ fail

    ; Test JLR (indirect jump with link, preserves ACC)
    LPC
    ADDI #24        ; points to jlr_target
    STA r10
    LDI #88
    JLR r10         ; LR = address of next instruction (JMP fail), ACC stays 88
    JMP fail

jlr_target:
    STA r11
    LDI #88
    STA r29
    LDA r11
    SUB r29
    JNZ fail

    JMP test_memory

outer_fn:
    WLR [r31, #-8]! ; push outer return LR onto stack
    ADDI #5         ; ACC = arg + 5
    JLW inner_fn    ; calls inner (overwrites LR)
    RLR [r31], #8   ; pop outer return LR
    RTL

inner_fn:
    ADDI #10        ; ACC = (arg + 5) + 10
    RTL

    ; -------------------------------------------------------------------------
    ; 7. RAM Load/Store Widths, Sign Extension & Writeback (Test 7)
    ; -------------------------------------------------------------------------
test_memory:
    LDI #7
    STA r30

    ; Build region 0x01 (RAM) base address 0x0100_0000_0000_0000 in r20
    LDI #1
    STA r10
    LDI #56
    STA r1
    LDA r10
    SHL r1
    STA r20         ; r20 = RAM base (8-byte aligned)

    ; Write byte 0xFE (-2) at [r20], advance r20 by 8 bytes via post-increment
    LDI #-2
    WMB [r20], #8   ; mem[base+0] = 0xFE, r20 = base + 8

    ; Read back from base+0 using temporary register r21
    LDA r20
    SUBI #8
    STA r21
    RMB [r21]       ; unsigned -> 0xFE (254)
    STA r10
    LDI #254
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    LDA r20
    SUBI #8
    STA r21
    RMBS [r21]      ; signed -> -2
    STA r10
    LDI #-2
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    ; Write halfword -300 at [r20] (base+8, 2-byte aligned), advance r20 by 8
    LDI #-300
    WMH [r20], #8   ; mem[base+8] = 0xFED4, r20 = base + 16

    LDA r20
    SUBI #8
    STA r21
    RMHS [r21]      ; signed halfword -> -300
    STA r10
    LDI #-300
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    ; Write word -12345 at [r20] (base+16, 4-byte aligned), advance r20 by 8
    LDI #-12345
    WMW [r20], #8   ; r20 = base + 24

    LDA r20
    SUBI #8
    STA r21
    RMWS [r21]      ; signed word -> -12345
    STA r10
    LDI #-12345
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    ; Write 64-bit double with pre-increment [r20, #8]! -> r20 becomes base+32, writes at base+32
    LDI #4321
    WMD [r20, #8]!  ; r20 = base + 32, mem[base+32] = 4321
    RMD [r20]       ; ACC = 4321
    STA r10
    LDI #4321
    STA r29
    LDA r10
    SUB r29
    JNZ fail

    JMP pass

    ; -------------------------------------------------------------------------
    ; Termination States
    ; -------------------------------------------------------------------------
pass:
    LDI #0x7FFF
    STA r30
    HLT

fail:
    ; r30 contains the failing test number (1..7)
    HLT
