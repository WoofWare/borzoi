//! Names past an `open` of the project's own module that depend on more than the
//! paths that the file's `open`s write (#1981).
//!
//! The generated grids (`own_module_names_grid`, `own_module_contest_grid`) have only
//! scopes that a file opens by their paths. Each case here has some other way for F#
//! to have something in scope, something that F# finds only from certain places, or a
//! declaration of the project that the walk doesn't see. They have the grids' library,
//! and `Guarded` of the C# fixture.

use std::path::{Path, PathBuf};

use crate::common::{
    ensure_assembly_fixture_built, ensure_fsharp_core_dll, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::own_module_names_grid::{Extent, commits, fold, library, names};
use crate::unmodelled_contributor_grid::env_of;
use borzoi_sema::AssemblyEnv;

/// What the grids' library holds for these tests.
pub(crate) const LIBRARY: &str = "\
namespace global

[<AutoOpen>]
module ContestLender =
    module LentByTheRoot =
        module Held =
            module String =
                let length = 1

namespace Contest.Everywhere.LentByAttribute.Held

module String =
    let length = 1

namespace Control

type Async<'a>() = class end

namespace Contest.BesideCore

type Var() = class end

type SpecialFolder =
    | Desktop = 1

module Shown =
    type InShown() = class end

namespace Contest

module internal HiddenHeld =
    module String =
        let length = 1

namespace Guarded

module Shown =
    type InShown() = class end

namespace Contest.Lower

module lower =
    let next = 1

type lowered(x: int) =
    member _.X = x

namespace System

type internal Version() = class end

namespace Contest.Bases

module Held =
    type Base() =
        static member internal Lf = 1

type Hd() =
    inherit Held.Base()

type Hd<'a>() =
    static member Lf = 2

namespace Contest.Alike.Twin

module Hd =
    let Lf = 1

namespace Contest.Alike.TwinModule

type Hd() =
    static member Lf = 2

namespace Contest.WithUnit

type Anchor() = class end

[<MeasureAnnotatedAbbreviation>]
type Environment<[<Measure>] 'u> = System.DateTime

namespace Contest.WithFields

type Hd =
    | Lf of int
    | Spare

namespace Contest.Lending

type Holder =
    static member Uri(x: string) = x

namespace Partly

type Anchor() = class end

namespace Microsoft.FSharp.Collections

type InCollections() = class end

module HeldInCollections =
    let next = 1

namespace Microsoft.FSharp.Collections.Partly

type InPartly() = class end

type UnionInPartly =
    | Held
    | Spare

module HeldInPartly =
    let next = 1

namespace Contest.BesideExtension

module Hd =
    type System.String with
        [<CompiledName(\"Lf\")>]
        member s.InLf(x: int) = x

    let Lf (s: string) (x: string) = s
    let Beside = 1
";

/// The project's module that each probe opens.
const LIB: (&str, &str) = (
    "Lib.fs",
    "namespace Mine\n\nmodule Lib =\n    let libAnchor = 1\n",
);

/// What F# reads at a name, by its full name; and whether what the walk answers there is
/// that, `None` where it answers nothing.
type Reading = (Option<String>, Option<bool>);

/// The [`Reading`] at each `used` of the file `probe`, which comes after the project's
/// module `Mine.Lib`.
fn readings(probe: &str, used: &str, env: &AssemblyEnv, refs: &[&Path]) -> Vec<Reading> {
    readings_in(&[LIB, ("Probe.fs", probe)], used, env, refs)
}

/// The [`Reading`] at each `used` of the last of a project's `files`, which are names and
/// texts.
fn readings_in(
    files: &[(&str, &str)],
    used: &str,
    env: &AssemblyEnv,
    refs: &[&Path],
) -> Vec<Reading> {
    let (_, written) = fixture_tree("own_module_cases", files);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(
        &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        refs,
    );
    let fcs = parse_fcs_uses_project(&json, &written);
    let of_probe = fcs.last().expect("a project has a file");
    let (_, probe) = files.last().expect("a project has a file");
    let files = files.iter();
    let files: Vec<(String, String)> = files
        .map(|(name, source)| (name.to_string(), source.to_string()))
        .collect();
    let proj = fold(&files, env);
    let ours = commits(&proj, files.len() - 1, 0);
    let ends = probe.match_indices(used).map(|(at, _)| at + used.len());
    ends.map(|end| {
        let theirs = of_probe.uses.iter().find(|u| u.end == end);
        let answer = ours
            .iter()
            .find(|(range, _)| usize::from(range.end()) == end)
            .map(|&(_, res)| theirs.is_some_and(|u| names(env, &proj, &paths, res, u)));
        (theirs.and_then(|u| u.full_name.clone()), answer)
    })
    .collect()
}

/// F# opens more than what is at the path that a file writes, or its own namespace's:
/// what an `[<AutoOpen>]` module of the root or an `[<assembly: AutoOpen>]` namespace
/// holds under that path, or something an earlier `open` names; at the root what is in
/// `Microsoft`; and in a `rec` block a module that comes after the `open`. Each row has
/// one of these, or two libraries' things at one path, and F# reads the used name there
/// or records it otherwise than the walk. And without it, as the row's replacement has
/// it, both read the same.
#[test]
fn what_a_path_does_not_say_is_open_withholds_a_name() {
    let library = library(Extent::Selection);
    let guarded = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
        guarded,
    ]);
    let length = "String.length";
    let core_length = "Microsoft.FSharp.Core.String.length";
    let rows = [
        (
            "module LentByTheRoot.Held.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "ContestLender.LentByTheRoot.Held.String.length",
            ("LentByTheRoot", "Kept"),
            core_length,
        ),
        (
            "module LentByAttribute.Held.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "Contest.Everywhere.LentByAttribute.Held.String.length",
            (".Held", ".Kept"),
            core_length,
        ),
        (
            "module Probe\n\nopen LentByTheRoot.Held\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "ContestLender.LentByTheRoot.Held.String.length",
            ("open LentByTheRoot.Held\n", ""),
            core_length,
        ),
        (
            "module Probe\n\nopen LentByAttribute.Held\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "Contest.Everywhere.LentByAttribute.Held.String.length",
            ("open LentByAttribute.Held\n", ""),
            core_length,
        ),
        (
            "module Probe\n\nopen Contest.BesideCore\nopen global.FSharp.Quotations\nopen Mine.Lib\n\n\
             let use1 (x : Var) = x\n",
            "Var",
            "Microsoft.FSharp.Quotations.Var",
            ("open global.FSharp.Quotations\n", ""),
            "Contest.BesideCore.Var",
        ),
        // What an earlier `open` holds, and only the library's friends see.
        (
            "module Probe\n\nopen Contest\nopen HiddenHeld\nopen Mine.Lib\n\nlet use1 () = String.length\n",
            length,
            "Contest.HiddenHeld.String.length",
            ("open HiddenHeld\n", ""),
            core_length,
        ),
        // One `open` of two namespaces: the library's and FSharp.Core's.
        (
            "module Probe\n\nopen Control\nopen Mine.Lib\n\nlet use1 (x : Async<int>) = x\n",
            "Async",
            "Control.Async",
            ("open Control\n", ""),
            "Microsoft.FSharp.Control.Async",
        ),
        // A type that another holds, or inherits, and an `open type` brings.
        (
            "module Probe\n\nopen type Guarded.Outer\nopen Mine.Lib\n\nlet use1 () = InRoot.Lf\n",
            "InRoot.Lf",
            "Guarded.Outer.InRoot.Lf",
            ("open type Guarded.Outer\n", ""),
            "InRoot.Lf",
        ),
        (
            "module Probe\n\nopen type Guarded.Heir\nopen Mine.Lib\n\nlet use1 () = InRoot.Lf\n",
            "InRoot.Lf",
            "Guarded.Outer.InRoot.Lf",
            ("open type Guarded.Heir\n", ""),
            "InRoot.Lf",
        ),
        (
            "module Probe\n\nopen Contest.BesideCore\nopen type System.Environment\nopen Mine.Lib\n\n\
             let use1 (x : SpecialFolder) = x\n",
            "SpecialFolder",
            "System.Environment.SpecialFolder",
            ("open type System.Environment\n", ""),
            "Contest.BesideCore.SpecialFolder",
        ),
    ];
    for (probe, used, reads, (what, instead), then_reads) in rows {
        let read = |probe: &str| readings(probe, used, &env, &[library, guarded]);
        assert_eq!(read(probe), [(Some(reads.to_string()), None)], "{probe}");
        assert_eq!(probe.matches(what).count(), 1, "{what:?} in {probe}");
        let without = probe.replace(what, instead);
        let expected = [(Some(then_reads.to_string()), Some(true))];
        assert_eq!(read(&without), expected, "{without}");
    }
}

/// The [`Reading`] at each `used` of the last file of `project`, which is `--- ` and each
/// file's name, and then its text. The module `Mine.Lib` comes before the last.
fn readings_of(project: &str, used: &str, env: &AssemblyEnv, refs: &[&Path]) -> Vec<Reading> {
    let files = project.split("--- ").skip(1);
    let mut files: Vec<(&str, &str)> = files
        .map(|file| file.split_once('\n').expect("a name and a text"))
        .collect();
    files.insert(files.len() - 1, LIB);
    readings_in(&files, used, env, refs)
}

/// A project ([`readings_of`]) whose last file uses a name past its `open` of `Mine.Lib`.
struct Unseen {
    project: &'static str,
    /// Where the last file uses the name.
    used: &'static str,
    /// What F# reads there. It is the project's, or comes from a namespace that the last file
    /// doesn't name.
    reads: &'static str,
    /// A text of the project, and another to put in its place.
    replacing: (&'static str, &'static str),
    /// What F# then reads there, which is the library's.
    then_reads: &'static str,
}

const UNSEEN: [Unseen; 15] = [
    // A module of the root lends these to the namespace `System`, and the probe is in that.
    Unseen {
        project: "--- Other.fs\n[<AutoOpen>]\nmodule Prelude\n\nmodule System =\n    \
         type Cases = Uri of string\n\
         --- Probe.fs\nmodule System.Probe\n\nopen Mine.Lib\n\nlet use1 () = Uri \"x\"\n",
        used: "Uri",
        reads: "Prelude.System.Cases.Uri",
        replacing: ("Uri of", "Kept of"),
        then_reads: "System.Uri",
    },
    Unseen {
        project: "--- Other.fs\n[<AutoOpen>]\nmodule Prelude\n\nmodule System =\n    \
         type Cases = Uri\n\
         --- Probe.fs\nmodule System.Probe\n\nopen Mine.Lib\n\nlet use1 () = Uri \"x\"\n",
        used: "Uri",
        reads: "Prelude.System.Cases.Uri",
        replacing: ("Cases = Uri", "Cases = int"),
        then_reads: "System.Uri",
    },
    Unseen {
        project: "--- Other.fs\n[<AutoOpen>]\nmodule Prelude\n\nmodule System =\n    \
         type [<AutoOpen>] Statics =\n        static member Uri (x: string) = x\n\
         --- Probe.fs\nmodule System.Probe\n\nopen Mine.Lib\n\nlet use1 () = Uri \"x\"\n",
        used: "Uri",
        reads: "Prelude.System.Statics.Uri",
        replacing: ("type [<AutoOpen>]", "type"),
        then_reads: "System.Uri",
    },
    Unseen {
        project: "--- Other.fs\n[<AutoOpen>]\nmodule Prelude\n\nmodule System =\n    \
         exception [<AutoOpen>] Failed of int with\n        \
         static member Uri (x: string) = x\n\
         --- Probe.fs\nmodule System.Probe\n\nopen Mine.Lib\n\nlet use1 () = Uri \"x\"\n",
        used: "Uri",
        reads: "Prelude.System.Failed.Uri",
        replacing: ("exception [<AutoOpen>]", "exception"),
        then_reads: "System.Uri",
    },
    // That type can stand for a library's.
    Unseen {
        project: "--- Other.fs\n[<AutoOpen>]\nmodule Prelude\n\nmodule System =\n    \
         type [<AutoOpen>] Statics = Contest.Lending.Holder\n\
         --- Probe.fs\nmodule System.Probe\n\nopen Mine.Lib\n\nlet use1 () = Uri \"x\"\n",
        used: "Uri",
        reads: "Contest.Lending.Holder.Uri",
        replacing: ("type [<AutoOpen>]", "type"),
        then_reads: "System.Uri",
    },
    // A file without a header is a module of the file's name.
    Unseen {
        project: "--- Own.String.fsx\nlet length = 1\n\
         --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("Own.String", "Own.Kept"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
    Unseen {
        project: "--- Own.String.fsx\nlet length = 1\n\
         --- Probe.fs\nmodule Probe\n\nopen Own\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("Own.String", "Own.Kept"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
    Unseen {
        project: "--- Own.Option.Some.fsx\nlet Deep = 1\n\
         --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\nlet use1 () = Option.Some.Deep\n",
        used: "Option.Some",
        reads: "Own.Option.Some",
        replacing: ("Own.Option", "Own.Kept"),
        then_reads: "Microsoft.FSharp.Core.Option<_>.Some",
    },
    // So the probe is in the namespace that the name gives.
    Unseen {
        project: "--- System.Probe.fsx\nopen Mine.Lib\n\nlet use1 (x: Lazy<int>) = x\n",
        used: "Lazy",
        reads: "System.Lazy",
        replacing: ("System.Probe", "Probe"),
        then_reads: "Microsoft.FSharp.Control.Lazy",
    },
    Unseen {
        project: "--- Other.fs\nmodule Own.String\n\nlet length = 1\n\
         --- Own.Probe.fsx\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("Own.Probe", "Probe"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
    // Only a signature declares these. F# reports that the implementation lacks them, and
    // later files read them.
    Unseen {
        project: "--- Other.fsi\nnamespace Own\n\ntype DateTime = { UtcNow: int }\n\
         --- Other.fs\nnamespace Own\n\
         --- Probe.fs\nmodule Probe\n\nopen System\nopen Own\nopen Mine.Lib\n\n\
         let use1 (x: DateTime) = x\n",
        used: "DateTime",
        reads: "Own.DateTime",
        replacing: ("type DateTime", "type Kept"),
        then_reads: "System.DateTime",
    },
    Unseen {
        project: "--- Other.fsi\nnamespace Own\n\nmodule String =\n    val length: int\n\
         --- Other.fs\nnamespace Own\n\
         --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("module String", "module Kept"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
    Unseen {
        project: "--- Other.fsi\nnamespace Own.String\n\ntype length =\n    new: unit -> length\n\
         --- Other.fs\nnamespace Own\n\
         --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("Own.String", "Own.Kept"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
    Unseen {
        project: "--- Other.fsi\nmodule Own.String\n\nval length: int\n\
         --- Other.fs\nmodule Own.String\n\
         --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("Own.String", "Own.Kept"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
    Unseen {
        project: "--- Own.String.fsi\nval length: int\n\
         --- Own.String.fs\n\
         --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\nlet use1 () = String.length\n",
        used: "String.length",
        reads: "Own.String.length",
        replacing: ("Own.String", "Own.Kept"),
        then_reads: "Microsoft.FSharp.Core.String.length",
    },
];

/// The project may declare something that the walk doesn't see, or not where it sees it. A
/// name that F# reads there gets no answer ([`UNSEEN`]).
#[test]
fn what_the_walk_does_not_see_of_the_project_withholds_a_name() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let mut failures = Vec::new();
    for row in UNSEEN {
        let Unseen {
            project,
            used,
            reads,
            replacing: (what, instead),
            then_reads,
        } = row;
        assert!(project.contains(what), "{what:?} is not in\n{project}");
        let without = project.replace(what, instead);
        for (project, reads, answer) in [(project, reads, None), (&without, then_reads, Some(true))]
        {
            let found = readings_of(project, used, &env, &[library]);
            if found != [(Some(reads.to_string()), answer)] {
                failures.push(format!(
                    "{found:?}, not {reads} and {answer:?}, in\n{project}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// An `[<AutoOpen>]` type of the project's can abbreviate a library's class, or inherit from
/// one. The classes in that class are then in scope as constructors, but F# takes none of
/// them for a type or for the front of a path. So only a constructor gets no answer. Here an
/// auto-opened module lends the type to the file's own namespace.
#[test]
fn a_class_that_an_auto_opened_type_lends_withholds_a_constructor_alone() {
    let library = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    for lender in [
        "Statics = Guarded.Outer",
        "Statics() =\n        inherit Guarded.Outer()",
    ] {
        let project = format!(
            "--- Other.fs\n[<AutoOpen>]\nmodule Prelude\n\nmodule Own =\n    \
             type [<AutoOpen>] {lender}\n\
             --- Probe.fs\nmodule Own.Probe\n\nopen Mine.Lib\n\n\
             let use1 () = InRoot ()\nlet use2 (x: InRoot) = x\nlet use3 () = InRoot.Lf\n"
        );
        for (used, reads, answer) in [
            ("use1 () = InRoot", "Guarded.Outer.InRoot", None),
            ("x: InRoot", "InRoot", Some(true)),
            ("use3 () = InRoot", "InRoot", Some(true)),
        ] {
            let read = readings_of(&project, used, &env, &[library]);
            assert_eq!(
                read,
                [(Some(reads.to_string()), answer)],
                "{used}, with {lender}"
            );
        }
    }
}

/// The walk may not know of a project's value that is in scope, and there is a list only
/// of those in upper case. So neither a path that begins in lower case gets an answer, nor
/// such a name of a class that is used as a function. Here an auto-opened module lends the
/// values to the file's own namespace, and the library has a module and a class of the names.
#[test]
fn a_name_in_lower_case_is_not_answered() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let project = "\
--- Other.fs
[<AutoOpen>]
module Prelude

module Contest =
    module Lower =
        let lower = {| next = 1 |}
        let lowered (x: int) = x
--- Probe.fs
module Contest.Lower.Probe

open Mine.Lib

let use1 () = lower.next
let use2 () = lowered 1
";
    for (used, name) in [
        ("use1 () = lower", "lower"),
        ("use2 () = lowered", "lowered"),
    ] {
        let value = Some(format!("Prelude.Contest.Lower.{name}"));
        let read = readings_of(project, used, &env, &[library]);
        assert_eq!(read, [(value, None)], "{used}");
    }
}

/// A path that goes on through a class in a class is answered up to the member, if F# can only
/// read each of its names in one way. If it ends at such a class, what it means depends on the
/// class's constructors, so then nothing of it is answered. The walk follows such a path only
/// from the global namespace.
#[test]
fn a_path_through_a_nested_class_is_answered_up_to_its_member() {
    let library = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let read = |uses: &str, used: &str| {
        let probe = format!("module Probe\n\nopen Mine.Lib\n\n{uses}\n");
        let [first] = &readings(&probe, used, &env, &[library])[..] else {
            panic!("{used:?} is not once in {probe}");
        };
        first.clone()
    };
    for (used, reads, is_answered) in [
        ("RootHd.Mode.Lf", Some("RootHd.Mode.Lf"), true),
        ("RootHd.Static.Lf", Some("RootHd.Static.Lf"), true),
        // There is a class with a type parameter by this name too.
        ("RootHd.Lf.Th", Some("RootHd.Lf.Th"), false),
        (
            "RootHd.Lf<int>.Th",
            Some("RootHd.Lf<Microsoft.FSharp.Core.int>.Th"),
            false,
        ),
        ("RootHd.Lf<int> ()", None, false),
        ("RootHd.Static", None, false),
        ("RootHd.Refused.Lf", None, false),
        // F# passes over what it can't construct, or can't see.
        ("RootRenewed.Lf ()", Some("RootBaseOfRenewed.Lf"), false),
        ("RootPrivate.Lf", Some("RootBaseOfPrivate.Lf"), false),
        // Only the class with a type parameter has one of these.
        ("RootGn.Mode.Lf", Some("RootGn`1.Mode<'a>.Lf"), false),
    ] {
        let path = used.trim_end_matches(" ()");
        let reads = reads.map(str::to_string);
        let expected = (reads, is_answered.then_some(true));
        assert_eq!(
            read(&format!("let use1 () = {used}"), path),
            expected,
            "{used}"
        );
    }
    let in_an_heir = "type Heir() =\n    inherit RootHd.Overloaded()\n    \
                      member _.Inside : string = RootHd.Overloaded.Lf \"\"";
    let protected = Some("RootHd.Overloaded.Lf".to_string());
    assert_eq!(read(in_an_heir, "RootHd.Overloaded.Lf"), (protected, None));
}

/// Two more ways in which another thing than the walk finds may be meant: a hidden member that
/// a type inherits from one in a module, and a namespace whose path is like another's but for
/// the `Module` at its end.
#[test]
fn the_walk_does_not_answer_with_what_was_not_proved() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    for (namespace, reads) in [
        ("Contest.Bases", "Contest.Bases.Held.Base.Lf"),
        ("Contest.Alike.TwinModule", "Contest.Alike.TwinModule.Hd.Lf"),
    ] {
        let probe =
            format!("module Probe\n\nopen {namespace}\nopen Mine.Lib\n\nlet use1 () = Hd.Lf\n");
        let read = readings(&probe, "Hd.Lf", &env, &[library]);
        assert_eq!(read, [(Some(reads.to_string()), None)], "{probe}");
    }
}

/// In the metadata, a union's case that has fields is a class inside the union's. The path to it
/// still names the case.
#[test]
fn a_case_with_fields_is_answered_as_a_case() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let probe = "module Probe\n\nopen Contest.WithFields\nopen Mine.Lib\n\n\
                 let use1 () = Hd.Lf 1\n";
    let case = Some("Contest.WithFields.Hd.Lf".to_string());
    let read = readings(probe, "Hd.Lf", &env, &[library]);
    assert_eq!(read, [(case, Some(true))]);
}

/// In the metadata, a function can share its name with an extension member of the same module,
/// which F# calls something else. Then the function gets no answer, but what is beside it does.
/// (F# lets no other value of the module have the function's name in the metadata.)
#[test]
fn a_function_with_an_extensions_name_in_the_metadata_withholds_itself_alone() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let probe = "module Probe\n\nopen Contest.BesideExtension\nopen Mine.Lib\n\n\
                 let use1 () = Hd.Lf \"\" \"\"\nlet use2 () = Hd.Beside\n";
    for (used, answer) in [("Hd.Lf", None), ("Hd.Beside", Some(true))] {
        let value = Some(format!("Contest.BesideExtension.{used}"));
        let read = readings(probe, used, &env, &[library]);
        assert_eq!(read, [(value, answer)], "{used}");
    }
}

/// `type W = X` abbreviates the type `X`, or declares a case of that name where there
/// is no such type, and the walk may not know which (#2143). A case does not head a
/// path, so where there may be none F# may read the value that stands before it.
#[test]
fn an_abbreviation_that_may_be_a_case_withholds_the_value_before_it() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let probe = "module Probe\n\nopen Contest.TypeStaticProperty\nopen Mine.Lib\n\n\
                 let Hd = {| Lf = 1 |}\n\n[<AutoOpen>]\nmodule rec Block =\n    type W = Hd\n\n\
                 let use1 () = Hd.Lf\n";
    let read = |probe: &str| readings(probe, "() = Hd", &env, &[library]);
    let value = || Some("Probe.Hd".to_string());
    assert_eq!(read(probe), [(value(), None)]);
    let abbreviates_another = probe.replace("type W = Hd", "type W = int");
    assert_eq!(read(&abbreviates_another), [(value(), Some(true))]);
}

/// F# has the namespace `Microsoft.FSharp.Collections` open in every file, but only what
/// FSharp.Core declares there, and the walk has all of it open. Two kinds of file could
/// seem to open the rest. An `open` can write the end of the path of another library's
/// namespace in it, which F# doesn't look for there. And a file can be in a namespace of the
/// same name but for the `Module` at its end, which the list of names takes for that one.
#[test]
fn a_namespace_that_fsharp_does_not_open_answers_nothing() {
    let library = library(Extent::Selection);
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let collections = "Microsoft.FSharp.Collections";
    let partly = format!("{collections}.Partly");
    let in_partly = ["InPartly", "HeldInPartly.next", "UnionInPartly.Held"];
    let in_collections = ["InCollections", "HeldInCollections.next"];
    for (header, opened, namespace, names, is_open) in [
        ("Probe", "Partly", &partly[..], &in_partly[..], false),
        ("Probe", &partly, &partly, &in_partly, true),
        (
            "Microsoft.FSharp.CollectionsModule.Probe",
            "System",
            collections,
            &in_collections,
            false,
        ),
        (
            "Microsoft.FSharp.Collections.Probe",
            "System",
            collections,
            &in_collections,
            true,
        ),
        ("Probe", collections, collections, &in_collections, true),
    ] {
        for name in names {
            let declared = match name.contains('.') {
                true => format!("use1 () = {name}"),
                false => format!("use1 (x: {name}) = x"),
            };
            let probe =
                format!("module {header}\n\nopen {opened}\nopen Mine.Lib\n\nlet {declared}\n");
            let reads = is_open.then(|| format!("{namespace}.{name}"));
            let read = readings(&probe, &format!(" {name}"), &env, &[library]);
            assert_eq!(read, [(reads, is_open.then_some(true))], "{probe}");
        }
    }
}

/// Two references can declare a type of one name in one namespace, and F# reads the later
/// one's if the project can use it. The library's `System.Version` is internal, and it is a
/// friend of this project's.
#[test]
fn a_type_that_two_references_declare_in_one_place_withholds_itself() {
    let library = library(Extent::Selection);
    let (core, runtime) = (ensure_fsharp_core_dll(), ensure_system_runtime_dll());
    let probe = "module Probe\n\nopen System\nopen Mine.Lib\n\nlet use1 (x : Version) = x\n";
    let read = |env: &AssemblyEnv, refs: &[&Path]| readings(probe, "Version", env, refs);
    let version = || Some("System.Version".to_string());
    let with_the_library = env_of(&[&core, &runtime, library]);
    assert_eq!(read(&with_the_library, &[library]), [(version(), None)]);
    let without = env_of(&[&core, &runtime]);
    assert_eq!(read(&without, &[]), [(version(), Some(true))]);
}

/// F# reads a protected member in a class derived from the one that holds it, and
/// passes over it anywhere else. Which of the two a use is in is not asked, so past
/// an opened module the member withholds another class's of its name in both.
#[test]
fn a_protected_member_withholds_its_namesake() {
    let library = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let shown = "open Guarded.Shown\n";
    let kept = "open Guarded.Kept\n";
    for (opens, derived_reads, is_answered) in [
        (shown.to_string(), "Guarded.Shown.Hd.Lf", true),
        (format!("{shown}{kept}"), "Guarded.Kept.Hd.Lf", false),
        (format!("{kept}{shown}"), "Guarded.Shown.Hd.Lf", false),
    ] {
        let probe = format!(
            "module Probe\n\n{opens}open Mine.Lib\n\ntype Derived() =\n    \
             inherit Guarded.Kept.Hd()\n    member _.Inside = Hd.Lf\n\n\
             let outside () = Hd.Lf\n"
        );
        let expected = [derived_reads, "Guarded.Shown.Hd.Lf"]
            .map(|reads| (Some(reads.to_string()), is_answered.then_some(true)));
        let read = readings(&probe, "Hd.Lf", &env, &[library]);
        assert_eq!(read, expected, "past {opens:?}");
    }
}

/// Two classes of one name in one namespace, which F# tells apart by their type
/// parameters, those with fewest first. Past an opened module neither is answered for,
/// where the first may have the name that the second shows: as a protected member, its
/// own or inherited, or as the accessor of a property. Nor is one class with a public and
/// a protected member of the name, or with a method of an accessor's name beside the
/// accessor.
#[test]
fn a_class_that_may_have_the_name_withholds_what_shows_it() {
    let library = ensure_assembly_fixture_built();
    let env = env_of(&[
        &ensure_fsharp_core_dll(),
        &ensure_system_runtime_dll(),
        library,
    ]);
    let derived = "type Derived() =\n    inherit Hd()\n    member _.Inside = Hd.Lf\n";
    for (namespace, uses, used, reads) in [
        ("Together", derived, "Hd.Lf", "Guarded.Together.Hd.Lf"),
        (
            "TogetherInherited",
            derived,
            "Hd.Lf",
            "Guarded.TogetherInherited.BaseOfHd.Lf",
        ),
        (
            "Overloaded",
            "type Derived() =\n    inherit Hd()\n    member _.Inside : string = Hd.Lf \"\"\n",
            "Hd.Lf",
            "Guarded.Overloaded.Hd.Lf",
        ),
        (
            "TogetherAccessed",
            "let use1 () = Hd.get_Lf ()\n",
            "Hd.get_Lf",
            "Guarded.TogetherAccessed.Hd.get_Lf",
        ),
        (
            "Accessed",
            "let use1 () = Hd.get_Lf ()\n",
            "Hd.get_Lf",
            "Guarded.Accessed.Hd.get_Lf",
        ),
        (
            "AccessedInherited",
            "let use1 () = Hd.add_Lf null\n",
            "Hd.add_Lf",
            "Guarded.AccessedInherited.BaseOfHd.add_Lf",
        ),
    ] {
        let probe = format!("module Probe\n\nopen Guarded.{namespace}\nopen Mine.Lib\n\n{uses}");
        let read = readings(&probe, used, &env, &[library]);
        assert_eq!(read, [(Some(reads.to_string()), None)], "{probe}");
    }
}
