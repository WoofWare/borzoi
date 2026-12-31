//! The **type parameter count grid**: two types of one name in two opened
//! namespaces of a referenced library, each with units of measure or ordinary
//! types among its parameters, graded against FCS.
//!
//! F# counts type parameters in two ways, and the metadata has nothing for a
//! unit:
//!
//! - In an annotation (`x : V<int>`) it looks the type up by the number in the
//!   type's logical name. That leaves the units out, except for an abbreviation
//!   (`ComputeTyconName` in `CheckDeclarations.fs`). If no type has the number,
//!   the latest of the name is taken.
//! - In an expression (`V ()`, `V.Lf`) it tries the types of the name in order
//!   of how many parameters they have, units included, and then latest first
//!   (`CheckForTypeLegitimacyAndMultipleGenericTypeAmbiguities` in
//!   `NameResolution.fs`).
//!
//! The grid crosses both types' parameters ([`Parameters`]) and kinds
//! ([`Kind`]) with the order of the `open`s and the use ([`USES`]). Each answer
//! of ours has to be FCS's, for the type and for what follows it (`Lf` in `V.Lf`).
//! The same goes for two types of the name in one namespace ([`pairs`]), for a
//! newer type with an extension ([`EXTENSIONS`]), and for a type of the project,
//! in the file or in an earlier one, against a library's ([`own_probes`]). Where
//! only one of the two namespaces is opened we have to answer the plain uses, so
//! the grid can't pass by declining.

use std::path::{Path, PathBuf};

use crate::common::{
    NormalisedProjectUse, ensure_fsharp_core_dll, ensure_system_runtime_dll,
    ensure_type_parameter_count_fixture_built, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{Resolution, resolve_project_files};

/// The fixture assembly's simple name.
pub(crate) const FIXTURE_ASM: &str = "SemaTypeParameterCountFixture";

/// A type's parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parameters {
    None,
    Unit,
    Type,
    TwoUnits,
    UnitAndType,
}

impl Parameters {
    const ALL: [Parameters; 5] = [
        Parameters::None,
        Parameters::Unit,
        Parameters::Type,
        Parameters::TwoUnits,
        Parameters::UnitAndType,
    ];

    /// How many F# counts.
    fn count(self) -> usize {
        match self {
            Parameters::None => 0,
            Parameters::Unit | Parameters::Type => 1,
            Parameters::TwoUnits | Parameters::UnitAndType => 2,
        }
    }

    /// The uses as a type that we have to answer where nothing else has the
    /// name.
    fn owed_in_types(self) -> &'static [&'static str] {
        match self {
            Parameters::None => &["annotation"],
            Parameters::Type => &["applied-to-type"],
            _ => &[],
        }
    }

    fn declared(self) -> &'static str {
        match self {
            Parameters::None => "",
            Parameters::Unit => "<[<Measure>] 'u>",
            Parameters::Type => "<'a>",
            Parameters::TwoUnits => "<[<Measure>] 'u, [<Measure>] 'v>",
            Parameters::UnitAndType => "<[<Measure>] 'u, 'a>",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Class,
    /// A class that has its member from an extension, and one called `Case`.
    Extended,
    Union,
    /// A union that an `open` of its namespace brings no cases of. It's graded
    /// by itself and against a class.
    QualifiedUnion,
    /// A union in a module that opens itself. It's graded as `QualifiedUnion` is.
    AutoOpenedUnion,
    Record,
    Abbreviation,
}

impl Kind {
    const ALL: [Kind; 7] = [
        Kind::Class,
        Kind::Extended,
        Kind::Union,
        Kind::QualifiedUnion,
        Kind::AutoOpenedUnion,
        Kind::Record,
        Kind::Abbreviation,
    ];

