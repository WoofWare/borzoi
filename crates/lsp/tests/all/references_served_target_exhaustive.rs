//! Find-references held to the serving precedence at every cursor (#1474).
//!
//! Hover and go-to-definition serve, at a cursor, what
//! [`served_resolution_with_range`] answers there: the resolver's answer,
//! else inference's member resolution where it may stand in for the
//! resolver, else the resolver's deferral. This
//! group puts the references handler at **every byte** of a closed table of
//! fixture projects, against a real `System.Runtime.dll`, in both
//! declaration modes, and holds it to that answer:
//!
//! - **A decline says why.** Where the served answer is a deferral or
//!   `Unresolved`, or nothing, references answers no list in either
//!   declaration mode, and its reason is the one hover's classifier gives
//!   over the same fold ([`classify`], under the env's shortfall), or
//!   [`UsesUnknown::NoName`] where it gives none. Where the fold serves
//!   nothing, the cursor's file resolved alone may still give a list; those
//!   cursors are counted, not graded.
//! - **The target is the served answer.** Where the served answer is a target
//!   (`(range, resolution)`, any other resolution), a location holds the
//!   cursor's own `range`, with no exception.
//! - **An occurrence is listed once.** No two locations of an answer
//!   overlap.
//! - **Every location is served as the target.** Each location `(file, R)`
//!   has a byte in `R` at which the served answer is `(R, res)` with `res`
//!   the cursor's target, compared by the project-wide identity a type takes
//!   across files.
//! - **The cursor does not matter.** Every cursor served one target gets
//!   one answer, in each declaration mode.
//! - **The declaration mode drops exactly the declaration.** Without it the
//!   answer is the answer with it, less the target's binder (or, where that
//!   leaves nothing, a refusal: an empty list is given only where every name
//!   spelled like the target was answered), read off the
//!   fold: a local's definition in its file, an item's or a type's in the
//!   file declaring it. The answer with it holds the binder. A target with
//!   no source declaration (a referenced-assembly entity, member or union
//!   case) loses nothing.
//!
//! - **A cold session answers alike.** Each target's answer, in each
//!   declaration mode, is the same from a session that has folded nothing,
//!   which folds only what the request asks for, as from one that has the
//!   whole project folded.
//!
//! "Every byte" is every byte a request's cursor can be at
//! ([`is_cursor_offset`]), and a location's witness is such a byte too: a
//! byte inside a multi-byte character, which no `Position` names, serves no
//! request.
//!
//! A byte the project serves nothing at is graded only where the cursor's
//! file resolved alone finds nothing either: that fallback's list is not
//! this claim's. The served answer graded against is the precedence over the whole
//! fold find-references reads. Hover and go-to-definition read it over the
//! prefix fold up to the cursor's item, which serves the same there by the
//! fold's own independence of later items, which `borzoi-sema` holds itself
//! to (its `infer_suffix_irrelevance`, `resolve_incremental_diff` and
//! `infer_incremental_diff` groups) and this group does not re-grade. Each
//! fixture's own count of graded targets, by kind, is asserted, so a fixture
//! that stops reaching what it was written for fails rather than passing
//! vacuously.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi::handlers::definition_availability::{Analysis, classify};
use borzoi::handlers::references::UsesUnknown;
use borzoi::handlers::{references, served_records, served_resolution_with_range};
use borzoi::position::{is_cursor_offset, offset_to_position, position_to_offset};
use borzoi::semantic::{PrefixInference, ProjectParses, ReferenceShortfall};
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_cst::syntax::{AstNode as _, TextRange};
use borzoi_sema::{Resolution, ResolvedProject};
use lsp_types::{
    Location, PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::common::runtime_project_state_in;

/// A fixture project: its Compile items in order, and how many distinct
/// targets (by project-wide identity) of each kind its cursors must reach, so
/// a fixture that stops reaching its subject fails.
pub(crate) struct Fixture {
    pub(crate) name: &'static str,
    pub(crate) files: &'static [(&'static str, &'static str)],
    /// How many distinct targets of each [`kind`] the cursors reach, sorted
    /// by kind.
    /// A referenced-assembly member counts whether the resolver or inference
    /// serves it.
    targets: &'static [(&'static str, usize)],
}

