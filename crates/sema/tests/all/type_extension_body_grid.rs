//! Names inside the members of a type extension, `type T with member …`
//! (#2466), held to F#.
//!
//! Such a member sees what is around the extension, its own parameters and
//! local values, and the type parameters of the extension's header. It sees
//! something of `T` only where the same module of the same file declares `T`:
//! then `T`'s union cases and constructor hide earlier names. The type's own
//! constructor parameters and `let` fields are never in scope.
//!
//! The grid crosses the extended type ([`TARGETS`]) with the kind of member
//! ([`MEMBERS`]). Around each extension are values named like everything that
//! the type declares, so that taking one for the other shows. Wherever we
//! answer, F# must give the same answer, over every name in the members that
//! doesn't follow a dot. The manifest has the names that we don't answer.

use std::collections::BTreeMap;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{FileBuilder, OurVerdict, Site, grade_project_with_refs};
use crate::common::{ensure_fsharp_core_dll, ensure_system_runtime_dll};
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_oracle_harness::manifest::Manifest;

/// Where the extended type is declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// A library, or an earlier file of the project.
    Elsewhere,
    /// An earlier file of the project that this one doesn't open.
    Unopened,
    /// This file, in the extension's own `module rec`, after the extension. An
    /// earlier file, which this one opens, has a class of the name too.
    Later,
    /// This file, in another module.
    OtherModule,
    /// This file, in the extension's own module.
    SameModule,
}

/// An extended type. `@` stands for the cell's number.
struct Target {
    label: &'static str,
    place: Place,
    /// Its declaration, if the program makes it: in an earlier file for
    /// [`Place::Elsewhere`] and [`Place::Unopened`].
    declaration: &'static str,
    /// The extension's header.
    header: &'static str,
}

const CLASS: &str = "type T@(first: int) =\n    let field = first\n    member _.Known = field\n";
const GENERIC_CLASS: &str =
    "type T@<'a>(first: 'a) =\n    let field = first\n    member _.Known = field\n";
const UNION: &str = "type T@ =\n    | First\n    | Second of int\n";
const GENERIC_UNION: &str = "type T@<'a> =\n    | First\n    | Second of 'a\n";
const RECORD: &str = "type T@ = { first: int; field: int }\n";
const INTERFACE: &str = "type T@ =\n    abstract Known: int\n";
const ENUM: &str = "type T@ =\n    | First = 0\n    | Second = 1\n";
const DELEGATE: &str = "type T@ = delegate of int -> int\n";
const EXCEPTION: &str = "exception T@ of first: int\n";
const ABBREVIATION: &str = "type T@ = System.Text.StringBuilder\n";
const GENERIC_ABBREVIATION: &str = "type T@<'a> = System.Collections.Generic.List<'a>\n";
const PRIVATE_CLASS: &str = "type private T@(first: int) =\n    member _.Known = first\n";
const OPENS_ITSELF: &str =
    "[<AutoOpen>]\ntype T@ =\n    static member first = 1\n    static member First = 1\n";
/// A class of another module, then an exception of the name.
const HIDDEN_BY_EXCEPTION: &str = "module Earlier@ =\n    type T@(first: int) =\n        member _.Known = first\nopen Earlier@\nexception T@ of first: int\n";
const MODULE: &str = "module T@ =\n    let first = 1\n";

const fn target(
    label: &'static str,
    place: Place,
    declaration: &'static str,
    header: &'static str,
) -> Target {
    Target {
        label,
        place,
        declaration,
        header,
    }
}

