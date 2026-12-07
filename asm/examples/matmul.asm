#include "../artisa.inc"
;
; C = A * B for two 3x3 matrices, operands in a ROM blob, multiply as
; self-modifying code running out of RAM.
;
; Five phases, because three of them need something the ISA cannot express
; directly.
;
; 1. STAGE. An 8-instruction term engine is copied from ROM into RAM by a
;    loop. It must live in RAM because only RAM can be patched: Memory::write
;    refuses region 0x00, so a store to a ROM address is a BusFault, and the
;    program's own instructions are immutable.
;
; 2. LOAD.  A and B live in ROM as 18 little-endian doubles at `matrices`.
;    RMD pulls them into r0..r17, row-major: A[i][j] in r(3*i + j),
;    B[k][j] in r(9 + 3*k + j). This is 18 unrolled loads and not a loop
;    because STA's register id is baked into the instruction word -- "the
;    next register" is a different instruction, so a counter cannot walk
;    the register file.
;
; 3. RUN.  The driver, which stays in ROM, patches the engine's two LDA
;    register fields and JTA's into it, 27 times: 9 output elements x 3 terms.
;    A patch is +-(delta << 19) on the instruction word, which is safe because
;    the 5-bit Rs1 field owns bits 23..19 exactly: the low 19 bits of an
;    R-type word are zero, and the opcode byte starts at bit 24, so no patch
;    can carry into it (field values here stay in 0..17). A wrong delta is
;    caught by nothing: a field that walks past 31 carries into the opcode
;    byte and the next step traps IllegalInstruction. Checked by mutating
;    B += 3 into B += 2 -- the field overran to 0x4FEE0000 and the run died
;    on a decode error with pc inside RAM.
;
; 4. PRINT.  A, B and C go to the StdoutDevice at 0x02_0000_0000_0000, one
;    byte per WMB, so the answer appears on stdout and not only in the
;    register dump. The device is byte-wide and write-only: any other width,
;    any offset but 0, and any read traps. The printer walks RAM because no
;    instruction can name a register by number -- the same wall the multiply
;    hit -- so C stays where RUN left it at ram[0x100] and A and B are spilled
;    beside it, at ram[0x148] and ram[0x190]; the three grids are then three
;    consecutive 72-byte buffers that one loop prints. Decimals: two divides
;    by 10 giving hundreds, tens, units, since every value here is 0..999.
;
; 5. UNLOAD. The results are accumulated into RAM, because a runtime driver
;    cannot name a destination register any more than it can name a source,
;    then read back into r18..r26 so the VM's register dump shows them too.
;    main prints registers, not RAM, and the printed grid is now the primary
;    view; the copy-back is kept so the dump still agrees with it.
;
; This is the one way to loop over registers in ArtISA, and it is not a win
; here by either measure. Measured, not estimated (bisected on Cpu::run's
; step budget): the multiply costs 728 of the 956 steps the program took
; before it learned to print, against 162 for the same 27 terms unrolled
; inline. Source size is a wash at 3x3 too, ~68 lines against ~63. What does
; scale is the driver: it does not grow with n, while an unrolled multiply
; grows as n^3. Worth writing here because it is the mechanism itself being
; studied. Printing adds the program's remaining 1165 steps: three grids of
; nine numbers, one byte per WMB.
;
; Assemble:  customasm asm/examples/matmul.asm     (writes .bin alongside)
; Run:       cargo run -- asm/examples/matmul.bin
;
; Register map. Row-major throughout: X[i][j] lives in r(3*i + j + base).
;
;   r0 .. r8    A = 1 2 3 / 4 5 6 / 7 8 9
;   r9 .. r17   B = 9 8 7 / 6 5 4 / 3 2 1
;   r18.. r26   C = A * B, copied back from RAM at the end so the VM's dump
;               shows the answer at all (main prints registers, not RAM)
;   r27         engine temp: the B element copy MUL destroys. Also the address
;               scratch for the 18 RMD loads, and the C read-back pointer
;   r28         running sum, ZEROed once per output element
;   r29         &ram[8]: the engine's second LDA word, i.e. the B patch address
;   r30         the StdoutDevice character register, 0x0200_0000_0000_0000
;
; Driver scratch, all dead by the copy-back:
;   r18 row position counter (3,2,1)   r19 elements remaining (9..0)
;   r20 k counter (3..0)               r21 C write pointer in RAM
;   r22 engine return address          r23 &ram[0]: engine entry, the A field,
;                                          and its patch address in one
;   r24 copy source pointer            r25 copy destination pointer
;   r26 copy word count                r31 builds the RAM region tag 2^56
;
; Print scratch, also dead by the copy-back, and deliberately kept off r0..r17
; (the dump should still show A and B) and off r23 (UNLOAD needs &ram[0]):
;   r18 source pointer (ram buffer)    r19 elements remaining (9..0)
;   r20 row counter (3,2,1)            r21 spill pointer, then print_str cursor
;   r22 return address, both routines  r24 value being printed, then its units
;   r25 value / 10, i.e. all but units r26 divisor 10, then a digit
;
; Each C[i][j] is sum over k of A[i][k] * B[k][j]:
;
;   C = 1*9+2*6+3*3  1*8+2*5+3*2  1*7+2*4+3*1      30   24   18
;       4*9+5*6+6*3  4*8+5*5+6*2  4*7+5*4+6*1   =  84   69   54
;       7*9+8*6+9*3  7*8+8*5+9*2  7*7+8*4+9*1     138  114   90
;
; Expected stdout, in this order, before the dump:
;
;   A =
;   1 2 3
;   4 5 6
;   7 8 9
;
;   B =
;   9 8 7
;   6 5 4
;   3 2 1
;
;   C =
;   30 24 18
;   84 69 54
;   138 114 90
;
; Expected CPU state after HLT, i.e. exactly what `cargo run` prints. The
; dump is hex (0x plus 16 digits); the decimal column is orientation only.
;
;   PC  = 0x00000524 (1316)  one word past HLT: the loop advances after it
;   ACC = 0x000000000000005a                   90   C[2][2], the last read-back
;
;   R0  .. R8  =  1 2 3 / 4 5 6 / 7 8 9            A, straight from the blob
;   R9  .. R17 =  9 8 7 / 6 5 4 / 3 2 1            B, likewise
;
;   R18 = 0x000000000000001e                   30   C[0][0]
;   R19 = 0x0000000000000018                   24   C[0][1]
;   R20 = 0x0000000000000012                   18   C[0][2]
;   R21 = 0x0000000000000054                   84   C[1][0]
;   R22 = 0x0000000000000045                   69   C[1][1]  (was the engine's
;                                                   return address during RUN)
;   R23 = 0x0000000000000036                   54   C[1][2]  (was &ram[0])
;   R24 = 0x000000000000008a                  138   C[2][0]  (was the copy source)
;   R25 = 0x0000000000000072                  114   C[2][1]  (was the copy dest)
;   R26 = 0x000000000000005a                   90   C[2][2]  (was the copy count)
;   R27 = 0x0100000000000140       &C[0] + 64   read-back pointer after 8 advances
;   R28 = 0x000000000000005a                   90   the sum register, left on C[2][2]
;   R29 = 0x0100000000000008       &ram[8]      the engine's LDA word for B
;   R30 = 0x0200000000000000   device char reg  0x0200_0000_0000_0000, set by
;                                                   phase 4 and never moved
;   R31 = 0x0000000000000038                   56   the region shift, 2^56

