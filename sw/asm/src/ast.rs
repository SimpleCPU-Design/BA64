//! Syntax tree produced by the parser

use crate::diag::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    /// 'name:'. The name keep its case.
    Label(String),

    /// '1:', '42:'
    LocalLabel(u64),

    /// An instruction or pseudo-instruction. Mnemonic is lowercased.
    Insn {
        mnemonic: String,
        operands: Vec<Operand>,
    },

    /// The name is lowercased and keeps its leading '.'.
    Directive { name: String, args: Vec<DirArg> },

    /// End of a source file, inserted by the loader after the items of
    /// every file. '.req' names defined in that file go out of scope here.
    EndOfFile { file: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operand {
    pub kind: OperandKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperandKind {
    /// '#expr'
    Imm(Expr),

    /// '[base]' or '[base: #expr]'. offset is None for '[base]'.
    Mem { base: Name, offset: Option<Expr> },

    /// 'lsl #expr'.
    Shift(Expr),

    /// A bare expression: a register, system register. label, '.req'
    /// name or branch target. Which one is decided in the resolve stage.
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirArg {
    Expr(Expr),
    Str { bytes: Vec<u8>, span: Span },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    /// Number or character literal, up to 128 bits.
    Int(u128),
    /// A name, kept as written.
    Name(String),
    /// `1b` / `1f`
    LocalRef { label: u64, forward: bool },
    /// `.`, the address of the current statement.
    Dot,
    /// Unary minus.
    Neg(Box<Expr>),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Mul,
    Div,
    Add,
    Sub,
    Shl,
    Shr,
    And,
    Xor,
    Or,
}

impl BinOp {
    /// Binding strength (spec: Expression, the order of C).
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::Mul | BinOp::Div => 5,
            BinOp::Add | BinOp::Sub => 4,
            BinOp::Shl | BinOp::Shr => 3,
            BinOp::And => 2,
            BinOp::Xor => 1,
            BinOp::Or => 0,
        }
    }
}
