//! Expression evaluation (spec: Assembly syntax)
//!
//! Arithmetic is 64-bit and wraps; `/` is signed and truncates toward
//! zero; `>>` is an arithmetic shift. A shift amount is read as an
//! unsigned number: from 64 up (a negative amount included), `<<` gives
//! 0 and `>>` gives the sign fill.

use crate::ast::BinOp;
use crate::diag::{Diagnostic, Span};
use crate::ir::{Expr, ExprKind, Program, SymId, SymKind, Symbol};

/// Why an expression has no value
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// `/` with a zero divisor, `span` is the division
    DivByZero { span: Span },
    /// A label or `.` where a constant is needed. `used` describes it.
    NotConstant { span: Span, used: String },
    /// `.` in an `.equ` value
    DotInEqu { span: Span },
}

impl EvalError {
    pub fn span(&self) -> Span {
        match self {
            EvalError::DivByZero { span }
            | EvalError::NotConstant { span, .. }
            | EvalError::DotInEqu { span } => *span,
        }
    }

    pub fn to_diag(&self, what: &str) -> Diagnostic {
        let message = match self {
            EvalError::DivByZero { .. } => "division by zero".to_string(),
            EvalError::NotConstant { used, .. } => {
                format!("{what} must be a constant expression, but it uses {used}")
            }
            EvalError::DotInEqu { .. } => DOT_IN_EQU.to_string(),
        };
        Diagnostic::error(self.span(), message)
    }
}

const DOT_IN_EQU: &str = "'.' cannot be used in an '.equ' value";

#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub program: &'a Program,
    /// Label addresses, indexed by `SymId`.
    pub labels: Option<&'a [u64]>,
    /// The value of `.`.
    pub dot: Option<u64>,
}

impl<'a> Ctx<'a> {
    /// A context for constant expression
    pub fn constant(program: &'a Program) -> Self {
        Ctx {
            program,
            labels: None,
            dot: None,
        }
    }
}

/// Evaluates `e`. `.equ` names are evaluated where they are used; the
/// caller must have run `check_equs`, so there are no cycles.
pub fn eval(ctx: Ctx, e: &Expr) -> Result<u64, EvalError> {
    eval_in(ctx, e, false)
}

fn eval_in(ctx: Ctx, e: &Expr, in_equ: bool) -> Result<u64, EvalError> {
    Ok(match &e.kind {
        ExprKind::Int(v) => *v,
        ExprKind::Sym(id) => {
            let sym = &ctx.program.symbols[*id];
            match &sym.kind {
                SymKind::Equ(body) => eval_in(ctx, body, true)?,
                SymKind::Label(_) | SymKind::LocalLabel(_) => match ctx.labels {
                    Some(labels) => labels[*id],
                    None => {
                        return Err(EvalError::NotConstant {
                            span: e.span,
                            used: format!("label '{}'", display_name(sym)),
                        });
                    }
                },
                SymKind::Undefined => unreachable!("undefined symbol after resolve"),
            }
        }
        ExprKind::Dot => {
            if in_equ {
                return Err(EvalError::DotInEqu { span: e.span });
            }
            match ctx.dot {
                Some(dot) => dot,
                None => {
                    return Err(EvalError::NotConstant {
                        span: e.span,
                        used: "'.'".to_string(),
                    });
                }
            }
        }
        ExprKind::Neg(x) => eval_in(ctx, x, in_equ)?.wrapping_neg(),
        ExprKind::Binary { op, lhs, rhs } => {
            let a = eval_in(ctx, lhs, in_equ)?;
            let b = eval_in(ctx, rhs, in_equ)?;
            match op {
                BinOp::Mul => a.wrapping_mul(b),
                BinOp::Div => {
                    if b == 0 {
                        return Err(EvalError::DivByZero { span: e.span });
                    }
                    (a as i64).wrapping_div(b as i64) as u64
                }
                BinOp::Add => a.wrapping_add(b),
                BinOp::Sub => a.wrapping_sub(b),
                BinOp::Shl => {
                    if b >= 64 {
                        0
                    } else {
                        a << b
                    }
                }
                BinOp::Shr => ((a as i64) >> b.min(63)) as u64,
                BinOp::And => a & b,
                BinOp::Xor => a ^ b,
                BinOp::Or => a | b,
            }
        }
    })
}

/// The name of a symbol as the user wrote it
pub fn display_name(sym: &Symbol) -> &str {
    match sym.kind {
        SymKind::LocalLabel(_) => sym.name.split('#').next().unwrap_or(&sym.name),
        _ => &sym.name,
    }
}

/// Checks every `.equ` value.
pub fn check_equs(p: &Program) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    // 0: not visited, 1: on the current path, 2: done.
    let mut state = vec![0u8; p.symbols.len()];
    let mut path = Vec::new();
    let mut equs: Vec<SymId> = (0..p.symbols.len())
        .filter(|&id| matches!(p.symbols[id].kind, SymKind::Equ(_)))
        .collect();
    equs.sort_by_key(|&id| {
        let s = p.symbols[id].span;
        (s.file, s.line, s.col)
    });
    for id in equs {
        if let SymKind::Equ(body) = &p.symbols[id].kind {
            for_each_dot(body, &mut |span| {
                diags.push(Diagnostic::error(span, DOT_IN_EQU));
            });
        }
        if state[id] == 0 {
            visit(p, id, &mut state, &mut path, &mut diags);
        }
    }
    diags
}

