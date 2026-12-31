//! The **signature-only type grid**: a type that a referenced library defines
//! by inline IL (`type voidptr = (# "void*" #)`, which only FSharp.Core may do)
//! or as a type with a unit of measure
//! (`[<MeasureAnnotatedAbbreviation>] type T<[<Measure>] 'm> = string`, as
//! FSharp.Core defines `float<'m>` and FSharp.UMX defines `string<'m>`), graded
//! against FCS.
//!
//! Such a type is only in the library's F# signature: the metadata has nothing
//! for it. F# still puts its name in scope, so it takes the name from a type
//! that an earlier `open` brought.
//!
//! The grid crosses:
//!
//! - how the type is defined ([`Shape`]), with a class as the control;
//! - where it's declared ([`Place`]): a namespace, a module, or an
//!   `[<AutoOpen>]` module of the namespace;
//! - what else has the name ([`Rival`]), in a namespace opened before or after
//!   (for FSharp.Core's types, before or after an `open` of its namespace);
//! - the use ([`USES`]).
//!
//! F# finds such a type only when it looks for a type. So in an expression, a
//! pattern or for any other name in the file, what we say has to be what we say
//! with a type that isn't public in its place, whether we answer or not.
//!
//! Each answer of ours has to be FCS's. Where a namespace declares the type and
//! nothing else has the name, we have to answer a use with the right number of
//! arguments, so the grid can't pass by declining. (We answer for no type that
//! an opened module brings.)

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::common::{
    NormalisedProjectUse, ensure_fsharp_core_dll, ensure_signature_only_fixture_built,
    ensure_system_runtime_dll, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_assembly::{EntityKind, FSharpConstraints};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{Resolution, resolve_project_files};

/// The fixture assembly's simple name.
pub(crate) const FIXTURE_ASM: &str = "SemaSignatureOnlyFixture";

/// The type that is graded, and how it's defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// The control for type lookups. It isn't graded in expressions and
    /// patterns, where F# finds a class.
    Class,
    Measured,
    /// With a parameter that isn't a unit too.
    MeasuredGeneric,
    /// Not visible from another assembly, so F# passes over it.
    InternalMeasured,
    /// FSharp.Core's type of this name, with the use that has to be answered
    /// when nothing else has the name.
    Core(&'static str, &'static str),
}

impl Shape {
    const ALL: [Shape; 9] = [
        Shape::Class,
        Shape::Measured,
        Shape::MeasuredGeneric,
        Shape::InternalMeasured,
        Shape::Core("voidptr", "type"),
        Shape::Core("nativeptr", "applied"),
        Shape::Core("ilsigptr", "applied"),
        Shape::Core("byref", "applied"),
        Shape::Core("float", "measured"),
    ];

    fn name(self) -> &'static str {
        match self {
            Shape::Core(name, _) => name,
            _ => "T",
        }
    }

    /// The declaration in the fixture, unless FSharp.Core has the type.
    fn declaration(self) -> Option<&'static str> {
        match self {
            Shape::Class => Some("type T () = class end"),
            Shape::Measured => {
                Some("[<MeasureAnnotatedAbbreviation>] type T<[<Measure>] 'm> = System.String")
            }
            Shape::MeasuredGeneric => {
                Some("[<MeasureAnnotatedAbbreviation>] type T<'a, [<Measure>] 'm> = 'a list")
            }
            Shape::InternalMeasured => Some(
                "[<MeasureAnnotatedAbbreviation>] type internal T<[<Measure>] 'm> = System.String",
            ),
            Shape::Core(..) => None,
        }
    }

    /// The use that has to be answered when nothing else has the name.
    fn owed(self) -> Option<&'static str> {
        match self {
            Shape::Class => Some("type"),
            Shape::Measured => Some("measured"),
            Shape::MeasuredGeneric => Some("applied-to-two"),
            Shape::InternalMeasured => None,
            Shape::Core(_, owed) => Some(owed),
        }
    }
}

/// Where the type is declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    Namespace,
    Module,
    AutoOpenModule,
}

