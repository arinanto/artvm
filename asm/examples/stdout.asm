; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Smallest useful StdoutDevice program: print a NUL-terminated string from ROM.
;
; The device lives in MMIO region 0x02, slot 0, offset 0, so its character
; register is the 64-bit address
;
;     0x02_00_0000_0000_0000
;     ^region ^slot  ^offset
;
; That constant cannot be a single ldi (24-bit immediate), so it is built at
; runtime: 2 << 56 puts a 2 in bits 63..56. Only byte 0 of the device is
; writable; every other address in the slot traps BusFault, and reads trap too.
;
; Expected stdout: one line, because the loop prints every byte up to the NUL
; terminator and then halts. The 0x0A in the data is what ends the line:
;     Hello from StdoutDevice!
;
; Assemble and run:
;     customasm asm/examples/stdout.asm
;     cargo run --release -- asm/examples/stdout.bin

#include "../artisa.ruleset.asm"

start:
    ; r1 = shift amount 56, r0 = pointer to the device's character register
    ldi #56
    sta r1
    ldi #2          ; ACC = 2
    shl r1          ; ACC = 2 << 56 = 0x0200_0000_0000_0000
    sta r0

    ; r2 = cursor into the message, r3 = constant 1 for the cursor bump
    ldi #msg
    sta r2
    ldi #1
    sta r3

loop:
    rmb [r2]        ; ACC = message[cursor]
    jez done        ; the 0 terminator ends the string
    wmb [r0]        ; emit ACC's low byte at device offset 0
    lda r2          ; cursor += 1
    add r3
    sta r2
    jmp loop

done:
    hlt

; Data after hlt is never fetched; rmb addresses it byte-wise, so it needs no
; alignment. The trailing 0 is the terminator the jez above tests for.
msg:
    #d "Hello from StdoutDevice!"
    #d8 10, 0
