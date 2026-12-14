//! Stage 2 of incremental resolution: the differential that guards
//! [`resolve_project_incremental`] against the cold [`resolve_project`].
//!
//! The incremental fold reuses per-file [`ResolvedFile`]s from a previous fold
//! wherever an edit cannot have changed them. Its correctness contract is a
//! single equation:
//!
//! ```text
//! resolve_project_incremental(prev_files, resolve_project(prev_files), new_files)
//!   ==  resolve_project(new_files)
//! ```
//!
//! i.e. *whatever* it reuses, it must return exactly what a cold fold of the new
//! files would. This is the machine check on the reuse logic — in particular on
//! the lockstep between [`ProjectItems::extend_with`] and
//! `FileSurface::same_contribution` (mutate either out of step and a
//! generated edit that changes a file's exports will make the incremental fold
//! reuse a stale suffix, which this differential catches).
//!
//! A generator (`common::edit_script`, shared with the inference differential)
//! produces a fixed set of cross-referencing files and a sequence of edits
//! (body tweaks, added/removed declarations, attribute and `[<AutoOpen>]`
//! toggles, new union types, header-form changes, signature and
//! extension-member edits). Each file sits at its own
//! path, with the qualified name of file that path and its header give it, so
//! a headerless file has the implicit module the cold fold shadows. Each edit
//! yields a new snapshot; the harness folds
//! the sequence incrementally — reusing a file's parse tree verbatim (a syntax
//! handle clone, preserving *identity*, exactly as the LSP's stage-1 parse cache
//! does) whenever its source text is unchanged — and asserts the incremental
//! result equals a cold fold at every step. Feeding each step's incremental
//! result forward as the next `prev` also exercises multi-edit drift.
//!
//! No FCS: the cold fold is the oracle. Structural add/remove-file cases (which
//! the generator holds the file set fixed to avoid) are pinned by the explicit
//! unit tests at the foot of the file.

use std::path::PathBuf;
use std::sync::Arc;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project, resolve_project_files, resolve_project_files_incremental,
    resolve_project_incremental, resolve_project_incremental_with_reuse,
};
use proptest::prelude::*;

use crate::common::edit_script::{
    Decl, File, HEADERS, Header, Item, Scenario, Signature, ext_name, generate, impl_file,
    parse_item, seeded_tape,
};

// ============================================================================
// The differential
// ============================================================================

/// How much reuse a run of [`check`] observed, accumulated so a batch test can
/// assert the generator actually *exercises* the reuse the optimization exists
/// for — a property that only ever recomputed everything would still satisfy
/// `incremental ≡ batch` vacuously.
#[derive(Debug, Default, Clone, Copy)]
struct Tally {
    /// Edit steps folded incrementally.
    steps: usize,
    /// Steps at which at least one file was reused verbatim.
    steps_with_reuse: usize,
    /// Steps at which a file was reused *after* an earlier file was recomputed —
    /// i.e. genuine **suffix** reuse (the export-neutral-edit win), not just an
    /// unchanged prefix.
    steps_with_suffix_reuse: usize,
    /// Total files reused across all steps.
    files_reused: usize,
    /// Files reused after a recomputed one that name an earlier file's type
    /// (`Resolution::EarlierFileType`): the identity a stale reuse would
    /// leave pointing at the wrong type.
    suffix_reused_earlier_types: usize,
}

impl Tally {
    fn add(&mut self, other: Tally) {
        self.steps += other.steps;
        self.steps_with_reuse += other.steps_with_reuse;
        self.steps_with_suffix_reuse += other.steps_with_suffix_reuse;
        self.files_reused += other.files_reused;
        self.suffix_reused_earlier_types += other.suffix_reused_earlier_types;
    }
}

/// The Compile list of a generated project's `sources`, each at its path in
/// `paths` (a signature where that is a `.fsi`) with the qualified name of
/// file that path and its header give it. A source equal to the one `prev`
/// held at its index keeps `prev`'s tree instance, as the LSP's parse cache
/// does.
fn compile_list(
    paths: &[PathBuf],
    sources: &[String],
    prev: Option<(&[String], &[ProjectFile])>,
) -> Vec<ProjectFile> {
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = sources
        .iter()
        .enumerate()
        .map(|(i, src)| match prev {
            Some((prev_sources, prev_files)) if prev_sources.get(i) == Some(src) => {
                (prev_files[i].file.clone(), prev_files[i].recovery.clone())
            }
            _ => parse_item(&paths[i], src),
        })
        .collect();
    let trees: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
    parsed
        .into_iter()
        .zip(qualified_names(&trees, paths))
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect()
}