; --- 1. Build the RAM region tag and stage the engine ---------------------
; No 24-bit immediate can hold 0x0100_0000_0000_0000, so the tag is shifted
; into place: 1 << 56. r23 keeps it because the engine sits at ram[0], which
; makes r23 the engine's entry point *and* the address of its first LDA word.
    LDI #56
    STA r31                 ; r31 = 56, the region shift
    LDI #1
    SHL r31                 ; ACC = 0x0100_0000_0000_0000 = &ram[0]
    STA r23                 ; r23 = engine entry = &A-field
    ADDI #8
    STA r29                 ; r29 = &B-field = entry + 8

; r22 is the return address the engine jumps back to. JTA does link -- it drops
; the address of the next instruction into ACC on the way -- but the engine's
; first instruction is `LDA r0`, which would destroy it, so using that link would
; cost a `STA r22` on every one of the 27 entries. One store in a register for 27
; uses is the cheaper side of that trade.
    LDI #k_ret
    STA r22

; Copy (term_engine_end - term_engine) / 4 words, ROM -> RAM. Each word is
; read with RMW and written with WMW; WMW stores ACC's low 32 bits, which is
; exactly one instruction word.
    LDI #term_engine
    STA r24                 ; r24 = ROM source
    LDA r23
    STA r25                 ; r25 = RAM destination = ram[0]
    LDI #(term_engine_end - term_engine) / 4
    STA r26                 ; r26 = 8 words
