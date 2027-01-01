//! Run a generator and answer its requests using the project's inputs.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::iter::once;
use std::ops::Range;

use borzoi_cst::directives::PreprocError;
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseDiagnostic, ParseOptions, parse_with_options};
use borzoi_print_wire::File;
use borzoi_syntax_wire::WriteError;

use crate::{Input, Language, Output, ReadError, Request, Stopped, Table, skipped_directive};

/// Maximum number of calls to a generator in one [`run`]. A generator that
/// needs several files can request them all in one call.
pub const MAX_ROUNDS: usize = 1024;

/// Maximum size in bytes of an input file, whether a generator asks for its
/// syntax tree or its bytes. This leaves room for the answer in the memory of a
/// WebAssembly generator, which has [`MAX_MEMORY`](crate::MAX_MEMORY).
pub const MAX_INPUT_BYTES: usize = 64 << 20;

/// Maximum size in bytes of a line in a file whose syntax tree a generator asks for,
/// without its line break. F# files a doc comment under a position that has 22 bits for
/// the column. On a longer line those columns start again from zero, so F# can attach one
/// comment to two declarations, where our tree has it on one.
pub const MAX_LINE_BYTES: usize = (1 << 22) - 1;

/// The conditional compilation symbol F# defines when compiling a source file.
pub const COMPILED: &str = "COMPILED";

/// The files and conditional compilation settings a project supplies for one output.
#[derive(Debug, Clone, Default)]
pub struct Declared {
    /// Maps each input name to its file contents. The host looks up names
    /// exactly as the generator supplies them and never sends it the file paths.
    pub files: BTreeMap<String, InputFile>,
    /// Set each symbol to `true` if defined or `false` if undefined.
    /// For example, if an input tests `#if DEBUG`, omitting `DEBUG` causes
    /// [`Refusal::Unassigned`]. Setting it to `false` selects the branch for
    /// an undefined symbol. The host always defines [`COMPILED`].
    pub symbols: BTreeMap<String, bool>,
}

/// A file that a generator can request. It doesn't have to be F#, or even text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputFile {
    /// The complete contents of the file. The host only decodes them if the
    /// generator requests the file's syntax tree.
    pub contents: Vec<u8>,
    /// If this is an F# file, whether it is an implementation or a signature.
    /// If this is `None`, the file has no syntax tree, and a request for it
    /// causes [`Refusal::NotFSharp`].
    pub kind: Option<FileKind>,
}

/// The reason [`run`] couldn't produce a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The generator returned [`Output::Refuse`] with this explanation.
    Generator(String),
    /// The generator stopped before returning a message.
    Stopped(Stopped),
    /// The host couldn't decode the generator's response as an [`Output`].
    Malformed(ReadError),
    /// The generator requested an input with no matching name in [`Declared::files`].
    Undeclared(String),
    /// The named input exceeds [`MAX_INPUT_BYTES`].
    TooLong(String),
    /// The generator requested the syntax tree of the named input, which has a line that
    /// exceeds [`MAX_LINE_BYTES`].
    LineTooLong {
        /// The name of the input containing the line.
        input: String,
        /// The number of the first such line, counting from 1.
        line: usize,
    },
    /// The generator requested the syntax tree of the named input, which isn't an F# file.
    NotFSharp(String),
    /// The generator requested the syntax tree of the named input, which isn't UTF-8.
    NotUtf8(String),
    /// A conditional directive tested one or more symbols missing from
    /// [`Declared::symbols`].
    Unassigned {
        /// The name of the input containing the directive.
        input: String,
        /// The missing symbols, sorted by name.
        symbols: Vec<String>,
    },
    /// The generator requested the syntax tree of an input with a directive that F#'s
    /// lexer skips and ours doesn't.
    SkippedDirective {
        /// The name of the input containing the directive.
        input: String,
        /// The `#` and the word after it, such as `#light`.
        text: String,
        /// The byte range of `text` in the input.
        range: Range<usize>,
    },
    /// The host couldn't parse an input using the requested version of F#.
    Unparsed {
        /// The name of the input that failed to parse.
        input: String,
        /// The F# version the generator requested.
        language: Language,
        /// Diagnostics for this input.
        errors: SyntaxErrors,
    },
    /// The generator requested only answers it already had.
    NothingNew,
    /// The generator still needed answers on the last of [`MAX_ROUNDS`] calls.
    TooManyRounds,
    /// The generator returned [`Output::Done`], but `borzoi-print-wire`
    /// couldn't decode or validate the generated file.
    File(borzoi_print_wire::ReadError),
}

