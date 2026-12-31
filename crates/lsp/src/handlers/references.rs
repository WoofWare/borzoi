//! Look for uses of the symbol under the cursor. Choose the target as hover and
//! go-to-definition do, then search the project for occurrences that lead back to
//! that target. A local binding only needs a search of its own file.
//!
//! Set `include_declaration` to include the binding itself when it has a source
//! declaration. An imported member needn't have one in the project.
//!
//! In `f(name = value)`, `name` can be a parameter label or part of a comparison.
//! Only count it as a reference to a value when we can rule out a label. If we can't
//! identify the cursor's symbol, [`UsesUnknown`] explains why. The server reports
//! `RequestFailed` so clients can distinguish a failed search from an empty result.
//!
//! An empty list says the symbol has no uses, so we give one only for a symbol
//! that nothing outside its own file can use, and only when its name appears
//! nowhere else in that file (`unused_in_own_file`). Otherwise we say that we
//! found no uses but can't be sure there are none.

use crate::uri::UriExt as _;
use borzoi_cst::parser::FileKind;
use borzoi_sema::FcsRange as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{
    AppExpr, AstNode, Expr, ImplFile, Pat, SyntaxKind, SyntaxNode, SyntaxToken,
};
use borzoi_sema::{Def, DefKind, InferredFile, ItemId, Resolution, ResolvedFile, ResolvedProject};
use lsp_types::{Location, ReferenceParams, Uri};

use crate::handlers::definition_availability::{Analysis, DefinitionUnavailable, classify};
use crate::handlers::hover::single_file_unavailable_reason_in;
use crate::handlers::{
    ResolverVerdict, indexed_range_to_lsp, preferred_uri, resolver_verdict, served_records,
    served_resolution_with_range,
};
use crate::inbox::{Superseded, Watch, never_superseded};
use crate::paths::{lexically_normalize, paths_equal};
use crate::position::LineIndex;
use crate::position::{offset_to_position, position_to_offset};
use crate::semantic::{PrefixInference, ProjectParses, ReferenceShortfall};
use crate::server::State;
use crate::vfs::Vfs;

/// Why find-references couldn't identify a list of uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsesUnknown {
    /// The cursor is on a name the analyzer did not identify, for the reason
    /// hover explains there.
    Symbol(DefinitionUnavailable),
    /// There is no identifier at the cursor, and no symbol was recorded there.
    NoName,
    /// No buffer is open under the URI, or one opened earlier names the same
    /// file with different text ([`crate::vfs::Vfs::request_text`]).
    NoText,
    /// The file's `#if` directives read a symbol the build may or may not
    /// define, so which code is compiled is unknown (#1246).
    UndecidedDefines,
    /// The analyzer could not analyse the file.
    NotAnalysed,
    /// The cursor is on a name that is, or may be, a named argument's label,
    /// naming a parameter, which find-references does not look up: the left of
    /// `?name = value`, which is one, or of `name = value` in an application
    /// its label filter cannot prove a function's, which is one where the
    /// callee is a method, a constructor or a union case, and otherwise a use
    /// of the value it names. The filter is a coarser test than the
    /// resolver's, so hover and definition may know the name.
    PossibleLabel,
    /// The symbol is a type, and in `document` (a file's path, or the URI of
    /// a buffer with no file), on the line numbered `line` from one, its
    /// name is written where the analyzer resolved nothing, or the name of
    /// an abbreviation of it is written. F# counts a call of the type's
    /// constructor (`T 3`, or `A 3` after `type A = T`) as a use of the
    /// type, and the analyzer doesn't resolve those, so it can't list every
    /// use.
    UnresolvedSpelling { document: String, line: usize },
    /// The symbol is a type whose name is declared in backticks or starts
    /// with `op_`, which F# can also write in other ways (an operator for
    /// `op_`) that find-references doesn't look for.
    UnusualTypeName,
    /// We found no uses, but this symbol is one that another file, or another
    /// build of this file, might use, so we can't tell that it has none
    /// (`unused_in_own_file`).
    MayBeUsedElsewhere,
    /// We found no uses, but the symbol's name also appears on `line`
    /// (counted from 1) of its own file, and we don't check what it means
    /// there.
    NameWrittenElsewhere { line: usize },
}

/// Introduction to the message shown when the symbol at the cursor is unknown.
pub const UNIDENTIFIED: &str = "Find-references can't tell which symbol this is, so it \
                                doesn't know its uses. This doesn't mean it has none.";

impl UsesUnknown {
    /// Explain why the server can't list uses. For an unidentified symbol, include
    /// the same explanation as hover.
    pub fn refusal(&self) -> String {
        match self {
            UsesUnknown::Symbol(unavailable) => format!(
                "{UNIDENTIFIED}\n\n{}",
                unavailable.explain_without_heading()
            ),
            UsesUnknown::NoName => "There is no identifier at this position, and the analyzer \
                                    recorded no symbol here."
                .to_string(),
            UsesUnknown::NoText => "The document isn't open, or a document opened earlier \
                                    names the same file with different text."
                .to_string(),
            UsesUnknown::UndecidedDefines => "This file's `#if` directives read a symbol the \
                                              build may or may not define, so the analyzer \
                                              doesn't know which code is compiled."
                .to_string(),
            UsesUnknown::NotAnalysed => "The analyzer couldn't analyse this file.".to_string(),
            UsesUnknown::PossibleLabel => "This is, or may be, a named argument's label, which \
                                           names a parameter of what is applied, and \
                                           find-references doesn't look that parameter up. It \
                                           decides what is applied more coarsely than hover and \
                                           go-to-definition do, so they may know more here. This \
                                           doesn't mean the name has no uses."
                .to_string(),
            UsesUnknown::UnresolvedSpelling { document, line } => format!(
                "Find-references can't list every use of this type. At {document}:{line} is its \
                 name, where the analyzer couldn't tell what it means, or the name of an \
                 abbreviation of it, and it may call the type's constructor there (F# counts \
                 `T 3`, and `A 3` after `type A = T`, as a use of `T`)."
            ),
            UsesUnknown::UnusualTypeName => "Find-references doesn't list the uses of a type \
                                             whose name is declared in backticks or starts \
                                             with `op_`: F# can write such a name in other \
                                             ways, which find-references doesn't look for. \
                                             This doesn't mean the type has no uses."
                .to_string(),
            UsesUnknown::MayBeUsedElsewhere => "Find-references found no uses, but it only \
                                                says that a symbol is unused when nothing \
                                                outside its own file can use it: a local, a \
                                                parameter of a `let` function or a lambda, or \
                                                a `private` module value in a file without a \
                                                signature, declared in a file without `#if`. \
                                                This symbol may have uses it can't see."
                .to_string(),
            UsesUnknown::NameWrittenElsewhere { line } => format!(
                "Find-references found no uses, but this symbol's name also appears on line \
                 {line} of its file, and find-references doesn't check what it means there. \
                 So it can't tell whether the symbol is unused."
            ),
        }
    }
}

/// Find uses of the symbol at the cursor, or explain why the search couldn't run.
pub fn handle(state: &mut State, params: ReferenceParams) -> Result<Vec<Location>, UsesUnknown> {
    never_superseded(handle_watched(state, params, &Watch::unwatched()))
}

/// [`handle`], stopping at a checkpoint once `watch` sees a notification
/// ([`crate::inbox`]).
pub fn handle_watched(
    state: &mut State,
    params: ReferenceParams,
    watch: &Watch,
) -> Result<Result<Vec<Location>, UsesUnknown>, Superseded> {
    let span = tracing::info_span!(
        "find_references",
        include_declaration = params.context.include_declaration,
        mode = tracing::field::Empty,
        target_kind = tracing::field::Empty,
        project_files = tracing::field::Empty,
        files_scanned = tracing::field::Empty,
        resolutions_scanned = tracing::field::Empty,
        label_head_steps = tracing::field::Empty,
        label_export_entries = tracing::field::Empty,
        result_count = tracing::field::Empty,
        spelling_tokens_visited = tracing::field::Empty,
    );
    let _guard = span.enter();
    let pos = params.text_document_position.position;
    let uri = params.text_document_position.text_document.uri.clone();
    let include_declaration = params.context.include_declaration;
    let Some(text) = state.docs.request_text(&uri) else {
        // No buffer under `uri`, or one that a path-equal buffer opened
        // earlier shadows with another text ([`crate::vfs::Vfs::request_text`]).
        span.record("mode", "no_request_text");
        span.record("target_kind", "none");
        span.record("project_files", 0_i64);
        span.record("files_scanned", 0_i64);
        span.record("resolutions_scanned", 0_i64);
        span.record("result_count", 0_i64);
        return Ok(Err(UsesUnknown::NoText));
    };
    let byte = position_to_offset(&text, pos);

    let answer = match project_references(state, &uri, byte, include_declaration, watch)? {
        ProjectAnswer::Answer(answer) => answer,
        // Fallback: orphan / partial-project buffer — single-file references
        // only. `Local` is the only resolution kind that survives without a
        // project context anyway.
        ProjectAnswer::NotServed {
            analysis,
            project_reason,
        } => single_file_references(
            state,
            &uri,
            &text,
            byte,
            include_declaration,
            analysis,
            project_reason,
        ),
    };
    let scan = answer.scan.as_ref().ok();
    span.record("mode", answer.mode);
    span.record("target_kind", answer.target_kind);
    span.record("project_files", answer.project_files as i64);
    span.record("files_scanned", scan.map_or(0, |s| s.files_scanned) as i64);
    span.record(
        "resolutions_scanned",
        scan.map_or(0, |s| s.resolutions_scanned) as i64,
    );
    span.record("result_count", scan.map_or(0, |s| s.locations.len()) as i64);
    span.record("label_head_steps", answer.label_cost.head_steps as i64);
    span.record(
        "label_export_entries",
        answer.label_cost.export_entries as i64,
    );
    span.record(
        "spelling_tokens_visited",
        scan.map_or(0, |s| s.spelling_tokens_visited) as i64,
    );
    // A list that may be missing uses is refused, saying where.
    Ok(answer.scan.and_then(|scan| match scan.incomplete {
        Some(UnresolvedPlace { document, line }) => {
            Err(UsesUnknown::UnresolvedSpelling { document, line })
        }
        None => Ok(scan.locations),
    }))
}