copy_loop:
    RMW r24                 ; ACC = the next engine word...
    WMW r25                 ; ...now written to RAM
    LDA r24
    ADDI #4
    STA r24
    LDA r25
    ADDI #4
    STA r25
    LDA r26
    SUBI #1
    STA r26
    JNZ copy_loop

; --- 2. Load the matrices out of the ROM blob ----------------------------
; Four instructions per element: the assembler computes base + 8*k, the
; address goes through r27 because RMD takes a register, not ACC. A walking
; pointer would cost six per element (LDA pointer, RMD, STA, LDA pointer,
; ADDI #8, STA pointer), and loop control on top.
    LDI #(matrices + 0)
    STA r27
    RMD r27
    STA r0                  ; A[0][0] = 1
    LDI #(matrices + 8)
    STA r27
    RMD r27
    STA r1                  ; A[0][1] = 2
    LDI #(matrices + 16)
    STA r27
    RMD r27
    STA r2                  ; A[0][2] = 3
    LDI #(matrices + 24)
    STA r27
    RMD r27
    STA r3                  ; A[1][0] = 4
    LDI #(matrices + 32)
    STA r27
    RMD r27
    STA r4                  ; A[1][1] = 5
    LDI #(matrices + 40)
    STA r27
    RMD r27
    STA r5                  ; A[1][2] = 6
    LDI #(matrices + 48)
    STA r27
    RMD r27
    STA r6                  ; A[2][0] = 7
    LDI #(matrices + 56)
    STA r27
    RMD r27
    STA r7                  ; A[2][1] = 8
    LDI #(matrices + 64)
    STA r27
    RMD r27
    STA r8                  ; A[2][2] = 9

    LDI #(matrices + 72)
    STA r27
    RMD r27
    STA r9                  ; B[0][0] = 9
    LDI #(matrices + 80)
    STA r27
    RMD r27
    STA r10                 ; B[0][1] = 8
    LDI #(matrices + 88)
    STA r27
    RMD r27
    STA r11                 ; B[0][2] = 7
    LDI #(matrices + 96)
    STA r27
    RMD r27
    STA r12                 ; B[1][0] = 6
    LDI #(matrices + 104)
    STA r27
    RMD r27
    STA r13                 ; B[1][1] = 5
    LDI #(matrices + 112)
    STA r27
    RMD r27
    STA r14                 ; B[1][2] = 4
    LDI #(matrices + 120)
    STA r27
    RMD r27
    STA r15                 ; B[2][0] = 3
    LDI #(matrices + 128)
    STA r27
    RMD r27
    STA r16                 ; B[2][1] = 2
    LDI #(matrices + 136)
    STA r27
    RMD r27
    STA r17                 ; B[2][2] = 1

; --- 3. Drive the engine -------------------------------------------------
; r21 is where C goes in RAM: the engine is 32 bytes at ram[0], so 0x100 is
; comfortably clear of it.
    LDA r23
    ADDI #0x100
    STA r21                 ; r21 = &C[0] in RAM

    LDI #3
    STA r18                 ; row position: 3 elements until the row ends
    LDI #9
    STA r19                 ; 9 output elements to go

; One pass per C element: clear the sum, run three terms, store the sum.
; The engine's fields already point at A[i][0] and B[0][j] on entry, so the
; patches happen *after* each execution -- patching first would skip the
; first term and patch a field that never comes back.
element_loop:
    ZERO
    STA r28                 ; sum = 0
    LDI #3
    STA r20                 ; k = 3
k_loop:
    LDA r23                 ; ACC = &ram[0] = engine entry
    JTA                     ; run one term, engine jumps back to k_ret
k_ret:
    LDA r20
    SUBI #1
    STA r20
    JEZ k_done              ; three terms done, no fourth patch
    RMW r23                 ; ACC = engine's `LDA rA` word
    ADDI #0x80000           ; A field += 1 register  (1 << 19)
    WMW r23
    RMW r29                 ; ACC = engine's `LDA rB` word
    ADDI #0x180000          ; B field += 3 registers (3 << 19)
    WMW r29
    JMP k_loop

k_done:
    LDA r28
    WMD r21                 ; C[i][j] -> RAM
    LDA r21
    ADDI #8
    STA r21

; After three terms the fields sit on A[i][2] and B[2][j]. Move them to the
; next element's bases: same row needs A -2, B -5; a new row needs A +1, B -8
; (B[2][j] back to B[0][j+1]). r18 counts 3,2,1 so the row end is a zero.
    LDA r18
    SUBI #1
    STA r18
    JNZ same_row
    LDI #3
    STA r18
    RMW r23
    ADDI #0x80000           ; A: 3*i + 2 -> 3*(i+1) + 0
    WMW r23
    RMW r29
    ADDI #-0x400000         ; B: 2*3 + j -> 0*3 + j + 1, i.e. -8
    WMW r29
    JMP next_element
same_row:
    RMW r23
    ADDI #-0x100000         ; A: 3*i + 2 -> 3*i + 0, i.e. -2
    WMW r23
    RMW r29
    ADDI #-0x280000         ; B: 2*3 + j -> 0*3 + j + 1, i.e. -5
    WMW r29

next_element:
    LDA r19
    SUBI #1
    STA r19
    JNZ element_loop

; --- 4. Print A, B and C through the StdoutDevice -----------------------
; The same character register as asm/examples/stdout.asm: region 0x02, slot 0,
; offset 0, which is 2 << 56. r31 has held 56 since phase 1, so the constant
; is one shift away. WMB is the only usable width -- the device takes a single
; byte at offset 0 and traps on every other width, offset and on all reads --
; and its low byte is ACC's low byte, so an ASCII digit is ADDI #48 away.
    LDI #2
    SHL r31
    STA r30                 ; r30 = 0x0200_0000_0000_0000

; Spill A then B into RAM directly behind C, in blob order. WMD's address is
; a register, so the pointer walks by 8 while the source register name is
; baked into each instruction -- 18 unrolled stores, for the same reason the
; 18 loads above are unrolled.
    LDA r23
    ADDI #0x148
    STA r21                 ; r21 = &A_buffer = &ram[0] + 0x148
    LDA r0                  ; A[0][0]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x150]
    LDA r1                  ; A[0][1]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x158]
    LDA r2                  ; A[0][2]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x160]
    LDA r3                  ; A[1][0]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x168]
    LDA r4                  ; A[1][1]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x170]
    LDA r5                  ; A[1][2]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x178]
    LDA r6                  ; A[2][0]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x180]
    LDA r7                  ; A[2][1]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x188]
    LDA r8                  ; A[2][2]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x190] = &B_buffer
    LDA r9                  ; B[0][0]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x198]
    LDA r10                 ; B[0][1]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1A0]
    LDA r11                 ; B[0][2]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1A8]
    LDA r12                 ; B[1][0]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1B0]
    LDA r13                 ; B[1][1]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1B8]
    LDA r14                 ; B[1][2]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1C0]
    LDA r15                 ; B[2][0]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1C8]
    LDA r16                 ; B[2][1]
    WMD r21
    LDA r21
    ADDI #8
    STA r21                 ; -> ram[0x1D0]
    LDA r17                 ; B[2][2]
    WMD r21

