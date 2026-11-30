//! The MSBuild *item pass*: evaluation of `<ItemGroup>` contents —
//! Compile/CompileBefore/CompileAfter ordering, `<ProjectReference>`,
//! `<PackageReference>` / `<FrameworkReference>` / CPM item capture,
//! generic helper item lists, item conditions, and item metadata.
//!
//! Split out of the parent walker so the property/import pass and the item
//! pass are separate units: MSBuild finalises every property (across the
//! whole import graph) before evaluating any item, and keeping the two
//! passes in one module made that ordering easy to violate.

use std::sync::Arc;

use super::*;
use crate::document::ParsedDocument;
use crate::glob::SpecFragment;
use crate::properties::escaping;
use crate::properties::path_fixup;

/// The fragments of an expanded item spec.
///
/// MSBuild splits an item spec on the `;` characters of the **escaped** text,
/// so an escaped `%3b` is a literal semicolon that does *not* split the list —
/// and the same goes for every other classification the spec undergoes
/// (`*`/`?` globbing, `@(…)` item references, `%(…)` metadata references): all
/// are decided on escaped text, which is why `%2a` is a literal star rather
/// than a wildcard. Fragments therefore come back **still escaped**; each one
/// leaves the domain at its own point of use, below.
///
/// MSBuild splits only at the `;` outside item expressions: the separator and
/// transform arguments of `@(Helper, ';x;')` or `@(Helper->'%(Identity);x')`
/// belong to the one expression. A spec in which an item expression holds a
/// `;` ([`item_expression_span`]) is refused, rather than cut into fragments
/// that name items MSBuild never makes, and every caller declines it.
///
/// Not claimed: that only the expression is declined. The literal fragments
/// beside it (`Explicit.fsproj;@(H, ';')`) are MSBuild's whatever the
/// expression holds, and the refusal declines them with it (#1198).
fn spec_fragments(spec: &Escaped) -> Result<impl Iterator<Item = &str>, SpansSeparator> {
    let text = spec.as_escaped();
    let mut from = 0;
    while let Some(span) = item_expression_span(text, from) {
        if text[span.clone()].contains(';') {
            return Err(SpansSeparator);
        }
        from = span.end;
    }
    Ok(text.split(';').map(str::trim).filter(|s| !s.is_empty()))
}

/// [`spec_fragments`]' refusal: an item expression in the spec holds a `;`,
/// so the spec has no fragments the walk can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SpansSeparator;

/// Decline the element at `node`, whose expanded `spec` [`spec_fragments`]
/// refused: it makes no item, and the diagnostic names the spec as expanded,
/// where the item expression is. The diagnostic is what tells
/// the item's list it may lack what MSBuild makes there (a Compile context
/// marks the Compile set uncertain; a `<ProjectReference>` `Include` marks the
/// reference list as hiding an `Include`).
fn decline_spanning_spec(node: Node<'_, '_>, spec: &str, state: &mut State<'_>) {
    state.push(
        DiagnosticKind::UnresolvedItemReference {
            reference: spec.to_string(),
        },
        node.range(),
    );
}

/// The byte range of the first item expression in `text` at or after `from`,
/// as MSBuild's `SemiColonTokenizer` reads one: from its `@(` through the
/// first `)` outside `'…'` quotes, or to the end of `text` when no such `)`
/// follows. The tokenizer counts no nesting and toggles on `'` alone, so a
/// `(` or `"` inside the expression opens nothing. `None` when `text` holds
/// no `@(` at or after `from`.
pub(crate) fn item_expression_span(text: &str, from: usize) -> Option<std::ops::Range<usize>> {
    let start = from + text.get(from..)?.find("@(")?;
    let mut quoted = false;
    for (offset, c) in text[start + 2..].char_indices() {
        match c {
            '\'' => quoted = !quoted,
            ')' if !quoted => return Some(start..start + 2 + offset + 1),
            _ => {}
        }
    }
    Some(start..text.len())
}

/// An expanded item spec [`spec_fragments`] accepts: no item expression in it
/// holds a `;`. Every `;` then lies outside an expression, so MSBuild's
/// `SemiColonTokenizer` splits the spec at each one, and its fragments are
/// its `;`-separated pieces, each as MSBuild names it. The batch of `Update`s
/// reads only such a spec.
#[derive(Clone, Copy)]
struct SplitSpec<'s>(&'s Escaped);

impl<'s> SplitSpec<'s> {
    /// `spec`, where [`spec_fragments`] accepts it.
    fn of(spec: &'s Escaped) -> Option<Self> {
        crate::cost::count(|costs| costs.batch_specs_split += 1);
        spec_fragments(spec).ok().map(|_| SplitSpec(spec))
    }

    /// The fragments, as [`spec_fragments`] reads them, lazily: the refusal
    /// was settled when the spec was split.
    fn fragments(self) -> impl Iterator<Item = &'s str> {
        self.0
            .as_escaped()
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// An element's `Update` spec, expanded at most once, where first needed, for
/// both the read scan ([`note_element_reads`]) and the batch
/// ([`feed_update_batch`]). The item pass reads the final property table, so
/// one expansion is the spec's value at every use; the value lives only while
/// the pass is at the element.
struct UpdateSpec<'a> {
    raw: Option<std::borrow::Cow<'a, str>>,
    expansion: std::cell::OnceCell<Expansion>,
}

impl<'a> UpdateSpec<'a> {
    /// `node`'s `Update` attribute, not yet expanded.
    fn of(node: Node<'a, '_>) -> Self {
        UpdateSpec {
            raw: attribute(node, "Update"),
            expansion: std::cell::OnceCell::new(),
        }
    }

    /// The spec as written, decoded.
    fn raw(&self) -> Option<&str> {
        self.raw.as_deref()
    }

    /// The spec's silent expansion ([`expand_silent`]), computed on the first
    /// call and counted then.
    fn expansion(&self, state: &State<'_>) -> Option<&Expansion> {
        let raw = self.raw.as_deref()?;
        Some(self.expansion.get_or_init(|| {
            crate::cost::count(|costs| costs.batch_spec_expansions += 1);
            expand_silent(raw, state)
        }))
    }
}

/// `spec`'s fragments as the batch of `Update`s reads them, each counted as
/// it is read: a reader that stops early reads no further.
fn batch_fragments(spec: SplitSpec<'_>) -> impl Iterator<Item = &str> {
    spec.fragments()
        .inspect(|_| crate::cost::count(|costs| costs.batch_fragments_read += 1))
}

/// An expanded `Include` as MSBuild spells it before splitting it into items
/// ([`item_spec::include_spelling`]): on Unix, a Windows-authored
/// `..\X\X.fsproj` becomes `../X/X.fsproj`. Where that spelling turns on
/// MSBuild's working directory, the expansion is kept as is, and the backslash
/// it keeps is what tells an identity's consumers that they cannot know which
/// path MSBuild holds.
///
/// The respelling rewrites separators only, in the escaped domain, as MSBuild
/// does: an escaped `%5c` stays data.
fn msbuild_spelling(raw: &str, expanded: &Escaped) -> Escaped {
    match item_spec::include_spelling(raw, expanded.as_escaped()) {
        Some(std::borrow::Cow::Owned(respelled)) => Escaped::from_xml(respelled),
        Some(std::borrow::Cow::Borrowed(_)) | None => expanded.clone(),
    }
}

/// A fragment at its point of use: unescaped exactly once, giving the identity
/// MSBuild records (an `Include="a%20b.fs"` names the file `a b.fs`).
fn fragment_identity(fragment: &str) -> String {
    escaping::unescape(fragment)
}

/// A scalar value (item metadata, a `CompileOrder`) at its point of use, as the
/// pair every such leaf needs: the trimmed **escaped** text to scan and to echo
/// in diagnostics, and the unescaped value to record.
///
/// The order is load-bearing. Trimming happens *in* the domain, because an
/// escaped `%20` is a literal space MSBuild keeps — trimming after unescaping
/// would eat it. The `@(…)`/`%(…)` scan is likewise on escaped text, so an
/// escaped `%25(` is not a metadata reference. The value leaves the domain last.
fn scalar_use(value: &Escaped) -> (&str, String) {
    let escaped = value.as_escaped().trim();
    (escaped, escaping::unescape(escaped))
}

/// Which file the walker is currently positioned in, for the purpose of
/// deferring that file's `<ItemGroup>`s to the item pass. [`State`] holds
/// one; [`super::walk_external_file`] saves/replaces/restores it around each
/// imported file, in the same frame discipline as `MSBuildThisFile`.
#[derive(Clone)]
pub(super) enum CurrentFile {
    /// The entry project. Its `Document` outlives the whole walk (the
    /// caller owns it), so deferred groups replay against it directly.
    Entry,
    /// An imported file. `retained` is the index into
    /// [`State::retained_imported_files`] once the first deferred group
    /// forces this walk-frame's document to be kept for the item pass
    /// (lazily — files with no item groups are never retained).
    Imported {
        /// Pre-canonical path — MSBuild's identity for the file, and the
        /// source of its `MSBuildThisFile{,Directory}` binding at replay.
        path: PathBuf,
        /// The document the property pass walks.
        document: Arc<ParsedDocument>,
        retained: Option<usize>,
    },
}

/// An imported file whose document is kept so its deferred `<ItemGroup>`s
/// can be replayed in the item pass: the document the property pass walked,
/// so every node id and byte range a deferred group recorded names the same
/// element there.
pub(super) struct RetainedImportedFile {
    path: PathBuf,
    document: Arc<ParsedDocument>,
}

/// Which retained document a [`DeferredItemGroup`] lives in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeferredFileKey {
    Entry,
    Imported(usize),
}

/// Which construct a [`DeferredItemGroup`] is, deciding both its replay
/// order and its handler. MSBuild evaluates ALL `<ItemDefinitionGroup>`s
/// (its pass 2) before ANY `<ItemGroup>` (pass 3), so the replay runs the
/// definition groups first regardless of document interleaving. A
/// `<UsingTask>` is MSBuild's pass 4, after every item: only its condition is
/// judged ([`rejection::judge_deferred`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeferredGroupKind {
    ItemDefinitionGroup,
    ItemGroup,
    UsingTask,
}

impl DeferredGroupKind {
    fn tag_name(self) -> &'static str {
        match self {
            DeferredGroupKind::ItemDefinitionGroup => "ItemDefinitionGroup",
            DeferredGroupKind::ItemGroup => "ItemGroup",
            DeferredGroupKind::UsingTask => "UsingTask",
        }
    }
}

/// One `<ItemGroup>` / `<ItemDefinitionGroup>` recorded by the property
/// pass for later evaluation. roxmltree parsing is deterministic, so
/// `node_id` resolves to the same element when the retained source is
/// re-parsed; `range` cross-checks that at replay (a mismatch would mean
/// we're about to evaluate the wrong element, which must fail fast rather
/// than corrupt the item set).
pub(super) struct DeferredItemGroup {
    kind: DeferredGroupKind,
    file: DeferredFileKey,
    node_id: roxmltree::NodeId,
    range: Range<usize>,
    /// The values [`State::import_site_span`] / [`State::in_sdk_subtree`]
    /// held when the property pass encountered the group — reinstated
    /// around its replay so spans, origins, and SDK tolerance behave
    /// exactly as they would have under inline evaluation.
    import_site_span: Option<Range<usize>>,
    in_sdk_subtree: bool,
    /// Whether MSBuild reaches the group for certain, as the property pass
    /// found it ([`rejection::reach_is_certain`]).
    reach_certain: bool,
    /// A group the walk does not take (in a `<Choose>` branch it could not
    /// decide) that MSBuild may: judged in the item pass, against the final
    /// property table, and not evaluated ([`State::defer_judgement`]).
    judge_only: bool,
    /// For a judge-only group, where it stands in the walk it was deferred
    /// from: the writes there that reach it, whose value the walk does not
    /// hold.
    written: Option<super::PathOf>,
    /// For a judge-only group, whether an arm it stands in is one MSBuild
    /// cannot take (`Speculation::dead_arms`): it holds no reference the
    /// build makes.
    in_dead_arm: bool,
    /// The group's file, as a site's construct names it
    /// ([`State::site_file`]).
    site_file: Option<std::rc::Rc<Path>>,
}

impl<'r> State<'r> {
    /// Record an `<ItemGroup>` / `<ItemDefinitionGroup>` for the item pass
    /// instead of evaluating it now. MSBuild finalises every property
    /// (across the entire import graph) before evaluating any item
    /// definition or item, so the group's condition, includes, and metadata
    /// must not be resolved against the properties-so-far table the
    /// property pass is still building.
    pub(super) fn defer_item_group(&mut self, node: Node<'_, '_>, kind: DeferredGroupKind) {
        let reach_certain = rejection::reach_is_certain(self);
        self.defer_group(node, kind, reach_certain, false);
    }

    /// Record a group the walk does not take, which MSBuild reaches as
    /// `reached` says, to be judged in the item pass
    /// ([`rejection::judge_deferred`]) and not evaluated: MSBuild expands an
    /// item group's text after every property write, so judging it against
    /// the table as the property pass holds it now could see a value a later
    /// write replaces.
    pub(super) fn defer_judgement(
        &mut self,
        node: Node<'_, '_>,
        kind: DeferredGroupKind,
        reached: bool,
    ) {
        self.defer_group(node, kind, reached, true);
    }

    fn defer_group(
        &mut self,
        node: Node<'_, '_>,
        kind: DeferredGroupKind,
        reach_certain: bool,
        judge_only: bool,
    ) {
        if self.directory_build.fallback.is_some()
            && node.children().any(|child| {
                child.is_element()
                    && child
                        .tag_name()
                        .name()
                        .eq_ignore_ascii_case("ProjectReference")
            })
        {
            self.directory_build.doubted_references = true;
        }
        let file = match self.current_file.clone() {
            CurrentFile::Entry => DeferredFileKey::Entry,
            CurrentFile::Imported {
                path,
                document,
                retained,
            } => {
                let index = match retained {
                    Some(index) => index,
                    None => {
                        debug_assert!(
                            std::ptr::eq(node.document(), document.document()),
                            "an imported file's group defers from the document its frame walks"
                        );
                        let index = self.retained_imported_files.len();
                        self.retained_imported_files.push(RetainedImportedFile {
                            path: path.clone(),
                            document: Arc::clone(&document),
                        });
                        self.current_file = CurrentFile::Imported {
                            path,
                            document,
                            retained: Some(index),
                        };
                        index
                    }
                };
                DeferredFileKey::Imported(index)
            }
        };
        let written = if judge_only {
            self.speculatively_written()
        } else {
            None
        };
        let in_dead_arm = judge_only
            && self
                .speculation
                .as_ref()
                .is_some_and(|speculation| speculation.dead_arms > 0);
        self.deferred_item_groups.push(DeferredItemGroup {
            kind,
            file,
            node_id: node.id(),
            range: node.range(),
            import_site_span: self.import_site_span.clone(),
            in_sdk_subtree: self.in_sdk_subtree,
            reach_certain,
            judge_only,
            written,
            in_dead_arm,
            site_file: self.site_file.clone(),
        });
    }
}

/// The item pass: evaluate every deferred group against the now-final
/// property table — all `<ItemDefinitionGroup>`s first (MSBuild's pass 2),
/// then all `<ItemGroup>`s (pass 3), each set in the order the property
/// pass encountered it. Called once per walk, after the property pass has
/// consumed the entry body and every import.
pub(super) fn replay_deferred_item_groups(entry_doc: &Document<'_>, state: &mut State<'_>) {
    state.write_all_projects();
    let groups = std::mem::take(&mut state.deferred_item_groups);
    let files = std::mem::take(&mut state.retained_imported_files);
    let definition_groups = groups
        .iter()
        .filter(|group| group.kind == DeferredGroupKind::ItemDefinitionGroup);
    let item_groups = groups
        .iter()
        .filter(|group| group.kind == DeferredGroupKind::ItemGroup);
    let using_tasks = groups
        .iter()
        .filter(|group| group.kind == DeferredGroupKind::UsingTask);
    for group in definition_groups.chain(item_groups).chain(using_tasks) {
        state.site_file = group.site_file.clone();
        state.item_pass = Some(group.kind);
        // Reinstate the positional context the group was recorded under, so
        // diagnostics/origins/SDK tolerance match inline evaluation.
        let saved_span =
            std::mem::replace(&mut state.import_site_span, group.import_site_span.clone());
        let saved_sdk = std::mem::replace(&mut state.in_sdk_subtree, group.in_sdk_subtree);
        // What MSBuild may not reach, each operation in it may not run
        // ([`feed_update_batch`]).
        let doubted = !group.reach_certain;
        state.reach_doubted += usize::from(doubted);
        let evaluate = match group.kind {
            DeferredGroupKind::ItemDefinitionGroup => evaluate_item_definition_group,
            DeferredGroupKind::ItemGroup => evaluate_item_group,
            DeferredGroupKind::UsingTask => evaluate_using_task,
        };
        // MSBuild evaluates the group's conditions in this pass, against the
        // final property table: judged here, before the group is walked.
        let judge = |node: Node<'_, '_>, dir: &Path, state: &mut State<'_>| {
            state.judge_from_path(group.written.as_ref(), |state| {
                rejection::judge_deferred(node, dir, group.reach_certain, state);
            });
            if group.kind == DeferredGroupKind::ItemGroup && group.judge_only && !group.in_dead_arm
            {
                taint_group_references_on_doubted_reads(node, state);
            }
        };
        // An `<ItemGroup>` in a `<Choose>` arm the walk could not decide, and
        // MSBuild may take, is not evaluated, but its operations may run
        // ([`forget_batches_of`]).
        let may_run_unwalked =
            group.kind == DeferredGroupKind::ItemGroup && group.judge_only && !group.in_dead_arm;
        // The children of an `<ItemGroup>` the pass evaluates are reached one
        // by one, walked or fed ([`note_element_reads`]).
        let walked_element_by_element =
            group.kind == DeferredGroupKind::ItemGroup && !group.judge_only;
        // Every `UsingTask` is registered after every `ItemGroup`, so a list
        // read there restarts no batch a later `Update` sees.
        let reads_may_restart = group.kind != DeferredGroupKind::UsingTask;
        match group.file {
            DeferredFileKey::Entry => {
                // The entry file's `MSBuildThisFile*` bindings are already
                // live (every property-pass frame restored them on exit).
                let node = resolve_deferred_node(entry_doc, group);
                if reads_may_restart {
                    note_group_reads(node, walked_element_by_element, state);
                }
                let dir = state.entry_project_dir.clone();
                judge(node, &dir, state);
                if !group.judge_only {
                    evaluate(node, state);
                } else if may_run_unwalked {
                    forget_batches_of(node, state);
                }
            }
            DeferredFileKey::Imported(index) => {
                let file = &files[index];
                let doc = file.document.document();
                // MSBuild rebinds `MSBuildThisFile{,Directory}` to the
                // *defining* file during the item pass too — an imported
                // item's `$(MSBuildThisFileDirectory)Extra.fs` resolves
                // against the import's directory, not the entry project's.
                let frame = state.enter_this_file(&file.path);
                let node = resolve_deferred_node(doc, group);
                if reads_may_restart {
                    note_group_reads(node, walked_element_by_element, state);
                }
                let dir = file
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                judge(node, &dir, state);
                if !group.judge_only {
                    evaluate(node, state);
                } else if may_run_unwalked {
                    forget_batches_of(node, state);
                }
                state.exit_this_file(frame);
            }
        }
        state.reach_doubted -= usize::from(doubted);
        state.import_site_span = saved_span;
        state.in_sdk_subtree = saved_sdk;
    }
    state.item_pass = None;
    // All items captured: collapse Include + Update into the effective set and
    // detect the versionless symptom on it (both need every item present).
    #[cfg(any(test, feature = "test-support"))]
    let causes_before = state.package_reference_uncertainties.len();
    finalize_package_references(state);
    // Every cause the collapse records is about a `PackageReference`.
    #[cfg(any(test, feature = "test-support"))]
    state.attribute_package_causes(causes_before, PackageItemKind::PackageReference);
}

/// Resolve a deferred group's node in a (re-)parsed document, verifying it
/// is the element the property pass recorded. roxmltree is deterministic so
/// this cannot fail for a faithfully retained source; if it ever does,
/// evaluating a different element would silently corrupt the item set, so
/// crash instead (correctness over availability).
fn resolve_deferred_node<'a, 'input>(
    doc: &'a Document<'input>,
    group: &DeferredItemGroup,
) -> Node<'a, 'input> {
    let node = doc
        .get_node(group.node_id)
        .expect("deferred node id resolves in its own document");
    assert_eq!(
        node.range(),
        group.range,
        "the retained document is not the one the property pass walked"
    );
    assert_eq!(node.tag_name().name(), group.kind.tag_name());
    node
}

/// Evaluate one `<ItemDefinitionGroup>` against the final property table
/// (MSBuild's pass 2 — after all properties, before any item).
///
/// Item-definition *defaults* are not threaded into captured items; the
/// group is still an `UnsupportedConstruct` (flipping `is_partial`), a
/// default `CompileOrder` makes the Compile order untrustworthy, and a
/// default on a modelled dependency item type marks the package set
/// uncertain. Defaults for custom helper item types are recorded by
/// metadata name so a later `PackageReference Include="@(Helper)"` that
/// would inherit one degrades at consumption.
fn evaluate_item_definition_group(node: Node<'_, '_>, state: &mut State<'_>) {
    // The group's condition reads the FINAL property table here, so a
    // cleanly false gate means MSBuild skips the definitions in every
    // build — no default can apply, and no uncertainty follows. Only the
    // UnsupportedConstruct diagnostic below stays unconditional: the
    // construct itself is unmodelled, and `is_partial` reports that
    // independently of whether this particular gate fired.
    let may_run = item_child_condition_may_run(node, state);
    let compile_order_default_affecting = may_run && item_definition_group_sets_compile_order(node);
    let prev_compile = state.compile_context;
    state.compile_context = prev_compile || compile_order_default_affecting;
    state.push(
        DiagnosticKind::UnsupportedConstruct {
            element: node.tag_name().name().to_string(),
        },
        node.range(),
    );
    state.compile_context = prev_compile;
    if !may_run {
        return;
    }
    // A default on a modelled dependency item type — e.g.
    // `<PackageReference><Version>1.2.3</Version></PackageReference>` gives
    // every `<PackageReference Include="A"/>` version 1.2.3. We don't
    // thread item-definition defaults into the capture, so a package ref
    // relying on one would be recorded with the wrong metadata; mark the
    // set uncertain instead. But only a default on a metadata we actually
    // *capture* can perturb the captured set — a default on an uncaptured
    // metadata (the F# SDK's `<PackageReference><GeneratePathProperty>` is the
    // motivating case) leaves every captured field untouched, so it is inert.
    if item_definition_defines_captured_package_metadata(node, state) {
        state.package_references_uncertain = true;
        state.record_package_reference_uncertainty(
            PackageReferenceUncertaintyCauseKind::ItemDefinitionDefault,
            node.range(),
        );
    }
    // A `<ProjectReference>` definition rewrites reference-semantics
    // metadata on EVERY ProjectReference item, before or after it in
    // document order (pass 2 precedes pass 3). Probed (dotnet 10,
    // 2026-07-10): a `ReferenceOutputAssembly=false` default lands on the
    // evaluated item (`-getItem:ProjectReference`) and empties
    // `ReferencePath`, while our captured metadata still reads as a full
    // reference — the captured list can't be trusted. Only an *edge-affecting*
    // default with a real value does this, though: the real SDK's own inert
    // ProjectReference item-definition (blank `Targets`, empty `OutputItemType`,
    // `ReferenceSourceTarget`) must not poison the list.
    if item_definition_defines_project_reference_metadata(node, state) {
        state.project_references_uncertain = true;
    }
    record_helper_item_definition_defaults(node, state);
}

/// A `<UsingTask>` the item pass replays: nothing of it is modelled but its
/// condition, which the replay judges before calling this.
fn evaluate_using_task(_node: Node<'_, '_>, _state: &mut State<'_>) {}

/// Whether an `<ItemDefinitionGroup>` declares at least one
/// `<ProjectReference>` metadata default that could change what a reference
/// contributes in a real build. The group gate was already screened by the
/// caller; re-screen it and each definition gate under the stricter
/// reference-list trust policy (a *trusted* clean false cannot apply; a
/// merely-undefined read is exact under the environment model).
///
/// A default flags the list only when it could change what a reference
/// contributes. Two things make it inert, and we require *both* to be false:
///
/// - **The name is inert in MSBuild's P2P protocol regardless of value**
///   ([`is_inert_project_reference_metadata`]). This is a deliberately tiny,
///   verified denylist rather than an allowlist of *significant* names: the
///   compile-time reference set (`_ResolvedProjectReferencePaths`) is gated
///   solely on `ReferenceOutputAssembly=='true'`, and a long tail of names
///   (`SetTargetFramework`, `SkipGetPlatformProperties`, `Properties`, …)
///   redirect which build of the target is produced. Enumerating that tail to
///   stay sound is a standing completeness burden; treating every *un*-listed
///   name as potentially edge-affecting is the conservative direction
///   (under-resolve, never wrong) and needs no such enumeration.
/// - **The evaluated value is empty** — MSBuild's own default for every
///   relevant metadatum (`ReferenceOutputAssembly` absent → `true`, the asset
///   lists absent → their defaults, `Targets` blank → the default targets), so
///   an empty default cannot differ from no default at all.
///
/// Together these keep the real F# SDK's own `<ItemDefinitionGroup>
/// <ProjectReference>` — which sets only `<Targets>$(ProjectReferenceBuildTargets)
/// </Targets>` (blank), an empty `<OutputItemType/>`, and
/// `<ReferenceSourceTarget>` — from poisoning the reference list of essentially
/// every real project. An untrusted/inexact value declines (the merge can't
/// reproduce it), and the value read runs through [`resolve_string_metadata`]
/// so metadatum-level `Condition`s and the escaped-value domain are handled
/// exactly as in item capture.
fn item_definition_defines_project_reference_metadata(
    node: Node<'_, '_>,
    state: &mut State<'_>,
) -> bool {
    if !reference_gate_may_run(node, state) {
        return false;
    }
    // Collect the definition children first: the value read below borrows
    // `state` mutably, so it cannot run inside a `state`-borrowing iterator.
    let definitions: Vec<Node<'_, '_>> = node
        .children()
        .filter(Node::is_element)
        .filter(|child| modelled_item_kind_for_element(*child) == Some(ItemKind::ProjectReference))
        .collect();
    for definition in definitions {
        if !reference_gate_may_run(definition, state) {
            continue;
        }
        // The distinct not-inert-by-name metadata names this definition
        // declares (as attributes or child elements). Collected first (owned)
        // because the value read borrows `state` mutably.
        let names = potentially_edge_affecting_metadata_names_on(definition);
        for name in names {
            // Empty / absent ⇒ `Known(None)` (MSBuild's own default, inert);
            // a real value ⇒ `Known(Some(_))`; an untrusted read ⇒ `Unknown`.
            // Flag the latter two.
            if matches!(
                resolve_string_metadata(definition, state, &name),
                ItemMetadataValue::Known(Some(_)) | ItemMetadataValue::Unknown
            ) {
                return true;
            }
        }
    }
    false
}

/// Metadata that is inert on a `<ProjectReference>` in MSBuild's P2P protocol
/// *regardless of value* — verified against `Microsoft.Common.CurrentVersion.targets`
/// (dotnet 8/10). Neither removes the target from the compile-time reference set
/// (`_ResolvedProjectReferencePaths` is gated only on
/// `ReferenceOutputAssembly=='true'`) nor redirects which build of the target is
/// produced: `OutputItemType` merely *adds* the output to an extra item type
/// (removing it from `ReferencePath` needs `ReferenceOutputAssembly=false` too),
/// and `ReferenceSourceTarget` is the provenance marker the protocol itself
/// stamps (`ProjectReference`). Kept deliberately small — an over-short list only
/// costs precision (a genuinely-inert name declines conservatively), never
/// soundness, whereas a too-long one could trust a redirected edge. `Private`
/// (copy-local) is inert too but omitted on purpose: declining a blanket
/// `<Private>` default is a cheap, rare under-resolution.
fn is_inert_project_reference_metadata(name: &str) -> bool {
    const INERT: &[&str] = &["OutputItemType", "ReferenceSourceTarget"];
    INERT.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// The distinct (case-insensitive) *not-inert-by-name* metadata names a
/// `<ProjectReference>` item-definition declares, whether as attributes or
/// child elements. Deduped so each is value-checked once.
fn potentially_edge_affecting_metadata_names_on(definition: Node<'_, '_>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        if !is_inert_project_reference_metadata(name)
            && !names.iter().any(|seen| seen.eq_ignore_ascii_case(name))
        {
            names.push(name.to_string());
        }
    };
    for attr in definition.attributes() {
        if is_item_metadata_attribute(attr.name()) {
            push(attr.name());
        }
    }
    for child in definition.children().filter(Node::is_element) {
        push(child.tag_name().name());
    }
    names
}

/// The metadata names a captured [`crate::PackageReference`] /
/// [`crate::GlobalPackageReference`] / [`crate::PackageVersion`] /
/// [`crate::FrameworkReference`] actually records. The uncertainty contract is
/// about *these* fields: `package_references_uncertain == false` promises the
/// resolver that our captured id + version + assets match MSBuild's. A metadata
/// outside this set is one we never read, so nothing we produce can depend on
/// it. Keep in lock-step with the struct fields in `lib.rs`.
fn captured_package_metadata_names(kind: PackageItemKind) -> &'static [&'static str] {
    match kind {
        // Both carry the full metadata set (`lib.rs` `PackageReference` /
        // `GlobalPackageReference`).
        PackageItemKind::PackageReference | PackageItemKind::GlobalPackageReference => &[
            "version",
            "versionoverride",
            "includeassets",
            "excludeassets",
            "privateassets",
        ],
        // `PackageVersion` records only its `Version` (central-package metadata).
        PackageItemKind::PackageVersion => &["version"],
        // `FrameworkReference` records only its identity — no metadata at all,
        // so every default on it is inert.
        PackageItemKind::FrameworkReference => &[],
    }
}