struct ReferencesAnswer {
    mode: &'static str,
    target_kind: &'static str,
    project_files: usize,
    scan: Result<ReferenceScan, UsesUnknown>,
    /// What the project's label filter cost; nothing where it did not run.
    label_cost: LabelCost,
}

/// What [`project_references`] found.
enum ProjectAnswer {
    /// The folds serve the cursor: its uses, or why there are none to list.
    Answer(ReferencesAnswer),
    /// The folds do not serve the cursor: the single-file analysis answers,
    /// under `analysis`, the analysis hover reads there. `project_reason` is
    /// the reason where the folds serve the file but recorded nothing at the
    /// cursor, given where the single-file analysis identifies nothing either.
    NotServed {
        analysis: Analysis,
        project_reason: Option<UsesUnknown>,
    },
}

struct ReferenceScan {
    locations: Vec<Location>,
    files_scanned: usize,
    resolutions_scanned: usize,
    /// Where the list may be missing uses, if it may: a place written as the
    /// target type's name that the analyzer left unresolved
    /// ([`unresolved_spelling`]). The answer is then a refusal made from it.
    incomplete: Option<UnresolvedPlace>,
    /// How many identifiers [`unresolved_spelling`] looked at.
    spelling_tokens_visited: usize,
}

/// A place written as a type's name that the analyzer left unresolved: the
/// document (a file's path, or the URI of a buffer with no file) and its line,
/// counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnresolvedPlace {
    document: String,
    line: usize,
}

fn resolution_kind(resolution: Resolution) -> &'static str {
    match resolution {
        Resolution::Local(_) => "local",
        Resolution::Item(_) => "item",
        Resolution::EarlierFileType { .. } => "earlier-file-type",
        Resolution::Entity(_) => "entity",
        Resolution::Member { .. } => "member",
        Resolution::UnionCase { .. } => "union-case",
        Resolution::Deferred(_) => "deferred",
        Resolution::Unresolved => "unresolved",
    }
}

/// What a project answer reads: every Compile item resolved, with inference's
/// fold of them where the target may be one inference names, and the parses
/// the fold ran over.
struct ProjectFold {
    resolved: Arc<ResolvedProject>,
    /// `Some` where the answer read inference: every item inferred, against
    /// the env `resolved` ran against (the two are one
    /// [`crate::semantic::SemanticState::inferred_prefix_watched`] fold).
    inferred: Option<PrefixInference>,
    parses: ProjectParses,
    /// Why the env the fold ran against is incomplete, where it is.
    shortfall: Option<ReferenceShortfall>,
}

impl ProjectFold {
    /// Inference's record of item `idx`, where the answer read inference and
    /// inference has one ([`PrefixInference::file`]).
    fn inferred_file(&self, idx: usize) -> Option<&InferredFile> {
        self.inferred
            .as_ref()
            .and_then(|inferred| inferred.file(idx))
    }
}

/// Whether inference's member table ([`InferredFile::member_resolutions`])
/// can hold `res`. It holds referenced-assembly members (or their deferral
/// under an incomplete projection) and nothing else, so a target of any other
/// kind is served at its uses by the resolver alone, wherever inference is
/// read: a references answer for it reads no inference.
fn inference_can_name(res: Resolution) -> bool {
    matches!(res, Resolution::Member { .. })
}

/// Project-level lookup. Not served ([`ProjectAnswer::NotServed`]) when the
/// URI isn't in any project, the project failed to evaluate, the URI isn't a
/// Compile item, or nothing is served at the cursor — letting the handler fall
/// through to the single-file fallback. A cursor whose served resolution is
/// [`Resolution::Deferred`] / [`Resolution::Unresolved`] has the reason
/// [`classify`] gives over the fold the answer read.
///
/// The target is the cursor's served resolution
/// ([`served_resolution_with_range`]): the resolver's answer, else
/// inference's member resolution where it may stand in, else the deferral,
/// exactly as hover and go-to-definition serve it. Inference is read for the
/// whole project when the resolver leaves the cursor undecided or serves a
/// referenced-assembly member there ([`inference_can_name`]), since uses of a
/// member elsewhere in the project may be inference's alone.
fn project_references(
    state: &mut State,
    uri: &Uri,
    byte: usize,
    include_declaration: bool,
    watch: &Watch,
) -> Result<ProjectAnswer, Superseded> {
    let alone = ProjectAnswer::NotServed {
        analysis: Analysis::SingleFile,
        project_reason: None,
    };
    let Ok(path) = uri.to_file_path() else {
        return Ok(alone);
    };
    let Some(project) = state.workspace.owning_project_watched(&path, watch)? else {
        return Ok(alone);
    };
    watch.check()?;
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(prefix) =
        semantic.resolved_prefix_and_env_watched(&project, usize::MAX, workspace, docs, watch)?
    else {
        return Ok(alone);
    };
    // The cursor's item is found in the parses the fold ran over, so the
    // index names the item the fold resolved there.
    let Some(idx) = prefix.parses().index_of(&path) else {
        return Ok(alone);
    };
    // Step 1 of the precedence decides whether inference is read at all: a
    // resolver answer of a kind inference never records is served as it is,
    // at the cursor and at every use. A signature item has no implementation
    // tree to infer over, so its cursor is the resolver's alone, as
    // go-to-definition reads it.
    let reads_inference = match resolver_verdict(prefix.resolved().file(idx), byte) {
        ResolverVerdict::Served(_, res) => inference_can_name(res),
        ResolverVerdict::Undecided(_) => prefix.parses().files()[idx].file.as_impl().is_some(),
    };
    // The answer is read from one fold, so the target's handles and every
    // use's index into one env; and with the parses that fold ran over, so
    // the cursor's index and every location's text are the ones it folded.
    // The inference fold may have run over parses rebuilt since the first, so
    // the cursor's item is found again in its own. An answer that needs
    // inference and cannot have it is none.
    let fold = if reads_inference {
        let Some(inferred) =
            semantic.inferred_prefix_watched(&project, usize::MAX, workspace, docs, watch)?
        else {
            return Ok(alone);
        };
        ProjectFold {
            resolved: Arc::clone(inferred.prefix().resolved()),
            inferred: Some(inferred.inference().clone()),
            parses: inferred.prefix().parses().clone(),
            shortfall: inferred.prefix().reference_shortfall(),
        }
    } else {
        ProjectFold {
            resolved: Arc::clone(prefix.resolved()),
            inferred: None,
            parses: prefix.parses().clone(),
            shortfall: prefix.reference_shortfall(),
        }
    };
    let Some(idx) = fold.parses.index_of(&path) else {
        return Ok(alone);
    };
    // A signature item is inert in the folds, and hover reads it on its own.
    let Some(impl_file) = fold.parses.files()[idx].file.as_impl() else {
        return Ok(ProjectAnswer::NotServed {
            analysis: Analysis::Signature,
            project_reason: None,
        });
    };
    // What hover explains at the cursor, over the fold this answer reads.
    let project_reason = || {
        classify(
            fold.resolved.file(idx),
            fold.inferred_file(idx),
            impl_file.syntax(),
            byte,
            Analysis::Project,
        )
        .map_or(UsesUnknown::NoName, |unavailable| {
            UsesUnknown::Symbol(unavailable.in_env(fold.shortfall))
        })
    };
    let Some((target_range, target_res)) =
        served_resolution_with_range(fold.resolved.file(idx), fold.inferred_file(idx), byte)
    else {
        return Ok(ProjectAnswer::NotServed {
            analysis: Analysis::SingleFile,
            project_reason: Some(project_reason()),
        });
    };
    let project_files = fold.resolved.len();
    if matches!(target_res, Resolution::Deferred(_) | Resolution::Unresolved) {
        return Ok(ProjectAnswer::Answer(ReferencesAnswer {
            mode: "project",
            target_kind: resolution_kind(target_res),
            project_files,
            scan: Err(project_reason()),
            label_cost: LabelCost::default(),
        }));
    }
    let mut labels = ProjectLabels::new(&fold);
    if labels.ambiguous_ranges_in(idx).contains(&target_range) {
        return Ok(ProjectAnswer::Answer(ReferencesAnswer {
            mode: "project",
            target_kind: resolution_kind(target_res),
            project_files,
            scan: Err(UsesUnknown::PossibleLabel),
            label_cost: labels.cost,
        }));
    }
    let decl_anchor = declaration_anchor(&fold.resolved, target_res, idx);
    let scan = collect_locations(
        &mut labels,
        uri,
        target_res,
        decl_anchor,
        include_declaration,
        docs,
        watch,
    )?;
    // A type's list holds its uses only where nothing written as its name is
    // left unresolved, in its own file or a later one ([`unresolved_spelling`]).
    // The claim covers types declared in the project's implementation files.
    // A referenced library's type has no declaration here
    // ([`type_declared_at`]), a signature file isn't searched (#2208), and an
    // exception is an `ExceptionCase`, not a `Type`; none of these is checked.
    let mut scan = scan;
    let declared = type_declared_at(&fold.resolved, target_res, idx).map(|(decl_file, def)| {
        let keys = type_keys(
            fold.parses.texts()[decl_file]
                .get(usize::from(def.range.start())..usize::from(def.range.end()))
                .unwrap_or_default(),
        );
        (decl_file, keys)
    });
    if let Some((_, None)) = declared {
        return Ok(ProjectAnswer::Answer(ReferencesAnswer {
            mode: "project",
            target_kind: resolution_kind(target_res),
            project_files,
            scan: Err(UsesUnknown::UnusualTypeName),
            label_cost: labels.cost,
        }));
    }
    if let Some((decl_file, Some(keys))) = declared {
        let mut abbreviations = Vec::new();
        for file_idx in decl_file..fold.resolved.len() {
            watch.check()?;
            let Some(impl_file) = fold.parses.files()[file_idx].file.as_impl() else {
                continue;
            };
            let found = unresolved_spelling(
                impl_file.syntax(),
                fold.resolved.file(file_idx),
                &keys,
                &mut abbreviations,
            );
            scan.spelling_tokens_visited += found.tokens_visited;
            if let Some(at) = found.first {
                let text = &fold.parses.texts()[file_idx];
                scan.incomplete = Some(UnresolvedPlace {
                    document: fold.parses.paths()[file_idx].display().to_string(),
                    line: offset_to_position(text, at).line as usize + 1,
                });
                break;
            }
        }
    }
    // An empty list says there are no uses, so it needs the proof. A list
    // already refused for a place left unresolved keeps that reason.
    let scan = if scan.locations.is_empty() && scan.incomplete.is_none() {
        match target_def(&fold.resolved, target_res, idx) {
            Some((file_idx, def)) => {
                let file = &fold.parses.files()[file_idx];
                // F# pairs a signature with the implementation of the same
                // qualified name.
                let has_signature = fold
                    .parses
                    .files()
                    .iter()
                    .any(|other| other.file.as_impl().is_none() && other.qnof == file.qnof);
                unused_in_own_file(
                    file.file.syntax(),
                    &fold.parses.texts()[file_idx],
                    def,
                    Analysed::InProject { has_signature },
                )
                .map(|()| scan)
            }
            None => Err(UsesUnknown::MayBeUsedElsewhere),
        }
    } else {
        Ok(scan)
    };
    Ok(ProjectAnswer::Answer(ReferencesAnswer {
        mode: "project",
        target_kind: resolution_kind(target_res),
        project_files,
        scan,
        label_cost: labels.cost,
    }))
}

