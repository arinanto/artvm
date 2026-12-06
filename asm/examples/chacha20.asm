; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; ChaCha20 on ArtISA: both of RFC 8439's worked examples, in one image.
;
;   1. Section 2.3.2, the block function. One 64-byte keystream block, printed
;      as hex, four lines of 16.
;   2. Section 2.4.2, the encryption algorithm. Two blocks of keystream, XORed
;      with the RFC's Sunscreen plaintext, printed as hex, eight lines of 16.
;
; The key is bytes 00..1f in both, and both start at counter 1. The nonces
; differ, which is why the two vectors share no bytes:
;
;     2.3.2   nonce 00:00:00:09:00:00:00:4a:00:00:00:00
;     2.4.2   nonce 00:00:00:00:00:00:00:4a:00:00:00:00
;
; Expected stdout, twelve lines with a blank one in the middle:
;
;     10 f1 e7 e4 d1 3b 59 15 50 0f dd 1f a3 20 71 c4   2.3.2 keystream
;     c7 d1 f4 c7 33 c0 68 03 04 22 aa 9a c3 d4 6c 4e   block
;     d2 82 64 46 07 9f aa 09 14 c2 d7 05 d9 8b 02 a2
;     b5 12 9c d1 de 16 4e b9 cb d0 83 e8 a2 50 3c 4e
;
;     6e 2e 35 9a 25 68 f9 80 41 ba 07 28 dd 0d 69 81   2.4.2 ciphertext
;     e9 7e 7a ec 1d 43 60 c2 0a 27 af cc fd 9f ae 0b
;     f9 1b 65 c5 52 47 33 ab 8f 59 3d ab cd 62 b3 57
;     16 39 d6 24 e6 51 52 ab 8f 53 0c 35 9f 08 61 d8
;     07 ca 0d bf 50 0d 6a 61 56 a3 8e 08 8a 22 b6 5e
;     52 bc 51 4d 16 cc f8 06 81 8c e9 1a b7 79 37 36
;     5a f9 0b bf 74 a3 5b e6 b4 0b 8e ed f2 78 5e 42
;     87 4d
;
; Assemble and run:
;     customasm asm/examples/chacha20.asm
;     cargo run --release -- asm/examples/chacha20.bin
;
; Expected state after HLT. r0..r15 hold section 2.4.2's *second* block as the
; 20 rounds left it, before the initial state is added back: block_fn reads the
; final sum out of the table and writes it to RAM, it does not keep it in
; registers. The RFC prints that block's matrix after the addition, which is
; only ever in RAM here -- and the ciphertext it yields is on stdout.
;
;   R0  = 3e042e04  R1  = 0deefed1  R2  = af9c9cf0  R3  = 13a3e878
;   R4  = 6a32d326  R5  = 6c86b46c  R6  = 2fbbe0eb  R7  = 364affb8
;   R8  = c75c7a29  R9  = 72166e06  R10 = b2d04ea9  R11 = 0c600074
;   R12 = 037463f1  R13 = a11a2073  R14 = 9ebcfb88  R15 = edc49139
;
; and PC = 0x00000134, R16 = 0x00000000ffffffff (the mask), R17 =
; 0x0200000000000000 (the device), R27 = the last print_fn link, R28 = 0,
; R29 = &state_2_4_2_b, R30 = RAM base + 128, R31 = a digit-table address that
; ACC also happens to hold.
;
; The run costs 22852 instructions, over half of it the 240 quarter rounds of
; the three blocks (60 instructions each) and about 25 per printed byte. The
; default 1 Mi budget covers it 45 times over; -c 22851 stops one short.
;
; --- 32 bits on a 64-bit machine ---
;
; ChaCha adds modulo 2^32; ArtISA adds modulo 2^64. Two operands below 2^32
; can sum to at most 2^33 - 2, so `ADD` followed by `AND` with 0xFFFF_FFFF is
; the 32-bit add. XOR of two 32-bit values cannot grow past bit 31, so it needs
; no mask. A 32-bit rotate is two shifts and an OR: the left half has to be
; masked back down because SHL happily leaves bits above 31, while the right
; half cannot. Shift counts live in registers (SHL/SHR take Rs1), so the eight
; counts 16/16, 12/20, 8/24, 7/25 are loaded once per block and reused.
;
; --- Where things live ---
;
; The state is 16 registers, not memory: r0..r15, one zero-extended 32-bit word
; each, rewritten in place by the quarter rounds. The *initial* state is one
; 64-byte table in ROM per block (constants, key, counter, nonce), read twice:
; once to fill r0..r15, and again at the end for the "add the initial state
; back" step. Reading it twice is cheaper than 16 more registers, and it means
; the counter is a data word rather than arithmetic -- the RFC's two block
; setups are two tables.
;
; The 64-byte (128-byte, in 2.4.2) keystream block goes to RAM starting at
; 0x0100_0000_0000_0000, because ROM rejects stores. The plaintext stays in
; ROM, and the XOR overwrites the keystream with the ciphertext in place.
;
; --- Registers ---
;
;   r0 .. r15   the working state (block_fn's, and nobody else's)
;   r16         0x0000_0000_FFFF_FFFF; set once by start, only ever read
;   r17         StdoutDevice character register -- but also block_fn's rotate
;               temporary, so start rebuilds it after the blocks, before any
;               printing. Nothing else may hold the device there.
;   r18         second rotate temporary, then print_fn's nibble shift count
;   r19 .. r26  block_fn's eight rotate shift counts; print_fn reuses them for
;               its table base, masks, column counter and scratches
;   r27         the link slot: whichever routine is running saves its return
;               address here, because JTA puts it in ACC and then clobbers ACC
;   r28         block_fn's double-round counter
;   r29         block_fn's argument: address of the initial-state table
;   r30         block_fn's output pointer into RAM, advanced by 64 per block
;   r31         address scratch: template walker, constant-pool loads, and the
;               plaintext pointer in the XOR loop
;
; --- Calling convention ---
;
; Two routines, both entered with `LDI #routine; JTA` and both returning with
; `LDA r27; JTA`. Neither takes an argument in ACC, because JTA reads its
; target out of ACC and then writes the link over it; neither returns anything
; in ACC, for the same reason. Results travel in registers (r30, advanced) or
; in RAM (the keystream and the ciphertext). One slot, no stack: neither
; routine calls anything, so one save at each entry is enough -- but a routine
; that called another would have to save its own incoming link first.
;
;   block_fn    in: r29 = initial-state table, r30 = RAM output, r16 = mask
;               out: 16 keystream words at the old r30, r30 += 64
;               clobbers r0..r15, r17, r18, r19..r26, r28, r31
;   print_fn    in: r17 = device register, r19 = RAM address, r20 = byte count
;               out: hex digits on stdout, 16 bytes per line
;               clobbers r18, r21..r26, r31
;
; --- The three macros ---
;
; customasm's `asm { }` ruledef emits instructions inline, so these cost no
; call and no link: `rotl` is 8 instructions, `qr` is 60, `keystream` is 10.
; They are lowercase to keep them visibly distinct from ISA mnemonics, and the
; first two own r16/r17/r18 by convention.

