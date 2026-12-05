#bankdef rom {
    #bits 8
    #outp 0
}

#subruledef reg {
    r{n: u5} => n`5
}

#ruledef {
    ; --- I-Type: 8-bit Opcode | 24-bit Signed Immediate ---
    LDI #{imm: i24}  => $le(0x01`8 @ imm`24)
    ADDI #{imm: i24} => $le(0x02`8 @ imm`24)
    SUBI #{imm: i24} => $le(0x03`8 @ imm`24)
    MULI #{imm: i24} => $le(0x04`8 @ imm`24)
    DIVI #{imm: i24} => $le(0x05`8 @ imm`24)

    ; --- Relative Word Jumps (target byte offset divided by 4) ---
    ; `$` is the address of the jump instruction itself, which is what the VM
    ; uses as the base (`pc - 4` after fetch), so no extra bias is needed.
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

    ; --- Memory Operations (R-Type: 8-bit Opcode | 5-bit Rs1 | 19-bit 0) ---
    RMB {rs1: reg}  => $le(0x30`8 @ rs1 @ 0`19)
    RMBS {rs1: reg} => $le(0x31`8 @ rs1 @ 0`19)
    RMH {rs1: reg}  => $le(0x32`8 @ rs1 @ 0`19)
    RMHS {rs1: reg} => $le(0x33`8 @ rs1 @ 0`19)
    RMW {rs1: reg}  => $le(0x34`8 @ rs1 @ 0`19)
    RMWS {rs1: reg} => $le(0x35`8 @ rs1 @ 0`19)
    RMD {rs1: reg}  => $le(0x36`8 @ rs1 @ 0`19)
    SMB {rs1: reg}  => $le(0x37`8 @ rs1 @ 0`19)
    SMH {rs1: reg}  => $le(0x38`8 @ rs1 @ 0`19)
    SMW {rs1: reg}  => $le(0x39`8 @ rs1 @ 0`19)
    SMD {rs1: reg}  => $le(0x3A`8 @ rs1 @ 0`19)

    ; --- Register ALU & Transfer (R-Type: 8-bit Opcode | 5-bit Rs1 | 19-bit 0) ---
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
    ZERO => $le(0xF0`8 @ 0`24)
    NOT  => $le(0xF1`8 @ 0`24)
    JTA  => $le(0xF2`8 @ 0`24)
    HLT  => $le(0xFF`8 @ 0`24)
}