pub(crate) const FIXTURES: &[Fixture] = &[
    // The issue's reproduction: one member, written twice, which only
    // inference resolves.
    Fixture {
        name: "two literal receivers",
        files: &[(
            "Lib.fs",
            "module M\nlet a = \"hello\".Length\nlet b = \"h\".Length\n",
        )],
        targets: &[("item", 2), ("member", 1)],
    },
    // A member used through a local, a parameter, a chain and a static
    // path, in two files; and module values used across them.
    Fixture {
        name: "members across files",
        files: &[
            (
                "A.fs",
                "module A\nlet s = \"hi\"\nlet n = s.Length\nlet e = System.String.Empty\nlet f (p: string) = p.ToUpper().Length\nlet g (p: string) = p.Length\n",
            ),
            (
                "B.fs",
                "module B\nlet m = A.s.Length\nlet x = \"x\".Length\nlet k = A.n + A.n\nlet t = System.String.Empty.Length\nlet u = A.e.Length\nlet c = A.s.Contains \"b\"\nlet l = System.String.IsNullOrEmpty A.s\n",
            ),
        ],
        targets: &[("entity", 1), ("item", 12), ("local", 2), ("member", 3)],
    },
    // A static member's path glued to an operator: the resolver serves the
    // whole path, and at its last byte, where the operator's deferral is the
    // smallest record, the deferral is served, not inference's record of the
    // member's own name, which ends there.
    Fixture {
        name: "a member path glued to an operator",
        files: &[(
            "Lib.fs",
            "module M\nlet a = System.GC.KeepAlive(*)\nlet b = System.GC.KeepAlive 1\n",
        )],
        targets: &[("entity", 1), ("item", 2), ("member", 1)],
    },
    // A name of a two-byte character between operators, whose use no cursor
    // is served (the operators claim both its ends, and its one inner byte
    // is inside the character), and an ASCII name likewise placed, whose use
    // is served only strictly inside it.
    Fixture {
        name: "names between operators",
        files: &[(
            "Lib.fs",
            "module M\nlet π = 10\nlet ab = 1\nlet c = 1+π+ab+1\nlet d = π\n",
        )],
        targets: &[("item", 4)],
    },
    // A union declared in one file and matched, constructed and annotated
    // in it and in the next, qualified and not.
    Fixture {
        name: "union cases across files",
        files: &[
            (
                "A.fs",
                "module A\n[<RequireQualifiedAccess>]\ntype Body =\n    | InternalCall\n    | Il of int\nlet size b =\n    match b with\n    | Body.InternalCall -> 0\n    | Body.Il n -> n\n",
            ),
            (
                "B.fs",
                "module B\nopen A\nlet describe (b: Body) =\n    match b with\n    | Body.InternalCall -> \"none\"\n    | Body.Il _ -> \"il\"\nlet x = Body.InternalCall\nlet y = A.size (Body.Il 3)\n",
            ),
        ],
        targets: &[("item", 6), ("local", 3), ("type", 1)],
    },
    // Unqualified union cases, a type used across files, and a member on
    // a value of an earlier file's type.
    Fixture {
        name: "types across files",
        files: &[
            (
                "A.fs",
                "module A\ntype Shape =\n    | Circle of float\n    | Square of float\nlet area s =\n    match s with\n    | Circle r -> r\n    | Square w -> w\nlet name = \"shape\"\n",
            ),
            (
                "B.fs",
                "module B\nopen A\nlet c = Circle 1.0\nlet d : Shape = Square 2.0\nlet f (x: Shape) = area x\nlet g = name.Length\nlet h = A.name.Length\n",
            ),
        ],
        targets: &[("item", 9), ("local", 4), ("member", 1), ("type", 1)],
    },
    // A generic union in a namespace beside a module of its name, matched
    // in the module and in two later files of the namespace.
    Fixture {
        name: "a union beside its module",
        files: &[
            (
                "A.fs",
                "namespace N\ntype Body<'a> =\n    | Il of 'a\n    | InternalCall\n[<RequireQualifiedAccess>]\nmodule Body =\n    let tryIl (b: Body<'a>) =\n        match b with\n        | Body.Il x -> Some x\n        | Body.InternalCall -> None\n",
            ),
            (
                "B.fs",
                "namespace N\nmodule Use =\n    let f (b: Body<int>) =\n        match b with\n        | Body.InternalCall -> 0\n        | Body.Il n -> n\n",
            ),
            (
                "C.fs",
                "namespace N\n[<RequireQualifiedAccess>]\nmodule Format =\n    let g (b: Body<int>) =\n        match b with\n        | Body.InternalCall -> \"none\"\n        | Body.Il _ -> \"il\"\n",
            ),
        ],
        targets: &[("item", 5), ("local", 6), ("type", 1)],
    },
];

