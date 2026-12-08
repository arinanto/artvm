; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0
;
; C = A * B for two 3x3 matrices. A and B are doubles in a ROM blob, the
; product goes to RAM, and all three grids are printed to the StdoutDevice.
;
; This is the current-ISA port of the older version of this file, and most of
; the port is a deletion. That version ran the multiply as self-modifying
; code, because nothing in the ISA could loop over the register file:
;
;   * it copied an 8-word term engine out of ROM into RAM with a loop, since
;     Memory::write refuses region 0x00 and only RAM can be patched;
;   * it then patched that engine's two `LDA rN` register fields 27 times,
;     each patch built as +-(delta << 19) on the instruction word, because a
;     register id is baked into the word and a counter cannot spell "the next
;     register". All of that to get A and B into r0..r17 and then walk them.
;
; None of it is needed now. The memory operand carries its own writeback, so
; one word is a load *and* a pointer bump -- `RMD [r8], #8` -- which means a
; loop can walk the operands where they lie in ROM. The register file never
; has to be indexed, so the reason to patch anything goes with it: nothing is
; staged, nothing is patched, and the phase that computes the product costs
; 473 instructions instead of 956.
;
; The other two workarounds went the same way. The old calls were JTA, which
; took its target from ACC and left the return address in ACC, so every call
; site had to park the link in a register and no argument could ride in the
; accumulator; JLW/JLR put the link in LR and touch ACC not at all, so
; print_str and the matrix printer take their argument in ACC and only the
; routines that call something save a link. And the old printer spilled A and
; B into RAM so three buffers lined up for one loop; RMD reads ROM as readily
; as RAM, so A and B are printed where they lie and only C is in RAM, because
; a store has to be.
;
; ISA features this file exercises:
;   JLW / RTL     relative call and return, the link in LR      (print_str,
;                 print_u64, print_row -- three sites in main, then one
;                 inside print_row and one inside print_matrix)
;   JLR           a call to a target held in a register          (print_matrix,
;                 three times, with the argument in ACC, which JLR leaves
;                 alone)
;   WLR / RLR     a frame in memory: pre-index push, post-index pop
;                 (print_matrix, which calls a non-leaf)
;   SLR / LLR     the link parked in a register instead        (print_row,
;                 which calls a leaf)
;   post-index    `RMD [r8], #8`, `RMD [r9], #24`, `WMD [r2], #8`,
;                 `RMB [r8], #1`, `RMB [r10], #1` -- the walk in one word
;   pre-index     `WMB [r10, #-1]!` -- a byte stack that grows down
;   ZERO, MUL     the sum and the product (high half discarded)
;   DIV           the decimal digits: quotient in ACC, remainder in Rs1
;
; Not exercised, because a 3x3 multiply has no use for them: JTR (a computed
; jump with no link -- nothing here jumps anywhere it was not handed), LPC
; (position independence, and this image is loaded at 0), and NOP (nothing is
; patched out of the stream). call.asm is the example for those.
;
; Assemble:  customasm asm/examples/matmul.asm     (writes .bin alongside)
; Run:       cargo run --release -- asm/examples/matmul.bin
;
; Image layout, 775 bytes: main and four routines, then the data.
;
;   0x000 .. 0x16B   main: setup, multiply, the print calls, copy-back,
;                    and the HLT at 0x168 that every path ends on
;   0x16C .. 0x183   print_str      leaf
;   0x184 .. 0x1DF   print_u64      leaf
;   0x1E0 .. 0x223   print_row      calls a leaf, so the link stays in r15
;   0x224 .. 0x267   print_matrix   calls a non-leaf, so the link goes to RAM
;   0x268 .. 0x2F7   matrices: A then B, 18 little-endian doubles
;   0x2F8 .. 0x306   label_a, label_b, label_c: "X =\n\0", 5 bytes each
;
; Register map. Row-major throughout: X[i][j] is at base + 8*(3*i + j).
;
;   r0  A row base; ends three rows of 24 bytes on, i.e. on &B[0][0]
;   r1  B column base      r2  C write pointer in RAM
;   r3  k counter          r4  j counter        r5  i counter
;   r6  the multiplicand MUL destroys (it gets the high half back)
;   r7  the running sum
;   r8  A walk pointer, then print_str's cursor
;   r9  print_u64's quotient, thrown away each round
;   r10 print_u64's digit stack pointer, ends on the stack top
;   r11 print_u64's divisor, 10
;   r12 print_u64's stack top, &ram[0x200]
;   r13 print_u64's argument, parked while ACC builds the stack top
;   r14 print_row's element pointer    r15 print_row's saved link
;   r16 print_row's column counter
;   r17 &B[0][0] during the multiply, then print_matrix's row pointer
;   r18..r26  C, written by the copy-back at the end (nothing else uses them)
;   r27 the JLR target, &print_matrix
;   r28 56, the region shift           r29 &ram[0]
;   r30 the StdoutDevice character register, 0x0200_0000_0000_0000
;   r31 the stack pointer: this program never assigns it, and the one frame it
;       pushes is popped, so it still holds the value Cpu::new gave it
;
; Each C[i][j] is sum over k of A[i][k] * B[k][j]:
;
;   C = 1*9+2*6+3*3  1*8+2*5+3*2  1*7+2*4+3*1      30   24   18
;       4*9+5*6+6*3  4*8+5*5+6*2  4*7+5*4+6*1   =  84   69   54
;       7*9+8*6+9*3  7*8+8*5+9*2  7*7+8*4+9*1     138  114   90
;
; Expected stdout, in this order, before the dump. A blank line follows every
; grid, the last one included.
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
; Expected CPU state after HLT, i.e. exactly what `cargo run` prints. The dump
; is hex (0x plus 16 digits); the decimal column is orientation only.
;
;   PC  = 0x0000016c (364)  one word past HLT: every instruction falls through
;   LR  = 0x0000000000000000  no link pending: each RTL spent its own
;   ACC = 0x000000000000005a                   90   the last copy-back load
;
;   R0  = 0x00000000000002b0   &B[0][0]: the A row base, 3 x 24 bytes on
;   R1  = 0x00000000000002c8   B column base, 3 x 8 past the last row start
;   R2  = 0x0100000000000148   one past C in RAM
;   R3  = 0x0000000000000000   0   k counter, run out
;   R4  = 0x0000000000000000   0   j counter, run out
;   R5  = 0x0000000000000000   0   i counter, run out
;   R6  = 0x0000000000000000   0   MUL's high half of the last product
;   R7  = 0x000000000000005a  90   the sum of the last element
;   R8  = 0x0000000000000307       print_str's cursor, one past label_c's
;                                  terminator, i.e. one past the image
;   R9  = 0x0000000000000000   0   print_u64's quotient, 0 when it stopped
;   R10 = 0x0100000000000200       the digit stack pointer, back on its top
;   R11 = 0x000000000000000a  10   print_u64's divisor
;   R12 = 0x0100000000000200       the digit stack top, &ram[0x200]
;   R13 = 0x000000000000005a  90   the last value print_u64 printed
;   R14 = 0x0100000000000148       print_row's pointer, one past the last value
;   R15 = 0x000000000000023c       the last saved link: the word after the
;                                  `JLW print_row` inside print_matrix
;   R16 = 0x0000000000000000   0   print_row's column counter, run out
;   R17 = 0x0100000000000148       print_matrix's row pointer, likewise past C
;   R18 = 0x000000000000001e  30   C[0][0]
;   R19 = 0x0000000000000018  24   C[0][1]  (the copy-back overwrote the row
;   R20 = 0x0000000000000012  18   C[0][2]   counter print_matrix left in r19)
;   R21 = 0x0000000000000054  84   C[1][0]
;   R22 = 0x0000000000000045  69   C[1][1]
;   R23 = 0x0000000000000036  54   C[1][2]
;   R24 = 0x000000000000008a 138   C[2][0]
;   R25 = 0x0000000000000072 114   C[2][1]
;   R26 = 0x000000000000005a  90   C[2][2]
;   R27 = 0x0000000000000224       &print_matrix, the register JLR jumps through
;   R28 = 0x0000000000000038  56   the region shift
;   R29 = 0x0100000000000000       &ram[0]
;   R30 = 0x0200000000000000       the device's character register
;   R31 = 0x0100000010000000       one past the end of RAM: the empty-stack
;                                  mark, which the frame left where it found it
;
; The run executes 1737 instructions. 473 of them are the setup and the
; multiply, measured by bisecting Cpu::run's budget with a HLT planted just
; past row_loop; the remaining 1264 are the three headings, the 27 numbers and
; the nine-element copy-back. The previous version of this file took 2121 by
; its own measurements, 956 of them before the printing.

