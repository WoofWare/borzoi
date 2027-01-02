//! Describe the symbol at the cursor. For a local name, show the declaration kind and
//! any inferred type. For an imported symbol, show the F# declaration or signature
//! and any documentation we can find.
//!
//! Some details disappear when F# code is compiled. For example, a method may use a
//! unit of measure that the DLL's method signature omits. If Borzoi can't recover the
//! types reliably, the hover explains why it leaves them out.
//!
//! If a name has no navigable definition, the hover can explain why. See
//! [`super::definition_availability`].

use crate::uri::UriExt as _;
use std::borrow::Cow;
use std::sync::Arc;

use borzoi_assembly::{
    AssemblyIdentity, Augmentation, Entity, EntityKind, Experimental, Member, Obsolete,
    SignatureUnknown, format_entity_header, format_fsharp_name, format_member,
    format_member_untyped, join_quoted,
};
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::FileKind;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile, SyntaxKind, SyntaxNode};
use borzoi_sema::{
    AssemblyEnv, DefKind, EntityHandle, InferredFile, MemberIndex, ProjectItems, Resolution,
    ResolvedFile, ResolvedProject, SemanticClass, SyntaxRecovery, Ty, UnionCaseIndex, infer_file,
    resolve_file,
};
use lsp_types::{Hover, HoverContents, HoverParams, MarkupContent, MarkupKind};

use crate::goto_source::DefinitionDocument;
use crate::handlers::definition::{entity_definition_document, member_definition_document};
use crate::handlers::definition_availability::{
    Analysis, DefinitionUnavailable, classify, classify_signature, explanation_range,
};
use crate::handlers::{
    innermost_inferred_type_with_range, range_to_lsp, served_resolution_with_range,
    smallest_resolution_with_range,
};
use crate::inbox::{Superseded, Watch, never_superseded};
use crate::position::position_to_offset;
use crate::semantic::{
    FileInference, LocatedFile, PerhapsOldBuild, ReferenceShortfall, SemanticState,
};
use crate::server::{State, path_extension};
use crate::workspace::Workspace;
use crate::xml_doc::inherit::Outcome;
use crate::xml_doc::key::DocTarget;
use crate::xml_doc::markdown::to_markdown;
use crate::xml_doc::render::render_member;
use crate::xml_doc::source::{self, ProjectDocs, SourceDoc};

/// Return a description of the symbol or explain why the server couldn't identify it.
/// A missing buffer or a cursor away from a name can yield `None`.
pub fn handle(state: &mut State, params: HoverParams) -> Option<Hover> {
    never_superseded(handle_watched(state, params, &Watch::unwatched()))
}

/// [`handle`], stopping at a checkpoint once `watch` sees a notification
/// ([`crate::inbox`]).
pub fn handle_watched(
    state: &mut State,
    params: HoverParams,
    watch: &Watch,
) -> Result<Option<Hover>, Superseded> {
    let pos = params.text_document_position_params.position;
    let uri = params
        .text_document_position_params
        .text_document
        .uri
        .clone();
    let Some(text) = state.docs.request_text(&uri) else {
        return Ok(None);
    };
    let byte = position_to_offset(&text, pos);

    let prefix = file_prefix(state, &uri, watch)?;
    let described = match &prefix {
        // The project's folds serve this file, so what they say of the cursor
        // is the answer. The single-file analysis reads neither the files
        // before this one nor the project's assemblies, so a name it resolves
        // where the folds declined is one it resolved by not looking.
        Some(prefix) if prefix.serves_implementation() => project_hover(state, prefix, &text, byte),
        // No project serves the file, or it is a signature item, which the
        // folds leave inert.
        Some(_) | None => single_file_hover(state, &uri, &text, byte),
    };
    if let Some(hover) = described {
        return Ok(Some(hover));
    }
    // Go-to-definition may find what this single-file analysis can't, so
    // hover doesn't say there is nothing to find.
    if prefix.is_none()
        && let Ok(path) = uri.to_file_path()
        && state
            .semantic
            .tries_symbol_sets(&path, &mut state.workspace, watch)?
    {
        return Ok(None);
    }
    // Nothing could *describe* the cursor. If it sits on a name we declined
    // to resolve, explain why instead of staying silent.
    Ok(definition_unavailable_hover(
        state,
        &uri,
        &text,
        byte,
        prefix.as_ref(),
    ))
}

/// What a project hover reads: the cursor's file located in its project, and
/// the prefix up to it resolved and inferred, with the env both ran against.
struct FilePrefix {
    located: LocatedFile,
    inference: FileInference,
}

impl FilePrefix {
    /// Whether the located item is an implementation file, which the folds
    /// resolve and infer. A signature item is inert in them.
    fn serves_implementation(&self) -> bool {
        self.located.file().file.as_impl().is_some()
    }
}

/// The [`FilePrefix`] of the file at `uri`, or `None` when the file can't be
/// located in an evaluated project (the callers then fall back to
/// single-file analysis).
fn file_prefix(
    state: &mut State,
    uri: &lsp_types::Uri,
    watch: &Watch,
) -> Result<Option<FilePrefix>, Superseded> {
    let Ok(path) = uri.to_file_path() else {
        return Ok(None);
    };
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(located) = semantic.locate_file_watched(&path, workspace, docs, watch)? else {
        return Ok(None);
    };
    // Only the prefix up to this file is folded: F# is order-sensitive, so the
    // hovered name (and any cross-file `Item` / earlier binder it resolves to)
    // lives in this file or an earlier one — the suffix fold can't change this
    // file's answer. The project's `AssemblyEnv` is an input to inference
    // (Stage 3.3a: a member access `recv.Name` resolves the member against
    // it) and to rendering an `Entity` / `Member` resolution, which reads it
    // through the inference fold that recorded the handles
    // ([`FileInference::env`]).
    let Some(inference) = semantic.file_inference_watched(&located, workspace, docs, watch)? else {
        return Ok(None);
    };
    Ok(Some(FilePrefix { located, inference }))
}

/// Whether a position was classified against a real evaluated project. Lets
/// [`definition_unavailable_hover`] fall back to single-file classification
/// *only* when the file truly isn't in a project — never re-classifying (with a
/// misleading "degraded" note) a project position that simply had nothing to say.
enum ProjectClassify {
    /// The file isn't in an evaluated project; try single-file classification.
    NotInProject,
    /// The file is a signature Compile item of an evaluated project, which is
    /// resolved on its own; classify it single-file, without blaming the
    /// project.
    Signature,
    /// The file is in an evaluated project; this is the authoritative answer
    /// (`Some` explanation, or `None` = nothing name-like here).
    InProject(Option<Hover>),
}

/// Explain why go-to-definition finds nothing at the cursor, preferring project
/// context (authoritative, no degraded note) and falling back to single-file
/// classification for an orphan / unevaluated-project buffer.
fn definition_unavailable_hover(
    state: &mut State,
    uri: &lsp_types::Uri,
    text: &Arc<str>,
    byte: usize,
    prefix: Option<&FilePrefix>,
) -> Option<Hover> {
    match project_unavailable(prefix, text, byte) {
        ProjectClassify::InProject(hover) => hover,
        ProjectClassify::NotInProject => {
            single_file_unavailable(state, uri, text, byte, Analysis::SingleFile)
        }
        ProjectClassify::Signature => {
            single_file_unavailable(state, uri, text, byte, Analysis::Signature)
        }
    }
}

/// Classify the cursor against the project's resolution (non-degraded). Returns
/// [`ProjectClassify::NotInProject`] whenever the file can't be located in an
/// evaluated project, so the caller falls back to single-file mode.
fn project_unavailable(prefix: Option<&FilePrefix>, text: &str, byte: usize) -> ProjectClassify {
    // Only this file's own resolution is inspected, from the prefix up to it —
    // the same slice as `project_hover`, folded against the same env.
    let Some(FilePrefix { located, inference }) = prefix else {
        return ProjectClassify::NotInProject;
    };
    let file = inference.resolution().file();
    // A `.fsi` Compile slot is inert in Stage 1 (no resolutions, no impl
    // tree); the caller classifies a signature buffer single-file.
    let Some(impl_file) = located.file().file.as_impl() else {
        return ProjectClassify::Signature;
    };
    // The explanation must be about the verdict the LSP would *act* on, and
    // go-to-definition acts on inference's member resolution where the resolver
    // deferred. The project's inference fold is cached, so this reads the
    // pass `project_hover` already ran.
    let inferred = inference.inferred_file();
    let root = impl_file.syntax();
    ProjectClassify::InProject(unavailable_hover(
        file,
        inferred,
        root,
        text,
        byte,
        inference.resolution().reference_shortfall(),
        inference.resolution().left_out(),
    ))
}