    fn declaration(self, parameters: Parameters) -> String {
        let p = parameters.declared();
        let members = "\n    static member Lf = 1\n    static member Own = 1";
        match self {
            Kind::Class => format!("type V{p} () ={members}"),
            Kind::Extended => format!(
                "type V{p} () = class end\n\n[<AutoOpen>]\nmodule Extensions =\n    \
                 type V{p} with\n        static member Lf = 1\n        \
                 static member Case = 1"
            ),
            Kind::Record => format!("type V{p} =\n    {{ Q : int }}{members}"),
            Kind::Union => {
                format!("type V{p} =\n    | Case\n    | Spare{members}")
            }
            Kind::QualifiedUnion => format!(
                "[<RequireQualifiedAccess>]\n{}",
                Kind::Union.declaration(parameters)
            ),
            Kind::AutoOpenedUnion => {
                let union = Kind::Union.declaration(parameters);
                format!(
                    "[<AutoOpen>]\nmodule Opened =\n    {}",
                    union.replace('\n', "\n    ")
                )
            }
            // F# rejects an abbreviation that leaves a parameter of its own out.
            Kind::Abbreviation => {
                let target = match parameters {
                    Parameters::None => "System.String",
                    Parameters::Unit => "float<'u>",
                    Parameters::Type => "'a list",
                    Parameters::TwoUnits => "float<'u 'v>",
                    Parameters::UnitAndType => "float<'u> * 'a",
                };
                format!("type V{p} = {target}")
            }
        }
    }
}

/// The uses, each with a name for every `@` in it. A `@` is before an identifier
/// that is graded: the `V`, and what follows it. Each use is a declaration of its
/// own, so that an error in one leaves the others alone.
const USES: [(&[&str], &str); 15] = [
    (&["annotation"], "let u0 (x : @V) = x"),
    (&["applied-to-unit"], "let u1 (x : @V<CountFix.Base.b>) = x"),
    (&["applied-to-type"], "let u2 (x : @V<int>) = x"),
    (
        &["applied-to-two"],
        "let u3 (x : @V<CountFix.Base.b, int>) = x",
    ),
    (&["wildcard"], "let u4 (x : @V<_>) = x"),
    (&["typeof"], "let u5 () = typeof<@V>"),
    (&["call"], "let u6 () = @V ()"),
    (&["call-of-unit"], "let u7 () = @V<CountFix.Base.b> ()"),
    (&["call-of-type"], "let u8 () = @V<int> ()"),
    (&["member", "member's name"], "let u9 () = @V.@Lf"),
    // A member that no type has from an extension.
    (&["own-member", "own-member's name"], "let u14 () = @V.@Own"),
    (
        &["member-of-unit", "member-of-unit's name"],
        "let u10 () = @V<CountFix.Base.b>.@Lf",
    ),
    (&["constructed"], "let u11 () = new @V ()"),
    (&["case", "case's name"], "let u12 () = @V.@Case"),
    (
        &["case-pattern", "case-pattern's name"],
        "let u13 x = match x with @V.@Case -> 1 | _ -> 0",
    ),
];

fn namespace(kind: Kind, parameters: Parameters) -> String {
    format!("CountFix.{kind:?}{parameters:?}")
}

/// Two classes of the name in one namespace. The metadata has to have a
/// different number for each, as F# rejects them otherwise.
fn pairs() -> Vec<(Parameters, Parameters)> {
    use Parameters::{None, TwoUnits, Type, Unit, UnitAndType};
    [None, Unit, TwoUnits]
        .into_iter()
        .flat_map(|a| [Type, UnitAndType].map(|b| (a, b)))
        .flat_map(|(a, b)| [(a, b), (b, a)])
        .collect()
}

