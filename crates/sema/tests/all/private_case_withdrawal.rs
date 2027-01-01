//! A library's private union cases only take answers away (#2104).
//!
//! FCS brings the cases of `type U = private | A` into scope and reports a use
//! of one as an error. So where a program is right a name never means one, and
//! knowing about them may withdraw an answer but never give another.
//!
//! Every `resolve_file` of this crate's tests checks that by a second walk of
//! the file (`src/resolve/private_case_reference.rs`). The test here gives it
//! programs that the other tests don't have: two libraries that declare random
//! things under a few names at the same paths, in both orders, and random
//! programs that open them, declare the names again and use them. It holds
//! inference to the same, with one exception. A conversion such as `int x` has no
//! type if that of `x` is known and not one that `int` takes, and has the type `int`
//! if it isn't known. So where a name in `x` is withdrawn, it can have one that it
//! didn't. F# gives it that type in every program that it accepts.
//!
//! F# isn't asked about those. `private_case_open_grid` says which answers are
//! right, and [`places_of_answers`] for two kinds that it has no answer for.

use std::path::Path;

use crate::common::use_grade::{FileBuilder, OurVerdict, grade_project_with_refs};
use crate::common::{
    ensure_fsharp_core_dll, ensure_private_case_pair_built, ensure_system_runtime_dll,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_sema::test_support::private_cases::{
    ignoring, ignoring_operands_of_conversions, inferred_otherwise,
};
use borzoi_sema::{
    AssemblyEnv, DeclineCause, ProjectFile, ResolvedFile, ResolvedProject, infer_project,
    resolve_project_files,
};

/// How many namespaces each library has, and how many programs use them.
const SPACES: u32 = 40;
const PROGRAMS: u32 = 120;

/// The names that everything is declared under.
const NAMES: [&str; 3] = ["Alpha", "Beta", "Gamma"];

/// What can take a name, for `$`. `#` is a number of its own.
const DECLARATIONS: &[&str] = &[
    "type U# = private | $",
    "type U# = private | $ of int",
    "type U# = private | $ of int | Rest# of int",
    "type U# = internal | $ of int",
    "type $ = private | $ of int",
    "[<System.Obsolete(\"no\", true)>]\ntype U# = private | $ of int",
    "[<RequireQualifiedAccess>]\ntype U# = private | $ of int",
    "type U# = | $ of int",
    "type U# = | $",
    "exception $ of int",
    "type $(x: int) = class end",
];

/// The same, only in a module.
const MODULE_DECLARATIONS: &[&str] = &[
    "let $ = 1",
    "let $ (x: int) = x",
    "[<Literal>]\nlet $ = 1",
    "let (|$|_|) (x: int) = if x > 0 then Some x else None",
    "let (|$|_|) (p: int) (x: int) = if x = p then Some () else None",
    "let (|$|) (p: int) (x: int) = p + x",
    "module $ =\n    let part = 1",
];

/// A program's own declarations.
const OWN: &[&str] = &[
    "let $ = 1",
    "let $ (x: int) = x",
    "let given = 1",
    "type T# = | $ of int",
    "type T# = | $",
    "let (|$|_|) (p: int) (x: int) = if x = p then Some () else None",
    "type $(x: int) = class end",
];

/// A program's uses.
const USES: &[&str] = &[
    "let v# = $",
    "let v# = $ 1",
    "let v# = ($ 1) + 1",
    "let v# = $ + 1",
    "let v# = let it = $ in it + 1",
    "let v# = $.ToString ()",
    "let v# = $.part",
    "let v# x = match x with $ -> 1 | _ -> 0",
    "let v# x = match x with $ given -> given | _ -> 0",
    "let v# x = match x with $ given rest -> rest | _ -> given",
    "let v# x = match x with $ (% given) -> given | _ -> 0",
    "let v# x = match x with $ <@ let inside = 1 in inside @> -> 1 | _ -> 0",
    "let v# ($ given) = given",
    "let v# = fun ($ (given, other)) -> given + other",
    "let ($ v#) = 1",
    "let v# = let ($ given) = $ 1 in given.ToString ()",
    "let v# = <@ $ 1 @>",
    "let v# = [ $ ] |> List.map (fun % -> %)",
    "let v# = int ($ 1)",
    "let v# = let it = $ in float it + 1.0",
];

/// A small generator of numbers, the same on every machine.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from((self.0 >> 33) % u64::from(n)).expect("below a u32")
    }

    fn of<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(u32::try_from(items.len()).expect("a short list")) as usize]
    }

    /// `text` with names for `$` and `%`, and `number` for `#`.
    fn fill(&mut self, text: &str, number: u32) -> String {
        let (name, other) = (self.of(&NAMES), self.of(&NAMES));
        text.replace('$', name)
            .replace('%', other)
            .replace('#', &number.to_string())
    }
}

