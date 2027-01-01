//! Handle individual LSP requests. Each module takes its parameters from `lsp_types`.
//! A handler that supports interruption offers both `handle` and `handle_watched`.
//!
//! Use [`served_resolution_with_range`] to identify the symbol at a cursor the same
//! way as hover and go-to-definition. To find every occurrence a cursor can reach,
//! use [`served_records`].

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

/// Use this when resolving one buffer in isolation. It records that no references
/// were read, so missing assemblies can't be mistaken for evidence that a name
/// doesn't exist.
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
    resolve_alone_in(file, &single_file_env())
}

/// [`resolve_alone`] in `env`, a [`single_file_env`], for a caller that reads a
/// definition's spelling afterwards.
pub(crate) fn resolve_alone_in(file: &ImplFile, env: &AssemblyEnv) -> ResolvedFile {
    let _span = tracing::info_span!("single_file.resolve").entered();
    resolve_file(
        file,
        &ProjectItems::default(),
        env,
        &SyntaxRecovery::without_inference(),
    )
}

/// A byte range as an LSP [`Range`] over `text`.
pub fn range_to_lsp(text: &str, range: TextRange) -> Range {
    indexed_range_to_lsp(&LineIndex::new(text), range)
}

/// Convert a byte range using a [`LineIndex`]. Reuse the index when converting many
/// ranges in one document.
pub fn indexed_range_to_lsp(index: &LineIndex, range: TextRange) -> Range {
    Range {
        start: index.position(usize::from(range.start())),
        end: index.position(usize::from(range.end())),
    }
}

/// List the file's top-level exports in source order for document outlines and
/// workspace searches.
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
            // every export's def is in this file's own arena. A name that a
            // pattern may not bind has none.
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

/// One top-level export. Use the name for display and the search key for matching
/// queries.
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

/// Count the outlines computed on this thread during a test.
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

/// Which name did the resolver record at `byte`? Consider both ends of each range and
/// choose the smallest containing range, even if resolution there was inconclusive.
/// Return `None` if no range contains the cursor.
///
/// For example, with the cursor on `Shared` in `Shared.foo`, keep the result for
/// `Shared` even when only `foo` has a known definition.
///
/// For equal lengths, prefer the range that contains the cursor before its end, then
/// the earlier start.
pub fn smallest_resolution_at(file: &ResolvedFile, byte: usize) -> Option<Resolution> {
    smallest_resolution_with_range(file, byte).map(|(_, r)| r)
}

/// Like [`smallest_resolution_at`], also returning the range to highlight.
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

/// Can the inferred member identify the name the resolver couldn't resolve? Its range
/// must fit entirely inside the unresolved range. If the resolver recorded nothing,
/// any member covering the cursor qualifies.
pub fn inference_stands_in(deferral: Option<TextRange>, member: TextRange) -> bool {
    deferral.is_none_or(|deferral| deferral.contains_range(member))
}

/// Identify the symbol at `byte` and the range to highlight. Use the resolver's
/// answer unless it deferred or recorded nothing. In that case, use the inferred
/// member if [`inference_stands_in`] allows it. Otherwise retain the original result,
/// even if it was `None`.
///
/// Pass `None` for `inferred` if you only have name resolution.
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

/// Return the records that [`served_resolution_with_range`] can select at some valid
/// cursor position. Supply the exact `text` used for resolution and inference. For
/// example, find-references uses this set to avoid counting a record that a more
/// specific name hides everywhere.
///
/// The cost is linear in the text length plus `O(n log n)` for `n` records.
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
    // The set of ranges under the cursor can change only at an endpoint.
    // Check each endpoint and the interval between consecutive endpoints. A
    // gap inside a UTF-8 character or a CRLF pair can have no valid cursor.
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

/// The resolver's answer at the cursor, or a request to check inference.
#[derive(Debug)]
pub enum ResolverVerdict {
    /// The resolver's own answer, not a deferral: served as it is, with the
    /// range it was recorded at.
    Served(TextRange, Resolution),
    /// The resolver deferred or recorded nothing; inference may stand in
    /// ([`Undecided::with_inference`], [`inference_stands_in`]).
    Undecided(Undecided),
}

/// The resolver left the name open. Call [`Self::with_inference`] to try the inferred
/// member at the same cursor.
#[derive(Debug)]
pub struct Undecided {
    /// The resolver's smallest containing record at `byte`, which is a
    /// [`Resolution::Deferred`] or absent.
    deferral: Option<(TextRange, Resolution)>,
    /// The cursor the verdict was asked at, which step 2 asks inference at.
    byte: usize,
}

/// Which analysis identified the symbol? Look up its handles in the corresponding
/// assembly environment. [`Self::Inference`] carries the value you supplied with the
/// inferred file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServedBy<E> {
    /// The resolver recorded it: its own answer, or its deferral.
    Resolver,
    /// Inference's member resolution, with what the caller paired with it.
    Inference(E),
}

/// Check the resolver first. Only [`ResolverVerdict::Undecided`] needs a second look
/// with inference.
pub fn resolver_verdict(file: &ResolvedFile, byte: usize) -> ResolverVerdict {
    match smallest_resolution_with_range(file, byte) {
        Some((range, res)) if !matches!(res, Resolution::Deferred(_)) => {
            ResolverVerdict::Served(range, res)
        }
        deferral => ResolverVerdict::Undecided(Undecided { deferral, byte }),
    }
}

impl Undecided {
    /// Try the inferred member at the cursor. If it identifies the right name, return
    /// it with the value paired with its file. Otherwise keep the resolver's
    /// deferral, or return `None` if neither analysis identified a name.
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

/// Return the type and range of the smallest expression covering the cursor for which
/// inference recorded a type.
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

/// Return the inferred member with the smallest range covering `byte`, if any.
pub fn smallest_member_resolution_with_range(
    inferred: &InferredFile,
    byte: usize,
) -> Option<(TextRange, Resolution)> {
    let byte = TextSize::try_from(byte).ok()?;
    smallest_containing(inferred.member_resolutions().iter(), byte)
}

/// Prefer the URI of an open document for this path, so navigation returns to the
/// buffer the client already knows.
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
