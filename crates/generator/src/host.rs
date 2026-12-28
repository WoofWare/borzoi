//! Running a generator: the loop that answers what it asks for.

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

use crate::{Input, Language, Output, ReadError, Request, Stopped, Table};

/// The most times [`run`] calls a generator. A call is needed for each time that
/// what a generator asks for depends on an answer, or, of one that asks for one
/// thing at a time, for each thing. So this is far above the number of files that
/// one output is made from.
pub const MAX_ROUNDS: usize = 1024;

/// The longest file whose syntax tree is given, in bytes. The parser counts both the
/// bytes of a file and the elements of its tree in 32 bits, and panics past that; this
/// leaves 64 elements for each byte.
pub const MAX_SOURCE_BYTES: usize = 64 << 20;

/// The symbol that F# defines in every file that it compiles, and not in a script.
pub const COMPILED: &str = "COMPILED";

/// What the project declares that an output may be made from.
#[derive(Debug, Clone, Default)]
pub struct Declared {
    /// The files, each by the name that the generator has for it. A generator sees no
    /// path: which file it is, the project says.
    pub files: BTreeMap<String, SourceFile>,
    /// Whether each conditional compilation symbol is defined. A file that asks about one
    /// that is not here is refused ([`Refusal::Unassigned`]), and not read as if it were
    /// undefined. [`COMPILED`] is defined, whatever this says of it.
    pub symbols: BTreeMap<String, bool>,
}

/// An F# file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// What it holds.
    pub text: String,
    /// Whether it is an implementation or a signature.
    pub kind: FileKind,
}

/// Why a run gives no file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The generator's own reason.
    Generator(String),
    /// A call of the generator gave nothing.
    Stopped(Stopped),
    /// What the generator gave is no [`Output`]: for one, a request of a kind that
    /// is not known here.
    Malformed(ReadError),
    /// It asked for an input that the project does not declare, by this name.
    Undeclared(String),
    /// It asked for the syntax tree of a file longer than [`MAX_SOURCE_BYTES`], this one.
    TooLong(String),
    /// It asked for the syntax tree of an input that depends on whether `symbols`
    /// are defined, which the project does not say. There is one at least.
    Unassigned {
        /// The input.
        input: String,
        /// The symbols, in order.
        symbols: Vec<String>,
    },
    /// It asked for the syntax tree of a file that is not F# of the version it named.
    Unparsed {
        /// The input.
        input: String,
        /// The version.
        language: Language,
        /// What is wrong with it.
        errors: SyntaxErrors,
    },
    /// All that it asked for it had been given, and so would ask for again.
    NothingNew,
    /// It asked for more, whatever it was, at the last of [`MAX_ROUNDS`] calls.
    TooManyRounds,
    /// What it gave as the file is no tree of `borzoi-print`.
    File(borzoi_print_wire::ReadError),
}

/// The errors of a parse. There is one at least, of one kind or the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxErrors {
    /// The preprocessor's, and the lexer's.
    pub preprocessor: Vec<(PreprocError, Range<usize>)>,
    /// The parser's.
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
                "the generator asks for an input {input:?}, which the project does not declare for \
                 this output"
            ),
            Refusal::TooLong(input) => {
                write!(
                    f,
                    "the input {input:?} is longer than {MAX_SOURCE_BYTES} bytes"
                )
            }
            Refusal::Unassigned { input, symbols } => write!(
                f,
                "the input {input:?} asks whether {} defined, and the project does not say",
                match symbols.as_slice() {
                    [symbol] => format!("{symbol} is"),
                    symbols => format!("{} are", symbols.join(", ")),
                }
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
                    (None, None) => write!(f, "no error is given"),
                }
            }
            Refusal::NothingNew => {
                write!(f, "the generator asks only for what it has been given")
            }
            Refusal::TooManyRounds => write!(
                f,
                "the generator is not finished after {MAX_ROUNDS} calls; one that needs many \
                 files asks for them together"
            ),
            Refusal::File(error) => write!(f, "the generated file: {error}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Runs `step`, a generator as a function from the bytes of an [`Input`] to those of
/// an [`Output`], until it gives a file or refuses, or is refused. That is
/// [`Module::step`](crate::Module::step), for one that is a WebAssembly module.
///
/// The answers it is given are made from `declared` and nothing else: this opens no
/// file. The file it gives is one that `borzoi-print`'s constructors take.
///
/// This needs a stack of [`STACK_BYTES`](borzoi_print_wire::STACK_BYTES) from its
/// caller, and so does whatever is done with the file, dropping it included.
///
/// # Errors
///
/// If there is no file, for the first reason met. The requests of one call are
/// answered in their order.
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
                let had = input.answers.len();
                for request in once(first).chain(rest) {
                    if let Entry::Vacant(entry) = input.answers.entry(request) {
                        let answer = declared.answer(entry.key())?;
                        entry.insert(answer);
                    }
                }
                if input.answers.len() == had {
                    return Err(Refusal::NothingNew);
                }
            }
        }
    }
}

impl Declared {
    fn answer(&self, request: &Request) -> Result<Vec<u8>, Refusal> {
        match request {
            Request::SyntaxTree { input, language } => {
                let file = self.files.get(input);
                let file = file.ok_or_else(|| Refusal::Undeclared(input.clone()))?;
                if file.text.len() > MAX_SOURCE_BYTES {
                    return Err(Refusal::TooLong(input.clone()));
                }
                let defined = self.symbols.iter().filter(|(_, defined)| **defined);
                let mut defined: HashSet<String> = defined.map(|(name, _)| name.clone()).collect();
                defined.insert(COMPILED.to_owned());
                let options = ParseOptions {
                    file_kind: file.kind,
                    symbols: &defined,
                    lang: version_of(*language),
                };
                let parse = parse_with_options(&file.text, options);
                // The tree depends on the symbols through these alone.
                let asked = parse.preprocessor.queried_symbols.iter();
                let unassigned = asked
                    .filter(|name| *name != COMPILED && !self.symbols.contains_key(*name))
                    .cloned()
                    .collect::<Vec<_>>();
                if !unassigned.is_empty() {
                    return Err(Refusal::Unassigned {
                        input: input.clone(),
                        symbols: unassigned,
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
                        unreachable!("a `Language` has a published facade, and {version} has none")
                    }
                })
            }
        }
    }
}

fn version_of(language: Language) -> LanguageVersion {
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
