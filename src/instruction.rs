// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: MPL-2.0

//! --- Arinanto Toy ISA (ArtISA) v2 ---
//! Inspired by TIS-100 and RISC
//!
//! Two banks of 32 registers: r0..r31 hold 64-bit integers, f0..f31 hold 64-bit
//! floats. Every instruction names its destination: there is no accumulator, no
//! implicit operand, and no instruction that reads or writes a register it was
//! not given. No register is hardwired. r31 is ordinary; the VM seeds it with one
//! past the end of RAM, and a stack is a convention built on that by programs,
//! not a mechanism this ISA knows about.
//!
//! This module is the ground truth for the encoding. `asm/artisa.ruleset.asm`
//! is transcribed from it and `Instruction::decode()` is the referee between
//! the two: a mismatch surfaces as `Trap::IllegalInstruction` at run time, never
//! as a wrong answer. The opcode *numbers* live in [`crate::opcode`], so this
//! module spells them by name -- `decode` matches `opcode::cmp`, and
//! `Instruction::opcode` maps the variant back to the same constant -- and the
//! tests at the bottom of the file compare those constants with the ruleset,
//! mnemonic by mnemonic. `src/cpu.rs` is the ground truth for behaviour -- what
//! a word does rather than how it is spelled.
//!
//! Registers and memory values are 64-bit (i64/u64); memory is byte-addressable.
//! Instructions are 32-bit words: an 8-bit opcode and 24 operand bits, filled as
//! one of
//!
//!     immediate ALU        op:8  rd:5   imm19                      signed
//!     conditional jump     op:8  rs:5   offset19                   signed words
//!     unconditional jump   op:8  offset24                          signed words
//!     register jump        op:8  rs:5   -:19
//!     load                 op:8  rd:5   rs:5  pre:1  wb:1  imm12   signed bytes
//!     store                op:8  src:5  rs:5  pre:1  wb:1  imm12   signed bytes
//!     LR memory op         op:8  rs:5   pre:1  wb:1  imm17         signed bytes
//!     reg-reg              op:8  rd:5   rs:5  -:14
//!     reg-reg-reg          op:8  rd:5   rs1:5 rs2:5  -:9
//!     single register      op:8  rd:5   -:19
//!     zero-operand         op:8
//!
//! Both banks use these shapes unchanged: `fd` and `fs` name the f-bank in the
//! same bit positions as `rd` and `rs`, and the opcode decides which file a
//! field names, so the five bits alone never say.
//!
//! `rd` is written and `rs` is only read, unless an instruction says otherwise.
//! rd is bits 23..19, the first operand field of every form that has one; rs is
//! bits 18..14 and rs2 bits 13..9. The ALU forms are two-address: `add rd, rs`
//! is a read-modify-write of rd, and the destination is also the left operand.
//! Naming one register in both a rd and a rs slot is legal and means exactly
//! what it reads as. A store does not write its first field, so the spelling
//! there is `src` -- the value, with the address register inside the brackets.
//!
//! The explicit destination is what cost the fields their width: 24 -> 19 bits
//! of ALU immediate (so `ldi rd, #label` reaches a 256 KiB image, not 8 MiB),
//! and 17 -> 12 bits of memory offset. rlr and wlr write LR and need no
//! destination, so both keep 17 bits. FUTURE.md §3-§4 is the record.
//!
//! Machine state is r0..r31, f0..f31, PC and LR, all u64, plus the memory bus.
//! LR starts
//! at 0 and is the one place a return address can live without memory: jlw and
//! jlr write `PC + 4` into it, rtl reads it and clears it, so a nonzero value
//! means a link is pending. 0 is a sound sentinel because a fetched PC is at
//! least 0, so no real link can be 0.
//!
//! Control flow has three shapes:
//!   * jez..jmp: 19-bit signed WORD offset, relative to the jump itself.
//!   * jmp and jlw: the full 24-bit signed word offset; jlw also links.
//!   * jtr/jlr: an absolute BYTE address taken from a register; jlr links.
//! plus rtl, which is not a jump so much as the return half of the two that
//! link. Nothing here jumps to an address it was not given by a label, an
//! instruction word or a register; no register is consumed by a jump except by
//! being read, which is what lets a call carry an argument through unchanged.
//!
//! LR is one slot and every linking jump overwrites it unconditionally, so a
//! routine that calls anything must move its own incoming link somewhere first.
//! rlr and wlr are that somewhere: they read and write LR as a double at a
//! register, so a frame is `wlr [r31, #-8]!` on entry and `rlr [r31], #8` on the
//! way out. llr and slr move LR through a general register instead, which costs
//! no memory traffic and is enough for nesting that stays shallow.
//!
//! The links are not equally safe, and the difference is what each can detect.
//! rtl traps `JumpLinkEmpty` when LR is 0, so a link that was never armed or was
//! already spent is caught at the return instead of jumped through. jlr has
//! nothing to test: it overwrites LR and jumps to whatever its register held.
//! Nesting depth is the programmer's stack; the ISA checks the slot's emptiness,
//! never its depth.
//!
//! The memory operand is {rd or src, rs, pre, wb, imm12} for loads and stores:
//! rs holds the address, and the 12-bit signed immediate is a byte count applied
//! to that register. Post (pre=0: access at the register, then move it) and pre
//! (pre=1, wb=1: move it, then access where it now points) both commit the move.
//! The third code, pre=1 with wb=0, is offset: the address is rs + imm and rs is
//! left alone. All three have an assembler spelling: `[rN, #imm]` is offset,
//! `[rN, #imm]!` is pre and `[rN], #imm` is post. A pre-decrement store is a
//! push, a post-increment load is a walk, and because the immediate is a byte
//! count on the register rather than a scaled displacement, no field ever needed
//! scaling. Multi-byte accesses must be aligned to their own width -- byte 1,
//! half 2, word 4, double 8 -- or the VM traps `MisalignedAccess`.
//!
//! rlr and wlr take the same flags with a 17-bit byte count and no destination
//! register, because LR is the destination. Everything else about them matches
//! the loads and stores, including the move-before-fault behaviour.
//!
//! The ISA does not say when PC advances or what it holds while an instruction
//! runs; that is the VM's step contract, documented at the top of `src/cpu.rs`.
//! It holds the address of the instruction being executed, which is why a
//! relative jump and `lpc` can both count from it with no bias.
//!
//! Executable memory is almost not a special case: the instruction word is read
//! through the same region-tagged path as any load, so PC may point into RAM, and
//! that path applies the same alignment rule -- a 4-byte access on a multiple of
//! 4 -- so a fetch at an address that is not word-aligned traps `MisalignedAccess`
//! before anything is decoded. What fetch does add is a region gate: a PC at or
//! above `0x0200_0000_0000_0000` -- MMIO, the random source at 0xFF, or an
//! unassigned tag -- traps `NoExecuteAddress` before the read, so only ROM and RAM
//! execute and those regions cannot be run into whatever their bytes decode to.
//! ROM (region 0x00) rejects stores, so a program's own image is immutable; RAM
//! does not, which is the only reason self-modifying code is possible.
//!
//! lpc is the only instruction that reads PC: it writes the address of the lpc
//! itself plus a signed 19-bit byte offset, so `lpc rd` (offset 0) is the address
//! of that word and `lpc rd, #-8` the word two back. That is what makes
//! position-independent code possible and what a hand-built relative offset
//! counts from: it is the only way to learn an address without being handed a
//! label. The offset is added, wrapping, and the result is data -- nothing is
//! dereferenced or checked. slr reads LR into a register and llr
//! writes LR from one, both through the register file rather than memory. hlt
//! stops the run; nop is the identity, one word of PC for nothing, which is what
//! makes a patched-out instruction cheap to leave in place.
//!
//! Three instructions here are v2 additions rather than a re-encoding: shli,
//! shri and shrsi (0x06..0x08) take the shift count from the instruction word
//! instead of a register. They are A4 from FUTURE.md §7, landed early, and the
//! count must still be 0..=63 at run time or the VM traps `IllegalOperand`.
use crate::error::Trap;
use crate::opcode as op;
use crate::register::RegId;