/// How the file that declares a target was analysed.
#[derive(Debug, Clone, Copy)]
enum Analysed {
    /// As a Compile item of a project; `has_signature` says whether a
    /// signature file pairs with it.
    InProject { has_signature: bool },
    /// On its own, so we don't know whether a signature pairs with it.
    Alone,
}

/// The names a use can take without the source writing them, so that a
/// symbol of one of these names may be used where its name doesn't appear.
/// F#'s compiler writes these names itself when it turns some syntax into
/// ordinary code:
///
/// - `failwith`, the body of an `extern` without `DllImport` (`pars.fsy`);
/// - each segment of a qualified path the checker builds
///   (`CheckExpressions.fs`, `CheckComputationExpressions.fs`): an optional
///   argument's `Microsoft.FSharp.Core.Some` and `None`, an index or slice's
///   `Microsoft.FSharp.Core.LanguagePrimitives.IntrinsicFunctions.GetArray…`
///   and `Microsoft.FSharp.Core.Operators.OperatorIntrinsics.GetArraySlice…`
///   ([`written_by_the_compiler`] matches those by prefix), an interpolated
///   string's `System.String.Format` and
///   `System.Globalization.CultureInfo.InvariantCulture`, `assert`'s
///   `System.Diagnostics.Debug.Assert`, and a nullable operator's
///   `global.System.Nullable`. Every segment counts: a module abbreviation
///   or a value of that name could stand at any of them;
/// - a numeric literal's `NumericLiteralQ.FromOne` and the like.
///
/// The compiler's other names are binders it declares itself (`_arg1`,
/// `v`, `interpHole`), which shadow any of the user's, or members it looks
/// up on a value (a computation expression's `Bind`), or names of types.
const WRITTEN_BY_THE_COMPILER: [&str; 25] = [
    "failwith",
    "Microsoft",
    "FSharp",
    "Core",
    "Some",
    "None",
    "LanguagePrimitives",
    "IntrinsicFunctions",
    "Operators",
    "OperatorIntrinsics",
    "System",
    "String",
    "Format",
    "Globalization",
    "CultureInfo",
    "InvariantCulture",
    "Diagnostics",
    "Debug",
    "Assert",
    "Nullable",
    "FromZero",
    "FromOne",
    "FromInt32",
    "FromInt64",
    "FromString",
];

/// Check whether F#'s compiler may write `name` without the source writing
/// it ([`WRITTEN_BY_THE_COMPILER`]).
fn written_by_the_compiler(name: &str) -> bool {
    WRITTEN_BY_THE_COMPILER.contains(&name)
        || ["NumericLiteral", "GetArray", "SetArray", "GetString"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Decide whether an empty list is the right answer for `def`, declared in
/// the file whose tree is `root` and text `text`, when we found no
/// uses. It is only when nothing outside that file can use the symbol, and
/// its name appears nowhere else in the file. All of these must hold:
///
/// - The file holds no `#if`. Every conditional section starts with that text
///   (`lex.fsl`), so without it every build of the file compiles the same
///   code. (With it, another build's defines could make the same name a
///   public value.)
/// - The symbol is a value, a parameter or a pattern's local, declared by one
///   identifier without backticks, whose name the compiler never writes
///   itself ([`written_by_the_compiler`]), and is one of:
///   - declared inside an expression: a local value or function, a pattern's
///     variable, or a parameter of a local function or a lambda. Not one
///     inside a member, which an object expression declares (a member's
///     parameter can be named from another file, as `T.M(x = 1)`);
///   - in a file of a project with no signature: a parameter of a module's
///     `let` function, or a module value or function written `private`. A
///     class's `let` isn't one of these.
///
///   A file analysed on its own gets neither of the second kind, as we don't
///   know whether a signature pairs with it.
/// - The name's text appears nowhere in the file but at the declaration
///   ([`written_elsewhere`]): not in a comment, a string, inactive code or a
///   longer word. Every use of these symbols is an identifier written as the
///   name (`corpus-diff`'s `name_premise` checks that against FCS), so it
///   contains the name's text.
fn unused_in_own_file(
    root: &SyntaxNode,
    text: &str,
    def: &Def,
    analysed: Analysed,
) -> Result<(), UsesUnknown> {
    let unsure = Err(UsesUnknown::MayBeUsedElsewhere);
    match def.kind {
        DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal => {}
        DefKind::Type
        | DefKind::UnionCase
        | DefKind::ExceptionCase
        | DefKind::ActivePattern
        | DefKind::ActivePatternCase
        | DefKind::EnumCase
        | DefKind::Member
        | DefKind::TypeParam => return unsure,
    }
    if text.contains("#if") {
        return unsure;
    }
    let Some(token) = root
        .token_at_offset(def.range.start())
        .find(|token| token.kind() == SyntaxKind::IDENT_TOK && token.fcs_range() == def.range)
    else {
        return unsure;
    };
    // The declaration's own text. A declaration in backticks starts with a
    // backtick, so it isn't a plain name.
    let name = token.text();
    if !is_plain_name(name) || written_by_the_compiler(name) {
        return unsure;
    }
    if in_a_patterns_argument(&token) {
        return unsure;
    }
    match scope_of(&token) {
        Scope::Expression => {}
        Scope::ModuleLet => {
            let Analysed::InProject {
                has_signature: false,
            } = analysed
            else {
                return unsure;
            };
            if def.kind != DefKind::Parameter && !names_a_private_binding(&token) {
                return unsure;
            }
        }
        Scope::Other => return unsure,
    }
    match written_elsewhere(text, name, usize::from(def.range.start())) {
        Some(at) => Err(UsesUnknown::NameWrittenElsewhere {
            line: offset_to_position(text, at).line as usize + 1,
        }),
        None => Ok(()),
    }
}

/// Check whether the declaration `token` stands in an argument of a pattern
/// that applies a head to two or more arguments (`Scaled limit q`). Such a
/// head is a parameterized active pattern, and each argument but the last is
/// an expression, so `limit` may be a use of a value declared elsewhere,
/// however the resolver records it. A `let`'s function head (`let f x y`)
/// is a pattern of this shape too, and declares its arguments, unless its
/// head starts with an upper-case letter and may name an active pattern.
fn in_a_patterns_argument(token: &SyntaxToken) -> bool {
    let mut inner = None::<SyntaxNode>;
    for node in token.parent_ancestors() {
        if Expr::can_cast(node.kind()) || node.kind() == SyntaxKind::MATCH_CLAUSE {
            return false;
        }
        if node.kind() == SyntaxKind::LONG_IDENT_PAT {
            // The declaration is in an argument, not in the head.
            let in_argument = inner
                .as_ref()
                .is_some_and(|child| child.kind() != SyntaxKind::LONG_IDENT);
            let arguments = node
                .children()
                .filter(|child| Pat::can_cast(child.kind()))
                .count();
            let function_head = node
                .parent()
                .is_some_and(|parent| parent.kind() == SyntaxKind::BINDING)
                && node
                    .children()
                    .find(|child| child.kind() == SyntaxKind::LONG_IDENT)
                    .and_then(|head| head.first_token())
                    .is_some_and(|head| !head.text().starts_with(char::is_uppercase));
            if in_argument && arguments >= 2 && !function_head {
                return true;
            }
        }
        inner = Some(node);
    }
    false
}

/// Where a declaration stands, as [`unused_in_own_file`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Inside an expression, and not inside a member there.
    Expression,
    /// In a module's `let` (a `LET_DECL`), not inside an expression.
    ModuleLet,
    /// Anywhere else: in a member, a constructor, a class's `let`, an
    /// `extern` or a type.
    Other,
}

/// Find where the declaration `token` stands: the first of an expression, a
/// module's `let` or anything else that encloses it.
fn scope_of(token: &SyntaxToken) -> Scope {
    for node in token.parent_ancestors() {
        if Expr::can_cast(node.kind()) {
            return Scope::Expression;
        }
        match node.kind() {
            SyntaxKind::LET_DECL => return Scope::ModuleLet,
            SyntaxKind::MEMBER_DEFN
            | SyntaxKind::IMPLICIT_CTOR
            | SyntaxKind::GET_SET_MEMBER
            | SyntaxKind::GET_SET_ACCESSOR
            | SyntaxKind::MEMBER_LET_BINDINGS
            | SyntaxKind::EXTERN_DECL
            | SyntaxKind::TYPE_DEFN
            | SyntaxKind::NESTED_MODULE_DECL
            | SyntaxKind::MODULE_OR_NAMESPACE => return Scope::Other,
            _ => {}
        }
    }
    Scope::Other
}

/// Check whether the declaration `token` is the name a binding declares
/// `private`: its pattern (`f` in `private f x`, or `a` in `private a, b`) is
/// the binding's head, or an element of a tuple that is, and `private`
/// stands right before it.
fn names_a_private_binding(token: &SyntaxToken) -> bool {
    let Some(parent) = token.parent() else {
        return false;
    };
    let pattern = match parent.kind() {
        SyntaxKind::NAMED_PAT => parent,
        SyntaxKind::LONG_IDENT => {
            let one_segment = parent
                .children_with_tokens()
                .filter(|element| element.kind() == SyntaxKind::IDENT_TOK)
                .count()
                == 1;
            match parent.parent() {
                Some(head) if one_segment && head.kind() == SyntaxKind::LONG_IDENT_PAT => head,
                _ => return false,
            }
        }
        _ => return false,
    };
    let in_head = pattern.parent().is_some_and(|container| {
        container.kind() == SyntaxKind::BINDING
            || (container.kind() == SyntaxKind::TUPLE_PAT
                && container
                    .parent()
                    .is_some_and(|binding| binding.kind() == SyntaxKind::BINDING))
    });
    let mut before = pattern.prev_sibling_or_token();
    while before
        .as_ref()
        .is_some_and(|element| element.kind().is_trivia())
    {
        before = before.and_then(|element| element.prev_sibling_or_token());
    }
    in_head
        && before.is_some_and(|element| {
            element.kind() == SyntaxKind::ACCESS_TOK
                && element
                    .as_token()
                    .is_some_and(|access| access.text() == "private")
        })
}

/// Find the first place in `text` where `name`'s text appears, other than
/// `own` (the declaration's place).
///
/// `name` is the whole text of an identifier, so every character of it can
/// continue an identifier, while the character after the declaration can't
/// (the lexer ended the identifier there). So no match can start inside the
/// declaration and run past its end, and it's safe to search on from the
/// declaration's end. A match that starts before the declaration, whether
/// it overlaps it or not, is found first.
fn written_elsewhere(text: &str, name: &str, own: usize) -> Option<usize> {
    let first = text.find(name)?;
    if first != own {
        return Some(first);
    }
    let after = first + name.len();
    text[after..].find(name).map(|at| after + at)
}

/// Find the declaration of `target_res` (the target at a cursor in file
/// `cursor`), and the file it is in.
fn target_def(
    resolved: &ResolvedProject,
    target_res: Resolution,
    cursor: usize,
) -> Option<(usize, &Def)> {
    match target_res {
        Resolution::Local(id) => Some((cursor, resolved.file(cursor).def(id))),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => resolved.item_def(target_res),
        Resolution::Entity(_)
        | Resolution::Member { .. }
        | Resolution::UnionCase { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => None,
    }
}

/// Check that `name`, a declaration's own text, is a plain name: it starts
/// with a letter or `_` (not a backtick), and isn't an operator's compiled
/// name (`op_…`).
fn is_plain_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && !name.starts_with("op_")
}

/// The declaration of `target_res` (the target at a cursor in file `cursor`),
/// and the file it's in, if it's a type declared in the project.
fn type_declared_at(
    resolved: &ResolvedProject,
    target_res: Resolution,
    cursor: usize,
) -> Option<(usize, &Def)> {
    target_def(resolved, target_res, cursor).filter(|(_, def)| def.kind == DefKind::Type)
}

/// The keys F# looks a type declared as `declared` up by
/// (`LookupTypeNameNoArity`): its name without backticks and without a final
/// `` `digits ``, and without `Attribute` too where it ends so, as an
/// attribute is written. `None` for a name declared in backticks or starting
/// `op_`: F# can write those in other ways (an operator for `op_`), and we
/// don't look for them.
fn type_keys(declared: &str) -> Option<Vec<String>> {
    if declared.starts_with("``") || declared.starts_with("op_") {
        return None;
    }
    let key = lookup_key(declared);
    let mut keys = vec![key.to_string()];
    if let Some(short) = key
        .strip_suffix("Attribute")
        .filter(|short| !short.is_empty())
    {
        keys.push(short.to_string());
    }
    Some(keys)
}

/// The key F# looks the type name `text` up by: without double backticks,
/// and then without a final `` `digits `` (``T`1`` and ``T`0`` both find
/// `T`).
fn lookup_key(text: &str) -> &str {
    let name = text
        .strip_prefix("``")
        .and_then(|inner| inner.strip_suffix("``"))
        .unwrap_or(text);
    match name.rsplit_once('`') {
        Some((stem, digits))
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            stem
        }
        _ => name,
    }
}

