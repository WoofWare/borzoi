//! The **derived unit grid**: a unit of measure that a referenced library
//! defines through another (`[<Measure>] type T = tesla`), graded against FCS.
//!
//! Such a unit is only in the library's F# signature: the metadata has nothing
//! for it. F# still treats its name as a type's, so the unit takes the name
//! `T` from a type that an earlier `open` brought, in `float<T>` as in `x : T`.
//!
//! The grid crosses:
//!
//! - how the unit is defined ([`Shape`]): through one unit, several, none (`= 1`),
//!   or another derived one, renamed, not public, and, as the control, on its own;
//! - where it's declared ([`Place`]): a namespace, on its own or with a module of
//!   the same name, a module, or an `[<AutoOpen>]` module of the namespace;
//! - what else has the name ([`Rival`]), in a namespace opened before or after;
//! - the use ([`USES`]).
//!
//! F# finds a derived unit only as the last name of a path to a type or a unit.
//! So in an expression, a pattern or `T.In`, what we say has to be what we say
//! with a unit that isn't public in its place, whether we answer or not. The
//! same goes for every other name in the file.
//!
//! Each answer of ours has to be FCS's. Where a namespace declares the unit and
//! nothing else has the name, we have to answer, so the grid can't pass by
//! declining. (We answer for no type that an opened module brings, unit or not.)
//! And where we don't answer for a type, we have to say so: to record nothing
//! for the name would claim that nothing has it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::common::{
    NormalisedProjectUse, ensure_derived_unit_fixture_built, ensure_fsharp_core_dll,
    ensure_system_runtime_dll, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{Resolution, resolve_project_files};

/// The fixture assembly's simple name.
pub(crate) const FIXTURE_ASM: &str = "SemaDerivedUnitFixture";

/// How the unit `T` is defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// On its own, so that the metadata has a class for it. This is the control
    /// for type lookups. In expressions and patterns it isn't graded: F# finds
    /// such a unit there, and we get some of that wrong (#2097).
    Fundamental,
    Alias,
    Product,
    Dimensionless,
    /// Through a unit that is itself defined through another.
    Chain,
    /// Through a unit of FSharp.Core.
    Core,
    Renamed,
    /// Not visible from another assembly, so F# passes over it.
    Internal,
    /// FSharp.Core's own `T`, the symbol of the tesla.
    Tesla,
}

impl Shape {
    const ALL: [Shape; 9] = [
        Shape::Fundamental,
        Shape::Alias,
        Shape::Product,
        Shape::Dimensionless,
        Shape::Chain,
        Shape::Core,
        Shape::Renamed,
        Shape::Internal,
        Shape::Tesla,
    ];

    /// The declaration in the fixture, unless FSharp.Core has the unit.
    fn declaration(self) -> Option<&'static str> {
        Some(match self {
            Shape::Fundamental => "[<Measure>] type T",
            Shape::Alias => "[<Measure>] type T = UnitFix.Base.b",
            Shape::Product => "[<Measure>] type T = UnitFix.Base.b^2 / UnitFix.Base.c",
            Shape::Dimensionless => "[<Measure>] type T = 1",
            Shape::Chain => "[<Measure>] type T = UnitFix.Base.d",
            Shape::Core => "[<Measure>] type T = FSharp.Data.UnitSystems.SI.UnitNames.tesla",
            Shape::Renamed => "[<CompiledName(\"Compiled\")>] [<Measure>] type T = UnitFix.Base.b",
            Shape::Internal => "[<Measure>] type internal T = UnitFix.Base.b",
            Shape::Tesla => return None,
        })
    }

    fn visible(self) -> bool {
        self != Shape::Internal
    }
}

/// Where the unit is declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    Namespace,
    /// Beside `module T`, which has a value `Lf` and a type `In`.
    WithModule,
    Module,
    AutoOpenModule,
}

impl Place {
    const ALL: [Place; 4] = [
        Place::Namespace,
        Place::WithModule,
        Place::Module,
        Place::AutoOpenModule,
    ];
}

