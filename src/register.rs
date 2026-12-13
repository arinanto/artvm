#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct RegId(u8);

impl RegId {
    #[inline(always)]
    pub const fn new(raw: u32) -> Self {
        Self((raw & 0x1F) as u8)
    }

    #[inline(always)]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

// Wrap your 32-register array so you can index it directly with RegId
pub struct GPRegister([u64; 32]);

impl GPRegister {
    pub const fn new(sp: u64) -> Self {
        let mut regs = [0; 32];
        regs[31] = sp; // Initialize R31 to top of RAM (stack pointer)
        Self(regs)
    }
}

impl std::ops::Index<RegId> for GPRegister {
    type Output = u64;

    #[inline(always)]
    fn index(&self, reg: RegId) -> &Self::Output {
        // The mask is redundant -- `RegId::new` already applies it -- but it is
        // what lets LLVM prove the index is in range and drop the bounds check.
        // Without it, every operand pays `cmp reg, 0x20; jae` on the hot path.
        &self.0[(reg.0 & 0x1F) as usize]
    }
}

impl std::ops::IndexMut<RegId> for GPRegister {
    #[inline(always)]
    fn index_mut(&mut self, reg: RegId) -> &mut Self::Output {
        &mut self.0[(reg.0 & 0x1F) as usize]
    }
}

impl std::ops::Deref for GPRegister {
    type Target = [u64; 32];

    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for GPRegister {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

pub struct FPRegister([f64; 32]);

impl FPRegister {
    pub const fn new() -> Self {
        Self([0f64; 32])
    }
}

impl std::ops::Index<RegId> for FPRegister {
    type Output = f64;

    #[inline(always)]
    fn index(&self, reg: RegId) -> &Self::Output {
        // The mask is redundant -- `RegId::new` already applies it -- but it is
        // what lets LLVM prove the index is in range and drop the bounds check.
        // Without it, every operand pays `cmp reg, 0x20; jae` on the hot path.
        &self.0[(reg.0 & 0x1F) as usize]
    }
}

impl std::ops::IndexMut<RegId> for FPRegister {
    #[inline(always)]
    fn index_mut(&mut self, reg: RegId) -> &mut Self::Output {
        &mut self.0[(reg.0 & 0x1F) as usize]
    }
}

impl std::ops::Deref for FPRegister {
    type Target = [f64; 32];

    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for FPRegister {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