/// Fold `scenario`'s snapshots incrementally and assert each step equals a cold
/// fold. Files whose source text is unchanged between snapshots are reused as
/// the *same* parse-tree instance (a clone), so the incremental fold's identity
/// check ([`resolve_project_incremental`]'s `same_tree`) actually fires — the
/// reuse it is built to exploit. Any other construction (re-parsing every file)
/// would make the incremental fold silently degenerate to the cold fold and the
/// test vacuous. Returns a [`Tally`] of the reuse observed so a caller can assert
/// the reuse path is genuinely exercised.
fn check(scenario: &Scenario) -> Result<Tally, TestCaseError> {
    let env = AssemblyEnv::default();
    let snaps = &scenario.snapshots;

    let mut prev_sources = snaps[0].clone();
    let paths = &scenario.paths;
    let mut prev_files = compile_list(paths, &prev_sources, None);
    let mut prev = resolve_project_files(&prev_files, &env);
    let mut tally = Tally::default();

    for (k, sources) in snaps.iter().enumerate().skip(1) {
        // Reuse the previous tree instance where text is unchanged (parse-cache
        // hit), fresh-parse where it changed.
        let new_files = compile_list(paths, sources, Some((&prev_sources, &prev_files)));

        let (incr, reused) =
            resolve_project_files_incremental(&prev_files, &prev, &new_files, &env);
        let cold = resolve_project_files(&new_files, &env);

        if incr != cold {
            let diff = (0..incr.len().max(cold.len()))
                .find(|&i| incr.files().get(i) != cold.files().get(i));
            return Err(TestCaseError::fail(format!(
                "incremental != batch at edit {k}; first differing file index {diff:?}\n\
                 --- previous snapshot ---\n{}\n--- this snapshot ---\n{}",
                prev_sources.join("\n----\n"),
                sources.join("\n----\n"),
            )));
        }

        // Tally the reuse. "Suffix reuse" = a reused file sitting after a
        // recomputed one, which is the export-neutral-edit win (as opposed to an
        // unchanged prefix that trivially reuses).
        tally.steps += 1;
        let any_reuse = reused.iter().any(|&r| r);
        if any_reuse {
            tally.steps_with_reuse += 1;
        }
        tally.files_reused += reused.iter().filter(|&&r| r).count();
        let first_recompute = reused.iter().position(|&r| !r);
        if first_recompute.is_some_and(|fr| reused[fr..].iter().any(|&r| r)) {
            tally.steps_with_suffix_reuse += 1;
        }
        if let Some(fr) = first_recompute {
            tally.suffix_reused_earlier_types += (fr..reused.len())
                .filter(|&i| reused[i])
                .filter(|&i| {
                    incr.file(i)
                        .resolutions()
                        .values()
                        .any(|r| matches!(r, Resolution::EarlierFileType { .. }))
                })
                .count();
        }

        prev_sources = sources.clone();
        prev_files = new_files;
        prev = incr;
    }
    Ok(tally)
}

/// For each file in `base`, prepend a line comment to it and assert the
/// incremental fold recomputes **only** that file and reuses every other verbatim
/// — prefix *and* suffix.
///
/// A leading line comment is trivia: the parse tree, and therefore every export,
/// is byte-for-byte identical — only source *positions* move, and they move for
/// *every* declaration in the file (unlike an edit inside the last body, which
/// shifts nothing after it). That is exactly the spurious-invalidation trap:
/// `FileSurface::same_contribution` must ignore declaration provenance
/// (a decl's `pos`), or this maximal position shift would wrongly report an
/// export change and recompute the whole suffix. This property is the generative
/// guard on that direction — the one [`incremental_equals_batch`] is blind to,
/// since a *missed* reuse still yields the correct result. (A `pos`-comparing
/// regression once passed the batch differential and its unit tests yet failed
/// here on any file with a declaration after the edit point.)
///
/// A signature is not commented: the exports it stashes carry their
/// positions, which its implementation's surface stores, so moving them
/// refolds the implementation and every file after it. Nor is the
/// implementation a signature precedes: moving its text refolds every later
/// file (#1525).
fn check_body_edit_reuses_all_others(
    paths: &[PathBuf],
    base: &[String],
) -> Result<(), TestCaseError> {
    let env = AssemblyEnv::default();
    let base_files = compile_list(paths, base, None);
    let prev = resolve_project_files(&base_files, &env);

    for i in 0..base.len() {
        let signed =
            |j: usize| matches!(base_files.get(j).map(|f| &f.file), Some(SourceFile::Sig(_)));
        if signed(i) || (i > 0 && signed(i - 1)) {
            continue;
        }
        let mut edited = base.to_vec();
        edited[i] = format!("// edit {i}\n{}", base[i]);
        // Reuse the same tree instance for every unchanged file (parse-cache hit);
        // fresh-parse only the commented one.
        let new_files = compile_list(paths, &edited, Some((base, &base_files)));

        let (incr, reused) =
            resolve_project_files_incremental(&base_files, &prev, &new_files, &env);

        // Sanity: whatever it reuses, the result still matches a cold fold.
        prop_assert!(
            incr == resolve_project_files(&new_files, &env),
            "incremental != batch when a comment is prepended to file {i}"
        );

        // Only file `i` (its tree changed) is recomputed; its export contribution
        // is unchanged, so the threaded state entering every later file is
        // identical and the whole suffix — like the prefix — is reused verbatim.
        let expected: Vec<bool> = (0..base.len()).map(|j| j != i).collect();
        prop_assert_eq!(
            reused,
            expected,
            "a comment prepended to file {} leaves its exports unchanged, so only it \
             should recompute and every other file (prefix and suffix) reuse:\n{}",
            i,
            base[i]
        );
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, ..ProptestConfig::default() })]

    /// `resolve_project_incremental(prev_files, prev, new_files) == resolve_project(new_files)`
    /// across a generated edit sequence, threading each step's incremental result
    /// forward as the next `prev`.
    #[test]
    fn incremental_equals_batch(nums in prop::collection::vec(any::<u32>(), 0..96)) {
        check(&generate(nums))?;
    }

    /// A **prefix fold is a prefix of the full fold**: resolving `files[..m]`
    /// yields exactly the first `m` files of resolving all of `files`. This is
    /// the soundness foundation of the LSP's Compile-index resolution slice — a
    /// single-file request may fold only up to that file's Compile index and get
    /// the identical result, because `resolve_file`'s output depends only on the
    /// file and its (prefix) `preceding` state, never on any later file. F# is
    /// order-sensitive, so this can never regress unless the fold starts peeking
    /// forward.
    #[test]
    fn prefix_fold_is_a_prefix_of_the_full_fold(
        nums in prop::collection::vec(any::<u32>(), 0..64),
    ) {
        let env = AssemblyEnv::default();
        let scenario = generate(nums);
        let files = compile_list(&scenario.paths, &scenario.snapshots[0], None);
        let full = resolve_project_files(&files, &env);
        for m in 0..=files.len() {
            let prefix = resolve_project_files(&files[..m], &env);
            prop_assert_eq!(prefix.len(), m);
            for k in 0..m {
                prop_assert_eq!(
                    prefix.file(k),
                    full.file(k),
                    "resolve_project_files(&files[..{}]).file({}) != \
                     resolve_project_files(&files).file({})",
                    m,
                    k,
                    k,
                );
            }
        }
    }

    /// A body-neutral edit (a prepended comment, shifting every declaration's
    /// position while leaving the parse tree — hence every export — identical) to
    /// any one file must recompute only that file and reuse every other verbatim.
    /// Guards the spurious-invalidation direction `incremental_equals_batch` is
    /// blind to (see [`check_body_edit_reuses_all_others`]). The initial project of
    /// a generated scenario supplies the cross-referencing multi-file shapes.
    #[test]
    fn body_edit_preserves_full_suffix_reuse(nums in prop::collection::vec(any::<u32>(), 0..96)) {
        let scenario = generate(nums);
        check_body_edit_reuses_all_others(&scenario.paths, &scenario.snapshots[0])?;
    }
}