/// Single-file classification, for an orphan / unevaluated-project buffer or
/// a signature file — mirrors [`single_file_hover`]'s parse + resolve, then
/// classifies under `analysis`, which says why cross-file and assembly symbols
/// are out of reach.
fn single_file_unavailable(
    state: &mut State,
    uri: &lsp_types::Uri,
    text: &Arc<str>,
    byte: usize,
    analysis: Analysis,
) -> Option<Hover> {
    let (unavailable, range) = single_file_unavailable_reason(state, uri, text, byte, analysis)?;
    Some(make_hover(unavailable.explain(), text, range))
}

/// What [`single_file_unavailable`] explains, and the range it anchors the
/// explanation on.
pub(crate) fn single_file_unavailable_reason(
    state: &mut State,
    uri: &lsp_types::Uri,
    text: &Arc<str>,
    byte: usize,
    analysis: Analysis,
) -> Option<(DefinitionUnavailable, TextRange)> {
    // A parse the defines verdict does not decide declines (#1246).
    let source = state.parse_buffer(uri, text, FileKind::Impl)?;
    let file = ImplFile::cast(source.parse()?.root.clone())?;
    let resolved = super::resolve_alone(&file);
    single_file_unavailable_reason_in(state, uri, text, byte, analysis, &file, &resolved)
}

/// [`single_file_unavailable_reason`] over `file`, the buffer's
/// implementation parse, and `resolved`, its resolution alone
/// ([`super::resolve_alone`]), which the caller already made: a signature
/// buffer the implementation grammar does not explain is parsed again under
/// the signature grammar, and nothing else is parsed or resolved.
pub(crate) fn single_file_unavailable_reason_in(
    state: &mut State,
    uri: &lsp_types::Uri,
    text: &Arc<str>,
    byte: usize,
    analysis: Analysis,
    file: &ImplFile,
    resolved: &ResolvedFile,
) -> Option<(DefinitionUnavailable, TextRange)> {
    // No project, so no assembly env worth inferring against: the member
    // side-table would be empty anyway. The env read nothing, which
    // `analysis` already says, so no reference shortfall is added.
    if let Some(unavailable) = classify(resolved, None, file.syntax(), byte, analysis)
        .map(|unavailable| unavailable.in_env(None))
        && let Some(range) = explanation_range(resolved, None, file.syntax(), byte)
    {
        return Some((unavailable, range));
    }
    if !is_signature_buffer(uri) {
        return None;
    }
    // A signature buffer is resolved through the implementation grammar, as
    // go-to-definition resolves it, so a name both grammars read alike (a type
    // abbreviation's target) is explained the same way. Where that grammar
    // loses the name (`val f : …`, whose `val` it reads as a stray token), the
    // signature grammar still finds the identifier; nothing resolved it.
    let source = state.parse_buffer(uri, text, FileKind::Sig)?;
    classify_signature(&source.parse()?.root, byte, analysis)
}

/// Whether `uri` names a signature file (`.fsi`), which is read under the
/// signature grammar — the same test the diagnostics path uses.
fn is_signature_buffer(uri: &lsp_types::Uri) -> bool {
    path_extension(uri).as_deref() == Some("fsi")
}

/// Turn a [`classify`] verdict into an explanatory hover, anchored to the
/// symbol / identifier it concerns. `None` when there's nothing to explain.
/// `shortfall` is why the env `file` was resolved against is incomplete,
/// where it is
/// ([`DefinitionUnavailable::in_env`](super::definition_availability::DefinitionUnavailable::in_env)),
/// and `left_out` the builds that were found and not read into it.
fn unavailable_hover(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    root: &SyntaxNode,
    text: &str,
    byte: usize,
    shortfall: Option<ReferenceShortfall>,
    left_out: &[PerhapsOldBuild],
) -> Option<Hover> {
    let explanation = classify(file, inferred, root, byte, Analysis::Project)?
        .in_env(shortfall)
        .beside(left_out);
    let range = explanation_range(file, inferred, root, byte)?;
    Some(make_hover(explanation.explain(), text, range))
}

/// Project-level hover: the cursor's file is in a fully-evaluated project,
/// so we can resolve cross-file `Item`s and assembly entities too.
fn project_hover(state: &mut State, prefix: &FilePrefix, text: &str, byte: usize) -> Option<Hover> {
    let FilePrefix { located, inference } = prefix;
    let State {
        semantic,
        workspace,
        ..
    } = state;
    let resolved = inference.resolution().project();
    let env = inference.env();
    let file = inference.resolution().file();
    // A `.fsi` Compile slot is inert in Stage 1 (no resolutions, no impl tree
    // to infer over): the caller answers a signature buffer single-file.
    let impl_file = located.file().file.as_impl()?;

    // Inference is folded over the prefix in Compile order (a use of an earlier
    // file's value takes the type that file published) and cached: it enriches
    // a resolved-name hover with the binder's type, may stand in for the
    // resolver at a member name, and serves the literal fallback below. The
    // fold skips an implementation that repeats an earlier one's identity
    // (`InferredProject::file`): FCS rejects that file whole (FS0239) and
    // checks nothing in it, so hover describes nothing in it either (#1598).
    let inferred = inference.inferred_file()?;

    // The name under the cursor is the one the serving precedence serves
    // ([`served_resolution_with_range`]), as go-to-definition and
    // find-references read it: the resolver's answer, else inference's member
    // resolution where it may stand in (where the resolver left a member name
    // `recv.Name` as `Deferred(QualifiedAccess)`, so hover on `Length` in
    // `s.Length` shows the member), else the resolver's deferral. Both folds
    // ran against `env`, so it renders either's handles. A served answer with
    // no body (a deferral) falls to the fallback below.
    if let Some((range, res)) = served_resolution_with_range(file, Some(inferred), byte) {
        // Entity/member resolutions render against the inference fold's
        // `AssemblyEnv`; a plain local/value renders its inferred type. The
        // prefix is owned, so `semantic` is free to re-borrow here — the same
        // discipline `project_definition` uses.
        let body = if matches!(
            res,
            Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
        ) {
            hover_body(semantic, workspace, resolved, file, res, env, None)
        } else {
            // An in-file binder's type is this file's; a preceding file's
            // top-level value's is what that file published for it.
            let ty = file
                .resolved_def_id(res)
                .and_then(|def| inferred.def_type(def))
                .or_else(|| match res {
                    Resolution::Item(id) if !file.owns_item(id) => {
                        inference.inference().item_type(id).ok()
                    }
                    _ => None,
                });
            hover_body(semantic, workspace, resolved, file, res, env, ty).map(|mut body| {
                body.documentation = source_documentation(
                    located.parses().files(),
                    resolved,
                    env,
                    located.index(),
                    range,
                    res,
                );
                body
            })
        };
        if let Some(body) = body {
            return Some(make_hover(body, text, range));
        }
    }

    // Fallback: an inferred expression type (a literal or a tuple), where the
    // served name, if any, has no body.
    let root = impl_file.syntax();
    let (range, ty) = innermost_inferred_type_with_range(inferred, root, byte)?;
    Some(make_hover(
        literal_hover_body(env, text, root, range, ty),
        text,
        range,
    ))
}

/// Single-file fallback for orphan / partial-project buffers. Without
/// project context, only locals/parameters and same-file top-level
/// bindings yield a useful hover.
fn single_file_hover(
    state: &mut State,
    uri: &lsp_types::Uri,
    text: &Arc<str>,
    byte: usize,
) -> Option<Hover> {
    let source = state.parse_buffer(uri, text, FileKind::Impl)?;
    let parse = source.parse()?;
    // The whole ladder: no compiler is known to check this buffer. An orphan
    // `.fs` file belongs to no build, and `dotnet fsi` runs a script with the
    // SDK it resolves from its working directory, not the script's, so the
    // SDK the file's directory resolves names no compiler that must check it.
    // A project's own file that falls back here is held to the whole ladder
    // too, which can only withhold a reading.
    let recovery = SyntaxRecovery::of_guessed_version(
        parse,
        text,
        source.symbols(),
        FileKind::Impl,
        LanguageVersion::MIN,
    );
    let file = ImplFile::cast(parse.root.clone())?;
    // Single-file (orphan) hover: no project, so no referenced assemblies —
    // member-access typing has no env to resolve into and simply defers.
    let env = super::single_file_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(
        &file,
        &resolved,
        &env,
        &borzoi_sema::PrecedingTypes::default(),
    );

    // Name resolution first (locals / same-file top-level bindings), enriched
    // with the binder's inferred type when we have one.
    if let Some((range, res)) = smallest_resolution_with_range(&resolved, byte)
        && let Some(def) = resolved.resolved_def(res)
    {
        let ty = resolved
            .resolved_def_id(res)
            .and_then(|d| inferred.def_type(d));
        return Some(make_hover(
            format_def(&env, &def.spelling(&env), def.kind, ty),
            text,
            range,
        ));
    }

    // Fallback: inferred expression type (a literal or a tuple) — works on an
    // orphan buffer from the single-file resolution we just computed.
    let (range, ty) = innermost_inferred_type_with_range(&inferred, file.syntax(), byte)?;
    Some(make_hover(
        literal_hover_body(&env, text, file.syntax(), range, ty),
        text,
        range,
    ))
}

