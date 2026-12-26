//! LSP request handlers — one module per request method, plus shared helpers
//! that map between sema's byte-offset world and LSP's
//! (line, UTF-16 column) world.

use crate::uri::UriExt as _;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use borzoi_cst::syntax::{AstNode, Expr, ImplFile, SyntaxNode};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{
    AssemblyEnv, DefKind, InferredFile, ProjectItems, Resolution, ResolvedFile, SyntaxRecovery, Ty,
    resolve_file,
};
use lsp_types::{Location, Range, SymbolInformation, SymbolKind, Uri};

use crate::position::{LineIndex, is_cursor_offset};
use crate::vfs::Vfs;

pub mod completion;
pub mod definition;
pub mod definition_availability;
pub mod diagnostic;
pub mod document_symbol;
pub mod hover;
pub mod references;
pub mod semantic_tokens;
pub mod workspace_diagnostic;
pub mod workspace_symbol;

/// The env a buffer analysed alone resolves against: it read no reference,
/// and says so. An empty env that claimed to be complete would let a use
/// commit to the file's own declaration where a later `open` brings in a
/// namesake from an assembly or file the analysis never read
/// (`borzoi_sema::DeferredReason::IncompleteAssemblies`).
///
/// Hover, its explanation, go-to-definition, find-references and semantic
/// tokens use it whenever they analyse a buffer alone; the outline
/// ([`file_export_symbols`]), which lists declarations and resolves no use,
/// does not.
pub fn single_file_env() -> AssemblyEnv {
    let mut env = AssemblyEnv::default();
    // Both marks, as `crate::semantic::build_env` applies them to a
    // reference it could not read.
    env.mark_referenced_assemblies_incomplete();
    env.mark_extension_surface_unknowable();
    env
}

/// `file` resolved on its own: no project's items, against
/// [`single_file_env`], without inference, as hover, references and
/// go-to-definition read a file no project's folds serve. Each call is one
/// `single_file.resolve` span, so a request's resolutions can be counted.
pub(crate) fn resolve_alone(file: &ImplFile) -> ResolvedFile {
    let _span = tracing::info_span!("single_file.resolve").entered();
    resolve_file(
        file,
        &ProjectItems::default(),
        &single_file_env(),
        &SyntaxRecovery::without_inference(),
    )
}

/// A byte range as an LSP [`Range`] over `text`.
pub fn range_to_lsp(text: &str, range: TextRange) -> Range {
    indexed_range_to_lsp(&LineIndex::new(text), range)
}

/// [`range_to_lsp`] over the text `index` indexes: what a caller converting
/// many ranges of one text uses, paying for the text once.
pub fn indexed_range_to_lsp(index: &LineIndex, range: TextRange) -> Range {
    Range {
        start: index.position(usize::from(range.start())),
        end: index.position(usize::from(range.end())),
    }
}

/// The top-level exported symbols of one parsed file ([`OutlineEntry`]), in
/// source order. Shared by `textDocument/documentSymbol` and
/// `workspace/symbol` so both surface exactly the same set: every export sema
/// records whose [`DefKind`] maps to a listable [`SymbolKind`] (parameters and
/// pattern-locals are dropped via [`symbol_kind_for`]).
///
/// Resolution runs with an empty [`ProjectItems`] and a default [`AssemblyEnv`]
/// because a file's *outline* — the names it declares and where — does not
/// depend on what those names resolve to elsewhere. Cross-file / cross-assembly
/// enrichment changes resolution, not the outline.
pub fn file_export_symbols(
    text: &str,
    file: &ImplFile,
    recovery: &SyntaxRecovery,
) -> Vec<OutlineEntry> {
    #[cfg(any(test, feature = "test-support"))]
    outline_counts::raise();
    let env = AssemblyEnv::default();
    let resolved = resolve_file(file, &ProjectItems::default(), &env, recovery);
    let lines = LineIndex::new(text);
    resolved
        .exports()
        .iter()
        .filter_map(|export| {
            // A single-file resolve materialises no signature surface, so
            // every export's def is in this file's own arena.
            let def = resolved.def(export.def()?);
            // Skip active-pattern **case** handles: these are cross-file identity
            // exports (Stage 3a), each pointing at the shared recognizer span with
            // kind [`DefKind::ActivePattern`], so listing them would advertise
            // `(|Even|Odd|)` as two duplicate `FUNCTION` symbols at one range. The
            // recognizer's own outline symbol is a separate concern (it is not an
            // export); until it lands the AP contributes no outline entry.
            if def.kind == DefKind::ActivePattern {
                return None;
            }
            let kind = symbol_kind_for(def.kind)?;
            let name = def.spelling(&env).into_owned();
            Some(OutlineEntry {
                search_key: name.to_lowercase(),
                name,
                kind,
                range: indexed_range_to_lsp(&lines, def.range),
            })
        })
        .collect()
}