/// The generator genuinely exercises reuse — including *suffix* reuse (a file
/// kept across an earlier file's recompute, the export-neutral-edit win). If
/// this ever fails, `incremental_equals_batch` has quietly become vacuous (it
/// would still pass while proving nothing about the reuse path). Asserts the
/// observed distribution rather than merely printing it (property-based-testing
/// discipline: a test that doesn't explore the intended space is itself a bug).
#[test]
fn generator_exercises_suffix_reuse() {
    let mut total = Tally::default();
    for seed in 0..3000u64 {
        let scenario = generate(seeded_tape(seed));
        let t = check(&scenario).expect("incremental == batch over the seeded scenarios");
        total.add(t);
    }
    assert!(total.steps > 0, "no edit steps were folded");
    assert!(
        total.files_reused > 0,
        "no file was ever reused across {} steps — the differential is vacuous",
        total.steps
    );
    assert!(
        total.steps_with_suffix_reuse > 0,
        "suffix reuse (a reused file after a recomputed one) never occurred across {} \
         steps — the export-neutral-edit optimization is untested by the generator: {total:?}",
        total.steps
    );
    assert!(
        total.suffix_reused_earlier_types > 0,
        "no file naming an earlier file's type was reused after a recomputed one: {total:?}"
    );
}

/// One header edit the generator made, as [`generator_changes_every_header_form`]
/// counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct HeaderEdit {
    from: Header,
    to: Header,
    /// The edited file declares nothing, so its surface is its header's alone.
    declares_nothing: bool,
    /// A later file of the edited snapshot spells `M{uid}.`, reading what the
    /// edited file's header form makes of its module name.
    read_later: bool,
}

/// The generator changes a file between every ordered pair of header forms,
/// for a file that declares something and for one that declares nothing, each
/// with and without a later file reading it, over the seeds
/// [`generator_exercises_suffix_reuse`] folds. A declaration-free file
/// contributes the same surface headerless and under `namespace global`, so
/// such an edit with a later reader is one where only what the fold reads of
/// the Compile slot tells the two snapshots apart; if the generator stopped
/// producing one, `incremental_equals_batch` would stop seeing that slot input.
#[test]
fn generator_changes_every_header_form() {
    let mut seen: std::collections::HashMap<HeaderEdit, usize> = std::collections::HashMap::new();
    for seed in 0..3000u64 {
        let scenario = generate(seeded_tape(seed));
        for (k, pair) in scenario.models.windows(2).enumerate() {
            let after_sources = &scenario.snapshots[k + 1];
            for (i, (before, after)) in pair[0].iter().zip(&pair[1]).enumerate() {
                let (Some(before), Some(after)) = (before.file(), after.file()) else {
                    continue;
                };
                if before.header != after.header {
                    assert_eq!(
                        before.declares_nothing(),
                        after.declares_nothing(),
                        "a header edit changes only the header"
                    );
                    let spelled = format!("M{}.", after.uid);
                    let edit = HeaderEdit {
                        from: before.header,
                        to: after.header,
                        declares_nothing: before.declares_nothing(),
                        read_later: after_sources[i + 1..]
                            .iter()
                            .any(|src| src.contains(&spelled)),
                    };
                    *seen.entry(edit).or_default() += 1;
                }
            }
        }
    }
    let missing: Vec<HeaderEdit> = HEADERS
        .into_iter()
        .flat_map(|from| HEADERS.into_iter().map(move |to| (from, to)))
        .filter(|(from, to)| from != to)
        .flat_map(|(from, to)| {
            [false, true].into_iter().flat_map(move |declares_nothing| {
                [false, true].map(|read_later| HeaderEdit {
                    from,
                    to,
                    declares_nothing,
                    read_later,
                })
            })
        })
        .filter(|point| !seen.contains_key(point))
        .collect();
    assert!(
        missing.is_empty(),
        "header edits the seeded scenarios never make: {missing:#?}\nmade: {seen:#?}"
    );
}