/// Format a hover body for the project-resolved `Resolution`. `None` when
/// the resolution doesn't carry surfaceable detail today (deferred /
/// unresolved). `ty` is the binder's inferred type (for the `Local` / `Item`
/// value arms; `None` when inference deferred it or the symbol isn't a binder).
/// `env` must be the env `resolved` was folded against: the referenced-assembly
/// arms ([`Resolution::Entity`] / [`Resolution::Member`]) read the symbol from
/// it, and the binder arms read the definition's spelling from its name
/// table. The two referenced-assembly arms also carry the symbol's XML
/// documentation, where the `.xml` beside its DLL has an entry for it.
#[allow(clippy::too_many_arguments)]
fn hover_body(
    semantic: &mut SemanticState,
    workspace: &Workspace,
    resolved: &ResolvedProject,
    file: &ResolvedFile,
    res: Resolution,
    env: &Arc<AssemblyEnv>,
    ty: Option<&Ty>,
) -> Option<HoverBody> {
    match res {
        Resolution::Local(id) => {
            let def = file.def(id);
            Some(format_def(env, &def.spelling(env), def.kind, ty).into())
        }
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (_, def) = resolved.item_def(res)?;
            Some(format_def(env, &def.spelling(env), def.kind, ty).into())
        }
        Resolution::Entity(handle) => {
            let mut body = entity_hover_label(env, handle);
            append_defined_in(
                &mut body,
                entity_definition_document(semantic, workspace, env, handle),
            );
            Some(HoverBody {
                signature: body,
                documentation: documentation(semantic, env, DocTarget::Entity(handle)),
            })
        }
        Resolution::Member { parent, idx } => {
            let mut body = member_hover_label(env, parent, idx);
            append_defined_in(
                &mut body,
                member_definition_document(semantic, workspace, env, parent, idx),
            );
            Some(HoverBody {
                signature: body,
                documentation: documentation(semantic, env, DocTarget::Member { parent, idx }),
            })
        }
        // No definition document: the pickle records where the *union* is
        // declared, not the case, and naming the union's line as the case's
        // would be a confident wrong answer.
        Resolution::UnionCase { union, case } => Some(HoverBody {
            signature: assembly_union_case_hover_label(env, union, case),
            documentation: None,
        }),
        Resolution::Deferred(_) | Resolution::Unresolved => None,
    }
}

/// The rendered XML documentation of a referenced-assembly symbol, or `None`
/// when the lookup found none — for whichever of the reasons [`DocLookup`](crate::xml_doc::lookup::DocLookup)
/// distinguishes, which is logged — or the entry renders to nothing. Its
/// `<inheritdoc>` elements are expanded where that can be done exactly; where
/// it cannot, the entry renders unexpanded, with the marker in place, and the
/// typed reason is logged.
fn documentation(
    semantic: &mut SemanticState,
    env: &Arc<AssemblyEnv>,
    target: DocTarget,
) -> Option<RenderedDoc> {
    match semantic.xml_doc(env, target) {
        Ok(expansion) => {
            if let Outcome::Declined(why) = &expansion.outcome {
                tracing::debug!(?target, ?why, "<inheritdoc> not expanded");
            }
            let (blocks, report) = render_member(&expansion.member);
            if !report.unknown_tags.is_empty()
                || report.unresolved_inheritdoc
                || report.unresolved_include
            {
                tracing::debug!(
                    ?target,
                    ?report,
                    "XML documentation rendered with fallbacks"
                );
            }
            RenderedDoc::new(to_markdown(&blocks))
        }
        Err(other) => {
            tracing::debug!(?target, outcome = ?other, "no XML documentation");
            None
        }
    }
}

/// The rendered `///` documentation of a project-local symbol — what `res`, the
/// occurrence at `at` in Compile-order file `from`, resolves to — or `None` when FCS
/// attaches none, it is blank, or we cannot establish exactly what FCS attaches
/// (each reason logged; see [`SourceDoc`]).
fn source_documentation(
    files: &[borzoi_sema::ProjectFile],
    resolved: &ResolvedProject,
    env: &AssemblyEnv,
    from: usize,
    at: TextRange,
    res: Resolution,
) -> Option<RenderedDoc> {
    match ProjectDocs::new(files, resolved, env).doc(from, at, res)? {
        SourceDoc::Attached(lines) => match source::member_element(&lines) {
            Ok(member) => {
                let (blocks, report) = render_member(&member);
                if !report.unknown_tags.is_empty()
                    || report.unresolved_inheritdoc
                    || report.unresolved_include
                {
                    tracing::debug!(
                        ?res,
                        ?report,
                        "source documentation rendered with fallbacks"
                    );
                }
                RenderedDoc::new(to_markdown(&blocks))
            }
            Err(why) => {
                tracing::debug!(?res, ?why, "source documentation not rendered");
                None
            }
        },
        SourceDoc::Declined(why) => {
            tracing::debug!(?res, ?why, "source documentation declined");
            None
        }
    }
}

/// A hover's Markdown: the signature-and-provenance text this module builds,
/// and, for a referenced-assembly or project-local symbol, its rendered
/// documentation.
///
/// They are kept apart until [`make_hover`] joins them because they are checked
/// differently: the signature is subject to [`quotes_are_fenced`], a whole-text
/// heuristic that is meaningful only because nothing in it is free-form, while
/// the documentation is author prose (F# examples in it legitimately carry
/// `` `` `` runs) whose Markdown faithfulness is proven by the renderer's own
/// round-trip property instead.
struct HoverBody {
    signature: String,
    documentation: Option<RenderedDoc>,
}

impl From<String> for HoverBody {
    fn from(signature: String) -> Self {
        HoverBody {
            signature,
            documentation: None,
        }
    }
}

/// Markdown produced by [`to_markdown`] from a documentation tree — never empty.
/// Only [`RenderedDoc::new`] makes one, so a hover cannot attach documentation
/// text that did not come through the escaping printer.
struct RenderedDoc(String);

impl RenderedDoc {
    fn new(markdown: String) -> Option<Self> {
        (!markdown.trim().is_empty()).then_some(RenderedDoc(markdown))
    }
}

/// Append a `Defined in …` paragraph to a referenced-assembly hover body when
/// the PDB told us where the symbol is declared. A no-op when there's no
/// location (no PDB, no sequence point) — the rest of the hover (signature,
/// declaring type, provenance) still stands.
fn append_defined_in(body: &mut String, document: Option<DefinitionDocument>) {
    if let Some(document) = document {
        body.push_str("\n\n");
        body.push_str(&defined_in_line(&document));
    }
}

/// ``Defined in `<file>`, line <n>`` — the source origin of a referenced-assembly
/// symbol, for when we know *where* it is but can't open it (no embedded source
/// / SourceLink). Only the document's file name is shown: the recorded path is
/// the build machine's absolute path ([`file_name_of`]), useless on this host.
fn defined_in_line(document: &DefinitionDocument) -> String {
    format!(
        "Defined in {}, line {}",
        code_span(file_name_of(&document.document)),
        document.line
    )
}

/// The final path component of `path`, splitting on both `/` and `\` (a PDB
/// document path is usually a *Windows* absolute path, which `std::path` on a
/// Unix host would not split). Falls back to the whole string if it has no
/// separator.
fn file_name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A string that has been through [`code_span`], and so is safe to place in a
/// Markdown paragraph even if it contains F# backticks.
///
/// Only [`code_span`] constructs one. Every line of a hover body that carries a
/// rendered F# name — head or context — is typed as this, so a new line added
/// later cannot skip the fencing and silently have its quotes eaten: that is a
/// compile error rather than a rendering nobody looks at twice.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Fenced(String);

