//! BA64 assembler library. The 'ba64-asm' binary is a thin front end over it.
#![allow(unused)]

pub mod ast;
pub mod diag;
pub mod eval;
pub mod image;
pub mod ir;
pub mod layout;
pub mod lexer;
pub mod loader;
pub mod output;
pub mod parser;
pub mod resolve;
pub mod section;
pub mod token;

#[cfg(test)]
mod test_util;
