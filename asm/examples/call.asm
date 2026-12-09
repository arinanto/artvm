; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Link jumps, and a stack built out of a general-purpose register:
; jlw, jlr, rtl, wlr, rlr.
;
; The ISA has no SP register and no push or pop *instruction*. What it has is LR
; -- one slot -- and r31, a plain register that Cpu::new seeds with one past the
; end of RAM; the pre/post flag on the memory ops turns that register into a
; push and a pop, one instruction each. This file treats r31 as the stack
; pointer by convention and shows the three ways in and out of a routine:
;
;   jlw label   LR = PC + 4, jump to a label          (relative, immediate)
;   jlr rN      LR = PC + 4, jump to the address in a register
;   rtl         jump to LR and clear it; LR == 0 traps JumpLinkEmpty
;
; None of the three reads or writes ACC, so ACC carries an argument into a call
; and a result back out. The old JTA/JRA link could not: it wrote the return
; address into ACC, which is exactly the value an argument would have used.
;
; Nesting is where one slot runs out. jlr and jlw overwrite LR unconditionally,
; so a routine that calls anything has to move its own incoming link somewhere
; first. wlr stores LR to memory and rlr loads it back, and the pre/post flag
; decides which side of the access the address register moves on:
;
;   wlr [r31, #-8]!     r31 -= 8,   then *(r31) = LR      pre:  a push
;   rlr [r31], #8       LR = *(r31) then r31 += 8          post: a pop
;
; The `!` is the writeback marker borrowed from ARM64, and it is what selects
; the flag: with it the register moves first and the access uses the new
; address, without it the access uses the old address and the register moves
; afterwards. Both halves are one instruction and neither touches ACC, so a
; nested callee can still take its argument in the accumulator -- check 8 is
; that claim. The same instruction without the bang, `wlr [r31], #-8`, is not a
; push: it stores at the address the register still holds and only then moves
; the pointer one slot down, which leaves the value one slot above the pointer
; instead of at it. The bang is the whole difference between a push and a store
; with a side effect.
;
; SP convention here: r31 points at the top occupied slot and the stack grows
; down. Empty means r31 holds one past the end of RAM, which is where the VM
; leaves it -- an address no access can touch, and therefore a usable empty
; mark, because the push moves before it stores.
;
; Every check prints one character as it passes. The first failure prints '!'
; followed by the letter of the check that failed, then halts. So
;
;     expected  123456789AB
;     got 12!3   checks 1 and 2 passed, check 3 failed
;     got ""     the program never reached a print: it trapped (see the error)
;
; Letters, in the order they are printed:
;   1  jlw put the address of the word after itself into LR
;   2  rtl came back to that word and left ACC alone
;   3  rtl spent the link: LR is 0 again
;   4  jlr put the address of the word after itself into LR
;   5  jlr jumped through the register, and rtl returned, ACC untouched
;   6  the pre-index push moved SP down exactly one slot
;   7  the same instruction stored the *live* link: the double is the return address
;   8  the push left ACC alone, so a nested callee can still take its argument there
;   9  a leaf callee owes the stack nothing: the inner call left SP alone
;   A  back from inner, SP is on the outer frame and its link survived the call
;   B  rlr popped the frame, so the outer return left SP on the empty mark
;
; Nothing is checked against a number baked into the source: expected links come
; from labels and stack levels from comparing against r20, the empty mark, so
; inserting instructions or relocating the image does not invalidate the
; expectations. One register is shared across frames on purpose: fn_inner reads
; outer's frame address out of r21, and check 9 would be measuring the wrong
; thing if fn_outer had not set it first.
;
; Not covered, and not coverable here: the two traps this file walks past. A
; trap ends the run, so an rtl with LR == 0 (JumpLinkEmpty) and a pop past the
; empty mark (OutOfBoundAccess) each need their own image. Note what an
; unbalanced pop does *not* do: an rlr one slot too deep reads a slot nothing
; has written, which in a fresh run is 0, and the rtl after it traps
; JumpLinkEmpty -- the same fault as an empty link, one instruction later.
;
; A frame is two instructions and no ACC traffic: `wlr [r31, #-8]!` on entry,
; `rlr [r31], #8` before the return. That is the whole reason the pre/post flag
; lives on the memory ops instead of a pair of dedicated push and pop opcodes.
;
; Assemble and run:
;     customasm asm/examples/call.asm
;     cargo run --release -- asm/examples/call.bin

#include "../artisa.ruleset.asm"

start:
    ; r0 = StdoutDevice character port (region 0x02, slot 0, offset 0)
    ldi #56
    sta r1
    ldi #2
    shl r1
    sta r0

    ; --- the pseudo-SP: a general-purpose register, moved by hand -----------
    ; r31 arrives one past the end of RAM. Nothing has to be adjusted first:
    ; the pre-index push below moves before it stores, so the VM's own value is
    ; already a usable empty-stack mark. r20 keeps a copy for the checks.
    lda r31
    sta r20                 ; r20 = the empty-stack mark

; ===========================================================================
; 1. jlw / rtl: a leaf call by label. No stack, no frame, ACC carried through.
; ===========================================================================
    ldi #0x1234
    sta r5                  ; r5 = sentinel: ACC must survive the call and return
    ldi #a_back
    sta r7                  ; r7 = the link jlw must leave in LR
    lda r5
    jlw fn_leaf             ; LR = PC+4, jump to the label; ACC untouched

a_back:                     ; rtl must land here: one word after the jlw
    sta r11                 ; r11 = ACC on arrival

    ; (2) rtl returned to the word after the jlw, leaving ACC alone
    ldi #0x32 ; '2'
    sta r9
    lda r11
    sub r5
    jnz fail
    lda r9
    wmb [r0]

    ; (3) rtl spent the link: LR is 0 again
    ldi #0x33 ; '3'
    sta r9
    slr r13                 ; r13 = LR, without going near ACC
    lda r13
    jnz fail
    lda r9
    wmb [r0]

; ===========================================================================
; 2. jlr / rtl: the same call, with a target computed into a register
; ===========================================================================
    ldi #0x4321
    sta r6                  ; r6 = sentinel
    ldi #r_back
    sta r15                 ; r15 = the link jlr must leave in LR
    ldi #fn_reg
    sta r2                  ; r2 = the target
    lda r6
    jlr r2                  ; LR = PC+4, jump to r2; ACC untouched

r_back:                     ; rtl must land here
    sta r14                 ; r14 = ACC on arrival

    ; (5) the return landed one word after the jlr, with ACC intact
    ldi #0x35 ; '5'
    sta r9
    lda r14
    sub r6
    jnz fail
    lda r9
    wmb [r0]

; ===========================================================================
; 3. Nested calls: the link goes to memory, because the next jlw overwrites LR
; ===========================================================================
    ldi #n_back
    sta r17                 ; r17 = the link fn_outer's jlw must leave in LR
    jlw fn_outer            ; outer's own link lives in LR from here

n_back:                     ; outer's rtl must land here
    ; (B) the frame is gone: SP is back on the empty mark
    ldi #0x42 ; 'B'
    sta r9
    lda r31
    sub r20
    jnz fail
    lda r9
    wmb [r0]

; ---------------------------------------------------------------------------
; All checks passed
; ---------------------------------------------------------------------------
    ldi #10                 ; newline
    wmb [r0]
    hlt

; ---------------------------------------------------------------------------
; Failure: r9 holds the letter of the check that failed
; ---------------------------------------------------------------------------
fail:
    ldi #0x21 ; '!'
    wmb [r0]
    lda r9
    wmb [r0]
    hlt

; ===========================================================================
; Leaf callee for group 1: no frame, because it calls nothing
; ===========================================================================
fn_leaf:
    sta r8                  ; r8 = ACC at entry, restored before the return

    ; (1) jlw wrote the word after itself into LR
    ldi #0x31 ; '1'
    sta r9
    slr r12                 ; r12 = LR (slr leaves ACC alone)
    lda r12
    sub r7
    jnz fail
    lda r9
    wmb [r0]

    lda r8                  ; put the sentinel back: check 2 reads ACC on arrival,
    rtl                     ; so nothing may touch ACC between here and the return

; ===========================================================================
; Leaf callee for group 2: reached through a register instead of a label
; ===========================================================================
fn_reg:
    sta r16                 ; r16 = ACC at entry

    ; (4) jlr wrote the word after itself into LR, same as jlw did
    ldi #0x34 ; '4'
    sta r9
    slr r12
    lda r12
    sub r15
    jnz fail
    lda r9
    wmb [r0]

    lda r16                 ; restore ACC for check 5
    rtl

; ===========================================================================
; Outer callee: it calls fn_inner, so its own link has to leave LR first.
;
; Frame layout, growing down from main's empty mark M:
;
;   M - 8   outer's frame slot: the link pushed by the pre-index wlr
;   M - 16  unused
;
; SP (r31) points at M - 8 for the whole of fn_outer, which is what makes the
; single `rlr [r31], #8` in the epilogue both the load and the unwind.
; ===========================================================================
fn_outer:
    sta r8                  ; r8 = ACC on entry: the push must not disturb it
    wlr [r31, #-8]!         ; push: r31 -= 8, then *(r31) = LR
    lda r31
    sta r21                 ; r21 = outer's frame address, read by fn_inner too

    ; (6) the pre-index push moved SP down exactly one slot
    ldi #0x36 ; '6'
    sta r9
    lda r20
    subi #8
    sta r22                 ; r22 = expected frame address
    lda r21
    sub r22
    jnz fail
    lda r9
    wmb [r0]

    ; (7) the double wlr stored is the live link, not something left over
    ldi #0x37 ; '7'
    sta r9
    rlr [r21]               ; LR = *(r21); imm 0 leaves r21 alone
    slr r23                 ; r23 = it (LR keeps the same value, still live)
    lda r23
    sub r17
    jnz fail
    lda r9
    wmb [r0]

    ; (8) the push left ACC alone: a nested callee can still take its argument
    ; in the accumulator, which the three-word reserve could not
    ldi #0x38 ; '8'
    sta r9
    lda r8
    sub r17
    jnz fail
    lda r9
    wmb [r0]

    ; --- the nested call: this jlw is what makes the push necessary ---------
    ; Landing on o_back at all is the check on inner's link; the letter below
    ; then asks whether outer's own link survived the trip through LR.
    jlw fn_inner            ; LR = PC+4, overwriting outer's link in LR

o_back:                     ; inner's rtl must land here
    ; (A) inner returned, SP is still on outer's frame, and outer's own link
    ; came through the call unharmed -- reload it from the stack
    ldi #0x41 ; 'A'
    sta r9
    lda r31
    sub r21
    jnz fail
    rlr [r21]               ; LR = *(r21): outer's link, back from memory
    slr r24
    lda r24
    sub r17
    jnz fail
    lda r9
    wmb [r0]

    ; --- epilogue: pop and unwind in one instruction, then return ----------
    ; rlr reads at r31 = r21 and then adds 8, so SP lands on main's mark while
    ; LR gets the link rtl is about to jump through.
    rlr [r31], #8
    rtl

; ===========================================================================
; Inner callee: reached two frames deep, and it calls nothing, so it needs no
; frame of its own -- its link can stay in LR for the whole of its body.
; ===========================================================================
fn_inner:
    ; (9) a leaf costs the stack nothing: SP is untouched by the call
    ldi #0x39 ; '9'
    sta r9
    lda r31
    sub r21                 ; outer's frame address, set before the call
    jnz fail
    lda r9
    wmb [r0]

    rtl                     ; inner's own link, still in LR
