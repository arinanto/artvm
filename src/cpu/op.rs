use std::cmp::Ordering;

use crate::{
    cpu::{CpuState, EMPTY_ICACHE_ENTRY, ICACHE_LEN},
    error::Trap,
    instruction::PackedInstruction,
    memory::Memory,
    register::RegId,
};

/// What the loop should do after an instruction ran. Nothing in `step` writes
/// `PC`, so this choice is explicit instead of implied by arithmetic on it.
pub(in crate::cpu) enum NextStep {
    /// Fall through to the next word: the loop adds 4 to `PC`.
    Continue,
    /// Continue at this absolute byte address: the loop assigns it to `PC`.
    Jump(u64),
    /// Stop the run. The loop still adds 4 to `PC` first, so the dump ends one
    /// word past the `hlt`.
    Halt,
}

/// Puts a NaN result on one canonical bit pattern instead of whatever the
/// host's f64 carried. IEEE leaves the payload implementation-defined, so
/// without this two runs on two machines could disagree on the bits a NaN
/// produces, and a hand-written NaN in data could survive one operation and
/// not the next. 0x7FF8_0000_0000_0000 is the standard quiet NaN: sign 0, all
/// exponent bits set, quiet bit set, payload 0. Non-NaN values pass through
/// untouched.
#[inline]
fn f64_to_canon_bits(val: f64) -> f64 {
    if val.is_nan() {
        f64::from_bits(0x7FF8_0000_0000_0000) // Canonical quiet NaN
    } else {
        val
    }
}

/// Computes the address for a memory operand and commits the register
/// adjustment where the two flags say to. `pre` false is post: return the old
/// value and move the register afterwards. `pre` true returns the new value,
/// and `wb` decides whether the register is moved at all, so pre without
/// writeback is offset addressing -- the address is base + imm and the
/// register ends where it started. Wrapping in every mode.
///
/// Post and pre write the register before the caller attempts the access, and
/// write it even when the immediate is 0, so a faulting load or store leaves
/// the pointer already moved. Offset is the exception: its write-back is the
/// old value, so a fault leaves the register exactly as it was.
#[inline]
fn indexed_addr(
    state: &mut CpuState,
    reg: RegId,
    pre: bool,
    wb: bool,
    imm: i32,
) -> Result<u64, Trap> {
    let base = state.gprs[reg];
    let updated = base.wrapping_add_signed(imm as i64);
    state.gprs[reg] = if wb { updated } else { base };

    Ok(match pre {
        false => base,
        true => updated,
    })
}

#[inline]
fn invalidate_icache_range(state: &mut CpuState, addr: u64, len: u64) {
    let start_pc = addr & !0b11;
    let end_pc = (addr.saturating_add(len.saturating_sub(1))) & !0b11;

    let mut pc = start_pc;
    while pc <= end_pc {
        let cache_idx = ((pc >> 2) as usize) & ICACHE_LEN - 1;
        let entry = &state.icache[cache_idx];
        if entry.addr == pc {
            state.icache[cache_idx] = EMPTY_ICACHE_ENTRY;
        }
        pc += 4;
    }
}

/// Computes the target of a `jez..jmp`: a 24-bit signed *word* offset added to
/// this instruction's own address, which is what `PC` still holds. The result
/// is the final byte address -- the caller must not add 4 to it.
#[inline]
pub(in crate::cpu) fn jump_relative_if(
    state: &CpuState,
    condition: bool,
    imm: i32,
) -> Result<NextStep, Trap> {
    if !condition {
        return Ok(NextStep::Continue);
    }

    let jmp_byte = (imm as i64) * 4; // Jump one word at a time (imm is word not bytes)

    let target = state
        .pc
        .checked_add_signed(jmp_byte)
        .ok_or(Trap::JumpRelativeToBeyondAddress)?;

    Ok(NextStep::Jump(target))
}

