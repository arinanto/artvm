; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Link jumps, and a stack built out of a general-purpose register:
; JLW, JLR, RTL, WLR, RLR.
;
; The ISA has no SP register and no push or pop *instruction*. What it has is LR
; -- one slot -- and r31, a plain register that Cpu::new seeds with one past the
; end of RAM; the pre/post flag on the memory ops turns that register into a
; push and a pop, one instruction each. This file treats r31 as the stack
; pointer by convention and shows the three ways in and out of a routine:
;
;   JLW label   LR = PC + 4, jump to a label          (relative, immediate)
;   JLR rN      LR = PC + 4, jump to the address in a register
;   RTL         jump to LR and clear it; LR == 0 traps JumpLinkEmpty
;
; None of the three reads or writes ACC, so ACC carries an argument into a call
; and a result back out. The old JTA/JRA link could not: it wrote the return
; address into ACC, which is exactly the value an argument would have used.
;
; Nesting is where one slot runs out. JLR and JLW overwrite LR unconditionally,
; so a routine that calls anything has to move its own incoming link somewhere
; first. WLR stores LR to memory and RLR loads it back, and the pre/post flag
; decides which side of the access the address register moves on:
;
;   WLR [r31, #-8]!     r31 -= 8,   then *(r31) = LR      pre:  a push
;   RLR [r31], #8       LR = *(r31) then r31 += 8          post: a pop
;
; The `!` is the writeback marker borrowed from ARM64, and it is what selects
; the flag: with it the register moves first and the access uses the new
; address, without it the access uses the old address and the register moves
; afterwards. Both halves are one instruction and neither touches ACC, so a
; nested callee can still take its argument in the accumulator -- check 8 is
; that claim. `WLR r31 #-8`, with no brackets and no bang, is not a push: it
; stores at the address the register still holds and leaves the pointer one
; slot below the value it just wrote. The bracket forms are the ones that move.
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
;   1  JLW put the address of the word after itself into LR
;   2  RTL came back to that word and left ACC alone
;   3  RTL spent the link: LR is 0 again
;   4  JLR put the address of the word after itself into LR
;   5  JLR jumped through the register, and RTL returned, ACC untouched
;   6  the pre-index push moved SP down exactly one slot
;   7  the same instruction stored the *live* link: the double is the return address
;   8  the push left ACC alone, so a nested callee can still take its argument there
;   9  a leaf callee owes the stack nothing: the inner call left SP alone
;   A  back from inner, SP is on the outer frame and its link survived the call
;   B  RLR popped the frame, so the outer return left SP on the empty mark
;
; Nothing is checked against a number baked into the source: expected links come
; from labels and stack levels from comparing against r20, the empty mark, so
; inserting instructions or relocating the image does not invalidate the
; expectations. One register is shared across frames on purpose: fn_inner reads
; outer's frame address out of r21, and check 9 would be measuring the wrong
; thing if fn_outer had not set it first.
;
; Not covered, and not coverable here: the two traps this file walks past. A
; trap ends the run, so an RTL with LR == 0 (JumpLinkEmpty) and a pop past the
; empty mark (OutOfBoundAccess) each need their own image. Note what an
; unbalanced pop does *not* do: an RLR one slot too deep reads a slot nothing
; has written, which in a fresh run is 0, and the RTL after it traps
; JumpLinkEmpty -- the same fault as an empty link, one instruction later.
;
; A frame is two instructions and no ACC traffic: `WLR [r31, #-8]!` on entry,
; `RLR [r31], #8` before the return. That is the whole reason the pre/post flag
; lives on the memory ops instead of a pair of dedicated push and pop opcodes.
;
; Assemble and run:
;     customasm asm/examples/call.asm
;     cargo run --release -- asm/examples/call.bin

#include "../artisa.ruleset.asm"

start:
    ; r0 = StdoutDevice character port (region 0x02, slot 0, offset 0)
    LDI #56
    STA r1
    LDI #2
    SHL r1
    STA r0

    ; --- the pseudo-SP: a general-purpose register, moved by hand -----------
    ; r31 arrives one past the end of RAM. Nothing has to be adjusted first:
    ; the pre-index push below moves before it stores, so the VM's own value is
    ; already a usable empty-stack mark. r20 keeps a copy for the checks.
    LDA r31
    STA r20                 ; r20 = the empty-stack mark

; ===========================================================================
; 1. JLW / RTL: a leaf call by label. No stack, no frame, ACC carried through.
; ===========================================================================
    LDI #0x1234
    STA r5                  ; r5 = sentinel: ACC must survive the call and return
    LDI #a_back
    STA r7                  ; r7 = the link JLW must leave in LR
    LDA r5
    JLW fn_leaf             ; LR = PC+4, jump to the label; ACC untouched

a_back:                     ; RTL must land here: one word after the JLW
    STA r11                 ; r11 = ACC on arrival

    ; (2) RTL returned to the word after the JLW, leaving ACC alone
    LDI #0x32 ; '2'
    STA r9
    LDA r11
    SUB r5
    JNZ fail
    LDA r9
    WMB r0

    ; (3) RTL spent the link: LR is 0 again
    LDI #0x33 ; '3'
    STA r9
    SLR r13                 ; r13 = LR, without going near ACC
    LDA r13
    JNZ fail
    LDA r9
    WMB r0

; ===========================================================================
; 2. JLR / RTL: the same call, with a target computed into a register
; ===========================================================================
    LDI #0x4321
    STA r6                  ; r6 = sentinel
    LDI #r_back
    STA r15                 ; r15 = the link JLR must leave in LR
    LDI #fn_reg
    STA r2                  ; r2 = the target
    LDA r6
    JLR r2                  ; LR = PC+4, jump to r2; ACC untouched

r_back:                     ; RTL must land here
    STA r14                 ; r14 = ACC on arrival

    ; (5) the return landed one word after the JLR, with ACC intact
    LDI #0x35 ; '5'
    STA r9
    LDA r14
    SUB r6
    JNZ fail
    LDA r9
    WMB r0

; ===========================================================================
; 3. Nested calls: the link goes to memory, because the next JLW overwrites LR
; ===========================================================================
    LDI #n_back
    STA r17                 ; r17 = the link fn_outer's JLW must leave in LR
    JLW fn_outer            ; outer's own link lives in LR from here

n_back:                     ; outer's RTL must land here
    ; (B) the frame is gone: SP is back on the empty mark
    LDI #0x42 ; 'B'
    STA r9
    LDA r31
    SUB r20
    JNZ fail
    LDA r9
    WMB r0

; ---------------------------------------------------------------------------
; All checks passed
; ---------------------------------------------------------------------------
    LDI #10                 ; newline
    WMB r0
    HLT

; ---------------------------------------------------------------------------
; Failure: r9 holds the letter of the check that failed
; ---------------------------------------------------------------------------
fail:
    LDI #0x21 ; '!'
    WMB r0
    LDA r9
    WMB r0
    HLT

; ===========================================================================
; Leaf callee for group 1: no frame, because it calls nothing
; ===========================================================================
fn_leaf:
    STA r8                  ; r8 = ACC at entry, restored before the return

    ; (1) JLW wrote the word after itself into LR
    LDI #0x31 ; '1'
    STA r9
    SLR r12                 ; r12 = LR (SLR leaves ACC alone)
    LDA r12
    SUB r7
    JNZ fail
    LDA r9
    WMB r0

    LDA r8                  ; put the sentinel back: check 2 reads ACC on arrival,
    RTL                     ; so nothing may touch ACC between here and the return

; ===========================================================================
; Leaf callee for group 2: reached through a register instead of a label
; ===========================================================================
fn_reg:
    STA r16                 ; r16 = ACC at entry

    ; (4) JLR wrote the word after itself into LR, same as JLW did
    LDI #0x34 ; '4'
    STA r9
    SLR r12
    LDA r12
    SUB r15
    JNZ fail
    LDA r9
    WMB r0

    LDA r16                 ; restore ACC for check 5
    RTL

; ===========================================================================
; Outer callee: it calls fn_inner, so its own link has to leave LR first.
;
; Frame layout, growing down from main's empty mark M:
;
;   M - 8   outer's frame slot: the link pushed by the pre-index WLR
;   M - 16  unused
;
; SP (r31) points at M - 8 for the whole of fn_outer, which is what makes the
; single `RLR [r31], #8` in the epilogue both the load and the unwind.
; ===========================================================================
fn_outer:
    STA r8                  ; r8 = ACC on entry: the push must not disturb it
    WLR [r31, #-8]!         ; push: r31 -= 8, then *(r31) = LR
    LDA r31
    STA r21                 ; r21 = outer's frame address, read by fn_inner too

    ; (6) the pre-index push moved SP down exactly one slot
    LDI #0x36 ; '6'
    STA r9
    LDA r20
    SUBI #8
    STA r22                 ; r22 = expected frame address
    LDA r21
    SUB r22
    JNZ fail
    LDA r9
    WMB r0

    ; (7) the double WLR stored is the live link, not something left over
    LDI #0x37 ; '7'
    STA r9
    RLR r21                 ; LR = *(r21); imm 0 leaves r21 alone
    SLR r23                 ; r23 = it (LR keeps the same value, still live)
    LDA r23
    SUB r17
    JNZ fail
    LDA r9
    WMB r0

    ; (8) the push left ACC alone: a nested callee can still take its argument
    ; in the accumulator, which the three-word reserve could not
    LDI #0x38 ; '8'
    STA r9
    LDA r8
    SUB r17
    JNZ fail
    LDA r9
    WMB r0

    ; --- the nested call: this JLW is what makes the push necessary ---------
    ; Landing on o_back at all is the check on inner's link; the letter below
    ; then asks whether outer's own link survived the trip through LR.
    JLW fn_inner            ; LR = PC+4, overwriting outer's link in LR

o_back:                     ; inner's RTL must land here
    ; (A) inner returned, SP is still on outer's frame, and outer's own link
    ; came through the call unharmed -- reload it from the stack
    LDI #0x41 ; 'A'
    STA r9
    LDA r31
    SUB r21
    JNZ fail
    RLR r21                 ; LR = *(r21): outer's link, back from memory
    SLR r24
    LDA r24
    SUB r17
    JNZ fail
    LDA r9
    WMB r0

    ; --- epilogue: pop and unwind in one instruction, then return ----------
    ; RLR reads at r31 = r21 and then adds 8, so SP lands on main's mark while
    ; LR gets the link RTL is about to jump through.
    RLR [r31], #8
    RTL

; ===========================================================================
; Inner callee: reached two frames deep, and it calls nothing, so it needs no
; frame of its own -- its link can stay in LR for the whole of its body.
; ===========================================================================
fn_inner:
    ; (9) a leaf costs the stack nothing: SP is untouched by the call
    LDI #0x39 ; '9'
    STA r9
    LDA r31
    SUB r21                 ; outer's frame address, set before the call
    JNZ fail
    LDA r9
    WMB r0

    RTL                     ; inner's own link, still in LR