/// One edit to a signature the generator made, as
/// [`generator_edits_every_signature_family`] counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SignatureEdit {
    /// A paired signature stops showing a declaration its file declares:
    /// its screen and its stashed exports change.
    Hide,
    /// A paired signature starts showing one.
    Expose,
    /// A paired signature shows the same declarations in another order: its
    /// stashed exports change and its screen does not.
    Reorder,
    /// A paired signature shows the same declarations in the same order,
    /// each at another position: its stashed exports change and its screen
    /// does not.
    Move,
    /// An unpaired signature comes to pair with its file.
    Pair,
    /// A paired signature stops pairing with its file.
    Unpair,
}

/// What an edit to a signature alone (its file unchanged) changed of it, if
/// anything, and the names of the declarations it changed: `None` where it
/// changed every declaration the signature shows.
fn signature_edit(
    (before, file_before): (&Signature, &File),
    (after, file_after): (&Signature, &File),
) -> Option<(SignatureEdit, Option<Vec<String>>)> {
    if file_before != file_after {
        return None;
    }
    let file = file_after;
    match (before.paired, after.paired) {
        (false, true) => return Some((SignatureEdit::Pair, None)),
        (true, false) => return Some((SignatureEdit::Unpair, None)),
        (false, false) => return None,
        (true, true) => {}
    }
    let shown_before = before.shown(file);
    let shown_after = after.shown(file);
    let decl = |key: &String| file.decls.iter().find(|d| d.key() == *key);
    let names = |key: &String| Some(decl(key).map_or_else(Vec::new, names_of));
    if let Some(key) = shown_before.iter().find(|k| !shown_after.contains(k)) {
        return Some((SignatureEdit::Hide, names(key)));
    }
    if let Some(key) = shown_after.iter().find(|k| !shown_before.contains(k)) {
        return Some((SignatureEdit::Expose, names(key)));
    }
    // Whether it shows something it stashes an export for: a value or a
    // union's cases.
    let stashes = shown_after
        .iter()
        .filter_map(decl)
        .any(|d| matches!(d, Decl::Val { .. } | Decl::Func { .. } | Decl::Union { .. }));
    if before.rotate != after.rotate && shown_before != shown_after && stashes {
        return Some((SignatureEdit::Reorder, None));
    }
    (before.pad != after.pad && shown_before == shown_after && stashes)
        .then_some((SignatureEdit::Move, None))
}

/// The names a later file's reference can resolve to among what `decl`
/// declares. An extension member has none: a call reads it through the
/// extension names, not as a declaration
/// ([`generator_edits_every_extension_family`] counts those).
fn names_of(decl: &Decl) -> Vec<String> {
    match decl {
        Decl::Val { name, .. } | Decl::Func { name, .. } => vec![name.clone()],
        Decl::Union { id, .. } => vec![format!("U{id}"), format!("A{id}"), format!("B{id}")],
        Decl::Record { id, .. } => vec![format!("R{id}"), format!("F{id}")],
        Decl::Extension { .. } => Vec::new(),
    }
}

/// The cold fold of one snapshot of `scenario`.
fn resolve_snapshot(scenario: &Scenario, k: usize, env: &AssemblyEnv) -> ResolvedProject {
    resolve_project_files(
        &compile_list(&scenario.paths, &scenario.snapshots[k], None),
        env,
    )
}

/// Whether a file after the signature at `slot` and its file reads, across
/// an edit which changed no file after them, what the edit changed: a
/// reference which on one side of the edit resolves to a declaration owned
/// by the signature or its file, named one of `names` (of any name, where
/// `names` is `None`), and on the other side does not resolve to that same
/// declaration.
fn read_across(
    env: &AssemblyEnv,
    (before, after): (&ResolvedProject, &ResolvedProject),
    slot: usize,
    names: Option<&[String]>,
) -> bool {
    let reads = |seen: &ResolvedProject, other: &ResolvedProject| {
        (slot + 2..seen.len()).any(|j| {
            seen.file(j).resolutions().iter().any(|(range, &res)| {
                let Some((owner, def)) = seen.item_def(res) else {
                    return false;
                };
                (owner == slot || owner == slot + 1)
                    && names.is_none_or(|names| names.iter().any(|n| *def.spelling(env) == **n))
                    && other
                        .file(j)
                        .resolutions()
                        .get(range)
                        .and_then(|&r| other.item_def(r))
                        != Some((owner, def))
            })
        })
    };
    reads(before, after) || reads(after, before)
}

