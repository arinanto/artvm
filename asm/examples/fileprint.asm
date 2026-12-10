; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; Print a file to stdout, one byte at a time, and stop at the first byte that is
; not basic ASCII (0x00 ..= 0x7F). Two devices cooperate:
;
;     slot 0, offset 0        StdoutDevice's character register
;     slot 1, offset n        FileMapDevice data window, file byte n
;     slot 1, offset 0x...01  FileMapDevice mode register
;     slot 1, offset 0x...08  FileMapDevice length register (8 bytes, LE)
;
; The slot is bits 55..48 and the region is bits 63..56, so the two bases are
; 0x0200_0000_0000_0000 for stdout and 0x0201_0000_0000_0000 + 0x1000_0000_0000
; for slot 1's control region. Neither fits in a 24-bit `ldi`, so both come out
; of a `#d64` table in ROM: one `rmd` each, no shift arithmetic in the program
; body. `#align 64` is load-bearing -- `#align` counts bits, and an unaligned
; `#d64` makes the `rmd` that reads it trap MisalignedAccess.
;
; Reporting protocol. A normal end of file is ACC = 0. The first non-ASCII byte
; is an abnormal stop: ACC = 1 and r0 holds the offending byte, so the state
; dump after the halt answers "which byte" without a second run. The cursor r8
; has already moved past that byte, so r8 - data_base is the offset *after* it.
;
; Nothing distinguishes "the file ended" from "the file was empty": both are
; ACC = 0 with nothing printed, which is the same thing a filter like `cat`
; does. An unopenable device traps instead of halting, so it is not reported
; through ACC -- and without `-f`, slot 1 does not exist at all, so it is the
; mode write that traps OutOfBoundAccess in `Memory`, before the device sees it.
;
; Registers:
;
;     r0         offending byte, on the abnormal stop only
;     r1         shift count used to build the stdout address
;     r2         slot 1 data base, kept for the end-address computation
;     r3         slot 1 control base
;     r4         scratch pointer for the control and stdout registers
;     r5         StdoutDevice character register
;     r6         the byte under inspection
;     r7         end address = data base + file length
;     r8         cursor, advanced by the memory op itself
;     r14        cursor into the `addrs` table
;
; Assemble and run, with the file attached as slot 1. `-f ...:rw` opens it
; read/write and does not truncate it, so its current contents are what gets
; printed; a bare path would attach it read-only instead.
;
;     printf 'Hello, ASCII!\n' > test_file.env
;     artvm asm asm/examples/fileprint.asm -o asm/examples/fileprint.artim
;     artvm run asm/examples/fileprint.artim -f test_file.env:rw
;
;     printf 'abc\xffdef' > test_file.env     ; stops after "abc", ACC = 1, r0 = 0xFF

#include "../artisa.ruleset.asm"

start:
    ; r2 = slot 1 data window base, r3 = slot 1 control base
    ldi #addrs
    sta r14
    rmd [r14], #8       ; ACC = 0x0201_0000_0000_0000
    sta r2
    rmd [r14]           ; ACC = 0x0201_1000_0000_0000
    sta r3

    ; r5 = StdoutDevice character register, 2 << 56
    ldi #56
    sta r1
    ldi #2
    shl r1
    sta r5

    ; Open slot 1 for reading: mode register <- 1. The authorization register
    ; is not consulted -- mode 1 is legal for either authorization.
    lda r3
    sta r4
    ldi #1
    wmb [r4, #1]!

    ; r7 = data base + length, the one-past-the-end address. The length register
    ; is read as a double, which is the only width it answers to.
    lda r3
    sta r4
    rmd [r4, #8]!       ; ACC = file length
    add r2
    sta r7

    ; r8 = cursor, starts at the first byte of the file
    lda r2
    sta r8

loop:
    lda r8
    sub r7              ; ACC = cursor - end
    jlz body            ; still inside the file
    jmp done            ; cursor reached the end

body:
    ; Post-index: the byte is read at the old cursor and r8 is already one past
    ; it by the time the next instruction runs.
    rmb [r8], #1        ; ACC = *cursor
    sta r6              ; keep it: the sign test below destroys ACC
    subi #128           ; ACC = byte - 128
    jlz print           ; < 0  ->  0x00..0x7F, basic ASCII
    jmp bad             ; >= 0 ->  0x80..0xFF, refuse it

print:
    lda r5
    sta r4
    lda r6
    wmb [r4]            ; emit the byte at the StdoutDevice's character register
    jmp loop

bad:
    lda r6
    sta r0              ; r0 = the offending byte
    ldi #1              ; ACC != 0: abnormal stop
    hlt

done:
    ldi #0              ; ACC = 0: reached the end of the file
    hlt

; Never fetched, only read as data by the two `rmd`s above. 8-byte aligned by
; `#align 64` so that both loads are legal.
#align 64
addrs:
    #d64 $le(0x0201_0000_0000_0000)
    #d64 $le(0x0201_1000_0000_0000)
