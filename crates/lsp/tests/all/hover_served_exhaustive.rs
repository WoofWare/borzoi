//! Hover held to the serving precedence at every cursor (#1541).
//!
//! Hover, go-to-definition and find-references serve, at a cursor, what
//! [`served_resolution_with_range`] answers there: the resolver's answer,
//! else inference's member resolution where it may stand in for the
//! resolver, else the resolver's deferral. This group puts the hover handler
//! at **every byte** of the closed fixture table find-references is graded
//! over ([`FIXTURES`]), against a real `System.Runtime.dll`, and holds it to
//! that answer, read over the fold hover reads (the Compile prefix up to the
//! cursor's item):
//!
//! - **A served name hover can describe is the one it describes.** Where the
//!   served answer is a local, a module value or type of the project whose
//!   declaration the fold finds, or a referenced-assembly entity, member or
//!   union case, the hover's range is the served range, and its head names
//!   that resolution: a referenced-assembly symbol's label, or a project
//!   binder's first line exactly: its spelling, the type the fold published
//!   for it as [`Ty::render_fsharp`](borzoi_sema::Ty::render_fsharp) renders
//!   it (none where the fold published none), and its kind.
//! - **Anywhere else, hover names nothing the precedence did not serve.**
//!   Where the served answer is a deferral, `Unresolved`, a project value
//!   whose declaration the fold does not find, or nothing, hover answers as
//!   where no name is under the cursor: the innermost inferred expression's
//!   type, where inference typed one
//!   ([`innermost_inferred_type_with_range`]), its range and its text. Where
//!   it typed none, hover describes nothing: it is silent, or says why
//!   go-to-definition finds nothing ([`EXPLANATION`]).
//!
//! [`judge`] is that claim at one cursor, for any implementation file a
//! project's folds serve; `project_file_answers` puts it to projects whose
//! env is incomplete.
//!
//! "Every byte" is every byte a request's cursor can be at
//! ([`is_cursor_offset`]). Which of those cases each byte is in, and for a
//! described name its kind and which fold recorded it, is counted, and the
//! set of cases the table reaches is pinned, so a fixture that stops
//! reaching a case fails rather than passing vacuously.

use std::collections::BTreeMap;
use std::path::PathBuf;

use borzoi::handlers::hover::{
    assembly_union_case_hover_label, entity_hover_label, member_hover_label,
};
use borzoi::handlers::{
    ResolverVerdict, ServedBy, hover, innermost_inferred_type_with_range, resolver_verdict,
    served_resolution_with_range,
};
use borzoi::position::{is_cursor_offset, offset_to_position, position_to_offset};
use borzoi::semantic::PrefixInference;
use borzoi::uri::UriExt as _;
use borzoi_cst::syntax::{SyntaxNode, TextRange};
use borzoi_sema::{AssemblyEnv, DefKind, InferredFile, Resolution, ResolvedProject, Ty};
use lsp_types::{
    Hover, HoverContents, HoverParams, MarkupKind, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::common::runtime_project_state_in;
use crate::references_served_target_exhaustive::FIXTURES;

/// How every hover that says why go-to-definition finds nothing starts.
pub(crate) const EXPLANATION: &str = "**No definition available**";

/// Which case of the claim a cursor byte is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Case {
    /// The served answer is one hover describes: its kind, whether
    /// inference's member record is the one served, and, for a project
    /// binder, where the type the fold published for it came from
    /// ([`TypeFrom::Nowhere`] for a referenced-assembly symbol, whose label
    /// carries its own signature).
    Described {
        kind: &'static str,
        by_inference: bool,
        typed: TypeFrom,
    },
    /// The served answer is one hover does not describe (what it is), and
    /// whether inference typed an expression at the cursor.
    Undescribed { served: &'static str, typed: bool },
}

/// Where the type a project binder's hover shows comes from
/// ([`binder_type`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TypeFrom {
    /// The fold published none.
    Nowhere,
    /// The cursor's file's own inference of the binder.
    OwnFile,
    /// What an earlier file published for its top-level value.
    EarlierFile,
}