/// What [`unresolved_spelling`] found, and how many identifiers it looked
/// at.
struct SpellingScan {
    first: Option<usize>,
    tokens_visited: usize,
}

/// Go through the identifiers of the tree `root` (whose resolutions are
/// `file`'s) in order, once, and find the first whose key ([`lookup_key`])
/// is one of `keys` and where the resolver recorded nothing definite: no
/// definition and no resolution, or a deferred one. Comments, strings and
/// inactive code aren't identifiers, so they don't count.
///
/// Every identifier with the name counts, whatever it names, so this refuses
/// more lists than it must: a type parameter, a member, a module or a field
/// written as the type's name refuses the list when the resolver records
/// nothing there. That is accepted. Telling those places apart from
/// position would be a second list of rules, and a gap in it would hide a
/// use (#2483); when references sends the uses it found with the refusal
/// (#175), the cost is small.
///
/// F# counts a call through an abbreviation of the type (`type Alias = T`,
/// then `Alias 1`) as a use of its constructor, and the abbreviation's name
/// isn't one of `keys`. So an identifier with the type's key inside an
/// abbreviation's right side adds the abbreviation's name to `abbreviations`,
/// which the caller carries on to later files, and any later identifier with
/// one of those keys is found too, whatever the resolver recorded there. An
/// abbreviation whose name is never written again costs nothing; one of an
/// abbreviation is found as a use of the first.
fn unresolved_spelling(
    root: &SyntaxNode,
    file: &ResolvedFile,
    keys: &[String],
    abbreviations: &mut Vec<String>,
) -> SpellingScan {
    let declarations: HashSet<TextRange> = file.defs().map(|def| def.range).collect();
    let mut tokens_visited = 0;
    for token in root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| token.kind() == SyntaxKind::IDENT_TOK)
    {
        tokens_visited += 1;
        let key = lookup_key(token.text());
        if abbreviations.iter().any(|k| k == key) {
            return SpellingScan {
                first: Some(usize::from(token.fcs_range().start())),
                tokens_visited,
            };
        }
        if !keys.iter().any(|k| k == key) {
            continue;
        }
        if let Some(abbreviation) = token
            .parent_ancestors()
            .find(|node| node.kind() == SyntaxKind::TYPE_ABBREV)
        {
            // The name the abbreviation declares, which comes before its
            // right side; with none found, the abbreviation refuses.
            match abbreviation_name(&abbreviation) {
                Some(name) => abbreviations.push(lookup_key(&name).to_string()),
                None => {
                    return SpellingScan {
                        first: Some(usize::from(token.fcs_range().start())),
                        tokens_visited,
                    };
                }
            }
        }
        let range = token.fcs_range();
        let recorded = file
            .resolutions()
            .get(&range)
            .or_else(|| file.attribute_resolutions().get(&range));
        let unresolved = match recorded {
            None => !declarations.contains(&range),
            Some(res) => matches!(res, Resolution::Deferred(_) | Resolution::Unresolved),
        };
        if unresolved {
            return SpellingScan {
                first: Some(usize::from(range.start())),
                tokens_visited,
            };
        }
    }
    SpellingScan {
        first: None,
        tokens_visited,
    }
}

/// The name the type abbreviation `abbreviation` (a `TYPE_ABBREV`) declares:
/// the last identifier of its definition's name.
fn abbreviation_name(abbreviation: &SyntaxNode) -> Option<String> {
    abbreviation
        .parent()
        .filter(|defn| defn.kind() == SyntaxKind::TYPE_DEFN)?
        .children()
        .find(|child| child.kind() == SyntaxKind::LONG_IDENT)?
        .children_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .last()
        .map(|t| t.text().to_string())
}

/// The (file_idx, range) of the binder for `target_res`, if any. `Local` is
/// anchored in the cursor's file; `Item` is anchored in whatever file
/// declares the export. `Entity`/`Member` have no source anchor — so
/// `include_declaration=false` is a no-op there.
fn declaration_anchor(
    resolved: &ResolvedProject,
    target_res: Resolution,
    cursor_file_idx: usize,
) -> Option<(usize, TextRange)> {
    match target_res {
        Resolution::Local(id) => {
            let range = resolved.file(cursor_file_idx).def(id).range;
            Some((cursor_file_idx, range))
        }
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (file_idx, def) = resolved.item_def(target_res)?;
            Some((file_idx, def.range))
        }
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => None,
        Resolution::Deferred(_) | Resolution::Unresolved => None,
    }
}