impl PartialEq<&str> for Fenced {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl std::fmt::Display for Fenced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Wrap `content` in a Markdown code span that shows it, whatever it holds.
///
/// A span is always one line: each control character and line separator is
/// written as its escape (`\n` as a backslash and an `n`). Use [`code_block`] for
/// text that is meant to have several lines.
///
/// A code span may not contain a backtick run as long as its own fence, and F#'s
/// quoted identifiers are made of backticks (`` ``Circle Case`` ``): the usual
/// single-backtick wrapper would end the span in the middle of the name. The
/// fence is therefore longer than the longest run inside, and at least three if
/// there's any: [`quotes_are_fenced`] takes a run of two for quotes that nothing
/// fences. CommonMark strips one space from each end if there's one at both, so
/// a content that starts or ends with a backtick, or that has a space at both
/// ends, gets one more on *both* sides. Nothing at all is shown as a space.
pub(super) fn code_span(content: &str) -> Fenced {
    let content = escape_controls(content, |_| false);
    if content.is_empty() {
        return Fenced("` `".to_owned());
    }
    let fence = "`".repeat(match longest_backtick_run(&content) {
        0 => 1,
        run => (run + 1).max(3),
    });
    let only_spaces = content.chars().all(|c| c == ' ');
    let spaces_at_both_ends = content.starts_with(' ') && content.ends_with(' ') && !only_spaces;
    let backtick_at_an_end = content.starts_with('`') || content.ends_with('`');
    let pad = if backtick_at_an_end || spaces_at_both_ends {
        " "
    } else {
        ""
    };
    Fenced(format!("{fence}{pad}{content}{pad}{fence}"))
}

/// Wrap F# source of several lines in a Markdown code block whose fence is long
/// enough to hold it. Control characters other than line breaks and tabs are
/// written as their escapes.
fn code_block(content: &str) -> String {
    let content = content.replace("\r\n", "\n");
    let content = escape_controls(&content, |c| matches!(c, '\n' | '\t'));
    let fence = "`".repeat((longest_backtick_run(&content) + 1).max(3));
    format!("{fence}fsharp\n{content}\n{fence}")
}

/// The length of the longest run of backticks in `text`.
fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// `text` with each control character, and each character that Unicode has to
/// separate lines or paragraphs, written as its escape, unless `keep` holds.
fn escape_controls(text: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) && !keep(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Format the declaration, containing namespace and assembly for a referenced type or
/// module. For example, the label for `List<'T>` includes the class name and the
/// namespace `System.Collections.Generic`.
///
/// This label doesn't include the XML documentation. The hover handler looks that up
/// separately.
pub fn entity_hover_label(env: &AssemblyEnv, handle: EntityHandle) -> String {
    if env.entity_class(handle) == Some(SemanticClass::UnionCase) {
        return union_case_hover_label(env, handle);
    }
    let entity = env.entity(handle);
    let head = code_span(&format_entity_header(entity));
    assemble_body(
        head,
        entity_context(entity),
        &entity.assembly,
        entity.obsolete.as_ref(),
        entity.experimental.as_ref(),
    )
}

/// Hover body for a **field-carrying union case** of a referenced assembly —
/// e.g.
///
/// ```text
/// `union case Choice1Of2`
///
/// in Microsoft.FSharp.Core.Choice<'T1, 'T2>
///
/// from FSharp.Core v9.0.0.0
/// ```
///
/// fsc compiles such a case to a nested class, so the projected entity carries
/// [`EntityKind::Class`] and nothing of its own says "case"; the fact lives on
/// the *parent* union and reaches us through
/// [`AssemblyEnv::entity_class`](borzoi_sema::AssemblyEnv::entity_class), which
/// is deliberately the same predicate the semantic-token classifier asks. One
/// predicate means the two surfaces cannot drift into calling one handle a class
/// and a union case (the defect this arm fixes), and its declines — a
/// non-authoritative F# signature, a union whose cases could not be recovered —
/// are inherited rather than restated here.
///
/// Deliberately *not* [`format_entity_header`]: a nested type re-declares its
/// enclosing type's generic parameters as its own, so the carrier's are the
/// union's and the header would render `union case Choice1Of2<'T1, 'T2>` — type
/// parameters on a case name, which F# never writes. They belong to the union,
/// which is where the context line renders them. The name itself still goes
/// through [`format_fsharp_name`], as every other declaration head does: a case
/// may be declared with a quoted identifier, and its metadata name then carries
/// the spaces (`` union case ``Circle Case`` ``).
///
/// An `[<Obsolete>]` / `[<Experimental>]` marker on the *case* never surfaces:
/// fsc puts a case's attributes on its `New<Case>` maker method, which is not in
/// [`Entity::members`] at all (a union's constructors live in `union_cases`), so
/// neither the carrier nor its union carries the marker — checked against a
/// purpose-built `[<Obsolete>]`-cased union, whose carrier projects
/// `obsolete: None`. The entity's own markers are still passed through: they are
/// empty today, and reading them keeps this arm honest if that changes.
///
/// [`Entity::members`]: borzoi_assembly::Entity::members
///
/// [`EntityKind::Class`]: borzoi_assembly::EntityKind::Class
fn union_case_hover_label(env: &AssemblyEnv, handle: EntityHandle) -> String {
    let entity = env.entity(handle);
    let name = format_fsharp_name(entity.source_name.as_deref().unwrap_or(&entity.name));
    // The case's payload (`of string * SynStringKind * range`) is not rendered:
    // it survives only as the carrier's generated `Item`/`ItemN` (or named-field)
    // properties, and reconstructing an `of` clause from those is a guess. An
    // absent payload under-states the case; a wrong one misreports it.
    let head = code_span(&format!("union case {name}"));
    let context = declaring_union(env, handle)
        .map(|union| format!("in {}", code_span(&entity_fqn(env, union))));
    assemble_body(
        head,
        context,
        &entity.assembly,
        entity.obsolete.as_ref(),
        entity.experimental.as_ref(),
    )
}

/// Describe one case of an imported union by its index in the published case list.
pub fn assembly_union_case_hover_label(
    env: &AssemblyEnv,
    union: EntityHandle,
    case: UnionCaseIndex,
) -> String {
    let head = code_span(&format!(
        "union case {}",
        format_fsharp_name(env.union_case_name(union, case))
    ));
    let context = format!("in {}", code_span(&entity_fqn(env, union)));
    assemble_body(head, Some(context), &env.entity(union).assembly, None, None)
}

/// The union a case carrier is nested in — the last entity before `handle` on
/// its enclosing chain. `None` only if `handle` is unreachable from any
/// top-level type (which [`AssemblyEnv::enclosing_chain`] reports as a one-entry
/// chain), leaving the case to render without a context line rather than
/// inventing a declaring type.
///
/// [`AssemblyEnv::enclosing_chain`]: borzoi_sema::AssemblyEnv::enclosing_chain
fn declaring_union(env: &AssemblyEnv, handle: EntityHandle) -> Option<EntityHandle> {
    let chain = env.enclosing_chain(handle);
    let (last, rest) = chain.split_last()?;
    debug_assert_eq!(
        *last, handle,
        "the chain ends at the entity it was asked for"
    );
    rest.last().copied()
}

/// The entity context line: `<kind>, in <namespace>` — the kind (only when the
/// declaration keyword doesn't already carry it) and the declaring namespace.
/// `None` for a global-namespace entity whose keyword is the kind (e.g. a
/// top-level `module`).
fn entity_context(entity: &Entity) -> Option<String> {
    let namespace = join_quoted(entity.namespace.iter().map(String::as_str));
    match (entity_qualifier(entity), namespace.is_empty()) {
        (Some(kind), false) => Some(format!("{kind}, in {}", code_span(&namespace))),
        (Some(kind), true) => Some(kind.to_string()),
        (None, false) => Some(format!("in {}", code_span(&namespace))),
        (None, true) => None,
    }
}

/// The kind word for the context line, for the kinds the `type` keyword
/// collapses. `None` when the declaration head already conveys the kind — a
/// `module` / `exception` keyword, or the `[<Struct>]` / `[<Measure>]` attribute.
fn entity_qualifier(entity: &Entity) -> Option<&'static str> {
    match entity.kind {
        EntityKind::Module | EntityKind::Exception | EntityKind::Struct | EntityKind::Measure => {
            None
        }
        other => Some(entity_kind_word(other)),
    }
}

/// Format the signature and declaring type for a referenced member, for example
/// `member Add: item: 'T -> unit` on `System.Collections.Generic.List<'T>`. If we
/// can't recover the types reliably, show the member's name and an explanation from
/// [`TypesWithheld`].
pub fn member_hover_label(env: &AssemblyEnv, parent: EntityHandle, idx: MemberIndex) -> String {
    let entity = env.entity(parent);
    let member = env.member_at(parent, idx);
    // The signature is read off the member's IL, which erases units of measure:
    // a member declared `float<m>` reads as `float`. It is shown only where the
    // declaring entity's F# signature proves no measure was erased, and where
    // the member's argument groups are known; elsewhere the head names the
    // member without claiming a type.
    let signature = if env.member_types_keep_their_measures(parent) {
        format_member(member, entity).map_err(TypesWithheld::from)
    } else {
        Err(TypesWithheld::Measures)
    };
    let head = code_span(&match &signature {
        Ok(signature) => signature.clone(),
        Err(_) => format_member_untyped(member, entity),
    });
    let mut context = match member_qualifier(member) {
        Some(qualifier) => format!("{qualifier}, in {}", code_span(&entity_fqn(env, parent))),
        None => format!("in {}", code_span(&entity_fqn(env, parent))),
    };
    if let Err(why) = signature {
        context.push_str("\n\n");
        context.push_str(why.paragraph());
    }
    assemble_body(
        head,
        Some(context),
        &entity.assembly,
        member_obsolete(member),
        member_experimental(member),
    )
}

/// The words every paragraph a member hover writes in place of its types
/// begins with.
pub const TYPES_WITHHELD_MARKER: &str = "Types not shown: ";

/// [`TypesWithheld`], its [`ALL`](TypesWithheld::ALL) and each reason's
/// paragraph, from one list, so that no reason can be left out of `ALL` or
/// lack a paragraph.
macro_rules! types_withheld {
    ($($(#[$doc:meta])* $reason:ident => $why:literal,)*) => {
        /// Why a hover shows the member name without its types.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum TypesWithheld {
            $($(#[$doc])* $reason,)*
        }

        impl TypesWithheld {
            /// Every reason.
            pub const ALL: [TypesWithheld; [$(stringify!($reason)),*].len()] =
                [$(TypesWithheld::$reason),*];

            /// The explanation to show after the member name, starting with
            /// [`TYPES_WITHHELD_MARKER`].
            pub fn paragraph(self) -> &'static str {
                match self {
                    $(TypesWithheld::$reason => concat!("Types not shown: ", $why),)*
                }
            }
        }
    };
}

types_withheld! {
    /// [`AssemblyEnv::member_types_keep_their_measures`] does not hold: the
    /// compiled signature may have dropped a unit of measure.
    Measures => "they are read from the compiled signature, which drops units of \
                 measure, and this member's F# type may carry one.",
    /// [`SignatureUnknown::ArgGroupsUnknown`]: the member's curried argument
    /// groups are unknown.
    ArgGroups => "the compiled signature does not say how this F# member's parameters \
                  group into curried arguments.",
    /// [`SignatureUnknown::TargetTyparsUnknown`]: the extension member's type
    /// parameters cannot be told from its target type's.
    TargetTypars => "the compiled signature does not say which of this extension member's \
                     type parameters are its own and which are those of the type it extends.",
}

impl From<SignatureUnknown> for TypesWithheld {
    fn from(why: SignatureUnknown) -> Self {
        match why {
            SignatureUnknown::ArgGroupsUnknown => TypesWithheld::ArgGroups,
            SignatureUnknown::TargetTyparsUnknown => TypesWithheld::TargetTypars,
        }
    }
}

/// Join the head line with an optional context line (`in <declaring type>` for
/// members), the provenance line, and any obsolete/experimental banners into a
/// single markdown body. Paragraphs are `\n\n`-separated so every LSP client
/// renders them on their own line (a single `\n` is folded in markdown). The
/// order — head, context, provenance, then warnings — keeps the at-a-glance
/// identity first.
fn assemble_body(
    head: Fenced,
    context: Option<String>,
    assembly: &AssemblyIdentity,
    obsolete: Option<&Obsolete>,
    experimental: Option<&Experimental>,
) -> String {
    let mut lines = vec![head.0];
    if let Some(context) = context {
        lines.push(context);
    }
    lines.push(assembly_provenance(assembly));
    if let Some(o) = obsolete {
        lines.push(obsolete_banner(o));
    }
    if let Some(e) = experimental {
        lines.push(experimental_banner(e));
    }
    lines.join("\n\n")
}

/// `from <name> v<major>.<minor>.<build>.<revision>[, PublicKeyToken=<hex>]` —
/// the declaring assembly's logical identity (always present in the metadata,
/// independent of how the env was built). The strong-name token is included when
/// present so two references sharing a simple name + version but signed
/// differently don't render identically.
fn assembly_provenance(assembly: &AssemblyIdentity) -> String {
    let v = assembly.version;
    // The simple name is metadata, and this is a plain paragraph, so it is
    // escaped for the same reason the banners are.
    let mut s = format!(
        "from {} v{}.{}.{}.{}",
        escape_metadata_prose(&assembly.name),
        v.major,
        v.minor,
        v.build,
        v.revision
    );
    if let Some(token) = assembly.public_key_token {
        let hex: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
        s.push_str(", PublicKeyToken=");
        s.push_str(&hex);
    }
    s
}

/// Escape the Markdown delimiters in free-form text that came from *metadata*
/// rather than from us — an `[<Obsolete>]` message is an arbitrary string an
/// author wrote, and `[<Obsolete("Use ``newName`` instead")>]` is ordinary
/// advice, not markup.
///
/// Only the backtick and the escaping backslash are escaped, which is the pair
/// that matters here: a backtick run in unescaped prose is read as a code-span
/// delimiter, so the words between two of them vanish from what the user sees —
/// and it would trip [`quotes_are_fenced`], whose whole-body invariant is
/// meaningful precisely because nothing else emits stray backticks. Wider
/// injection (`*emphasis*`, a `[link](…)`) is not attempted: it garbles a
/// message rather than losing it, and escaping every metacharacter would make
/// ordinary prose read as line noise.
fn escape_metadata_prose(text: &str) -> String {
    text.replace('\\', "\\\\").replace('`', "\\`")
}

/// `⚠ Obsolete[ (error)][: <message>]` — the `[<Obsolete>]` marker. `(error)`
/// distinguishes a hard `error: true` deprecation (using it fails to compile)
/// from a plain warning.
fn obsolete_banner(obsolete: &Obsolete) -> String {
    let severity = if obsolete.is_error { " (error)" } else { "" };
    match &obsolete.message {
        Some(message) => format!("⚠ Obsolete{severity}: {}", escape_metadata_prose(message)),
        None => format!("⚠ Obsolete{severity}"),
    }
}

/// `⚠ Experimental[ (<diagnostic-id>)][: <message>]` — the `[<Experimental>]`
/// marker (.NET 8+). The diagnostic id is the attribute's required argument; the
/// message is optional.
fn experimental_banner(experimental: &Experimental) -> String {
    let id = match &experimental.diagnostic_id {
        Some(id) => format!(" ({})", escape_metadata_prose(id)),
        None => String::new(),
    };
    match &experimental.message {
        Some(message) => format!("⚠ Experimental{id}: {}", escape_metadata_prose(message)),
        None => format!("⚠ Experimental{id}"),
    }
}

/// A short qualifier for a member fact the F# *signature* has no keyword for,
/// shown on the context line (`<qualifier>, in <type>`) rather than cluttering
/// the signature head: an extension method, or a C# 11 `required` field or
/// property. `None` leaves the bare `in <type>` line. (These were on #589's
/// `— kind` label, which the signature head replaced.)
fn member_qualifier(member: &Member) -> Option<&'static str> {
    match member {
        // Either extension channel: the CLR `[Extension]` / F#-native *instance*
        // surface flag, or the F#-native augmentation flag (which alone carries a
        // `type T with static member …`).
        Member::Method(m)
            if m.is_extension_method || matches!(m.augmentation, Augmentation::Certain { .. }) =>
        {
            Some("extension member")
        }
        Member::Field(f) if f.is_required => Some("required member"),
        Member::Property(p) if p.is_required => Some("required member"),
        _ => None,
    }
}

/// The typed `[<Obsolete>]` marker a member carries, if any. An event models
/// none, so it never reports obsolete.
fn member_obsolete(member: &Member) -> Option<&Obsolete> {
    match member {
        Member::Method(m) => m.obsolete.as_ref(),
        Member::Field(f) => f.obsolete.as_ref(),
        Member::Property(p) => p.obsolete.as_ref(),
        Member::Event(_) => None,
    }
}

/// The typed `[<Experimental>]` marker a member carries, if any. Only methods
/// model it as a typed field.
fn member_experimental(member: &Member) -> Option<&Experimental> {
    match member {
        Member::Method(m) => m.experimental.as_ref(),
        Member::Field(_) | Member::Property(_) | Member::Event(_) => None,
    }
}

/// The fully-qualified, F#-rendered name of an entity: its full dotted name (F#
/// source names throughout, so a suffixed module reads `List`, not the compiled
/// `ListModule`), with `<'T, 'U>` appended when generic.
///
/// The dotted part is built from the enclosing chain — a *nested* ECMA TypeDef
/// declares no namespace of its own, so composing from `Entity::namespace` alone
/// drops every enclosing entity and leaves a bare `Choice1Of2` naming nothing a
/// reader could look up. Every segment goes through [`format_fsharp_name`]
/// individually, which is why this does not simply call
/// [`AssemblyEnv::entity_full_name`](borzoi_sema::AssemblyEnv::entity_full_name):
/// that returns one pre-joined string of *raw metadata* names (it is the currency
/// of the FCS differentials, which compare against unquoted full names), and a
/// segment needing backticks cannot be recovered from the join. The awkward
/// segment is usually not the last one — fsc's generated types nest under names
/// like `System-Collections-Generic-IDictionary<'Key, 'T>-get_Keys@60`.
///
/// The type parameters are the entity's *own*, which for a nested type are the
/// ones it re-declares from its enclosing type, so they land on the last segment
/// (`Choice.Choice1Of2<'T1, 'T2>`) rather than on the entity that introduced
/// them. This is a context line rather than source, so that reads acceptably;
/// distributing parameters across the chain is a further refinement.
fn entity_fqn(env: &AssemblyEnv, handle: EntityHandle) -> String {
    let entity = env.entity(handle);
    let typars: Vec<&str> = entity
        .generic_parameters
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    append_typars(entity_dotted_name(env, handle), &typars)
}

/// The dotted name of an entity with every segment rendered as an F# identifier:
/// the outermost enclosing entity's namespace, then one segment per entry of the
/// enclosing chain (which ends at `handle` itself).
///
/// A handle unreachable from any top-level type yields a one-entry chain, so this
/// degrades to the entity's own namespace and name — the same fallback
/// `AssemblyEnv::entity_full_name` takes.
fn entity_dotted_name(env: &AssemblyEnv, handle: EntityHandle) -> String {
    let chain = env.enclosing_chain(handle);
    let namespace = chain
        .first()
        .map(|&outermost| env.entity(outermost).namespace.as_slice())
        .unwrap_or_default();
    join_quoted(
        namespace
            .iter()
            .map(String::as_str)
            .chain(chain.iter().map(|&h| entity_source_name(env.entity(h)))),
    )
}

/// The name an entity renders under: its F# source name where metadata records
/// one (`List`, not the compiled `ListModule`).
fn entity_source_name(entity: &Entity) -> &str {
    entity.source_name.as_deref().unwrap_or(&entity.name)
}

/// Append (bare) type-parameter names to a dotted name in the F# leading-
/// apostrophe convention: `System.Collections.Generic.List` + `["T"]` →
/// `System.Collections.Generic.List<'T>`. A non-generic entity gets the name
/// back unchanged.
fn append_typars(name: String, typars: &[&str]) -> String {
    let mut s = name;
    if !typars.is_empty() {
        s.push('<');
        for (i, typar) in typars.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            s.push('\'');
            s.push_str(typar);
        }
        s.push('>');
    }
    s
}

/// The bare kind noun for an [`EntityKind`], before modifiers.
fn entity_kind_word(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Class => "class",
        EntityKind::Struct => "struct",
        EntityKind::Interface => "interface",
        EntityKind::Enum => "enum",
        EntityKind::Delegate => "delegate",
        EntityKind::Module => "module",
        EntityKind::Union => "union",
        EntityKind::Record => "record",
        EntityKind::Abbreviation => "type abbreviation",
        EntityKind::Exception => "exception",
        EntityKind::Measure => "unit of measure",
    }
}