/// A newer type `V` with one extension: the member's name, the source of the
/// namespace, and whether F# finds the member on that `V`. If it doesn't, it
/// goes on to an older `V` that has a member of the name. Each extension has a
/// name that no other has, as we ask which types an extension of the name is on.
const EXTENSIONS: [(&str, &str, bool); 7] = [
    (
        "OnBase",
        "type Base () = class end\n\ntype V () =\n    inherit Base ()\n\n@Base",
        true,
    ),
    (
        "OnBasesBase",
        "type Base () = class end\n\ntype Middle () =\n    inherit Base ()\n\n\
         type V () =\n    inherit Middle ()\n\n@Base",
        true,
    ),
    (
        "OnInterface",
        "type IFace = interface end\n\ntype V () =\n    interface IFace\n\n@IFace",
        true,
    ),
    (
        "OnGenericInterface",
        "type IFace<'a> = interface end\n\ntype V () =\n    interface IFace<int>\n\n@IFace<'a>",
        true,
    ),
    ("OnObject", "type V () = class end\n\n@System.Object", true),
    (
        "OnAnother",
        "type Another () = class end\n\ntype V () =\n    \
         interface System.IDisposable with\n        member _.Dispose () = ()\n\n@Another",
        false,
    ),
    (
        "OnAnotherAndBase",
        "type Another () = class end\n\ntype Base () = class end\n\ntype V () =\n    \
         inherit Base ()\n\n@Another\n\n@Base",
        true,
    ),
];

/// The source of an extension's namespace, with each `@T` made an extension on `T`.
fn extension_source(member: &str, source: &str) -> String {
    let mut parts = source.split('@');
    let mut out = parts.next().expect("the types").to_string();
    for (i, on) in parts.enumerate() {
        out.push_str(&format!(
            "[<AutoOpen>]\nmodule Extensions{i} =\n    type {} with\n        \
             static member {member} = 1\n\n",
            on.trim_end()
        ));
    }
    out
}

/// The parameters of the older `V`, which has every extension's name itself.
const OLDER: [Parameters; 3] = [Parameters::None, Parameters::Unit, Parameters::Type];

fn pair_namespace((a, b): (Parameters, Parameters)) -> String {
    format!("CountFix.{a:?}Beside{b:?}")
}

/// The library's source.
pub(crate) fn fixture_source() -> String {
    let mut src = String::from(
        "namespace CountFix.Base\n\n[<Measure>] type b\n\nnamespace CountFix.Nothing\n\n\
         type Other = class end\n",
    );
    for kind in Kind::ALL {
        for parameters in Parameters::ALL {
            src.push_str(&format!(
                "\nnamespace {}\n\n{}\n",
                namespace(kind, parameters),
                kind.declaration(parameters)
            ));
        }
    }
    for pair in pairs() {
        src.push_str(&format!(
            "\nnamespace {}\n\n{}\n\n{}\n",
            pair_namespace(pair),
            Kind::Class.declaration(pair.0),
            Kind::Class.declaration(pair.1)
        ));
    }
    for (member, source, _) in EXTENSIONS {
        src.push_str(&format!(
            "\nnamespace CountFix.{member}\n\n{}\n",
            extension_source(member, source)
        ));
    }
    for parameters in OLDER {
        src.push_str(&format!(
            "\nnamespace CountFix.Older{parameters:?}\n\ntype V{} () =\n",
            parameters.declared()
        ));
        for (member, ..) in EXTENSIONS {
            src.push_str(&format!("    static member {member} = 1\n"));
        }
    }
    src
}