/// Walk every file in the project, collecting the ranges served as
/// `target_res` ([`matching_in_file`]). For a [`Resolution::Local`] only the
/// cursor's file can match (locals never escape their file), so the
/// iteration is bounded to one file in that case. Each file starts at a
/// checkpoint of `watch`.
fn collect_locations(
    labels: &mut ProjectLabels<'_>,
    request_uri: &Uri,
    target_res: Resolution,
    decl_anchor: Option<(usize, TextRange)>,
    include_declaration: bool,
    docs: &Vfs,
    watch: &Watch,
) -> Result<ReferenceScan, Superseded> {
    let fold = labels.fold;
    let ProjectFold {
        resolved, parses, ..
    } = fold;
    let target_key = decl_anchor.map_or(target_res, |(file, _)| {
        occurrence_key(resolved.file(file), file, target_res)
    });
    let file_range = match target_key {
        // A type is used by its own file and every later one.
        Resolution::EarlierFileType { file, .. } => file as usize..resolved.len(),
        Resolution::Local(_) => {
            // Only the cursor's file can have references to a local. Find
            // it via the same path-lookup we used in `project_references`;
            // we already know which one it is via `decl_anchor`'s file_idx,
            // so just use that.
            if let Some((idx, _)) = decl_anchor {
                idx..idx + 1
            } else {
                // Should be unreachable: a `Local` always has a decl_anchor
                // (its own binder). Defensive empty range.
                0..0
            }
        }
        _ => 0..resolved.len(),
    };

    // Each file's line index, built the first time a location in it is.
    let line_indexes: Vec<std::cell::OnceCell<LineIndex>> = parses
        .texts()
        .iter()
        .map(|_| std::cell::OnceCell::new())
        .collect();
    // Build a `Location` for a `(file, range)`, or `None` when no URI can be
    // formed. For the cursor's own file, preserve the request URI (the client may
    // have it open under a casing that differs from `parses.paths`); for other
    // files, prefer an open buffer's URI if one matches lexically, else build from
    // the disk path.
    let make_loc = |file_idx: usize, range: TextRange| -> Option<Location> {
        let uri = if same_path(&parses.paths()[file_idx], request_uri) {
            request_uri.clone()
        } else {
            preferred_uri(&parses.paths()[file_idx], docs)?
        };
        Some(Location {
            uri,
            range: indexed_range_to_lsp(
                line_indexes[file_idx].get_or_init(|| LineIndex::new(&parses.texts()[file_idx])),
                range,
            ),
        })
    };

    let files_scanned = file_range.len();
    let span = tracing::info_span!(
        "find_references.scan",
        files_scanned = files_scanned as i64,
        resolutions_scanned = tracing::field::Empty,
        result_count = tracing::field::Empty,
    );
    let _guard = span.enter();
    let mut out = Vec::new();
    let mut resolutions_scanned = 0;
    let mut decl_emitted = false;
    for file_idx in file_range {
        watch.check()?;
        let file = resolved.file(file_idx);
        let inferred = fold.inferred_file(file_idx);
        resolutions_scanned += file.resolutions().len()
            + file.attribute_resolutions().len()
            + inferred.map_or(0, |inferred| inferred.member_resolutions().len());
        let ambiguous_labels = labels.ambiguous_ranges_in(file_idx);
        let is_target = |res| occurrence_key(file, file_idx, res) == target_key;
        for range in matching_in_file(file, inferred, &parses.texts()[file_idx], is_target) {
            if ambiguous_labels.contains(&range) {
                continue;
            }
            if matches!(decl_anchor, Some((f, r)) if f == file_idx && r == range) {
                decl_emitted = true;
                if !include_declaration {
                    // Skip the binder's own self-range when the client opted out.
                    continue;
                }
            }
            if let Some(loc) = make_loc(file_idx, range) {
                out.push(loc);
            }
        }
    }
    // An active-pattern case's declaration span (the recognizer name) is recorded
    // as the *recognizer* (`Resolution::Local`), not the case's `Item`, so
    // `matching_in_file` never yields it (unlike an ordinary value or union case,
    // whose declaration self-resolves to the target). When the client wants the
    // declaration, add the anchor explicitly — deduped by `decl_emitted`.
    if include_declaration
        && !decl_emitted
        && let Some((f, r)) = decl_anchor
        && let Some(loc) = make_loc(f, r)
    {
        out.push(loc);
    }
    span.record("resolutions_scanned", resolutions_scanned as i64);
    span.record("result_count", out.len() as i64);
    Ok(ReferenceScan {
        locations: out,
        files_scanned,
        resolutions_scanned,
        incomplete: None,
        spelling_tokens_visited: 0,
    })
}

/// Whether a `parses.paths` entry is the same file as `request_uri` under
/// the platform's path-equality rule.
fn same_path(path: &std::path::Path, request_uri: &Uri) -> bool {
    let Ok(req_path) = request_uri.to_file_path() else {
        return false;
    };
    paths_equal(&lexically_normalize(path), &lexically_normalize(&req_path))
}

/// The project-wide identity of `res`, an occurrence in Compile-order file
/// `file_idx` (`file`): a type is [`Resolution::Local`] in the file declaring
/// it and [`Resolution::EarlierFileType`] in every later one, so a `Local`
/// naming a type the file places for later files is keyed the second way.
/// Every other resolution is its own key; a `Local` stays file-scoped because
/// nothing outside its file names it.
fn occurrence_key(file: &ResolvedFile, file_idx: usize, res: Resolution) -> Resolution {
    match res {
        Resolution::Local(def) => match file.placed_type_index(def) {
            Some(index) => Resolution::EarlierFileType {
                file: u32::try_from(file_idx).expect("more than u32::MAX files"),
                index,
            },
            None => res,
        },
        other => other,
    }
}

/// Every range of `file` (folded from `text`) served as a target
/// ([`served_records`]), in source order: a record `(range, res)`
/// of `file.resolutions()`, of the attribute-type resolutions (which live in
/// their own map, EX-3 §2(d), but are ordinary occurrences for reference
/// listing: `[<MyAttr>]` is a use of the attribute type), or of `inferred`'s
/// member resolutions, where `is_target(res)` holds and some cursor in
/// `range` is served `(range, res)`. A record no cursor is served (one every
/// cursor in which a smaller record claims, or a resolver deferral inference
/// stands in for) is not an occurrence: a cursor there would be served
/// something else.
///
/// Each use is listed once, by one range: `is_target` holds of one
/// resolution in a file (a type the file declares is keyed as
/// [`Resolution::EarlierFileType`] of this file, which no record of the file
/// itself names), and [`served_records`] serves no range as two answers and no
/// range of one answer inside another.
///
/// The served set is a `HashSet`, whose iteration order is randomised per
/// instance, so without the sort two folds of the same text — a cache hit and
/// a cold session, or two cold sessions — list the same references in
/// different orders.
fn matching_in_file(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    text: &str,
    is_target: impl Fn(Resolution) -> bool,
) -> Vec<TextRange> {
    // Every served record is one of these, so a file recording no target
    // serves none, and is not swept.
    let members = inferred.map(InferredFile::member_resolutions);
    let records_a_target = file
        .resolutions()
        .iter()
        .chain(file.attribute_resolutions().iter())
        .chain(members.into_iter().flatten())
        .any(|(_, res)| is_target(*res));
    if !records_a_target {
        return Vec::new();
    }
    let mut ranges: Vec<TextRange> = served_records(file, inferred, text)
        .into_iter()
        .filter(|(_, res)| is_target(*res))
        .map(|(range, _)| range)
        .collect();
    ranges.sort_unstable_by_key(|range| (range.start(), range.end()));
    ranges
}

/// Single-file fallback: parse the buffer in isolation. Resolves locals /
/// parameters / same-file top-level bindings — anything cross-file or
/// cross-assembly is out of reach without project context, so this is
/// strictly less powerful than `project_references` and never used when
/// the project path succeeded.
fn single_file_references(
    state: &mut State,
    uri: &Uri,
    text: &Arc<str>,
    byte: usize,
    include_declaration: bool,
    analysis: Analysis,
    project_reason: Option<UsesUnknown>,
) -> ReferencesAnswer {
    let span = tracing::info_span!("find_references.single_file");
    let _guard = span.enter();
    // Where the folds serve the file, a cursor the single-file analysis
    // cannot identify either has the project's reason, as hover gives it.
    let unknown = |target_kind, why: UsesUnknown| ReferencesAnswer {
        mode: "single_file",
        target_kind,
        project_files: 1,
        scan: Err(project_reason.clone().unwrap_or(why)),
        label_cost: LabelCost::default(),
    };
    // A parse the defines verdict does not decide declines (#1246).
    let Some(source) = state.parse_buffer(uri, text, FileKind::Impl) else {
        return unknown("undecided_defines", UsesUnknown::UndecidedDefines);
    };
    let Some(parse) = source.parse() else {
        return unknown("parse_error", UsesUnknown::NotAnalysed);
    };
    // Whether another language version would read the file into another tree.
    let version_matters = parse.shape_depends_on_language_version;
    let Some(file) = ImplFile::cast(parse.root.clone()) else {
        return unknown("unsupported_file", UsesUnknown::NotAnalysed);
    };
    let resolved = super::resolve_alone(&file);
    // What hover explains at the cursor, read on its own as hover reads it,
    // from this parse and resolution; not asked where the project's reason
    // answers.
    let mut reason = || match &project_reason {
        Some(reason) => reason.clone(),
        None => {
            single_file_unavailable_reason_in(state, uri, text, byte, analysis, &file, &resolved)
                .map_or(UsesUnknown::NoName, |(unavailable, _)| {
                    UsesUnknown::Symbol(unavailable)
                })
        }
    };
    // The serving precedence with no inference to consult: the resolver's
    // answer, else its deferral.
    let Some((target_range, target_res)) = served_resolution_with_range(&resolved, None, byte)
    else {
        return unknown("none", reason());
    };
    if matches!(target_res, Resolution::Deferred(_) | Resolution::Unresolved) {
        return unknown(resolution_kind(target_res), reason());
    }
    let ambiguous_labels = ambiguous_argument_label_ranges(file.syntax(), &mut 0, |_| false);
    if ambiguous_labels.contains(&target_range) {
        return unknown(resolution_kind(target_res), UsesUnknown::PossibleLabel);
    }
    // The declaration anchor in the single-file case: a `Local` has its
    // binder in this file; an `Item` defined in this same file is also
    // resolvable here (the binder lives in `resolved`'s own arena). Any
    // resolution kind that has no in-file def returns `None` from
    // `resolved_def`, so include_declaration is a no-op for it.
    let decl_range = resolved.resolved_def(target_res).map(|d| d.range);

    let files_scanned = 1;
    let resolutions_scanned = resolved.resolutions().len() + resolved.attribute_resolutions().len();
    let scan_span = tracing::info_span!(
        "find_references.scan",
        files_scanned = files_scanned as i64,
        resolutions_scanned = resolutions_scanned as i64,
        result_count = tracing::field::Empty,
    );
    let _scan_guard = scan_span.enter();
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    // Attribute-type occurrences live in their own map (EX-3 §2(d)) but are
    // ordinary references of the target type — `matching_in_file` chains them
    // in, exactly as for the project path.
    for range in matching_in_file(&resolved, None, text, |res| res == target_res) {
        if ambiguous_labels.contains(&range) {
            continue;
        }
        if !include_declaration && decl_range == Some(range) {
            continue;
        }
        out.push(Location {
            uri: uri.clone(),
            range: indexed_range_to_lsp(&lines, range),
        });
    }
    scan_span.record("result_count", out.len() as i64);
    // A type's list holds its uses only where nothing written as its name is
    // left unresolved ([`unresolved_spelling`]).
    let keys = resolved
        .resolved_def(target_res)
        .filter(|def| def.kind == DefKind::Type)
        .map(|def| {
            type_keys(
                text.get(usize::from(def.range.start())..usize::from(def.range.end()))
                    .unwrap_or_default(),
            )
        });
    let found = keys
        .as_ref()
        .and_then(Option::as_ref)
        .map(|keys| unresolved_spelling(file.syntax(), &resolved, keys, &mut Vec::new()));
    // A buffer with no file is named by its URI.
    let document = uri.to_file_path().map_or_else(
        |()| uri.as_str().to_string(),
        |path| path.display().to_string(),
    );
    let scan = if matches!(keys, Some(None)) {
        Err(UsesUnknown::UnusualTypeName)
    } else {
        let scan = ReferenceScan {
            locations: out,
            files_scanned,
            resolutions_scanned,
            incomplete: found
                .as_ref()
                .and_then(|found| found.first)
                .map(|at| UnresolvedPlace {
                    document,
                    line: offset_to_position(text, at).line as usize + 1,
                }),
            spelling_tokens_visited: found.map_or(0, |found| found.tokens_visited),
        };
        // An empty list says there are no uses, so it needs the proof. We
        // don't know which language version builds a file analysed alone, so
        // its tree must be the same at every version. A list already refused
        // for a place left unresolved keeps that reason.
        if !scan.locations.is_empty() || scan.incomplete.is_some() {
            Ok(scan)
        } else if version_matters {
            Err(UsesUnknown::MayBeUsedElsewhere)
        } else {
            match resolved.resolved_def(target_res) {
                Some(def) => {
                    unused_in_own_file(file.syntax(), text, def, Analysed::Alone).map(|()| scan)
                }
                None => Err(UsesUnknown::MayBeUsedElsewhere),
            }
        }
    };
    ReferencesAnswer {
        mode: "single_file",
        target_kind: resolution_kind(target_res),
        project_files: 1,
        scan,
        label_cost: LabelCost::default(),
    }
}