/// A cursor's target under the project-wide identity find-references
/// compares: a type is [`Resolution::Local`] in the file declaring it and
/// [`Resolution::EarlierFileType`] in every later one, and a local is its
/// file's alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Project(KeyRes),
    InFile(usize, KeyRes),
}

/// [`Resolution`] is not `Ord`; its `Debug` text is a total, stable order
/// within one fold, which is all the grouping below needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct KeyRes(Resolution);

impl PartialOrd for KeyRes {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for KeyRes {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        format!("{:?}", self.0).cmp(&format!("{:?}", other.0))
    }
}

fn key(resolved: &ResolvedProject, file: usize, res: Resolution) -> Key {
    match res {
        Resolution::Local(def) => match resolved.file(file).placed_type_index(def) {
            Some(index) => Key::Project(KeyRes(Resolution::EarlierFileType {
                file: u32::try_from(file).unwrap(),
                index,
            })),
            None => Key::InFile(file, KeyRes(res)),
        },
        other => Key::Project(KeyRes(other)),
    }
}

/// A target's kind, as [`Fixture::targets`] counts them.
fn kind(key: Key) -> &'static str {
    match key {
        Key::InFile(..) => "local",
        Key::Project(KeyRes(res)) => match res {
            Resolution::Item(_) => "item",
            Resolution::EarlierFileType { .. } => "type",
            Resolution::Entity(_) => "entity",
            Resolution::Member { .. } => "member",
            Resolution::UnionCase { .. } => "assembly union case",
            Resolution::Local(_) | Resolution::Deferred(_) | Resolution::Unresolved => {
                unreachable!("not a target's project-wide identity: {res:?}")
            }
        },
    }
}

/// The binder of `res`, served at a cursor in file `file`, as a location: a
/// local's definition in that file, an item's or a type's in the file
/// declaring it; none for a referenced-assembly target.
fn declaration(resolved: &ResolvedProject, file: usize, res: Resolution) -> Option<Occurrence> {
    let (file, range) = match res {
        Resolution::Local(def) => (file, resolved.file(file).def(def).range),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (file, def) = resolved.item_def(res)?;
            (file, def.range)
        }
        _ => return None,
    };
    Some((file, (usize::from(range.start()), usize::from(range.end()))))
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

fn params(uri: &Uri, text: &str, byte: usize, include_declaration: bool) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(text, byte),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration,
        },
    }
}

/// A location as `(file index, byte range)` in the fixture's own texts.
type Occurrence = (usize, (usize, usize));

fn occurrence(fixture: &Fixture, uris: &[Uri], location: &Location) -> Occurrence {
    let file = uris
        .iter()
        .position(|uri| uri == &location.uri)
        .unwrap_or_else(|| {
            panic!(
                "{}: a location outside the project: {location:?}",
                fixture.name
            )
        });
    let text = fixture.files[file].1;
    (
        file,
        (
            position_to_offset(text, location.range.start),
            position_to_offset(text, location.range.end),
        ),
    )
}

/// What the references handler answers at `byte` of file `file`, as sorted
/// occurrences.
fn references_at(
    state: &mut State,
    fixture: &Fixture,
    uris: &[Uri],
    file: usize,
    byte: usize,
    include_declaration: bool,
) -> Result<Vec<Occurrence>, UsesUnknown> {
    let text = fixture.files[file].1;
    let locations =
        references::handle(state, params(&uris[file], text, byte, include_declaration))?;
    let mut occurrences: Vec<Occurrence> = locations
        .iter()
        .map(|location| occurrence(fixture, uris, location))
        .collect();
    occurrences.sort_unstable();
    Ok(occurrences)
}

