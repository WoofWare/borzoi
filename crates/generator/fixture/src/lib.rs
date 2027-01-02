//! A configurable source generator for testing the host.
//!
//! A test supplies a [`Plan`] that tells [`step`] which syntax trees and which
//! files' bytes to request from the host. The generator produces the same F# file
//! whether it makes all the requests at once or one at a time.
//!
//! The tests run [`step`] both natively and in WebAssembly and compare the
//! bytes returned by each call.

use borzoi_generator::{Input, Language, Output, Request, Table, Value};
use borzoi_print::tree::{Const, Expr, FileContents, ImplFile, ModuleDecl, ModuleDecls};
use borzoi_print::version::V9_0;

/// The requests a generator makes and how it uses the answers.
///
/// For example, suppose the generator needs the answers to four requests,
/// A, B, C and D. With `rounds = vec![1, 2]` and `again = false`, it requests
/// A first, then B and C together, then D. With `again = true`, the second
/// round includes A, B and C, and the third includes all four.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The requests to make, in order. They may repeat.
    pub asks: Vec<Request>,
    /// How many entries of [`Self::asks`] to take in each round. Supply a
    /// nonempty list of positive numbers. The generator repeats the sequence
    /// until it has covered every entry.
    pub rounds: Vec<usize>,
    /// If true, include all earlier requests in each round.
    pub again: bool,
    /// How many F# `lazy` expressions to wrap around each string in the file.
    pub nested: usize,
    /// An extra value to include in the generated file's first hash.
    pub rest: Value,
}

/// What a [`Plan`]'s line has in place of a language, for a request for a file's bytes.
const BYTES: &str = "bytes";

impl Plan {
    /// Encodes this plan for [`step`]. Pass the table as [`Input::parameters`].
    ///
    /// # Panics
    ///
    /// Panics if an input name contains `\n`.
    pub fn parameters(&self) -> Table {
        let numbers: Vec<_> = self.rounds.iter().map(usize::to_string).collect();
        let plan = format!("{}\n{}\n{}", numbers.join(" "), self.again, self.lines());
        let entries = [("plan", Value::Text(plan)), ("rest", self.rest.clone())];
        entries.map(|(key, value)| (key.to_owned(), value)).into()
    }

    /// Returns the bytes that [`step`] passes to [`file_of`] before the answers.
    /// They encode the nesting depth, the requests and the extra bytes in
    /// [`Self::rest`]. Changing `rounds` or `again` leaves these bytes unchanged.
    ///
    /// # Panics
    ///
    /// Panics if an input name contains `\n`.
    pub fn subject(&self) -> Vec<u8> {
        format!("{}\n{:?}", self.lines(), self.rest).into_bytes()
    }

    /// The number of nested expressions, and then a line for each request.
    fn lines(&self) -> String {
        let mut text = self.nested.to_string();
        for ask in &self.asks {
            let (kind, input) = match ask {
                Request::SyntaxTree { input, language } => (language.name(), input),
                Request::FileBytes { input } => (BYTES, input),
            };
            assert!(!input.contains('\n'), "{input:?} has a line break");
            text.push_str(&format!("\n{kind} {input}"));
        }
        text
    }

    fn from_parameters(parameters: &Table) -> Option<Plan> {
        let Value::Text(plan) = parameters.get("plan")? else {
            return None;
        };
        let mut lines = plan.split('\n');
        let rounds = lines.next()?.split(' ').map(|n| n.parse().ok());
        let rounds = rounds.collect::<Option<Vec<usize>>>()?;
        let again = lines.next()?.parse().ok()?;
        let nested = lines.next()?.parse().ok()?;
        let parse_request = |line: &str| {
            let (kind, input) = line.split_once(' ')?;
            let input = input.to_owned();
            if kind == BYTES {
                return Some(Request::FileBytes { input });
            }
            let language = Language::ALL.into_iter().find(|l| l.name() == kind)?;
            Some(Request::SyntaxTree { input, language })
        };
        Some(Plan {
            asks: lines.map(parse_request).collect::<Option<_>>()?,
            rounds,
            again,
            nested,
            rest: parameters.get("rest")?.clone(),
        })
    }
}

/// Runs one step of the test generator on an encoded [`Input`].
///
/// If any answers are missing, returns an encoded [`Output::Need`] with
/// every request in the first incomplete round. Otherwise returns an
/// encoded [`Output::Done`] with the file built from [`Plan::subject`] and
/// the answers in request order.
///
/// # Panics
///
/// Panics if the input or plan cannot be decoded, or if the file nests
/// deeper than [`borzoi_print_wire::MAX_DEPTH`] levels.
pub fn step(input: &[u8]) -> Vec<u8> {
    let input = Input::read(input).expect("the host must supply a valid Input");
    let plan = Plan::from_parameters(&input.parameters).expect("expected an encoded plan");
    // Each call starts from the same plan. The answers tell us which
    // rounds we can skip, even if a request appears more than once.
    let mut end = 0;
    for size in plan.rounds.iter().cycle() {
        let start = if plan.again { 0 } else { end };
        if end == plan.asks.len() {
            break;
        }
        end = (end + size).min(plan.asks.len());
        let round = &plan.asks[start..end];
        if round
            .iter()
            .any(|request| !input.answers.contains_key(request))
        {
            return Output::Need(round[0].clone(), round[1..].to_vec()).write();
        }
    }
    let answers = plan
        .asks
        .iter()
        .map(|request| input.answers[request].as_slice());
    let subject = plan.subject();
    let parts = [subject.as_slice()].into_iter().chain(answers);
    let file = file_of(parts, plan.nested);
    Output::Done(borzoi_print_wire::write(&file).expect("file exceeds the depth limit")).write()
}

/// Builds an F# 9 implementation file with one expression per byte slice
/// in `parts`, in order. Each expression contains a string with the slice's
/// length in bytes and its hexadecimal hash, separated by a space.
/// Each string sits inside `nested` layers of `lazy` expressions.
pub fn file_of<'a>(parts: impl IntoIterator<Item = &'a [u8]>, nested: usize) -> ImplFile<V9_0> {
    let decl = |part: &[u8]| {
        let hash = part.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        let text = Expr::Const(Const::String(format!("{} {hash:x}", part.len())));
        ModuleDecl::Expr((0..nested).fold(text, |inner, _| Expr::Lazy(Box::new(inner))))
    };
    let decls = parts.into_iter().map(decl).collect();
    ImplFile::from(FileContents::AnonModule(
        ModuleDecls::new(decls).expect("expressions bind no names"),
    ))
}

borzoi_generator_author::export!();
