//! Parser (spec: Assembly syntax, L12–L15).
//!
//! One file at a time. A statement is `[label:]... [instruction or
//! directive]`, ended by a newline, `;` or the end of the file. On an
//! error the parser reports it, skips to the end of the statement and
//! continues, so one run can show several errors.
//!
//! Expressions use precedence climbing: each binary operator has a
//! binding strength, and all of them are left-associative.

use crate::ast::{BinOp, DirArg, Expr, ExprKind, Item, ItemKind, Name, Operand, OperandKind};
use crate::diag::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

/// Describes a token for error messages: "found end of line".
fn describe(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Ident(name) => format!("'{name}'"),
        TokenKind::Int(_) => "a number".to_string(),
        TokenKind::Str(_) => "a string".to_string(),
        TokenKind::LocalRef { label, forward } => {
            format!("'{label}{}'", if *forward { 'f' } else { 'b' })
        }
        TokenKind::Newline => "end of line".to_string(),
        TokenKind::Eof => "end of file".to_string(),
        other => format!("'{}'", punct_text(other)),
    }
}

fn punct_text(kind: &TokenKind) -> &'static str {
    match kind {
        TokenKind::Comma => ",",
        TokenKind::Colon => ":",
        TokenKind::Semicolon => ";",
        TokenKind::LBracket => "[",
        TokenKind::RBracket => "]",
        TokenKind::LParen => "(",
        TokenKind::RParen => ")",
        TokenKind::Hash => "#",
        TokenKind::Plus => "+",
        TokenKind::Minus => "-",
        TokenKind::Star => "*",
        TokenKind::Slash => "/",
        TokenKind::Shl => "<<",
        TokenKind::Shr => ">>",
        TokenKind::Amp => "&",
        TokenKind::Pipe => "|",
        TokenKind::Caret => "^",
        TokenKind::Dot => ".",
        _ => "?",
    }
}

fn binop(kind: &TokenKind) -> Option<BinOp> {
    Some(match kind {
        TokenKind::Star => BinOp::Mul,
        TokenKind::Slash => BinOp::Div,
        TokenKind::Plus => BinOp::Add,
        TokenKind::Minus => BinOp::Sub,
        TokenKind::Shl => BinOp::Shl,
        TokenKind::Shr => BinOp::Shr,
        TokenKind::Amp => BinOp::And,
        TokenKind::Caret => BinOp::Xor,
        TokenKind::Pipe => BinOp::Or,
        _ => return None,
    })
}

/// Parses one file's tokens (which must end with `Eof`) into items.
pub fn parse(tokens: Vec<Token>) -> (Vec<Item>, Vec<Diagnostic>) {
    let mut p = Parser::new(tokens);
    let items = p.items();
    (items, p.diags)
}

fn is_separator(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Newline | TokenKind::Semicolon | TokenKind::Eof
    )
}

/// Parser state over one file's tokens. Methods that return `Option`
/// have already reported a diagnostic when they return `None`.
pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diags: Vec<Diagnostic>,
}

impl Parser {
    /// `tokens` must end with `Eof`, as the lexer guarantees.
    pub fn new(tokens: Vec<Token>) -> Self {
        assert!(
            matches!(tokens.last().map(|t| &t.kind), Some(TokenKind::Eof)),
            "token list must end with Eof"
        );
        Parser {
            tokens,
            pos: 0,
            diags: Vec::new(),
        }
    }

    /// Diagnostics reported so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diags
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    /// The token after the current one (`Eof` at the end).
    fn peek_next(&self) -> &Token {
        let i = (self.pos + 1).min(self.tokens.len() - 1);
        &self.tokens[i]
    }

