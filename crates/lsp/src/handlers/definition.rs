//! Find the declaration of the symbol at the cursor. For a project definition, return
//! the file and range that declare it. If we can't analyse the project, try the
//! current buffer alone.
//!
//! For a method in a referenced assembly, look for debug information in the DLL or
//! its matching `.pdb`. For a type or module, try its first method with source
//! information. An F# declaration range can supply a location when there is no
//! sequence point.
//!
//! The source can be embedded, already cached or available through SourceLink. The
//! caller handles any download. If no location is available,
//! [`super::definition_availability`] can explain why.

use crate::inbox::{Superseded, Watch, never_superseded};
use crate::uri::UriExt as _;
use crate::vfs::Vfs;
use borzoi_cst::parser::FileKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_assembly::Member;
use borzoi_assembly::pdb::embedded_portable_pdb;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{
    AssemblyEnv, EntityHandle, MemberIndex, ProjectItems, Resolution, SyntaxRecovery, resolve_file,
};
use lsp_types::{GotoDefinitionParams, GotoDefinitionResponse, Location, Position, Range, Uri};

use crate::goto_source::{
    DefinitionDocument, DefinitionSource, SourceFetcher, SourcePlan, SourceTarget,
    definition_document_for_range, definition_document_in_pdb,
    definition_source_with_range_fallback, entity_definition_document_in_pdb,
    entity_definition_source_with_range_fallback, plan_source, sidecar_pdb_matches,
    sidecar_pdb_name,
};
use crate::handlers::{
    ResolverVerdict, ServedBy, preferred_uri, range_to_lsp, resolver_verdict,
    smallest_resolution_at,
};
use crate::position::position_to_offset;
use crate::semantic::{FileResolution, LocatedFile, SemanticState};
use crate::server::State;
use crate::workspace::Workspace;

/// A go-to-definition response or a download needed before the server can reply.
#[derive(Debug)]
pub enum DefinitionOutcome {
    /// Resolved synchronously (`None` = no useful location → `Ok(null)`).
    Ready(Option<GotoDefinitionResponse>),
    /// A cold `Remote` source: the shell either fetches it on the pool (writing
    /// `dest`, replying with that file location) or — with no fetcher/pool, or a
    /// full queue, or a failed fetch — surfaces its URL for the client to open.
    Deferred(PendingFetch),
}

/// Fetch `url`, save the source to `dest` and use [`location_for_pending`] to build
/// the reply. If downloads are unavailable, try [`url_location`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFetch {
    pub url: String,
    pub dest: PathBuf,
    pub line: u32,
    pub column: u32,
}

/// A resolved referenced-assembly definition: an immediately-available location,
/// or a cold remote source the shell must fetch.
#[derive(Debug, PartialEq, Eq)]
enum Located {
    Ready(Location),
    Deferred(PendingFetch),
}

/// What a fold's answer names, before its place is worked out: a
/// declaration in a project file, or a referenced assembly's member or
/// entity. The place costs work of its own (a whole file's line index, or a
/// read of the DLL's portable PDB), so answers over several symbol sets are
/// compared as targets, and the place of the one they agree on is worked out
/// once ([`Found::locate`]).
#[derive(Debug)]
enum Found {
    /// A range of a project file, whose text is `text`.
    InFile {
        uri: Uri,
        text: Arc<str>,
        range: TextRange,
    },
    /// A member of a referenced assembly, as the env `env` names it.
    Member {
        env: Arc<AssemblyEnv>,
        parent: EntityHandle,
        idx: MemberIndex,
    },
    /// An entity of a referenced assembly, as `env` names it: a union case
    /// goes to its union, which its pickle's ranges are of.
    Entity {
        env: Arc<AssemblyEnv>,
        handle: EntityHandle,
    },
}

impl Found {
    /// Whether `self` and `other` name the same target: the same file and
    /// byte range, or the same handle in the same env (every set of a request
    /// is folded against one). Different targets are not the same even where
    /// they would lead to one place.
    fn same_target(&self, other: &Found) -> bool {
        match (self, other) {
            (
                Found::InFile { uri, range, .. },
                Found::InFile {
                    uri: other_uri,
                    range: other_range,
                    ..
                },
            ) => uri == other_uri && range == other_range,
            (
                Found::Member { env, parent, idx },
                Found::Member {
                    env: other_env,
                    parent: other_parent,
                    idx: other_idx,
                },
            ) => Arc::ptr_eq(env, other_env) && parent == other_parent && idx == other_idx,
            (
                Found::Entity { env, handle },
                Found::Entity {
                    env: other_env,
                    handle: other_handle,
                },
            ) => Arc::ptr_eq(env, other_env) && handle == other_handle,
            _ => false,
        }
    }

    /// The target's place as the client is told it: `None` where a
    /// referenced target has no source to go to.
    fn locate(self, semantic: &mut SemanticState, workspace: &Workspace) -> Option<Located> {
        match self {
            Found::InFile { uri, text, range } => Some(Located::Ready(Location {
                uri,
                range: range_to_lsp(&text, range),
            })),
            Found::Member { env, parent, idx } => {
                assembly_member_location(semantic, workspace, &env, parent, idx)
            }
            Found::Entity { env, handle } => {
                assembly_entity_location(semantic, workspace, &env, handle)
            }
        }
    }
}

/// Find the definition at the cursor. Return [`DefinitionOutcome::Deferred`] when the
/// source needs downloading.
pub fn handle(state: &mut State, params: GotoDefinitionParams) -> DefinitionOutcome {
    never_superseded(handle_watched(state, params, &Watch::unwatched()))
}

/// [`handle`], stopping at a checkpoint once `watch` sees a notification
/// ([`crate::inbox`]).
pub fn handle_watched(
    state: &mut State,
    params: GotoDefinitionParams,
    watch: &Watch,
) -> Result<DefinitionOutcome, Superseded> {
    let pos = params.text_document_position_params.position;
    let uri = params
        .text_document_position_params
        .text_document
        .uri
        .clone();
    let Some(text) = state.docs.request_text(&uri) else {
        return Ok(DefinitionOutcome::Ready(None));
    };
    let byte = position_to_offset(&text, pos);

    Ok(match project_definition(state, &uri, byte, watch)? {
        ProjectDefinition::Served(Some(Located::Deferred(pending))) => {
            DefinitionOutcome::Deferred(pending)
        }
        ProjectDefinition::Served(Some(Located::Ready(loc))) => {
            DefinitionOutcome::Ready(Some(GotoDefinitionResponse::Scalar(loc)))
        }
        ProjectDefinition::Served(None) => DefinitionOutcome::Ready(None),
        // Fallback: parse the buffer in isolation. Resolves locals/params
        // where the file is orphan (no project), the project failed to
        // evaluate, the file's path didn't match any Compile item, or the file
        // is a signature item.
        ProjectDefinition::NotServed => DefinitionOutcome::Ready(
            single_file_definition(state, &uri, &text, byte).map(GotoDefinitionResponse::Scalar),
        ),
    })
}