impl Place {
    const ALL: [Place; 3] = [Place::Namespace, Place::Module, Place::AutoOpenModule];
}

/// What else has the name, written `T` here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Rival {
    Nothing,
    Class,
    GenericClass,
    Record,
    UnionCase,
    Module,
    Abbreviation,
    Value,
}

impl Rival {
    const ALL: [Rival; 8] = [
        Rival::Nothing,
        Rival::Class,
        Rival::GenericClass,
        Rival::Record,
        Rival::UnionCase,
        Rival::Module,
        Rival::Abbreviation,
        Rival::Value,
    ];

    /// Whether it can have `name`: a union's case can't be in lower case.
    fn can_have(self, name: &str) -> bool {
        self != Rival::UnionCase || name.starts_with(char::is_uppercase)
    }

    fn declaration(self) -> &'static str {
        match self {
            Rival::Nothing => "type Other = class end",
            Rival::Class => concat!(
                "type T () =\n    static member Lf = 1\n\n",
                "[<AutoOpen>]\nmodule Extensions =\n    type T with\n        static member StExt = 1",
            ),
            Rival::GenericClass => "type T<'a> () =\n    static member Lf = 1",
            Rival::Record => "type T = { Lf : int }",
            Rival::UnionCase => "type Cases =\n    | T\n    | Spare\n    member _.Lf = 1",
            Rival::Module => "module T =\n    let Lf = 1",
            Rival::Abbreviation => "type T = System.String",
            Rival::Value => "[<AutoOpen>]\nmodule Values =\n    let T = 1",
        }
    }
}

/// The uses, with the name written `@T`. Each is a declaration of
/// its own, so that an error in one leaves the others alone.
const USES: [(&str, &str); 17] = [
    ("type", "let u0 (x : @T) = x"),
    ("applied", "let u1 (x : @T<int>) = x"),
    ("measured", "let u2 (x : @T<SignatureOnlyFix.Base.b>) = x"),
    (
        "applied-to-two",
        "let u3 (x : @T<int, SignatureOnlyFix.Base.b>) = x",
    ),
    ("wildcard", "let u4 (x : @T<_>) = x"),
    ("argument", "let u5 (x : List<@T>) = x"),
    ("measure", "let u6 (x : float<@T>) = x"),
    ("value", "let u7 () = @T"),
    ("call", "let u8 () = @T ()"),
    ("member", "let u9 () = @T.Lf"),
    ("pattern", "let u10 x = match x with @T -> 1 | _ -> 0"),
    ("extension", "let u12 () = @T.StExt"),
    ("call-of-an-int", "let u13 () = @T 1"),
    (
        "case-pattern",
        "let u14 x = match x with @T.T _ -> 1 | _ -> 0",
    ),
    ("another-name", "let u15 (x : @List<int>) = x"),
    ("constructed", "let u11 () = new @T ()"),
    // Last, as what it opens is in scope from there on.
    ("open-type", "open type @T"),
];

/// The uses that never find a type that only the signature has.
const NEVER_THE_TYPE: [&str; 8] = [
    "value",
    "call",
    "member",
    "pattern",
    "extension",
    "call-of-an-int",
    "case-pattern",
    "another-name",
];

/// The uses that look for a type. Where we don't answer one that F# does, we
/// have to say why, as saying nothing means that nothing has the name.
const TYPE_POSITIONS: [&str; 6] = [
    "type",
    "applied",
    "measured",
    "applied-to-two",
    "wildcard",
    "argument",
];

/// The patterns. Each probe has them in a file of their own: `T` in a pattern
/// may be a new variable, and that keeps us from reading any `T` in the file as
/// a constructor.
const PATTERNS: [&str; 2] = ["pattern", "case-pattern"];

fn type_namespace(shape: Shape, place: Place) -> String {
    format!("SignatureOnlyFix.{shape:?}In{place:?}")
}

fn rival_namespace(rival: Rival, name: &str) -> String {
    format!("SignatureOnlyFix.Rival{rival:?}.Of_{name}")
}