const TARGETS: &[Target] = &[
    target(
        "library class",
        Place::Elsewhere,
        "",
        "System.Text.StringBuilder",
    ),
    target(
        "opened library class",
        Place::Elsewhere,
        "",
        "StringBuilder",
    ),
    target("library struct", Place::Elsewhere, "", "System.DateTime"),
    target(
        "library interface",
        Place::Elsewhere,
        "",
        "System.IDisposable",
    ),
    target("library enum", Place::Elsewhere, "", "System.DayOfWeek"),
    target("string", Place::Elsewhere, "", "System.String"),
    target(
        "generic library class",
        Place::Elsewhere,
        "",
        "System.Collections.Generic.List<'a>",
    ),
    target(
        "generic library class with a renamed parameter",
        Place::Elsewhere,
        "",
        "System.Collections.Generic.List<'other>",
    ),
    target("list", Place::Elsewhere, "", "List<'a>"),
    target("option", Place::Elsewhere, "", "Option<'a>"),
    target("class of an earlier file", Place::Elsewhere, CLASS, "T@"),
    target(
        "class of an earlier file, by its path",
        Place::Elsewhere,
        CLASS,
        "Earlier@.T@",
    ),
    target(
        "generic class of an earlier file",
        Place::Elsewhere,
        GENERIC_CLASS,
        "T@<'a>",
    ),
    target("union of an earlier file", Place::Elsewhere, UNION, "T@"),
    target(
        "generic union of an earlier file",
        Place::Elsewhere,
        GENERIC_UNION,
        "T@<'a>",
    ),
    target("record of an earlier file", Place::Elsewhere, RECORD, "T@"),
    target(
        "interface of an earlier file",
        Place::Elsewhere,
        INTERFACE,
        "T@",
    ),
    target("class of another module", Place::OtherModule, CLASS, "T@"),
    target("union of another module", Place::OtherModule, UNION, "T@"),
    target(
        "union of another module, by its path",
        Place::OtherModule,
        UNION,
        "Earlier@.T@",
    ),
    target("record of another module", Place::OtherModule, RECORD, "T@"),
    target(
        "interface of another module",
        Place::OtherModule,
        INTERFACE,
        "T@",
    ),
    target(
        "generic union of another module",
        Place::OtherModule,
        GENERIC_UNION,
        "T@<'a>",
    ),
    target(
        "generic union of another module, by its compiled name",
        Place::OtherModule,
        GENERIC_UNION,
        "``T@`1``<'a>",
    ),
    target("class of the same module", Place::SameModule, CLASS, "T@"),
    target("union of the same module", Place::SameModule, UNION, "T@"),
    target("record of the same module", Place::SameModule, RECORD, "T@"),
    target(
        "generic class of the same module",
        Place::SameModule,
        GENERIC_CLASS,
        "T@<'a>",
    ),
    target(
        "generic union of the same module",
        Place::SameModule,
        GENERIC_UNION,
        "T@<'a>",
    ),
    target("enum of an earlier file", Place::Elsewhere, ENUM, "T@"),
    target("enum of another module", Place::OtherModule, ENUM, "T@"),
    target("enum of the same module", Place::SameModule, ENUM, "T@"),
    target(
        "delegate of an earlier file",
        Place::Elsewhere,
        DELEGATE,
        "T@",
    ),
    target(
        "delegate of another module",
        Place::OtherModule,
        DELEGATE,
        "T@",
    ),
    target(
        "delegate of the same module",
        Place::SameModule,
        DELEGATE,
        "T@",
    ),
    target(
        "exception of an earlier file",
        Place::Elsewhere,
        EXCEPTION,
        "T@",
    ),
    target(
        "exception of another module",
        Place::OtherModule,
        EXCEPTION,
        "T@",
    ),
    target(
        "exception of the same module",
        Place::SameModule,
        EXCEPTION,
        "T@",
    ),
    target(
        "abbreviation of an earlier file",
        Place::Elsewhere,
        ABBREVIATION,
        "T@",
    ),
    target(
        "abbreviation of another module",
        Place::OtherModule,
        ABBREVIATION,
        "T@",
    ),
    target(
        "abbreviation of the same module",
        Place::SameModule,
        ABBREVIATION,
        "T@",
    ),
    target(
        "generic abbreviation of an earlier file",
        Place::Elsewhere,
        GENERIC_ABBREVIATION,
        "T@<'a>",
    ),
    target(
        "generic abbreviation of another module",
        Place::OtherModule,
        GENERIC_ABBREVIATION,
        "T@<'a>",
    ),
    target(
        "generic abbreviation of the same module",
        Place::SameModule,
        GENERIC_ABBREVIATION,
        "T@<'a>",
    ),
    target(
        "private class of an earlier file",
        Place::Elsewhere,
        PRIVATE_CLASS,
        "T@",
    ),
    target(
        "private class of another module",
        Place::OtherModule,
        PRIVATE_CLASS,
        "T@",
    ),
    target(
        "private class of the same module",
        Place::SameModule,
        PRIVATE_CLASS,
        "T@",
    ),
    target("module of an earlier file", Place::Elsewhere, MODULE, "T@"),
    target("module of another module", Place::OtherModule, MODULE, "T@"),
    target("module of the same module", Place::SameModule, MODULE, "T@"),
    target(
        "class of an earlier file that isn't opened",
        Place::Unopened,
        CLASS,
        "T@",
    ),
    target(
        "class of an earlier file that isn't opened, by its path",
        Place::Unopened,
        CLASS,
        "Earlier@.T@",
    ),
    target("nothing", Place::Elsewhere, "", "T@"),
    target("nothing at a path", Place::Elsewhere, "", "System.Text.T@"),
    target(
        "library class at the wrong arity",
        Place::Elsewhere,
        "",
        "StringBuilder<'a>",
    ),
    target(
        "generic library class at the wrong arity",
        Place::Elsewhere,
        "",
        "Option",
    ),
    target("int", Place::Elsewhere, "", "int"),
    target(
        "class of an earlier file, at the wrong arity",
        Place::Elsewhere,
        CLASS,
        "T@<'a>",
    ),
    target(
        "generic class of an earlier file, at the wrong arity",
        Place::Elsewhere,
        GENERIC_CLASS,
        "T@",
    ),
    target(
        "class of another module, at the wrong arity",
        Place::OtherModule,
        CLASS,
        "T@<'a>",
    ),
    target(
        "generic class of another module, at the wrong arity",
        Place::OtherModule,
        GENERIC_CLASS,
        "T@",
    ),
    target(
        "class of the same module, at the wrong arity",
        Place::SameModule,
        CLASS,
        "T@<'a>",
    ),
    target(
        "generic class of the same module, at the wrong arity",
        Place::SameModule,
        GENERIC_CLASS,
        "T@",
    ),
    target(
        "library module",
        Place::Elsewhere,
        "",
        "Microsoft.FSharp.Core.Operators",
    ),
    target(
        "class of another module that an exception hides",
        Place::SameModule,
        HIDDEN_BY_EXCEPTION,
        "T@",
    ),
    target(
        "class of an earlier file that opens itself",
        Place::Elsewhere,
        OPENS_ITSELF,
        "T@",
    ),
    target(
        "class of another module that opens itself",
        Place::OtherModule,
        OPENS_ITSELF,
        "T@",
    ),
    target(
        "class of the same module that opens itself",
        Place::SameModule,
        OPENS_ITSELF,
        "T@",
    ),
    target(
        "union further on in a recursive module",
        Place::Later,
        UNION,
        "T@",
    ),
    target(
        "exception further on in a recursive module",
        Place::Later,
        EXCEPTION,
        "T@",
    ),
];

