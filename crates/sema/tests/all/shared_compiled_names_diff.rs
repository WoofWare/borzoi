//! Functions of a library that share a compiled name.
//!
//! ```fsharp
//! [<CompiledName("Add")>]
//! let addInts (a: int) (b: int) = a + b
//!
//! [<CompiledName("Add")>]
//! let addTexts (a: string) (b: string) = a + b
//! ```
//!
//! Both methods are called `Add`, and F# code uses the names `addInts` and
//! `addTexts`. A reader that mixes them up still gives two methods and two
//! names. So each function of the library (`tests/fixtures/shared_compiled_names_env`)
//! has its F# name in a `[<Description>]` as well, which the F# compiler writes on
//! the function's own method, and the reader doesn't look at.
//!
//! - [`each_method_has_the_name_of_its_own_function`] looks at every method.
//! - [`a_use_goes_to_the_method_of_its_function`] uses each name by each way to
//!   reach it, a bare one where an older declaration has the name too.
//! - [`a_use_means_what_it_means_to_fsharp`] compares what is said of each use
//!   with F#.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use borzoi_assembly::test_support::method_descriptions;
use borzoi_assembly::{
    Access, Ecma335Assembly, EcmaView, Entity, EntityKind, FSharpConstraints, Member, MethodLike,
    ValFacts,
};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{AssemblyEnv, Resolution};

use crate::common::use_grade::{FileBuilder, OurVerdict, Site, grade_project_with_refs};
use crate::common::{
    ensure_shared_compiled_names_built, ensure_system_runtime_dll, fsharp_core_bytes,
};
use crate::infer_operators_diff::{Row, check_against};

/// A method of a module of the library.
struct Method {
    module: String,
    /// The F# name of the function or member that it is compiled from.
    own: String,
    is_member: bool,
    read: MethodLike,
}

impl Method {
    /// The F# name that the reader gives it.
    fn name(&self) -> &str {
        self.read.source_name.as_ref().unwrap_or(&self.read.name)
    }

    fn is_public(&self) -> bool {
        self.read.access == Access::Public
    }

    fn is_told_apart(&self) -> bool {
        !NOT_TOLD_APART.contains(&(&self.module, &self.own))
    }
}

/// Every method of every module.
fn methods(dll: &Path) -> Vec<Method> {
    fn walk(entity: Entity, path: &[String], whose: &BTreeMap<u32, String>, out: &mut Vec<Method>) {
        let path = [path, &[entity.name]].concat();
        if entity.kind == EntityKind::Module {
            for member in entity.members {
                let Member::Method(read) = member else {
                    continue;
                };
                let own = (whose.get(&read.metadata_token))
                    .unwrap_or_else(|| panic!("{path:?}: nothing says whose {read:?} is"));
                let member = own.strip_prefix("member ");
                out.push(Method {
                    module: path.join("."),
                    own: member.unwrap_or(own).to_string(),
                    is_member: member.is_some(),
                    read: *read,
                });
            }
        }
        for nested in entity.nested_types {
            walk(nested, &path, whose, out);
        }
    }
    let bytes = std::fs::read(dll).expect("read the library");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the library");
    let whose = method_descriptions(&view);
    let mut out = Vec::new();
    for entity in view.enumerate_type_defs().expect("read the types") {
        let namespace = entity.namespace.clone();
        walk(entity, &namespace, &whose, &mut out);
    }
    let read: BTreeSet<u32> = out.iter().map(|m| m.read.metadata_token).collect();
    let left_out: Vec<&String> = (whose.iter())
        .filter(|(token, _)| !read.contains(token))
        .map(|(_, own)| own)
        .collect();
    // An inline function with a member constraint has a second method, which F# code can't
    // name.
    assert_eq!(left_out, ["needAdd"]);
    out
}

