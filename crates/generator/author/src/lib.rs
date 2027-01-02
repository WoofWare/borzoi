//! Write an F# source generator in Rust (WoofWare/borzoi#1744).
//!
//! Your generator takes the parameters and input files in [`Given`] and
//! builds an [`ImplFile`]. Use [`step`] to handle requests for input files
//! and [`export!`] to make your generator available to a WebAssembly host.
//!
//! Suppose a project declares `Types.fs` as an input named `source`. To
//! inspect that file, write `let tree = given.syntax_tree("source")?;`.
//! The host may call your generator several times during a single run.
//!
//! 1. On the first call, the host hasn't supplied the tree yet. The `?`
//!    passes [`Stop::Ask`] back to [`step`], which asks the host for the tree.
//! 2. If the host can parse `Types.fs`, it calls your function again from
//!    the beginning. This time [`Given::syntax_tree`] returns the tree and
//!    your function continues past the `?`.
//!
//! If an input isn't F#, ask for its contents instead. For example, a project
//! might declare `api.json` as an input named `schema`. Write
//! `let json = given.file_bytes("schema")?;` to get its bytes, and then parse
//! them however you like.
//!
//! Each call includes all the answers so far. Your generator must give the
//! same result for the same input, so keep no state between calls.
//!
//! # Example
//!
//! This generator counts the top-level modules and namespace sections in
//! an implementation file. If `Types.fs` contains two namespaces, the
//! generator writes a module called `Generated`. A later file in the
//! project can read `Generated.sectionCount` and will get `2UL`.
//!
//! ```
//! use borzoi_generator_author::{Given, Stop};
//! use borzoi_print::names::{EntityName, EntityPath, Ident, ValueName};
//! use borzoi_print::tree::{
//!     Binding, BindingHead, Const, Expr, FileContents, ImplFile, LetBindings,
//!     ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, NamedModule,
//! };
//! use borzoi_print::vec::Vec1;
//! use borzoi_print::version::V11_0;
//! use borzoi_syntax_wire::v11::ParsedInput;
//!
//! fn generate(given: &Given) -> Result<ImplFile<V11_0>, Stop> {
//!     let tree = given.syntax_tree("source")?;
//!     let ParsedInput::ImplFile(file) = tree.root() else {
//!         return Err(Stop::Refuse("expected an implementation file".into()));
//!     };
//!     let count = file.modules().count() as u64;
//!     let head = BindingHead::Name {
//!         name: ValueName::Ident(Ident::new("sectionCount").unwrap()),
//!         access: None,
//!         is_mutable: false,
//!     };
//!     let value = Expr::Const(Const::UInt64(count));
//!     let binding = Binding::new(vec![], false, head, value).unwrap();
//!     let group = ModuleBindings::new(LetBindings::NonRec(Box::new(binding))).unwrap();
//!     let declarations = ModuleDecls::new(vec![ModuleDecl::Let(group)]).unwrap();
//!     let name = EntityName::new(Ident::new("Generated").unwrap()).unwrap();
//!     let contents = FileContents::NamedModule(NamedModule {
//!         doc: None,
//!         attributes: vec![],
//!         access: None,
//!         name: EntityPath(Vec1::new(name, vec![])),
//!         body: ModuleBody::NonRec(declarations),
//!     });
//!     // Or `ImplFile { nowarn, contents }`, to turn warnings off in the file.
//!     Ok(contents.into())
//! }
//!
//! pub fn step(input: &[u8]) -> Vec<u8> {
//!     borzoi_generator_author::step(input, generate)
//! }
//!
//! borzoi_generator_author::export!();
//! ```

use borzoi_generator::{Input, Language, Output, Request};
pub use borzoi_generator::{Table, Value};
use borzoi_print::tree::ImplFile;
use borzoi_print::version::Version;
use borzoi_syntax_wire::v11;

/// Why the generator returned without producing a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// Ask the host for the missing input and try again once it arrives.
    Ask(Request),
    /// End the run and show this message to the user.
    Refuse(String),
}

/// Use `?` on a `Result<T, String>` to turn its error into [`Stop::Refuse`].
impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Refuse(why)
    }
}

/// The project's parameters and the host's answers to all requests so far.
#[derive(Debug)]
pub struct Given {
    input: Input,
}

impl Given {
    /// Returns the parameters that the project supplied. If you don't recognise one
    /// of the keys, return an error that names it. The host can't tell that it's wrong.
    pub fn parameters(&self) -> &Table {
        &self.input.parameters
    }

    /// Returns the syntax tree of an input file parsed as F# 11.0.
    /// Pass the exact input name declared by the project. For example, if
    /// the manifest maps `source` to `Types.fs`, pass `"source"`.
    ///
    /// A later host can give you a file with newer syntax, and put a
    /// [`v11::Unsupported`] in its place. Refuse if it stands for something that you need.
    ///
    /// # Errors
    ///
    /// Returns [`Stop::Ask`] if the host hasn't supplied the tree yet, or
    /// [`Stop::Refuse`] if the generator can't decode the tree. Propagate
    /// either error with `?` so [`step`] can respond to the host.
    pub fn syntax_tree(&self, input: &str) -> Result<v11::File, Stop> {
        let request = Request::SyntaxTree {
            input: input.to_owned(),
            language: Language::V11_0,
        };
        match self.input.answers.get(&request) {
            None => Err(Stop::Ask(request)),
            Some(answer) => v11::File::read(answer)
                .map_err(|error| Stop::Refuse(format!("the syntax tree of {input:?}: {error}"))),
        }
    }

