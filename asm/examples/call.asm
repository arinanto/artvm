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
; None of the three writes anything but LR, so no register is reserved for
; passing arguments: the caller puts a value in whichever register it and the
; callee agree on, and the call cannot disturb it. v0 made the same point by
; carrying a value in ACC across a call and checking it came back; the v2
; version is both cheaper and stronger. Cheaper because a callee no longer has
; to save and restore a shared register -- it uses other registers and the
; value is untouched. Stronger because the same claim now holds for 31
; registers at once, not for one accumulator. Checks 2, 5 and 8 verify it for
; the register the caller chose.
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
; afterwards. Both halves are one instruction and neither touches a general
; register, so a nested callee can still read its argument from wherever the
; caller put it -- check 8 is that claim. The same instruction without the bang,
; `wlr [r31], #-8`, is not a push: it stores at the address the register still
; holds and only then moves the pointer one slot down, which leaves the value
; one slot above the pointer instead of at it. The bang is the whole difference
; between a push and a store with a side effect.
;
; SP convention here: r31 points at the top occupied slot and the stack grows
; down. Empty means r31 holds one past the end of RAM, which is where the VM
; leaves it -- an address no access can touch, and therefore a usable empty
; mark, because the push moves before it stores.
;
; There is no compare instruction, so every check is a subtraction: a difference
; of zero *is* equality. Where the register under test is itself a throwaway --
; an LR copy, an expected address -- the subtraction goes into it directly and
; the difference replaces it; where the value has to survive (r21, the frame
; address) the subtraction goes into a scratch instead.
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
;   2  rtl came back to that word and left the argument register alone
;   3  rtl spent the link: LR is 0 again
;   4  jlr put the address of the word after itself into LR
;   5  jlr jumped through the register, rtl returned, argument untouched
;   6  the pre-index push moved SP down exactly one slot
;   7  the same instruction stored the *live* link: the double is the return address
;   8  the push left the caller's argument register alone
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
; A frame is two instructions and no register traffic: `wlr [r31, #-8]!` on
; entry, `rlr [r31], #8` before the return. That is the whole reason the pre/post
; flag lives on the memory ops instead of a pair of dedicated push and pop
; opcodes.
;
; Assemble and run -- `artvm` has customasm built in, so no external tool and no
; ruleset path are needed:
;
;     artvm asm asm/examples/call.asm -o /tmp/call.artim
;     artvm run /tmp/call.artim
;
; Registers:
;
;     r0         StdoutDevice character register, 0x0200_0000_0000_0000
;     r2         jlr target, computed into a register
;     r5         argument register: survives group 1, then read after the push
;     r6         argument register for group 2
;     r7         expected link, group 1
;     r9         the current check's letter, printed on success and on failure
;     r10        check scratch for the SP comparisons
;     r11        scratch for the '!' on the failure path
;     r12        LR copy (checks 1 and 4), consumed by its own subtraction
;     r13        LR copy (check 3)
;     r15        expected link, group 2
;     r17        expected link, group 3
;     r20        the empty-stack mark: r31 as the VM left it
;     r21        outer's frame address, read by fn_inner too
;     r22        expected frame address, consumed by its own subtraction
;     r23, r24   LR copies loaded back from the frame (checks 7 and A)
;     r31        SP, by convention

#include "../artisa.ruleset.asm"

start:
    ; r0 = StdoutDevice character port (region 0x02, slot 0, offset 0)
    ldi r0, #2
    shli r0, #56

    ; --- the pseudo-SP: a general-purpose register, moved by convention ------
    ; r31 arrives one past the end of RAM. Nothing has to be adjusted first:
    ; the pre-index push below moves before it stores, so the VM's own value is
    ; already a usable empty-stack mark. r20 keeps a copy for the checks.
    mov r20, r31            ; r20 = the empty-stack mark

; ===========================================================================
; 1. jlw / rtl: a leaf call by label. No stack, no frame, argument in r5.
; ===========================================================================
    ldi r5, #0x1234         ; r5 = argument: it must survive the call and return
    ldi r7, #a_back         ; r7 = the link jlw must leave in LR
    jlw fn_leaf             ; LR = PC+4, jump to the label

a_back:                     ; rtl must land here: one word after the jlw

    ; (2) rtl returned to the word after the jlw, leaving r5 alone. The
    ; subtraction is the test: it is zero only if r5 still holds the argument.
    ldi r9, #0x32 ; '2'
    subi r5, #0x1234
    jnz r5, fail
    wmb r9, [r0]

    ; (3) rtl spent the link: LR is 0 again
    ldi r9, #0x33 ; '3'
    slr r13                 ; r13 = LR, without touching anything else
    jnz r13, fail
    wmb r9, [r0]