#include "../artisa.inc"

#ruledef {
    ; rotl {dst}, {shl}, {shr}: 32-bit rotate left by n, where {shl} holds n
    ; and {shr} holds 32 - n. ACC carries the value in and the result out.
    rotl {dst: reg}, {shl: reg}, {shr: reg} => asm {
        STA r17             ; stash v
        SHL {shl}           ; ACC = v << n, possibly past bit 31
        AND r16             ; keep the low 32 bits
        STA r18
        LDA r17
        SHR {shr}           ; ACC = v >> (32 - n), always below 2^32
        OR r18              ; ACC = (v << n | v >> (32 - n)) mod 2^32
        STA {dst}
    }

    ; qr {a}, {b}, {c}, {d}: RFC 8439 section 2.1, QUARTERROUND(a, b, c, d).
    ; Every add is masked, every rotate uses one of the four count pairs.
    qr {a: reg}, {b: reg}, {c: reg}, {d: reg} => asm {
        LDA {a}             ; a += b
        ADD {b}
        AND r16
        STA {a}
        LDA {d}             ; d ^= a
        XOR {a}
        STA {d}
        rotl {d}, r19, r20  ; d <<<= 16
        LDA {c}             ; c += d
        ADD {d}
        AND r16
        STA {c}
        LDA {b}             ; b ^= c
        XOR {c}
        STA {b}
        rotl {b}, r21, r22  ; b <<<= 12
        LDA {a}             ; a += b
        ADD {b}
        AND r16
        STA {a}
        LDA {d}             ; d ^= a
        XOR {a}
        STA {d}
        rotl {d}, r23, r24  ; d <<<= 8
        LDA {c}             ; c += d
        ADD {d}
        AND r16
        STA {c}
        LDA {b}             ; b ^= c
        XOR {c}
        STA {b}
        rotl {b}, r25, r26  ; b <<<= 7
    }

    ; keystream {x}: one output word, out = (x + initial) mod 2^32, stored
    ; little-endian at the RAM pointer. Both walkers move on: r31 over the
    ; initial state in ROM, r30 over the block in RAM.
    keystream {x: reg} => asm {
        RMW r31             ; ACC = initial word, zero-extended
        ADD {x}
        AND r16             ; mod 2^32
        WMW r30
        LDA r31
        ADDI #4
        STA r31
        LDA r30
        ADDI #4
        STA r30
    }
}

