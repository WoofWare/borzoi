//! How many parameters a library's active pattern takes, compared with F#.
//!
//! F# goes by the pattern's type. `let (|Above|_|) (p: int) = above p` writes
//! one argument and its type takes two, so in `Above a r` F# reads `a` as a
//! parameter and `r` as a new name for the result.
//!
//! - [`the_reader_counts_what_each_pattern_takes`] compares the count that the
//!   assembly reader gives with the one F# gives, for every value of every
//!   module.
//! - [`a_use_splits_its_arguments_as_fsharp_does`] crosses the ways to define a
//!   pattern ([`definitions`]) with the ways to reach it ([`Route`]) and the
//!   numbers of arguments F# allows. Each name in the pattern is also the name
//!   of a value outside it, so reading a parameter as a new name, or a new name
//!   as a parameter, gives a wrong answer that the grid sees.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_assembly::{
    Access, Augmentation, Ecma335Assembly, EcmaView, Entity, EntityKind, Member,
};
use borzoi_sema::AssemblyEnv;

use crate::common::use_grade::{
    FcsVerdict, FileBuilder, OurVerdict, Site, grade_project_with_refs, is_wrong,
};
use crate::common::{
    ensure_fsharp_core_dll, ensure_library_active_patterns_built,
    ensure_library_active_patterns_sibling_built, fixture_file, fsharp_core_bytes,
    try_fcs_library_members,
};

/// An active pattern the library defines.
struct Definition {
    /// What makes it different from the others, unique in the grid.
    tag: String,
    /// Its declaration, with `@` for the name of its case.
    source: String,
    /// The values that a use passes for its parameters, by name.
    parameters: Vec<&'static str>,
    /// How many arguments each use gives the case.
    counts: Vec<usize>,
}

/// Values of the types that parameters have here, defined in every file that
/// uses the library.
const INTS: [&str; 3] = ["a", "b", "c"];

/// The abbreviations that the definitions use.
const ABBREVIATIONS: &str = "\
type One = int -> int option
type Two = int -> One
type Generic<'a> = 'a -> int option
type [<Measure>] m
type Measured<[<Measure>] 'u> = int<'u> -> int option
type Result = int option
";

/// `takes` arrows that end in `last`.
fn arrows(takes: usize, last: &str) -> String {
    let mut ty = last.to_string();
    for _ in 0..takes {
        ty = format!("int -> {ty}");
    }
    ty
}