/// What else has the name `T`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Rival {
    Nothing,
    Class,
    GenericClass,
    Record,
    UnionCase,
    /// A union and its case, both of the name.
    Union,
    Module,
    Abbreviation,
    Value,
    Unit,
}

impl Rival {
    const ALL: [Rival; 10] = [
        Rival::Nothing,
        Rival::Class,
        Rival::GenericClass,
        Rival::Record,
        Rival::UnionCase,
        Rival::Union,
        Rival::Module,
        Rival::Abbreviation,
        Rival::Value,
        Rival::Unit,
    ];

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
            Rival::Union => concat!(
                "type T =\n    | T of int\n    static member Lf = 1\n\n",
                "[<AutoOpen>]\nmodule Extensions =\n    type T with\n        static member StExt = 1",
            ),
            Rival::Module => "module T =\n    let Lf = 1\n    type In = class end",
            Rival::Abbreviation => "type T = System.String",
            Rival::Value => "[<AutoOpen>]\nmodule Values =\n    let T = 1",
            Rival::Unit => "[<Measure>]\ntype T =\n    static member Lf = 1",
        }
    }
}

/// The uses, with `@` before the name (or path) that is graded. Each is a
/// declaration of its own, so that an error in one leaves the others alone.
const USES: [(&str, &str); 19] = [
    ("measure", "let u0 (x : float<@T>) = x"),
    ("measure-power", "let u1 (x : float<@T^2>) = x"),
    (
        "measure-product",
        "let u2 (x : float<UnitFix.Base.b @T>) = x",
    ),
    ("literal", "let u3 () = 1.0<@T>"),
    ("type", "let u4 (x : @T) = x"),
    ("argument", "let u5 (x : List<@T>) = x"),
    ("typeof", "let u6 () = typeof<@T>"),
    ("applied", "let u7 (x : @T<int>) = x"),
    ("value", "let u8 () = @T"),
    ("call", "let u9 () = @T ()"),
    ("member", "let u10 () = @T.Lf"),
    ("pattern", "let u11 x = match x with @T -> 1 | _ -> 0"),
    ("extension", "let u13 () = @T.StExt"),
    ("call-of-an-int", "let u14 () = @T 1"),
    (
        "case-pattern",
        "let u15 x = match x with @T.T _ -> 1 | _ -> 0",
    ),
    ("nested-type", "let u16 (x : @T.In) = x"),
    ("another-name", "let u17 (x : @List<int>) = x"),
    ("constructed", "let u12 () = new @T ()"),
    // Last, as what it opens is in scope from there on.
    ("open-type", "open type @T"),
];

/// The uses that never find a derived unit, with a name on its own.
const NEVER_THE_UNIT: [&str; 5] = ["value", "call", "pattern", "call-of-an-int", "another-name"];

/// Those with a path.
const NEVER_THE_UNIT_PATHS: [&str; 4] = ["member", "extension", "case-pattern", "nested-type"];

/// The patterns. Each probe has them in a file of their own: `T` in a pattern
/// may be a new variable, and that keeps us from reading any `T` in the file as
/// a constructor.
const PATTERNS: [&str; 2] = ["pattern", "case-pattern"];

fn unit_namespace(shape: Shape, place: Place) -> String {
    format!("UnitFix.{shape:?}In{place:?}")
}

/// The library's source.
pub(crate) fn fixture_source() -> String {
    let mut src = String::from(
        "namespace UnitFix.Base\n\n[<Measure>] type b\n[<Measure>] type c\n[<Measure>] type d = b\n",
    );
    src.push_str(NESTED);
    for shape in Shape::ALL {
        let Some(declaration) = shape.declaration() else {
            continue;
        };
        for place in Place::ALL {
            src.push_str(&format!("\nnamespace {}\n\n", unit_namespace(shape, place)));
            match place {
                Place::Namespace => src.push_str(&format!("{declaration}\n")),
                Place::WithModule => {
                    src.push_str(&format!(
                        "{declaration}\n\n{}\n",
                        Rival::Module.declaration()
                    ));
                }
                Place::Module => src.push_str(&format!("module M =\n    {declaration}\n")),
                Place::AutoOpenModule => {
                    src.push_str(&format!("[<AutoOpen>]\nmodule M =\n    {declaration}\n"));
                }
            }
        }
    }
    for rival in Rival::ALL {
        src.push_str(&format!(
            "\nnamespace UnitFix.Rival{rival:?}\n\n{}\n",
            rival.declaration()
        ));
    }
    src
}