/// Whether an `<ItemDefinitionGroup>` declares a default for a metadata we
/// *capture* on a modelled dependency item type — the only kind of default
/// that can make the captured package set diverge from MSBuild's (we do not
/// thread item-definition defaults into the capture). A default on a metadata
/// we never record (e.g. `GeneratePathProperty`, `NoWarn`) cannot perturb any
/// captured field, and an item definition never adds or removes items, so
/// identity is safe too — hence such a group is inert and raises no
/// uncertainty. The group gate was already screened by the caller; screen each
/// child's and each metadatum's own `Condition` (a cleanly-false gate cannot
/// apply; an untrusted one still might), mirroring
/// [`item_definition_defines_project_reference_metadata`]. Metadata appears as
/// child elements or as attributes ([`is_item_metadata_attribute`]).
fn item_definition_defines_captured_package_metadata(
    node: Node<'_, '_>,
    state: &State<'_>,
) -> bool {
    node.children()
        .filter(Node::is_element)
        .filter_map(|child| package_item_kind_for_element(child).map(|kind| (child, kind)))
        .filter(|(child, _)| reference_gate_may_run(*child, state))
        .any(|(child, kind)| {
            let captured = captured_package_metadata_names(kind);
            let names_a_captured = |name: &str| {
                captured
                    .iter()
                    .any(|captured| name.eq_ignore_ascii_case(captured))
            };
            child.attributes().any(|attr| {
                is_item_metadata_attribute(attr.name()) && names_a_captured(attr.name())
            }) || child
                .children()
                .filter(Node::is_element)
                .filter(|metadata| reference_gate_may_run(*metadata, state))
                .any(|metadata| names_a_captured(metadata.tag_name().name()))
        })
}

/// Evaluate one `<ItemGroup>` — its own `Condition` gate and then each
/// child item — against the current property table.
fn evaluate_item_group(node: Node<'_, '_>, state: &mut State<'_>) {
    // A group that contributes Compile items makes its own condition
    // Compile-affecting: an undefined-property or unmodeled condition
    // here decides whether those files compile. Set the context around
    // both the condition check and the body walk (so each Compile
    // child's own condition is covered too), then restore.
    //
    // Inside the SDK installation tree (`in_sdk_subtree`) only the Compile
    // children that can run count (see `sdk_compile_operation_may_run`): the
    // SDK's default-item groups are gated on properties we cannot always pin
    // (`<ItemGroup Condition="'$(EnableDefaultItems)' == 'true'">`), and when
    // every Compile child inside is itself cleanly dead that gate decides
    // nothing. The link-metadata `<Compile Update=…>` group never counts: it
    // cannot change the source set.
    // Set `compile_context` for the group's *own* condition only (it
    // gates the inclusion of any Compile children), then restore before
    // walking the children — each child manages its own context in
    // `walk_item_child`, so a non-Compile sibling isn't tainted.
    // Set both context flags for the group's *own* condition (it
    // gates the inclusion of any Compile / package-reference
    // children), then restore before walking the children — each
    // child re-manages its own context in `walk_item_child`.
    let prev = state.compile_context;
    let prev_pkg = state.package_context;
    let has_package_child = item_group_has_package_child(node);
    // A helper-only or modelled-item group can still feed the package
    // set later via `<PackageReference Include="@(SomeItem)" />`,
    // including from SDK props/targets. Taint helper lists and mark
    // modelled lists untracked when the group gate is untrusted; the
    // package flag flips only if a package/framework reference
    // actually consumes the list.
    let item_lists_tainted_by_group_condition = item_lists_gated_by_group_condition(node, state);
    let group_condition_tainted = !item_lists_tainted_by_group_condition.is_empty()
        && evaluate_item_condition_silent_with_sdk_taint(node, state).1;
    // The group's own gate can hide (or phantom-include) whole reference
    // list operations; work out what its children could do before deciding
    // the gate, so each arm below can poison the list appropriately.
    let reference_risk = project_reference_group_risk(node, state);
    let group_reads_untrusted =
        state.condition_reads_untrusted_value(node, &state.entry_project_dir);
    state.compile_context = prev || item_group_has_compile_child_that_may_run(node, state);
    state.package_context = prev_pkg || has_package_child;
    if has_package_child {
        state.note_package_uncertain_if_condition_uses_sdk_taint(node);
    }
    // Whether the walk decided the group's gate from certain inputs, probes
    // included: what it walks under one it did not, MSBuild may not run.
    let gate_certain = attribute(node, "Condition").is_none_or(|condition| {
        directory_build::decided_from_certain_inputs(state, &condition, &state.entry_project_dir)
    });
    let gate = evaluate_item_condition(node, state);
    if group_condition_tainted {
        item_lists_tainted_by_group_condition.apply(state);
    }
    let restore = |state: &mut State<'_>| {
        state.compile_context = prev;
        state.package_context = prev_pkg;
    };
    match gate {
        CondGate::Run => {
            // Walked only on an untrusted true: any reference the children
            // add may be absent from the real build — a phantom edge.
            // (Mutating children flag themselves when walked.)
            if group_reads_untrusted && reference_risk.list_op {
                state.project_references_uncertain = true;
            }
            restore(state);
            state.reach_doubted += usize::from(!gate_certain);
            for child in node.children().filter(Node::is_element) {
                let update = UpdateSpec::of(child);
                note_element_reads(child, &update, state);
                taint_walked_reference_on_doubted_reads(child, state);
                walk_item_child(child, &update, state);
            }
            state.reach_doubted -= usize::from(!gate_certain);
        }
        CondGate::Skip => {
            // Skipped only on an untrusted false: a hidden mutation may run
            // in the real build against the list we captured. A skipped
            // Include is a reference the build may have and the list lacks,
            // so the list is published incomplete
            // (`ParsedProject::project_references_incomplete`), as is
            // anything derived from it.
            if group_reads_untrusted && reference_risk.mutation {
                state.project_references_uncertain = true;
            }
            if group_reads_untrusted && reference_risk.list_op {
                state.project_reference_includes_hidden = true;
            }
            // One the build makes there holds items the list lacks where it
            // reads a name the walk doubts.
            taint_group_references_on_doubted_reads(node, state);
            restore(state);
            feed_unwalked_group(node, state);
        }
        CondGate::Unsupported => {
            // Record the carve-outs while both contexts are still set.
            emit_unsupported_condition(node, state);
            // An unsupported gate is untrusted by construction: probed
            // (dotnet 10, 2026-07-10) — an `<ItemGroup>` on a
            // property-function condition containing `<ProjectReference
            // Update ReferenceOutputAssembly=false>` empties
            // `ReferencePath` while we still carry the un-mutated Include.
            if reference_risk.mutation {
                state.project_references_uncertain = true;
            }
            if reference_risk.list_op {
                state.project_reference_includes_hidden = true;
            }
            taint_group_references_on_doubted_reads(node, state);
            restore(state);
            feed_unwalked_group(node, state);
        }
    }
}

/// Whether the gate of `element` (a reference, or its group) is false
/// whatever the names the walk doubts hold
/// ([`State::reference_gate_decision`]).
fn reference_gate_is_dead(element: Node<'_, '_>, state: &State<'_>) -> bool {
    let dir = state.entry_project_dir.clone();
    attribute(element, "Condition").is_some_and(|condition| {
        state.reference_gate_decision(&condition, Some(&dir)) == Some(false)
    })
}

/// Whether `node` is a `<ProjectReference>` `Include` whose `Include` or
/// `Exclude` reads a name the walk doubts ([`State::raw_reads_a_doubted_name`]:
/// unpinned, SDK-tainted, or held as no value it can show undefined), read as
/// an item spec reads it, off its text alone, so that asking probes nothing.
///
/// Such a reference the build makes leaves the reference list uncertain
/// ([`ParsedProject::project_references_uncertain`]). A value the walk
/// computes from such a name may name a different target (`Include`) or strip
/// one it kept (`Exclude`): a phantom edge for a reference-semantics consumer.
/// One it does not compute, it drops with the element, though MSBuild holds
/// items there that the list then lacks (#1098). So the list is flagged
/// whatever the walk then does with the element.
///
/// An `Exclude` excludes nothing from an `Include` that is empty whatever the
/// names the walk doubts hold: one that reads none of them and expands, with
/// no file system, to no item. Its doubt then moves no reference.
fn reads_a_doubted_name(node: Node<'_, '_>, state: &State<'_>) -> bool {
    if !(node.is_element()
        && modelled_item_kind_for_element(node) == Some(ItemKind::ProjectReference))
    {
        return false;
    }
    let Some(include) = attribute(node, "Include") else {
        return false;
    };
    if state.raw_reads_a_doubted_name(&include) {
        return true;
    }
    let include_is_empty = || {
        let (value, issues) = properties::substitute(&include, &state.lookup);
        // An undefined read the walk shows exact is MSBuild's empty too.
        issues.iter().all(|issue| {
            matches!(issue, Issue::Undefined { name } if state.undefined_read_is_exact(name))
        }) && value
                .ignoring_trust()
                .as_escaped()
                .split(';')
                .all(|fragment| {
                    // An item list the walk knows exactly to be empty is no
                    // item either; one it does not know may hold some.
                    let fragment = fragment.trim();
                    fragment.is_empty()
                        || exact_item_list_reference(fragment).is_some_and(|item_type| {
                            item_list_view(item_type, state).is_some_and(|items| items.is_empty())
                        })
                })
    };
    attribute(node, "Exclude").is_some_and(|raw| state.raw_reads_a_doubted_name(&raw))
        && !include_is_empty()
}

/// Flag the reference list for the `<ProjectReference>` at
/// `node`, which the item pass reaches in a group it walks, unless its own
/// gate is dead: asked as the walk reaches it, so that an item read of
/// `@(ProjectReference)` before it in the group sees the list as it stood.
/// Its gate is probed only for a spec that reads a doubted name.
fn taint_walked_reference_on_doubted_reads(node: Node<'_, '_>, state: &mut State<'_>) {
    if reads_a_doubted_name(node, state) && !reference_gate_is_dead(node, state) {
        state.project_references_uncertain = true;
    }
}

/// [`taint_walked_reference_on_doubted_reads`] for every `<ProjectReference>`
/// of the `<ItemGroup>` at `node`, a group the real build may make and the
/// walk does not walk: one under a gate it skipped or could not evaluate, or
/// judged only (an arm of a `<Choose>` it could not decide). A group whose
/// own gate is dead holds none the build makes. Gates are probed only where
/// a reference's spec reads a doubted name, so a group with none adds
/// nothing to the read set.
fn taint_group_references_on_doubted_reads(node: Node<'_, '_>, state: &mut State<'_>) {
    let doubted: Vec<Node<'_, '_>> = node
        .children()
        .filter(|child| reads_a_doubted_name(*child, state))
        .collect();
    if doubted.is_empty() || reference_gate_is_dead(node, state) {
        return;
    }
    if doubted
        .into_iter()
        .any(|child| !reference_gate_is_dead(child, state))
    {
        state.project_references_uncertain = true;
    }
}

/// What the `<ProjectReference>` children of an `<ItemGroup>` could do to
/// the reference list if the group runs, for deciding whether the group's
/// own gate can hide a divergence. A child whose own condition is a
/// *trusted* clean false can never run (environment model — see
/// [`State::condition_reads_untrusted_value`]); anything else may.
struct ProjectReferenceGroupRisk {
    /// A child may Update/Remove — falsifying references already captured.
    mutation: bool,
    /// A child may perform any list operation (Include/Update/Remove).
    list_op: bool,
}

fn project_reference_group_risk(
    node: Node<'_, '_>,
    state: &State<'_>,
) -> ProjectReferenceGroupRisk {
    let mut risk = ProjectReferenceGroupRisk {
        mutation: false,
        list_op: false,
    };
    for child in node.children().filter(Node::is_element) {
        if modelled_item_kind_for_element(child) != Some(ItemKind::ProjectReference) {
            continue;
        }
        let mutation = child.has_attribute("Update") || child.has_attribute("Remove");
        if !mutation && !child.has_attribute("Include") {
            continue;
        }
        if !reference_gate_may_run(child, state) {
            continue;
        }
        risk.list_op = true;
        risk.mutation = risk.mutation || mutation;
    }
    risk
}

/// Whether a node's own `Condition` could let it run in a real build, under
/// the reference-list trust policy: only a *trusted* clean false — decided
/// without unpinned or SDK-tainted reads — proves it cannot.
fn reference_gate_may_run(node: Node<'_, '_>, state: &State<'_>) -> bool {
    match evaluate_item_condition_silent(node, state).0 {
        CondGate::Run | CondGate::Unsupported => true,
        CondGate::Skip => state.condition_reads_untrusted_value(node, &state.entry_project_dir),
    }
}

/// What the `<ItemGroup>`s of an undecided `<Choose>`'s still-possible
/// branches could do to the item table, by item type.
///
/// Items are pass-3 content: they write no property, so the only lists such a
/// branch can disturb are those of the item types it names, and each is
/// answered on its own axis by [`Self::apply`]. Purely structural — the
/// children's own `Condition`s are not consulted, since a branch that may or
/// may not run gives no gate inside it a settled meaning, and an operation
/// that cannot change its list (a metadata-only `Update`) is counted all the
/// same.
#[derive(Debug, Default)]
pub(super) struct UndecidedChooseItems {
    /// A `Compile`/`CompileBefore`/`CompileAfter` operation.
    compile: bool,
    /// A package-affecting item ([`package_item_kind_for_name`]).
    package: bool,
    /// A `<ProjectReference Include>`: a reference the build may have and
    /// the list lacks, so the list is published incomplete
    /// (`ParsedProject::project_references_incomplete`).
    project_reference_include: bool,
    /// Any other `<ProjectReference>` operation, which may falsify references
    /// already captured.
    project_reference_mutation: bool,
    /// Every other item type named, as spelled.
    helper_item_types: Vec<String>,
}

impl UndecidedChooseItems {
    /// Record each item operation in `group`.
    pub(super) fn note_item_group(&mut self, group: Node<'_, '_>) {
        for child in group.children().filter(Node::is_element) {
            match modelled_item_kind_for_element(child) {
                Some(ItemKind::ProjectReference) => {
                    let plain_include = child.has_attribute("Include")
                        && !child.has_attribute("Update")
                        && !child.has_attribute("Remove");
                    if plain_include {
                        self.project_reference_include = true;
                    } else {
                        self.project_reference_mutation = true;
                    }
                }
                Some(ItemKind::Compile | ItemKind::CompileBefore | ItemKind::CompileAfter) => {
                    self.compile = true;
                }
                None if package_item_kind_for_element(child).is_some() => self.package = true,
                None => self
                    .helper_item_types
                    .push(child.tag_name().name().to_string()),
            }
        }
    }