fn definitions() -> Vec<Definition> {
    let mut all = Vec::new();
    let mut add = |tag: String, source: String, parameters: &[&'static str], omit: bool| {
        let p = parameters.len();
        let mut counts = vec![p + 1];
        // A result that is `unit` may be left out.
        if omit {
            counts.push(p);
        }
        all.push(Definition {
            tag,
            source,
            parameters: parameters.to_vec(),
            counts,
        });
    };
    // How many arguments the definition writes, how many more its type takes,
    // and what it hands back.
    for (what, ty, result, omit) in [
        ("int", "int option", "Some 1", false),
        ("unit", "unit option", "Some ()", true),
        ("function", "(int -> int) option", "Some id", false),
    ] {
        for written in 0..=3usize {
            for more in 0..=2usize {
                let takes = written + more;
                if takes == 0 || takes > 4 {
                    continue;
                }
                let args: String = (0..written).map(|i| format!(" (x{i}: int)")).collect();
                let lambda = format!("fun{} -> {result}", " _".repeat(more));
                // F# takes the arguments of a lambda for ones that the
                // definition writes, so only a body that works the function
                // out leaves them to the type.
                let bodies: &[(&str, String)] = if more == 0 {
                    &[("", result.to_string())]
                } else {
                    &[
                        ("/lambda", lambda.clone()),
                        ("/call", format!("id ({lambda})")),
                    ]
                };
                for (body_tag, body) in bodies {
                    add(
                        format!("{what}/writes{written}/more{more}{body_tag}"),
                        format!(
                            "let (|@|_|){args} : {} = {body}",
                            if more == 0 {
                                ty.to_string()
                            } else {
                                format!("({})", arrows(more, ty))
                            }
                        ),
                        &INTS[..takes - 1],
                        omit,
                    );
                }
            }
        }
    }
    let mut one = |tag: &str, source: &str, parameters: &[&'static str], omit: bool| {
        add(tag.to_string(), source.to_string(), parameters, omit);
    };
    one(
        "function-keyword",
        "let (|@|_|) (p: int) = function (n: int) when n > p -> Some n | _ -> None",
        &["a"],
        false,
    );
    one(
        "inferred",
        "let (|@|_|) (p: int) = id (fun q (n: int) -> if n > p + q then Some n else None)",
        &["a", "b"],
        false,
    );
    one(
        "abbreviation/One",
        "let (|@|_|) (p: int) : One = id (fun n -> Some (n + p))",
        &["a"],
        false,
    );
    one(
        "abbreviation/Two",
        "let (|@|_|) (p: int) : Two = id (fun q n -> Some (n + p + q))",
        &["a", "b"],
        false,
    );
    one(
        "abbreviation/value",
        "let (|@|_|) : Two = id (fun q n -> Some (n + q))",
        &["a"],
        false,
    );
    one(
        "abbreviation/generic",
        "let (|@|_|) (p: int) : Generic<int> = id (fun n -> Some (n + p))",
        &["a"],
        false,
    );
    one(
        "abbreviation/result",
        "let (|@|_|) (p: int) (n: int) : Result = Some (n + p)",
        &["a"],
        false,
    );
    one(
        "tupled",
        "let (|@|_|) (p: int, q: int) (n: int) = Some (n + p + q)",
        &["pair"],
        false,
    );
    one(
        "tupled/more",
        "let (|@|_|) (p: int, q: int) = id (fun (n: int) -> Some (n + p + q))",
        &["pair"],
        false,
    );
    one(
        "unit-parameter",
        "let (|@|_|) () (n: int) = Some n",
        &["nothing"],
        false,
    );
    one(
        "unit-parameter/more",
        "let (|@|_|) () = id (fun (n: int) -> Some n)",
        &["nothing"],
        false,
    );
    one(
        "struct",
        "[<return: Struct>]\nlet (|@|_|) (p: int) (n: int) = ValueSome (n + p)",
        &["a"],
        false,
    );
    one(
        "struct/more",
        "[<return: Struct>]\nlet (|@|_|) (p: int) : int -> int voption = id (fun n -> ValueSome (n + p))",
        &["a"],
        false,
    );
    one(
        "generic",
        "let (|@|_|) (p: 'a) (n: 'b) = Some (p, n)",
        &["a"],
        false,
    );
    one(
        "generic/more",
        "let (|@|_|) (p: 'a) : 'b -> ('a * 'b) option = id (fun n -> Some (p, n))",
        &["a"],
        false,
    );
    one(
        "inline/more",
        "let inline (|@|_|) p = id (fun n -> Some (p + n + 1))",
        &["a"],
        false,
    );
    one(
        "function-parameter",
        "let (|@|_|) (f: int -> int) : int -> int option = id (fun n -> Some (f n))",
        &["f"],
        false,
    );
    one(
        "renamed/more",
        "[<CompiledName(\"Renamed@\")>]\nlet (|@|_|) (p: int) : int -> int option = id (fun n -> Some (n + p))",
        &["a"],
        false,
    );
    one(
        "total",
        "let (|@|) (p: int) (n: int) = n + p",
        &["a"],
        false,
    );
    one(
        "total/more",
        "let (|@|) (p: int) = id (fun (n: int) -> n + p)",
        &["a"],
        false,
    );
    one(
        "total/value",
        "let (|@|) : int -> int -> int = id (fun p n -> n + p)",
        &["a"],
        false,
    );
    one(
        "FSharpFunc",
        "let (|@|_|) (p: int) : FSharpFunc<int, int option> = id (fun n -> Some (n + p))",
        &["a"],
        false,
    );
    // Without its last argument, a total pattern gives back a function.
    all.push(Definition {
        tag: "total/given-fewer".into(),
        source: "let (|@|) (p: int) (n: int) = n + p".into(),
        parameters: vec![],
        counts: vec![1],
    });
    // A partial pattern that gives back a `bool` has no result to name.
    all.push(Definition {
        tag: "bool/more".into(),
        source: "let (|@|_|) (p: int) = id (fun (n: int) -> n > p)".into(),
        parameters: vec!["a"],
        counts: vec![1],
    });
    all.push(Definition {
        tag: "bool".into(),
        source: "let (|@|_|) (p: int) (n: int) = n > p".into(),
        parameters: vec!["a"],
        counts: vec![1],
    });
    all
}

/// Attributes that a pattern can have, with a name for each, and whether F#
/// rejects a use of what has it.
const ATTRIBUTES: [(&str, &str, bool); 7] = [
    ("Old", "System.Obsolete(\"old\")", false),
    ("Gone", "System.Obsolete(\"gone\", true)", true),
    ("Noted", "CompilerMessage(\"note\", 12345)", false),
    (
        "Barred",
        "CompilerMessage(\"no\", 12345, IsError = true)",
        true,
    ),
    ("Trial", "Experimental(\"new\")", false),
    ("Unsafe", "Unverifiable", false),
    (
        "Plain",
        "System.ComponentModel.Description(\"fine\")",
        false,
    ),
];

/// Ways to define a pattern that takes one parameter, or none if it has
/// several cases, with `@` for the name of its case.
const ATTRIBUTED: [(&str, &str, &[&str]); 5] = [
    (
        "Writes",
        "let (|@|_|) (p: int) (n: int) = if n > p then Some n else None",
        &["a", "result"],
    ),
    (
        "Returns",
        "let (|@|_|) (p: int) : int -> int option = id (fun n -> Some (n + p))",
        &["a", "result"],
    ),
    (
        "Total",
        "let (|@|) (p: int) (n: int) = n + p",
        &["a", "result"],
    ),
    ("Bool", "let (|@|_|) (p: int) (n: int) = n > p", &["a"]),
    (
        "Cases",
        "let (|@|@Not|) (n: int) = if n > 0 then @ n else @Not n",
        &["result"],
    ),
];