/// One listed export of a file's outline ([`file_export_symbols`]): a pure
/// function of the parse and the recovery reading, so a parse keeps its
/// outline ([`crate::parses::SourceParse::outline`]). The URI it is reported
/// under is not part of it: which spelling of a path a client holds open
/// moves with the buffers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    /// The name as declared.
    pub name: String,
    /// [`Self::name`] lowercased (Unicode), what `workspace/symbol` matches a
    /// query against.
    pub search_key: String,
    /// The listed kind ([`symbol_kind_for`]).
    pub kind: SymbolKind,
    /// The binder's range in the parsed text.
    pub range: Range,
}

/// The outlines [`file_export_symbols`] computed on the calling thread, for a
/// test that counts the work a request does.
#[cfg(any(test, feature = "test-support"))]
pub mod outline_counts {
    use std::cell::Cell;

    std::thread_local! {
        static COMPUTED: Cell<u64> = const { Cell::new(0) };
    }

    /// How many outlines this thread has computed.
    pub fn computed() -> u64 {
        COMPUTED.get()
    }

    /// Count one outline computed on this thread.
    pub(super) fn raise() {
        COMPUTED.set(COMPUTED.get() + 1);
    }
}

/// Map a sema [`DefKind`] to an LSP [`SymbolKind`]. Returns `None` for kinds
/// that should not appear in a symbol list (parameters, match-clause locals).
/// Top-level exports today are always [`DefKind::Value`], but the match stays
/// exhaustive against sema's enum evolving.
pub fn symbol_kind_for(kind: DefKind) -> Option<SymbolKind> {
    match kind {
        DefKind::Value { is_function: true } => Some(SymbolKind::FUNCTION),
        DefKind::Value { is_function: false } => Some(SymbolKind::VARIABLE),
        // A `type` definition — abbreviation, record, union, enum, or class. We
        // do not yet distinguish those sub-kinds in `Def`, so `CLASS` is the
        // umbrella LSP kind (refine to `STRUCT`/`ENUM`/`INTERFACE` once the
        // repr is carried on the def).
        DefKind::Type => Some(SymbolKind::CLASS),
        // A union case is a constructor in the value namespace; `ENUM_MEMBER` is
        // the closest LSP symbol kind. Cases are not exported as items yet, so
        // this arm is reached only once cross-file case export lands.
        DefKind::UnionCase => Some(SymbolKind::ENUM_MEMBER),
        // An exception is a top-level type-like declaration (its constructor
        // lives in the value namespace); `CLASS` is the umbrella outline kind,
        // matching `Type`. Like union cases, exception constructors are not
        // exported as items yet, so this arm is reached only once cross-file
        // export lands.
        DefKind::ExceptionCase => Some(SymbolKind::CLASS),
        // An active-pattern recognizer is a top-level function value; its cases
        // are value-namespace tags (closest LSP kind `ENUM_MEMBER`, as for union
        // cases). Neither is exported as an item yet, so these arms are reached
        // only once cross-file active-pattern export lands.
        DefKind::ActivePattern => Some(SymbolKind::FUNCTION),
        DefKind::ActivePatternCase => Some(SymbolKind::ENUM_MEMBER),
        // An enum case is the value-namespace member of an enum type;
        // `ENUM_MEMBER` is the exact LSP kind. Not exported as an item yet, so
        // this arm is reached only once cross-file enum-case export lands.
        DefKind::EnumCase => Some(SymbolKind::ENUM_MEMBER),
        // A static member of a type definition (`static member Red = 1`);
        // `PROPERTY` is the closest LSP outline kind (the emit-eligible subset
        // is properties and single static methods). Not exported as an item, so
        // this arm is reached only once cross-file member export lands.
        DefKind::Member => Some(SymbolKind::PROPERTY),
        // A type parameter is a definition-scoped binder, never a document-outline
        // symbol — like parameters and match-clause locals.
        DefKind::Parameter | DefKind::PatternLocal | DefKind::TypeParam => None,
    }
}