; A label, then the grid it labels. Each routine takes its argument in a
; register -- r21 a string address for print_str, r18 a RAM base for
; print_matrix -- because ACC already has two jobs at a call site: JTA takes its
; target from it and then overwrites it with the return address. So a call here
; is six instructions: two to set the argument, two to set the return address,
; the target, and JTA.
;
; The `LDI #ret / STA r22` pair is now redundant, since JTA hands the callee the
; same address in ACC, but only a caller can see the saving: the callee's first
; instruction clobbers ACC, so it would have to open with `STA r22` instead. Six
; call sites would lose two instructions each and the two routines would gain one
; per entry -- a net six instructions across the whole print phase, not enough to
; be worth re-deriving the step counts and the dump this file documents to the
; instruction. README.md has the general rule: a link pays in proportion to call
; sites per routine.
;
; CAL/RET (and JLP/JLR) exist now and would be *cheaper* here -- `LDI #print_str;
; STA r31; CAL r31` is three instructions against the four above, and `RET` is one
; against `LDA r22; JTA`'s two. Two things keep this file on the JTA link anyway:
; every converted site and entry changes the step counts and the register dump the
; header documents, and the engine's 27 invocations would each pay a stack write
; and read, which is the one thing a register-held link does not cost.
    LDI #label_a
    STA r21                 ; argument: the string
    LDI #ret_label_a
    STA r22                 ; return address
    LDI #print_str
    JTA