    /// Mark every item list a recorded operation could reach as untrustworthy,
    /// and nothing else. `span` is the `<Choose>`'s.
    ///
    /// No axis is tolerated in an SDK file: a Compile operation in a branch
    /// that may run is one that may run, which the SDK's Compile tolerance
    /// never covers (see [`crate::ParsedProject::items_uncertain`]).
    pub(super) fn apply(self, span: Range<usize>, state: &mut State<'_>) {
        if self.compile {
            for kind in [
                ItemKind::Compile,
                ItemKind::CompileBefore,
                ItemKind::CompileAfter,
            ] {
                state.mark_untracked_item_list(modelled_item_type(kind));
            }
            state.items_uncertain = true;
            state.record_compile_item_uncertainty(
                CompileItemUncertaintyCauseKind::Structural(
                    StructuralCompileItemUncertainty::UnsupportedChoose,
                ),
                span.clone(),
            );
        }
        if self.package {
            state.package_references_uncertain = true;
            state.record_package_reference_uncertainty(
                PackageReferenceUncertaintyCauseKind::Structural(
                    StructuralPackageReferenceUncertainty::UnsupportedChoose,
                ),
                span,
            );
        }
        if self.project_reference_include || self.project_reference_mutation {
            state.mark_untracked_item_list(modelled_item_type(ItemKind::ProjectReference));
            state.project_reference_includes_hidden = true;
        }
        if self.project_reference_mutation {
            state.project_references_uncertain = true;
        }
        for item_type in &self.helper_item_types {
            state.taint_item_list(item_type);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompileOrderSlot {
    CompileFirst,
    ExplicitCompileBefore,
    CompileBefore,
    Compile,
    CompileAfter,
    ExplicitCompileAfter,
    CompileLast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompileOrderEffect {
    Slot(CompileOrderSlot),
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemPlacement {
    Compile(CompileOrderEffect),
    ProjectReference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PackageItemKind {
    PackageReference,
    FrameworkReference,
    PackageVersion,
    GlobalPackageReference,
}

/// Restate the strand walking an element named, judged against an empty batch
/// (the diagnostics from `from` on), as the batch judges it: where every
/// outcome strands at one fragment, that fragment, certain; where some
/// outcome strands, or the batch is not followed, a fragment MSBuild may
/// strand at. A batch that holds keys may stop the spec earlier than an empty
/// one does, and design-time evaluation may hold keys a build does not.
fn restate_named_strand(
    from: usize,
    causes_from: usize,
    verdict: &BatchVerdict,
    state: &mut State<'_>,
) {
    let restate = |kind: &mut DiagnosticKind| {
        let DiagnosticKind::StrandedUpdatePrefix { update, fragment } = &*kind else {
            return;
        };
        if fragment.is_empty() {
            return;
        }
        let update = update.clone();
        *kind = match verdict {
            BatchVerdict::Strands(certain) => DiagnosticKind::StrandedUpdatePrefix {
                update,
                fragment: certain.clone(),
            },
            BatchVerdict::MayStrandAt(possible) => DiagnosticKind::MayStrandUpdatePrefix {
                update,
                fragment: possible.clone(),
            },
            BatchVerdict::MayStrand | BatchVerdict::HoldsUnfollowed => {
                DiagnosticKind::MayStrandUpdatePrefix {
                    update,
                    fragment: fragment.clone(),
                }
            }
            // The batch's own outcomes strand nothing here, but walking the
            // element declined already (an over-decline, kept: #1197):
            // the strand it named is no certain one.
            BatchVerdict::Holds => DiagnosticKind::MayStrandUpdatePrefix {
                update,
                fragment: fragment.clone(),
            },
        };
    };
    // The project diagnostic and the Compile set's own record of it (which
    // the LSP's deferral explanation reads) say the same.
    for diagnostic in &mut state.diagnostics[from..] {
        restate(&mut diagnostic.kind);
    }
    for cause in &mut state.compile_item_uncertainties[causes_from..] {
        if let CompileItemUncertaintyCauseKind::Diagnostic(kind) = &mut cause.kind {
            restate(kind);
        }
    }
}

/// Whether the order the batch adds for an `Update` at `node` of
/// `item_type`, of the expanded `spec`, may stand: the evaluation's SDK is
/// one it may rest on ([`batch_sdk_may_commit`]), and every key the `Update`
/// could match on lies in the domain MSBuild's versions key alike
/// ([`item_spec::key_in_invariant_domain`]): its own fragments, and the
/// identities of the items of its type included so far
/// ([`State::out_of_domain_keys_included`]).
fn batch_commit_in_domain(
    node: Node<'_, '_>,
    item_type: &str,
    spec: SplitSpec<'_>,
    state: &State<'_>,
) -> bool {
    if !batch_sdk_may_commit(state) || state.out_of_domain_keys_included.contains(item_type) {
        return false;
    }
    // A Compile `Update` that writes no `CompileOrder` moves no item, so what
    // it matches changes no order: nothing to read.
    if item_type == "Compile" && !writes_compile_order(node) {
        return true;
    }
    batch_fragments(spec)
        .all(|fragment| item_spec::key_in_invariant_domain(&fragment_identity(fragment)))
}

/// Whether the order the batch adds may rest on the SDK this evaluation runs
/// under: the entry project's SDK resolves into the canonical .NET layout
/// ([`State::entry_sdk_version_dir`]), of major version 10 or later. An
/// unknown SDK counts as an earlier one.
///
/// SDK 8.0.425's MSBuild keys an item the walk cannot see as an identity: an
/// `Include` it does not take (its own gate false, its group's), an item of
/// another type a transform fills from Compile metadata. Its `GetFullPath`
/// throws on a NUL in any of them while a multi-fragment `Update` keys the
/// list, so it rejects the project, where SDKs 10.0.112 and 10.0.401 do not
/// (probed, #1157 rounds 42 and 44). No list of the routes a NUL takes there
/// closes (a property function can build `%00` from parts, an environment
/// value can hold it, an item type the walk does not model can carry it), so
/// the SDK, not the route, is what the order rests on. NUL identities are
/// #1224.
fn batch_sdk_may_commit(state: &State<'_>) -> bool {
    state
        .entry_sdk_version_dir
        .as_deref()
        .and_then(|dir| {
            dir.file_name()?
                .to_str()?
                .split('.')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .is_some_and(|major| major >= 10)
}

/// Whether the item at `node` writes `CompileOrder`, as an attribute or a
/// metadatum element.
fn writes_compile_order(node: Node<'_, '_>) -> bool {
    node.attributes()
        .any(|attr| attr.name().eq_ignore_ascii_case("CompileOrder"))
        || node.children().any(|child| {
            child.is_element() && child.tag_name().name().eq_ignore_ascii_case("CompileOrder")
        })
}

/// Note that an item of `item_type` whose identity is `identity` has been
/// included, for [`batch_commit_in_domain`].
fn note_included_key(item_type: &'static str, identity: &str, state: &mut State<'_>) {
    if !item_spec::key_in_invariant_domain(identity) {
        state.out_of_domain_keys_included.insert(item_type);
    }
}

fn walk_item_child(node: Node<'_, '_>, update: &UpdateSpec<'_>, state: &mut State<'_>) {
    #[cfg(any(test, feature = "test-support"))]
    let causes_before = state.package_reference_uncertainties.len();
    // MSBuild's batch of `Update`s, judged for the types whose `Update`s the
    // walk models, whatever the element's condition: see
    // [`update_may_strand`]. Where walking the element names the fragment
    // its spec strands at ([`DiagnosticKind::StrandedUpdatePrefix`]), judged
    // against an empty batch, that one decline stands, saying what the batch
    // says ([`restate_named_strand`]).
    let fed = batched_item_type(node)
        .map(|item_type| (item_type, feed_update_batch(node, item_type, update, state)));
    let diagnostics_before = state.diagnostics.len();
    let compile_causes_before = state.compile_item_uncertainties.len();
    walk_item_child_unattributed(node, state);
    let named_a_strand = state.diagnostics[diagnostics_before..].iter().any(|d| {
        matches!(&d.kind, DiagnosticKind::StrandedUpdatePrefix { fragment, .. } if !fragment.is_empty())
    });
    match fed {
        _ if named_a_strand => {
            if let Some((_, verdict)) = &fed {
                restate_named_strand(diagnostics_before, compile_causes_before, verdict, state);
            }
        }
        Some((item_type, BatchVerdict::Strands(fragment))) => {
            note_batch_declined(node, item_type, Strand::Certain(fragment), state)
        }
        Some((item_type, BatchVerdict::MayStrandAt(fragment))) => {
            note_batch_declined(node, item_type, Strand::Possible(fragment), state)
        }
        Some((item_type, BatchVerdict::MayStrand)) => {
            note_update_may_strand(node, item_type, state)
        }
        Some((_, BatchVerdict::Holds | BatchVerdict::HoldsUnfollowed)) | None => {}
    }
    // What the package set's causes say about another dependency list is the
    // probe's business only.
    #[cfg(any(test, feature = "test-support"))]
    if let Some(kind) = package_item_kind_for_element(node) {
        state.attribute_package_causes(causes_before, kind);
    }
}

fn walk_item_child_unattributed(node: Node<'_, '_>, state: &mut State<'_>) {
    // PackageReference/FrameworkReference are the NuGet dependency set — a
    // separate concern from Compile order / project edges, with their own
    // bucket, metadata, and uncertainty flag. SDK dependency items participate
    // in the same capture machinery as user-authored ones: they evaluate
    // against the final property table, so a cleanly-evaluated SDK item is
    // captured with certainty, and only concrete unevaluable constructs (or
    // taint from an untrusted SDK property write) degrade the set.
    match package_item_kind_for_element(node) {
        Some(PackageItemKind::PackageReference) => {
            let prev = state.package_context;
            state.package_context = true;
            walk_package_reference(node, state);
            state.package_context = prev;
            return;
        }
        Some(PackageItemKind::FrameworkReference) => {
            let prev = state.package_context;
            state.package_context = true;
            walk_framework_reference(node, state);
            state.package_context = prev;
            return;
        }
        Some(
            kind @ (PackageItemKind::PackageVersion | PackageItemKind::GlobalPackageReference),
        ) => {
            let prev = state.package_context;
            state.package_context = true;
            match kind {
                PackageItemKind::PackageVersion => walk_package_version(node, state),
                PackageItemKind::GlobalPackageReference => {
                    walk_global_package_reference(node, state)
                }
                PackageItemKind::PackageReference | PackageItemKind::FrameworkReference => {
                    unreachable!("unexpected dependency item")
                }
            }
            state.package_context = prev;
            return;
        }
        None => {}
    }
    let Some(kind) = modelled_item_kind_for_element(node) else {
        walk_generic_item_child(node, state);
        return;
    };
    // Only a Compile-flavoured item's *inclusion* decisions (its condition,
    // item operations, and Include path) can change which sources compile —
    // and inside the SDK tree only when the operation can run at all (see
    // `sdk_compile_operation_may_run`). Scope `compile_context` to exactly that span,
    // so an unrelated diagnostic in the same group (a `<ProjectReference>`
    // problem, or `Link="$(Missing)"` display metadata) does not spuriously
    // mark the Compile set uncertain. Single restore on return.
    let compile_affecting =
        compile_child_can_change_source_set(node) && sdk_compile_operation_may_run(node, state);
    let prev = state.compile_context;
    state.compile_context = compile_affecting;
    let diagnostics_before = state.diagnostics.len();
    let metadata_diagnostics = walk_item_child_inner(node, kind, state);
    // Every way the walk can drop part of a `<ProjectReference Include>` it
    // reached — an unsupported gate, an unevaluable value, a wildcard or item
    // reference we cannot expand — raises a diagnostic, so one raised here
    // means the captured list may lack an item MSBuild has. A diagnostic about
    // a captured item's metadata drops nothing (the metadatum carries its own
    // doubt), so those are not counted.
    if kind == ItemKind::ProjectReference
        && node.has_attribute("Include")
        && state.diagnostics.len() - diagnostics_before != metadata_diagnostics
    {
        state.project_reference_includes_hidden = true;
    }
    state.compile_context = prev;
}

fn walk_item_child_inner(node: Node<'_, '_>, kind: ItemKind, state: &mut State<'_>) -> usize {
    let item_type = modelled_item_type(kind);
    if modelled_item_list_operation_may_change_list(node, kind) {
        let (_, condition_tainted) = evaluate_item_condition_silent_with_sdk_taint(node, state);
        if condition_tainted {
            state.mark_untracked_item_list(item_type);
        }
    }
    // A reference list operation decided by an *untrusted* read (an unpinned
    // or SDK-tainted property — not a merely-undefined one, which the
    // environment model resolves exactly) may go the other way in a real
    // build. Which direction poisons the list depends on the outcome below.
    let untrusted_reference_op = kind == ItemKind::ProjectReference
        && modelled_item_list_operation_may_change_list(node, kind)
        && state.condition_reads_untrusted_value(node, &state.entry_project_dir);
    let is_mutation = node.has_attribute("Update") || node.has_attribute("Remove");
    match evaluate_item_condition(node, state) {
        CondGate::Run => {
            // Kept only on an untrusted true: an Include the real build may
            // not make would be a phantom edge. (A mutation that runs is
            // flagged by the Update/Remove gate below regardless.)
            if untrusted_reference_op {
                state.project_references_uncertain = true;
            }
        }
        CondGate::Skip => {
            // Excluded only by an untrusted false: the real build may run
            // the mutation against the list we captured. A dropped Include
            // is a reference the build may have and the list lacks, so the
            // list is published incomplete
            // (`ParsedProject::project_references_incomplete`), as is
            // anything derived from it.
            if untrusted_reference_op {
                if is_mutation {
                    state.project_references_uncertain = true;
                } else {
                    state.project_reference_includes_hidden = true;
                }
            }
            return 0;
        }
        CondGate::Unsupported => {
            emit_unsupported_condition(node, state);
            // A mutation behind a condition we can't evaluate may still run
            // in the real build — the captured list can't be trusted either
            // way (see the Update/Remove gate below).
            if kind == ItemKind::ProjectReference && is_mutation {
                state.project_references_uncertain = true;
            }
            return 0;
        }
    }
    if is_compile_item_kind(kind) && is_metadata_only_item_update(node) {
        if kind == ItemKind::Compile && compile_item_sets_compile_order(node) {
            apply_compile_order_update(node, state);
        }
        return 0;
    }
    if node.has_attribute("Include") || node.has_attribute("Update") || node.has_attribute("Remove")
    {
        state.mark_untracked_item_list(item_type);
    }
    if kind == ItemKind::ProjectReference && apply_project_reference_remove(node, state) {
        return 0;
    }
    if diagnose_item_op(node, "Update", state) || diagnose_item_op(node, "Remove", state) {
        // The mutation is skipped, so earlier `Include`s stand un-mutated in
        // the captured list. MSBuild honours both (dotnet 10 probe: a
        // `Remove`, or an `Update` writing `ReferenceOutputAssembly=false`,
        // strips the reference from `ReferencePath`), so the list may now
        // claim references the real build doesn't make — flag it rather than
        // let a reference-semantics consumer fold a DLL from it.
        if kind == ItemKind::ProjectReference {
            state.project_references_uncertain = true;
        }
        return 0;
    }
    // `Exclude` is only an unsupported operation when there's no glob
    // resolver to honour it; with one present the element routes through
    // the glob seam below (Exclude applies to literal includes too).
    if state.glob_resolver.is_none() && diagnose_item_op(node, "Exclude", state) {
        return 0;
    }
    let placement = match kind {
        ItemKind::ProjectReference => ItemPlacement::ProjectReference,
        ItemKind::Compile | ItemKind::CompileBefore | ItemKind::CompileAfter => {
            let Some(effect) = compile_order_effect(node, kind, state) else {
                return 0;
            };
            ItemPlacement::Compile(effect)
        }
    };
    let include = attribute(node, "Include");
    let Some(include) = include.as_deref() else {
        return 0;
    };
    // `ReferenceOutputAssembly` / `ExcludeAssets` shape what a
    // `<ProjectReference>` contributes to the consumer's reference set and
    // are meaningless on Compile items, which carry no modelled metadata:
    // nothing downstream reads anything but their kind, path and order.
    let diagnostics_before_metadata = state.diagnostics.len();
    let metadata = match kind {
        ItemKind::ProjectReference => ItemMetadata {
            reference_output_assembly: resolve_string_metadata(
                node,
                state,
                "ReferenceOutputAssembly",
            ),
            exclude_assets: resolve_string_metadata(node, state, "ExcludeAssets"),
            include_assets: resolve_string_metadata(node, state, "IncludeAssets"),
            private_assets: resolve_string_metadata(node, state, "PrivateAssets"),
            unmodelled_reference_metadata: project_reference_has_unmodelled_significant_metadata(
                node, state,
            ),
            #[cfg(any(test, feature = "test-support"))]
            row: Some(read_exact_metadata_quietly(node, state)),
        },
        ItemKind::Compile | ItemKind::CompileBefore | ItemKind::CompileAfter => ItemMetadata {
            reference_output_assembly: ItemMetadataValue::ABSENT,
            exclude_assets: ItemMetadataValue::ABSENT,
            include_assets: ItemMetadataValue::ABSENT,
            private_assets: ItemMetadataValue::ABSENT,
            unmodelled_reference_metadata: false,
            #[cfg(any(test, feature = "test-support"))]
            row: None,
        },
    };
    let metadata_diagnostics = state.diagnostics.len() - diagnostics_before_metadata;
    // Substitute $(...) FIRST, then split on ';'. Property values are
    // allowed to be semicolon-delimited lists in MSBuild, so
    // `Include="$(ExtraFiles)"` may expand into multiple items even
    // though the raw attribute looks like one.
    let expansion = state.expand(include, node.range());
    if expansion.had_issue() {
        // Substitution failure leaves a path with empty fragments or
        // residual `$(...)`. Either way the result is corrupt; we refuse
        // to emit a misleading item.
        return 0;
    }
    let spelled = msbuild_spelling(include, expansion.value.ignoring_trust());
    match state.glob_resolver {
        None => {
            let Ok(fragments) = spec_fragments(&spelled) else {
                // The declined `Include`'s diagnostic is its own, not its
                // metadata's: none of it is subtracted.
                decline_spanning_spec(node, spelled.as_escaped(), state);
                return 0;
            };
            for entry in fragments {
                push_include_entry(node, kind, placement, entry, &metadata, state);
            }
        }
        Some(resolver) => {
            route_item_through_resolver(
                node, kind, placement, &spelled, &metadata, resolver, state,
            );
        }
    }
    metadata_diagnostics
}

/// Per-element item metadata, resolved once and copied onto every
/// [`ResolvedItem`] the element's `Include` expands to.
struct ItemMetadata {
    reference_output_assembly: ItemMetadataValue,
    exclude_assets: ItemMetadataValue,
    include_assets: ItemMetadataValue,
    private_assets: ItemMetadataValue,
    unmodelled_reference_metadata: bool,
    /// Every metadatum a `<ProjectReference>` declares, as an item table reads
    /// it, for the reference's row (`OrderedResolvedItem::row`). `None` on a
    /// Compile item.
    #[cfg(any(test, feature = "test-support"))]
    row: Option<GenericItemMetadata>,
}

/// `<ProjectReference>` metadata this evaluator does not model but the SDK's
/// P2P protocol treats as significant for what (if anything) the reference
/// puts on `ReferencePath`. Probed (dotnet 10, 2026-07-10, prebuilt target,
/// entry edge): `BuildReference="false"` and `Targets="Clean"` both remove
/// the target from `ReferencePath`; the `Set*` / property-list names mutate
/// the referenced project's *evaluation*, so the DLL the real build
/// references may not be the one a trust-the-capture walk would locate.
/// Unrecognized names are inert in the protocol (probed: custom metadata,
/// `OutputItemType`, and `Private="false"` all keep the target on
/// `ReferencePath`), so this is a closed vocabulary, not a catch-all —
/// presence-based, value ignored (a benign value like `BuildReference="true"`
/// is vanishingly rare and dropping it only under-resolves).
fn is_unmodelled_significant_reference_metadata(name: &str) -> bool {
    [
        "BuildReference",
        "Targets",
        "SetConfiguration",
        "SetPlatform",
        "SetTargetFramework",
        "AdditionalProperties",
        "UndefineProperties",
        "GlobalPropertiesToRemove",
        "SkipGetTargetFrameworkProperties",
    ]
    .iter()
    .any(|n| n.eq_ignore_ascii_case(name))
}

/// Whether a `<ProjectReference>` element carries any
/// [`is_unmodelled_significant_reference_metadata`] name that could apply in
/// a real build — as a metadata attribute, or as a child element whose gate
/// is not a trusted clean false.
fn project_reference_has_unmodelled_significant_metadata(
    node: Node<'_, '_>,
    state: &State<'_>,
) -> bool {
    node.attributes().any(|attr| {
        is_item_metadata_attribute(attr.name())
            && is_unmodelled_significant_reference_metadata(attr.name())
    }) || node.children().filter(Node::is_element).any(|child| {
        is_unmodelled_significant_reference_metadata(child.tag_name().name())
            && metadatum_gate_may_run(child, state)
    })
}

/// Whether a `<ProjectReference>` metadatum's own gate could let it run in a
/// real build: only a false the walk decides exactly proves it cannot
/// ([`State::condition_reads_untrusted_value`]). An unbound name whose
/// undefined read is not exact counts as unknown there, so a metadatum gated
/// on a toolset or environment name the walk holds no value of may run, and
/// the compile closure reads the metadatum as a contribution it cannot know.
fn metadatum_gate_may_run(node: Node<'_, '_>, state: &State<'_>) -> bool {
    match evaluate_item_condition_silent(node, state).0 {
        CondGate::Run | CondGate::Unsupported => true,
        CondGate::Skip => state.condition_reads_untrusted_value(node, &state.entry_project_dir),
    }
}

/// Capture static item declarations for item types this evaluator otherwise
/// ignores. The immediate consumer is package capture: SDKs and props files
/// sometimes materialise package ids as helper items, then write
/// `<PackageReference Include="@(ThatHelper)" />`. We only keep identities and
/// literal package metadata that can be evaluated without diagnostics.
/// Unsupported constructs that affect identities taint the source list.
/// Unsupported modelled package metadata is tracked separately, because the
/// consuming dependency item may override or ignore it.
fn walk_generic_item_child(node: Node<'_, '_>, state: &mut State<'_>) {
    let item_type = node.tag_name().name();
    let has_update = node.has_attribute("Update");
    let remove = attribute(node, "Remove");
    // The item's own condition gates the operation. A cleanly-false Remove or
    // Update is not an item-list uncertainty; MSBuild ignores it entirely.
    let (gate, condition_tainted) = evaluate_item_condition_silent_with_sdk_taint(node, state);
    if condition_tainted {
        if has_update || remove.is_some() {
            state.invalidate_item_list(item_type);
            return;
        }
        state.taint_item_list(item_type);
    }
    match gate {
        CondGate::Run => {}
        CondGate::Skip | CondGate::Unsupported => return,
    }
    if let Some(remove) = remove.as_deref() {
        if remove_stands_alone(node) {
            apply_generic_item_remove(item_type, remove, state);
        } else {
            state.invalidate_item_list(item_type);
        }
        return;
    }
    if has_update {
        state.invalidate_item_list(item_type);
        return;
    }
    let include = attribute(node, "Include");
    let Some(include) = include.as_deref() else {
        return;
    };
    let identity_uses_sdk_taint = state.raw_uses_sdk_package_taint(include);
    let expansion = expand_silent(include, state);
    if identity_uses_sdk_taint {
        state.taint_item_list(item_type);
    }
    if expansion.had_issue() {
        state.taint_item_list(item_type);
        return;
    }
    let Some(excluded) = resolve_generic_exclude_set(node, state) else {
        return;
    };
    let metadata = read_generic_item_metadata(node, state);
    let spelled = msbuild_spelling(include, expansion.value.ignoring_trust());
    let mut captured: Vec<EvaluatedItem> = Vec::new();
    let Ok(fragments) = spec_fragments(&spelled) else {
        state.taint_item_list(item_type);
        return;
    };
    for fragment in fragments {
        // `@(Type)` / `@(Type->Exists())` copies the referenced items, metadata
        // and all, with this element's own metadata applied on top.
        if let Some(expression) = parse_item_expression(fragment) {
            let Some(items) = evaluate_item_expression(expression, state) else {
                state.taint_item_list(item_type);
                continue;
            };
            for item in items {
                if captured.len() > MAX_HELPER_ITEMS {
                    break;
                }
                match excluded.excludes(&item.identity, &state.entry_project_dir) {
                    Some(true) => {}
                    Some(false) => {
                        #[allow(unused_mut)]
                        let mut copy = item.with_metadata_applied(&metadata);
                        // A copy takes this type's definitions beneath what it
                        // carries from its source (the source's own definitions
                        // among it): probed, `<K Include="@(H)"/>` holds K's
                        // default for a name H gives no value, and H's where both
                        // define one. A source whose definitions are not known
                        // (a `@(ProjectReference)` copy) leaves them uncertain.
                        #[cfg(any(test, feature = "test-support"))]
                        if copy.definitions_applied {
                            copy.exact_metadata =
                                with_definitions(state, item_type, &copy.exact_metadata);
                        }
                        captured.push(copy)
                    }
                    None => state.taint_item_list(item_type),
                }
            }
            continue;
        }
        // Transforms, other item functions, a reference spliced into a longer
        // spelling, and `%(…)` batching are not modelled.
        if contains_item_reference(fragment) || contains_metadata_reference(fragment) {
            state.taint_item_list(item_type);
            continue;
        }
        if contains_glob(fragment) {
            state.taint_item_list(item_type);
            continue;
        }
        // Classified on escaped text, recorded decoded — the identity is a point
        // of use, and the exclude set was decoded for the same reason.
        let identity = fragment_identity(fragment);
        match excluded.excludes(&identity, &state.entry_project_dir) {
            Some(true) => {}
            Some(false) => captured.push(EvaluatedItem {
                identity,
                #[cfg(any(test, feature = "test-support"))]
                escaped_identity: Some(fragment.to_owned()),
                metadata: metadata.values.clone(),
                #[cfg(any(test, feature = "test-support"))]
                exact_metadata: with_definitions(state, item_type, &metadata.exact),
                #[cfg(any(test, feature = "test-support"))]
                metadata_complete: true,
                #[cfg(any(test, feature = "test-support"))]
                definitions_applied: true,
                metadata_uncertainties: metadata.uncertainties.clone(),
            }),
            None => state.taint_item_list(item_type),
        }
    }
    let list = state
        .evaluated_items
        .entry(item_key(item_type))
        .or_default();
    let room = MAX_HELPER_ITEMS.saturating_sub(list.len());
    let overflowed = captured.len() > room;
    captured.truncate(room);
    list.extend(captured);
    if overflowed {
        state.taint_item_list(item_type);
    }
}

/// The most items one helper list holds. `@(H)` appends a copy of `H`, so a
/// line per doubling grows a list exponentially in the document's size; past
/// this the list stops growing and is tainted, which bounds both its memory and
/// every copy an item expression takes of it. Real helper lists are a handful
/// of package or project identities.
const MAX_HELPER_ITEMS: usize = 4096;

fn apply_generic_item_remove(item_type: &str, remove: &str, state: &mut State<'_>) {
    if remove_clears_its_own_list(item_type, remove, state) {
        state.evaluated_items.remove(&item_key(item_type));
        return;
    }
    let Some(spec) = resolve_item_spec(remove, state) else {
        state.invalidate_item_list(item_type);
        return;
    };
    if spec.sdk_tainted {
        state.taint_item_list(item_type);
    }
    let items = state
        .evaluated_items
        .get(&item_key(item_type))
        .map(Vec::as_slice)
        .unwrap_or_default();
    let identities: Vec<&str> = items.iter().map(|item| item.identity.as_str()).collect();
    let Some(removed) = spec.matches(&identities, &state.entry_project_dir) else {
        state.invalidate_item_list(item_type);
        return;
    };
    if let Some(items) = state.evaluated_items.get_mut(&item_key(item_type)) {
        let mut removed = removed.into_iter();
        items.retain(|_| !removed.next().expect("one verdict per item"));
    }
}

/// An `Exclude` resolved to the comparison keys of the identities it names.
/// Empty when the element has none, or when it names nothing — in which case no
/// identity needs a key, so none is held to [`item_spec::comparison_key`]'s
/// domain.
struct ExcludeSet(HashSet<String>);

impl ExcludeSet {
    /// Whether `identity` is excluded; `None` when that cannot be decided.
    fn excludes(&self, identity: &str, project_dir: &Path) -> Option<bool> {
        if self.0.is_empty() {
            return Some(false);
        }
        item_spec::comparison_key(identity, project_dir).map(|key| self.0.contains(&key))
    }
}

fn resolve_generic_exclude_set(node: Node<'_, '_>, state: &mut State<'_>) -> Option<ExcludeSet> {
    let exclude = attribute(node, "Exclude");
    let Some(exclude) = exclude.as_deref() else {
        return Some(ExcludeSet(HashSet::new()));
    };
    let item_type = node.tag_name().name();
    let keys = resolve_item_spec(exclude, state).and_then(|spec| {
        if spec.sdk_tainted {
            state.taint_item_list(item_type);
        }
        spec.comparison_keys(&state.entry_project_dir)
    });
    let Some(keys) = keys else {
        state.taint_item_list(item_type);
        return None;
    };
    Some(ExcludeSet(keys))
}

/// The identities an item spec (`Remove` / `Exclude`) names, when we know them
/// exactly: literal fragments, and the items of each `@(Type)` /
/// `@(Type->Exists())` expression in it.
struct ItemSpec {
    identities: Vec<String>,
    /// The spec read an SDK-tainted property. The expansion is clean, so the
    /// identities are what *this* evaluation names; whether the real build's
    /// SDK sets the same value is a separate question each caller answers.
    sdk_tainted: bool,
}

impl ItemSpec {
    /// The comparison key of every identity the spec names, or `None` if one
    /// is outside the domain we reproduce.
    fn comparison_keys(&self, project_dir: &Path) -> Option<HashSet<String>> {
        self.identities
            .iter()
            .map(|identity| item_spec::comparison_key(identity, project_dir))
            .collect()
    }

    /// For each item identity in `items`, whether the spec names it — MSBuild's
    /// `ItemSpec.MatchesItem` for a spec of values. `None` if any identity
    /// involved cannot be compared exactly.
    fn matches(&self, items: &[&str], project_dir: &Path) -> Option<Vec<bool>> {
        if self.identities.is_empty() || items.is_empty() {
            return Some(vec![false; items.len()]);
        }
        let keys = self.comparison_keys(project_dir)?;
        items
            .iter()
            .map(|identity| {
                item_spec::comparison_key(identity, project_dir).map(|k| keys.contains(&k))
            })
            .collect()
    }
}

/// Resolve a `Remove`/`Exclude` value. `None` when its expansion leaned on a
/// value we could not pin, or when it holds a fragment we do not evaluate — a
/// wildcard (which glob-matches, not path-matches), a transform, an item
/// function other than `Exists`, or an item list we do not know exactly.
fn resolve_item_spec(raw: &str, state: &State<'_>) -> Option<ItemSpec> {
    let sdk_tainted = state.raw_uses_sdk_package_taint(raw);
    let expansion = expand_silent(raw, state);
    if expansion.had_issue() {
        return None;
    }
    let mut identities = Vec::new();
    for fragment in spec_fragments(expansion.value.ignoring_trust()).ok()? {
        if let Some(expression) = parse_item_expression(fragment) {
            let items = evaluate_item_expression(expression, state)?;
            identities.extend(items.into_iter().map(|item| item.identity));
            continue;
        }
        if contains_item_reference(fragment)
            || contains_metadata_reference(fragment)
            || contains_glob(fragment)
        {
            return None;
        }
        // Decoded, because the identities these are compared against were
        // decoded when their `Include` captured them: `Remove="Foo%2eBar"` must
        // match the item `Foo.Bar`.
        identities.push(fragment_identity(fragment));
    }
    Some(ItemSpec {
        identities,
        sdk_tainted,
    })
}

/// Whether `remove` is exactly `@(item_type)`: MSBuild's
/// `ItemspecContainsASingleBareItemReference`, which empties the list without
/// matching anything — so it is exact whatever the list holds.
fn remove_clears_its_own_list(item_type: &str, remove: &str, state: &State<'_>) -> bool {
    let expansion = expand_silent(remove, state);
    if expansion.had_issue() {
        return false;
    }
    let Ok(mut fragments) = spec_fragments(expansion.value.ignoring_trust()) else {
        return false;
    };
    match (fragments.next(), fragments.next()) {
        (Some(only), None) => exact_item_list_reference(only)
            .is_some_and(|referenced| referenced.eq_ignore_ascii_case(item_type)),
        _ => false,
    }
}

/// An item expression we evaluate: `@(Type)`, or `@(Type->Exists())`.
#[derive(Clone, Copy)]
struct ItemExpression<'a> {
    item_type: &'a str,
    /// `->Exists()`: keep the items whose path exists on disk.
    exists: bool,
}

fn parse_item_expression(fragment: &str) -> Option<ItemExpression<'_>> {
    let inner = fragment.strip_prefix("@(")?.strip_suffix(')')?.trim();
    let (item_type, exists) = match inner.split_once("->") {
        Some((item_type, "Exists()")) => (item_type, true),
        Some(_) => return None,
        None => (inner, false),
    };
    is_item_type_name(item_type).then_some(ItemExpression { item_type, exists })
}

/// The items an item expression yields, in order, when we know them exactly.
fn evaluate_item_expression(
    expression: ItemExpression<'_>,
    state: &State<'_>,
) -> Option<Vec<EvaluatedItem>> {
    let items = item_list_view(expression.item_type, state)?;
    if !expression.exists {
        return Some(items);
    }
    // The pure surface documents "no filesystem access".
    if !state.follow_imports {
        return None;
    }
    let mut kept = Vec::with_capacity(items.len());
    for item in items {
        let probe = item_spec::exists_probe(&item.identity, &state.entry_project_dir)?;
        if item_spec::probe_exists(state.observer, &probe)? {
            kept.push(item);
        }
    }
    Some(kept)
}

/// The items of `item_type` as MSBuild holds them at this point of the item
/// pass, when we know them exactly — every item, each under MSBuild's
/// identity. `None` otherwise.
///
/// Nothing is exact once the walk is opaque: a file we never entered could
/// hold items of any type. Beyond that, a helper list is exact unless
/// something tainted it (a `<Choose>` branch we could not decide, say) or left
/// it untracked, and `<ProjectReference>` is exact when its list is trusted, no
/// `Include` went uncaptured, and every item carries an identity MSBuild spells
/// the same way. The other modelled types are not offered.
pub(super) fn item_list_view(item_type: &str, state: &State<'_>) -> Option<Vec<EvaluatedItem>> {
    if state.walk_opaque.is_some() {
        return None;
    }
    if modelled_item_kind_for_name(item_type) == Some(ItemKind::ProjectReference) {
        return project_reference_view(state);
    }
    if modelled_item_kind_for_name(item_type).is_some()
        || package_item_kind_for_name(item_type).is_some()
    {
        return None;
    }
    let key = item_key(item_type);
    if state.tainted_item_lists.contains(&key) || state.untracked_item_lists.contains(&key) {
        return None;
    }
    let items = state
        .evaluated_items
        .get(&key)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Some(
        items
            .iter()
            .map(|item| {
                // The source type's item-definition defaults are metadata the
                // copied item carries.
                let mut item = item.clone();
                let defaults = helper_item_definition_default_uncertainties(&key, &item, state);
                item.metadata_uncertainties.extend(defaults);
                item
            })
            .collect(),
    )
}

fn project_reference_view(state: &State<'_>) -> Option<Vec<EvaluatedItem>> {
    if state.project_references_uncertain || state.project_reference_includes_hidden {
        return None;
    }
    state
        .project_references
        .iter()
        .map(|ordered| {
            // A backslash left in an identity is one whose spelling turns on
            // MSBuild's working directory (`msbuild_spelling`), or an escaped
            // one; neither is handed on.
            let identity = ordered.identity.as_ref().filter(|id| !id.contains('\\'))?;
            Some(EvaluatedItem {
                identity: identity.clone(),
                // The reference capture keeps its spelling in the row it reads
                // as an item table, where it has one.
                #[cfg(any(test, feature = "test-support"))]
                escaped_identity: ordered
                    .row
                    .as_ref()
                    .and_then(|row| row.escaped_identity.clone()),
                // We capture a reference's metadata in its own model, not as
                // the package metadata a helper item records: a consumer
                // reading one through the copy must treat it as unknown.
                metadata: HashMap::new(),
                #[cfg(any(test, feature = "test-support"))]
                exact_metadata: HashMap::new(),
                #[cfg(any(test, feature = "test-support"))]
                metadata_complete: false,
                #[cfg(any(test, feature = "test-support"))]
                definitions_applied: false,
                metadata_uncertainties: PACKAGE_METADATA_NAMES
                    .iter()
                    .map(|name| HelperMetadataUncertainty::new(name, "@(ProjectReference)"))
                    .collect(),
            })
        })
        .collect()
}

/// Whether a `Remove` element is one we can apply by path: nothing beside it but
/// its `Condition`. An `Include`/`Update`/`Exclude` or a metadata child is a
/// project error, and `MatchOnMetadata` matches by metadata value instead.
fn remove_stands_alone(node: Node<'_, '_>) -> bool {
    node.attributes()
        .all(|attr| matches!(attr.name(), "Remove" | "Condition"))
        && !node.children().any(|child| child.is_element())
}

/// Apply a `<ProjectReference Remove="…">` exactly, if it is one we model:
/// `true` when the list now holds what MSBuild's does, `false` (with nothing
/// changed) when the caller must treat the mutation as unmodelled.
///
/// The `Remove` must [stand alone](remove_stands_alone), and its spec must
/// resolve exactly
/// ([`resolve_item_spec`]) and every identity it is compared with must lie in
/// the domain [`item_spec::comparison_key`] reproduces.
fn apply_project_reference_remove(node: Node<'_, '_>, state: &mut State<'_>) -> bool {
    let remove = attribute(node, "Remove");
    let Some(remove) = remove.as_deref() else {
        return false;
    };
    if !remove_stands_alone(node) {
        return false;
    }
    if remove_clears_its_own_list(
        modelled_item_type(ItemKind::ProjectReference),
        remove,
        state,
    ) {
        // The doubt of an `Include` hidden before it stays: the undecided
        // `<Choose>` branches mark theirs in the property pass, ahead of this
        // replay, so the mark carries no position to clear it by (#1184).
        state.project_references.clear();
        return true;
    }
    let Some(spec) = resolve_item_spec(remove, state) else {
        return false;
    };
    // An SDK-tainted value may name other references in the real build.
    if spec.sdk_tainted {
        return false;
    }
    let mut identities = Vec::with_capacity(state.project_references.len());
    for ordered in &state.project_references {
        let Some(identity) = ordered.identity.as_deref() else {
            return false;
        };
        identities.push(identity);
    }
    let Some(removed) = spec.matches(&identities, &state.entry_project_dir) else {
        return false;
    };
    let mut removed = removed.into_iter();
    state
        .project_references
        .retain(|_| !removed.next().expect("one verdict per item"));
    true
}

fn compile_order_effect(
    node: Node<'_, '_>,
    kind: ItemKind,
    state: &mut State<'_>,
) -> Option<CompileOrderEffect> {
    match kind {
        ItemKind::CompileBefore => Some(CompileOrderEffect::Slot(
            CompileOrderSlot::ExplicitCompileBefore,
        )),
        ItemKind::CompileAfter => Some(CompileOrderEffect::Slot(
            CompileOrderSlot::ExplicitCompileAfter,
        )),
        ItemKind::ProjectReference => None,
        ItemKind::Compile => {
            let order = read_compile_order_metadata_write(node, state)?.unwrap_or_default();
            Some(compile_order_effect_from_value(&order))
        }
    }
}

fn compile_order_effect_from_value(order: &str) -> CompileOrderEffect {
    if order.eq_ignore_ascii_case("CompileFirst") {
        CompileOrderEffect::Slot(CompileOrderSlot::CompileFirst)
    } else if order.eq_ignore_ascii_case("CompileBefore") {
        CompileOrderEffect::Slot(CompileOrderSlot::CompileBefore)
    } else if order.is_empty() {
        CompileOrderEffect::Slot(CompileOrderSlot::Compile)
    } else if order.eq_ignore_ascii_case("CompileAfter") {
        CompileOrderEffect::Slot(CompileOrderSlot::CompileAfter)
    } else if order.eq_ignore_ascii_case("CompileLast") {
        CompileOrderEffect::Slot(CompileOrderSlot::CompileLast)
    } else {
        CompileOrderEffect::Excluded
    }
}

/// Read F#'s `CompileOrder` item metadata from a `<Compile>` element.
///
/// The F# SDK target `FSharpSourceCodeCompileOrder` does not use document-order
/// `@(Compile)` directly. It re-sorts items by their `CompileOrder` metadata
/// into `CompileFirst`, `CompileBefore`, empty, `CompileAfter`, and
/// `CompileLast` buckets, interleaved with the explicit `CompileBefore` /
/// `CompileAfter` item lists. Attribute metadata is the first write and child
/// metadata elements are later writes, so the last condition-true child wins.
///
/// The outer `Option` is the unsupported/unresolved case. The inner `Option`
/// distinguishes no effective metadata write from a write of the empty string,
/// which is significant for `<Compile Update=...>`: no write leaves the item
/// alone, while an empty write moves it to the ordinary `Compile` bucket.
fn read_compile_order_metadata_write(
    node: Node<'_, '_>,
    state: &mut State<'_>,
) -> Option<Option<String>> {
    fn expand_compile_order_value(
        raw: &str,
        span: Range<usize>,
        state: &mut State<'_>,
    ) -> Option<String> {
        let expansion = expand_metadata(state, raw, span.clone());
        if expansion.had_issue() {
            return None;
        }
        let (escaped, value) = scalar_use(expansion.value.ignoring_trust());
        if contains_item_reference(escaped) {
            state.push(
                DiagnosticKind::UnresolvedItemReference {
                    reference: escaped.to_string(),
                },
                span,
            );
            return None;
        }
        if contains_metadata_reference(escaped) {
            state.push(
                DiagnosticKind::UnresolvedMetadataReference {
                    reference: escaped.to_string(),
                },
                span,
            );
            return None;
        }
        // As the scans above: the text alone decides, and only to decline.
        if path_fixup::worlds(expansion.value.ignoring_trust().as_escaped()).is_some() {
            state.push(
                DiagnosticKind::UnsupportedItemOperation {
                    operation: format!("CompileOrder {escaped}, which MSBuild may respell"),
                },
                span,
            );
            return None;
        }
        // The SDK's order target buckets items by the escaped value as
        // written (`WithMetadataValue`), neither trimmed nor unescaped, so
        // ` CompileFirst ` and `Compile%46irst` are in no bucket. The walk
        // reads only a value both spellings agree on.
        if expansion.value.ignoring_trust().as_escaped() != value {
            state.push(
                DiagnosticKind::UnsupportedItemOperation {
                    operation: format!(
                        "CompileOrder {:?}, padded or escaped",
                        diagnostic_preview(expansion.value.ignoring_trust().as_escaped())
                    ),
                },
                span,
            );
            return None;
        }
        Some(value)
    }

    let mut chosen = match node
        .attributes()
        .rfind(|attr| attr.name().eq_ignore_ascii_case("CompileOrder"))
    {
        Some(attr) => {
            let Some(reading) = metadata_attribute(node, &attr) else {
                state.push(
                    DiagnosticKind::UnsupportedItemOperation {
                        operation: "CompileOrder with an attribute MSBuild reads as XML"
                            .to_string(),
                    },
                    node.range(),
                );
                return None;
            };
            Some(expand_compile_order_value(&reading, node.range(), state)?)
        }
        None => None,
    };
    for child in node
        .children()
        .filter(Node::is_element)
        .filter(|n| n.tag_name().name().eq_ignore_ascii_case("CompileOrder"))
    {
        match evaluate_item_condition(child, state) {
            CondGate::Run => {
                // A body we cannot model (an element or processing instruction
                // — see `collect_element_text`) degrades the whole order update,
                // exactly like an unsupported condition below.
                let Some(raw) = collect_element_text(child) else {
                    state.push(
                        DiagnosticKind::UnsupportedItemOperation {
                            operation: "CompileOrder with an unmodellable element body".to_string(),
                        },
                        child.range(),
                    );
                    return None;
                };
                chosen = Some(expand_compile_order_value(&raw, child.range(), state)?);
            }
            CondGate::Skip => {}
            CondGate::Unsupported => {
                emit_unsupported_condition(child, state);
                return None;
            }
        }
    }
    Some(chosen)
}

fn apply_compile_order_update(node: Node<'_, '_>, state: &mut State<'_>) {
    let Some(order) = read_compile_order_metadata_write(node, state) else {
        return;
    };
    let Some(order) = order else {
        return;
    };
    let Some(targets) = resolve_compile_update_targets(node, state) else {
        return;
    };
    if targets.is_empty() {
        return;
    }
    let effect = compile_order_effect_from_value(&order);
    let Some(mut moved) = take_matching_compile_items(state, &targets, node.range()) else {
        return;
    };
    moved.sort_by_key(|item| item.order);
    for item in moved {
        insert_ordered_compile_item(state, effect, item);
    }
}

/// One fragment of a compile-order `Update` spec: the file it names (decoded,
/// joined onto the project directory), and whether MSBuild compares its
/// spelling as written rather than as a full path
/// ([`crate::glob::compares_unnormalised`]).
struct UpdateTarget {
    path: PathBuf,
    unnormalised: bool,
}

fn resolve_compile_update_targets(
    node: Node<'_, '_>,
    state: &mut State<'_>,
) -> Option<Vec<UpdateTarget>> {
    if diagnose_item_op(node, "Exclude", state) {
        return None;
    }
    let raw = attribute(node, "Update")?;
    let raw: &str = &raw;
    let expansion = state.expand(raw, node.range());
    if expansion.had_issue() {
        return None;
    }
    // A match MSBuild's versions make differently declines: an item included
    // before this `Update` whose identity they key differently, or a fragment
    // of its own below (`item_spec::key_is_version_dependent`).
    if state.version_dependent_compile_included {
        note_version_dependent_update(node, raw, state);
        return None;
    }
    let mut targets = Vec::new();
    let mut batch = UpdateBatch::default();
    let Ok(fragments) = spec_fragments(expansion.value.ignoring_trust()) else {
        decline_spanning_spec(node, expansion.value.ignoring_trust().as_escaped(), state);
        return None;
    };
    for entry in fragments {
        if contains_glob(entry) {
            state.push(
                DiagnosticKind::UnsupportedGlob {
                    pattern: entry.to_string(),
                },
                node.range(),
            );
            return None;
        }
        if contains_item_reference(entry) {
            state.push(
                DiagnosticKind::UnresolvedItemReference {
                    reference: entry.to_string(),
                },
                node.range(),
            );
            return None;
        }
        if contains_metadata_reference(entry) {
            state.push(
                DiagnosticKind::UnresolvedMetadataReference {
                    reference: entry.to_string(),
                },
                node.range(),
            );
            return None;
        }
        // The identity this must match was decoded when the `Include` captured
        // it, so the target decodes too — an `Update="a%20b.fs"` names the same
        // file as `Include="a%20b.fs"`, and comparing escaped against decoded
        // would silently match nothing.
        let decoded = fragment_identity(entry);
        if item_spec::key_is_version_dependent(&decoded) {
            note_version_dependent_update(node, raw, state);
            return None;
        }
        let unnormalised = crate::glob::compares_unnormalised(&decoded);
        let normalised = decoded.replace('\\', "/");
        let target = UpdateTarget {
            path: if separator_only(&normalised) {
                state.entry_project_dir.clone()
            } else {
                state.entry_project_dir.join(normalised)
            },
            unnormalised,
        };
        if batch.strands_at(entry, &target) {
            state.push(
                DiagnosticKind::StrandedUpdatePrefix {
                    update: raw.to_string(),
                    fragment: diagnostic_preview(entry),
                },
                node.range(),
            );
            return None;
        }
        targets.push(target);
    }
    Some(targets)
}

/// Decline the Compile `Update` at `node`, spelt `raw`, whose match rests on
/// a spelling MSBuild's versions key differently
/// (`item_spec::key_is_version_dependent`).
fn note_version_dependent_update(node: Node<'_, '_>, raw: &str, state: &mut State<'_>) {
    state.push(
        DiagnosticKind::UnsupportedItemOperation {
            operation: format!(
                "Compile Update=\"{raw}\" whose match rests on a spelling with a trailing separator, which MSBuild's versions key differently"
            ),
        },
        node.range(),
    );
}

/// MSBuild's lazy evaluator batching one `Update` spec's fragments, as far as
/// it matters to which items the `Update` reaches
/// (`LazyItemEvaluator.ComputeItems`).
///
/// It adds fragment after fragment to a dictionary keyed by full path
/// (`NormalizePathForComparisonNoThrow`, compared `OrdinalIgnoreCase`), and
/// abandons the spec at the first fragment that holds an expansion character
/// (`*`, `?`, `$(`, `@(`, `%` — in the escaped text, so an escape counts) or
/// whose key is already in the dictionary. Abandoning removes the fragments
/// before it under their *written* text, not their key, so a fragment whose
/// written text is not its own key stays behind — *stranded* — and applies
/// again at the next flush, reaching items `Include`d after the `Update`. An
/// abandoned spec with nothing stranded is applied unbatched, to the same
/// items, so only stranding changes the answer.
///
/// Wildcards and item references never get here (they decline earlier), and
/// a `$(` cannot survive expansion unescaped. This model sees one spec alone;
/// keys from *earlier* `Update`s, which a strand needs no pending batch to
/// survive, are [`update_may_strand`]'s, which declines every `Update` that
/// could leave the batch past its first fragment. A strand within the spec
/// is harmless when the operation before it
/// was a batched `Update` (the flush applies it at once); this declines all
/// the same, which is only conservative.
#[derive(Default)]
struct UpdateBatch {
    /// The keys batched so far, by [`match_shape`]: a key can collide only
    /// with keys of its own shape, so each fragment costs a lookup.
    keys: HashMap<Vec<u16>, Vec<MatchKey>>,
    /// Whether a batched fragment's written text differs from its key, so
    /// that abandoning the spec would strand it.
    any_strandable: bool,
    abandoned: bool,
}

impl UpdateBatch {
    /// Feed the next fragment (`entry`, escaped as written after expansion,
    /// naming `target`). True when MSBuild abandons batching here with a
    /// fragment stranded. A pair whose collision rests on folding the
    /// evaluator does not model counts as a collision: it is only ever the
    /// conservative reading.
    fn strands_at(&mut self, entry: &str, target: &UpdateTarget) -> bool {
        if self.abandoned {
            return false;
        }
        let key = MatchKey::of_target(target);
        let shape = match_shape(&key.key);
        let collides = entry.contains('%')
            || self
                .keys
                .get(&shape)
                .into_iter()
                .flatten()
                .any(|earlier| earlier.matches(&key) != UpdateMatch::NoMatch);
        if collides {
            self.abandoned = true;
            return self.any_strandable;
        }
        // A spelling MSBuild does not normalise is its own key, and is
        // removed by it.
        self.any_strandable |= !target.unnormalised && entry != key.key;
        self.keys.entry(shape).or_default().push(key);
        false
    }
}

/// Whether an `Update` fragment names a Compile item, as MSBuild decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateMatch {
    Match,
    NoMatch,
    /// MSBuild's verdict rests on something not modelled here (see
    /// [`MatchKey::matches`]).
    Undecided(&'static str),
}

/// One side of an `Update` comparison, computed once: the path as
/// `Path.GetFullPath` writes it ([`comparison_key`]), and whether MSBuild
/// compares the spelling as written instead
/// ([`crate::glob::compares_unnormalised`]).
struct MatchKey {
    key: String,
    unnormalised: bool,
}

impl MatchKey {
    /// The key of a captured item. An absolute spelling is captured verbatim
    /// (joining it onto the project directory replaces the directory), so a
    /// separator-only capture is a separator-only spelling: see
    /// [`separator_only`].
    fn of_item(include: &Path, project_dir: &Path) -> MatchKey {
        let text = include.to_string_lossy();
        let key = if separator_only(&text) {
            comparison_key(&project_dir.to_string_lossy())
        } else {
            comparison_key(&text)
        };
        MatchKey {
            key,
            unnormalised: crate::glob::compares_unnormalised(&text),
        }
    }

    fn of_target(target: &UpdateTarget) -> MatchKey {
        MatchKey {
            key: comparison_key(&target.path.to_string_lossy()),
            unnormalised: target.unnormalised,
        }
    }

    /// Whether an `Update` fragment keyed `target` names the Compile item
    /// keyed `self`, as MSBuild's lazy evaluator decides it: both sides go
    /// through `NormalizePathForComparisonNoThrow` (the full path, so `./a.fs`,
    /// `sub/../a.fs`, `.\a.fs` and the rooted spelling all name `a.fs`), and
    /// the two are compared `OrdinalIgnoreCase` — on every host, unlike file
    /// existence, since the batched path keys an `OrdinalIgnoreCase`
    /// dictionary and the unbatched one compares the same way (both
    /// oracle-pinned on Linux, `docs/completed/compile-item-fidelity-plan.md`).
    ///
    /// ASCII case folding is mirrored exactly, and a non-ASCII character never
    /// matches an ASCII one (`ı`, `ſ`, `İ` and the Kelvin sign match no ASCII
    /// letter: oracle, Linux). Two things are not mirrored, and decline:
    ///
    /// - a pair differing where both sides have a non-ASCII character, since
    ///   .NET folds those by tables not reproduced here (`é` matches `É`; the
    ///   Angstrom sign does not match `å`);
    /// - a pair that would match where either spelling is one MSBuild
    ///   compares as written, not normalised: the item is captured joined
    ///   onto the project directory, so its spelling as written is gone.
    fn matches(&self, target: &MatchKey) -> UpdateMatch {
        // `OrdinalIgnoreCase` maps one UTF-16 unit to one, so differing
        // lengths never match.
        if self.key.encode_utf16().count() != target.key.encode_utf16().count() {
            return UpdateMatch::NoMatch;
        }
        let mut needs_unicode_folding = false;
        for (x, y) in self.key.encode_utf16().zip(target.key.encode_utf16()) {
            if x == y {
                continue;
            }
            match (ascii_unit(x), ascii_unit(y)) {
                (Some(x), Some(y)) => {
                    if !x.eq_ignore_ascii_case(&y) {
                        return UpdateMatch::NoMatch;
                    }
                }
                (None, None) => needs_unicode_folding = true,
                _ => return UpdateMatch::NoMatch,
            }
        }
        if needs_unicode_folding {
            return UpdateMatch::Undecided("non-ASCII case folding");
        }
        if self.unnormalised || target.unnormalised {
            return UpdateMatch::Undecided("a spelling MSBuild compares as written");
        }
        UpdateMatch::Match
    }
}

/// The UTF-16 unit as an ASCII byte, if it is one.
fn ascii_unit(unit: u16) -> Option<u8> {
    u8::try_from(unit).ok().filter(u8::is_ascii)
}

/// What every key a [`MatchKey`] could match (or be undecided against)
/// shares: its UTF-16 units, ASCII folded to lower case and every non-ASCII
/// unit replaced by one placeholder. Two keys of different shapes differ at
/// some position by an ASCII letter (folding agrees there) or by an ASCII
/// unit against a non-ASCII one (which never match), so they cannot match.
fn match_shape(key: &str) -> Vec<u16> {
    key.encode_utf16()
        .map(|unit| match ascii_unit(unit) {
            Some(byte) => u16::from(byte.to_ascii_lowercase()),
            None => u16::MAX,
        })
        .collect()
}

/// An `Update` spec's targets, keyed for matching many items: each item is
/// compared only with the targets of its [`match_shape`], so an `Update`
/// against a large Compile list costs a lookup per item, whatever the
/// characters in the project's path.
struct UpdateTargets {
    by_shape: HashMap<Vec<u16>, Vec<MatchKey>>,
}

impl UpdateTargets {
    fn new(targets: &[UpdateTarget]) -> UpdateTargets {
        let mut by_shape: HashMap<Vec<u16>, Vec<MatchKey>> = HashMap::new();
        for target in targets {
            let key = MatchKey::of_target(target);
            by_shape.entry(match_shape(&key.key)).or_default().push(key);
        }
        UpdateTargets { by_shape }
    }

    /// Whether any target names the item keyed `item`. An undecided pair
    /// outranks a match: the verdict as a whole rests on it.
    fn verdict(&self, item: &MatchKey) -> UpdateMatch {
        let mut verdict = UpdateMatch::NoMatch;
        for target in self
            .by_shape
            .get(&match_shape(&item.key))
            .into_iter()
            .flatten()
        {
            match item.matches(target) {
                UpdateMatch::Undecided(reason) => return UpdateMatch::Undecided(reason),
                UpdateMatch::Match => verdict = UpdateMatch::Match,
                UpdateMatch::NoMatch => {}
            }
        }
        verdict
    }
}

/// Whether a spelling is separators alone (`/`, `//`). MSBuild trims a
/// spelling's trailing separators before combining it with the project
/// directory (`NormalizeForPathComparison`), so such a spelling names the
/// project directory, not the root (`/..` names the root). Every other
/// trailing separator lands where [`comparison_key`] already puts it.
fn separator_only(spelling: &str) -> bool {
    !spelling.is_empty() && spelling.bytes().all(|b| b == b'/')
}

/// A path as `Path.GetFullPath` writes it, for comparison: `.` and empty
/// segments dropped, `..` resolved lexically (at the root, a `..` stays at the
/// root, as `GetFullPath` keeps it). No filesystem access: a symlinked
/// directory is not resolved, and neither side resolves one in MSBuild.
fn comparison_key(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut segs: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if segs.last().is_some_and(|last| *last != "..") {
                    segs.pop();
                } else if !absolute {
                    segs.push("..");
                }
            }
            seg => segs.push(seg),
        }
    }
    let joined = segs.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// Take every Compile item the `Update` targets name out of its bucket, in
/// bucket order. `None`, with a diagnostic, when a match is
/// [`UpdateMatch::Undecided`]: the move would rest on a comparison not
/// modelled, so the order is not claimed. Each item is keyed and judged once.
fn take_matching_compile_items(
    state: &mut State<'_>,
    targets: &[UpdateTarget],
    span: Range<usize>,
) -> Option<Vec<OrderedResolvedItem>> {
    let targets = UpdateTargets::new(targets);
    let project_dir = state.entry_project_dir.clone();
    let verdicts = compile_buckets(state)
        .map(|bucket| {
            bucket
                .iter()
                .map(|ordered| {
                    if ordered.item.kind != ItemKind::Compile {
                        return Ok(false);
                    }
                    match targets.verdict(&MatchKey::of_item(&ordered.item.include, &project_dir)) {
                        UpdateMatch::Match => Ok(true),
                        UpdateMatch::NoMatch => Ok(false),
                        UpdateMatch::Undecided(reason) => Err(format!(
                            "CompileOrder Update whose match against {} rests on {reason}",
                            ordered.item.include.display()
                        )),
                    }
                })
                .collect::<Result<Vec<bool>, String>>()
        })
        .collect::<Result<Vec<_>, String>>();
    let verdicts = match verdicts {
        Ok(verdicts) => verdicts,
        Err(operation) => {
            state.push(DiagnosticKind::UnsupportedItemOperation { operation }, span);
            return None;
        }
    };
    let mut moved = Vec::new();
    for (bucket, verdicts) in compile_buckets_mut(state).zip(verdicts) {
        let mut verdicts = verdicts.into_iter();
        let mut kept = Vec::with_capacity(bucket.len());
        for item in bucket.drain(..) {
            if verdicts.next().expect("one verdict per item") {
                moved.push(item);
            } else {
                kept.push(item);
            }
        }
        *bucket = kept;
    }
    Some(moved)
}

/// Every Compile-order bucket, in the order [`take_matching_compile_items`]
/// takes from them.
fn compile_buckets<'s>(state: &'s State<'_>) -> impl Iterator<Item = &'s Vec<OrderedResolvedItem>> {
    [
        &state.compile_first,
        &state.explicit_compile_before,
        &state.compile_before,
        &state.compile_main,
        &state.compile_after,
        &state.explicit_compile_after,
        &state.compile_last,
        &state.compile_excluded,
    ]
    .into_iter()
}

/// [`compile_buckets`], mutably and in the same order.
fn compile_buckets_mut<'s>(
    state: &'s mut State<'_>,
) -> impl Iterator<Item = &'s mut Vec<OrderedResolvedItem>> {
    [
        &mut state.compile_first,
        &mut state.explicit_compile_before,
        &mut state.compile_before,
        &mut state.compile_main,
        &mut state.compile_after,
        &mut state.explicit_compile_after,
        &mut state.compile_last,
        &mut state.compile_excluded,
    ]
    .into_iter()
}

fn insert_ordered_compile_item(
    state: &mut State<'_>,
    effect: CompileOrderEffect,
    item: OrderedResolvedItem,
) {
    let bucket = bucket_for_compile_effect(state, effect);
    let index = bucket.partition_point(|existing| existing.order <= item.order);
    bucket.insert(index, item);
}

/// Capture a `<PackageReference>` (Include or Update form). Version and
/// asset metadata are read (attribute or child element) and `$(…)`-expanded
/// but not interpreted — that's the NuGet resolver's job. An unsupported /
/// undefined-property condition, an ignored `Remove`, or an Include that
/// expands to a corrupt/item-referencing value flips
/// [`State::package_references_uncertain`].
fn walk_package_reference(node: Node<'_, '_>, state: &mut State<'_>) {
    state.note_package_uncertain_if_condition_uses_sdk_taint(node);
    match evaluate_item_condition(node, state) {
        CondGate::Run => {}
        CondGate::Skip => return,
        CondGate::Unsupported => {
            emit_unsupported_condition(node, state);
            return;
        }
    }
    let (include, update) = (attribute(node, "Include"), attribute(node, "Update"));
    let (op, target) = if let Some(inc) = include.as_deref() {
        (PackageRefOp::Include, inc)
    } else if let Some(upd) = update.as_deref() {
        (PackageRefOp::Update, upd)
    } else {
        // Remove (or a malformed reference with no target): we don't model
        // item removal, so a Remove may make the captured set wrong.
        if node.has_attribute("Remove") {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnsupportedItemOperation {
                    item: "PackageReference".to_string(),
                    operation: "Remove".to_string(),
                },
                node.range(),
            );
        }
        return;
    };
    // An `Update` that writes no metadatum we capture cannot perturb the
    // captured set whatever it matches — an `Update` never changes identity —
    // so it is inert. Screen this *before* any target-derived side effect
    // (taint / identity resolution), since a self-referential
    // `Update="@(PackageReference)"` would otherwise be flagged unevaluable
    // even though it only stamps an uncaptured `AllowExplicitVersion`.
    if op == PackageRefOp::Update && !update_writes_captured_metadata(node, state) {
        // Inert for the dependency set, but not for an item table: whichever
        // references it matches carry what it writes. Without resolving the
        // match, every name it may write is unknown on every reference.
        #[cfg(any(test, feature = "test-support"))]
        {
            let written = node
                .attributes()
                .map(|attr| attr.name())
                .filter(|name| is_item_metadata_attribute(name))
                .chain(
                    node.children()
                        .filter(Node::is_element)
                        .map(|child| child.tag_name().name()),
                )
                .map(item_key);
            state.package_reference_unknown_names.extend(written);
        }
        return;
    }
    state.note_package_uncertain_from_sdk_property_taint(target);
    let sources = resolve_dependency_identity_sources(target, node, state);
    if op == PackageRefOp::Update {
        // Our `Update`→`Include` matching — the inert shortcut below and the
        // merge in `finalize_package_references` — compares raw identities with
        // `eq_ignore_ascii_case`. MSBuild instead matches item identities as
        // *normalized paths* under full Unicode `OrdinalIgnoreCase`, via
        // `Path.GetFullPath` (probed dotnet 10.0.301: `Update="ångström"`
        // matches `Include="Ångström"`; `"./A"` / `".\A"` / `"Sub/../A"` /
        // `"A%20"` — a decoded trailing space Windows trims — all match `"A"`).
        // Reproducing that per-platform normalizer is a rabbit hole, so instead
        // of a deny-list of known-bad spellings we take the inert shortcut only
        // for identities in a positive allow-list where the raw compare is
        // *provably* faithful on every platform: the NuGet package-id shape —
        // ASCII `[A-Za-z0-9._-]`, non-empty, no leading/trailing `.`. Such a
        // token contains no separator, whitespace, or trimmable boundary, so
        // `GetFullPath(dir/id)` leaves it verbatim and the shared `dir/` prefix
        // cancels; and for two ASCII strings `eq_ignore_ascii_case` *is*
        // `OrdinalIgnoreCase`. Every real package id (`Newtonsoft.Json`,
        // `Microsoft.AspNetCore.App`) qualifies; anything else — on the
        // `Update` side *or* a captured `Include` it might match — declines,
        // since a false-inert proof or a mis-dropped merge are both
        // certain-but-wrong.
        let match_is_faithful = is_package_id_shape;
        let has_hazard = sources
            .iter()
            .any(|source| !match_is_faithful(&source.identity))
            || state.captured_package_references.iter().any(|captured| {
                captured.op == PackageRefOp::Include && !match_is_faithful(&captured.id)
            });
        if has_hazard {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnevaluableIdentity {
                    value: target.to_string(),
                },
                node.range(),
            );
        // An `Update` modifies only the *prior* `Include`s that share its
        // identity (probed: an `Update` declared before its `Include` does not
        // apply). So an `Update` whose resolved identities are all absent from
        // the already-captured `Include` set — with no within-spec duplicate,
        // the one shape MSBuild resolves position-independently and can thus
        // apply to a *later* `Include` — changes nothing in the effective set.
        // Reading its metadata (and evaluating any unsupported
        // `%(…)`-conditioned child, e.g. the SDK's AspNetCore
        // `<PrivateAssets Condition="'%(PackageReference.Version)' == ''">`)
        // would only manufacture a spurious uncertainty, so skip it entirely.
        } else if update_matches_no_captured_include(&sources, state) {
            return;
        }
    }
    let local_metadata = read_package_metadata(node, state);
    // Every metadatum, as an item table reads it. Quietly: the dependency
    // capture has read the package names already, and nothing else may steer
    // the walk.
    #[cfg(any(test, feature = "test-support"))]
    let exact = read_exact_metadata_quietly(node, state);
    let excluded = resolve_exclude_set(node, state);
    let span = state.effective_span(node.range());
    let origin = state.current_origin();
    let package_count_before = state.captured_package_references.len();
    let mut reported_helper_metadata_uncertainties = HashSet::new();
    // MSBuild quirk (dotnet 10 probe): an `Update` spec that names the same
    // identity more than once is applied through the lazy evaluator's
    // dictionary path, which is position-independent (it modifies `Include`s
    // declared *later* too), while a unique spec modifies only prior ones.
    // `finalize_package_references` models the ordered semantics only, so a
    // duplicate-identity Update poisons the captured set.
    let mut update_ids_seen: HashSet<String> = HashSet::new();
    for source in sources {
        let id = source.identity.clone();
        if op == PackageRefOp::Update && !update_ids_seen.insert(id.to_ascii_lowercase()) {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::DuplicateUpdateIdentity { id: id.clone() },
                node.range(),
            );
        }
        // MSBuild removes `Exclude`d identities from the `Include` set.
        if dependency_excluded(&excluded, &id, node, state) {
            continue;
        }
        // `Update="@(Helper)"` uses helper items only to select identities.
        // MSBuild does not transfer the helper item's package metadata.
        let metadata = match op {
            PackageRefOp::Include => source.metadata.with_overrides(&local_metadata),
            PackageRefOp::Update => PackageMetadata::default().with_overrides(&local_metadata),
        };
        if op == PackageRefOp::Include {
            note_inherited_helper_metadata_uncertainties(
                &source.metadata_uncertainties,
                &local_metadata,
                node,
                state,
                &mut reported_helper_metadata_uncertainties,
            );
        }
        // Capture Include and Update in document order, keeping the three-state
        // [`MetadataValue`] (`Inherit`/`Clear`/`Value`) intact:
        // [`finalize_package_references`] collapses Update onto prior Include
        // (where `Clear` correctly erases, unlike a lossy `Option`) and only
        // then detects the versionless symptom on the effective set.
        if op == PackageRefOp::Include {
            note_included_key("PackageReference", &id, state);
        }
        state
            .captured_package_references
            .push(CapturedPackageReference {
                op,
                #[cfg(any(test, feature = "test-support"))]
                row: match op {
                    PackageRefOp::Include => {
                        included_row(state, "PackageReference", &source, &exact)
                    }
                    // An `Update` row names the items it matches; it is never
                    // one, so its own spelling is never read.
                    PackageRefOp::Update => {
                        EvaluatedItem::bare(&id, None).with_metadata_applied(&exact)
                    }
                },
                id,
                metadata,
                span: span.clone(),
                origin: origin.clone(),
            });
    }
    if op == PackageRefOp::Include && state.captured_package_references.len() > package_count_before
    {
        state.mark_untracked_item_list("PackageReference");
    }
}