struct Probe {
    label: String,
    path: String,
    src: String,
    /// The uses that we have to answer.
    owed: Vec<&'static str>,
    /// Each graded identifier, with its use's name for it.
    uses: Vec<(&'static str, TextRange)>,
}

/// Add every use to `src`, with `qualifier` before the `V`, and say where the
/// graded identifiers are.
fn add_uses(src: &mut String, qualifier: &str) -> Vec<(&'static str, TextRange)> {
    let mut uses = Vec::new();
    for (names, text) in USES {
        let mut parts = text.split('@');
        src.push_str(parts.next().expect("the text before the first `@`"));
        src.push_str(qualifier);
        let mut graded = 0;
        for (name, part) in names.iter().zip(parts) {
            let length = part
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(part.len());
            let size = |n: usize| TextSize::from(u32::try_from(n).unwrap());
            uses.push((*name, TextRange::at(size(src.len()), size(length))));
            src.push_str(part);
            graded += 1;
        }
        assert_eq!(
            (graded, names.len()),
            (names.len(), text.matches('@').count())
        );
        src.push('\n');
    }
    uses
}

fn probes() -> Vec<Probe> {
    let all: Vec<(Kind, Parameters)> = Kind::ALL
        .into_iter()
        .flat_map(|k| Parameters::ALL.into_iter().map(move |p| (k, p)))
        .collect();
    let firsts = std::iter::once(None).chain(all.iter().copied().map(Some));
    let mut out = Vec::new();
    for first in firsts {
        for &(kind, parameters) in &all {
            let only_with_class = |a, b| {
                matches!(a, Kind::QualifiedUnion | Kind::AutoOpenedUnion) && b != Kind::Class
            };
            if first.is_some_and(|(k, p)| {
                (k, p) == (kind, parameters) || only_with_class(k, kind) || only_with_class(kind, k)
            }) {
                continue;
            }
            let k = out.len();
            let older = first.map_or("CountFix.Nothing".to_string(), |(k, p)| namespace(k, p));
            let newer = namespace(kind, parameters);
            let mut src = format!("module Probe{k}\n\nopen {older}\nopen {newer}\n\n");
            let uses = add_uses(&mut src, "");
            out.push(Probe {
                label: format!("{older} then {newer}"),
                path: format!("Probe{k}.fs"),
                src,
                owed: match first {
                    None => owed_alone(kind, parameters),
                    Some(_) => Vec::new(),
                },
                uses,
            });
        }
    }
    for pair in pairs() {
        let namespace = pair_namespace(pair);
        for (open, qualifier) in [
            (format!("open {namespace}\n\n"), String::new()),
            (String::new(), format!("{namespace}.")),
        ] {
            let k = out.len();
            let mut src = format!("module Probe{k}\n\n{open}");
            let uses = add_uses(&mut src, &qualifier);
            out.push(Probe {
                label: format!("{open:?} {qualifier}V"),
                path: format!("Probe{k}.fs"),
                src,
                owed: Vec::new(),
                uses,
            });
        }
    }
    out
}

/// An older `V` with a member, and a newer one that may have it from an extension.
fn extension_probes() -> Vec<Probe> {
    let mut out = Vec::new();
    for older in OLDER {
        for (member, _, newer_has_it) in EXTENSIONS {
            let k = out.len();
            let mut src = format!(
                "module Extended{k}\n\nopen CountFix.Older{older:?}\nopen CountFix.{member}\n\n\
                 let u () = "
            );
            let start = TextSize::from(u32::try_from(src.len()).unwrap());
            src.push_str(&format!("V.{member}\n"));
            out.push(Probe {
                label: format!("{older:?} then {member}"),
                path: format!("Extended{k}.fs"),
                src,
                owed: match newer_has_it {
                    true => vec![],
                    false => vec!["member"],
                },
                uses: vec![("member", TextRange::at(start, TextSize::from(1)))],
            });
        }
    }
    out
}

/// The reader counts every type's units among its parameters.
#[test]
fn the_reader_counts_type_parameters_as_fsharp_does() {
    let env = env_of(&[
        ensure_fsharp_core_dll().as_path(),
        ensure_type_parameter_count_fixture_built(),
    ]);
    for kind in Kind::ALL {
        for parameters in Parameters::ALL {
            let full_name = match kind {
                Kind::AutoOpenedUnion => format!("{}.Opened.V", namespace(kind, parameters)),
                _ => format!("{}.V", namespace(kind, parameters)),
            };
            let found: Vec<Option<usize>> = env
                .all_handles()
                .filter(|&h| env.entity_full_name(h) == full_name)
                .map(|h| env.entity(h).fsharp_parameter_count())
                .collect();
            assert_eq!(found, [Some(parameters.count())], "{kind:?} {parameters:?}");
        }
    }
}

/// Where the project declares its own `V`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Own {
    /// In the file, after the `open` of the library's.
    After,
    /// In the file, before it.
    Before,
    /// In an earlier file, in a namespace opened before the library's.
    EarlierFile,
    /// In an earlier file, in a namespace opened after the library's.
    EarlierFileOpenedLast,
}