/// Format a resolved binder's hover: `` `name` — kind ``, or, when inference
/// assigned the binder a type, `` `name : ty` — kind `` (the F#-aliased type,
/// via [`Ty::render_fsharp`]). The type is the binder's own — valid at every
/// occurrence — so it shows the same whether the cursor is on the definition or
/// any use, and is unaffected by a subsumption coercion at a particular use
/// site. `value` binders are typed from 3.2b-1; monomorphic `function` binders
/// from 3.2c-2b (`` `f : bool -> int` — function ``). A polymorphic function, a
/// parameter (whose type is surfaced only inside its function's signature, not
/// standalone), or any binder inference never grounds, passes `None` (the bare
/// `` `name` — kind `` form). `env` is the one `ty` was inferred against.
fn format_def(env: &AssemblyEnv, name: &str, kind: DefKind, ty: Option<&Ty>) -> String {
    let kind_label = match kind {
        DefKind::Value { is_function: true } => "function",
        DefKind::Value { is_function: false } => "value",
        DefKind::Parameter => "parameter",
        DefKind::PatternLocal => "pattern local",
        DefKind::Type => "type",
        DefKind::UnionCase => "union case",
        DefKind::ExceptionCase => "exception",
        DefKind::ActivePattern => "active pattern",
        DefKind::ActivePatternCase => "active pattern case",
        DefKind::EnumCase => "enum case",
        DefKind::Member => "static member",
        DefKind::TypeParam => "type parameter",
    };
    let name = binder_hover_name(name, kind);
    match ty {
        Some(ty) => format!(
            "{} — {kind_label}",
            code_span(&format!("{name} : {}", ty.render_fsharp(env)))
        ),
        None => format!("{} — {kind_label}", code_span(&name)),
    }
}

