//! Resolve stage: syntax tree to resolved program (spec: Assembly syntax,
//! Register names, Directives; L14–L16).
//!
//! Walks the items in source order, once. It sorts statements into
//! sections, builds the symbol table, binds `1b` / `1f` to a definition,
//! keeps `.req` names in scope and turns names into registers or symbol
//! references. Problems are reported and the walk goes on, so one run
//! shows as many errors as possible.

use std::collections::HashMap;

use ba64_isa::insn::Insn;
use ba64_isa::reg::{Reg, SysReg};

use crate::ast::{self, DirArg, Item, ItemKind};
use crate::diag::{Diagnostic, Span};
use crate::ir::{Expr, ExprKind, Program, Stmt, StmtKind, SymId, SymKind, Symbol};
use crate::section::SectionKind;

/// Pseudo-instruction mnemonics (spec: Pseudo-instructions). `sub`, `bl`
/// and `blr` are real instructions with an extra pseudo form.
pub const PSEUDOS: [&str; 16] = [
    "nop", "mov", "mvn", "neg", "li", "la", "seqz", "snez", "beqz", "bnez", "bgt", "ble", "bgtu",
    "bleu", "br", "ret",
];

/// Directive names (spec: Directives).
pub const DIRECTIVES: [&str; 18] = [
    ".text", ".data", ".rodata", ".bss", ".org", ".align", ".byte", ".half", ".word", ".dword",
    ".ascii", ".asciz", ".space", ".equ", ".req", ".unreq", ".globl", ".include",
];

/// Resolves the loader's item list.
pub fn resolve(items: &[Item]) -> (Program, Vec<Diagnostic>) {
    let mut r = Resolver::new(items);
    for (index, item) in items.iter().enumerate() {
        r.index = index;
        r.item(item);
    }
    r.finish();
    (r.program, r.diags)
}

/// "register sp (x28)" if `name` is a register name, for conflict errors.
fn register_conflict(name: &str) -> Option<String> {
    let reg = Reg::parse(name)?;
    if name.eq_ignore_ascii_case(reg.name()) {
        Some(format!("register {}", reg.name()))
    } else {
        Some(format!(
            "register {} ({})",
            name.to_ascii_lowercase(),
            reg.name()
        ))
    }
}

/// Short description of an expression for "expected X, found Y".
fn describe(e: &ast::Expr) -> String {
    match &e.kind {
        ast::ExprKind::Name(n) => format!("'{n}'"),
        ast::ExprKind::Int(_) => "a number".to_string(),
        _ => "an expression".to_string(),
    }
}

/// A live `.req` name.
struct Req {
    reg: Reg,
    /// The file it was defined in; it goes out of scope at that file's end.
    file: u32,
}

struct Resolver {
    program: Program,
    diags: Vec<Diagnostic>,
    section: SectionKind,
    /// Index of the item being resolved; local label references are
    /// bound relative to it.
    index: usize,
    /// Named symbols (labels and `.equ`), case-sensitive.
    names: HashMap<String, SymId>,
    /// Local label number → its definitions, as (item index, symbol).
    locals: HashMap<u64, Vec<(usize, SymId)>>,
    /// Item index of a local label definition → its symbol.
    local_at: HashMap<usize, SymId>,
    /// Live `.req` names, lowercased.
    reqs: HashMap<String, Req>,
}

