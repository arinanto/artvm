#include "../artisa.inc"
;
; A Collatz run plus checks for the instruction classes Collatz misses:
; absolute jump (JTA), division with remainder (DIV), bitwise ops, and
; signed arithmetic (DIVS, SHRS).
;
; Assemble with:  customasm asm/examples/collatz.asm
; Run with:       cargo run -- asm/examples/collatz.bin
;
; Expected register dump after HLT (registers print as u64, so negative
; results show up as their two's complement decimal):
;
;   r0  = 1                     Collatz(27) reached 1
;   r1  = 111                   ... after 111 steps
;   r2  = 9232                  ... with 9232 as the peak value
;   r3  = 1                     constant: parity mask and shift amount
;   r5  = 30583                 0x7777, the JTA sentinel (not 0xBAD = 2989)
;   r10 = 21                    gcd(1071, 462)
;   r11 = 0                     final remainder
;   r12 = 21                    saved b from the last loop iteration
;   r20 = 4660                  XOR swap gave r20 the old r21 value (0x1234)
;   r21 = 3735928559            ... and r21 the old r20 value (0xDEADBEEF)
;   r22 = 48879                 scratch, 0xBEEF
;   r23 = 16                    scratch, shift amount
;   r24 = 3                     scratch, divisor
;   r25 = 2305843009213693951   0x1FFF_FFFF_FFFF_FFFF, logical shift of -8 by 3
;   r26 = 18446744073709551615  -1, arithmetic shift of -8 by 3
;   r30 = 18446744073709551613  -3, DIVS(-7, 2)
;   r31 = 18446744073709551615  -1, remainder of DIVS(-7, 2)

; --- JTA takes a byte address; relative jumps take word offsets ---
; The block between the jump and the label must never execute: it would
; overwrite the sentinel 0x7777 with 0xBAD.
    LDI #0x7777
    STA r5
    LDI #after_jta              ; ACC = absolute byte address
    JTA
    LDI #0x0BAD                 ; unreachable
    STA r5
after_jta:

; --- Collatz(27): loop until n == 1, counting steps and tracking the peak ---
; r0 = n, r1 = steps, r2 = peak, r3 = 1
    LDI #27
    STA r0
    ZERO
    STA r1
    LDA r0
    STA r2
    LDI #1
    STA r3

collatz:
    LDA r0
    SUBI #1                     ; ACC = n - 1
    JEZ collatz_done            ; n == 1 -> done

    LDA r0
    AND r3                      ; ACC = n & 1
    JEZ collatz_even

    ; odd: n = 3n + 1
    LDA r0
    MULI #3
    ADDI #1
    STA r0
    JMP collatz_tally

collatz_even:
    LDA r0
    SHR r3                      ; n >>= 1
    STA r0

collatz_tally:
    LDA r1
    ADDI #1
    STA r1                      ; steps += 1

    LDA r0
    SUB r2                      ; ACC = n - peak
    JGZ collatz_new_peak
    JMP collatz

collatz_new_peak:
    LDA r0
    STA r2
    JMP collatz

collatz_done:

; --- Euclid's gcd(1071, 462): DIV clobbers its operand with the remainder ---
; r10 = a, r11 = b, r12 = the copy of b that DIV is about to overwrite
    LDI #1071
    STA r10
    LDI #462
    STA r11

gcd:
    LDA r11
    JEZ gcd_done                ; b == 0 -> gcd is in r10
    STA r12                     ; save b before DIV destroys it
    LDA r10
    DIV r11                     ; ACC = a/b (discarded), r11 = a % b
    LDA r12
    STA r10                     ; a = previous b
    JMP gcd

gcd_done:

; --- Build 0xDEADBEEF from 16-bit halves, then XOR-swap it with 0x1234 ---
; Imm24 tops out at 0x7F_FFFF, so anything wider has to be assembled:
; (0xDEAD << 16) | 0xBEEF
    LDI #0xDEAD
    STA r22
    LDI #16
    STA r23
    LDA r22
    SHL r23
    STA r20
    LDI #0xBEEF
    STA r22
    LDA r20
    OR r22
    STA r20                     ; r20 = 0xDEAD_BEEF

    LDI #0x1234
    STA r21                     ; r21 = 0x1234

    ; XOR swap: no temporary register needed, but ACC has to be reloaded
    ; between the steps because it only holds one value at a time.
    LDA r20
    XOR r21
    STA r20                     ; r20 = A ^ B
    XOR r21                     ; ACC = (A ^ B) ^ B = A
    STA r21
    LDA r20
    XOR r21                     ; ACC = (A ^ B) ^ A = B
    STA r20

; --- Signed semantics: only the instructions are signed, the registers are not ---
; DIVS(-7, 2) truncates towards zero: quotient -3, remainder -1
    LDI #2
    STA r24
    LDI #-7
    DIVS r24
    STA r30                     ; r30 = -3
    LDA r24
    STA r31                     ; r31 = -1

; SHR zero-fills, SHRS replicates the sign bit
    LDI #3
    STA r24
    LDI #-8
    SHR r24
    STA r25
    LDI #-8
    SHRS r24
    STA r26

    HLT