#[inline]
pub(in crate::cpu) fn read_mem<T>(
    state: &mut CpuState,
    inst: PackedInstruction,
    read_fn: fn(&Memory, u64) -> Result<T, Trap>,
    extend: fn(T) -> u64,
) -> Result<NextStep, Trap> {
    let addr = indexed_addr(state, inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
    let data = read_fn(&state.memory, addr)?;
    state.gprs[inst.rd()] = extend(data);
    Ok(NextStep::Continue)
}

#[inline]
pub(in crate::cpu) fn write_mem<T>(
    state: &mut CpuState,
    inst: PackedInstruction,
    write_fn: fn(&mut Memory, u64, T) -> Result<(), Trap>,
    trunc: fn(u64) -> T,
) -> Result<NextStep, Trap> {
    let addr = indexed_addr(state, inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
    write_fn(&mut state.memory, addr, trunc(state.gprs[inst.rd()]))?;

    // Only invalidate if the write landed in executable RAM (0x01...)
    if (addr >> 56) == 0x01 {
        invalidate_icache_range(state, addr, std::mem::size_of::<T>() as u64);
    }

    Ok(NextStep::Continue)
}

// --- Immediate ALU: rd, imm19 ---

/// ldi rd, #imm                     rd = sign-extended immediate
#[inline]
pub(in crate::cpu) fn ldi(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = inst.imm() as u64;
    Ok(NextStep::Continue)
}

/// addi rd, #imm                    rd wrapping_add imm
#[inline]
pub(in crate::cpu) fn addi(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.gprs[inst.rd()].wrapping_add(inst.imm() as u64);
    Ok(NextStep::Continue)
}

/// subi rd, #imm                    rd wrapping_sub imm
#[inline]
pub(in crate::cpu) fn subi(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.gprs[inst.rd()].wrapping_sub(inst.imm() as u64);
    Ok(NextStep::Continue)
}

/// muli rd, #imm                    rd wrapping_mul imm
#[inline]
pub(in crate::cpu) fn muli(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.gprs[inst.rd()].wrapping_mul(inst.imm() as u64);
    Ok(NextStep::Continue)
}

/// divi rd, #imm                    signed; 0 divisor -> 0
#[inline]
pub(in crate::cpu) fn divi(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    if inst.imm() == 0 {
        state.gprs[inst.rd()] = 0; // AArch64 style zero on div by zero
    } else {
        state.gprs[inst.rd()] =
            (state.gprs[inst.rd()] as i64).wrapping_div(inst.imm() as i64) as u64;
    }
    Ok(NextStep::Continue)
}

/// shli rd, #imm                    rd <<= imm
#[inline]
pub(in crate::cpu) fn shli(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let shift = u32::try_from(inst.imm()).map_err(|_| Trap::IllegalOperand)?;
    state.gprs[inst.rd()] = state.gprs[inst.rd()]
        .checked_shl(shift)
        .ok_or(Trap::IllegalOperand)?;
    Ok(NextStep::Continue)
}

/// shri rd, #imm                    rd >>= imm, logical
#[inline]
pub(in crate::cpu) fn shri(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let shift = u32::try_from(inst.imm()).map_err(|_| Trap::IllegalOperand)?;
    state.gprs[inst.rd()] = state.gprs[inst.rd()]
        .checked_shr(shift)
        .ok_or(Trap::IllegalOperand)?;
    Ok(NextStep::Continue)
}

/// shrsi rd, #imm                   rd >>= imm, arithmetic
#[inline]
pub(in crate::cpu) fn shrsi(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let shift = u32::try_from(inst.imm()).map_err(|_| Trap::IllegalOperand)?;
    state.gprs[inst.rd()] = (state.gprs[inst.rd()] as i64)
        .checked_shr(shift)
        .ok_or(Trap::IllegalOperand)? as u64;
    Ok(NextStep::Continue)
}

/// andi rd, #imm                    rd &= sign-extended immediate
#[inline]
pub(in crate::cpu) fn andi(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] &= inst.imm() as u64;
    Ok(NextStep::Continue)
}

/// ori rd, #imm                     rd |= sign-extended immediate
#[inline]
pub(in crate::cpu) fn ori(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] |= inst.imm() as u64;
    Ok(NextStep::Continue)
}

/// xori rd, #imm                    rd ^= sign-extended immediate
#[inline]
pub(in crate::cpu) fn xori(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] ^= inst.imm() as u64;
    Ok(NextStep::Continue)
}

/// sxtw rd                          rd = sign-extend low 32 bits
#[inline]
pub(in crate::cpu) fn sxtw(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = i64::from(state.gprs[inst.rd()] as u32 as i32) as u64;
    Ok(NextStep::Continue)
}

/// uxtw rd                          rd = zero-extend low 32 bits
#[inline]
pub(in crate::cpu) fn uxtw(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = u64::from(state.gprs[inst.rd()] as u32);
    Ok(NextStep::Continue)
}

