//! Layout stage: addresses for every statement and label (spec: Directive
//! rules, Entry point, Pseudo-instruction expansions).
//!
//! 1. Constant arguments (`li`, `.space`, `.align`, `.org`) are evaluated
//!    and checked once; `li` gets its final expansion here.
//! 2. Passes place the four sections one after another until no size
//!    changes. Only `la` changes size: it starts as one `adr` and becomes
//!    a `movz` / `movk` chain when the target is out of reach. It never
//!    shrinks back, so addresses only grow and the passes end.
//! 3. Checks that need final addresses: instruction alignment, backward
//!    `.org`, the RAM size limit, the reach of the entry stub, `la`
//!    targets and misaligned data (a warning).

use crate::diag::{Diagnostic, Span};
use crate::eval::{Ctx, EvalError, check_equs, eval};
use crate::ir::{Expr, Program, StmtKind};
use crate::section::{RAM_BASE, RAM_END, RAM_SIZE, SECTION_ALIGN, SectionKind};

/// One instruction of a `li` or `la` expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    /// `addi rd, xzr, #imm`
    Addi(i16),
    /// `movz rd, #imm, lsl #shift`
    Movz { imm: u16, shift: u32 },
    /// `movk rd, #imm, lsl #shift`
    Movk { imm: u16, shift: u32 },
}

/// `movz` for the lowest non-zero quarter, then a `movk` for each higher
/// non-zero quarter; a single `movz #0` for zero.
pub fn wide(v: u64) -> Vec<Piece> {
    let mut out = Vec::new();
    for hw in 0..4 {
        let shift = 16 * hw;
        let imm = (v >> shift) as u16;
        if imm == 0 {
            continue;
        }
        out.push(if out.is_empty() {
            Piece::Movz { imm, shift }
        } else {
            Piece::Movk { imm, shift }
        });
    }
    if out.is_empty() {
        out.push(Piece::Movz { imm: 0, shift: 0 });
    }
    out
}

/// The expansion of li
pub fn li_pieces(v: u64) -> Vec<Piece> {
    match i16::try_from(v as i64) {
        Ok(imm) => vec![Piece::Addi(imm)],
        Err(_) => wide(v),
    }
}

/// Whether `adr` at `pc` reaches `target` (+- 1 MiB).
pub fn adr_reaches(pc: u64, target: u64) -> bool {
    let off = target.wrapping_sub(pc) as i64;
    (-(1 << 20)..(1 << 20)).contains(&off)
}

