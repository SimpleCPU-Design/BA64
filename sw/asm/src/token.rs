//! Tokens produced by the lexer

use crate::diag::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// A name: label, mnemonic, register, .req name.
    Ident(String),

    /// Integer or character literal. 128 bits so vector constants can be
    /// added later.
    Int(u128),

    /// String literal with escapes already handled.
    Str(Vec<u8>),

    /// Local label reference: '1b' (backward) or '1f' (forward).
    LocalRef {
        label: u64,
        forward: bool,
    },

    Comma,
    Colon,
    Semicolon,
    Newline,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Hash,
    Plus,
    Minus,
    Star,
    Slash,
    /// <<
    Shl,
    /// >>
    Shr,
    Amp,
    Pipe,
    Caret,
    Dot,
    /// End of input.
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}