; ===========================================================================
; 2. jlr / rtl: the same call, with a target computed into a register
; ===========================================================================
    ldi r6, #0x4321         ; r6 = argument for this call
    ldi r15, #r_back        ; r15 = the link jlr must leave in LR
    ldi r2, #fn_reg         ; r2 = the target
    jlr r2                  ; LR = PC+4, jump to r2

r_back:                     ; rtl must land here

    ; (5) the return landed one word after the jlr, with r6 intact
    ldi r9, #0x35 ; '5'
    subi r6, #0x4321
    jnz r6, fail
    wmb r9, [r0]

; ===========================================================================
; 3. Nested calls: the link goes to memory, because the next jlw overwrites LR
; ===========================================================================
    ldi r5, #0x5678         ; the argument fn_outer reads after its push
    ldi r17, #n_back        ; r17 = the link fn_outer's jlw must leave in LR
    jlw fn_outer            ; outer's own link lives in LR from here

n_back:                     ; outer's rtl must land here

    ; (B) the frame is gone: SP is back on the empty mark. r31 has to survive
    ; the comparison, so the difference goes into r10 instead.
    ldi r9, #0x42 ; 'B'
    mov r10, r31
    sub r10, r20
    jnz r10, fail
    wmb r9, [r0]

; ---------------------------------------------------------------------------
; All checks passed
; ---------------------------------------------------------------------------
    ldi r9, #10             ; newline
    wmb r9, [r0]
    hlt

; ---------------------------------------------------------------------------
; Failure: r9 holds the letter of the check that failed
; ---------------------------------------------------------------------------
fail:
    ldi r11, #0x21 ; '!'
    wmb r11, [r0]
    wmb r9, [r0]
    hlt

; ===========================================================================
; Leaf callee for group 1: no frame, because it calls nothing -- and no
; save/restore either, because it uses r12 and leaves r5 to the caller.
; ===========================================================================
fn_leaf:
    ; (1) jlw wrote the word after itself into LR. r12 is a throwaway copy, so
    ; the comparison consumes it and no scratch register is needed.
    ldi r9, #0x31 ; '1'
    slr r12                 ; r12 = LR (slr leaves every other register alone)
    sub r12, r7
    jnz r12, fail
    wmb r9, [r0]

    rtl

; ===========================================================================
; Leaf callee for group 2: reached through a register instead of a label
; ===========================================================================
fn_reg:
    ; (4) jlr wrote the word after itself into LR, same as jlw did
    ldi r9, #0x34 ; '4'
    slr r12
    sub r12, r15
    jnz r12, fail
    wmb r9, [r0]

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
    wlr [r31, #-8]!         ; push: r31 -= 8, then *(r31) = LR
    mov r21, r31            ; r21 = outer's frame address, read by fn_inner too

    ; (6) the pre-index push moved SP down exactly one slot. r21 is needed by
    ; checks 7, 9 and A, so the expected address is built in r22 and consumed.
    ldi r9, #0x36 ; '6'
    mov r22, r20
    subi r22, #8            ; r22 = expected frame address, M - 8
    sub r22, r21            ; r22 = expected - actual
    jnz r22, fail
    wmb r9, [r0]

    ; (7) the double wlr stored is the live link, not something left over. rlr
    ; has no destination register: it always writes LR, so the value is copied
    ; out with slr and compared there.
    ldi r9, #0x37 ; '7'
    rlr [r21]               ; LR = *(r21); imm 0 leaves r21 where it was
    slr r23                 ; r23 = it (LR keeps the same value, still live)
    sub r23, r17
    jnz r23, fail
    wmb r9, [r0]

    ; (8) the push left the caller's argument register alone, which is what
    ; lets a nested callee take its argument from a register rather than the
    ; stack. r5 was set by main before the jlw.
    ldi r9, #0x38 ; '8'
    subi r5, #0x5678
    jnz r5, fail
    wmb r9, [r0]

    ; --- the nested call: this jlw is what makes the push necessary ---------
    ; Landing on o_back at all is the check on inner's link; the letter below
    ; then asks whether outer's own link survived the trip through LR.
    jlw fn_inner            ; LR = PC+4, overwriting outer's link in LR

o_back:                     ; inner's rtl must land here

    ; (A) inner returned, SP is still on outer's frame, and outer's own link
    ; came through the call unharmed -- reload it from the stack
    ldi r9, #0x41 ; 'A'
    mov r10, r31
    sub r10, r21
    jnz r10, fail
    rlr [r21]               ; LR = *(r21): outer's link, back from memory
    slr r24
    sub r24, r17
    jnz r24, fail
    wmb r9, [r0]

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
    ldi r9, #0x39 ; '9'
    mov r10, r31
    sub r10, r21            ; outer's frame address, set before the call
    jnz r10, fail
    wmb r9, [r0]

    rtl                     ; inner's own link, still in LR