/// Ranges which might be named-argument labels in a call.
///
/// `f(name = value)` and `f (name = value)` have the same argument expression
/// shape whether `f` is a method accepting a named argument or an ordinary
/// function accepting a Boolean equality. An optional `?name` is certainly a
/// label, but the callee's type is still needed to identify its parameter.
/// Explicit construction and object expressions carry the same argument shape
/// directly on their `New` / `ObjExpr` nodes. Find-references makes no claim for
/// these label ranges. The resolver already leaves a label unresolved unless the
/// callee is provably a function, where `name = value` is an equality and both
/// operands resolve (`Resolver::resolve_method_args` in `borzoi-sema`); this
/// filter is coarser, dropping the left operand of such an equality too,
/// except in an application whose head `keep` accepts.
///
/// Each application spine (`f a b c`, nested `App`s down its function) is
/// walked once, from its outermost application, so the walk takes one step
/// per application (`steps`). `keep` is asked about a spine's head, once,
/// and only where some level of the spine has a possible label `name =
/// value` (an optional label, `?name = value`, is left out whatever the
/// head): the
/// expression past every argument, which is never itself a non-infix
/// application, or `None` where the spine ends at an infix one.
fn ambiguous_argument_label_ranges(
    root: &SyntaxNode,
    steps: &mut usize,
    mut keep: impl FnMut(Option<&Expr>) -> bool,
) -> HashSet<TextRange> {
    let mut ranges = HashSet::new();
    for expression in root.descendants_of::<Expr>() {
        let argument = match expression {
            Expr::App(application) => {
                // A spine is walked from its outermost application.
                if let Some(Expr::App(parent)) = application.syntax().parent().and_then(Expr::cast)
                    && parent
                        .func()
                        .is_some_and(|func| func.syntax() == application.syntax())
                {
                    continue;
                }
                let mut labels = HashSet::new();
                let mut optional = HashSet::new();
                let mut level = Some(application);
                let mut head = None;
                while let Some(application) = level.take() {
                    *steps += 1;
                    if application.is_infix() {
                        break;
                    }
                    let func = application.func();
                    // FCS lowers every completed infix expression to a non-infix
                    // outer `App` whose function is the inner infix `App`. Its
                    // argument is the operator's RHS, not a call argument list.
                    let after_infix = matches!(&func, Some(Expr::App(inner)) if inner.is_infix());
                    if !after_infix
                        && !is_query_join_on_wrapper(&application)
                        && let Some(argument) = application.arg()
                    {
                        collect_ambiguous_argument_labels(&argument, &mut labels, &mut optional);
                    }
                    match func {
                        Some(Expr::App(inner)) if !inner.is_infix() => level = Some(inner),
                        Some(Expr::App(_)) => {}
                        other => head = other,
                    }
                }
                // An optional label (`?x = v`) is a label whatever the head.
                ranges.extend(optional);
                if !labels.is_empty() && !keep(head.as_ref()) {
                    ranges.extend(labels);
                }
                continue;
            }
            Expr::New(construction) => construction.arg(),
            Expr::ObjExpr(object_expression) => object_expression.arg(),
            _ => continue,
        };
        if let Some(argument) = argument {
            let mut optional = HashSet::new();
            collect_ambiguous_argument_labels(&argument, &mut ranges, &mut optional);
            ranges.extend(optional);
        }
    }
    ranges
}

/// What the label filter costs one request, recorded on its span
/// (`label_head_steps`, `label_export_entries`): the steps its walks take
/// ([`ambiguous_argument_label_ranges`]), and the exported items visited to
/// build the map of other files' items ([`ProjectLabels::exported`]).
#[derive(Default)]
struct LabelCost {
    head_steps: usize,
    export_entries: usize,
}

/// The label filter over a project's fold, for one request: each file's
/// ranges are computed once, a head is decided only for a spine with a
/// possible label, and a head declared in another file is read from one map
/// of every file's exports.
struct ProjectLabels<'a> {
    fold: &'a ProjectFold,
    ranges: HashMap<usize, HashSet<TextRange>>,
    /// Whether each exported item whose def is its own file's is a function
    /// or value, built the first time a head from another file has a label.
    exported: Option<HashMap<ItemId, bool>>,
    cost: LabelCost,
}

impl<'a> ProjectLabels<'a> {
    fn new(fold: &'a ProjectFold) -> Self {
        ProjectLabels {
            fold,
            ranges: HashMap::new(),
            exported: None,
            cost: LabelCost::default(),
        }
    }

    /// The ranges of ambiguous labels in file `idx`.
    fn ambiguous_ranges_in(&mut self, idx: usize) -> &HashSet<TextRange> {
        if !self.ranges.contains_key(&idx) {
            let fold = self.fold;
            let mut steps = 0;
            let ranges = ambiguous_argument_label_ranges(
                fold.parses.files()[idx].file.syntax(),
                &mut steps,
                |head| self.proves(idx, head),
            );
            self.cost.head_steps += steps;
            self.ranges.insert(idx, ranges);
        }
        &self.ranges[&idx]
    }

    /// Whether FCS applies `head` as a function, so that an argument shaped
    /// `name = value` is an equality: `head` is one bare identifier which the
    /// resolver records in item `idx` as a local or module-level function or
    /// value ([`DefKind::Value`], a parameter or a pattern's local), never a
    /// union case, a type, a member or a deferral. An item declared in
    /// another file is read from [`Self::exported`]; one exported through a
    /// signature, whose def is the signature's, is not in it, so is not
    /// proved.
    fn proves(&mut self, idx: usize, head: Option<&Expr>) -> bool {
        let range = match head {
            Some(Expr::Ident(ident)) => ident.ident().map(|token| token.fcs_range()),
            Some(Expr::LongIdent(long)) => long.long_ident().and_then(|path| {
                let mut idents = path.idents();
                let only = idents.next()?;
                idents.next().is_none().then(|| only.fcs_range())
            }),
            _ => None,
        };
        let Some(range) = range else {
            return false;
        };
        let file = self.fold.resolved.file(idx);
        match file.resolution_at(range) {
            Some(Resolution::Local(id)) => is_function_or_value(file.def(id).kind),
            Some(res @ Resolution::Item(id)) => match file.resolved_def(res) {
                Some(def) => is_function_or_value(def.kind),
                None => self.exported().get(&id).copied().unwrap_or(false),
            },
            _ => false,
        }
    }

    /// Every file's exported items whose def is in the file's own arena, by
    /// whether it is a function or value: one pass over the exports, made
    /// once per request, the first time it is asked.
    fn exported(&mut self) -> &HashMap<ItemId, bool> {
        let resolved = &self.fold.resolved;
        let cost = &mut self.cost;
        self.exported.get_or_insert_with(|| {
            let mut exported = HashMap::new();
            for idx in 0..resolved.len() {
                let file = resolved.file(idx);
                for item in file.exports().iter() {
                    cost.export_entries += 1;
                    if let Some(def) = item.def() {
                        exported.insert(item.id(), is_function_or_value(file.def(def).kind));
                    }
                }
            }
            exported
        })
    }
}

/// Whether a def of `kind` is a function or a value FCS applies as one.
fn is_function_or_value(kind: DefKind) -> bool {
    matches!(
        kind,
        DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal
    )
}

/// Whether this is the synthetic `xs on (a = b)` application on a query
/// `JoinIn` RHS. Its left-nested shape is `App(App(xs, on), Paren(equality))`;
/// an ordinary call used directly as either operand does not carry the bare
/// `on` argument and remains eligible for label filtering.
fn is_query_join_on_wrapper(application: &AppExpr) -> bool {
    let Some(Expr::JoinIn(join)) = application.syntax().parent().and_then(Expr::cast) else {
        return false;
    };
    if !join
        .rhs()
        .is_some_and(|rhs| rhs.syntax() == application.syntax())
    {
        return false;
    }
    let Some(Expr::App(prefix)) = application.func() else {
        return false;
    };
    let Some(Expr::Ident(on)) = prefix.arg() else {
        return false;
    };
    on.ident().is_some_and(|token| token.text() == "on")
}

