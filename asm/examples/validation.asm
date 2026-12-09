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
;     r30 = 1..7    the run reached fail, and test <r30> is the one that failed
;     r30 = 0x7FFF  all seven passed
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
;     r12        test 2's result, compared at the end of that test
;     r13        the second result of a two-result op: the high half of a
;                product, or the remainder of a division
;     r1         shift counts, and the shift that builds the RAM base
;     r20, r21   RAM base pointer, and the address being read back
;     r31        untouched, except for test 6's frame, which restores it
;
; Tests, in the order they run:
;
;   1  immediate arithmetic, including a negative immediate: (100+25-30)*3/5-7
;      = 50, where `addi #-7` only lands on 50 if the 24-bit field sign-extends
;   2  lpc yields its own address -- two of them, 8 bytes apart, which checks
;      the word size at the same time -- then zero/not/and/or/xor on one value
;   3  the three shifts: shl, shr (logical) and shrs (arithmetic), the last two
;      on the same negative value so the difference between them shows, each
;      taking its count from a register rather than an immediate
;   4  mul/muls, div/divs, and division by zero: the second result -- high half
;      of the product, or the remainder -- in an explicit destination register
;      while the operand survives, checked after every operation; signed
;      division truncating toward zero; 0 in ACC and 0 in the destination when
;      the divisor is 0; then the one-register spelling, which still assembles
;      as Rs1 == Rs2 and so still overwrites its operand
;   5  each conditional jump taken on its own condition (jez, jgz, jlz, jnz),
;      then jmp
;   6  the call machinery: jlw/rtl as a leaf, then the same frame with an inner
;      call nested inside it, so wlr/rlr have to save and restore LR; then jtr
;      and jlr with a target computed at runtime. All of those check the link
;      and that ACC came through the jump untouched
;   7  memory: the RAM base built as 1 << 56, then stores and loads at 8, 16, 32
;      and 64 bits, the sign-extending loads (rmbs/rmhs/rmws) on negative
;      values, and the writeback flag moving r20 on both sides of the access
;
; What a passing run looks like:
;
;     r30 = 0x7FFF   Halted: true
;     ACC = 0x7FFF   left there by the marker store
;     r1  = 56       the shift count test 7 built the RAM base with
;     r10 = 4321     the last double to round-trip, and r29 = 4321 with it
;     r11 = 88       test 6's jlr argument
;     r12 = 15       test 2's xor result
;     r20 = 0x0100000000000020, r21 = 0x0100000000000010
;     r31 = 0x0100000010000000   one past the end of RAM, as Cpu::new left it
;     every other register 0
;
; The contract is r30 and Halted. The rest are consequences of what the last
; tests happened to leave, so they move if a test is edited; PC and LR move if
; instructions are inserted anywhere. LR is a stale link at the end -- test 6's
; jlr wrote it and nothing returns through it.
;
; Not covered, each needing its own image because a trap ends the run:
; MisalignedAccess, BusFault, IllegalInstruction and JumpLinkEmpty
; (misaligned.asm is the model for that shape), the -c instruction budget, and
; MMIO/stdout, which needs a device and not a dump. Nothing here checks the it
; counter either: no instruction can read it.
;
; Assemble and run:
;     customasm asm/examples/validation.asm
;     cargo run --release -- asm/examples/validation.bin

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
