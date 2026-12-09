//! (spec: Assembly syntax)
//!
//! The lexer does not stop at the first error: it reports the problem,
//! skips the offending character and continues, so one run can show
//! several error.

use crate::diag::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

/// Splits src into tokens.
/// file is the source file's index as in Span.
pub fn lex(src: &str, file: u32) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut lx = Lexer {
        chars: src.chars().collect(),
        pos: 0,
        file,
        line: 1,
        col: 1,
        tokens: Vec::new(),
        diags: Vec::new(),
    };
    lx.run();
    (lx.tokens, lx.diags)
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '.'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '$'
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    file: u32,
    line: u32,
    col: u32,
    tokens: Vec<Token>,
    diags: Vec<Diagnostic>,
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    // I hope it is going to be the last one
    fn peek3(&self) -> Option<char> {
        self.chars.get(self.pos + 2).copied()
    }

    /// Consumes one character
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn span(&self) -> Span {
        Span {
            file: self.file,
            line: self.line,
            col: self.col,
        }
    }

    fn push(&mut self, kind: TokenKind, span: Span) {
        self.tokens.push(Token { kind, span });
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, message));
    }

    fn run(&mut self) {
        while let Some(c) = self.peek() {
            let start = self.span();
            match c {
                ' ' | '\t' | '\r' => {
                    self.bump();
                }
                '\n' => {
                    self.bump();
                    self.push(TokenKind::Newline, start);
                }
                '/' if self.peek2() == Some('/') => self.line_comment(),
                '/' if self.peek2() == Some('*') => self.block_comment(),
                c if is_ident_start(c) => self.ident(),
                c if c.is_ascii_digit() => self.number(),
                '"' => self.string(),
                '\'' => self.char_literal(),
                '<' | '>' => self.shift(c),
                _ => {
                    self.bump();
                    match punct(c) {
                        Some(kind) => self.push(kind, start),
                        None => self.error(start, format!("unexpected character '{c}'")),
                    }
                }
            }
        }
        let end = self.span();
        self.push(TokenKind::Eof, end);
    }

    fn line_comment(&mut self) {
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.bump();
        }
    }

    fn block_comment(&mut self) {
        let start = self.span();
        self.bump();
        self.bump();
        let mut saw_newline = false;

        loop {
            match self.peek() {
                None => {
                    self.error(start, "unterminated block comment");
                    return;
                }
                Some('*') if self.peek2() == Some('/') => {
                    self.bump();
                    self.bump();
                    break;
                }
                Some(c) => {
                    saw_newline |= c == '\n';
                    self.bump();
                }
            }
        }
        if saw_newline {
            self.push(TokenKind::Newline, start);
        }
    }

    /// A number literal or a local reference (1b/1f).
    fn number(&mut self) {
        let start = self.span();
        let radix = match (self.peek2(), self.peek3()) {
            (Some('x'), Some(c)) if c.is_ascii_hexdigit() || c == '_' => 16,
            (Some('b'), Some('0' | '1' | '_')) => 2,
            _ => 10,
        };
        let mut text = String::new();
        if radix != 10 {
            text.push(self.bump().unwrap());
            text.push(self.bump().unwrap());
        }

        let mut value: Option<u128> = Some(0);
        let mut digits = 0;
        let mut underscores = false;
        while let Some(c) = self.peek() {
            let digit = match c {
                '_' => {
                    underscores = true;
                    None
                }
                c => match c.to_digit(radix) {
                    Some(d) => Some(d),
                    None => break,
                },
            };
            text.push(c);
            self.bump();
            if let Some(d) = digit {
                digits += 1;
                value = value
                    .and_then(|v| v.checked_mul(radix as u128))
                    .and_then(|v| v.checked_add(d as u128));
            }
        }

        let suffix = self.peek();
        let suffix_alone = !self.peek2().is_some_and(is_ident_continue);
        if radix == 10 && matches!(suffix, Some('b' | 'f')) && suffix_alone {
            let forward = suffix == Some('f');
            text.push(self.bump().unwrap());
            if underscores {
                self.error(
                    start,
                    format!("local label reference '{text}' must use plain decimal digits"),
                );
                return;
            }
            match value.and_then(|v| u64::try_from(v).ok()) {
                Some(label) => self.push(TokenKind::LocalRef { label, forward }, start),
                None => self.error(
                    start,
                    format!("local label number in '{text}' is too large"),
                ),
            }
            return;
        }

        if self.peek().is_some_and(is_ident_continue) || digits == 0 {
            while let Some(c) = self.peek().filter(|&c| is_ident_continue(c)) {
                text.push(c);
                self.bump();
            }
            self.error(start, format!("invalid number literal '{text}'"));
            return;
        }

        match value {
            Some(v) => self.push(TokenKind::Int(v), start),
            None => self.error(
                start,
                format!("number literal '{text}' does not fit in 128 bits"),
            ),
        }
    }

    fn escape(&mut self, at: Span) -> Option<u8> {
        let c = match self.peek() {
            Some(c) if c != '\n' => c,
            _ => {
                self.error(at, "incomplete message sequence");
                return None;
            }
        };
        self.bump();
        let byte = match c {
            'n' => b'\n',
            't' => b'\t',
            'r' => b'\r',
            '0' => 0,
            '\\' => b'\\',
            '\'' => b'\'',
            '"' => b'"',
            'x' => {
                let hi = self.peek().and_then(|c| c.to_digit(16));
                let lo = self.peek2().and_then(|c| c.to_digit(16));
                match (hi, lo) {
                    (Some(hi), Some(lo)) => {
                        self.bump();
                        self.bump();
                        (hi * 16 + lo) as u8
                    }
                    _ => {
                        self.error(at, "'\\x' must be followed by two hex digits");
                        return None;
                    }
                }
            }
            other => {
                self.error(at, format!("unknown escape sequence '\\{other}'"));
                return None;
            }
        };
        Some(byte)
    }

    fn string(&mut self) {
        let start = self.span();
        self.bump();
        let mut bytes = Vec::new();
        let mut ok = true;
        loop {
            match self.peek() {
                None | Some('\n') => {
                    self.error(start, "unterminated string");
                    return;
                }
                Some('"') => {
                    self.bump();
                    break;
                }
                Some('\\') => {
                    let at = self.span();
                    self.bump();
                    match self.escape(at) {
                        Some(b) => bytes.push(b),
                        None => ok = false,
                    }
                }
                Some(c) => {
                    self.bump();
                    let mut buf = [0; 4];
                    bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        if ok {
            self.push(TokenKind::Str(bytes), start);
        }
    }

    fn char_literal(&mut self) {
        let start = self.span();
        self.bump();
        let mut values = Vec::new();
        let mut ok = true;
        loop {
            match self.peek() {
                None | Some('\n') => {
                    self.error(start, "unterminated character literal");
                    return;
                }
                Some('\'') => {
                    self.bump();
                    break;
                }
                Some('\\') => {
                    let at = self.span();
                    self.bump();
                    match self.escape(at) {
                        Some(b) => values.push(b),
                        None => ok = false,
                    }
                }
                Some(c) => {
                    self.bump();
                    if c.is_ascii() {
                        values.push(c as u8);
                    } else {
                        self.error(
                            start,
                            "character literal must be ASCII, use '\\xHH' for other bytes",
                        );
                        ok = false;
                    }
                }
            }
        }
        if !ok {
            return;
        }
        match values.as_slice() {
            [] => self.error(start, "empty character literal"),
            [b] => self.push(TokenKind::Int(*b as u128), start),
            _ => self.error(
                start,
                "character literal must contain exactly one character",
            ),
        }
    }

    fn ident(&mut self) {
        let start = self.span();
        let mut name = String::new();
        while let Some(c) = self.peek().filter(|&c| is_ident_continue(c)) {
            name.push(c);
            self.bump();
        }
        if name == "." {
            self.push(TokenKind::Dot, start);
        } else {
            self.push(TokenKind::Ident(name), start);
        }
    }

    fn shift(&mut self, c: char) {
        let start = self.span();
        self.bump();
        if self.peek() == Some(c) {
            self.bump();
            let kind = if c == '<' {
                TokenKind::Shl
            } else {
                TokenKind::Shr
            };
            self.push(kind, start);
        } else {
            self.error(
                start,
                format!("unexpected character '{c}', did you mean '{c}{c}'?"),
            );
        }
    }
}

fn punct(c: char) -> Option<TokenKind> {
    Some(match c {
        ',' => TokenKind::Comma,
        ':' => TokenKind::Colon,
        ';' => TokenKind::Semicolon,
        '[' => TokenKind::LBracket,
        ']' => TokenKind::RBracket,
        '(' => TokenKind::LParen,
        ')' => TokenKind::RParen,
        '#' => TokenKind::Hash,
        '+' => TokenKind::Plus,
        '-' => TokenKind::Minus,
        '*' => TokenKind::Star,
        '/' => TokenKind::Slash,
        '&' => TokenKind::Amp,
        '|' => TokenKind::Pipe,
        '^' => TokenKind::Caret,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind::*;

    /// Token kinds only, without the trailing `Eof`; panics on errors.
    fn kinds(src: &str) -> Vec<TokenKind> {
        let (tokens, diags) = lex(src, 0);
        assert!(diags.is_empty(), "unexpected errors: {diags:?}");
        assert_eq!(tokens.last().map(|t| &t.kind), Some(&Eof));
        tokens[..tokens.len() - 1]
            .iter()
            .map(|t| t.kind.clone())
            .collect()
    }

    fn id(s: &str) -> TokenKind {
        Ident(s.to_string())
    }

    fn errors(src: &str) -> Vec<String> {
        lex(src, 0).1.into_iter().map(|d| d.message).collect()
    }

    #[test]
    fn empty_input_is_just_eof() {
        assert_eq!(kinds(""), vec![]);
    }

    #[test]
    fn idents_and_punctuation() {
        assert_eq!(
            kinds("str x9, [sp, #-off]"),
            vec![
                id("str"),
                id("x9"),
                Comma,
                LBracket,
                id("sp"),
                Comma,
                Hash,
                Minus,
                id("off"),
                RBracket
            ]
        );
    }

    #[test]
    fn label_and_statements() {
        assert_eq!(
            kinds("a: nop; b: nop"),
            vec![
                id("a"),
                Colon,
                id("nop"),
                Semicolon,
                id("b"),
                Colon,
                id("nop")
            ]
        );
    }

    #[test]
    fn ident_characters() {
        assert_eq!(kinds(".text"), vec![id(".text")]);
        assert_eq!(kinds("_start"), vec![id("_start")]);
        assert_eq!(kinds("a.b$c_9"), vec![id("a.b$c_9")]);
        assert_eq!(kinds("ADD"), vec![id("ADD")], "case is kept");
    }

    #[test]
    fn lone_dot_is_current_location() {
        assert_eq!(kinds(". + n"), vec![Dot, Plus, id("n")]);
        assert_eq!(kinds(".-"), vec![Dot, Minus]);
    }

    #[test]
    fn operators() {
        assert_eq!(
            kinds("( ) * / << >> & | ^ + -"),
            vec![
                LParen, RParen, Star, Slash, Shl, Shr, Amp, Pipe, Caret, Plus, Minus
            ]
        );
    }

    #[test]
    fn newlines_and_crlf() {
        assert_eq!(
            kinds("a\nb\r\nc\n"),
            vec![id("a"), Newline, id("b"), Newline, id("c"), Newline]
        );
    }

    #[test]
    fn line_comments() {
        assert_eq!(
            kinds("nop // comment ; [ ]\nhlt"),
            vec![id("nop"), Newline, id("hlt")]
        );
        assert_eq!(kinds("// only a comment"), vec![]);
    }

    #[test]
    fn block_comments() {
        assert_eq!(kinds("a /* b */ c"), vec![id("a"), id("c")]);
        // Spanning lines: one Newline, so a and c are separate statements.
        assert_eq!(kinds("a /* x\ny\nz */ c"), vec![id("a"), Newline, id("c")]);
        // Not nested: the first */ ends the comment.
        assert_eq!(kinds("/* /* */ a"), vec![id("a")]);
    }

    #[test]
    fn unterminated_block_comment() {
        assert_eq!(
            errors("nop /* never closed"),
            ["unterminated block comment"]
        );
    }

    #[test]
    fn unexpected_characters_are_reported_and_skipped() {
        let (tokens, diags) = lex("add @ x1, ~x2", 0);
        let msgs: Vec<_> = diags.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            msgs,
            ["unexpected character '@'", "unexpected character '~'"]
        );
        let kinds: Vec<_> = tokens.into_iter().map(|t| t.kind).collect();
        assert_eq!(kinds, vec![id("add"), id("x1"), Comma, id("x2"), Eof]);
    }

    #[test]
    fn single_angle_bracket() {
        assert_eq!(
            errors("a < b"),
            ["unexpected character '<', did you mean '<<'?"]
        );
    }

    #[test]
    fn spans() {
        let (tokens, _) = lex("  add x1\n\tb: ", 3);
        let pos: Vec<_> = tokens
            .iter()
            .map(|t| (t.span.file, t.span.line, t.span.col))
            .collect();
        // add, x1, Newline, b, :, Eof
        assert_eq!(
            pos,
            vec![
                (3, 1, 3),
                (3, 1, 7),
                (3, 1, 9),
                (3, 2, 2),
                (3, 2, 3),
                (3, 2, 5)
            ]
        );
    }

    #[test]
    fn error_span_points_at_character() {
        let (_, diags) = lex("nop\n  @", 0);
        assert_eq!((diags[0].span.line, diags[0].span.col), (2, 3));
    }

    #[test]
    fn decimal_hex_binary() {
        assert_eq!(kinds("42"), vec![Int(42)]);
        assert_eq!(kinds("0"), vec![Int(0)]);
        assert_eq!(kinds("007"), vec![Int(7)]);
        assert_eq!(kinds("0x2A 0x2a 0xff"), vec![Int(42), Int(42), Int(255)]);
        assert_eq!(kinds("0b1010"), vec![Int(10)]);
    }

    #[test]
    fn underscores() {
        assert_eq!(kinds("1_000"), vec![Int(1000)]);
        assert_eq!(kinds("0x8000_0000"), vec![Int(0x8000_0000)]);
        assert_eq!(kinds("0b1010_0101"), vec![Int(0b1010_0101)]);
    }

    #[test]
    fn immediate_and_expression_tokens() {
        assert_eq!(kinds("#-5"), vec![Hash, Minus, Int(5)]);
        assert_eq!(kinds(".+16"), vec![Dot, Plus, Int(16)]);
        assert_eq!(
            kinds("li x1, #0xDEADBEEFCAFEBABE"),
            vec![id("li"), id("x1"), Comma, Hash, Int(0xDEAD_BEEF_CAFE_BABE)]
        );
    }

    #[test]
    fn literals_are_128_bit() {
        let max = format!("0x{}", "f".repeat(32));
        assert_eq!(kinds(&max), vec![Int(u128::MAX)]);
        let over = format!("0x1{}", "0".repeat(32));
        assert_eq!(
            errors(&over),
            [format!("number literal '{over}' does not fit in 128 bits")]
        );
    }

    #[test]
    fn local_label_references() {
        assert_eq!(
            kinds("1b 1f 42f"),
            vec![
                LocalRef {
                    label: 1,
                    forward: false
                },
                LocalRef {
                    label: 1,
                    forward: true
                },
                LocalRef {
                    label: 42,
                    forward: true
                }
            ]
        );
        // `0b` with no binary digit after it is local label 0, backward.
        assert_eq!(
            kinds("0b 0f"),
            vec![
                LocalRef {
                    label: 0,
                    forward: false
                },
                LocalRef {
                    label: 0,
                    forward: true
                }
            ]
        );
        assert_eq!(
            kinds("beqz x1, 2f"),
            vec![
                id("beqz"),
                id("x1"),
                Comma,
                LocalRef {
                    label: 2,
                    forward: true
                }
            ]
        );
    }

    #[test]
    fn local_label_definition_is_number_and_colon() {
        assert_eq!(kinds("1: nop"), vec![Int(1), Colon, id("nop")]);
    }

    #[test]
    fn invalid_number_literals() {
        assert_eq!(errors("12abc"), ["invalid number literal '12abc'"]);
        assert_eq!(errors("0b2"), ["invalid number literal '0b2'"]);
        assert_eq!(errors("0x"), ["invalid number literal '0x'"]);
        assert_eq!(errors("0xg"), ["invalid number literal '0xg'"]);
        assert_eq!(errors("0x_"), ["invalid number literal '0x_'"]);
        assert_eq!(errors("0X1F"), ["invalid number literal '0X1F'"]);
        assert_eq!(errors("1B"), ["invalid number literal '1B'"]);
        assert_eq!(errors("1bx"), ["invalid number literal '1bx'"]);
        assert_eq!(
            errors("1_0f"),
            ["local label reference '1_0f' must use plain decimal digits"]
        );
    }

    #[test]
    fn lexing_continues_after_bad_number() {
        let (tokens, diags) = lex("addi x1, x1, #12abc // oops\nnop", 0);
        assert_eq!(diags.len(), 1);
        let kinds: Vec<_> = tokens.into_iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                id("addi"),
                id("x1"),
                Comma,
                id("x1"),
                Comma,
                Hash,
                Newline,
                id("nop"),
                Eof
            ]
        );
    }

    #[test]
    fn number_spans() {
        let (tokens, _) = lex("  #0x10", 0);
        assert_eq!((tokens[1].span.line, tokens[1].span.col), (1, 4));
    }

    fn s(bytes: &[u8]) -> TokenKind {
        Str(bytes.to_vec())
    }

    #[test]
    fn strings() {
        assert_eq!(kinds(r#""hello\n""#), vec![s(b"hello\n")]);
        assert_eq!(kinds(r#""""#), vec![s(b"")]);
        assert_eq!(
            kinds(r#".asciz "a", "b""#),
            vec![id(".asciz"), s(b"a"), Comma, s(b"b")]
        );
    }

    #[test]
    fn string_escapes() {
        assert_eq!(kinds(r#""\n\t\r\0\\\'\"""#), vec![s(b"\n\t\r\0\\'\"")]);
        assert_eq!(kinds(r#""\x41\xff\x00""#), vec![s(&[0x41, 0xFF, 0x00])]);
    }

    #[test]
    fn separators_inside_strings_are_text() {
        assert_eq!(kinds(r#""a;b // c /* d""#), vec![s(b"a;b // c /* d")]);
    }

    #[test]
    fn non_ascii_in_string_is_utf8() {
        assert_eq!(kinds("\"ğ\""), vec![s("ğ".as_bytes())]);
    }

    #[test]
    fn string_errors() {
        assert_eq!(errors(r#""\q""#), [r"unknown escape sequence '\q'"]);
        assert_eq!(
            errors(r#""\x4""#),
            [r"'\x' must be followed by two hex digits"]
        );
        assert_eq!(
            errors(r#""\xg0""#),
            [r"'\x' must be followed by two hex digits"]
        );
        assert_eq!(errors("\"abc"), ["unterminated string"]);
    }

    #[test]
    fn unterminated_string_stops_at_end_of_line() {
        let (tokens, diags) = lex("\"abc\nnop", 0);
        assert_eq!(diags.len(), 1);
        let kinds: Vec<_> = tokens.into_iter().map(|t| t.kind).collect();
        assert_eq!(kinds, vec![Newline, id("nop"), Eof]);
    }

    #[test]
    fn character_literals() {
        assert_eq!(kinds("'A'"), vec![Int(65)]);
        assert_eq!(kinds(r"'\n'"), vec![Int(10)]);
        assert_eq!(kinds(r"'\''"), vec![Int(39)]);
        assert_eq!(kinds(r"'\\'"), vec![Int(92)]);
        assert_eq!(kinds(r"'\x7f'"), vec![Int(127)]);
        assert_eq!(kinds("'\"'"), vec![Int(34)]);
        assert_eq!(kinds("#'A'"), vec![Hash, Int(65)]);
    }

    #[test]
    fn character_literal_errors() {
        assert_eq!(errors("''"), ["empty character literal"]);
        assert_eq!(
            errors("'AB'"),
            ["character literal must contain exactly one character"]
        );
        assert_eq!(
            errors("'ğ'"),
            [r"character literal must be ASCII, use '\xHH' for other bytes"]
        );
        assert_eq!(errors("'A"), ["unterminated character literal"]);
        assert_eq!(errors(r"'\q'"), [r"unknown escape sequence '\q'"]);
    }

    #[test]
    fn escape_error_points_at_backslash() {
        let (_, diags) = lex(r#"  "ab\q""#, 0);
        assert_eq!((diags[0].span.line, diags[0].span.col), (1, 6));
    }
}