/// The project's whole fold, resolved and inferred, which find-references
/// reads: with the parses it ran over and why its env is incomplete, where
/// it is.
fn whole_fold(
    state: &mut State,
    project: &Path,
    files: usize,
) -> (
    Arc<ResolvedProject>,
    PrefixInference,
    ProjectParses,
    Option<ReferenceShortfall>,
) {
    let inferred = state
        .semantic
        .inferred_prefix_for(project, usize::MAX, &mut state.workspace, &state.docs)
        .expect("the fixture project resolves");
    let resolved = Arc::clone(inferred.prefix().resolved());
    assert_eq!(resolved.len(), files);
    (
        resolved,
        inferred.inference().clone(),
        inferred.prefix().parses().clone(),
        inferred.prefix().reference_shortfall(),
    )
}

#[test]
fn references_serve_the_served_target_at_every_cursor() {
    let mut failures = Vec::new();
    let mut declines = 0;
    let mut symbol_reasons = 0;
    let mut single_file_lists = 0;
    let mut empty_given = 0;
    let mut empty_refused = 0;
    for fixture in FIXTURES {
        let root = tempfile::TempDir::new().expect("a temporary directory");
        let (mut state, uris) = runtime_project_state_in(root.path(), fixture.files);
        let project: PathBuf = uris[0]
            .to_file_path()
            .expect("a file URI")
            .parent()
            .expect("in the project's directory")
            .join("P.fsproj");
        let (resolved, inferred, parses, shortfall) =
            whole_fold(&mut state, &project, fixture.files.len());
        let served = |file: usize, byte: usize| {
            served_resolution_with_range(resolved.file(file), inferred.file(file), byte)
        };
        // Why there is no list at a cursor, as hover's classifier says over
        // the fold.
        let reason = |file: usize, byte: usize| {
            let root = parses.files()[file]
                .file
                .as_impl()
                .expect("the fixtures are implementation files")
                .syntax()
                .clone();
            classify(
                resolved.file(file),
                inferred.file(file),
                &root,
                byte,
                Analysis::Project,
            )
            .map_or(UsesUnknown::NoName, |unavailable| {
                UsesUnknown::Symbol(unavailable.in_env(shortfall))
            })
        };
        // Each target's answers in the two declaration modes, from the first
        // cursor served it, with that cursor's file and byte.
        type Answers = (Vec<Occurrence>, Result<Vec<Occurrence>, UsesUnknown>);
        let mut answers: BTreeMap<Key, (String, (usize, usize), Answers)> = BTreeMap::new();
        for (file, (_, text)) in fixture.files.iter().enumerate() {
            for byte in (0..=text.len()).filter(|&byte| is_cursor_offset(text, byte)) {
                let at = format!(
                    "{}: {} byte {byte} ({:?})",
                    fixture.name,
                    fixture.files[file].0,
                    context(text, byte)
                );
                let served_here = served(file, byte);
                if served_here.is_none_or(|(_, res)| {
                    matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
                }) {
                    let with = references_at(&mut state, fixture, &uris, file, byte, true);
                    let without = references_at(&mut state, fixture, &uris, file, byte, false);
                    let expected = reason(file, byte);
                    match (&with, &without) {
                        (Err(a), Err(b)) if *a == expected && *b == expected => {
                            declines += 1;
                            symbol_reasons += usize::from(matches!(a, UsesUnknown::Symbol(_)));
                        }
                        (Ok(_), Ok(_)) if served_here.is_none() => single_file_lists += 1,
                        _ => failures.push(format!(
                            "{at}: served {served_here:?}, yet answered {with:?} with the \
                             declaration and {without:?} without, not {expected:?}"
                        )),
                    }
                    continue;
                }
                let Some((range, res)) = served_here else {
                    unreachable!("a cursor served nothing is graded above");
                };
                let with = references_at(&mut state, fixture, &uris, file, byte, true)
                    .unwrap_or_else(|why| panic!("{at}: served {res:?}, yet no list: {why:?}"));
                let (start, end) = (usize::from(range.start()), usize::from(range.end()));
                if !with
                    .iter()
                    .any(|&(other, (s, e))| other == file && s <= start && end <= e)
                {
                    failures.push(format!(
                        "{at}: served {res:?} at {:?}, which no location of the answer {with:?} holds",
                        (file, (start, end))
                    ));
                }
                for pair in with.windows(2) {
                    let [(a_file, (_, a_end)), (b_file, (b_start, _))] = pair else {
                        unreachable!("windows of two");
                    };
                    if a_file == b_file && b_start < a_end {
                        failures.push(format!(
                            "{at}: the locations {:?} and {:?} overlap, one occurrence listed twice",
                            pair[0], pair[1]
                        ));
                    }
                }
                let target = key(&resolved, file, res);
                for &(other, (start, end)) in &with {
                    let at_range = TextRange::new(
                        u32::try_from(start).unwrap().into(),
                        u32::try_from(end).unwrap().into(),
                    );
                    let other_text = fixture.files[other].1;
                    let witnessed = (start..=end)
                        .filter(|&b| is_cursor_offset(other_text, b))
                        .any(|b| {
                            matches!(served(other, b), Some((r, found)) if r == at_range
                                && key(&resolved, other, found) == target)
                        });
                    if !witnessed {
                        failures.push(format!(
                            "{at}: the location {:?} is served as no use of {res:?}",
                            (other, (start, end))
                        ));
                    }
                }
                let without = references_at(&mut state, fixture, &uris, file, byte, false);
                let declared = declaration(&resolved, file, res);
                if let Some(declared) = declared
                    && !with.contains(&declared)
                {
                    failures.push(format!(
                        "{at}: the answer {with:?} lacks {res:?}'s declaration {declared:?}"
                    ));
                }
                let expected: Vec<Occurrence> = with
                    .iter()
                    .filter(|o| Some(**o) != declared)
                    .copied()
                    .collect();
                match &without {
                    // Without the declaration an empty list may be refused,
                    // where not every name spelled like the target was
                    // answered; a list that holds anything never is.
                    Err(_) if expected.is_empty() => empty_refused += 1,
                    Ok(list) if *list == expected => {
                        empty_given += usize::from(list.is_empty());
                    }
                    _ => failures.push(format!(
                        "{at}: without the declaration {declared:?}, {without:?}, not {expected:?}"
                    )),
                }
                let answer = (with, without);
                match answers.get(&target) {
                    Some((first, _, first_answer)) if *first_answer != answer => {
                        failures.push(format!(
                            "{at}: answered {answer:?} for {res:?}, but {first} answered {first_answer:?}"
                        ));
                    }
                    Some(_) => {}
                    None => {
                        answers.insert(target, (at, (file, byte), answer));
                    }
                }
            }
        }
        let mut reached: BTreeMap<&str, usize> = BTreeMap::new();
        for &target in answers.keys() {
            *reached.entry(kind(target)).or_default() += 1;
        }
        let reached: Vec<(&str, usize)> = reached.into_iter().collect();
        if reached != fixture.targets {
            failures.push(format!(
                "{}: the cursors reached the targets {reached:?}, not {:?}: first at {:?}",
                fixture.name,
                fixture.targets,
                answers
                    .values()
                    .map(|(first, _, _)| first)
                    .collect::<Vec<_>>()
            ));
        }
        // The answers above are read with the whole project folded, so a
        // request that folds less reads it from the cache. Each target's
        // answer, in each declaration mode, is asked again of a session that
        // has folded nothing, so it reads only the folds it asks for.
        for (first, (file, byte), (with, without)) in answers.values() {
            for (include_declaration, warm) in [(true, Ok(with.clone())), (false, without.clone())]
            {
                let cold_root = tempfile::TempDir::new().expect("a temporary directory");
                let (mut cold, cold_uris) =
                    runtime_project_state_in(cold_root.path(), fixture.files);
                let answer = references_at(
                    &mut cold,
                    fixture,
                    &cold_uris,
                    *file,
                    *byte,
                    include_declaration,
                );
                // The two sessions' projects are in different directories.
                let by_name = |answer: Result<Vec<Occurrence>, UsesUnknown>| match answer {
                    Err(UsesUnknown::UndecidedUse { file, line }) => {
                        Err(UsesUnknown::UndecidedUse {
                            file: PathBuf::from(file.file_name().expect("a file")),
                            line,
                        })
                    }
                    answer => answer,
                };
                let (answer, warm) = (by_name(answer), by_name(warm));
                if answer != warm {
                    failures.push(format!(
                        "{first}: a cold session answered {answer:?} with include_declaration \
                         {include_declaration}, not {warm:?}"
                    ));
                }
            }
        }
    }
    assert!(declines > 0, "no cursor was served a decline");
    assert!(symbol_reasons > 0, "no decline had hover's reason");
    // The table reaches both an empty list given and one refused.
    assert!(
        empty_given > 0 && empty_refused > 0,
        "empty lists given {empty_given}, refused {empty_refused}"
    );
    // The single-file fallback lists at no cursor of the fixtures the fold
    // serves nothing at; a change that makes it list at one moves this count.
    assert_eq!(
        single_file_lists, 0,
        "cursors the fold serves nothing at that the file alone lists"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Over every file of every fixture's whole fold: no range is served as two
/// answers, and the ranges served as one answer never nest, so the ranges
/// served as a target, which find-references lists, are its occurrences once
/// each.
#[test]
fn served_answers_are_one_per_range_and_never_nest_within_a_resolution() {
    for fixture in FIXTURES {
        let root = tempfile::TempDir::new().expect("a temporary directory");
        let (mut state, uris) = runtime_project_state_in(root.path(), fixture.files);
        let project: PathBuf = uris[0]
            .to_file_path()
            .expect("a file URI")
            .parent()
            .expect("in the project's directory")
            .join("P.fsproj");
        let (resolved, inferred, _, _) = whole_fold(&mut state, &project, fixture.files.len());
        for (file, (name, text)) in fixture.files.iter().enumerate() {
            let served = served_records(resolved.file(file), inferred.file(file), text);
            let clashes = crate::served_precedence_table::clashing_answers(&served);
            assert!(clashes.is_empty(), "{}: {name}: {clashes:?}", fixture.name);
        }
    }
}

/// What a references request reads, from a cold session, in a project of
/// three items. Where the answer reads the cursor's item alone (a parameter,
/// a deferral), only the Compile prefix up to that item is resolved, and
/// inferred where the resolver leaves the cursor undecided; every other
/// target folds every item, and is inferred only where it may be one
/// inference names (a referenced-assembly member). A target of any other kind
/// reads no inference at all. A target the resolver serves is known before
/// any inference, so a member it serves is inferred once, over every item;
/// one only inference serves is found in the prefix's inference, which the
/// whole project's then extends, reusing the cursor's item.
#[test]
fn references_infer_only_where_the_target_may_be_inferences() {
    const MEMBERS: &Fixture = &FIXTURES[1];
    const FILES: &[(&str, &str)] = &[
        MEMBERS.files[0],
        MEMBERS.files[1],
        ("C.fs", "module C\nlet z = B.k\n"),
    ];
    assert_eq!(MEMBERS.name, "members across files");
    let fixture = &Fixture {
        name: "members across three files",
        files: FILES,
        targets: &[],
    };
    let (a, b) = (fixture.files[0].1, fixture.files[1].1);
    let needle = |text: &str, needle: &str| text.find(needle).expect("the needle occurs");
    // (what, file, byte, how many items the request resolves, how many it
    // infers, and how many items its last inference reused)
    let cases = [
        ("a module value's binder", 0, needle(a, "n = s"), 3, None, 0),
        ("a module value's use", 0, needle(a, "s.Length"), 3, None, 0),
        (
            "a parameter",
            0,
            a.rfind("p.Length").expect("occurs"),
            1,
            None,
            0,
        ),
        (
            "a member only inference resolves",
            0,
            needle(a, "Length") + 2,
            3,
            Some(3),
            1,
        ),
        (
            "a member the resolver resolves",
            0,
            needle(a, "Empty") + 2,
            3,
            Some(3),
            0,
        ),
        (
            "a qualifier the resolver defers",
            1,
            needle(b, "A.n"),
            2,
            Some(2),
            0,
        ),
    ];
    for (what, file, byte, resolved, inferred, reused) in cases {
        let root = tempfile::TempDir::new().expect("a temporary directory");
        let (mut state, uris) = runtime_project_state_in(root.path(), fixture.files);
        let project = uris[0]
            .to_file_path()
            .expect("a file URI")
            .parent()
            .expect("in the project's directory")
            .join("P.fsproj");
        let _ = references_at(&mut state, fixture, &uris, file, byte, true);
        assert_eq!(
            state.semantic.cached_resolved_len(&project),
            Some(resolved),
            "{what}: the items resolved"
        );
        assert_eq!(
            state.semantic.cached_inferred_len(&project),
            inferred,
            "{what}: the items inferred"
        );
        assert_eq!(
            state.semantic.last_inference_reused_files(),
            reused,
            "{what}: the items the last inference reused"
        );
    }
}
