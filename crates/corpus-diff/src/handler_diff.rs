//! The **handler-level** differential: the real request handlers, asked as an
//! LSP client asks them, graded against FCS.
//!
//! [`crate::compare_project_uses`] grades what the LSP's serving rule
//! ([`borzoi::handlers::served_resolution_with_range`]) answers at a byte
//! offset. That rule sits below the handlers, so it cannot see what the
//! handlers do around it: turn a `(line, UTF-16 column)` position into a byte,
//! choose a resolution, render a range back, pick the URI a location names,
//! decide what a hover says. This module drives the server over the protocol
//! ([`crate::lsp_client`]) and reads its JSON answers back, with positions
//! converted by an independent implementation ([`crate::utf16`]), so a defect
//! in any of those steps is a wrong answer here.
//!
//! # What is asked
//!
//! For an oracle record the comparator graded (a match or a deferral), the
//! client asks `textDocument/definition`, `textDocument/hover` and
//! `textDocument/references` at the start of the use's first, middle and last
//! character. A probe is skipped where another record no longer than this one
//! also contains its byte — the oracle then has two answers for one cursor —
//! which is the comparator's ownership rule applied at each probe rather than
//! only at the last byte.
//!
//! Every record the comparator matched in the project is asked
//! go-to-definition at its last character, which is cheap. Everything else is
//! asked of a deterministic sample of records ([`SAMPLE_STRIDE`], [`sample`]):
//! a hover, or a definition the resolver declined, costs the server a
//! whole-file inference today, and asking every record everything would take
//! the better part of an hour on the pinned corpus.
//!
//! # What must hold
//!
//! Hard — a violation is a [`HandlerDivergence`], and the run fails:
//!
//! - **definition**: a location is FCS's declaration exactly — in the file
//!   under the URI the client opened it by, at the declaration's byte range; a
//!   referenced-assembly symbol is never located in a project source, and a
//!   project symbol never outside one.
//! - **hover**: its range contains the cursor. A hover describing a symbol
//!   names FCS's symbol by name and kind. An assembly member must give its
//!   parent in the paragraph after the head. For any assembly symbol a parent
//!   there must agree with FCS's full name when available. A project hover
//!   range ends where FCS's use ends. A type it shows for a project value is
//!   FCS's type for it ([`hover_type`]) and so is the one at the declaration of an
//!   earlier file's value whose use shows none. A comparable project is never
//!   served the degraded single-file note.
//! - **references**: every location is a use of the same symbol according to
//!   FCS — ending where FCS's use ends and within it, since FCS spans `A.b`
//!   from `A` where the handler marks `b` — and no location twice. A refusal
//!   with `RequestFailed` is a decline (`grade_error`); every other protocol
//!   error, and any error to definition or hover, is a divergence. Asked with
//!   the declaration, a list holds the target's own range, so `null` or an
//!   empty list is a divergence too: the server refuses where it has none.
//! - **the comparator's word**: where the comparator matched a record in the
//!   project, go-to-definition at its last character serves that match. If it
//!   did not, the comparator would be grading an answer no user is shown.
//! - Every location has a URI and an ordered range. In a source the client
//!   opened, each endpoint also names a byte of that source.
//!
//! Recorded — in the exact manifest, so every movement is visible: per file
//! and copy, how many records were chosen to be asked everything
//! ([`Selected`]); and, item by item, every probe whose answer is not the one
//! the comparator's verdict implies ([`consistent`]): a handler declining where the comparator matched,
//! answering where it declined, or answering a references request for a symbol
//! with a different set of (correct) uses than it gave for the same symbol
//! from another of its uses. A use in the perturbed run's appended code has no
//! comparator verdict, so every probe of one that is not answered is listed.
//! And for every hover, what it showed of its symbol's type
//! ([`hover_type::TypeVerdict`]), listed record by record where it is not what
//! its kind of symbol is expected to show — so a type a hover stops showing
//! moves a line. Answers are not counted: a consistent probe's answer follows
//! from its record's verdict, and a count would move with every probe in the
//! file.
//!
//! The second and third are what the handlers' **single-file fallback** looks
//! like from outside. Go-to-definition and hover resolve a signature item of
//! a project on its own, since the project's folds leave one inert, and
//! find-references resolves the cursor's file on its own wherever the folds
//! serve nothing at the cursor (neither the resolver nor inference recorded
//! anything); and that analysis can answer a cursor the project's resolver
//! did not — so the comparator, which grades the project's answer, says
//! "declined" where the user is shown a target. Those answers are graded here
//! against FCS like any other, and they are right on the pinned corpus; but a
//! references answer from such a cursor names the uses the *single-file*
//! resolution found, not the project's, so it differs from the answer at
//! another use of the same symbol.
//!
//! # The perturbed run
//!
//! The same questions are asked again of a copy of the project with non-ASCII
//! text substituted into comments and strings and a module of non-ASCII names
//! appended to each implementation file ([`crate::perturb`]). FCS type-checks
//! the copy, and three more things must hold:
//!
//! - **Inertness.** FCS's records on the copy are its records on the original,
//!   each at its mapped place with its declaration mapped, plus the appended
//!   code's. Otherwise the edits changed meaning, and the next check would not
//!   be a metamorphic one.
//! - **Invariance.** The substitutions keep every LSP position where it was,
//!   so at every probe of an original record the server must send the
//!   *identical* answer it sent for the original text. A server that counts
//!   bytes or characters rather than UTF-16 units answers differently.
//! - Everything above, against FCS's answer on the copy — the only oracle the
//!   appended code has.
//!
//! The perturbed run asks every record on a line with a substitution before it
//! (or whose declaration is on one), and every use in the appended code. A
//! record anywhere else has the same bytes before it on its line in both
//! copies, so asking it again would test nothing the plain run did not.
//!
//! Why FCS on the copy, rather than the metamorphic relation alone: invariance
//! is only evidence if the copy means what the original means, and that is a
//! claim about F#'s lexer, not about this module. The perturbation is chosen by
//! *our* lexer's idea of where comments and strings are; if it were wrong, the
//! copy would differ in meaning, and both servers' answers might move together
//! or apart for reasons that are not a position bug. Inertness asks the
//! compiler.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi::uri::UriExt as _;
use serde_json::{Value, json};

use crate::lsp_client::{LspClient, ServerError, file_uri};
use crate::perturb::Perturbed;
use crate::utf16::{line_starts, offset_of, position_of};
use crate::{
    AnswerSurface, Comparison, DeclSite, FileUses, Graded, ItemOutcome, ProjectUse, UseDecl,
    path_key,
};

pub mod hover_type;

pub use hover_type::{
    HoverType, HoverTypeCensus, SymbolClass, TypeVerdict, ValueLabel, Withheld, parse_canonical,
};

/// One record in this many is asked everything; the rest only what is cheap.
/// See the module docs. Whether a record is sampled is a function of its own
/// offsets, so the sample is the same on every host.
pub const SAMPLE_STRIDE: NonZeroUsize = NonZeroUsize::new(7).expect("non-zero");

/// Which copy of the project a probe asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Variant {
    Plain,
    Perturbed,
}

impl Variant {
    pub fn label(self) -> &'static str {
        match self {
            Variant::Plain => "plain",
            Variant::Perturbed => "perturbed",
        }
    }
}

/// Where in a use a probe asks: the start of its first, middle or last
/// character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Probe {
    First,
    Middle,
    Last,
}

impl Probe {
    const ALL: [Probe; 3] = [Probe::First, Probe::Middle, Probe::Last];

    pub fn label(self) -> &'static str {
        match self {
            Probe::First => "first",
            Probe::Middle => "middle",
            Probe::Last => "last",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Handler {
    Definition,
    Hover,
    References,
}

impl Handler {
    const ALL: [Handler; 3] = [Handler::Definition, Handler::Hover, Handler::References];

    pub fn label(self) -> &'static str {
        match self {
            Handler::Definition => "definition",
            Handler::Hover => "hover",
            Handler::References => "references",
        }
    }

    fn method(self) -> &'static str {
        match self {
            Handler::Definition => "textDocument/definition",
            Handler::Hover => "textDocument/hover",
            Handler::References => "textDocument/references",
        }
    }
}

/// What the comparator said about the record a probe asks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expectation {
    /// The comparator matched the served answer against the oracle.
    Served(Graded, AnswerSurface),
    /// The comparator found the LSP serving no claim.
    Declined(Graded),
    /// No comparator verdict: a use in the perturbed run's appended code,
    /// declared in the project or in a referenced assembly.
    Fresh(Graded),
}

impl Expectation {
    pub fn label(self) -> String {
        let graded = |g: Graded| match g {
            Graded::Project => "project",
            Graded::Assembly => "assembly",
        };
        match self {
            Expectation::Served(g, surface) => format!(
                "served-{}{}",
                graded(g),
                match surface {
                    AnswerSurface::Resolver => "",
                    AnswerSurface::Attribute => "-attribute",
                    AnswerSurface::Member => "-member",
                }
            ),
            Expectation::Declined(g) => format!("declined-{}", graded(g)),
            Expectation::Fresh(g) => format!("fresh-{}", graded(g)),
        }
    }
}

/// What a probe's answer came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Nothing: definition's `null` or empty list, hover's `null`, or a
    /// references request refused with `RequestFailed` (`grade_error`).
    Declined,
    /// definition: FCS's declaration.
    Located,
    /// definition: a place outside the project, for a referenced-assembly
    /// symbol (its PDB source or SourceLink URL), which FCS does not locate.
    LocatedElsewhere,
    /// hover: a description naming FCS's symbol.
    Described,
    /// hover: a referenced-assembly description whose head this module does not
    /// read, so only its range was checked.
    DescribedUnread,
    /// hover: "No definition available", with the reason.
    Explained,
    /// hover: something that describes no symbol, such as an expression's type.
    Other,
    /// references: a non-empty answer, every location confirmed by FCS.
    Referenced,
    /// references: as [`Self::Referenced`], but a different answer from the
    /// one an earlier probe got for the same symbol.
    ReferencedDifferently,
    /// A wrong answer; its detail is a [`HandlerDivergence`].
    Wrong,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Declined => "declined",
            Outcome::Located => "located",
            Outcome::LocatedElsewhere => "located-elsewhere",
            Outcome::Described => "described",
            Outcome::DescribedUnread => "described-unread",
            Outcome::Explained => "explained",
            Outcome::Other => "other",
            Outcome::Referenced => "referenced",
            Outcome::ReferencedDifferently => "referenced-differently",
            Outcome::Wrong => "wrong",
        }
    }
}

/// The one outcome the comparator's verdict on a record implies the handler
/// gives there. Every other outcome is listed in the manifest probe by probe.
///
/// One outcome, not a set: where two outcomes were both "as expected", two
/// records could trade them and leave every count the same, so a lost answer
/// would pass the exact gate offset by a gained one. With one expected outcome,
/// any trade moves a listed line.
pub fn expected_outcome(handler: Handler, expectation: Expectation) -> Outcome {
    use Outcome as O;
    let answered = |graded| match (handler, graded) {
        (Handler::Definition, Graded::Project) => O::Located,
        // Answered when its PDB maps it; a referenced-assembly symbol without
        // one is declined, and listed.
        (Handler::Definition, Graded::Assembly) => O::LocatedElsewhere,
        (Handler::Hover, _) => O::Described,
        (Handler::References, _) => O::Referenced,
    };
    match expectation {
        Expectation::Served(graded, _) | Expectation::Fresh(graded) => answered(graded),
        Expectation::Declined(_) => match handler {
            Handler::Hover => O::Explained,
            Handler::Definition | Handler::References => O::Declined,
        },
    }
}

/// Whether `outcome` is [`expected_outcome`].
pub fn consistent(handler: Handler, expectation: Expectation, outcome: Outcome) -> bool {
    outcome == expected_outcome(handler, expectation)
}

