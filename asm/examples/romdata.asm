#include "../artisa.inc"
;
; Data in ROM, addressed by label, then actually read back.
;
; This example puts three blobs into the ROM image -- a table of 4-byte
; words, a string, and one byte with the high bit set -- and has the program
; work out where they are and how big they are from the addresses the
; assembler hands out. Then it dereferences them: RMW walks the table, RMB
; reads two characters, RMBS shows what sign extension does to a 0xFF byte,
; and WMW/RMW round-trip a value through RAM to exercise the store path,
; since a store to a ROM label traps BusFault.
;
; Assemble:  customasm asm/examples/romdata.asm    (writes .bin alongside)
; Run:       cargo run -- asm/examples/romdata.bin
;
; Image layout. customasm has no sections: data is emitted into the same
; flat byte stream as the code, in source order, wherever the location
; counter happens to be. Only #align keeps it tidy.
;
;   0x000 .. 0x117   code, 70 instructions x 4 bytes
;   0x118 .. 0x127   squares: 4 little-endian words, word-aligned
;   0x128 .. 0x133   msg: 12 bytes, "ARTISA-DATA\n"
;   0x134            mask8: 0xFF, a single byte
;   0x135            end of image (309 bytes)
;
; Expected CPU state after HLT. The dump is hex (0x plus 16 digits);
; every register not listed is 0.
;
;   PC  = 0x00000118 (280)  one word past HLT: fetch advances first
;   ACC = 0x000000000000abcd (43981)  last write was the RAM read-back
;
;   R0  = 0x0000000000000118 (280) &squares[0]
;   R1  = 0x0000000000000128 (296) one past the last word
;   R2  = 0x0000000000000128 (296) &msg[0]
;   R3  = 0x0000000000000134 (308) one past the last character
;   R4  = 0x0000000000000002 (2)   log2(4): word size as a shift amount
;   R5  = 0x0000000000000004 (4)   (squares_end - squares) / 4 = entries
;   R6  = 0x0000000000000003 (3)   index of the last entry
;   R7  = 0x0000000000000124 (292) &squares[3] = base + 3 * 4
;   R8  = 0x000000000000000c (12)  msg_end - msg = characters
;
;   R9  = 0x0000000000000124 (292) the walking pointer, ended on &squares[3]
;   R10 = 0x0000000000000000 (0)   squares[0]
;   R11 = 0x0000000000000001 (1)   squares[1]
;   R12 = 0x0000000000000004 (4)   squares[2]
;   R13 = 0x0000000000000009 (9)   squares[3]
;   R14 = 0x000000000000000e (14)  their sum
;   R15 = 0x0000000000000041 (65)  msg[0], 'A', read with RMB
;   R16 = 0x0000000000000133 (307) &msg[11], the last character
;   R17 = 0x000000000000000a (10)  msg[11], '\n', read with RMB
;   R18 = 0x0000000000000134 (308) &mask8
;   R19 = 0x00000000000000ff (255)  mask8 read with RMB: zero-extended
;   R20 = 0xffffffffffffffff (-1)   mask8 read with RMBS: sign-extended
;   R21 = 0x0000000000000038 (56)  region shift: RAM's tag lives in bit 56
;   R22 = 0x0100000000000000       &ram[0]
;   R23 = 0x000000000000abcd       written with WMW, read back with RMW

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

; --- dereference the table: walk it with a pointer ----------------------
; RMW takes the address from a register and leaves that register alone, so
; the pointer survives the read and can be advanced afterwards. Four bytes
; per step, which is the word size the asserts below already promise.
    LDI #squares
    STA r9                  ; r9 = &squares[0], the walking pointer
    RMW r9                  ; ACC = squares[0]
    STA r10                 ; 0
    LDA r9
    ADDI #4
    STA r9                  ; r9 = &squares[1]
    RMW r9
    STA r11                 ; 1
    LDA r9
    ADDI #4
    STA r9                  ; r9 = &squares[2]
    RMW r9
    STA r12                 ; 4
    LDA r9
    ADDI #4
    STA r9                  ; r9 = &squares[3], the address r7 already holds
    RMW r9
    STA r13                 ; 9

    LDA r10
    ADD r11
    ADD r12
    ADD r13
    STA r14                 ; 0 + 1 + 4 + 9 = 14

; --- byte reads, and why the sign-extending variants exist --------------
; RMB lands the byte in the low 8 bits and zeros the rest; RMBS fills the
; rest with the byte's sign bit. For ASCII they agree, which is exactly why
; the difference only shows up once a blob holds a value above 0x7F.
    RMB r2                  ; ACC = msg[0] = 'A' = 0x41
    STA r15
    LDA r3
    SUBI #1
    STA r16                 ; r16 = &msg[11], the last character
    RMB r16                 ; ACC = '\n' = 0x0A
    STA r17

    LDI #mask8
    STA r18                 ; r18 = &mask8, the 0xFF byte
    RMB r18                 ; ACC = 0x00000000000000ff, 255
    STA r19
    RMBS r18                ; ACC = 0xffffffffffffffff, -1
    STA r20

; --- a store has to target RAM ----------------------------------------
; ROM is region 0x00 and read-only: WMW to a label address traps BusFault.
; RAM starts at bit 56 = 0x0100_0000_0000_0000, which no 24-bit immediate can
; hold, so the tag is shifted into place. WMW writes four bytes, RMW reads
; four back.
    LDI #56
    STA r21                 ; r21 = 56, the region shift
    LDI #1
    SHL r21                 ; ACC = 1 << 56 = the first RAM byte
    STA r22                 ; r22 = 0x0100_0000_0000_0000
    LDI #0xABCD
    WMW r22                 ; 4 bytes at RAM offset 0
    RMW r22                 ; ACC = 0x0000_0000_0000_abcd, read back
    STA r23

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

; A single byte with the high bit set, so RMB and RMBS disagree about the
; upper 56 bits. #align 8 is a no-op after msg_end, kept so the byte does not
; move if the string changes to an odd length.
#align 8
mask8:
    #d8 0xFF
image_end:

; --- layout invariants, checked by the assembler at build time --------
#assert(squares % 4 == 0)                ; word-aligned table
#assert(squares_end - squares == 16)     ; 4 entries x 4 bytes
#assert(msg_end - msg == 12)             ; characters, not words
#assert(squares + 12 == squares_end - 4) ; last entry = base + 3*4
#assert(mask8 == msg_end)                ; no padding between blob and byte
#assert(image_end == mask8 + 1)          ; end of image, one byte past mask8

; --- next: the same pattern over 64-bit elements ----------------------
; The table read above is four 32-bit words, one at a time, because RMW is
; the 4-byte load. matmul.asm does the 8-byte version: nine RMD loads per
; matrix, addresses written as `LDI #(matrices + 8*k)` so the assembler does
; the arithmetic, with both matrices back to back in one blob, row-major, so
; their elements land in r0..r17 in the order the multiply wants them.
;
; Two things worth remembering from the code above:
;   * every memory op in artisa.inc takes a register id (`{rs1: reg}`),
;     so the address has to arrive in a register, not in ACC -- which
;     is why r0 is loaded and stored rather than used directly. No loop
;     can walk "the next register" either: STA's register id is baked
;     into the word, so 9 loads are 9 loads.
;   * RMW reads 4 bytes, RMB 1, RMD 8, so the table has to stay
;     word-aligned or a read straddles two entries (that is what the
;     #assert(squares % 4 == 0) above is protecting). An RMD of a table
;     aligned to 4 instead of 8 would read two halves of two entries.
