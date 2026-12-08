; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0

; --- Arinanto Toy ISA (ArtISA) ---
; Inspired by TIS-100 and RISC
;
; Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
; Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
; Instructions are 32-bit wide:
;     8-bit Opcode, 24-bit Immediate                    (I-Type)
;     8-bit Opcode, 5-bit Rs1, 19-bit Unused            (R-Type)
;     8-bit Opcode, 5-bit Rs1, 1-bit pre/post, 18-bit imm  (memory ops, LR ops)
;
; Machine state is ACC, r0..r31, PC and LR. There is no SP register and no
; push/pop: r31 is a stack pointer *by convention* only, because Cpu::new seeds
; it with the top of RAM, and a stack is something a program builds out of r31
; and the memory ops below. LR is likewise a single slot with no stack behind
; it, so a routine entered through it that calls again has to save it itself.
;
; This file is customasm's copy of the opcode table in src/instruction.rs: same
; mnemonics, same opcodes, same encoding. When one side changes, the other
; changes with it -- Instruction::decode() is the referee, and a mismatch turns
; into a Trap::IllegalInstruction rather than a wrong answer.
;
; README.md, next to this file, is the prose half of it: encoding, semantics,
; memory model, control flow and the assembler's own traps, written for whoever
; has to write or port assembly for this machine.
;
; `@` concatenates bit fields left to right, so each rule reads as
; opcode-then-operand, the same order as the encoding table in instruction.rs.
; Every word is wrapped in $le() because the VM fetches little-endian
; (u32::from_le_bytes in Memory::read_word) while `@` packs most-significant
; byte first.

; Image bank: 8 bits per output unit, output starts at byte 0. The VM copies
; the whole file into the start of ROM (region 0x00), so a label here is a
; plain byte offset and doubles as a pointer value -- `LDI #label` loads an
; address, which is what JTR/JLR, RLR/WLR and the memory ops consume.
#bankdef rom {
    #bits 8
    #outp 0
}

; Register operand r0..r31. `u5` is the 5-bit field Instruction::decode_r() masks
; out with 0x1F; r32 and above fail at assembly time instead of decoding to a
; garbage register index at runtime.
#subruledef reg {
    r{n: u5} => n`5
}

; The memory operand: Rs1, optionally addressed through brackets, plus a signed
; 18-bit byte count the register is adjusted by. Instruction::decode_ri() splits
; the 24-bit field into three pieces -- bits 23..19 the register, bit 18 the
; pre/post flag, bits 17..0 the immediate, sign-extended to 64 bits on decode.
;
; Four spellings, in the ARM64 shape, because the register moves and the reader
; should be able to see where:
;
;     RMD r21              post, imm 0   (the alias: same word as the next line)
;     RMD [r21]            post, imm 0
;     RMD [r21], #8        post: access at r21, then r21 += 8
;     RMD [r21, #-8]!      pre:  r21 -= 8, then access at r21
;
; The `!` is the writeback marker, spelled and placed the way `[sp, #-16]!` and
; `[sp], #16` are in ARM64, and it is not encoded anywhere: it is what selects
; the flag bit. Post is the default, so the trailing-comma form needs no marker.
;
; The bare `RMD r21` alias is there for two reasons. One, with no pointer motion
; in the source it is the terse form. Two, every memory op written before the
; flag existed keeps assembling unchanged: post with an immediate of 0 is
; all-zero bits below the register, which is exactly the word those sources
; always had.
;
; So `RMD r21`, `RMD [r21]` and `RMD [r21], #0` are one word. `RMD [r21, #0]!`
; is a *different* word -- the flag is set -- that behaves identically, because an
; adjustment of 0 does nothing on either side. Allowed, never worth writing.
;
; Four entries because customasm matches patterns and has no optional operands.
; Only the opcodes that decode this field through decode_ri() take `memop`;
; JTR/JLR/LLR/SLR take a bare `reg`, so a stray immediate there is a match error
; instead of a field the VM would silently ignore.
;
; The window is -131,072 .. 131,071 (-0x20000 .. 0x1FFFF), what a signed 18-bit
; field holds. customasm's `i18` is looser than that in the same way `i24` is: it
; takes any 18-bit pattern up to 0x3FFFF, so `#-1` and `#0x3FFFF` assemble to one
; word, and `#0x20000` silently becomes -131,072. The `$assert` closes that hole;
; it is the one place here where the assembler is stricter than its operand type,
; and deliberately, because an immediate that silently flips sign is worth a line
; of error message.
#subruledef memop {
    {rs1: reg} => (rs1 << 19)
    [{rs1: reg}] => (rs1 << 19)
    [{rs1: reg}], #{imm: i18} => {
        $assert(imm >= -0x20000 && imm <= 0x1FFFF)
        (rs1 << 19) | (imm & 0x3FFFF)
    }
    [{rs1: reg}, #{imm: i18}]! => {
        $assert(imm >= -0x20000 && imm <= 0x1FFFF)
        (rs1 << 19) | 0x40000 | (imm & 0x3FFFF)
    }
}