/// Whether `node`, an element of an item type whose `Update`s the walk models
/// (`Compile`, `PackageReference`), may leave entries in MSBuild's batch of
/// updates that it applies late, out of document order.
///
/// The mechanism is `LazyItemList.ComputeItems`. Consecutive `Update`s of one
/// type join a batch keyed by `NormalizePathForComparisonNoThrow`. An
/// `Update` leaves the batch at the first fragment holding an expansion
/// character (`*`, `?`, `$(`, `@(`, `%`, in the escaped text) or one whose key
/// the batch already holds. Leaving removes its earlier fragments by their
/// text rather than their key, so some may stay *stranded*, and apply at a
/// later flush, past `Include`s and `Update`s in between: probed (dotnet 10),
/// `Update="Alpha;Alpha"` then `Update="Beta;Alpha" VersionOverride="1.0"`
/// then `Include="Alpha;Beta"` gives `Beta` the override. Short of a strand,
/// a batch applies each `Update` where document order does.
///
/// A strand needs an `Update` to leave at its second fragment or later. So the
/// walk commits only where no `Update` can, whichever keys collide and
/// whichever operations MSBuild runs: one whose spec, read exactly, has at
/// most one fragment, or whose first fragment holds an expansion character
/// (the SDK's `Update="@(Compile)"`). Every other `Update` of the type is
/// true here, run or not, and the caller declines the list.
fn update_may_strand(node: Node<'_, '_>, update: &UpdateSpec<'_>, state: &State<'_>) -> bool {
    let Some(raw) = update.raw() else {
        return false;
    };
    if node.has_attribute("Include") || certainly_skipped(node, state) {
        return false;
    }
    if !rejection::operands_are_certain(state, raw) {
        return true;
    }
    let Some(expansion) = update.expansion(state) else {
        return false;
    };
    expansion.had_issue() || spec_may_strand(expansion.value.ignoring_trust())
}

/// Whether an `Update` of the exact expanded `spec` may leave MSBuild's batch
/// past its first fragment ([`update_may_strand`]): it has two fragments or
/// more, and its first holds no expansion character.
fn spec_may_strand(spec: &Escaped) -> bool {
    // The question reads only the first fragment and whether a second follows,
    // and an item expression holding a `;` moves neither answer: in the first
    // fragment its `@(` falls before its first `;`, so the plain split's first
    // fragment holds it too; in a later one there is a second fragment either
    // way. So this split is exact here though [`spec_fragments`] refuses the
    // spec.
    let mut fragments = spec
        .as_escaped()
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(first) = fragments.next() else {
        return false;
    };
    let expands = ["*", "?", "$(", "@(", "%"]
        .iter()
        .any(|marker| first.contains(marker));
    !expands && fragments.next().is_some()
}

/// Decline `item_type`'s list at `node`, an `Update` that may leave a fragment
/// stranded in MSBuild's batch of `Update`s ([`update_may_strand`]).
fn note_update_may_strand(node: Node<'_, '_>, item_type: &str, state: &mut State<'_>) {
    let update = attribute(node, "Update").unwrap_or_default().to_string();
    note_update_declined(
        node,
        item_type,
        DiagnosticKind::UnmodelledUpdateBatch { update },
        state,
    );
}

/// Decline `item_type`'s list at `node` for `kind`: a Compile diagnostic, or
/// the matching cause on the `PackageReference` list.
fn note_update_declined(
    node: Node<'_, '_>,
    item_type: &str,
    kind: DiagnosticKind,
    state: &mut State<'_>,
) {
    if item_type == "Compile" {
        let previous = state.compile_context;
        state.compile_context = true;
        state.push(kind, node.range());
        state.compile_context = previous;
    } else {
        #[cfg(any(test, feature = "test-support"))]
        let causes_before = state.package_reference_uncertainties.len();
        let previous = state.package_context;
        state.package_context = true;
        let cause = match kind {
            DiagnosticKind::UnmodelledUpdateBatch { update } => {
                PackageReferenceUncertaintyCauseKind::UnmodelledUpdateBatch { update }
            }
            other => PackageReferenceUncertaintyCauseKind::Diagnostic(other),
        };
        state.note_package_uncertain(cause, node.range());
        state.package_context = previous;
        // The cause is the `PackageReference` list's alone, whether or not
        // the walk walks `node` ([`walk_item_child`] attributes its own).
        #[cfg(any(test, feature = "test-support"))]
        state.attribute_package_causes(causes_before, PackageItemKind::PackageReference);
    }
}

/// Decline `item_type`'s list at `node`, an `Update` that leaves MSBuild's
/// batch at a fragment stranding an earlier one, which then applies late:
/// in every outcome the walk follows ([`BatchVerdict::Strands`]), or in some
/// ([`BatchVerdict::MayStrandAt`]), which the diagnostic says.
fn note_batch_declined(node: Node<'_, '_>, item_type: &str, strand: Strand, state: &mut State<'_>) {
    let update = attribute(node, "Update").unwrap_or_default().to_string();
    if item_type == "Compile" {
        let previous = state.compile_context;
        state.compile_context = true;
        let kind = match strand {
            Strand::Certain(fragment) => DiagnosticKind::StrandedUpdatePrefix { update, fragment },
            Strand::Possible(fragment) => {
                DiagnosticKind::MayStrandUpdatePrefix { update, fragment }
            }
        };
        state.push(kind, node.range());
        state.compile_context = previous;
    } else {
        #[cfg(any(test, feature = "test-support"))]
        let causes_before = state.package_reference_uncertainties.len();
        let previous = state.package_context;
        state.package_context = true;
        let cause = match strand {
            Strand::Certain(fragment) => {
                PackageReferenceUncertaintyCauseKind::StrandedUpdate { update, fragment }
            }
            Strand::Possible(fragment) => {
                PackageReferenceUncertaintyCauseKind::MayStrandUpdate { update, fragment }
            }
        };
        state.note_package_uncertain(cause, node.range());
        state.package_context = previous;
        #[cfg(any(test, feature = "test-support"))]
        state.attribute_package_causes(causes_before, PackageItemKind::PackageReference);
    }
}

/// The item type whose batch of `Update`s the walk judges that `node`
/// belongs to ([`update_may_strand`]), if any.
fn batched_item_type(node: Node<'_, '_>) -> Option<&'static str> {
    match package_item_kind_for_element(node) {
        Some(PackageItemKind::PackageReference) => Some("PackageReference"),
        Some(_) => None,
        None => {
            (modelled_item_kind_for_element(node) == Some(ItemKind::Compile)).then_some("Compile")
        }
    }
}