/// What a project's folds say of a cursor.
#[derive(Debug, PartialEq, Eq)]
enum ProjectDefinition {
    /// No project's folds serve the cursor's file: it is in no evaluated
    /// project, its project could not be resolved, or it is a signature item,
    /// which the folds leave inert. The single-file analysis answers.
    NotServed,
    /// The folds serve the file, and this is their answer: `None` where they
    /// declined the name under the cursor, recorded nothing there, or named a
    /// symbol with no source to go to. The single-file analysis reads neither
    /// the files before this one nor the project's assemblies, so a name it
    /// resolves where the folds declined is one it resolved by not looking.
    Served(Option<Located>),
}

/// Build a reply after saving the source to `dest`. Use the line and column from
/// [`PendingFetch`].
pub fn location_for_pending(dest: &Path, line: u32, column: u32) -> Option<GotoDefinitionResponse> {
    let loc = location_for_target(SourceTarget::File {
        path: dest.to_path_buf(),
        line,
        column,
    })?;
    Some(GotoDefinitionResponse::Scalar(loc))
}

/// The built-in SourceLink downloader. It is available with the `sourcelink-fetch`
/// feature.
#[cfg(feature = "sourcelink-fetch")]
pub fn default_source_fetcher() -> Option<Arc<dyn SourceFetcher>> {
    Some(Arc::new(MinreqFetcher))
}

/// Returns `None` because this build has no built-in SourceLink downloader.
#[cfg(not(feature = "sourcelink-fetch"))]
pub fn default_source_fetcher() -> Option<Arc<dyn SourceFetcher>> {
    None
}

/// Build a reply the client can open directly if the server can't download the
/// source. Only HTTPS URLs are eligible.
pub fn url_location(url: &str, line: u32, column: u32) -> Option<GotoDefinitionResponse> {
    if !is_https(url) {
        return None;
    }
    let loc = location_for_target(SourceTarget::Url {
        url: url.to_string(),
        line,
        column,
    })?;
    Some(GotoDefinitionResponse::Scalar(loc))
}

/// Turn a resolved [`DefinitionSource`] into a [`Located`]: plan where the source
/// is (no network), then either it is ready (embedded / cache-hit) or — for a
/// cold `Remote` source — a [`Located::Deferred`] *description*. The handler
/// never decides whether to fetch: the dispatch shell, which alone knows whether
/// a fetcher/pool is configured, either fetches the description or surfaces its
/// URL (so the decision can't disagree with the actual runtime fetcher).
fn locate_source(source: DefinitionSource) -> Option<Located> {
    match plan_source_with_fallback(source, &source_cache_dir(), &ephemeral_source_dir())? {
        SourcePlan::Ready(target) => location_for_target(target).map(Located::Ready),
        SourcePlan::NeedsFetch {
            url,
            dest,
            line,
            column,
        } => Some(Located::Deferred(PendingFetch {
            url,
            dest,
            line,
            column,
        })),
    }
}

/// Project-level lookup: what the folds of the project the URI belongs to say
/// of the cursor. [`ProjectDefinition::NotServed`] if the URI isn't in any
/// project, the project failed to evaluate, the URI isn't a Compile item, or
/// it is a signature item the folds say nothing of.
fn project_definition(
    state: &mut State,
    uri: &Uri,
    byte: usize,
    watch: &Watch,
) -> Result<ProjectDefinition, Superseded> {
    let Ok(path) = uri.to_file_path() else {
        return Ok(ProjectDefinition::NotServed);
    };
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(located) = semantic.locate_file_watched(&path, workspace, docs, watch)? else {
        return definition_over_symbol_sets(state, &path, uri, byte, watch);
    };
    // Only the prefix up to this file is folded: F# is order-sensitive, so the
    // use under the cursor resolves to a def in this file or an earlier one
    // (`item_def` cross-file targets an earlier file), never in the suffix.
    let Some(resolution) = semantic.file_resolution_watched(&located, workspace, docs, watch)?
    else {
        return Ok(ProjectDefinition::NotServed);
    };
    let found = fold_definition(state, &located, &resolution, uri, byte, watch)?.0;
    let State {
        semantic,
        workspace,
        ..
    } = state;
    let answer = found.and_then(|found| found.locate(semantic, workspace));
    Ok(match answer {
        // A `.fsi` Compile slot is inert in the folds, which is not a decline.
        None if located.file().file.as_impl().is_none() => ProjectDefinition::NotServed,
        answer => ProjectDefinition::Served(answer),
    })
}

