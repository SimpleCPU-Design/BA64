//! Instruction table: every real instruction with its opcode, funct and
//! format (spec: Instruction set). Pseudo instructions are not here, the
//! assembler expands them into these;

/// Instruction formats (spec: Instruction formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    R,
    I,
    S,
    B,
    J,
    IW,
    A,
}

/// Opcode of register arithmetic.
pub const OP_ALU: u8 = 0x01;

/// Opcode of system instructions.
pub const OP_SYS: u8 = 0x30;

/// Every real instruction: 26 register-arithmetic, 7 system and 33
/// others, using 35 of the 64 opcode slots.
#[rustfmt::skip]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Insn {
    // Register arithmetic, opcode 0x01, R format
    Add, Sub, And, Orr, Eor, Bic, Orn, Eon,
    Lsl, Lsr, Asr, Ror, Slt, Sltu, Czeq, Czne,
    Mul, Smulh, Umulh, Sdiv, Udiv, Srem, Urem, Clz, Rbit, Rev,
    // Immediate arithmetic, and shifts, I format
    Addi, Andi, Orri, Eori, Slti, Sltiu, Lsli, Lsri, Asri, Rori,
    // Loads, I format
    Ldr, Ldrw, Ldrsw, Ldrh, Ldrsh, Ldrb, Ldrsb,
    // Stores, S format
    Str, Strw, Strh, Strb,
    // Conditional branches, B format
    Beq, Bne, Blt, Bge, Bltu, Bgeu,
    // Unconditional branches
    B, Bl, Blr,
    // Immediate load and address generation
    Movz, Movk, Adr,
    // System opcode 0x30, R format
    Svc, Eret, Mrs, Msr, Wfi, Hlt, Brk,
}

/// Static facts about one instruction
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub name: &'static str,
    pub opcode: u8,
    pub funct: Option<u8>,
    pub format: Format,
}

impl Insn {
    /// All instructions, in spec table order
    #[rustfmt::skip]
    pub const ALL: [Insn; 66] = {
        use Insn::*;
        [
            Add, Sub, And, Orr, Eor, Bic, Orn, Eon,
            Lsl, Lsr, Asr, Ror, Slt, Sltu, Czeq, Czne,
            Mul, Smulh, Umulh, Sdiv, Udiv, Srem, Urem, Clz, Rbit, Rev,
            Addi, Andi, Orri, Eori, Slti, Sltiu, Lsli, Lsri, Asri, Rori,
            Ldr, Ldrw, Ldrsw, Ldrh, Ldrsh, Ldrb, Ldrsb,
            Str, Strw, Strh, Strb,
            Beq, Bne, Blt, Bge, Bltu, Bgeu,
            B, Bl, Blr,
            Movz, Movk, Adr,
            Svc, Eret, Mrs, Msr, Wfi, Hlt, Brk,
        ]
    };