/// Diagnostics for an input that failed to parse. In [`Refusal::Unparsed`],
/// at least one of the two lists contains an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxErrors {
    /// Preprocessor and lexer errors with their byte ranges in the input.
    pub preprocessor: Vec<(PreprocError, Range<usize>)>,
    /// Errors reported by the parser.
    pub parser: Vec<ParseDiagnostic>,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Generator(why) => write!(f, "the generator refuses: {why}"),
            Refusal::Stopped(why) => write!(f, "the generator was stopped: {why}"),
            Refusal::Malformed(error) => write!(f, "the generator's answer: {error}"),
            Refusal::Undeclared(input) => write!(
                f,
                "the generator requested {input:?}, but the project did not declare this input \
                 for the output"
            ),
            Refusal::TooLong(input) => {
                write!(
                    f,
                    "the input {input:?} is longer than {MAX_INPUT_BYTES} bytes"
                )
            }
            Refusal::LineTooLong { input, line } => write!(
                f,
                "line {line} of the input {input:?} is longer than {MAX_LINE_BYTES} bytes"
            ),
            Refusal::NotFSharp(input) => write!(
                f,
                "the generator requested the syntax tree of {input:?}, which is not an F# file"
            ),
            Refusal::NotUtf8(input) => write!(
                f,
                "the generator requested the syntax tree of {input:?}, which is not UTF-8"
            ),
            Refusal::Unassigned { input, symbols } => write!(
                f,
                "the input {input:?} asks whether {} defined, and the project does not say",
                match symbols.as_slice() {
                    [symbol] => format!("{symbol} is"),
                    symbols => format!("{} are", symbols.join(", ")),
                }
            ),
            Refusal::SkippedDirective { input, text, range } => write!(
                f,
                "the input {input:?} has the directive `{text}` at byte {}. doggerel can't read \
                 a file with that directive yet",
                range.start
            ),
            Refusal::Unparsed {
                input,
                language,
                errors,
            } => {
                write!(f, "the input {input:?} is not F# {}: ", language.name())?;
                match (errors.parser.first(), errors.preprocessor.first()) {
                    (Some(error), _) => {
                        write!(f, "{}, at byte {}", error.message, error.span.start)
                    }
                    (None, Some((error, span))) => write!(f, "{error:?}, at byte {}", span.start),
                    (None, None) => write!(f, "no diagnostic available"),
                }
            }
            Refusal::NothingNew => {
                write!(
                    f,
                    "the generator repeated requests the host already answered"
                )
            }
            Refusal::TooManyRounds => write!(
                f,
                "the generator still needs input after {MAX_ROUNDS} calls. \
                 Try requesting several files at once"
            ),
            Refusal::File(error) => write!(f, "the generated file: {error}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Calls a generator until it returns a file or the run fails.
///
/// Supply a `step` function that reads an encoded [`Input`] and returns an
/// encoded [`Output`]. For a WebAssembly generator, pass
/// `|input| module.step(input)` (see [`Module::step`](crate::Module::step)).
/// [`MAX_ROUNDS`] limits the number of calls. The host can't interrupt
/// a native `step` that loops forever.
///
/// The host answers requests using only `declared`, without opening any
/// files. On each call the generator receives the same `parameters` and
/// all the answers so far. The host validates the generated syntax tree
/// before returning it.
///
/// Provide at least [`STACK_BYTES`](borzoi_print_wire::STACK_BYTES) of stack
/// space to run the generator and to use or drop the returned file.
///
/// # Errors
///
/// Returns the first [`Refusal`]. The host answers requests in the order
/// the generator made them. On the final allowed call, any further request
/// results in [`Refusal::TooManyRounds`] before the host tries to answer it.
pub fn run(
    mut step: impl FnMut(&[u8]) -> Result<Vec<u8>, Stopped>,
    parameters: Table,
    declared: &Declared,
) -> Result<File, Refusal> {
    let mut input = Input {
        parameters,
        answers: BTreeMap::new(),
    };
    let mut calls = 0;
    loop {
        calls += 1;
        let output = step(&input.write()).map_err(Refusal::Stopped)?;
        match Output::read(&output).map_err(Refusal::Malformed)? {
            Output::Done(file) => return borzoi_print_wire::read(&file).map_err(Refusal::File),
            Output::Refuse(why) => return Err(Refusal::Generator(why)),
            Output::Need(..) if calls == MAX_ROUNDS => return Err(Refusal::TooManyRounds),
            Output::Need(first, rest) => {
                let previous_answer_count = input.answers.len();
                for request in once(first).chain(rest) {
                    if let Entry::Vacant(entry) = input.answers.entry(request) {
                        let answer = declared.answer(entry.key())?;
                        entry.insert(answer);
                    }
                }
                // Calling a deterministic generator with the same input would
                // just repeat these requests.
                if input.answers.len() == previous_answer_count {
                    return Err(Refusal::NothingNew);
                }
            }
        }
    }
}

impl Declared {
    fn file(&self, input: &str) -> Result<&InputFile, Refusal> {
        match self.files.get(input) {
            None => Err(Refusal::Undeclared(input.to_owned())),
            Some(file) if file.contents.len() > MAX_INPUT_BYTES => {
                Err(Refusal::TooLong(input.to_owned()))
            }
            Some(file) => Ok(file),
        }
    }

    fn answer(&self, request: &Request) -> Result<Vec<u8>, Refusal> {
        match request {
            Request::FileBytes { input } => Ok(self.file(input)?.contents.clone()),
            Request::SyntaxTree { input, language } => {
                // The parser uses 32-bit counts for bytes and tree elements.
                // The limit on a file's size leaves room for about 64 elements per byte.
                let file = self.file(input)?;
                let kind = file.kind.ok_or_else(|| Refusal::NotFSharp(input.clone()))?;
                let text = std::str::from_utf8(&file.contents)
                    .map_err(|_| Refusal::NotUtf8(input.clone()))?;
                let is_too_long = |line: &str| line.len() > MAX_LINE_BYTES;
                if let Some(before) = text.lines().position(is_too_long) {
                    return Err(Refusal::LineTooLong {
                        input: input.clone(),
                        line: before + 1,
                    });
                }
                let defined = self.symbols.iter().filter(|(_, defined)| **defined);
                let mut defined: HashSet<String> = defined.map(|(name, _)| name.clone()).collect();
                defined.insert(COMPILED.to_owned());
                let options = ParseOptions {
                    file_kind: kind,
                    symbols: &defined,
                    lang: parser_version(*language),
                };
                let parse = parse_with_options(text, options);
                // Only symbols the preprocessor actually tested can affect
                // this tree. Check them before returning any syntax errors,
                // since a missing definition could change which branch we parsed.
                let queried = parse.preprocessor.queried_symbols.iter();
                let unassigned = queried
                    .filter(|name| *name != COMPILED && !self.symbols.contains_key(*name))
                    .cloned()
                    .collect::<Vec<_>>();
                if !unassigned.is_empty() {
                    return Err(Refusal::Unassigned {
                        input: input.clone(),
                        symbols: unassigned,
                    });
                }
                // Ask this before whether there are errors. The directive can be why there
                // are, and then this says more.
                if let Some(range) = skipped_directive(&parse.root) {
                    return Err(Refusal::SkippedDirective {
                        input: input.clone(),
                        text: text[range.clone()].to_owned(),
                        range,
                    });
                }
                borzoi_syntax_wire::write(&parse).map_err(|error| match error {
                    WriteError::HasErrors => Refusal::Unparsed {
                        input: input.clone(),
                        language: *language,
                        errors: SyntaxErrors {
                            preprocessor: parse.preprocessor.errors,
                            parser: parse.errors,
                        },
                    },
                    WriteError::NoFacade(version) => {
                        unreachable!("missing syntax tree API for supported F# version {version}")
                    }
                })
            }
        }
    }
}

fn parser_version(language: Language) -> LanguageVersion {
    match language {
        Language::V4_6 => LanguageVersion::V4_6,
        Language::V4_7 => LanguageVersion::V4_7,
        Language::V5_0 => LanguageVersion::V5_0,
        Language::V6_0 => LanguageVersion::V6_0,
        Language::V7_0 => LanguageVersion::V7_0,
        Language::V8_0 => LanguageVersion::V8_0,
        Language::V9_0 => LanguageVersion::V9_0,
        Language::V10_0 => LanguageVersion::V10_0,
        Language::V11_0 => LanguageVersion::V11_0,
    }
}