/// Build a flat [`SymbolInformation`] at `range` in `uri`. Shared by the flat
/// `documentSymbol` response shape and `workspace/symbol` (which is always
/// flat). `container_name` is `None` until sema exports nested-module
/// hierarchy.
pub fn symbol_information(
    uri: &Uri,
    name: String,
    kind: SymbolKind,
    range: Range,
) -> SymbolInformation {
    // `deprecated` is `#[deprecated]` on `SymbolInformation` in lsp-types 0.95,
    // but the field is still required to construct it; `tags` is the
    // replacement (empty here). The `allow(deprecated)` keeps the literal
    // building under `-D warnings` until lsp-types removes the field.
    #[allow(deprecated)]
    SymbolInformation {
        name,
        kind,
        tags: None,
        deprecated: None,
        location: Location {
            uri: uri.clone(),
            range,
        },
        container_name: None,
    }
}

/// The resolution recorded at `byte` in `file`, under the rule the v1 handlers
/// (definition / references / hover) share:
///
/// 1. **Containment is inclusive at both ends.** A cursor at the very end of
///    an identifier's range (a frequent click pattern) should still resolve.
/// 2. **The smallest containing range wins, deferral or not.** The smallest
///    range is the name actually under the cursor; anything larger is an
///    enclosing construct that names something else. A dotted path
///    `Shared.foo` records the *whole path* as `Item(foo)` and the qualifier
///    `Shared` as `Deferred(QualifiedAccess)`, and a cursor on `Shared` is on
///    the module, not on `foo`: FCS reports the module there. Passing over the
///    deferral to the enclosing answer would serve `foo`'s definition for the
///    module — a wrong target, where the deferral is an honest "nothing".
/// 3. **Ties go to the range the cursor is strictly inside.** At a boundary
///    between two adjacent equal-length ranges (`a+b`, cursor before `b`), the
///    range starting there beats the one ending there, so the answer does not
///    depend on hash-map iteration order. Remaining ties fall to the earlier
///    start, which makes the choice total.
///
/// Returns `None` when no recorded range contains `byte` at all.
pub fn smallest_resolution_at(file: &ResolvedFile, byte: usize) -> Option<Resolution> {
    smallest_resolution_with_range(file, byte).map(|(_, r)| r)
}

/// Same containment rule as [`smallest_resolution_at`], but also returns the
/// matching `TextRange`: step 1 of the serving precedence
/// ([`resolver_verdict`]) reads it, and hover scopes its tooltip to the range
/// served.
pub fn smallest_resolution_with_range(
    file: &ResolvedFile,
    byte: usize,
) -> Option<(TextRange, Resolution)> {
    let byte = TextSize::try_from(byte).ok()?;
    // Attribute-type resolutions live in their own map (EX-3 §2(d) — they
    // answer a different query, FCS's suffix-first candidate walk, and are
    // differentially gated separately), but for navigation they are ordinary
    // resolutions: chain them in so go-to-definition / hover on `[<MyAttr>]`
    // reach the attribute's type. The two maps' ranges never collide — an
    // attribute name's range holds no other resolution.
    smallest_containing(
        file.resolutions()
            .iter()
            .chain(file.attribute_resolutions().iter()),
        byte,
    )
}

/// The rule [`smallest_resolution_with_range`] documents, over any records:
/// of those containing `byte` (ends included), the shortest, then one `byte`
/// is strictly inside, then the earliest start, then the first listed.
fn smallest_containing<'a>(
    records: impl IntoIterator<Item = (&'a TextRange, &'a Resolution)>,
    byte: TextSize,
) -> Option<(TextRange, Resolution)> {
    records
        .into_iter()
        .filter(|(range, _)| range.start() <= byte && byte <= range.end())
        .min_by_key(|(range, _)| (range.len(), byte == range.end(), range.start()))
        .map(|(r, res)| (*r, *res))
}