/// What the symbol sets the project's build may use say of the cursor, where
/// the project is refused only for names its build may add (#1254):
///
/// - [`ProjectDefinition::Served`] with the location where every set gives
///   the same one;
/// - [`ProjectDefinition::Served`] with `None` where one set declines, gives
///   another location, or skips the code at the cursor, as a server told
///   that set's symbols would decline, so no single-file answer is given;
/// - [`ProjectDefinition::NotServed`] where the sets aren't tried, the file
///   is a signature item, or a set can't be read (refused for another
///   reason, or its references failed for a moment and the next request
///   tries again), and nothing declined: the single-file analysis answers,
///   as for any project that isn't served.
fn definition_over_symbol_sets(
    state: &mut State,
    path: &Path,
    uri: &Uri,
    byte: usize,
    watch: &Watch,
) -> Result<ProjectDefinition, Superseded> {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(sets) = semantic.locate_file_over_symbol_sets(path, workspace, docs, watch)? else {
        return Ok(ProjectDefinition::NotServed);
    };
    if sets
        .iter()
        .any(|located| located.file().file.as_impl().is_none())
    {
        return Ok(ProjectDefinition::NotServed);
    }
    // Every set reads the code at the cursor, before any is folded.
    if sets.iter().any(|located| !located.reads(byte)) {
        return Ok(ProjectDefinition::Served(None));
    }
    let mut agreed: Option<Found> = None;
    let mut unread = false;
    for located in sets {
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = state;
        let Some(resolution) =
            semantic.file_resolution_watched(&located, workspace, docs, watch)?
        else {
            unread = true;
            continue;
        };
        // References that could not be resolved this time (a restore that timed
        // out) are tried again by the next request, not by the next set, which
        // would resolve them again: the sets are left there.
        if resolution.retryable() {
            return Ok(ProjectDefinition::NotServed);
        }
        let (definition, transient) =
            fold_definition(state, &located, &resolution, uri, byte, watch)?;
        // So is an inference fold's, which builds its env again if the
        // resolution's is gone.
        if transient {
            return Ok(ProjectDefinition::NotServed);
        }
        let Some(definition) = definition else {
            return Ok(ProjectDefinition::Served(None));
        };
        if agreed
            .as_ref()
            .is_some_and(|agreed| !agreed.same_target(&definition))
        {
            return Ok(ProjectDefinition::Served(None));
        }
        agreed = Some(definition);
    }
    Ok(if unread {
        ProjectDefinition::NotServed
    } else {
        let State {
            semantic,
            workspace,
            ..
        } = state;
        ProjectDefinition::Served(agreed.and_then(|found| found.locate(semantic, workspace)))
    })
}

/// Where the folds' record at `byte` of the located file leads: `None` where
/// they declined the name there, recorded nothing, or named a symbol with no
/// source to go to. A referenced-assembly source not yet cached resolves to
/// [`Located::Deferred`] for the shell to fetch. Beside it, whether the
/// inference fold it asked, if any, ran over an env a transient failure left
/// incomplete ([`FileResolution::retryable`]).
fn fold_definition(
    state: &mut State,
    located: &LocatedFile,
    resolution: &FileResolution,
    uri: &Uri,
    byte: usize,
    watch: &Watch,
) -> Result<(Option<Found>, bool), Superseded> {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let file = resolution.file();
    let mut transient = false;
    // The served answer, in the two steps of [`served_resolution_with_range`]:
    // the resolver's first; where it leaves a member-name as
    // `Deferred(QualifiedAccess)` (a `recv.Name` inference resolves),
    // inference's member-resolution side-table (Stage 3.3b), so go-to-definition
    // on the member name behaves like a resolver-resolved `Resolution::Member`.
    // Inference runs only when the resolver's answer leaves it something to
    // decide.
    //
    // Each answer is kept with the env of the fold that recorded it
    // ([`ServedBy`]): its handles index into that env and no other. The
    // inference fold's env need not be the resolver's (an env a transient
    // failure left uncached is built afresh for each fold), so neither stands
    // in for the other.
    let (res, env) = match resolver_verdict(file, byte) {
        ResolverVerdict::Served(_, res) => (res, Arc::clone(resolution.env())),
        ResolverVerdict::Undecided(undecided) => {
            // A `.fsi` Compile slot has no implementation tree to infer over
            // (Stage 1 keeps signature slots inert), so the member-resolution
            // enrichment is impl-only; a signature buffer falls straight
            // through to the resolver's verdict.
            // Inference folds the prefix in Compile order (a receiver may be
            // an earlier file's value) and is cached per project.
            let inferred = match located.file().file.as_impl() {
                Some(_) => semantic.file_inference_watched(located, workspace, docs, watch)?,
                None => None,
            };
            transient = inferred
                .as_ref()
                .is_some_and(|inferred| inferred.resolution().retryable());
            // The file's inference, paired with the env it ran against.
            let inference = inferred
                .as_ref()
                .and_then(|inferred| Some((inferred.inferred_file()?, inferred.env())));
            // A deferred or absent verdict is D5 silence: here and in the arms
            // below.
            let Some((_, res, served_by)) = undecided.with_inference(inference) else {
                return Ok((None, transient));
            };
            let env = match served_by {
                ServedBy::Resolver => Arc::clone(resolution.env()),
                ServedBy::Inference(inferred_env) => Arc::clone(inferred_env),
            };
            (res, env)
        }
    };
    // A referenced-assembly member or entity resolves to source via its DLL's
    // portable PDB (`located` and `resolution` borrow nothing of the state, so
    // `semantic` is free to borrow again here).
    if let Resolution::Member { parent, idx } = res {
        return Ok((Some(Found::Member { env, parent, idx }), transient));
    }
    if let Resolution::Entity(handle) = res {
        return Ok((Some(Found::Entity { env, handle }), transient));
    }
    // A union case has no source position of its own in the projection — the
    // pickle's ranges are the union's — so it navigates to its union, the
    // declaration the case is written in.
    if let Resolution::UnionCase { union, .. } = res {
        return Ok((Some(Found::Entity { env, handle: union }), transient));
    }
    Ok((
        place_of_resolution(located, resolution, res, uri, docs),
        transient,
    ))
}

/// Locate the source of a referenced-assembly **method**: obtain its owning
/// DLL's portable PDB ([`pdb_image_for`] — embedded or sidecar), compute where
/// the source is ([`definition_source_in_pdb`](crate::goto_source::definition_source_in_pdb)),
/// and materialise it to a [`Location`] — a `file://` for embedded (and, behind the
/// `sourcelink-fetch` feature, fetched) source, or the source URL itself when
/// fetching is off. `None` for a non-method member, missing provenance, or any
/// read/PDB failure (D5: say nothing rather than guess).
///
/// `env` is the env of the fold that recorded `parent` and `idx`, the only one
/// they index into; `semantic` serves only the PDB-image cache.
fn assembly_member_location(
    semantic: &mut SemanticState,
    workspace: &Workspace,
    env: &AssemblyEnv,
    parent: EntityHandle,
    idx: MemberIndex,
) -> Option<Located> {
    // Only methods carry a `MethodDef` token + PDB sequence point to navigate
    // to. An F# module *value*'s getter has no sequence point, so its pickled
    // `definition_range` rides along as the fallback source position.
    let (token, range) = match env.member_at(parent, idx) {
        Member::Method(m) => (m.metadata_token, m.definition_range.clone()),
        _ => return None,
    };
    let dll = env.assembly_path(parent)?;
    let pdb_image = cached_pdb_image(semantic, workspace, dll)?;
    let source =
        definition_source_with_range_fallback(&pdb_image, token, range.as_deref()).ok()??;
    locate_source(source)
}