start:
    ; --- r16 = 0x0000_0000_FFFF_FFFF, the 32-bit mask ---
    ; LDI sign-extends, so -1 is all ones; a logical shift by 32 drops them.
    ; Every block_fn call inherits this register, and nothing writes it again.
    LDI #32
    STA r19
    LDI #-1
    SHR r19
    STA r16

    ; =====================================================================
    ; RFC 8439 section 2.3.2: the block function, one block, counter 1.
    ; =====================================================================

    ; r30 = 0x0100_0000_0000_0000, the RAM base: a 64-bit address is too wide
    ; for LDI, so it comes out of the constant pool at the bottom of the file.
    LDI #ram_base
    STA r31
    RMD r31
    STA r30

    LDI #state_2_3_2
    STA r29
    LDI #block_fn
    JTA                 ; 64 keystream bytes at RAM base

    ; --- print them: r17 = device register, r19 = cursor, r20 = count ---
    LDI #dev_reg
    STA r31
    RMD r31
    STA r17
    LDI #ram_base
    STA r31
    RMD r31
    STA r19
    LDI #64
    STA r20
    LDI #print_fn
    JTA

    LDI #10
    WMB r17             ; blank line between the two vectors

    ; =====================================================================
    ; RFC 8439 section 2.4.2: the encryption algorithm.
    ; =====================================================================

    ; Two blocks, counters 1 and 2, each with its own initial-state table --
    ; the RFC prints exactly these two matrices, and they differ in one word.
    LDI #ram_base
    STA r31
    RMD r31
    STA r30             ; 128 bytes of keystream, from the RAM base again

    LDI #state_2_4_2_a
    STA r29
    LDI #block_fn
    JTA
    LDI #state_2_4_2_b
    STA r29
    LDI #block_fn
    JTA

    ; --- ciphertext = plaintext XOR keystream, in place, 114 bytes ---
    ; 114 is one full 64-byte block plus 50, so the last block contributes
    ; only part of its keystream; the loop stops on the plaintext length, not
    ; on a block boundary.
    LDI #ram_base
    STA r31
    RMD r31
    STA r19             ; keystream, then ciphertext, at RAM base
    LDI #plaintext
    STA r31             ; plaintext, in ROM
    LDI #114
    STA r20             ; bytes left

xor_loop:
    LDA r20
    JEZ xor_done
    LDA r20
    SUBI #1
    STA r20
    RMB r31             ; ACC = plaintext[i]
    STA r18
    RMB r19             ; ACC = keystream[i]
    XOR r18
    WMB r19             ; ciphertext[i], over the keystream
    LDA r31
    ADDI #1
    STA r31
    LDA r19
    ADDI #1
    STA r19
    JMP xor_loop