ret_label_a:
    LDA r23
    ADDI #0x148
    STA r18                 ; r18 = &A_buffer
    LDI #ret_grid_a
    STA r22
    LDI #print_matrix
    JTA                     ; print_matrix(&A_buffer)
ret_grid_a:
    LDI #label_b
    STA r21
    LDI #ret_label_b
    STA r22
    LDI #print_str
    JTA
ret_label_b:
    LDA r23
    ADDI #0x190
    STA r18                 ; r18 = &B_buffer
    LDI #ret_grid_b
    STA r22
    LDI #print_matrix
    JTA
ret_grid_b:
    LDI #label_c
    STA r21
    LDI #ret_label_c
    STA r22
    LDI #print_str
    JTA
ret_label_c:
    LDA r23
    ADDI #0x100
    STA r18                 ; r18 = &C[0], where RUN left the product
    LDI #ret_grid_c
    STA r22
    LDI #print_matrix
    JTA
ret_grid_c:

; --- 5. Copy C back into the register file ------------------------------
; Only so `cargo run` can show the result in the dump as well: main prints
; registers, and the multiply had to store into RAM because a runtime driver
; cannot name a destination register. 9 loads, again unrolled, for the same
; reason. r23 is untouched by the print phase precisely so this can start here.
    LDA r23
    ADDI #0x100
    STA r27                 ; r27 = &C[0] in RAM
    RMD r27
    STA r18                 ; C[0][0]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r19                 ; C[0][1]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r20                 ; C[0][2]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r21                 ; C[1][0]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r22                 ; C[1][1]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r23                 ; C[1][2]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r24                 ; C[2][0]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r25                 ; C[2][1]
    LDA r27
    ADDI #8
    STA r27
    RMD r27
    STA r26                 ; C[2][2]

    HLT

; --- print_str: a NUL-terminated ROM string, one byte per WMB -----------
; r21 = string address on entry, r22 = return address. RMB walks the string
; byte by byte, the trailing 0 ends it -- the loop from stdout.asm, wrapped so
; three labels cost three call sites instead of three copies.
print_str:
ps_loop:
    RMB r21                 ; ACC = string[cursor]
    JEZ ps_done             ; the 0 terminator
    WMB r30                 ; one byte at device offset 0
    LDA r21
    ADDI #1
    STA r21
    JMP ps_loop
ps_done:
    LDA r22
    JTA

; --- print_matrix: nine doubles as a 3x3 grid of decimals ----------------
; r18 = base address in RAM, r22 = return address, and it calls nothing, so
; r22 survives the whole grid. Values are printed unpadded, one space between
; columns and a newline per row, then a blank line to separate the grids.
;
; Decimal without a decimal-to-string helper: divide by 10 twice. The first
; DIV leaves units in the divisor register (DIV puts the remainder in Rs1, one
; of the four instructions that write a register other than ACC), the second
; leaves tens there and the hundreds digit in ACC -- all this needs, since the
; largest value here is 138. A leading zero is dropped by testing, never
; printed: hundreds are skipped when zero, tens are skipped only when hundreds
; were skipped too, units always print, which is what keeps a lone 0 as "0".
print_matrix:
    LDI #9
    STA r19                 ; 9 values
    LDI #3
    STA r20                 ; 3 to a row
pm_element:
    RMD r18                 ; ACC = the next value, 8 bytes on
    STA r24                 ; r24 = v
    LDI #10
    STA r26                 ; divisor 10, fresh -- DIV overwrites it
    LDA r24
    DIV r26                 ; ACC = v / 10, r26 = v % 10 = units
    STA r25                 ; r25 = everything but the units digit
    LDA r26
    STA r24                 ; r24 = units digit
    LDI #10
    STA r26
    LDA r25
    DIV r26                 ; ACC = v / 100 = hundreds, r26 = tens
    JEZ pm_no_hundreds      ; 0..99: there is no hundreds digit to print
    ADDI #48                ; '0'
    WMB r30
    LDA r26                 ; tens, now significant
    ADDI #48
    WMB r30
    JMP pm_units