/// The name a binder's hover shows for its source `spelling`: the spelling
/// itself, but for a type parameter, which F# shows with a tick whichever way
/// the source wrote it. FCS's tooltip on a statically resolved `^Z` reads
/// `'Z`, as it does on `'Z`.
fn binder_hover_name(spelling: &str, kind: DefKind) -> Cow<'_, str> {
    match (kind, spelling.strip_prefix('^')) {
        (DefKind::TypeParam, Some(name)) => Cow::Owned(format!("'{name}")),
        _ => Cow::Borrowed(spelling),
    }
}

/// Hover body for an inferred expression type (the fallback when no name
/// resolves): the expression's own source text in a code span, then its F# type
/// (the same alias the assembly-member hovers use, via [`Ty::render_fsharp`]),
/// mirroring [`format_def`]'s `` `name` — kind `` shape. A *literal* adds the
/// `literal` descriptor (`` `42` — int literal ``); a compound expression (a
/// tuple) shows just its type (`` `1, "hi"` — int * string ``), since "literal"
/// would misdescribe it — see [`covers_literal`]. Source text of several lines
/// (a string, or a tuple) is in a code block of its own, above its type. `env` is
/// the one `ty` was inferred against.
fn literal_hover_body(
    env: &AssemblyEnv,
    text: &str,
    root: &SyntaxNode,
    range: TextRange,
    ty: &Ty,
) -> String {
    let value = &text[usize::from(range.start())..usize::from(range.end())];
    // A *literal* keeps its descriptor (`` `42` — int literal ``); any other
    // inferred expression — a tuple today, a call once 3.2c lands — shows just
    // its type (`` `1, "hi"` — int * string ``), since "literal" would
    // misdescribe it. The kind is read off the covering syntax node rather than
    // guessed from the `Ty` (a `TyKind::Named` is produced by both a literal and a
    // future call).
    let value = if value.contains(['\n', '\r']) {
        format!("{}\n\n", code_block(value))
    } else {
        format!("{} — ", code_span(value))
    };
    let ty = code_span(&ty.render_fsharp(env));
    if covers_literal(root, range) {
        format!("{value}{ty} literal")
    } else {
        format!("{value}{ty}")
    }
}

/// Whether the inferred-type `range` is a literal expression. Inference records
/// a literal at its *token* range (parented by `CONST_EXPR`); a compound
/// expression (a tuple) records its node range, so the covering element
/// distinguishes them.
fn covers_literal(root: &SyntaxNode, range: TextRange) -> bool {
    let element = root.covering_element(range);
    match element.as_token() {
        Some(token) => token
            .parent()
            .is_some_and(|p| p.kind() == SyntaxKind::CONST_EXPR),
        None => element
            .as_node()
            .is_some_and(|n| n.kind() == SyntaxKind::CONST_EXPR),
    }
}

/// Wrap the body in an LSP [`Hover`] using markdown content. Including the
/// `range` field scopes the editor tooltip to the cursor's symbol.
/// Whether every line of `body` carrying an F# quoted identifier is fenced past
/// it — a two-backtick run inside a one-backtick span, or in a bare paragraph, is
/// consumed by CommonMark as a delimiter, so the quotes vanish from what the user
/// reads and the name silently becomes a different one.
///
/// The [`Fenced`] type makes this unskippable for the bodies built by
/// [`assemble_body`], but a hover body assembled any other way (an inferred
/// expression's type, say) has no such gate, so the invariant is also asserted
/// here, at the one place every hover passes through. A `debug_assert` because
/// the test suite is where it must fire: shipping a mangled hover is bad,
/// panicking in a user's editor over it is worse.
///
/// The lines of a code block ([`code_block`]) are shown as they are, so those
/// don't count.
pub(super) fn quotes_are_fenced(body: &str) -> bool {
    // The fence of the block that the line is in.
    let mut block: Option<&str> = None;
    body.lines().all(|line| {
        if let Some(fence) = block {
            if line == fence {
                block = None;
            }
            return true;
        }
        let run = line.len() - line.trim_start_matches('`').len();
        if run >= 3 && !line[run..].contains('`') {
            block = Some(&line[..run]);
            return true;
        }
        !line.contains("``") || line.contains("```")
    })
}

