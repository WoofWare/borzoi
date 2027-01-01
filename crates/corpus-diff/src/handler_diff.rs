//! Check what an LSP client sees when it asks about a symbol.
//!
//! [`crate::compare_project_uses`] checks which symbol Borzoi finds at a byte
//! offset. Even if that answer is right, a user might jump to the wrong file
//! or see the wrong type on hover. [`compare_handlers`] sends JSON requests to
//! the server and compares the replies with F# Compiler Service (FCS). It uses
//! [an independent implementation](crate::utf16) to convert between byte
//! offsets and LSP positions.
//!
//! # Where we put the cursor
//!
//! A full check asks for a definition, hover and references at the first,
//! middle and last character of a use. For example, if FCS reports a use
//! of `count`, we put the cursor on `c`, `u` and `t`. We skip positions
//! where another symbol could own the cursor.
//!
//! Some requests require type inference for the whole file. To keep the run
//! practical, we do the full check on a [sample] of uses and on uses affected
//! by edits. We also ask for the definition at the last character whenever
//! Borzoi found the right declaration in the project.
//!
//! # Which answers fail the run
//!
//! * **Definition.** A jump within the project must use the URI the client
//!   opened and select exactly the declaration FCS found. A symbol from a
//!   referenced assembly can only lead outside the project. If Borzoi found
//!   the right project declaration, the last-character request must return it.
//! * **Hover.** The range must contain the cursor. For a project symbol the
//!   range must also end where FCS's use ends. We check the symbol's name and
//!   kind and, where available, its qualified name in a referenced assembly.
//!   We [check displayed types](hover_type) for project values too. If a use
//!   shows no type, we may also check the declaration in an earlier file.
//!   The server must recognise that the file belongs to an evaluated project.
//! * **References.** We request references including the declaration. A list
//!   must be non-empty and contain no duplicates. Each location must match
//!   the declaration or a use of the same symbol. For example, if FCS reports
//!   `A.b`, the server may highlight just `b`. The reference must end at the
//!   same position and stay within the range FCS reported.
//! * **Protocol.** Positions in project files must correspond to byte offsets.
//!   The server can decline a references request with `RequestFailed`.
//!   Every other protocol error fails the check.
//!
//! # What the manifest records
//!
//! A handler can give a correct answer even when project resolution found
//! nothing. For example, the references handler can fall back to analysing
//! just the cursor's file. Asking from another file might then return a
//! different set of valid references.
//!
//! The manifest lists each request that differed from its
//! [expected outcome](expected_outcome). It also records unexpected
//! [hover type results](hover_type::TypeVerdict) and the
//! [number of records selected](Selected) in each file. A wrong answer
//! is a [failure](HandlerDivergence) even when regenerating the manifest.
//!
//! # Checking non-ASCII text
//!
//! In a [copy of the project](crate::perturb), we replace text in comments and
//! strings without changing the UTF-16 columns of the surrounding code. FCS
//! checks the copy too. If it finds different uses or declarations after we
//! adjust their byte offsets, the comparison fails.
//!
//! We repeat the full check wherever a substitution precedes a use or its
//! declaration on the same line. Replies must agree across copies, ignoring
//! the order of references and locations in added code. We check new uses in
//! any appended modules directly against FCS.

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

/// By default, [`sample`] selects roughly one in seven uses for all three
/// requests at all three positions. A stride of one selects every use.
pub const SAMPLE_STRIDE: NonZeroUsize = NonZeroUsize::new(7).expect("non-zero");

/// The version of the project the server received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Variant {
    /// The original sources.
    Plain,
    /// The [edited sources](crate::perturb) containing non-ASCII text.
    Perturbed,
}

impl Variant {
    /// The name used for this version in the manifest.
    pub fn label(self) -> &'static str {
        match self {
            Variant::Plain => "plain",
            Variant::Perturbed => "perturbed",
        }
    }
}

/// The cursor position within a use. Each position points to the start of a
/// character. For even lengths, `Middle` selects the second of the two central
/// characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Probe {
    First,
    Middle,
    Last,
}

impl Probe {
    const ALL: [Probe; 3] = [Probe::First, Probe::Middle, Probe::Last];

    /// The name used for this position in the manifest.
    pub fn label(self) -> &'static str {
        match self {
            Probe::First => "first",
            Probe::Middle => "middle",
            Probe::Last => "last",
        }
    }
}

