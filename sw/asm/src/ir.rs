//! Resolved program: the output of the resolve stage and the input of
//! layout and encoding.
//!
//! Unlike the syntax tree, names are gone: every symbol reference is a
//! SymId into Program::symbols, registers are Reg and statements are
//! sorted into their sections.

use crate::ast::BinOp;
use crate::diag::Span;
use crate::section::SectionKind;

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
}

/// The whole resolved program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Program {
    /// Statements per section, indexed by `SectionKind as usize`.
    pub sections: [Vec<Stmt>; 4],
    pub symbols: Vec<Symbol>,
}

impl Program {
    pub fn section(&self, kind: SectionKind) -> &[Stmt] {
        &self.sections[kind as usize]
    }
}
