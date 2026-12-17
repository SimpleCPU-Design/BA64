//! Resolve stage: syntax tree to resolved program (spec: Assembly syntax,
//! Register names, Directives; L14–L16).
//!
//! Walks the items in source order, once. It sorts statements into
//! sections, builds the symbol table, binds `1b` / `1f` to a definition,
//! keeps `.req` names in scope and turns names into registers or symbol
//! references. Problems are reported and the walk goes on, so one run
//! shows as many errors as possible.

use std::collections::HashMap;

use ba64_isa::insn::{Format, Insn, OP_ALU};
use ba64_isa::reg::{Reg, SysReg};

use crate::ast::{self, DirArg, Item, ItemKind, Operand, OperandKind};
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

/// x0, used for register fields an instruction does not use; they are
/// encoded as zero (spec: Reserved fields).
const X0: Reg = match Reg::new(0) {
    Some(r) => r,
    None => unreachable!(),
};

/// The immediate-operand counterpart of a register instruction, for the
/// "use 'addi'" hint.
fn immediate_form(insn: Insn) -> Option<&'static str> {
    Some(match insn {
        Insn::Add => "addi",
        Insn::And => "andi",
        Insn::Orr => "orri",
        Insn::Eor => "eori",
        Insn::Slt => "slti",
        Insn::Sltu => "sltiu",
        Insn::Lsl => "lsli",
        Insn::Lsr => "lsri",
        Insn::Asr => "asri",
        Insn::Ror => "rori",
        _ => return None,
    })
}

fn is_load(insn: Insn) -> bool {
    insn.format() == Format::I && (0x10..=0x16).contains(&insn.opcode())
}

/// "an immediate", "'x2'" … for "expected X, found Y".
fn describe_operand(op: &Operand) -> String {
    match &op.kind {
        OperandKind::Imm(_) => "an immediate".to_string(),
        OperandKind::Mem { .. } => "a memory operand".to_string(),
        OperandKind::Shift(_) => "a shift".to_string(),
        OperandKind::Expr(e) => describe(e),
    }
}