// --- Memory float ops ---

/// rmf rd, [rs, ...]                f-bank double from memory
#[inline]
pub(in crate::cpu) fn rmf(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let addr = indexed_addr(state, inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
    let data = state.memory.read_double(addr)?;
    state.fprs[inst.rd()] = f64::from_bits(data);
    Ok(NextStep::Continue)
}

/// wmf [rs, ...], fd                f-bank double to memory
#[inline]
pub(in crate::cpu) fn wmf(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let addr = indexed_addr(state, inst.rs(), inst.pre(), inst.wb(), inst.imm())?;
    let data = state.fprs[inst.rd()].to_bits();
    state.memory.write_double(addr, data)?;

    // Only invalidate if the write landed in executable RAM (0x01...)
    if (addr >> 56) == 0x01 {
        invalidate_icache_range(state, addr, 8);
    }

    Ok(NextStep::Continue)
}

// --- Register ALU: rd, rs; the two-result ops add rs2 ---

/// mov rd, rs
#[inline]
pub(in crate::cpu) fn mov(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.gprs[inst.rs()];
    Ok(NextStep::Continue)
}

/// and rd, rs
#[inline]
pub(in crate::cpu) fn and(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] &= state.gprs[inst.rs()];
    Ok(NextStep::Continue)
}

/// or rd, rs
#[inline]
pub(in crate::cpu) fn or(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] |= state.gprs[inst.rs()];
    Ok(NextStep::Continue)
}

/// xor rd, rs
#[inline]
pub(in crate::cpu) fn xor(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] ^= state.gprs[inst.rs()];
    Ok(NextStep::Continue)
}

/// shl rd, rs                       rs is the count, 0..=63
#[inline]
pub(in crate::cpu) fn shl(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let shift = u32::try_from(state.gprs[inst.rs()]).map_err(|_| Trap::IllegalOperand)?;
    state.gprs[inst.rd()] = state.gprs[inst.rd()]
        .checked_shl(shift)
        .ok_or(Trap::IllegalOperand)?;
    Ok(NextStep::Continue)
}

/// shr rd, rs                       logical
#[inline]
pub(in crate::cpu) fn shr(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let shift = u32::try_from(state.gprs[inst.rs()]).map_err(|_| Trap::IllegalOperand)?;
    state.gprs[inst.rd()] = state.gprs[inst.rd()]
        .checked_shr(shift)
        .ok_or(Trap::IllegalOperand)?;
    Ok(NextStep::Continue)
}

/// shrs rd, rs                      arithmetic
#[inline]
pub(in crate::cpu) fn shrs(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let shift = u32::try_from(state.gprs[inst.rs()]).map_err(|_| Trap::IllegalOperand)?;
    state.gprs[inst.rd()] = (state.gprs[inst.rd()] as i64)
        .checked_shr(shift)
        .ok_or(Trap::IllegalOperand)? as u64;
    Ok(NextStep::Continue)
}

/// add rd, rs
#[inline]
pub(in crate::cpu) fn add(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.gprs[inst.rd()].wrapping_add(state.gprs[inst.rs()]);
    Ok(NextStep::Continue)
}

/// sub rd, rs
#[inline]
pub(in crate::cpu) fn sub(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.gprs[inst.rd()].wrapping_sub(state.gprs[inst.rs()]);
    Ok(NextStep::Continue)
}

// The four two-result ops: Rs1 is only ever read, Rs2 only ever written. The
// operand is hoisted into a local before anything is stored, which is what
// makes `rs1 == rs2` legal and well defined.

/// mul rd, rs1, rs2                 rd = low half, rs2 = high half
#[inline]
pub(in crate::cpu) fn mul(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let rs2 = inst.rs2();
    let rhs = state.gprs[inst.rs()] as u128;
    let prod: u128 = (state.gprs[inst.rd()] as u128) * rhs;
    state.gprs[inst.rd()] = prod as u64;
    state.gprs[rs2] = (prod >> 64) as u64;
    Ok(NextStep::Continue)
}

