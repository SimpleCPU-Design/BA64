//! Instruction encoding: packing fields into a 32-bit word.
//! (spec: Instruction formats, Immediate rules)
//!
//! One instruction per format. Register and immediate values are checked
//! against the field ranges. Passing an instruction of the wrong format
//! is a bug in the caller and panics.

use std::fmt;

use crate::insn::{self, Format, Insn, OP_ALU, OP_SYS};
use crate::reg::{Reg, SysReg};

/// An operand that does not fit its field
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    /// Immediate outside min..=max.
    ImmOutOfRange { value: i64, min: i64, max: i64 },

    /// Branch offset (in bytes) not a multiple of 4.
    OffsetMisaligned { offset: i64 },

    /// Branch or ADR offset (in bytes) outside min..=max.
    OffsetOutOfRange { offset: i64, min: i64, max: i64 },

    /// MOVZ / MOVK shift other than 0, 16, 32, 48.
    BadShift { shift: u32 },
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::ImmOutOfRange { value, min, max } => {
                write!(f, "immediate {value} out of range {min}..={max}")
            }
            EncodeError::OffsetMisaligned { offset } => {
                write!(f, "branch offset {offset} is not a multiple of 4")
            }
            EncodeError::OffsetOutOfRange { offset, min, max } => {
                write!(f, "offset {offset} out of range {min}..={max}")
            }
            EncodeError::BadShift { shift } => {
                write!(f, "shift must be in lsl #0, #16, #32, or #48, not #{shift}")
            }
        }
    }
}

impl std::error::Error for EncodeError {}

/// Checks that value fits in a bits wide two's complement field and
/// returns it masked to that width.
fn signed(value: i64, bits: u32) -> Result<u32, EncodeError> {
    let min = -(1i64 << (bits - 1));
    let max = (1i64 << (bits - 1)) - 1;
    if value < min || value > max {
        return Err(EncodeError::ImmOutOfRange { value, min, max });
    }
    Ok((value as u32) & ((1u32 << bits) - 1))
}

/// Converts a byte offset to a field value: checks alignment to scale,
/// divides by it and checks the result fits in bits signed bits.
/// Errors report the range in bytes
fn offset(offset: i64, scale: i64, bits: u32) -> Result<u32, EncodeError> {
    if offset % scale != 0 {
        return Err(EncodeError::OffsetMisaligned { offset });
    }
    signed(offset / scale, bits).map_err(|_| EncodeError::OffsetOutOfRange {
        offset,
        min: -(1i64 << (bits - 1)) * scale,
        max: ((1i64 << (bits - 1)) - 1) * scale,
    })
}

fn rd(r: Reg) -> u32 {
    (r.num() as u32) << 6
}

fn rn(r: Reg) -> u32 {
    (r.num() as u32) << 11
}

fn rm(r: Reg) -> u32 {
    (r.num() as u32) << 16
}

fn op(insn: Insn) -> u32 {
    insn.opcode() as u32
}

fn funct(insn: Insn) -> u32 {
    (insn.funct().unwrap() as u32) << 21
}

fn expect(insn: Insn, format: Format) {
    assert_eq!(
        insn.format(),
        format,
        "{} is not a {format:?}-format instruction",
        insn.name()
    );
}

/// Register arithmetic (opcode 0x01). For CLZ, RBIT and REV the caller
/// passes Reg::XZR as rm.
pub fn encode_r(insn: Insn, d: Reg, n: Reg, m: Reg) -> u32 {
    assert_eq!(
        insn.opcode(),
        OP_ALU,
        "{} is not a register arithmetic",
        insn.name(),
    );
    funct(insn) | rm(m) | rn(n) | rd(d) | op(insn)
}

/// Syst4em instructions without operands: SVC, ERET, WFI, HLT, BRK
/// All register fields are zero.
pub fn encode_sys(insn: Insn) -> u32 {
    assert!(
        insn.opcode() == OP_SYS && !matches!(insn, Insn::Mrs | Insn::Msr),
        "{} is not an operandless system instruction",
        insn.name(),
    );
    funct(insn) | op(insn)
}