/// Read the DLL's embedded portable PDB, or try the matching `.pdb` beside it.
pub fn pdb_image_for(
    dll_path: &Path,
    dll_bytes: &[u8],
    observer: &borzoi_msbuild::observed::Observer,
) -> Option<Vec<u8>> {
    if let Some(image) = embedded_portable_pdb(dll_bytes).ok()? {
        return Some(image);
    }
    // No embedded PDB: follow the CodeView pointer to a sidecar `.pdb` beside
    // the DLL (only its file name is trusted — the recorded path is the absent
    // build machine's), and accept it only if its id matches.
    let sidecar = dll_path.parent()?.join(sidecar_pdb_name(dll_bytes)?);
    let bytes = borzoi_msbuild::observed::read_stamped(observer, &sidecar).ok()?;
    sidecar_pdb_matches(dll_bytes, &bytes).then_some(bytes)
}

/// The DLL's portable-PDB image ([`pdb_image_for`]), through the semantic
/// state's cache, which confirms what finding it read through `workspace`'s
/// checker before serving it.
fn cached_pdb_image(
    semantic: &mut SemanticState,
    workspace: &Workspace,
    dll: &Path,
) -> Option<Arc<[u8]>> {
    semantic.pdb_image(dll, workspace, |bytes, observer| {
        Some(Arc::<[u8]>::from(pdb_image_for(dll, bytes, observer)?))
    })
}

/// Locate the method's source document and one-based line using the assembly's debug
/// information.
pub fn member_definition_document(
    semantic: &mut SemanticState,
    workspace: &Workspace,
    env: &AssemblyEnv,
    parent: EntityHandle,
    idx: MemberIndex,
) -> Option<DefinitionDocument> {
    let (token, range) = match env.member_at(parent, idx) {
        Member::Method(m) => (m.metadata_token, m.definition_range.clone()),
        _ => return None,
    };
    let mut from_pdb = || {
        let dll = env.assembly_path(parent)?;
        let pdb_image = cached_pdb_image(semantic, workspace, dll)?;
        definition_document_in_pdb(&pdb_image, token).ok()?
    };
    // The sequence point first; a member without one (an F# module value's
    // getter) — or a DLL with no PDB at all — still reports where it is from
    // its pickled range, which needs no PDB: the range itself names the
    // document and position.
    from_pdb().or_else(|| range.as_deref().map(definition_document_for_range))
}

/// Find a type or module's source by looking up its first method with a source
/// location.
pub fn entity_definition_document(
    semantic: &mut SemanticState,
    workspace: &Workspace,
    env: &AssemblyEnv,
    handle: EntityHandle,
) -> Option<DefinitionDocument> {
    let entity = env.entity(handle);
    let tokens = entity.method_def_tokens.clone();
    let range = entity.definition_range.clone();
    let mut from_pdb = || {
        if tokens.is_empty() {
            return None;
        }
        let dll = env.assembly_path(handle)?;
        let pdb_image = cached_pdb_image(semantic, workspace, dll)?;
        entity_definition_document_in_pdb(&pdb_image, &tokens).ok()?
    };
    // The sequence point first; an entity without one — or with no methods at
    // all, or a DLL with no PDB — still reports where it is from its pickled
    // range, which needs no PDB: the range itself names the document.
    from_pdb().or_else(|| range.map(|r| definition_document_for_range(&r)))
}

/// Locate the source of a referenced-assembly **type or module**: navigate to
/// one of its methods (the lowest-rid one with a sequence point) via the owning
/// DLL's portable PDB, then materialise that to a [`Location`] — exactly as
/// [`assembly_member_location`] does for a single method, but over the entity's
/// *physical* method-token set ([`borzoi_sema::AssemblyEnv::entity`]'s
/// `method_def_tokens`). That physical set, not the resolution-oriented
/// `members`, is what lets a union/record whose only source-mapped method is a
/// projection-dropped accessor still be navigated. `None` for an entity with no
/// source-mapped method, missing provenance, or any read/PDB failure (D5: say
/// nothing rather than guess).
///
/// `env` is the env of the fold that recorded `handle`, the only one it
/// indexes into; `semantic` serves only the PDB-image cache.
fn assembly_entity_location(
    semantic: &mut SemanticState,
    workspace: &Workspace,
    env: &AssemblyEnv,
    handle: EntityHandle,
) -> Option<Located> {
    // The token sweep first; then the pickled `definition_range` when no method
    // carries a sequence point — or the entity has none (a value-only module, a
    // measure, an enum, an interface, an exception-abbreviation marker). Clone
    // both out before touching `semantic` again (the PDB-image cache borrow).
    let entity = env.entity(handle);
    let tokens = entity.method_def_tokens.clone();
    let range = entity.definition_range.clone();
    if tokens.is_empty() && range.is_none() {
        return None; // Nothing to navigate to — no methods, no pickled range.
    }
    let dll = env.assembly_path(handle)?;
    let pdb_image = cached_pdb_image(semantic, workspace, dll)?;
    let source = entity_definition_source_with_range_fallback(&pdb_image, &tokens, range.as_ref())
        .ok()??;
    locate_source(source)
}

/// Sub-namespace leaf for materialised sources under the shared cache root — a
/// sibling of the assembly-projection cache's `entities`.
const SOURCES_LEAF: &str = "sources";

/// The persistent on-disk cache directory for materialised referenced-assembly
/// sources, governed by the same `BORZOI_LSP_CACHE_DIR` knob as the
/// assembly-projection cache (a sibling `sources` sub-namespace under the shared
/// cache root). Persisting here — rather than in the OS temp dir — means a
/// fetched SourceLink source survives a reboot or temp-cleaner sweep instead of
/// being re-downloaded.
fn source_cache_dir() -> PathBuf {
    resolve_source_cache_dir(
        std::env::var_os(crate::assembly_cache::CACHE_DIR_ENV),
        crate::assembly_cache::default_cache_root(),
    )
}

