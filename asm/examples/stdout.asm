; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Smallest useful StdoutDevice program: print a NUL-terminated string from ROM.
;
; v2, so every instruction names its destination: there is no accumulator to
; stage values through, and the lda/add/sta trio that used to bump the cursor is
; a single `addi`.
;
; The device lives in MMIO region 0x02, slot 0, offset 0, so its character
; register is the 64-bit address
;
;     0x02_00_0000_0000_0000
;     ^region ^slot  ^offset
;
; That constant cannot be a single ldi -- the immediate is 19 bits, -262,144 ..
; 262,143 -- so it is built at runtime: `ldi r0, #2` then `shli r0, #56`, which
; puts a 2 in bits 63..56. The constant shift immediate is why the shift-count
; register the v0 version carried is gone.
;
; Offset 0 is the whole port. A write there prints the low byte of the value, so
; `wmb` emits one character and nothing adds line breaks on its own. The device
; answers 8 bytes: any other offset below 8 traps BusFault, a read traps
; BusFault, and an offset at or past 8 traps OutOfBoundAccess in Memory before
; the device is called.
;
; Expected stdout: one line, because the loop prints every byte up to the NUL
; terminator and then halts. The 0x0A in the data is what ends the line:
;     Hello from StdoutDevice!
;
; The cursor advance is folded into the load. `rmb r1, [r2], #1` is post-index:
; it reads at r2 and moves r2 afterwards, so the walk is one instruction per
; byte instead of the v0 `lda r2; add r3; sta r2` trio. Three things are worth
; seeing in that one line:
;
;   * Post, not pre. `[r2, #1]!` would adjust first and read at r2 + 1, which
;     loses the 'H'. The comma's position is the whole difference.
;   * The move happens on every load, the terminating one included, so r2 ends
;     one past the NUL rather than on it. That is free here because the next
;     thing is `hlt`; a program that wanted the pointer *at* the terminator --
;     to measure the string by subtracting addresses, say -- would have to keep
;     the separate `addi`.
;   * No alignment risk. A byte access has an alignment mask of 0, so a
;     post-increment byte walk cannot trap MisalignedAccess at any address. The
;     same spelling with `rmd` and a stride of 1 would trap on the second read.
;
; Assemble and run -- `artvm` has customasm built in, so no external tool and no
; ruleset path are needed:
;     cargo run -- asm/examples/stdout.asm --run
;
; Registers (r0..r31 are all ordinary; r31 holds its conventional stack value
; and is untouched here):
;
;     r0         0x0200_0000_0000_0000, the character register
;     r1         the byte just read, and what `wmb` emits
;     r2         cursor into the message; ends one past the NUL terminator

#include "../artisa.ruleset.asm"

start:
    ldi r0, #2
    shli r0, #56        ; r0 = 2 << 56 = 0x0200_0000_0000_0000

    ldi r2, #msg        ; r2 = cursor into the message

loop:
    rmb r1, [r2], #1    ; r1 = message[cursor], zero-extended; then cursor += 1
    jez r1, done        ; the 0 terminator ends the string
    wmb r1, [r0]        ; emit r1's low byte at device offset 0
    jmp loop

done:
    hlt

; Data after hlt is never fetched; rmb addresses it byte-wise, so it needs no
; alignment. The trailing 0 is the terminator the jez above tests for.
msg:
    #d "Hello from StdoutDevice!"
    #d8 10, 0