/// The public functions and members that the reader can't tell from others of their
/// compiled names, by module. One of each group is an extension member or an active
/// pattern, or F# rejects any use of it. Their methods have the compiled names alone.
const NOT_TOLD_APART: [(&str, &str); 22] = [
    ("Lost.Dotted", "Bar"),
    ("Lost.Dotted", "Foo"),
    ("Lost.Dotted", "String.Bar.Static"),
    ("Lost.Dotted", "String.Foo"),
    ("Lost.Extensions", "GrowBy"),
    ("Lost.Extensions", "GrowTo"),
    ("Lost.Extensions", "growBool"),
    ("Lost.Patterns", "|IsAbove|_|"),
    ("Lost.Patterns", "|IsBelow|_|"),
    ("Lost.Patterns", "|IsBetween|_|"),
    ("Lost.Patterns", "|IsOver|_|"),
    ("Lost.Patterns", "|IsUnder|_|"),
    ("Lost.Rejected", "goneAny"),
    ("Lost.Rejected", "goneNot"),
    ("Lost.Rejected", "refuseAny"),
    ("Lost.Rejected", "refuseNot"),
    ("Lost.Shapes", "mixTwo"),
    ("Lost.Shapes", "|Mixed|_|"),
    ("Lost.Swapped", "Post"),
    ("Lost.Swapped", "String.Post"),
    ("Lost.TwoClaims", "Bar"),
    ("Lost.TwoClaims", "foo"),
];

/// The library's operators, each as the metadata names it and as F# code writes it.
const OPERATORS: [(&str, &str); 2] = [("op_PlusPlusPlus", "+++"), ("op_PlusMinusMinus", "+--")];

fn as_written(name: &str) -> &str {
    let operator = OPERATORS.iter().find(|(compiled, _)| *compiled == name);
    operator.map_or(name, |(_, written)| written)
}