/// One probe and what it came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeItem {
    pub variant: Variant,
    /// The source the record is in, as the loaded project spells it.
    pub file: PathBuf,
    /// The record's range in the probed copy's text.
    pub range: (usize, usize),
    pub name: String,
    pub handler: Handler,
    pub probe: Probe,
    pub expectation: Expectation,
    pub outcome: Outcome,
    /// For a hover, what it showed of the symbol's type ([`hover_type`]).
    pub hover_type: Option<HoverType>,
}

/// A wrong answer from a handler, or a perturbed copy that is not a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerDivergence {
    pub variant: Variant,
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    /// The request, where one was asked.
    pub asked: Option<(Handler, Probe)>,
    pub detail: String,
}

impl HandlerDivergence {
    pub fn render(&self) -> String {
        let asked = match self.asked {
            Some((handler, probe)) => format!(" {} at {}", handler.label(), probe.label()),
            None => String::new(),
        };
        format!(
            "handler divergence ({}{asked}): {}:{}..{} {:?}: {}",
            self.variant.label(),
            self.file.display(),
            self.range.0,
            self.range.1,
            self.name,
            self.detail
        )
    }
}

/// Why the perturbed run of a project did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PerturbedSkip {
    /// FCS could not be asked about the copy, or its answer was unreadable.
    Fcs(String),
    /// FCS type-checked the copy with errors, so it is not a copy with the
    /// original's meaning: each error, once.
    FcsErrors(Vec<PerturbedError>),
}

/// One error FCS reported checking a perturbed copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PerturbedError {
    /// In `file`, at one-based `col` of `line`.
    Located {
        file: PathBuf,
        line: u32,
        col: u32,
        number: i32,
    },
    /// In no file (`crate::FcsDiagnostic::in_no_file`).
    InNoFile { number: i32 },
}

/// The handler differential's verdict on one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandlerReport {
    pub probes: Vec<ProbeItem>,
    pub divergences: Vec<HandlerDivergence>,
    /// Set when the perturbed run could not be made.
    pub perturbed_skip: Option<PerturbedSkip>,
    /// The perturbed copy's texts, which its probes' ranges index.
    pub perturbed_texts: Vec<Arc<str>>,
    /// Sources the server answers as another project's, so not probed.
    pub owned_elsewhere: Vec<PathBuf>,
    /// Per probed source, how many of its gradable oracle records each copy
    /// asks everything of by a rule that reads only the oracle and the text.
    pub selected: BTreeMap<PathBuf, Selected>,
}

/// How many of one source's gradable oracle records each copy asks
/// everything of, by the rules that read only the oracle and the text: the
/// plain copy's [`sample`], and the perturbed copy's records on a line with a
/// substitution plus its appended code's. Counted whether or not the
/// comparator graded the record. These are the manifest's pin on what was
/// asked; what each probe answered is listed probe by probe where it is not
/// what the comparator's verdict implies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selected {
    pub plain: usize,
    /// Zero when the perturbed run was not made.
    pub perturbed: usize,
}

/// A record's identity across the two copies: the original file, its range in
/// the original text, and the oracle's name for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct RecordKey {
    file: usize,
    start: usize,
    end: usize,
    name: String,
}

/// One copy of the project as the client sees it.
struct Copy<'a> {
    variant: Variant,
    /// The loaded project's spelling of each source path, in Compile order.
    paths: &'a [PathBuf],
    texts: Vec<Arc<str>>,
    starts: Vec<Vec<usize>>,
    /// The URI each source was opened under.
    uris: Vec<String>,
    /// FCS's records per source; `None` for a file FCS did not report on or
    /// did not check cleanly.
    fcs: Vec<Option<&'a FileUses>>,
}

impl<'a> Copy<'a> {
    fn new(
        variant: Variant,
        paths: &'a [PathBuf],
        texts: Vec<Arc<str>>,
        fcs: &'a [FileUses],
    ) -> Self {
        let by_key: HashMap<PathBuf, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (path_key(p), i))
            .collect();
        let mut per_file: Vec<Option<&FileUses>> = vec![None; paths.len()];
        for file in fcs {
            if file.has_error_diagnostics() {
                continue;
            }
            if let Some(&i) = by_key.get(&path_key(&file.path)) {
                per_file[i] = Some(file);
            }
        }
        Self {
            variant,
            paths,
            starts: texts.iter().map(|t| line_starts(t)).collect(),
            uris: paths.iter().map(|p| file_uri(p)).collect(),
            texts,
            fcs: per_file,
        }
    }

    fn file_of_uri(&self, uri: &str) -> Option<usize> {
        self.uris.iter().position(|u| u == uri)
    }

    /// The byte range a JSON `Range` names in source `file`, if both ends name
    /// a byte.
    fn byte_range(&self, file: usize, range: &Value) -> Option<(usize, usize)> {
        let at = |p: &Value| -> Option<usize> {
            let line = u32::try_from(p["line"].as_u64()?).ok()?;
            let character = u32::try_from(p["character"].as_u64()?).ok()?;
            offset_of(&self.texts[file], &self.starts[file], line, character)
        };
        Some((at(&range["start"])?, at(&range["end"])?))
    }
}

/// A location read back: a byte range in a source the client opened, or
/// somewhere else.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Located {
    Source {
        file: usize,
        start: usize,
        end: usize,
    },
    Elsewhere(String),
}

fn read_locations(copy: &Copy<'_>, value: &Value) -> Result<Vec<Located>, String> {
    let items: Vec<&Value> = match value {
        Value::Null => vec![],
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    items
        .into_iter()
        .map(|loc| {
            let uri = loc["uri"]
                .as_str()
                .ok_or_else(|| format!("a location without a URI: {loc}"))?;
            // Check the wire spelling itself. UriExt::parse can repair malformed escapes.
            let parsed = uri
                .parse::<lsp_types::Uri>()
                .map_err(|e| format!("invalid location URI {uri:?}: {e}"))?;
            if parsed.scheme().is_none() {
                return Err(format!("location URI without a scheme: {uri:?}"));
            }
            // Serde also decodes structs from positional arrays.
            let range = &loc["range"];
            if !range.is_object() || !range["start"].is_object() || !range["end"].is_object() {
                return Err(format!("invalid location range for {uri}: {range}"));
            }
            let range: lsp_types::Range = serde_json::from_value(range.clone())
                .map_err(|e| format!("invalid location range for {uri}: {e}"))?;
            if range.start > range.end
                || [range.start, range.end]
                    .iter()
                    .any(|p| p.line > i32::MAX as u32 || p.character > i32::MAX as u32)
            {
                return Err(format!("invalid location range for {uri}: {range:?}"));
            }
            match copy.file_of_uri(uri) {
                Some(file) => match copy.byte_range(file, &loc["range"]) {
                    Some((start, end)) if start <= end => Ok(Located::Source { file, start, end }),
                    _ => Err(format!(
                        "a range that names no bytes of {uri}: {}",
                        loc["range"]
                    )),
                },
                None if names_an_open_source(copy, &parsed) => Err(format!(
                    "{uri} names an open source by a URI the client did not open it under"
                )),
                None => Ok(Located::Elsewhere(uri.to_string())),
            }
        })
        .collect()
}

/// Whether `uri` names one of the project's sources under another spelling —
/// an answer that would make the client open a second buffer for the file.
fn names_an_open_source(copy: &Copy<'_>, uri: &lsp_types::Uri) -> bool {
    uri.to_file_path().ok().is_some_and(|path| {
        let key = path_key(&path);
        copy.paths.iter().any(|p| path_key(p) == key)
    })
}

/// The start of the use's first, middle or last character.
fn probe_byte(text: &str, u: &ProjectUse, probe: Probe) -> Option<usize> {
    let starts: Vec<usize> = text
        .get(u.start..u.end)?
        .char_indices()
        .map(|(i, _)| u.start + i)
        .collect();
    let last = starts.len().checked_sub(1)?;
    Some(match probe {
        Probe::First => starts[0],
        Probe::Middle => starts[starts.len() / 2],
        Probe::Last => starts[last],
    })
}

/// Whether another record no longer than `u` contains `byte`, its end
/// included — the comparator's ownership rule (see `served_answer`), applied
/// at any byte of the use.
fn contested(file: &FileUses, u: &ProjectUse, byte: usize) -> bool {
    let len = u.end - u.start;
    file.uses.iter().any(|other| {
        (other.start, other.end) != (u.start, u.end)
            && !other.is_constructor
            && other.start <= byte
            && byte <= other.end
            && other.end - other.start <= len
    })
}

/// Which handlers to ask about a record, and at which characters.
#[derive(Debug, Clone, Default)]
struct Ask {
    handlers: BTreeSet<Handler>,
    probes: BTreeSet<Probe>,
}

impl Ask {
    fn everything() -> Self {
        Self {
            handlers: Handler::ALL.into(),
            probes: Probe::ALL.into(),
        }
    }

    fn definition_at_last() -> Self {
        Self {
            handlers: [Handler::Definition].into(),
            probes: [Probe::Last].into(),
        }
    }

    fn merge(&mut self, other: Ask) {
        self.handlers.extend(other.handlers);
        self.probes.extend(other.probes);
    }
}

/// One record to ask about, in the probed copy's coordinates.
struct Target<'a> {
    file: usize,
    use_: &'a ProjectUse,
    key: RecordKey,
    expectation: Expectation,
    ask: Ask,
}

/// Each request's exact answer, kept to compare the two runs.
type Answers = HashMap<(RecordKey, Handler, Probe), Value>;

/// The records of one file that are in the sample, out of `records` (each a
/// `(start, end, name)`); `file` is the file's name within its project
/// ([`sample_key`]).
///
/// A record is named by what it says rather than where it is: its name, and
/// which of that name's spans in the file it is, counted from the start. So
/// the sample does not depend on a byte offset, and an edit that moves text
/// without changing its records — a byte-order mark, a line added above —
/// cannot reselect it. Which records a sample holds decides which probe lines
/// the manifest lists, so a reselection would move lines no answer moved, and
/// every manifest change touching the file would conflict with it.
pub fn sample<'a>(
    file: &str,
    records: impl IntoIterator<Item = (usize, usize, &'a str)>,
    stride: NonZeroUsize,
) -> BTreeSet<(usize, usize, &'a str)> {
    let mut spans: BTreeMap<&str, BTreeSet<(usize, usize)>> = BTreeMap::new();
    for (start, end, name) in records {
        spans.entry(name).or_default().insert((start, end));
    }
    let mut out = BTreeSet::new();
    for (name, spans) in spans {
        for (nth, (start, end)) in spans.into_iter().enumerate() {
            if fnv1a([
                file.as_bytes(),
                name.as_bytes(),
                &(nth as u64).to_le_bytes(),
            ])
            .is_multiple_of(stride.get() as u64)
            {
                out.insert((start, end, name));
            }
        }
    }
    out
}