/// The LSP request sent at a [`Probe`] position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Handler {
    Definition,
    Hover,
    References,
}

impl Handler {
    const ALL: [Handler; 3] = [Handler::Definition, Handler::Hover, Handler::References];

    /// The name used for this request in the manifest.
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

/// What we know about a use before sending a request to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expectation {
    /// Borzoi resolved the name and agreed with FCS. Records where the
    /// symbol was declared and how Borzoi found it.
    Served(Graded, AnswerSurface),
    /// FCS identified the symbol, but Borzoi's project analysis didn't.
    Declined(Graded),
    /// The use is in code added to the copy, so we only have FCS's answer.
    Fresh(Graded),
}

impl Expectation {
    /// The manifest label, including whether the symbol came from this
    /// project or a referenced assembly.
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

/// How the handler responded to one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// The server returned no definition or hover, or it declined to list
    /// references with `RequestFailed`.
    Declined,
    /// Go-to-definition found the declaration FCS reported.
    Located,
    /// Go-to-definition pointed outside the project for a symbol from
    /// a referenced assembly. FCS doesn't verify that location.
    LocatedElsewhere,
    /// Hover described the symbol FCS reported.
    Described,
    /// We couldn't read the heading of a hover for a referenced assembly,
    /// so we only checked its range.
    DescribedUnread,
    /// Hover explained why no definition was available.
    Explained,
    /// Hover gave other information, such as the type of an expression.
    Other,
    /// The server returned one or more references and FCS confirmed each one.
    Referenced,
    /// FCS confirmed each reference, but an earlier request for the same
    /// symbol returned a different set.
    ReferencedDifferently,
    /// The answer failed a check. See [`HandlerDivergence`] for details.
    Wrong,
}

impl Outcome {
    /// The name used for this result in the manifest.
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

/// Predict how this handler should respond given what we know about a use.
/// For example, if project analysis declined to resolve it, we expect hover to
/// [explain why](Outcome::Explained). The manifest records each exception.
pub fn expected_outcome(handler: Handler, expectation: Expectation) -> Outcome {
    // Keep one expected answer per case. If two answers both counted
    // as expected, two records could exchange answers without changing
    // a line in the manifest.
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

/// Does this reply match the [`expected_outcome`] for the request?
pub fn consistent(handler: Handler, expectation: Expectation, outcome: Outcome) -> bool {
    outcome == expected_outcome(handler, expectation)
}

/// A request at one position, the expected result and the actual outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeItem {
    pub variant: Variant,
    /// The source path as it appears in the loaded project.
    pub file: PathBuf,
    /// The half-open byte range of the use in this copy of the file.
    pub range: (usize, usize),
    pub name: String,
    pub handler: Handler,
    pub probe: Probe,
    pub expectation: Expectation,
    pub outcome: Outcome,
    /// How the hover described the symbol's type. `None` for other requests.
    pub hover_type: Option<HoverType>,
}

/// A handler returned a wrong answer, or the edits changed what FCS resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerDivergence {
    pub variant: Variant,
    pub file: PathBuf,
    pub range: (usize, usize),
    pub name: String,
    /// The request and cursor position. `None` if the two sets of FCS
    /// records disagreed before we could query the server.
    pub asked: Option<(Handler, Probe)>,
    pub detail: String,
}

impl HandlerDivergence {
    /// Describe the failure and identify the file, byte range and symbol.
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

/// Why we couldn't check the handlers on the edited project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PerturbedSkip {
    /// We couldn't run FCS on the copy or read its response.
    Fcs(String),
    /// FCS found errors in the copy. Each distinct error appears once.
    FcsErrors(Vec<PerturbedError>),
}

/// An error FCS reported while checking the edited project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PerturbedError {
    /// FCS identified the file, line and column. Both numbers start at one.
    Located {
        file: PathBuf,
        line: u32,
        col: u32,
        number: i32,
    },
    /// FCS reported an error without a source file.
    InNoFile { number: i32 },
}