/// muls rd, rs1, rs2                signed, two results
#[inline]
pub(in crate::cpu) fn muls(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let rs2 = inst.rs2();
    let lhs = (state.gprs[inst.rd()] as i64) as i128;
    let rhs = (state.gprs[inst.rs()] as i64) as i128;
    let bits = (lhs * rhs) as u128;
    state.gprs[inst.rd()] = bits as u64;
    state.gprs[rs2] = (bits >> 64) as u64;
    Ok(NextStep::Continue)
}

/// div rd, rs1, rs2                 rd = quotient, rs2 = remainder
#[inline]
pub(in crate::cpu) fn div(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let rs2 = inst.rs2();
    let divisor = state.gprs[inst.rs()];
    if divisor == 0 {
        state.gprs[inst.rd()] = 0;
        state.gprs[rs2] = 0;
    } else {
        let dividend = state.gprs[inst.rd()];
        state.gprs[inst.rd()] = dividend / divisor;
        state.gprs[rs2] = dividend % divisor;
    }
    Ok(NextStep::Continue)
}

/// divs rd, rs1, rs2                signed, two results
#[inline]
pub(in crate::cpu) fn divs(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let rs2 = inst.rs2();
    let divisor = state.gprs[inst.rs()] as i64;
    if divisor == 0 {
        state.gprs[inst.rd()] = 0;
        state.gprs[rs2] = 0;
    } else {
        let dividend = state.gprs[inst.rd()] as i64;
        state.gprs[inst.rd()] = dividend.wrapping_div(divisor) as u64;
        state.gprs[rs2] = dividend.wrapping_rem(divisor) as u64;
    }
    Ok(NextStep::Continue)
}

// --- Float: rd, rs (the compares take rs2) ---

/// fcld  rd, rs                     int -> float bits
#[inline]
pub(in crate::cpu) fn fcld(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let float_val = state.gprs[inst.rs()] as f64;
    state.fprs[inst.rd()] = float_val;
    Ok(NextStep::Continue)
}

/// fclsd rd, rs                     signed int -> float bits
#[inline]
pub(in crate::cpu) fn fclsd(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let int_val = state.gprs[inst.rs()] as i64;
    let float_val = int_val as f64;
    state.fprs[inst.rd()] = f64_to_canon_bits(float_val);
    Ok(NextStep::Continue)
}

/// fcdl  rd, rs                     float bits -> int
#[inline]
pub(in crate::cpu) fn fcdl(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let float_val = state.fprs[inst.rs()];
    state.gprs[inst.rd()] = float_val as u64;
    Ok(NextStep::Continue)
}

/// fcdls rd, rs                     float bits -> signed int
#[inline]
pub(in crate::cpu) fn fcdls(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let float_val = state.fprs[inst.rs()];
    state.gprs[inst.rd()] = (float_val as i64) as u64;
    Ok(NextStep::Continue)
}

/// feq rd, rs1, rs2
#[inline]
pub(in crate::cpu) fn feq(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rs()];
    let rhs = state.fprs[inst.rs2()];
    state.gprs[inst.rd()] = u64::from(lhs == rhs);
    Ok(NextStep::Continue)
}

/// flt rd, rs1, rs2
#[inline]
pub(in crate::cpu) fn flt(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rs()];
    let rhs = state.fprs[inst.rs2()];
    state.gprs[inst.rd()] = u64::from(lhs < rhs);
    Ok(NextStep::Continue)
}

/// fle rd, rs1, rs2
#[inline]
pub(in crate::cpu) fn fle(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rs()];
    let rhs = state.fprs[inst.rs2()];
    state.gprs[inst.rd()] = u64::from(lhs <= rhs);
    Ok(NextStep::Continue)
}

/// fadd rd, rs
#[inline]
pub(in crate::cpu) fn fadd(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rd()];
    let rhs = state.fprs[inst.rs()];
    let res = lhs + rhs;
    state.fprs[inst.rd()] = f64_to_canon_bits(res);
    Ok(NextStep::Continue)
}

/// fsub rd, rs
#[inline]
pub(in crate::cpu) fn fsub(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rd()];
    let rhs = state.fprs[inst.rs()];
    let res = lhs - rhs;
    state.fprs[inst.rd()] = f64_to_canon_bits(res);
    Ok(NextStep::Continue)
}

/// fmul rd, rs
#[inline]
pub(in crate::cpu) fn fmul(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rd()];
    let rhs = state.fprs[inst.rs()];
    let res = lhs * rhs;
    state.fprs[inst.rd()] = f64_to_canon_bits(res);
    Ok(NextStep::Continue)
}