/// Each member: its label, and its head up to the `=`. All have the parameter
/// `given`.
const MEMBERS: &[(&str, &str)] = &[
    ("method", "member this.Method@ (given: int) ="),
    ("method without parentheses", "member this.Bare@ given ="),
    (
        "curried method",
        "member this.Curried@ (given: int) (more: int) =",
    ),
    (
        "method of a pair",
        "member this.Pair@ (given: int, more: int) =",
    ),
    (
        "method with a pattern",
        "member this.Pattern@ ((given, more)) =",
    ),
    (
        "method with an optional argument",
        "member this.Optional@ (given: int, ?more: int) =",
    ),
    (
        "generic method",
        "member this.Generic@<'own> (given: int, own: 'own) =",
    ),
    ("inline method", "member inline this.Inline@ (given: int) ="),
    (
        "private method",
        "member private this.Private@ (given: int) =",
    ),
    ("method without a self", "member _.Selfless@ (given: int) ="),
    ("static method", "static member Static@ (given: int) ="),
    ("indexer", "member this.Item@ with get (given: int) ="),
];

/// The body of every member.
const BODY: &[&str] = &[
    "let local = given",
    "let nested argument = argument + local + given",
    "let shadowed = [ given ] |> List.map (fun item -> item + outer)",
    "let matched = match Some given with Some found -> found | None -> outer",
    "ignore (first, field, First, Second)",
    "let (typed: int) = defaultArg (Some local) 0",
    "for index in 0 .. local do ignore (index, shadowed, matched)",
    "nested typed + T@",
];