pm_no_hundreds:
    LDA r26
    JEZ pm_units            ; 0..9: only the units digit is left
    ADDI #48
    WMB r30
pm_units:
    LDA r24
    ADDI #48                ; '0' + digit
    WMB r30
    LDA r20                 ; last column of the row?
    SUBI #1
    STA r20
    JNZ pm_space
    LDI #3
    STA r20
    LDI #10                 ; newline
    WMB r30
    JMP pm_next
pm_space:
    LDI #32                 ; column separator
    WMB r30
pm_next:
    LDA r18
    ADDI #8
    STA r18                 ; next double
    LDA r19
    SUBI #1
    STA r19
    JNZ pm_element
    LDI #10                 ; blank line between grids
    WMB r30
    LDA r22
    JTA

; --- the term engine: staged into RAM and patched there ------------------
; Never runs where it is assembled. Its two LDA fields are the patch points;
; every other register id in it is fixed. The last two instructions are the
; return path: LDA r22 / JTA, because a relative jump cannot leave region
; 0x01 for region 0x00 -- the offset is 24-bit words, about +-32 MiB, and the
; regions are 2^56 apart.
#align 32
term_engine:
term_engine_a:
    LDA r0                  ; patched: A element, field starts at 0
    STA r27                 ; the B copy that MUL will destroy
term_engine_b:
    LDA r9                  ; patched: B element, field starts at 9
    MUL r27
    ADD r28
    STA r28                 ; sum += A*B
    LDA r22                 ; the return address the driver handed over
    JTA
term_engine_end:

; --- the matrices, as data ----------------------------------------------
; A then B, row-major, 9 doubles each = 144 bytes. `#d64` emits
; most-significant byte first and the VM reads little-endian, so every value
; is wrapped in $le(), like the instruction words in artisa.inc. The `64
; suffix gives each literal a width for #d64 to check against.
;
; #align counts bits, so 64 bits = 8 bytes: RMD reads 8 bytes at a time and
; a blob that starts off an 8-byte boundary would hand back two half-elements.
#align 64
matrices:
    ; A = 1 2 3 / 4 5 6 / 7 8 9
    #d64 $le(1`64)
    #d64 $le(2`64)
    #d64 $le(3`64)
    #d64 $le(4`64)
    #d64 $le(5`64)
    #d64 $le(6`64)
    #d64 $le(7`64)
    #d64 $le(8`64)
    #d64 $le(9`64)
matrices_b:
    ; B = 9 8 7 / 6 5 4 / 3 2 1
    #d64 $le(9`64)
    #d64 $le(8`64)
    #d64 $le(7`64)
    #d64 $le(6`64)
    #d64 $le(5`64)
    #d64 $le(4`64)
    #d64 $le(3`64)
    #d64 $le(2`64)
    #d64 $le(1`64)
matrices_end:

; --- the three headings the print phase emits ---------------------------
; Byte data with no alignment rule: print_str reads it with RMB, one byte at
; a time, and stops at the 0. Data after HLT is never fetched.
label_a:
    #d "A ="
    #d8 10, 0
label_b:
    #d "B ="
    #d8 10, 0
label_c:
    #d "C ="
    #d8 10, 0

; --- layout invariants the runtime addresses depend on -------------------
; The driver addresses the patch points as ram[0] and ram[8] and reads the
; blob at matrices + 8*k. Reorder the engine or insert an element into the
; blob and these fail at assembly time instead of silently patching the wrong
; word -- with one exception: nothing catches a *value* changed in the blob,
; the program would just multiply different matrices.
#assert(term_engine_end - term_engine == 32)   ; 8 words staged into RAM
#assert(term_engine_a - term_engine == 0)      ; patch address ram[0]
#assert(term_engine_b - term_engine == 8)      ; patch address ram[8]
#assert(matrices % 8 == 0)                     ; RMD alignment
#assert(matrices_b - matrices == 72)           ; 9 doubles of A
#assert(matrices_end - matrices == 144)        ; A then B, 18 doubles
