//! Type arguments written after the name of a library's function, compared with F#.
//!
//! ```fsharp
//! let a () = Lib.Functions.two<int, string>
//! let b () = Lib.Functions.two<int>
//! ```
//!
//! F# accepts the first. In the second it reports FS0687 and finds nothing at `two`, and so
//! must borzoi. At a method, or at a function without type parameters, F# reports another
//! error and finds the name. Wherever it finds one, an answer must stay.
//!
//! Each function and method of the library (`tests/fixtures/type_arguments_env`), and some
//! of FSharp.Core's and .NET's, gets every number of type arguments from none to four. A
//! function's name there starts with how many it takes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_sema::{AssemblyEnv, ProjectItems, Resolution, SyntaxRecovery, resolve_file};

use crate::common::use_grade::{FileBuilder, OurVerdict, Site, grade_project_with_refs};
use crate::common::{
    NormalisedProjectUse, ensure_system_runtime_dll, ensure_type_arguments_built, fixture_tree,
    fsharp_core_bytes, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// The functions and methods, each with its type parameters: `t` for a type and `m` for a
/// unit of measure.
const FUNCTIONS: [(&str, &[(&str, &str)]); 4] = [
    (
        "Lib.Functions",
        &[
            ("none", ""),
            ("one", "t"),
            ("two", "tt"),
            ("three", "ttt"),
            ("oneWritten", "t"),
            ("twoWritten", "tt"),
            ("oneUnused", "t"),
            ("twoUnused", "tt"),
            ("oneValue", "t"),
            ("noneValue", ""),
            ("noneMutable", ""),
            ("oneResult", "t"),
            ("oneInline", "t"),
            ("twoMember", "tt"),
            ("oneCompared", "t"),
            ("twoRenamed", "tt"),
            ("noneLiteral", ""),
        ],
    ),
    (
        "Lib.Measures",
        &[
            ("none", ""),
            ("one", "m"),
            ("two", "tm"),
            ("twoBoth", "mm"),
            ("oneUnused", "m"),
            ("oneBeside", "t"),
        ],
    ),
    ("Lib.Aliased", &[("none", ""), ("one", "t")]),
    (
        "Lib.Methods",
        &[
            ("None", ""),
            ("One", "t"),
            ("Two", "tt"),
            ("OneWritten", "t"),
            ("OneMeasure", "m"),
            ("Property", ""),
        ],
    ),
];

/// Functions of other libraries.
const OTHERS: [(&str, &str); 10] = [
    ("List.map", "tt"),
    ("List.empty", "t"),
    ("List.length", "t"),
    ("id", "t"),
    ("not", ""),
    ("fst", "tt"),
    ("typeof", "t"),
    ("nameof", "t"),
    ("System.Array.Empty", "t"),
    ("System.Math.Sign", ""),
];

/// FSharp.Core, the runtime's types and the library.
fn env() -> AssemblyEnv {
    let dll = ensure_type_arguments_built();
    let runtime = ensure_system_runtime_dll();
    let bytes: Vec<Vec<u8>> = [&runtime, dll]
        .map(|path: &Path| std::fs::read(path).expect("read a library"))
        .into();
    let views: Vec<Ecma335Assembly> = std::iter::once(fsharp_core_bytes())
        .chain(bytes.iter().map(Vec::as_slice))
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    AssemblyEnv::from_views(&views).expect("read the libraries")
}

/// A use of a name.
struct Use {
    /// What it is a use of, whatever type arguments it has.
    name: String,
    /// How many type arguments are written, or `None` if there are no angle brackets.
    written: Option<usize>,
}

#[test]
fn a_function_with_a_wrong_number_of_type_arguments_has_no_answer() {
    let mut names: Vec<(String, String, &'static str)> = Vec::new();
    for (owner, functions) in FUNCTIONS {
        let open = if owner == "Lib.Methods" {
            "open type"
        } else {
            "open"
        };
        for &(name, parameters) in functions {
            names.push((String::new(), format!("{owner}.{name}"), parameters));
            names.push((format!("{open} {owner}"), name.to_string(), parameters));
        }
    }
    names.extend(OTHERS.map(|(name, parameters)| (String::new(), name.to_string(), parameters)));

    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let (mut sites, mut uses) = (Vec::new(), Vec::new());
    for (i, (open, name, parameters)) in names.iter().enumerate() {
        file.line(&format!("module M{i} ="));
        if !open.is_empty() {
            file.line(&format!("    {open}"));
        }
        for written in [None, Some(1), Some(2), Some(3), Some(4)] {
            let kinds = parameters.chars().chain(std::iter::repeat('t'));
            let arguments: Vec<&str> = kinds
                .take(written.unwrap_or_default())
                .map(|kind| if kind == 'm' { "Lib.Measures.m" } else { "int" })
                .collect();
            let arguments = match written {
                None => String::new(),
                Some(_) => format!("<{}>", arguments.join(", ")),
            };
            let n = uses.len();
            let head = format!("    let u{n} () = ");
            let start = u32::try_from(file.text.len() + head.len()).expect("a short file");
            file.line(&format!("{head}{name}{arguments}"));
            sites.push(Site {
                file: 0,
                range: TextRange::at(start.into(), TextSize::of(name.as_str())),
                label: format!("`{name}{arguments}` after `{open}`"),
            });
            uses.push(Use {
                name: format!("{open} {name}"),
                written,
            });
        }
    }

    let dll = ensure_type_arguments_built();
    let env = env();
    let files = [("Use.fs", file.text)];
    let graded = grade_project_with_refs("type_arguments", &files, &sites, &[], &env, &[dll]);

    let mut wrong = graded.completeness_failures;
    // Whether borzoi answers for the name without type arguments.
    let mut is_known: BTreeMap<&str, bool> = BTreeMap::new();
    let (mut found, mut lost, mut left) = (0, 0, BTreeSet::new());
    for (g, u) in graded.sites.iter().zip(&uses) {
        let fsharps = g.record_use.as_ref().and_then(|u| u.full_name.as_deref());
        let fsharps = fsharps.map(|name| name.replace("``", ""));
        let ours = match g.ours {
            OurVerdict::Declined => None,
            OurVerdict::Assembly(Resolution::Member { parent, idx }) => Some(format!(
                "{}.{}",
                env.entity_full_name(parent),
                env.member_display_name(parent, idx)
            )),
            ref other => panic!("{}: {other:?}", g.label),
        };
        if u.written.is_none() {
            is_known.insert(&u.name, ours.is_some());
        }
        match (ours, fsharps) {
            (None, Some(_)) if !is_known[u.name.as_str()] => {}
            (ours, Some(fsharps)) if ours.as_ref() == Some(&fsharps) => found += 1,
            (Some(ours), None) => {
                left.insert(ours);
            }
            (None, None) => {
                assert!(g.errors.contains(&687), "{}: {:?}", g.label, g.errors);
                lost += 1;
            }
            (ours, fsharps) => wrong.push(format!("{}: {ours:?}, F#'s {fsharps:?}", g.label)),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(found > 100 && lost > 80, "{found} and {lost}");
    assert_eq!(Vec::from_iter(left), LEFT);
}

/// Functions that borzoi still answers for, after a wrong number of type arguments. Their
/// types have a unit of measure, and the metadata doesn't say how many of their type
/// parameters are units.
const LEFT: [&str; 5] = [
    "Lib.Measures.one",
    "Lib.Measures.oneBeside",
    "Lib.Measures.oneUnused",
    "Lib.Measures.two",
    "Lib.Measures.twoBoth",
];

/// What borzoi and F# each have at every one of `sites` in `source`, which may have syntax
/// errors.
fn of_unfinished(
    label: &str,
    source: String,
    sites: &[Site],
) -> Vec<(Option<Resolution>, Option<NormalisedProjectUse>)> {
    let env = env();
    let parsed = parse(&source);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let (_, written) = fixture_tree(label, &[("Use.fs", source.as_str())]);
    let paths: Vec<&Path> = written.iter().map(|(path, _)| path.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[ensure_type_arguments_built()]);
    let uses = parse_fcs_uses_project(&json, &written).remove(0).uses;
    let at = |range: TextRange| {
        let (start, end) = (range.start().into(), range.end().into());
        let found = uses.iter().find(|u| (u.start, u.end) == (start, end));
        let ours = resolved.resolution_at(range);
        let ours = ours.filter(|ours| !matches!(ours, Resolution::Deferred(_)));
        (ours, found.cloned())
    };
    sites.iter().map(|site| at(site.range)).collect()
}

/// Type arguments of which some are missing, as while one types them. F# counts a gap as
/// one.
const GAPS: [&str; 6] = ["<int,>", "<int, >", "<,>", "<,int>", "<int,,int>", "<,,>"];

#[test]
fn a_missing_type_argument_counts() {
    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let mut sites = Vec::new();
    for name in ["one", "two", "three"] {
        for gaps in GAPS {
            let n = sites.len();
            let name = format!("Lib.Functions.{name}");
            let declaration = format!("let u{n} () = {name}{gaps}");
            file.probe(&declaration, &name, format!("{name}{gaps}"), &mut sites);
        }
    }
    let mut answered = 0;
    for (found, site) in (of_unfinished("type_gaps", file.text, &sites).iter()).zip(&sites) {
        let (ours, fsharps) = found;
        assert_eq!(ours.is_some(), fsharps.is_some(), "{}", site.label);
        answered += usize::from(ours.is_some());
    }
    assert_eq!(answered, 6);
}

/// The argument keeps its answers, whatever the type arguments. To a method, `flag = true`
/// would be a named argument.
#[test]
fn an_argument_after_a_wrong_number_of_type_arguments_keeps_its_answer() {
    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let mut sites = Vec::new();
    for (n, arguments) in ["<int, int>", "<int>", "<int,>"].into_iter().enumerate() {
        let declaration =
            format!("let u{n} (flag: bool) = Lib.Functions.twoUnused{arguments}(flag = true)");
        let label = format!("`flag` after `{arguments}`");
        file.probe(&declaration, "flag = ", label, &mut sites);
        let site = sites.last_mut().expect("a site");
        site.range = TextRange::at(site.range.start(), TextSize::of("flag"));
    }
    for (found, site) in
        (of_unfinished("type_arguments_then", file.text, &sites).iter()).zip(&sites)
    {
        assert!(
            matches!(found.0, Some(Resolution::Local(_))),
            "{}",
            site.label
        );
    }
}
