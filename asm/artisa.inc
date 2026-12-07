; SPDX-FileCopyrightText: 2026 Rinaldi Widianto
; SPDX-License-Identifier: MPL-2.0

; --- Arinanto Toy ISA (ArtISA) ---
; Inspired by TIS-100 and RISC
;
; Single accumulator ACC with 32 general-purpose scratchpad registers (r0 to r31)
; Registers and memory values are 64-bit wide (i64/u64), memory is byte-addressable
; Instructions are 32-bit wide: 8-bit Opcode, 5-bit Rs1, 19-bit Unused/Sub-op (R-Type)
;                          or: 8-bit Opcode, 24-bit Immediate (I-Type)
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
; address, which is what JTA and the memory ops consume.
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
    ; JRA, in the zero-operand group, is this same computation with the offset
    ; taken from ACC instead of from the instruction word: words, relative to
    ; the jump itself, but computed at runtime. Like JTA, it links -- see the
    ; zero-operand block below for what that writes into ACC.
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

    ; --- Special register based control flow (R-Type: 8-bit Opcode, 5-bit Rs1, 19-bit 0) ---
    ; CAL jumps to the address in Rs1 and pushes the address of the instruction
    ; after itself (PC + 4) onto the stack at SP, growing the stack down by 8
    ; bytes per call. JLP (jump link to register) jumps the same way but puts
    ; PC + 4 in LR instead of on the stack. Neither reads nor writes ACC, which
    ; is the point of the pair: unlike JTA/JRA they cannot hijack a value that
    ; is already in the accumulator.
    CAL {rs1: reg}  => $le(0x40`8 @ rs1 @ 0`19)
    JLP {rs1: reg}  => $le(0x41`8 @ rs1 @ 0`19)

    ; --- Memory Operations (R-Type: 8-bit Opcode, 5-bit Rs1, 19-bit 0) ---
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
    RMB {rs1: reg}  => $le(0x30`8 @ rs1 @ 0`19)
    RMBS {rs1: reg} => $le(0x31`8 @ rs1 @ 0`19)
    RMH {rs1: reg}  => $le(0x32`8 @ rs1 @ 0`19)
    RMHS {rs1: reg} => $le(0x33`8 @ rs1 @ 0`19)
    RMW {rs1: reg}  => $le(0x34`8 @ rs1 @ 0`19)
    RMWS {rs1: reg} => $le(0x35`8 @ rs1 @ 0`19)
    RMD {rs1: reg}  => $le(0x36`8 @ rs1 @ 0`19)
    WMB {rs1: reg}  => $le(0x37`8 @ rs1 @ 0`19)
    WMH {rs1: reg}  => $le(0x38`8 @ rs1 @ 0`19)
    WMW {rs1: reg}  => $le(0x39`8 @ rs1 @ 0`19)
    WMD {rs1: reg}  => $le(0x3A`8 @ rs1 @ 0`19)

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

    ; --- Zero-Operand ---
    ; No operand fields: the word is the opcode alone, so the 19- or 24-bit
    ; tail is zero. ZERO/NOT rewrite ACC in place; HLT stops the run loop.
    ;
    ; JTA and JRA are the two computed jumps, and they deliberately disagree:
    ; JTA takes an absolute *byte* address from ACC, which makes it the only
    ; jump that can leave a memory region; JRA takes a *word* offset from ACC
    ; relative to the JRA instruction itself -- the same unit and base as the
    ; JEZ..JMP family. Neither validates the destination it lands on: a
    ; misaligned target is caught by the next fetch, one instruction later. The
    ; one thing JRA does check is its own arithmetic -- see below.
    ;
    ; Both of them link. Before transferring control they overwrite ACC with the
    ; byte address of the instruction *after* the jump (PC + 4), which is the
    ; return address: `LDI #routine / JTA` is a call, `STA rRA` at the top of the
    ; routine saves the link, and `LDA rRA / JTA` is the return. Four things
    ; follow, and they are the ones worth keeping in mind:
    ;   * the target is read out of ACC first, so ACC cannot also carry an
    ;     argument into a call -- arguments go in registers, the way matmul.asm
    ;     passes them in r21 and r18;
    ;   * the link is written on every JTA and JRA that reaches its jump,
    ;     unconditionally: a routine that calls something has to save its own
    ;     incoming link before it does, and a result cannot come back in ACC,
    ;     because the returning jump's link lands there too. One slot, and only
    ;     these two jumps use it: CAL puts its link on the stack at SP instead,
    ;     and JLP puts it in LR, so a routine called by CAL or JLP needs no
    ;     save-the-link prologue at all;
    ;   * the link is a byte address in both, even though JRA's offset is in
    ;     words, so a return is `JTA`, never `JRA`;
    ;   * the link is written before the target is looked at, so a jump to a bad
    ;     address is committed and ACC already holds the return address by the
    ;     time the next fetch traps.
    ; JRA reads and multiplies ACC before it writes the link, so an offset that
    ; overflows traps with ACC untouched; JTA has nothing to check at all.
    ;
    ; LPC/LSP copy a machine register into ACC. LPC yields the address of the
    ; LPC instruction itself (its own address while it executes), the base JRA
    ; and the assembler both use -- it is the only way to read the PC, and so
    ; the only way to write position-independent code. LSP yields SP: it starts
    ; at the top of RAM, CAL and RET move it down and back up 8 bytes at a time,
    ; and nothing else touches it.
    ;
    ; RET is the return half of CAL: it reads the double at SP, jumps to it and
    ; raises SP by 8, trapping ReturnToEmptyStack when SP is already at the top
    ; of RAM. LLR copies LR into ACC. JLR jumps to LR, leaves ACC alone and
    ; erases LR, trapping JumpLinkEmpty when LR is 0 -- so a link can be spent at
    ; most once. Unlike the JTA/JRA family neither writes ACC, which is what lets
    ; an argument ride in ACC into a CAL or JLP and a result ride back out.
    ;
    ; NOP is the identity: PC advances one word and nothing else changes. It sits
    ; at 0xFE next to HLT, leaving 0x00 unassigned on purpose, so a zero word is
    ; IllegalInstruction rather than a silent no-op -- a whole ROM or RAM page of
    ; zeros is a bug, and this machine says so.
    ZERO => $le(0xF0`8 @ 0`24)
    NOT  => $le(0xF1`8 @ 0`24)
    JTA  => $le(0xF2`8 @ 0`24)
    JRA  => $le(0xF3`8 @ 0`24)
    LPC  => $le(0xF4`8 @ 0`24)
    LSP  => $le(0xF5`8 @ 0`24)
    RET  => $le(0xF6`8 @ 0`24)
    LLR  => $le(0xF7`8 @ 0`24)
    JLR  => $le(0xF8`8 @ 0`24)
    NOP  => $le(0xFE`8 @ 0`24)
    HLT  => $le(0xFF`8 @ 0`24)
}