/// The cases the fixture table reaches. A project binder's type source is
/// pinned every way the table reaches it: for an item, none, its own file's
/// and an earlier file's; it reaches no local the fold types, so only the
/// untyped one is pinned for a local.
const REACHED: &[Case] = &[
    Case::Described {
        kind: "entity",
        by_inference: false,
        typed: TypeFrom::Nowhere,
    },
    Case::Described {
        kind: "item",
        by_inference: false,
        typed: TypeFrom::Nowhere,
    },
    Case::Described {
        kind: "item",
        by_inference: false,
        typed: TypeFrom::OwnFile,
    },
    Case::Described {
        kind: "item",
        by_inference: false,
        typed: TypeFrom::EarlierFile,
    },
    Case::Described {
        kind: "local",
        by_inference: false,
        typed: TypeFrom::Nowhere,
    },
    Case::Described {
        kind: "local",
        by_inference: false,
        typed: TypeFrom::OwnFile,
    },
    Case::Described {
        kind: "member",
        by_inference: false,
        typed: TypeFrom::Nowhere,
    },
    Case::Described {
        kind: "member",
        by_inference: true,
        typed: TypeFrom::Nowhere,
    },
    Case::Described {
        kind: "type",
        by_inference: false,
        typed: TypeFrom::Nowhere,
    },
    Case::Undescribed {
        served: "deferral",
        typed: false,
    },
    Case::Undescribed {
        served: "deferral",
        typed: true,
    },
    Case::Undescribed {
        served: "nothing",
        typed: false,
    },
    Case::Undescribed {
        served: "nothing",
        typed: true,
    },
];

/// The kind of a served answer hover describes, or `None` where it
/// describes none: a deferral, `Unresolved`, or a project value or type
/// whose declaration `resolved` does not find.
fn described_kind(resolved: &ResolvedProject, res: Resolution) -> Option<&'static str> {
    match res {
        Resolution::Local(_) => Some("local"),
        Resolution::Item(_) => resolved.item_def(res).map(|_| "item"),
        Resolution::EarlierFileType { .. } => resolved.item_def(res).map(|_| "type"),
        Resolution::Entity(_) => Some("entity"),
        Resolution::Member { .. } => Some("member"),
        Resolution::UnionCase { .. } => Some("assembly union case"),
        Resolution::Deferred(_) | Resolution::Unresolved => None,
    }
}

/// What a served answer hover does not describe is.
fn undescribed_kind(served: Option<Resolution>) -> &'static str {
    match served {
        None => "nothing",
        Some(Resolution::Deferred(_)) => "deferral",
        Some(Resolution::Unresolved) => "unresolved",
        Some(_) => "a declaration the fold does not find",
    }
}

/// The word a project binder's hover names its kind by.
fn kind_label(kind: DefKind) -> &'static str {
    match kind {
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
    }
}

/// The type the folds published for the project binder `res`, served in the
/// file of `folds`, as hover reads it: the file's own binder's inferred
/// type, else, for an earlier file's top-level value, the type that file
/// published for it. An earlier file's type has none. Also where it came
/// from.
fn binder_type<'a>(folds: &FileFolds<'a>, res: Resolution) -> Option<(&'a Ty, TypeFrom)> {
    let file = folds.resolved.file(folds.file);
    file.resolved_def_id(res)
        .and_then(|def| folds.inferred.def_type(def))
        .map(|ty| (ty, TypeFrom::OwnFile))
        .or_else(|| match res {
            Resolution::Item(id) if !file.owns_item(id) => folds
                .inference
                .item_type(id)
                .ok()
                .map(|ty| (ty, TypeFrom::EarlierFile)),
            _ => None,
        })
}

