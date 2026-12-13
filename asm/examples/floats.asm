; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; What the f-bank does, in one screen of output: doubles are exact where an
; integer is, and not where it is not.
;
; Expected stdout:
;
;     1.5 + 2.25 = 3.7500
;     0.1 + 0.2  = 0.3000
;       equals 0.3? 0
;     2 / 3      = 0.6666
;     0 - 2.5    = -2.5000
;     7 as double= 7.0000
;     -0.0 bits  = 8000000000000000
;     0.1 bits   = 3fb999999999999a
;
; What each line is showing:
;
;   1  rmf, fmov, fadd. Constants enter the bank bit-transparently, and fadd is
;      two-address in fd, so the left operand is copied first. 3.75 is exact.
;   2  0.1 + 0.2 is not 0.3 in binary64 -- it is 0.30000000000000004 -- but
;      four decimal digits are not enough to see it.
;   3  feq is. The two doubles differ, so the compare answers 0. This is the
;      whole reason the bit view exists.
;   4  fdiv, and fcdl truncating: 2/3 is 0.666..., and print_fixed gets 0.6666
;      because 6666.66 truncates toward zero rather than rounding.
;   5  fsub reaches a negative value, and `flt` is how print_fixed notices:
;      there is no fneg, so it multiplies by -1.0.
;   6  fcld converts an integer in the r-bank into a double in the f-bank; the
;      source is left alone.
;   7  fmbrf brings a bit pattern in that no integer converts to: -0.0 is
;      0x8000_0000_0000_0000 and nothing else.
;   8  fmbfr takes 0.1 apart. The trailing ...9A is the rounding that line 2
;      hid: 0.1 is not representable, so the nearest double is stored.
;
; The point of lines 3, 7 and 8 together: arithmetic canonicalises and compares
; fold, but the bit moves are exact, so a program can see what it actually has.
;
; Routines and their contracts. None of them nests, so a single LR slot is
; enough and every call is a plain `jlw`/`rtl` pair:
;
;     print_str    r2 = NUL-terminated string; clobbers r1, r2
;     print_nl     prints one 0x0A; clobbers r1
;     print_fixed  f12 = value in (-10, 10), one integer digit and four
;                  truncating decimals; clobbers f12..f14, r1, r3..r8, r10
;     print_hex16  f13 = value, printed as 16 hex digits of its bits;
;                  clobbers r1, r3..r6
;
; Register use in the body:
;
;     r0         0x0200_0000_0000_0000, the StdoutDevice character register
;     r2         string cursor, then the constant pointer (r4) for the loads
;     f10..f11   the two operands most demos use
;     f12        the value handed to print_fixed
;     f13        the value handed to print_hex16, and 0.0 inside print_fixed
;     f14        -1.0, inside print_fixed only
;
; Assemble and run:
;     cargo run -- asm asm/examples/floats.asm --run

#include "../artisa.ruleset.asm"

start:
    ldi r0, #2
    shli r0, #56            ; r0 = 0x0200_0000_0000_0000, stdout slot 0

    ; --- 1.5 + 2.25 = 3.75 ---
    ldi r2, #s_add
    jlw print_str
    ldi r4, #c_1_5
    rmf f10, [r4]           ; the constant, bit for bit
    ldi r4, #c_2_25
    rmf f11, [r4]
    fmov f12, f10           ; fadd destroys its left operand: stage a copy
    fadd f12, f11
    jlw print_fixed
    jlw print_nl

    ; --- 0.1 + 0.2 = 0.3000 ---
    ldi r2, #s_famous
    jlw print_str
    ldi r4, #c_0_1
    rmf f10, [r4]
    ldi r4, #c_0_2
    rmf f11, [r4]
    fmov f12, f10
    fadd f12, f11           ; f12 = 0.30000000000000004
    fmov f10, f12           ; print_fixed consumes its argument; keep a copy
    jlw print_fixed
    jlw print_nl

    ; --- ... and that is not 0.3 ---
    ldi r2, #s_equal
    jlw print_str
    ldi r4, #c_0_3
    rmf f13, [r4]
    feq r1, f10, f13        ; 0, and the four-digit print above could not tell
    addi r1, #48
    wmb r1, [r0]
    jlw print_nl

    ; --- 2 / 3 = 0.6666 ---
    ldi r2, #s_div
    jlw print_str
    ldi r4, #c_2
    rmf f12, [r4]
    ldi r4, #c_3
    rmf f13, [r4]
    fdiv f12, f13
    jlw print_fixed
    jlw print_nl

    ; --- 0 - 2.5 = -2.5 ---
    ldi r2, #s_neg
    jlw print_str
    ldi r4, #c_zero
    rmf f12, [r4]
    ldi r4, #c_2_5
    rmf f11, [r4]
    fsub f12, f11
    jlw print_fixed
    jlw print_nl

    ; --- an integer becomes a double ---
    ldi r2, #s_conv
    jlw print_str
    ldi r3, #7
    fcld f12, r3            ; r3 is read and left alone
    jlw print_fixed
    jlw print_nl

    ; --- -0.0 exists only as bits ---
    ldi r2, #s_negzero
    jlw print_str
    ldi r3, #0x8000
    shli r3, #48            ; 0x8000_0000_0000_0000
    fmbrf f13, r3           ; no integer converts to -0.0; move the pattern in
    jlw print_hex16
    jlw print_nl

    ; --- what 0.1 really is ---
    ldi r2, #s_bits01
    jlw print_str
    ldi r4, #c_0_1
    rmf f13, [r4]
    jlw print_hex16
    jlw print_nl

    hlt

