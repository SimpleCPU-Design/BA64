//! Resolved program: the output of the resolve stage and the input of
//! layout and encoding.
//!
//! Unlike the syntax tree, names are gone: every symbol reference is a
//! SymId into Program::symbols, registers are Reg and statements are
//! sorted into their sections.

use crate::ast::BinOp;
use crate::diag::Span;
use crate::section::SectionKind;

use ba64_isa::insn::Insn;
use ba64_isa::reg::Reg;

/// Index into Program::symbols.
pub type SymId = usize;

/// A resolved expression (spec: Expression).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    /// A literal, as a 64-bit pattern.
    Int(u64),
    /// A label, local label or `.equ` name.
    Sym(SymId),
    /// `.`, the address of the current statement.
    Dot,
    Neg(Box<Expr>),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymKind {
    /// Referenced but not (yet) defined. Left over at the end, it is an
    /// "undefined symbol" error.
    Undefined,
    /// A named label in a section.
    Label(SectionKind),
    /// A local label (`1:`) in a section. Each definition is its own
    /// symbol; `1b` / `1f` are bound to one of them by position.
    LocalLabel(SectionKind),
    /// `.equ name, expr`. Evaluated lazily during layout, so it may refer
    /// to names defined later.
    Equ(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// The name as written. Local labels are named `N#k`: the k-th
    /// definition (from 0) of local label N.
    pub name: String,
    pub kind: SymKind,
    /// Where it is defined; while undefined, its first reference.
    pub span: Span,
    /// Number of references, for the unused-label warning.
    pub refs: u32,
}

/// One statement in a section, in source order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    /// The label (named or local) gets the address of this point.
    Label(SymId),
    /// One machine instruction. The register fields are the raw Rd, Rn
    /// and Rm fields; unused ones are x0 (encoded as zero). How `value`
    /// is used depends on the format:
    /// - R: none. For MRS / MSR, `rm` holds the system register number.
    /// - I: the immediate; for loads, the offset; for BLR, the offset.
    /// - S: the offset; `rm` is the register stored (Rt).
    /// - B, J, A: the target address (layout turns it into an offset);
    ///   for ADR, the address to compute.
    /// - IW: the 16-bit immediate, with `shift` the `lsl #N` amount.
    Insn {
        insn: Insn,
        rd: Reg,
        rn: Reg,
        rm: Reg,
        value: Option<Expr>,
        shift: u32,
    },
    /// `li rd, #value`. Its length (1 – 4 instructions) depends on the
    /// value, which may come from an `.equ` defined later, so it is
    /// expanded during layout.
    Li { rd: Reg, value: Expr },
    /// `la rd, target`. One `adr` or a `movz` / `movk` pair, depending on
    /// the distance to the target; decided during layout.
    La { rd: Reg, target: Expr },
    /// `.byte` (width 1), `.half` (2), `.word` (4), `.dword` (8). Each
    /// value must fit the width as a signed or unsigned number; checked
    /// during layout, since values may be label addresses.
    Data { width: u8, values: Vec<Expr> },
    /// `.ascii` / `.asciz` contents, terminators already added.
    Bytes(Vec<u8>),
    /// `.space size, fill`: `size` bytes of `fill` (0 if not given).
    /// Both must be constant (spec: Constant expressions).
    Space { size: Expr, fill: Expr },
    /// `.align pow`: pad to a multiple of 2^pow, 0 ≤ pow ≤ 16. Padding
    /// is `nop` in `.text` and zeros elsewhere.
    Align { pow: Expr },
    /// `.org addr`: continue at the absolute address `addr`, which must
    /// not be below the current address (CONTRACTS S2).
    Org { addr: Expr },
}

/// The whole resolved program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Program {
    /// Statements per section, indexed by `SectionKind as usize`.
    pub sections: [Vec<Stmt>; 4],
    pub symbols: Vec<Symbol>,
    /// The entry symbol (`-entry`, default `start`): a label in `.text`.
    /// `None` only when resolving without an entry
    pub entry: Option<SymId>,
}

impl Program {
    pub fn section(&self, kind: SectionKind) -> &[Stmt] {
        &self.sections[kind as usize]
    }
}