/// Whether `head` names `res`, served in the file of `folds`: a
/// referenced-assembly symbol by its label, a project binder by its first
/// line exactly: its spelling, then the type the folds published for it
/// ([`binder_type`]) where they published one, then its kind
/// (`` `x` — value ``, `` `x : int` — value ``). An inferred expression's
/// line (`` `x` — `int` ``) names no binder.
fn names(folds: &FileFolds<'_>, res: Resolution, head: &str) -> bool {
    let (resolved, env) = (folds.resolved, folds.env);
    let def = match res {
        Resolution::Entity(handle) => return head.starts_with(&entity_hover_label(env, handle)),
        Resolution::Member { parent, idx } => {
            return head.starts_with(&member_hover_label(env, parent, idx));
        }
        Resolution::UnionCase { union, case } => {
            return head.starts_with(&assembly_union_case_hover_label(env, union, case));
        }
        Resolution::Local(def) => resolved.file(folds.file).def(def),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let Some((_, def)) = resolved.item_def(res) else {
                return false;
            };
            def
        }
        Resolution::Deferred(_) | Resolution::Unresolved => return false,
    };
    let spelling = def.spelling(env);
    // F# shows a type parameter with a tick however the source spelt it:
    // FCS's tooltip on `^Z` reads `'Z`. Every other binder shows its spelling.
    let spelling = match (def.kind, spelling.strip_prefix('^')) {
        (DefKind::TypeParam, Some(name)) => format!("'{name}"),
        _ => spelling.into_owned(),
    };
    let kind = kind_label(def.kind);
    let line = head.lines().next().unwrap_or_default();
    // Fixtures hold no backticks, so a single-backtick code span is exact.
    let want = match binder_type(folds, res) {
        Some((ty, _)) => format!("`{spelling} : {}` — {kind}", ty.render_fsharp(env)),
        None => format!("`{spelling}` — {kind}"),
    };
    line == want
}

fn params(uri: &Uri, text: &str, byte: usize) -> HoverParams {
    HoverParams {
        text_document_position_params: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(text, byte),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
    }
}

/// A hover's Markdown and its range as bytes of `text`.
pub(crate) fn read(hover: &Hover, text: &str) -> (String, (usize, usize)) {
    let HoverContents::Markup(markup) = &hover.contents else {
        panic!("hover answers Markdown: {hover:?}");
    };
    assert_eq!(markup.kind, MarkupKind::Markdown);
    let range = hover.range.expect("a hover carries its range");
    (
        markup.value.clone(),
        (
            position_to_offset(text, range.start),
            position_to_offset(text, range.end),
        ),
    )
}

fn span(range: TextRange) -> (usize, usize) {
    (usize::from(range.start()), usize::from(range.end()))
}

/// The text around `byte`, for a failure's message.
fn context(text: &str, byte: usize) -> &str {
    let mut start = byte.saturating_sub(4);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (byte + 4).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    &text[start..end]
}

/// The folds over one implementation file of a project, as hover reads them
/// for a cursor in it: the resolution and inference of the Compile prefix up
/// to the file, and the tree of its text.
pub(crate) struct FileFolds<'a> {
    pub(crate) resolved: &'a ResolvedProject,
    pub(crate) env: &'a AssemblyEnv,
    /// The inference of the prefix, for what an earlier file published.
    pub(crate) inference: &'a PrefixInference,
    pub(crate) inferred: &'a InferredFile,
    pub(crate) tree: &'a SyntaxNode,
    /// The file's place in the Compile order.
    pub(crate) file: usize,
    pub(crate) text: &'a str,
}