/// A unit in a module, beside a module of its name.
const NESTED: &str = "
namespace UnitFix.Nested

module Outer =
    [<Measure>] type T = UnitFix.Base.b

    module T =
        type In = class end
";

struct Probe {
    shape: Shape,
    place: Place,
    rival: Rival,
    /// Whether the unit's `open` is after the rival's.
    unit_last: bool,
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
            if shape == Shape::Tesla && place != Place::Namespace {
                continue;
            }
            for rival in Rival::ALL {
                for unit_last in [true, false] {
                    if rival == Rival::Nothing && !unit_last {
                        continue;
                    }
                    let mut unit = match shape {
                        Shape::Tesla => {
                            "Microsoft.FSharp.Data.UnitSystems.SI.UnitSymbols".to_string()
                        }
                        _ => unit_namespace(shape, place),
                    };
                    if place == Place::Module {
                        unit.push_str(".M");
                    }
                    let rival_namespace = format!("UnitFix.Rival{rival:?}");
                    let (first, second) = if unit_last {
                        (&rival_namespace, &unit)
                    } else {
                        (&unit, &rival_namespace)
                    };
                    let order = if unit_last { "last" } else { "first" };
                    for patterns in [false, true] {
                        let k = out.len();
                        let mut src = format!("module Probe{k}\n\nopen {first}\nopen {second}\n\n");
                        let mut uses = Vec::new();
                        for (name, text) in USES {
                            if PATTERNS.contains(&name) != patterns {
                                continue;
                            }
                            let at = src.len() + text.find('@').expect("a marked name");
                            let start = TextSize::from(u32::try_from(at).unwrap());
                            let marked = &text[text.find('@').expect("a marked name") + 1..];
                            let end = marked
                                .find(|c: char| !c.is_alphanumeric())
                                .unwrap_or(marked.len());
                            uses.push((name, TextRange::at(start, TextSize::of(&marked[..end]))));
                            src.push_str(&text.replace('@', ""));
                            src.push('\n');
                        }
                        out.push(Probe {
                            shape,
                            place,
                            rival,
                            unit_last,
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

#[test]
fn every_use_of_a_derived_unit_agrees_with_fcs() {
    let probes = probes();
    let fsharp_core = ensure_fsharp_core_dll();
    let fixture = ensure_derived_unit_fixture_built();
    let env = env_of(&[fsharp_core.as_path(), &ensure_system_runtime_dll(), fixture]);
    let rel: Vec<(&str, &str)> = probes
        .iter()
        .map(|p| (p.path.as_str(), p.src.as_str()))
        .collect();
    let (_, written) = fixture_tree("derived_unit_grid", &rel);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json = invoke_fcs_dump_project_with_refs(&refs, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = resolve_project_files(&project(&rel), &env);

    let mut failures = Vec::new();
    let mut answered = 0;
    let mut without_a_unit = HashMap::new();
    let mut with_a_unit = Vec::new();
    for (idx, probe) in probes.iter().enumerate() {
        let uses = fcs
            .iter()
            .find(|f| f.path.file_name() == paths[idx].file_name())
            .unwrap_or_else(|| panic!("no FCS uses for {}", probe.label));
        // At a constructor call FCS records the type and its constructor, and
        // either is a right answer.
        let recorded = |range: TextRange| -> Vec<&NormalisedProjectUse> {
            let at = (usize::from(range.start()), usize::from(range.end()));
            uses.uses
                .iter()
                .filter(|u| (u.start, u.end) == at)
                .collect()
        };
        for &(name, range) in &probe.uses {
            let theirs = recorded(range);
            let shown = || {
                let shown: Vec<String> = theirs.iter().map(|u| render_fcs(Some(u))).collect();
                shown.join(", ")
            };
            let ours = proj
                .file(idx)
                .resolution_at(range)
                .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
            let is_path = NEVER_THE_UNIT_PATHS.contains(&name);
            let never_the_unit = is_path || NEVER_THE_UNIT.contains(&name);
            if probe.shape == Shape::Fundamental && never_the_unit {
                continue;
            }
            if never_the_unit {
                let key = (probe.place, probe.rival, probe.unit_last, name);
                match probe.shape {
                    Shape::Internal => {
                        without_a_unit.insert(key, ours);
                    }
                    _ => with_a_unit.push((key, ours, &probe.label)),
                }
            }
            if matches!(name, "type" | "measure" | "applied" | "argument")
                && !theirs.is_empty()
                && proj.file(idx).resolution_at(range).is_none()
            {
                failures.push(format!(
                    "{} / {name} [SAYS THAT NOTHING HAS THE NAME]\n    FCS:  {}",
                    probe.label,
                    shown()
                ));
            }
            let right = ours.is_some_and(|res| {
                theirs
                    .iter()
                    .any(|u| agrees(&env, &proj, &paths, idx, res, u))
            });
            if right {
                answered += 1;
            } else if probe.place == Place::WithModule && matches!(name, "member" | "extension") {
                // F# reads the path in a module `T` before any type `T`, and we
                // don't always, with a unit or without.
            } else if is_path && theirs.is_empty() {
                // F# rejects the path, as no `T` has such a member, and records
                // nothing. We may name the type.
            } else if let Some(res) = ours {
                failures.push(format!(
                    "{} / {name} [WRONG]\n    FCS:  {}\n    ours: {res:?}",
                    probe.label,
                    shown()
                ));
            } else if probe.shape.visible()
                && matches!(probe.place, Place::Namespace | Place::WithModule)
                && probe.rival == Rival::Nothing
                && matches!(name, "measure" | "type" | "argument" | "typeof")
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
    for (key, ours, label) in with_a_unit {
        let without: Option<Resolution> = without_a_unit[&key];
        // With a module `T`, each namespace has one of its own, so there we
        // compare whether we answer.
        let same = if key.0 == Place::WithModule {
            ours.is_some() == without.is_some()
        } else {
            ours == without
        };
        if !same {
            failures.push(format!(
                "{label} / {} [THE UNIT CHANGES IT]\n    ours: {ours:?}\n    without: {without:?}",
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

/// In a path through a module that holds a unit and a module of one name, F#
/// reads the module, and the unit only where the path ends on the name.
#[test]
fn a_path_goes_through_the_module_beside_a_unit() {
    let src = "module Probe\n\nopen UnitFix.Nested\n\n\
               let a (x : Outer.T.In) = x\n\
               let b (x : float<Outer.T>) = x\n";
    let fixture = ensure_derived_unit_fixture_built();
    let env = env_of(&[
        ensure_fsharp_core_dll().as_path(),
        &ensure_system_runtime_dll(),
        fixture,
    ]);
    let (_, written) = fixture_tree("derived_unit_nested", &[("Probe.fs", src)]);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(&[paths[0].as_path()], &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    assert!(fcs[0].errors.is_empty(), "{:?}", fcs[0].errors);
    let proj = resolve_project_files(&project(&[("Probe.fs", src)]), &env);
    // The last name of each path.
    for (before, name) in [("(x : Outer.T.", "In"), ("float<Outer.", "T")] {
        let start = src.find(before).expect("the path is in the source") + before.len();
        let end = start + name.len();
        let ours = proj
            .file(0)
            .resolution_at(TextRange::new(
                TextSize::from(u32::try_from(start).unwrap()),
                TextSize::from(u32::try_from(end).unwrap()),
            ))
            .unwrap_or_else(|| panic!("nothing recorded for {name}"));
        let theirs: Vec<&NormalisedProjectUse> =
            fcs[0].uses.iter().filter(|u| u.end == end).collect();
        let shown: Vec<String> = theirs.iter().map(|u| render_fcs(Some(u))).collect();
        assert!(
            theirs
                .iter()
                .any(|u| agrees(&env, &proj, &paths, 0, ours, u)),
            "{name}: FCS {shown:?}, ours {ours:?}"
        );
    }
}