/// Pure resolver for [`source_cache_dir`] (the env value and shared default root
/// injected, so it is unit-testable without touching process env):
/// - empty `BORZOI_LSP_CACHE_DIR` (caching disabled) → an ephemeral temp
///   dir;
/// - an explicit root → its `sources` sub-namespace;
/// - unset → the shared default root's `sources` leaf, or an ephemeral temp dir
///   when there is no rootable location (no `XDG_CACHE_HOME`/`HOME`).
///
/// Unlike the assembly cache, this never resolves to "disabled": the editor
/// opens the cached file directly, so *some* writable directory must exist.
/// "Disabled" therefore degrades to an ephemeral temp dir (the pre-existing
/// behaviour), keeping go-to-definition working while simply not persisting
/// across reboots.
fn resolve_source_cache_dir(
    cache_dir_env: Option<std::ffi::OsString>,
    default_root: Option<PathBuf>,
) -> PathBuf {
    match cache_dir_env {
        Some(v) if v.is_empty() => ephemeral_source_dir(),
        Some(v) => PathBuf::from(v).join(SOURCES_LEAF),
        None => default_root
            .map(|root| root.join(SOURCES_LEAF))
            .unwrap_or_else(ephemeral_source_dir),
    }
}

/// The ephemeral (OS temp) fallback directory for materialised sources — used
/// when caching is disabled or unrooted, and as the retry location when a write
/// to the persistent cache fails (e.g. a read-only cache dir), so an embedded
/// source (which has no URL to surface) can always be opened.
fn ephemeral_source_dir() -> PathBuf {
    std::env::temp_dir().join("borzoi").join(SOURCES_LEAF)
}

/// Plan a source in the persistent cache (`primary`), retrying in `fallback` if
/// planning fails. Only *embedded* source writes during planning (a remote
/// source's fetch/write is deferred to the worker), so this is the guard that a
/// read-only persistent cache dir can't swallow an embedded definition — which,
/// unlike a remote one, has no URL to fall back on. `None` only if both
/// locations fail (e.g. an unwritable temp dir too).
fn plan_source_with_fallback(
    source: DefinitionSource,
    primary: &Path,
    fallback: &Path,
) -> Option<SourcePlan> {
    match plan_source(source.clone(), primary) {
        Ok(plan) => Some(plan),
        Err(_) => plan_source(source, fallback).ok(),
    }
}

/// A [`SourceFetcher`] backed by `minreq` (a small synchronous HTTP client, TLS
/// via rustls). Compiled only with the `sourcelink-fetch` feature;
/// [`default_source_fetcher`] hands it to the dispatch pool.
#[cfg(feature = "sourcelink-fetch")]
struct MinreqFetcher;

/// Hard timeout for a SourceLink fetch. The fetch runs on the single LSP request
/// dispatch loop, so it must be bounded — a slow/stalled server times out into
/// an `Err` (→ go-to-definition yields nothing) rather than blocking every later
/// request indefinitely (correctness/availability: bound the uncertainty).
#[cfg(feature = "sourcelink-fetch")]
const SOURCELINK_FETCH_TIMEOUT_SECS: u64 = 10;

/// Cap on a fetched source body. The URL is PDB-controlled, so a hostile (or
/// broken) endpoint mustn't be able to exhaust memory/disk: the body is read
/// lazily and the fetch fails once it exceeds this. 16 MiB dwarfs any real source
/// file.
#[cfg(feature = "sourcelink-fetch")]
const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

/// Cap on the response headers / status line `minreq` buffers *before* the body
/// loop — without these a hostile endpoint could exhaust memory in the metadata
/// it reads first. Generous for any legitimate server.
#[cfg(feature = "sourcelink-fetch")]
const MAX_HEADERS_BYTES: usize = 64 * 1024;
#[cfg(feature = "sourcelink-fetch")]
const MAX_STATUS_LINE_BYTES: usize = 4 * 1024;

/// Whether `url`'s scheme is `https://` (case-insensitive). The PDB SourceLink
/// map is untrusted data, so both the fetcher ([`MinreqFetcher`]) and the
/// URL-surfacing fallback ([`url_location`]) refuse any other scheme — we never
/// fetch, nor hand the client to open, an `http://` / `file://` / arbitrary URL.
fn is_https(url: &str) -> bool {
    url.as_bytes()
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"https://"))
}

#[cfg(feature = "sourcelink-fetch")]
impl SourceFetcher for MinreqFetcher {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        use std::io::Read as _;

        // The URL comes from the referenced assembly's PDB (untrusted data), so
        // refuse anything but HTTPS — never issue a plaintext request even if the
        // SourceLink map asks for `http://`.
        if !is_https(url) {
            return Err(format!("refusing non-HTTPS SourceLink URL: {url}"));
        }
        // `with_max_redirects(0)`: don't let a redirect downgrade to `http://` or
        // otherwise escape the HTTPS check above (SourceLink raw URLs are served
        // directly, so no legitimate redirect is lost). Stream the body
        // (`send_lazy`) so an oversized response is rejected before it is fully
        // buffered, not after.
        let response = minreq::get(url)
            .with_header("User-Agent", "borzoi")
            .with_timeout(SOURCELINK_FETCH_TIMEOUT_SECS)
            .with_max_redirects(0)
            .with_max_headers_size(MAX_HEADERS_BYTES)
            .with_max_status_line_length(MAX_STATUS_LINE_BYTES)
            .send_lazy()
            .map_err(|e| format!("fetch {url}: {e}"))?;
        if response.status_code != 200 {
            return Err(format!("fetch {url}: HTTP {}", response.status_code));
        }
        // Read at most one byte past the cap: reaching it proves the body is
        // oversized without buffering the rest.
        let mut body = Vec::new();
        response
            .take(MAX_SOURCE_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|e| format!("fetch {url}: {e}"))?;
        if body.len() > MAX_SOURCE_BYTES {
            return Err(format!(
                "fetch {url}: source exceeds the {MAX_SOURCE_BYTES}-byte cap"
            ));
        }
        Ok(body)
    }
}

/// Turn a materialised [`SourceTarget`] into an LSP [`Location`] at its 1-based
/// position (converted to LSP's 0-based, zero-width range).
fn location_for_target(target: SourceTarget) -> Option<Location> {
    let (uri, line, column) = match target {
        SourceTarget::File { path, line, column } => {
            (Uri::from_file_path(&path).ok()?, line, column)
        }
        SourceTarget::Url { url, line, column } => (Uri::parse(&url).ok()?, line, column),
    };
    let pos = Position {
        line: line.saturating_sub(1),
        character: column.saturating_sub(1),
    };
    Some(Location {
        uri,
        range: Range {
            start: pos,
            end: pos,
        },
    })
}