/// Steps 1 and 2 of the serving precedence over the two lookups' answers at
/// a cursor: the resolver's unless it is a deferral or absent, else
/// inference's member resolution where it may stand in
/// ([`inference_stands_in`]), else the resolver's deferral (or nothing).
fn precedence(
    resolver: Option<(TextRange, Resolution)>,
    member: Option<(TextRange, Resolution)>,
) -> Option<(TextRange, Resolution)> {
    match resolver {
        Some((_, res)) if !matches!(res, Resolution::Deferred(_)) => resolver,
        _ => match member {
            Some((range, _)) if inference_stands_in(resolver.map(|(d, _)| d), range) => member,
            _ => resolver,
        },
    }
}

/// Whether inference's member record at `member`, the smallest it holds at a
/// cursor, may stand in for the resolver there, where the resolver's smallest
/// record at the cursor is a deferral over `deferral`, or `None` where it
/// recorded nothing: only where it recorded nothing, or where the
/// deferral's range holds `member`.
///
/// The deferral is the name under the cursor (rule 2 of
/// [`smallest_resolution_with_range`]). Inference's record inside it
/// resolves that name, or a part of it; a record reaching outside it names
/// something else, which the cursor is on only at a byte the two share: a
/// static member's last name (`KeepAlive` in `System.GC.KeepAlive(*)`)
/// ending where an operator the resolver defers starts. There FCS's own
/// record is the operator's, so the deferral, a decline, is served.
pub fn inference_stands_in(deferral: Option<TextRange>, member: TextRange) -> bool {
    deferral.is_none_or(|deferral| deferral.contains_range(member))
}

/// The resolution go-to-definition **serves** for a cursor at `byte`, with the
/// range it was recorded at: the resolver's answer
/// ([`smallest_resolution_with_range`]) unless it deferred or recorded nothing
/// there, in which case inference's member resolution
/// ([`smallest_member_resolution_with_range`]) stands in where the resolver
/// recorded nothing or the deferral's range holds it
/// ([`inference_stands_in`]), and failing that the resolver's deferral (or
/// nothing) is the verdict.
///
/// The composition of that precedence's two steps, [`resolver_verdict`] and
/// [`Undecided::with_inference`], which are its one definition.
/// Go-to-definition (which takes the steps apart, to run inference only where
/// the resolver left something to decide), hover, find-references, the "no
/// definition available" explanation, and the whole-project differential
/// against FCS all read them, so what the user is shown and what the oracle
/// grades cannot drift apart.
/// `inferred` is `None` where there is no inference to consult (a signature
/// buffer, or the single-file fallback).
pub fn served_resolution_with_range(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    byte: usize,
) -> Option<(TextRange, Resolution)> {
    match resolver_verdict(file, byte) {
        ResolverVerdict::Served(range, res) => Some((range, res)),
        ResolverVerdict::Undecided(undecided) => undecided
            .with_inference(inferred.map(|inferred| (inferred, ())))
            .map(|(range, res, _)| (range, res)),
    }
}

/// What some request's cursor in `text` is served
/// ([`served_resolution_with_range`] at a byte [`is_cursor_offset`] holds
/// for): the occurrences under the precedence hover and go-to-definition
/// answer by, which a reader of a symbol's uses (find-references) keeps.
/// Each is a record of `file`'s resolver maps or of `inferred`'s member
/// table, and a record that is not here is one every cursor in its range is
/// served something else at.
///
/// `text` is the text `file` and `inferred` were folded from. One ordered
/// sweep over the records' ends, so the cost is `O(n log n)` in the records
/// and linear in `text`, however many of them name one symbol. The answer is
/// constant at each end and on each open stretch between consecutive ends,
/// since no record starts or ends inside one, so the sweep asks once at each
/// end and once on each stretch, where some cursor is.
///
/// Of its answers (records other than a deferral or
/// [`Resolution::Unresolved`]), no two share a range and no two of one
/// resolution nest, so a reader keeping one resolution's ranges keeps each of
/// its occurrences once; this asserts both. The first holds of the precedence
/// alone: each map holds a range once, at a range in both of the resolver's
/// maps the first wins at every cursor, and inference's record is served only
/// where the resolver's smallest record is a deferral holding it or absent,
/// so never at a range the resolver answers at. The second holds of the
/// records the folds make. Inference records a member at its name's token, so
/// its records never nest. The resolver records a name at its token, or a long
/// identifier at its whole range for what the path ends at (a value, a static
/// member, a union case), with its segments, and any type arguments inside
/// it, at their tokens as the deferrals, modules and types the path passes
/// through, none of which is what it ends at. And inference stands in only
/// over a deferral holding its record ([`inference_stands_in`]), which inside
/// a path the resolver answers is a qualifier, never the name the path ends
/// at.
pub fn served_records(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    text: &str,
) -> HashSet<(TextRange, Resolution)> {
    let resolver: Vec<(TextRange, Resolution)> = file
        .resolutions()
        .iter()
        .chain(file.attribute_resolutions().iter())
        .map(|(range, res)| (*range, *res))
        .collect();
    let members: Vec<(TextRange, Resolution)> = inferred
        .map(|inferred| {
            inferred
                .member_resolutions()
                .iter()
                .map(|(range, res)| (*range, *res))
                .collect()
        })
        .unwrap_or_default();
    let served = served_by_sweep(&resolver, &members, text);
    let clash = clashing_answers(&served);
    assert!(
        clash.is_none(),
        "two answers served at one range, or one inside another served as the same: {clash:?}"
    );
    served
}