/// The generator edits a signature alone, its file unchanged, in each
/// [`SignatureEdit`] way, each with and without a later file reading what
/// the edit changed, over the seeds
/// [`generator_exercises_suffix_reuse`] folds. A later file reads it when a
/// reference of it resolves, in the cold fold, to a declaration of the
/// signature or its file on one side of the edit and not on the other
/// ([`read_across`]): what the edit changed reaches what that file
/// resolves, which a stale reuse of it would keep. `Reorder` and `Move`
/// change a signature's stashed exports and nothing else the fold compares
/// of it, so they are how `incremental_equals_batch` sees the comparison of
/// the stashed exports; `Hide` and `Expose` move its screen too, and `Pair`
/// and `Unpair` the slot inputs.
#[test]
fn generator_edits_every_signature_family() {
    let env = AssemblyEnv::default();
    let mut seen: std::collections::HashMap<(SignatureEdit, bool), usize> =
        std::collections::HashMap::new();
    for seed in 0..3000u64 {
        let scenario = generate(seeded_tape(seed));
        for (k, pair) in scenario.models.windows(2).enumerate() {
            let mut folds = None;
            for i in 0..pair[0].len() {
                let (Item::Sig(before), Item::Sig(after)) = (&pair[0][i], &pair[1][i]) else {
                    continue;
                };
                let (Some(file_before), Some(file_after)) =
                    (pair[0][i + 1].file(), pair[1][i + 1].file())
                else {
                    panic!("a signature precedes its file");
                };
                let Some((edit, names)) =
                    signature_edit((before, file_before), (after, file_after))
                else {
                    continue;
                };
                let (fold_before, fold_after) = folds.get_or_insert_with(|| {
                    (
                        resolve_snapshot(&scenario, k, &env),
                        resolve_snapshot(&scenario, k + 1, &env),
                    )
                });
                let read_later = read_across(&env, (fold_before, fold_after), i, names.as_deref());
                *seen.entry((edit, read_later)).or_default() += 1;
            }
        }
    }
    let missing: Vec<(SignatureEdit, bool)> = [
        SignatureEdit::Hide,
        SignatureEdit::Expose,
        SignatureEdit::Reorder,
        SignatureEdit::Move,
        SignatureEdit::Pair,
        SignatureEdit::Unpair,
    ]
    .into_iter()
    .flat_map(|edit| [false, true].map(|read_later| (edit, read_later)))
    .filter(|point| !seen.contains_key(point))
    .collect();
    assert!(
        missing.is_empty(),
        "signature edits the seeded scenarios never make: {missing:#?}\nmade: {seen:#?}"
    );
}

/// Where an extension-member edit [`generator_edits_every_extension_family`]
/// counts was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ExtensionPlace {
    /// In an implementation: its own extension-member names.
    Implementation,
    /// In a paired signature's own members: the names it adds at its
    /// implementation's slot.
    Signature,
}

/// What an extension-member edit did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ExtensionOp {
    Add,
    Remove,
    Rename,
    /// A member became static or stopped being static.
    Restatic,
}

/// One extension member: its identity, its name and whether it is static.
type Extension = (u32, u32, bool);

/// The extension members of `decls`.
fn extensions<'a>(decls: impl IntoIterator<Item = &'a Decl>) -> Vec<Extension> {
    decls
        .into_iter()
        .filter_map(|d| match d {
            Decl::Extension {
                id,
                name,
                is_static,
            } => Some((*id, *name, *is_static)),
            _ => None,
        })
        .collect()
}

/// What changed between two lists of extension members, each change with
/// the names it touched that a value receiver's call can read: those of a
/// member that is an instance member before or after the change (a call
/// `"s".Name()` joins only the instance names' groups).
fn extension_ops(before: &[Extension], after: &[Extension]) -> Vec<(ExtensionOp, Vec<u32>)> {
    let instance = |names: Vec<u32>, is_static: bool| if is_static { Vec::new() } else { names };
    let mut ops = Vec::new();
    for &(id, name, is_static) in before {
        match after.iter().find(|(i, ..)| *i == id) {
            None => ops.push((ExtensionOp::Remove, instance(vec![name], is_static))),
            Some(&(_, new, _)) if new != name => {
                ops.push((ExtensionOp::Rename, instance(vec![name, new], is_static)));
            }
            Some(&(_, _, now_static)) if now_static != is_static => {
                ops.push((ExtensionOp::Restatic, vec![name]));
            }
            Some(_) => {}
        }
    }
    for &(id, name, is_static) in after {
        if !before.iter().any(|(i, ..)| *i == id) {
            ops.push((ExtensionOp::Add, instance(vec![name], is_static)));
        }
    }
    ops
}