fn attributed_source() -> String {
    let mut out = String::from("module Attributed =\n");
    for (attribute, written, _) in ATTRIBUTES {
        for (way, source, _) in ATTRIBUTED {
            out.push_str(&format!("    [<{written}>]\n    "));
            out.push_str(&source.replace('@', &format!("{attribute}{way}")));
            out.push('\n');
        }
    }
    // A type parameter that a use must write, which a pattern can't.
    out.push_str("    [<RequiresExplicitTypeArguments>]\n");
    out.push_str("    let (|Explicit|) (p: int) (n: 'a) = [ n ]\n");
    out.push_str("[<System.Obsolete(\"gone\", true)>]\nmodule GoneModule =\n");
    out.push_str("    let (|InGone|_|) (p: int) (n: int) = if n > p then Some n else None\n");
    out
}

/// How a file reaches the pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Route {
    /// `open Pats.Plain`.
    Open,
    /// `open Pats.Auto`, whose `[<AutoOpen>]` module holds it.
    AutoOpen,
    /// The library's `[<assembly: AutoOpen("Pats.Always")>]`.
    SelfOpened,
    /// `Pats.Plain.Case`.
    Qualified,
    /// `open Pats`, then `Plain.Case`.
    PartlyQualified,
    /// `module M = Pats.Plain`, then `M.Case`.
    ModuleAbbreviation,
    /// The file is in the namespace whose `[<AutoOpen>]` module holds it.
    Enclosing,
    /// `open Pats.Plain`, then an `open` of a module that borzoi can't list
    /// every name of, which might have one of the pattern's name.
    MaybeHidden,
}

impl Route {
    const ALL: [Route; 8] = [
        Route::Open,
        Route::AutoOpen,
        Route::SelfOpened,
        Route::Qualified,
        Route::PartlyQualified,
        Route::ModuleAbbreviation,
        Route::Enclosing,
        Route::MaybeHidden,
    ];

    /// The line that brings the pattern into scope, and what its case's name
    /// needs in front.
    fn reach(self) -> (&'static str, &'static str) {
        match self {
            Route::Open => ("open Pats.Plain", ""),
            Route::AutoOpen => ("open Pats.Auto", ""),
            Route::SelfOpened | Route::Enclosing => ("", ""),
            Route::MaybeHidden => ("open Pats.Plain\nopen Pats.Unlisted", ""),
            Route::Qualified => ("", "Pats.Plain."),
            Route::PartlyQualified => ("open Pats", "Plain."),
            Route::ModuleAbbreviation => ("module M = Pats.Plain", "M."),
        }
    }

    /// Whether borzoi follows the route to the pattern, rather than give no
    /// answer under it.
    fn is_followed(self) -> bool {
        !matches!(
            self,
            Route::SelfOpened
                | Route::Qualified
                | Route::PartlyQualified
                | Route::ModuleAbbreviation
                | Route::MaybeHidden
        )
    }

    fn case(self, index: usize) -> String {
        match self {
            Route::AutoOpen | Route::Enclosing => format!("Auto{index}"),
            Route::SelfOpened => format!("Always{index}"),
            _ => format!("Plain{index}"),
        }
    }
}

fn library_source(definitions: &[Definition]) -> String {
    let mut out = String::from("namespace Pats\n");
    out.push_str("[<assembly: AutoOpen(\"Pats.Always\")>]\n");
    out.push_str("[<assembly: AutoOpen(\"Pats.Twice\")>]\n");
    out.push_str("[<assembly: AutoOpen(\"Helpers\")>]\n");
    out.push_str("[<assembly: AutoOpen(\"PatsSpace\")>]\ndo ()\n");
    out.push_str(ABBREVIATIONS);
    for (route, header) in [
        (Route::Open, "module Plain ="),
        (Route::SelfOpened, "module Always ="),
        (
            Route::AutoOpen,
            "namespace Pats.Auto\nopen Pats\n[<AutoOpen>]\nmodule Contents =",
        ),
    ] {
        out.push_str(header);
        out.push('\n');
        for (i, d) in definitions.iter().enumerate() {
            for line in d.source.replace('@', &route.case(i)).lines() {
                out.push_str(&format!("    {line}\n"));
            }
        }
    }
    out.push_str("namespace Pats\n");
    out.push_str(&attributed_source());
    out.push_str(MORE);
    out
}

/// Modules that aren't made of [`definitions`]:
///
/// - one that the library opens itself, with patterns whose names something
///   else that F# opens has too;
/// - one with a type whose contents an `open` brings in and borzoi doesn't list;
/// - one for each other way that a library can open a module itself
///   ([`SELF_OPENED`]). Another library (`library_active_patterns_sibling_env`)
///   has a pattern in `Helpers` too.
const MORE: &str = "\
namespace Pats
module Twice =
    [<AutoOpen>]
    module Named =
        let (|InNamed|_|) (p: int) (n: int) = if n > p then Option.Some n else None
    let (|Always0|_|) (p: int) = fun (n: int) -> if n > p then Option.Some n else None
    let (|Some|_|) (p: int) = fun (n: int) -> if n > p then Option.Some n else None
module Unlisted =
    [<AutoOpen>]
    type Marker() =
        static member Marked = 1