/// Resolves the loader's item list. `entry` is the entry symbol, which
/// must be a label in `.text`, `None` skips that check.
pub fn resolve(items: &[Item], entry: Option<&str>) -> (Program, Vec<Diagnostic>) {
    let mut r = Resolver::new(items);
    for (index, item) in items.iter().enumerate() {
        r.index = index;
        r.item(item);
    }
    r.finish(entry);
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
    /// Names given to `.globl`.
    globals: Vec<(String, Span)>,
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
            globals: Vec::new(),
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
            ItemKind::Insn { mnemonic, operands } => self.insn(mnemonic, operands, item.span),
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
            ".globl" => self.globl(args, span),
            ".byte" | ".half" | ".word" | ".dword" | ".ascii" | ".asciz" | ".space" | ".align"
            | ".org" => {
                self.layout_directive(name, args, span);
            }
            ".include" => self.error(span, "'.include' must be handled by the loader."),
            _ => self.error(span, format!("unknown directive '{name}'")),
        }
    }

    /// `.globl name, ...`: no effect without a linker, the names must be
    /// defined and are exempt from the unused-label warning.
    fn globl(&mut self, args: &[DirArg], span: Span) {
        if args.is_empty() {
            self.error(span, "'.globl' expects a name");
        }
        for arg in args {
            match arg {
                DirArg::Expr(ast::Expr {
                    kind: ast::ExprKind::Name(name),
                    span,
                }) => self.globals.push((name.clone(), *span)),
                DirArg::Expr(e) => {
                    self.error(e.span, format!("expected a name, found {}", describe(e)));
                }
                DirArg::Str { span, .. } => self.error(*span, "expected a name, found a string"),
            }
        }
    }

    /// Expression arguments of a directive.
    fn expr_args(&mut self, name: &str, args: &[DirArg]) -> Option<Vec<Expr>> {
        let mut out = Vec::new();
        let mut ok = true;
        for arg in args {
            match arg {
                DirArg::Expr(e) => match self.expr(e) {
                    Some(e) => out.push(e),
                    None => ok = false,
                },
                DirArg::Str { span, .. } => {
                    self.error(*span, format!("'{name}' does not accept strings"));
                    ok = false;
                }
            }
        }
        ok.then_some(out)
    }

    /// Directives that place bytes or move the location (spec: Directive rules).
    fn layout_directive(&mut self, name: &str, args: &[DirArg], span: Span) -> Option<()> {
        let in_bss = self.section == SectionKind::Bss;
        if in_bss && !matches!(name, ".space" | ".align") {
            self.error(span, format!("'{name}' is not allowed in .bss"));
            return None;
        }
        let kind = match name {
            ".byte" | ".half" | ".word" | ".dword" => {
                if args.is_empty() {
                    self.error(span, format!("'{name}' expects at least one value"));
                    return None;
                }
                let width = match name {
                    ".byte" => 1,
                    ".half" => 2,
                    ".word" => 4,
                    _ => 8,
                };
                let values = self.expr_args(name, args)?;
                StmtKind::Data { width, values }
            }
            ".ascii" | ".asciz" => {
                if args.is_empty() {
                    self.error(span, format!("'{name}' expects at least one string"));
                    return None;
                }
                let mut bytes = Vec::new();
                for arg in args {
                    match arg {
                        DirArg::Str { bytes: b, .. } => {
                            bytes.extend_from_slice(b);
                            if name == ".asciz" {
                                bytes.push(0);
                            }
                        }
                        DirArg::Expr(e) => {
                            self.error(span, format!("'{name}' expects strings"));
                            return None;
                        }
                    }
                }
                StmtKind::Bytes(bytes)
            }
            ".space" => {
                if !(1..=2).contains(&args.len()) {
                    self.error(span, "'.space' expects a size and an optional fill value");
                    return None;
                }
                let mut values = self.expr_args(name, args)?.into_iter();
                let size = values.next().unwrap();
                let fill = match values.next() {
                    Some(fill) => {
                        if in_bss && fill.kind != ExprKind::Int(0) {
                            self.error(fill.span, ".bss can only be filled with zeros");
                            return None;
                        }
                        fill
                    }
                    None => Self::int(0, span),
                };
                StmtKind::Space { size, fill }
            }
            _ => {
                // .align, .org
                if args.len() != 1 {
                    self.error(span, format!("'{name}' expects one argument"));
                    return None;
                }
                let value = self.expr_args(name, args)?.pop().unwrap();
                if name == ".align" {
                    StmtKind::Align { pow: value }
                } else {
                    StmtKind::Org { addr: value }
                }
            }
        };
        self.push(kind, span);
        Some(())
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

    // ---- Instructions ----------------------------------------------

    fn emit(
        &mut self,
        insn: Insn,
        (rd, rn, rm): (Reg, Reg, Reg),
        value: Option<Expr>,
        shift: u32,
        span: Span,
    ) {
        let kind = StmtKind::Insn {
            insn,
            rd,
            rn,
            rm,
            value,
            shift,
        };
        self.push(kind, span);
    }

    /// A literal used in a pseudo-instruction expansion, e.g. the `#0`
    /// of `mov` → `addi xd, xn, #0`.
    fn int(value: u64, span: Span) -> Expr {
        Expr {
            kind: ExprKind::Int(value),
            span,
        }
    }

    /// Warns when an instruction written in the source discards its
    /// result into xzr (sw/asm/README.md → Warnings).
    fn warn_xzr(&mut self, mnemonic: &str, rd: Reg, span: Span) {
        if rd == Reg::XZR {
            self.diags.push(Diagnostic::warning(
                span,
                format!("result of '{mnemonic}' is discarded: destination is xzr"),
            ));
        }
    }

    /// Checks the operand count; `counts` lists the accepted ones.
    fn count(
        &mut self,
        mnemonic: &str,
        ops: &[Operand],
        counts: &[usize],
        span: Span,
    ) -> Option<()> {
        if counts.contains(&ops.len()) {
            return Some(());
        }
        let message = match counts {
            [0] => format!("'{mnemonic}' takes no operands"),
            [n] => format!(
                "'{mnemonic}' expects {n} operand{}, found {}",
                if *n == 1 { "" } else { "s" },
                ops.len()
            ),
            [a, b] => format!(
                "'{mnemonic}' expects {a} or {b} operands, found {}",
                ops.len()
            ),
            _ => unreachable!(),
        };
        self.error(span, message);
        None
    }

    fn op_reg(&mut self, op: &Operand) -> Option<Reg> {
        match &op.kind {
            OperandKind::Expr(e) => self.reg(e),
            _ => {
                let found = describe_operand(op);
                self.error(op.span, format!("expected register, found {found}"));
                None
            }
        }
    }

    fn op_imm(&mut self, op: &Operand) -> Option<Expr> {
        match &op.kind {
            OperandKind::Imm(e) => self.expr(e),
            _ => {
                let found = describe_operand(op);
                self.error(op.span, format!("expected immediate, found {found}"));
                None
            }
        }
    }

    /// `[base]` or `[base, #offset]`; a missing offset is 0.
    fn op_mem(&mut self, op: &Operand) -> Option<(Reg, Expr)> {
        match &op.kind {
            OperandKind::Mem { base, offset } => {
                let reg = self.reg_name(&base.text, base.span);
                let offset = match offset {
                    Some(e) => self.expr(e),
                    None => Some(Self::int(0, op.span)),
                };
                Some((reg?, offset?))
            }
            _ => {
                let found = describe_operand(op);
                self.error(op.span, format!("expected memory operand, found {found}"));
                None
            }
        }
    }

    /// A branch target or ADR / `la` address: a bare expression.
    fn op_target(&mut self, op: &Operand) -> Option<Expr> {
        match &op.kind {
            OperandKind::Expr(e) => self.expr(e),
            OperandKind::Imm(_) => {
                self.error(op.span, "branch target is written without '#'");
                None
            }
            _ => {
                let found = describe_operand(op);
                self.error(op.span, format!("expected address, found {found}"));
                None
            }
        }
    }

    fn op_sysreg(&mut self, op: &Operand) -> Option<SysReg> {
        let sys = match &op.kind {
            OperandKind::Expr(ast::Expr {
                kind: ast::ExprKind::Name(name),
                ..
            }) => SysReg::parse(name),
            _ => None,
        };
        if sys.is_none() {
            let found = describe_operand(op);
            self.error(op.span, format!("expected system register, found {found}"));
        }
        sys
    }

    /// `lsl #N` for MOVZ / MOVK: N must be a literal 0, 16, 32 or 48.
    fn op_shift(&mut self, op: &Operand) -> Option<u32> {
        let OperandKind::Shift(e) = &op.kind else {
            let found = describe_operand(op);
            self.error(op.span, format!("expected 'lsl #N', found {found}"));
            return None;
        };
        match e.kind {
            ast::ExprKind::Int(n @ (0 | 16 | 32 | 48)) => Some(n as u32),
            ast::ExprKind::Int(n) => {
                self.error(
                    e.span,
                    format!("shift must be lsl #0, #16, #32 or #48, not #{n}"),
                );
                None
            }
            _ => {
                self.error(e.span, "shift amount must be a number");
                None
            }
        }
    }

    fn insn(&mut self, mnemonic: &str, ops: &[Operand], span: Span) {
        if self.section == SectionKind::Bss {
            self.error(span, "instructions are not allowed in .bss");
            return;
        }
        if let Some(insn) = Insn::parse(mnemonic) {
            self.real(insn, ops, span);
        } else if PSEUDOS.contains(&mnemonic) {
            self.pseudo(mnemonic, ops, span);
        } else {
            self.error(span, format!("unknown instruction '{mnemonic}'"));
        }
    }

    /// A real instruction (spec: Instruction set), including the pseudo
    /// forms of `sub`, `bl` and `blr`. Returns `None` after an error.
    fn real(&mut self, insn: Insn, ops: &[Operand], span: Span) -> Option<()> {
        let m = insn.name();
        let is_imm = |i: usize| matches!(ops.get(i).map(|o| &o.kind), Some(OperandKind::Imm(_)));
        match insn {
            // sub xd, xn, #k → addi xd, xn, #-k
            Insn::Sub if ops.len() == 3 && is_imm(2) => {
                let rd = self.op_reg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                let k = self.op_imm(&ops[2])?;
                self.warn_xzr(m, rd, span);
                let neg = Expr {
                    span: k.span,
                    kind: ExprKind::Neg(Box::new(k)),
                };
                self.emit(Insn::Addi, (rd, rn, X0), Some(neg), 0, span);
            }
            Insn::Clz | Insn::Rbit | Insn::Rev => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                self.warn_xzr(m, rd, span);
                self.emit(insn, (rd, rn, Reg::XZR), None, 0, span);
            }
            _ if insn.opcode() == OP_ALU => {
                self.count(m, ops, &[3], span)?;
                if is_imm(2) {
                    let message = match immediate_form(insn) {
                        Some(alt) => format!("'{m}' takes no immediate operand; use '{alt}'"),
                        None => format!("'{m}' takes no immediate operand"),
                    };
                    self.error(ops[2].span, message);
                    return None;
                }
                let rd = self.op_reg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                let rm = self.op_reg(&ops[2])?;
                self.warn_xzr(m, rd, span);
                self.emit(insn, (rd, rn, rm), None, 0, span);
            }
            Insn::Svc | Insn::Eret | Insn::Wfi | Insn::Hlt | Insn::Brk => {
                self.count(m, ops, &[0], span)?;
                self.emit(insn, (X0, X0, X0), None, 0, span);
            }
            Insn::Mrs => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let sys = self.op_sysreg(&ops[1])?;
                self.warn_xzr(m, rd, span);
                let field = Reg::new(sys.num()).unwrap();
                self.emit(insn, (rd, X0, field), None, 0, span);
            }
            Insn::Msr => {
                self.count(m, ops, &[2], span)?;
                let sys = self.op_sysreg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                let field = Reg::new(sys.num()).unwrap();
                self.emit(insn, (X0, rn, field), None, 0, span);
            }
            _ if is_load(insn) => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let (base, offset) = self.op_mem(&ops[1])?;
                self.emit(insn, (rd, base, X0), Some(offset), 0, span);
            }
            // blr xn → blr lr, xn, #0
            Insn::Blr if ops.len() == 1 => {
                let rn = self.op_reg(&ops[0])?;
                self.emit(insn, (Reg::LR, rn, X0), Some(Self::int(0, span)), 0, span);
            }
            Insn::Blr => {
                self.count(m, ops, &[1, 3], span)?;
                let rd = self.op_reg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                let imm = self.op_imm(&ops[2])?;
                self.emit(insn, (rd, rn, X0), Some(imm), 0, span);
            }
            _ if insn.format() == Format::I => {
                self.count(m, ops, &[3], span)?;
                let rd = self.op_reg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                let imm = self.op_imm(&ops[2])?;
                // `addi xzr, xzr, #0` is the canonical nop.
                let is_nop = insn == Insn::Addi && rn == Reg::XZR && imm.kind == ExprKind::Int(0);
                if !is_nop {
                    self.warn_xzr(m, rd, span);
                }
                self.emit(insn, (rd, rn, X0), Some(imm), 0, span);
            }
            _ if insn.format() == Format::S => {
                self.count(m, ops, &[2], span)?;
                let rt = self.op_reg(&ops[0])?;
                let (base, offset) = self.op_mem(&ops[1])?;
                self.emit(insn, (X0, base, rt), Some(offset), 0, span);
            }
            _ if insn.format() == Format::B => {
                self.count(m, ops, &[3], span)?;
                let rn = self.op_reg(&ops[0])?;
                let rm = self.op_reg(&ops[1])?;
                let target = self.op_target(&ops[2])?;
                self.emit(insn, (X0, rn, rm), Some(target), 0, span);
            }
            Insn::B => {
                self.count(m, ops, &[1], span)?;
                let target = self.op_target(&ops[0])?;
                self.emit(insn, (X0, X0, X0), Some(target), 0, span);
            }
            Insn::Bl => {
                self.count(m, ops, &[1, 2], span)?;
                // bl label → bl lr, label
                let (rd, target) = if ops.len() == 1 {
                    (Reg::LR, self.op_target(&ops[0])?)
                } else {
                    (self.op_reg(&ops[0])?, self.op_target(&ops[1])?)
                };
                self.emit(insn, (rd, X0, X0), Some(target), 0, span);
            }
            Insn::Adr => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let target = self.op_target(&ops[1])?;
                self.warn_xzr(m, rd, span);
                self.emit(insn, (rd, X0, X0), Some(target), 0, span);
            }
            Insn::Movz | Insn::Movk => {
                self.count(m, ops, &[2, 3], span)?;
                let rd = self.op_reg(&ops[0])?;
                let imm = self.op_imm(&ops[1])?;
                let shift = match ops.get(2) {
                    Some(op) => self.op_shift(op)?,
                    None => 0,
                };
                self.warn_xzr(m, rd, span);
                self.emit(insn, (rd, X0, X0), Some(imm), shift, span);
            }
            _ => unreachable!("every instruction has a form: {m}"),
        }
        Some(())
    }

    /// A pseudo-instruction (spec: Pseudo-instructions). All but `li` and
    /// `la` expand here; those two depend on values known only in layout.
    fn pseudo(&mut self, m: &str, ops: &[Operand], span: Span) -> Option<()> {
        let zero = || Some(Self::int(0, span));
        match m {
            "nop" => {
                self.count(m, ops, &[0], span)?;
                self.emit(Insn::Addi, (Reg::XZR, Reg::XZR, X0), zero(), 0, span);
            }
            "ret" => {
                self.count(m, ops, &[0], span)?;
                self.emit(Insn::Blr, (Reg::XZR, Reg::LR, X0), zero(), 0, span);
            }
            "br" => {
                self.count(m, ops, &[1], span)?;
                let rn = self.op_reg(&ops[0])?;
                self.emit(Insn::Blr, (Reg::XZR, rn, X0), zero(), 0, span);
            }
            "mov" | "mvn" | "neg" | "seqz" | "snez" => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let rn = self.op_reg(&ops[1])?;
                self.warn_xzr(m, rd, span);
                let z = Reg::XZR;
                match m {
                    "mov" => self.emit(Insn::Addi, (rd, rn, X0), zero(), 0, span),
                    "mvn" => self.emit(Insn::Orn, (rd, z, rn), None, 0, span),
                    "neg" => self.emit(Insn::Sub, (rd, z, rn), None, 0, span),
                    "seqz" => {
                        let one = Some(Self::int(1, span));
                        self.emit(Insn::Sltiu, (rd, rn, X0), one, 0, span);
                    }
                    _ => self.emit(Insn::Sltu, (rd, z, rn), None, 0, span),
                }
            }
            "beqz" | "bnez" => {
                self.count(m, ops, &[2], span)?;
                let rn = self.op_reg(&ops[0])?;
                let target = self.op_target(&ops[1])?;
                let insn = if m == "beqz" { Insn::Beq } else { Insn::Bne };
                self.emit(insn, (X0, rn, Reg::XZR), Some(target), 0, span);
            }
            "bgt" | "ble" | "bgtu" | "bleu" => {
                self.count(m, ops, &[3], span)?;
                let rn = self.op_reg(&ops[0])?;
                let rm = self.op_reg(&ops[1])?;
                let target = self.op_target(&ops[2])?;
                let insn = match m {
                    "bgt" => Insn::Blt,
                    "ble" => Insn::Bge,
                    "bgtu" => Insn::Bltu,
                    _ => Insn::Bgeu,
                };
                // Operands swapped: bgt xn, xm, L → blt xm, xn, L
                self.emit(insn, (X0, rm, rn), Some(target), 0, span);
            }
            "li" => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let value = self.op_imm(&ops[1])?;
                self.warn_xzr(m, rd, span);
                self.push(StmtKind::Li { rd, value }, span);
            }
            "la" => {
                self.count(m, ops, &[2], span)?;
                let rd = self.op_reg(&ops[0])?;
                let target = self.op_target(&ops[1])?;
                self.warn_xzr(m, rd, span);
                self.push(StmtKind::La { rd, target }, span);
            }
            _ => unreachable!("unhandled pseudo-instruction {m}"),
        }
        Some(())
    }

    // ---- Expressions -----------------------------------------------

    /// Resolves a register operand: a number name, ABI name or live
    /// `.req` name, case-insensitively.
    fn reg(&mut self, e: &ast::Expr) -> Option<Reg> {
        if let ast::ExprKind::Name(name) = &e.kind {
            return self.reg_name(name, e.span);
        }
        self.error(e.span, format!("expected register, found {}", describe(e)));
        None
    }

    fn reg_name(&mut self, name: &str, span: Span) -> Option<Reg> {
        if let Some(reg) = Reg::parse(name) {
            return Some(reg);
        }
        if let Some(req) = self.reqs.get(&name.to_ascii_lowercase()) {
            return Some(req.reg);
        }
        self.error(span, format!("expected register, found '{name}'"));
        None
    }

    /// Lowers a syntax-tree expression: checks literals fit in 64 bits,
    /// turns names into symbol references and binds local references.
    fn expr(&mut self, e: &ast::Expr) -> Option<Expr> {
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

    /// Checks that need the whole program: undefined symbols, `.globl`
    /// names, the entry symbol and unused labels.
    fn finish(&mut self, entry: Option<&str>) {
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

        let defined = |r: &Self, name: &str| {
            r.names
                .get(name)
                .copied()
                .filter(|&id| r.program.symbols[id].kind != SymKind::Undefined)
        };

        for (name, span) in self.globals.clone() {
            if defined(self, &name).is_none() {
                self.error(span, format!("'.globl' symbol '{name}' is not defined"));
            }
        }

        if let Some(name) = entry {
            match defined(self, name) {
                None => {
                    let start = Span {
                        file: 0,
                        line: 1,
                        col: 1,
                    };
                    self.error(start, format!("entry symbol '{name}' is not defined"));
                }
                Some(id) => {
                    let sym = &self.program.symbols[id];
                    if sym.kind == SymKind::Label(SectionKind::Text) {
                        self.program.entry = Some(id);
                    } else {
                        let span = sym.span;
                        self.error(
                            span,
                            format!("entry symbol '{name}' must be a label in .text"),
                        );
                    }
                }
            }
        }

        // Unused named labels; local labels, `.equ` names, the entry
        // symbol and `.globl` names are exempt.
        let unused: Vec<(Span, String)> = self
            .program
            .symbols
            .iter()
            .filter(|s| matches!(s.kind, SymKind::Label(_)) && s.refs == 0)
            .filter(|s| Some(s.name.as_str()) != entry)
            .filter(|s| !self.globals.iter().any(|(g, _)| *g == s.name))
            .map(|s| (s.span, format!("label '{}' is never used", s.name)))
            .collect();
        for (span, message) in unused {
            self.diags.push(Diagnostic::warning(span, message));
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
    /// Returns the program, the error messages and the warning messages.
    fn run_entry(
        files: &[(&str, &str)],
        main: &str,
        entry: Option<&str>,
    ) -> (Program, Vec<String>, Vec<String>) {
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
        let (program, diags) = resolve(&loaded.items, entry);
        let (errors, warnings): (Vec<_>, Vec<_>) = diags
            .into_iter()
            .partition(|d| d.severity == crate::diag::Severity::Error);
        let messages = |v: Vec<Diagnostic>| v.into_iter().map(|d| d.message).collect();
        (program, messages(errors), messages(warnings))
    }

    /// Errors only; warnings are checked with `warnings`.
    fn run_files(files: &[(&str, &str)], main: &str) -> (Program, Vec<String>) {
        let (program, errors, _) = run_entry(files, main, None);
        (program, errors)
    }

    fn warnings(src: &str) -> Vec<String> {
        run_entry(&[("main.s", src)], "main.s", None).2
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
            .filter_map(|s| match s.kind {
                StmtKind::Label(id) => Some(p.symbols[id].name.clone()),
                _ => None,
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
        let (_, diags) = resolve(&items, None);
        assert_eq!((diags[0].span.line, diags[0].span.col), (2, 13));
    }

    /// Statements of `.text` written back as assembly, e.g.
    /// `ldr x9, [x28, #16]`; values in prefix form, labels as `name:`.
    fn text(src: &str) -> Vec<String> {
        section(src, SectionKind::Text)
    }

    fn section(src: &str, kind: SectionKind) -> Vec<String> {
        let p = ok(src);
        p.section(kind).iter().map(|s| stmt(&p, s)).collect()
    }

    fn stmt(p: &Program, s: &Stmt) -> String {
        let v = |e: &Option<Expr>| render(p, e.as_ref().unwrap());
        match &s.kind {
            StmtKind::Label(id) => format!("{}:", p.symbols[*id].name),
            StmtKind::Li { rd, value } => format!("li {}, #{}", rd.name(), render(p, value)),
            StmtKind::La { rd, target } => format!("la {}, {}", rd.name(), render(p, target)),
            StmtKind::Data { width, values } => {
                let vals: Vec<String> = values.iter().map(|e| render(p, e)).collect();
                format!(".data{} {}", width * 8, vals.join(", "))
            }
            StmtKind::Bytes(b) => format!(".bytes {:?}", String::from_utf8_lossy(b)),
            StmtKind::Space { size, fill } => {
                format!(".space {}, {}", render(p, size), render(p, fill))
            }
            StmtKind::Align { pow } => format!(".align {}", render(p, pow)),
            StmtKind::Org { addr } => format!(".org {}", render(p, addr)),
            StmtKind::Insn {
                insn,
                rd,
                rn,
                rm,
                value,
                shift,
            } => {
                let (m, d, n, r) = (insn.name(), rd.name(), rn.name(), rm.name());
                match insn.format() {
                    Format::R => match insn {
                        Insn::Mrs => {
                            let sys = SysReg::from_num(rm.num()).unwrap();
                            format!("mrs {d}, {}", sys.name())
                        }
                        Insn::Msr => {
                            let sys = SysReg::from_num(rm.num()).unwrap();
                            format!("msr {}, {n}", sys.name())
                        }
                        _ if insn.opcode() == OP_ALU => format!("{m} {d}, {n}, {r}"),
                        _ => m.to_string(),
                    },
                    Format::I if is_load(*insn) => format!("{m} {d}, [{n}, #{}]", v(value)),
                    Format::I => format!("{m} {d}, {n}, #{}", v(value)),
                    Format::S => format!("{m} {r}, [{n}, #{}]", v(value)),
                    Format::B => format!("{m} {n}, {r}, {}", v(value)),
                    Format::J => format!("{m} {}", v(value)),
                    Format::A => format!("{m} {d}, {}", v(value)),
                    Format::IW => format!("{m} {d}, #{}, lsl #{shift}", v(value)),
                }
            }
        }
    }

    #[test]
    fn spec_encoding_examples() {
        let src = "add x1, x2, x3\nsdiv x4, x5, x6\naddi x1, x2, #-5\n\
                   ldr x9, [x28, #16]\nstr x9, [x28, #-8]\nbeq x1, xzr, .+64\n\
                   b .-16\nbl lr, .+256\nadr x5, .+2048\nmovk x3, #0xBEEF, lsl #32\nsvc";
        assert_eq!(
            text(src),
            [
                "add x1, x2, x3",
                "sdiv x4, x5, x6",
                "addi x1, x2, #(neg 5)",
                "ldr x9, [x28, #16]",
                "str x9, [x28, #(neg 8)]",
                "beq x1, xzr, (Add . 64)",
                "b (Sub . 16)",
                "bl x30, (Add . 256)",
                "adr x5, (Add . 2048)",
                "movk x3, #48879, lsl #32",
                "svc",
            ]
        );
    }

    #[test]
    fn register_names() {
        assert_eq!(
            text(".req cnt, x9\nadd cnt, sp, ZERO\nsub T0, A1, xr"),
            ["add x9, x28, xzr", "sub x9, x1, x8"]
        );
        assert_eq!(
            errors("add x1, x2, foo"),
            ["expected register, found 'foo'"]
        );
        assert_eq!(
            errors("add x1, x2, x31"),
            ["expected register, found 'x31'"]
        );
    }

    #[test]
    fn single_operand_alu() {
        assert_eq!(text("clz x1, x2"), ["clz x1, x2, xzr"]);
        assert_eq!(
            errors("rev x1, x2, x3"),
            ["'rev' expects 2 operands, found 3"]
        );
    }

    #[test]
    fn system_instructions() {
        assert_eq!(
            text("mrs x1, status\nmsr EVEC, x2\neret\nwfi\nhlt\nbrk"),
            [
                "mrs x1, status",
                "msr evec, x2",
                "eret",
                "wfi",
                "hlt",
                "brk"
            ]
        );
        assert_eq!(
            errors("mrs x1, pc"),
            ["expected system register, found 'pc'"]
        );
        assert_eq!(errors("hlt x1"), ["'hlt' takes no operands"]);
    }

    #[test]
    fn memory_operands() {
        assert_eq!(text("ldr x1, [x2]"), ["ldr x1, [x2, #0]"]);
        assert_eq!(text("strb x3, [sp, #1]"), ["strb x3, [x28, #1]"]);
        assert_eq!(
            errors("ldr x1, x2"),
            ["expected memory operand, found 'x2'"]
        );
        assert_eq!(errors("ldr x1, [foo]"), ["expected register, found 'foo'"]);
    }

    #[test]
    fn movz_movk_shift() {
        assert_eq!(text("movz x1, #5"), ["movz x1, #5, lsl #0"]);
        assert_eq!(text("movz x1, #5, LSL #48"), ["movz x1, #5, lsl #48"]);
        assert_eq!(
            errors("movz x1, #5, lsl #8"),
            ["shift must be lsl #0, #16, #32 or #48, not #8"]
        );
        assert_eq!(
            errors(".equ S, 16\nmovz x1, #5, lsl #S"),
            ["shift amount must be a number"]
        );
        assert_eq!(
            errors("movz x1"),
            ["'movz' expects 2 or 3 operands, found 1"]
        );
    }

    #[test]
    fn pseudo_instruction_expansions() {
        let src = "nop\nmov x1, x2\nmvn x1, x2\nneg x1, x2\nsub x1, x2, #5\n\
                   seqz x1, x2\nsnez x1, x2\nbeqz x1, f\nbnez x1, f\n\
                   bgt x1, x2, f\nble x1, x2, f\nbgtu x1, x2, f\nbleu x1, x2, f\n\
                   bl f\nbr x5\nblr x5\nret\nli x1, #5\nla x2, f\nf:";
        assert_eq!(
            text(src),
            [
                "addi xzr, xzr, #0",
                "addi x1, x2, #0",
                "orn x1, xzr, x2",
                "sub x1, xzr, x2",
                "addi x1, x2, #(neg 5)",
                "sltiu x1, x2, #1",
                "sltu x1, xzr, x2",
                "beq x1, xzr, f",
                "bne x1, xzr, f",
                "blt x2, x1, f",
                "bge x2, x1, f",
                "bltu x2, x1, f",
                "bgeu x2, x1, f",
                "bl x30, f",
                "blr xzr, x5, #0",
                "blr x30, x5, #0",
                "blr xzr, x30, #0",
                "li x1, #5",
                "la x2, f",
                "f:",
            ]
        );
    }

    #[test]
    fn real_forms_of_sub_bl_blr() {
        assert_eq!(
            text("sub x1, x2, x3\nbl xzr, f\nblr x1, x2, #8\nf:"),
            ["sub x1, x2, x3", "bl xzr, f", "blr x1, x2, #8", "f:"]
        );
        assert_eq!(errors("bl"), ["'bl' expects 1 or 2 operands, found 0"]);
        assert_eq!(
            errors("blr x1, x2"),
            ["'blr' expects 1 or 3 operands, found 2"]
        );
    }

    #[test]
    fn immediate_hints() {
        assert_eq!(
            errors("add x1, x2, #5"),
            ["'add' takes no immediate operand; use 'addi'"]
        );
        assert_eq!(
            errors("lsl x1, x2, #3"),
            ["'lsl' takes no immediate operand; use 'lsli'"]
        );
        assert_eq!(
            errors("bic x1, x2, #5"),
            ["'bic' takes no immediate operand"]
        );
    }

    #[test]
    fn operand_kind_errors() {
        assert_eq!(
            errors("addi x1, x2, x3"),
            ["expected immediate, found 'x3'"]
        );
        assert_eq!(
            errors("add x1, x2, [x3]"),
            ["expected register, found a memory operand"]
        );
        assert_eq!(errors("b #16"), ["branch target is written without '#'"]);
        assert_eq!(errors("b x1"), ["'x1' is a register, not a symbol"]);
        assert_eq!(errors("add x1, x2"), ["'add' expects 3 operands, found 2"]);
        assert_eq!(errors("b"), ["'b' expects 1 operand, found 0"]);
    }

    #[test]
    fn unknown_instruction() {
        assert_eq!(errors("ad x1"), ["unknown instruction 'ad'"]);
        assert_eq!(errors("ldp x1, x2"), ["unknown instruction 'ldp'"]);
    }

    #[test]
    fn no_instructions_in_bss() {
        assert_eq!(
            errors(".bss\nnop"),
            ["instructions are not allowed in .bss"]
        );
        ok(".data\nnop");
    }

    #[test]
    fn xzr_warnings() {
        let warn = |m: &str| format!("result of '{m}' is discarded: destination is xzr");
        assert_eq!(warnings("add xzr, x1, x2"), [warn("add")]);
        assert_eq!(warnings("mov xzr, x1"), [warn("mov")]);
        assert_eq!(warnings("li zero, #3"), [warn("li")]);
        assert_eq!(warnings("sub xzr, x1, #1"), [warn("sub")]);
        // No warning: nop, its canonical form, loads, bl / blr, br, ret.
        assert!(
            warnings(
                "nop\naddi xzr, xzr, #0\nldr xzr, [x1]\nbl xzr, f\nblr xzr, x1, #0\nbr x1\nret\nf:"
            )
            .is_empty()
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
        assert_eq!(
            text(src),
            [
                "_start:",
                "li x20, #268435456",
                "la x21, message",
                "1#0:",
                "ldrb x1, [x21, #0]",
                "beq x1, xzr, 2#0",
                "3#0:",
                "ldr x2, [x20, #8]",
                "andi x2, x2, #1",
                "beq x2, xzr, 3#0",
                "str x1, [x20, #0]",
                "addi x21, x21, #1",
                "b 1#0",
                "2#0:",
                "li x0, #0",
                "hlt",
            ]
        );
    }

    #[test]
    fn data_directives() {
        assert_eq!(
            section(
                ".data\n.byte 1, -1, 'A'\n.half 2\n.word label\n.dword 0x10\nlabel:",
                SectionKind::Data
            ),
            [
                ".data8 1, (neg 1), 65",
                ".data16 2",
                ".data32 label",
                ".data64 16",
                "label:"
            ]
        );
        assert_eq!(errors(".word"), ["'.word' expects at least one value"]);
        assert_eq!(
            errors(".word 1, \"s\""),
            ["'.word' does not accept strings"]
        );
    }

    #[test]
    fn string_directives() {
        assert_eq!(
            section(
                ".rodata\n.ascii \"ab\", \"c\"\n.asciz \"ab\", \"c\"",
                SectionKind::Rodata
            ),
            [r#".bytes "abc""#, r#".bytes "ab\0c\0""#]
        );
        assert_eq!(errors(".ascii 5"), ["'.ascii' expects strings"]);
        assert_eq!(errors(".asciz"), ["'.asciz' expects at least one string"]);
    }

    #[test]
    fn space_align_org() {
        assert_eq!(
            text(".space 16\n.space 4, 0xFF\n.align 3\n.org 0x80000100"),
            [
                ".space 16, 0",
                ".space 4, 255",
                ".align 3",
                ".org 2147483904"
            ]
        );
        assert_eq!(
            errors(".space"),
            ["'.space' expects a size and an optional fill value"]
        );
        assert_eq!(errors(".align 1, 2"), ["'.align' expects one argument"]);
        assert_eq!(errors(".org"), ["'.org' expects one argument"]);
    }

    #[test]
    fn bss_contents() {
        assert_eq!(
            section(
                ".bss\nbuf: .space 64\n.align 4\n.space 8, 0",
                SectionKind::Bss
            ),
            ["buf:", ".space 64, 0", ".align 4", ".space 8, 0"]
        );
        assert_eq!(errors(".bss\n.word 1"), ["'.word' is not allowed in .bss"]);
        assert_eq!(errors(".bss\n.org 0"), ["'.org' is not allowed in .bss"]);
        assert_eq!(
            errors(".bss\n.space 4, 1"),
            [".bss can only be filled with zeros"]
        );
    }

    #[test]
    fn unknown_directive() {
        assert_eq!(errors(".foo 1"), ["unknown directive '.foo'"]);
        assert_eq!(errors(".global x"), ["unknown directive '.global'"]);
    }

    #[test]
    fn globl() {
        ok(".globl f\nf:");
        ok(".globl f, g\nf:\ng:");
        assert_eq!(errors(".globl g"), ["'.globl' symbol 'g' is not defined"]);
        assert_eq!(errors(".globl"), ["'.globl' expects a name"]);
        assert_eq!(errors(".globl 5"), ["expected a name, found a number"]);
    }

    fn entry_errors(src: &str) -> Vec<String> {
        run_entry(&[("main.s", src)], "main.s", Some("_start")).1
    }

    #[test]
    fn entry_symbol() {
        let (p, errors, _) = run_entry(&[("main.s", "_start: nop")], "main.s", Some("_start"));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(p.symbols[p.entry.unwrap()].name, "_start");

        assert_eq!(
            entry_errors("main: nop"),
            ["entry symbol '_start' is not defined"]
        );
        assert_eq!(
            entry_errors(".data\n_start: .word 0"),
            ["entry symbol '_start' must be a label in .text"]
        );
        assert_eq!(
            entry_errors(".equ _start, 0x80000000"),
            ["entry symbol '_start' must be a label in .text"]
        );
        // A different entry name.
        let (_, errors, _) = run_entry(&[("main.s", "go: nop")], "main.s", Some("go"));
        assert!(errors.is_empty());
    }

    #[test]
    fn unused_label_warnings() {
        assert_eq!(warnings("f:\ng:\nbl g"), ["label 'f' is never used"]);
        // Exempt: local labels, .equ names, .globl names.
        assert!(warnings("1:\n.equ k, 4\n.globl f\nf:").is_empty());
        // The entry symbol.
        let (_, _, warnings) = run_entry(&[("main.s", "_start: nop")], "main.s", Some("_start"));
        assert!(warnings.is_empty());
    }

    #[test]
    fn spec_example_program_with_data() {
        let src = r#"
.text
.globl _start
_start:
    li   x20, #0x10000000
    la   x21, message
1:  ldrb x1, [x21, #0]
    beqz x1, 2f
3:  ldr  x2, [x20, #8]
    andi x2, x2, #1
    beqz x2, 3b
    str  x1, [x20, #0]
    addi x21, x21, #1
    b    1b
2:  li   x0, #0
    hlt

.data
message: .asciz "hello\n"
"#;
        let (p, errors, warnings) = run_entry(&[("main.s", src)], "main.s", Some("_start"));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
        let data: Vec<String> = p
            .section(SectionKind::Data)
            .iter()
            .map(|s| stmt(&p, s))
            .collect();
        assert_eq!(data, ["message:", r#".bytes "hello\n\0""#]);
    }
}