/// The claim at one cursor: which case `byte` is in, and how `hover` (a
/// hover's Markdown and its range as bytes, as [`read`] gives them) falls
/// short of what that case says, if it does.
pub(crate) fn judge(
    folds: &FileFolds<'_>,
    byte: usize,
    hover: Option<&(String, (usize, usize))>,
) -> (Case, Option<String>) {
    let resolved_file = folds.resolved.file(folds.file);
    let served = match resolver_verdict(resolved_file, byte) {
        ResolverVerdict::Served(range, res) => Some((range, res, false)),
        ResolverVerdict::Undecided(undecided) => undecided
            .with_inference(Some((folds.inferred, ())))
            .map(|(range, res, by)| (range, res, by == ServedBy::Inference(()))),
    };
    assert_eq!(
        served.map(|(range, res, _)| (range, res)),
        served_resolution_with_range(resolved_file, Some(folds.inferred), byte),
        "byte {byte}: the two steps are their composition"
    );
    let described = served
        .and_then(|(range, res, by)| Some((range, res, by, described_kind(folds.resolved, res)?)));
    if let Some((range, res, by_inference, kind)) = described {
        let failure = match hover {
            Some((head, hovered)) if *hovered == span(range) && names(folds, res, head) => None,
            _ => Some(format!(
                "served {res:?} at {range:?}, but hover answered {hover:?}"
            )),
        };
        let typed = binder_type(folds, res).map_or(TypeFrom::Nowhere, |(_, from)| from);
        return (
            Case::Described {
                kind,
                by_inference,
                typed,
            },
            failure,
        );
    }
    let typed = innermost_inferred_type_with_range(folds.inferred, folds.tree, byte);
    let case = Case::Undescribed {
        served: undescribed_kind(served.map(|(_, res, _)| res)),
        typed: typed.is_some(),
    };
    let failure = match typed {
        Some((range, ty)) => {
            let (start, end) = span(range);
            let value = &folds.text[start..end];
            let ty = ty.render_fsharp(folds.env);
            let shown = [
                format!("`{value}` — `{ty}`"),
                format!("`{value}` — `{ty}` literal"),
            ];
            match hover {
                Some((head, hovered)) if *hovered == (start, end) && shown.contains(head) => None,
                _ => Some(format!(
                    "served {served:?}, so the expression typed at {range:?} is shown, but \
                     hover answered {hover:?}"
                )),
            }
        }
        None => match hover {
            Some((head, _)) if !head.starts_with(EXPLANATION) => Some(format!(
                "served {served:?} and no expression is typed here, but hover answered {hover:?}"
            )),
            _ => None,
        },
    };
    (case, failure)
}

#[test]
fn hover_names_the_served_resolution_at_every_cursor() {
    let mut failures = Vec::new();
    let mut reached: BTreeMap<Case, usize> = BTreeMap::new();
    for fixture in FIXTURES {
        // Every code span below is a single-backtick one.
        assert!(
            fixture.files.iter().all(|(_, text)| !text.contains('`')),
            "{}: a fixture holds a backtick",
            fixture.name
        );
        let root = tempfile::TempDir::new().expect("a temporary directory");
        let (mut state, uris) = runtime_project_state_in(root.path(), fixture.files);
        let project: PathBuf = uris[0]
            .to_file_path()
            .expect("a file URI")
            .parent()
            .expect("in the project's directory")
            .join("P.fsproj");
        for (file, (name, text)) in fixture.files.iter().enumerate() {
            // The fold hover reads: the Compile prefix up to this item.
            let fold = state
                .semantic
                .inferred_prefix_for(&project, file, &mut state.workspace, &state.docs)
                .expect("the fixture project resolves");
            #[expect(
                clippy::disallowed_methods,
                reason = "a test's parse of its own fixture"
            )]
            let tree = borzoi_cst::parser::parse(text).root;
            let folds = FileFolds {
                resolved: fold.prefix().resolved(),
                env: fold.prefix().env(),
                inference: fold.inference(),
                inferred: fold
                    .inference()
                    .file(file)
                    .expect("every fixture item is inferred"),
                tree: &tree,
                file,
                text,
            };
            for byte in (0..=text.len()).filter(|&byte| is_cursor_offset(text, byte)) {
                let hover = hover::handle(&mut state, params(&uris[file], text, byte))
                    .map(|hover| read(&hover, text));
                let (case, failure) = judge(&folds, byte, hover.as_ref());
                *reached.entry(case).or_default() += 1;
                if let Some(failure) = failure {
                    failures.push(format!(
                        "{}: {name} byte {byte} ({:?}): {failure}",
                        fixture.name,
                        context(text, byte)
                    ));
                }
            }
        }
    }
    let cases: Vec<Case> = reached.keys().copied().collect();
    if cases != REACHED {
        failures.push(format!(
            "the cursors reached the cases {reached:?}, not {REACHED:?}"
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
