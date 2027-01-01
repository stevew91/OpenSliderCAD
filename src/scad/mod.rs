//! The OpenSCAD language, following the behaviour of OpenSCAD 2021.01.

pub mod ast;
pub mod builtins;
pub mod colors;
pub mod eval;
pub mod lexer;
pub mod node;
pub mod parser;
pub mod value;

use std::path::{Path, PathBuf};

/// One line for the console: a warning, an error or `echo` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub level: Level,
    pub text: String,
    /// 1-based line, 0 when it has none.
    pub line: u32,
    /// The included file it is in; `None` for the main script.
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Echo,
    Warning,
    Error,
}

/// Why a script could not be evaluated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScadError {
    pub kind: ErrorKind,
    pub text: String,
    pub line: u32,
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Syntax,
    Runtime,
    /// Valid OpenSCAD that this version cannot do; the text names the feature.
    Unsupported,
    Cancelled,
}

impl std::fmt::Display for ScadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}: ", file.display())?;
        }
        if self.line > 0 {
            write!(f, "line {}: ", self.line)?;
        }
        f.write_str(&self.text)
    }
}

impl std::error::Error for ScadError {}

/// How `include`, `use` and `import` read files, so tests need no disk.
pub trait FileLoader {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    fn exists(&self, path: &Path) -> bool;
}

/// Reads local files. Nothing else is ever opened.
pub struct DiskLoader;

impl FileLoader for DiskLoader {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
    fn exists(&self, path: &Path) -> bool {
        path.is_file()
    }
}