/// The generator adds, removes and renames an extension member and makes
/// one static or not, in an implementation and in a paired signature alone
/// (its own members, [`Signature::own_extensions`], its file unchanged),
/// each with and without a later file reading the edit, over the seeds
/// [`generator_exercises_suffix_reuse`] folds. A later file reads it when
/// it calls a method of a name the edit touched and, in the cold fold, the
/// extension names it is resolved beside
/// ([`borzoi_sema::ResolvedFile::preceding_extension_names`]) answer
/// otherwise for that name across the edit, which a stale reuse of it
/// would keep. A member a signature shows of its file is not counted: the
/// fold joins the file's names to the signature's, so showing or hiding it
/// changes no later file's.
/// Swapping which of two members is static changes a file's
/// extension-member names and nothing else the fold compares of it (every
/// other edit changes its tokens, which its static extension lookups
/// contribute), so it is how `incremental_equals_batch` sees that
/// comparison.
#[test]
fn generator_edits_every_extension_family() {
    type Point = (ExtensionPlace, ExtensionOp, bool);
    let env = AssemblyEnv::default();
    let mut seen: std::collections::HashMap<Point, usize> = std::collections::HashMap::new();
    for seed in 0..3000u64 {
        let scenario = generate(seeded_tape(seed));
        for (k, pair) in scenario.models.windows(2).enumerate() {
            let after_sources = &scenario.snapshots[k + 1];
            let mut folds = None;
            for i in 0..pair[0].len() {
                let (place, ops, readers) = match (&pair[0][i], &pair[1][i]) {
                    (Item::Impl(before), Item::Impl(after)) => (
                        ExtensionPlace::Implementation,
                        extension_ops(&extensions(&before.decls), &extensions(&after.decls)),
                        i + 1,
                    ),
                    (Item::Sig(before), Item::Sig(after))
                        if before.paired && after.paired && pair[0][i + 1] == pair[1][i + 1] =>
                    {
                        (
                            ExtensionPlace::Signature,
                            extension_ops(
                                &extensions(&before.own_extensions),
                                &extensions(&after.own_extensions),
                            ),
                            i + 1,
                        )
                    }
                    _ => continue,
                };
                for (op, touched) in ops {
                    let (fold_before, fold_after) = folds.get_or_insert_with(|| {
                        (
                            resolve_snapshot(&scenario, k, &env),
                            resolve_snapshot(&scenario, k + 1, &env),
                        )
                    });
                    // A later file calls a method of a touched name, and the
                    // extension names it is resolved beside answer otherwise
                    // for that name across the edit.
                    let read_later = (readers..after_sources.len()).any(|j| {
                        touched.iter().any(|&n| {
                            let name = ext_name(n);
                            let gate = |fold: &ResolvedProject| {
                                fold.file(j)
                                    .preceding_extension_names()
                                    .may_have(name, false)
                            };
                            after_sources[j].contains(&format!("\"s\".{name}()"))
                                && gate(fold_before) != gate(fold_after)
                        })
                    });
                    *seen.entry((place, op, read_later)).or_default() += 1;
                }
            }
        }
    }
    let missing: Vec<Point> = [ExtensionPlace::Implementation, ExtensionPlace::Signature]
        .into_iter()
        .flat_map(|place| {
            [
                ExtensionOp::Add,
                ExtensionOp::Remove,
                ExtensionOp::Rename,
                ExtensionOp::Restatic,
            ]
            .into_iter()
            .flat_map(move |op| [false, true].map(|read_later| (place, op, read_later)))
        })
        .filter(|point| !seen.contains_key(point))
        .collect();
    assert!(
        missing.is_empty(),
        "extension-member edits the seeded scenarios never make: {missing:#?}\nmade: {seen:#?}"
    );
}

