; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Stack and link control flow: CAL, RET, JLP, LLR, JLR.
;
; Every check prints one character as it passes. The first failure prints '!'
; followed by the letter of the check that failed, then halts. So
;
;     expected  123456789ABCDE
;     got 12!4   checks 1 and 2 passed, check 3 failed
;     got ""     the program never reached a print: it trapped (see the error)
;
; Letters, in the order they are printed:
;   1  CAL pushed exactly one 8-byte slot: SP in the callee == SP at the call - 8
;   2  CAL left ACC alone
;   3  the pushed slot is a readable, 8-aligned double (RMD at SP does not trap)
;   4  RET landed on the word right after the CAL
;   5  RET left ACC alone
;   6  the pushed double is the address of the word after the CAL
;   7  RET popped the slot: SP is back where the call site left it
;   8  nested: the outer frame sits one slot below main's
;   9  nested: the inner frame sits one slot below that
;   A  nested: back from inner, SP is on the outer frame and its link is intact
;   B  nested: both RETs unwound SP to main's call site
;   C  JLP left ACC alone
;   D  LR is the address of the word right after the JLP
;   E  JLR returned here and left ACC alone
;
; Nothing is checked against a number baked into the source: addresses come from
; LPC and stack levels from LSP, so inserting instructions or relocating the
; image does not invalidate the expectations. The one exception is the LPC/SUBI
; pair in `a_back`, which measures the distance from an LPC to the word before
; it -- keep STA r11 and LPC adjacent there.
;
; Not covered, and not coverable here: the two return traps. A trap ends the run,
; so this program cannot catch one -- `RET` with an empty stack
; (ReturnToEmptyStack) and `JLR` with no pending link (JumpLinkEmpty) need a
; separate image each, or a harness inside cpu.rs. The balanced case above is
; the only thing this file can prove, and `SP` back at the top of RAM at HLT is
; how it proves it.
;
; Assemble and run:
;     customasm asm/examples/call.asm
;     cargo run --release -- asm/examples/call.bin

#include "../artisa.inc"

start:
    ; r0 = StdoutDevice character port (region 0x02, slot 0, offset 0)
    LDI #56
    STA r1
    LDI #2
    SHL r1
    STA r0

; ---------------------------------------------------------------------------
; One frame: CAL -> fn_a -> RET
; ---------------------------------------------------------------------------
    LSP
    STA r10                 ; r10 = SP at the call site
    LDI #0x1234
    STA r5                  ; r5 = sentinel: ACC must survive CAL and RET
    LDI #fn_a
    STA r1
    LDA r5
    CAL r1                  ; push PC+4, jump to fn_a, leave ACC alone

a_back:                     ; RET must land here, i.e. exactly one word after CAL
    STA r11                 ; r11 = ACC on arrival, before anything clobbers it
    LPC
    SUBI #4                 ; ACC = address of a_back = the link CAL must push
    STA r15

    ; (4) the return landed on the word after the CAL
    LDI #0x34 ; '4'
    STA r9
    LDA r9
    WMB r0

    ; (5) RET left ACC alone
    LDI #0x35 ; '5'
    STA r9
    LDA r11
    SUB r5
    JNZ fail
    LDA r9
    WMB r0

    ; (6) the double CAL pushed is the address of the word after the CAL
    LDI #0x36 ; '6'
    STA r9
    LDA r14                 ; r14 = *(SP), read back inside the callee
    SUB r15
    JNZ fail
    LDA r9
    WMB r0

    ; (7) RET popped the slot, so SP is back where the call site left it
    LDI #0x37 ; '7'
    STA r9
    LSP
    SUB r10
    JNZ fail
    LDA r9
    WMB r0

; ---------------------------------------------------------------------------
; Two frames: CAL -> fn_outer -> CAL -> fn_inner -> RET -> RET
; ---------------------------------------------------------------------------
    LSP
    STA r20                 ; r20 = SP at main's call site
    LDI #fn_outer
    STA r3
    CAL r3

n_back:
    ; (B) both frames are gone: SP unwound to main's call site
    LDI #0x42 ; 'B'
    STA r9
    LSP
    SUB r20
    JNZ fail
    LDA r9
    WMB r0