/// Results of checking the LSP handlers on one project and its edited copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandlerReport {
    pub probes: Vec<ProbeItem>,
    pub divergences: Vec<HandlerDivergence>,
    /// Why we skipped requests on the edited copy, if FCS couldn't check it.
    pub perturbed_skip: Option<PerturbedSkip>,
    /// Source texts for interpreting byte ranges in the edited copy.
    pub perturbed_texts: Vec<Arc<str>>,
    /// Files skipped because the server treats them as part of another project.
    pub owned_elsewhere: Vec<PathBuf>,
    /// How many FCS records we selected in each file for a full check.
    pub selected: BTreeMap<PathBuf, Selected>,
}

/// Counts used to check that each run selects the same number of records in
/// a file. Selection uses only the source text and FCS results. It includes
/// records the subsequent comparison may skip, so the counts can exceed the
/// number of uses we actually check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selected {
    /// The size of the [sample] in the original file.
    pub plain: usize,
    /// Uses affected by substitutions, plus eligible uses in appended
    /// code. Zero when FCS couldn't check the edited project.
    pub perturbed: usize,
}

/// Identify a use in both copies by its original file, byte range and FCS name.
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
    /// The source paths from the project, in compilation order.
    paths: &'a [PathBuf],
    texts: Vec<Arc<str>>,
    starts: Vec<Vec<usize>>,
    /// The URI each source was opened under.
    uris: Vec<String>,
    /// FCS records for each source, or `None` if FCS skipped it or reported errors.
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

    /// Convert both ends of a JSON `Range` to byte offsets in `file`.
    fn byte_range(&self, file: usize, range: &Value) -> Option<(usize, usize)> {
        let at = |p: &Value| -> Option<usize> {
            let line = u32::try_from(p["line"].as_u64()?).ok()?;
            let character = u32::try_from(p["character"].as_u64()?).ok()?;
            offset_of(&self.texts[file], &self.starts[file], line, character)
        };
        Some((at(&range["start"])?, at(&range["end"])?))
    }
}

/// A location returned by the server, either in an open file or elsewhere.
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
            match copy.file_of_uri(uri) {
                Some(file) => match copy.byte_range(file, &loc["range"]) {
                    Some((start, end)) if start <= end => Ok(Located::Source { file, start, end }),
                    _ => Err(format!("invalid range for {uri}: {}", loc["range"])),
                },
                None if names_an_open_source(copy, uri) => Err(format!(
                    "{uri} points to a file the client already opened with a different URI"
                )),
                None => Ok(Located::Elsewhere(uri.to_string())),
            }
        })
        .collect()
}