#ruledef {
    ; --- I-Type (8-bit Opcode, 24-bit Immediate) ---
    ; The immediate is signed, -8,388,608 .. 8,388,607, and the VM sign-extends
    ; bits 23..0 on decode. customasm's `i24` is looser than the instruction is:
    ; it accepts any 24-bit pattern, -8,388,608 .. 16,777,215, so `LDI #0xFFFFFF`
    ; emits the same word as `LDI #-1` and the VM sees -1, not 16,777,215. Only
    ; above 0xFFFFFF (or below -8,388,608) is a literal an assembly error, so an
    ; over-eager positive constant is not caught for you -- write negatives as
    ; negatives. A 64-bit constant therefore needs several instructions (there is
    ; no pseudo-instruction for it yet).
    LDI #{imm: i24}  => $le(0x01`8 @ imm`24)
    ADDI #{imm: i24} => $le(0x02`8 @ imm`24)
    SUBI #{imm: i24} => $le(0x03`8 @ imm`24)
    MULI #{imm: i24} => $le(0x04`8 @ imm`24)
    DIVI #{imm: i24} => $le(0x05`8 @ imm`24)

    ; --- Relative Word Jumps (target byte offset divided by 4) ---
    ; The VM reads this immediate as a word offset and multiplies it by four
    ; (Cpu::jump_relative_if), while a label here is a byte address, so the
    ; assembler divides by four. `$` is the address of the jump instruction
    ; itself, and the VM uses that same base: while a jump executes, its PC
    ; still holds the jump's own address, so the offset needs no extra bias on
    ; either side. The assertion is documentation as much as a check: the field
    ; counts *words*, so -8,388,608 .. 8,388,607 of them, which is about +-32 MiB
    ; of reach. Nothing checks that `target - $` is a multiple of 4, and the
    ; division truncates, so an unaligned label silently assembles a jump into
    ; the middle of a word -- which the next fetch then traps on. Keep code
    ; word-aligned.
    ;
    ; JLW takes the same offset and links: before branching it writes PC + 4,
    ; the address of the word after itself, into LR. So `JLW routine` / `RTL`
    ; is a call-and-return pair that costs no stack slot and leaves ACC alone --
    ; the target is the label and the return address is LR. LR is one slot, so a
    ; routine entered this way that calls anything must save LR first (SLR into
    ; a register, WLR or RLR into memory).
    JEZ {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x20`8 @ offset`24)
    }
    JNZ {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x21`8 @ offset`24)
    }
    JGZ {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x22`8 @ offset`24)
    }
    JLZ {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x23`8 @ offset`24)
    }
    JMP {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x24`8 @ offset`24)
    }
    JLW {target: u32} => {
        offset = (target - $) / 4
        $assert(offset >= -0x800000 && offset <= 0x7FFFFF)
        $le(0x25`8 @ offset`24)
    }

    ; --- Register Based Control Flow (R-Type: 8-bit Opcode, 5-bit Rs1, 19-bit 0) ---
    ; JTR jumps to the byte address in Rs1 and links nothing. JLR jumps the same
    ; way and first writes PC + 4 -- the word after itself -- into LR. Neither
    ; reads nor writes ACC, which is the point of the pair: an argument can ride
    ; in ACC into the call and a result can ride back out. The immediate jumps
    ; cannot do that for a computed target, and the old JTA/JRA style link could
    ; not do it at all, because it hijacked ACC to carry the return address.
    ;
    ; Nothing here checks the target: whether it is aligned, mapped or even a
    ; word is the next fetch's problem, so a bad JTR surfaces one instruction
    ; later as MisalignedAccess or IllegalInstruction, not as a failed branch.
    ;
    ; JLR overwrites LR unconditionally and LR holds one link. A routine entered
    ; by JLR or JLW that calls anything must save LR first -- SLR to a register,
    ; WLR/RLR to memory -- and restore it with LLR before its own return.
    JTR {rs1: reg} => $le(0x40`8 @ rs1 @ 0`19)
    JLR {rs1: reg} => $le(0x41`8 @ rs1 @ 0`19)

    ; --- Memory Operations (R-Type: 8-bit Opcode, 5-bit Rs1, 1-bit pre/post, 18-bit imm) ---
    ; Rs1 holds the address, not the data: put the address in a register first
    ; (`LDI #label` / `STA rN`) and pass that register. Widths are byte (8),
    ; half (16), word (32) and double (64); the S suffix on a load reads
    ; sign-extended, while the WM* stores write the low 8/16/32/64 bits of ACC.
    ; Memory is byte-addressed and region-tagged: ROM at 0x00 is read-only, RAM
    ; at 0x01 is readable, writable and executable, and 0x02 is device slots
    ; (slot in bits 55..48, offset in the low 48; slot 0 is the StdoutDevice's
    ; character port at offset 0). A store to a ROM address traps with BusFault
    ; instead of quietly doing nothing, and an access at or past a device's
    ; size() traps OutOfBoundAccess in Memory before the device is called.
    ;
    ; The VM does enforce alignment, per access width and before it dispatches
    ; on the region: `addr & (len - 1)` must be 0, or the access traps
    ; MisalignedAccess. A byte op's mask is 0 and so never traps; a double needs
    ; an 8-aligned address, and since fetch is a 4-byte read, a jump target that
    ; is not a multiple of 4 fails on the next step rather than at the jump.
    ; ArtISA still lets you place data anywhere -- nothing assembles it for you
    ; -- but an unaligned multi-byte access is now a trap, not a subtle wrong
    ; answer. See asm/examples/misaligned.asm.
    ;
    ; The immediate is a byte count on the address register, applied on whichever
    ; side of the access the flag selects -- `memop` above spells out the four
    ; forms. A table walk and a stack frame are therefore one instruction per
    ; access, not two or four:
    ;
    ;     RMD [r5], #8        ; ACC = mem[r5] as a double, then r5 += 8
    ;     WLR [r31, #-8]!     ; r31 -= 8, then mem[r31] = LR     (a push)
    ;     RLR [r31], #8       ; LR = mem[r31], then r31 += 8     (a pop)
    ;
    ; Two things to keep in mind. It is a *byte* count, so the stride matching
    ; the width is the program's to state -- a `RMD [r5], #1` walk reads
    ; overlapping doubles and traps MisalignedAccess on the second one, not on
    ; the first, and the width being walked is not what the immediate means. And
    ; the register is written *before* the access is attempted, in both modes,
    ; wrapping -- so a faulting access leaves the pointer already moved, visible
    ; in the CPU dump main prints after the trap, and in pre mode the move is the
    ; only thing that happened before the trap.
    RMB {op: memop}  => $le(0x30`8 @ op`24)
    RMBS {op: memop} => $le(0x31`8 @ op`24)
    RMH {op: memop}  => $le(0x32`8 @ op`24)
    RMHS {op: memop} => $le(0x33`8 @ op`24)
    RMW {op: memop}  => $le(0x34`8 @ op`24)
    RMWS {op: memop} => $le(0x35`8 @ op`24)
    RMD {op: memop}  => $le(0x36`8 @ op`24)
    WMB {op: memop}  => $le(0x37`8 @ op`24)
    WMH {op: memop}  => $le(0x38`8 @ op`24)
    WMW {op: memop}  => $le(0x39`8 @ op`24)
    WMD {op: memop}  => $le(0x3A`8 @ op`24)

    ; --- Register ALU & Transfer (R-Type: 8-bit Opcode, 5-bit Rs1, 19-bit 0) ---
    ; ACC is the implicit destination of every operation, with Rs1 as the
    ; second operand. Four of them also write Rs1: MUL/MULS leave the high 64
    ; bits of the product there, DIV/DIVS the remainder -- and a zero divisor is
    ; not a trap, it yields 0 in ACC and in Rs1 alike. Shifts take the count
    ; from Rs1 (not an immediate) and trap when it exceeds 63; SHL is plain
    ; logical shift left, SHR fills with zeros, SHRS replicates the sign bit.
    LDA {rs1: reg}  => $le(0x50`8 @ rs1 @ 0`19)
    STA {rs1: reg}  => $le(0x51`8 @ rs1 @ 0`19)
    AND {rs1: reg}  => $le(0x52`8 @ rs1 @ 0`19)
    OR {rs1: reg}   => $le(0x53`8 @ rs1 @ 0`19)
    XOR {rs1: reg}  => $le(0x54`8 @ rs1 @ 0`19)
    SHL {rs1: reg}  => $le(0x55`8 @ rs1 @ 0`19)
    SHR {rs1: reg}  => $le(0x56`8 @ rs1 @ 0`19)
    SHRS {rs1: reg} => $le(0x57`8 @ rs1 @ 0`19)
    ADD {rs1: reg}  => $le(0x58`8 @ rs1 @ 0`19)
    SUB {rs1: reg}  => $le(0x59`8 @ rs1 @ 0`19)
    MUL {rs1: reg}  => $le(0x5A`8 @ rs1 @ 0`19)
    MULS {rs1: reg} => $le(0x5B`8 @ rs1 @ 0`19)
    DIV {rs1: reg}  => $le(0x5C`8 @ rs1 @ 0`19)
    DIVS {rs1: reg} => $le(0x5D`8 @ rs1 @ 0`19)

    ; --- Link Register Ops (0xE0 .. 0xE3) ---
    ; LR is a single 64-bit slot, seeded to 0, written by JLR and JLW with
    ; PC + 4 and cleared by RTL. These four are the only instructions that move
    ; it by any other route. Read the mnemonics as load-LR and store-LR:
    ; LLR loads LR *from* Rs1, overwriting whatever link was there and
    ; complaining about nothing, while SLR stores LR *into* Rs1. Rs1 is the
    ; source of the first and the destination of the second.
    ;
    ; RLR and WLR are that same pair through memory, and they take the {Rs1,
    ; pre/post, imm18} operand the memory ops take, with the same meaning: the
    ; double is read or written at the address the flag selects, and Rs1 is
    ; adjusted on the chosen side. Together they are the whole of a call frame:
    ;
    ;     WLR [r31, #-8]!     ; push: r31 -= 8, then mem[r31] = LR
    ;     RLR [r31], #8       ; pop:  LR = mem[r31], then r31 += 8
    ;
    ; A double needs an 8-aligned address (MisalignedAccess otherwise), so a
    ; stack pointer has to stay 8-aligned; a store into ROM traps BusFault,
    ; exactly as WMD does.
    LLR {rs1: reg}  => $le(0xE0`8 @ rs1 @ 0`19)
    SLR {rs1: reg}  => $le(0xE1`8 @ rs1 @ 0`19)
    RLR {op: memop} => $le(0xE2`8 @ op`24)
    WLR {op: memop} => $le(0xE3`8 @ op`24)

    ; --- Zero-Operand ---
    ; No operand fields: the word is the opcode alone, so the 24-bit tail is
    ; zero. ZERO/NOT rewrite ACC in place; HLT stops the run loop and lets PC
    ; fall through one word, which is why a dump ends just past the halt.
    ;
    ; LPC copies PC into ACC, and PC holds the address of the instruction being
    ; executed -- not the next one -- so LPC yields its own address. It is the
    ; only way to learn an address without being handed a label, which is what
    ; position-independent code needs, and it is the same base the relative
    ; jumps count from, so `LPC; SUBI #8` reaches the word before the LPC and
    ; `LPC; ADDI #12` the word after. Nothing else exposes PC.
    ;
    ; RTL is the return half of JLR and JLW: it jumps to the byte address in LR,
    ; then clears LR to 0, so one link buys exactly one return. 0 is the empty
    ; sentinel and RTL traps JumpLinkEmpty when it sees it -- trustworthy
    ; because JLR and JLW write PC + 4 and no fetched PC can make that 0. That
    ; makes RTL the only branch here that can fail *as* a branch; every other
    ; jump is unchecked and is caught, if at all, by the fetch that follows it.
    ;
    ; NOP is the identity: PC advances one word and nothing else changes. It sits
    ; at 0xFE next to HLT, leaving 0x00 unassigned on purpose, so a zero word is
    ; IllegalInstruction rather than a silent no-op -- a whole ROM or RAM page of
    ; zeros is a bug, and this machine says so. 0xF2, 0xF3 and 0xF6..0xF8 are
    ; unassigned for the same reason: they were JTA/JRA and LSP/RET/LLR before
    ; the control flow rewrite, `Instruction::decode` no longer accepts them, and
    ; there is no mnemonic for them here either.
    ;
    ; One documentation trap: the enum's own comments in src/instruction.rs still
    ; label LPC as 0xF2 and RTL as 0xF3, left over from that rewrite. decode() is
    ; the referee, and it says 0xF4 and 0xF5, which is what this file encodes.
    ZERO => $le(0xF0`8 @ 0`24)
    NOT  => $le(0xF1`8 @ 0`24)
    LPC  => $le(0xF4`8 @ 0`24)
    RTL  => $le(0xF5`8 @ 0`24)
    NOP  => $le(0xFE`8 @ 0`24)
    HLT  => $le(0xFF`8 @ 0`24)
}