namespace Helpers
[<AutoOpen>]
module Shared =
    let (|InShared|_|) (p: int) (n: int) = if n > p then Some n else None
namespace PatsSpace
[<AutoOpen>]
module InSpace =
    let (|InSpace|_|) (p: int) (n: int) = if n > p then Some n else None
    [<AutoOpen>]
    module Deeper =
        let (|InDeeper|_|) (p: int) (n: int) = if n > p then Some n else None
namespace global
[<AutoOpen>]
module PatsRoot =
    let (|InRoot|_|) (p: int) (n: int) = if n > p then Some n else None
";

/// Patterns that take one parameter, in modules that the library opens itself:
/// of a namespace that another library has too, of one of its own, of another
/// such module, of no namespace, and in a module that the attribute names.
const SELF_OPENED: [&str; 5] = ["InShared", "InSpace", "InDeeper", "InRoot", "InNamed"];

fn library(definitions: &[Definition]) -> &'static Path {
    ensure_library_active_patterns_built(&library_source(definitions))
}

/// Visit `entity` and the types and modules in it, leaving out any that other
/// assemblies can't see, since F# doesn't list them.
fn walk<'a>(entity: &'a Entity, path: &[String], each: &mut impl FnMut(&[String], &'a Entity)) {
    if entity.access != Access::Public {
        return;
    }
    let mut path = path.to_vec();
    path.push(entity.name.clone());
    each(&path, entity);
    for nested in &entity.nested_types {
        walk(nested, &path, each);
    }
}

/// What tells one public value of a library's modules from another: its
/// module's path, its compiled name, and the name that F# code uses.
type Declaration = (String, String, String);

/// The count for each declaration. A declaration with more than one count is
/// one that these names don't tell from another.
type Counts = BTreeMap<Declaration, Vec<Option<usize>>>;

/// Extension members aren't values of the module, so they aren't here.
fn ours(dll: &Path) -> Counts {
    let bytes = std::fs::read(dll).expect("read the library");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the library");
    let mut out = Counts::new();
    for entity in &view
        .enumerate_type_defs()
        .expect("read the library's types")
    {
        walk(entity, &entity.namespace, &mut |path, e| {
            if e.kind != EntityKind::Module {
                return;
            }
            for m in &e.members {
                if let Member::Method(m) = m {
                    if m.access != Access::Public || m.augmentation != Augmentation::No {
                        continue;
                    }
                    let name = m.source_name.as_ref().unwrap_or(&m.name);
                    out.entry((path.join("."), m.name.clone(), name.clone()))
                        .or_default()
                        .push(m.arguments_taken(&e.assembly));
                }
            }
        });
    }
    out
}

fn fsharps(dll: &Path, others: &[&Path]) -> Result<Counts, String> {
    let anchor = fixture_file("library_members_anchor", "module Anchor\n");
    let mut out = Counts::new();
    for m in try_fcs_library_members(&anchor, dll, others)? {
        if m.kind == "value" && m.is_public {
            out.entry((m.path.join("."), m.compiled_name, m.name))
                .or_default()
                .push(m.takes);
        }
    }
    Ok(out)
}

/// The reader's counts for one library beside F#'s.
#[derive(Default)]
struct Comparison {
    agree: usize,
    /// The declarations that the reader gives no count for.
    none: Vec<String>,
    /// The counts that aren't F#'s.
    wrong: Vec<String>,
    /// The declarations that only one side has, or that the names don't tell
    /// apart, so that nothing was compared.
    unmatched: Vec<String>,
}

/// Compare the counts for `dll`, which F# reads beside `others`, one
/// declaration at a time.
fn compare_counts(dll: &Path, others: &[&Path]) -> Result<Comparison, String> {
    let (ours, fsharps) = (ours(dll), fsharps(dll, others)?);
    let mut out = Comparison::default();
    let all: BTreeSet<&Declaration> = ours.keys().chain(fsharps.keys()).collect();
    for declaration in all {
        let (module, compiled, name) = declaration;
        let shown = if compiled == name {
            format!("{module}.{name}")
        } else {
            format!("{module}.{name} (compiled {compiled})")
        };
        let of = |counts: &Counts| counts.get(declaration).cloned().unwrap_or_default();
        match (of(&ours).as_slice(), of(&fsharps).as_slice()) {
            ([None], [_]) => out.none.push(shown),
            ([count], [theirs]) if count == theirs => out.agree += 1,
            ([count], [theirs]) => out
                .wrong
                .push(format!("{shown}: ours {count:?}, F#'s {theirs:?}")),
            (count, theirs) => out
                .unmatched
                .push(format!("{shown}: ours {count:?}, F#'s {theirs:?}")),
        }
    }
    Ok(out)
}