/// The names of [`BODY`] to look at, each at every place where it stands
/// alone in a member.
const NAMES: &[&str] = &[
    "given",
    "local",
    "nested",
    "argument",
    "item",
    "outer",
    "Some",
    "None",
    "found",
    "first",
    "field",
    "First",
    "Second",
    "int",
    "defaultArg",
    "index",
    "shadowed",
    "matched",
    "typed",
    "ignore",
    "T@",
    "|>",
    "this",
];

/// Whether `text` stands alone at `at` in `line`: not part of a longer name,
/// and not after a dot.
fn stands_alone(line: &str, at: usize, text: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '`';
    let before = line[..at].chars().next_back();
    let after = line[at + text.len()..].chars().next();
    if text.chars().any(|c| !part(c)) {
        return true;
    }
    !before.is_some_and(|c| part(c) || c == '.') && !after.is_some_and(part)
}

/// Our answers at a list of sites, held to F#'s.
struct Answers {
    /// Each that F# doesn't give, with what F# says.
    wrong: Vec<String>,
    /// How many sites of each label F# answers and we don't.
    unanswered: BTreeMap<String, usize>,
    answered: usize,
}

fn answers(name: &str, files: &[(&str, String)], sites: &[Site]) -> Answers {
    let env = env_of(&[
        ensure_fsharp_core_dll().as_path(),
        ensure_system_runtime_dll().as_path(),
        ensure_system_runtime_dll()
            .with_file_name("System.Collections.dll")
            .as_path(),
    ]);
    let graded = grade_project_with_refs(name, files, sites, &[], &env, &[]);

    let mut wrong = graded.completeness_failures;
    let mut unanswered: BTreeMap<String, usize> = BTreeMap::new();
    let mut answered = 0;
    for (site, at) in graded.sites.iter().zip(sites) {
        let theirs = site.record_use.as_ref();
        let right = match &site.ours {
            OurVerdict::Declined => {
                if theirs.is_some_and(|u| !u.is_from_definition) {
                    *unanswered.entry(site.label.clone()).or_default() += 1;
                }
                continue;
            }
            OurVerdict::Committed(file, range) => site.record == Some((*file, *range)),
            OurVerdict::Assembly(res) => theirs.is_some_and(|u| {
                // F# shows an operator, and our name is the compiled one.
                let mut u = u.clone();
                u.full_name = u.full_name.map(|n| n.replace("(|>)", "op_PipeRight"));
                agrees(&env, &graded.proj, &graded.paths, at.file, *res, &u)
            }),
        };
        answered += 1;
        if !right {
            wrong.push(format!(
                "{}: F# says {} (errors {:?}), ours {:?}",
                site.label,
                render_fcs(theirs),
                site.errors,
                site.ours
            ));
        }
    }
    Answers {
        wrong,
        unanswered,
        answered,
    }
}