/// The kind of the project's `V`, and of the library's that it's set against.
const OWN_KINDS: [(Kind, Kind); 6] = [
    (Kind::Class, Kind::Class),
    (Kind::Union, Kind::Class),
    (Kind::Union, Kind::Extended),
    (Kind::Union, Kind::QualifiedUnion),
    (Kind::Union, Kind::AutoOpenedUnion),
    (Kind::Union, Kind::Union),
];

/// The project's own type `V`, with the parameters `own`, against a library's.
///
/// The files are one project, and we give no answer if another file may have a
/// `V` with fewer parameters. So they all declare the same ones.
fn own_probes(own: Parameters) -> Vec<Probe> {
    let mut out = Vec::new();
    let mut add = |label: String, text: Vec<String>, owed: Vec<&'static str>| {
        let k = out.len();
        let (head, earlier) = (text[0].clone(), text.get(1).cloned());
        if let Some(earlier) = earlier {
            out.push(Probe {
                label: format!("{label} (the earlier file)"),
                path: format!("Own{k}.fs"),
                src: earlier.replace("{k}", &k.to_string()),
                owed: Vec::new(),
                uses: Vec::new(),
            });
        }
        // Each is in a namespace of its own, as the files are one project: another
        // file's `V` in a module at the root might be in scope.
        let mut src = format!(
            "module Mine{k}.Uses\n\n{}\n\n",
            head.replace("{k}", &k.to_string())
        );
        let uses = add_uses(&mut src, "");
        out.push(Probe {
            label,
            path: format!("Mine{k}.fs"),
            src,
            owed,
            uses,
        });
    };
    for kind in [Kind::Class, Kind::Union] {
        let mine = kind.declaration(own);
        add(
            format!("own {kind:?} {own:?} alone"),
            vec![mine.clone()],
            own.owed_in_types().to_vec(),
        );
        // We have no answer for a type of an earlier file as soon as there
        // is an `open`.
        add(
            format!("own {kind:?} {own:?} alone in an earlier file"),
            vec![
                "open Own{k}".to_string(),
                format!("namespace Own{{k}}\n\n{mine}\n"),
            ],
            match (kind, own) {
                (Kind::Union, Parameters::None) => vec!["case's name"],
                _ => Vec::new(),
            },
        );
    }
    for (kind, theirs) in OWN_KINDS {
        let mine = kind.declaration(own);
        for library in Parameters::ALL {
            let open = format!("open {}", namespace(theirs, library));
            let earlier = || format!("namespace Own{{k}}\n\n{mine}\n");
            for place in [
                Own::After,
                Own::Before,
                Own::EarlierFile,
                Own::EarlierFileOpenedLast,
            ] {
                let text = match place {
                    Own::After => vec![format!("{open}\n\n{mine}")],
                    Own::Before => vec![format!("{mine}\n\n{open}")],
                    Own::EarlierFile => vec![format!("open Own{{k}}\n{open}"), earlier()],
                    Own::EarlierFileOpenedLast => {
                        vec![format!("{open}\nopen Own{{k}}"), earlier()]
                    }
                };
                // The project's case is F#'s if its type is the latest of those
                // with the fewest parameters, or the library's has no case. An
                // extension called `Case` may be on any library's `V` without
                // parameters, for all we know.
                let ours = match place {
                    Own::EarlierFileOpenedLast => {
                        matches!(theirs, Kind::Class | Kind::QualifiedUnion)
                    }
                    Own::EarlierFile => theirs == Kind::Class && library != Parameters::None,
                    Own::After | Own::Before => false,
                };
                let owed = match (kind, own) {
                    (Kind::Union, Parameters::None) if ours => vec!["case's name"],
                    _ => Vec::new(),
                };
                add(
                    format!("own {kind:?} {own:?} {place:?} library's {theirs:?} {library:?}"),
                    text,
                    owed,
                );
            }
        }
    }
    out
}