/// mrs rd, sys: system register number in Rm, Rn zero
pub fn encode_mrs(d: Reg, sys: SysReg) -> u32 {
    funct(Insn::Mrs) | ((sys.num() as u32) << 16) | rd(d) | op(Insn::Mrs)
}

/// msr sys, rn: system register number in Rm, Rd zero
pub fn encode_msr(sys: SysReg, n: Reg) -> u32 {
    funct(Insn::Msr) | ((sys.num() as u32) << 16) | rn(n) | op(Insn::Msr)
}

/// I format: immediate arithmetic, immediate shifts, loads, BLR.
/// imm is the value after sign extension, −32768 ..= 32767; for the
/// shifts (LSLI, LSRI, ASRI, RORI) it must be 0 ..= 63.
pub fn encode_i(insn: Insn, d: Reg, n: Reg, imm: i64) -> Result<u32, EncodeError> {
    expect(insn, Format::I);
    let is_shift = matches!(insn, Insn::Lsli | Insn::Lsri | Insn::Asri | Insn::Rori);
    if is_shift && !(0..=63).contains(&imm) {
        return Err(EncodeError::ImmOutOfRange {
            value: imm,
            min: 0,
            max: 63,
        });
    }
    Ok((signed(imm, 16)? << 16) | rn(n) | rd(d) | op(insn))
}

/// S format: stores. t is the register stored (Rm position);
/// imm is the byte offset from n, −32768 ..= 32767.
pub fn encode_s(insn: Insn, t: Reg, n: Reg, imm: i64) -> Result<u32, EncodeError> {
    expect(insn, Format::S);
    let imm = signed(imm, 16)?;
    Ok(split16(imm) | rm(t) | rn(n) | op(insn))
}

/// B format: conditional branches. off is target − PC in bytes,
/// a multiple of 4 within +-128 KiB.
pub fn encode_b(insn: Insn, n: Reg, m: Reg, off: i64) -> Result<u32, EncodeError> {
    expect(insn, Format::B);
    let off = offset(off, 4, 16)?;
    Ok(split16(off) | rm(m) | rn(n) | op(insn))
}

/// imm[15:5] to bits 31–21, imm[4:0] to bits 10–6 (S and B formats).
fn split16(imm: u32) -> u32 {
    ((imm >> 5) << 21) | ((imm & 0x1F) << 6)
}

/// J format: B. off is target − PC in bytes, a multiple of 4 within ±128 MiB.
pub fn encode_j(insn: Insn, off: i64) -> Result<u32, EncodeError> {
    expect(insn, Format::J);
    Ok((offset(off, 4, 26)? << 6) | op(insn))
}

/// A format: BL and ADR. off is target − PC in bytes. For BL it must
/// be a multiple of 4 within +-4 MiB; for ADR any value within +-1 MiB.
pub fn encode_a(insn: Insn, d: Reg, off: i64) -> Result<u32, EncodeError> {
    expect(insn, Format::A);
    let scale = if insn == Insn::Bl { 4 } else { 1 };
    Ok((offset(off, scale, 21)? << 11) | rd(d) | op(insn))
}