/// Whether `node`'s own gate is false whatever the names the walk is not
/// certain of hold: MSBuild never runs it.
fn certainly_skipped(node: Node<'_, '_>, state: &State<'_>) -> bool {
    gate_decision(node, state) == Some(Some(false))
}

/// `node`'s own gate decided from certain inputs
/// ([`directory_build::decision_from_certain_inputs`]), or `None` where it
/// has none, each decision counted.
fn gate_decision(node: Node<'_, '_>, state: &State<'_>) -> Option<Option<bool>> {
    let condition = attribute(node, "Condition")?;
    crate::cost::count(|costs| costs.batch_gates_judged += 1);
    Some(directory_build::decision_from_certain_inputs(
        state,
        &condition,
        &state.entry_project_dir,
    ))
}

/// Follow no further the batch of each item type the `<ItemGroup>` at `node`
/// has an operation of: a group in a `<Choose>` arm the walk could not
/// decide, whose operations may run. Fed as operations that may run
/// ([`feed_unwalked_group`]), its gates would be decided, and deciding them
/// probes files MSBuild, which may evaluate no gate there, never consults;
/// a batch the walk does not follow decides nothing.
fn forget_batches_of(node: Node<'_, '_>, state: &mut State<'_>) {
    for child in node.children().filter(Node::is_element) {
        if let Some(item_type) = batched_item_type(child) {
            state
                .update_batches
                .insert(item_key(item_type), BatchState::Unknown);
        }
    }
}

/// Feed every child of an `<ItemGroup>` the walk does not walk to the batch
/// as an operation that may or may not run ([`feed_update_batch`]). Even a
/// group whose gate is false from certain inputs is one: design-time
/// evaluation batches the `Update`s in it. Its `Update`s apply nothing, so
/// none of them declines on its own.
fn feed_unwalked_group(node: Node<'_, '_>, state: &mut State<'_>) {
    let never_runs = certainly_skipped(node, state);
    state.reach_doubted += 1;
    for child in node.children().filter(Node::is_element) {
        let update = UpdateSpec::of(child);
        note_element_reads(child, &update, state);
        if let Some(item_type) = batched_item_type(child) {
            match feed_update_batch(child, item_type, &update, state) {
                BatchVerdict::Holds | BatchVerdict::HoldsUnfollowed => {}
                BatchVerdict::Strands(_)
                | BatchVerdict::MayStrandAt(_)
                | BatchVerdict::MayStrand
                    if never_runs => {}
                BatchVerdict::MayStrandAt(fragment) => {
                    note_batch_declined(child, item_type, Strand::Possible(fragment), state)
                }
                BatchVerdict::Strands(fragment) => {
                    note_batch_declined(child, item_type, Strand::Certain(fragment), state)
                }
                BatchVerdict::MayStrand => note_update_may_strand(child, item_type, state),
            }
        }
    }
    state.reach_doubted -= 1;
}

/// MSBuild's batch of `Update`s for one item type (`LazyItemList.ComputeItems`),
/// as far as the walk follows it.
#[derive(Debug)]
pub(super) enum BatchState {
    /// The batch is one of these, as operations the walk may or may not run
    /// went: at least one, at most [`MAX_BATCH_WORLDS`], all distinct.
    Known(Vec<UpdateBatchRun>),
    /// A batch the walk does not follow: a fragment it cannot key, an inexact
    /// spec, or more outcomes than [`MAX_BATCH_WORLDS`]. Every later `Update`
    /// of the type is judged without it ([`update_may_strand`]); a flush may
    /// have emptied it, but the walk cannot tell that one ran.
    Unknown,
}

impl Default for BatchState {
    fn default() -> Self {
        BatchState::Known(vec![UpdateBatchRun::default()])
    }
}

/// The most outcomes the walk follows a batch through: each operation it may
/// or may not run doubles them, and a flush folds them back.
const MAX_BATCH_WORLDS: usize = 4;

/// The most keys, and the most bytes of them, the walk copies into a second
/// outcome of one operation it may or may not run; past either, it follows
/// no batch. So following a batch costs each operation a bounded copy, and
/// a bounded comparison of outcomes, whatever the batch holds: only one
/// outcome ever holds more than this, and none of its copies can.
const MAX_COPIED_KEYS: usize = 64;
const MAX_COPIED_BYTES: usize = 4096;

/// The most bytes of keys any one outcome of a batch holds; past it, the walk
/// follows no batch. A run of `Update`s no operation flushes would otherwise
/// keep every key it expanded, however long.
const MAX_HELD_BYTES: usize = 4 * 1024 * 1024;

/// One state MSBuild's batch may be in.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct UpdateBatchRun {
    /// The keys the batch holds ([`item_spec::batch_key`]), stranded ones
    /// included.
    keys: HashSet<String>,
    /// The XOR of the keys' hashes, kept with them, so that two worlds are
    /// told apart without comparing their keys ([`known_worlds`]).
    digest: u64,
    /// The keys' total length in bytes, kept with them.
    bytes: usize,
    /// Whether the last operation was an `Update` that joined the batch, so
    /// that the next operation flushes it, stranded keys and all.
    pending: bool,
    /// Whether the batch also holds keys the walk does not compute. It does
    /// only while pending: a lone fragment the walk cannot key joins an empty
    /// batch for certain, and the flush that follows empties it.
    opaque: bool,
}

impl UpdateBatchRun {
    fn key_hash(key: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        hasher.finish()
    }

    /// Add `key`: false where the batch holds it already. The key's buffer
    /// is about its length, which is what [`MAX_HELD_BYTES`] counts.
    fn insert(&mut self, key: String) -> bool {
        debug_assert!(
            key.capacity() <= 2 * key.len().max(16),
            "a key of {} bytes in a buffer of {}",
            key.len(),
            key.capacity()
        );
        let hash = Self::key_hash(&key);
        let length = key.len();
        let added = self.keys.insert(key);
        if added {
            self.digest ^= hash;
            self.bytes += length;
            let held = self.bytes as u64;
            crate::cost::count(|costs| {
                costs.batch_bytes_held_peak = costs.batch_bytes_held_peak.max(held);
            });
        }
        added
    }

    fn remove(&mut self, key: &str) {
        if self.keys.remove(key) {
            self.digest ^= Self::key_hash(key);
            self.bytes -= key.len();
        }
    }

    /// Whether the walk copies this world into a second outcome, rather than
    /// follow no batch ([`MAX_COPIED_KEYS`]): its keys, their bytes and the
    /// table holding them are all small.
    fn copyable(&self) -> bool {
        self.keys.len() <= MAX_COPIED_KEYS
            && self.keys.capacity() <= 4 * MAX_COPIED_KEYS
            && self.bytes <= MAX_COPIED_BYTES
    }

    /// Whether `self` and `other` may be the same state: cheap, and exact
    /// wherever it says they differ.
    fn may_equal(&self, other: &Self) -> bool {
        self.pending == other.pending
            && self.opaque == other.opaque
            && self.keys.len() == other.keys.len()
            && self.bytes == other.bytes
            && self.digest == other.digest
    }

    /// Whether `self` and `other` are the same state. The keys are compared
    /// by walking the table of smaller capacity, which is the cost counted: a
    /// table a rollback left sparse is walked only against another as sparse,
    /// and no copy is ([`UpdateBatchRun::copyable`]).
    fn same_state(&self, other: &Self) -> bool {
        if !self.may_equal(other) {
            return false;
        }
        let (small, large) = if self.keys.capacity() <= other.keys.capacity() {
            (self, other)
        } else {
            (other, self)
        };
        crate::cost::count(|costs| {
            costs.batch_keys_copied += small.keys.capacity() as u64;
            costs.batch_bytes_copied += small.bytes as u64;
        });
        small.keys.iter().all(|key| large.keys.contains(key))
    }
}

/// What feeding an element to the batch says about its list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BatchVerdict {
    /// Nothing the walk does not follow, by a batch it follows.
    Holds,
    /// Nothing the walk does not follow, by `update_may_strand`'s judgement
    /// of an `Update` the batch, unknown, no longer follows: the spec is
    /// settled already, and nothing is added over that judgement.
    HoldsUnfollowed,
    /// The `Update` leaves the batch at this fragment, in every outcome the
    /// walk follows, with an earlier one stranded and no batch pending, so
    /// the earlier one applies late.
    Strands(String),
    /// The `Update` leaves the batch at this fragment stranding an earlier
    /// one in some outcome the walk follows (design-time evaluation, say),
    /// not every one.
    MayStrandAt(String),
    /// The `Update` may strand ([`update_may_strand`]), and the batch is
    /// unknown, or a key the `Update` could match on lies outside the domain
    /// MSBuild's versions key alike ([`batch_commit_in_domain`]), so that
    /// what the batch says is one version's.
    MayStrand,
}

/// Feed `node`, an element of `item_type`, to MSBuild's batch of `Update`s.
///
/// The mechanism is `LazyItemList.ComputeItems`
/// (`src/Build/Evaluation/LazyItemEvaluator.cs` in dotnet/msbuild, SDK
/// 10.0.401). Its batching is this closed set of branches, each modelled
/// here and nothing else:
///
/// - **Join.** Consecutive `Update`s of one type join a batch keyed by
///   `NormalizePathForComparisonNoThrow`, compared `OrdinalIgnoreCase`
///   ([`item_spec::batch_key`]), fragment by fragment.
/// - **Leave at an expansion.** An `Update` leaves the batch at the first
///   fragment holding an expansion character (`*`, `?`, `$(`, `@(`, `%`, in
///   the escaped text).
/// - **Leave at a collision.** Or at the first fragment whose key the batch
///   already holds. Leaving removes its earlier fragments by their text
///   rather than their key: one spelled as its key leaves with it, and any
///   other stays *stranded*, to apply at a later flush. Leaving is followed by
///   a flush only where an earlier `Update` had joined (`pending`), and a
///   flush then applies the strands at once, which is harmless.
/// - **Join with nothing.** An `Update` whose spec holds no fragment is marked
///   added all the same (`addedToBatch`), leaving the batch pending.
/// - **Flush.** Any other operation flushes a pending batch, and nothing else;
///   a flush empties the batch, strands included.
/// - **Restart.** Reading the list (`@(Type)`) computes it, once; a later
///   computation resumes past the read with an empty batch
///   ([`note_possible_item_list_reads`]).
///
/// An operation the walk certainly runs ([`OperationRuns::Always`]) moves the
/// batch as modelled. Any other one has two outcomes, and the walk follows
/// both: build evaluation skips an `Update` it does not run, and design-time
/// evaluation batches its fragments all the same (probed, SDK 10.0.401: after
/// a condition-false `Update="Z.fs"`, `A.fs;A.fs` and `B.fs;A.fs` leave
/// `B.fs` the stranded `CompileFirst` in a build and not in `-getItem`),
/// without applying its metadata.
fn feed_update_batch(
    node: Node<'_, '_>,
    item_type: &'static str,
    update: &UpdateSpec<'_>,
    state: &mut State<'_>,
) -> BatchVerdict {
    let key = item_key(item_type);
    let raw = update.raw().filter(|_| !node.has_attribute("Include"));
    let Some(raw) = raw else {
        // Another operation: it flushes a pending batch where it runs, and
        // moves no other, so its gate is judged only where one is pending.
        let pending = matches!(
            state.update_batches.get(&key),
            Some(BatchState::Known(worlds)) if worlds.iter().any(|world| world.pending)
        );
        if !pending {
            return BatchVerdict::Holds;
        }
        let runs = operation_runs(node, state);
        if let Some(BatchState::Known(worlds)) = state.update_batches.get_mut(&key) {
            let mut after = Vec::with_capacity(worlds.len());
            for world in std::mem::take(worlds) {
                if !world.pending {
                    after.push(world);
                    continue;
                }
                if runs == OperationRuns::Maybe {
                    after.push(world);
                }
                after.push(UpdateBatchRun::default());
            }
            state.update_batches.insert(key, known_worlds(after));
        }
        return BatchVerdict::Holds;
    };
    // A batch the walk no longer follows judges the `Update` without it, and
    // needs no expansion here. Under MSBuild's case-sensitive item names
    // (#1162), where `compile` and `Compile` are separate batches the walk
    // keys as one, no batch is followed at all.
    if state.case_sensitive_item_names
        || state.namespace_declared_off_root
        || matches!(state.update_batches.get(&key), Some(BatchState::Unknown))
    {
        return if update_may_strand(node, update, state) {
            BatchVerdict::MayStrand
        } else {
            BatchVerdict::HoldsUnfollowed
        };
    }
    let (runs, never_runs) = operation_gate(node, state);
    let exact = rejection::operands_are_certain(state, raw);
    let Some(expansion) = update.expansion(state) else {
        unreachable!("an element with an `Update` spec has its expansion")
    };
    let project_dir = state.entry_project_dir.clone();
    // A metadatum of an `Update` MSBuild never runs never applies, stranded or
    // not ([`feed_update_batch`]'s design-time outcome): `never_runs`.
    let spec = expansion.value.ignoring_trust();
    // A spec in which an item expression holds a `;` is one the walk names
    // no fragments of ([`spec_fragments`]), so the batch is not followed past
    // it.
    let split = (exact && !expansion.had_issue())
        .then(|| SplitSpec::of(spec))
        .flatten();
    let batch = state.update_batches.entry(key).or_default();
    let fed = match (&mut *batch, split) {
        (BatchState::Known(worlds), Some(split)) => {
            feed_worlds(std::mem::take(worlds), split, &project_dir, runs).map(|fed| (fed, split))
        }
        _ => None,
    };
    let (strand, split) = match fed {
        Some(((after, strand), split)) => {
            *batch = known_worlds(after);
            (strand, split)
        }
        None => {
            *batch = BatchState::Unknown;
            // [`update_may_strand`]'s judgement, of the expansion in hand.
            let may_strand =
                !never_runs && (!exact || expansion.had_issue() || spec_may_strand(spec));
            return if may_strand {
                BatchVerdict::MayStrand
            } else {
                BatchVerdict::HoldsUnfollowed
            };
        }
    };
    match strand {
        _ if never_runs => BatchVerdict::Holds,
        Some(Strand::Certain(fragment)) => BatchVerdict::Strands(fragment),
        Some(Strand::Possible(fragment)) => BatchVerdict::MayStrandAt(fragment),
        // The certain verdict this batch adds over `update_may_strand`'s: an
        // `Update` that may leave past its first fragment, followed and found
        // to strand nothing. It stands only where every key the `Update`
        // could match on lies in the domain MSBuild's versions key alike
        // ([`batch_commit_in_domain`]); elsewhere the `Update` is judged as
        // `update_may_strand` judges it.
        None if spec_may_strand(spec) && !batch_commit_in_domain(node, item_type, split, state) => {
            BatchVerdict::MayStrand
        }
        None => BatchVerdict::Holds,
    }
}

/// Whether `text` holds an item reference, of any type and spacing: `@(`, or
/// `%(` for batching over a list.
pub(super) fn holds_item_reference(text: &str) -> bool {
    text.contains("@(") || text.contains("%(")
}

/// Whether `text`, a value as MSBuild reads it, may read an item list.
///
/// A text is held to a positive domain. It reads no list where it holds no
/// item reference ([`holds_item_reference`]) and either holds no `$`, or the
/// walk is certain of its expansion, which then holds none either (a name
/// the walk holds no value of, `MSBuildStartupDirectory` with no startup
/// directory given, leaves it uncertain). Any other text
/// may read one: a property the walk is not certain of may hold any text, or
/// splice one around the text's own, and so may a value the walk cannot read
/// (`None`). That declines some orders the walk could keep (a gate reading an
/// untrusted property while a batch is pending); the declines are deliberate,
/// the price of not tracking where each property's text came from.
fn text_may_read_item_lists(text: Option<&str>, state: &State<'_>) -> bool {
    let Some(text) = text else {
        return true;
    };
    // MSBuild may evaluate the text not at all (a short-circuited operand),
    // so the scan probes no file: an expansion that would is an uncertain
    // one, which may read.
    text_reads_unexpanded(text).unwrap_or_else(|| {
        expansion_may_read_item_lists(text, &expand_silent_probing(text, state, false), state)
    })
}

/// What [`text_may_read_item_lists`] says of `text` with no expansion: that
/// it may read, holding an item reference; that it does not, holding no `$`;
/// or nothing, `None`, where its expansion decides.
fn text_reads_unexpanded(text: &str) -> Option<bool> {
    if holds_item_reference(text) {
        Some(true)
    } else if !text.contains('$') {
        Some(false)
    } else {
        None
    }
}

/// [`text_may_read_item_lists`] of `text`, whose expansion is `expansion`.
fn expansion_may_read_item_lists(text: &str, expansion: &Expansion, state: &State<'_>) -> bool {
    let certain = !expansion.had_issue() && rejection::operands_are_certain(state, text);
    // An expansion that still holds a property expression may be expanded
    // again (`MatchOnMetadata` is, fragment by fragment), so it may read one.
    let expanded = expansion.value.ignoring_trust().as_escaped();
    !certain || holds_item_reference(expanded) || expanded.contains("$(")
}

/// Whether an attribute of `element` MSBuild evaluates may read an item
/// list, read as `reading` of its name says MSBuild reads it
/// ([`AttributeReading`]). Where `element` is an item, `update` is its
/// `Update` spec, whose expansion the batch shares.
fn attributes_may_read_item_lists(
    element: Node<'_, '_>,
    reading: impl Fn(&str) -> AttributeReading,
    update: Option<&UpdateSpec<'_>>,
    state: &State<'_>,
) -> bool {
    element.attributes().any(|attr| {
        // Decoding and reading again as XML change no value without one of
        // these, nor make an item reference or an expansion appear.
        if !attr.value().contains(['@', '%', '$', '<']) {
            return false;
        }
        let reading = reading(attr.name());
        if matches!(reading, AttributeReading::Unevaluated) {
            return false;
        }
        let value = crate::document::attribute_value(element, &attr);
        let decoded = match update {
            Some(update) if attr.namespace().is_none() && attr.name() == "Update" => {
                text_reads_unexpanded(&value).unwrap_or_else(|| {
                    update.expansion(state).is_none_or(|expansion| {
                        expansion_may_read_item_lists(&value, expansion, state)
                    })
                })
            }
            _ => text_may_read_item_lists(Some(&value), state),
        };
        // Read again as XML, a value with no `<` is the same text
        // ([`metadata_attribute`]), already read.
        decoded
            || (matches!(reading, AttributeReading::Metadatum)
                && value.contains('<')
                && text_may_read_item_lists(metadata_attribute(element, &attr).as_deref(), state))
    })
}

/// How MSBuild reads an attribute of a group or of a metadatum element: its
/// gate decoded, a label never.
fn gate_reading(name: &str) -> AttributeReading {
    if name == "Label" {
        AttributeReading::Unevaluated
    } else {
        AttributeReading::Decoded
    }
}

/// How MSBuild reads an attribute the read scan meets
/// ([`attributes_may_read_item_lists`]).
#[derive(Clone, Copy)]
enum AttributeReading {
    /// Never evaluated: a label, an option, an operation's attribute the
    /// item's own operation does not read.
    Unevaluated,
    /// Decoded and evaluated as written: a gate, an item's operation.
    Decoded,
    /// A metadatum written as an attribute, which MSBuild stores as element
    /// content and reads back, again as XML ([`metadata_attribute`]).
    Metadatum,
}

/// Whether `item`, an element of an item or item definition group, may read
/// an item list: through an attribute (its gate, its spec, a metadatum), or
/// through a metadatum element (child of `item`, by place, whatever its name),
/// its attributes or its body. A body is read as MSBuild reads it, with its
/// CDATA sections, comments and elements
/// ([`rejection::element_inner_contents`]), each metadatum on its own.
fn item_may_read_item_lists(
    item: Node<'_, '_>,
    update: &UpdateSpec<'_>,
    state: &State<'_>,
) -> bool {
    let operation = rejection::item_operation(item);
    attributes_may_read_item_lists(
        item,
        |name| {
            if rejection::item_attribute_is_metadatum(operation, name) {
                AttributeReading::Metadatum
            } else if rejection::item_attribute_is_evaluated(operation, name) {
                AttributeReading::Decoded
            } else {
                AttributeReading::Unevaluated
            }
        },
        Some(update),
        state,
    ) || item.children().filter(Node::is_element).any(|metadatum| {
        attributes_may_read_item_lists(metadatum, gate_reading, None, state)
            || text_may_read_item_lists(
                rejection::element_inner_contents(metadatum).as_deref(),
                state,
            )
    })
}

/// Where MSBuild may read an item list ([`text_may_read_item_lists`]), it may
/// compute the list there, once, and resume later computations past it with
/// an empty batch: each batch gains that outcome. Where every batch the walk
/// follows already holds the empty outcome, a restart moves nothing, and
/// `may_read` is not asked.
fn note_possible_item_list_reads(state: &mut State<'_>, may_read: impl FnOnce(&State<'_>) -> bool) {
    let empty = UpdateBatchRun::default();
    let may_restart = state.update_batches.values().any(|batch| match batch {
        BatchState::Known(worlds) => !worlds.contains(&empty),
        BatchState::Unknown => false,
    });
    if !may_restart || !may_read(state) {
        return;
    }
    for batch in state.update_batches.values_mut() {
        if let BatchState::Known(worlds) = batch {
            let mut after = std::mem::take(worlds);
            after.push(UpdateBatchRun::default());
            *batch = known_worlds(after);
        }
    }
}

/// [`note_possible_item_list_reads`] where the item pass replays `group`: a
/// group it walks reads at its gate here, and at each item as it reaches it
/// ([`note_element_reads`]); one it only judges, or an
/// `<ItemDefinitionGroup>`, at its gate or any of its items.
fn note_group_reads(group: Node<'_, '_>, walked_element_by_element: bool, state: &mut State<'_>) {
    note_possible_item_list_reads(state, |state| {
        attributes_may_read_item_lists(group, gate_reading, None, state)
            || (!walked_element_by_element
                && group
                    .children()
                    .filter(Node::is_element)
                    .any(|item| item_may_read_item_lists(item, &UpdateSpec::of(item), state)))
    });
}

/// [`note_possible_item_list_reads`] at `item`, a child of a group the item
/// pass walks or feeds, whose `Update` spec is `update`: MSBuild reads there
/// before it registers the item's operation.
fn note_element_reads(item: Node<'_, '_>, update: &UpdateSpec<'_>, state: &mut State<'_>) {
    note_possible_item_list_reads(state, |state| item_may_read_item_lists(item, update, state));
}

/// The batch after an operation, as the worlds it may be in: each once, and
/// unknown past [`MAX_BATCH_WORLDS`]. Two worlds are compared key by key only
/// where everything cheap about them agrees ([`UpdateBatchRun::may_equal`]).
fn known_worlds(worlds: Vec<UpdateBatchRun>) -> BatchState {
    let mut distinct: Vec<UpdateBatchRun> = Vec::with_capacity(worlds.len());
    for world in worlds {
        let seen = distinct.iter().any(|kept| kept.same_state(&world));
        if !seen {
            distinct.push(world);
        }
    }
    if distinct.len() > MAX_BATCH_WORLDS {
        BatchState::Unknown
    } else {
        BatchState::Known(distinct)
    }
}

/// An `Update` of the exact expanded `spec` fed to each world of a known
/// batch, run or not as `runs` says: the worlds after it, and a fragment it
/// strands at in any. `None` where a world becomes one the walk does not
/// follow. The spec's fragments are read lazily, again for each world
/// ([`spec_fragments`]), so a world that settles at its first fragment reads
/// no further, and no table of them is built.
fn feed_worlds(
    worlds: Vec<UpdateBatchRun>,
    spec: SplitSpec<'_>,
    project_dir: &Path,
    runs: OperationRuns,
) -> Option<(Vec<UpdateBatchRun>, Option<Strand>)> {
    let mut after = Vec::with_capacity(worlds.len() * 2);
    let mut strand = None;
    // Whether every outcome strands: an outcome where the `Update` does not
    // run, or runs and strands nothing, says it does not.
    let mut every_outcome_strands = true;
    for world in worlds {
        if runs == OperationRuns::Maybe {
            every_outcome_strands = false;
            if batch_unmoved_by(&world, spec, project_dir) {
                after.push(world);
                continue;
            }
            if world.pending && !world.opaque && leaves_somewhere(&world, spec, project_dir) {
                // Run, it leaves the batch and flushes it: the outcomes are
                // the batch as it is and an empty one.
                after.push(world);
                after.push(UpdateBatchRun::default());
                continue;
            }
            if !world.copyable() {
                return None;
            }
            after.push(copy_world(&world));
        }
        let (ran, stranded_at) = feed_world(world, spec, project_dir)?;
        after.extend(ran);
        // Certain only where every outcome strands at the one fragment.
        every_outcome_strands &= match (&strand, &stranded_at) {
            (_, None) => false,
            (Some(earlier), Some(now)) => earlier == now,
            (None, Some(_)) => true,
        };
        strand = strand.or(stranded_at);
        if after.len() > MAX_BATCH_WORLDS * 2 {
            return None;
        }
    }
    // Every outcome reads the one spec, so one index is one fragment.
    let strand = strand.map(|at| {
        let fragment = fragment_as_parsed(spec, at);
        if every_outcome_strands {
            Strand::Certain(fragment)
        } else {
            Strand::Possible(fragment)
        }
    });
    Some((after, strand))
}

/// A fragment an `Update` leaves the batch at, stranding an earlier one: in
/// every outcome the walk follows, or in some.
enum Strand {
    Certain(String),
    Possible(String),
}

/// A fragment's key in the batch, where the walk computes it: `None` for one
/// holding an expansion character (it leaves the batch), and `Some(None)` for
/// one the walk cannot key ([`item_spec::batch_key`]).
fn batch_fragment_key(fragment: &str, project_dir: &Path) -> Option<Option<String>> {
    let expands = ["*", "?", "$(", "@(", "%"]
        .iter()
        .any(|marker| fragment.contains(marker));
    if expands {
        return None;
    }
    let decoded = fragment_identity(fragment);
    crate::cost::count(|costs| costs.batch_keys += 1);
    let key = item_spec::batch_key(&decoded, project_dir).map(|mut key| {
        // Normalising may shorten a key far below the buffer it was built in
        // (`a/../` collapses); the batch keeps only what it counts.
        key.shrink_to_fit();
        key
    });
    Some(key.filter(|key| !removal_turns_on_the_spelling(&decoded, key)))
}

/// Whether removing `decoded` (a fragment spelled without an escape) by its
/// text may find its `key` or not as the build's working directory has it:
/// MSBuild collapses the separators of a spec whose first segment exists
/// there (`FileUtilities.MaybeAdjustFilePath`) before it removes fragments by
/// their text, so a fragment with a `\` or a run of separators that,
/// collapsed, is spelled as its key leaves the batch with its `Update` or
/// stays stranded as the working directory has it.
fn removal_turns_on_the_spelling(decoded: &str, key: &str) -> bool {
    if !decoded.contains('\\') && !decoded.contains("//") {
        return false;
    }
    let mut collapsed = String::with_capacity(decoded.len());
    for c in decoded.chars() {
        let c = if c == '\\' { '/' } else { c };
        if !(c == '/' && collapsed.ends_with('/')) {
            collapsed.push(c);
        }
    }
    collapsed.make_ascii_lowercase();
    collapsed == key
}

/// `world`, copied into another outcome of an operation the walk may or may
/// not run.
fn copy_world(world: &UpdateBatchRun) -> UpdateBatchRun {
    crate::cost::count(|costs| {
        // A table costs its capacity to copy, not only the keys it holds.
        costs.batch_keys_copied += world.keys.capacity().max(world.keys.len()) as u64;
        costs.batch_bytes_copied += world.bytes as u64;
    });
    world.clone()
}

/// An `Update` of exact `fragments` that runs, fed to one world: the worlds
/// it may leave, and the index of the fragment it leaves the batch at where
/// it strands an earlier one. `None` where the walk does not follow it.
fn feed_world(
    world: UpdateBatchRun,
    spec: SplitSpec<'_>,
    project_dir: &Path,
) -> Option<(Vec<UpdateBatchRun>, Option<usize>)> {
    if batch_fragments(spec).next().is_none() {
        // A spec that expands to no fragment joins nothing, but joins the
        // batch all the same: `LazyItemList.ComputeItems` marks it added
        // whether or not its fragment loop runs, so the batch is pending,
        // its keys kept.
        let mut ran = world;
        ran.pending = true;
        return Some((vec![ran], None));
    }
    if world.opaque {
        // A batch holding a key the walk does not know is pending: the
        // `Update` joins whole, or leaves somewhere and flushes it. Either way
        // it strands nothing late.
        // A fragment with an expansion character ends the batching for
        // certain, so the `Update` leaves at it or before: flushed.
        let flushed = UpdateBatchRun::default();
        let mut joined = world;
        let mut unknown = false;
        for fragment in batch_fragments(spec) {
            let Some(key) = batch_fragment_key(fragment, project_dir) else {
                return Some((vec![flushed], None));
            };
            // A fragment the walk cannot key may join or leave; a later
            // expansion character may still settle it.
            let Some(key) = key else {
                unknown = true;
                continue;
            };
            if unknown {
                continue;
            }
            // Past the budget the walk follows no batch, before it holds the
            // key ([`MAX_HELD_BYTES`]).
            if joined.bytes + key.len() > MAX_HELD_BYTES {
                return None;
            }
            joined.insert(key);
        }
        if unknown {
            return None;
        }
        return Some((vec![joined, flushed], None));
    }
    let mut run = world;
    let mut left_at = None;
    // Whether a joined fragment is one leaving would strand: its written text
    // is not its key, so removing it by text misses.
    let mut strandable = false;
    // The keys this spec added that leaving removes: those of fragments
    // spelled as their key, which removing by text finds.
    let mut removed_on_leaving = Vec::new();
    for (i, fragment) in batch_fragments(spec).enumerate() {
        let Some(key) = batch_fragment_key(fragment, project_dir) else {
            left_at = Some(i);
            break;
        };
        let Some(key) = key else {
            // A lone fragment the walk cannot key joins a batch that is
            // empty for certain; anything else, the walk does not follow.
            if batch_fragments(spec).nth(1).is_none() && run.keys.is_empty() && !run.pending {
                run.pending = true;
                run.opaque = true;
                return Some((vec![run], None));
            }
            return None;
        };
        // Past the budget the walk follows no batch, before it holds the key.
        if run.bytes + key.len() > MAX_HELD_BYTES {
            return None;
        }
        if !run.insert(key.clone()) {
            left_at = Some(i);
            break;
        }
        let decoded = fragment_identity(fragment);
        let stays =
            !crate::glob::compares_unnormalised(&decoded) && key != fragment.to_ascii_lowercase();
        if stays {
            strandable = true;
        } else {
            removed_on_leaving.push(key);
        }
    }
    let Some(i) = left_at else {
        run.pending = true;
        return Some((vec![run], None));
    };
    let strands = i > 0 && strandable && !run.pending;
    if run.pending {
        run = UpdateBatchRun::default();
    } else {
        for key in &removed_on_leaving {
            run.remove(key);
        }
    }
    Some((vec![run], strands.then_some(i)))
}