#[test]
fn each_method_has_the_name_of_its_own_function() {
    let methods = methods(ensure_shared_compiled_names_built());
    let mut wrong = Vec::new();
    let mut not_told = BTreeSet::new();
    for m in &methods {
        let here = || format!("{}: {} has the name {}", m.module, m.own, m.name());
        // Without a place, the reader has the compiled name and doesn't know that it is the
        // function's too.
        let is_known = m.is_member || m.read.definition_range.is_some();
        if m.name() == m.own && (is_known || !m.is_public()) {
            continue;
        } else if m.read.source_name.is_some() {
            wrong.push(here());
        } else if m.is_public() {
            not_told.insert((m.module.as_str(), m.own.as_str()));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
    assert_eq!(Vec::from_iter(not_told), NOT_TOLD_APART);
    assert!(methods.len() > 80, "only {} methods", methods.len());
}

#[test]
fn each_method_has_its_own_functions_documentation_place_and_rules() {
    let dll = ensure_shared_compiled_names_built();
    let (mut documentation, mut rules) = (BTreeSet::new(), BTreeSet::new());
    let mut sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in methods(dll) {
        let name = m.name().to_string();
        if m.module == "Lost.Rules" {
            let ValFacts::Read(facts) = &m.read.val_facts else {
                panic!("{name}: {:?}", m.read.val_facts)
            };
            let free = (m.read.generic_parameters.iter())
                .all(|p| p.fsharp_constraints == FSharpConstraints::Free);
            rules.insert((
                name.clone(),
                !free,
                facts.compiler_message.is_some(),
                facts.requires_explicit_type_arguments,
            ));
        }
        if let Some(key) = &m.read.xml_doc_sig {
            documentation.insert((name.clone(), key.clone()));
        }
        if m.is_public() && !m.is_member && m.is_told_apart() {
            let at = m.read.definition_range.as_ref().expect("a place");
            let source = sources.entry(at.file.clone()).or_insert_with(|| {
                let text = std::fs::read_to_string(&at.file).expect("read a source file");
                text.lines().map(str::to_string).collect()
            });
            let there = &source[at.start_line as usize - 1][at.start_column as usize..];
            let there = there.trim_start_matches(['`', '(']);
            assert!(there.starts_with(as_written(&m.own)), "{}: {there}", m.own);
        }
    }
    let documentation: Vec<(&str, &str)> = documentation
        .iter()
        .map(|(name, key)| (name.as_str(), key.as_str()))
        .collect();
    assert_eq!(
        documentation,
        [
            ("Note", "M:Lost.Documented.Note(System.Boolean)"),
            ("Note", "M:Lost.Documented.Note(System.Char)"),
            ("addFloats", "M:Lost.Sums.Add(System.Double,System.Double)"),
            ("addInts", "M:Lost.Sums.Add(System.Int32,System.Int32)"),
            ("addTexts", "M:Lost.Sums.Add(System.String,System.String)"),
            ("firstPick", "M:Lost.Signed.Pick(System.Int32)"),
            ("lastPick", "M:Lost.Signed.Pick(System.String)"),
            ("noteInt", "M:Lost.Documented.Note(System.Int32)"),
            ("noteText", "M:Lost.Documented.Note(System.String)"),
        ]
    );
    // Whether it has a constraint, a message, and type arguments to write.
    let expected = [
        ("ruleEquality", true, false, false),
        ("ruleExplicit", false, false, true),
        ("ruleNone", false, false, false),
    ];
    assert_eq!(
        rules,
        BTreeSet::from(expected.map(|(name, a, b, c)| (name.to_string(), a, b, c)))
    );
}

/// The active patterns of `Lost.Patterns`, each with a use of its parameter.
const PATTERNS: [(&str, &str); 3] = [("IsOver", "1"), ("IsBelow", "1L"), ("IsBetween", "\"one\"")];

/// The uses of names in [`NOT_TOLD_APART`] that borzoi doesn't know that the
/// module has, so a bare use goes to an older function of the name.
const GOES_TO_AN_OLDER_ONE: [&str; 6] = [
    "open Lost.Extensions.growBool",
    "open Lost.Shapes.mixTwo",
    "open Lost.TwoClaims.foo",
    "pattern IsOver",
    "pattern IsBelow",
    "pattern IsBetween",
];

/// `name` as F# code writes it.
fn written(name: &str) -> String {
    if name.contains('.') {
        format!("``{name}``")
    } else {
        name.to_string()
    }
}

#[test]
fn a_use_goes_to_the_method_of_its_function() {
    let dll = ensure_shared_compiled_names_built();
    let bytes = std::fs::read(dll).expect("read the library");
    let views = [
        Ecma335Assembly::parse(fsharp_core_bytes()).expect("parse FSharp.Core"),
        Ecma335Assembly::parse(&bytes).expect("parse the library"),
    ];
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");

    let methods = methods(dll);
    let functions: Vec<&Method> = methods
        .iter()
        .filter(|m| m.is_public() && !m.is_member && !m.own.starts_with('|'))
        // F# rejects a plain use of some of these.
        .filter(|m| !["Helpers", "Lost.Rules", "Lost.Rejected"].contains(&m.module.as_str()))
        .filter(|m| !m.read.signature.parameters.iter().any(|p| p.is_byref))
        .collect();

    let mut old = FileBuilder::new(0);
    old.line("module Old");
    for name in functions.iter().map(|m| &m.own) {
        old.line(&format!("let {} = \"old\"", written(name)));
    }
    let mut old_patterns = FileBuilder::new(1);
    old_patterns.line("module OldPatterns");
    for (case, _) in PATTERNS {
        old_patterns.line(&format!("let (|{case}|_|) (n: int) = Some \"old\""));
    }

    let mut files = vec![
        ("Old.fs".to_string(), old.text),
        ("OldPatterns.fs".to_string(), old_patterns.text),
    ];
    let mut sites: Vec<Site> = Vec::new();
    // What each use should go to, and the name at the end of it, which is
    // where borzoi says what a dotted name is.
    let mut expected: BTreeMap<String, &Method> = BTreeMap::new();
    let mut last_names: BTreeMap<String, String> = BTreeMap::new();
    let modules: BTreeSet<&String> = functions.iter().map(|m| &m.module).collect();
    for (m, module) in modules.into_iter().enumerate() {
        let short = module.strip_prefix("Lost.").expect("a module of Lost");
        // How a file reaches the module, and what goes in front of a name in it.
        let routes = [
            ("open", format!("open {module}"), String::new()),
            ("path", String::new(), format!("{module}.")),
            ("part", "open Lost".to_string(), format!("{short}.")),
        ];
        // F# opens this one with its namespace.
        let by_itself =
            (short == "Auto").then(|| ("itself", "open Lost".to_string(), String::new()));
        for (route, open, prefix) in routes.into_iter().chain(by_itself) {
            let mut file = FileBuilder::new(files.len());
            file.line(&format!("module Use{m}{route}"));
            // A dotted name says which module it means, so the older names
            // matter only to a bare one.
            if prefix.is_empty() {
                file.line("open Old");
            }
            file.line(&open);
            for (i, function) in functions.iter().filter(|f| f.module == *module).enumerate() {
                let name = &function.own;
                let label = format!("{route} {module}.{name}");
                let last = written(name);
                let text = format!("{prefix}{last}");
                file.probe(
                    &format!("let u{i} () = {text}"),
                    &text,
                    label.clone(),
                    &mut sites,
                );
                last_names.insert(label.clone(), last);
                if function.is_told_apart() {
                    expected.insert(label, function);
                }
            }
            files.push((format!("Use{m}{route}.fs"), file.text));
        }
    }
    let mut file = FileBuilder::new(files.len());
    file.line("module UsePatterns");
    file.line("open OldPatterns");
    file.line("open Lost.Patterns");
    for (i, (case, parameter)) in PATTERNS.into_iter().enumerate() {
        file.probe(
            &format!("let p{i} n = match n with {case} {parameter} m -> m + 1 | _ -> 0"),
            case,
            format!("pattern {case}"),
            &mut sites,
        );
    }
    files.push(("UsePatterns.fs".into(), file.text));
    let files: Vec<(&str, String)> = files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let graded =
        grade_project_with_refs("shared_compiled_names", &files, &sites, &[], &env, &[dll]);
    let mut failures = graded.completeness_failures;
    let mut answered = 0;
    let mut to_an_older_one = Vec::new();
    for (g, site) in graded.sites.iter().zip(&sites) {
        assert!(
            g.errors.is_empty(),
            "F# rejects {}: {:?}",
            g.label,
            g.errors
        );
        assert_eq!(g.record, None, "{}: F# goes to the older name", g.label);
        let ours = match (&g.ours, last_names.get(&g.label)) {
            (OurVerdict::Declined, Some(last)) => {
                let end = site.range.end();
                let last = TextRange::new(end - TextSize::of(last.as_str()), end);
                graded.proj.file(site.file).resolution_at(last)
            }
            (OurVerdict::Assembly(r), _) => Some(*r),
            (OurVerdict::Declined, None) => None,
            (OurVerdict::Committed(..), _) if expected.contains_key(&g.label) => {
                failures.push(format!("{}: ours {:?}", g.label, g.ours));
                continue;
            }
            (OurVerdict::Committed(..), _) => {
                to_an_older_one.push(g.label.as_str());
                continue;
            }
        };
        match (ours, expected.get(&g.label)) {
            (Some(Resolution::Member { parent, idx }), Some(function)) => {
                answered += 1;
                let found = env.member_at(parent, idx);
                if *found != Member::Method(Box::new(function.read.clone())) {
                    failures.push(format!("{}: ours {found:?}", g.label));
                }
            }
            (None | Some(Resolution::Deferred(_) | Resolution::Unresolved), None) => {}
            (ours, _) => failures.push(format!("{}: ours {ours:?}", g.label)),
        }
    }
    assert_eq!(to_an_older_one, GOES_TO_AN_OLDER_ONE);
    assert!(
        failures.is_empty(),
        "{} of {} uses:\n{}",
        failures.len(),
        graded.sites.len(),
        failures.join("\n")
    );
    assert_eq!(answered, expected.len());
}

/// What a method says of its function besides its name: how its arguments are
/// grouped, what its types must satisfy, whether F# accepts a use at all. borzoi uses
/// each of those once it knows the function, so each is in here, in functions that
/// share a compiled name: the function, its arguments, and one of another type.
const FUNCTIONS: [(&str, &[&str], &str); 34] = [
    ("Sums.addInts", &["1", "2"], "'c'"),
    ("Sums.addTexts", &["\"s\"", "\"t\""], "'c'"),
    ("Results.length", &["[ 1 ]"], "'c'"),
    ("Results.longLength", &["[ 1 ]"], "'c'"),
    ("Groups.joinCurried", &["1", "\"s\""], "'c'"),
    ("Groups.joinTupled", &["(\"s\", 1)"], "'c'"),
    ("Groups.joinLater", &["true", "false"], "'c'"),
    ("Groups.joinUnit", &["()"], "'c'"),
    ("Tuples.packPlain", &["1"], "'c'"),
    ("Tuples.packStruct", &["1"], "'c'"),
    ("Tuples.packOne", &["1"], "'c'"),
    ("Returns.backInt", &["1", "2"], "'c'"),
    ("Returns.backText", &["\"s\"", "\"t\""], "'c'"),
    ("Measures.walkMetres", &["1.0<Lost.Measures.m>"], "1.0"),
    ("Measures.walkDistance", &["1.0<Lost.Measures.m>"], "1.0"),
    ("Measures.walkPlain", &["1.0"], "1.0<Lost.Measures.m>"),
    ("Measures.walkAny", &["1.0<Lost.Measures.m>"], "'c'"),
    ("Measures.walkTyped", &["1.0"], "1.0<Lost.Measures.m>"),
    ("Empty.askUnit", &["()"], "1"),
    ("Empty.askText", &["()"], "1"),
    ("Marked.markOld", &["1"], "'c'"),
    ("Marked.markNoted", &["\"s\""], "1"),
    ("Marked.markNew", &["'c'"], "1"),
    ("Marked.markNone", &["true"], "1"),
    ("Constraints.needComparison", &["1"], "id"),
    ("Constraints.needStruct", &["1"], "\"s\""),
    ("Constraints.needNull", &["\"s\""], "1"),
    ("Inline.needAdd", &["1"], "true"),
    ("Capitals.First", &["1"], "'c'"),
    ("Capitals.Second", &["\"s\""], "'c'"),
    ("Generics.makeOne", &["1"], "1"),
    ("Generics.makePair", &["(1, 'c')"], "'c'"),
    ("Generics.makeInt", &["1"], "'c'"),
    ("Rules.ruleEquality", &["1"], "id"),
];

/// More uses, each in a module and with a name that the file has.
const MORE: [(&str, &str); 28] = [
    ("Constraints", "needStruct<string> \"s\""),
    ("Generics", "makePair<int> (1, 'c')"),
    ("Empty", "askType<int>"),
    ("Empty", "askType"),
    ("Empty", "askType ()"),
    ("Measures", "walkTyped<int> 1.0"),
    ("Operators", "1 +++ 2"),
    ("Operators", "\"s\" +-- \"t\""),
    ("Operators", "List.map ((+++) 1) [ 2 ]"),
    ("Operators", "(+--)"),
    ("Operators", "1 +-- 2"),
    ("Rules", "ruleExplicit<int> 1"),
    ("Rules", "ruleExplicit 1"),
    ("Rules", "ruleExplicit"),
    ("Generics", "makeOne<int> 1"),
    ("Generics", "makeInt<int> 1"),
    ("References", "let mutable x = 1 in readReference &x"),
    ("References", "let mutable x = 1 in readValue x"),
    ("References", "readReference 1"),
    ("Capitals", "match 1 with First -> First | _ -> 2"),
    ("Capitals", "match 1 with First x -> x | _ -> 2"),
    (
        "Patterns",
        "match 1 with IsOver limit n -> (limit, n) | _ -> (limit, 2)",
    ),
    ("Patterns", "match 1 with IsBetween text n -> n | _ -> 2"),
    ("Patterns", "(|IsOver|_|) 1 2"),
    ("Rejected", "refuseAny 1"),
    ("Rejected", "refuseNot 1"),
    ("Rejected", "goneAny 1"),
    ("Rejected", "goneNot 1"),
];

/// Each function in every kind of use, compared with F# in the type of each
/// expression and new name, and in where each name goes.
#[test]
fn a_use_means_what_it_means_to_fsharp() {
    let dll = ensure_shared_compiled_names_built();
    let system_runtime = ensure_system_runtime_dll();
    let bytes: Vec<Vec<u8>> = [
        system_runtime.as_path(),
        &system_runtime.with_file_name("netstandard.dll"),
        dll,
    ]
    .into_iter()
    .map(|path| std::fs::read(path).expect("read a library"))
    .collect();
    let views: Vec<Ecma335Assembly> = std::iter::once(fsharp_core_bytes())
        .chain(bytes.iter().map(Vec::as_slice))
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");

    // The uses of each module, and the application to one argument in them, which
    // is where borzoi gives a type.
    let mut programs: BTreeMap<&str, Vec<(String, Option<String>)>> = BTreeMap::new();
    for (path, arguments, other) in FUNCTIONS {
        let (module, f) = path.split_once('.').expect("a function of a module");
        let (one, all) = (format!("{f} {}", arguments[0]), arguments.join(" "));
        let uses = programs.entry(module).or_default();
        uses.push((one.clone(), Some(one.clone())));
        for text in [
            f.to_string(),
            format!("{f} {all}"),
            format!("({f}) {all}"),
            format!("{} |> {f}", arguments[0]),
            format!("List.map {f} [ {} ]", arguments[0]),
            format!("let g = {f} in g {all}"),
            format!("fun p -> ({f} p, p)"),
            format!("match {one} with r -> (r, 1)"),
            format!("({one}, limit)"),
            format!("{f} {other}"),
            format!("{other} |> {f}"),
            format!("fun p -> ({f} p, p = {other})"),
            format!("{f} {all} 'x'"),
        ] {
            uses.push((text, None));
        }
    }
    for (module, text) in MORE {
        programs
            .entry(module)
            .or_default()
            .push((text.into(), None));
    }

    let (mut wrong, mut typed, mut untyped) = (Vec::new(), 0, Vec::new());
    for (module, uses) in programs {
        let mut file = FileBuilder::new(0);
        file.line(&format!("module Use{module}"));
        // Older ones of the same names, and two that a pattern can name.
        file.line("module Old =");
        for (path, ..) in FUNCTIONS.iter().filter(|f| f.0.starts_with(module)) {
            let name = path.rsplit('.').next().expect("a name");
            file.line(&format!("    let {name} (a: decimal) (b: decimal) = a"));
        }
        file.line("    let limit = \"limit\"");
        file.line("    let text = 1.5M");
        file.line("open Old");
        file.line(&format!("open Lost.{module}"));
        let (mut rows, mut sites) = (Vec::new(), Vec::new());
        for (i, (text, application)) in uses.iter().enumerate() {
            let head = format!("let u{i} () = ");
            let start = file.text.len() + head.len();
            if application.is_some() {
                let range = (start, start + text.len());
                rows.push((Row { range, synth: true }, text.clone()));
            }
            // Every name in it, and every operator of the library.
            let is_name = |c: char| c.is_alphanumeric() || c == '_';
            let names = text
                .split(|c| !is_name(c))
                .filter(|w| w.starts_with(char::is_alphabetic));
            let operators = OPERATORS.iter().flat_map(|(_, op)| text.matches(op));
            for word in names.chain(operators) {
                // Where it is in `text`, which it is a part of.
                let at = word.as_ptr() as usize - text.as_ptr() as usize;
                let from = u32::try_from(start + at).expect("a short file");
                sites.push(Site {
                    file: 0,
                    range: TextRange::at(from.into(), TextSize::of(word)),
                    label: format!("`{word}` in `{text}`"),
                });
            }
            file.line(&format!("{head}{text}"));
        }
        let only_rows: Vec<Row> = rows.iter().map(|(row, _)| *row).collect();
        let label = format!("shared_compiled_names_{}", module.to_lowercase());
        let checked = check_against((&env, vec![dll]), &label, &file.text, &only_rows, false)
            .expect("F# reads the file");
        for (row, text) in rows {
            if checked.committed_rows.contains(&row.range) {
                typed += 1;
            } else {
                untyped.push(text);
            }
        }

        let files = [("Use.fs", file.text)];
        let graded = grade_project_with_refs(&label, &files, &sites, &[], &env, &[dll]);
        wrong.extend(graded.completeness_failures);
        for (g, site) in graded.sites.iter().zip(&sites) {
            // F# records nothing at a name with type arguments of its own that it rejects.
            // There, borzoi names any function that it reads, whatever its compiled name.
            let has_rejected_arguments = !g.errors.is_empty()
                && g.record_use.is_none()
                && files[0].1[usize::from(site.range.end())..].starts_with('<');
            let fsharps = g.record_use.as_ref().and_then(|u| u.full_name.as_deref());
            let is_right = match g.ours {
                OurVerdict::Declined => true,
                OurVerdict::Committed(file, range) => g.record == Some((file, range)),
                OurVerdict::Assembly(Resolution::Member { parent, idx }) => {
                    let name = as_written(env.member_display_name(parent, idx));
                    let parent = env.entity_full_name(parent);
                    !parent.starts_with("Lost.")
                        || fsharps == Some(format!("{parent}.{name}").as_str())
                        || fsharps == Some(format!("{parent}.({name})").as_str())
                        || has_rejected_arguments && files[0].1[site.range] == *name
                }
                OurVerdict::Assembly(_) => true,
            };
            if !is_right {
                wrong.push(format!(
                    "{module}: {}: {:?}, F#'s {:?}",
                    g.label, g.ours, g.record_use
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(typed >= 15, "only {typed} have a type");
    assert_eq!(untyped, UNTYPED);
}

/// The applications that borzoi gives no type: F#'s has a constraint, a unit of
/// measure or a tuple that borzoi doesn't read from the method.
const UNTYPED: [&str; 8] = [
    "needStruct 1",
    "needNull \"s\"",
    "needAdd 1",
    "walkMetres 1.0<Lost.Measures.m>",
    "walkDistance 1.0<Lost.Measures.m>",
    "walkAny 1.0<Lost.Measures.m>",
    "packStruct 1",
    "packOne 1",
];