#include "../artisa.inc"

start:
    ; --- 0. setup: the RAM tag, the C pointer, the stdout port -------------
    ; No 24-bit immediate can hold 0x0100_0000_0000_0000, so the tag is
    ; shifted into place: 1 << 56. r28 keeps the count for both shifts here,
    ; and r29 keeps the base, which the print phase needs again for its digit
    ; buffer. r31 is left alone: it arrives one past the end of RAM and is the
    ; stack pointer print_matrix builds its frame on.
    LDI #56
    STA r28                 ; r28 = 56, the region shift, reused below
    LDI #1
    SHL r28                 ; ACC = 1 << 56 = &ram[0]
    STA r29                 ; r29 = &ram[0]
    ADDI #0x100
    STA r2                  ; r2 = &C[0] in RAM

    LDI #2
    SHL r28                 ; ACC = 2 << 56 = 0x0200_0000_0000_0000
    STA r30                 ; r30 = the StdoutDevice character register

; --- 1. Multiply --------------------------------------------------------
; A and B stay in ROM and are read where they lie. Nothing is staged into
; RAM and no instruction word is patched: the memory operand moves its own
; address register, so a loop can walk the operands even though it cannot
; name a register.
;
; The walk, for the term A[i][k] * B[k][j]:
;   A is row-major, so the three A elements of a row are 8 bytes apart:
;   `RMD [r8], #8` walks one row.
;   B is row-major too, and its elements in a *column* are a whole row
;   apart: 3 doubles = 24 bytes, so `RMD [r9], #24` walks one column.
; B for the next column starts 8 bytes further on, and A for the next row
; starts 24 bytes further on, which is all the loop bookkeeping there is.
;
; Register map for this phase:
;   r0  A row base       r1  B column base    r2  C write pointer
;   r3  k counter        r4  j counter        r5  i counter
;   r6  a temp (also MUL's high half)         r7  the running sum
;   r8  A walking pointer                     r9  B walking pointer
;   r17 the B base, to restart a row. It cannot live in r9..r13, which is
;       where print_u64 does its work: this base is still needed after the
;       print phase has run, at the call site that prints B.
    LDI #matrices
    STA r0                  ; r0 = &A[0][0]
    LDI #matrices_b
    STA r17                 ; r17 = &B[0][0]

    LDI #3
    STA r5                  ; 3 rows to go
row_loop:
    LDA r17
    STA r1                  ; every row starts at column 0 of B
    LDI #3
    STA r4                  ; 3 columns to go
element_loop:
    LDA r0
    STA r8                  ; the A walk restarts at the row base
    LDA r1
    STA r9                  ; the B walk restarts at the column base
    LDI #3
    STA r3                  ; 3 terms to go
    ZERO
    STA r7                  ; sum = 0
k_loop:
    RMD [r8], #8            ; ACC = A[i][k], then r8 += 8
    STA r6                  ; the multiplicand MUL is about to destroy
    RMD [r9], #24           ; ACC = B[k][j], then r9 += 24
    MUL r6                  ; ACC = low product, r6 = high (0 here)
    ADD r7
    STA r7                  ; sum += A*B
    LDA r3
    SUBI #1
    STA r3
    JNZ k_loop              ; three terms done
    LDA r7
    WMD [r2], #8            ; C[i][j] -> RAM, then r2 += 8
    LDA r1
    ADDI #8
    STA r1                  ; next column of B
    LDA r4
    SUBI #1
    STA r4
    JNZ element_loop
    LDA r0
    ADDI #24
    STA r0                  ; next row of A
    LDA r5
    SUBI #1
    STA r5
    JNZ row_loop

; --- 2. Print A, B and C ------------------------------------------------
; print_str takes the string address in ACC and print_matrix the matrix base,
; because JLW and JLR put the link in LR and never touch ACC -- an argument
; rides in on the accumulator and no register has to be reserved for it.
;
; print_matrix is called with JLR, so its target arrives in a register rather
; than in the instruction: same link in LR, same RTL return, one extra store
; to set r27 up. A and B are printed straight out of ROM, which RMD reads as
; happily as RAM, so nothing has to be spilled -- and r17, the B base, is read
; after two grids have been through print_u64, which is why it sits above that
; routine's scratch registers.
    LDI #label_a
    JLW print_str           ; ACC = "A =" on entry, LR = the word after
    LDI #print_matrix
    STA r27                 ; the target of the three calls below
    LDI #matrices
    JLR r27                 ; print_matrix(&A[0])

    LDI #label_b
    JLW print_str
    LDA r17
    JLR r27                 ; print_matrix(&B[0])

    LDI #label_c
    JLW print_str
    LDA r29
    ADDI #0x100
    JLR r27                 ; print_matrix(&C[0]), the one in RAM

; --- 3. Copy C back into the register file ------------------------------
; Only so the dump main prints after HLT shows the answer too. RMD moves the
; pointer, so each element is a load and a store and nothing else.
    LDA r29
    ADDI #0x100
    STA r2                  ; r2 = &C[0] again; the multiply left it at &C[9]
    RMD [r2], #8
    STA r18                 ; C[0][0] = 30
    RMD [r2], #8
    STA r19                 ; C[0][1] = 24
    RMD [r2], #8
    STA r20                 ; C[0][2] = 18
    RMD [r2], #8
    STA r21                 ; C[1][0] = 84
    RMD [r2], #8
    STA r22                 ; C[1][1] = 69
    RMD [r2], #8
    STA r23                 ; C[1][2] = 54
    RMD [r2], #8
    STA r24                 ; C[2][0] = 138
    RMD [r2], #8
    STA r25                 ; C[2][1] = 114
    RMD [r2], #8
    STA r26                 ; C[2][2] = 90

    HLT

; --- print_str: a NUL-terminated string from ROM, one byte per WMB -------
; ACC = the string address on entry. Leaf routine: it calls nothing, so its
; link sits in LR for the whole loop and RTL spends it at the end. RMB's
; post-increment is the cursor, and ACC is free to hold the character because
; the pointer lives in r8.
print_str:
    STA r8                  ; r8 = the cursor
ps_loop:
    RMB [r8], #1            ; ACC = string[cursor], then r8 += 1
    JEZ ps_done             ; the 0 terminator
    WMB r30                 ; one byte at device offset 0
    JMP ps_loop
ps_done:
    RTL

; --- print_u64: ACC as decimal, unpadded ---------------------------------
; Leaf routine. There is no decimal-to-string instruction, so the digits are
; produced by repeated DIV by 10 and pushed onto a byte stack in RAM that
; grows *down*: the pre-indexed `WMB [r10, #-1]!` moves the pointer and then
; stores, which is why the digits come out in reading order when the second
; loop walks them back up with `RMB [r10], #1`. The digits land in RAM rather
; than in registers because a loop can index memory and cannot index r9..r28.
;
; DIV leaves the quotient in ACC and the remainder in its operand, so one
; register is the divisor on the way in and the digit on the way out; the
; quotient is parked in r9 for the length of the push. The stack top is
; r29 + 0x200, well clear of C at 0x100: a u64 is at most 20 digits, so the
; deepest push reaches 0x1EC and the two buffers cannot meet. A value of 0
; pushes one '0' and the loop ends on the quotient, not on a special case.
print_u64:
    STA r13                 ; park the argument: the setup below needs ACC
    LDA r29
    ADDI #0x200
    STA r12                 ; r12 = one past the digit stack
    STA r10                 ; r10 = the write pointer, grows down
    LDI #10
    STA r11                 ; r11 = the divisor, reloaded at the end of each round
    LDA r13
pu_push:
    DIV r11                 ; ACC = v / 10, r11 = v % 10
    STA r9                  ; r9 = the quotient (r11 is the digit now)
    LDA r11
    ADDI #48                ; '0' + digit
    WMB [r10, #-1]!         ; push: r10 -= 1, then store at r10
    LDI #10
    STA r11                 ; divisor back: DIV spent it on the remainder
    LDA r9
    JNZ pu_push             ; keep dividing until the quotient is 0
pu_emit:
    RMB [r10], #1           ; ACC = next digit, then r10 += 1
    WMB r30
    LDA r10
    SUB r12                 ; 0 once the pointer reaches the stack top
    JNZ pu_emit
    RTL

; --- print_row: three values, a space between them, a newline after -----
; ACC = the row base on entry. This one calls print_u64, so it has a link of
; its own to protect, and it protects it *in a register*: SLR copies LR into
; r15 before the call and LLR copies it back afterwards, two instructions and
; no memory traffic. That is the shallow case -- the callee it calls is a
; leaf -- and a register is the cheap answer while one is spare. Note that
; print_u64 clobbers r9..r13, so the saved link has to live above those.
print_row:
    SLR r15                 ; r15 = LR; JLW below is about to overwrite LR
    STA r14                 ; r14 = the element pointer
    LDI #3
    STA r16                 ; 3 to a row
pr_element:
    RMD [r14], #8           ; ACC = the next value, then r14 += 8
    JLW print_u64           ; the value is the argument: JLW leaves ACC alone
    LDA r16
    SUBI #1
    STA r16
    JNZ pr_space
    LDI #10                 ; newline after the last column
    WMB r30
    LLR r15                 ; LR = the caller's link, back from the register
    RTL
pr_space:
    LDI #32                 ; column separator
    WMB r30
    JMP pr_element

; --- print_matrix: nine doubles as a 3x3 grid of decimals ---------------
; ACC = the base address on entry, in ROM or RAM -- the load does not care.
; Values are unpadded, one space inside a row, a newline after each row and a
; blank line after the grid.
;
; This one also calls a routine that is not a leaf, so it needs somewhere to
; keep its link too, and here it goes to *memory*: `WLR [r31, #-8]!` moves the
; stack pointer and stores LR in one instruction (pre: move, then store), and
; `RLR [r31], #8` loads it back and moves the pointer back (post: load, then
; move). Neither half touches ACC, so an argument rides through the middle of
; a frame. r31 starts one past the end of RAM, so the pre-index push is what
; makes the VM's own value a usable empty-stack mark.
;
; Either route would work for either routine here, so read the pair as a
; demonstration of the trade rather than as a rule being obeyed. A register
; costs one register for the whole body and no memory traffic; a frame costs
; two instructions and leaves the register file alone. The register route
; stops being available the moment the callee needs its own register for the
; same purpose, or the routine has none to spare -- which is the usual reason
; a real program ends up here, with r31.
;
; Register sets are disjoint by design, because two of these calls sit in the
; middle of a loop whose state has to survive them: print_matrix keeps r17
; and r19, print_row keeps r14..r16, and print_u64 uses r9..r13 and nothing
; else. Move a scratch register across those lines and a grid goes wrong in a
; way the first printed number usually shows.
print_matrix:
    WLR [r31, #-8]!         ; push: r31 -= 8, then mem[r31] = LR
    STA r17                 ; r17 = the row pointer
    LDI #3
    STA r19                 ; 3 rows to go
pm_row:
    LDA r17
    JLW print_row           ; ACC = this row's base
    LDA r17
    ADDI #24
    STA r17                 ; the next row is 3 doubles on
    LDA r19
    SUBI #1
    STA r19
    JNZ pm_row
    LDI #10                 ; blank line between grids
    WMB r30
    RLR [r31], #8           ; pop: LR = mem[r31], then r31 += 8
    RTL

; --- the matrices, as data ----------------------------------------------
; A then B, row-major, 9 doubles each = 144 bytes. `#d64` emits
; most-significant byte first and the VM reads little-endian, so every value
; is wrapped in $le(), like the instruction words in artisa.inc. The `64
; suffix gives each literal a width for #d64 to check against.
;
; #align counts bits, so 64 bits = 8 bytes: RMD reads 8 bytes at a time and a
; blob that starts off an 8-byte boundary would hand back two half-elements.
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
; Byte data with no alignment rule: print_str reads it with RMB, one byte at a
; time, and stops at the 0. Data after HLT is never fetched.
label_a:
    #d "A ="
    #d8 10, 0
label_b:
    #d "B ="
    #d8 10, 0
label_c:
    #d "C ="
    #d8 10, 0

; --- layout invariants the runtime addresses depend on ------------------
; The multiply walks by 8 and 24 from `matrices`, the print phase reads 9
; doubles from each base, and the digit stack sits at ram[0x200] while C ends
; at ram[0x148]. Reordering the blob or moving C breaks these at assembly
; time instead of silently multiplying something else.
;
; Only 8-alignment is asserted, and that is all the walks need: every address
; reached is base + 8*k, and the strides are 8 and 24 = 3*8, so a multiple of
; eight stays one. A `% 24` here would be asserting something the code does
; not use -- and it failed the first time it was written, because the blob
; follows 0x268 bytes of code rather than a multiple of 24.
#assert(matrices % 8 == 0)                     ; RMD alignment, A base
#assert(matrices_b % 8 == 0)                   ; RMD alignment, B base
#assert(matrices_b - matrices == 72)           ; 9 doubles of A
#assert(matrices_end - matrices == 144)        ; A then B, 18 doubles
#assert(0x100 + 72 <= 0x200)                   ; C fits below the digit stack
#assert(0x200 - 20 >= 0x100 + 72)              ; ... with room for 20 digits