xor_done:
    ; --- print the ciphertext: 8 lines, the last one 2 bytes ---
    LDI #dev_reg
    STA r31
    RMD r31
    STA r17
    LDI #ram_base
    STA r31
    RMD r31
    STA r19
    LDI #114
    STA r20
    LDI #print_fn
    JTA

    HLT

; =========================================================================
; block_fn: one 64-byte ChaCha20 keystream block, state held in registers.
;
; In:  r29 = address of a 16-word initial state in ROM, r30 = RAM output
;      pointer, r16 = 0xFFFF_FFFF. Out: 16 keystream words at the old r30,
;      r30 advanced by 64. Preserves r16, r27 (the link) and r29; clobbers the
;      rest, r31 included.
; =========================================================================
block_fn:
    STA r27             ; the link first: JTA left it in ACC

    ; The eight rotate counts, rebuilt on every call: print_fn borrows these
    ; same registers, so a second block cannot assume what the first left.
    LDI #16
    STA r19
    LDI #16
    STA r20
    LDI #12
    STA r21
    LDI #20
    STA r22
    LDI #8
    STA r23
    LDI #24
    STA r24
    LDI #7
    STA r25
    LDI #25
    STA r26

    ; --- r0..r15 = the initial state, walked out of the table ---
    LDA r29
    STA r31
    ; constants: "expand 32-byte k"
    RMW r31             ; initial[0]
    STA r0
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[1]
    STA r1
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[2]
    STA r2
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[3]
    STA r3
    LDA r31
    ADDI #4
    STA r31
    ; key bytes 00..0f
    RMW r31             ; initial[4]
    STA r4
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[5]
    STA r5
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[6]
    STA r6
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[7]
    STA r7
    LDA r31
    ADDI #4
    STA r31
    ; key bytes 10..1f
    RMW r31             ; initial[8]
    STA r8
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[9]
    STA r9
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[10]
    STA r10
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[11]
    STA r11
    LDA r31
    ADDI #4
    STA r31
    ; counter, then nonce words 13..15
    RMW r31             ; initial[12]
    STA r12
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[13]
    STA r13
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[14]
    STA r14
    LDA r31
    ADDI #4
    STA r31
    RMW r31             ; initial[15]
    STA r15

    ; --- 10 double rounds: 20 rounds, 80 quarter rounds ---
    LDI #10
    STA r28

bf_rounds:
    ; column round
    qr r0, r4, r8, r12
    qr r1, r5, r9, r13
    qr r2, r6, r10, r14
    qr r3, r7, r11, r15
    ; diagonal round
    qr r0, r5, r10, r15
    qr r1, r6, r11, r12
    qr r2, r7, r8, r13
    qr r3, r4, r9, r14

    LDA r28
    SUBI #1
    STA r28
    JNZ bf_rounds

    ; --- out[i] = (state[i] + initial[i]) mod 2^32, serialized to RAM ---
    ; The initial state is read back out of the table rather than kept live:
    ; 16 state registers leave no room for 16 more, and this is the same
    ; 64 bytes the top of the routine already read once.
    LDA r29
    STA r31
    keystream r0
    keystream r1
    keystream r2
    keystream r3
    keystream r4
    keystream r5
    keystream r6
    keystream r7
    keystream r8
    keystream r9
    keystream r10
    keystream r11
    keystream r12
    keystream r13
    keystream r14
    keystream r15

    LDA r27
    JTA                 ; return; this JTA writes a fresh link into ACC

; =========================================================================
; print_fn: bytes in RAM as hex, 16 per line.
;
; In: r17 = StdoutDevice character register, r19 = RAM address, r20 = count.
; Out: digits on stdout, a newline after every 16 bytes and after the last
;      one, whatever the count. Clobbers r18, r21..r26, r27, r31.
; =========================================================================
print_fn:
    STA r27             ; the link
    LDI #hex_digits
    STA r26             ; digit table: nibble + base is the character's address
    LDI #4
    STA r18             ; nibble shift
    LDI #15
    STA r21             ; low-nibble mask
    LDI #0
    STA r22             ; digits printed on this line

