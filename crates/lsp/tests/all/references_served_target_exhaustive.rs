//! Find-references held to the serving precedence at every cursor (#1474).
//!
//! Hover and go-to-definition serve, at a cursor, what
//! [`served_resolution_with_range`] answers there: the resolver's answer,
//! else inference's member resolution, else the resolver's deferral. This
//! group puts the references handler at **every byte** of a closed table of
//! fixture projects, against a real `System.Runtime.dll`, in both
//! declaration modes, and holds it to that answer:
//!
//! - **A decline is empty.** Where the served answer is a deferral or
//!   `Unresolved`, references answers `[]`.
//! - **The target is the served answer.** Where the served answer is a target
//!   (`(range, resolution)`, any other resolution), the locations include
//!   the cursor's own `range` — none of the fixtures holds a named-argument
//!   label, the one place the handler declines a target.
//! - **Every location is served as the target.** Each location `(file, R)`
//!   has a byte in `R` at which the served answer is `(R, res)` with `res`
//!   the cursor's target, compared by the project-wide identity a type takes
//!   across files.
//! - **The cursor does not matter.** Every cursor served one target gets
//!   one answer.
//! - **The declaration mode drops at most the declaration.** Without it the
//!   answer is the answer with it, less at most one location, and less none
//!   for a target with no source declaration (a referenced-assembly entity,
//!   member or union case).
//!
//! A byte the project serves nothing at is not graded: there every handler
//! falls back to the cursor's file resolved alone, which this claim does not
//! cover. Each fixture's own count of graded targets is asserted, so a
//! fixture that stops reaching what it was written for fails rather than
//! passing vacuously.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi::handlers::{references, served_resolution_with_range};
use borzoi::position::{offset_to_position, position_to_offset};
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_cst::syntax::TextRange;
use borzoi_sema::{InferredProject, Resolution, ResolvedProject};
use lsp_types::{
    Location, PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::common::runtime_project_state_files;

/// A fixture project: its Compile items in order, and how many distinct
/// targets (by project-wide identity) its cursors must reach, so a fixture
/// that stops reaching its subject fails.
struct Fixture {
    name: &'static str,
    files: &'static [(&'static str, &'static str)],
    /// Of the targets the cursors reach, how many are referenced-assembly
    /// members, whether the resolver or inference serves them.
    members: usize,
}

const FIXTURES: &[Fixture] = &[
    // The issue's reproduction: one member, written twice, which only
    // inference resolves.
    Fixture {
        name: "two literal receivers",
        files: &[(
            "Lib.fs",
            "module M\nlet a = \"hello\".Length\nlet b = \"h\".Length\n",
        )],
        members: 1,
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
        members: 3,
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
        members: 0,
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
        members: 1,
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
        members: 0,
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

/// Whether `res` has no source declaration in the project.
fn assembly_target(res: Resolution) -> bool {
    matches!(
        res,
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
    )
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
) -> Vec<Occurrence> {
    let text = fixture.files[file].1;
    let locations = references::handle(state, params(&uris[file], text, byte, include_declaration))
        .expect("the buffer is open, so the handler answers");
    let mut occurrences: Vec<Occurrence> = locations
        .iter()
        .map(|location| occurrence(fixture, uris, location))
        .collect();
    occurrences.sort_unstable();
    occurrences
}

/// A fold, resolved and inferred.
type Fold = (Arc<ResolvedProject>, Arc<InferredProject>);

/// The project's whole fold, resolved and inferred, which find-references
/// reads, and for each item the prefix fold up to it, which hover and
/// go-to-definition read, all against one env, so their handles compare.
fn folds(state: &mut State, project: &Path, files: usize) -> (Fold, Vec<Fold>) {
    let (resolved, env, inferred) = state
        .semantic
        .inferred_prefix_for(project, usize::MAX, &mut state.workspace, &state.docs)
        .expect("the fixture project resolves");
    assert_eq!(resolved.len(), files);
    let prefixes = (0..files)
        .map(|idx| {
            let (prefix, prefix_env, prefix_inferred) = state
                .semantic
                .inferred_prefix_for(project, idx, &mut state.workspace, &state.docs)
                .expect("the fixture project's prefix resolves");
            assert!(
                Arc::ptr_eq(&env, &prefix_env),
                "one env serves every fold, so the folds' handles compare"
            );
            assert!(prefix.len() > idx);
            (prefix, prefix_inferred)
        })
        .collect();
    ((resolved, inferred), prefixes)
}

#[test]
fn references_serve_the_served_target_at_every_cursor() {
    let mut failures = Vec::new();
    let mut declines = 0;
    for fixture in FIXTURES {
        let (mut state, uris) = runtime_project_state_files(fixture.files);
        let project: PathBuf = uris[0]
            .to_file_path()
            .expect("a file URI")
            .parent()
            .expect("in the project's directory")
            .join("P.fsproj");
        let ((resolved, inferred), prefixes) = folds(&mut state, &project, fixture.files.len());
        let served = |file: usize, byte: usize| {
            served_resolution_with_range(resolved.file(file), inferred.file(file), byte)
        };
        // What hover and go-to-definition serve: the same precedence over the
        // prefix fold up to the cursor's item.
        let served_by_prefix = |file: usize, byte: usize| {
            let (prefix, prefix_inferred) = &prefixes[file];
            served_resolution_with_range(prefix.file(file), prefix_inferred.file(file), byte)
        };
        // Each target's answer, from the first cursor served it.
        let mut answers: BTreeMap<Key, (String, Vec<Occurrence>)> = BTreeMap::new();
        let mut members = 0;
        for (file, (_, text)) in fixture.files.iter().enumerate() {
            for byte in 0..=text.len() {
                let at = format!(
                    "{}: {} byte {byte} ({:?})",
                    fixture.name,
                    fixture.files[file].0,
                    &text[byte.saturating_sub(4)..(byte + 4).min(text.len())]
                );
                if served(file, byte) != served_by_prefix(file, byte) {
                    failures.push(format!(
                        "{at}: the whole fold serves {:?}, the prefix fold {:?}",
                        served(file, byte),
                        served_by_prefix(file, byte)
                    ));
                }
                let Some((range, res)) = served(file, byte) else {
                    continue;
                };
                let with = references_at(&mut state, fixture, &uris, file, byte, true);
                if matches!(res, Resolution::Deferred(_) | Resolution::Unresolved) {
                    declines += 1;
                    if !with.is_empty() {
                        failures.push(format!("{at}: served {res:?}, yet referenced {with:?}"));
                    }
                    continue;
                }
                let own = (file, (usize::from(range.start()), usize::from(range.end())));
                if !with.contains(&own) {
                    failures.push(format!(
                        "{at}: served {res:?} at {own:?}, which the answer {with:?} lacks"
                    ));
                }
                let target = key(&resolved, file, res);
                for &(other, (start, end)) in &with {
                    let at_range = TextRange::new(
                        u32::try_from(start).unwrap().into(),
                        u32::try_from(end).unwrap().into(),
                    );
                    let witnessed = (start..=end).any(|b| {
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
                let dropped = with.iter().filter(|o| !without.contains(o)).count();
                let added = without.iter().filter(|o| !with.contains(o)).count();
                let allowed = usize::from(!assembly_target(res));
                if added != 0 || dropped > allowed {
                    failures.push(format!(
                        "{at}: without the declaration {without:?}, with it {with:?}"
                    ));
                }
                match answers.get(&target) {
                    Some((first, answer)) if *answer != with => failures.push(format!(
                        "{at}: answered {with:?} for {res:?}, but {first} answered {answer:?}"
                    )),
                    Some(_) => {}
                    None => {
                        members += usize::from(matches!(res, Resolution::Member { .. }));
                        answers.insert(target, (at, with));
                    }
                }
            }
        }
        if members != fixture.members {
            let reached: Vec<&str> = answers
                .iter()
                .filter(|(key, _)| matches!(key, Key::Project(KeyRes(Resolution::Member { .. }))))
                .map(|(_, (first, _))| first.as_str())
                .collect();
            failures.push(format!(
                "{}: the cursors reached {members} member targets, not {}: first at {reached:?}",
                fixture.name, fixture.members
            ));
        }
    }
    assert!(declines > 0, "no cursor was served a decline");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What a references request reads, from a cold session: every Compile item
/// resolved, and every one inferred only where the cursor's target may be one
/// inference names (a referenced-assembly member) or the resolver leaves the
/// cursor undecided. A target of any other kind reads no inference at all.
#[test]
fn references_infer_only_where_the_target_may_be_inferences() {
    let fixture = &FIXTURES[1];
    assert_eq!(fixture.name, "members across files");
    let (a, b) = (fixture.files[0].1, fixture.files[1].1);
    let needle = |text: &str, needle: &str| text.find(needle).expect("the needle occurs");
    // (what, file, byte, how many items the request infers)
    let cases = [
        ("a module value's binder", 0, needle(a, "n = s"), None),
        ("a module value's use", 0, needle(a, "s.Length"), None),
        ("a parameter", 0, a.rfind("p.Length").expect("occurs"), None),
        (
            "a member only inference resolves",
            0,
            needle(a, "Length") + 2,
            Some(2),
        ),
        (
            "a member the resolver resolves",
            0,
            needle(a, "Empty") + 2,
            Some(2),
        ),
        (
            "a qualifier the resolver defers",
            1,
            needle(b, "A.n"),
            Some(2),
        ),
    ];
    for (what, file, byte, inferred) in cases {
        let (mut state, uris) = runtime_project_state_files(fixture.files);
        let project = uris[0]
            .to_file_path()
            .expect("a file URI")
            .parent()
            .expect("in the project's directory")
            .join("P.fsproj");
        references_at(&mut state, fixture, &uris, file, byte, true);
        assert_eq!(
            state.semantic.cached_resolved_len(&project),
            Some(2),
            "{what}: every item resolved"
        );
        assert_eq!(
            state.semantic.cached_inferred_len(&project),
            inferred,
            "{what}: the items inferred"
        );
    }
}