/// The 64-bit FNV-1a hash of `parts`, each followed by a zero byte. Spelled out
/// rather than taken from `std`, whose hashers may change between releases: the
/// sample, and so the manifest, must be the same on every toolchain.
fn fnv1a<const N: usize>(parts: [&[u8]; N]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in parts.into_iter().flat_map(|p| p.iter().copied().chain([0])) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// A source's name for [`sample`]: its path relative to the project's
/// directory, or its file name if it is outside it. The same on every host the
/// corpus is checked out on.
pub fn sample_key(project: &Path, path: &Path) -> String {
    match project.parent() {
        Some(dir) if path.starts_with(dir) => {
            borzoi_oracle_harness::corpus_key::corpus_relative(dir, path)
        }
        _ => path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
    }
}

/// The records the comparator grades: uses, not definitions, that the author
/// wrote and that span something.
fn gradable(u: &ProjectUse) -> bool {
    !u.is_from_definition && u.start < u.end && !u.is_compiler_generated
}

/// Ask the server about every target in `copy`, grading each answer.
fn run_copy(
    copy: &Copy<'_>,
    client: &mut LspClient,
    targets: &[Target<'_>],
    report: &mut HandlerReport,
    answers: &mut Answers,
) {
    // The first non-empty references answer for each symbol.
    let mut references_by_symbol: HashMap<SymbolId, BTreeSet<Located>> = HashMap::new();
    // Whether hovering an earlier file's declaration shows its type, by the
    // declaration's file and start.
    let mut typed_at_definition: HashMap<(usize, usize), bool> = HashMap::new();
    for target in targets {
        let file = copy.fcs[target.file].expect("targets are in files FCS reported on");
        let text = &copy.texts[target.file];
        let u = target.use_;
        let divergence = |asked, detail: String| HandlerDivergence {
            variant: copy.variant,
            file: copy.paths[target.file].clone(),
            range: (u.start, u.end),
            name: u.name.clone(),
            asked: Some(asked),
            detail,
        };
        for &probe in &target.ask.probes {
            let Some(byte) = probe_byte(text, u, probe) else {
                continue;
            };
            if contested(file, u, byte) {
                continue;
            }
            let (line, character) = position_of(text, &copy.starts[target.file], byte)
                .expect("a character's start is a position");
            let at = json!({
                "textDocument": { "uri": copy.uris[target.file] },
                "position": { "line": line, "character": character },
            });
            for &handler in &target.ask.handlers {
                let mut params = at.clone();
                if handler == Handler::References {
                    params["context"] = json!({ "includeDeclaration": true });
                }
                let mut type_grade = None;
                let (graded, answer) = match client.request(handler.method(), params) {
                    Ok(value) => {
                        let graded = match handler {
                            Handler::Definition => grade_definition(copy, u, &value),
                            Handler::Hover => grade_hover(copy, target.file, u, byte, &value).map(
                                |(outcome, grade)| {
                                    type_grade = Some(grade);
                                    outcome
                                },
                            ),
                            Handler::References => {
                                grade_references(copy, u, &value).map(|(outcome, locations)| {
                                    if same_as_first_answer(&mut references_by_symbol, u, locations)
                                    {
                                        outcome
                                    } else {
                                        Outcome::ReferencedDifferently
                                    }
                                })
                            }
                        };
                        (graded, normalise(handler, value))
                    }
                    Err(error) => match grade_error(handler, &error) {
                        Ok(outcome) => (Ok(outcome), error_answer(&error)),
                        Err(detail) => {
                            report
                                .divergences
                                .push(divergence((handler, probe), detail));
                            continue;
                        }
                    },
                };
                let outcome = graded.unwrap_or_else(|detail| {
                    report
                        .divergences
                        .push(divergence((handler, probe), detail));
                    Outcome::Wrong
                });
                let hover_type = (handler == Handler::Hover).then(|| {
                    let verdict = match type_grade {
                        Some(TypeGrade::Final(verdict)) => verdict,
                        Some(TypeGrade::AtDefinition(site)) => {
                            let typed = definition_shows_type(
                                copy,
                                client,
                                &mut typed_at_definition,
                                u,
                                &site,
                            )
                            .unwrap_or_else(|detail| {
                                report
                                    .divergences
                                    .push(divergence((handler, probe), detail));
                                true
                            });
                            TypeVerdict::Withheld(if typed {
                                Withheld::EarlierFileTypedAtDefinition
                            } else {
                                Withheld::EarlierFileUntypedAtDefinition
                            })
                        }
                        None => TypeVerdict::Wrong,
                    };
                    HoverType {
                        class: SymbolClass::of(u, &copy.paths[target.file]),
                        verdict,
                    }
                });
                if handler == Handler::Definition
                    && probe == Probe::Last
                    && matches!(target.expectation, Expectation::Served(Graded::Project, _))
                    && outcome == Outcome::Declined
                {
                    report.divergences.push(divergence(
                        (handler, probe),
                        "the comparator matched this record, but go-to-definition at its last \
                         character serves nothing"
                            .to_string(),
                    ));
                }
                answers.insert((target.key.clone(), handler, probe), answer);
                report.probes.push(ProbeItem {
                    variant: copy.variant,
                    file: copy.paths[target.file].clone(),
                    range: (u.start, u.end),
                    name: u.name.clone(),
                    handler,
                    probe,
                    expectation: target.expectation,
                    outcome,
                    hover_type,
                });
            }
        }
    }
}

/// Whether hovering `site`, the declaration in an earlier file of the value
/// `u` uses, shows the value's type — graded against FCS's like the use's own
/// would be. Asked once per declaration.
///
/// `Err` for a type there that is not FCS's: a wrong answer at the
/// declaration, reported against the use that led to it.
fn definition_shows_type(
    copy: &Copy<'_>,
    client: &mut LspClient,
    cache: &mut HashMap<(usize, usize), bool>,
    u: &ProjectUse,
    site: &DeclSite,
) -> Result<bool, String> {
    let Some(file) = copy.paths.iter().position(|p| *p == site.file) else {
        return Ok(false);
    };
    if let Some(&typed) = cache.get(&(file, site.start)) {
        return Ok(typed);
    }
    let Some((line, character)) = position_of(&copy.texts[file], &copy.starts[file], site.start)
    else {
        return Ok(false);
    };
    let value = client
        .request(
            Handler::Hover.method(),
            json!({
                "textDocument": { "uri": copy.uris[file] },
                "position": { "line": line, "character": character },
            }),
        )
        .map_err(|error| format!("the server answered a hover at the declaration with: {error}"))?;
    // Cached before grading, so a wrong type there is reported once.
    let shown = value["contents"]["value"]
        .as_str()
        .and_then(|body| shown_project_type(body).map(str::to_string));
    cache.insert((file, site.start), shown.is_some());
    match shown {
        Some(shown) => hover_type::grade_shown(u, &shown)
            .map(|_| true)
            .map_err(|detail| format!("at its declaration in an earlier file, {detail}")),
        None => Ok(false),
    }
}

/// The type a project hover body's head shows for a value-like binder
/// (`` `x : int` — value `` shows `int`), if it shows one.
fn shown_project_type(body: &str) -> Option<&str> {
    let first = body.split("\n\n").next()?;
    let (content, after) = code_span(first)?;
    ValueLabel::of_label(after.strip_prefix(" — ")?)?;
    content[hovered_name(content).len()..].strip_prefix(" : ")
}

/// What [`grade_hover`] found of a hover's type: a verdict, or — for an earlier
/// file's binder shown without one — the declaration whose own hover decides
/// which [`Withheld`] it is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeGrade {
    Final(TypeVerdict),
    AtDefinition(DeclSite),
}

/// An answer in a form two runs can be compared in: a references list sorted,
/// since its order is not part of its meaning.
fn normalise(handler: Handler, value: Value) -> Value {
    match (handler, value) {
        (Handler::References, Value::Array(mut items)) => {
            items.sort_by_key(|item| item.to_string());
            Value::Array(items)
        }
        (_, value) => value,
    }
}

/// The oracle's identity for a symbol: what two records must share to be uses
/// of one symbol.
///
/// Read from FCS's structural facts, not its rendering. `FullName` prints a
/// member's declaring type *as instantiated at the use*
/// (`ImmutableArray<(int -> string)>.Empty`), so two uses of one member carry
/// two spellings of it; the declaring entity's compiled names and arities name
/// it once. Where there is no declaring entity (a top-level type, a module, a
/// project symbol) the full name stands in, and its kind and generic arity keep
/// apart what the name alone does not: `IComparable` and `IComparable<'T>`, a
/// type and its companion module.
/// A declaring entity as a hashable value: namespace, the path of compiled names
/// and arities, and whether the use is a constructor.
type DeclaringKey = (Vec<String>, Vec<(String, usize)>, bool);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SymbolId {
    name: String,
    decl: Option<(PathBuf, usize, usize)>,
    assembly: Option<String>,
    kind: Option<String>,
    arity: Option<usize>,
    declaring: Option<DeclaringKey>,
    /// Only where `declaring` is `None`.
    full_name: Option<String>,
    overload: Overload,
}

/// Which overload of a referenced member a use bound, for [`SymbolId`].
///
/// A member declared outside the project is otherwise named by its name, kind,
/// arity and declaring entity, which two overloads share; FCS's documentation
/// signature tells apart two that differ in their parameter types. It encodes
/// no return type, so two overloads differing only in it (`op_Explicit`,
/// `op_Implicit`) share one signature and stay one symbol. A project member
/// is told apart by its declaration site already, and a constructor record is
/// identified as its type on purpose, so neither is graded by signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Overload {
    /// Not a member declared outside the project, or a constructor.
    NotGraded,
    /// FCS's documentation signature of the overload the use bound.
    Signature(String),
    /// A referenced member FCS gave no signature for: equal only to another
    /// such, never to a member whose signature is known.
    Unsigned,
}

fn overload(u: &ProjectUse) -> Overload {
    let referenced_member = u.symbol_kind.as_deref() == Some("member")
        && !u.is_constructor
        && !matches!(u.decl, UseDecl::InProject(_));
    match (referenced_member, &u.xml_doc_sig) {
        (false, _) => Overload::NotGraded,
        (true, Some(sig)) => Overload::Signature(sig.clone()),
        (true, None) => Overload::Unsigned,
    }
}

fn symbol_id(u: &ProjectUse) -> SymbolId {
    let (kind, arity, declaring) = match &u.declaring {
        // A constructor record names the type the author wrote (`T(x)`), and
        // find-references lists it among the type's uses, so it is identified
        // as that type, by the type's full name — which is what FCS reports
        // for it — and arity. Not by the declaring path: the constructor's
        // runs through the type, and how far up it reaches is not the type's
        // own path (a BCL type's carries a namespace segment).
        Some(d) if u.is_constructor => (
            Some("type".to_string()),
            d.path.last().map(|(_, arity)| *arity),
            None,
        ),
        // An entity is named by its full name too, so that a type use and a
        // constructor use of it agree.
        Some(_) if matches!(u.symbol_kind.as_deref(), Some("type" | "module")) => {
            (u.symbol_kind.clone(), u.generic_arity, None)
        }
        Some(d) => (
            u.symbol_kind.clone(),
            u.generic_arity,
            Some((d.namespace.clone(), d.path.clone(), d.is_constructor)),
        ),
        None => (u.symbol_kind.clone(), u.generic_arity, None),
    };
    SymbolId {
        name: u.name.clone(),
        decl: match &u.decl {
            UseDecl::InProject(d) => Some((d.file.clone(), d.start, d.end)),
            UseDecl::Unlocated | UseDecl::OutsideProject(_) => None,
        },
        assembly: u.assembly.clone(),
        kind,
        arity,
        full_name: if declaring.is_some() {
            None
        } else {
            u.full_name.as_deref().map(bare_qualified)
        },
        declaring,
        overload: overload(u),
    }
}

fn grade_definition(copy: &Copy<'_>, u: &ProjectUse, value: &Value) -> Result<Outcome, String> {
    let locations = read_locations(copy, value)?;
    match (locations.as_slice(), &u.decl) {
        ([], _) => Ok(Outcome::Declined),
        ([Located::Source { file, start, end }], UseDecl::InProject(decl)) => {
            if copy.paths[*file] == decl.file && (*start, *end) == (decl.start, decl.end) {
                Ok(Outcome::Located)
            } else {
                Err(format!(
                    "located {}:{start}..{end} {:?}; FCS declares it at {}:{}..{}",
                    copy.paths[*file].display(),
                    &copy.texts[*file][*start..*end],
                    decl.file.display(),
                    decl.start,
                    decl.end
                ))
            }
        }
        ([Located::Elsewhere(_)], UseDecl::Unlocated | UseDecl::OutsideProject(_)) => {
            Ok(Outcome::LocatedElsewhere)
        }
        (locations, decl) => Err(format!(
            "located {locations:?} for a symbol FCS declares at {decl:?}"
        )),
    }
}