#[test]
fn a_type_extensions_members_agree_with_fcs() {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut programs: Vec<(usize, &Target)> = Vec::new();
    for (index, target) in TARGETS.iter().enumerate() {
        let earlier = match target.place {
            Place::Elsewhere | Place::Unopened => target.declaration,
            Place::Later => CLASS,
            Place::OtherModule | Place::SameModule => "",
        };
        if !earlier.is_empty() {
            let text = format!("module Earlier@\n\n{earlier}");
            files.push((
                format!("Earlier{index}.fs"),
                text.replace('@', &index.to_string()),
            ));
        }
        programs.push((index, target));
    }
    let mut sites: Vec<Site> = Vec::new();
    for (index, target) in programs {
        let named = |text: &str| text.replace('@', &index.to_string());
        let mut file = FileBuilder::new(files.len());
        file.line(&named(match target.place {
            Place::Later => "module rec Program@",
            _ => "module Program@",
        }));
        file.line("open System.Text");
        let indented = |file: &mut FileBuilder, text: &str| {
            for line in text.lines() {
                file.line(&format!("    {line}"));
            }
        };
        match target.place {
            Place::Unopened => {}
            Place::Elsewhere if target.declaration.is_empty() => {}
            Place::Elsewhere | Place::Later => file.line(&named("open Earlier@")),
            Place::OtherModule => {
                file.line(&named("module Earlier@ ="));
                indented(&mut file, &named(target.declaration));
                file.line(&named("open Earlier@"));
            }
            Place::SameModule => {
                for line in named(target.declaration).lines() {
                    file.line(line);
                }
            }
        }
        for name in ["outer", "first", "field", "First", "Second", "T@"] {
            file.line(&named(&format!("let {name} = 1")));
        }
        for (member, head) in MEMBERS {
            file.line(&named(&format!("type {} with", target.header)));
            let lines = std::iter::once(format!("    {head}"))
                .chain(BODY.iter().map(|line| format!("        {line}")));
            for line in lines {
                let line = named(&line);
                for name in NAMES.iter().map(|name| named(name)) {
                    for (at, _) in line.match_indices(&name) {
                        if !stands_alone(&line, at, &name) {
                            continue;
                        }
                        // `site_in_next` takes the last place that the text is
                        // at, so give it the line up to there.
                        let mut site = file.site_in_next(
                            &line[..at + name.len()],
                            &name,
                            format!("{} / {member} / {name}", target.label),
                        );
                        site.label = site.label.replace(&index.to_string(), "@");
                        sites.push(site);
                    }
                }
                file.line(&line);
            }
        }
        if target.place == Place::Later {
            for line in named(target.declaration).lines() {
                file.line(line);
            }
        }
        files.push((named("Program@.fs"), file.text));
    }

    let files: Vec<(&str, String)> = files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let Answers {
        wrong,
        unanswered,
        answered,
    } = answers("type_extension_body_grid", &files, &sites);
    let lost: usize = unanswered.values().sum();
    eprintln!(
        "{} names: {answered} answered, {} wrong, {lost} without our answer",
        sites.len(),
        wrong.len(),
    );
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
    let entries = unanswered
        .iter()
        .map(|(label, n)| format!("{label} | {n}"))
        .collect::<Vec<_>>();
    check_manifest(
        "type_extension_body_grid",
        &Manifest::from_entries(entries).expect("manifest entries"),
        &regenerate("type_extension_body_grid::"),
    );
}

/// What a `rec` block can declare the name `Name` as, apart from a value.
const RIVALS: &[(&str, &str)] = &[
    ("union case", "type U =\n    | Name\n    | Other\n"),
    (
        "union case, used in its group",
        "type U =\n    | Name\n    | Other\nand InGroup() =\n    member _.M (p: int) = ignore (Name, p)\n    member _.P x = match x with Name -> 1 | _ -> 2\n",
    ),
    ("exception", "exception Name of int\n"),
    ("class", "type Name() = class end\n"),
    (
        "value of a module that opens itself",
        "[<AutoOpen>]\nmodule Inner =\n    let Name = 1\n",
    ),
    (
        "case of a module that opens itself",
        "[<AutoOpen>]\nmodule Inner =\n    type U =\n        | Name\n        | Other\n",
    ),
];

