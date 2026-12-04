//! General purpose and system registers (spec: Register file, System registers)

/// Number names, index = register number. x31 is written xzr.
/// x31 is not a valid name (spec: Assembly syntax -> Register).
const X_NAMES: [&str; 32] = [
    "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14",
    "x15", "x16", "x17", "x18", "x19", "x20", "x21", "x22", "x23", "x24", "x25", "x26", "x27",
    "x28", "x29", "x30", "xzr",
];

/// ABI names, index = register number (spec: Register file table).
/// x31 also accepts 'zero' when parsing.
const ABI_NAMES: [&str; 32] = [
    "a0", "a1", "a2", "a3", "a4", "a5", "a6", "a7", "xr", "t0", "t1", "t2", "t3", "t4", "t5", "t6",
    "s0", "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "sp", "fp", "lr",
    "xzr",
];

/// A general-purpose register, x0-x31.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Reg(u8);

impl Reg {
    pub const XR: Reg = Reg(8);
    pub const SP: Reg = Reg(28);
    pub const FP: Reg = Reg(29);
    pub const LR: Reg = Reg(30);
    pub const XZR: Reg = Reg(31);

    /// Register by number; None if n > 31
    pub const fn new(n: u8) -> Option<Reg> {
        if n < 32 { Some(Reg(n)) } else { None }
    }

    /// The 5-bit field value
    pub const fn num(self) -> u8 {
        self.0
    }

    /// Canonical name
    pub fn name(self) -> &'static str {
        X_NAMES[self.0 as usize]
    }

    /// ABI name (disassembler --abi-names)
    pub fn abi_name(self) -> &'static str {
        ABI_NAMES[self.0 as usize]
    }

    /// Parses a number name or ABI name, case insensitive.
    /// User names defined with '.req' are resolved by the assembler, not here.
    pub fn parse(name: &str) -> Option<Reg> {
        let lower = name.to_ascii_lowercase();
        if lower == "zero" {
            return Some(Reg::XZR);
        }
        X_NAMES
            .iter()
            .position(|&n| n == lower)
            .or_else(|| ABI_NAMES.iter().position(|&n| n == lower))
            .map(|i| Reg(i as u8))
    }
}

/// The 8 system registers. Numbers 8 - 31
/// are reserved; they read 0 and ignore writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SysReg {
    Epc = 0,
    Ecause = 1,
    Evec = 2,
    Estatus = 3,
    Status = 4,
    Eval = 5,
    Scratch = 6,
    Icount = 7,
}

impl SysReg {
    pub const ALL: [SysReg; 8] = [
        SysReg::Epc,
        SysReg::Ecause,
        SysReg::Evec,
        SysReg::Estatus,
        SysReg::Status,
        SysReg::Eval,
        SysReg::Scratch,
        SysReg::Icount,
    ];

    /// The value carried in the Rm field of MRS / MSR.
    pub const fn num(self) -> u8 {
        self as u8
    }

    /// 'None' for reserved numbers 8 - 31 and anything above.
    pub fn from_num(n: u8) -> Option<SysReg> {
        SysReg::ALL.get(n as usize).copied()
    }

    /// Lowercase name as written in assembly.
    pub fn name(self) -> &'static str {
        match self {
            SysReg::Epc => "epc",
            SysReg::Ecause => "ecause",
            SysReg::Evec => "evec",
            SysReg::Estatus => "estatus",
            SysReg::Status => "status",
            SysReg::Eval => "eval",
            SysReg::Scratch => "scratch",
            SysReg::Icount => "icount",
        }
    }

    /// Parses a system register name, case-insensitively.
    pub fn parse(name: &str) -> Option<SysReg> {
        let lower = name.to_ascii_lowercase();
        SysReg::ALL.into_iter().find(|r| r.name() == lower)
    }

    /// ICOUNT is the only read-only system register.
    pub const fn is_read_only(self) -> bool {
        matches!(self, SysReg::Icount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(name: &str) -> u8 {
        Reg::parse(name).unwrap().num()
    }

    #[test]
    fn number_names() {
        for n in 0..=30 {
            assert_eq!(r(&format!("x{n}")), n);
        }
        assert_eq!(r("xzr"), 31);
    }

    #[test]
    fn abi_names_match_spec_table() {
        for i in 0..=7 {
            assert_eq!(r(&format!("a{i}")), i);
        }
        assert_eq!(r("xr"), 8);
        for i in 0..=6 {
            assert_eq!(r(&format!("t{i}")), 9 + i);
        }
        for i in 0..=11 {
            assert_eq!(r(&format!("s{i}")), 16 + i);
        }
        assert_eq!(r("sp"), 28);
        assert_eq!(r("fp"), 29);
        assert_eq!(r("lr"), 30);
        assert_eq!(r("zero"), 31);
    }

    #[test]
    fn parse_is_case_insensitive() {
        assert_eq!(r("X5"), 5);
        assert_eq!(r("SP"), 28);
        assert_eq!(r("XZR"), 31);
        assert_eq!(r("Zero"), 31);
    }

    #[test]
    fn invalid_names() {
        for bad in [
            "x31", "x32", "x05", "x-1", "a8", "t7", "s12", "r1", "", " x1", "x1 ",
        ] {
            assert_eq!(Reg::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn names_round_trip() {
        for n in 0..32 {
            let reg = Reg::new(n).unwrap();
            assert_eq!(Reg::parse(reg.name()), Some(reg));
            assert_eq!(Reg::parse(reg.abi_name()), Some(reg));
        }
    }

    #[test]
    fn new_rejects_out_of_range() {
        assert!(Reg::new(31).is_some());
        assert!(Reg::new(32).is_none());
    }

    #[test]
    fn sysreg_numbers_match_spec() {
        let expected = [
            "epc", "ecause", "evec", "estatus", "status", "eval", "scratch", "icount",
        ];
        for (n, name) in expected.iter().enumerate() {
            let s = SysReg::from_num(n as u8).unwrap();
            assert_eq!(s.num() as usize, n);
            assert_eq!(s.name(), *name);
            assert_eq!(SysReg::parse(name), Some(s));
        }
    }

    #[test]
    fn sysreg_reserved_and_case() {
        assert_eq!(SysReg::from_num(8), None);
        assert_eq!(SysReg::from_num(31), None);
        assert_eq!(SysReg::parse("STATUS"), Some(SysReg::Status));
        assert_eq!(SysReg::parse("pc"), None);
        assert!(SysReg::Icount.is_read_only());
        assert!(!SysReg::Status.is_read_only());
    }
}