/// The FCS symbol kinds a project definition's hover label may name.
fn project_label_kinds(label: &str) -> Option<&'static [&'static str]> {
    Some(match label {
        "function" | "value" | "parameter" | "pattern local" | "static member" => &["member"],
        // A use of an active-pattern case resolves to its recognizer (sema
        // gives a case use the recognizer's definition), while FCS names the
        // case.
        "active pattern" => &["member", "activepatterncase"],
        "type" | "exception" => &["type"],
        "union case" => &["unioncase"],
        "enum case" => &["field"],
        "active pattern case" => &["activepatterncase"],
        "type parameter" => &["genericparameter"],
        _ => return None,
    })
}

/// A name with its quoting removed: FCS's display name keeps the backticks a
/// name needs and parenthesises an operator, and a hover shows a type
/// parameter with its tick.
fn bare_name(name: &str) -> &str {
    let name = name.strip_prefix('\'').unwrap_or(name);
    let name = name
        .strip_prefix("``")
        .and_then(|n| n.strip_suffix("``"))
        .unwrap_or(name);
    match name.strip_prefix('(').and_then(|n| n.strip_suffix(')')) {
        Some(op) => op.trim(),
        None => name,
    }
}

/// A qualified name with generic arguments and quoting removed, for comparing
/// a hover's rendering with FCS's.
///
/// The `>` of a function type's `->` closes nothing: `Holder<int -> string>`
/// is one argument.
fn bare_qualified(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    let mut previous = None;
    for c in name.replace("``", "").chars() {
        match c {
            '<' => depth += 1,
            '>' if depth > 0 && previous != Some('-') => depth -= 1,
            c if depth == 0 => out.push(c),
            _ => {}
        }
        previous = Some(c);
    }
    out
}

/// The name a project definition's hover head names: `name` or `name : type`,
/// where a quoted name may itself contain ` : `.
fn hovered_name(head: &str) -> &str {
    if let Some(quoted) = head.strip_prefix("``")
        && let Some(close) = quoted.find("``")
    {
        return &head[..close + 4];
    }
    head.split(" : ").next().unwrap_or(head)
}

/// The leading Markdown code span of `text`, unfenced, and what follows it.
fn code_span(text: &str) -> Option<(&str, &str)> {
    let fence = text.len() - text.trim_start_matches('`').len();
    if fence == 0 {
        return None;
    }
    let rest = &text[fence..];
    let close = rest.find(&"`".repeat(fence))?;
    let content = &rest[..close];
    let content = match content.strip_prefix(' ').and_then(|c| c.strip_suffix(' ')) {
        Some(inner) if !inner.is_empty() => inner,
        _ => content,
    };
    Some((content, &rest[close + fence..]))
}

/// What a referenced-assembly hover's head declares: the FCS symbol kinds it
/// may be, and its name.
fn assembly_head(head: &str) -> Option<(&'static [&'static str], &str)> {
    let mut head = head;
    while let Some(rest) = head.strip_prefix("[<") {
        head = rest.split_once(">] ")?.1;
    }
    const KEYWORDS: &[(&str, &[&str])] = &[
        ("type ", &["type"]),
        ("module ", &["module"]),
        ("exception ", &["type"]),
        ("union case ", &["unioncase"]),
        ("static val mutable ", &["field", "member"]),
        ("static val ", &["field", "member"]),
        ("val mutable ", &["field", "member"]),
        ("val ", &["field", "member"]),
        ("static abstract member ", &["member"]),
        ("static member ", &["member"]),
        ("abstract member ", &["member"]),
        ("member ", &["member"]),
    ];
    let (kinds, rest) = KEYWORDS
        .iter()
        .find_map(|(keyword, kinds)| head.strip_prefix(keyword).map(|rest| (*kinds, rest)))?;
    let name = match rest.strip_prefix("``") {
        Some(quoted) => &rest[..quoted.find("``")? + 4],
        // An operator, shown parenthesised as F# writes it: `(+)`, `( ** )`.
        None if rest.starts_with('(') => &rest[..=rest.find(')')?],
        None => {
            let end = rest.find([':', '<', ' ', '(']).unwrap_or(rest.len());
            &rest[..end]
        }
    };
    (!name.is_empty()).then_some((kinds, name))
}

/// Keep dots and angle brackets inside quoted names as part of one segment.
fn hover_segment(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = if let Some(quoted) = text.strip_prefix("``") {
        let (name, rest) = quoted.split_once("``")?;
        return (!name.is_empty()).then_some((name, rest));
    } else if text.starts_with('(') {
        // An operator such as (<) at the end of an FCS full name.
        text.split_at(text.find(')')? + 1)
    } else {
        text.split_at(text.find(['.', '<', '>', '`']).unwrap_or(text.len()))
    };
    (!name.trim().is_empty()).then_some((name, rest))
}

/// The renderer appends one list of bare type parameters to the whole
/// declaring path. Only its delimiters and count matter for identity.
fn displayed_parent(mut text: &str) -> Option<(Vec<&str>, usize)> {
    let mut path = Vec::new();
    loop {
        let (segment, rest) = hover_segment(text)?;
        path.push(segment);
        if let Some(next) = rest.strip_prefix('.') {
            text = next;
            continue;
        }
        if rest.is_empty() {
            return Some((path, 0));
        }
        let parameters = rest.strip_prefix('<')?.strip_suffix('>')?;
        let mut arity = 0;
        for parameter in parameters.split(", ") {
            let name = parameter.strip_prefix('\'')?;
            if name.is_empty()
                || name.contains(['<', '>', ',', '`'])
                || name.contains(char::is_whitespace)
            {
                return None;
            }
            arity += 1;
        }
        return Some((path, arity));
    }
}

/// FCS can instantiate each segment separately. Ignore the arguments,
/// including nested types, quoted identifiers and the arrows of function types.
fn fcs_hover_path(mut text: &str) -> Option<Vec<&str>> {
    let mut path = Vec::new();
    loop {
        let (segment, mut rest) = hover_segment(text)?;
        path.push(segment);
        if rest.starts_with('<') {
            let mut depth = 0;
            loop {
                let i = rest.find(['<', '>', '`'])?;
                let (before, token) = rest.split_at(i);
                if let Some(quoted) = token.strip_prefix("``") {
                    rest = quoted.split_once("``")?.1;
                    continue;
                }
                match token.as_bytes()[0] {
                    b'<' => depth += 1,
                    b'>' if before.ends_with('-') => {}
                    b'>' => depth -= 1,
                    _ => return None,
                }
                rest = &token[1..];
                if depth == 0 {
                    break;
                }
            }
        }
        if rest.is_empty() {
            return Some(path);
        }
        text = rest.strip_prefix('.')?;
    }
}

/// Only the paragraph immediately after the head can supply the declaring
/// context. We do not grade additional or misplaced parents in later paragraphs.
fn assembly_parent(paragraph: Option<&str>, member: bool) -> Result<Option<&str>, String> {
    let Some(context) = paragraph else {
        return Ok(None);
    };
    // Provenance can occupy this slot for a parentless entity. Assembly
    // names escape backslashes and backticks, so a code span cannot be part
    // of one. Leave the rest of the provenance ungraded.
    if !member && context.starts_with("from ") {
        let mut chars = context.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '`' => return Err(format!("unexpected code span in {context:?}")),
                _ => {}
            }
        }
        return Ok(None);
    }
    let (qualifier, rest) = context.split_once(", ").unwrap_or((context, ""));
    let location = match (member, qualifier) {
        (true, "extension member" | "required member") => rest,
        (
            false,
            "class" | "interface" | "enum" | "delegate" | "union" | "record" | "type abbreviation",
        ) => {
            if qualifier == context {
                return Ok(None);
            }
            rest
        }
        _ => context,
    };
    match location.strip_prefix("in ").and_then(code_span) {
        Some((parent, "")) if !parent.trim().is_empty() => Ok(Some(parent)),
        _ => Err(format!("invalid assembly hover context {context:?}")),
    }
}

/// Grade a hover: whether it names FCS's symbol ([`Outcome`]) and what it shows
/// of the symbol's type ([`TypeGrade`]).
fn grade_hover(
    copy: &Copy<'_>,
    file: usize,
    u: &ProjectUse,
    byte: usize,
    value: &Value,
) -> Result<(Outcome, TypeGrade), String> {
    let final_ = |outcome, verdict| Ok((outcome, TypeGrade::Final(verdict)));
    if value.is_null() {
        return final_(Outcome::Declined, TypeVerdict::NoHover);
    }
    let body = value["contents"]["value"]
        .as_str()
        .ok_or_else(|| format!("a hover without Markdown contents: {value}"))?;
    let (start, end) = copy
        .byte_range(file, &value["range"])
        .ok_or_else(|| format!("a hover range that names no bytes: {}", value["range"]))?;
    if !(start <= byte && byte <= end) {
        return Err(format!(
            "the hover's range {start}..{end} does not contain the cursor at {byte}"
        ));
    }
    if body.starts_with("**No definition available**") {
        // The note for a file no evaluated project compiles. Every file here
        // is a Compile item of a project that evaluated.
        if body.contains("didn't evaluate") {
            return Err(
                "the note for a file outside any evaluated project, in a comparable project"
                    .to_string(),
            );
        }
        return final_(Outcome::Explained, TypeVerdict::ResolverDeclined);
    }
    let first = body.split("\n\n").next().unwrap_or_default();
    let (content, after) =
        code_span(first).ok_or_else(|| format!("a hover with no code span: {body:?}"))?;
    let check = |name: &str, kinds: &[&str]| -> Result<(), String> {
        if bare_name(name) != bare_name(&u.name) {
            return Err(format!(
                "the hover {first:?} names another symbol than FCS's {:?}",
                u.name
            ));
        }
        // A constructor record names the type the author wrote (FCS reports
        // `[<Literal>]` and `BinaryReader(s)` as a use of the constructor), and
        // a hover on it describes that type.
        let kind = match u.symbol_kind.as_deref() {
            Some("member") if u.is_constructor && kinds.contains(&"type") => None,
            kind => kind,
        };
        match kind {
            Some(kind) if !kinds.contains(&kind) => Err(format!(
                "the hover {first:?} describes a {kinds:?}; FCS's {:?} is a {kind}",
                u.name
            )),
            _ => Ok(()),
        }
    };
    if let Some(label) = after.strip_prefix(" — ") {
        let Some(kinds) = project_label_kinds(label) else {
            return final_(Outcome::Other, TypeVerdict::NotASymbol);
        };
        check(hovered_name(content), kinds)?;
        if !(u.start <= start && end == u.end) {
            return Err(format!(
                "the hover's range {start}..{end} does not end FCS's use {}..{}",
                u.start, u.end
            ));
        }
        let Some(value_label) = ValueLabel::of_label(label) else {
            return final_(Outcome::Described, TypeVerdict::NotAValue);
        };
        let grade = match shown_project_type(first) {
            Some(shown) => TypeGrade::Final(hover_type::grade_shown(u, shown)?),
            None => match &u.decl {
                UseDecl::InProject(d) if d.file == copy.paths[file] => {
                    TypeGrade::Final(TypeVerdict::Withheld(Withheld::InFile(value_label)))
                }
                UseDecl::InProject(d) => TypeGrade::AtDefinition(d.clone()),
                UseDecl::Unlocated | UseDecl::OutsideProject(_) => {
                    TypeGrade::Final(TypeVerdict::Withheld(Withheld::Elsewhere))
                }
            },
        };
        return Ok((Outcome::Described, grade));
    }
    if !after.is_empty() {
        return final_(Outcome::Other, TypeVerdict::NotASymbol);
    }
    let Some((kinds, name)) = assembly_head(content) else {
        return final_(Outcome::DescribedUnread, TypeVerdict::Unread);
    };
    check(name, kinds)?;
    // The signature is everything before the documentation's thematic break.
    let signature = body.split("\n\n---\n\n").next().unwrap_or(body);
    let member = kinds.iter().any(|k| matches!(*k, "member" | "field"));
    let verdict = if !member {
        TypeVerdict::NotAValue
    } else if let Some(why) = hover_type::assembly_withheld(signature) {
        TypeVerdict::Withheld(why)
    } else {
        TypeVerdict::ShownSignature
    };
    let context = assembly_parent(signature.split("\n\n").nth(1), member)?;
    if member && context.is_none() {
        return Err(format!(
            "the assembly member {first:?} has no declaring type"
        ));
    }
    if let Some(parent) = context {
        let (mut path, arity) = displayed_parent(parent)
            .ok_or_else(|| format!("invalid declaring path {parent:?} for {first:?}"))?;
        if member {
            let expected = u
                .hover_parent
                .as_ref()
                .ok_or_else(|| format!("FCS did not report a declaring path for {first:?}"))?;
            if path != expected.path || arity != expected.arity {
                return Err(format!(
                    "the hover {first:?} in {parent:?} disagrees with FCS's {expected:?}"
                ));
            }
        } else if let Some(full_name) = u.full_name.as_deref() {
            path.push(
                name.strip_prefix("``")
                    .and_then(|n| n.strip_suffix("``"))
                    .unwrap_or(name),
            );
            let full_name = match full_name.strip_suffix("..ctor") {
                Some(type_name) if u.is_constructor => type_name,
                _ => full_name,
            };
            if fcs_hover_path(full_name).as_deref() != Some(path.as_slice()) {
                return Err(format!(
                    "the hover {first:?} in {parent:?} names {path:?}; FCS's is {full_name}"
                ));
            }
        }
    }
    final_(Outcome::Described, verdict)
}

