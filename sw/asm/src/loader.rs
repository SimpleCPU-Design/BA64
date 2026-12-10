//! Loader: reads the main source file and everything it include's
//! into one item list (spec: Directives -> .include).
//!
//! Each file gets a number (the main file is 0) that it spans carry.
//! The items of an included file replace its .include, and every file's
//! items are followed by and Eof marker, where the resolve stage drops
//! that file's .req names. The laoder never touches the disk itself, it
//! reads files through a function it is given, so tests can use in-memory
//! sources.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::ast::{DirArg, Item, ItemKind};
use crate::diag::{Diagnostic, Span};
use crate::lexer::lex;
use crate::parser::parse;

/// One source file, by its number (index in 'Loaded::files' vector)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// Normalized path, also used as the file's name.
    pub path: PathBuf,
    pub text: String,
}

/// The result of loading a program
#[derive(Debug)]
pub struct Loaded {
    pub files: Vec<SourceFile>,
    pub items: Vec<Item>,
    pub diags: Vec<Diagnostic>,
}

/// Loads main and its includes. Only a failure to read main itself
/// is an Err (a usage error, exit code 2); every other problem is a
/// diagnostic in Loaded::diags.
pub fn load(main: &Path, read: &mut dyn FnMut(&Path) -> io::Result<String>) -> io::Result<Loaded> {
    let main = normalize(main);
    let text = read(&main)?;
    let mut loader = Loader {
        read,
        files: Vec::new(),
        items: Vec::new(),
        diags: Vec::new(),
        stack: Vec::new(),
    };
    loader.add_file(main, text);
    Ok(Loaded {
        files: loader.files,
        items: loader.items,
        diags: loader.diags,
    })
}

/// Resolves '.' and '..' without touching the file system; symlinks are
/// not followed. `a/./b/../c.s` becomes `a/c.s`.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

struct Loader<'r> {
    read: &'r mut dyn FnMut(&Path) -> io::Result<String>,
    files: Vec<SourceFile>,
    items: Vec<Item>,
    diags: Vec<Diagnostic>,
    /// Files currently being loaded, outermost first, for cycle checks.
    stack: Vec<PathBuf>,
}