; ----------------------------------------------------------------------------
; Routines
; ----------------------------------------------------------------------------

; Emit the string at r2. The NUL terminator is not printed.
print_str:
    rmb r1, [r2], #1        ; post-increment: read, then step
    jez r1, print_str_done
    wmb r1, [r0]
    jmp print_str
print_str_done:
    rtl

; One newline. The device prints the low byte of whatever is stored at offset 0.
print_nl:
    ldi r1, #10
    wmb r1, [r0]
    rtl

; Print f12 as [-]d.dddd. Four digits from fcdl, so the last one truncates
; rather than rounds, and the integer part is a single digit on purpose -- this
; is a demo, not printf.
print_fixed:
    ldi r4, #c_zero
    rmf f13, [r4]
    flt r1, f12, f13        ; 1 if f12 < 0.0; -0.0 compares equal, so no sign
    jez r1, print_fixed_pos
    ldi r1, #45             ; '-'
    wmb r1, [r0]
    ldi r4, #c_neg_one
    rmf f14, [r4]
    fmul f12, f14           ; no fneg, so multiply by -1.0
print_fixed_pos:
    ldi r4, #c_scale
    rmf f13, [r4]
    fmul f12, f13           ; f12 *= 10000.0
    fcdl r3, f12            ; 3.75 -> 37500; 0.66666... -> 6666
    ldi r5, #10000
    div r3, r5, r4          ; r3 = integer digit, r4 = fraction
    addi r3, #48
    wmb r3, [r0]
    ldi r1, #46             ; '.'
    wmb r1, [r0]
    ldi r7, #1000           ; 1000, 100, 10, 1 -- zero-padded four digits
    ldi r8, #4
print_fixed_frac:
    ldi r10, #10
    div r4, r7, r6          ; r4 = digit, r6 = what is left
    addi r4, #48
    wmb r4, [r0]
    mov r4, r6
    div r7, r10, r6         ; r7 /= 10, remainder discarded
    subi r8, #1
    jnz r8, print_fixed_frac
    rtl

; Print f13's 64 bits as 16 lowercase hex digits.
print_hex16:
    fmbfr r3, f13
    ldi r4, #hexdigits
    ldi r5, #16
    ldi r6, #60
print_hex16_loop:
    mov r1, r3
    shr r1, r6              ; 60 every time: the top nibble
    andi r1, #0xF
    add r1, r4              ; index the table
    rmb r1, [r1]
    wmb r1, [r0]
    shli r3, #4             ; and the next nibble takes its place
    subi r5, #1
    jnz r5, print_hex16_loop
    rtl

; ----------------------------------------------------------------------------
; Data. Labels double as addresses, so `ldi rd, #label` is how a pointer is
; made. #align 64 keeps every #d64 8-aligned for rmf.
; ----------------------------------------------------------------------------
s_add:
    #d "1.5 + 2.25 = "
    #d8 0
s_famous:
    #d "0.1 + 0.2  = "
    #d8 0
s_equal:
    #d "  equals 0.3? "
    #d8 0
s_div:
    #d "2 / 3      = "
    #d8 0
s_neg:
    #d "0 - 2.5    = "
    #d8 0
s_conv:
    #d "7 as double= "
    #d8 0
s_negzero:
    #d "-0.0 bits  = "
    #d8 0
s_bits01:
    #d "0.1 bits   = "
    #d8 0
hexdigits:
    #d "0123456789abcdef"
    #d8 0

#align 64
c_0_1:     #d64 $le(0x3FB9_9999_9999_999A)   ;  0.1
c_0_2:     #d64 $le(0x3FC9_9999_9999_999A)   ;  0.2
c_0_3:     #d64 $le(0x3FD3_3333_3333_3333)   ;  0.3
c_1_5:     #d64 $le(0x3FF8_0000_0000_0000)   ;  1.5
c_2:       #d64 $le(0x4000_0000_0000_0000)   ;  2.0
c_2_25:    #d64 $le(0x4002_0000_0000_0000)   ;  2.25
c_2_5:     #d64 $le(0x4004_0000_0000_0000)   ;  2.5
c_3:       #d64 $le(0x4008_0000_0000_0000)   ;  3.0
c_scale:   #d64 $le(0x40C3_8800_0000_0000)   ; 10000.0
c_zero:    #d64 $le(0x0000_0000_0000_0000)   ; +0.0
c_neg_one: #d64 $le(0xBFF0_0000_0000_0000)   ; -1.0