/// Two answers of `served` (records other than a deferral or
/// [`Resolution::Unresolved`]) at one range, or of one resolution one inside
/// the other, if there are any: what [`served_records`] never serves.
fn clashing_answers(
    served: &HashSet<(TextRange, Resolution)>,
) -> Option<((TextRange, Resolution), (TextRange, Resolution))> {
    let mut answers: Vec<(TextRange, Resolution)> = served
        .iter()
        .filter(|(_, res)| !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved))
        .copied()
        .collect();
    // By start, and of two starting together the longer first: a range is
    // inside an earlier one exactly when an earlier one ends at or past it.
    answers.sort_unstable_by_key(|(range, _)| (range.start(), Reverse(range.end())));
    if let Some(pair) = answers.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        return Some((pair[0], pair[1]));
    }
    let mut furthest: HashMap<Resolution, (TextRange, Resolution)> = HashMap::new();
    for answer in answers {
        match furthest.get(&answer.1) {
            Some(&outer) if answer.0.end() <= outer.0.end() => return Some((outer, answer)),
            _ => {
                furthest.insert(answer.1, answer);
            }
        }
    }
    None
}

/// [`served_records`] over the resolver's records (its two maps, in that
/// order) and inference's member records, as lists: [`precedence`] over
/// [`smallest_containing`] of each, at every cursor of `text`.
fn served_by_sweep(
    resolver: &[(TextRange, Resolution)],
    members: &[(TextRange, Resolution)],
    text: &str,
) -> HashSet<(TextRange, Resolution)> {
    let mut points: Vec<usize> = resolver
        .iter()
        .chain(members)
        .flat_map(|(range, _)| [usize::from(range.start()), usize::from(range.end())])
        .collect();
    points.sort_unstable();
    points.dedup();
    let mut resolver = Smallest::new(resolver);
    let mut members = Smallest::new(members);
    let mut served = HashSet::new();
    for (i, &point) in points.iter().enumerate() {
        let at_point = precedence(resolver.at_point(point), members.at_point(point));
        if is_cursor_offset(text, point) {
            served.extend(at_point);
        }
        let next = points.get(i + 1).copied().unwrap_or(point);
        if (point + 1..next).any(|byte| is_cursor_offset(text, byte)) {
            served.extend(precedence(resolver.inside(), members.inside()));
        }
    }
    served
}

/// [`smallest_containing`] over one list of records, asked at ascending
/// points: the records containing the point, ordered as the rule orders them.
struct Smallest<'a> {
    records: &'a [(TextRange, Resolution)],
    /// Indices into `records`, by start and by end.
    by_start: Vec<usize>,
    by_end: Vec<usize>,
    started: usize,
    ended: usize,
    /// The records started and not ended, as `(length, start, index)`: the
    /// rule's order inside a range, where no record ends at the cursor, with
    /// ties (the same range in two maps) to the earlier record.
    open: BTreeSet<(TextSize, TextSize, usize)>,
}

impl<'a> Smallest<'a> {
    fn new(records: &'a [(TextRange, Resolution)]) -> Self {
        let mut by_start: Vec<usize> = (0..records.len()).collect();
        by_start.sort_by_key(|&i| records[i].0.start());
        let mut by_end: Vec<usize> = (0..records.len()).collect();
        by_end.sort_by_key(|&i| records[i].0.end());
        Smallest {
            records,
            by_start,
            by_end,
            started: 0,
            ended: 0,
            open: BTreeSet::new(),
        }
    }