; ---------------------------------------------------------------------------
; LR: JLP -> fn_l -> JLR
; ---------------------------------------------------------------------------
    LDI #0x4321
    STA r6                  ; r6 = sentinel: ACC must survive JLP and JLR
    LDI #fn_l
    STA r2
    LPC                     ; ACC = address of this LPC
    ADDI #20                ; -> address of l_back: LPC + 5 instructions * 4
    STA r7                  ; r7 = the link JLP must write into LR
    LDA r6
    JLP r2                  ; LR = PC+4, jump to fn_l, leave ACC alone

l_back:
    STA r13                 ; r13 = ACC on arrival

    ; (E) JLR came back to the word after the JLP, and left ACC alone
    LDI #0x45 ; 'E'
    STA r9
    LDA r13
    SUB r6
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
; Callee for the single-frame test
; ===========================================================================
fn_a:
    STA r8                  ; r8 = ACC at entry, for check 2
    LDA r10
    SUBI #8
    STA r12                 ; r12 = expected SP inside the callee (frame base)

    ; (1) CAL grew the stack by exactly one 8-byte slot
    LDI #0x31 ; '1'
    STA r9
    LSP
    SUB r12
    JNZ fail
    LDA r9
    WMB r0

    ; (2) CAL did not touch ACC
    LDI #0x32 ; '2'
    STA r9
    LDA r8
    SUB r5
    JNZ fail
    LDA r9
    WMB r0

    ; (3) the slot is a readable double at an 8-aligned address
    LDI #0x33 ; '3'
    STA r9
    RMD r12                 ; ACC = *(SP); traps here if SP-8 is bad
    STA r14                 ; hand the link back to the caller for check 6
    LDA r9
    WMB r0

    LDA r8                  ; put the sentinel back: check 5 reads ACC on arrival,
                            ; so nothing may touch ACC between here and the RET
    RET

; ===========================================================================
; Outer callee for the nested test. It calls fn_inner and must survive that
; call with its own frame and its own link intact.
; ===========================================================================
fn_outer:
    LSP
    STA r21                 ; r21 = outer's frame address

    ; (8) outer's frame sits one slot below main's
    LDI #0x38 ; '8'
    STA r9
    LDA r20
    SUBI #8
    STA r22
    LDA r21
    SUB r22
    JNZ fail
    LDA r9
    WMB r0

    RMD r21                 ; ACC = outer's own incoming link
    STA r23                 ; r23 = it must still be there after inner returns

    LDI #fn_inner
    STA r4
    CAL r4

o_back:                     ; fn_inner's RET must land here
    ; (A) the inner frame is gone again and outer's link was left alone
    LDI #0x41 ; 'A'
    STA r9
    LSP
    SUB r21
    JNZ fail
    RMD r21
    SUB r23
    JNZ fail
    LDA r9
    WMB r0

    RET

; ===========================================================================
; Inner callee: it runs two frames deep, so a push that ignored the outer
; frame (or a RET that popped to the wrong level) shows up as check 9 failing.
; ===========================================================================
fn_inner:
    LSP
    STA r25                 ; r25 = inner's frame address

    ; (9) inner's frame sits one slot below outer's
    LDI #0x39 ; '9'
    STA r9
    LDA r21
    SUBI #8
    STA r24
    LDA r25
    SUB r24
    JNZ fail
    LDA r9
    WMB r0

    RET

; ===========================================================================
; Callee for the LR test
; ===========================================================================
fn_l:
    STA r8                  ; r8 = ACC at entry, for check C

    ; (C) JLP did not touch ACC
    LDI #0x43 ; 'C'
    STA r9
    LDA r8
    SUB r6
    JNZ fail
    LDA r9
    WMB r0

    ; (D) LR holds the address of the word after the JLP
    LDI #0x44 ; 'D'
    STA r9
    LLR
    SUB r7
    JNZ fail
    LDA r9
    WMB r0

    LDA r6                  ; restore the sentinel, so JLR's non-clobber is visible
    JLR                     ; jump to LR, leave ACC alone