    /// Consumes the current token. Never moves past `Eof`.
    fn bump(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        if tok.kind != TokenKind::Eof {
            self.pos += 1;
        }
        tok
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, message));
    }

    /// Reports "expected X, found Y" at the current token.
    fn expected(&mut self, what: &str) {
        let tok = self.peek();
        let message = format!("expected {what}, found {}", describe(&tok.kind));
        let span = tok.span;
        self.error(span, message);
    }

    /// Parses all statements until `Eof`.
    pub fn items(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        loop {
            while matches!(self.peek().kind, TokenKind::Newline | TokenKind::Semicolon) {
                self.bump();
            }
            if self.peek().kind == TokenKind::Eof {
                break;
            }
            if self.statement(&mut items).is_none() {
                self.skip_statement();
            }
        }
        items
    }

    /// Skips to the end of the current statement after an error.
    fn skip_statement(&mut self) {
        while !is_separator(&self.peek().kind) {
            self.bump();
        }
    }

    /// One statement: labels, then at most one instruction or directive.
    fn statement(&mut self, items: &mut Vec<Item>) -> Option<()> {
        // Labels: `name:` or `1:`.
        while self.peek_next().kind == TokenKind::Colon {
            let tok = self.peek().clone();
            let kind = match tok.kind {
                TokenKind::Ident(name) => ItemKind::Label(name),
                TokenKind::Int(n) => match u64::try_from(n) {
                    Ok(n) => ItemKind::LocalLabel(n),
                    Err(_) => {
                        self.error(tok.span, "local label number is too large");
                        return None;
                    }
                },
                _ => break,
            };
            self.bump();
            self.bump();
            items.push(Item {
                kind,
                span: tok.span,
            });
        }
        if is_separator(&self.peek().kind) {
            return Some(());
        }

        let tok = self.peek().clone();
        let TokenKind::Ident(head) = tok.kind else {
            self.expected("instruction, directive or label");
            return None;
        };
        self.bump();
        let kind = if head.starts_with('.') {
            ItemKind::Directive {
                name: head.to_ascii_lowercase(),
                args: self.directive_args()?,
            }
        } else {
            ItemKind::Insn {
                mnemonic: head.to_ascii_lowercase(),
                operands: self.operands()?,
            }
        };
        if !is_separator(&self.peek().kind) {
            self.expected("',' or end of statement");
            return None;
        }
        items.push(Item {
            kind,
            span: tok.span,
        });
        Some(())
    }

    /// Comma-separated operands; none if the statement ends here.
    fn operands(&mut self) -> Option<Vec<Operand>> {
        let mut ops = Vec::new();
        if is_separator(&self.peek().kind) {
            return Some(ops);
        }
        loop {
            ops.push(self.operand()?);
            if self.peek().kind != TokenKind::Comma {
                return Some(ops);
            }
            self.bump();
        }
    }

    fn operand(&mut self) -> Option<Operand> {
        let tok = self.peek().clone();
        let kind = match &tok.kind {
            TokenKind::Hash => {
                self.bump();
                OperandKind::Imm(self.expr()?)
            }
            TokenKind::LBracket => {
                self.bump();
                self.memory()?
            }
            TokenKind::Ident(name)
                if name.eq_ignore_ascii_case("lsl") && self.peek_next().kind == TokenKind::Hash =>
            {
                self.bump();
                self.bump();
                OperandKind::Shift(self.expr()?)
            }
            TokenKind::Str(_) => {
                self.error(tok.span, "string literal is only allowed in directives");
                return None;
            }
            _ => OperandKind::Expr(self.expr()?),
        };
        Some(Operand {
            kind,
            span: tok.span,
        })
    }

    /// The rest of `[base]` or `[base, #offset]`, after the `[`.
    fn memory(&mut self) -> Option<OperandKind> {
        let tok = self.peek().clone();
        let TokenKind::Ident(text) = tok.kind else {
            self.expected("register in memory operand");
            return None;
        };
        self.bump();
        let base = Name {
            text,
            span: tok.span,
        };
        let mut offset = None;
        if self.peek().kind == TokenKind::Comma {
            self.bump();
            if self.peek().kind != TokenKind::Hash {
                self.expected("'#' before offset");
                return None;
            }
            self.bump();
            offset = Some(self.expr()?);
        }
        if self.peek().kind != TokenKind::RBracket {
            self.expected("']'");
            return None;
        }
        self.bump();
        Some(OperandKind::Mem { base, offset })
    }

    /// Comma-separated directive arguments: expressions or strings,
    /// written without `#`.
    fn directive_args(&mut self) -> Option<Vec<DirArg>> {
        let mut args = Vec::new();
        if is_separator(&self.peek().kind) {
            return Some(args);
        }
        loop {
            let tok = self.peek().clone();
            let arg = match tok.kind {
                TokenKind::Str(bytes) => {
                    self.bump();
                    DirArg::Str {
                        bytes,
                        span: tok.span,
                    }
                }
                TokenKind::Hash => {
                    self.error(tok.span, "'#' is not used in directive arguments");
                    return None;
                }
                _ => DirArg::Expr(self.expr()?),
            };
            args.push(arg);
            if self.peek().kind != TokenKind::Comma {
                return Some(args);
            }
            self.bump();
        }
    }

    /// Parses a full expression.
    pub fn expr(&mut self) -> Option<Expr> {
        self.binary(0)
    }

    /// Precedence climbing: parses operators that bind at least as
    /// tightly as `min`. The right operand is parsed with `prec + 1`, so
    /// operators of equal strength group to the left: `8 - 2 - 1` is
    /// `(8 - 2) - 1`.
    fn binary(&mut self, min: u8) -> Option<Expr> {
        let mut lhs = self.unary()?;
        while let Some(op) = binop(&self.peek().kind) {
            let prec = op.precedence();
            if prec < min {
                break;
            }
            self.bump();
            let rhs = self.binary(prec + 1)?;
            let span = lhs.span;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        Some(lhs)
    }

    fn unary(&mut self) -> Option<Expr> {
        if self.peek().kind == TokenKind::Minus {
            let span = self.bump().span;
            let inner = self.unary()?;
            return Some(Expr {
                kind: ExprKind::Neg(Box::new(inner)),
                span,
            });
        }
        self.primary()
    }

    fn primary(&mut self) -> Option<Expr> {
        let tok = self.peek().clone();
        let kind = match tok.kind {
            TokenKind::Int(v) => ExprKind::Int(v),
            TokenKind::Ident(name) => ExprKind::Name(name),
            TokenKind::LocalRef { label, forward } => ExprKind::LocalRef { label, forward },
            TokenKind::Dot => ExprKind::Dot,
            TokenKind::LParen => {
                self.bump();
                let inner = self.expr()?;
                if self.peek().kind != TokenKind::RParen {
                    self.expected("')'");
                    return None;
                }
                self.bump();
                // Keep the position of the opening parenthesis.
                return Some(Expr {
                    kind: inner.kind,
                    span: tok.span,
                });
            }
            _ => {
                self.expected("expression");
                return None;
            }
        };
        self.bump();
        Some(Expr {
            kind,
            span: tok.span,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    /// Writes an expression in prefix form, e.g. `(+ 1 (* 2 3))`, so
    /// tests can compare tree shapes as short strings.
    fn sexpr(e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(v) => v.to_string(),
            ExprKind::Name(n) => n.clone(),
            ExprKind::LocalRef { label, forward } => {
                format!("{label}{}", if *forward { 'f' } else { 'b' })
            }
            ExprKind::Dot => ".".to_string(),
            ExprKind::Neg(inner) => format!("(neg {})", sexpr(inner)),
            ExprKind::Binary { op, lhs, rhs } => {
                let sym = match op {
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                    BinOp::And => "&",
                    BinOp::Xor => "^",
                    BinOp::Or => "|",
                };
                format!("({sym} {} {})", sexpr(lhs), sexpr(rhs))
            }
        }
    }

    /// Parses `src` as one expression that must use all of the input.
    fn parse(src: &str) -> Result<Expr, Vec<String>> {
        let (tokens, lex_diags) = lex(src, 0);
        assert!(lex_diags.is_empty(), "lexer errors: {lex_diags:?}");
        let mut p = Parser::new(tokens);
        let e = p.expr();
        if e.is_some() && p.peek().kind != TokenKind::Eof {
            p.expected("end of expression");
        }
        match e {
            Some(e) if p.diagnostics().is_empty() => Ok(e),
            _ => Err(p.diagnostics().iter().map(|d| d.message.clone()).collect()),
        }
    }

    fn tree(src: &str) -> String {
        sexpr(&parse(src).unwrap())
    }

    #[test]
    fn primaries() {
        assert_eq!(tree("42"), "42");
        assert_eq!(tree("label"), "label");
        assert_eq!(tree("1f"), "1f");
        assert_eq!(tree("."), ".");
        assert_eq!(tree("(7)"), "7");
        assert_eq!(tree("'A'"), "65");
    }

    #[test]
    fn spec_precedence_examples() {
        assert_eq!(tree("1 + 2 << 3"), "(<< (+ 1 2) 3)");
        assert_eq!(tree("8 - 2 - 1"), "(- (- 8 2) 1)");
    }

    #[test]
    fn precedence_order() {
        assert_eq!(tree("a + b * c"), "(+ a (* b c))");
        assert_eq!(tree("a * b + c"), "(+ (* a b) c)");
        assert_eq!(tree("a << b + c"), "(<< a (+ b c))");
        assert_eq!(tree("a & b << c"), "(& a (<< b c))");
        assert_eq!(tree("a ^ b & c"), "(^ a (& b c))");
        assert_eq!(tree("a | b ^ c"), "(| a (^ b c))");
        assert_eq!(tree("1 | 2 ^ 3 & 4"), "(| 1 (^ 2 (& 3 4)))");
    }

    #[test]
    fn left_associative() {
        assert_eq!(tree("a / b / c"), "(/ (/ a b) c)");
        assert_eq!(tree("a << b >> c"), "(>> (<< a b) c)");
        assert_eq!(tree("a | b | c"), "(| (| a b) c)");
    }

    #[test]
    fn parentheses_override_precedence() {
        assert_eq!(tree("(1 + 2) * 3"), "(* (+ 1 2) 3)");
        assert_eq!(tree("a - (b - c)"), "(- a (- b c))");
    }

    #[test]
    fn unary_minus() {
        assert_eq!(tree("-5"), "(neg 5)");
        assert_eq!(tree("--5"), "(neg (neg 5))");
        assert_eq!(tree("-a * b"), "(* (neg a) b)");
        assert_eq!(tree("a - -b"), "(- a (neg b))");
        assert_eq!(tree("-(4 + 1)"), "(neg (+ 4 1))");
    }

    #[test]
    fn branch_target_forms() {
        assert_eq!(tree(".+16"), "(+ . 16)");
        assert_eq!(tree(".-16"), "(- . 16)");
        assert_eq!(tree("label + 8"), "(+ label 8)");
        assert_eq!(tree("end - start"), "(- end start)");
    }

    #[test]
    fn errors() {
        assert_eq!(
            parse("1 +"),
            Err(vec!["expected expression, found end of file".into()])
        );
        assert_eq!(
            parse("(1 + 2"),
            Err(vec!["expected ')', found end of file".into()])
        );
        assert_eq!(
            parse(")"),
            Err(vec!["expected expression, found ')'".into()])
        );
        assert_eq!(
            parse("1 2"),
            Err(vec!["expected end of expression, found a number".into()])
        );
        assert_eq!(
            parse("a +\nb"),
            Err(vec!["expected expression, found end of line".into()])
        );
        assert_eq!(
            parse("#1"),
            Err(vec!["expected expression, found '#'".into()])
        );
    }

    #[test]
    fn spans() {
        let e = parse("  a + b").unwrap();
        assert_eq!(
            e.span.col, 3,
            "binary expression starts at its left operand"
        );
        let e = parse(" (1)").unwrap();
        assert_eq!(e.span.col, 2, "parenthesized expression starts at '('");
        let e = parse("-x").unwrap();
        assert_eq!(e.span.col, 1);
    }

    /// Parses a whole file and renders each item on one line, e.g.
    /// `insn ldr x9, [sp, #16]`; panics on lexer errors.
    fn parse_file(src: &str) -> (Vec<String>, Vec<String>) {
        let (tokens, lex_diags) = lex(src, 0);
        assert!(lex_diags.is_empty(), "lexer errors: {lex_diags:?}");
        let (items, diags) = super::parse(tokens);
        let rendered = items.iter().map(render).collect();
        (rendered, diags.into_iter().map(|d| d.message).collect())
    }

    fn ok(src: &str) -> Vec<String> {
        let (items, errors) = parse_file(src);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        items
    }

    fn render(item: &Item) -> String {
        match &item.kind {
            ItemKind::Label(n) => format!("label {n}"),
            ItemKind::LocalLabel(n) => format!("local {n}"),
            ItemKind::Insn { mnemonic, operands } => {
                let ops: Vec<String> = operands.iter().map(render_operand).collect();
                format!("insn {mnemonic} {}", ops.join(", "))
                    .trim_end()
                    .to_string()
            }
            ItemKind::Directive { name, args } => {
                let args: Vec<String> = args
                    .iter()
                    .map(|a| match a {
                        DirArg::Expr(e) => sexpr(e),
                        DirArg::Str { bytes, .. } => {
                            format!("{:?}", String::from_utf8_lossy(bytes))
                        }
                    })
                    .collect();
                format!("dir {name} {}", args.join(", "))
                    .trim_end()
                    .to_string()
            }
            ItemKind::EndOfFile { file } => format!("eof {file}"),
        }
    }

    fn render_operand(op: &Operand) -> String {
        match &op.kind {
            OperandKind::Imm(e) => format!("#{}", sexpr(e)),
            OperandKind::Mem { base, offset: None } => format!("[{}]", base.text),
            OperandKind::Mem {
                base,
                offset: Some(e),
            } => format!("[{}, #{}]", base.text, sexpr(e)),
            OperandKind::Shift(e) => format!("lsl #{}", sexpr(e)),
            OperandKind::Expr(e) => sexpr(e),
        }
    }

    #[test]
    fn empty_and_comment_only_files() {
        assert!(ok("").is_empty());
        assert!(ok("\n\n// nothing\n/* here */\n").is_empty());
        assert!(ok(";;\n;").is_empty());
    }

    #[test]
    fn register_and_immediate_operands() {
        assert_eq!(ok("add x1, x2, x3"), ["insn add x1, x2, x3"]);
        assert_eq!(ok("addi x1, x2, #-5"), ["insn addi x1, x2, #(neg 5)"]);
        assert_eq!(ok("li x1, #0x10"), ["insn li x1, #16"]);
        assert_eq!(ok("nop"), ["insn nop"]);
        assert_eq!(ok("svc"), ["insn svc"]);
        assert_eq!(ok("mrs x1, status"), ["insn mrs x1, status"]);
    }

    #[test]
    fn memory_operands() {
        assert_eq!(ok("ldr x9, [sp, #16]"), ["insn ldr x9, [sp, #16]"]);
        assert_eq!(ok("ldr x1, [x2]"), ["insn ldr x1, [x2]"]);
        assert_eq!(
            ok("str x9, [sp, #-8 * 2]"),
            ["insn str x9, [sp, #(* (neg 8) 2)]"]
        );
    }

    #[test]
    fn shift_operand() {
        assert_eq!(
            ok("movk x3, #0xBEEF, lsl #32"),
            ["insn movk x3, #48879, lsl #32"]
        );
        assert_eq!(ok("movz x1, #1, LSL #16"), ["insn movz x1, #1, lsl #16"]);
        // `lsl` without `#` is just a name, e.g. a label called lsl.
        assert_eq!(ok("b lsl"), ["insn b lsl"]);
    }

    #[test]
    fn mnemonics_and_directives_are_lowercased() {
        assert_eq!(ok("ADD X1, X2, X3"), ["insn add X1, X2, X3"]);
        assert_eq!(ok("LSL x1, x2, x3"), ["insn lsl x1, x2, x3"]);
        assert_eq!(ok(".TEXT"), ["dir .text"]);
    }

    #[test]
    fn branch_targets() {
        assert_eq!(ok("beqz x1, 2f"), ["insn beqz x1, 2f"]);
        assert_eq!(ok("b .-16"), ["insn b (- . 16)"]);
        assert_eq!(ok("bl lr, label+8"), ["insn bl lr, (+ label 8)"]);
    }

    #[test]
    fn labels() {
        assert_eq!(ok("loop:"), ["label loop"]);
        assert_eq!(ok("a: b: nop"), ["label a", "label b", "insn nop"]);
        assert_eq!(ok("1: nop"), ["local 1", "insn nop"]);
        assert_eq!(ok("  .L1: nop"), ["label .L1", "insn nop"]);
        assert_eq!(ok("Loop:"), ["label Loop"], "labels keep their case");
    }

    #[test]
    fn semicolon_separates_statements() {
        assert_eq!(
            ok("a: nop; b: nop"),
            ["label a", "insn nop", "label b", "insn nop"]
        );
        assert_eq!(ok("nop;;hlt;"), ["insn nop", "insn hlt"]);
    }

    #[test]
    fn directives() {
        assert_eq!(ok(".text"), ["dir .text"]);
        assert_eq!(ok(r#".asciz "a", "b""#), [r#"dir .asciz "a", "b""#]);
        assert_eq!(ok(".word 1, label"), ["dir .word 1, label"]);
        assert_eq!(ok(".space 16, 0xFF"), ["dir .space 16, 255"]);
        assert_eq!(ok(".equ SIZE, 4*8"), ["dir .equ SIZE, (* 4 8)"]);
        assert_eq!(ok(".req counter, x9"), ["dir .req counter, x9"]);
        assert_eq!(ok(r#".include "lib.s""#), [r#"dir .include "lib.s""#]);
        assert_eq!(
            ok("msg: .asciz \"hi\""),
            ["label msg", r#"dir .asciz "hi""#]
        );
    }

    #[test]
    fn spec_example_program() {
        let src = r#"
.text
.globl _start
_start:
    li   x20, #0x10000000     // UART base address
    la   x21, message
1:  ldrb x1, [x21, #0]        // next byte
    beqz x1, 2f               // done on null terminator
3:  ldr  x2, [x20, #8]        // STATUS
    andi x2, x2, #1           // tx ready?
    beqz x2, 3b
    str  x1, [x20, #0]        // DATA
    addi x21, x21, #1
    b    1b
2:  li   x0, #0               // exit code: success
    hlt

.data
message: .asciz "hello\n"
"#;
        let items = ok(src);
        assert_eq!(items.len(), 21);
        assert_eq!(items[3], "insn li x20, #268435456");
        assert_eq!(items[5], "local 1");
        assert_eq!(items[6], "insn ldrb x1, [x21, #0]");
        assert_eq!(items[11], "insn beqz x2, 3b");
        assert_eq!(items[20], r#"dir .asciz "hello\n""#);
    }

    #[test]
    fn statement_errors() {
        let err = |src: &str| parse_file(src).1;
        assert_eq!(
            err("add x1 x2"),
            ["expected ',' or end of statement, found 'x2'"]
        );
        assert_eq!(
            err("ldr x1, [#4]"),
            ["expected register in memory operand, found '#'"]
        );
        assert_eq!(
            err("ldr x1, [x2, 4]"),
            ["expected '#' before offset, found a number"]
        );
        assert_eq!(err("ldr x1, [x2, #4"), ["expected ']', found end of file"]);
        assert_eq!(
            err(r#"add x1, "s""#),
            ["string literal is only allowed in directives"]
        );
        assert_eq!(
            err(".space #16"),
            ["'#' is not used in directive arguments"]
        );
        assert_eq!(
            err("5"),
            ["expected instruction, directive or label, found a number"]
        );
        assert_eq!(
            err(", nop"),
            ["expected instruction, directive or label, found ','"]
        );
        assert_eq!(err("add x1,"), ["expected expression, found end of file"]);
        assert_eq!(
            err("99999999999999999999: nop"),
            ["local label number is too large"]
        );
    }

    #[test]
    fn recovery_skips_to_next_statement() {
        let (items, errors) = parse_file("add x1 x2\nnop\nsub x1,\nhlt");
        assert_eq!(errors.len(), 2);
        assert_eq!(items, ["insn nop", "insn hlt"]);

        let (items, errors) = parse_file("add x1 x2; nop");
        assert_eq!(errors.len(), 1);
        assert_eq!(items, ["insn nop"]);
    }

    #[test]
    fn labels_survive_an_error_in_their_statement() {
        let (items, errors) = parse_file("loop: add x1 x2");
        assert_eq!(errors.len(), 1);
        assert_eq!(items, ["label loop"]);
    }

    #[test]
    fn item_spans() {
        let (tokens, _) = lex("  a: ldr x1, [x2, #4]\n.text", 0);
        let (items, _) = super::parse(tokens);
        let pos: Vec<_> = items.iter().map(|i| (i.span.line, i.span.col)).collect();
        assert_eq!(pos, [(1, 3), (1, 6), (2, 1)]);
        let ItemKind::Insn { operands, .. } = &items[1].kind else {
            panic!()
        };
        assert_eq!(operands[1].span.col, 14, "memory operand starts at '['");
    }
}
