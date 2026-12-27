//! What a source generator is written with, in Rust (WoofWare/borzoi#1744).
//!
//! A generator is a function from what it is [`Given`] to the file it generates, an
//! [`ImplFile`]. It reads straight down: asking for an input that the host has given
//! returns it, and asking for one that it has not is an error, [`Stop::Ask`], that `?`
//! passes on. [`step`] makes that the host's next request, and the host calls again from
//! the top with the answer.
//!
//! ```ignore
//! fn generate(given: &Given) -> Result<ImplFile<V11_0>, Stop> {
//!     let file = given.syntax_tree("Types.fs")?;
//!     /* ... */
//! }
//!
//! pub fn step(input: &[u8]) -> Vec<u8> {
//!     borzoi_generator_author::step(input, generate)
//! }
//!
//! borzoi_generator_author::export!(step);
//! ```
//!
//! [`syntax`] reads the names, types and attributes of a syntax tree as those of a file
//! to print.
//!
//! All of it needs a stack of [`STACK_BYTES`](borzoi_print_wire::STACK_BYTES) from its
//! caller, as the host's loop does.

pub mod syntax;

use borzoi_generator::{Input, Language, Output, Request};
use borzoi_print::tree::ImplFile;
use borzoi_print::version::Version;
use borzoi_syntax_wire::v11;

/// Why a generator gives no file yet, or none at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// It asked for this, which the host has not given.
    Ask(Request),
    /// It will not generate a file, for this reason.
    Refuse(String),
}

/// A reason is a refusal, so `?` on what [`syntax`] cannot read refuses.
impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Refuse(why)
    }
}

/// What the host has given a generator.
#[derive(Debug)]
pub struct Given {
    input: Input,
}

impl Given {
    /// The generator's parameters, as the project gives them.
    pub fn parameters(&self) -> &[u8] {
        &self.input.parameters
    }

    /// The syntax tree of the F# file that the project declares as `path`, read as F#
    /// 11.0, the latest version.
    ///
    /// # Errors
    ///
    /// [`Stop::Ask`], if the host has not given it.
    pub fn syntax_tree(&self, path: &str) -> Result<v11::File, Stop> {
        let request = Request::SyntaxTree {
            path: path.to_owned(),
            language: Language::V11_0,
        };
        match self.input.answers.get(&request) {
            None => Err(Stop::Ask(request)),
            Some(answer) => v11::File::read(answer)
                .map_err(|error| Stop::Refuse(format!("the syntax tree of {path:?}: {error}"))),
        }
    }
}

/// `generate` as the function that a host calls, from the bytes of an [`Input`] to those
/// of an [`Output`].
///
/// Bytes that are no input are refused, as is a file nested deeper than
/// [`MAX_DEPTH`](borzoi_print_wire::MAX_DEPTH), however deep that is. Such a file is leaked,
/// as dropping it would take stack for each level it has. The refusal ends the run, so a run
/// leaks one at most, and a module's memory goes with the call.
pub fn step<V: Version>(
    input: &[u8],
    generate: impl FnOnce(&Given) -> Result<ImplFile<V>, Stop>,
) -> Vec<u8> {
    let given = Input::read(input).map_err(|error| Stop::Refuse(error.to_string()));
    let file = given.and_then(|input| generate(&Given { input }));
    let output = match file {
        Ok(file) => match borzoi_print_wire::write(&file) {
            Ok(file) => Output::Done(file),
            Err(borzoi_print_wire::TooDeep) => {
                std::mem::forget(file);
                Output::Refuse(format!(
                    "the generated file is nested deeper than {}",
                    borzoi_print_wire::MAX_DEPTH
                ))
            }
        },
        Err(Stop::Ask(request)) => Output::Need(request, Vec::new()),
        Err(Stop::Refuse(why)) => Output::Refuse(why),
    };
    output.write()
}

/// Exports `$step`, a `fn(&[u8]) -> Vec<u8>`, as the generator that this crate is when it
/// is built as a WebAssembly module: the two functions that
/// `docs/generator-protocol.md` has a host call. In any other build this is nothing.
#[macro_export]
macro_rules! export {
    ($step:path) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            /// Somewhere to put `len` bytes, which `step` takes back.
            #[unsafe(no_mangle)]
            extern "C" fn allocate(len: usize) -> *mut u8 {
        let place: ::std::boxed::Box<[u8]> = ::std::vec![0; len].into_boxed_slice();
                ::std::boxed::Box::into_raw(place).cast()
            }

            /// The output for the input of `len` bytes at `at`: where it is, in the high
            /// half, and how long, in the low.
            ///
            /// # Safety
            ///
            /// `at` is what `allocate` gave for `len`, once.
            #[unsafe(export_name = "step")]
            unsafe extern "C" fn exported(at: *mut u8, len: usize) -> u64 {
                let input = ::std::ptr::slice_from_raw_parts_mut(at, len);
                // SAFETY: the box that `allocate` made, by this function's contract.
                let input = unsafe { ::std::boxed::Box::from_raw(input) };
                let step: fn(&[u8]) -> ::std::vec::Vec<u8> = $step;
                let output = ::std::boxed::Box::leak(step(&input).into_boxed_slice());
                ((output.as_ptr() as u64) << 32) | output.len() as u64
            }
        };
    };
}
