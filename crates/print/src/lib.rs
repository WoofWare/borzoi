//! Build an F# implementation file and print it as source code.
//!
//! Start with the F# [version] your file must support. For example, use
//! `ImplFile<V7_0>` to generate source for F# 7. Rust will then reject
//! `_.Length`, which requires F# 8. See [`version::Version`] for the
//! features the tree checks.
//!
//! # Generate a value
//!
//! Suppose you want a file that defines `let answer = 42`. Build a
//! [binding](tree::Binding) for the name and value, put it in a module
//! and pass the file to [`print_impl_file`].
//!
//! ```
//! use borzoi_print::names::{Ident, ValueName};
//! use borzoi_print::tree::{
//!     Binding, BindingHead, Const, Expr, FileContents, ImplFile, LetBindings,
//!     ModuleBindings, ModuleDecl, ModuleDecls,
//! };
//! use borzoi_print::version::V7_0;
//! use borzoi_print::print_impl_file;
//!
//! let head = BindingHead::Name {
//!     name: ValueName::Ident(Ident::new("answer").unwrap()),
//!     access: None,
//!     is_mutable: false,
//! };
//! let value = Expr::Const(Const::Int32(42));
//! let binding = Binding::new(vec![], false, head, value).unwrap();
//! let group = ModuleBindings::new(LetBindings::NonRec(Box::new(binding))).unwrap();
//! let declarations = ModuleDecls::new(vec![ModuleDecl::Let(group)]).unwrap();
//! let file: ImplFile<V7_0> = FileContents::AnonModule(declarations).into();
//!
//! assert_eq!(print_impl_file(&file), "let answer = (42)\n");
//! ```
//!
//! # What the tree checks
//!
//! The [tree] distinguishes calls that look similar in F# but pass different
//! arguments. For example, `M(a, b)` passes two arguments and `M((a, b))`
//! passes one tuple. Use [`tree::Expr::MethodApp`] for the argument list and
//! [`tree::Expr::App`] for the tuple. The printer supplies the parentheses.
//!
//! Constructors check restrictions such as duplicate names in a declaration
//! list. You still need the F# compiler to resolve names and check types.
//! For example, you can build a call to a function that doesn't exist.
//!
//! Use `borzoi-cst` if you need to parse existing source and preserve its
//! whitespace and comments.

pub mod doc;
pub mod names;
mod print;
pub mod tree;
pub mod vec;
pub mod version;

pub use print::{print_impl_file, print_impl_file_with_every_break};
pub use version::LanguageVersion;

/// Checks that a file in or above the temporary directory can't affect a test
/// through the compiler's search for configuration files.
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