    fn key(&self, i: usize) -> (TextSize, TextSize, usize) {
        let range = self.records[i].0;
        (range.len(), range.start(), i)
    }

    fn record(&self, key: (TextSize, TextSize, usize)) -> (TextRange, Resolution) {
        self.records[key.2]
    }

    /// The rule's answer at `point`, opening the records starting there,
    /// then closing the records ending there. A record ending at the cursor
    /// loses a tie of length to one the cursor is strictly inside. Every
    /// record's end must be asked at, ascending, so a record closes at its
    /// own end.
    fn at_point(&mut self, point: usize) -> Option<(TextRange, Resolution)> {
        while let Some(&i) = self.by_start.get(self.started)
            && usize::from(self.records[i].0.start()) <= point
        {
            self.open.insert(self.key(i));
            self.started += 1;
        }
        let mut ending: Option<(TextSize, TextSize, usize)> = None;
        while let Some(&i) = self.by_end.get(self.ended)
            && usize::from(self.records[i].0.end()) <= point
        {
            assert_eq!(
                usize::from(self.records[i].0.end()),
                point,
                "a record closes at its own end"
            );
            let key = self.key(i);
            self.open.remove(&key);
            ending = Some(ending.map_or(key, |ending| ending.min(key)));
            self.ended += 1;
        }
        let inside = self.open.first().copied();
        let best = match (inside, ending) {
            (Some(inside), Some(ending)) if ending.0 < inside.0 => ending,
            (Some(inside), _) => inside,
            (None, ending) => ending?,
        };
        Some(self.record(best))
    }

    /// The rule's answer strictly between the last point asked and the next
    /// record end or start: the smallest open record.
    fn inside(&self) -> Option<(TextRange, Resolution)> {
        self.open.first().map(|&key| self.record(key))
    }
}

/// Step 1 of the serving precedence ([`served_resolution_with_range`]): what
/// the resolver alone decides at a byte ([`resolver_verdict`]).
#[derive(Debug)]
pub enum ResolverVerdict {
    /// The resolver's own answer, not a deferral: served as it is, with the
    /// range it was recorded at.
    Served(TextRange, Resolution),
    /// The resolver deferred or recorded nothing; inference may stand in
    /// ([`Undecided::with_inference`], [`inference_stands_in`]).
    Undecided(Undecided),
}

/// The resolver's deferral at a byte, or its silence there: what
/// [`ResolverVerdict::Undecided`] holds. Its fields are private, so the only
/// way to an answer from it is step 2, [`Undecided::with_inference`].
#[derive(Debug)]
pub struct Undecided {
    /// The resolver's smallest containing record at `byte`, which is a
    /// [`Resolution::Deferred`] or absent.
    deferral: Option<(TextRange, Resolution)>,
    /// The cursor the verdict was asked at, which step 2 asks inference at.
    byte: usize,
}

/// Which fold recorded a served resolution. A resolution's handles index into
/// the env of the fold that recorded it and no other, so this says which env
/// they are read through.
///
/// `E` is whatever the caller paired with the inference it consulted
/// ([`Undecided::with_inference`]), handed back only when inference's answer
/// is the one served: go-to-definition pairs the inference fold's env, which
/// so travels with the answer whose handles index into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServedBy<E> {
    /// The resolver recorded it: its own answer, or its deferral.
    Resolver,
    /// Inference's member resolution, with what the caller paired with it.
    Inference(E),
}

/// Step 1 of the serving precedence: the resolver's answer at `byte`
/// ([`smallest_resolution_with_range`]) when it is not a deferral, else
/// [`ResolverVerdict::Undecided`], which only step 2 can finish.
pub fn resolver_verdict(file: &ResolvedFile, byte: usize) -> ResolverVerdict {
    match smallest_resolution_with_range(file, byte) {
        Some((range, res)) if !matches!(res, Resolution::Deferred(_)) => {
            ResolverVerdict::Served(range, res)
        }
        deferral => ResolverVerdict::Undecided(Undecided { deferral, byte }),
    }
}

