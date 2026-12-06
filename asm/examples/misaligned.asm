#include "../artisa.inc"
;
; One address, two widths: a store that lands and a store that traps.
;
; Memory::read and Memory::write check alignment before they dispatch on the
; region, against the width of the access: `addr & (LEN - 1)` must be 0, for
; LEN of 1, 2, 4 or 8. So "is this address aligned?" has no answer until you
; name the width, and every access path -- load, store, and instruction fetch,
; which is a 4-byte load through the same function -- is subject to it.
;
; Assemble:  customasm asm/examples/misaligned.asm    (writes .bin alongside)
; Run:       cargo run -- asm/examples/misaligned.bin
;
; This example is meant to fail. `run` promotes every Trap to
; VmError::UnrecoverableExecutionError because no handler table exists yet, so
; the run stops at the bad store: main prints the state dump on stdout, the
; reason on stderr, and exits 1.
;
; Read the PC in the dump: it is the address of the trapping instruction
; itself, not the one after it. `run` advances PC only after a step returns
; Ok, and this step returned Err, so the CPU is parked on the store it
; refused. `Halted: false` for the same reason -- HLT is never reached, so the
; dump looks like a crash rather than a result.
;
; Image layout: 13 words, 52 bytes. Code and the HLT are the only contents,
; there is no data here, so nothing depends on alignment at assembly time --
; the misalignment is a runtime address, built from the region tag.
;
;   0x000 .. 0x02B   twelve instructions
;   0x02C            WMD: the instruction that traps
;   0x030            HLT: never reached, which is why PC is not 0x034
;   0x034            end of image (52 bytes)
;
; Expected CPU state when the run dies, i.e. exactly what `cargo run` prints.
; The dump is hex (0x plus 16 digits); every register not listed is 0.
;
;   PC  = 0x0000002c (44)   the WMD below, not the HLT after it
;   ACC = 0x0000000000005678  the value it was about to store
;
;   R1  = 0x0100000000000000  &ram[0]: aligned for every width
;   R2  = 0x0100000000000004  &ram[4]: aligned for 4 bytes, not for 8
;   R31 = 0x0000000000000038 (56)  region shift: RAM's tag lives in bit 56
;
;   stderr: VM Error -> Unrecoverable execution error: MisalignedAccess
;
; Why the two word stores pass and the double does not, at addresses that
; differ by four bytes:
;
;   width   instructions   mask   ram[0]  ram[1]  ram[2]  ram[4]
;   1 byte  RMB/WMB          0     ok      ok      ok      ok
;   2 bytes RMH/WMH          1     ok      trap    ok      ok
;   4 bytes RMW/WMW          3     ok      trap    trap    ok
;   8 bytes RMD/WMD          7     ok      trap    trap    trap
;
; The mask is LEN - 1 because an offset can only be a multiple of the width
; if its low log2(LEN) bits are clear. A byte op therefore never traps: its
; mask is 0 and `addr & 0` is always 0, which is also why WMB needs no
; alignment ritual anywhere in these examples.
;
; Region tag and offset travel in one u64, but the tag sits in bits 63..56 and
; the mask only looks at the low three, so the region never affects the
; verdict: what alignment checks is the offset, and nothing else.

; --- build &ram[0] and &ram[4] ------------------------------------------
; No 24-bit immediate reaches 0x0100_0000_0000_0000, so the tag is shifted
; into place: 1 << 56. Same three instructions the matmul example stages its
; engine with.
    LDI #56
    STA r31                 ; r31 = 56, the region shift
    LDI #1
    SHL r31                 ; ACC = 0x0100_0000_0000_0000 = &ram[0]
    STA r1                  ; r1 = &ram[0]
    ADDI #4
    STA r2                  ; r2 = &ram[4]

; --- two stores that satisfy their width's mask -------------------------
; ram[0] and ram[4] are both multiples of 4, so a 4-byte store is legal at
; either. These run; the trap below is the third store, not the first two.
    LDI #0x1234
    WMW r1                  ; ram[0..4] = 0x00001234, aligned for a word
    LDI #0x5678
    WMW r2                  ; ram[4..8] = 0x00005678, same address, same width

; --- the store that does not -------------------------------------------------
; Same address as the line above, one width larger. 4 & 7 != 0, so this traps
; before the region is even considered -- before RAM is touched, and before
; any bounds check. ACC still holds 0x5678, which is why the dump shows the
; value that never arrived.
    WMD r2                  ; ram[4..12] as a double: MisalignedAccess

    HLT

; --- other cases, and the one-line edit that reaches each --------------------
;
; Swap the `WMD r2` above for one of these. Every one of them is a single
; instruction word, so the surrounding addresses -- and the fact that the run
; stops here -- do not change.
;
;   RMD r2      the load side. read() checks the same mask, so this traps with
;               the identical MisalignedAccess, and ACC keeps 0x5678 because a
;               trapped load never reaches the ACC update.
;   WMW r2      no trap: 4 & 3 == 0. The store runs, then HLT, so the dump
;               shows Halted: true at PC = 0x00000034, one word past the HLT.
;   WMH r2      no trap: 4 & 1 == 0. Half-word stores only care about bit 0.
;   WMB r2      no trap: the mask is 0. A byte store cannot be misaligned.
;   WMD r1      no trap: &ram[0] is a multiple of 8, so this writes ram[0..8]
;               over both word stores and then HLTs.
;
; Two more worth knowing, both of which need extra setup rather than a swap:
;
;   * A misaligned store to ROM traps MisalignedAccess, not BusFault. The
;     alignment check runs first, so the region never gets a say -- the error
;     names the width problem even though the region problem is also real.
;     r3 = a label + 4, then WMD r3, shows it.
;   * A jump to a non-multiple of 4 traps MisalignedAccess at the fetch, not
;     at the jump. Fetching is a 4-byte read through the same function, so
;     JTA to a label + 2 is accepted by JTA (it validates nothing) and then
;     fails on the next step, with PC on the misaligned target and ACC already
;     holding the link JTA wrote -- the branch is committed, and the link with
;     it, before anything looks at where it landed. This is the one place where
;     the "unaligned access" policy reaches further than RM*/WM*.
