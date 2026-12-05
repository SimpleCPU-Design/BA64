//! Instruction decoding: splitting a 32-bit word into its fields
//! (spec: Instruction formats, Immediate rules, Hardware notes).
//!
//! Decoding behaves like the hardware: RES0 bits are ignored, never
//! trapped on. Only an unassigned opcode or funct is an error
//! (undefined instruction, cause 0). Privilege checks are not done here.

use std::fmt;

use crate::insn::{Format, Insn};
use crate::reg::{Reg, SysReg};

/// A word that is not a defined instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Undefined {
    pub word: u32,
}

impl fmt::Display for Undefined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "undefined instruction {:#010x}", self.word)
    }
}

impl std::error::Error for Undefined {}

/// A decoded instruction.
///
/// rd, rn and rm are always the raw fields at bits 10–6, 15–11 and
/// 20–16. In the IW format bits 15–11 hold RES0 and
/// hw, so rn has no meaning there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    pub insn: Insn,
    pub rd: Reg,
    pub rn: Reg,
    pub rm: Reg,
    /// Meaning by format:
    /// R: 0
    /// I: sign-extended imm16; for LSLI, LSRI, ASRI, RORI only imm[5:0]
    /// S: sign-extended byte offset
    /// B, J: branch offset in bytes (field × 4), relative to this instruction
    /// A: BL offset in bytes (field × 4); ADR offset in bytes (field × 1)
    /// IW: imm16, zero-extended
    pub imm: i64,
    /// IW only: the lsl #N amount, 16 × hw. 0 for every other format.
    pub shift: u32,
}

impl Decoded {
    /// For MRS / MSR: the system register in Rm, or None for the
    /// reserved numbers 8 – 31 (read as zero, writes ignored; not undefined).
    pub fn sysreg(&self) -> Option<SysReg> {
        SysReg::from_num(self.rm.num())
    }
}

/// Sign-extends the low bits bits of value.
fn sext(value: u32, bits: u32) -> i64 {
    let shift = 32 - bits;
    (((value << shift) as i32) >> shift) as i64
}

fn reg(word: u32, lsb: u32) -> Reg {
    Reg::new(((word >> lsb) & 0x1F) as u8).unwrap()
}