/// The fragment at index `at` of `spec`, as a diagnostic names it
/// ([`diagnostic_preview`]). A [`SplitSpec`]'s fragments are MSBuild's own,
/// item expressions included: `@(H->Distinct(), ';')` is the two fragments
/// `@(H->Distinct(), '` and `')`, as `Include="A;@(H->Distinct(), ';')"` makes
/// the items `A`, `@(H->Distinct(), '` and `')` (probed, SDK 10.0.401).
fn fragment_as_parsed(spec: SplitSpec<'_>, at: usize) -> String {
    diagnostic_preview(spec.fragments().nth(at).unwrap_or_default())
}

/// The most of an expanded text a diagnostic of the batch holds: a strand's
/// fragment, a `CompileOrder` the SDK reads as written. One property spliced
/// into many elements would otherwise be held, and reported, once for each
/// (#1199 is the same for main's other diagnostics).
const MAX_DIAGNOSTIC_PREVIEW_BYTES: usize = 256;

/// `text` as a diagnostic of the batch names it: whole up to
/// [`MAX_DIAGNOSTIC_PREVIEW_BYTES`], and past that its first bytes and an
/// ellipsis.
fn diagnostic_preview(text: &str) -> String {
    if text.len() <= MAX_DIAGNOSTIC_PREVIEW_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_DIAGNOSTIC_PREVIEW_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Whether an `Update` of exact `fragments` leaves the batch `world` as it is
/// whether it runs or not: it leaves at its first fragment with no batch
/// pending ([`leaves_at_first_fragment`]).
fn batch_unmoved_by(world: &UpdateBatchRun, spec: SplitSpec<'_>, project_dir: &Path) -> bool {
    !world.pending && leaves_at_first_fragment(world, spec, project_dir)
}

/// Whether an `Update` of exact `fragments` that runs leaves `world` at some
/// fragment, every fragment before it keyed: one holding an expansion
/// character, or a key the batch or an earlier fragment holds. A lookup per
/// fragment, and no copy of the batch.
///
/// `false`, no claim, once the keys it has joined pass [`MAX_HELD_BYTES`]:
/// feeding the `Update` then follows no batch ([`feed_world`]).
fn leaves_somewhere(world: &UpdateBatchRun, spec: SplitSpec<'_>, project_dir: &Path) -> bool {
    let mut joined = HashSet::new();
    let mut joined_bytes = 0;
    for fragment in batch_fragments(spec) {
        match batch_fragment_key(fragment, project_dir) {
            None => return true,
            Some(Some(key)) => {
                if world.keys.contains(&key) {
                    return true;
                }
                joined_bytes += key.len();
                if joined_bytes > MAX_HELD_BYTES {
                    return false;
                }
                let held = joined_bytes as u64;
                crate::cost::count(|costs| {
                    costs.batch_bytes_held_peak = costs.batch_bytes_held_peak.max(held);
                });
                if !joined.insert(key) {
                    return true;
                }
            }
            Some(None) => return false,
        }
    }
    false
}

/// Whether an `Update` of exact `fragments` that runs leaves `world` at its
/// first fragment: one holding an expansion character, or a key the batch
/// holds. One lookup, whatever the batch holds; an opaque batch may hold any
/// key, so only an expansion character answers there.
fn leaves_at_first_fragment(
    world: &UpdateBatchRun,
    spec: SplitSpec<'_>,
    project_dir: &Path,
) -> bool {
    let Some(first) = batch_fragments(spec).next() else {
        return false;
    };
    match batch_fragment_key(first, project_dir) {
        None => true,
        Some(Some(key)) => !world.opaque && world.keys.contains(&key),
        Some(None) => false,
    }
}

/// Whether MSBuild runs an item operation, as far as the walk can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperationRuns {
    /// Its gate is decided true from certain inputs, and the walk reached it
    /// for certain ([`State::reach_doubted`]).
    Always,
    /// Anything else, a gate decided false included: design-time evaluation
    /// batches its fragments ([`feed_update_batch`]).
    Maybe,
}

/// Whether MSBuild runs the item operation `node` ([`OperationRuns`]).
fn operation_runs(node: Node<'_, '_>, state: &State<'_>) -> OperationRuns {
    operation_gate(node, state).0
}

/// [`operation_runs`], and whether MSBuild certainly never runs `node`
/// ([`certainly_skipped`]), from one decision of its gate.
fn operation_gate(node: Node<'_, '_>, state: &State<'_>) -> (OperationRuns, bool) {
    let decision = gate_decision(node, state);
    let decided_true = matches!(decision, None | Some(Some(true)));
    let runs = if decided_true && state.reach_doubted == 0 {
        OperationRuns::Always
    } else {
        OperationRuns::Maybe
    };
    (runs, decision == Some(Some(false)))
}

/// Whether `id` has NuGet's package-id shape: ASCII `[A-Za-z0-9._-]`, non-empty,
/// no leading or trailing `.`. MSBuild spells such an identity as written on
/// every platform (no separator for path normalisation or the Unix path fixup
/// to touch, no trimmable boundary), and two of them compare as MSBuild
/// compares identities under `eq_ignore_ascii_case`.
pub(super) fn is_package_id_shape(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !id.starts_with('.')
        && !id.ends_with('.')
}

/// Whether a `<PackageReference>` `Update` writes any metadatum we *capture*
/// (`version`/`versionoverride`/`*assets`). An `Update` that names only
/// uncaptured metadata (`AllowExplicitVersion`, `NoWarn`, …) cannot perturb a
/// captured field however many `Include`s it matches — the same argument as
/// the item-definition-default carve-out
/// ([`item_definition_defines_captured_package_metadata`]) — and an `Update`
/// never adds or removes items, so identity is safe too. This is what makes
/// the SDK's `<PackageReference Update="@(PackageReference)"
/// AllowExplicitVersion="true"/>` (emitted when
/// `DisableImplicitFrameworkReferences` is set) inert despite its
/// self-referential, otherwise-unevaluable target. Metadata appears as
/// attributes ([`is_item_metadata_attribute`]) or child elements; a captured
/// metadatum whose own gate is *cleanly false* cannot apply, but an untrusted
/// gate still might (conservative: count it). An unknown item kind is treated
/// conservatively as writing captured metadata.
fn update_writes_captured_metadata(node: Node<'_, '_>, state: &State<'_>) -> bool {
    let Some(kind) = package_item_kind_for_element(node) else {
        return true;
    };
    let captured = captured_package_metadata_names(kind);
    let names_a_captured = |name: &str| captured.iter().any(|c| name.eq_ignore_ascii_case(c));
    node.attributes()
        .any(|attr| is_item_metadata_attribute(attr.name()) && names_a_captured(attr.name()))
        || node
            .children()
            .filter(Node::is_element)
            .filter(|metadata| reference_gate_may_run(*metadata, state))
            .any(|metadata| names_a_captured(metadata.tag_name().name()))
}

/// Whether an `Update`'s resolved identities provably touch no captured
/// `Include`, so the whole `Update` — metadata and all — is inert. True only
/// when every identity is unique *within this spec* (a same-spec duplicate
/// like `Update="A;A"` goes through MSBuild's position-independent dictionary
/// path and can modify a *later* `Include`, so it is never provably inert —
/// probed dotnet 10.0.301) and none matches an already-captured `Include`.
/// Since an `Update` applies only to prior `Include`s, the set captured at
/// walk time is exactly the set it could modify; an empty `sources` (target
/// expanded to nothing, or already flagged unevaluable) is vacuously inert. A
/// `false` return is always the conservative choice: the caller then reads the
/// metadata and any genuine uncertainty still surfaces.
///
/// Comparison is a raw `eq_ignore_ascii_case`, which the caller guarantees is
/// exact here by only invoking this once every identity in play matches the
/// package-id allow-list (ASCII `[A-Za-z0-9._-]`, no `.` boundary) — MSBuild
/// matches item identities as `GetFullPath`-normalized paths under full-Unicode
/// `OrdinalIgnoreCase`, so any identity that could normalize differently is
/// declined upstream rather than compared approximately.
fn update_matches_no_captured_include(
    sources: &[DependencyIdentitySource],
    state: &State<'_>,
) -> bool {
    let mut seen = HashSet::new();
    for source in sources {
        if !seen.insert(source.identity.to_ascii_lowercase()) {
            return false;
        }
    }
    !sources.iter().any(|source| {
        state.captured_package_references.iter().any(|captured| {
            captured.op == PackageRefOp::Include
                && captured.id.eq_ignore_ascii_case(&source.identity)
        })
    })
}

/// A `<PackageReference>` as captured during the item pass, before Include +
/// `Update` collapse. Retains the three-state [`PackageMetadata`] (rather than
/// the lossy `Option` of the public [`PackageReference`]) so
/// [`finalize_package_references`] can merge `Update`s with MSBuild's exact
/// clear/overwrite semantics. `op` and `origin` drive the merge and its
/// versionless-uncertainty reporting; both are internal — a public
/// `PackageReference` is always the post-merge effective `Include`.
pub(super) struct CapturedPackageReference {
    op: PackageRefOp,
    id: String,
    metadata: PackageMetadata,
    /// The item as an item table reads it, every metadatum exact; see
    /// [`State::package_reference_rows`].
    #[cfg(any(test, feature = "test-support"))]
    row: EvaluatedItem,
    span: Range<usize>,
    origin: DiagnosticOrigin,
}

/// Collapse captured `Update`s onto the `Include`s they modify and publish the
/// effective [`State::package_references`]. MSBuild applies each `Update` to
/// every *prior* `Include` of the same (case-insensitive) id, overwriting each
/// specified metadatum (`with_overrides` honours `Clear` as an erase and
/// `Inherit` as leave-alone); a lone `Update` matching no prior `Include`
/// modifies nothing and is dropped. Only *after* the merge is the versionless
/// symptom detected on the effective set — a reference whose effective version
/// is unresolved (its version might come from CPM, an `ItemDefinitionGroup`
/// default, or an SDK) marks the set uncertain until the inline CPM pass can
/// prove it (a bare `VersionOverride` does not count: it is inert outside CPM
/// and discharged by the CPM pass, not here).
pub(super) fn finalize_package_references(state: &mut State<'_>) {
    let captured = std::mem::take(&mut state.captured_package_references);
    let mut effective: Vec<CapturedPackageReference> = Vec::new();
    for item in captured {
        match item.op {
            PackageRefOp::Include => effective.push(item),
            PackageRefOp::Update => {
                for include in effective
                    .iter_mut()
                    .filter(|include| include.id.eq_ignore_ascii_case(&item.id))
                {
                    include.metadata = include.metadata.with_overrides(&item.metadata);
                    #[cfg(any(test, feature = "test-support"))]
                    include.row.updated_by(&item.row);
                }
                // A lone Update matching no prior Include is dropped here. Any
                // uncertainty its own metadata/identity evaluation recorded
                // stays (we don't attribute uncertainties per item), so a
                // dropped Update with an unevaluable value conservatively keeps
                // the set uncertain — a decline, never a wrong resolution.
            }
        }
    }
    for reference in &effective {
        if !reference.metadata.version.has_value() {
            state.package_references_uncertain = true;
            state
                .package_reference_uncertainties
                .push(PackageReferenceUncertaintyCause {
                    kind: PackageReferenceUncertaintyCauseKind::VersionlessPackageReference {
                        id: reference.id.clone(),
                    },
                    span: reference.span.clone(),
                    origin: reference.origin.clone(),
                });
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    {
        state.package_reference_rows = effective.iter().map(|r| r.row.clone()).collect();
    }
    state.package_references = effective
        .into_iter()
        .map(|reference| PackageReference {
            op: PackageRefOp::Include,
            id: reference.id,
            version: reference.metadata.version.into_option(),
            version_override: reference.metadata.version_override.into_option(),
            include_assets: reference.metadata.include_assets.into_option(),
            exclude_assets: reference.metadata.exclude_assets.into_option(),
            private_assets: reference.metadata.private_assets.into_option(),
            span: reference.span,
        })
        .collect();
}

/// Capture a `<PackageVersion Include="...">` item. This is a CPM input, not
/// a direct dependency; until effective CPM application lands it still marks
/// the package set uncertain, but callers can inspect the central versions.
fn walk_package_version(node: Node<'_, '_>, state: &mut State<'_>) {
    state.note_package_uncertain_if_condition_uses_sdk_taint(node);
    match evaluate_item_condition(node, state) {
        CondGate::Run => {}
        CondGate::Skip => return,
        CondGate::Unsupported => {
            emit_unsupported_condition(node, state);
            return;
        }
    }
    note_cpm_item_uncertain(
        PackageReferenceUncertaintyCauseKind::PackageVersion,
        node,
        state,
    );
    let include = attribute(node, "Include");
    let Some(include) = include.as_deref() else {
        if node.has_attribute("Remove") || node.has_attribute("Update") {
            state.package_versions_untracked = true;
            state.mark_untracked_item_list("PackageVersion");
        }
        return;
    };
    state.note_package_uncertain_from_sdk_property_taint(include);
    let local_version = read_item_metadata(node, "Version", state);
    #[cfg(any(test, feature = "test-support"))]
    let exact = read_exact_metadata_quietly(node, state);
    let excluded = resolve_exclude_set(node, state);
    let span = state.effective_span(node.range());
    let package_version_count_before = state.package_versions.len();
    let mut reported_helper_metadata_uncertainties = HashSet::new();
    for source in resolve_dependency_identity_sources(include, node, state) {
        if dependency_excluded(&excluded, &source.identity, node, state) {
            continue;
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            let row = included_row(state, "PackageVersion", &source, &exact);
            state.package_version_rows.push(row);
        }
        note_inherited_helper_version_uncertainties(
            &source.metadata_uncertainties,
            &local_version,
            node,
            state,
            &mut reported_helper_metadata_uncertainties,
        );
        let version = source
            .metadata
            .version
            .with_override(&local_version)
            .into_option();
        state.package_versions.push(PackageVersion {
            id: source.identity,
            version,
            span: span.clone(),
        });
    }
    if state.package_versions.len() > package_version_count_before {
        state.mark_untracked_item_list("PackageVersion");
    }
}

/// Capture a `<GlobalPackageReference Include="...">` item. Like
/// `<PackageReference Include="@(Helper)">`, helper item metadata flows into
/// package metadata and local metadata on the global ref overrides it.
fn walk_global_package_reference(node: Node<'_, '_>, state: &mut State<'_>) {
    state.note_package_uncertain_if_condition_uses_sdk_taint(node);
    match evaluate_item_condition(node, state) {
        CondGate::Run => {}
        CondGate::Skip => return,
        CondGate::Unsupported => {
            emit_unsupported_condition(node, state);
            return;
        }
    }
    note_cpm_item_uncertain(
        PackageReferenceUncertaintyCauseKind::GlobalPackageReference,
        node,
        state,
    );
    let include = attribute(node, "Include");
    let Some(include) = include.as_deref() else {
        if node.has_attribute("Remove") || node.has_attribute("Update") {
            #[cfg(any(test, feature = "test-support"))]
            {
                state.global_package_references_mutated = true;
            }
            state.mark_untracked_item_list("GlobalPackageReference");
        }
        return;
    };
    state.note_package_uncertain_from_sdk_property_taint(include);
    let local_metadata = read_package_metadata(node, state);
    #[cfg(any(test, feature = "test-support"))]
    let exact = read_exact_metadata_quietly(node, state);
    let excluded = resolve_exclude_set(node, state);
    let span = state.effective_span(node.range());
    let global_count_before = state.global_package_references.len();
    let mut reported_helper_metadata_uncertainties = HashSet::new();
    for source in resolve_dependency_identity_sources(include, node, state) {
        if dependency_excluded(&excluded, &source.identity, node, state) {
            continue;
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            let row = included_row(state, "GlobalPackageReference", &source, &exact);
            state.global_package_reference_rows.push(row);
        }
        note_inherited_helper_metadata_uncertainties(
            &source.metadata_uncertainties,
            &local_metadata,
            node,
            state,
            &mut reported_helper_metadata_uncertainties,
        );
        let metadata = source.metadata.with_overrides(&local_metadata);
        state
            .global_package_references
            .push(GlobalPackageReference {
                id: source.identity,
                version: metadata.version.into_option(),
                version_override: metadata.version_override.into_option(),
                include_assets: metadata.include_assets.into_option(),
                exclude_assets: metadata.exclude_assets.into_option(),
                private_assets: metadata.private_assets.into_option(),
                span: span.clone(),
            });
    }
    if state.global_package_references.len() > global_count_before {
        state.mark_untracked_item_list("GlobalPackageReference");
    }
}

/// A CPM item is a conservative uncertainty wherever it appears — SDK files
/// included, since SDK provenance no longer carries a blanket cause of its
/// own. The inline-CPM pass discharges the exact subset it proves applied.
fn note_cpm_item_uncertain(
    kind: PackageReferenceUncertaintyCauseKind,
    node: Node<'_, '_>,
    state: &mut State<'_>,
) {
    state.package_references_uncertain = true;
    state.record_package_reference_uncertainty(kind, node.range());
}

fn note_inherited_helper_version_uncertainties(
    uncertainties: &[HelperMetadataUncertainty],
    local_version: &MetadataValue,
    node: Node<'_, '_>,
    state: &mut State<'_>,
    reported: &mut HashSet<(HelperMetadataUncertaintyKind, String, String)>,
) {
    if local_version.is_override() {
        return;
    }
    for uncertainty in uncertainties {
        if !uncertainty.name.eq_ignore_ascii_case("Version") {
            continue;
        }
        let key = (
            uncertainty.kind.clone(),
            item_key(&uncertainty.name),
            uncertainty.value.clone(),
        );
        if !reported.insert(key) {
            continue;
        }
        match uncertainty.kind {
            HelperMetadataUncertaintyKind::UnevaluableValue => {
                state.note_package_uncertain(
                    PackageReferenceUncertaintyCauseKind::UnevaluableMetadata {
                        name: uncertainty.name.clone(),
                        value: uncertainty.value.clone(),
                    },
                    node.range(),
                );
            }
            HelperMetadataUncertaintyKind::ItemDefinitionDefault => {
                state.note_package_uncertain(
                    PackageReferenceUncertaintyCauseKind::ItemDefinitionDefault,
                    node.range(),
                );
            }
        }
    }
}

fn note_inherited_helper_metadata_uncertainties(
    uncertainties: &[HelperMetadataUncertainty],
    local_metadata: &PackageMetadata,
    node: Node<'_, '_>,
    state: &mut State<'_>,
    reported: &mut HashSet<(HelperMetadataUncertaintyKind, String, String)>,
) {
    for uncertainty in uncertainties {
        // The tables keep every metadatum; a dependency reads only these.
        if !is_package_metadata_name(&uncertainty.name) {
            continue;
        }
        if local_metadata.overrides_name(&uncertainty.name) {
            continue;
        }
        let key = (
            uncertainty.kind.clone(),
            item_key(&uncertainty.name),
            uncertainty.value.clone(),
        );
        if !reported.insert(key) {
            continue;
        }
        let cause = match &uncertainty.kind {
            HelperMetadataUncertaintyKind::UnevaluableValue => {
                PackageReferenceUncertaintyCauseKind::UnevaluableMetadata {
                    name: uncertainty.name.clone(),
                    value: uncertainty.value.clone(),
                }
            }
            HelperMetadataUncertaintyKind::ItemDefinitionDefault => {
                PackageReferenceUncertaintyCauseKind::ItemDefinitionDefault
            }
        };
        state.note_package_uncertain(cause, node.range());
    }
}

/// Capture a `<FrameworkReference Include="...">` (name only). Same
/// condition/uncertainty handling as [`walk_package_reference`].
fn walk_framework_reference(node: Node<'_, '_>, state: &mut State<'_>) {
    state.note_package_uncertain_if_condition_uses_sdk_taint(node);
    match evaluate_item_condition(node, state) {
        CondGate::Run => {}
        CondGate::Skip => return,
        CondGate::Unsupported => {
            emit_unsupported_condition(node, state);
            return;
        }
    }
    let target = attribute(node, "Include");
    let Some(target) = target.as_deref() else {
        if let Some(operation) = node
            .has_attribute("Remove")
            .then_some("Remove")
            .or_else(|| node.has_attribute("Update").then_some("Update"))
        {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnsupportedItemOperation {
                    item: "FrameworkReference".to_string(),
                    operation: operation.to_string(),
                },
                node.range(),
            );
        }
        return;
    };
    #[cfg(any(test, feature = "test-support"))]
    let exact = read_exact_metadata_quietly(node, state);
    state.note_package_uncertain_from_sdk_property_taint(target);
    let excluded = resolve_exclude_set(node, state);
    let span = state.effective_span(node.range());
    let framework_count_before = state.framework_references.len();
    for source in resolve_dependency_identity_sources(target, node, state) {
        if dependency_excluded(&excluded, &source.identity, node, state) {
            continue;
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            let row = included_row(state, "FrameworkReference", &source, &exact);
            state.framework_reference_rows.push(row);
        }
        state.framework_references.push(FrameworkReference {
            name: source.identity,
            span: span.clone(),
        });
    }
    if state.framework_references.len() > framework_count_before {
        state.mark_untracked_item_list("FrameworkReference");
    }
}

/// Every metadatum `node` declares, as an item table reads it.
#[cfg(any(test, feature = "test-support"))]
fn read_exact_metadata_quietly(node: Node<'_, '_>, state: &mut State<'_>) -> GenericItemMetadata {
    read_generic_item_metadata(node, state)
}

/// The row an `Include` of a dependency item of `item_type` adds for
/// `source`: a literal identity takes the type's definitions, a helper copy
/// carries the helper item's metadata, and the element's own metadata goes on
/// top.
#[cfg(any(test, feature = "test-support"))]
fn included_row(
    state: &State<'_>,
    item_type: &str,
    source: &DependencyIdentitySource,
    exact: &GenericItemMetadata,
) -> EvaluatedItem {
    let mut row = source.row.clone();
    if source.direct {
        row.exact_metadata = with_definitions(state, item_type, &row.exact_metadata);
    }
    row.definitions_applied = source.direct;
    row.with_metadata_applied(exact)
}

/// The identity set to remove from a package/framework reference's
/// `Include`, from its `Exclude` attribute (MSBuild item semantics —
/// `Include="A;B" Exclude="B"` yields only `A`). MSBuild matches an `Exclude`
/// as it matches a `Remove`, by normalised path and case-insensitively, so
/// `Exclude="./b"` removes `B`: the set holds [`item_spec::comparison_key`]s.
/// If the `Exclude` value carries a glob, an `@(…)`/`%(…)` reference, a
/// substitution issue, or an identity outside that key's domain — anything we
/// can't reduce to a set of keys — the package set is marked uncertain and an
/// empty set returned, so nothing is silently mis-excluded (and, crucially,
/// nothing an `Exclude` would remove is left in as an over-resolution).
fn resolve_exclude_set(node: Node<'_, '_>, state: &mut State<'_>) -> ExcludeSet {
    let raw = attribute(node, "Exclude");
    let Some(raw) = raw.as_deref() else {
        return ExcludeSet(HashSet::new());
    };
    state.note_package_uncertain_from_sdk_property_taint(raw);
    let expansion = state.expand(raw, node.range());
    let parts: Option<Vec<String>> = spec_fragments(expansion.value.ignoring_trust())
        .ok()
        .map(|fragments| fragments.map(str::to_owned).collect());
    let Some(parts) = parts.filter(|_| !expansion.had_issue()) else {
        state.note_package_uncertain(
            PackageReferenceUncertaintyCauseKind::UnsupportedExclude {
                value: raw.to_string(),
            },
            node.range(),
        );
        return ExcludeSet(HashSet::new());
    };
    if parts
        .iter()
        .any(|s| contains_glob(s) || contains_item_reference(s) || contains_metadata_reference(s))
    {
        state.note_package_uncertain(
            PackageReferenceUncertaintyCauseKind::UnsupportedExclude {
                value: raw.to_string(),
            },
            node.range(),
        );
        return ExcludeSet(HashSet::new());
    }
    // The classifications above ran on escaped text (an escaped `%2a` is a
    // literal star, not a glob); the ids themselves are a point of use, and the
    // identities they are compared against were decoded when their `Include`
    // captured them. Comparing escaped against decoded would silently retain a
    // package an `Exclude` names — a phantom dependency, the over-resolution
    // this set exists to prevent.
    let keys: Option<HashSet<String>> = parts
        .iter()
        .map(|s| item_spec::comparison_key(&fragment_identity(s), &state.entry_project_dir))
        .collect();
    match keys {
        Some(keys) => ExcludeSet(keys),
        None => {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnsupportedExclude {
                    value: raw.to_string(),
                },
                node.range(),
            );
            ExcludeSet(HashSet::new())
        }
    }
}

/// Whether a dependency item's `Exclude` removes `identity`. One it cannot
/// compare is kept, and the package set marked uncertain.
fn dependency_excluded(
    excluded: &ExcludeSet,
    identity: &str,
    node: Node<'_, '_>,
    state: &mut State<'_>,
) -> bool {
    match excluded.excludes(identity, &state.entry_project_dir) {
        Some(excluded) => excluded,
        None => {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnsupportedExclude {
                    value: identity.to_string(),
                },
                node.range(),
            );
            false
        }
    }
}

/// Read one item metadata value — a `Name="..."` attribute or a
/// `<Name>...</Name>` child element — with `$(…)` substitution applied and
/// surrounding whitespace trimmed. No path normalisation is applied: version
/// and asset-list strings are opaque to this crate.
///
/// The private return type distinguishes "absent, inherit source-item
/// metadata" from "present but empty/unresolvable, clear source-item metadata".
/// Public `PackageReference` fields still collapse both to `None`.
///
/// Child elements are evaluated like MSBuild item metadata: each same-named
/// child's `Condition` is evaluated and the *last* one whose condition holds
/// wins (metadata is last-write). A false-conditioned child is ignored; an
/// unsupported/undefined-property condition flips the package-set uncertainty
/// via the diagnostics `evaluate_condition` / `emit_unsupported_condition`
/// push.
fn read_item_metadata(node: Node<'_, '_>, name: &str, state: &mut State<'_>) -> MetadataValue {
    fn expand_trimmed(
        raw: &str,
        name: &str,
        range: Range<usize>,
        state: &mut State<'_>,
    ) -> MetadataValue {
        state.note_package_uncertain_from_sdk_property_taint(raw);
        let expansion = expand_metadata(state, raw, range.clone());
        if expansion.had_issue() {
            return MetadataValue::Clear;
        }
        // MSBuild holds the value whole, where this capture trims it in the
        // escaped domain: raw padding is a value apart from the trimmed one.
        // And MSBuild's Unix path fixup may rewrite a backslash-bearing value,
        // or not, by a probe of its working directory (#642). The test reads
        // the text alone and only declines, so the value's trust, which the
        // capture carries through `note_package_uncertain_from_sdk_property_taint`
        // above, has no say in it.
        let full = expansion.value.ignoring_trust().as_escaped();
        if full.trim() != full || path_fixup::worlds(full).is_some() {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnreadableMetadata {
                    name: name.to_string(),
                    value: full.to_string(),
                },
                range,
            );
            return MetadataValue::Clear;
        }
        let (escaped, v) = scalar_use(expansion.value.ignoring_trust());
        if escaped.is_empty() {
            return MetadataValue::Clear;
        }
        // An `@(…)`/`%(…)` reference surviving `$()` expansion means the value
        // depends on item/metadata evaluation we don't perform — MSBuild would
        // resolve it, so returning the raw expression would be *wrong*, not
        // merely partial. Drop the metadata and mark the set uncertain, exactly
        // as the `Include` id path does.
        if contains_item_reference(escaped) || contains_metadata_reference(escaped) {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnevaluableMetadata {
                    name: name.to_string(),
                    value: escaped.to_string(),
                },
                range,
            );
            return MetadataValue::Clear;
        }
        MetadataValue::Value(v)
    }
    // The attribute form is the *first* item-metadata write (no per-metadata
    // condition — the item's own `Condition` gates the whole element). Within
    // that attribute write, case-variant duplicate metadata names are still
    // last-write-wins, so expand only the last matching attribute. Child
    // elements are later writes that override it, so an attribute and a
    // same-named child together resolve to the child.
    let mut chosen = node
        .attributes()
        .rfind(|attr| attr.name().eq_ignore_ascii_case(name))
        .map_or(MetadataValue::Inherit, |attr| {
            if let Some(reading) = metadata_attribute(node, &attr) {
                expand_trimmed(&reading, name, node.range(), state)
            } else {
                // MSBuild reads the value as XML.
                state.note_package_uncertain(
                    PackageReferenceUncertaintyCauseKind::UnreadableMetadata {
                        name: name.to_string(),
                        value: attr.value().to_string(),
                    },
                    node.range(),
                );
                MetadataValue::Clear
            }
        });
    for child in node
        .children()
        .filter(Node::is_element)
        .filter(|n| n.tag_name().name().eq_ignore_ascii_case(name))
    {
        state.note_package_uncertain_if_condition_uses_sdk_taint(child);
        match evaluate_item_condition(child, state) {
            CondGate::Run => {
                // A body we cannot model (an element or processing instruction
                // — see `collect_element_text`): degrade the dependency set, and
                // clear the metadatum rather than let a prior write stand for a
                // value we don't know. Same shape as `expand_trimmed`'s
                // had-issue path.
                let Some(raw) = collect_element_text(child) else {
                    state.note_package_uncertain(
                        PackageReferenceUncertaintyCauseKind::Diagnostic(
                            DiagnosticKind::UnsupportedItemOperation {
                                operation: format!("<{name}> with an unmodellable element body"),
                            },
                        ),
                        child.range(),
                    );
                    chosen = MetadataValue::Clear;
                    continue;
                };
                // An empty (or "") last write clears the value, matching
                // last-write-wins semantics.
                chosen = if raw.is_empty() {
                    MetadataValue::Clear
                } else {
                    expand_trimmed(&raw, name, child.range(), state)
                };
            }
            CondGate::Skip => {}
            CondGate::Unsupported => emit_unsupported_condition(child, state),
        }
    }
    chosen
}