/// What a protocol error in answer to `handler` comes to: a decline where it
/// is a references request refused with `RequestFailed`, by which the server
/// says it cannot list the symbol's uses, and `Err` (a divergence) for every
/// other code and every other method.
fn grade_error(handler: Handler, error: &ServerError) -> Result<Outcome, String> {
    match handler {
        Handler::References if error.code == lsp_server::ErrorCode::RequestFailed as i32 => {
            Ok(Outcome::Declined)
        }
        Handler::Definition | Handler::Hover | Handler::References => {
            Err(format!("the server answered with an error: {error}"))
        }
    }
}

/// A refusal as it is kept among a copy's answers, so the perturbed run holds
/// its code and text to the original's like any other answer.
fn error_answer(error: &ServerError) -> Value {
    json!({ "error": { "code": error.code, "message": error.message } })
}

/// Grade a references answer, returning its locations for the
/// cursor-independence check.
fn grade_references(
    copy: &Copy<'_>,
    u: &ProjectUse,
    value: &Value,
) -> Result<(Outcome, BTreeSet<Located>), String> {
    let locations = read_locations(copy, value)?;
    // The server refuses where it has no list; `null`, or an empty list asked
    // for with the declaration, which holds the target's own range, reads as
    // "no uses" and is wrong.
    if locations.is_empty() {
        return Err(format!(
            "references answered {value} with the declaration, where it refuses when it \
             has no list"
        ));
    }
    let id = symbol_id(u);
    let mut seen = BTreeSet::new();
    for location in locations {
        let Located::Source { file, start, end } = &location else {
            return Err(format!("a reference outside the project: {location:?}"));
        };
        // The request includes the declaration, which is FCS's declaration
        // range for the symbol — not always a record of the symbol's own name:
        // an active-pattern case declares at its recognizer, `(|Foo|_|)`.
        let declaration = matches!(&u.decl, UseDecl::InProject(d)
            if copy.paths[*file] == d.file && (*start, *end) == (d.start, d.end));
        let confirmed = declaration
            || copy.fcs[*file].is_some_and(|f| {
                f.uses.iter().any(|o| {
                    o.start <= *start && o.end == *end && start < end && symbol_id(o) == id
                })
            });
        if !confirmed {
            let there: Vec<String> = copy.fcs[*file]
                .iter()
                .flat_map(|f| &f.uses)
                .filter(|o| o.end == *end)
                .map(|o| format!("{:?}", symbol_id(o)))
                .collect();
            return Err(format!(
                "{}:{start}..{end} {:?} is not a use of FCS's {:?} ({id:?}); FCS has {there:?} \
                 there",
                copy.paths[*file].display(),
                &copy.texts[*file][*start..*end],
                u.name,
            ));
        }
        if !seen.insert(location.clone()) {
            return Err(format!("{location:?} twice"));
        }
    }
    Ok((Outcome::Referenced, seen))
}

/// Whether a non-empty references answer for `u`'s symbol is the first one this
/// copy got for that symbol, or the same as it. Two different answers for one
/// symbol are each confirmed by FCS by now, so neither is wrong; but which uses
/// the user is shown depends on where they asked, and that is recorded.
fn same_as_first_answer(
    first_answers: &mut HashMap<SymbolId, BTreeSet<Located>>,
    u: &ProjectUse,
    locations: BTreeSet<Located>,
) -> bool {
    match first_answers.entry(symbol_id(u)) {
        std::collections::hash_map::Entry::Vacant(slot) => {
            slot.insert(locations);
            true
        }
        std::collections::hash_map::Entry::Occupied(slot) => *slot.get() == locations,
    }
}

/// The comparator's verdict on each record it graded.
fn expectations(comparison: &Comparison, paths: &[PathBuf]) -> HashMap<RecordKey, Expectation> {
    let index: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let mut out = HashMap::new();
    for item in &comparison.ledger {
        let expectation = match item.outcome {
            ItemOutcome::Match(graded, surface) => Expectation::Served(graded, surface),
            ItemOutcome::Deferral { graded, .. } => Expectation::Declined(graded),
            _ => continue,
        };
        let Some(&file) = index.get(item.file.as_path()) else {
            continue;
        };
        out.entry(RecordKey {
            file,
            start: item.range.0,
            end: item.range.1,
            name: item.name.clone(),
        })
        .or_insert(expectation);
    }
    out
}

/// The perturbed copy of a project, and FCS's answer on it.
pub struct PerturbedProject {
    /// One per source, in Compile order.
    pub files: Vec<Perturbed>,
    /// FCS's records on the copy, in the copy's offsets, with every path
    /// spelled as the original project spells it.
    pub fcs: Result<Vec<FileUses>, PerturbedSkip>,
}

/// Run the differential over one comparable project: `paths` and `texts` are
/// its sources in Compile order, `fcs` the oracle's records on them and
/// `comparison` the comparator's verdict. `owned` says, per source, whether the
/// server answers it as this project's: a source another project also compiles
/// may be answered as that one's, and is then not probed. One record in
/// `sample_stride` is asked everything ([`SAMPLE_STRIDE`]), chosen by
/// [`sample`] under each source's `sample_keys` entry ([`sample_key`]).
/// `start_server` starts a server for the project; it is called once per copy.
#[allow(clippy::too_many_arguments)]
pub fn compare_handlers(
    paths: &[PathBuf],
    texts: &[Arc<str>],
    owned: &[bool],
    sample_keys: &[String],
    sample_stride: NonZeroUsize,
    fcs: &[FileUses],
    comparison: &Comparison,
    perturbed: &PerturbedProject,
    start_server: &dyn Fn() -> LspClient,
) -> HandlerReport {
    assert_eq!(owned.len(), paths.len(), "one ownership verdict per source");
    assert_eq!(sample_keys.len(), paths.len(), "one sample key per source");
    let mut report = HandlerReport {
        owned_elsewhere: paths
            .iter()
            .zip(owned)
            .filter(|(_, owned)| !**owned)
            .map(|(path, _)| path.clone())
            .collect(),
        ..HandlerReport::default()
    };
    let expected = expectations(comparison, paths);
    let plain = Copy::new(Variant::Plain, paths, texts.to_vec(), fcs);
    let index: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let perturbed_fcs = perturbed.fcs.as_ref().ok();
    // An original record the perturbed run asks again: one on a line with a
    // substitution before it, or whose declaration is on one.
    let affected = |file: usize, u: &ProjectUse| -> bool {
        perturbed.files[file].substituted_before_on_line(&texts[file], u.start)
            || match &u.decl {
                UseDecl::InProject(d) => index.get(d.file.as_path()).is_some_and(|&df| {
                    perturbed.files[df].substituted_before_on_line(&texts[df], d.start)
                }),
                UseDecl::Unlocated | UseDecl::OutsideProject(_) => false,
            }
    };

    let mut plain_targets = Vec::new();
    let mut rerun: Vec<(usize, &ProjectUse, Expectation)> = Vec::new();
    for (file, uses) in plain.fcs.iter().enumerate() {
        let Some(uses) = uses.filter(|_| owned[file]) else {
            continue;
        };
        let sampled = sample(
            &sample_keys[file],
            uses.uses
                .iter()
                .filter(|u| gradable(u))
                .map(|u| (u.start, u.end, u.name.as_str())),
            sample_stride,
        );
        let mut selected = Selected::default();
        for u in uses.uses.iter().filter(|u| gradable(u)) {
            let is_sampled = sampled.contains(&(u.start, u.end, u.name.as_str()));
            let is_rerun = perturbed_fcs.is_some() && affected(file, u);
            selected.plain += usize::from(is_sampled);
            selected.perturbed += usize::from(is_rerun);
            let key = RecordKey {
                file,
                start: u.start,
                end: u.end,
                name: u.name.clone(),
            };
            let Some(&expectation) = expected.get(&key) else {
                continue;
            };
            let mut ask = Ask::default();
            if is_sampled {
                ask.merge(Ask::everything());
            }
            if matches!(expectation, Expectation::Served(Graded::Project, _)) {
                ask.merge(Ask::definition_at_last());
            }
            if is_rerun {
                ask.merge(Ask::everything());
                rerun.push((file, u, expectation));
            }
            if !ask.handlers.is_empty() {
                plain_targets.push(Target {
                    file,
                    use_: u,
                    key,
                    expectation,
                    ask,
                });
            }
        }
        report.selected.insert(paths[file].clone(), selected);
    }

    let mut plain_answers = Answers::new();
    {
        let mut client = start_server();
        for (path, text) in paths.iter().zip(texts) {
            client.open(path, text);
        }
        run_copy(
            &plain,
            &mut client,
            &plain_targets,
            &mut report,
            &mut plain_answers,
        );
    }

    let Some(perturbed_fcs) = perturbed_fcs else {
        report.perturbed_skip = perturbed.fcs.as_ref().err().cloned();
        return report;
    };
    let perturbed_texts: Vec<Arc<str>> = perturbed
        .files
        .iter()
        .map(|p| Arc::<str>::from(p.text.as_str()))
        .collect();
    report.perturbed_texts = perturbed_texts.clone();
    let copy = Copy::new(Variant::Perturbed, paths, perturbed_texts, perturbed_fcs);
    let before = report.divergences.len();
    check_inertness(&plain, &copy, perturbed, &index, &mut report);
    if report.divergences.len() > before {
        return report;
    }

    let mut targets = Vec::new();
    for &(file, u, expectation) in &rerun {
        let p = &perturbed.files[file];
        let (start, end) = (p.map(u.start), p.map(u.end));
        let Some(mapped) = copy.fcs[file].and_then(|f| {
            f.uses
                .iter()
                .find(|o| (o.start, o.end) == (start, end) && o.name == u.name)
        }) else {
            continue;
        };
        targets.push(Target {
            file,
            use_: mapped,
            key: RecordKey {
                file,
                start: u.start,
                end: u.end,
                name: u.name.clone(),
            },
            expectation,
            ask: Ask::everything(),
        });
    }
    for (file, uses) in copy.fcs.iter().enumerate() {
        let (Some(uses), Some(at), true) = (uses, perturbed.files[file].appended_at, owned[file])
        else {
            continue;
        };
        for u in uses.uses.iter().filter(|u| gradable(u) && u.start >= at) {
            report
                .selected
                .entry(paths[file].clone())
                .or_default()
                .perturbed += 1;
            targets.push(Target {
                file,
                use_: u,
                key: RecordKey {
                    file,
                    start: u.start,
                    end: u.end,
                    name: format!("appended {}", u.name),
                },
                expectation: Expectation::Fresh(match u.decl {
                    UseDecl::InProject(_) => Graded::Project,
                    UseDecl::Unlocated | UseDecl::OutsideProject(_) => Graded::Assembly,
                }),
                ask: Ask::everything(),
            });
        }
    }
    let mut perturbed_answers = Answers::new();
    {
        let mut client = start_server();
        for (path, text) in paths.iter().zip(&copy.texts) {
            client.open(path, text);
        }
        run_copy(
            &copy,
            &mut client,
            &targets,
            &mut report,
            &mut perturbed_answers,
        );
    }

    // Invariance: the substitutions moved no LSP position, so an original
    // record's answers must be exactly what the original text got — but for
    // the uses the appended code adds, which a references answer for a symbol
    // it also uses (`String.length`) rightly gains.
    let mut keys: Vec<_> = perturbed_answers.keys().collect();
    keys.sort();
    for key in keys {
        let Some(before) = plain_answers.get(key) else {
            continue;
        };
        let after = &without_appended(&copy, perturbed, &perturbed_answers[key]);
        if before != after {
            let (record, handler, probe) = key;
            report.divergences.push(HandlerDivergence {
                variant: Variant::Perturbed,
                file: paths[record.file].clone(),
                range: (record.start, record.end),
                name: record.name.clone(),
                asked: Some((*handler, *probe)),
                detail: format!(
                    "the answer moved under substitutions that move no position: {before} \
                     became {after}"
                ),
            });
        }
    }
    report
}