/// The separator between a hover's signature and its documentation: a
/// thematic break, so the author's prose reads as distinct from what borzoi
/// derived from metadata.
const DOCUMENTATION_SEPARATOR: &str = "\n\n---\n\n";

fn make_hover(body: impl Into<HoverBody>, text: &str, range: TextRange) -> Hover {
    let HoverBody {
        signature,
        documentation,
    } = body.into();
    debug_assert!(
        quotes_are_fenced(&signature),
        "a hover body carries F# backticks on a line Markdown will eat them \
         from; wrap that part in `code_span`:\n{signature}"
    );
    let value = match documentation {
        Some(RenderedDoc(doc)) => format!("{signature}{DOCUMENTATION_SEPARATOR}{doc}"),
        None => signature,
    };
    Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        }),
        range: Some(range_to_lsp(text, range)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use borzoi_assembly::{
        Access, Field, MethodLike, MethodSignature, Nullability, Primitive, Property, TypeRef,
        Version,
    };

    fn method(is_extension_method: bool) -> Member {
        Member::Method(Box::new(MethodLike {
            val_facts: borzoi_assembly::ValFacts::NotFSharp,
            definition_range: None,
            name: "M".to_string(),
            access: Access::Public,
            signature: MethodSignature {
                parameters: vec![],
                return_type: TypeRef::Primitive(Primitive::Void),
                return_nullability: Nullability::Oblivious,
            },
            augmentation: Augmentation::No,
            arg_group_count: Some(1),
            arg_groups: borzoi_assembly::ArgGroups::NotFSharp,
            is_static: true,
            is_virtual: false,
            is_abstract: false,
            is_constructor: false,
            module_value: None,
            is_module_value_binding: false,
            is_extension_method,
            is_final: false,
            is_newslot: false,
            is_hide_by_sig: false,
            generic_parameters: vec![],
            obsolete: None,
            experimental: None,
            sets_required_members: false,
            compiler_feature_required: vec![],
            source_name: None,
            custom_attrs: vec![],
            metadata_token: 0,
            implements: Vec::new(),
            unclassified_impls: Vec::new(),
            xml_doc_sig: None,
            drops_optional_modifier: false,
            custom_operation: None,
            has_other_method_impl: false,
        }))
    }

    fn field(is_required: bool) -> Member {
        Member::Field(Field {
            name: "F".to_string(),
            access: Access::Public,
            ty: TypeRef::Primitive(Primitive::I4),
            is_static: false,
            is_init_only: false,
            is_volatile: false,
            is_literal: false,
            is_required,
            compiler_feature_required: vec![],
            obsolete: None,
            nullability: Nullability::Oblivious,
            custom_attrs: vec![],
        })
    }

    fn property(is_required: bool) -> Member {
        Member::Property(Property {
            name: "P".to_string(),
            access: Access::Public,
            ty: TypeRef::Primitive(Primitive::I4),
            parameters: vec![],
            is_static: false,
            has_getter: true,
            has_setter: false,
            getter_access: Some(Access::Public),
            is_required,
            compiler_feature_required: vec![],
            obsolete: None,
            nullability: Nullability::Oblivious,
            custom_attrs: vec![],
            implements: Vec::new(),
            unclassified_impls: Vec::new(),
            xml_doc_sig: None,
            setter_xml_doc_sig: None,
            signature_disagrees_with_accessors: false,
            drops_optional_modifier: false,
            accessor_slots: Vec::new(),
        })
    }

    #[test]
    fn file_name_of_takes_the_last_path_component() {
        assert_eq!(
            file_name_of(r"D:\github\repos\FsUnit\src\FsUnit.NUnit\FsUnitTyped.fs"),
            "FsUnitTyped.fs"
        );
        assert_eq!(
            file_name_of("/_/src/fslib-extra-pervasives.fs"),
            "fslib-extra-pervasives.fs"
        );
        assert_eq!(file_name_of("bare.fs"), "bare.fs");
    }

    #[test]
    fn defined_in_line_shows_basename_and_line() {
        let doc = DefinitionDocument {
            document: r"D:\github\repos\FsUnit\src\FsUnit.NUnit\FsUnitTyped.fs".to_string(),
            line: 10,
            column: 5,
        };
        assert_eq!(
            defined_in_line(&doc),
            "Defined in `FsUnitTyped.fs`, line 10"
        );
    }

    #[test]
    fn append_defined_in_is_a_noop_without_a_location() {
        let mut body = "head".to_string();
        append_defined_in(&mut body, None);
        assert_eq!(body, "head");
    }

    #[test]
    fn member_qualifier_marks_extension_and_required() {
        assert_eq!(member_qualifier(&method(true)), Some("extension member"));
        assert_eq!(member_qualifier(&method(false)), None);
        assert_eq!(member_qualifier(&field(true)), Some("required member"));
        assert_eq!(member_qualifier(&field(false)), None);
        assert_eq!(member_qualifier(&property(true)), Some("required member"));
        assert_eq!(member_qualifier(&property(false)), None);
    }

    /// Three strings from metadata reach a hover body, and each can have a
    /// backtick run where Markdown would read it as markup: an attribute
    /// message, an assembly's simple name, and a PDB document path. The first two
    /// are escaped and the third is fenced. The other text that we didn't
    /// generate is fenced too: a project's and a DLL's path
    /// ([`super::super::definition_availability`]), and source text
    /// ([`literal_hover_body`]).
    #[test]
    fn every_untrusted_string_in_a_body_is_escaped_or_fenced() {
        let id = AssemblyIdentity {
            name: "Odd``Name".to_string(),
            version: Version {
                major: 1,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token: None,
        };
        assert!(quotes_are_fenced(&assembly_provenance(&id)));
        assert!(quotes_are_fenced(&defined_in_line(&DefinitionDocument {
            document: "/src/Odd``File.fs".to_string(),
            line: 12,
            column: 1,
        })));
        assert!(quotes_are_fenced(&experimental_banner(&Experimental {
            diagnostic_id: Some("X``1".to_string()),
            message: Some("see ``other``".to_string()),
            url_format: None,
        })));
    }

    /// An `[<Obsolete>]` message is prose an author wrote, and may contain
    /// backticks — `[<Obsolete("Use ``newName`` instead")>]` is ordinary advice.
    /// Unescaped, Markdown reads them as a code span and the words between them
    /// disappear; and the body-wide fencing invariant, which is meaningful only
    /// because nothing else emits stray backticks, would fire on valid input.
    #[test]
    fn a_metadata_message_carrying_backticks_is_escaped() {
        let banner = obsolete_banner(&Obsolete {
            message: Some("Use ``newName`` instead".to_string()),
            is_error: false,
        });
        assert_eq!(banner, "⚠ Obsolete: Use \\`\\`newName\\`\\` instead");
        assert!(
            quotes_are_fenced(&banner),
            "an escaped message leaves no backtick run for the invariant to trip on"
        );
        // A backslash of its own survives as itself rather than escaping the
        // character after it.
        assert_eq!(
            obsolete_banner(&Obsolete {
                message: Some(r"path\to".to_string()),
                is_error: false,
            }),
            r"⚠ Obsolete: path\\to"
        );
    }

    #[test]
    fn each_withheld_paragraph_is_its_own_and_begins_with_the_marker() {
        let paragraphs: std::collections::BTreeSet<&str> =
            TypesWithheld::ALL.map(TypesWithheld::paragraph).into();
        assert_eq!(paragraphs.len(), TypesWithheld::ALL.len());
        for paragraph in paragraphs {
            let why = paragraph
                .strip_prefix(TYPES_WITHHELD_MARKER)
                .expect("begins with the marker");
            assert!(!why.is_empty() && !why.contains("\n\n"), "{paragraph:?}");
        }
    }

    #[test]
    fn code_span_fences_past_any_backticks_inside() {
        assert_eq!(code_span("type List<'T>"), "`type List<'T>`");
        assert_eq!(
            code_span("union case ``Circle Case``"),
            "``` union case ``Circle Case`` ```"
        );
        assert_eq!(code_span("``Odd``"), "``` ``Odd`` ```");
        assert_eq!(
            code_span("/w/a `quoted` folder"),
            "```/w/a `quoted` folder```"
        );
        assert_eq!(code_span("/w/a`\n`b"), "```/w/a`\\n`b```");
        assert_eq!(code_span(" a "), "`  a  `");
    }

    /// What CommonMark shows for `text` if it's one code span and nothing else:
    /// a run of backticks, what follows up to the next run of that length, which
    /// must be the end, and without one space at each end if there's one at both
    /// and something else between.
    fn shown_by_a_span(text: &str) -> Option<String> {
        let fence = text.len() - text.trim_start_matches('`').len();
        let rest = &text[fence..];
        let inside = rest.strip_suffix(&text[..fence])?;
        let runs = inside.split(|c| c != '`').map(str::len);
        if fence == 0 || inside.is_empty() || runs.into_iter().any(|run| run == fence) {
            return None;
        }
        // The closing run is no longer than the fence.
        if inside.ends_with('`') || inside.starts_with('`') {
            return None;
        }
        let stripped = (inside.strip_prefix(' ')).and_then(|inside| inside.strip_suffix(' '));
        Some(match stripped {
            Some(stripped) if inside.chars().any(|c| c != ' ') => stripped.to_owned(),
            _ => inside.to_owned(),
        })
    }

    /// A span shows any text on one line, with its control characters escaped.
    /// The texts are F# sources that are broken in every way the hostile library
    /// has, hostile file names, and random runs of what matters to Markdown.
    #[test]
    fn code_span_shows_any_text_on_one_line() {
        use borzoi_oracle_harness::hostile::{coverage, name, source};
        let check = |text: &str| -> Result<&'static str, String> {
            let span = code_span(text).to_string();
            let escaped: String = (text.chars())
                .flat_map(|c| {
                    let breaks = c.is_control() || c == '\u{2028}' || c == '\u{2029}';
                    let plain = (!breaks).then_some(c).into_iter();
                    let escape = breaks.then(|| c.escape_default()).into_iter().flatten();
                    plain.chain(escape)
                })
                .collect();
            let want = if escaped.is_empty() { " " } else { &escaped };
            if span.contains(|c: char| c.is_control()) {
                return Err(format!("{span:?} has a control character"));
            }
            if !quotes_are_fenced(&span) {
                return Err(format!("{span:?} trips the assertion"));
            }
            if shown_by_a_span(&span).as_deref() != Some(want) {
                return Err(format!("{span:?} doesn't show {want:?}"));
            }
            Ok(if escaped == text {
                "as it is"
            } else {
                "escaped"
            })
        };
        for entry in name::as_text("Lib", ".fsproj") {
            check(&entry.value).unwrap_or_else(|why| panic!("{:?}: {why}", entry.value));
        }
        let census = coverage::open(file!(), "code_span_text", &[]);
        source::sweep(
            census,
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
             handlers::hover::tests::code_span_shows_any_text_on_one_line",
            &["", " ", "  ", "let ``a b`` = 1\n", "/w/a`\n`b"],
            proptest::string::string_regex("[`\n\r a]{0,12}").expect("a pattern"),
            check,
        );
    }

    /// A block shows text of several lines as it is, quoted names included, and
    /// what follows it is held to the assertion again.
    #[test]
    fn code_block_shows_every_line() {
        for (content, want) in [
            ("a\nb", "```fsharp\na\nb\n```"),
            ("``a b``,\r\n1", "```fsharp\n``a b``,\n1\n```"),
            (
                "\"\"\"\n```\n\"\"\"",
                "````fsharp\n\"\"\"\n```\n\"\"\"\n````",
            ),
            ("a\u{7}\n\tb", "```fsharp\na\\u{7}\n\tb\n```"),
        ] {
            let block = code_block(content);
            assert_eq!(block, want);
            assert!(quotes_are_fenced(&block), "{block}");
            assert!(quotes_are_fenced(&format!("{block}\n\n`string` literal")));
            assert!(!quotes_are_fenced(&format!("{block}\n\n``a b``")));
        }
    }

    #[test]
    fn append_typars_uses_the_apostrophe_convention() {
        assert_eq!(
            append_typars("System.Collections.Generic.List".to_string(), &["T"]),
            "System.Collections.Generic.List<'T>"
        );
        assert_eq!(
            append_typars("NS.Map".to_string(), &["TKey", "TValue"]),
            "NS.Map<'TKey, 'TValue>"
        );
    }

    #[test]
    fn append_typars_leaves_a_non_generic_name_alone() {
        assert_eq!(
            append_typars("System.Console".to_string(), &[]),
            "System.Console"
        );
    }

    #[test]
    fn entity_kind_words_are_stable() {
        assert_eq!(entity_kind_word(EntityKind::Class), "class");
        assert_eq!(entity_kind_word(EntityKind::Struct), "struct");
        assert_eq!(entity_kind_word(EntityKind::Interface), "interface");
        assert_eq!(entity_kind_word(EntityKind::Enum), "enum");
        assert_eq!(entity_kind_word(EntityKind::Delegate), "delegate");
        assert_eq!(entity_kind_word(EntityKind::Module), "module");
        assert_eq!(entity_kind_word(EntityKind::Union), "union");
        assert_eq!(entity_kind_word(EntityKind::Record), "record");
        assert_eq!(
            entity_kind_word(EntityKind::Abbreviation),
            "type abbreviation"
        );
        assert_eq!(entity_kind_word(EntityKind::Exception), "exception");
        assert_eq!(entity_kind_word(EntityKind::Measure), "unit of measure");
    }

    fn identity(name: &str, version: Version) -> AssemblyIdentity {
        AssemblyIdentity {
            name: name.to_string(),
            version,
            public_key_token: None,
        }
    }

    #[test]
    fn assembly_provenance_renders_name_and_four_part_version() {
        let id = identity(
            "System.Console",
            Version {
                major: 9,
                minor: 0,
                build: 0,
                revision: 0,
            },
        );
        assert_eq!(assembly_provenance(&id), "from System.Console v9.0.0.0");
    }

    #[test]
    fn assembly_provenance_includes_strong_name_token_as_lowercase_hex() {
        let id = AssemblyIdentity {
            name: "FSharp.Core".to_string(),
            version: Version {
                major: 9,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token: Some([0xb0, 0x3f, 0x5f, 0x7f, 0x11, 0xd5, 0x0a, 0x3a]),
        };
        assert_eq!(
            assembly_provenance(&id),
            "from FSharp.Core v9.0.0.0, PublicKeyToken=b03f5f7f11d50a3a"
        );
    }

    #[test]
    fn obsolete_banner_distinguishes_error_from_warning_and_optional_message() {
        assert_eq!(
            obsolete_banner(&Obsolete {
                message: Some("use Span instead".to_string()),
                is_error: true,
            }),
            "⚠ Obsolete (error): use Span instead"
        );
        assert_eq!(
            obsolete_banner(&Obsolete {
                message: Some("deprecated".to_string()),
                is_error: false,
            }),
            "⚠ Obsolete: deprecated"
        );
        assert_eq!(
            obsolete_banner(&Obsolete {
                message: None,
                is_error: false,
            }),
            "⚠ Obsolete"
        );
    }

    #[test]
    fn a_propertys_and_a_fields_obsolete_marker_is_shown() {
        let gone = Obsolete {
            message: Some("gone".to_string()),
            is_error: true,
        };
        let marked = [property(false), field(false)].map(|member| match member {
            Member::Property(p) => Member::Property(Property {
                obsolete: Some(gone.clone()),
                ..p
            }),
            Member::Field(f) => Member::Field(Field {
                obsolete: Some(gone.clone()),
                ..f
            }),
            other => other,
        });
        for member in &marked {
            assert_eq!(member_obsolete(member), Some(&gone));
        }
        assert_eq!(member_obsolete(&property(false)), None);
        assert_eq!(member_obsolete(&field(false)), None);
    }

    #[test]
    fn experimental_banner_combines_diagnostic_id_and_message() {
        assert_eq!(
            experimental_banner(&Experimental {
                diagnostic_id: Some("FS0057".to_string()),
                url_format: None,
                message: Some("may change".to_string()),
            }),
            "⚠ Experimental (FS0057): may change"
        );
        assert_eq!(
            experimental_banner(&Experimental {
                diagnostic_id: Some("FS0057".to_string()),
                url_format: None,
                message: None,
            }),
            "⚠ Experimental (FS0057)"
        );
        assert_eq!(
            experimental_banner(&Experimental {
                diagnostic_id: None,
                url_format: None,
                message: None,
            }),
            "⚠ Experimental"
        );
    }
}