impl Undecided {
    /// Step 2 of the serving precedence: inference's member resolution at the
    /// cursor ([`smallest_member_resolution_with_range`]) if `inference` is
    /// given and has one that may stand in for the resolver there
    /// ([`inference_stands_in`]), else the resolver's deferral (or nothing).
    /// The answer says which fold recorded it, and an inference answer
    /// carries back the value the caller paired with the [`InferredFile`].
    pub fn with_inference<E>(
        self,
        inference: Option<(&InferredFile, E)>,
    ) -> Option<(TextRange, Resolution, ServedBy<E>)> {
        let Undecided { deferral, byte } = self;
        let inferred = inference.and_then(|(inferred, paired)| {
            smallest_member_resolution_with_range(inferred, byte)
                .filter(|(range, _)| inference_stands_in(deferral.map(|(d, _)| d), *range))
                .map(|(range, res)| (range, res, ServedBy::Inference(paired)))
        });
        inferred.or(deferral.map(|(range, res)| (range, res, ServedBy::Resolver)))
    }
}

/// The inferred type of the **innermost expression at the cursor**, if
/// inference recorded one — the type-side analogue of
/// [`smallest_resolution_with_range`]. Hover uses it to surface an
/// expression's inferred type (a literal, a tuple) where no name resolution
/// applies.
///
/// Only that expression: when a smaller expression around the cursor has no
/// recorded type — an unresolved name, say — the answer is `None`, not the
/// type of whatever encloses it. A hover on `Unknown` in `let seen = Unknown
/// ()` inside a typed block is not a hover on the block.
pub fn innermost_inferred_type_with_range<'a>(
    inferred: &'a InferredFile,
    root: &SyntaxNode,
    byte: usize,
) -> Option<(TextRange, &'a Ty)> {
    let offset = TextSize::try_from(byte).ok()?;
    let (range, ty) = inferred
        .types()
        .iter()
        .filter(|(range, _)| range.start() <= offset && offset <= range.end())
        .min_by_key(|(range, _)| range.len())?;
    // Every non-trivia token the cursor touches: at a boundary between two
    // tokens it touches both, and an expression strictly inside `range`
    // around either is a more specific one inference left untyped. Trivia is
    // skipped because it attaches to the *following* node (the space after a
    // tuple's comma sits inside the next element's node).
    let untyped_inner = root.token_at_offset(offset).any(|token| {
        !token.kind().is_trivia()
            && token
                .parent_ancestors()
                .take_while(|node| range.contains_range(node.text_range()))
                .any(|node| Expr::can_cast(node.kind()) && node.text_range() != *range)
    });
    (!untyped_inner).then_some((*range, ty))
}

/// The smallest inference-recorded **member resolution** whose range contains
/// `byte`, if any (Stage 3.3b). Where the resolver only records
/// [`Resolution::Deferred`]`(QualifiedAccess)` at a member-name (`recv.Name`)
/// range, inference may have resolved the member against the receiver's type; the
/// LSP layers this over the resolver's answer so hover / go-to-definition on the
/// member name behave like a resolver-resolved [`Resolution::Member`]. Returns
/// the member's own `TextRange` (for scoping the hover tooltip) and the
/// resolution.
pub fn smallest_member_resolution_with_range(
    inferred: &InferredFile,
    byte: usize,
) -> Option<(TextRange, Resolution)> {
    let byte = TextSize::try_from(byte).ok()?;
    smallest_containing(inferred.member_resolutions().iter(), byte)
}