/// A references answer on the perturbed copy without the locations in the
/// appended code; any other answer as it is.
fn without_appended(copy: &Copy<'_>, perturbed: &PerturbedProject, value: &Value) -> Value {
    let Value::Array(items) = value else {
        return value.clone();
    };
    let original = |item: &Value| -> bool {
        let file = item["uri"].as_str().and_then(|uri| copy.file_of_uri(uri));
        match file.and_then(|f| Some((f, copy.byte_range(f, &item["range"])?))) {
            Some((f, (start, _))) => perturbed.files[f].appended_at.is_none_or(|at| start < at),
            // Not a location in a source: kept, so the comparison sees it.
            None => true,
        }
    };
    Value::Array(
        items
            .iter()
            .filter(|item| original(item))
            .cloned()
            .collect(),
    )
}

/// Check that FCS's answer on the copy is its answer on the original, mapped:
/// every original record at its mapped place with its declaration mapped, and
/// nothing else outside the appended code.
fn check_inertness(
    plain: &Copy<'_>,
    copy: &Copy<'_>,
    perturbed: &PerturbedProject,
    index: &HashMap<&Path, usize>,
    report: &mut HandlerReport,
) {
    /// What must survive the perturbation of one record, in the copy's offsets.
    type Shape = (
        String,
        (usize, usize),
        bool,
        Option<(PathBuf, usize, usize)>,
        Option<String>,
        Option<String>,
    );
    let shape = |u: &ProjectUse, file: usize, map: bool| -> Shape {
        let at = |f: usize, offset: usize| {
            if map {
                perturbed.files[f].map(offset)
            } else {
                offset
            }
        };
        (
            u.name.clone(),
            (at(file, u.start), at(file, u.end)),
            u.is_from_definition,
            match &u.decl {
                UseDecl::InProject(d) => {
                    let df = index[d.file.as_path()];
                    Some((d.file.clone(), at(df, d.start), at(df, d.end)))
                }
                UseDecl::Unlocated | UseDecl::OutsideProject(_) => None,
            },
            u.assembly.clone(),
            u.full_name.clone(),
        )
    };
    for file in 0..plain.paths.len() {
        let not_inert = |detail: String| HandlerDivergence {
            variant: Variant::Perturbed,
            file: plain.paths[file].clone(),
            range: (0, 0),
            name: "<file>".to_string(),
            asked: None,
            detail,
        };
        let (original, copied) = match (plain.fcs[file], copy.fcs[file]) {
            (Some(original), Some(copied)) => (original, copied),
            (None, None) => continue,
            (original, _) => {
                report.divergences.push(not_inert(format!(
                    "FCS checked the file cleanly on the {} copy only",
                    if original.is_some() {
                        "original"
                    } else {
                        "perturbed"
                    }
                )));
                continue;
            }
        };
        let mut expected: BTreeMap<Shape, usize> = BTreeMap::new();
        for u in &original.uses {
            *expected.entry(shape(u, file, true)).or_default() += 1;
        }
        let appended_at = perturbed.files[file].appended_at.unwrap_or(usize::MAX);
        let mut actual: BTreeMap<Shape, usize> = BTreeMap::new();
        for u in copied.uses.iter().filter(|u| u.start < appended_at) {
            *actual.entry(shape(u, file, false)).or_default() += 1;
        }
        if expected != actual {
            let missing: Vec<_> = expected
                .iter()
                .filter(|(k, n)| actual.get(*k) != Some(n))
                .take(3)
                .collect();
            let extra: Vec<_> = actual
                .iter()
                .filter(|(k, n)| expected.get(*k) != Some(n))
                .take(3)
                .collect();
            report.divergences.push(not_inert(format!(
                "the substitutions are not inert: FCS's records moved (expected but not found: \
                 {missing:?}; found but not expected: {extra:?})"
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Records over a small name alphabet, so names repeat, with distinct spans.
    fn records() -> impl Strategy<Value = Vec<(usize, usize, String)>> {
        prop::collection::btree_map((0usize..400, 1usize..6), "[a-e]", 0..60).prop_map(|m| {
            m.into_iter()
                .map(|((start, len), name)| (start, start + len, name))
                .collect()
        })
    }

    proptest! {
        /// Whether a record is sampled does not depend on where its file's
        /// text sits: shifting every record by the same number of bytes — a
        /// byte-order mark, a line added above — samples the same records. So
        /// an unrelated edit to a file cannot reselect which of its records the
        /// manifest lists probes for.
        #[test]
        fn the_sample_survives_a_shift(records in records(), shift in 1usize..64) {
            let stride = NonZeroUsize::new(3).expect("non-zero");
            let at = |rs: &[(usize, usize, String)], by: usize| -> BTreeSet<(usize, usize, String)> {
                sample("Teq.fs", rs.iter().map(|(s, e, n)| (s + by, e + by, n.as_str())), stride)
                    .into_iter()
                    .map(|(s, e, n)| (s - by, e - by, n.to_string()))
                    .collect()
            };
            prop_assert_eq!(at(&records, 0), at(&records, shift));
        }

        /// Duplicated records — FCS reports an attribute's name and its
        /// constructor at one range — are sampled together.
        #[test]
        fn a_record_and_its_duplicate_are_sampled_together(records in records()) {
            let stride = NonZeroUsize::new(3).expect("non-zero");
            let doubled = records.iter().chain(&records).map(|(s, e, n)| (*s, *e, n.as_str()));
            let once = records.iter().map(|(s, e, n)| (*s, *e, n.as_str()));
            prop_assert_eq!(sample("Teq.fs", doubled, stride), sample("Teq.fs", once, stride));
        }
    }

    /// Only a references request refused with `RequestFailed` is a decline:
    /// another code, or the same code from another handler, is a divergence.
    #[test]
    fn only_a_references_request_failed_is_a_decline() {
        let error = |code: lsp_server::ErrorCode| ServerError {
            code: code as i32,
            message: "no list".to_string(),
        };
        let request_failed = error(lsp_server::ErrorCode::RequestFailed);
        assert_eq!(
            grade_error(Handler::References, &request_failed),
            Ok(Outcome::Declined)
        );
        for code in [
            lsp_server::ErrorCode::InternalError,
            lsp_server::ErrorCode::InvalidParams,
            lsp_server::ErrorCode::ContentModified,
            lsp_server::ErrorCode::RequestCanceled,
            lsp_server::ErrorCode::ServerCancelled,
        ] {
            assert!(
                grade_error(Handler::References, &error(code)).is_err(),
                "references refused with {code:?}"
            );
        }
        for handler in [Handler::Hover, Handler::Definition] {
            assert!(
                grade_error(handler, &request_failed).is_err(),
                "{handler:?} refused with RequestFailed"
            );
        }
    }

    /// The sample is the stride's share of the records — not none, not all.
    #[test]
    fn the_sample_is_about_one_in_stride() {
        let names: Vec<String> = (0..2000).map(|i| format!("n{}", i % 50)).collect();
        let records = names
            .iter()
            .enumerate()
            .map(|(i, n)| (i * 10, i * 10 + 2, n.as_str()));
        let n = sample("Teq.fs", records.clone(), SAMPLE_STRIDE).len();
        assert!((200..400).contains(&n), "{n} of 2000 sampled at stride 7");
        assert_eq!(sample("Teq.fs", records, NonZeroUsize::MIN).len(), 2000);
    }

    /// The type grading is not vacuous: an oracle whose type for a value is
    /// planted wrong makes the real handler's (right) hover a divergence —
    /// at a use in the value's own file or a later one, where the hover shows
    /// the type, and, for an earlier file's value whose use withholds it (an
    /// `inline` one), at the declaration the withheld verdict asks about. The
    /// unplanted oracle is the control: no divergence, and the probes it plants
    /// on agree or are withheld as the planted ones are not.
    #[test]
    #[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
    fn a_planted_wrong_type_is_a_divergence() {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |name: &str, text: &str| {
            std::fs::write(dir.path().join(name), text).expect("write fixture");
        };
        write(
            "P.fsproj",
            "<Project>\n  <ItemGroup>\n    <Compile Include=\"Lib.fs\" />\n    \
             <Compile Include=\"Use.fs\" />\n  </ItemGroup>\n</Project>\n",
        );
        write(
            "Lib.fs",
            "module Lib\n\nlet answer = 42\nlet more = answer + 1\nlet inline doubled () = 42\n",
        );
        write(
            "Use.fs",
            "module Use\n\nlet a = Lib.answer + 1\nlet b = Lib.doubled () + 1\n",
        );
        // The workspaces name this crate's binary as their hostfxr helper,
        // as the corpus runner does: the one beside this test binary's
        // directory. That it is this build's is the precondition every
        // helper carries (`cargo test -p borzoi-corpus-diff` builds it;
        // `--lib` alone runs whatever binary is there).
        let helper = std::env::current_exe()
            .expect("this test binary's path")
            .parent()
            .and_then(Path::parent)
            .expect("the test binary lies in target/<profile>/deps")
            .join("borzoi-corpus-diff");
        assert!(
            helper.exists(),
            "{} is not built: build it with `cargo build -p borzoi-corpus-diff`",
            helper.display()
        );
        let options = crate::LoadOptions {
            hostfxr_helper: borzoi::sdk_discovery::HostfxrHelper::at(helper),
            ..crate::LoadOptions::default()
        };
        let loaded = crate::load_lsp_project_with_options(&dir.path().join("P.fsproj"), &options)
            .expect("loads");
        let sources: Vec<(PathBuf, Arc<str>)> = loaded
            .parses
            .paths()
            .iter()
            .cloned()
            .zip(loaded.parses.texts().iter().cloned())
            .collect();
        let mut oracle = crate::UsesProjectOracle::default();
        let fcs = crate::parse_project_uses(
            &oracle.uses_project(&loaded).expect("FCS answers"),
            &sources,
        )
        .expect("parses");
        let comparison = crate::compare_project_uses(&loaded, &fcs);
        let mut run = |fcs: &[FileUses]| {
            crate::compare_project_handlers(
                &loaded,
                &options,
                NonZeroUsize::MIN,
                &mut oracle,
                fcs,
                &comparison,
            )
        };
        let grades = |report: &HandlerReport, file: usize, name: &str| -> BTreeSet<TypeVerdict> {
            report
                .probes
                .iter()
                .filter(|p| p.variant == Variant::Plain && p.file == sources[file].0)
                .filter(|p| p.name == name && p.handler == Handler::Hover)
                .filter_map(|p| p.hover_type.map(|g| g.verdict))
                .collect()
        };

        let control = run(&fcs);
        assert_eq!(control.divergences, Vec::new());
        assert_eq!(
            grades(&control, 0, "answer"),
            BTreeSet::from([TypeVerdict::Agrees])
        );
        assert_eq!(
            grades(&control, 1, "answer"),
            BTreeSet::from([TypeVerdict::Agrees])
        );
        assert_eq!(
            grades(&control, 1, "doubled"),
            BTreeSet::from([TypeVerdict::Withheld(
                Withheld::EarlierFileTypedAtDefinition
            )])
        );

        for (file, name, expected) in [
            (
                0,
                "answer",
                "the hover shows \"answer\" as type \"int\"; FCS's is \"string\"",
            ),
            (
                1,
                "answer",
                "the hover shows \"answer\" as type \"int\"; FCS's is \"string\"",
            ),
            (
                1,
                "doubled",
                "at its declaration in an earlier file, the hover shows",
            ),
        ] {
            let mut planted = fcs.clone();
            let mut count = 0;
            for u in planted[file].uses.iter_mut() {
                if u.name == name && !u.is_from_definition {
                    let value = u.value.as_mut().expect("FCS types a value");
                    value.type_canon = Some("System.String".to_string());
                    count += 1;
                }
            }
            assert_eq!(count, 1, "one use of `{name}` in file {file}");
            let report = run(&planted);
            let details: Vec<&str> = report
                .divergences
                .iter()
                .filter(|d| d.variant == Variant::Plain)
                .map(|d| d.detail.as_str())
                .collect();
            assert!(
                !details.is_empty() && details.iter().all(|d| d.contains(expected)),
                "file {file}, `{name}`: {details:#?}"
            );
        }
    }

    /// Two overloads of a referenced method share name, kind, arity and
    /// declaring entity; FCS's documentation signature tells these two
    /// (`Substring`'s, which differ in parameter types) apart, so a references
    /// answer for one that lists the other is wrong.
    #[test]
    fn two_overloads_of_a_referenced_member_are_two_symbols() {
        let text = "s.Substring(1) + s.Substring(1, 2)";
        let path = PathBuf::from("/p/A.fs");
        let record = |start: usize, sig: &str| {
            json!({
                "SymbolName": "Substring",
                "LogicalName": "Substring",
                "XmlDocSig": sig,
                "Range": {
                    "File": "/p/A.fs",
                    "Start": { "Line": 1, "Col": start },
                    "End": { "Line": 1, "Col": start + "Substring".len() },
                },
                "IsFromDefinition": false,
                "DeclRange": null,
                "Assembly": "System.Runtime",
                "FullName": "System.String.Substring",
                "SymbolKind": "member",
                "GenericArity": 0,
                "DeclaringPath": [{ "Name": "String", "Arity": 0 }],
                "DeclaringNamespace": "System",
                "IsConstructor": false,
                "IsCompilerGenerated": false,
                "Value": { "Kind": "member", "TypeCanon": null },
            })
        };
        let dump = json!({
            "Files": [{
                "Path": "/p/A.fs",
                "Diagnostics": [],
                "Uses": [
                    record(2, "M:System.String.Substring(System.Int32)"),
                    record(19, "M:System.String.Substring(System.Int32,System.Int32)"),
                ],
            }],
            "Diagnostics": [],
        });
        let sources = vec![(path.clone(), Arc::<str>::from(text))];
        let fcs = crate::parse_project_uses(&dump.to_string(), &sources).expect("parses");
        let [one, two] = fcs[0].uses.as_slice() else {
            panic!("{fcs:#?}")
        };
        assert_eq!(
            (&text[one.start..one.end], &text[two.start..two.end]),
            ("Substring", "Substring")
        );
        let paths = [path];
        let copy = Copy::new(Variant::Plain, &paths, vec![Arc::from(text)], &fcs);
        let at = |u: &ProjectUse| {
            json!({
                "uri": copy.uris[0],
                "range": {
                    "start": { "line": 0, "character": u.start },
                    "end": { "line": 0, "character": u.end },
                },
            })
        };

        let err = grade_references(&copy, two, &json!([at(one)]))
            .expect_err("the one-argument overload is not a use of the two-argument one");
        assert!(err.contains("is not a use of FCS's"), "{err}");
        assert_eq!(
            grade_references(&copy, two, &json!([at(two)])).map(|(o, _)| o),
            Ok(Outcome::Referenced)
        );

        let mut first_answers = HashMap::new();
        let only = |u: &ProjectUse| {
            BTreeSet::from([Located::Source {
                file: 0,
                start: u.start,
                end: u.end,
            }])
        };
        assert!(same_as_first_answer(&mut first_answers, one, only(one)));
        assert!(same_as_first_answer(&mut first_answers, two, only(two)));
        assert_eq!(first_answers.len(), 2);
    }

    /// A references answer of `null` or `[]`, asked with the declaration, is
    /// wrong: the server refuses where it has no list.
    #[test]
    fn an_empty_references_answer_is_wrong() {
        let path = PathBuf::from("/p/A.fs");
        let text = "let x = 1\n";
        let u = ProjectUse {
            name: "x".to_string(),
            logical_name: None,
            xml_doc_sig: None,
            value: None,
            start: 4,
            end: 5,
            is_from_definition: false,
            is_compiler_generated: false,
            decl: UseDecl::Unlocated,
            symbol_kind: None,
            assembly: None,
            full_name: None,
            hover_parent: None,
            declaring: None,
            generic_arity: None,
            is_constructor: false,
        };
        let fcs = [FileUses {
            in_no_file: std::sync::Arc::default(),
            path: path.clone(),
            diagnostics: Vec::new(),
            uses: vec![u.clone()],
        }];
        let paths = [path];
        let copy = Copy::new(Variant::Plain, &paths, vec![Arc::from(text)], &fcs);
        for empty in [json!([]), Value::Null] {
            assert!(
                grade_references(&copy, &u, &empty).is_err(),
                "{empty} is graded as a decline"
            );
        }
    }

    #[test]
    fn an_external_location_needs_an_absolute_uri_as_sent() {
        let paths = [PathBuf::from("/p/A.fs")];
        let copy = Copy::new(Variant::Plain, &paths, vec![Arc::from("let x = 1")], &[]);
        let location = |uri: &str| {
            let point = json!({"line":0, "character":0});
            read_locations(
                &copy,
                &json!({"uri":uri, "range":{"start":point, "end":point}}),
            )
        };
        assert_eq!(
            location("file:///p/A.fs"),
            Ok(vec![Located::Source {
                file: 0,
                start: 0,
                end: 0
            }])
        );
        // The escaped spelling names the same open source under a different URI.
        assert!(location("file:///p/%41.fs").is_err());
        for uri in ["file:///external/a%20b.fs", "untitled:Buffer.fsx"] {
            assert_eq!(location(uri), Ok(vec![Located::Elsewhere(uri.into())]));
        }
        for uri in [
            "file:///external/a b.fs",
            "file:///external/%ZZ.fs",
            "/external/a.fs",
        ] {
            assert!(location(uri).is_err(), "{uri}");
        }
    }

    #[test]
    fn external_locations_require_a_uri_and_an_ordered_range() {
        let copy = Copy::new(Variant::Plain, &[], vec![], &[]);
        let uri = "file:///external/B.fs";
        let start = json!({"line": 3, "character": 9});
        let end = json!({"line": 4, "character": 0});
        let valid = json!({"uri":uri, "range":{"start":start, "end":end}});
        assert_eq!(
            read_locations(&copy, &valid),
            Ok(vec![Located::Elsewhere(uri.into())])
        );
        let u = assembly_use("X", "member", Some("N.X"));
        assert_eq!(
            grade_definition(&copy, &u, &valid),
            Ok(Outcome::LocatedElsewhere)
        );
        let other = Copy::new(Variant::Perturbed, &[], vec![], &[]);
        let perturbed = PerturbedProject {
            files: vec![],
            fcs: Ok(vec![]),
        };
        for bad in [
            json!({"uri":uri}),
            json!({"uri":"bad uri","range":valid["range"]}),
            json!({"uri":uri,"range":[start, end]}),
            json!({"uri":uri,"range":[[3,9],[4,0]]}),
            json!({"uri":uri,"range":{"start":[3,9], "end":[4,0]}}),
            json!({"uri":uri,"range":{"start":[3,9], "end":end}}),
            json!({"uri":uri,"range":{"start":start, "end":[4,0]}}),
            json!({"uri":uri,"range":{"start":end, "end":start}}),
            json!({"uri":uri,"range":{"start":start, "end":{"line":3,"character":8}}}),
            json!({"uri":uri,"range":{"start":start, "end":{"line":4}}}),
            json!({"uri":uri,"range":{"start":start, "end":{"line":3,"character":"9"}}}),
            json!({"uri":uri,"range":{"start":start, "end":{"line":4,"character":2147483648_u32}}}),
        ] {
            // Identical answers survive the invariance comparison. Both copies
            // must still report the malformed definition as a divergence.
            let before = normalise(Handler::Definition, bad.clone());
            let after = without_appended(&other, &perturbed, &bad);
            assert_eq!(before, after);
            assert!(grade_definition(&copy, &u, &before).is_err(), "{bad}");
            assert!(grade_definition(&other, &u, &after).is_err(), "{bad}");
        }
    }

    fn assembly_use(name: &str, kind: &str, full_name: Option<&str>) -> ProjectUse {
        ProjectUse {
            name: name.to_string(),
            logical_name: None,
            xml_doc_sig: None,
            value: None,
            start: 0,
            end: name.len(),
            is_from_definition: false,
            is_compiler_generated: false,
            decl: UseDecl::Unlocated,
            symbol_kind: Some(kind.to_string()),
            assembly: Some("System.Runtime".to_string()),
            full_name: full_name.map(str::to_string),
            hover_parent: None,
            declaring: None,
            generic_arity: None,
            is_constructor: false,
        }
    }

    fn hover_parent(path: &[&str], arity: usize) -> Option<crate::HoverParent> {
        Some(crate::HoverParent {
            path: path.iter().map(|s| (*s).to_owned()).collect(),
            arity,
        })
    }

    fn try_assembly_hover(u: &ProjectUse, body: &str) -> Result<TypeVerdict, String> {
        let path = PathBuf::from("/p/A.fs");
        let text = u.name.as_str();
        let fcs = [FileUses {
            in_no_file: std::sync::Arc::default(),
            path: path.clone(),
            diagnostics: Vec::new(),
            uses: vec![u.clone()],
        }];
        let paths = [path];
        let copy = Copy::new(Variant::Plain, &paths, vec![Arc::from(text)], &fcs);
        let hover = json!({
            "contents": { "kind": "markdown", "value": body },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": text.len() },
            },
        });
        match grade_hover(&copy, 0, u, 0, &hover)? {
            (Outcome::Described, TypeGrade::Final(verdict)) => Ok(verdict),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    #[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
    fn fcs_hover_parents_preserve_literals_and_erase_measures() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Lib.fs");
        let source = r"namespace Demo
type ``A<B>`` =
    static member LiteralName = 1
type Measured<[<Measure>] 'u> =
    static member Scale(x: float<'u>) = x
module `` `` =
    let spaced = 1
";
        std::fs::write(&path, source).unwrap();
        let mut oracle = crate::spawn_uses_project_batch().unwrap();
        let request = json!({"paths":[path], "refs":[], "defines":[], "exclusiveRefs":false, "inputsMayChange":true});
        let dump = oracle.try_request(&request.to_string()).unwrap();
        oracle.finish(crate::CHILD_EXIT_GRACE);
        let records = crate::parse_project_uses(&dump, &[(path, Arc::from(source))]).unwrap();
        let file = &records[0];
        assert!(!file.has_error_diagnostics(), "{dump}");
        for (name, head, correct, wrong) in [
            ("LiteralName", "static member", "Demo.``A<B>``", "Demo.A"),
            (
                "Scale",
                "static member",
                "Demo.Measured",
                "Demo.Measured<'u>",
            ),
            ("spaced", "val", "Demo.`` ``", "Demo. "),
        ] {
            let u = file
                .uses
                .iter()
                .find(|u| u.name == name && u.is_from_definition)
                .expect(&dump);
            let grade = |parent: &str| {
                try_assembly_hover(u, &format!("`{head} {name}`\n\nin ``` {parent} ```"))
            };
            assert!(grade(correct).is_ok(), "{u:?}");
            assert!(grade(wrong).is_err(), "{u:?}");
        }
    }

    #[test]
    fn assembly_member_parents_match_the_declaring_arity() {
        let parent = "System.Collections.Immutable.ImmutableArray";
        for (head, kind) in [
            ("static val Empty: ImmutableArray<'T>", "field"),
            ("static member Empty: unit -> int", "member"),
        ] {
            for (expected, arguments) in ["", "<Map<int, string>>", "<int, string>"]
                .iter()
                .enumerate()
            {
                let full_name = format!("{parent}{arguments}.Empty");
                for full in [Some(full_name.as_str()), None] {
                    let mut u = assembly_use("Empty", kind, full);
                    u.hover_parent = hover_parent(
                        &["System", "Collections", "Immutable", "ImmutableArray"],
                        expected,
                    );
                    u.declaring = Some(crate::DeclaringEntity {
                        namespace: vec!["System".into(), "Collections".into(), "Immutable".into()],
                        path: vec![("ImmutableArray".into(), expected)],
                        is_constructor: false,
                    });
                    for (shown, suffix) in ["", "<'T>", "<'T, 'U>"].iter().enumerate() {
                        let body = format!("`{head}`\n\nin `{parent}{suffix}`");
                        assert_eq!(
                            try_assembly_hover(&u, &body).is_ok(),
                            shown == expected,
                            "{body:?} against {full:?} with arity {expected}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn quoted_parent_segments_preserve_literal_brackets_and_dots() {
        for (path, shown, other) in [
            (
                vec!["N", "Holder<Wrong>"],
                "N.``Holder<Wrong>``",
                "N.Holder",
            ),
            (vec!["N", "Holder"], "N.Holder", "N.``Holder<Wrong>``"),
            (vec!["N.Holder"], "``N.Holder``", "N.Holder"),
            (vec!["N", " "], "N.`` ``", "N. "),
        ] {
            let mut u = assembly_use("X", "field", Some(&format!("{}.X", path.join("."))));
            u.hover_parent = hover_parent(&path, 0);
            let grade = |parent: &str| {
                try_assembly_hover(&u, &format!("`static val X: int`\n\nin ``` {parent} ```"))
            };
            assert!(grade(shown).is_ok());
            assert!(grade(other).is_err());
        }
    }

    #[test]
    fn nested_parents_show_inherited_parameters_once_after_the_quoted_name() {
        let mut u = assembly_use(
            "X",
            "field",
            Some("Outer<int>.``Inner<A,B>``<Map<int, string> -> ``T>``>.X"),
        );
        u.hover_parent = hover_parent(&["Outer", "Inner<A,B>"], 2);
        u.declaring = Some(crate::DeclaringEntity {
            namespace: vec![],
            path: vec![("Outer`1".into(), 1), ("Inner<A,B>`1".into(), 2)],
            is_constructor: false,
        });
        let grade = |suffix: &str| {
            try_assembly_hover(
                &u,
                &format!("`static val X: int`\n\nin ``` Outer.``Inner<A,B>``{suffix} ```"),
            )
        };
        assert!(grade("<'T, 'U>").is_ok());
        assert!(grade("<'T\u{301}, 'U>").is_ok());
        for suffix in [
            "",
            "<'T>",
            "<'T, 'U, 'V>",
            "<>",
            "<'T, >",
            "<'T, '>",
            "<T, U>",
            "<'T,, 'U>",
            "<'T, 'U",
            "<'T, 'U> extra",
            "<'T><'U>",
            "<'T, 'U>.Inner",
            "<'T, 'U>>",
        ] {
            assert!(grade(suffix).is_err(), "{suffix:?}");
        }
    }

    #[test]
    fn assembly_parent_is_graded_only_in_the_paragraph_after_the_head() {
        for (head, kind, required) in [
            ("member", "member", true),
            ("static member", "member", true),
            ("abstract member", "member", true),
            ("static abstract member", "member", true),
            ("[<CLIEvent>] member", "member", true),
            ("[<CLIEvent>] static member", "member", true),
            ("static val", "field", true),
            ("static val mutable", "field", true),
            ("[<Literal>] static val", "field", true),
            ("[<VolatileField>] static val mutable", "field", true),
            ("val", "member", true),
            ("val", "field", true),
            ("val mutable", "field", true),
            ("[<Literal>] val", "field", true),
            ("type", "type", false),
            ("module", "module", false),
            ("exception", "type", false),
            ("union case", "unioncase", false),
        ] {
            let mut u = assembly_use("X", kind, Some("N.X"));
            u.hover_parent = hover_parent(&["N"], 0);
            for suffix in [
                "",
                "\n\nfrom M v1.0.0.0",
                "\n\nfrom M\n\nin `N`",
                "\n\nfrom M\n\nin `Wrong`",
                "\n\nfrom M\n\n⚠ Obsolete\n\nin Wrong",
                "\n\nfrom M\n\n⚠ Experimental: text\n\n\nDefined in `T.fs`, line 42\n\nin `Wrong`",
                "\n\n---\n\nin `N`",
            ] {
                for (context, expected) in [
                    ("", !required),
                    ("\n\nin `N`", true),
                    ("\n\nin `Wrong`", false),
                    ("\n\nin N", false),
                    ("\n\nin ` `", false),
                    ("\n\nin `N", false),
                    ("\n\nin `N` extra", false),
                    ("\n\nin `Wrong` extra", false),
                    ("\n\nextension member, in `N`", required),
                    ("\n\nrequired member, in `N`", required),
                    ("\n\nrequired member, in `Wrong`", false),
                    ("\n\nextension member, in N", false),
                    ("\n\nrequired member", false),
                    ("\n\nunknown, in `N`", false),
                    ("\n\nfrom M v1.0.0.0, in `Wrong`", false),
                ] {
                    let body = format!("`{head} X`{context}{suffix}");
                    assert_eq!(try_assembly_hover(&u, &body).is_ok(), expected, "{body:?}");
                }
            }
        }
    }

    #[test]
    fn a_member_requires_readable_context_even_without_an_fcs_full_name() {
        let mut u = assembly_use("X", "member", None);
        assert!(try_assembly_hover(&u, "`member X`\n\nin `N`").is_err());
        u.hover_parent = hover_parent(&["N"], 0);
        assert!(try_assembly_hover(&u, "`member X`\n\nin `N`").is_ok());
        for context in ["from M", "in ` `", "in `N` extra", "class, in `N`"] {
            assert!(try_assembly_hover(&u, &format!("`member X`\n\n{context}")).is_err());
        }
    }

    #[test]
    fn a_constructor_hover_describes_its_type_with_optional_context() {
        let mut u = assembly_use("T", "member", Some("N.T..ctor"));
        u.is_constructor = true;
        let grade = |context: &str| try_assembly_hover(&u, &format!("`type T`\n\n{context}"));
        assert!(grade(r"from Odd\`Name").is_ok());
        assert!(grade(r"from M\\`Wrong`").is_err());
        for kind in [
            "class",
            "interface",
            "enum",
            "delegate",
            "union",
            "record",
            "type abbreviation",
        ] {
            assert!(grade(kind).is_ok());
            assert!(grade(&format!("{kind}, in `N`")).is_ok());
            for bad in ["in `Wrong`", "in N", "in `N` trailing"] {
                assert!(grade(&format!("{kind}, {bad}")).is_err());
            }
        }
    }

    #[test]
    fn an_assembly_hover_shows_a_signature_withholds_it_or_has_none() {
        let mut write = assembly_use("WriteLine", "member", Some("System.Console.WriteLine"));
        write.hover_parent = hover_parent(&["System", "Console"], 0);
        let mut distance = assembly_use("Distance", "member", Some("M.T.Distance"));
        distance.hover_parent = hover_parent(&["M", "T"], 0);
        assert_eq!(
            try_assembly_hover(
                &write,
                "`static member WriteLine: value: string -> unit`\n\nin `System.Console`\n\n\
                 from System.Console v9.0.0.0\n\n---\n\nTypes not shown: a doc's own prose"
            )
            .unwrap(),
            TypeVerdict::ShownSignature
        );
        assert_eq!(
            try_assembly_hover(
                &distance,
                &format!(
                    "`member Distance with get`\n\nin `M.T`\n\n{}\n\nfrom M v1.0.0.0",
                    borzoi::handlers::hover::TypesWithheld::Measures.paragraph()
                )
            )
            .unwrap(),
            TypeVerdict::Withheld(Withheld::Measures)
        );
        assert_eq!(
            try_assembly_hover(
                &assembly_use("Console", "type", Some("System.Console")),
                "`type Console`\n\nclass, in `System`\n\nfrom System.Console v9.0.0.0"
            )
            .unwrap(),
            TypeVerdict::NotAValue
        );
    }

    #[test]
    fn names_compare_without_their_quoting() {
        assert_eq!(bare_name("'Types"), "Types");
        assert_eq!(bare_name("``café🦀``"), "café🦀");
        assert_eq!(bare_name("(+)"), "+");
        assert_eq!(bare_name("( *** )"), "***");
        assert_eq!(bare_qualified("A.Holder<_>.Value"), "A.Holder.Value");
        assert_eq!(bare_qualified("System.List<'T>.``Add``"), "System.List.Add");
        assert_eq!(
            bare_qualified("Demo.Holder<(int -> string)>.Empty"),
            "Demo.Holder.Empty"
        );
        assert_eq!(
            bare_qualified("Demo.Holder<int -> string>.Empty"),
            "Demo.Holder.Empty"
        );
    }

    #[test]
    fn a_hovered_name_keeps_a_quoted_separator() {
        assert_eq!(hovered_name("x : int"), "x");
        assert_eq!(hovered_name("x"), "x");
        assert_eq!(hovered_name("``a : b`` : int"), "``a : b``");
        assert_eq!(hovered_name("``a : b``"), "``a : b``");
    }

    #[test]
    fn a_code_span_is_read_whatever_its_fence() {
        assert_eq!(
            code_span("`x : int` — value"),
            Some(("x : int", " — value"))
        );
        assert_eq!(code_span("`` `a` `` — type"), Some(("`a`", " — type")));
        assert_eq!(code_span("plain"), None);
    }

    #[test]
    fn an_assembly_head_names_its_kind_and_symbol() {
        assert_eq!(
            assembly_head("static member WriteLine: value: string -> unit"),
            Some((&["member"][..], "WriteLine"))
        );
        assert_eq!(
            assembly_head("[<Struct; IsReadOnly>] type StringHandle"),
            Some((&["type"][..], "StringHandle"))
        );
        assert_eq!(
            assembly_head("val id<'T>: x: 'T -> 'T"),
            Some((&["field", "member"][..], "id"))
        );
        assert_eq!(
            assembly_head("val ( ** )<'T, 'U>: x: 'T * y: 'U -> 'T"),
            Some((&["field", "member"][..], "( ** )"))
        );
        assert_eq!(
            assembly_head("val (=)<'T>: x: 'T * y: 'T -> bool"),
            Some((&["field", "member"][..], "(=)"))
        );
        for head in [
            "[<Literal>] static val MaxValue: int",
            "static val MaxValue: int",
            "static val mutable MaxValue: int",
        ] {
            assert_eq!(
                assembly_head(head),
                Some((["field", "member"].as_slice(), "MaxValue"))
            );
        }
        assert_eq!(
            assembly_head("static abstract member Create: unit -> T"),
            Some((["member"].as_slice(), "Create"))
        );
        assert_eq!(assembly_head("new: unit -> Foo"), None);
    }
}