/// fdiv rd, rs
#[inline]
pub(in crate::cpu) fn fdiv(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let lhs = state.fprs[inst.rd()];
    let rhs = state.fprs[inst.rs()];
    let res = lhs / rhs;
    state.fprs[inst.rd()] = f64_to_canon_bits(res);
    Ok(NextStep::Continue)
}

/// fmov fd, fs
#[inline]
pub(in crate::cpu) fn fmov(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.fprs[inst.rd()] = state.fprs[inst.rs()];
    Ok(NextStep::Continue)
}

/// fmbrf fd, rs                     GP register -> f-bank, bits only
#[inline]
pub(in crate::cpu) fn fmbrf(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.fprs[inst.rd()] = f64::from_bits(state.gprs[inst.rs()]);
    Ok(NextStep::Continue)
}

/// fmbfr rd, fs                     f-bank -> GP register, bits only
#[inline]
pub(in crate::cpu) fn fmbfr(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.fprs[inst.rs()].to_bits();
    Ok(NextStep::Continue)
}

// --- Comparisons: result is -1, 0 or 1 ---

/// cmp rd, rs1, rs2
#[inline]
pub(in crate::cpu) fn cmp(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let a = state.gprs[inst.rs()];
    let b = state.gprs[inst.rs2()];
    state.gprs[inst.rd()] = match a.cmp(&b) {
        Ordering::Less => u64::MAX,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    };
    Ok(NextStep::Continue)
}

/// cmps rd, rs1, rs2
#[inline]
pub(in crate::cpu) fn cmps(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let a = state.gprs[inst.rs()] as i64;
    let b = state.gprs[inst.rs2()] as i64;
    state.gprs[inst.rd()] = match a.cmp(&b) {
        Ordering::Less => u64::MAX,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    };
    Ok(NextStep::Continue)
}

/// fcmp rd, rs1, rs2
#[inline]
pub(in crate::cpu) fn fcmp(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    let a = state.fprs[inst.rs()];
    let b = state.fprs[inst.rs2()];
    let ord = if a == b {
        Ordering::Equal
    } else {
        a.total_cmp(&b)
    };
    state.gprs[inst.rd()] = match ord {
        Ordering::Less => u64::MAX,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    };
    Ok(NextStep::Continue)
}

// --- LR ops ---

/// llr rs                           LR = rs
#[inline]
pub(in crate::cpu) fn llr(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.lr = state.gprs[inst.rd()];
    Ok(NextStep::Continue)
}

/// slr rd                           rd = LR
#[inline]
pub(in crate::cpu) fn slr(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.lr;
    Ok(NextStep::Continue)
}

/// rlr rd, [rs, ...]                LR = mem double
#[inline]
pub(in crate::cpu) fn rlr(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let addr = indexed_addr(state, inst.rd(), inst.pre(), inst.wb(), inst.imm())?;
    state.lr = state.memory.read_double(addr)?;
    Ok(NextStep::Continue)
}

/// wlr [rs, ...], LR                mem double = LR
#[inline]
pub(in crate::cpu) fn wlr(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    let addr = indexed_addr(state, inst.rd(), inst.pre(), inst.wb(), inst.imm())?;
    state.memory.write_double(addr, state.lr)?;

    if (addr >> 56) == 0x01 {
        invalidate_icache_range(state, addr, 8);
    }

    Ok(NextStep::Continue)
}

// --- Single register ---

/// zero rd
#[inline]
pub(in crate::cpu) fn zero(
    state: &mut CpuState,
    inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = 0;
    Ok(NextStep::Continue)
}

/// not rd
#[inline]
pub(in crate::cpu) fn not(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = !state.gprs[inst.rd()];
    Ok(NextStep::Continue)
}

/// lpc rd, #imm                     rd = PC + imm, wrapping
#[inline]
pub(in crate::cpu) fn lpc(state: &mut CpuState, inst: PackedInstruction) -> Result<NextStep, Trap> {
    state.gprs[inst.rd()] = state.pc.wrapping_add_signed(inst.imm() as i64);
    Ok(NextStep::Continue)
}

/// nop
#[inline]
pub(in crate::cpu) fn nop(
    _state: &mut CpuState,
    _inst: PackedInstruction,
) -> Result<NextStep, Trap> {
    Ok(NextStep::Continue)
}