/// Does this URI refer to a file the client already has open?
/// A second URI for the same file could open a second buffer.
fn names_an_open_source(copy: &Copy<'_>, uri: &str) -> bool {
    lsp_types::Uri::parse(uri)
        .ok()
        .and_then(|u| u.to_file_path().ok())
        .is_some_and(|path| {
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

/// Does another FCS record cover this position with an equally short
/// or shorter range? Ignore constructors and identical ranges. Include
/// both endpoints when checking for overlap.
fn has_competing_use(file: &FileUses, u: &ProjectUse, byte: usize) -> bool {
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

    fn definition_at_last_character() -> Self {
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

/// A use to check, with byte offsets in the copy being tested.
struct Target<'a> {
    file: usize,
    use_: &'a ProjectUse,
    key: RecordKey,
    expectation: Expectation,
    ask: Ask,
}

/// Each request's exact answer, kept to compare the two runs.
type Answers = HashMap<(RecordKey, Handler, Probe), Value>;

/// Select roughly one record in `stride` from a single file. Supply the file's
/// [`sample_key`] and each use's start byte, end byte and name.
///
/// For example, if `count` appears three times, the choice for its second
/// occurrence depends on the file, the name `count` and its place in that
/// sequence. Adding a blank line above it shifts byte offsets but selects
/// the same occurrences. Duplicate records at one range with the same name
/// are always selected together.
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

/// Hash each part followed by a zero byte using 64-bit FNV-1a.
fn fnv1a<const N: usize>(parts: [&[u8]; N]) -> u64 {
    // Rust's default hash can change across releases. Fix the algorithm
    // here so a toolchain update can't change the sample in the manifest.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in parts.into_iter().flat_map(|p| p.iter().copied().chain([0])) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Return a name for [`sample`] that stays the same across checkouts.
/// Pass the project file and the source file. Sources under the project
/// directory use a relative path. Other sources use only the file name.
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

/// Exclude definitions, empty ranges and compiler-generated uses.
fn is_source_use(u: &ProjectUse) -> bool {
    !u.is_from_definition && u.start < u.end && !u.is_compiler_generated
}

/// Send each planned request to the server and check the response.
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
            if has_competing_use(file, u, byte) {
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
                        "Borzoi resolved this use correctly, but go-to-definition returned \
                         nothing at its last character"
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

/// Check whether hover shows the right type at a declaration in an earlier
/// file. Report a wrong type against the use that led us to the declaration.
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

/// Extract the type from the first line of a project hover, if present.
/// For example, `` `x : int` — value `` gives `int`.
fn shown_project_type(body: &str) -> Option<&str> {
    let first = body.split("\n\n").next()?;
    let (content, after) = code_span(first)?;
    ValueLabel::of_label(after.strip_prefix(" — ")?)?;
    content[hovered_name(content).len()..].strip_prefix(" : ")
}

/// The result of checking a hover's type, or the earlier declaration
/// we need to check to explain why this use shows no type.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeGrade {
    Final(TypeVerdict),
    AtDefinition(DeclSite),
}

/// Make two replies comparable by ignoring the order of references.
fn normalise(handler: Handler, value: Value) -> Value {
    match (handler, value) {
        (Handler::References, Value::Array(mut items)) => {
            items.sort_by_key(|item| item.to_string());
            Value::Array(items)
        }
        (_, value) => value,
    }
}

/// A declaring entity's namespace, compiled names, generic arities and
/// whether the use calls a constructor.
type DeclaringKey = (Vec<String>, Vec<(String, usize)>, bool);

/// The facts FCS must report in common for us to count two uses of one symbol.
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

/// Which overload a use of a member in a referenced assembly refers to.
/// The documentation signature distinguishes parameter types but omits the
/// return type. Two conversions differing only in return type therefore count
/// as uses of the same symbol.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Overload {
    /// This use doesn't require an overload check.
    NotGraded,
    /// FCS reported the documentation signature of the chosen overload.
    Signature(String),
    /// FCS supplied no signature. This can only match another use without one.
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
    // FCS's FullName includes the type arguments at the use site, so
    // ImmutableArray<int>.Empty and ImmutableArray<string>.Empty have
    // different names. The declaring type's compiled name and arity
    // identify the same member in both cases. When we use the full name
    // instead, kind and arity distinguish a type from its companion
    // module and IComparable from IComparable<'T>.
    let (kind, arity, declaring) = match &u.declaring {
        // Find-references treats T(x) as a use of T. Match constructors
        // and types by full name and arity because FCS can report
        // different declaring paths for the two uses.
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

/// Which FCS symbol kinds are compatible with this project hover label?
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

/// Strip a type parameter's leading tick, an identifier's backticks
/// or the parentheses around an operator.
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

/// Remove quoting and generic arguments before comparing the qualified
/// names in a hover and an FCS record.
fn bare_qualified(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    let mut previous = None;
    for c in name.replace("``", "").chars() {
        match c {
            '<' => depth += 1,
            // In Holder<int -> string>, the arrow doesn't end the argument.
            '>' if depth > 0 && previous != Some('-') => depth -= 1,
            c if depth == 0 => out.push(c),
            _ => {}
        }
        previous = Some(c);
    }
    out
}

/// Extract the identifier from `name` or `name : type`. A quoted name
/// can itself contain ` : `.
fn hovered_name(head: &str) -> &str {
    if let Some(quoted) = head.strip_prefix("``")
        && let Some(close) = quoted.find("``")
    {
        return &head[..close + 4];
    }
    head.split(" : ").next().unwrap_or(head)
}

/// Split off the first Markdown code span, removing its delimiters.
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

/// Read the name and possible FCS symbol kinds from the heading of a hover
/// for a symbol in a referenced assembly.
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
        ("val mutable ", &["field", "member"]),
        ("val ", &["field", "member"]),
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

/// Check which symbol the hover describes and what type it shows.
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
        .ok_or_else(|| format!("invalid hover range: {}", value["range"]))?;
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
                "hover says the project failed to load even though it loaded successfully"
                    .to_string(),
            );
        }
        return final_(Outcome::Explained, TypeVerdict::ResolverDeclined);
    }
    let mut paragraphs = body.split("\n\n");
    let first = paragraphs.next().unwrap_or_default();
    let (content, after) =
        code_span(first).ok_or_else(|| format!("a hover with no code span: {body:?}"))?;
    let check = |name: &str, kinds: &[&str]| -> Result<(), String> {
        if bare_name(name) != bare_name(&u.name) {
            return Err(format!(
                "hover returned {first:?} for a symbol FCS calls {:?}",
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
                "hover returned {first:?} ({kinds:?}), but FCS identified {:?} as a {kind}",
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
                "hover range {start}..{end} must end at the same byte as FCS's range \
                 {}..{} and start within it",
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
    let verdict = if !kinds.iter().any(|k| matches!(*k, "member" | "field")) {
        TypeVerdict::NotAValue
    } else if let Some(why) = hover_type::assembly_withheld(signature) {
        TypeVerdict::Withheld(why)
    } else {
        TypeVerdict::ShownSignature
    };
    // The context line names where the symbol is declared: `in X.Y`, possibly
    // after a kind (`class, in X.Y`).
    let context = paragraphs
        .next()
        .and_then(|p| p.split_once("in ").map(|(_, rest)| rest))
        .and_then(|rest| code_span(rest).map(|(c, _)| c));
    if let (Some(context), Some(full_name)) = (context, u.full_name.as_deref()) {
        let ours = bare_qualified(&format!("{context}.{name}"));
        let theirs = bare_qualified(full_name);
        // A constructor's full name is its type's, with the constructor after.
        let theirs = match theirs.strip_suffix("..ctor") {
            Some(type_name) if u.is_constructor => type_name.to_string(),
            _ => theirs,
        };
        if ours != theirs {
            return Err(format!(
                "hover returned {first:?} in {context:?}, naming {ours} where FCS found {theirs}"
            ));
        }
    }
    final_(Outcome::Described, verdict)
}

/// Only `RequestFailed` on a references request means the server declined
/// to answer. Report every other protocol error as a failure.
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

/// Keep the error code and message for comparison across the two copies.
fn error_answer(error: &ServerError) -> Value {
    json!({ "error": { "code": error.code, "message": error.message } })
}

/// Check each reference against FCS and return the set of locations so
/// we can compare it with requests at other uses of the same symbol.
fn grade_references(
    copy: &Copy<'_>,
    u: &ProjectUse,
    value: &Value,
) -> Result<(Outcome, BTreeSet<Located>), String> {
    let locations = read_locations(copy, value)?;
    // The request includes the declaration. If the server can't list
    // references, it must decline explicitly with RequestFailed.
    if locations.is_empty() {
        return Err(format!(
            "references returned {value}. Expected at least the declaration or a RequestFailed error"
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
    if let Some(missing) = missing_type_use(copy, u, &seen) {
        return Err(missing);
    }
    Ok((Outcome::Referenced, seen))
}

/// `text` from its first character that is neither blank nor in a comment
/// (`// …` to the line's end, `(* … *)`).
fn after_blanks_and_comments(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        if let Some(rest) = trimmed.strip_prefix("//") {
            text = rest.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(rest) = trimmed.strip_prefix("(*") {
            text = rest.split_once("*)").map_or("", |(_, after)| after);
        } else {
            return trimmed;
        }
    }
}

/// For a type the project declares, the first use FCS reports of it in an
/// implementation file that `listed` leaves out, described. A use of the
/// type is a record of the type or a call of one of its constructors (F#
/// counts `T 3` as a use of `T`): the same [`symbol_id`] but for the
/// declaration, which is a constructor's own for an explicit `new`. A place
/// is listed when a location covers exactly the use's range or is its last
/// identifier. A record of a generic type's application (`T<int>`, with
/// blanks or comments before the `<` too) that starts with a record of the
/// type is the same place as that one. Signature files are outside the claim (#2208): a type F#
/// declares in one isn't checked, and a signature file's uses aren't
/// required. Nor are the uses in a file FCS reported errors in, whose
/// records aren't kept.
fn missing_type_use(copy: &Copy<'_>, u: &ProjectUse, listed: &BTreeSet<Located>) -> Option<String> {
    let is_signature = |path: &Path| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("fsi"))
    };
    let is_type = |o: &ProjectUse| o.is_constructor || o.symbol_kind.as_deref() == Some("type");
    if !is_type(u) || !matches!(&u.decl, UseDecl::InProject(d) if !is_signature(&d.file)) {
        return None;
    }
    let key = |o: &ProjectUse| SymbolId {
        decl: None,
        ..symbol_id(o)
    };
    let id = key(u);
    for (file, fcs) in copy.fcs.iter().enumerate() {
        let Some(fcs) = fcs else { continue };
        if is_signature(&copy.paths[file]) {
            continue;
        }
        let text = &copy.texts[file];
        let of_the_type: Vec<&ProjectUse> = fcs
            .uses
            .iter()
            .filter(|o| !o.is_compiler_generated && is_type(o) && key(o) == id)
            .collect();
        for &o in &of_the_type {
            // `new T<int>(3)` gives a record of `T` and one of `T<int>`, at
            // one place: the application's record is its head's.
            let applied = of_the_type.iter().any(|head| {
                head.start == o.start
                    && head.end < o.end
                    && text
                        .get(head.end..o.end)
                        .is_some_and(|rest| after_blanks_and_comments(rest).starts_with('<'))
            });
            if applied {
                continue;
            }
            let found = listed.iter().any(|l| {
                matches!(l, Located::Source { file: f, start, end }
                    if *f == file && o.start <= *start && *end == o.end)
            });
            if !found {
                return Some(format!(
                    "{}:{}..{} {:?} is a use of FCS's {:?} that the list leaves out",
                    copy.paths[file].display(),
                    o.start,
                    o.end,
                    &copy.texts[file][o.start..o.end],
                    u.name,
                ));
            }
        }
    }
    None
}

/// Does this set of references match the first one we saw for the symbol?
/// Store the first set and return `true` if we haven't seen the symbol yet.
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

/// Index project matches and deferrals by their original source ranges and names.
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

/// An [edited copy](crate::perturb) of the project and the result of checking
/// that copy with FCS.
pub struct PerturbedProject {
    /// One edited file per source, in compilation order.
    pub files: Vec<Perturbed>,
    /// FCS results with byte offsets in the edited files and paths from
    /// the original project, or the reason we couldn't check the copy.
    pub fcs: Result<Vec<FileUses>, PerturbedSkip>,
}

/// Check definition, hover and references requests for one project that FCS
/// successfully checked. Pass the original FCS records as `fcs` and the result
/// of [`crate::compare_project_uses`] as `comparison`.
///
/// Supply `paths`, `texts`, `owned` and `sample_keys` in compilation order, with
/// one entry per source file. If the server treats a shared file as belonging
/// to another project, set its `owned` entry to `false` to skip requests there.
/// Use [`sample_key`] for each file and [`SAMPLE_STRIDE`] for the default sample.
///
/// `start_server` must create a fresh server for this project. We call it once
/// for the original sources and again if we can check the edited copy. See
/// the [module documentation](crate::handler_diff) for how we choose positions
/// and compare replies.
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
                .filter(|u| is_source_use(u))
                .map(|u| (u.start, u.end, u.name.as_str())),
            sample_stride,
        );
        let mut selected = Selected::default();
        for u in uses.uses.iter().filter(|u| is_source_use(u)) {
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
                ask.merge(Ask::definition_at_last_character());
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
    check_mapped_uses(&plain, &copy, perturbed, &index, &mut report);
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
        for u in uses
            .uses
            .iter()
            .filter(|u| is_source_use(u) && u.start >= at)
        {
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

    // The original positions stayed the same. Compare replies after
    // removing any extra references from the appended code. For example,
    // an appended module can add a use of String.length.
    let mut keys: Vec<_> = perturbed_answers.keys().collect();
    keys.sort();
    for key in keys {
        let Some(before) = plain_answers.get(key) else {
            continue;
        };
        let after = &without_appended_locations(&copy, perturbed, &perturbed_answers[key]);
        if before != after {
            let (record, handler, probe) = key;
            report.divergences.push(HandlerDivergence {
                variant: Variant::Perturbed,
                file: paths[record.file].clone(),
                range: (record.start, record.end),
                name: record.name.clone(),
                asked: Some((*handler, *probe)),
                detail: format!(
                    "the reply changed from {before} to {after} even though the edits \
                     preserved the LSP positions"
                ),
            });
        }
    }
    report
}

/// Remove locations in appended code before comparing the replies.
/// Leave other answers unchanged.
fn without_appended_locations(
    copy: &Copy<'_>,
    perturbed: &PerturbedProject,
    value: &Value,
) -> Value {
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

/// Check that FCS still finds the same uses and declarations at their
/// new byte offsets. Only appended code can introduce extra records.
fn check_mapped_uses(
    plain: &Copy<'_>,
    copy: &Copy<'_>,
    perturbed: &PerturbedProject,
    index: &HashMap<&Path, usize>,
    report: &mut HandlerReport,
) {
    /// Fields to compare after mapping byte offsets into the edited copy.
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
                "FCS reported different symbol uses after the edits. Examples of changed counts \
                 (expected {missing:?}, got {extra:?})"
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Use a small alphabet so several ranges can have the same name.
    fn records() -> impl Strategy<Value = Vec<(usize, usize, String)>> {
        prop::collection::btree_map((0usize..400, 1usize..6), "[a-e]", 0..60).prop_map(|m| {
            m.into_iter()
                .map(|((start, len), name)| (start, start + len, name))
                .collect()
        })
    }

    proptest! {
        /// A blank line or a byte-order mark at the start of a file moves
        /// every record by the same number of bytes. The sample should still
        /// contain the same uses.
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

        /// FCS may report both an attribute and its constructor at one
        /// range. Include both records in the sample or neither.
        #[test]
        fn a_record_and_its_duplicate_are_sampled_together(records in records()) {
            let stride = NonZeroUsize::new(3).expect("non-zero");
            let doubled = records.iter().chain(&records).map(|(s, e, n)| (*s, *e, n.as_str()));
            let once = records.iter().map(|(s, e, n)| (*s, *e, n.as_str()));
            prop_assert_eq!(sample("Teq.fs", doubled, stride), sample("Teq.fs", once, stride));
        }
    }

    /// Only a references request can decline with `RequestFailed`.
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

    /// Check that the fraction of records selected is close to one in seven.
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

    /// Deliberately give FCS's record the wrong type. The comparison must
    /// detect the disagreement at a use in the same or a later file. If
    /// hover omits the type at a later use, it must detect the disagreement
    /// at the declaration instead. Check the unmodified records first.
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

    /// The two overloads of `Substring` have different parameter types.
    /// Reporting a reference to one as a use of the other must fail.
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

    /// The request includes the declaration. Returning `null` or `[]`
    /// would tell the client that there are no uses.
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

    /// Check a hover over a single line that uses one symbol from a
    /// referenced assembly. The FCS record spans the entire line.
    fn grade_assembly_hover(text: &str, name: &str, kind: &str, body: &str) -> TypeVerdict {
        let path = PathBuf::from("/p/A.fs");
        let u = ProjectUse {
            name: name.to_string(),
            logical_name: None,
            xml_doc_sig: None,
            value: None,
            start: 0,
            end: text.len(),
            is_from_definition: false,
            is_compiler_generated: false,
            decl: UseDecl::Unlocated,
            symbol_kind: Some(kind.to_string()),
            assembly: Some("System.Runtime".to_string()),
            full_name: None,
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
        let hover = json!({
            "contents": { "kind": "markdown", "value": body },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": text.len() },
            },
        });
        match grade_hover(&copy, 0, &u, 0, &hover) {
            Ok((Outcome::Described, TypeGrade::Final(verdict))) => verdict,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_assembly_hover_shows_a_signature_withholds_it_or_has_none() {
        assert_eq!(
            grade_assembly_hover(
                "WriteLine",
                "WriteLine",
                "member",
                "`static member WriteLine: value: string -> unit`\n\nin `System.Console`\n\n\
                 from System.Console v9.0.0.0\n\n---\n\nTypes not shown: a doc's own prose"
            ),
            TypeVerdict::ShownSignature
        );
        assert_eq!(
            grade_assembly_hover(
                "Distance",
                "Distance",
                "member",
                &format!(
                    "`member Distance with get`\n\nin `M.T`\n\n{}\n\nfrom M v1.0.0.0",
                    borzoi::handlers::hover::TypesWithheld::Measures.paragraph()
                )
            ),
            TypeVerdict::Withheld(Withheld::Measures)
        );
        assert_eq!(
            grade_assembly_hover(
                "Console",
                "Console",
                "type",
                "`type Console`\n\nclass, in `System`\n\nfrom System.Console v9.0.0.0"
            ),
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
        assert_eq!(assembly_head("new: unit -> Foo"), None);
    }
}