#[test]
fn the_reader_counts_what_each_pattern_takes() {
    let definitions = definitions();
    let generated = compare_counts(library(&definitions), &[]).expect("F# reads the library");
    // The reader gives neither function its F# name (#2171).
    assert_eq!(
        generated.unmatched,
        [
            "Pats.NotAPattern.seen (compiled |Test|_|): ours [], F#'s [Some(2)]",
            "Pats.NotAPattern.|Test|_|: ours [Some(2)], F#'s []",
            "Pats.Shared.Shared: ours [Some(1), Some(2)], F#'s []",
            "Pats.Shared.one (compiled Shared): ours [], F#'s [Some(1)]",
            "Pats.Shared.two (compiled Shared): ours [], F#'s [Some(2)]",
        ]
    );
    assert!(generated.wrong.is_empty(), "{}", generated.wrong.join("\n"));
    assert!(
        generated.none.is_empty(),
        "no count for {:?}",
        generated.none
    );
    assert!(
        generated.agree >= 2 * definitions.len(),
        "only {} compared",
        generated.agree
    );

    let core = compare_counts(&ensure_fsharp_core_dll(), &[]).expect("F# reads FSharp.Core");
    assert!(core.wrong.is_empty(), "{}", core.wrong.join("\n"));
    assert!(core.unmatched.is_empty(), "{}", core.unmatched.join("\n"));
    assert!(core.agree > 1000, "only {} compared", core.agree);
}

/// Set to a folder of packages (`~/.nuget/packages`) to compare the counts for
/// every F# library under it.
const PACKAGES: &str = "BORZOI_FSHARP_LIBRARIES_ROOT";

/// ```sh
/// BORZOI_FSHARP_LIBRARIES_ROOT=~/.nuget/packages nix develop -c \
///   cargo test -p borzoi-sema --test all library_active_patterns_diff:: \
///   -- --ignored --nocapture
/// ```
#[test]
#[ignore = "reads every F# library in a folder of packages; see BORZOI_FSHARP_LIBRARIES_ROOT"]
fn the_reader_counts_what_each_package_takes() {
    let root = std::env::var_os(PACKAGES)
        .unwrap_or_else(|| panic!("set {PACKAGES} to a folder of packages"));
    let mut all = Vec::new();
    find_dlls(Path::new(&root), &mut all);
    all.sort();
    // F# reads each library beside one of every other name, which is where its
    // dependencies are: a function can return another library's abbreviation
    // of a function type.
    let mut one_of_each: BTreeMap<_, &Path> = BTreeMap::new();
    for dll in &all {
        one_of_each.insert(dll.file_name().expect("a file name"), dll);
    }
    let mut unreadable = Vec::new();
    let dlls: Vec<&PathBuf> = all
        .iter()
        .filter(|dll| {
            let bytes = std::fs::read(dll).expect("read a library");
            match Ecma335Assembly::parse(&bytes).and_then(|v| v.fsharp_resources()) {
                Ok(resources) => !resources.is_empty(),
                Err(e) => {
                    unreadable.push(format!("{}: {e:?}", dll.display()));
                    false
                }
            }
        })
        .collect();
    let (mut compared, mut agree) = (0, 0);
    let (mut none, mut unmatched) = (Vec::new(), Vec::new());
    let (mut wrong, mut unread) = (Vec::new(), Vec::new());
    for dll in dlls {
        let others: Vec<&Path> = one_of_each
            .iter()
            .filter(|(name, _)| Some(**name) != dll.file_name() && **name != "FSharp.Core.dll")
            .map(|(_, path)| *path)
            .collect();
        match compare_counts(dll, &others) {
            Ok(comparison) => {
                compared += 1;
                agree += comparison.agree;
                let in_dll = |what: String| format!("{}: {what}", dll.display());
                none.extend(comparison.none.into_iter().map(in_dll));
                unmatched.extend(comparison.unmatched.into_iter().map(in_dll));
                wrong.extend(comparison.wrong.into_iter().map(in_dll));
            }
            Err(e) => unread.push(format!("{}: {e}", dll.display())),
        }
    }
    eprintln!(
        "{compared} libraries: {agree} counts agree.\n\
         {} declarations without a count:\n{}\n\
         {} declarations not compared:\n{}\n\
         {} libraries that F# can't read alone:\n{}",
        none.len(),
        none.join("\n"),
        unmatched.len(),
        unmatched.join("\n"),
        unread.len(),
        unread.join("\n")
    );
    assert!(compared > 0, "no F# library under {root:?}");
    assert!(
        unreadable.is_empty(),
        "borzoi can't read {}:\n{}",
        unreadable.len(),
        unreadable.join("\n")
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

fn find_dlls(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read a folder of packages") {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            find_dlls(&path, out);
        } else if path.extension().is_some_and(|e| e == "dll")
            && path.components().any(|c| c.as_os_str() == "lib")
        {
            out.push(path);
        }
    }
}

/// Add a function that matches on `case` with `args`, and a site for each name
/// in the pattern and in the clause's body.
fn add_match(file: &mut FileBuilder, sites: &mut Vec<Site>, tag: &str, case: &str, args: &[&str]) {
    let head = format!("    | {case}");
    file.line("let _ =");
    file.line("    match 1 with");
    sites.push(file.site_in_next(&head, case, format!("{tag} head")));
    let mut line = head;
    for arg in args {
        line.push(' ');
        line.push_str(arg);
        sites.push(file.site_in_next(&line, arg, format!("{tag} pattern {arg}")));
    }
    line.push_str(" -> show [");
    for arg in args {
        line.push_str(" box ");
        line.push_str(arg);
        sites.push(file.site_in_next(&line, arg, format!("{tag} body {arg}")));
        line.push(';');
    }
    line.push_str(" ]");
    file.line(&line);
    file.line("    | _ -> ()");
}