/// `text` as lines of a block `depth` deep.
fn indented(text: &str, depth: usize) -> String {
    text.lines()
        .map(|line| format!("{}{line}\n", "    ".repeat(depth)))
        .collect()
}

/// One library's source, and in each namespace the types that a program can
/// open.
fn library(random: &mut Random) -> (String, Vec<Vec<String>>) {
    let mut source = String::new();
    let mut types = Vec::new();
    let mut number = 0;
    for space in 0..SPACES {
        source.push_str(&format!("namespace Space{space}\n"));
        source.push_str("type Marker = class end\n");
        let mut here = Vec::new();
        for (container, header) in [
            ("", ""),
            ("Plain.", "module Plain =\n    let marker = 1\n"),
            ("Auto.", "[<AutoOpen>]\nmodule Auto =\n    let marker = 1\n"),
        ] {
            source.push_str(header);
            // A name has one declaration in each container, as F# has it.
            for name in NAMES {
                number += 1;
                let value = !container.is_empty() && random.below(2) == 0;
                let text = match value {
                    true => random.of(MODULE_DECLARATIONS),
                    false => random.of(DECLARATIONS),
                };
                if random.below(4) == 0 {
                    continue;
                }
                let text = text.replace('$', name).replace('#', &number.to_string());
                if text.contains(&format!("type U{number} ")) {
                    here.push(format!("Space{space}.{container}U{number}"));
                }
                source.push_str(&indented(&text, usize::from(!container.is_empty())));
            }
        }
        types.push(here);
    }
    (source, types)
}

/// A program: modules in modules, each with `open`s, declarations and uses in
/// any order.
fn program(random: &mut Random, index: u32, types: &[Vec<String>]) -> String {
    let mut source = format!("module App{index}\n");
    let mut number = 0;
    let spaces = [random.below(SPACES), random.below(SPACES)];
    for outer in 0..3 {
        let mut depth = 0;
        for _ in 0..random.below(3) {
            number += 1;
            source.push_str(&indented(
                &format!("module Block{outer}In{number} ="),
                depth,
            ));
            depth += 1;
        }
        // Each name is there before any `open`, as something with a type.
        for name in NAMES {
            let own = random.of(&["let $ = 1", "let $ (x: int) = x", "let $ = \"text\""]);
            source.push_str(&indented(&own.replace('$', name), depth));
        }
        for _ in 0..16 {
            number += 1;
            let space = random.of(&spaces);
            let line = match random.below(8) {
                0 => format!("open Space{space}"),
                1 => format!("open Space{space}.Plain"),
                2 => match types[space as usize].as_slice() {
                    [] => format!("open Space{space}.Auto"),
                    here => {
                        let at = random.below(u32::try_from(here.len()).expect("a short list"));
                        format!("open type {}", here[at as usize])
                    }
                },
                3 => {
                    let own = random.of(OWN);
                    random.fill(own, number)
                }
                _ => {
                    let use_ = random.of(USES);
                    random.fill(use_, number)
                }
            };
            source.push_str(&indented(&line, depth));
        }
    }
    source
}