    /// The single source of truth for opcode, funct and format.
    pub const fn info(self) -> Info {
        use Insn::*;
        const fn alu(name: &'static str, funct: u8) -> Info {
            Info {
                name,
                opcode: OP_ALU,
                funct: Some(funct),
                format: Format::R,
            }
        }
        const fn sys(name: &'static str, funct: u8) -> Info {
            Info {
                name,
                opcode: OP_SYS,
                funct: Some(funct),
                format: Format::R,
            }
        }
        const fn op(name: &'static str, opcode: u8, format: Format) -> Info {
            Info {
                name,
                opcode,
                funct: None,
                format,
            }
        }
        match self {
            Add => alu("add", 0x00),
            Sub => alu("sub", 0x01),
            And => alu("and", 0x02),
            Orr => alu("orr", 0x03),
            Eor => alu("eor", 0x04),
            Bic => alu("bic", 0x05),
            Orn => alu("orn", 0x06),
            Eon => alu("eon", 0x07),
            Lsl => alu("lsl", 0x08),
            Lsr => alu("lsr", 0x09),
            Asr => alu("asr", 0x0A),
            Ror => alu("ror", 0x0B),
            Slt => alu("slt", 0x0C),
            Sltu => alu("sltu", 0x0D),
            Czeq => alu("czeq", 0x0E),
            Czne => alu("czne", 0x0F),
            Mul => alu("mul", 0x10),
            Smulh => alu("smulh", 0x11),
            Umulh => alu("umulh", 0x12),
            Sdiv => alu("sdiv", 0x13),
            Udiv => alu("udiv", 0x14),
            Srem => alu("srem", 0x15),
            Urem => alu("urem", 0x16),
            Clz => alu("clz", 0x17),
            Rbit => alu("rbit", 0x18),
            Rev => alu("rev", 0x19),

            Addi => op("addi", 0x02, Format::I),
            Andi => op("andi", 0x03, Format::I),
            Orri => op("orri", 0x04, Format::I),
            Eori => op("eori", 0x05, Format::I),
            Slti => op("slti", 0x06, Format::I),
            Sltiu => op("sltiu", 0x07, Format::I),
            Lsli => op("lsli", 0x08, Format::I),
            Lsri => op("lsri", 0x09, Format::I),
            Asri => op("asri", 0x0A, Format::I),
            Rori => op("rori", 0x0B, Format::I),

            Ldr => op("ldr", 0x10, Format::I),
            Ldrw => op("ldrw", 0x11, Format::I),
            Ldrsw => op("ldrsw", 0x12, Format::I),
            Ldrh => op("ldrh", 0x13, Format::I),
            Ldrsh => op("ldrsh", 0x14, Format::I),
            Ldrb => op("ldrb", 0x15, Format::I),
            Ldrsb => op("ldrsb", 0x16, Format::I),

            Str => op("str", 0x18, Format::S),
            Strw => op("strw", 0x19, Format::S),
            Strh => op("strh", 0x1A, Format::S),
            Strb => op("strb", 0x1B, Format::S),

            Beq => op("beq", 0x20, Format::B),
            Bne => op("bne", 0x21, Format::B),
            Blt => op("blt", 0x22, Format::B),
            Bge => op("bge", 0x23, Format::B),
            Bltu => op("bltu", 0x24, Format::B),
            Bgeu => op("bgeu", 0x25, Format::B),

            B => op("b", 0x28, Format::J),
            Bl => op("bl", 0x29, Format::A),
            Blr => op("blr", 0x2A, Format::I),

            Movz => op("movz", 0x2C, Format::IW),
            Movk => op("movk", 0x2D, Format::IW),
            Adr => op("adr", 0x2E, Format::A),

            Svc => sys("svc", 0x00),
            Eret => sys("eret", 0x01),
            Mrs => sys("mrs", 0x02),
            Msr => sys("msr", 0x03),
            Wfi => sys("wfi", 0x04),
            Hlt => sys("hlt", 0x05),
            Brk => sys("brk", 0x06),
        }
    }

