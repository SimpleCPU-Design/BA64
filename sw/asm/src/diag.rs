//! Source positions and errors/warnings (Diagnostic)
//!
//! Every stage of the assembler reports problems as 'Diagnostic's, printed
//! as 'file:line:column: error: message'

use std::fmt;

/// A position in a source file.
/// file indexes the assembler's list of source files.
/// line and col starts at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub file: u32,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn error(span: Span, message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Error,
            span,
            message: message.into(),
        }
    }

    pub fn warning(span: Span, message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Warning,
            span,
            message: message.into(),
        }
    }

    /// Returns the rendered diagnostic report
    pub fn render(&self, file_name: &str) -> String {
        format!(
            "{file_name}:{}:{}: {}: {}",
            self.span.line, self.span.col, self.severity, self.message,
        )
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_format() {
        let span = Span {
            file: 0,
            line: 4,
            col: 7,
        };
        assert_eq!(
            Diagnostic::error(span, "bad thing").render("prog.s"),
            "prog.s:4:7: error: bad thing"
        );
        assert_eq!(
            Diagnostic::warning(span, "odd thing").render("prog.s"),
            "prog.s:4:7: warning: odd thing"
        );
    }
}