/// Translate a project-level [`Resolution`], recorded in `resolution` for the
/// cursor's file `located`, to an LSP [`Location`]. A same-file
/// [`Resolution::Local`] keeps the *request* URI rather than reconstructing
/// one from the project's compile-item path (which can differ in casing or
/// contain `..` segments).
fn place_of_resolution(
    located: &LocatedFile,
    resolution: &FileResolution,
    res: Resolution,
    request_uri: &Uri,
    docs: &Vfs,
) -> Option<Found> {
    let parses = located.parses();
    match res {
        Resolution::Local(id) => {
            // Same file as the cursor: use the request URI verbatim. LSP
            // clients key documents by URI string, so reconstructing from
            // the compile item's path (which may differ in casing or contain
            // `..` after a `Link`) would jump to a duplicate / stale URI
            // even though the file is identical.
            let def = resolution.file().def(id);
            Some(Found::InFile {
                uri: request_uri.clone(),
                text: Arc::clone(located.text()),
                range: def.range,
            })
        }
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (other_idx, def) = resolution.project().item_def(res)?;
            // Cross-file: prefer the URI of an already-open buffer pointing
            // at the same path, so a follow-up textDocument/* request keys
            // off the URI the client originally sent. Fall back to
            // constructing a fresh `file://` URI from the path otherwise.
            let uri = preferred_uri(&parses.paths()[other_idx], docs)?;
            Some(Found::InFile {
                uri,
                text: Arc::clone(&parses.texts()[other_idx]),
                range: def.range,
            })
        }
        // Unreachable: `project_definition` intercepts referenced-assembly
        // entities and members *before* this function (routing them to
        // `assembly_entity_location` / `assembly_member_location`, which read
        // the DLL's portable-PDB source). The arm is kept only to make the match
        // exhaustive — there is no `file://` def range to translate to here.
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => None,
        Resolution::Deferred(_) | Resolution::Unresolved => None,
    }
}