/// How a statement is emitted, beyond what its 'StmtKind' says
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Form {
    /// Nothing more: labels, instructions, data, .align, .org
    Plain,
    /// `li`: its expansion.
    Li(Vec<Piece>),
    /// `la`: one `adr`, or `n` instruction slots for the `wide` chain of
    /// the target. When the chain is shorter than the slots, the rest
    /// are `nop` (the slots never shrink).
    La(LaForm),
    /// `.space`: the fill byte; the size is the statement's size.
    Fill(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaForm {
    Adr,
    Long(u8),
}

/// A statement with its place in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub addr: u64,
    pub size: u64,
    pub form: Form,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionLayout {
    pub base: u64,
    pub end: u64,
    /// Parallel to the section's statements in the program.
    pub stmts: Vec<Placed>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Whether `b <entry>` is placed at `RAM_BASE`, as the first word of
    /// `.text` (CONTRACTS S2).
    pub stub: bool,
    /// Indexed by `SectionKind as usize`.
    pub sections: [SectionLayout; 4],
    /// Label addresses, indexed by `SymId`; 0 for other symbols.
    pub labels: Vec<u64>,
}

impl Layout {
    pub fn section(&self, kind: SectionKind) -> &SectionLayout {
        &self.sections[kind as usize]
    }
}

/// A safety net: the passes end on their own (sizes only grow), so
/// hitting this is a bug
const MAX_PASSES: usize = 100;

/// The reach of the entry stub `b <entry>` at `RAM_BASE`.
const STUB_REACH: u64 = (1 << 27) - 4;

const KINDS: [SectionKind; 4] = [
    SectionKind::Text,
    SectionKind::Rodata,
    SectionKind::Data,
    SectionKind::Bss,
];

/// Lays out a resolved program without errors. Returns `None` if
/// there are errors; the diagnostics may include warnings either way.
pub fn layout(p: &Program) -> (Option<Layout>, Vec<Diagnostic>) {
    let diags = check_equs(p);
    if !diags.is_empty() {
        return (None, diags);
    }
    let mut l = Layouter::new(p);
    l.prepare();
    if l.has_errors() {
        return (None, l.diags);
    }
    if !l.converge() {
        return (None, l.diags);
    }
    l.check();
    if l.has_errors() {
        return (None, l.diags);
    }
    let sections = KINDS.map(|k| {
        let k = k as usize;
        let stmts = (0..l.forms[k].len())
            .map(|i| Placed {
                addr: l.addrs[k][i],
                size: l.sizes[k][i],
                form: l.forms[k][i].clone(),
            })
            .collect();
        SectionLayout {
            base: l.bases[k],
            end: l.ends[k],
            stmts,
        }
    });
    let layout = Layout {
        stub: l.stub,
        sections,
        labels: l.labels,
    };
    (Some(layout), l.diags)
}

struct Layouter<'a> {
    p: &'a Program,
    diags: Vec<Diagnostic>,
    /// Per section and statement: the form and the constant argument of
    /// `.space` (size), `.align` (power) and `.org` (address).
    forms: [Vec<Form>; 4],
    args: [Vec<u64>; 4],
    /// Results of the last pass.
    addrs: [Vec<u64>; 4],
    sizes: [Vec<u64>; 4],
    bases: [u64; 4],
    ends: [u64; 4],
    labels: Vec<u64>,
    stub: bool,
    /// The first statement that ends past `RAM_END`
    overflow: Option<Span>,
}

impl<'a> Layouter<'a> {
    fn new(p: &'a Program) -> Self {
        let n = |k: usize| p.sections[k].len();
        Layouter {
            p,
            diags: Vec::new(),
            forms: std::array::from_fn(|k| vec![Form::Plain; n(k)]),
            args: std::array::from_fn(|k| vec![0; n(k)]),
            addrs: std::array::from_fn(|k| vec![0; n(k)]),
            sizes: std::array::from_fn(|k| vec![0; n(k)]),
            bases: [0; 4],
            ends: [0; 4],
            labels: vec![0; p.symbols.len()],
            stub: false,
            overflow: None,
        }
    }

    fn has_errors(&self) -> bool {
        self.diags
            .iter()
            .any(|d| d.severity == crate::diag::Severity::Error)
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, message));
    }

    /// Evaluates a constant expression, `what` names it in errors. A
    /// label is reported at the whole expression, which may reach it
    /// through `.equ` names.
    fn constant(&mut self, e: &Expr, what: &str) -> Option<u64> {
        match eval(Ctx::constant(self.p), e) {
            Ok(v) => Some(v),
            Err(err) => {
                let mut d = err.to_diag(what);
                if matches!(err, EvalError::NotConstant { .. }) {
                    d.span = e.span;
                }
                self.diags.push(d);
                None
            }
        }
    }

    /// Step 1: constant arguments and li expansion.
    fn prepare(&mut self) {
        let p = self.p;
        for k in 0..4 {
            for (i, stmt) in p.sections[k].iter().enumerate() {
                match &stmt.kind {
                    StmtKind::Li { value, .. } => {
                        if let Some(v) = self.constant(value, "the 'li' value") {
                            self.forms[k][i] = Form::Li(li_pieces(v));
                        }
                    }
                    StmtKind::La { .. } => self.forms[k][i] = Form::La(LaForm::Adr),
                    StmtKind::Space { size, fill } => {
                        let size_v = self.constant(size, "the '.space' size");
                        let fill_v = self.constant(fill, "the '.space' fill value");
                        if let Some(v) = size_v {
                            if (v as i64) < 0 {
                                self.error(size.span, "'.space' size cannot be negative");
                            } else if v > RAM_SIZE {
                                self.error(
                                    size.span,
                                    format!("'.space' size {v} is larger than RAM (256 MiB)"),
                                );
                            } else {
                                self.args[k][i] = v;
                            }
                        }
                        if let Some(v) = fill_v {
                            if fits(v, 1) {
                                self.forms[k][i] = Form::Fill(v as u8);
                            } else {
                                self.error(
                                    fill.span,
                                    format!(
                                        "'.space' fill value {} does not fit in a byte",
                                        signed(v)
                                    ),
                                );
                            }
                        }
                    }
                    StmtKind::Align { pow } => {
                        if let Some(v) = self.constant(pow, "the '.align' argument") {
                            if v <= 16 {
                                self.args[k][i] = v;
                            } else {
                                self.error(
                                    pow.span,
                                    format!("'.align' expects 0 to 16, found {}", signed(v)),
                                );
                            }
                        }
                    }
                    StmtKind::Org { addr } => {
                        if let Some(v) = self.constant(addr, "the '.org' address") {
                            if (RAM_BASE..RAM_END).contains(&v) {
                                self.args[k][i] = v;
                            } else {
                                self.error(
                                    addr.span,
                                    format!(
                                        "'.org' address {v:#x} is outside RAM \
                                         (0x80000000 - 0x8fffffff)"
                                    ),
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// The size of statement `i` of section `k` when it starts at `pos`.
    fn size(&self, k: usize, i: usize, pos: u64) -> u64 {
        let arg = self.args[k][i];
        match &self.p.sections[k][i].kind {
            StmtKind::Label(_) => 0,
            StmtKind::Insn { .. } => 4,
            StmtKind::Li { .. } => match &self.forms[k][i] {
                Form::Li(pieces) => 4 * pieces.len() as u64,
                _ => unreachable!(),
            },
            StmtKind::La { .. } => match self.forms[k][i] {
                Form::La(LaForm::Adr) => 4,
                Form::La(LaForm::Long(n)) => 4 * n as u64,
                _ => unreachable!(),
            },
            StmtKind::Data { width, values } => *width as u64 * values.len() as u64,
            StmtKind::Bytes(b) => b.len() as u64,
            StmtKind::Space { .. } => arg,
            StmtKind::Align { .. } => align_up(pos, 1 << arg) - pos,
            StmtKind::Org { .. } => arg.saturating_sub(pos),
        }
    }

    /// One pass: places every statement with the current sizes.
    fn place(&mut self) {
        self.overflow = None;
        let mut pos = RAM_BASE;
        for k in 0..4 {
            pos = align_up(pos, SECTION_ALIGN);
            self.bases[k] = pos;
            if k == 0 && self.stub {
                pos += 4;
            }
            for i in 0..self.p.sections[k].len() {
                let size = self.size(k, i, pos);
                if let StmtKind::Label(id) = self.p.sections[k][i].kind {
                    self.labels[id] = pos;
                }
                self.addrs[k][i] = pos;
                self.sizes[k][i] = size;
                pos = pos.saturating_add(size);
                if pos > RAM_END && self.overflow.is_none() {
                    self.overflow = Some(self.p.sections[k][i].span);
                }
            }
            self.ends[k] = pos;
        }
    }

    /// Step 2: passes until no size changes. Returns false on the
    /// (internal) error of too many passes.
    fn converge(&mut self) -> bool {
        for _ in 0..MAX_PASSES {
            self.place();
            let entry_moved = match self.p.entry {
                Some(entry) => self.labels[entry] != RAM_BASE,
                None => false,
            };
            if !self.stub && entry_moved {
                self.stub = true;
                continue;
            }
            if !self.grow_la() {
                return true;
            }
        }
        let start = Span {
            file: 0,
            line: 1,
            col: 1,
        };
        self.error(start, "internal error: layout does not converge");
        false
    }

    /// Lengthens every `la` whose target is out of `adr` reach or needs
    /// more slots than it has. Returns whether anything changed.
    fn grow_la(&mut self) -> bool {
        let mut changed = false;
        for k in 0..4 {
            for (i, stmt) in self.p.sections[k].iter().enumerate() {
                let StmtKind::La { target, .. } = &stmt.kind else {
                    continue;
                };
                let addr = self.addrs[k][i];
                let ctx = Ctx {
                    program: self.p,
                    labels: Some(&self.labels),
                    dot: Some(addr),
                };
                let Ok(t) = eval(ctx, target) else {
                    continue;
                };
                let Form::La(form) = self.forms[k][i] else {
                    unreachable!();
                };
                let have = match form {
                    LaForm::Adr if adr_reaches(addr, t) => continue,
                    LaForm::Adr => 0,
                    LaForm::Long(n) => n,
                };
                let need = wide(t).len().min(2) as u8;
                if need > have {
                    self.forms[k][i] = Form::La(LaForm::Long(need));
                    changed = true;
                }
            }
        }
        changed
    }

    /// Step 3: checks on the final addresses
    fn check(&mut self) {
        let p = self.p;
        if let Some(span) = self.overflow {
            let end = self.ends[3];
            self.error(
                span,
                format!(
                    "the program does not fit in RAM: it reaches {end:#x}, \
                     past the end of RAM at {RAM_END:#x}"
                ),
            );
        }
        if let (true, Some(entry)) = (self.stub, p.entry) {
            let at = self.labels[entry];
            if at - RAM_BASE > STUB_REACH {
                let sym = &p.symbols[entry];
                self.error(
                    sym.span,
                    format!(
                        "entry symbol '{0}' at {at:#x} is out of reach of the entry stub \
                         'b {0}' at 0x80000000 (128 MiB); put '{0}' at the start of .text",
                        sym.name
                    ),
                );
            }
        }
        for k in 0..4 {
            for (i, stmt) in p.sections[k].iter().enumerate() {
                let addr = self.addrs[k][i];
                match &stmt.kind {
                    StmtKind::Insn { .. } | StmtKind::Li { .. } | StmtKind::La { .. }
                        if !addr.is_multiple_of(4) =>
                    {
                        self.error(
                            stmt.span,
                            format!(
                                "instruction at {addr:#x} is not 4-byte aligned; \
                                 add '.align 2' before it"
                            ),
                        );
                    }
                    StmtKind::Data { width, .. } if !addr.is_multiple_of(*width as u64) => {
                        let name = match width {
                            2 => ".half",
                            4 => ".word",
                            _ => ".dword",
                        };
                        self.diags.push(Diagnostic::warning(
                            stmt.span,
                            format!("'{name}' at {addr:#x} is not {width}-byte aligned"),
                        ));
                    }
                    StmtKind::Org { .. } if self.args[k][i] < addr => {
                        let to = self.args[k][i];
                        self.error(
                            stmt.span,
                            format!(
                                "'.org' address {to:#x} is below the current address {addr:#x}"
                            ),
                        );
                    }
                    _ => {}
                }
                if let StmtKind::La { target, .. } = &stmt.kind {
                    self.check_la(target, addr);
                }
            }
        }
    }

    fn check_la(&mut self, target: &Expr, addr: u64) {
        let ctx = Ctx {
            program: self.p,
            labels: Some(&self.labels),
            dot: Some(addr),
        };
        match eval(ctx, target) {
            Ok(t) if t > u32::MAX as u64 => self.error(
                target.span,
                format!("'la' target {t:#x} is not a 32-bit address, use 'li' for constants"),
            ),
            Ok(_) => {}
            Err(err) => self.diags.push(err.to_diag("the 'la' target")),
        }
    }
}

/// Rounds `pos` up to a multiplier of `align`
fn align_up(pos: u64, align: u64) -> u64 {
    pos.checked_next_multiple_of(align).unwrap_or(u64::MAX)
}

/// Whether `v` fits in `bytes` bytes as signed or unsigned
pub fn fits(v: u64, bytes: u8) -> bool {
    if bytes >= 8 {
        return true;
    }
    let bits = 8 * bytes as u32;
    let s = v as i64;
    v < (1 << bits) || (s < 0 && s >= -(1i64 << (bits - 1)))
}

/// `v` for messages: negative numbers as such
pub fn signed(v: u64) -> String {
    if (v as i64) < 0 {
        (v as i64).to_string()
    } else {
        v.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Severity;
    use crate::ir::SymKind;
    use crate::test_util::resolve_src;

    /// Resolves (no errors allowed) and lays out `src`.
    fn run(src: &str, entry: Option<&str>) -> (Option<Layout>, Program, Vec<String>, Vec<String>) {
        let (p, diags) = resolve_src(src, entry);
        let errors: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "resolve errors: {errors:?}");
        let (l, diags) = layout(&p);
        let (errors, warnings): (Vec<_>, Vec<_>) = diags
            .into_iter()
            .partition(|d| d.severity == Severity::Error);
        let messages = |v: Vec<Diagnostic>| v.into_iter().map(|d| d.message).collect();
        (l, p, messages(errors), messages(warnings))
    }

    fn ok(src: &str) -> (Layout, Program) {
        let (l, p, errors, _) = run(src, None);
        assert!(errors.is_empty(), "{errors:?}");
        (l.unwrap(), p)
    }

    fn errors(src: &str) -> Vec<String> {
        let (l, _, errors, _) = run(src, None);
        assert!(l.is_none());
        errors
    }

    fn warnings(src: &str) -> Vec<String> {
        run(src, None).3
    }

    fn addr(l: &Layout, p: &Program, name: &str) -> u64 {
        let id = p.symbols.iter().position(|s| s.name == name).unwrap();
        assert!(matches!(
            p.symbols[id].kind,
            SymKind::Label(_) | SymKind::LocalLabel(_)
        ));
        l.labels[id]
    }

    fn sizes(l: &Layout, kind: SectionKind) -> Vec<u64> {
        l.section(kind).stmts.iter().map(|s| s.size).collect()
    }

    #[test]
    fn pieces() {
        use Piece::*;
        assert_eq!(li_pieces(5), [Addi(5)]);
        assert_eq!(li_pieces(-1i64 as u64), [Addi(-1)]);
        assert_eq!(li_pieces(0), [Addi(0)]);
        assert_eq!(
            li_pieces(0x8000),
            [Movz {
                imm: 0x8000,
                shift: 0
            }]
        );
        assert_eq!(li_pieces(0x1_0000), [Movz { imm: 1, shift: 16 }]);
        assert_eq!(
            li_pieces(0xDEAD_BEEF_CAFE_BABE),
            [
                Movz {
                    imm: 0xBABE,
                    shift: 0
                },
                Movk {
                    imm: 0xCAFE,
                    shift: 16
                },
                Movk {
                    imm: 0xBEEF,
                    shift: 32
                },
                Movk {
                    imm: 0xDEAD,
                    shift: 48
                },
            ]
        );
        assert_eq!(
            li_pieces(0x1_0000_0001),
            [Movz { imm: 1, shift: 0 }, Movk { imm: 1, shift: 32 }]
        );
        assert_eq!(li_pieces(-32769i64 as u64).len(), 4);
        assert_eq!(wide(0), [Movz { imm: 0, shift: 0 }]);
    }

    #[test]
    fn fits_width() {
        assert!(fits(255, 1));
        assert!(fits(-128i64 as u64, 1));
        assert!(!fits(256, 1));
        assert!(!fits(-129i64 as u64, 1));
        assert!(fits(0xFFFF_FFFF, 4));
        assert!(!fits(0x1_0000_0000, 4));
        assert!(fits(u64::MAX, 8));
    }

    #[test]
    fn sections_follow_each_other() {
        let (l, p) =
            ok("f: nop\n.rodata\nr: .byte 1\n.data\nd: .word 2\n.bss\nb: .space 3\n.text\ng: nop");
        assert_eq!(addr(&l, &p, "f"), 0x8000_0000);
        assert_eq!(addr(&l, &p, "g"), 0x8000_0004);
        assert_eq!(addr(&l, &p, "r"), 0x8000_0008);
        assert_eq!(addr(&l, &p, "d"), 0x8000_0010);
        assert_eq!(addr(&l, &p, "b"), 0x8000_0018);
        let ends: Vec<u64> = l.sections.iter().map(|s| s.end).collect();
        assert_eq!(ends, [0x8000_0008, 0x8000_0009, 0x8000_0014, 0x8000_001B]);
    }

    #[test]
    fn empty_sections() {
        let (l, _) = ok("");
        for s in &l.sections {
            assert_eq!((s.base, s.end), (RAM_BASE, RAM_BASE));
        }
    }

    #[test]
    fn statement_sizes() {
        let (l, _) = ok(concat!(
            "li x1, #5\nli x1, #0x12345678\nli x1, #-1\nli x1, #k\n",
            ".equ k, 0xDEADBEEFCAFEBABE\n",
            ".byte 1, 2, 3\n.half 1\n.word 1, 2\n.dword 1\n.ascii \"abc\"\n.asciz \"ab\"\n",
            ".space 5, 0xFF\n"
        ));
        assert_eq!(
            sizes(&l, SectionKind::Text),
            [4, 8, 4, 16, 3, 2, 8, 8, 3, 3, 5]
        );
        assert_eq!(
            l.section(SectionKind::Text).stmts[10].form,
            Form::Fill(0xFF)
        );
    }

    #[test]
    fn align_and_org() {
        let (l, p) = ok(concat!(
            ".byte 1\n.align 3\na: .byte 2\n.align 4\nb:\n",
            ".org 0x80000100\nc:\n.align 0\n",
            ".data\n.byte 1\n.align 4\nd:"
        ));
        assert_eq!(addr(&l, &p, "a"), 0x8000_0008);
        assert_eq!(addr(&l, &p, "b"), 0x8000_0010);
        assert_eq!(addr(&l, &p, "c"), 0x8000_0100);
        // .data starts at 0x80000100; .align works on the absolute address.
        assert_eq!(addr(&l, &p, "d"), 0x8000_0110);
        assert_eq!(sizes(&l, SectionKind::Text), [1, 7, 0, 1, 7, 0, 0xF0, 0, 0]);
    }

    #[test]
    fn la_forms() {
        // In reach: one adr.
        let (l, _) = ok("la x1, d\n.data\nd: .word 0");
        assert_eq!(
            l.section(SectionKind::Text).stmts[0].form,
            Form::La(LaForm::Adr)
        );
        // An MMIO constant: out of reach, low quarter zero, so one movz.
        let (l, _) = ok("la x1, 0x10000000");
        assert_eq!(
            l.section(SectionKind::Text).stmts[0].form,
            Form::La(LaForm::Long(1))
        );
        // Past 1 MiB: movz + movk, and the label behind it moves.
        let (l, p) = ok("la x1, d\ne:\n.data\n.space 0x100000\nd: .word 0");
        assert_eq!(
            l.section(SectionKind::Text).stmts[0].form,
            Form::La(LaForm::Long(2))
        );
        assert_eq!(addr(&l, &p, "e"), 0x8000_0008);
        assert_eq!(addr(&l, &p, "d"), 0x8010_0008);
        // A backward la at the edge of reach.
        let (l, _) = ok("d: .space 0x100000\nla x1, d");
        assert_eq!(
            l.section(SectionKind::Text).stmts[2].form,
            Form::La(LaForm::Adr)
        );
        // Out of reach, and d = 0x80000000 needs only a movz.
        let (l, _) = ok("d: .space 0x100004\nla x1, d");
        assert_eq!(
            l.section(SectionKind::Text).stmts[2].form,
            Form::La(LaForm::Long(1))
        );
    }

    #[test]
    fn la_never_shrinks() {
        // Pass 1: t = 0x8010fffc, out of reach, needs 2 slots. Pass 2:
        // the la is 8 bytes, t = 0x80110000 needs only a movz, but the la
        // keeps 2 slots; shrinking would move t back and loop forever.
        let (l, p) = ok("la x1, t\n.space 0x10fff8\nt: nop");
        assert_eq!(
            l.section(SectionKind::Text).stmts[0].form,
            Form::La(LaForm::Long(2))
        );
        assert_eq!(addr(&l, &p, "t"), 0x8011_0000);
    }

    #[test]
    fn entry_stub() {
        let (l, p, errors, _) = run("_start: nop\nf: nop", Some("_start"));
        assert!(errors.is_empty());
        let l = l.unwrap();
        assert!(!l.stub);
        assert_eq!(addr(&l, &p, "f"), 0x8000_0004);

        let (l, p, errors, _) = run("f: ret\n_start: bl f", Some("_start"));
        assert!(errors.is_empty());
        let l = l.unwrap();
        assert!(l.stub);
        assert_eq!(l.section(SectionKind::Text).base, RAM_BASE);
        assert_eq!(addr(&l, &p, "f"), 0x8000_0004);
        assert_eq!(addr(&l, &p, "_start"), 0x8000_0008);

        // .org at the start pushes the entry away from 0x80000000.
        let (l, _, errors, _) = run(".org 0x80001000\n_start: nop", Some("_start"));
        assert!(errors.is_empty());
        assert!(l.unwrap().stub);

        let (_, _, errors, _) = run(".space 0x8000000\n_start: nop", Some("_start"));
        assert_eq!(
            errors,
            [
                "entry symbol '_start' at 0x88000004 is out of reach of the entry stub \
              'b _start' at 0x80000000 (128 MiB); put '_start' at the start of .text"
            ]
        );
        let (_, _, errors, _) = run(".space 0x7fffff8\n_start: nop", Some("_start"));
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn constant_arguments() {
        assert_eq!(
            errors("f: li x1, #f + 1"),
            ["the 'li' value must be a constant expression, but it uses label 'f'"]
        );
        assert_eq!(
            errors(".equ n, f - 4\nf: .space n"),
            ["the '.space' size must be a constant expression, but it uses label 'f'"]
        );
        assert_eq!(
            errors(".align . & 3"),
            ["the '.align' argument must be a constant expression, but it uses '.'"]
        );
        assert_eq!(errors(".org 1 / 0"), ["division by zero"]);
    }

    #[test]
    fn argument_ranges() {
        assert_eq!(errors(".space -1"), ["'.space' size cannot be negative"]);
        assert_eq!(
            errors(".space 0x10000001"),
            ["'.space' size 268435457 is larger than RAM (256 MiB)"]
        );
        assert_eq!(
            errors(".space 1, 256"),
            ["'.space' fill value 256 does not fit in a byte"]
        );
        assert_eq!(
            errors(".space 1, -129"),
            ["'.space' fill value -129 does not fit in a byte"]
        );
        ok(".space 1, -128\n.space 1, 255\n.space 0");
        assert_eq!(errors(".align 17"), ["'.align' expects 0 to 16, found 17"]);
        assert_eq!(errors(".align -1"), ["'.align' expects 0 to 16, found -1"]);
        ok(".align 16");
        assert_eq!(
            errors(".org 0x90000000"),
            ["'.org' address 0x90000000 is outside RAM (0x80000000 - 0x8fffffff)"]
        );
        assert_eq!(
            errors(".org 0"),
            ["'.org' address 0x0 is outside RAM (0x80000000 - 0x8fffffff)"]
        );
    }

    #[test]
    fn equ_errors_stop_layout() {
        assert_eq!(errors(".equ a, a"), ["'.equ' cycle: a -> a"]);
        assert_eq!(
            errors(".equ a, ."),
            ["'.' cannot be used in an '.equ' value"]
        );
    }

    #[test]
    fn final_checks() {
        assert_eq!(
            errors(".byte 1\nnop"),
            ["instruction at 0x80000001 is not 4-byte aligned; add '.align 2' before it"]
        );
        assert_eq!(
            errors(".half 1\nli x1, #1\nla x1, 0"),
            [
                "instruction at 0x80000002 is not 4-byte aligned; add '.align 2' before it",
                "instruction at 0x80000006 is not 4-byte aligned; add '.align 2' before it"
            ]
        );
        ok(".byte 1\n.align 2\nnop");
        assert_eq!(
            errors(".space 0x20\n.org 0x80000010"),
            ["'.org' address 0x80000010 is below the current address 0x80000020"]
        );
        assert_eq!(
            errors("la x1, 0x100000000"),
            ["'la' target 0x100000000 is not a 32-bit address, use 'li' for constants"]
        );
        assert_eq!(errors("la x1, 4 / (2 - 2)"), ["division by zero"]);
    }

    #[test]
    fn ram_limit() {
        ok(".bss\n.space 0x10000000");
        assert_eq!(
            errors("nop\n.bss\n.space 0x10000000"),
            ["the program does not fit in RAM: it reaches 0x90000008, \
              past the end of RAM at 0x90000000"]
        );
        // Huge sizes saturate instead of wrapping around.
        let e = errors(".space 0x10000000\n.space 0x10000000\n.space 0x10000000");
        assert_eq!(e.len(), 1);
    }

    #[test]
    fn misaligned_data_warning() {
        assert_eq!(
            warnings(".byte 1\n.half 2\n.word 4\n.dword 5"),
            [
                "'.half' at 0x80000001 is not 2-byte aligned",
                "'.word' at 0x80000003 is not 4-byte aligned",
                "'.dword' at 0x80000007 is not 8-byte aligned"
            ]
        );
        assert!(
            warnings(".byte 1\n.align 3\n.half 1\n.align 2\n.word 1\n.align 3\n.dword 1")
                .is_empty()
        );
    }

    #[test]
    fn local_labels_and_dot() {
        let (l, p) = ok("1: nop\n1: nop\nb 1b");
        assert_eq!(addr(&l, &p, "1#0"), 0x8000_0000);
        assert_eq!(addr(&l, &p, "1#1"), 0x8000_0004);
        // `.` in `la` is the address of the la itself.
        let (l, _) = ok("nop\nla x1, . + 0x100000");
        assert_eq!(
            l.section(SectionKind::Text).stmts[1].form,
            Form::La(LaForm::Long(2))
        );
        let (l, _) = ok("nop\nla x1, . + 0xFFFFF");
        assert_eq!(
            l.section(SectionKind::Text).stmts[1].form,
            Form::La(LaForm::Adr)
        );
    }
}