/// The uses of a library's type that we have to answer where nothing else has
/// the name.
fn owed_alone(kind: Kind, parameters: Parameters) -> Vec<&'static str> {
    // We decline a name that a module which opens itself may declare.
    if kind == Kind::AutoOpenedUnion {
        return Vec::new();
    }
    let mut owed = parameters.owed_in_types().to_vec();
    if matches!(kind, Kind::Class | Kind::QualifiedUnion | Kind::Record) {
        owed.extend(["member", "own-member"]);
    }
    owed
}

#[test]
fn every_use_agrees_with_fcs_on_the_number_of_type_parameters() {
    assert_eq!(grade("library", &probes()), "");
}

#[test]
fn an_extension_on_another_type_leaves_the_name_to_an_older_one() {
    assert_eq!(grade("extensions", &extension_probes()), "");
}

#[test]
fn every_use_of_the_projects_own_type_agrees_with_fcs() {
    let failures = Parameters::ALL.map(|own| grade(&format!("own_{own:?}"), &own_probes(own)));
    assert_eq!(failures.concat(), "");
}

/// What we answer otherwise than FCS, or don't answer and owe.
fn grade(what: &str, probes: &[Probe]) -> String {
    let fsharp_core = ensure_fsharp_core_dll();
    let fixture = ensure_type_parameter_count_fixture_built();
    let env = env_of(&[fsharp_core.as_path(), &ensure_system_runtime_dll(), fixture]);
    let rel: Vec<(&str, &str)> = probes
        .iter()
        .map(|p| (p.path.as_str(), p.src.as_str()))
        .collect();
    let (_, written) = fixture_tree(&format!("type_parameter_count_grid_{what}"), &rel);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json = invoke_fcs_dump_project_with_refs(&refs, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = resolve_project_files(&project(&rel), &env);

    let mut failures = unmodelled_project_binder_failures(what, &proj, &written, &fcs);
    let mut answered = std::collections::BTreeMap::<&str, usize>::new();
    for (idx, probe) in probes.iter().enumerate() {
        let uses = fcs
            .iter()
            .find(|f| f.path.file_name() == paths[idx].file_name())
            .unwrap_or_else(|| panic!("no FCS uses for {}", probe.label));
        for &(name, range) in &probe.uses {
            // At a constructor call FCS records the type and its constructor,
            // and either is a right answer. What it records for a type starts
            // where the type's path does.
            let at = (usize::from(range.start()), usize::from(range.end()));
            let theirs: Vec<&NormalisedProjectUse> = uses
                .uses
                .iter()
                .filter(|u| u.start <= at.0 && u.end == at.1)
                .collect();
            let shown = || {
                let shown: Vec<String> = theirs.iter().map(|u| render_fcs(Some(u))).collect();
                shown.join(", ")
            };
            // We have the answer for a member or a case at the whole path to it.
            let line = probe.src[..at.0].rfind('\n').map_or(0, |n| n + 1);
            let ours = proj
                .file(idx)
                .resolutions()
                .iter()
                .filter(|(r, _)| r.end() == range.end() && usize::from(r.start()) >= line)
                .map(|(_, &res)| res)
                .find(|res| !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved));
            if theirs.is_empty()
                && !probe.owed.contains(&name)
                && matches!(name, "member" | "own-member" | "case" | "case-pattern")
            {
                // F# rejects the path, as no `V` has such a member, and records
                // nothing. We may name the type.
            } else if let Some(res) = ours {
                if theirs
                    .iter()
                    .any(|u| agrees(&env, &proj, &paths, idx, res, u))
                {
                    *answered.entry(name).or_default() += 1;
                } else {
                    failures.push(format!(
                        "{} / {name} [WRONG]\n    FCS:  {}\n    ours: {res:?}",
                        probe.label,
                        shown()
                    ));
                }
            } else if probe.owed.contains(&name) {
                failures.push(format!(
                    "{} / {name} [NO ANSWER]\n    FCS:  {}\n    ours: {:?}",
                    probe.label,
                    shown(),
                    proj.file(idx).decline_site(range)
                ));
            }
        }
    }
    eprintln!("{what}: right, of {} files: {answered:?}", probes.len());
    failures
        .iter()
        .map(|failure| format!("{failure}\n"))
        .collect()
}