/// Add `before`, or a function if that is empty, and in it a match on `case`
/// with `args`, with a site for each argument there and in the clause's body.
fn add_nested(
    file: &mut FileBuilder,
    sites: &mut Vec<Site>,
    tag: &str,
    before: &[&str],
    case: &str,
    args: &[&str],
) {
    for line in if before.is_empty() {
        &["let _ ="]
    } else {
        before
    } {
        file.line(line);
    }
    file.line("    match 1 with");
    let mut line = format!("    | {case}");
    for arg in args {
        line.push(' ');
        line.push_str(arg);
        sites.push(file.site_in_next(&line, arg, format!("{tag} pattern {arg}")));
    }
    line.push_str(" -> show [");
    for arg in args {
        line.push_str(" box ");
        line.push_str(arg);
        sites.push(file.site_in_next(&line, arg, format!("{tag} body {arg}")));
        line.push(';');
    }
    line.push_str(" ]");
    file.line(&line);
    file.line("    | _ -> ()");
}

/// Add a module that binds `case` with `args` in a `let`, which makes the new
/// names values of the module, and a site for each name in it.
fn add_let(file: &mut FileBuilder, sites: &mut Vec<Site>, tag: &str, case: &str, args: &[&str]) {
    file.line(&format!("module Let{} =", sites.len()));
    let mut line = format!("    let ({case}");
    for arg in args {
        line.push(' ');
        line.push_str(arg);
        sites.push(file.site_in_next(&line, arg, format!("{tag} let {arg}")));
    }
    line.push_str(") = 1");
    file.line(&line);
    let mut line = "    show [".to_string();
    for arg in args {
        line.push_str(" box ");
        line.push_str(arg);
        sites.push(file.site_in_next(&line, arg, format!("{tag} after let {arg}")));
        line.push(';');
    }
    line.push_str(" ]");
    file.line(&line);
}

/// A file of uses, with the values that they name.
fn start(index: usize, module: &str, open: &str) -> FileBuilder {
    let mut file = FileBuilder::new(index);
    file.line(&format!("module {module}"));
    file.line(open);
    file.line("let show (_: obj list) = ()");
    for name in INTS {
        file.line(&format!("let {name} = 1"));
    }
    file.line("let pair = (1, 2)");
    file.line("let nothing = ()");
    file.line("let f = fun (x: int) -> x");
    file.line("let result = 1");
    file.line("let extra = 1");
    file
}

/// The names that borzoi gets wrong. An `open` may hide the pattern, or a
/// library opens the pattern itself, so borzoi can't tell whether `a` is a parameter, and it has no way to say so of a name
/// that a `let` might make a value of its module (`Resolver::prepare_binding`).
/// It reads each as a new value.
const KNOWN_WRONG: &[&str] = &[
    "Hidden let a",
    "Hidden after let a",
    "SelfOpened let a",
    "SelfOpened after let a",
];