#[derive(Debug, Clone, Default)]
enum MetadataValue {
    #[default]
    Inherit,
    Clear,
    Value(String),
}

impl MetadataValue {
    fn from_captured(value: Option<String>) -> Self {
        match value {
            Some(value) if value.is_empty() => Self::Clear,
            Some(value) => Self::Value(value),
            None => Self::Inherit,
        }
    }

    fn with_override(&self, override_value: &Self) -> Self {
        match override_value {
            Self::Inherit => self.clone(),
            Self::Clear | Self::Value(_) => override_value.clone(),
        }
    }

    fn has_value(&self) -> bool {
        matches!(self, Self::Value(_))
    }

    fn is_override(&self) -> bool {
        !matches!(self, Self::Inherit)
    }

    fn into_option(self) -> Option<String> {
        match self {
            Self::Value(value) => Some(value),
            Self::Inherit | Self::Clear => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct PackageMetadata {
    version: MetadataValue,
    version_override: MetadataValue,
    include_assets: MetadataValue,
    exclude_assets: MetadataValue,
    private_assets: MetadataValue,
}

impl PackageMetadata {
    fn from_item(item: &EvaluatedItem) -> Self {
        Self {
            version: MetadataValue::from_captured(item.metadata("Version")),
            version_override: MetadataValue::from_captured(item.metadata("VersionOverride")),
            include_assets: MetadataValue::from_captured(item.metadata("IncludeAssets")),
            exclude_assets: MetadataValue::from_captured(item.metadata("ExcludeAssets")),
            private_assets: MetadataValue::from_captured(item.metadata("PrivateAssets")),
        }
    }

    fn with_overrides(&self, overrides: &PackageMetadata) -> Self {
        Self {
            version: self.version.with_override(&overrides.version),
            version_override: self
                .version_override
                .with_override(&overrides.version_override),
            include_assets: self.include_assets.with_override(&overrides.include_assets),
            exclude_assets: self.exclude_assets.with_override(&overrides.exclude_assets),
            private_assets: self.private_assets.with_override(&overrides.private_assets),
        }
    }

    fn overrides_name(&self, name: &str) -> bool {
        match name.to_ascii_lowercase().as_str() {
            "version" => self.version.is_override(),
            "versionoverride" => self.version_override.is_override(),
            "includeassets" => self.include_assets.is_override(),
            "excludeassets" => self.exclude_assets.is_override(),
            "privateassets" => self.private_assets.is_override(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct DependencyIdentitySource {
    identity: String,
    metadata: PackageMetadata,
    metadata_uncertainties: Vec<HelperMetadataUncertainty>,
    /// The item as an item table reads it: a helper item copied whole, or a
    /// bare literal identity.
    #[cfg(any(test, feature = "test-support"))]
    row: EvaluatedItem,
    /// Whether the item is declared here (a literal identity), and so takes
    /// its type's definitions, rather than copied from a helper.
    #[cfg(any(test, feature = "test-support"))]
    direct: bool,
}

fn read_package_metadata(node: Node<'_, '_>, state: &mut State<'_>) -> PackageMetadata {
    PackageMetadata {
        version: read_item_metadata(node, "Version", state),
        version_override: read_item_metadata(node, "VersionOverride", state),
        include_assets: read_item_metadata(node, "IncludeAssets", state),
        exclude_assets: read_item_metadata(node, "ExcludeAssets", state),
        private_assets: read_item_metadata(node, "PrivateAssets", state),
    }
}

fn resolve_dependency_identity_sources(
    raw: &str,
    node: Node<'_, '_>,
    state: &mut State<'_>,
) -> Vec<DependencyIdentitySource> {
    let expansion = state.expand(raw, node.range());
    if expansion.had_issue() {
        state.note_package_uncertain(
            PackageReferenceUncertaintyCauseKind::UnevaluableIdentity {
                value: raw.to_string(),
            },
            node.range(),
        );
        return Vec::new();
    }

    let mut resolved = Vec::new();
    let Ok(fragments) = spec_fragments(expansion.value.ignoring_trust()) else {
        state.note_package_uncertain(
            PackageReferenceUncertaintyCauseKind::UnevaluableIdentity {
                value: raw.to_string(),
            },
            node.range(),
        );
        return Vec::new();
    };
    for entry in fragments {
        if let Some(item_type) = exact_item_list_reference(entry) {
            let key = item_key(item_type);
            // A type this crate captures in its own bucket has no item table
            // here: the copy would read it as empty, whatever its bucket holds
            // and however certain that is.
            let bucketed = modelled_item_kind_for_name(item_type).is_some()
                || package_item_kind_for_name(item_type).is_some();
            if bucketed
                || state.tainted_item_lists.contains(&key)
                || state.untracked_item_lists.contains(&key)
            {
                state.note_package_uncertain(
                    PackageReferenceUncertaintyCauseKind::UnevaluableIdentity {
                        value: entry.to_string(),
                    },
                    node.range(),
                );
            }
            let items = state.evaluated_items.get(&key).cloned().unwrap_or_default();
            for item in items {
                note_identity_outside_package_id_shape(&item.identity, node, state);
                let metadata = PackageMetadata::from_item(&item);
                let mut metadata_uncertainties = item.metadata_uncertainties.clone();
                // A package metadatum whose trimmed reading is not MSBuild's
                // value is uncertain for the copy, though the item table reads
                // it exactly. In name order, so the causes they record are too.
                let mut unreadable: Vec<&String> = item
                    .metadata
                    .iter()
                    .filter(|(_, value)| value.is_none())
                    .map(|(name, _)| name)
                    .collect();
                unreadable.sort();
                metadata_uncertainties.extend(
                    unreadable
                        .into_iter()
                        .map(|name| HelperMetadataUncertainty::new(name, "")),
                );
                metadata_uncertainties.extend(helper_item_definition_default_uncertainties(
                    &key, &item, state,
                ));
                #[cfg(any(test, feature = "test-support"))]
                let mut row = item.clone();
                #[cfg(any(test, feature = "test-support"))]
                {
                    row.metadata_uncertainties = metadata_uncertainties.clone();
                }
                resolved.push(DependencyIdentitySource {
                    identity: item.identity,
                    metadata,
                    metadata_uncertainties,
                    #[cfg(any(test, feature = "test-support"))]
                    row,
                    #[cfg(any(test, feature = "test-support"))]
                    direct: false,
                });
            }
            continue;
        }

        // An `@(...)`/`%(...)` reference surviving expansion means the identity
        // set depends on item/metadata evaluation we don't evaluate. Exact
        // item-list references were handled above; transforms, item functions,
        // and concatenated item refs remain unsupported.
        if contains_item_reference(entry) || contains_metadata_reference(entry) {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnevaluableIdentity {
                    value: entry.to_string(),
                },
                node.range(),
            );
            continue;
        }
        // MSBuild applies filesystem glob semantics to *any* item's `Include`,
        // so a wildcard id (`NoSuch*`) resolves to the matching files — for a
        // dependency identity, usually nothing. We don't glob the filesystem for
        // package/framework ids, so a literal capture would be wrong.
        if contains_glob(entry) {
            state.note_package_uncertain(
                PackageReferenceUncertaintyCauseKind::UnsupportedGlob {
                    pattern: entry.to_string(),
                },
                node.range(),
            );
            continue;
        }
        // The reference and glob classifications above ran on escaped text (an
        // escaped `%2a` is a literal star, not a wildcard); the identity itself
        // is a point of use, so it decodes here. `Include="Foo%2eBar"` is the
        // package `Foo.Bar`, which is also what an `Update`/`Remove` naming it
        // either way must compare against.
        let identity = fragment_identity(entry);
        note_identity_outside_package_id_shape(&identity, node, state);
        resolved.push(DependencyIdentitySource {
            #[cfg(any(test, feature = "test-support"))]
            row: EvaluatedItem::bare(&identity, Some(entry)),
            #[cfg(any(test, feature = "test-support"))]
            direct: true,
            identity,
            metadata: PackageMetadata::default(),
            metadata_uncertainties: Vec::new(),
        });
    }
    resolved
}

/// Mark the dependency set uncertain for an identity outside a package id's
/// shape ([`is_package_id_shape`]): MSBuild may read it apart from its text
/// (its Unix path fixup may rewrite `\tmp\foo` to `/tmp/foo`), and no NuGet
/// package or framework is named so (#642).
fn note_identity_outside_package_id_shape(
    identity: &str,
    node: Node<'_, '_>,
    state: &mut State<'_>,
) {
    if !is_package_id_shape(identity) {
        state.note_package_uncertain(
            PackageReferenceUncertaintyCauseKind::UnevaluableIdentity {
                value: identity.to_string(),
            },
            node.range(),
        );
    }
}

pub(super) fn helper_item_definition_default_uncertainties(
    item_type_key: &str,
    item: &EvaluatedItem,
    state: &State<'_>,
) -> Vec<HelperMetadataUncertainty> {
    let Some(defaults) = state.helper_item_definition_defaults.get(item_type_key) else {
        return Vec::new();
    };
    let mut result: Vec<_> = defaults
        .values()
        .filter(|uncertainty| !helper_item_has_package_metadata_name(item, &uncertainty.name))
        .cloned()
        .collect();
    result.sort_by_key(|uncertainty| item_key(&uncertainty.name));
    result
}

fn helper_item_has_package_metadata_name(item: &EvaluatedItem, name: &str) -> bool {
    let key = item_key(name);
    item.metadata.contains_key(&key)
        || item
            .metadata_uncertainties
            .iter()
            .any(|uncertainty| item_key(&uncertainty.name) == key)
}

#[derive(Debug, Clone, Default)]
struct GenericItemMetadata {
    /// Package metadata names, trimmed or `None` where that is not MSBuild's
    /// value; see [`EvaluatedItem`]'s `metadata`.
    values: HashMap<String, Option<String>>,
    /// Every name, exact; see [`EvaluatedItem`]'s `exact_metadata`.
    exact: HashMap<String, Option<String>>,
    uncertainties: Vec<HelperMetadataUncertainty>,
}

impl EvaluatedItem {
    /// An item of `identity`, spelt `escaped` where that is known, and no
    /// metadata, all of it known.
    #[cfg(any(test, feature = "test-support"))]
    fn bare(identity: &str, escaped: Option<&str>) -> EvaluatedItem {
        EvaluatedItem {
            identity: identity.to_owned(),
            escaped_identity: escaped.map(str::to_owned),
            metadata: HashMap::new(),
            exact_metadata: HashMap::new(),
            metadata_uncertainties: Vec::new(),
            metadata_complete: true,
            definitions_applied: false,
        }
    }

    /// This item as an `Update` matching it leaves it: each metadatum the
    /// `Update` sets or leaves uncertain replaces this item's. (Identity and
    /// every other metadatum stay.)
    #[cfg(any(test, feature = "test-support"))]
    fn updated_by(&mut self, update: &EvaluatedItem) {
        let written: HashSet<String> = update
            .exact_metadata
            .keys()
            .cloned()
            .chain(
                update
                    .metadata_uncertainties
                    .iter()
                    .map(|u| item_key(&u.name)),
            )
            .collect();
        self.metadata_uncertainties
            .retain(|u| !written.contains(&item_key(&u.name)));
        self.metadata_uncertainties
            .extend(update.metadata_uncertainties.iter().cloned());
        for (name, value) in &update.exact_metadata {
            self.exact_metadata.insert(name.clone(), value.clone());
        }
        for uncertainty in &update.metadata_uncertainties {
            self.exact_metadata.remove(&item_key(&uncertainty.name));
        }
    }

    /// This item copied by an `Include="@(…)"` whose element declares
    /// `metadata`: the element's values win, and a metadatum the element sets
    /// or leaves uncertain replaces whatever the source carried for it.
    fn with_metadata_applied(mut self, metadata: &GenericItemMetadata) -> EvaluatedItem {
        let element_names: HashSet<String> = metadata
            .exact
            .keys()
            .cloned()
            .chain(metadata.uncertainties.iter().map(|u| item_key(&u.name)))
            .collect();
        self.metadata_uncertainties
            .retain(|uncertainty| !element_names.contains(&item_key(&uncertainty.name)));
        self.metadata_uncertainties
            .extend(metadata.uncertainties.iter().cloned());
        for (name, value) in &metadata.values {
            self.metadata.insert(name.clone(), value.clone());
        }
        #[cfg(any(test, feature = "test-support"))]
        for (name, value) in &metadata.exact {
            self.exact_metadata.insert(name.clone(), value.clone());
        }
        for uncertainty in &metadata.uncertainties {
            self.metadata.remove(&item_key(&uncertainty.name));
            #[cfg(any(test, feature = "test-support"))]
            self.exact_metadata.remove(&item_key(&uncertainty.name));
        }
        self
    }
}

#[derive(Default)]
struct GenericItemMetadataBuilder {
    values: HashMap<String, Option<String>>,
    exact: HashMap<String, Option<String>>,
    uncertainties: HashMap<String, HelperMetadataUncertainty>,
}

impl GenericItemMetadataBuilder {
    fn finish(self) -> GenericItemMetadata {
        let mut uncertainties: Vec<_> = self.uncertainties.into_values().collect();
        uncertainties.sort_by(|left, right| left.name.cmp(&right.name));
        GenericItemMetadata {
            values: self.values,
            exact: self.exact,
            uncertainties,
        }
    }
}

/// Every metadatum `node` declares, as attributes and as child elements.
fn read_generic_item_metadata(node: Node<'_, '_>, state: &mut State<'_>) -> GenericItemMetadata {
    let mut metadata = GenericItemMetadataBuilder::default();
    for attr in node.attributes() {
        if is_item_metadata_attribute(attr.name()) {
            // A value MSBuild reads as XML is held inexact, read as roxmltree
            // reads it.
            let reading = metadata_attribute(node, &attr);
            set_generic_metadata_value(
                attr.name(),
                reading.as_deref().unwrap_or(attr.value()),
                false,
                reading.is_some(),
                state,
                &mut metadata,
            );
        }
    }
    for child in node.children().filter(Node::is_element) {
        let name = child.tag_name().name();
        read_generic_metadata_child(child, name, state, &mut metadata);
    }
    metadata.finish()
}

/// Whether `attr`'s value is its source text verbatim, free of what XML
/// attribute-value normalisation and entity decoding touch (a tab, a line
/// break, a `&`). Only then is the value roxmltree hands back the one MSBuild
/// evaluates: it reads such spellings otherwise (a literal tab survives; an
/// encoded CDATA section is decoded). Read only by the target executor.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn attribute_is_plain(node: Node<'_, '_>, attr: &roxmltree::Attribute<'_, '_>) -> bool {
    crate::document::attribute_source(node, attr) == attr.value()
        && !attr.value().contains(['\t', '\n', '\r', '&'])
}

/// A metadatum written as the attribute `attr` of `node`, as MSBuild reads
/// it: the attribute as MSBuild reads any ([`crate::document::attribute`]: a
/// tab or line break kept, an entity decoded), which MSBuild then stores as
/// the metadatum's element content and reads back
/// (`Utilities.SetXmlNodeInnerContents`, `GetXmlNodeInnerContents`). Without
/// a `<` that round trip leaves the value as it is (probed: tabs, CR, LF,
/// CRLF, `&amp;`, padding and whitespace alone all survive). With one,
/// MSBuild parses the value as XML where it is well formed, keeping its
/// whitespace, and reads the children back as it reads any body: so
/// `&lt;![CDATA[a]]&gt;` reads as `a`, ` &lt;!--c--&gt; y` as `"  y"`, and
/// `x&lt;![CDATA[a]]&gt;` as `x<![CDATA[a]]>`. A value whose parse this crate
/// does not model ([`crate::document::fragment_content`]) is `None`.
pub(super) fn metadata_attribute<'a>(
    node: Node<'a, '_>,
    attr: &roxmltree::Attribute<'a, '_>,
) -> Option<std::borrow::Cow<'a, str>> {
    let value = crate::document::attribute_value(node, attr);
    if !value.contains('<') {
        return Some(value);
    }
    let children = crate::document::fragment_content(&value)?;
    crate::document::inner_contents(&children).map(std::borrow::Cow::Owned)
}

fn read_generic_metadata_child(
    child: Node<'_, '_>,
    name: &str,
    state: &mut State<'_>,
    metadata: &mut GenericItemMetadataBuilder,
) {
    let (gate, condition_tainted) = evaluate_item_condition_silent_with_sdk_taint(child, state);
    match gate {
        CondGate::Run => {
            // An unmodellable body (an element or processing instruction —
            // see `collect_element_text`) drops the metadatum and marks it
            // uncertain, exactly like an expansion we couldn't evaluate. Any
            // other body is read as MSBuild reads it.
            match collect_element_text(child) {
                Some(raw) => {
                    set_generic_metadata_value(name, &raw, condition_tainted, true, state, metadata)
                }
                None => {
                    metadata.values.remove(&item_key(name));
                    mark_generic_metadata_uncertain(name, "", &mut metadata.uncertainties);
                }
            }
        }
        CondGate::Skip | CondGate::Unsupported => {
            if condition_tainted {
                let raw = collect_element_text(child).unwrap_or_default();
                mark_generic_metadata_uncertain(name, &raw, &mut metadata.uncertainties);
            }
        }
    }
}

fn set_generic_metadata_value(
    name: &str,
    raw: &str,
    condition_tainted: bool,
    read_exact: bool,
    state: &mut State<'_>,
    metadata: &mut GenericItemMetadataBuilder,
) {
    let key = item_key(name);
    let metadata_tainted = condition_tainted || state.raw_uses_sdk_package_taint(raw);
    let package = is_package_metadata_name(name);
    let forget = |metadata: &mut GenericItemMetadataBuilder, value: &str| {
        metadata.values.remove(&key);
        metadata.exact.remove(&key);
        mark_generic_metadata_uncertain(name, value, &mut metadata.uncertainties);
    };
    let (normalised, exact, rewritable) = if raw.is_empty() {
        (String::new(), String::new(), false)
    } else {
        let expansion = expand_metadata_silent(raw, state);
        if expansion.had_issue() {
            forget(metadata, raw);
            return;
        }
        let full = expansion.value.ignoring_trust().as_escaped();
        if contains_item_reference(full) || contains_metadata_reference(full) {
            forget(metadata, scalar_use(expansion.value.ignoring_trust()).0);
            return;
        }
        // The dependency capture reads the value trimmed in the escaped domain;
        // MSBuild's item table holds it whole. MSBuild's Unix path fixup may
        // rewrite a backslash-bearing value, or not, by a probe of its working
        // directory; it decides on the escaped value, so `%24(` is no `$(`.
        (
            scalar_use(expansion.value.ignoring_trust()).1,
            escaping::unescape(full),
            path_fixup::worlds(full).is_some(),
        )
    };
    let exact = (read_exact && !rewritable).then_some(exact);
    // The dependency capture reads a copied item's package metadata from
    // `values`, trimmed. Where that is not MSBuild's value (padding, a value
    // its path fixup may rewrite, an attribute it parses as XML), it holds
    // `None`, which a copy's capture reads as uncertain (#642).
    if package {
        let readable = exact.as_deref() == Some(normalised.as_str());
        metadata
            .values
            .insert(key.clone(), readable.then_some(normalised));
    }
    metadata.exact.insert(key.clone(), exact);
    if metadata_tainted {
        mark_generic_metadata_uncertain(name, raw, &mut metadata.uncertainties);
    } else {
        metadata.uncertainties.remove(&key);
    }
}

fn mark_generic_metadata_uncertain(
    name: &str,
    value: &str,
    uncertainties: &mut HashMap<String, HelperMetadataUncertainty>,
) {
    uncertainties.insert(item_key(name), HelperMetadataUncertainty::new(name, value));
}

fn evaluate_item_condition_silent(node: Node<'_, '_>, state: &State<'_>) -> (CondGate, bool) {
    let cond = attribute(node, "Condition");
    let Some(cond) = cond.as_deref() else {
        return (CondGate::Run, false);
    };
    let eval = if state.follow_imports {
        let exists = |path: &str| condition_exists(state.observer, path, &state.entry_project_dir);
        condition::evaluate_at(
            cond,
            &state.lookup,
            Some(condition::Probes {
                exists: &exists,
                observer: state.observer,
            }),
            state.condition_site(),
        )
    } else {
        condition::evaluate_at(cond, &state.lookup, None, state.condition_site())
    };
    let tainted =
        matches!(
            eval.outcome,
            condition::Outcome::Illegal | condition::Outcome::Unsupported
        ) || !state.condition_is_decided_exactly(cond, Some(&state.entry_project_dir), &|name| {
            state.undefined_read_is_exact(name)
        });
    let gate = match eval.outcome {
        condition::Outcome::True => CondGate::Run,
        condition::Outcome::False => CondGate::Skip,
        // An illegal condition is judged as a rejection, group by group
        // ([`rejection::judge_deferred`]); here it gates as an unmodelled one.
        condition::Outcome::Illegal | condition::Outcome::Unsupported => CondGate::Unsupported,
    };
    (gate, tainted)
}

fn evaluate_item_condition_silent_with_sdk_taint(
    node: Node<'_, '_>,
    state: &State<'_>,
) -> (CondGate, bool) {
    let (gate, condition_tainted) = evaluate_item_condition_silent(node, state);
    let sdk_tainted = attribute(node, "Condition")
        .as_deref()
        .is_some_and(|condition| {
            state
                .condition_trust(condition, None)
                .sdk_package()
                .is_some()
        });
    (gate, condition_tainted || sdk_tainted)
}

/// Expand `raw`, the value of an item's metadatum, reporting as
/// [`State::expand`] does. MSBuild expands a metadatum's own metadata
/// references first, so a property function reading one is handed the
/// metadatum's value, not the reference the walk's expansion leaves it
/// ([`properties::expressions_reading_metadata`]): an unsupported expression.
/// An operation (`Include`, `Exclude`, `Remove`, `Update`) is no such text:
/// MSBuild expands its properties first and reads a metadata reference left
/// in it as written (`Include="$([System.String]::Copy('%(M)'))"` names
/// `%(M)`; probed, `msbuild-condition-oracle`, SDK 10.0.401), as the walk
/// does.
fn expand_metadata(state: &mut State<'_>, raw: &str, span: Range<usize>) -> Expansion {
    let before = state.diagnostics.len();
    let mut expansion = state.expand(raw, span.clone());
    for expression in properties::expressions_reading_metadata(raw) {
        expansion.had_unsupported = true;
        // The expansion reports one it did not model already.
        let reported = state.diagnostics[before..].iter().any(|diagnostic| {
            matches!(
                &diagnostic.kind,
                DiagnosticKind::UnsupportedPropertyExpression { expression: seen }
                    if seen == expression
            )
        });
        if reported {
            continue;
        }
        state.push(
            DiagnosticKind::UnsupportedPropertyExpression {
                expression: expression.to_owned(),
            },
            span.clone(),
        );
    }
    expansion
}

/// [`expand_silent`] of a metadatum's value: a property function reading
/// item metadata is unsupported, as in [`expand_metadata`].
fn expand_metadata_silent(raw: &str, state: &State<'_>) -> Expansion {
    let mut expansion = expand_silent(raw, state);
    if !properties::expressions_reading_metadata(raw).is_empty() {
        expansion.had_unsupported = true;
    }
    expansion
}

pub(super) fn expand_silent(raw: &str, state: &State<'_>) -> Expansion {
    expand_silent_probing(raw, state, state.follow_imports)
}

/// [`expand_silent`], with the file system's functions evaluated only where
/// `file_system` says; without it they are unsupported, and the expansion
/// has an issue.
fn expand_silent_probing(raw: &str, state: &State<'_>, file_system: bool) -> Expansion {
    crate::cost::count(|costs| costs.silent_expansions += 1);
    let (value, issues) = if file_system {
        properties::substitute_with_fs(raw, &state.lookup, state.observer)
    } else {
        properties::substitute(raw, &state.lookup)
    };
    let mut had_undefined = false;
    let mut had_unsupported = false;
    let throws = super::rejection::throws_in(&issues);
    let mut unpinned_root = None;
    for issue in issues {
        match issue {
            Issue::Undefined { name } => {
                // Exact undefined reads substitute to exactly the ""
                // MSBuild uses — not a divergence (C.2b), so no flag.
                if state.undefined_read_is_exact(&name) {
                    continue;
                }
                had_undefined = true;
                if unpinned_root.is_none() {
                    unpinned_root = Some(state.root_for_undefined_read(&name));
                }
            }
            Issue::Unsupported { .. }
            | Issue::ReturnsBoolean { .. }
            | Issue::ReturnsValue { .. }
            | Issue::Throws { .. }
            | Issue::PathAdjustmentUndecided { .. } => {
                had_unsupported = true;
            }
        }
    }
    // Silent expansion still reports (via flags, not diagnostics) a read of
    // an unpinned property: the produced value inherits the same divergence
    // risk as a direct undefined reference, and callers' existing
    // had-issue handling is exactly the treatment that risk needs.
    if let Some(root) = state.unpinned_root_for_raw(raw) {
        had_undefined = true;
        if unpinned_root.is_none() {
            unpinned_root = Some(root);
        }
    }
    state.assert_scan_holds_the_reads(raw, value.trust(), unpinned_root.as_ref(), had_unsupported);
    Expansion {
        value,
        had_undefined,
        had_unsupported,
        unpinned_root,
        throws,
    }
}

fn exact_item_list_reference(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("@(")?.strip_suffix(')')?.trim();
    if is_item_type_name(inner) {
        Some(inner)
    } else {
        None
    }
}

fn is_item_type_name(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_ascii_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c == '-' || c.is_ascii_alphanumeric())
}

fn is_item_metadata_attribute(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "condition"
            | "exclude"
            | "include"
            | "keepduplicates"
            | "keepmetadata"
            | "label"
            | "matchonmetadata"
            | "matchonmetadataoptions"
            | "remove"
            | "removemetadata"
            | "update"
    )
}

pub(super) fn item_key(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Handle one item element when a [`GlobResolver`] is present.
///
/// Splits the (already `$(...)`-expanded) `Include` into fragments,
/// diagnosing-and-stripping `@()`/`%()` references (the resolver only
/// deals in path fragments). A pure-literal include with no `Exclude`
/// keeps the literal fast path; otherwise the surviving fragments and
/// the split excludes are handed to the resolver and its output is
/// spliced verbatim, each path as an item of `kind`. An unresolved
/// `@()`/`%()` in the exclude list means we cannot know what to remove,
/// so the whole element is skipped rather than risk over-inclusion.
fn route_item_through_resolver(
    node: Node<'_, '_>,
    kind: ItemKind,
    placement: ItemPlacement,
    include_value: &Escaped,
    metadata: &ItemMetadata,
    resolver: &GlobResolver<'_>,
    state: &mut State<'_>,
) {
    let mut include_specs: Vec<&str> = Vec::new();
    let Ok(fragments) = spec_fragments(include_value) else {
        return decline_spanning_spec(node, include_value.as_escaped(), state);
    };
    for entry in fragments {
        if contains_item_reference(entry) {
            state.push(
                DiagnosticKind::UnresolvedItemReference {
                    reference: entry.to_string(),
                },
                node.range(),
            );
            continue;
        }
        if contains_metadata_reference(entry) {
            state.push(
                DiagnosticKind::UnresolvedMetadataReference {
                    reference: entry.to_string(),
                },
                node.range(),
            );
            continue;
        }
        include_specs.push(entry);
    }
    let any_glob = include_specs
        .iter()
        .any(|s| escaping::filespec_has_wildcards(s));
    let exclude_attr = attribute(node, "Exclude");
    // A pure-literal include with no Exclude can't gain anything from the
    // resolver — keep the literal fast path (same items, no IO).
    if !any_glob && exclude_attr.is_none() {
        for entry in include_specs {
            push_include_entry(node, kind, placement, entry, metadata, state);
        }
        return;
    }
    let mut excludes: Vec<SpecFragment> = Vec::new();
    if let Some(raw) = exclude_attr.as_deref() {
        // The Exclude VALUE's trust was checked with the Include's
        // ([`reads_a_doubted_name`]); the best-effort
        // exclusion below applies whatever we did expand.
        let expansion = state.expand(raw, node.range());
        if expansion.had_issue() {
            return;
        }
        let Ok(fragments) = spec_fragments(expansion.value.ignoring_trust()) else {
            return decline_spanning_spec(
                node,
                expansion.value.ignoring_trust().as_escaped(),
                state,
            );
        };
        for entry in fragments {
            if contains_item_reference(entry) {
                state.push(
                    DiagnosticKind::UnresolvedItemReference {
                        reference: entry.to_string(),
                    },
                    node.range(),
                );
                return;
            }
            if contains_metadata_reference(entry) {
                state.push(
                    DiagnosticKind::UnresolvedMetadataReference {
                        reference: entry.to_string(),
                    },
                    node.range(),
                );
                return;
            }
            excludes.push(SpecFragment::from_split(entry));
        }
    }
    // The fragments cross the seam still split and still escaped: the
    // resolver classifies each on its escaped text and decodes it at its own
    // point of use, so nothing it does can re-split an escaped `%3b` or turn
    // an escaped `%2a` into a wildcard.
    let include: Vec<SpecFragment> = include_specs
        .iter()
        .map(|entry| SpecFragment::from_split(entry))
        .collect();
    // Scope the request so its immutable borrow of `state` ends before we
    // mutably push the results.
    let matched = {
        let request = GlobRequest {
            base_dir: &state.entry_project_dir,
            include: &include,
            excludes: &excludes,
            observer: state.observer,
        };
        resolver(&request)
    };
    let matched = match matched {
        Ok(matched) => matched,
        Err(reason) => {
            // Nothing is spliced, and the list is missing whatever MSBuild
            // expands here. `push` marks the Compile set uncertain in a
            // Compile context; a reference list is marked by hand, since a
            // dropped `<ProjectReference>` glob is a missing edge.
            //
            // Not claimed: that this is the weakest sound verdict. A dropped
            // glob only omits edges, so publishing the list incomplete
            // (keeping its other edges) would do; uncertain drops them all
            // (#1184).
            if kind == ItemKind::ProjectReference {
                state.project_references_uncertain = true;
            }
            state.push(
                DiagnosticKind::GlobDeclined {
                    include: include_specs.join(";"),
                    reason,
                },
                node.range(),
            );
            return;
        }
    };
    let span = state.effective_span(node.range());
    for path in matched {
        push_resolved_item(
            state,
            placement,
            ResolvedItem {
                kind,
                include: path,
                reference_output_assembly: metadata.reference_output_assembly.clone(),
                exclude_assets: metadata.exclude_assets.clone(),
                include_assets: metadata.include_assets.clone(),
                private_assets: metadata.private_assets.clone(),
                unmodelled_reference_metadata: metadata.unmodelled_reference_metadata,
                span: span.clone(),
            },
            // The resolver hands back paths, not the relative spelling MSBuild
            // derives from a glob match.
            None,
        );
    }
}

/// `entry` is an **escaped** fragment: the glob classification below has to run
/// before decoding (an escaped `%2a` is a literal star in a filename, not a
/// wildcard — decoding first turns data into syntax), so the decode happens here,
/// once, after the scan. A fragment with an escaped wildcard beside a live one
/// is literal too ([`escaping::filespec_has_wildcards`]): `a%2a*.fs` is the
/// one item `a**.fs`.
fn push_include_entry(
    node: Node<'_, '_>,
    kind: ItemKind,
    placement: ItemPlacement,
    entry: &str,
    metadata: &ItemMetadata,
    state: &mut State<'_>,
) {
    if escaping::filespec_has_wildcards(entry) {
        state.push(
            DiagnosticKind::UnsupportedGlob {
                pattern: entry.to_string(),
            },
            node.range(),
        );
        return;
    }
    if contains_item_reference(entry) {
        state.push(
            DiagnosticKind::UnresolvedItemReference {
                reference: entry.to_string(),
            },
            node.range(),
        );
        return;
    }
    if contains_metadata_reference(entry) {
        state.push(
            DiagnosticKind::UnresolvedMetadataReference {
                reference: entry.to_string(),
            },
            node.range(),
        );
        return;
    }
    // MSBuild Include paths are platform-independent; backslashes are
    // legal separators even on POSIX. Normalise so PathBuf::join produces
    // a well-formed path on either OS. Resolve relative includes
    // against the *entry* project's directory, not the importing
    // file's: an unqualified `<Compile Include="Generated.fs" />`
    // appearing in an imported `.props`/`.targets` file is resolved
    // by MSBuild relative to `$(MSBuildProjectDirectory)`.
    // The scans above ran on escaped text; the identity is a point of use.
    let identity = fragment_identity(entry);
    // A reference declared directly takes its type's definitions beneath its
    // own metadata.
    #[cfg(any(test, feature = "test-support"))]
    let row = metadata.row.as_ref().map(|exact| {
        let mut row = EvaluatedItem::bare(&identity, Some(entry));
        row.exact_metadata = with_definitions(state, "ProjectReference", &row.exact_metadata);
        row.definitions_applied = true;
        row.with_metadata_applied(exact)
    });
    let normalised = identity.replace('\\', "/");
    let path = state.entry_project_dir.join(normalised);
    let span = state.effective_span(node.range());
    push_resolved_item(
        state,
        placement,
        ResolvedItem {
            kind,
            include: path,
            reference_output_assembly: metadata.reference_output_assembly.clone(),
            exclude_assets: metadata.exclude_assets.clone(),
            include_assets: metadata.include_assets.clone(),
            private_assets: metadata.private_assets.clone(),
            unmodelled_reference_metadata: metadata.unmodelled_reference_metadata,
            span,
        },
        Some(identity),
    );
    #[cfg(any(test, feature = "test-support"))]
    if let Some(pushed) = bucket_for_placement(state, placement).last_mut() {
        pushed.row = row;
    }
}

fn bucket_for_placement<'s, 'r>(
    state: &'s mut State<'r>,
    placement: ItemPlacement,
) -> &'s mut Vec<OrderedResolvedItem> {
    match placement {
        ItemPlacement::Compile(effect) => bucket_for_compile_effect(state, effect),
        ItemPlacement::ProjectReference => &mut state.project_references,
    }
}

fn bucket_for_compile_effect<'s, 'r>(
    state: &'s mut State<'r>,
    effect: CompileOrderEffect,
) -> &'s mut Vec<OrderedResolvedItem> {
    match effect {
        CompileOrderEffect::Slot(CompileOrderSlot::CompileFirst) => &mut state.compile_first,
        CompileOrderEffect::Slot(CompileOrderSlot::ExplicitCompileBefore) => {
            &mut state.explicit_compile_before
        }
        CompileOrderEffect::Slot(CompileOrderSlot::CompileBefore) => &mut state.compile_before,
        CompileOrderEffect::Slot(CompileOrderSlot::Compile) => &mut state.compile_main,
        CompileOrderEffect::Slot(CompileOrderSlot::CompileAfter) => &mut state.compile_after,
        CompileOrderEffect::Slot(CompileOrderSlot::ExplicitCompileAfter) => {
            &mut state.explicit_compile_after
        }
        CompileOrderEffect::Slot(CompileOrderSlot::CompileLast) => &mut state.compile_last,
        CompileOrderEffect::Excluded => &mut state.compile_excluded,
    }
}

