//! Helpers shared by the tests

use std::io;
use std::path::Path;

use crate::diag::{Diagnostic, Severity};
use crate::ir::Program;
use crate::loader::load;
use crate::resolve::resolve;

/// Loads and resolves a single file `main.s`, panics on load errors.
pub fn resolve_src(src: &str, entry: Option<&str>) -> (Program, Vec<Diagnostic>) {
    let mut read = |p: &Path| {
        if p == Path::new("main.s") {
            Ok(src.to_string())
        } else {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }
    };
    let loaded = load(Path::new("main.s"), &mut read).unwrap();
    assert!(loaded.diags.is_empty(), "load errors: {:?}", loaded.diags);
    resolve(&loaded.items, entry)
}

/// Resolves `src` without an entry symbol, panics on resolve errors.
pub fn program(src: &str) -> Program {
    let (p, diags) = resolve_src(src, None);
    let errors: Vec<_> = diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| &d.message)
        .collect();
    assert!(errors.is_empty(), "resolve errors: {errors:?}");
    p
}