type Imm24 = i32;
type Imm19 = i32;
type Imm17 = i32;
// type Imm14 = i16; // I forgot what this is for
type Imm12 = i16;

type R1 = RegId;
type R1Imm19 = (RegId, Imm19);
// type R1R2Imm14 = (RegId, RegId, Imm14); // I forgot what this is for
type R1PreWbImm17 = (RegId, bool, bool, Imm17);
type R1R2PreWbImm12 = (RegId, RegId, bool, bool, Imm12);

type R1R2 = (RegId, RegId);
type R1R2R3 = (RegId, RegId, RegId);

#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    // --- Immediate ALU (8-bit opcode, 5-bit rd, 19-bit immediate) ---
    // rd is both source and destination. The immediate is signed,
    // -262,144 .. 262,143, and is sign-extended to 64 bits before use, which is
    // why `addi rd, #-7` subtracts. That reach is 256 KiB, so `ldi rd, #label`
    // addresses any image this tree produces; a larger image would need a base
    // register or PC-relative addressing (FUTURE.md §7, A1). A 64-bit constant
    // still takes several instructions -- there is no pseudo-instruction for
    // one. addi/subi/muli wrap silently; divi is signed, yields 0 for 0, and
    // `i64::MIN / -1` wraps to `i64::MIN` rather than trapping.
    //
    // shli/shri/shrsi are the v2 additions: the count comes from the word
    // instead of a register. The count must be 0..=63 at run time or the VM
    // traps IllegalOperand -- the assembler will happily encode one that cannot
    // run.
    //
    // andi/ori/xori are the bitwise half of the group: the same two-address
    // shape, the same sign-extended immediate, and none of them can trap. Sign
    // extension means a mask reaches as far as its sign does -- `andi rd, #0xFF`
    // ANDs with +255 and clears everything above bit 7, while `andi rd, #-8` is
    // 0xFFFF_FFFF_FFFF_FFF8 and clears only the low three bits. The raw-pattern
    // edge is the one to watch: 0x40000..0x7FFFF in the field has bit 18 set, so
    // `#0x7FFFF` is AND with -1 -- the identity, not a 524,287 mask. A mask
    // needing bits set above 0x3FFFF has to be built in a register and used with
    // and/or/xor.
    ldi(R1Imm19),   // Rd = sign-extended immediate
    addi(R1Imm19),  // Rd = Rd wrapping_add immediate
    subi(R1Imm19),  // Rd = Rd wrapping_sub immediate
    muli(R1Imm19),  // Rd = Rd wrapping_mul immediate
    divi(R1Imm19),  // Rd = Rd / immediate, signed; 0 divisor -> 0
    shli(R1Imm19),  // Rd <<= immediate, 0..=63
    shri(R1Imm19),  // Rd >>= immediate, logical
    shrsi(R1Imm19), // Rd >>= immediate, arithmetic
    andi(R1Imm19),  // Rd &= sign-extended immediate
    ori(R1Imm19),   // Rd |= sign-extended immediate
    xori(R1Imm19),  // Rd ^= sign-extended immediate

    // --- 32-bit sign/zero extension (8-bit opcode, 5-bit rd, 19 unused bits) ---
    // Both are in-place: rd is read and written back. sxtw treats the low 32
    // bits as i32 and sign-extends to 64; uxtw treats them as u32 and
    // zero-extends. Defined for every 64-bit input and neither can trap. They
    // replace the former two-word assembler macros (shli #32 plus shrsi/shri #32).
    sxtw(R1), // Rd = low 32 bits of Rd, sign-extended to 64
    uxtw(R1), // Rd = low 32 bits of Rd, zero-extended to 64

    // --- Conditional relative jumps (8-bit opcode, 5-bit rs, 19-bit offset) ---
    // The value tested is the one named: jez/jnz test the 64 bits for zero,
    // jgz/jlz read them as i64. rs is read and left alone. The immediate is a
    // signed WORD count relative to the jump's own address, so the assembler
    // divides by four and -262,144..262,143 words is about +-1 MiB of reach.
    // Untaken is a fall-through; a taken jump is not a Trap.
    jez(R1Imm19), // Jump relative if rs == 0
    jnz(R1Imm19), // Jump relative if rs != 0
    jgz(R1Imm19), // Jump relative if rs > 0, signed
    jlz(R1Imm19), // Jump relative if rs < 0, signed

    // --- Unconditional relative jumps (24-bit word offset) ---
    // Same base and scaling as the four above, with the whole field -- about
    // +-32 MiB. jlw links: it writes PC + 4 into LR before branching.
    jmp(Imm24), // Unconditional jump relative
    jlw(Imm24), // Unconditional jump relative, LR = PC + 4

    // Memory operations. The first field is the destination for a load and the
    // source for a store; the address is rs, either named by the opcode's
    // width or adjusted by the two flags and the 12-bit byte count:
    // post (pre 0) accesses at rs and moves it afterwards; pre (pre 1, wb 1)
    // moves it first and accesses where it now points; offset (pre 1, wb 0)
    // accesses at rs + imm and leaves rs alone. A pre-decrement store is a
    // one-instruction push and a post-increment load a one-instruction walk.
    // pre 0 with an immediate of 0 is the plain case: all-zero flag bits.
    //
    // Multi-byte accesses must be aligned to their own width or the VM traps
    // MisalignedAccess: byte 1, half 2, word 4, double 8. The width comes from
    // the opcode, so the matching alignment is the programmer's to keep. In
    // post and pre the register is written before the access is attempted, so a
    // fault leaves it already moved; offset is the exception.
    rmb(R1R2PreWbImm12),  // Rd = mem[rs] byte, zero-extended
    rmbs(R1R2PreWbImm12), // Rd = mem[rs] byte, sign-extended
    rmh(R1R2PreWbImm12),  // Rd = mem[rs] half, zero-extended
    rmhs(R1R2PreWbImm12), // Rd = mem[rs] half, sign-extended
    rmw(R1R2PreWbImm12),  // Rd = mem[rs] word, zero-extended
    rmws(R1R2PreWbImm12), // Rd = mem[rs] word, sign-extended
    rmd(R1R2PreWbImm12),  // Rd = mem[rs] double
    rmf(R1R2PreWbImm12),  // read memory float
    wmb(R1R2PreWbImm12),  // mem[rs] = low 8 bits of src
    wmh(R1R2PreWbImm12),  // mem[rs] = low 16 bits of src
    wmw(R1R2PreWbImm12),  // mem[rs] = low 32 bits of src
    wmd(R1R2PreWbImm12),  // mem[rs] = src (double)
    wmf(R1R2PreWbImm12),  // write memory float

    // Register-based control flow. The target is read out of rs, so no register
    // is consumed and a call can carry its arguments through untouched. jlr
    // also writes PC + 4 into LR, overwriting the previous link without
    // complaint, which is why a routine entered this way that calls again has to
    // save LR first; jtr links nothing at all. Nothing checks the target: an
    // unaligned, unmapped or non-executable one is the next fetch's problem.
    jtr(R1), // Jump to the byte address in rs
    jlr(R1), // Jump to the byte address in rs, LR = PC + 4

    // --- Register ALU & transfer (8-bit opcode, rd, rs, 14 free bits) ---
    // Two-address in the register file: `add rd, rs` is rd += rs, and rd == rs
    // is legal everywhere. mov is the plain copy and is what replaced lda/sta:
    // with an explicit destination both collapsed into one instruction. It sits
    // at 0x51 (the old sta slot); 0x50, the old lda, is unassigned.
    //
    // Shifts take the count from rs and trap IllegalOperand when it exceeds 63
    // (the u32 conversion and checked_shl both refuse; a value with the top bit
    // set is not masked down to six bits). shl is logical left, shr fills with
    // zeros, shrs replicates the sign bit.
    mov(R1R2),  // Rd = Rs
    and(R1R2),  // Rd &= Rs
    or(R1R2),   // Rd |= Rs
    xor(R1R2),  // Rd ^= Rs
    shl(R1R2),  // Rd <<= Rs, 0..=63
    shr(R1R2),  // Rd >>= Rs, logical
    shrs(R1R2), // Rd >>= Rs, arithmetic
    add(R1R2),  // Rd = Rd wrapping_add Rs
    sub(R1R2),  // Rd = Rd wrapping_sub Rs

    // --- Multiply & divide (8-bit opcode, rd, rs1, rs2, 9 free bits) ---
    // The only three-register shape, because these produce two values: rd gets
    // the low 64 bits of the 128-bit product or the quotient, rs2 gets the high
    // 64 bits or the remainder. rd is also the multiplicand or dividend, so
    // these stay two-address in their first operand. rs1 is the second factor
    // or the divisor and is read and left alone (the VM hoists it into a local
    // before writing anything), so a divisor survives and a loop can keep using
    // it.
    //
    // Aliasing is well defined. rd == rs1 reads the factor before writing rd.
    // rd == rs2 is legal and the second result wins, because rs2 is written
    // last: `mul r11, r11, r11` leaves the high half in r11. A zero divisor
    // traps nothing: rd and rs2 both become 0, which divi does to its single
    // destination. divs uses i64 wrapping_div/wrapping_rem, so it truncates
    // toward zero and `i64::MIN / -1` wraps.
    mul(R1R2R3),  // Unsigned multiply (low -> rd, high -> rs2)
    muls(R1R2R3), // Signed multiply (low -> rd, high -> rs2)
    div(R1R2R3),  // Unsigned divide (quotient -> rd, remainder -> rs2)
    divs(R1R2R3), // Signed divide (quotient -> rd, remainder -> rs2)

    // --- Floating point (f64 only) ---
    // f0..f31 are the f-bank: 32 registers holding f64. They are the same five
    // operand bits as r0..r31 -- the opcode decides which file a field names --
    // so no encoding moved when the bank was split off the general registers,
    // and one RegId still indexes both. There is no status word, no
    // rounding-mode control and no FP trap: every rule below terminates, and an
    // unrepresentable result is a number (NaN or +/-infinity) rather than a
    // Trap.
    //
    // Two shapes, both inside the f-bank. Arithmetic takes one source register;
    // the comparisons take two. fd is written and is *also* the left operand in
    // the arithmetic, so `fadd fd, fs` reads fd and fs and writes fd; fs is read
    // and left alone. The comparisons read fs1 and fs2 and write no f register
    // at all -- see below.
    //
    // The bank is crossed explicitly, in three ways and no others: numerically
    // (fcld/fclsd in, fcdl/fcdls out), as bits (fmbrf in, fmbfr out), and as
    // bits through memory (rmf/wmf). Nothing converts implicitly anywhere, so a
    // register named by a float instruction is an f register and the bits in it
    // are a float -- not an integer waiting to be reinterpreted.
    //
    // Conversions read a GP register at rs and write fd, or read fs and write a
    // GP register at rd. Integer -> float cannot fail or produce a NaN;
    // float -> integer truncates toward zero and saturates the way Rust's `as`
    // does (NaN -> 0, negatives -> 0 for fcdl, +/-infinity and overflow to the
    // end of the type), so no conversion is the instruction that traps.
    //
    // The comparisons are the one deliberate crossing into the r-bank: they
    // read fs1 and fs2 and write rd = 1/0 (-1/0/+1 for fcmp), because the
    // conditional jumps test GP registers, there is no float branch, and a
    // predicate is only a mask when and/shl/shr can reach it.
    //
    // Arithmetic rounds to nearest, ties to even, with no way to ask otherwise.
    // A NaN result is written in one canonical pattern instead of carrying a
    // payload, so a hand-written NaN does not survive an operation. The bit
    // moves are what makes that claim testable: fmov, fmbrf and fmbfr copy the
    // pattern exactly -- a payload or a -0.0 can be moved and stored, just not
    // computed with. feq/flt/fle follow IEEE: NaN compares false against
    // everything, itself included, and only 1/0 is produced -- no unordered
    // result and no fne/fge. fdiv by zero yields +/-infinity (NaN for 0/0),
    // unlike the integer divi, which yields 0.
    fcld(R1R2),  // Fd = f64(unsigned Rs)
    fclsd(R1R2), // Fd = f64(signed Rs)
    fcdl(R1R2),  // Rd = u64(f64 in Fs), truncated, saturating
    fcdls(R1R2), // Rd = i64(f64 in Fs), truncated, saturating
    feq(R1R2R3), // Rd = (Fs1 == Fs2) as 1/0
    flt(R1R2R3), // Rd = (Fs1 <  Fs2) as 1/0
    fle(R1R2R3), // Rd = (Fs1 <= Fs2) as 1/0
    fadd(R1R2),  // Fd = Fd + Fs
    fsub(R1R2),  // Fd = Fd - Fs
    fmul(R1R2),  // Fd = Fd * Fs
    fdiv(R1R2),  // Fd = Fd / Fs
    fmov(R1R2),  // Fd = Fs, bits only, inside the bank
    fmbrf(R1R2), // Fd = bits(Rs), GP register in, no conversion
    fmbfr(R1R2), // Rd = bits(Fs), GP register out, no conversion
    // --- Compare ---
    // The same word shape as feq and the two-result multiplies: two sources read
    // and left alone, rd written, aliasing legal. The result is a full-width
    // -1, 0 or +1, so less, equal and greater each get a one-instruction test on
    // the value the compare produced, and -1 doubles as a mask for a branchless
    // select. cmp reads the bits as u64, cmps as i64 and fcmp as f64.
    //
    // fcmp is the exception to the IEEE paragraph above. It tests float
    // equality first, so +/-0.0 fold to 0, and orders by `total_cmp` otherwise:
    // a positive NaN sorts above +infinity and one with the sign bit set below
    // -infinity. It is the one float instruction a NaN payload is visible to.
    cmp(R1R2R3),  // Rd = -1/0/+1 as u64(rs1) <=> u64(rs2)
    cmps(R1R2R3), // Rd = -1/0/+1 as i64(rs1) <=> i64(rs2)
    fcmp(R1R2R3), // Rd = -1/0/+1 as f64(rs1) <=> f64(rs2), NaN sorts last

    // LR specific ops. rlr/wlr take {rs, pre, wb, imm17} and adjust rs the same
    // way the memory ops do; they have no destination field because LR is the
    // destination, which is why they keep all 17 bits of the byte count.
    llr(R1),           // LR = rs
    slr(R1),           // Rd = LR
    rlr(R1PreWbImm17), // LR = mem[rs], with the same three modes
    wlr(R1PreWbImm17), // mem[rs] = LR, with the same three modes

    // Single register (8-bit opcode, rd). zero and not read nothing; lpc spends
    // its 19 free bits on an immediate and reads PC.
    zero(R1),     // Rd = 0
    not(R1),      // Rd = !Rd
    lpc(R1Imm19), // Rd = PC + imm19, wrapping; imm 0 is this lpc's own address

    // --- Zero-operand (the word is the opcode alone) ---
    // rtl is the only return and the only branch that can fail as a branch; the
    // module docs cover what it tests and what LR holding 0 means. nop is one
    // word of PC and nothing else. hlt stops the run and lets PC fall through
    // one word, which is why a dump ends just past the halt.
    rtl, // Jump to LR and clear it; LR == 0 traps JumpLinkEmpty
    nop, // PC += 4 and nothing else
    hlt, // Halt
}