/// Depth-first walk over `.equ` references; a reference to a name on
/// the current path closes a cycle, reported at that name's definition.
fn visit(
    p: &Program,
    id: SymId,
    state: &mut [u8],
    path: &mut Vec<SymId>,
    diags: &mut Vec<Diagnostic>,
) {
    state[id] = 1;
    path.push(id);
    if let SymKind::Equ(body) = &p.symbols[id].kind {
        let mut refs = Vec::new();
        for_each_sym(body, &mut |r| refs.push(r));
        for r in refs {
            if !matches!(p.symbols[r].kind, SymKind::Equ(_)) {
                continue;
            }
            match state[r] {
                0 => visit(p, r, state, path, diags),
                1 => {
                    let start = path.iter().position(|&s| s == r).unwrap();
                    let mut names: Vec<&str> = path[start..]
                        .iter()
                        .map(|&s| p.symbols[s].name.as_str())
                        .collect();
                    names.push(&p.symbols[r].name);
                    diags.push(Diagnostic::error(
                        p.symbols[r].span,
                        format!("'.equ' cycle: {}", names.join(" -> ")),
                    ));
                }
                _ => {}
            }
        }
    }
    path.pop();
    state[id] = 2;
}

fn for_each_sym(e: &Expr, f: &mut dyn FnMut(SymId)) {
    match &e.kind {
        ExprKind::Sym(id) => f(*id),
        ExprKind::Neg(x) => for_each_sym(x, f),
        ExprKind::Binary { lhs, rhs, .. } => {
            for_each_sym(lhs, f);
            for_each_sym(rhs, f);
        }
        ExprKind::Int(_) | ExprKind::Dot => {}
    }
}

fn for_each_dot(e: &Expr, f: &mut dyn FnMut(Span)) {
    match &e.kind {
        ExprKind::Dot => f(e.span),
        ExprKind::Neg(x) => for_each_dot(x, f),
        ExprKind::Binary { lhs, rhs, .. } => {
            for_each_dot(lhs, f);
            for_each_dot(rhs, f);
        }
        ExprKind::Int(_) | ExprKind::Sym(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::program;

    /// Evaluates `.equ` name `k` as a constant.
    fn value(src: &str) -> Result<u64, EvalError> {
        let p = program(src);
        assert!(check_equs(&p).is_empty());
        let k = p.symbols.iter().find(|s| s.name == "k").unwrap();
        let SymKind::Equ(e) = &k.kind else { panic!() };
        eval(Ctx::constant(&p), e)
    }

    fn val(src: &str) -> u64 {
        value(src).unwrap()
    }

    #[test]
    fn arithmetic() {
        assert_eq!(val(".equ k, 1 + 2 << 3"), 24);
        assert_eq!(val(".equ k, 8 - 2 - 1"), 5);
        assert_eq!(val(".equ k, -7 / 2"), (-3i64) as u64);
        assert_eq!(val(".equ k, 7 / -2"), (-3i64) as u64);
        assert_eq!(
            val(".equ k, 0x8000000000000000 / -1"),
            0x8000_0000_0000_0000
        );
        assert_eq!(val(".equ k, 0xFFFFFFFFFFFFFFFF + 2"), 1);
        assert_eq!(val(".equ k, -1 * 3"), (-3i64) as u64);
        assert_eq!(val(".equ k, 6 & 3 | 8 ^ 1"), 11);
    }

    #[test]
    fn shifts() {
        assert_eq!(val(".equ k, 1 << 63"), 1 << 63);
        assert_eq!(val(".equ k, 1 << 64"), 0);
        assert_eq!(val(".equ k, 1 << -1"), 0);
        assert_eq!(val(".equ k, -16 >> 2"), (-4i64) as u64);
        assert_eq!(val(".equ k, -16 >> 100"), u64::MAX);
        assert_eq!(val(".equ k, 16 >> 100"), 0);
    }

    #[test]
    fn equ_chain() {
        assert_eq!(val(".equ k, a * 2\n.equ a, b + 1\n.equ b, 4"), 10);
    }

    #[test]
    fn errors() {
        assert!(matches!(
            value(".equ k, 1 / (2 - 2)"),
            Err(EvalError::DivByZero { .. })
        ));
        let e = value(".equ k, a + 1\n.equ a, f\nf:").unwrap_err();
        assert_eq!(
            e.to_diag("the value").message,
            "the value must be a constant expression, but it uses label 'f'"
        );
        let e = value("1:\n.equ k, 1b").unwrap_err();
        assert!(e.to_diag("x").message.ends_with("uses label '1'"));
    }

    #[test]
    fn labels_and_dot() {
        let p = program("f:\n.equ k, f + 4");
        let labels = vec![0x8000_0010, 0];
        let ctx = Ctx {
            program: &p,
            labels: Some(&labels),
            dot: Some(0x8000_0020),
        };
        let k = p.symbols.iter().find(|s| s.name == "k").unwrap();
        let SymKind::Equ(e) = &k.kind else { panic!() };
        assert_eq!(eval(ctx, e), Ok(0x8000_0014));
        let dot = Expr {
            kind: ExprKind::Dot,
            span: k.span,
        };
        assert_eq!(eval(ctx, &dot), Ok(0x8000_0020));
        assert!(matches!(
            eval(Ctx::constant(&p), &dot),
            Err(EvalError::NotConstant { .. })
        ));
    }

    fn equ_errors(src: &str) -> Vec<String> {
        check_equs(&program(src))
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    #[test]
    fn equ_checks() {
        assert_eq!(equ_errors(".equ a, a + 1"), ["'.equ' cycle: a -> a"]);
        assert_eq!(
            equ_errors(".equ a, b\n.equ b, c\n.equ c, a"),
            ["'.equ' cycle: a -> b -> c -> a"]
        );
        assert_eq!(equ_errors(".equ a, . + 4"), [DOT_IN_EQU]);
        assert!(equ_errors(".equ a, b + b\n.equ b, 1").is_empty());
    }
}