fn push_resolved_item(
    state: &mut State<'_>,
    placement: ItemPlacement,
    item: ResolvedItem,
    identity: Option<String>,
) {
    if item.kind == ItemKind::Compile {
        let include = item.include.to_string_lossy();
        // For the `Update`s judged without the batch
        // (`resolve_compile_update_targets`).
        if item_spec::key_is_version_dependent(&include) {
            state.version_dependent_compile_included = true;
        }
        // For the `Update`s the batch proves strand nothing: the identity as
        // MSBuild records it, which a key is computed from, or for an item a
        // glob splices in, its path behind the project directory.
        let relative;
        let spelled: &str = match &identity {
            Some(identity) => identity,
            None => {
                relative = item
                    .include
                    .strip_prefix(&state.entry_project_dir)
                    .unwrap_or(&item.include)
                    .to_string_lossy();
                &relative
            }
        };
        note_included_key("Compile", spelled, state);
    }
    let order = state.next_item_order;
    state.next_item_order += 1;
    bucket_for_placement(state, placement).push(OrderedResolvedItem {
        order,
        item,
        identity,
        #[cfg(any(test, feature = "test-support"))]
        row: None,
    });
}

fn evaluate_item_condition(node: Node<'_, '_>, state: &mut State<'_>) -> CondGate {
    // MSBuild evaluates item conditions (`ItemGroup`, item elements, and item
    // metadata) relative to the entry project directory, even when the item was
    // declared in an imported props/targets file. Import and `PropertyGroup`
    // conditions keep using the file currently being walked.
    let base_dir = state.entry_project_dir.clone();
    evaluate_condition(node, &base_dir, state)
}

/// Whether an `<ItemGroup>` has at least one Compile-flavoured child
/// (`<Compile>` / `<CompileBefore>` / `<CompileAfter>`) that can change the
/// source set and can run — the trigger for treating the group's own condition
/// as Compile-affecting. Inside the SDK tree "can run" is
/// [`sdk_compile_operation_may_run`]: the group's gate decides those children's
/// inclusion, so it is Compile-affecting exactly when one of them is.
fn item_group_has_compile_child_that_may_run(node: Node<'_, '_>, state: &State<'_>) -> bool {
    node.children().filter(Node::is_element).any(|child| {
        compile_child_can_change_source_set(child) && sdk_compile_operation_may_run(child, state)
    })
}

/// Whether a Compile-flavoured operation must be treated as deciding the
/// source set.
///
/// Outside the SDK tree, always. Inside it, unless the operation's own gate is
/// a *clean* false — one that reads only exactly-known properties and decides
/// against the final property table, so the operation runs in no build. The
/// SDK's default-item machinery is full of such operations
/// (`<Compile Include="**/*.fs" Condition="'$(EnableDefaultCompileItems)' ==
/// 'true'"/>`, which F#'s props default off), and their enclosing groups are
/// gated on properties we cannot always pin; once the operation itself is
/// provably dead, that uncertainty decides nothing.
///
/// Every other SDK operation is honoured exactly like a user-authored one. The
/// same default glob *does* run when a project sets `EnableDefaultCompileItems`
/// to `true`, or when `$(FSharpPropsShim)` names a file that does not exist
/// (the F# repository's own test projects do this), and the files it adds sit
/// in front of the project's own list.
fn sdk_compile_operation_may_run(node: Node<'_, '_>, state: &State<'_>) -> bool {
    !state.in_sdk_subtree || item_child_condition_may_run(node, state)
}

pub(super) fn item_definition_group_sets_compile_order(node: Node<'_, '_>) -> bool {
    node.children()
        .filter(Node::is_element)
        .filter(|&c| modelled_item_kind_for_element(c) == Some(ItemKind::Compile))
        .any(compile_item_sets_compile_order)
}

fn compile_child_can_change_source_set(node: Node<'_, '_>) -> bool {
    let Some(kind) = modelled_item_kind_for_element(node) else {
        return false;
    };
    is_compile_item_kind(kind)
        && (!is_metadata_only_item_update(node)
            || (kind == ItemKind::Compile && compile_item_sets_compile_order(node)))
}

fn compile_item_sets_compile_order(node: Node<'_, '_>) -> bool {
    node.attributes()
        .any(|attr| attr.name().eq_ignore_ascii_case("CompileOrder"))
        || node.children().filter(Node::is_element).any(|metadata| {
            metadata
                .tag_name()
                .name()
                .eq_ignore_ascii_case("CompileOrder")
        })
}

fn is_compile_item_kind(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Compile | ItemKind::CompileBefore | ItemKind::CompileAfter
    )
}

fn modelled_item_type(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Compile => "Compile",
        ItemKind::CompileBefore => "CompileBefore",
        ItemKind::CompileAfter => "CompileAfter",
        ItemKind::ProjectReference => "ProjectReference",
    }
}

fn modelled_item_kind_for_element(node: Node<'_, '_>) -> Option<ItemKind> {
    modelled_item_kind_for_name(node.tag_name().name())
}

fn modelled_item_kind_for_name(name: &str) -> Option<ItemKind> {
    if name.eq_ignore_ascii_case("Compile") {
        Some(ItemKind::Compile)
    } else if name.eq_ignore_ascii_case("CompileBefore") {
        Some(ItemKind::CompileBefore)
    } else if name.eq_ignore_ascii_case("CompileAfter") {
        Some(ItemKind::CompileAfter)
    } else if name.eq_ignore_ascii_case("ProjectReference") {
        Some(ItemKind::ProjectReference)
    } else {
        None
    }
}

fn package_item_kind_for_element(node: Node<'_, '_>) -> Option<PackageItemKind> {
    package_item_kind_for_name(node.tag_name().name())
}

fn package_item_kind_for_name(name: &str) -> Option<PackageItemKind> {
    if name.eq_ignore_ascii_case("PackageReference") {
        Some(PackageItemKind::PackageReference)
    } else if name.eq_ignore_ascii_case("FrameworkReference") {
        Some(PackageItemKind::FrameworkReference)
    } else if name.eq_ignore_ascii_case("PackageVersion") {
        Some(PackageItemKind::PackageVersion)
    } else if name.eq_ignore_ascii_case("GlobalPackageReference") {
        Some(PackageItemKind::GlobalPackageReference)
    } else {
        None
    }
}

fn is_metadata_only_item_update(node: Node<'_, '_>) -> bool {
    node.has_attribute("Update") && !node.has_attribute("Include") && !node.has_attribute("Remove")
}

fn modelled_item_list_operation_may_change_list(node: Node<'_, '_>, kind: ItemKind) -> bool {
    if is_compile_item_kind(kind) && is_metadata_only_item_update(node) {
        return false;
    }
    node.has_attribute("Include") || node.has_attribute("Update") || node.has_attribute("Remove")
}

fn generic_helper_item_type(node: Node<'_, '_>) -> Option<String> {
    let name = node.tag_name().name();
    if modelled_item_kind_for_element(node).is_some()
        || package_item_kind_for_element(node).is_some()
    {
        None
    } else {
        Some(name.to_string())
    }
}

#[derive(Default)]
struct ItemListsGatedByGroupCondition {
    helper_item_types: Vec<String>,
    modelled_item_types: Vec<&'static str>,
}

impl ItemListsGatedByGroupCondition {
    fn is_empty(&self) -> bool {
        self.helper_item_types.is_empty() && self.modelled_item_types.is_empty()
    }

    fn apply(self, state: &mut State<'_>) {
        for item_type in self.helper_item_types {
            state.taint_item_list(&item_type);
        }
        for item_type in self.modelled_item_types {
            state.mark_untracked_item_list(item_type);
        }
    }
}

fn item_lists_gated_by_group_condition(
    node: Node<'_, '_>,
    state: &State<'_>,
) -> ItemListsGatedByGroupCondition {
    let mut result = ItemListsGatedByGroupCondition::default();
    for child in node.children().filter(Node::is_element) {
        let item_has_operation = child.has_attribute("Include")
            || child.has_attribute("Update")
            || child.has_attribute("Remove")
            || child.has_attribute("Exclude");
        if !item_has_operation || !item_child_condition_may_run(child, state) {
            continue;
        }
        if let Some(kind) = modelled_item_kind_for_element(child) {
            if modelled_item_list_operation_may_change_list(child, kind) {
                result.modelled_item_types.push(modelled_item_type(kind));
            }
            continue;
        }
        if let Some(item_type) = generic_helper_item_type(child) {
            result.helper_item_types.push(item_type);
        }
    }
    result
}

fn item_child_condition_may_run(node: Node<'_, '_>, state: &State<'_>) -> bool {
    let (gate, condition_tainted) = evaluate_item_condition_silent_with_sdk_taint(node, state);
    if condition_tainted {
        return true;
    }
    matches!(gate, CondGate::Run)
}

fn record_helper_item_definition_defaults(node: Node<'_, '_>, state: &mut State<'_>) {
    // Conditions here read the FINAL property table (the group replays in
    // the item pass), so "may run" is exact for clean gates: a cleanly
    // false condition means the default cannot apply in any build, and an
    // unpinnable one (undefined/unpinned/SDK-tainted reads, unsupported
    // grammar) conservatively counts as may-run — the default is recorded
    // and flags at consumption.
    if !item_child_condition_may_run(node, state) {
        return;
    }
    for child in node.children().filter(Node::is_element) {
        // A dependency item type's defaults are recorded too, for the item
        // table's rows ([`State::package_reference_rows`]), and
        // `ProjectReference`'s. Quietly: their captures judge their own
        // defaults elsewhere.
        let dependency = package_item_kind_for_element(child).is_some()
            || modelled_item_kind_for_element(child) == Some(ItemKind::ProjectReference);
        let item_type = match generic_helper_item_type(child) {
            Some(item_type) => item_type,
            // Only the item table's rows read these, and only the differential
            // tests read those.
            None if dependency && cfg!(any(test, feature = "test-support")) => {
                child.tag_name().name().to_string()
            }
            None => continue,
        };
        let names = item_child_condition_may_run(child, state)
            .then(|| item_definition_child_metadata_names(child, state));
        let Some(names) = names else {
            continue;
        };
        for metadata in names {
            state.record_helper_item_definition_default(&item_type, &metadata.name);
        }
        #[cfg(any(test, feature = "test-support"))]
        record_item_definition_values(node, child, &item_type, state);
    }
}

/// Record the defaults one item definition (`child`, in the group `group`)
/// gives its type, as [`State::item_definition_values`] keeps them. A later
/// definition of a name replaces an earlier one, as in MSBuild's pass 2. A
/// definition whose group or own condition the walk cannot decide may or may
/// not apply, so each name it sets becomes unknown; a metadatum whose value
/// or condition it cannot decide is unknown too. Read quietly: no dependency
/// consumer reads these values.
#[cfg(any(test, feature = "test-support"))]
fn record_item_definition_values(
    group: Node<'_, '_>,
    child: Node<'_, '_>,
    item_type: &str,
    state: &mut State<'_>,
) {
    let (group_gate, group_tainted) = evaluate_item_condition_silent_with_sdk_taint(group, state);
    let (child_gate, child_tainted) = evaluate_item_condition_silent_with_sdk_taint(child, state);
    let decided = !group_tainted && !child_tainted;
    let skipped =
        decided && (!matches!(group_gate, CondGate::Run) || !matches!(child_gate, CondGate::Run));
    let metadata = (!skipped).then(|| read_generic_item_metadata(child, state));
    let Some(metadata) = metadata else {
        return;
    };
    let defaults = state
        .item_definition_values
        .entry(item_key(item_type))
        .or_default();
    for (name, value) in metadata.exact {
        defaults.insert(name, value.filter(|_| decided));
    }
    for uncertainty in metadata.uncertainties {
        defaults.insert(item_key(&uncertainty.name), None);
    }
}

/// `exact` (an item's own metadata) over `item_type`'s definition defaults:
/// the exact metadata of an item declared directly.
#[cfg(any(test, feature = "test-support"))]
fn with_definitions(
    state: &State<'_>,
    item_type: &str,
    exact: &HashMap<String, Option<String>>,
) -> HashMap<String, Option<String>> {
    let mut merged = state
        .item_definition_values
        .get(&item_key(item_type))
        .cloned()
        .unwrap_or_default();
    merged.extend(exact.iter().map(|(k, v)| (k.clone(), v.clone())));
    merged
}

struct ItemDefinitionMetadataName {
    name: String,
}

/// Every metadata name an item definition may give its type a default for.
fn item_definition_child_metadata_names(
    node: Node<'_, '_>,
    state: &State<'_>,
) -> Vec<ItemDefinitionMetadataName> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for attr in node.attributes() {
        if is_item_metadata_attribute(attr.name()) && seen.insert(item_key(attr.name())) {
            names.push(ItemDefinitionMetadataName {
                name: attr.name().to_string(),
            });
        }
    }
    for child in node.children().filter(Node::is_element) {
        let name = child.tag_name().name();
        let may_run = item_child_condition_may_run(child, state);
        if !may_run {
            continue;
        }
        if !seen.insert(item_key(name)) {
            continue;
        }
        names.push(ItemDefinitionMetadataName {
            name: name.to_string(),
        });
    }
    names
}

const PACKAGE_METADATA_NAMES: [&str; 5] = [
    "Version",
    "VersionOverride",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
];

fn is_package_metadata_name(name: &str) -> bool {
    PACKAGE_METADATA_NAMES
        .iter()
        .any(|metadata_name| name.eq_ignore_ascii_case(metadata_name))
}

/// Whether an `<ItemGroup>` directly contains a `<PackageReference>` or
/// `<FrameworkReference>` — the trigger for treating the group's own
/// condition as package-set-affecting.
pub(super) fn item_group_has_package_child(node: Node<'_, '_>) -> bool {
    node.children()
        .filter(Node::is_element)
        // Direct dependency items *and* the CPM item types: an `<ItemGroup>`
        // whose only package children are `<PackageVersion>` /
        // `<GlobalPackageReference>` is still package-affecting, so an
        // unevaluable `Condition` on it must set `package_context` (and thus
        // flip uncertainty) rather than silently skip central versions /
        // global refs.
        .any(|c| package_item_kind_for_element(c).is_some())
}

/// Resolve one string-valued item metadatum (`<ReferenceOutputAssembly>`,
/// `<ExcludeAssets>`, …) from either an attribute on the item or a child
/// element with text content. In either form, $(...) substitution applies —
/// `ExcludeAssets="$(Configuration)"` is legal MSBuild.
///
/// MSBuild item-metadata semantics: names compare **case-insensitively**,
/// the attribute form is the *first* assignment, and child elements are
/// later writes processed in document order, each gated on its own
/// `Condition` (evaluated like every item-level condition) — so the last
/// assignment whose condition holds wins and a false-conditioned child is
/// simply not an assignment.
///
/// An **empty** child is still a later write (dotnet 10 probe:
/// `Bar="attr"` followed by `<Bar/>` leaves `%(Bar)` empty) — it clears an
/// earlier attribute value. Whitespace-only inner text reads as empty too
/// (MSBuild's XML loader treats it as insignificant), as does comment-only
/// content (`collect_element_text` yields `""` for it). And since
/// MSBuild's own `GetMetadataValue` reports `""` for set-empty and unset
/// alike, an effective value that is empty — cleared, expanded-to-empty,
/// or an `Attr=""` spelling — resolves to `Known(None)`, never
/// `Known(Some(""))`.
///
/// A write we cannot evaluate — an unsupported `Condition` (which the real
/// build may satisfy), a `$(...)` expansion issue, or an `@(...)`/`%(...)`
/// reference in the value — makes the resolution
/// [`ItemMetadataValue::Unknown`] (with the corresponding diagnostic
/// emitted): its effect on the effective value is unknowable, and reading
/// it as "no write" would let a reference-semantics consumer keep an edge
/// the real build drops. A *later* write that evaluates cleanly overwrites
/// whatever the unevaluable one did, so it restores `Known`.
fn resolve_string_metadata(
    node: Node<'_, '_>,
    state: &mut State<'_>,
    name: &str,
) -> ItemMetadataValue {
    let mut resolved = ItemMetadataValue::Known(None);
    // Case-variant duplicate attributes are valid XML and MSBuild's
    // case-insensitive metadata names make them last-write-wins (probed,
    // dotnet 10: `<X Foo="one" foo="two"/>` evaluates to two) — same rule
    // the package capture's attribute read commits to. `rfind` = the last
    // in document order.
    if let Some(attr) = node
        .attributes()
        .rfind(|a| a.name().eq_ignore_ascii_case(name))
    {
        // A value MSBuild reads as XML is `Unknown`.
        let reading = metadata_attribute(node, &attr);
        let raw = reading.as_deref().unwrap_or(attr.value());
        let expansion = expand_metadata(state, raw, node.range());
        resolved = if reading.is_none()
            || expansion.had_issue()
            || expansion.unpinned_root.is_some()
            || state.raw_uses_sdk_package_taint(raw)
        {
            // A value leaning on an unpinned/SDK-tainted read expands
            // cleanly but may differ in the real build — Unknown, same as
            // an outright expansion failure.
            ItemMetadataValue::Unknown
        } else {
            match finalize_metadata_value(
                expansion.value.into_ignoring_trust(),
                node.range(),
                state,
            ) {
                Some(value) => ItemMetadataValue::Known(Some(value)),
                None => ItemMetadataValue::Unknown,
            }
        };
    }
    let children: Vec<Node<'_, '_>> = node
        .children()
        .filter(Node::is_element)
        .filter(|n| n.tag_name().name().eq_ignore_ascii_case(name))
        .collect();
    for child in children {
        // A gate the values the walk holds exactly do not decide (an
        // untrusted read, a refused write, a toolset or environment name the
        // walk holds no value of) may go the other way in a real build — in
        // EITHER direction: an untrusted false may apply the write we
        // skipped, an untrusted true may skip the write we applied. Both
        // leave the effective value unknowable. (A clean decision over a name
        // whose undefined read is exact stays exact under the environment
        // model — the pinned `'$(NoSuchProp)'` cases.)
        let untrusted_gate = state.condition_reads_untrusted_value(child, &state.entry_project_dir);
        match evaluate_item_condition(child, state) {
            CondGate::Run => {
                if untrusted_gate {
                    resolved = ItemMetadataValue::Unknown;
                    continue;
                }
            }
            CondGate::Skip => {
                // Not claimed: that a write under a gate the walk cannot
                // decide moves the value. One that leaves it as it stands (an
                // empty item-definition default, say) is declined all the
                // same (#1213).
                if untrusted_gate {
                    resolved = ItemMetadataValue::Unknown;
                }
                continue;
            }
            CondGate::Unsupported => {
                emit_unsupported_condition(child, state);
                resolved = ItemMetadataValue::Unknown;
                continue;
            }
        }
        // An unmodellable body (an element or processing instruction — see
        // `collect_element_text`) is a write whose effect we can't determine:
        // `Unknown`, like an unevaluable expansion below.
        let Some(raw) = collect_element_text(child) else {
            resolved = ItemMetadataValue::Unknown;
            continue;
        };
        if raw.trim().is_empty() {
            resolved = ItemMetadataValue::Known(None);
            continue;
        }
        let expansion = expand_metadata(state, &raw, child.range());
        if expansion.had_issue()
            || expansion.unpinned_root.is_some()
            || state.raw_uses_sdk_package_taint(&raw)
        {
            resolved = ItemMetadataValue::Unknown;
            continue;
        }
        resolved = match finalize_metadata_value(
            expansion.value.into_ignoring_trust(),
            child.range(),
            state,
        ) {
            Some(value) => ItemMetadataValue::Known(Some(value)),
            None => ItemMetadataValue::Unknown,
        };
    }
    match resolved {
        ItemMetadataValue::Known(Some(v)) if v.is_empty() => ItemMetadataValue::Known(None),
        other => other,
    }
}

/// After `$(...)` expansion, a metadata value may still contain `@(Items)`
/// or `%(Identity)` — neither of which we evaluate. Treat them the
/// same way Include attributes and `<PropertyGroup>` children do:
/// emit a diagnostic and drop the value, rather than silently
/// exposing unevaluated MSBuild syntax in
/// [`ResolvedItem`] fields.
fn finalize_metadata_value(
    value: Escaped,
    span: Range<usize>,
    state: &mut State<'_>,
) -> Option<String> {
    // **No trim here.** This finalises a metadata value whose padding is
    // significant: MSBuild preserves authored whitespace in item metadata and
    // compares it untrimmed, so `ReferenceOutputAssembly=" true "` is not the
    // boolean `true`, and a padded `Link` is a different logical path. (The
    // callers that *should* trim — a `CompileOrder` slot name, a package version
    // — do so through `scalar_use`, which trims in the domain.) The scans still
    // run on escaped text; only the value leaves it.
    let escaped = value.as_escaped();
    if contains_item_reference(escaped) {
        state.push(
            DiagnosticKind::UnresolvedItemReference {
                reference: escaped.to_string(),
            },
            span,
        );
        return None;
    }
    if contains_metadata_reference(escaped) {
        state.push(
            DiagnosticKind::UnresolvedMetadataReference {
                reference: escaped.to_string(),
            },
            span,
        );
        return None;
    }
    // MSBuild's Unix path fixup may rewrite a backslash-bearing value, or not,
    // by a probe of its working directory.
    if path_fixup::worlds(escaped).is_some() {
        return None;
    }
    Some(value.unescape())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MSBuild's `SemiColonTokenizer` (`src/Build/Evaluation/SemiColonTokenizer.cs`),
    /// ported as the reference: a `;` separates only outside an item list,
    /// which opens at `@(` and closes at the first `)` outside `'…'` quotes;
    /// each segment is trimmed, and an empty one dropped.
    fn reference_segments(text: &str) -> Vec<&str> {
        let mut segments = Vec::new();
        let mut start = 0;
        let mut inside_item_list = false;
        let mut quoted = false;
        let bytes = text.as_bytes();
        for (index, &byte) in bytes.iter().enumerate() {
            match byte {
                b';' if !inside_item_list => {
                    segments.push(&text[start..index]);
                    start = index + 1;
                    quoted = false;
                }
                b'@' if bytes.get(index + 1) == Some(&b'(') => inside_item_list = true,
                b')' if inside_item_list && !quoted => inside_item_list = false,
                b'\'' if inside_item_list => quoted = !quoted,
                _ => {}
            }
        }
        segments.push(&text[start..]);
        segments
            .into_iter()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Every string up to six characters over the characters the tokenizer
    /// reads (and a letter and a space): where [`spec_fragments`] splits a
    /// spec, it splits it as MSBuild does, and it refuses exactly the specs
    /// whose MSBuild segments hold a `;`.
    #[test]
    fn spec_fragments_split_as_msbuild_splits_or_refuse() {
        const ALPHABET: [char; 8] = ['@', '(', ')', '\'', '"', ';', 'a', ' '];
        let mut checked = 0usize;
        let mut refused = 0usize;
        let mut text = String::new();
        // Depth-first over every string of length 0..=6.
        fn walk(text: &mut String, depth: usize, checked: &mut usize, refused: &mut usize) {
            let expected = reference_segments(text);
            let spanning = expected.iter().any(|segment| segment.contains(';'));
            match spec_fragments(&Escaped::from_xml(text.clone())) {
                Ok(fragments) => {
                    assert!(
                        !spanning,
                        "split {text:?}, which MSBuild keeps whole: {expected:?}"
                    );
                    let ours: Vec<&str> = fragments.collect();
                    assert_eq!(ours, expected, "{text:?}");
                }
                Err(SpansSeparator) => {
                    *refused += 1;
                    assert!(
                        spanning,
                        "refused {text:?}, which MSBuild splits as {expected:?}"
                    );
                }
            }
            *checked += 1;
            if depth == 6 {
                return;
            }
            for c in ALPHABET {
                text.push(c);
                walk(text, depth + 1, checked, refused);
                text.pop();
            }
        }
        walk(&mut text, 0, &mut checked, &mut refused);
        assert_eq!(
            checked,
            (0..=6).map(|n| ALPHABET.len().pow(n)).sum::<usize>()
        );
        assert!(refused > 0, "the alphabet reaches the refusal");
    }
}