    pub const fn name(self) -> &'static str {
        self.info().name
    }
    pub const fn opcode(self) -> u8 {
        self.info().opcode
    }
    pub const fn funct(self) -> Option<u8> {
        self.info().funct
    }
    pub const fn format(self) -> Format {
        self.info().format
    }

    /// Looks up a mnemonic, case insensitive, pseudo instructions return None,
    /// the assembler handles them
    pub fn parse(name: &str) -> Option<Insn> {
        let lower = name.to_ascii_lowercase();
        Insn::ALL.into_iter().find(|i| i.name() == lower)
    }

    pub fn from_fields(opcode: u8, funct: u8) -> Option<Insn> {
        Insn::ALL.into_iter().find(|i| {
            let info = i.info();
            info.opcode == opcode && info.funct.is_none_or(|f| f == funct)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn counts_match_spec() {
        let opcodes: HashSet<u8> = Insn::ALL.iter().map(|i| i.opcode()).collect();
        assert_eq!(opcodes.len(), 35, "35 of 64 opcode slots used");
        assert_eq!(
            Insn::ALL.iter().filter(|i| i.opcode() == OP_ALU).count(),
            26
        );
        assert_eq!(Insn::ALL.iter().filter(|i| i.opcode() == OP_SYS).count(), 7);
    }

    #[test]
    fn all_is_complete_and_unique() {
        let set: HashSet<Insn> = Insn::ALL.into_iter().collect();
        assert_eq!(set.len(), Insn::ALL.len());
        let names: HashSet<&str> = Insn::ALL.iter().map(|i| i.name()).collect();
        assert_eq!(names.len(), Insn::ALL.len());
    }

    #[test]
    fn permanently_undefined_opcodes() {
        assert_eq!(Insn::from_fields(0x00, 0), None);
        assert_eq!(Insn::from_fields(0x3F, 0), None);
    }

    #[test]
    fn opcodes_fit_in_6_bits_and_functs_in_5() {
        for i in Insn::ALL {
            assert!(i.opcode() < 64, "{}", i.name());
            if let Some(f) = i.funct() {
                assert!(f < 32, "{}", i.name());
            }
        }
    }

    #[test]
    fn funct_only_for_alu_and_sys() {
        for i in Insn::ALL {
            let has_funct = i.opcode() == OP_ALU || i.opcode() == OP_SYS;
            assert_eq!(i.funct().is_some(), has_funct, "{}", i.name());
            assert_eq!(i.format() == Format::R, has_funct, "{}", i.name());
        }
    }

    #[test]
    fn parse_and_from_fields_round_trip() {
        for i in Insn::ALL {
            assert_eq!(Insn::parse(i.name()), Some(i));
            assert_eq!(Insn::parse(&i.name().to_ascii_uppercase()), Some(i));
            assert_eq!(
                Insn::from_fields(i.opcode(), i.funct().unwrap_or(0)),
                Some(i)
            );
        }
    }

    #[test]
    fn funct_ignored_outside_alu_and_sys() {
        assert_eq!(Insn::from_fields(0x02, 0x1F), Some(Insn::Addi));
    }

    #[test]
    fn reserved_functs_are_undefined() {
        for f in 0x1A..=0x1F {
            assert_eq!(Insn::from_fields(OP_ALU, f), None, "alu funct {f:#x}");
        }
        for f in 0x07..=0x1F {
            assert_eq!(Insn::from_fields(OP_SYS, f), None, "sys funct {f:#x}");
        }
    }

    #[test]
    fn pseudo_instructions_are_not_real() {
        for p in [
            "nop", "mov", "mvn", "neg", "li", "la", "ret", "br", "beqz", "bgt", "seqz",
        ] {
            assert_eq!(Insn::parse(p), None, "{p}");
        }
    }

    #[test]
    fn low_opcode_bits_encode_type() {
        // Loads: low 3 bits are size and extension.
        let loads = [
            Insn::Ldr,
            Insn::Ldrw,
            Insn::Ldrsw,
            Insn::Ldrh,
            Insn::Ldrsh,
            Insn::Ldrb,
            Insn::Ldrsb,
        ];
        for (n, i) in loads.into_iter().enumerate() {
            assert_eq!(i.opcode() & 0b111, n as u8);
        }
        // Stores: low 2 bits are size (0 = 64 … 3 = 8 bits).
        let stores = [Insn::Str, Insn::Strw, Insn::Strh, Insn::Strb];
        for (n, i) in stores.into_iter().enumerate() {
            assert_eq!(i.opcode() & 0b11, n as u8);
        }
        // Conditional branches: low 3 bits are the condition.
        let branches = [
            Insn::Beq,
            Insn::Bne,
            Insn::Blt,
            Insn::Bge,
            Insn::Bltu,
            Insn::Bgeu,
        ];
        for (n, i) in branches.into_iter().enumerate() {
            assert_eq!(i.opcode() & 0b111, n as u8);
        }
    }

    #[test]
    fn formats_match_spec_table() {
        assert_eq!(Insn::B.format(), Format::J);
        assert_eq!(Insn::Bl.format(), Format::A);
        assert_eq!(Insn::Adr.format(), Format::A);
        assert_eq!(Insn::Blr.format(), Format::I);
        assert_eq!(Insn::Movz.format(), Format::IW);
        assert_eq!(Insn::Movk.format(), Format::IW);
        assert!(
            Insn::ALL
                .iter()
                .filter(|i| i.name().starts_with("ld"))
                .all(|i| i.format() == Format::I)
        );
        assert!(
            Insn::ALL
                .iter()
                .filter(|i| i.name().starts_with("st"))
                .all(|i| i.format() == Format::S)
        );
    }

    #[test]
    fn spec_encoding_examples_fields() {
        // add x1, x2, x3 = 0x00031041; sdiv = 0x02662901; svc = 0x00000030
        assert_eq!((Insn::Add.opcode(), Insn::Add.funct()), (0x01, Some(0x00)));
        assert_eq!(
            (Insn::Sdiv.opcode(), Insn::Sdiv.funct()),
            (0x01, Some(0x13))
        );
        assert_eq!((Insn::Svc.opcode(), Insn::Svc.funct()), (0x30, Some(0x00)));
        assert_eq!(Insn::Addi.opcode(), 0x02);
        assert_eq!(Insn::Ldr.opcode(), 0x10);
        assert_eq!(Insn::Str.opcode(), 0x18);
        assert_eq!(Insn::Beq.opcode(), 0x20);
        assert_eq!(Insn::B.opcode(), 0x28);
        assert_eq!(Insn::Bl.opcode(), 0x29);
        assert_eq!(Insn::Adr.opcode(), 0x2E);
        assert_eq!(Insn::Movk.opcode(), 0x2D);
    }
}