impl Resolver {
    /// Pre-scans the local label definitions, so `1f` can be bound to a
    /// definition that comes later.
    fn new(items: &[Item]) -> Self {
        let mut r = Resolver {
            program: Program::default(),
            diags: Vec::new(),
            section: SectionKind::Text,
            index: 0,
            names: HashMap::new(),
            locals: HashMap::new(),
            local_at: HashMap::new(),
            reqs: HashMap::new(),
        };
        for (index, item) in items.iter().enumerate() {
            if let ItemKind::LocalLabel(n) = item.kind {
                let defs = r.locals.entry(n).or_default();
                let name = format!("{n}#{}", defs.len());
                let id = r.program.symbols.len();
                r.program.symbols.push(Symbol {
                    name,
                    kind: SymKind::Undefined,
                    span: item.span,
                    refs: 0,
                });
                defs.push((index, id));
                r.local_at.insert(index, id);
            }
        }
        r
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, message));
    }

    fn push(&mut self, kind: StmtKind, span: Span) {
        self.program.sections[self.section as usize].push(Stmt { kind, span });
    }

    fn item(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Label(name) => self.label(name, item.span),
            ItemKind::LocalLabel(_) => {
                let id = self.local_at[&self.index];
                self.program.symbols[id].kind = SymKind::LocalLabel(self.section);
                self.push(StmtKind::Label(id), item.span);
            }
            ItemKind::Directive { name, args } => self.directive(name, args, item.span),
            // Instructions are resolved in the next step.
            ItemKind::Insn { .. } => {}
            ItemKind::EndOfFile { file } => self.reqs.retain(|_, req| req.file != *file),
        }
    }

    fn directive(&mut self, name: &str, args: &[DirArg], span: Span) {
        match name {
            ".text" | ".rodata" | ".data" | ".bss" => {
                if !args.is_empty() {
                    self.error(span, format!("'{name}' takes no arguments"));
                }
                self.section = match name {
                    ".text" => SectionKind::Text,
                    ".rodata" => SectionKind::Rodata,
                    ".data" => SectionKind::Data,
                    _ => SectionKind::Bss,
                };
            }
            ".equ" => self.equ(args, span),
            ".req" => self.req(args, span),
            ".unreq" => self.unreq(args, span),
            // Other directives are resolved in a later step.
            _ => {}
        }
    }

    /// Defines a named symbol. Returns `None` (after reporting) if the
    /// name is already defined.
    fn define(&mut self, name: &str, kind: SymKind, span: Span) -> Option<SymId> {
        if let Some(&id) = self.names.get(name) {
            let sym = &mut self.program.symbols[id];
            if sym.kind != SymKind::Undefined {
                self.error(span, format!("'{name}' is already defined"));
                return None;
            }
            sym.kind = kind;
            sym.span = span;
            return Some(id);
        }
        let id = self.program.symbols.len();
        self.program.symbols.push(Symbol {
            name: name.to_string(),
            kind,
            span,
            refs: 0,
        });
        self.names.insert(name.to_string(), id);
        Some(id)
    }

    fn label(&mut self, name: &str, span: Span) {
        if let Some(reg) = register_conflict(name) {
            self.error(span, format!("label '{name}' conflicts with {reg}"));
            return;
        }
        if let Some(id) = self.define(name, SymKind::Label(self.section), span) {
            self.push(StmtKind::Label(id), span);
        }
    }

    /// `.equ name, expr`
    fn equ(&mut self, args: &[DirArg], span: Span) {
        let [DirArg::Expr(name), DirArg::Expr(value)] = args else {
            self.error(span, "'.equ' expects a name and a value");
            return;
        };
        let ast::ExprKind::Name(name_text) = &name.kind else {
            self.error(
                name.span,
                format!("expected a name, found {}", describe(name)),
            );
            return;
        };
        if let Some(reg) = register_conflict(name_text) {
            self.error(
                name.span,
                format!("'.equ' name '{name_text}' conflicts with {reg}"),
            );
            return;
        }
        let Some(value) = self.expr(value) else {
            return;
        };
        self.define(name_text, SymKind::Equ(value), name.span);
    }

    /// `.req name, register`
    fn req(&mut self, args: &[DirArg], span: Span) {
        let [DirArg::Expr(name), DirArg::Expr(target)] = args else {
            self.error(span, "'.req' expects a name and a register");
            return;
        };
        let ast::ExprKind::Name(text) = &name.kind else {
            self.error(
                name.span,
                format!("expected a name, found {}", describe(name)),
            );
            return;
        };
        let lower = text.to_ascii_lowercase();
        let conflict = if Insn::parse(&lower).is_some() || PSEUDOS.contains(&lower.as_str()) {
            Some(format!("instruction '{lower}'"))
        } else if DIRECTIVES.contains(&lower.as_str()) {
            Some(format!("directive '{lower}'"))
        } else if let Some(reg) = register_conflict(text) {
            Some(reg)
        } else if SysReg::parse(&lower).is_some() {
            Some(format!("system register '{lower}'"))
        } else {
            None
        };
        if let Some(what) = conflict {
            self.error(
                name.span,
                format!("'.req' name '{text}' conflicts with {what}"),
            );
            return;
        }
        if self.reqs.contains_key(&lower) {
            self.error(
                name.span,
                format!("'{text}' is already a .req name; use .unreq first"),
            );
            return;
        }
        let Some(reg) = self.reg(target) else {
            return;
        };
        self.reqs.insert(
            lower,
            Req {
                reg,
                file: span.file,
            },
        );
    }

    /// `.unreq name`
    fn unreq(&mut self, args: &[DirArg], span: Span) {
        let [DirArg::Expr(name)] = args else {
            self.error(span, "'.unreq' expects a name");
            return;
        };
        let ast::ExprKind::Name(text) = &name.kind else {
            self.error(
                name.span,
                format!("expected a name, found {}", describe(name)),
            );
            return;
        };
        if self.reqs.remove(&text.to_ascii_lowercase()).is_none() {
            self.error(name.span, format!("'{text}' is not a .req name"));
        }
    }

    /// Resolves a register operand: a number name, ABI name or live
    /// `.req` name, case-insensitively.
    pub(crate) fn reg(&mut self, e: &ast::Expr) -> Option<Reg> {
        if let ast::ExprKind::Name(name) = &e.kind {
            if let Some(reg) = Reg::parse(name) {
                return Some(reg);
            }
            if let Some(req) = self.reqs.get(&name.to_ascii_lowercase()) {
                return Some(req.reg);
            }
        }
        self.error(e.span, format!("expected register, found {}", describe(e)));
        None
    }

    /// Lowers a syntax-tree expression: checks literals fit in 64 bits,
    /// turns names into symbol references and binds local references.
    pub(crate) fn expr(&mut self, e: &ast::Expr) -> Option<Expr> {
        let kind = match &e.kind {
            ast::ExprKind::Int(v) => match u64::try_from(*v) {
                Ok(v) => ExprKind::Int(v),
                Err(_) => {
                    self.error(e.span, "value does not fit in 64 bits");
                    return None;
                }
            },
            ast::ExprKind::Name(name) => ExprKind::Sym(self.symbol_ref(name, e.span)?),
            ast::ExprKind::LocalRef { label, forward } => {
                ExprKind::Sym(self.local_ref(*label, *forward, e.span)?)
            }
            ast::ExprKind::Dot => ExprKind::Dot,
            ast::ExprKind::Neg(inner) => ExprKind::Neg(Box::new(self.expr(inner)?)),
            ast::ExprKind::Binary { op, lhs, rhs } => {
                let lhs = self.expr(lhs);
                let rhs = self.expr(rhs);
                ExprKind::Binary {
                    op: *op,
                    lhs: Box::new(lhs?),
                    rhs: Box::new(rhs?),
                }
            }
        };
        Some(Expr { kind, span: e.span })
    }

    /// A named symbol used in an expression; creates an undefined entry
    /// for a forward reference.
    fn symbol_ref(&mut self, name: &str, span: Span) -> Option<SymId> {
        if Reg::parse(name).is_some() {
            self.error(span, format!("'{name}' is a register, not a symbol"));
            return None;
        }
        if self.reqs.contains_key(&name.to_ascii_lowercase()) {
            self.error(span, format!("'{name}' is a .req name, not a symbol"));
            return None;
        }
        let id = match self.names.get(name) {
            Some(&id) => id,
            None => {
                let id = self.program.symbols.len();
                self.program.symbols.push(Symbol {
                    name: name.to_string(),
                    kind: SymKind::Undefined,
                    span,
                    refs: 0,
                });
                self.names.insert(name.to_string(), id);
                id
            }
        };
        self.program.symbols[id].refs += 1;
        Some(id)
    }

    /// `Nb`: the nearest definition of N at or before this item;
    /// `Nf`: the nearest one after it.
    fn local_ref(&mut self, label: u64, forward: bool, span: Span) -> Option<SymId> {
        let defs = self.locals.get(&label).map(Vec::as_slice).unwrap_or(&[]);
        let found = if forward {
            defs.iter().find(|(at, _)| *at > self.index)
        } else {
            defs.iter().rev().find(|(at, _)| *at < self.index)
        };
        match found {
            Some(&(_, id)) => {
                self.program.symbols[id].refs += 1;
                Some(id)
            }
            None => {
                let place = if forward { "after" } else { "before" };
                self.error(span, format!("no local label '{label}' {place} this point"));
                None
            }
        }
    }

    /// Checks that need the whole program.
    fn finish(&mut self) {
        let undefined: Vec<(Span, String)> = self
            .program
            .symbols
            .iter()
            .filter(|s| s.kind == SymKind::Undefined)
            .map(|s| (s.span, format!("undefined symbol '{}'", s.name)))
            .collect();
        for (span, message) in undefined {
            self.error(span, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::load;
    use std::collections::HashMap as Map;
    use std::io;
    use std::path::{Path, PathBuf};

    /// Loads and resolves in-memory files; panics on load errors.
    fn run_files(files: &[(&str, &str)], main: &str) -> (Program, Vec<String>) {
        let fs: Map<PathBuf, String> = files
            .iter()
            .map(|(p, t)| (PathBuf::from(p), t.to_string()))
            .collect();
        let mut read = |p: &Path| {
            fs.get(p)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        let loaded = load(Path::new(main), &mut read).unwrap();
        assert!(loaded.diags.is_empty(), "load errors: {:?}", loaded.diags);
        let (program, diags) = resolve(&loaded.items);
        (program, diags.into_iter().map(|d| d.message).collect())
    }

    fn run(src: &str) -> (Program, Vec<String>) {
        run_files(&[("main.s", src)], "main.s")
    }

    fn ok(src: &str) -> Program {
        let (program, errors) = run(src);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        program
    }

    fn errors(src: &str) -> Vec<String> {
        run(src).1
    }

    /// Label names in a section, in order.
    fn labels(p: &Program, kind: SectionKind) -> Vec<String> {
        p.section(kind)
            .iter()
            .map(|s| match s.kind {
                StmtKind::Label(id) => p.symbols[id].name.clone(),
            })
            .collect()
    }

    fn sym<'a>(p: &'a Program, name: &str) -> &'a Symbol {
        p.symbols.iter().find(|s| s.name == name).unwrap()
    }

    /// An `.equ` value in prefix form, with symbol names.
    fn equ(p: &Program, name: &str) -> String {
        let SymKind::Equ(e) = &sym(p, name).kind else {
            panic!("{name} is not an .equ")
        };
        render(p, e)
    }

    fn render(p: &Program, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(v) => v.to_string(),
            ExprKind::Sym(id) => p.symbols[*id].name.clone(),
            ExprKind::Dot => ".".to_string(),
            ExprKind::Neg(inner) => format!("(neg {})", render(p, inner)),
            ExprKind::Binary { op, lhs, rhs } => {
                format!("({op:?} {} {})", render(p, lhs), render(p, rhs))
            }
        }
    }

    #[test]
    fn sections_and_default_text() {
        let p = ok("a:\n.data\nb:\n.rodata\nc:\n.bss\nd:\n.text\ne:");
        assert_eq!(labels(&p, SectionKind::Text), ["a", "e"]);
        assert_eq!(labels(&p, SectionKind::Data), ["b"]);
        assert_eq!(labels(&p, SectionKind::Rodata), ["c"]);
        assert_eq!(labels(&p, SectionKind::Bss), ["d"]);
        assert_eq!(sym(&p, "b").kind, SymKind::Label(SectionKind::Data));
    }

    #[test]
    fn section_directives_take_no_arguments() {
        assert_eq!(errors(".data 1"), ["'.data' takes no arguments"]);
    }

    #[test]
    fn duplicate_names() {
        assert_eq!(errors("a:\na:"), ["'a' is already defined"]);
        assert_eq!(errors("a:\n.equ a, 1"), ["'a' is already defined"]);
        assert_eq!(errors(".equ a, 1\n.equ a, 2"), ["'a' is already defined"]);
    }

    #[test]
    fn labels_are_case_sensitive() {
        let p = ok("Loop:\nloop:");
        assert_eq!(labels(&p, SectionKind::Text), ["Loop", "loop"]);
    }

    #[test]
    fn names_may_not_be_registers() {
        assert_eq!(errors("x5:"), ["label 'x5' conflicts with register x5"]);
        assert_eq!(
            errors("sp:"),
            ["label 'sp' conflicts with register sp (x28)"]
        );
        assert_eq!(
            errors("Zero:"),
            ["label 'Zero' conflicts with register zero (xzr)"]
        );
        assert_eq!(
            errors(".equ lr, 1"),
            ["'.equ' name 'lr' conflicts with register lr (x30)"]
        );
        // Not register names: x31, leading zeros, system registers.
        ok("x31:\nx05:\nstatus:");
    }

    #[test]
    fn equ_with_forward_reference() {
        let p = ok(".equ a, b + 1\nb:");
        assert_eq!(equ(&p, "a"), "(Add b 1)");
        assert_eq!(sym(&p, "b").refs, 1);
        assert_eq!(sym(&p, "b").kind, SymKind::Label(SectionKind::Text));
    }

    #[test]
    fn equ_arguments() {
        assert_eq!(errors(".equ a"), ["'.equ' expects a name and a value"]);
        assert_eq!(errors(".equ 1, 2"), ["expected a name, found a number"]);
    }

    #[test]
    fn undefined_symbols() {
        assert_eq!(errors(".equ a, nowhere"), ["undefined symbol 'nowhere'"]);
        let (_, diags) = run(".equ a, 1\n.equ b, missing * 2");
        assert_eq!(diags, ["undefined symbol 'missing'"]);
    }

    #[test]
    fn literals_must_fit_in_64_bits() {
        ok(".equ a, 0xFFFF_FFFF_FFFF_FFFF");
        assert_eq!(
            errors(".equ a, 0x1_0000_0000_0000_0000"),
            ["value does not fit in 64 bits"]
        );
    }

    #[test]
    fn registers_are_not_symbols() {
        assert_eq!(errors(".equ a, x1"), ["'x1' is a register, not a symbol"]);
        assert_eq!(
            errors(".req cnt, x9\n.equ a, cnt + 1"),
            ["'cnt' is a .req name, not a symbol"]
        );
    }

    #[test]
    fn local_labels_bind_by_position() {
        let p = ok("1:\n.equ a, 1b\n.equ b, 1f\n1:\n.equ c, 1b");
        assert_eq!(equ(&p, "a"), "1#0");
        assert_eq!(equ(&p, "b"), "1#1");
        assert_eq!(equ(&p, "c"), "1#1");
        assert_eq!(labels(&p, SectionKind::Text), ["1#0", "1#1"]);
    }

    #[test]
    fn local_label_on_the_same_line_is_backward() {
        // `1: .equ a, 1b` — the label comes before the directive.
        let p = ok("1: .equ a, 1b");
        assert_eq!(equ(&p, "a"), "1#0");
    }

    #[test]
    fn local_labels_record_their_section() {
        let p = ok(".data\n1:\n.equ a, 1b");
        assert_eq!(sym(&p, "1#0").kind, SymKind::LocalLabel(SectionKind::Data));
        assert_eq!(labels(&p, SectionKind::Data), ["1#0"]);
    }

    #[test]
    fn missing_local_labels() {
        assert_eq!(
            errors(".equ a, 1b\n1:"),
            ["no local label '1' before this point"]
        );
        assert_eq!(
            errors("1:\n.equ a, 1f"),
            ["no local label '1' after this point"]
        );
        assert_eq!(
            errors(".equ a, 7f"),
            ["no local label '7' after this point"]
        );
    }

    #[test]
    fn req_definitions() {
        ok(".req cnt, x9\n.req ptr, t0\n.req alias, cnt");
        assert_eq!(errors(".req a, foo"), ["expected register, found 'foo'"]);
        assert_eq!(errors(".req a, 5"), ["expected register, found a number"]);
        assert_eq!(errors(".req a"), ["'.req' expects a name and a register"]);
    }

    #[test]
    fn req_name_conflicts() {
        let cases = [
            (
                ".req add, x5",
                "'.req' name 'add' conflicts with instruction 'add'",
            ),
            (
                ".req MOV, x5",
                "'.req' name 'MOV' conflicts with instruction 'mov'",
            ),
            (
                ".req .text, x5",
                "'.req' name '.text' conflicts with directive '.text'",
            ),
            (
                ".req sp, x5",
                "'.req' name 'sp' conflicts with register sp (x28)",
            ),
            (
                ".req status, x5",
                "'.req' name 'status' conflicts with system register 'status'",
            ),
            (
                ".req a, x5\n.req A, x6",
                "'A' is already a .req name; use .unreq first",
            ),
        ];
        for (src, msg) in cases {
            assert_eq!(errors(src), [msg], "{src}");
        }
    }

    #[test]
    fn unreq() {
        ok(".req a, x5\n.unreq a\n.req a, x6");
        ok(".req Cnt, x1\n.unreq cnt");
        assert_eq!(errors(".unreq b"), ["'b' is not a .req name"]);
        assert_eq!(errors(".unreq"), ["'.unreq' expects a name"]);
    }

    #[test]
    fn req_scope_is_the_physical_file() {
        // A name from main.s is visible inside lib.s; a name defined in
        // lib.s is dropped at its end, so main.s may define it again.
        let (_, errors) = run_files(
            &[
                ("main.s", ".req a, x1\n.include \"lib.s\"\n.req c, x4"),
                ("lib.s", ".req c, a"),
            ],
            "main.s",
        );
        assert!(errors.is_empty(), "{errors:?}");

        // main.s's own name is still live after the include.
        let (_, errors) = run_files(
            &[
                ("main.s", ".req a, x1\n.include \"lib.s\"\n.req a, x2"),
                ("lib.s", ""),
            ],
            "main.s",
        );
        assert_eq!(errors, ["'a' is already a .req name; use .unreq first"]);
    }

    #[test]
    fn error_positions() {
        let (tokens, _) = crate::lexer::lex("\n.equ a, 1 + zz", 0);
        let (items, _) = crate::parser::parse(tokens);
        let (_, diags) = resolve(&items);
        assert_eq!((diags[0].span.line, diags[0].span.col), (2, 13));
    }
}