    /// Returns the contents of an input file, which can be of any kind. These
    /// are exactly the bytes on disk, so a text file may start with a byte-order
    /// mark, have Windows line endings, or not be UTF-8. If the input is another
    /// generated file, they are the text that was just generated for it.
    ///
    /// Pass the exact input name declared by the project. For example, if
    /// the manifest maps `schema` to `api.json`, pass `"schema"`.
    ///
    /// The host's limit is 64 MiB for one file. All the answers of a run are also
    /// in the generator's memory at once, and a WebAssembly generator has 256 MiB.
    /// [`step`] uses twice the size of the answers.
    ///
    /// # Errors
    ///
    /// Returns [`Stop::Ask`] if the host hasn't supplied the bytes yet.
    /// Propagate it with `?` so [`step`] can respond to the host.
    pub fn file_bytes(&self, input: &str) -> Result<&[u8], Stop> {
        let request = Request::FileBytes {
            input: input.to_owned(),
        };
        match self.input.answers.get(&request) {
            None => Err(Stop::Ask(request)),
            Some(answer) => Ok(answer),
        }
    }
}

/// Handles one call from the host and returns an encoded [`Output`].
/// If the bytes decode to an [`Input`], this calls `generate` once.
///
/// A generated file becomes [`Output::Done`]. If `generate` needs another
/// input, [`Stop::Ask`] becomes [`Output::Need`]. The host can then call
/// `step` again with the answer.
///
/// Returns [`Output::Refuse`] if the input can't be decoded, if `generate`
/// returns [`Stop::Refuse`] or if the generated tree exceeds
/// [`MAX_DEPTH`](borzoi_print_wire::MAX_DEPTH).
///
/// # Stack requirements
///
/// Provide at least [`STACK_BYTES`](borzoi_print_wire::STACK_BYTES) of stack.
/// Even when a tree exceeds the depth limit, Rust still has to drop it.
/// If that overflows the stack, a WebAssembly module traps and the host
/// reports the trap. A native process aborts.
pub fn step<V: Version>(
    input: &[u8],
    generate: impl FnOnce(&Given) -> Result<ImplFile<V>, Stop>,
) -> Vec<u8> {
    let given = Input::read(input).map_err(|error| Stop::Refuse(error.to_string()));
    let file = given.and_then(|input| generate(&Given { input }));
    let output = match file {
        Ok(file) => match borzoi_print_wire::write(&file) {
            Ok(file) => Output::Done(file),
            Err(borzoi_print_wire::TooDeep) => Output::Refuse(format!(
                "the generated file is nested deeper than {}",
                borzoi_print_wire::MAX_DEPTH
            )),
        },
        Err(Stop::Ask(request)) => Output::Need(request, Vec::new()),
        Err(Stop::Refuse(why)) => Output::Refuse(why),
    };
    output.write()
}

const _: () = assert!(
    borzoi_generator::VERSION == 1,
    "`export!` has to export the name of the protocol's new version"
);

/// Exports a generator for a WebAssembly host.
///
/// Invoke `borzoi_generator_author::export!()` in the module that defines
/// your `fn step(&[u8]) -> Vec<u8>`. On `wasm32`, this exports the functions
/// described in `docs/generator-protocol.md`: `allocate`, `step`, and one whose
/// name tells the host which version of the protocol the generator uses. On other
/// targets the macro expands to nothing.
#[macro_export]
macro_rules! export {
    () => {
        #[cfg(target_arch = "wasm32")]
        mod exports {
            /// The host only looks at this function's name, and never calls it.
            #[unsafe(no_mangle)]
            extern "C" fn doggerel_protocol_1() {}

            /// Allocates `len` bytes for the host to write the input into.
            /// Pass the returned pointer and the same length to [`step`].
            #[unsafe(no_mangle)]
            extern "C" fn allocate(len: usize) -> *mut u8 {
                let buffer: Box<[u8]> = vec![0; len].into_boxed_slice();
                Box::into_raw(buffer).cast()
            }

            /// Consumes the input buffer and runs one generator step. The
            /// high 32 bits of the result hold the output pointer and the
            /// low 32 bits hold the output length in bytes.
            ///
            /// # Safety
            ///
            /// Pass the pointer returned by [`allocate`] with the original
            /// length. The buffer must still be live and exclusively owned
            /// by the caller. This call takes ownership of it.
            #[unsafe(no_mangle)]
            unsafe extern "C" fn step(buffer: *mut u8, len: usize) -> u64 {
                let input = std::ptr::slice_from_raw_parts_mut(buffer, len);
                // SAFETY: The caller hands back the pointer and length
                // of the original box from `allocate`.
                let input = unsafe { Box::from_raw(input) };
                // The host copies the output before dropping this instance
                // of the module, so the bytes must outlive this call.
                let output = Box::leak(super::step(&input).into_boxed_slice());
                ((output.as_ptr() as u64) << 32) | output.len() as u64
            }
        }
    };
}