/// IW format: MOVZ and MOVK. imm16 is 0 ..= 0xFFFF and is not
/// sign-extended; shift is the lsl #N amount, N is one of 0, 16, 32, 48.
pub fn encode_iw(insn: Insn, d: Reg, imm16: i64, shift: u32) -> Result<u32, EncodeError> {
    expect(insn, Format::IW);
    if !(0..=0xFFFF).contains(&imm16) {
        return Err(EncodeError::ImmOutOfRange {
            value: imm16,
            min: 0,
            max: 0xFFFF,
        });
    }
    if !matches!(shift, 0 | 16 | 32 | 48) {
        return Err(EncodeError::BadShift { shift });
    }
    let hw = shift / 16;
    Ok(((imm16 as u32) << 16) | (hw << 11) | rd(d) | op(insn))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x(n: u8) -> Reg {
        Reg::new(n).unwrap()
    }

    #[test]
    fn spec_encoding_examples() {
        // spec: Encoding examples, all 11 rows
        assert_eq!(encode_r(Insn::Add, x(1), x(2), x(3)), 0x00031041);
        assert_eq!(encode_r(Insn::Sdiv, x(4), x(5), x(6)), 0x02662901);
        assert_eq!(encode_i(Insn::Addi, x(1), x(2), -5), Ok(0xFFFB1042));
        assert_eq!(encode_i(Insn::Ldr, x(9), Reg::SP, 16), Ok(0x0010E250));
        assert_eq!(encode_s(Insn::Str, x(9), Reg::SP, -8), Ok(0xFFE9E618));
        assert_eq!(encode_b(Insn::Beq, x(1), Reg::XZR, 64), Ok(0x001F0C20));
        assert_eq!(encode_j(Insn::B, -16), Ok(0xFFFFFF28));
        assert_eq!(encode_a(Insn::Bl, Reg::LR, 256), Ok(0x000207A9));
        assert_eq!(encode_a(Insn::Adr, x(5), 2048), Ok(0x0040016E));
        assert_eq!(encode_iw(Insn::Movk, x(3), 0xBEEF, 32), Ok(0xBEEF10ED));
        assert_eq!(encode_sys(Insn::Svc), 0x00000030);
    }

    #[test]
    fn li_expansion_from_spec() {
        // li x1, #0xDEADBEEFCAFEBABE
        assert_eq!(encode_iw(Insn::Movz, x(1), 0xBABE, 0), Ok(0xBABE006C));
        assert_eq!(encode_iw(Insn::Movk, x(1), 0xCAFE, 16), Ok(0xCAFE086D));
        assert_eq!(encode_iw(Insn::Movk, x(1), 0xBEEF, 32), Ok(0xBEEF106D));
        assert_eq!(encode_iw(Insn::Movk, x(1), 0xDEAD, 48), Ok(0xDEAD186D));
    }

    #[test]
    fn system_instructions() {
        assert_eq!(encode_sys(Insn::Hlt), 0x00A00030);
        assert_eq!(encode_mrs(x(1), SysReg::Status), 0x00440070);
        assert_eq!(encode_msr(SysReg::Evec, x(2)), 0x00621030);
    }

    #[test]
    fn single_operand_alu_uses_xzr() {
        assert_eq!(encode_r(Insn::Clz, x(1), x(2), Reg::XZR), 0x02FF1041);
    }

    #[test]
    fn i_immediate_range() {
        assert!(encode_i(Insn::Addi, x(1), x(1), 32767).is_ok());
        assert!(encode_i(Insn::Addi, x(1), x(1), -32768).is_ok());
        assert_eq!(
            encode_i(Insn::Addi, x(1), x(1), 32768),
            Err(EncodeError::ImmOutOfRange {
                value: 32768,
                min: -32768,
                max: 32767
            })
        );
        assert!(encode_i(Insn::Addi, x(1), x(1), -32769).is_err());
        // 0xFFFF is 65535, not -1: it does not fit a signed 16-bit field.
        assert!(encode_i(Insn::Andi, x(1), x(1), 0xFFFF).is_err());
    }

    #[test]
    fn shift_immediate_range() {
        assert!(encode_i(Insn::Lsli, x(1), x(1), 0).is_ok());
        assert_eq!(
            encode_i(Insn::Lsli, x(1), x(1), 63).map(|w| w >> 16),
            Ok(63)
        );
        for bad in [64, -1] {
            assert_eq!(
                encode_i(Insn::Rori, x(1), x(1), bad),
                Err(EncodeError::ImmOutOfRange {
                    value: bad,
                    min: 0,
                    max: 63
                })
            );
        }
    }

    #[test]
    fn s_immediate_split() {
        // -1: every immediate bit set, in both halves.
        let w = encode_s(Insn::Strb, x(0), x(0), -1).unwrap();
        assert_eq!(w >> 21, 0x7FF);
        assert_eq!((w >> 6) & 0x1F, 0x1F);
        assert!(encode_s(Insn::Str, x(0), x(0), 32768).is_err());
    }

    #[test]
    fn b_offsets() {
        assert!(encode_b(Insn::Bne, x(1), x(2), 131068).is_ok());
        assert!(encode_b(Insn::Bne, x(1), x(2), -131072).is_ok());
        assert_eq!(
            encode_b(Insn::Bne, x(1), x(2), 131072),
            Err(EncodeError::OffsetOutOfRange {
                offset: 131072,
                min: -131072,
                max: 131068
            })
        );
        assert_eq!(
            encode_b(Insn::Bne, x(1), x(2), 6),
            Err(EncodeError::OffsetMisaligned { offset: 6 })
        );
    }

    #[test]
    fn j_offsets() {
        let max = (1 << 27) - 4;
        assert!(encode_j(Insn::B, max).is_ok());
        assert!(encode_j(Insn::B, -(1 << 27)).is_ok());
        assert!(encode_j(Insn::B, max + 4).is_err());
        assert!(encode_j(Insn::B, 2).is_err());
    }

    #[test]
    fn a_offsets() {
        // BL: x4, ±4 MiB
        assert!(encode_a(Insn::Bl, Reg::LR, (4 << 20) - 4).is_ok());
        assert!(encode_a(Insn::Bl, Reg::LR, -(4 << 20)).is_ok());
        assert!(encode_a(Insn::Bl, Reg::LR, 4 << 20).is_err());
        assert!(encode_a(Insn::Bl, Reg::LR, 2).is_err());
        // ADR: bytes, ±1 MiB, any alignment
        assert!(encode_a(Insn::Adr, x(1), 3).is_ok());
        assert!(encode_a(Insn::Adr, x(1), (1 << 20) - 1).is_ok());
        assert!(encode_a(Insn::Adr, x(1), -(1 << 20)).is_ok());
        assert_eq!(
            encode_a(Insn::Adr, x(1), 1 << 20),
            Err(EncodeError::OffsetOutOfRange {
                offset: 1 << 20,
                min: -(1 << 20),
                max: (1 << 20) - 1
            })
        );
    }

    #[test]
    fn iw_checks() {
        assert!(encode_iw(Insn::Movz, x(1), 0xFFFF, 48).is_ok());
        assert!(encode_iw(Insn::Movz, x(1), 0x10000, 0).is_err());
        assert!(encode_iw(Insn::Movz, x(1), -1, 0).is_err());
        assert_eq!(
            encode_iw(Insn::Movz, x(1), 1, 8),
            Err(EncodeError::BadShift { shift: 8 })
        );
    }

    #[test]
    fn negative_immediates_set_bit_31() {
        // Every signed immediate has its sign bit at instr[31].
        assert_eq!(encode_i(Insn::Addi, x(0), x(0), -1).unwrap() >> 31, 1);
        assert_eq!(encode_s(Insn::Str, x(0), x(0), -1).unwrap() >> 31, 1);
        assert_eq!(encode_b(Insn::Beq, x(0), x(0), -4).unwrap() >> 31, 1);
        assert_eq!(encode_j(Insn::B, -4).unwrap() >> 31, 1);
        assert_eq!(encode_a(Insn::Adr, x(0), -1).unwrap() >> 31, 1);
    }

    #[test]
    #[should_panic]
    fn wrong_format_panics() {
        let _ = encode_i(Insn::Str, x(0), x(0), 0);
    }

    #[test]
    #[should_panic]
    fn encode_r_rejects_system() {
        encode_r(Insn::Mrs, x(0), x(0), x(0));
    }
}