#[test]
fn a_use_splits_its_arguments_as_fsharp_does() {
    let definitions = definitions();
    let dll = library(&definitions);
    let bytes = std::fs::read(dll).expect("read the library");
    let sibling = ensure_library_active_patterns_sibling_built();
    let sibling_bytes = std::fs::read(sibling).expect("read the second library");
    let views = [
        Ecma335Assembly::parse(fsharp_core_bytes()).expect("parse FSharp.Core"),
        Ecma335Assembly::parse(&bytes).expect("parse the library"),
        Ecma335Assembly::parse(&sibling_bytes).expect("parse the second library"),
    ];
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");

    let (mut files, mut sites) = (Vec::new(), Vec::new());
    let mut must_answer = BTreeSet::new();
    for (index, route) in Route::ALL.into_iter().enumerate() {
        let (open, prefix) = route.reach();
        let namespace = match route {
            Route::Enclosing => "Pats.Auto.",
            _ => "",
        };
        let mut file = start(index, &format!("{namespace}Use{route:?}"), open);
        for (i, d) in definitions.iter().enumerate() {
            for &count in &d.counts {
                let mut args: Vec<&str> = d.parameters.clone();
                args.push("result");
                let args = &args[..count];
                // `Pats.Twice` has a pattern of this name too.
                if route == Route::SelfOpened && i == 0 {
                    continue;
                }
                let tag = format!("{route:?} {} {count}", d.tag);
                let first = sites.len();
                add_match(
                    &mut file,
                    &mut sites,
                    &tag,
                    &format!("{prefix}{}", route.case(i)),
                    args,
                );
                if route.is_followed() {
                    add_let(
                        &mut file,
                        &mut sites,
                        &tag,
                        &format!("{prefix}{}", route.case(i)),
                        args,
                    );
                    // borzoi gives no answer for a value that a `let`'s own
                    // pattern uses: an earlier argument could hide it.
                    must_answer.extend(
                        sites[first + 1..]
                            .iter()
                            .filter(|s| !s.label.contains(" let ") || s.label.contains(" after "))
                            .map(|s| s.label.clone()),
                    );
                }
            }
        }
        files.push((format!("Use{route:?}.fs"), file.text));
    }
    let mut file = start(files.len(), "UseSigned", "open Pats.Signed");
    for case in ["SigPlain", "SigReturns", "SigValue"] {
        let first = sites.len();
        add_match(&mut file, &mut sites, case, case, &["a", "result"]);
        must_answer.extend(sites[first + 1..].iter().map(|s| s.label.clone()));
    }
    files.push(("UseSigned.fs".into(), file.text));
    // The types that these give back look like functions and aren't.
    let mut file = start(files.len(), "UseLookalike", "open Pats.Lookalike");
    for (case, args) in [("Look", &["result"][..]), ("LookFrom", &["a", "result"])] {
        let first = sites.len();
        add_match(&mut file, &mut sites, case, case, args);
        must_answer.extend(sites[first + 1..].iter().map(|s| s.label.clone()));
    }
    files.push(("UseLookalike.fs".into(), file.text));
    let (open, _) = Route::MaybeHidden.reach();
    let mut file = start(files.len(), "UseHidden", open);
    let takes_one = definitions
        .iter()
        .position(|d| d.tag == "total")
        .expect("a pattern that takes a parameter");
    let case = Route::MaybeHidden.case(takes_one);
    add_let(&mut file, &mut sites, "Hidden", &case, &["a", "result"]);
    files.push(("UseHidden.fs".into(), file.text));
    // One argument too few or too many. F# rejects the use, and reads some names
    // under it as the values outside.
    for route in [Route::Open, Route::MaybeHidden] {
        let mut file = start(
            files.len(),
            &format!("UseMiscounted{route:?}"),
            route.reach().0,
        );
        for (i, d) in definitions.iter().enumerate() {
            // This is another definition's again, for its valid count.
            if d.tag == "total/given-fewer" {
                continue;
            }
            let mut args = d.parameters.clone();
            args.extend(["result", "extra"]);
            let (few, many) = (
                d.counts.iter().min().expect("a count").saturating_sub(1),
                d.counts.iter().max().expect("a count") + 1,
            );
            for count in [few, many] {
                // F# accepts fewer for a pattern that always matches.
                if count == 0 || count > args.len() || d.tag.starts_with("total") && count == few {
                    continue;
                }
                let tag = format!("Miscounted {route:?} {} {count}", d.tag);
                add_match(&mut file, &mut sites, &tag, &route.case(i), &args[..count]);
            }
        }
        files.push((format!("UseMiscounted{route:?}.fs"), file.text));
    }
    let mut file = start(files.len(), "UseAttributed", "open Pats.Attributed");
    for (attribute, _, rejected) in ATTRIBUTES {
        for (way, _, args) in ATTRIBUTED {
            let case = format!("{attribute}{way}");
            let first = sites.len();
            let tag = if rejected { "Rejected" } else { "Attributed" };
            add_match(&mut file, &mut sites, &format!("{tag} {case}"), &case, args);
            if !rejected {
                must_answer.extend(sites[first + 1..].iter().map(|s| s.label.clone()));
            }
        }
    }
    let both = ["a", "result"];
    add_match(&mut file, &mut sites, "Miscounted", "PlainCases", &both);
    add_match(&mut file, &mut sites, "Rejected", "Explicit", &both);
    files.push(("UseAttributed.fs".into(), file.text));
    for (module, case) in [("Signed", "SigRejected"), ("GoneModule", "InGone")] {
        let mut file = start(
            files.len(),
            &format!("Use{case}"),
            &format!("open Pats.{module}"),
        );
        add_match(&mut file, &mut sites, "Rejected", case, &both);
        files.push((format!("Use{case}.fs"), file.text));
    }
    // F# sees no active pattern here, so the case is the file's own.
    let mut file = start(
        files.len(),
        "UseNotAPattern",
        "type Test = Test of int\nopen Pats.NotAPattern",
    );
    file.line("let _ =");
    file.line("    match Test 1 with");
    for (what, up_to) in [
        ("pattern", "    | Test a"),
        ("body", "    | Test a -> show [ box a"),
    ] {
        sites.push(file.site_in_next(up_to, "a", format!("NotAPattern {what} a")));
    }
    file.line("    | Test a -> show [ box a ]");
    files.push(("UseNotAPattern.fs".into(), file.text));
    let mut file = start(files.len(), "UseUnsettled", "");
    // Two things that F# opens by itself have each of these names.
    for case in ["Always0", "Some"] {
        let tag = format!("Twice {case}");
        add_match(&mut file, &mut sites, &tag, case, &["a", "result"]);
    }
    for case in SELF_OPENED {
        add_match(&mut file, &mut sites, "Itself", case, &["a", "result"]);
    }
    let case = Route::SelfOpened.case(takes_one);
    add_let(&mut file, &mut sites, "SelfOpened", &case, &["a", "result"]);
    // F# doesn't see this one, and reads the name under it as new.
    add_nested(&mut file, &mut sites, "Sibling", &[], "OnlySibling", &["a"]);
    files.push(("UseUnsettled.fs".into(), file.text));
    // The project can have a nearer pattern of the name, which wins.
    let mut file = start(files.len(), "UseNearer", "");
    let parameter = format!("let viaParameter (|{case}|) =");
    add_nested(
        &mut file,
        &mut sites,
        "Parameter",
        &[&parameter],
        &case,
        &["a"],
    );
    let first = sites.len();
    let local = format!("    let (|{case}|) (n: int) = n");
    add_nested(
        &mut file,
        &mut sites,
        "Local",
        &["let viaLocal () =", &local],
        &case,
        &["a"],
    );
    let own = format!("let (|{case}|) (n: int) = n");
    add_nested(
        &mut file,
        &mut sites,
        "Own",
        &[&own, "let viaOwn () ="],
        &case,
        &["a"],
    );
    must_answer.extend(sites[first..].iter().map(|s| s.label.clone()));
    files.push(("UseNearer.fs".into(), file.text));
    let mut file = start(files.len(), "UseOpened", "open Pats.Always");
    let first = sites.len();
    add_nested(
        &mut file,
        &mut sites,
        "Opened",
        &["let viaOpen () ="],
        &case,
        &["a", "result"],
    );
    must_answer.extend(sites[first..].iter().map(|s| s.label.clone()));
    files.push(("UseOpened.fs".into(), file.text));
    // A function can have the name of a pattern's case, and its arguments are
    // new names however many parameters the pattern takes.
    let mut file = start(files.len(), "DefineFunctions", "open Pats.Plain");
    for (i, d) in definitions.iter().enumerate() {
        let first = sites.len();
        let head = format!("let {} a result =", Route::Open.case(i));
        for name in ["a", "result"] {
            let label = format!("Function {} {name}", d.tag);
            sites.push(file.site_in_next(&head, name, label));
        }
        file.line(&head);
        let body = "    show [ box a; box result ]";
        for name in ["a", "result"] {
            let label = format!("Function {} body {name}", d.tag);
            sites.push(file.site_in_next(body, name, label));
        }
        file.line(body);
        must_answer.extend(sites[first..].iter().map(|s| s.label.clone()));
    }
    files.push(("DefineFunctions.fs".into(), file.text));

    let files: Vec<(&str, String)> = files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let graded = grade_project_with_refs(
        "library_active_patterns",
        &files,
        &sites,
        &[],
        &env,
        &[dll, sibling],
    );
    // borzoi doesn't know a parameter that is written as a pattern's name.
    let parameter = format!("FCS binds \"(|{case}|)\"");
    let (unknown, mut failures): (Vec<String>, Vec<String>) = graded
        .completeness_failures
        .into_iter()
        .partition(|f| f.contains(&parameter));
    assert_eq!(unknown.len(), 1, "{unknown:?}");
    let mut declined = BTreeMap::new();
    let mut known_wrong = Vec::new();
    for g in &graded.sites {
        // The case's own name is the library's, which has no place in these
        // files, so all to check is that borzoi gives it none.
        let is_head = g.label.ends_with(" head");
        let rejects = ["Miscounted ", "Rejected "]
            .iter()
            .any(|tag| g.label.starts_with(tag));
        // What each of these rows is for, whatever borzoi says.
        let outer = g.label.starts_with("Itself ") && g.label.ends_with(" a");
        let new =
            g.label.starts_with("Sibling pattern") || g.label.starts_with("Parameter pattern");
        if outer && !matches!(g.fcs, FcsVerdict::Resolved(..))
            || new && !matches!(g.fcs, FcsVerdict::FreshBinder(..))
        {
            failures.push(format!("{}: F# {:?}", g.label, g.fcs));
        }
        if is_head {
            // F# reports the module's own attribute at the `open`.
            let reported = !g.errors.is_empty() || g.label.contains("InGone");
            if reported != rejects {
                failures.push(format!("{}: F#'s errors are {:?}", g.label, g.errors));
            }
            if g.ours != OurVerdict::Declined {
                failures.push(format!("{}: F# {:?}, ours {:?}", g.label, g.fcs, g.ours));
            }
        } else if !rejects && matches!(g.fcs, FcsVerdict::Rejected | FcsVerdict::Inaccessible) {
            failures.push(format!("{}: F# rejects it: {:?}", g.label, g.errors));
        } else if is_wrong(g) && KNOWN_WRONG.contains(&g.label.as_str()) {
            known_wrong.push(g.label.as_str());
        } else if is_wrong(g) {
            failures.push(format!("{}: F# {:?}, ours {:?}", g.label, g.fcs, g.ours));
        } else if g.ours == OurVerdict::Declined {
            let route = g.label.split(' ').next().expect("a route").to_string();
            *declined.entry(route).or_insert(0usize) += 1;
            if must_answer.contains(&g.label) {
                failures.push(format!("{}: no answer, F# {:?}", g.label, g.fcs));
            }
        }
    }
    eprintln!(
        "{} names, {} of which must be answered; without an answer: {declined:?}",
        graded.sites.len(),
        must_answer.len()
    );
    assert_eq!(
        known_wrong, KNOWN_WRONG,
        "take a corrected name off the list"
    );
    assert!(
        failures.is_empty(),
        "{} of {} names:\n{}",
        failures.len(),
        graded.sites.len(),
        failures.join("\n")
    );
}
