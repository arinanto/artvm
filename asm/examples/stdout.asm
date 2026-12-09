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
; That constant cannot be a single LDI (24-bit immediate), so it is built at
; runtime: 2 << 56 puts a 2 in bits 63..56. Only byte 0 of the device is
; writable; every other address in the slot traps BusFault, and reads trap too.
;
; Expected stdout (on one line, since the run loop ends at HLT):
;     Hello from StdoutDevice!
;
; Assemble and run:
;     customasm asm/examples/stdout.asm
;     cargo run --release -- asm/examples/stdout.bin

#include "../artisa.ruleset.asm"

start:
    ; r1 = shift amount 56, r0 = pointer to the device's character register
    LDI #56
    STA r1
    LDI #2          ; ACC = 2
    SHL r1          ; ACC = 2 << 56 = 0x0200_0000_0000_0000
    STA r0

    ; r2 = cursor into the message, r3 = constant 1 for the cursor bump
    LDI #msg
    STA r2
    LDI #1
    STA r3

loop:
    RMB r2          ; ACC = message[cursor]
    JEZ done        ; the 0 terminator ends the string
    WMB r0          ; emit ACC's low byte at device offset 0
    LDA r2          ; cursor += 1
    ADD r3
    STA r2
    JMP loop

done:
    HLT

; Data after HLT is never fetched; RMB addresses it byte-wise, so it needs no
; alignment. The trailing 0 is the terminator the JEZ above tests for.
msg:
    #d "Hello from StdoutDevice!"
    #d8 10, 0