/// Decodes one instruction word.
pub fn decode(word: u32) -> Result<Decoded, Undefined> {
    let opcode = (word & 0x3F) as u8;
    let funct = ((word >> 21) & 0x1F) as u8;
    let insn = Insn::from_fields(opcode, funct).ok_or(Undefined { word })?;

    // S and B formats: imm[15:5] in bits 31–21, imm[4:0] in bits 10–6.
    let split16 = ((word >> 21) << 5) | ((word >> 6) & 0x1F);

    let (imm, shift) = match insn.format() {
        Format::R => (0, 0),
        Format::I => {
            let is_shift = matches!(insn, Insn::Lsli | Insn::Lsri | Insn::Asri | Insn::Rori);
            if is_shift {
                (((word >> 16) & 0x3F) as i64, 0)
            } else {
                (sext(word >> 16, 16), 0)
            }
        }
        Format::S => (sext(split16, 16), 0),
        Format::B => (sext(split16, 16) * 4, 0),
        Format::J => (sext(word >> 6, 26) * 4, 0),
        Format::A => {
            let scale = if insn == Insn::Bl { 4 } else { 1 };
            (sext(word >> 11, 21) * scale, 0)
        }
        Format::IW => (((word >> 16) & 0xFFFF) as i64, ((word >> 11) & 0x3) * 16),
    };

    Ok(Decoded {
        insn,
        rd: reg(word, 6),
        rn: reg(word, 11),
        rm: reg(word, 16),
        imm,
        shift,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::*;

    fn x(n: u8) -> Reg {
        Reg::new(n).unwrap()
    }

    fn d(word: u32) -> Decoded {
        decode(word).unwrap()
    }

    #[test]
    fn spec_encoding_examples() {
        let a = d(0x00031041); // add x1, x2, x3
        assert_eq!((a.insn, a.rd, a.rn, a.rm), (Insn::Add, x(1), x(2), x(3)));

        let s = d(0x02662901); // sdiv x4, x5, x6
        assert_eq!((s.insn, s.rd, s.rn, s.rm), (Insn::Sdiv, x(4), x(5), x(6)));

        let i = d(0xFFFB1042); // addi x1, x2, #-5
        assert_eq!((i.insn, i.rd, i.rn, i.imm), (Insn::Addi, x(1), x(2), -5));

        let l = d(0x0010E250); // ldr x9, [x28, #16]
        assert_eq!((l.insn, l.rd, l.rn, l.imm), (Insn::Ldr, x(9), Reg::SP, 16));

        let st = d(0xFFE9E618); // str x9, [x28, #-8]
        assert_eq!(
            (st.insn, st.rm, st.rn, st.imm),
            (Insn::Str, x(9), Reg::SP, -8)
        );

        let b = d(0x001F0C20); // beq x1, xzr, .+64
        assert_eq!((b.insn, b.rn, b.rm, b.imm), (Insn::Beq, x(1), Reg::XZR, 64));

        let j = d(0xFFFFFF28); // b .-16
        assert_eq!((j.insn, j.imm), (Insn::B, -16));

        let bl = d(0x000207A9); // bl lr, .+256
        assert_eq!((bl.insn, bl.rd, bl.imm), (Insn::Bl, Reg::LR, 256));

        let adr = d(0x0040016E); // adr x5, .+2048
        assert_eq!((adr.insn, adr.rd, adr.imm), (Insn::Adr, x(5), 2048));

        let mk = d(0xBEEF10ED); // movk x3, #0xBEEF, lsl #32
        assert_eq!(
            (mk.insn, mk.rd, mk.imm, mk.shift),
            (Insn::Movk, x(3), 0xBEEF, 32)
        );

        assert_eq!(d(0x00000030).insn, Insn::Svc);
    }

    #[test]
    fn spec_undefined_words() {
        // All zeros and all ones both trap (spec: Encoding examples).
        assert_eq!(decode(0x00000000), Err(Undefined { word: 0 }));
        assert_eq!(decode(0xFFFFFFFF), Err(Undefined { word: 0xFFFFFFFF }));
    }

    #[test]
    fn unassigned_opcodes_and_functs_are_undefined() {
        let used: Vec<u8> = Insn::ALL.iter().map(|i| i.opcode()).collect();
        let unused = (0..64u32).filter(|op| !used.contains(&(*op as u8))).count();
        assert_eq!(unused, 29);
        for op in 0..64u32 {
            if !used.contains(&(op as u8)) {
                assert!(decode(op).is_err(), "opcode {op:#x}");
            }
        }
        assert!(decode((0x1A << 21) | 0x01).is_err()); // reserved ALU funct
        assert!(decode((0x07 << 21) | 0x30).is_err()); // unassigned system funct
    }

    #[test]
    fn res0_bits_are_ignored() {
        // R format bits 31–26 set: still add x1, x2, x3.
        let a = d(0x00031041 | 0xFC00_0000);
        assert_eq!((a.insn, a.rd, a.rn, a.rm), (Insn::Add, x(1), x(2), x(3)));
        // IW bits 15–13 set: still movk x3, #0xBEEF, lsl #32.
        let mk = d(0xBEEF10ED | 0xE000);
        assert_eq!((mk.insn, mk.imm, mk.shift), (Insn::Movk, 0xBEEF, 32));
        // Immediate shift: only imm[5:0] counts.
        let w = encode_i(Insn::Lsli, x(1), x(2), 5).unwrap() | (0x3FF << 22);
        assert_eq!(d(w).imm, 5);
    }

    #[test]
    fn system_registers() {
        let m = d(encode_mrs(x(1), SysReg::Status));
        assert_eq!(
            (m.insn, m.rd, m.sysreg()),
            (Insn::Mrs, x(1), Some(SysReg::Status))
        );
        let s = d(encode_msr(SysReg::Evec, x(2)));
        assert_eq!(
            (s.insn, s.rn, s.sysreg()),
            (Insn::Msr, x(2), Some(SysReg::Evec))
        );
        // Reserved system register 9: decodes fine, no SysReg.
        let r = d((0x02 << 21) | (9 << 16) | (1 << 6) | 0x30);
        assert_eq!((r.insn, r.sysreg()), (Insn::Mrs, None));
    }

    #[test]
    fn round_trip_every_instruction() {
        let regs = [x(0), x(7), x(17), Reg::LR, Reg::XZR];
        for insn in Insn::ALL {
            for &(a, b, c) in &[(regs[0], regs[1], regs[2]), (regs[3], regs[4], regs[1])] {
                match insn.format() {
                    Format::R if insn.opcode() == crate::insn::OP_ALU => {
                        let w = d(encode_r(insn, a, b, c));
                        assert_eq!((w.insn, w.rd, w.rn, w.rm), (insn, a, b, c));
                    }
                    Format::R => {} // system: covered in system_registers
                    Format::I => {
                        let imms: &[i64] =
                            if matches!(insn, Insn::Lsli | Insn::Lsri | Insn::Asri | Insn::Rori) {
                                &[0, 1, 63]
                            } else {
                                &[0, 1, -1, 32767, -32768]
                            };
                        for &imm in imms {
                            let w = d(encode_i(insn, a, b, imm).unwrap());
                            assert_eq!((w.insn, w.rd, w.rn, w.imm), (insn, a, b, imm));
                        }
                    }
                    Format::S => {
                        for imm in [0, 31, 32, -1, -32, 32767, -32768] {
                            let w = d(encode_s(insn, a, b, imm).unwrap());
                            assert_eq!((w.insn, w.rm, w.rn, w.imm), (insn, a, b, imm));
                        }
                    }
                    Format::B => {
                        for off in [0, 4, -4, 128, 131068, -131072] {
                            let w = d(encode_b(insn, a, b, off).unwrap());
                            assert_eq!((w.insn, w.rn, w.rm, w.imm), (insn, a, b, off));
                        }
                    }
                    Format::J => {
                        for off in [0, 4, -4, (1 << 27) - 4, -(1 << 27)] {
                            let w = d(encode_j(insn, off).unwrap());
                            assert_eq!((w.insn, w.imm), (insn, off));
                        }
                    }
                    Format::A => {
                        let offs: &[i64] = if insn == Insn::Bl {
                            &[0, 4, -4, (4 << 20) - 4, -(4 << 20)]
                        } else {
                            &[0, 1, -1, (1 << 20) - 1, -(1 << 20)]
                        };
                        for &off in offs {
                            let w = d(encode_a(insn, a, off).unwrap());
                            assert_eq!((w.insn, w.rd, w.imm), (insn, a, off));
                        }
                    }
                    Format::IW => {
                        for (imm, shift) in [(0, 0), (0xFFFF, 16), (0x1234, 32), (0x8000, 48)] {
                            let w = d(encode_iw(insn, a, imm, shift).unwrap());
                            assert_eq!((w.insn, w.rd, w.imm, w.shift), (insn, a, imm, shift));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn operandless_system_round_trip() {
        for insn in [Insn::Svc, Insn::Eret, Insn::Wfi, Insn::Hlt, Insn::Brk] {
            assert_eq!(d(encode_sys(insn)).insn, insn);
        }
    }

    #[test]
    fn sext_edges() {
        assert_eq!(sext(0x7FFF, 16), 32767);
        assert_eq!(sext(0x8000, 16), -32768);
        assert_eq!(sext(0xFFFF, 16), -1);
        assert_eq!(sext(0x3FF_FFFF, 26), -1);
        assert_eq!(sext(0x10_0000, 21), -(1 << 20));
    }
}