impl Instruction {
    #[inline]
    fn decode_imm24(word: u32) -> Imm24 {
        ((word & 0x00FFFFFF) as i32) << 8 >> 8
    }

    #[inline]
    fn decode_r1(word: u32) -> R1 {
        RegId::new(word >> 19)
    }

    #[inline]
    fn decode_r1r2(word: u32) -> R1R2 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let r1 = Self::decode_r1(word);
        let r2 = RegId::new(word >> 14);

        (r1, r2)
    }

    #[inline]
    fn decode_r1r2r3(word: u32) -> R1R2R3 {
        // Extract 5-bit register index (bits 23..19)
        // 0x1F is binary 11111, which masks out everything except the lowest 5 bits.
        let (r1, r2) = Self::decode_r1r2(word);
        let r3 = RegId::new(word >> 9);

        (r1, r2, r3)
    }

    #[inline]
    fn decode_r1_imm19(word: u32) -> R1Imm19 {
        let r1 = Self::decode_r1(word);
        let imm19 = ((word as Imm19) << 13) >> 13;
        (r1, imm19)
    }

    #[inline]
    fn decode_r1_pre_wb_imm17(word: u32) -> R1PreWbImm17 {
        let r1 = Self::decode_r1(word);

        // Bit 18: pre flag (1 = pre-indexed, 0 = post-indexed)
        let pre = ((word >> 18) & 1) == 1;

        // Bit 17: writeback flag (forced true when post-indexed)
        let writeback = if pre { ((word >> 17) & 1) == 1 } else { true };

        // Bits 16..0: 17-bit signed immediate (32 - 17 = 15)
        let imm17 = ((word as Imm17) << 15) >> 15;

        (r1, pre, writeback, imm17)
    }

    #[inline]
    fn decode_r1r2_pre_wb_imm12(word: u32) -> R1R2PreWbImm12 {
        let (r1, r2) = Self::decode_r1r2(word);

        // Bit 13: pre flag (1 = pre-indexed, 0 = post-indexed)
        let pre = ((word >> 13) & 1) == 1;

        // Bit 12: writeback flag (forced true when post-indexed)
        let writeback = if pre { ((word >> 12) & 1) == 1 } else { true };

        // Bits 11..0: 12-bit signed immediate (32 - 12 = 20)
        let imm12 = ((word as Imm12) << 4) >> 4;

        (r1, r2, pre, writeback, imm12)
    }

    /// The opcode of this variant, read from `opcode` so that no number is
    /// written twice in the crate. `PackedInstruction::from` is the only
    /// caller and runs once per icache fill; the hot path matches
    /// `PackedInstruction::op` instead, which is a shift on the packed word.
    #[inline]
    pub fn opcode(&self) -> u8 {
        match self {
            Self::ldi(_) => op::ldi,
            Self::addi(_) => op::addi,
            Self::subi(_) => op::subi,
            Self::muli(_) => op::muli,
            Self::divi(_) => op::divi,
            Self::shli(_) => op::shli,
            Self::shri(_) => op::shri,
            Self::shrsi(_) => op::shrsi,
            Self::andi(_) => op::andi,
            Self::ori(_) => op::ori,
            Self::xori(_) => op::xori,
            Self::sxtw(_) => op::sxtw,
            Self::uxtw(_) => op::uxtw,
            Self::jez(_) => op::jez,
            Self::jnz(_) => op::jnz,
            Self::jgz(_) => op::jgz,
            Self::jlz(_) => op::jlz,
            Self::jmp(_) => op::jmp,
            Self::jlw(_) => op::jlw,
            Self::rmb(_) => op::rmb,
            Self::rmbs(_) => op::rmbs,
            Self::rmh(_) => op::rmh,
            Self::rmhs(_) => op::rmhs,
            Self::rmw(_) => op::rmw,
            Self::rmws(_) => op::rmws,
            Self::rmd(_) => op::rmd,
            Self::rmf(_) => op::rmf,
            Self::wmb(_) => op::wmb,
            Self::wmh(_) => op::wmh,
            Self::wmw(_) => op::wmw,
            Self::wmd(_) => op::wmd,
            Self::wmf(_) => op::wmf,
            Self::jtr(_) => op::jtr,
            Self::jlr(_) => op::jlr,
            Self::mov(_) => op::mov,
            Self::and(_) => op::and,
            Self::or(_) => op::or,
            Self::xor(_) => op::xor,
            Self::shl(_) => op::shl,
            Self::shr(_) => op::shr,
            Self::shrs(_) => op::shrs,
            Self::add(_) => op::add,
            Self::sub(_) => op::sub,
            Self::mul(_) => op::mul,
            Self::muls(_) => op::muls,
            Self::div(_) => op::div,
            Self::divs(_) => op::divs,
            Self::fcld(_) => op::fcld,
            Self::fclsd(_) => op::fclsd,
            Self::fcdl(_) => op::fcdl,
            Self::fcdls(_) => op::fcdls,
            Self::feq(_) => op::feq,
            Self::flt(_) => op::flt,
            Self::fle(_) => op::fle,
            Self::fadd(_) => op::fadd,
            Self::fsub(_) => op::fsub,
            Self::fmul(_) => op::fmul,
            Self::fdiv(_) => op::fdiv,
            Self::fmov(_) => op::fmov,
            Self::fmbrf(_) => op::fmbrf,
            Self::fmbfr(_) => op::fmbfr,
            Self::cmp(_) => op::cmp,
            Self::cmps(_) => op::cmps,
            Self::fcmp(_) => op::fcmp,
            Self::llr(_) => op::llr,
            Self::slr(_) => op::slr,
            Self::rlr(_) => op::rlr,
            Self::wlr(_) => op::wlr,
            Self::zero(_) => op::zero,
            Self::not(_) => op::not,
            Self::lpc(_) => op::lpc,
            Self::rtl => op::rtl,
            Self::nop => op::nop,
            Self::hlt => op::hlt,
        }
    }

    /// Decodes a raw 32-bit word from memory into an Instruction.
    #[inline]
    pub fn decode(word: u32) -> Result<Self, Trap> {
        // Extract the 8-bit opcode (bits 31..24)
        let opcode = (word >> 24) as u8;

        match opcode {
            // --- Immediate ALU (8-bit opcode, rd, 19-bit immediate) ---
            op::ldi => Ok(Self::ldi(Self::decode_r1_imm19(word))),
            op::addi => Ok(Self::addi(Self::decode_r1_imm19(word))),
            op::subi => Ok(Self::subi(Self::decode_r1_imm19(word))),
            op::muli => Ok(Self::muli(Self::decode_r1_imm19(word))),
            op::divi => Ok(Self::divi(Self::decode_r1_imm19(word))),
            op::shli => Ok(Self::shli(Self::decode_r1_imm19(word))),
            op::shri => Ok(Self::shri(Self::decode_r1_imm19(word))),
            op::shrsi => Ok(Self::shrsi(Self::decode_r1_imm19(word))),
            op::andi => Ok(Self::andi(Self::decode_r1_imm19(word))),
            op::ori => Ok(Self::ori(Self::decode_r1_imm19(word))),
            op::xori => Ok(Self::xori(Self::decode_r1_imm19(word))),
            op::sxtw => Ok(Self::sxtw(Self::decode_r1(word))),
            op::uxtw => Ok(Self::uxtw(Self::decode_r1(word))),

            // --- Conditional jumps (8-bit opcode, rs, 19-bit word offset) ---
            op::jez => Ok(Self::jez(Self::decode_r1_imm19(word))),
            op::jnz => Ok(Self::jnz(Self::decode_r1_imm19(word))),
            op::jgz => Ok(Self::jgz(Self::decode_r1_imm19(word))),
            op::jlz => Ok(Self::jlz(Self::decode_r1_imm19(word))),
            op::jmp => Ok(Self::jmp(Self::decode_imm24(word))),
            op::jlw => Ok(Self::jlw(Self::decode_imm24(word))),

            // --- Memory operations (8-bit opcode, rd/src, rs, pre, wb, 12-bit imm) ---
            op::rmb => Ok(Self::rmb(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmbs => Ok(Self::rmbs(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmh => Ok(Self::rmh(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmhs => Ok(Self::rmhs(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmw => Ok(Self::rmw(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmws => Ok(Self::rmws(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmd => Ok(Self::rmd(Self::decode_r1r2_pre_wb_imm12(word))),
            op::rmf => Ok(Self::rmf(Self::decode_r1r2_pre_wb_imm12(word))),
            op::wmb => Ok(Self::wmb(Self::decode_r1r2_pre_wb_imm12(word))),
            op::wmh => Ok(Self::wmh(Self::decode_r1r2_pre_wb_imm12(word))),
            op::wmw => Ok(Self::wmw(Self::decode_r1r2_pre_wb_imm12(word))),
            op::wmd => Ok(Self::wmd(Self::decode_r1r2_pre_wb_imm12(word))),
            op::wmf => Ok(Self::wmf(Self::decode_r1r2_pre_wb_imm12(word))),

            // Register-based control flow (reads a register, writes none but LR)
            op::jtr => Ok(Self::jtr(Self::decode_r1(word))),
            op::jlr => Ok(Self::jlr(Self::decode_r1(word))),

            // --- Register ALU (rd, rs; the two-result ops add rs2) ---
            op::mov => Ok(Self::mov(Self::decode_r1r2(word))),
            op::and => Ok(Self::and(Self::decode_r1r2(word))),
            op::or => Ok(Self::or(Self::decode_r1r2(word))),
            op::xor => Ok(Self::xor(Self::decode_r1r2(word))),
            op::shl => Ok(Self::shl(Self::decode_r1r2(word))),
            op::shr => Ok(Self::shr(Self::decode_r1r2(word))),
            op::shrs => Ok(Self::shrs(Self::decode_r1r2(word))),
            op::add => Ok(Self::add(Self::decode_r1r2(word))),
            op::sub => Ok(Self::sub(Self::decode_r1r2(word))),
            op::mul => Ok(Self::mul(Self::decode_r1r2r3(word))),
            op::muls => Ok(Self::muls(Self::decode_r1r2r3(word))),
            op::div => Ok(Self::div(Self::decode_r1r2r3(word))),
            op::divs => Ok(Self::divs(Self::decode_r1r2r3(word))),
            op::fcld => Ok(Self::fcld(Self::decode_r1r2(word))),
            op::fclsd => Ok(Self::fclsd(Self::decode_r1r2(word))),
            op::fcdl => Ok(Self::fcdl(Self::decode_r1r2(word))),
            op::fcdls => Ok(Self::fcdls(Self::decode_r1r2(word))),
            op::feq => Ok(Self::feq(Self::decode_r1r2r3(word))),
            op::flt => Ok(Self::flt(Self::decode_r1r2r3(word))),
            op::fle => Ok(Self::fle(Self::decode_r1r2r3(word))),
            op::fadd => Ok(Self::fadd(Self::decode_r1r2(word))),
            op::fsub => Ok(Self::fsub(Self::decode_r1r2(word))),
            op::fmul => Ok(Self::fmul(Self::decode_r1r2(word))),
            op::fdiv => Ok(Self::fdiv(Self::decode_r1r2(word))),
            op::fmov => Ok(Self::fmov(Self::decode_r1r2(word))),
            op::fmbrf => Ok(Self::fmbrf(Self::decode_r1r2(word))),
            op::fmbfr => Ok(Self::fmbfr(Self::decode_r1r2(word))),
            op::cmp => Ok(Self::cmp(Self::decode_r1r2r3(word))),
            op::cmps => Ok(Self::cmps(Self::decode_r1r2r3(word))),
            op::fcmp => Ok(Self::fcmp(Self::decode_r1r2r3(word))),

            // LR specific ops
            op::llr => Ok(Self::llr(Self::decode_r1(word))),
            op::slr => Ok(Self::slr(Self::decode_r1(word))),
            op::rlr => Ok(Self::rlr(Self::decode_r1_pre_wb_imm17(word))),
            op::wlr => Ok(Self::wlr(Self::decode_r1_pre_wb_imm17(word))),

            // Single register
            op::zero => Ok(Self::zero(Self::decode_r1(word))),
            op::not => Ok(Self::not(Self::decode_r1(word))),
            op::lpc => Ok(Self::lpc(Self::decode_r1_imm19(word))),

            // --- Zero-Operand ---
            op::rtl => Ok(Self::rtl),
            op::nop => Ok(Self::nop),
            op::hlt => Ok(Self::hlt),

            // Fallback for unimplemented or invalid opcodes
            _ => Err(Trap::IllegalInstruction),
        }
    }
}

// --- Dispatch form -----------------------------------------------------------
//
// `Instruction` is organised for *representing* an instruction: 74 variants,
// each with its own payload shape. That is the right type for decoding and for
// tests, but the wrong type for dispatch. A 12-byte enum has to be
// reconstructed field by field before the `match`, because the variant -- and
// so the layout -- is not known until after the jump table; that costs 11 host
// instructions on every cache hit.
//
// `Inst` is the dispatch form, packed into one `u64`. It is deliberately a
// *scalar* and not a struct: LLVM eagerly decomposes a struct (or an enum) into
// its fields before the jump table, which is the very cost this is meant to
// avoid. A `u64` stays in one register, the opcode is a shift, and each arm
// shifts out only the field it needs. Fields are pre-positioned at fill time,
// so the arm's extraction is a shift/and with no masking of widths.
//
// Layout (bit positions):
//
//     imm   0..32    sign-extended i32
//     rd   32..37
//     rs   37..42
//     rs2  42..47    (three-register ops)
//     pre  47        (memory / LR ops)
//     wb   48        (memory / LR ops)
//     op   56..64

const RD_SHIFT: u32 = 32;
const RS_SHIFT: u32 = 37;
const RS2_SHIFT: u32 = 42;
const PRE_BIT: u32 = 47;
const WB_BIT: u32 = 48;
const OP_SHIFT: u32 = 56;

const R0: RegId = RegId::new(0);

#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct PackedInstruction(u64);

impl PackedInstruction {
    pub const NOP: PackedInstruction = PackedInstruction((op::nop as u64) << OP_SHIFT);

    // --- constructors, used once per icache fill ---

    #[inline]
    fn i(op: u8, rd: RegId, imm: i32) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (imm as u32 as u64),
        )
    }

    #[inline]
    fn rr(op: u8, rd: RegId, rs: RegId) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (((rs.raw() & 0x1F) as u64) << RS_SHIFT),
        )
    }

    #[inline]
    fn rrr(op: u8, rd: RegId, rs: RegId, rs2: RegId) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (((rs.raw() & 0x1F) as u64) << RS_SHIFT)
                | (((rs2.raw() & 0x1F) as u64) << RS2_SHIFT),
        )
    }

    #[inline]
    fn mem(op: u8, rd: RegId, rs: RegId, pre: bool, wb: bool, imm: i32) -> PackedInstruction {
        PackedInstruction(
            ((op as u64) << OP_SHIFT)
                | (((rd.raw() & 0x1F) as u64) << RD_SHIFT)
                | (((rs.raw() & 0x1F) as u64) << RS_SHIFT)
                | ((pre as u64) << PRE_BIT)
                | ((wb as u64) << WB_BIT)
                | (imm as u32 as u64),
        )
    }

    /// One register, no second operand (single-register ops, jtr/jlr, llr/slr).
    #[inline]
    fn r(op: u8, rd: RegId) -> PackedInstruction {
        PackedInstruction::rr(op, rd, R0)
    }

    /// Opcode only (rtl, nop, hlt).
    #[inline]
    fn bare(op: u8) -> PackedInstruction {
        PackedInstruction((op as u64) << OP_SHIFT)
    }

    // --- accessors, used on every hit ---

    #[inline]
    pub fn op(self) -> u8 {
        (self.0 >> OP_SHIFT) as u8
    }

    #[inline]
    pub fn rd(self) -> RegId {
        RegId::new(((self.0 >> RD_SHIFT) & 0x1F) as u32)
    }

    #[inline]
    pub fn rs(self) -> RegId {
        RegId::new(((self.0 >> RS_SHIFT) & 0x1F) as u32)
    }

    #[inline]
    pub fn rs2(self) -> RegId {
        RegId::new(((self.0 >> RS2_SHIFT) & 0x1F) as u32)
    }

    #[inline]
    pub fn pre(self) -> bool {
        (self.0 >> PRE_BIT) & 1 != 0
    }

    #[inline]
    pub fn wb(self) -> bool {
        (self.0 >> WB_BIT) & 1 != 0
    }

    #[inline]
    pub fn imm(self) -> i32 {
        self.0 as u32 as i32
    }
}

/// Conversion from the semantic type. Runs once per icache fill; the opcode is
/// recovered from the variant through `Instruction::opcode`, which reads it out
/// of `opcode`, so the arms below carry the operand shape and nothing else.
impl From<Instruction> for PackedInstruction {
    fn from(i: Instruction) -> Self {
        use Instruction::*;
        let op = i.opcode();
        match i {
            // Immediate ALU: rd, imm19
            ldi((rd, imm)) => PackedInstruction::i(op, rd, imm),
            addi((rd, imm)) => PackedInstruction::i(op, rd, imm),
            subi((rd, imm)) => PackedInstruction::i(op, rd, imm),
            muli((rd, imm)) => PackedInstruction::i(op, rd, imm),
            divi((rd, imm)) => PackedInstruction::i(op, rd, imm),
            shli((rd, imm)) => PackedInstruction::i(op, rd, imm),
            shri((rd, imm)) => PackedInstruction::i(op, rd, imm),
            shrsi((rd, imm)) => PackedInstruction::i(op, rd, imm),
            andi((rd, imm)) => PackedInstruction::i(op, rd, imm),
            ori((rd, imm)) => PackedInstruction::i(op, rd, imm),
            xori((rd, imm)) => PackedInstruction::i(op, rd, imm),
            sxtw(rd) => PackedInstruction::r(op, rd),
            uxtw(rd) => PackedInstruction::r(op, rd),

            // Conditional jumps: register in the r1 field, imm19 word offset
            jez((rd, imm)) => PackedInstruction::i(op, rd, imm),
            jnz((rd, imm)) => PackedInstruction::i(op, rd, imm),
            jgz((rd, imm)) => PackedInstruction::i(op, rd, imm),
            jlz((rd, imm)) => PackedInstruction::i(op, rd, imm),
            jmp(imm) => PackedInstruction::i(op, R0, imm),
            jlw(imm) => PackedInstruction::i(op, R0, imm),

            // Memory: rd/src, rs, pre, wb, imm12
            rmb((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmbs((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmh((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmhs((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmw((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmws((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmd((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            rmf((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            wmb((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            wmh((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            wmw((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            wmd((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),
            wmf((rd, rs, pre, wb, imm)) => PackedInstruction::mem(op, rd, rs, pre, wb, imm as i32),

            // Register-based control flow
            jtr(rd) => PackedInstruction::r(op, rd),
            jlr(rd) => PackedInstruction::r(op, rd),

            // Register ALU: rd, rs
            mov((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            and((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            or((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            xor((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            shl((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            shr((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            shrs((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            add((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            sub((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            // two-result ops: rd, rs, rs2
            mul((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            muls((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            div((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            divs((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            fcld((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fclsd((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fcdl((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fcdls((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            feq((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            flt((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            fle((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            fadd((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fsub((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fmul((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fdiv((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            cmp((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            cmps((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            fcmp((rd, rs, rs2)) => PackedInstruction::rrr(op, rd, rs, rs2),
            fmov((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fmbrf((rd, rs)) => PackedInstruction::rr(op, rd, rs),
            fmbfr((rd, rs)) => PackedInstruction::rr(op, rd, rs),

            // LR ops
            llr(rd) => PackedInstruction::r(op, rd),
            slr(rd) => PackedInstruction::r(op, rd),
            rlr((rd, pre, wb, imm)) => PackedInstruction::mem(op, rd, R0, pre, wb, imm),
            wlr((rd, pre, wb, imm)) => PackedInstruction::mem(op, rd, R0, pre, wb, imm),

            // Single register
            zero(rd) => PackedInstruction::r(op, rd),
            not(rd) => PackedInstruction::r(op, rd),
            lpc((rd, imm)) => PackedInstruction::i(op, rd, imm),

            // Zero-operand
            rtl => PackedInstruction::bare(op),
            nop => PackedInstruction::bare(op),
            hlt => PackedInstruction::bare(op),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::RULESET;

    /// The number now lives in one place, so the thing left to get wrong is a
    /// name: `opcode()` could hand `PackedInstruction::from` a constant that is
    /// not the one `decode` matched on, and the word would then say a different
    /// instruction from the variant that ran. This catches that, because the
    /// packed opcode is compared with the byte the word was built from. A
    /// *transposed* pair of constants (`cmp` and `cmps` swapped, say) decodes
    /// and encodes consistently and survives this test -- that is what the
    /// ruleset comparison below is for.
    #[test]
    fn every_decodable_opcode_encodes_under_its_own_number() {
        let mut decoded = Vec::new();
        for byte in 0x00u16..=0xFF {
            let word = (byte as u32) << 24;
            let Ok(inst) = Instruction::decode(word) else {
                continue;
            };
            decoded.push(byte as u8);
            assert_eq!(inst.opcode(), byte as u8, "{inst:?} names another constant");
            assert_eq!(
                PackedInstruction::from(inst).op(),
                byte as u8,
                "{inst:?} encoded under a different opcode than it decoded from"
            );
        }
        assert_eq!(decoded.len(), 74, "the count moved: {decoded:02X?}");
    }

    /// The ruleset is the third copy of the table, in a language Rust cannot
    /// check, so the check is textual and both sides are read as source: the
    /// constants here, the rules in the embedded `.asm`. Matching on the
    /// mnemonic is the point of the lower-case names -- `opcode::cmps` and the
    /// `cmps` rule are the same spelling, so a disagreement is a real one.
    #[test]
    fn ruleset_matches_the_opcode_table() {
        assert_eq!(ruleset_rules(), table_constants());
    }

    /// `(mnemonic, opcode)` for every rule in `asm/artisa.ruleset.asm`. The
    /// opcode is on the rule's own line for a one-line rule and on a later line
    /// for the block form (`jez` and the other asserted jumps), so the mnemonic
    /// is remembered until the `$le(0x..)` it belongs to turns up.
    fn ruleset_rules() -> Vec<(String, u8)> {
        let mut rules = Vec::new();
        let mut mnemonic: Option<String> = None;
        for line in RULESET.lines() {
            let line = line.trim_start();
            if line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            // A rule opens with its mnemonic and a space. The operand subrules
            // open with `{rs: reg}` or `[{rs: reg}]`, so they are skipped here
            // and inherit nothing.
            if line.contains("=>")
                && let Some(first) = line.split_whitespace().next()
                && first
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            {
                mnemonic = Some(first.to_string());
            }
            if let Some(at) = line.find("$le(0x") {
                let opcode = u8::from_str_radix(&line[at + 6..at + 8], 16).expect("hex opcode");
                let mnemonic = mnemonic.as_ref().expect("opcode before any rule");
                rules.push((mnemonic.clone(), opcode));
            }
        }
        // An alias rule (a spelling that assembles to an existing word) repeats
        // both the mnemonic and the opcode, so identical pairs are folded away
        // here; a rule that is not a duplicate still has to match the table.
        rules.sort_by_key(|(_, opcode)| *opcode);
        rules.dedup();
        rules
    }

    /// `(mnemonic, opcode)` from `opcode.rs`, parsed out of its own source so
    /// that the names are compared and not only the numbers: a constant is a
    /// value, and its spelling is the only thing tying it to a mnemonic.
    fn table_constants() -> Vec<(String, u8)> {
        let mut table: Vec<(String, u8)> = include_str!("opcode.rs")
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix("pub(crate) const ")?;
                let (name, value) = rest.split_once(": u8 = 0x")?;
                let opcode = u8::from_str_radix(value.trim_end_matches(';'), 16).ok()?;
                Some((name.to_string(), opcode))
            })
            .collect();
        table.sort_by_key(|(_, opcode)| *opcode);
        table
    }
}
