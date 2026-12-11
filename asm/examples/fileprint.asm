; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Print a file to stdout, one byte at a time, and stop at the first byte that is
; not basic ASCII (0x00 ..= 0x7F). Two devices cooperate:
;
;     slot 0, offset 0        StdoutDevice's character register
;     slot 1, offset n        FileMapDevice data window, file byte n
;     slot 1, offset n+0x1    FileMapDevice mode register   == control + 1
;     slot 1, offset n+0x8    FileMapDevice length register == control + 8
;
; where n is the slot base 0x0201_0000_0000_0000 and control is
; 0x0201_1000_0000_0000. The data window is byte-only: the device refuses any
; read wider than a byte with BusFault, which is why the walk below is `rmb` and
; could not be a `rmd` over four bytes at a time.
;
; Neither base fits a 19-bit ldi, so both are built in a register with a shift:
; `ldi r3, #0x2011` then `shli r3, #44`. This is what replaced v0's `#d64` table,
; and the table was never about the addresses -- it was there because v0 had no
; shift immediate, so building a 64-bit constant meant a shift-count register
; and an lda/shl/sta trio per base. Two instructions each is now cheaper than
; memory, and it also removes 16 bytes of table, the `#align 64` that had to
; keep it legal, and the register that pointed at it.
;
; Reporting protocol. There is no accumulator to return a value in, so this file
; fixes its own convention -- plausibly the one an ABI would adopt: r0 is the
; status, 0 for a normal end of file and 1 for a refused byte, and r1 holds the
; offending byte (0x00..0xFF) on that path only. The state dump after the halt
; therefore answers "which byte" without a second run. r8 has already moved past
; that byte, so r8 - data_base is the offset *after* it.
;
; Nothing distinguishes "the file ended" from "the file was empty": both are
; status 0 with nothing printed, which is the same thing a filter like `cat`
; does. An unopenable device traps instead of halting, so it is not reported
; through r0 -- and without `-f`, slot 1 does not exist at all, so it is the
; mode write that traps OutOfBoundAccess in `Memory`, before the device sees it.
;
; Two idioms carry the loop, and both are v2 rather than v0:
;
;   * `jez`/`jnz` test a register against zero, so the remaining-byte count is
;     the loop condition. Decrement, `jnz` back to the top: no flags, no
;     compare instruction, and no end address to keep and subtract from.
;   * `rmbs` (read byte, sign-extended) *is* the ASCII test. A byte of 0x80 or
;     above sign-extends to a negative i64, so one `jlz` after the load answers
;     "is this basic ASCII?" -- where v0 had to copy the byte out of ACC and
;     `subi #128` before it could branch. The same register is both the test and
;     the value, because `wmb` prints the low 8 bits and the load leaves those
;     untouched.
;
; Registers:
;
;     r0         status: 0 normal end, 1 refused byte
;     r1         the offending byte, on the refused path only
;     r3         slot 1 control base, 0x0201_1000_0000_0000 (setup only)
;     r5         StdoutDevice character register, 0x0200_0000_0000_0000
;     r6         the byte under inspection, sign-extended by `rmbs`
;     r7         bytes left to read; reaches 0 on the last byte of the file
;     r8         cursor, advanced by the post-indexed load itself
;     r9         scratch: the mode value at setup, then the byte mask
;
; Assemble and run, with the file attached as slot 1. `-f ...:rw` opens it
; read/write and does not truncate it, so its current contents are what gets
; printed; a bare path would attach it read-only instead.
;
;     printf 'Hello, ASCII!\n' > hello.txt
;     artvm asm asm/examples/fileprint.asm -o /tmp/fileprint.artim
;     artvm run /tmp/fileprint.artim -f hello.txt:rw
;
;     printf 'abc\xffdef' > hello.txt     ; stops after "abc": r0 = 1, r1 = 0xFF

#include "../artisa.ruleset.asm"

start:
    ; r3 = slot 1 control base, 0x0201_1000_0000_0000
    ldi r3, #0x2011
    shli r3, #44

    ; r5 = StdoutDevice character register, 0x0200_0000_0000_0000
    ldi r5, #2
    shli r5, #56

    ; Open slot 1 for reading: mode register (control + 1) <- 1. Offset
    ; addressing leaves r3 alone, so it is still the base for the length read
    ; below -- v0 needed a scratch copy of the base for exactly that reason.
    ldi r9, #1
    wmb r9, [r3, #1]

    ; r7 = file length, read as a double -- the only width that register answers
    ; to. From here it doubles as the remaining-byte count.
    rmd r7, [r3, #8]

    ; r8 = cursor, at the first byte of the data window
    ldi r8, #0x201
    shli r8, #48

    jez r7, done        ; empty file: nothing to read, and nothing to test

loop:
    rmbs r6, [r8], #1   ; r6 = *cursor, sign-extended; then cursor += 1
    subi r7, #1         ; one byte consumed
    jlz r6, bad         ; negative -> 0x80..0xFF -> not basic ASCII
    wmb r6, [r5]        ; emit the low byte at the StdoutDevice
    jnz r7, loop        ; bytes left -> go again

; Falling through here means the count reached zero on the byte just printed.
done:
    ldi r0, #0          ; status: reached the end of the file
    hlt

bad:
    ldi r9, #0xFF
    and r6, r9          ; drop the sign extension: r6 = 0x00..0xFF
    mov r1, r6          ; r1 = the offending byte
    ldi r0, #1          ; status: abnormal stop
    hlt