/// Inspect only the direct elements of one application argument list. An
/// equality nested inside a record, lambda, or other expression is an ordinary
/// sub-expression rather than a possible label.
fn collect_ambiguous_argument_labels(
    argument: &Expr,
    ranges: &mut HashSet<TextRange>,
    optional: &mut HashSet<TextRange>,
) {
    let Some(inner) = (match argument {
        Expr::Paren(paren) => paren.inner(),
        other => Some(other.clone()),
    }) else {
        return;
    };

    if let Expr::Tuple(tuple) = &inner
        && !tuple.is_struct()
    {
        for element in tuple.elements() {
            match ambiguous_argument_label(&element) {
                Some((range, false)) => _ = ranges.insert(range),
                Some((range, true)) => _ = optional.insert(range),
                None => {}
            }
        }
    } else {
        match ambiguous_argument_label(&inner) {
            Some((range, false)) => _ = ranges.insert(range),
            Some((range, true)) => _ = optional.insert(range),
            None => {}
        }
    }
}

/// The possible label range of a direct argument element shaped
/// `App[InfixApp[label, "="], value]`, and whether it is optional (`?label`).
fn ambiguous_argument_label(element: &Expr) -> Option<(TextRange, bool)> {
    let Expr::App(outer) = element else {
        return None;
    };
    if outer.is_infix() {
        return None;
    }
    let Expr::App(equals) = outer.func()? else {
        return None;
    };
    if !equals.is_infix()
        || !equals.func().is_some_and(|operator| {
            let mut tokens = operator.syntax().tokens_where(|k| !k.is_trivia());
            matches!(
                tokens.next(),
                Some(token) if token.kind() == SyntaxKind::IDENT_TOK && token.text() == "="
            ) && tokens.next().is_none()
        })
    {
        return None;
    }
    let label = equals.arg()?;
    match label {
        Expr::Ident(_) => Some((label.syntax().text_range(), false)),
        Expr::LongIdent(optional)
            if optional
                .syntax()
                .children_with_tokens()
                .filter_map(|element| element.into_token())
                .any(|token| token.kind() == SyntaxKind::QMARK_TOK) =>
        {
            let path = optional.long_ident()?;
            let mut idents = path.idents();
            let ident = idents.next()?;
            idents.next().is_none().then(|| (ident.fcs_range(), true))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_trace::capture;
    use lsp_types::{
        PartialResultParams, Position, ReferenceContext, TextDocumentIdentifier,
        TextDocumentPositionParams, WorkDoneProgressParams,
    };
    use std::fs;
    use tempfile::TempDir;

    fn params(uri: Uri, include_declaration: bool) -> ReferenceParams {
        ReferenceParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: Position {
                    line: 0,
                    character: 4,
                },
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: ReferenceContext {
                include_declaration,
            },
        }
    }

    #[test]
    fn telemetry_describes_the_single_file_scan_and_answer() {
        let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
        let mut state = State::default();
        state
            .docs
            .insert(uri.clone(), "let x = 1\nlet y = x + x\n".to_string());

        let (locations, trace) = capture(|| handle(&mut state, params(uri, true)));
        assert_eq!(locations.unwrap().len(), 3);

        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("single_file"));
        assert_eq!(request.field("target_kind"), Some("item"));
        assert_eq!(request.field("project_files"), Some("1"));
        assert_eq!(request.field("files_scanned"), Some("1"));
        assert_eq!(request.field("result_count"), Some("3"));
        assert_eq!(request.i64_field("project_files"), Some(1));
        assert_eq!(request.i64_field("files_scanned"), Some(1));
        let resolutions_scanned = request
            .i64_field("resolutions_scanned")
            .expect("resolution count is a signed integer");
        assert!(resolutions_scanned >= 3);
        assert_eq!(request.i64_field("result_count"), Some(3));

        let scan = trace.only_span("find_references.scan");
        assert_eq!(scan.field("files_scanned"), Some("1"));
        assert_eq!(scan.field("result_count"), Some("3"));
        assert_eq!(scan.i64_field("files_scanned"), Some(1));
        assert_eq!(
            scan.i64_field("resolutions_scanned"),
            Some(resolutions_scanned)
        );
        assert_eq!(scan.i64_field("result_count"), Some(3));
    }

    #[test]
    fn telemetry_uses_signed_zero_counts_for_a_missing_buffer() {
        let uri = Uri::parse("inmemory:///Missing.fs").unwrap();
        let mut state = State::default();

        let (locations, trace) = capture(|| handle(&mut state, params(uri, true)));
        assert_eq!(locations, Err(UsesUnknown::NoText));

        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("no_request_text"));
        for field in [
            "project_files",
            "files_scanned",
            "resolutions_scanned",
            "result_count",
        ] {
            assert_eq!(request.i64_field(field), Some(0), "field {field}");
        }
    }

    /// A buffer that is open, but which a path-equal one opened earlier
    /// shadows with another text ([`crate::vfs::Vfs::request_text`]), is
    /// traced as having no request text, as a missing one is: not as a
    /// missing buffer.
    #[test]
    fn telemetry_names_a_shadowed_buffer() {
        let first = Uri::parse("file:///w/A.fs").unwrap();
        let later = Uri::parse("file:///w/%41.fs").unwrap();
        let mut state = State::default();
        state.docs.insert(first, "let x = 1\n".to_string());
        state.docs.insert(later.clone(), "let y = 2\n".to_string());

        let (locations, trace) = capture(|| handle(&mut state, params(later, true)));
        assert_eq!(locations, Err(UsesUnknown::NoText));
        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("no_request_text"));
    }

    /// A project of `files`, `(name, text)` in Compile order, in a temporary
    /// directory, with every buffer open.
    fn project_state(files: &[(String, String)]) -> (TempDir, State, Vec<Uri>) {
        let tmp = TempDir::new().unwrap();
        let items: String = files
            .iter()
            .map(|(name, _)| format!("<Compile Include=\"{name}\" />"))
            .collect();
        fs::write(
            tmp.path().join("P.fsproj"),
            format!("<Project><ItemGroup>{items}</ItemGroup></Project>"),
        )
        .unwrap();
        let mut state = State::default();
        state
            .workspace
            .ask_hostfxr_in(crate::sdk_host::HostfxrAsker::new(
                crate::sdk_host::hosted::helper(),
            ));
        let mut uris = Vec::new();
        for (name, text) in files {
            let path = tmp.path().join(name);
            fs::write(&path, text).unwrap();
            let uri = Uri::from_file_path(path).unwrap();
            state.docs.insert(uri.clone(), text.clone());
            uris.push(uri);
        }
        (tmp, state, uris)
    }

    /// The label filter's cost, `(head steps, export entries visited)`, of
    /// find-references at `position` of the first file, which must answer
    /// from the project.
    fn label_cost(files: &[(String, String)], position: Position) -> (i64, i64) {
        label_cost_at(files, 0, position)
    }

    /// [`label_cost`] at `position` of file `cursor`.
    fn label_cost_at(files: &[(String, String)], cursor: usize, position: Position) -> (i64, i64) {
        let (_tmp, mut state, uris) = project_state(files);
        let mut params = params(uris[cursor].clone(), true);
        params.text_document_position.position = position;
        let (locations, trace) = capture(|| handle(&mut state, params));
        assert!(locations.is_ok_and(|l| !l.is_empty()), "a list");
        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("project"));
        let field = |name| request.i64_field(name).unwrap_or_else(|| panic!("{name}"));
        (field("label_head_steps"), field("label_export_entries"))
    }

    /// One call of `f` to `n` arguments, each `(x = x)` or `true`: the label
    /// filter takes one step per application (`n` of the call's, and the
    /// `n` equalities' own, `(=) x` applied to `x`), once per request however
    /// many arguments the spine has, and visits no export, `f` being the
    /// file's own. Asked from `x`'s binder, an item, so the scan reads the
    /// file too.
    #[test]
    fn a_curried_call_costs_one_step_per_application() {
        for n in [8, 64] {
            for labelled in [true, false] {
                let params: String = (0..n).map(|i| format!(" (a{i}: bool)")).collect();
                let argument = if labelled { " (x = x)" } else { " true" };
                let text = format!(
                    "module A\nlet f{params} = true\nlet x = true\nlet r = f{}\n",
                    argument.repeat(n)
                );
                let cost = label_cost(
                    &[("A.fs".to_string(), text)],
                    Position {
                        line: 2,
                        character: 4,
                    },
                );
                let applications = if labelled { 2 * n } else { n };
                assert_eq!(
                    cost,
                    (applications as i64, 0),
                    "n = {n}, labelled = {labelled}"
                );
            }
        }
    }

    /// A chain of `n` implementation files, each with a signature file or
    /// without, each calling the previous one's `g` through an `open`, as
    /// `g (x = true)` or `g true`. Every implementation file exports `g`, `x`
    /// and `r` (the first, `g` alone), and every signature file `g`.
    fn chain(n: usize, labelled: bool, signatures: bool) -> Vec<(String, String)> {
        let argument = if labelled { "(x = true)" } else { "true" };
        let mut files = Vec::new();
        for k in 0..n {
            if signatures {
                files.push((
                    format!("F{k}.fsi"),
                    format!("module F{k}\nval g: bool -> bool\n"),
                ));
            }
            let text = if k == 0 {
                "module F0\nlet g (x: bool) = x\n".to_string()
            } else {
                format!(
                    "module F{k}\nopen F{}\nlet x = true\nlet r = g {argument}\nlet g (x: bool) = x\n",
                    k - 1
                )
            };
            files.push((format!("F{k}.fs"), text));
        }
        files
    }

    /// [`chain`] of `n` and `8n` files: the label filter takes one step per
    /// application, and visits every export once, to build the map of other
    /// files' items, where a call has a label, and none where none does.
    /// Asked from `F0.fs`'s `g`, so the scan reads every file.
    /// In [`chain`], from `F1.fs`'s `x`: the left of `g (x = true)` is listed
    /// where `g` is `F0.fs`'s own export, and left out where it is exported
    /// through `F0.fsi`, whose def the map does not follow. There it's `x`'s
    /// only use, and `x` is a public value another file may use, so we give
    /// no empty list.
    #[test]
    fn a_head_exported_through_a_signature_is_not_proved() {
        for signatures in [false, true] {
            let files = chain(2, true, signatures);
            let cursor = files.iter().position(|(name, _)| name == "F1.fs").unwrap();
            let (_tmp, mut state, uris) = project_state(&files);
            let mut params = params(uris[cursor].clone(), false);
            params.text_document_position.position = Position {
                line: 2,
                character: 4,
            };
            let answer = handle(&mut state, params);
            if signatures {
                assert_eq!(answer, Err(UsesUnknown::MayBeUsedElsewhere));
                continue;
            }
            let locations = answer.unwrap();
            let label = Position {
                line: 3,
                character: 11,
            };
            assert_eq!(
                locations.iter().any(|l| l.range.start == label),
                !signatures,
                "signatures = {signatures}: {locations:#?}"
            );
        }
    }

    #[test]
    fn other_files_heads_cost_one_pass_over_the_exports() {
        for n in [4_usize, 32] {
            for signatures in [false, true] {
                for labelled in [true, false] {
                    let files = chain(n, labelled, signatures);
                    let cursor = files.iter().position(|(name, _)| name == "F0.fs").unwrap();
                    let (steps, entries) = label_cost_at(
                        &files,
                        cursor,
                        Position {
                            line: 1,
                            character: 4,
                        },
                    );
                    let calls = (n - 1) as i64;
                    // Each call, and each call's equality.
                    let applications = if labelled { 2 * calls } else { calls };
                    let exports = (1 + 3 * (n - 1) + if signatures { n } else { 0 }) as i64;
                    let what = format!("n = {n}, signatures = {signatures}, labelled = {labelled}");
                    assert_eq!(steps, applications, "{what}");
                    assert_eq!(entries, if labelled { exports } else { 0 }, "{what}");
                }
            }
        }
    }

    /// The single-file resolutions (`single_file.resolve` spans) and the
    /// parse lookups (parsed or reused) one request of `params` makes.
    fn single_file_work(state: &mut State, params: ReferenceParams) -> (usize, u64) {
        state.semantic.parses_mut().begin_generation();
        let (_, trace) = capture(|| handle(state, params));
        let parses = state.semantic.parses_mut().end_generation();
        (
            trace.spans_named("single_file.resolve").len(),
            parses.parsed + parses.reused,
        )
    }

    /// A file analysed alone, under a `file:` URI no project owns and under
    /// one that names no file, asked at a space, at an unbound name and at a
    /// bound one: each request resolves the file once and looks its parse up
    /// once, as the empty list did, whether it lists or says why it cannot.
    #[test]
    fn a_file_alone_is_parsed_and_resolved_once_per_request() {
        let tmp = TempDir::new().unwrap();
        let text = "let x = 1\nlet y = x + nowhere\n";
        let path = tmp.path().join("Alone.fs");
        fs::write(&path, text).unwrap();
        for uri in [
            Uri::from_file_path(&path).unwrap(),
            "untitled:Alone.fs".parse::<Uri>().unwrap(),
        ] {
            let mut state = State::default().with_ownership_ceiling(tmp.path());
            state.docs.insert(uri.clone(), text.to_string());
            for (line, character, expect_list) in [(0, 3, false), (1, 13, false), (1, 8, true)] {
                let mut params = params(uri.clone(), true);
                params.text_document_position.position = Position { line, character };
                let listed = handle(&mut state, params.clone()).is_ok();
                assert_eq!(listed, expect_list, "{uri:?} at {line}:{character}");
                assert_eq!(
                    single_file_work(&mut state, params),
                    (1, 1),
                    "{uri:?} at {line}:{character}: (resolutions, parse lookups)"
                );
            }
        }
    }

    /// A signature file analysed alone, at a `val`'s name the implementation
    /// grammar loses: resolved once, and parsed once more under the signature
    /// grammar, which hover's reason needs there.
    #[test]
    fn a_signature_file_alone_is_parsed_again_only_under_its_own_grammar() {
        let tmp = TempDir::new().unwrap();
        let text = "module S\nval f : int\n";
        let path = tmp.path().join("Alone.fsi");
        fs::write(&path, text).unwrap();
        let uri = Uri::from_file_path(&path).unwrap();
        let mut state = State::default().with_ownership_ceiling(tmp.path());
        state.docs.insert(uri.clone(), text.to_string());
        let mut params = params(uri, true);
        params.text_document_position.position = Position {
            line: 1,
            character: 4,
        };
        assert!(handle(&mut state, params.clone()).is_err());
        assert_eq!(single_file_work(&mut state, params), (1, 2));
    }

    #[test]
    fn telemetry_identifies_a_fully_cached_project_lookup() {
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("P.fsproj");
        let a = tmp.path().join("A.fs");
        let b = tmp.path().join("B.fs");
        fs::write(
            &project,
            r#"<Project>
              <ItemGroup>
                <Compile Include="A.fs" />
                <Compile Include="B.fs" />
              </ItemGroup>
            </Project>"#,
        )
        .unwrap();
        let a_text = "module Shared\nlet foo = 1\n";
        let b_text = "module Other\nlet x = Shared.foo\nlet y = Shared.foo\n";
        fs::write(&a, a_text).unwrap();
        fs::write(&b, b_text).unwrap();
        let a_uri = Uri::from_file_path(a).unwrap();
        let b_uri = Uri::from_file_path(b).unwrap();
        let mut state = State::default();
        // The project names no SDK, so the env's root is the host's, from a
        // probe whose pick hostfxr confirms, as the server names its helper.
        state
            .workspace
            .ask_hostfxr_in(crate::sdk_host::HostfxrAsker::new(
                crate::sdk_host::hosted::helper(),
            ));
        state.docs.insert(a_uri.clone(), a_text.to_string());
        state.docs.insert(b_uri, b_text.to_string());
        let reference_params = || {
            let mut params = params(a_uri.clone(), true);
            params.text_document_position.position = Position {
                line: 1,
                character: 4,
            };
            params
        };

        assert_eq!(handle(&mut state, reference_params()).unwrap().len(), 3);
        let (locations, trace) = capture(|| handle(&mut state, reference_params()));
        assert_eq!(locations.unwrap().len(), 3);

        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("project"));
        assert_eq!(request.field("target_kind"), Some("item"));
        assert_eq!(request.field("project_files"), Some("2"));
        assert_eq!(request.field("files_scanned"), Some("2"));
        assert_eq!(request.field("result_count"), Some("3"));
        assert_eq!(request.i64_field("project_files"), Some(2));
        assert_eq!(request.i64_field("files_scanned"), Some(2));
        assert_eq!(request.i64_field("result_count"), Some(3));
        let lookup = trace.only_span("semantic.project_lookup");
        assert_eq!(lookup.field("scope"), Some("full"));
        assert_eq!(lookup.field("cache_hit"), Some("true"));
        assert_eq!(lookup.field("requested_files"), Some("2"));
        assert_eq!(lookup.field("cached_files"), Some("2"));
        assert_eq!(lookup.i64_field("requested_files"), Some(2));
        assert_eq!(lookup.i64_field("cached_files"), Some(2));
        assert!(trace.spans_named("resolve_project").is_empty());
    }

    /// A type's check goes through each file's identifiers once, in order:
    /// the identifiers it visits for a file of 800 and of 1,600 declarations
    /// are pinned, and every declaration adds exactly one.
    #[test]
    fn a_types_check_visits_each_identifier_once() {
        let visited = |n: usize| {
            let declarations: String = (0..n).map(|i| format!("let v{i} = {i}\n")).collect();
            let text = format!(
                "module Q\ntype T(n: int) =\n    member _.N = n\nlet e : T = new T(0)\n{declarations}"
            );
            let (_tmp, mut state, uris) = project_state(&[("Lib.fs".to_string(), text)]);
            let mut params = params(uris[0].clone(), true);
            params.text_document_position.position = Position {
                line: 1,
                character: 5,
            };
            let (locations, trace) = capture(|| handle(&mut state, params));
            assert!(locations.is_ok_and(|l| l.len() == 3), "the list");
            trace
                .only_span("find_references")
                .i64_field("spelling_tokens_visited")
                .expect("a count")
        };
        let (small, large) = (visited(800), visited(1600));
        assert_eq!((small, large), (VISITED_800, VISITED_800 + 800));
    }

    /// The identifiers [`a_types_check_visits_each_identifier_once`] visits
    /// for 800 declarations.
    const VISITED_800: i64 = 810;

    /// [`written_elsewhere`] finds the same first place as trying every
    /// start. We check every text of up to seven characters from `a`, `B`, a
    /// space and a quote, for names that overlap themselves, with the
    /// declaration at each place where the name stands as a whole token.
    #[test]
    fn the_first_other_place_is_that_of_a_search_of_every_start() {
        let alphabet = ['a', 'B', ' ', '"'];
        let goes_on = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
        let mut texts = vec![String::new()];
        let mut checked = 0;
        for _ in 0..7 {
            texts = texts
                .iter()
                .flat_map(|t| alphabet.iter().map(move |c| format!("{t}{c}")))
                .collect();
            for text in &texts {
                for name in ["a", "BB", "aa", "aBa", "aaa"] {
                    let starts: Vec<usize> = (0..text.len())
                        .filter(|&i| text[i..].starts_with(name))
                        .collect();
                    let whole = |&i: &usize| {
                        !text[..i].chars().next_back().is_some_and(goes_on)
                            && !text[i + name.len()..].chars().next().is_some_and(goes_on)
                    };
                    for own in starts.iter().copied().filter(whole) {
                        let expected = starts.iter().copied().find(|&i| i != own);
                        assert_eq!(
                            written_elsewhere(text, name, own),
                            expected,
                            "{text:?} {name:?} {own:?}"
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 15_000, "{checked}");
    }
}