/// The URI the LSP client almost certainly knows `target_path` by: prefer an
/// open document whose path is path-equal (case-insensitive on
/// Windows/macOS, lexically-normalised) to `target_path` over a freshly-
/// constructed `Uri::from_file_path(target_path)`. Used by every handler
/// that surfaces a `Location` pointing at a project file the editor may
/// already have open under a different spelling.
///
/// When the file is open under several spellings, it is the one whose text
/// [`Vfs::text_of`] reads ([`Vfs::buffer_uri`]).
///
/// Falls back to building a `file://` URI from `target_path` when no open
/// buffer matches. Returns `None` only when the path can't be turned into
/// any URI at all (a non-absolute path on platforms `Uri::from_file_path`
/// rejects, or a path with no representation).
pub fn preferred_uri(target_path: &Path, docs: &Vfs) -> Option<Uri> {
    // The buffer `Vfs::text_of` reads for this path: a location's ranges were
    // computed from that buffer's text, so they must carry its URI.
    if let Some(uri) = docs.buffer_uri(target_path) {
        return Some(uri.clone());
    }
    Uri::from_file_path(target_path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use borzoi_sema::DeferredReason;
    use proptest::prelude::*;

    /// One level's records: short ranges over and just past a short text,
    /// empty ones included, each a deferral or an answer. A range is listed
    /// once, as a map keys it; the identity says which level and which
    /// record, so the set compared tells them apart.
    fn records(level: u32) -> impl Strategy<Value = Vec<(TextRange, Resolution)>> {
        proptest::collection::vec((0u32..14, 0u32..4, any::<bool>()), 0..10).prop_map(
            move |specs| {
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for (index, (start, len, deferred)) in specs.into_iter().enumerate() {
                    let range = TextRange::new(start.into(), (start + len).into());
                    if !seen.insert(range) {
                        continue;
                    }
                    let res = if deferred {
                        Resolution::Deferred(DeferredReason::QualifiedAccess)
                    } else {
                        Resolution::EarlierFileType {
                            file: level,
                            index: u32::try_from(index).expect("few records"),
                        }
                    };
                    out.push((range, res));
                }
                out
            },
        )
    }

    /// Texts whose cursors are not every byte: two- and four-byte
    /// characters and `\r\n` pairs among ASCII.
    fn text() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![Just("a"), Just("π"), Just("🦀"), Just("\r\n")],
            0..8,
        )
        .prop_map(|tokens| tokens.concat())
    }

    proptest! {
        /// The sweep is the precedence over the rule, asked at every cursor
        /// byte by brute force: ties of length between a record ending at
        /// the cursor and one starting there, empty records, records past
        /// the text, deferrals under member records and bytes no cursor is
        /// at all occur.
        #[test]
        fn the_sweep_is_the_precedence_at_every_cursor(
            resolver in records(0),
            members in records(1),
            text in text(),
        ) {
            let want: HashSet<(TextRange, Resolution)> = (0..=text.len())
                .filter(|&byte| is_cursor_offset(&text, byte))
                .filter_map(|byte| {
                    let byte = TextSize::try_from(byte).expect("short text");
                    precedence(
                        smallest_containing(resolver.iter().map(|(r, s)| (r, s)), byte),
                        smallest_containing(members.iter().map(|(r, s)| (r, s)), byte),
                    )
                })
                .collect();
            let served = served_by_sweep(&resolver, &members, &text);
            prop_assert!(
                served.iter().all(|record| resolver.contains(record) || members.contains(record)),
                "every served record is one of the records"
            );
            prop_assert_eq!(served, want);
        }

        /// The check [`served_records`] makes of its answers finds a clash
        /// exactly when one is there, compared pair by pair: sets of short
        /// ranges over three answers and a deferral, so ranges are shared,
        /// nest, overlap and abut, within a resolution and across two.
        #[test]
        fn the_clash_check_is_the_pairwise_one(
            specs in proptest::collection::vec((0u32..12, 0u32..5, 0u32..4), 0..10),
        ) {
            let served: HashSet<(TextRange, Resolution)> = specs
                .into_iter()
                .map(|(start, len, which)| {
                    let range = TextRange::new(start.into(), (start + len).into());
                    let res = match which {
                        0 => Resolution::Deferred(DeferredReason::QualifiedAccess),
                        index => Resolution::EarlierFileType { file: 0, index },
                    };
                    (range, res)
                })
                .collect();
            let answers: Vec<&(TextRange, Resolution)> = served
                .iter()
                .filter(|(_, res)| !matches!(res, Resolution::Deferred(_)))
                .collect();
            let pairwise = answers.iter().enumerate().any(|(i, a)| {
                answers[i + 1..].iter().any(|b| {
                    a.0 == b.0
                        || (a.1 == b.1 && (a.0.contains_range(b.0) || b.0.contains_range(a.0)))
                })
            });
            let clash = clashing_answers(&served);
            prop_assert_eq!(clash.is_some(), pairwise, "{:?}", clash);
            if let Some((a, b)) = clash {
                prop_assert!(served.contains(&a) && served.contains(&b) && a != b);
                prop_assert!(
                    a.0 == b.0 || (a.1 == b.1 && a.0.contains_range(b.0)),
                    "{:?} and {:?} do not clash", a, b
                );
            }
        }
    }
}