/// The library's source.
pub(crate) fn fixture_source() -> String {
    let mut src = String::from("namespace SignatureOnlyFix.Base\n\n[<Measure>] type b\n");
    for shape in Shape::ALL {
        let Some(declaration) = shape.declaration() else {
            continue;
        };
        for place in Place::ALL {
            src.push_str(&format!("\nnamespace {}\n\n", type_namespace(shape, place)));
            match place {
                Place::Namespace => src.push_str(&format!("{declaration}\n")),
                Place::Module => src.push_str(&format!("module M =\n    {declaration}\n")),
                Place::AutoOpenModule => {
                    src.push_str(&format!("[<AutoOpen>]\nmodule M =\n    {declaration}\n"));
                }
            }
        }
    }
    let names: BTreeSet<&str> = Shape::ALL.iter().map(|s| s.name()).collect();
    for name in names {
        for rival in Rival::ALL.into_iter().filter(|r| r.can_have(name)) {
            src.push_str(&format!(
                "\nnamespace {}\n\n{}\n",
                rival_namespace(rival, name),
                rival.declaration().replace("T", name)
            ));
        }
    }
    src.push_str("\nnamespace SignatureOnlyFix.Older\n\nmodule M =\n    let T = 1\n");
    src
}

struct Probe {
    shape: Shape,
    place: Place,
    rival: Rival,
    /// Whether the type's `open` is after the rival's.
    type_last: bool,
    label: String,
    path: String,
    src: String,
    /// Each use, with the range of its `T`.
    uses: Vec<(&'static str, TextRange)>,
}

fn probes() -> Vec<Probe> {
    let mut out = Vec::new();
    for shape in Shape::ALL {
        for place in Place::ALL {
            if shape.declaration().is_none() && place != Place::Namespace {
                continue;
            }
            for rival in Rival::ALL.into_iter().filter(|r| r.can_have(shape.name())) {
                for type_last in [true, false] {
                    if rival == Rival::Nothing && !type_last {
                        continue;
                    }
                    let mut container = match shape {
                        Shape::Core(..) => "Microsoft.FSharp.Core".to_string(),
                        _ => type_namespace(shape, place),
                    };
                    if place == Place::Module {
                        container.push_str(".M");
                    }
                    let rival_namespace = rival_namespace(rival, shape.name());
                    let (first, second) = if type_last {
                        (&rival_namespace, &container)
                    } else {
                        (&container, &rival_namespace)
                    };
                    let order = if type_last { "last" } else { "first" };
                    for patterns in [false, true] {
                        let k = out.len();
                        let mut src = format!("module Probe{k}\n\nopen {first}\nopen {second}\n\n");
                        let mut uses = Vec::new();
                        for (name, text) in USES {
                            if PATTERNS.contains(&name) != patterns {
                                continue;
                            }
                            let (before, marked) = text.split_once('@').expect("a marked name");
                            let start = src.len() + before.len();
                            let marked = marked.replacen('T', shape.name(), 1);
                            let len = marked
                                .find(|c: char| !c.is_alphanumeric())
                                .unwrap_or(marked.len());
                            uses.push((
                                name,
                                TextRange::at(
                                    TextSize::from(u32::try_from(start).unwrap()),
                                    TextSize::of(&marked[..len]),
                                ),
                            ));
                            src.push_str(before);
                            src.push_str(&marked);
                            src.push('\n');
                        }
                        out.push(Probe {
                            shape,
                            place,
                            rival,
                            type_last,
                            label: format!("{shape:?} in {place:?}, opened {order}, {rival:?}"),
                            path: format!("Probe{k}.fs"),
                            src,
                            uses,
                        });
                    }
                }
            }
        }
    }
    out
}

/// Only the lookups that a type position uses find such a type. The rest have to
/// say that there's nothing of the name, whatever the resolver does with it.
#[test]
fn only_a_lookup_for_a_type_finds_a_signature_only_type() {
    let env = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let core = ["Microsoft", "FSharp", "Core"].map(str::to_owned);
    for (name, constraints) in [
        ("voidptr", vec![]),
        ("byref", vec![FSharpConstraints::Free]),
        // `when 'T : unmanaged`
        ("nativeptr", vec![FSharpConstraints::Present]),
    ] {
        let arity = constraints.len();
        let [found] = env.public_types_named_at_arity(&core, name, arity)[..] else {
            panic!("no single {name}");
        };
        let entity = env.entity(found);
        assert_eq!(entity.kind, EntityKind::SignatureOnly, "{name}");
        let read: Vec<_> = entity
            .generic_parameters
            .iter()
            .map(|p| p.fsharp_constraints)
            .collect();
        assert_eq!(read, constraints, "{name}");
        assert_eq!(env.type_arities_named(&core, name).count(), 0, "{name}");
        assert_eq!(env.public_types_named(&core, name), [], "{name}");
        assert_eq!(env.public_entities_named(&core, name), [], "{name}");
    }
}

#[test]
fn every_use_of_a_signature_only_type_agrees_with_fcs() {
    let probes = probes();
    let fsharp_core = ensure_fsharp_core_dll();
    let fixture = ensure_signature_only_fixture_built();
    let env = env_of(&[fsharp_core.as_path(), &ensure_system_runtime_dll(), fixture]);
    let rel: Vec<(&str, &str)> = probes
        .iter()
        .map(|p| (p.path.as_str(), p.src.as_str()))
        .collect();
    let (_, written) = fixture_tree("signature_only_type_grid", &rel);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json = invoke_fcs_dump_project_with_refs(&refs, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = resolve_project_files(&project(&rel), &env);

    let mut failures = Vec::new();
    let mut answered = 0;
    let mut without_the_type = HashMap::new();
    let mut with_the_type = Vec::new();
    for (idx, probe) in probes.iter().enumerate() {
        let uses = fcs
            .iter()
            .find(|f| f.path.file_name() == paths[idx].file_name())
            .unwrap_or_else(|| panic!("no FCS uses for {}", probe.label));
        for &(name, range) in &probe.uses {
            // At a constructor call FCS records the type and its constructor,
            // and either is a right answer.
            let at = (usize::from(range.start()), usize::from(range.end()));
            let theirs: Vec<&NormalisedProjectUse> = uses
                .uses
                .iter()
                .filter(|u| (u.start, u.end) == at)
                .collect();
            let shown = || {
                let shown: Vec<String> = theirs.iter().map(|u| render_fcs(Some(u))).collect();
                shown.join(", ")
            };
            let ours = proj
                .file(idx)
                .resolution_at(range)
                .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
            if probe.shape == Shape::Class && NEVER_THE_TYPE.contains(&name) {
                continue;
            }
            if NEVER_THE_TYPE.contains(&name) {
                let key = (probe.place, probe.rival, probe.type_last, name);
                match probe.shape {
                    Shape::InternalMeasured => {
                        without_the_type.insert(key, ours);
                    }
                    Shape::Measured | Shape::MeasuredGeneric => {
                        with_the_type.push((key, ours, &probe.label));
                    }
                    Shape::Class | Shape::Core(..) => {}
                }
            }
            if theirs.is_empty() && matches!(name, "member" | "extension" | "case-pattern") {
                // F# rejects the path, as no `T` has such a member, and records
                // nothing. We may name the type.
            } else if let Some(res) = ours {
                if theirs
                    .iter()
                    .any(|u| agrees(&env, &proj, &paths, idx, res, u))
                {
                    answered += 1;
                } else {
                    failures.push(format!(
                        "{} / {name} [WRONG]\n    FCS:  {}\n    ours: {res:?}",
                        probe.label,
                        shown()
                    ));
                }
            } else if TYPE_POSITIONS.contains(&name)
                && !theirs.is_empty()
                && proj.file(idx).decline_site(range).is_none()
            {
                failures.push(format!(
                    "{} / {name} [WE SAY THAT NOTHING HAS THE NAME]\n    FCS:  {}",
                    probe.label,
                    shown()
                ));
            } else if probe.place == Place::Namespace
                && probe.rival == Rival::Nothing
                && probe.shape.owed() == Some(name)
            {
                failures.push(format!(
                    "{} / {name} [NO ANSWER]\n    FCS:  {}\n    ours: {:?}",
                    probe.label,
                    shown(),
                    proj.file(idx).decline_site(range)
                ));
            }
        }
    }
    for (key, ours, label) in with_the_type {
        let without = without_the_type[&key];
        if ours != without {
            failures.push(format!(
                "{label} / {} [THE TYPE CHANGES IT]\n    ours: {ours:?}\n    without: {without:?}",
                key.3
            ));
        }
    }
    eprintln!("{answered} right, of {} files", probes.len());
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// For each `@` in `files`, which are compiled together, what F# has for the
/// longest path from there, and whether we say the same, or `None` if we give no
/// answer.
fn answers(folder: &str, files: &[(&str, &str)]) -> Vec<(String, Option<bool>)> {
    let sources: Vec<(&str, String)> = files
        .iter()
        .map(|&(path, src)| (path, src.replace('@', "")))
        .collect();
    let rel: Vec<(&str, &str)> = sources.iter().map(|(p, s)| (*p, s.as_str())).collect();
    let fixture = ensure_signature_only_fixture_built();
    let env = env_of(&[
        ensure_fsharp_core_dll().as_path(),
        &ensure_system_runtime_dll(),
        fixture,
    ]);
    let (_, written) = fixture_tree(folder, &rel);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json = invoke_fcs_dump_project_with_refs(&refs, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = resolve_project_files(&project(&rel), &env);
    let mut out = Vec::new();
    for (idx, (_, marked)) in files.iter().enumerate() {
        let uses = fcs
            .iter()
            .find(|f| f.path.file_name() == paths[idx].file_name())
            .expect("FCS's uses");
        for (n, (at, _)) in marked.match_indices('@').enumerate() {
            let start = at - n;
            let theirs = uses
                .uses
                .iter()
                .filter(|u| u.start == start)
                .max_by_key(|u| u.end);
            let end = theirs.map_or(start + 1, |u| u.end);
            let range = TextRange::new(
                TextSize::from(u32::try_from(start).unwrap()),
                TextSize::from(u32::try_from(end).unwrap()),
            );
            let ours = proj
                .file(idx)
                .resolution_at(range)
                .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
            let right = ours.map(|res| {
                theirs.is_some_and(|theirs| agrees(&env, &proj, &paths, idx, res, theirs))
            });
            out.push((render_fcs(theirs), right));
        }
    }
    out
}

/// The type takes no part in a path through its module, so F# goes on to an
/// older module of the same name.
#[test]
fn a_path_through_its_module_goes_on_to_an_older_module() {
    let src = "module Probe\n\nopen SignatureOnlyFix.Older\n\
               open SignatureOnlyFix.MeasuredInModule\n\nlet u () = @M.T\n";
    let answers = answers("signature_only_module", &[("Probe.fs", src)]);
    assert_eq!(
        answers,
        [(
            "SemaSignatureOnlyFixture:SignatureOnlyFix.Older.M.T:member".to_string(),
            Some(true)
        )]
    );
}

/// An `[<AutoOpen>]` module brings the type over one that an earlier file of
/// the same namespace declares.
#[test]
fn an_auto_open_module_brings_it_over_an_earlier_files_type() {
    let earlier = "namespace Mine\n\ntype T<'a> () = class end\n";
    let src = "namespace Mine\n\nopen SignatureOnlyFix.MeasuredInAutoOpenModule\n\n\
               module Probe =\n    let u (x : @T<SignatureOnlyFix.Base.b>) = x\n";
    let answers = answers(
        "signature_only_earlier_file",
        &[("Earlier.fs", earlier), ("Probe.fs", src)],
    );
    assert_eq!(
        answers,
        [(
            "SemaSignatureOnlyFixture:SignatureOnlyFix.MeasuredInAutoOpenModule.M.T:type"
                .to_string(),
            None
        )]
    );
}