/// A declaration-free file toggled between headerless and `namespace global`
/// contributes the same surface either way, while only the headerless form
/// shadows its implicit module `List`, which decides how a later `List.map`
/// resolves; the later file must not be reused across the toggle (#1516).
#[test]
fn headerless_toggle_reuses_a_stale_suffix() {
    fn project(sources: &[(&str, &str)]) -> Vec<ProjectFile> {
        let parsed: Vec<(SourceFile, SyntaxRecovery)> = sources
            .iter()
            .map(|(_, src)| {
                let p = parse(src);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Impl(ImplFile::cast(p.root).expect("impl")),
                    recovery,
                )
            })
            .collect();
        let paths: Vec<std::path::PathBuf> = sources
            .iter()
            .map(|(n, _)| std::path::PathBuf::from(format!("/p/{n}")))
            .collect();
        let srcs: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
        parsed
            .into_iter()
            .zip(qualified_names(&srcs, &paths))
            .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
            .collect()
    }
    let env = crate::common::full_bcl_env();
    let b_src = "module B\nlet y = List.map\n";
    let mut failures = Vec::new();
    for (before, after) in [("namespace global\n", ""), ("", "namespace global\n")] {
        let prev_files = project(&[("List.fs", before), ("B.fs", b_src)]);
        let prev = resolve_project_files(&prev_files, env);
        let new_files = vec![
            project(&[("List.fs", after), ("B.fs", b_src)])[0].clone(),
            prev_files[1].clone(),
        ];
        let (incr, _reused) =
            resolve_project_files_incremental(&prev_files, &prev, &new_files, env);
        let cold = resolve_project_files(&new_files, env);
        if incr != cold {
            failures.push(format!("{before:?} -> {after:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "incremental != batch for: {failures:?}"
    );
}

// ============================================================================
// Explicit structural cases (file set changes — the generator holds it fixed)
// ============================================================================

/// A trailing file appended to the Compile order (more `new_files` than `prev`):
/// the extra file has no `prev` counterpart and must be resolved fresh, the rest
/// reused — result equal to a cold fold.
#[test]
fn appended_trailing_file_matches_cold() {
    let env = AssemblyEnv::default();
    let a = impl_file("module A\nlet x = 1\n");
    let b = impl_file("module B\nlet y = A.x\n");
    let prev_files = vec![a.clone(), b.clone()];
    let prev = resolve_project(&prev_files, &env);

    let c = impl_file("module C\nlet z = A.x\n");
    let new_files = vec![a, b, c];
    let incr = resolve_project_incremental(&prev_files, &prev, &new_files, &env);
    let cold = resolve_project(&new_files, &env);
    assert_eq!(incr, cold);
    assert_eq!(incr.len(), 3);
}

/// A file removed from the tail (fewer `new_files` than `prev`): the surviving
/// prefix is reused, and the result equals a cold fold of the shorter list.
#[test]
fn removed_trailing_file_matches_cold() {
    let env = AssemblyEnv::default();
    let a = impl_file("module A\nlet x = 1\n");
    let b = impl_file("module B\nlet y = A.x\n");
    let c = impl_file("module C\nlet z = 2\n");
    let prev_files = vec![a.clone(), b.clone(), c];
    let prev = resolve_project(&prev_files, &env);

    let new_files = vec![a, b];
    let incr = resolve_project_incremental(&prev_files, &prev, &new_files, &env);
    let cold = resolve_project(&new_files, &env);
    assert_eq!(incr, cold);
    assert_eq!(incr.len(), 2);
}

/// Editing an early file's *exports* (adding a binding shifts every later file's
/// item-id base) then editing it back must both track the cold fold — the
/// suffix cannot be reused across an export change, and reverting restores it.
#[test]
fn export_change_then_revert_matches_cold() {
    let env = AssemblyEnv::default();
    let a0 = impl_file("module A\nlet x = 1\n");
    let b = impl_file("module B\nlet y = A.x\n");
    let prev_files = vec![a0.clone(), b.clone()];
    let prev = resolve_project(&prev_files, &env);

    // Add an export to A: B's item-id base shifts, so B must be recomputed.
    let a1 = impl_file("module A\nlet w = 0\nlet x = 1\n");
    let step1_files = vec![a1, b.clone()];
    let incr1 = resolve_project_incremental(&prev_files, &prev, &step1_files, &env);
    assert_eq!(incr1, resolve_project(&step1_files, &env));

    // Revert A to its original text: reuse resumes, still equal to a cold fold.
    let new_files = vec![a0, b];
    let incr2 = resolve_project_incremental(&step1_files, &incr1, &new_files, &env);
    assert_eq!(incr2, resolve_project(&new_files, &env));
}

/// The core suffix-reuse win, pinned deterministically: a *body-only* edit to an
/// early file (its exports byte-identical) recomputes only that file and reuses
/// the entire tail verbatim. Reads the per-file reuse vector so it asserts the
/// reuse itself, not just that the result matches a cold fold (which holds even
/// with no reuse at all).
#[test]
fn body_only_edit_reuses_the_suffix() {
    let env = AssemblyEnv::default();
    let a0 = impl_file("module A\nlet a = 1\n");
    let b = impl_file("module B\nlet b = A.a\n");
    let c = impl_file("module C\nlet c = B.b\n");
    let prev_files = vec![a0, b.clone(), c.clone()];
    let prev = resolve_project(&prev_files, &env);

    // Body-only edit to A: `1` -> `(1)`. The export `A.a` is unchanged (same
    // path, ItemId, accessibility), so B and C must be reused verbatim.
    let a1 = impl_file("module A\nlet a = (1)\n");
    let new_files = vec![a1, b, c];
    let (incr, reused) =
        resolve_project_incremental_with_reuse(&prev_files, &prev, &new_files, &env);

    assert_eq!(
        reused,
        vec![false, true, true],
        "A recomputed (its tree changed); B and C reused across the export-neutral edit"
    );
    // Reuse must be an `Arc` share, not a deep clone — otherwise a keystroke still
    // pays O(occurrences) to *copy* every reused file's resolution map. A reused
    // file is the same allocation as in `prev`; the recomputed one is fresh.
    assert!(
        !Arc::ptr_eq(&prev.files()[0], &incr.files()[0]),
        "the edited file A is a fresh allocation"
    );
    assert!(
        Arc::ptr_eq(&prev.files()[1], &incr.files()[1]),
        "reused B must share prev's allocation, not be deep-cloned"
    );
    assert!(
        Arc::ptr_eq(&prev.files()[2], &incr.files()[2]),
        "reused C must share prev's allocation, not be deep-cloned"
    );
    assert_eq!(
        incr,
        resolve_project(&new_files, &env),
        "and the reused result still equals a cold fold"
    );
}

/// The contrast: an edit that changes an early file's *exports* (adding a
/// binding shifts every later file's item-id base) forces the whole suffix to be
/// recomputed — no file after the edit can be reused. Pins that reuse is
/// correctly *withheld* when it would be unsound, the flip side of
/// [`body_only_edit_reuses_the_suffix`].
#[test]
fn export_edit_recomputes_the_suffix() {
    let env = AssemblyEnv::default();
    let a0 = impl_file("module A\nlet a = 1\n");
    let b = impl_file("module B\nlet b = A.a\n");
    let c = impl_file("module C\nlet c = B.b\n");
    let prev_files = vec![a0, b.clone(), c.clone()];
    let prev = resolve_project(&prev_files, &env);

    // Add an export to A: item bases shift, so B and C cannot be reused.
    let a1 = impl_file("module A\nlet a = 1\nlet a2 = 2\n");
    let new_files = vec![a1, b, c];
    let (incr, reused) =
        resolve_project_incremental_with_reuse(&prev_files, &prev, &new_files, &env);

    assert_eq!(
        reused,
        vec![false, false, false],
        "A's export set changed, so the whole suffix is recomputed"
    );
    assert_eq!(incr, resolve_project(&new_files, &env));
}

/// The same tree, read with a *different* [`SyntaxRecovery`], is not the same
/// input — so it must not be reused.
///
/// `resolve_file`'s output is a pure function of `(file, preceding, assemblies,
/// recovery)`, and recovery is load-bearing: `Unretained` makes every
/// annotation in the file decline. Reuse keys on tree *identity*, and a tree is
/// a syntax handle that can be cloned into two `ProjectFile`s carrying different
/// readings — the bare-`ImplFile` fold entry points supply `Unretained` for the
/// very trees `resolve_project_files` gives a real reading. Without recovery in
/// the key the incremental fold serves the stale resolution and silently
/// disagrees with a cold fold, which is the one equation this file exists to
/// hold.
#[test]
fn a_different_recovery_reading_of_one_tree_is_not_reused() {
    use borzoi_sema::{ProjectFile, SourceFile, SyntaxRecovery, resolve_project_files};

    let env = AssemblyEnv::default();
    let src = "module A\nlet v : System.String = failwith \"\"\n";
    let parsed = parse(src);
    let reported = SyntaxRecovery::of(&parsed);
    // One tree, cloned — handle equality is identity, so both files are the
    // *same* tree as far as the reuse key is concerned.
    let tree = ImplFile::cast(parsed.root).expect("impl file");
    let qnof = borzoi_sema::qualified_names(
        &[SourceFile::Impl(tree.clone())],
        &[std::path::PathBuf::from("/p/A.fs")],
    );

    let prev_files = vec![ProjectFile::new(
        SourceFile::Impl(tree.clone()),
        qnof[0].clone(),
        SyntaxRecovery::Unretained,
    )];
    let new_files = vec![ProjectFile::new(
        SourceFile::Impl(tree),
        qnof[0].clone(),
        reported,
    )];

    let prev = resolve_project_files(&prev_files, &env);
    let (incr, reused) =
        borzoi_sema::resolve_project_files_incremental(&prev_files, &prev, &new_files, &env);

    assert_eq!(
        reused,
        vec![false],
        "the recovery reading changed, so the file must be recomputed"
    );
    assert_eq!(
        incr,
        resolve_project_files(&new_files, &env),
        "incremental ≡ batch"
    );
}

/// A signature slot contributes its type names to later files, so the
/// incremental fold must build it exactly as the cold fold does: extending a
/// cached prefix across a `.fsi` that declares another `T` must decline the
/// later file's bare `T`, as the cold fold does, rather than bind the
/// earlier `Lib.T`.
#[test]
fn a_signature_slot_contributes_its_types_in_the_incremental_fold() {
    use borzoi_cst::parser::parse_sig;
    use borzoi_cst::syntax::SigFile;
    use borzoi_sema::{
        ProjectFile, SourceFile, SyntaxRecovery, qualified_names, resolve_project_files,
        resolve_project_files_prefix, resolve_project_files_prefix_incremental,
    };
    let sources = [
        ("P.fs", "namespace Lib\ntype T = { X : int }\n"),
        ("A.fsi", "namespace Other\ntype T = { Y : int }\n"),
        ("B.fs", "namespace Lib\nmodule B =\n    let f (x : T) = x\n"),
        ("A.fs", "namespace Other\ntype T = { Y : int }\n"),
    ];
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = sources
        .iter()
        .map(|(name, src)| {
            if name.ends_with(".fsi") {
                let p = parse_sig(src);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Sig(SigFile::cast(p.root).expect("sig")),
                    recovery,
                )
            } else {
                let p = parse(src);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Impl(ImplFile::cast(p.root).expect("impl")),
                    recovery,
                )
            }
        })
        .collect();
    let paths: Vec<std::path::PathBuf> = sources.iter().map(|(n, _)| n.into()).collect();
    let srcs: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
    let files: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qualified_names(&srcs, &paths))
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect();
    let env = AssemblyEnv::default();
    let cold = resolve_project_files(&files, &env);
    let prefix = resolve_project_files_prefix(&files, 1, &env);
    let (extended, _) =
        resolve_project_files_prefix_incremental(&files, &prefix, &files, files.len(), &env);
    assert!(
        extended == cold,
        "extending a cached prefix across the signature differs from a cold fold"
    );
    let use_at = sources[2].1.find("T)").expect("the use");
    let at = borzoi_cst::syntax::TextRange::new(
        u32::try_from(use_at).unwrap().into(),
        u32::try_from(use_at + 1).unwrap().into(),
    );
    assert!(
        !matches!(
            cold.file(2).resolution_at(at),
            Some(Resolution::EarlierFileType { .. })
        ),
        "a signature declaring `T` contests the earlier file's `Lib.T`"
    );
}