/// The values that it can declare too.
const VALUES: &[(&str, &str)] = &[
    ("nothing", ""),
    ("value", "let Name = 0\n"),
    ("literal", "[<Literal>]\nlet Name = 0\n"),
    (
        "active pattern",
        "let (|Name|_|) (n: int) = if n = 0 then Some () else None\n",
    ),
];

/// Where the name is used.
const USERS: &[(&str, &str)] = &[
    (
        "extension",
        "type System.String with\n    member _.M (p: int) = ignore (Name, p)\n    member _.P x = match x with Name -> 1 | _ -> 2\n",
    ),
    (
        "class",
        "type User() =\n    member _.M (p: int) = ignore (Name, p)\n    member _.P x = match x with Name -> 1 | _ -> 2\n",
    ),
    (
        "function",
        "let user (p: int) = ignore (Name, p)\nlet matched x = match x with Name -> 1 | _ -> 2\n",
    ),
];

/// F# adds a `rec` block's values after all else that it declares, wherever in
/// the block they are. A plain block's names come in their written order.
#[test]
fn a_recursive_blocks_values_come_after_its_types() {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut sites: Vec<Site> = Vec::new();
    let nested = |text: &str| -> String { text.lines().map(|l| format!("    {l}\n")).collect() };
    for (container, header, indent) in [
        ("plain", "module Program@\n", false),
        ("rec", "module rec Program@\n", false),
        ("inner rec", "module Program@\nmodule rec Block =\n", true),
        (
            "rec namespace",
            "namespace rec Program@\nmodule Block =\n",
            true,
        ),
        (
            "rec around the value and an inner block",
            "module rec Program@\nlet Name = 5\nmodule Block =\n",
            true,
        ),
    ] {
        for (rival, rival_text) in RIVALS {
            for (value, value_text) in VALUES {
                for (user, user_text) in USERS {
                    for (order, parts) in [
                        ("value, rival, use", [value_text, rival_text, user_text]),
                        ("rival, value, use", [rival_text, value_text, user_text]),
                        ("rival, use, value", [rival_text, user_text, value_text]),
                        ("value, use, rival", [value_text, user_text, rival_text]),
                        ("use, value, rival", [user_text, value_text, rival_text]),
                    ] {
                        let index = files.len();
                        let mut file = FileBuilder::new(index);
                        let text = parts.map(|p| if indent { nested(p) } else { p.to_string() });
                        let text = format!(
                            "{}{}",
                            header.replace('@', &index.to_string()),
                            text.concat()
                        );
                        for line in text.lines() {
                            if line.contains("ignore (Name") || line.contains("with Name ->") {
                                let end = line.find("Name").expect("a use") + "Name".len();
                                let position = if line.contains("ignore") {
                                    "expression"
                                } else {
                                    "pattern"
                                };
                                sites.push(file.site_in_next(
                                    &line[..end],
                                    "Name",
                                    format!("{container} / {rival} / {value} / {user} / {order} / {position}"),
                                ));
                            }
                            file.line(line);
                        }
                        files.push((format!("Program{index}.fs"), file.text));
                    }
                }
            }
        }
    }
    let files: Vec<(&str, String)> = files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let Answers {
        wrong,
        unanswered,
        answered,
    } = answers("recursive_block_order", &files, &sites);
    eprintln!(
        "{} names: {answered} answered, {} wrong, {} without our answer",
        sites.len(),
        wrong.len(),
        unanswered.len(),
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    check_manifest(
        "recursive_block_order",
        &Manifest::from_entries(unanswered.into_keys().collect::<Vec<_>>())
            .expect("manifest entries"),
        &regenerate("type_extension_body_grid::a_recursive"),
    );
}

/// Extensions that F# stops at: it checks no member of them, nor of another
/// extension in the same group. The other rows are ones that it does check.
#[test]
fn an_extension_that_fcs_stops_at_has_no_answers() {
    const PLAIN: &str = "    member this.M (given: int) = ignore (given, outer)\n";
    let extension = |header: &str, more: &str| format!("type {header} with\n{PLAIN}{more}");
    let cases = [
        ("plain", true, extension("Text.StringBuilder", "")),
        (
            "override",
            false,
            extension(
                "Text.StringBuilder",
                "    override this.ToString () = string outer\n",
            ),
        ),
        (
            "default",
            false,
            extension(
                "Text.StringBuilder",
                "    default this.ToString () = string outer\n",
            ),
        ),
        (
            "overridden property",
            false,
            extension(
                "Text.StringBuilder",
                "    override this.Item with get (i: int) = i + outer\n",
            ),
        ),
        (
            "property",
            true,
            extension(
                "Text.StringBuilder",
                "    member this.Item with get (i: int) = i + outer\n",
            ),
        ),
        (
            "interface",
            false,
            extension(
                "Text.StringBuilder",
                "    interface IDisposable with\n        member this.Dispose () = ignore outer\n",
            ),
        ),
        (
            "automatic property",
            false,
            extension("Text.StringBuilder", "    member val Auto = outer\n"),
        ),
        (
            "abstract",
            false,
            extension("Text.StringBuilder", "    abstract Slot: int\n"),
        ),
        (
            "inherit",
            false,
            extension("Text.StringBuilder", "    inherit Object()\n"),
        ),
        (
            "field",
            false,
            extension("Text.StringBuilder", "    val field: int\n"),
        ),
        (
            "constructor",
            true,
            extension(
                "Text.StringBuilder",
                "    new (given: int) = StringBuilder()\n",
            ),
        ),
        (
            "attribute",
            false,
            format!("[<Sealed>]\n{}", extension("Text.StringBuilder", "")),
        ),
        ("byref", false, extension("TypedReference", "")),
        ("argument iterator", false, extension("ArgIterator", "")),
        (
            "argument handle",
            false,
            extension("RuntimeArgumentHandle", ""),
        ),
        ("F# byref", false, extension("byref<'a>", "")),
        ("F# inref", false, extension("inref<'a>", "")),
        ("F# outref", false, extension("outref<'a>", "")),
        ("span", true, extension("Span<'a>", "")),
        (
            "group with an override",
            false,
            format!(
                "{}and String with\n    override this.ToString () = string outer\n",
                extension("Text.StringBuilder", "")
            ),
        ),
        (
            "group",
            true,
            format!(
                "{}and String with\n    member this.Text (given: int) = string outer\n",
                extension("Text.StringBuilder", "")
            ),
        ),
    ];
    let mut files: Vec<(String, String)> = Vec::new();
    let mut sites: Vec<Site> = Vec::new();
    for (index, (label, _, text)) in cases.iter().enumerate() {
        let mut file = FileBuilder::new(index);
        file.line(&format!("module Program{index}"));
        file.line("open System");
        file.line("let outer = 1");
        for line in text.lines() {
            for name in ["given", "outer"] {
                if let Some(at) = line.rfind(name).filter(|at| line[..*at].contains('=')) {
                    sites.push(file.site_in_next(
                        &line[..at + name.len()],
                        name,
                        (*label).to_string(),
                    ));
                }
            }
            file.line(line);
        }
        files.push((format!("Program{index}.fs"), file.text));
    }
    let files: Vec<(&str, String)> = files.iter().map(|(p, s)| (p.as_str(), s.clone())).collect();
    let Answers {
        wrong, unanswered, ..
    } = answers("refused_extensions", &files, &sites);
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
    let lost: Vec<_> = cases
        .iter()
        .filter(|(label, checked, _)| *checked && unanswered.contains_key(*label))
        .map(|(label, ..)| label)
        .collect();
    assert!(lost.is_empty(), "without an answer: {lost:?}");
    // A row that F# answers but this table says it doesn't is out of date.
    let answered: Vec<_> = cases
        .iter()
        .filter(|(label, checked, _)| !*checked && unanswered.contains_key(*label))
        .map(|(label, ..)| label)
        .collect();
    assert!(answered.is_empty(), "F# does check: {answered:?}");
}
