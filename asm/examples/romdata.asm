#include "../artisa.inc"
;
; Read-only data in ROM, addressed by label.
;
; This example puts two blobs of data into the ROM image -- a table of
; 4-byte words and a string -- and then has the program work out where
; they are and how big they are, using nothing but the addresses the
; assembler hands out. It does *not* read the bytes yet: the VM has no
; load/store implemented (RMB, RMW, ... hit the `UnimplementedFeature`
; catch-all in cpu.rs), so the values below are addressed, not
; dereferenced. See the TODO at the bottom for the three lines that do
; the first real read once those instructions land.
;
; Assemble:  customasm asm/examples/romdata.asm    (writes .bin alongside)
; Run:       cargo run -- asm/examples/romdata.bin
;
; Image layout. customasm has no sections: data is emitted into the same
; flat byte stream as the code, in source order, wherever the location
; counter happens to be. Only #align keeps it tidy.
;
;   0x00 .. 0x5F   code, 24 instructions x 4 bytes
;   0x60 .. 0x6F   squares: 4 little-endian words, word-aligned
;   0x70 .. 0x7B   msg: 12 bytes, "ARTISA-DATA\n"
;   0x7C           end of image (124 bytes)
;
; Expected CPU state after HLT. The dump is hex (0x plus 16 digits);
; every register not listed is 0.
;
;   PC  = 0x0000000000000060 (96)  one word past HLT: fetch advances first
;   ACC = 0x000000000000000c (12)  last write was the string length
;
;   R0  = 0x0000000000000060 (96)  &squares[0]
;   R1  = 0x0000000000000070 (112) one past the last word
;   R2  = 0x0000000000000070 (112) &msg[0]
;   R3  = 0x000000000000007c (124) one past the last character
;   R4  = 0x0000000000000002 (2)   log2(4): word size as a shift amount
;   R5  = 0x0000000000000004 (4)   (squares_end - squares) / 4 = entries
;   R6  = 0x0000000000000003 (3)   index of the last entry
;   R7  = 0x000000000000006c (108) &squares[3] = base + 3 * 4
;   R8  = 0x000000000000000c (12)  msg_end - msg = characters

    ; --- take the addresses the assembler resolved ---
    LDI #squares
    STA r0                  ; r0 = &squares[0]
    LDI #squares_end
    STA r1                  ; r1 = one past the last word
    LDI #msg
    STA r2                  ; r2 = &msg[0]
    LDI #msg_end
    STA r3                  ; r3 = one past the last character

    ; --- table size: 16 bytes = 4 entries of 4 bytes ---
    LDI #2
    STA r4                  ; r4 = 2, i.e. log2(word size)
    LDA r1
    SUB r0                  ; ACC = 16 bytes
    SHR r4                  ; ACC = 16 >> 2 = 4 entries
    STA r5

    ; --- address of one entry: base + index * word size ---
    LDI #3
    STA r6                  ; r6 = index of the last entry
    LDA r6
    SHL r4                  ; ACC = 3 << 2 = 12 bytes
    ADD r0                  ; ACC = &squares[3]
    STA r7

    ; --- string length is just the gap between the two labels ---
    LDA r3
    SUB r2                  ; ACC = 12
    STA r8

    HLT

; --- data starts here -------------------------------------------------
; #d* emits most-significant byte first, but the VM reads words little-
; endian, so every multi-byte value is wrapped in $le() the same way
; artisa.inc wraps instruction words. Forgetting this yields 44 33 22 11
; instead of 11 22 33 44 -- a table that reads back byte-swapped.
;
; #align counts *bits*: 32 bits = 4 bytes. (#res, by contrast, counts
; address units, which are bytes here.)
#align 32
squares:
    #d32 $le(0`32)          ; the `32 suffix gives the literal a definite
    #d32 $le(1`32)          ; width; $le() alone is an untyped integer and
    #d32 $le(4`32)          ; #d32 then has nothing to size-check against
    #d32 $le(9`32)
squares_end:

; #d with a string emits one 8-bit byte per character, so no $le() here.
; \n, \t, \0, \\ and \xNN are understood; \" is not, use \x22.
#align 8
msg:
    #d "ARTISA-DATA\n"
msg_end:

; --- layout invariants, checked by the assembler at build time --------
#assert(squares % 4 == 0)                ; word-aligned table
#assert(squares_end - squares == 16)     ; 4 entries x 4 bytes
#assert(msg_end - msg == 12)             ; characters, not words
#assert(squares + 12 == squares_end - 4) ; last entry = base + 3*4

; --- TODO: once RMB/RMW are implemented ------------------------------
; Nothing above dereferences the table, so this example stops at the
; addresses. Once the memory ops exist the read is three instructions
; on top of r0 = &squares[0], which the code above already sets up:
;
;       LDI #squares
;       STA r0
;       RMW r0                  ; load the word at &squares[0]
;
; Two things to settle while implementing them, both visible here:
;   * every memory op in artisa.inc takes a register id (`{rs1: reg}`),
;     so the address has to arrive in a register, not in ACC -- which
;     is why r0 is loaded and stored rather than used directly;
;   * RMW reads 4 bytes, RMB 1, RMD 8, so the table has to stay
;     word-aligned or a read straddles two entries (that is what the
;     #assert(squares % 4 == 0) above is protecting).