/// What the first library also has, for [`places_of_answers`]. Every program opens
/// its part of `Opened`.
const PLACES: &str = "\
namespace Classes
type Widget(x: int) = class end
namespace Cases
type Token = private | Widget of int
namespace Extra
type Widget<'T> = { Value: 'T }
namespace Opened
type Always = private | Error of int
[<assembly: AutoOpen(\"Opened\")>]
do ()
";

/// And what the second has in the same namespace, which no program opens.
const NOT_OPENED: &str = "\
namespace Opened
type Never = private | Ok of int
";

/// Both libraries, built, the types that a program can open, and what the random
/// programs go on from.
fn libraries() -> (&'static Path, &'static Path, Vec<Vec<String>>, Random) {
    let mut random = Random(2104);
    let (mut first, mut types) = library(&mut random);
    let (mut second, more) = library(&mut random);
    for (here, more) in types.iter_mut().zip(more) {
        here.extend(more);
    }
    first.push_str(PLACES);
    second.push_str(NOT_OPENED);
    let (first, second) = ensure_private_case_pair_built(&first, &second);
    (first, second, types, random)
}

/// Two kinds of name that the random programs don't have: a library's class, used as
/// its constructor, and a case of a library that every program opens, with a name of
/// FSharp.Core's. The second file has such a name where a namespace goes on, after an
/// earlier part of it.
///
/// A class that is opened after the case has no answer either, as which came later
/// isn't asked.
#[test]
fn places_of_answers() {
    let (first, second, _, _) = libraries();
    let mut file = FileBuilder::new(0);
    let mut sites = Vec::new();
    file.line("module App");
    for (module, opens) in [
        ("Alone", &["Classes"][..]),
        ("After", &["Cases", "Classes"]),
        ("Before", &["Classes", "Cases"]),
        ("Before, and a record", &["Classes", "Cases", "Extra"]),
    ] {
        file.line(&format!("module ``{module}`` ="));
        opens
            .iter()
            .for_each(|open| file.line(&format!("    open {open}")));
        file.probe(
            "    let made = Widget 4",
            "Widget",
            module.to_string(),
            &mut sites,
        );
    }
    for name in ["Ok", "Error"] {
        file.probe(
            &format!("let v{name} = {name} 1"),
            name,
            name.to_string(),
            &mut sites,
        );
    }
    let mut again = FileBuilder::new(1);
    for line in [
        "namespace Again",
        "module One =",
        "    let one = 1",
        "namespace Again",
        "module Two =",
    ] {
        again.line(line);
    }
    again.probe(
        "    let two = Error 1",
        "Error",
        "Error again".to_string(),
        &mut sites,
    );
    let core = ensure_fsharp_core_dll();
    let env = env_of(&[core.as_path(), first, second]);
    let files = [("App.fs", file.text), ("Again.fs", again.text)];
    let graded = grade_project_with_refs(
        "private_case_places",
        &files,
        &sites,
        &[],
        &env,
        &[first, second],
    );
    assert!(
        graded.completeness_failures.is_empty(),
        "{}",
        graded.completeness_failures.join("\n")
    );
    let answers: Vec<(&str, String, bool)> = graded
        .sites
        .iter()
        .zip(&sites)
        .map(|(site, at)| {
            let theirs = site.record_use.as_ref();
            let ours = match &site.ours {
                OurVerdict::Declined => false,
                OurVerdict::Committed(file, range) => {
                    assert_eq!(site.record, Some((*file, *range)), "{}", site.label);
                    true
                }
                OurVerdict::Assembly(res) => {
                    let right = theirs.is_some_and(|u| {
                        agrees(&env, &graded.proj, &graded.paths, at.file, *res, u)
                    });
                    assert!(
                        right,
                        "{}: {res:?}, and F# says {}",
                        site.label,
                        render_fcs(theirs)
                    );
                    true
                }
            };
            let name = theirs.and_then(|u| u.full_name.clone()).unwrap_or_default();
            (site.label.as_str(), name, ours)
        })
        .collect();
    let answers: Vec<(&str, &str, bool)> = answers
        .iter()
        .map(|(l, n, o)| (*l, n.as_str(), *o))
        .collect();
    assert_eq!(
        answers,
        [
            ("Alone", "Classes.Widget", true),
            ("After", "Classes.Widget", false),
            ("Before", "Cases.Token.Widget", false),
            ("Before, and a record", "Cases.Token.Widget", false),
            ("Ok", "Microsoft.FSharp.Core.Result<_,_>.Ok", true),
            ("Error", "Opened.Always.Error", false),
            ("Error again", "Opened.Always.Error", false),
        ]
    );
}

/// Infer the one file of `files` from what it resolves to `with` private cases and
/// `without`: how many types and members there are fewer of with them, and how many
/// more. There may only be more where a conversion doesn't look at its operand.
fn compare_inference(
    files: &[ProjectFile],
    with: &ResolvedProject,
    without: &ResolvedProject,
    env: &AssemblyEnv,
    source: &str,
) -> (usize, usize) {
    let compare = || {
        let (with, without) = (
            infer_project(files, with, env),
            infer_project(files, without, env),
        );
        let (Some(with), Some(without)) = (with.file(0), without.file(0)) else {
            panic!("a file that isn't inferred");
        };
        let fewer = inferred_otherwise(without, with);
        (fewer.len(), inferred_otherwise(with, without))
    };
    let (_, more) = ignoring_operands_of_conversions(compare);
    assert!(more.is_empty(), "{}\n{source}", more.join("\n"));
    let (fewer, more) = compare();
    (fewer, more.len())
}

/// What a program has by the name `Widget`, before a library's private case.
const WIDGETS: &[&str] = &[
    "let Widget = 1",
    "let Widget = \"text\"",
    "let Widget = true",
    "let Widget = 1.5",
    "let Widget = [ 1 ]",
    "let Widget = (1, 2)",
    "let Widget = ()",
    "let Widget (x: int) = x",
    "let Widget (x: int) = (x, x)",
    "type T = | Widget of int",
    "type T = | Widget",
    "exception Widget of int",
];

const CONVERSIONS: &[&str] = &[
    "byte",
    "sbyte",
    "int16",
    "uint16",
    "int",
    "uint32",
    "int64",
    "uint64",
    "nativeint",
    "unativeint",
    "float",
    "float32",
    "decimal",
    "char",
    "string",
    "enum",
];

const OPERATORS: &[&str] = &[
    "+", "-", "*", "/", "%", "**", "&&&", "|||", "^^^", "<<<", ">>>", "=", "<", "<>", "&&", "||",
    "::", "@", "|>", ">>", ":=", "^",
];

/// What stands before an operand.
const PREFIXES: &[&str] = &[
    "-",
    "+",
    "~~~",
    "!",
    "not ",
    "ignore ",
    "box ",
    "id ",
    "fst ",
    "ref ",
    "Some ",
    "abs ",
    "sign ",
    "sqrt ",
    "max 1 ",
    "compare 1 ",
    "raise ",
    "lazy ",
    "fun x -> ",
    "List.length ",
    "sprintf \"%d\" ",
];

/// Other uses of `$`.
const OTHERS: &[&str] = &[
    "($: int)",
    "[ $; 1 ]",
    "[ 1; $ ]",
    "[| $ |].[0]",
    "($, 1)",
    "if $ then 1 else 2",
    "if true then $ else 1",
    "if true then 1 else $",
    "match $ with 1 -> 1 | _ -> 2",
    "match 1 with 1 -> $ | _ -> 2",
    "(fun x -> x + 1) ($)",
    "($).ToString()",
    "($).Length",
    "let x = $ in x + 1",
    "let f x = $ in f 1 + 1",
    "let x, y = $ in x + y",
    "($) 1",
    "try 1 with _ -> $",
    "($; 1)",
    "[ for i in $ -> i ]",
    "[ 1 .. $ ]",
    "($) :?> int",
    "System.Math.Max($, 1)",
    "System.Convert.ToInt32($)",
    "new System.DateTime(int64 ($))",
    "{| A = $ |}.A",
    "int (-($))",
    "int (($) + 1)",
    "int (int ($)) + 1",
    "string (int ($))",
];

/// Each operator and conversion that F# has rules of its own for, with a withdrawn
/// name in it: none but a conversion to a type makes more of it than of the answer.
#[test]
fn what_inference_makes_of_a_withdrawn_name() {
    let mut uses: Vec<String> = OTHERS.iter().map(|text| text.to_string()).collect();
    for conversion in CONVERSIONS {
        uses.push(format!("{conversion} ($)"));
        uses.push(format!("($) |> {conversion}"));
        uses.push(format!("let it = $ in {conversion} it"));
    }
    for operator in OPERATORS {
        for other in ["1", "$"] {
            uses.push(format!("($) {operator} ({other})"));
            uses.push(format!("({other}) {operator} ($)"));
        }
    }
    uses.extend(PREFIXES.iter().map(|prefix| format!("{prefix}($)")));

    let (first, _, _, _) = libraries();
    let core = ensure_fsharp_core_dll();
    let env = env_of(&[core.as_path(), ensure_system_runtime_dll().as_path(), first]);
    let (mut withdrawn, mut fewer, mut more) = (0, 0, 0);
    for widget in WIDGETS {
        let mut source = String::from("module App\n");
        for (i, use_) in uses.iter().enumerate() {
            for (j, name) in ["Widget", "Widget 1"].iter().enumerate() {
                let value = use_.replace('$', name);
                source.push_str(&format!(
                    "module M{i}x{j} =\n    {widget}\n    open Cases\n    let v = {value}\n    let after = v\n"
                ));
            }
        }
        let files = project(&[("App.fs", &source)]);
        let with = resolve_project_files(&files, &env);
        let without = ignoring(|| resolve_project_files(&files, &env));
        withdrawn += count_withdrawn(with.file(0));
        let (less, extra) = compare_inference(&files, &with, &without, &env, widget);
        fewer += less;
        more += extra;
    }
    eprintln!("{withdrawn} answers withdrawn, {fewer} inferred ones fewer and {more} more");
    assert!(withdrawn > 3_000, "only {withdrawn} answers withdrawn");
    assert!(fewer > 100, "only {fewer} fewer types inferred");
    assert!(more > 0, "the exception for conversions isn't needed");
}

/// How many answers of `file` a private case took away.
fn count_withdrawn(file: &ResolvedFile) -> usize {
    let sites = file.resolutions().keys();
    sites
        .filter_map(|&range| file.decline_site(range))
        .filter(|site| site.cause == DeclineCause::BehindPrivateCase)
        .count()
}

#[test]
fn private_cases_only_withdraw_answers() {
    let (first, second, types, mut random) = libraries();
    // Without .NET's own library, inference has no type for a literal.
    let (core, runtime) = (ensure_fsharp_core_dll(), ensure_system_runtime_dll());
    let [core, runtime]: [&Path; 2] = [&core, &runtime];
    let envs = [
        env_of(&[core, runtime, first, second]),
        env_of(&[core, runtime, second, first]),
    ];

    let (mut withdrawn, mut fewer_types) = (0, 0);
    for index in 0..PROGRAMS {
        let source = program(&mut random, index, &types);
        let files = project(&[("App.fs", &source)]);
        for env in &envs {
            // This compares the two walks of the file.
            let with = resolve_project_files(&files, env);
            let without = ignoring(|| resolve_project_files(&files, env));
            withdrawn += count_withdrawn(with.file(0));
            let (fewer, _) = compare_inference(&files, &with, &without, env, &source);
            fewer_types += fewer;
        }
    }
    eprintln!("{withdrawn} answers withdrawn, and {fewer_types} inferred ones with them");
    assert!(withdrawn > 300, "only {withdrawn} answers withdrawn");
    assert!(fewer_types > 100, "only {fewer_types} fewer types inferred");
}