impl Loader<'_> {
    /// Lexes and parses one file, splicing in its includes.
    fn add_file(&mut self, path: PathBuf, text: String) {
        let file = self.files.len() as u32;
        let (tokens, lex_diags) = lex(&text, file);
        let (items, parse_diags) = parse(tokens);
        self.diags.extend(lex_diags);
        self.diags.extend(parse_diags);
        self.files.push(SourceFile {
            path: path.clone(),
            text,
        });

        self.stack.push(path);
        for item in items {
            match &item.kind {
                ItemKind::Directive { name, args } if name == ".include" => {
                    self.include(args, item.span);
                }
                _ => self.items.push(item),
            }
        }
        self.stack.pop();

        self.items.push(Item {
            kind: ItemKind::EndOfFile { file },
            span: Span {
                file,
                line: 1,
                col: 1,
            },
        });
    }

    fn include(&mut self, args: &[DirArg], span: Span) {
        let [DirArg::Str { bytes, .. }] = args else {
            self.error(span, "'.include' expects one string argument");
            return;
        };
        let Ok(name) = std::str::from_utf8(bytes) else {
            self.error(span, "'.include' path is not valid UTF-8");
            return;
        };

        let current = self.stack.last().expect("include outside of a file.");
        let dir = current.parent().unwrap_or(Path::new(""));
        let path = normalize(&dir.join(name));

        if let Some(start) = self.stack.iter().position(|p| *p == path) {
            let chain: Vec<String> = self.stack[start..]
                .iter()
                .chain(std::iter::once(&path))
                .map(|p| p.display().to_string())
                .collect();

            let message = format!(
                "'{}' includes itself ({})",
                path.display(),
                chain.join(" -> ")
            );
            self.error(span, message);
            return;
        }

        match (self.read)(&path) {
            Ok(text) => self.add_file(path, text),
            Err(e) => {
                let message = format!("cannot read '{}': {e}", path.display());
                self.error(span, message);
            }
        }
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, message));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Loads `main` from an in-memory file system.
    fn load_from(files: &[(&str, &str)], main: &str) -> io::Result<Loaded> {
        let fs: HashMap<PathBuf, String> = files
            .iter()
            .map(|(p, t)| (PathBuf::from(p), t.to_string()))
            .collect();
        let mut read = |p: &Path| {
            fs.get(p)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        load(Path::new(main), &mut read)
    }

    /// Items as short strings: mnemonics, directive names, `eof N`.
    fn names(loaded: &Loaded) -> Vec<String> {
        loaded
            .items
            .iter()
            .map(|i| match &i.kind {
                ItemKind::Insn { mnemonic, .. } => mnemonic.clone(),
                ItemKind::Directive { name, .. } => name.clone(),
                ItemKind::Label(n) => format!("{n}:"),
                ItemKind::LocalLabel(n) => format!("{n}:"),
                ItemKind::EndOfFile { file } => format!("eof {file}"),
            })
            .collect()
    }

    fn messages(loaded: &Loaded) -> Vec<String> {
        loaded.diags.iter().map(|d| d.message.clone()).collect()
    }

    #[test]
    fn normalize_paths() {
        assert_eq!(normalize(Path::new("a/./b/../c.s")), PathBuf::from("a/c.s"));
        assert_eq!(normalize(Path::new("./x.s")), PathBuf::from("x.s"));
        assert_eq!(normalize(Path::new("../x.s")), PathBuf::from("../x.s"));
        assert_eq!(normalize(Path::new("a/../../x.s")), PathBuf::from("../x.s"));
        assert_eq!(normalize(Path::new("/a/b/../x.s")), PathBuf::from("/a/x.s"));
    }

    #[test]
    fn single_file() {
        let l = load_from(&[("main.s", "nop\nhlt")], "main.s").unwrap();
        assert_eq!(names(&l), ["nop", "hlt", "eof 0"]);
        assert_eq!(l.files.len(), 1);
        assert_eq!(l.files[0].path, PathBuf::from("main.s"));
        assert!(l.diags.is_empty());
    }

    #[test]
    fn include_is_spliced_in_place() {
        let l = load_from(
            &[
                ("main.s", "nop\n.include \"lib.s\"\nhlt"),
                ("lib.s", "f: ret"),
            ],
            "main.s",
        )
        .unwrap();
        assert!(l.diags.is_empty(), "{:?}", l.diags);
        assert_eq!(names(&l), ["nop", "f:", "ret", "eof 1", "hlt", "eof 0"]);
        assert_eq!(l.files[1].path, PathBuf::from("lib.s"));
        // Spans carry the number of the file they come from.
        let files: Vec<u32> = l.items.iter().map(|i| i.span.file).collect();
        assert_eq!(files, [0, 1, 1, 1, 0, 0]);
    }

    #[test]
    fn paths_are_relative_to_the_including_file() {
        let l = load_from(
            &[
                ("src/main.s", ".include \"sub/a.s\""),
                ("src/sub/a.s", ".include \"../b.s\"\nnop"),
                ("src/b.s", "hlt"),
            ],
            "src/main.s",
        )
        .unwrap();
        assert!(l.diags.is_empty(), "{:?}", l.diags);
        assert_eq!(names(&l), ["hlt", "eof 2", "nop", "eof 1", "eof 0"]);
        let paths: Vec<_> = l.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(
            paths,
            [
                PathBuf::from("src/main.s"),
                PathBuf::from("src/sub/a.s"),
                PathBuf::from("src/b.s")
            ]
        );
    }

    #[test]
    fn same_file_twice_is_allowed() {
        let l = load_from(
            &[
                ("main.s", ".include \"m.s\"\n.include \"m.s\""),
                ("m.s", "nop"),
            ],
            "main.s",
        )
        .unwrap();
        assert!(l.diags.is_empty());
        assert_eq!(names(&l), ["nop", "eof 1", "nop", "eof 2", "eof 0"]);
    }

    #[test]
    fn missing_include() {
        let l = load_from(&[("main.s", "nop\n.include \"lib.s\"\nhlt")], "main.s").unwrap();
        assert_eq!(names(&l), ["nop", "hlt", "eof 0"]);
        assert_eq!(l.diags.len(), 1);
        assert!(
            l.diags[0].message.starts_with("cannot read 'lib.s': "),
            "{}",
            l.diags[0].message
        );
        assert_eq!((l.diags[0].span.line, l.diags[0].span.col), (2, 1));
    }

    #[test]
    fn self_include() {
        let l = load_from(&[("a.s", ".include \"a.s\"")], "a.s").unwrap();
        assert_eq!(messages(&l), ["'a.s' includes itself (a.s -> a.s)"]);
    }

    #[test]
    fn indirect_include_cycle() {
        let l = load_from(
            &[("a.s", ".include \"b.s\""), ("b.s", ".include \"./a.s\"")],
            "a.s",
        )
        .unwrap();
        assert_eq!(messages(&l), ["'a.s' includes itself (a.s -> b.s -> a.s)"]);
        assert_eq!(l.diags[0].span.file, 1, "reported where b.s includes a.s");
    }

    #[test]
    fn bad_include_arguments() {
        for src in [".include", ".include lib", ".include \"a\", \"b\""] {
            let l = load_from(&[("main.s", src)], "main.s").unwrap();
            assert_eq!(
                messages(&l),
                ["'.include' expects one string argument"],
                "{src}"
            );
        }
    }

    #[test]
    fn errors_in_included_files_carry_their_file_number() {
        let l = load_from(
            &[
                ("main.s", "nop\n.include \"bad.s\""),
                ("bad.s", "\nadd x1 x2"),
            ],
            "main.s",
        )
        .unwrap();
        assert_eq!(l.diags.len(), 1);
        let span = l.diags[0].span;
        assert_eq!((span.file, span.line), (1, 2));
    }

    #[test]
    fn unreadable_main_file_is_an_io_error() {
        let err = load_from(&[], "main.s").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn main_path_is_normalized() {
        let l = load_from(&[("main.s", "nop")], "./main.s").unwrap();
        assert_eq!(l.files[0].path, PathBuf::from("main.s"));
    }
}