pf_loop:
    LDA r20
    JEZ pf_done

    LDA r20
    SUBI #1
    STA r20

    RMB r19             ; ACC = byte
    STA r23
    SHR r18             ; high nibble
    ADD r26
    STA r24
    RMB r24
    WMB r17             ; first digit

    LDA r23
    AND r21             ; low nibble
    ADD r26
    STA r24
    RMB r24
    WMB r17             ; second digit

    LDA r19
    ADDI #1
    STA r19

    ; A space unless this byte closed a line: sixteen digits, or the end of
    ; the buffer whichever comes first.
    LDA r22
    ADDI #1
    STA r22
    SUBI #16
    JEZ pf_eol
    LDA r20
    JEZ pf_eol
    LDI #32
    WMB r17
    JMP pf_loop

pf_eol:
    LDI #10
    WMB r17
    LDI #0
    STA r22
    JMP pf_loop

pf_done:
    LDA r27
    JTA

; =========================================================================
; Data. Nothing after HLT is fetched; the code above is whole words, so
; #align only makes the intent explicit.
;
; Every word is wrapped in $le(): customasm's #d32 emits most-significant byte
; first, while the VM reads little-endian, so the backtick-32 gives each
; literal a width for $le() to reverse. Without it RMW hands back 0x01020304
; for 0x04030201 -- a byte-swapped state, and a wrong answer that still looks
; like a state.
; =========================================================================
#align 8
; The two 64-bit addresses the ISA cannot build with a single immediate.
ram_base:
    #d64 $le(0x0100000000000000`64)     ; RAM, offset 0: where output goes
dev_reg:
    #d64 $le(0x0200000000000000`64)     ; MMIO region 2, slot 0, offset 0

#align 4
; Section 2.3.2's state: counter 1, nonce 00:00:00:09:00:00:00:4a:00:00:00:00.
state_2_3_2:
    #d32 $le(0x61707865`32), $le(0x3320646e`32), $le(0x79622d32`32), $le(0x6b206574`32)
    #d32 $le(0x03020100`32), $le(0x07060504`32), $le(0x0b0a0908`32), $le(0x0f0e0d0c`32)
    #d32 $le(0x13121110`32), $le(0x17161514`32), $le(0x1b1a1918`32), $le(0x1f1e1d1c`32)
    #d32 $le(0x00000001`32), $le(0x09000000`32), $le(0x4a000000`32), $le(0x00000000`32)

; Section 2.4.2's first block: same key, counter 1, nonce 00:00:00:00:00:00:00:4a:00:00:00:00.
state_2_4_2_a:
    #d32 $le(0x61707865`32), $le(0x3320646e`32), $le(0x79622d32`32), $le(0x6b206574`32)
    #d32 $le(0x03020100`32), $le(0x07060504`32), $le(0x0b0a0908`32), $le(0x0f0e0d0c`32)
    #d32 $le(0x13121110`32), $le(0x17161514`32), $le(0x1b1a1918`32), $le(0x1f1e1d1c`32)
    #d32 $le(0x00000001`32), $le(0x00000000`32), $le(0x4a000000`32), $le(0x00000000`32)

; Section 2.4.2's second block: the only difference is the counter, 2.
state_2_4_2_b:
    #d32 $le(0x61707865`32), $le(0x3320646e`32), $le(0x79622d32`32), $le(0x6b206574`32)
    #d32 $le(0x03020100`32), $le(0x07060504`32), $le(0x0b0a0908`32), $le(0x0f0e0d0c`32)
    #d32 $le(0x13121110`32), $le(0x17161514`32), $le(0x1b1a1918`32), $le(0x1f1e1d1c`32)
    #d32 $le(0x00000002`32), $le(0x00000000`32), $le(0x4a000000`32), $le(0x00000000`32)

; The RFC's Sunscreen plaintext: 114 bytes, read byte-wise, so no alignment.
plaintext:
    #d "Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it."

hex_digits:
    #d "0123456789abcdef"