/// Single-file fallback: parse the buffer in isolation and answer for
/// locals / parameters / same-file top-level bindings. Nothing else can be
/// resolved without project context: cross-file `Item`s have no `paths` to
/// translate to, and `Entity`/`Member` can't appear without an
/// `AssemblyEnv`.
fn single_file_definition(
    state: &mut State,
    uri: &Uri,
    text: &Arc<str>,
    byte: usize,
) -> Option<Location> {
    // A parse the defines verdict does not decide declines (#1246).
    let source = state.parse_buffer(uri, text, FileKind::Impl)?;
    let recovery = SyntaxRecovery::without_inference();
    let file = ImplFile::cast(source.parse()?.root.clone())?;
    let resolved = resolve_file(
        &file,
        &ProjectItems::default(),
        &super::single_file_env(),
        &recovery,
    );
    let res = smallest_resolution_at(&resolved, byte)?;
    let def = resolved.resolved_def(res)?;
    Some(Location {
        uri: uri.clone(),
        range: range_to_lsp(text, def.range),
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    /// A project of `files` (name and text) in a fresh directory, and a server
    /// over it.
    fn served(files: &[(&str, &str)]) -> (tempfile::TempDir, State, Vec<Uri>) {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let compile: String = files
            .iter()
            .map(|(name, _)| format!("<Compile Include=\"{name}\" />"))
            .collect();
        std::fs::write(
            dir.join("P.fsproj"),
            format!("<Project><ItemGroup>{compile}</ItemGroup></Project>"),
        )
        .unwrap();
        let mut state = State::new();
        state.workspace = crate::workspace::Workspace::default().with_ownership_ceiling(&dir);
        let uris = files
            .iter()
            .map(|(name, text)| {
                std::fs::write(dir.join(name), text).unwrap();
                let uri = <Uri as crate::uri::UriExt>::from_file_path(dir.join(name)).unwrap();
                state.docs.insert(uri.clone(), text.to_string());
                uri
            })
            .collect();
        (tmp, state, uris)
    }

    /// What the project's folds say in `files[file]`, `at` bytes into the
    /// first `needle` there.
    fn said_at(files: &[(&str, &str)], file: usize, needle: &str, at: usize) -> ProjectDefinition {
        let (_tmp, mut state, uris) = served(files);
        let byte = files[file].1.find(needle).expect("the needle") + at;
        crate::inbox::never_superseded(project_definition(
            &mut state,
            &uris[file],
            byte,
            &Watch::unwatched(),
        ))
    }

    /// The three results over the symbol sets: their common location; no
    /// answer, with no single-file fallback, where one declines, differs or
    /// skips the cursor's code; and the fallback where the sets aren't tried
    /// or the file is a signature item. No whole program has shown the second
    /// differ from the third: in a file that reads an undecided name the
    /// single-file analysis declines, and in one that reads none it declines
    /// every name after an `open` it can't resolve alone, which is how an
    /// earlier file reaches a name the file declares before its use. So the
    /// results are held here, where they are told apart.
    #[test]
    fn the_sets_answer_decline_or_leave_it_to_the_single_file() {
        let user = ("B.fs", "module B\nlet b = A.a\n");
        let served = |answer| matches!(answer, ProjectDefinition::Served(Some(_)));
        // Every set finds the same `a`.
        let agree = ("A.fs", "module A\n#if NET8_0\n#endif\nlet a = 1\n");
        assert!(served(said_at(&[agree, user], 1, "A.a", 2)));
        // The sets find different `a`s.
        let differ = (
            "A.fs",
            "module A\n#if NET8_0\nlet a = 1\n#else\nlet a = 2\n#endif\n",
        );
        assert_eq!(
            said_at(&[differ, user], 1, "A.a", 2),
            ProjectDefinition::Served(None)
        );
        // One set has no `a`.
        let one_has_none = (
            "A.fs",
            "module A\n#if NET8_0\nlet a = 1\n#endif\nlet z = 0\n",
        );
        assert_eq!(
            said_at(&[one_has_none, user], 1, "A.a", 2),
            ProjectDefinition::Served(None)
        );
        // The cursor is in code one set skips.
        let skipped = (
            "B.fs",
            "module B\nlet b =\n    A.\n#if NET8_0\n        a\n#else\n        a\n#endif\n",
        );
        assert_eq!(
            said_at(
                &[("A.fs", "module A\nlet a = 1\n"), skipped],
                1,
                "        a",
                8
            ),
            ProjectDefinition::Served(None)
        );
        // A signature file is left to the single-file analysis.
        let signature = ("A.fsi", "module A\nval a : int\n");
        assert_eq!(
            said_at(&[signature, agree, user], 0, "val a", 4),
            ProjectDefinition::NotServed
        );
    }

    /// Over the symbol sets, one line index is built for the answer however
    /// many sets there are: the sets' answers are compared as file and byte
    /// range, and only the one they agree on is turned into an LSP range.
    #[test]
    fn one_line_index_for_any_number_of_sets() {
        let names = ["NET8_0", "TRACE", "NULLABLE", "NETSTANDARD2_0", "NET472"];
        for k in [0, 1, 5] {
            let mut first = String::from("module A\n");
            for name in &names[..k] {
                first.push_str(&format!("#if {name}\n#endif\n"));
            }
            first.push_str("let a = 1\n");
            let files = [
                ("A.fs", first.as_str()),
                ("B.fs", "module B\nlet b = A.a\n"),
            ];
            let (_tmp, mut state, uris) = served(&files);
            let byte = files[1].1.find("A.a").unwrap() + 2;
            let (built, said) = crate::position::LineIndex::built_by(|| {
                crate::inbox::never_superseded(project_definition(
                    &mut state,
                    &uris[1],
                    byte,
                    &Watch::unwatched(),
                ))
            });
            assert!(
                matches!(said, ProjectDefinition::Served(Some(_))),
                "k = {k}: {said:?}"
            );
            assert_eq!(built, 1, "k = {k}");
        }
    }

    /// A file the sets' folds can't answer in, a signature file or one the
    /// project doesn't compile, reads the project under no set; a file they
    /// can answer in reads it under each.
    #[test]
    fn a_file_the_sets_cant_answer_in_folds_no_set() {
        let files = [
            ("A.fsi", "module A\nval a : int\n"),
            ("A.fs", "module A\n#if NET8_0\n#endif\nlet a = 1\n"),
            ("B.fs", "module B\nlet b = A.a\n"),
        ];
        let (tmp, mut state, uris) = served(&files);
        let loose = tmp.path().join("Loose.fs");
        std::fs::write(&loose, "module Loose\nlet c = 1\n").unwrap();
        let loose = <Uri as crate::uri::UriExt>::from_file_path(
            crate::observed::host_fs::canonicalize(&loose).unwrap(),
        )
        .unwrap();
        state
            .docs
            .insert(loose.clone(), "module Loose\nlet c = 1\n".to_string());
        for uri in [&uris[0], &loose] {
            let said = crate::inbox::never_superseded(project_definition(
                &mut state,
                uri,
                15,
                &Watch::unwatched(),
            ));
            assert_eq!(said, ProjectDefinition::NotServed);
            assert_eq!(state.semantic.parses_under_sets(), 0, "{uri:?}");
        }
        let said = crate::inbox::never_superseded(project_definition(
            &mut state,
            &uris[2],
            19,
            &Watch::unwatched(),
        ));
        assert!(
            matches!(said, ProjectDefinition::Served(Some(_))),
            "{said:?}"
        );
        assert_eq!(state.semantic.parses_under_sets(), 2);
    }

    /// A member name the resolver leaves to the inference fold: where that
    /// fold ran over an env a transient failure left incomplete, the sets give
    /// way to the single-file analysis, and the next request answers over the
    /// sets again. (Their answer is none: without an SDK's assemblies the
    /// inference fold finds no member of a source type.)
    #[test]
    fn an_inference_that_failed_transiently_is_tried_again() {
        let files = [
            (
                "A.fs",
                "module A\n#if NET8_0\n#endif\ntype R() =\n    member _.M = 1\n",
            ),
            ("B.fs", "module B\nlet f (r: A.R) = r.M\n"),
        ];
        let (_tmp, mut state, uris) = served(&files);
        let byte = files[1].1.find("r.M").unwrap() + 2;
        let ask = |state: &mut State| {
            crate::inbox::never_superseded(project_definition(
                state,
                &uris[1],
                byte,
                &Watch::unwatched(),
            ))
        };
        state.semantic.transient_inferences = 1;
        assert_eq!(ask(&mut state), ProjectDefinition::NotServed);
        assert_eq!(
            state.semantic.transient_inferences, 0,
            "the inference was asked"
        );
        assert_eq!(ask(&mut state), ProjectDefinition::Served(None));
    }

    /// Over symbol sets, a set whose references failed transiently gives no
    /// answer, and nor does the request, which resolves them no more: the
    /// next request resolves them again, once for every set, and answers.
    #[test]
    fn a_set_whose_references_failed_transiently_answers_on_the_next_request() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        std::fs::write(
            dir.join("P.fsproj"),
            "<Project><ItemGroup><Compile Include=\"A.fs\" /><Compile Include=\"B.fs\" /></ItemGroup></Project>",
        )
        .unwrap();
        let mut state = State::new();
        state.workspace = crate::workspace::Workspace::default().with_ownership_ceiling(&dir);
        let texts = [
            ("A.fs", "module A\n#if NET8_0\n#endif\nlet a = 1\n"),
            ("B.fs", "module B\nlet b = A.a\n"),
        ];
        let mut uris = Vec::new();
        for (name, text) in texts {
            std::fs::write(dir.join(name), text).unwrap();
            let uri = <Uri as crate::uri::UriExt>::from_file_path(dir.join(name)).unwrap();
            state.docs.insert(uri.clone(), text.to_string());
            uris.push(uri);
        }
        let ask = |state: &mut State| match handle(
            state,
            GotoDefinitionParams {
                text_document_position_params: lsp_types::TextDocumentPositionParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: uris[1].clone(),
                    },
                    position: lsp_types::Position::new(1, 10),
                },
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            },
        ) {
            DefinitionOutcome::Ready(answer) => answer,
            DefinitionOutcome::Deferred(..) => panic!("a source to fetch"),
        };
        state.semantic.fail_next_resolutions(1);
        assert_eq!(ask(&mut state), None, "a transient failure answers nothing");
        assert_eq!(
            state.semantic.env_resolutions(),
            1,
            "no other set resolves the references again"
        );
        let Some(GotoDefinitionResponse::Scalar(location)) = ask(&mut state) else {
            panic!("the next request answers");
        };
        assert_eq!(
            state.semantic.env_resolutions(),
            2,
            "one resolution, kept for both sets"
        );
        assert_eq!(location.uri, uris[0]);
        assert_eq!(location.range.start, lsp_types::Position::new(3, 4));
    }

    #[test]
    fn source_cache_dir_uses_the_persistent_root_by_default() {
        // Unset env + a shared cache root → the `sources` sub-namespace under it
        // (a sibling of the assembly cache's `entities`), so a fetched source
        // survives a reboot / temp-cleaner sweep instead of living in OS temp.
        let dir = resolve_source_cache_dir(None, Some(PathBuf::from("/home/u/.cache/borzoi")));
        assert_eq!(dir, PathBuf::from("/home/u/.cache/borzoi/sources"));
    }

    #[test]
    fn source_cache_dir_honours_an_explicit_root() {
        // `BORZOI_LSP_CACHE_DIR=/custom/cache` → `/custom/cache/sources`,
        // keeping sources out of the assembly cache's entries under that root.
        let dir = resolve_source_cache_dir(Some(OsString::from("/custom/cache")), None);
        assert_eq!(dir, PathBuf::from("/custom/cache/sources"));
    }

    #[test]
    fn disabled_or_unrooted_falls_back_to_an_ephemeral_dir() {
        // Empty env (caching disabled) ignores any default root and degrades to
        // the ephemeral temp dir; so does unset-with-no-root. A file must exist
        // for the editor to open, so go-to-definition keeps working — the source
        // simply isn't persisted across reboots.
        let disabled =
            resolve_source_cache_dir(Some(OsString::new()), Some(PathBuf::from("/ignored")));
        assert_eq!(disabled, ephemeral_source_dir());
        assert_eq!(resolve_source_cache_dir(None, None), ephemeral_source_dir());
    }

    #[test]
    fn embedded_write_falls_back_when_the_primary_dir_is_unwritable() {
        // Force the primary cache dir to be unwritable *portably* (no chmod, so
        // it holds even as root): put a regular file where the cache path's
        // ancestor must be a directory, so `create_dir_all` under it fails.
        // Embedded source must then still resolve — via the ephemeral fallback —
        // because, unlike a remote source, it has no URL to surface instead.
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("blocker");
        std::fs::write(&blocker, b"not a dir").unwrap();
        let primary = blocker.join("cache"); // parent is a file ⇒ create_dir_all errors
        let fallback = tmp.path().join("fallback");

        let source = DefinitionSource::Embedded {
            document: r"C:\src\Lib.fs".into(),
            text: "let x = 1\n".into(),
            line: 3,
            column: 5,
        };
        match plan_source_with_fallback(source, &primary, &fallback)
            .expect("embedded source resolves via the fallback dir")
        {
            SourcePlan::Ready(SourceTarget::File { path, line, column }) => {
                assert_eq!((line, column), (3, 5));
                assert!(
                    path.starts_with(&fallback),
                    "written under the fallback dir: {path:?}"
                );
                assert_eq!(
                    crate::observed::host_fs::read_to_string(&path).unwrap(),
                    "let x = 1\n"
                );
            }
            other => panic!("expected Ready(File) via fallback, got {other:?}"),
        }
    }

    #[test]
    fn remote_plans_needsfetch_under_the_primary_dir() {
        // A remote source doesn't write during planning (its fetch/write is
        // deferred to the worker), so it plans under the primary dir
        // unconditionally — the fallback is only for a failed embedded write.
        let tmp = tempfile::tempdir().unwrap();
        let primary = tmp.path().join("primary");
        let fallback = tmp.path().join("fallback");
        let source = DefinitionSource::Remote {
            document: r"D:\repo\printf.fs".into(),
            url: "https://example.com/printf.fs".into(),
            line: 42,
            column: 7,
        };
        match plan_source_with_fallback(source, &primary, &fallback).unwrap() {
            SourcePlan::NeedsFetch { dest, .. } => assert!(
                dest.starts_with(&primary),
                "remote dest under the primary dir: {dest:?}"
            ),
            other => panic!("expected NeedsFetch under primary, got {other:?}"),
        }
    }

    #[test]
    fn file_target_becomes_a_file_uri_at_zero_based_position() {
        let path = std::env::temp_dir().join("borzoi-test").join("Lib.fs");
        let target = SourceTarget::File {
            path: path.clone(),
            line: 42,
            column: 7,
        };
        let loc = location_for_target(target).expect("file target → location");
        assert_eq!(loc.uri.scheme().map(|s| s.as_str()), Some("file"));
        assert_eq!(loc.uri.to_file_path().unwrap(), path);
        // 1-based (42, 7) → 0-based (41, 6); zero-width range.
        let expected = Position {
            line: 41,
            character: 6,
        };
        assert_eq!(loc.range.start, expected);
        assert_eq!(loc.range.end, expected);
    }

    #[test]
    fn url_target_becomes_the_url_verbatim() {
        let target = SourceTarget::Url {
            url: "https://example.com/repo/printf.fs".into(),
            line: 1,
            column: 1,
        };
        let loc = location_for_target(target).expect("url target → location");
        assert_eq!(loc.uri.as_str(), "https://example.com/repo/printf.fs");
        assert_eq!(
            loc.range.start,
            Position {
                line: 0,
                character: 0
            }
        );
    }

    /// The fetcher refuses a non-HTTPS SourceLink URL *before* any network I/O —
    /// so this needs neither the network nor a feature-gated network round-trip.
    #[cfg(feature = "sourcelink-fetch")]
    #[test]
    fn minreq_fetcher_refuses_non_https_urls() {
        let err = MinreqFetcher
            .fetch("http://example.com/printf.fs")
            .expect_err("plaintext URL must be refused");
        assert!(err.contains("non-HTTPS"), "got: {err}");
    }

    /// The real `minreq` fetcher actually retrieves source over HTTPS. Network +
    /// feature-only, so it's `#[ignore]`d (CI/the offline sandbox skip it); run
    /// with `cargo test -p borzoi --features sourcelink-fetch -- --ignored`.
    #[cfg(feature = "sourcelink-fetch")]
    #[test]
    #[ignore = "requires network"]
    fn minreq_fetcher_retrieves_source_over_https() {
        // A stable, public raw URL (the F# repo's licence).
        let bytes = MinreqFetcher
            .fetch("https://raw.githubusercontent.com/dotnet/fsharp/main/License.txt")
            .expect("fetch over https");
        assert!(!bytes.is_empty(), "fetched body should be non-empty");
        assert!(
            String::from_utf8_lossy(&bytes).contains("MIT"),
            "the F# License.txt is the MIT licence"
        );
    }
}
