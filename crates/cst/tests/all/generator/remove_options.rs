//! The first generator, `borzoi-remove-options`, held to what WoofWare.Myriad's plugin of
//! the name does: to the file it wrote for its own test, at the pinned commit, and over
//! drawn files to [`Source::expected`], the text the plugin would write for each, which is
//! put together here from the same choices as the file and by nothing of the generator. (The
//! plugin writes comments too, and puts the records of one namespace together.) The plugin
//! is not run here: it was, once, over 500 of these files, and wrote this for each.
//! F#'s checker takes what is generated beside what it is generated from.
//!
//! What it refuses is a table ([`REFUSED`]), with what F# says of the file the plugin would
//! write. [`hidden`] gives it files with a part that the syntax wire can't express.

mod hidden;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generator::{Declared, InputFile, Module, Refusal, Table, Value, run};
use borzoi_print::version::V4_6;
use borzoi_print_wire::File;
use borzoi_remove_options::step;
use proptest::prelude::*;

use super::module::built;
use crate::common::myriad_corpus_root;
use crate::common::normalised_ast::normalise_parse;
use crate::print_roundtrip::check_level::{Check, SourceKind, check};
use crate::print_roundtrip::lower::lower_file_strict;

static MODULE: LazyLock<Module> = LazyLock::new(|| built("borzoi-remove-options"));

/// What the generator gives for a file of `text`, natively and as a module.
fn generated(text: &str) -> Result<File, Refusal> {
    generated_of(text, FileKind::Impl)
}

fn generated_of(text: &str, kind: FileKind) -> Result<File, Refusal> {
    generated_under(BTreeMap::new(), text, kind)
}

fn generated_under(
    symbols: BTreeMap<String, bool>,
    text: &str,
    kind: FileKind,
) -> Result<File, Refusal> {
    let file = InputFile {
        contents: text.into(),
        kind: Some(kind),
    };
    let declared = Declared {
        files: BTreeMap::from([("source".to_owned(), file)]),
        symbols,
    };
    let both = |input: &[u8]| {
        let output = MODULE.step(input);
        assert_eq!(output, Ok(step(input)));
        output
    };
    run(both, Table::new(), &declared)
}

/// The file that `text` is, as the printer's oracle reads it.
fn tree_of(text: &str) -> File {
    let options = ParseOptions {
        file_kind: FileKind::Impl,
        symbols: &HashSet::new(),
        lang: LanguageVersion::V11_0,
    };
    let parse = parse_with_options(text, options);
    assert!(parse.errors.is_empty(), "{:?} in:\n{text}", parse.errors);
    let tree = lower_file_strict::<V4_6>(&normalise_parse(&parse));
    File::V4_6(tree.unwrap_or_else(|why| panic!("{why:?} in:\n{text}")))
}

/// Exactness. The plugin's own file, from the plugin's own input.
#[test]
fn the_plugins_file_is_generated() {
    let read = |name: &str| {
        let path = myriad_corpus_root().join("ConsumePlugin").join(name);
        std::fs::read_to_string(path).unwrap()
    };
    let given = generated(&read("RecordFile.fs"));
    assert_eq!(given, Ok(tree_of(&read("GeneratedRecord.fs"))));
}

/// What the drawn files name, so that F# checks one.
const PRELUDE: &str = "\
namespace WoofWare.Myriad.Plugins
type RemoveOptionsAttribute () =
    inherit System.Attribute ()

namespace Attrs
type MarkAttribute () =
    inherit System.Attribute ()
type OtherAttribute () =
    inherit System.Attribute ()
type NotRemoveOptionsAttribute () =
    inherit System.Attribute ()
[<Measure>]
type kg

namespace OPTION
type Of<'a> = 'a list
";

/// Types that a field may have.
const TYPES: &[&str] = &[
    "int",
    "string",
    "System.DateTime",
    "float list",
    "Map<string, int option>",
    "int -> string -> unit",
    "int * string",
    "int[]",
    "byte[,]",
    "int option",
    "Choice<int, string>",
    "float<Attrs.kg * Attrs.kg>",
];

/// Ways to write the option of a type `_`: the plugin takes the option off.
const OPTIONS: &[&str] = &["(_) option", "option<_>", "Option<_>", "``option``<_>"];

/// Types with a type `_` in them that are no option, to the plugin.
const OTHERS: &[&str] = &[
    "_",
    "((_) option)",
    "(_) option list",
    "(_) voption",
    "(_) option * int",
    "(_) option -> int",
    "Microsoft.FSharp.Core.option<_>",
    "OPTION.Of<_>",
    "Result<option<_>, string>",
];

const FIELDS: &[&str] = &[
    "A", "B", "lower", "typed", "myField'", "Default", "input", "Short",
];
const FIELD_ATTRIBUTES: &[&str] = &[
    "",
    "[<Attrs.Mark>] ",
    "[<Attrs.Mark ; Attrs.Other>] ",
    "[<Attrs.Mark>] [<Attrs.OtherAttribute>] ",
];

const NAMESPACES: &[&str] = &["N", "N.M", "Other", "Deep.Er.X"];
const RECORDS: &[&str] = &[
    "R",
    "RecordType",
    "My_Record",
    "Input",
    "typed",
    "Option",
    "Shorter",
    "r'",
];

/// Attributes that mark a record.
const MARKS: &[&str] = &[
    "[<RemoveOptions>]",
    "[<RemoveOptionsAttribute>]",
    "[<WoofWare.Myriad.Plugins.RemoveOptions>]",
    "[<RemoveOptions()>]",
    "[<``RemoveOptions``>]",
    "[<Attrs.Mark ; RemoveOptions>]",
    "[<Attrs.Mark>] [<RemoveOptions>]",
];
/// And that do not.
const UNMARKED: &[&str] = &["", "[<Attrs.Mark>]", "[<Attrs.NotRemoveOptions>]"];

/// What else a namespace may hold, each with a place for a number of its own.
const REST: &[&str] = &[
    "open System",
    "type Shape# =\n    | Circle of float option\n    | Square",
    "module Helpers# =\n    type Inner = { A : int option }\n    let x = { A = None }",
    "type Alias# = int option",
    "exception E# of int option",
];

#[derive(Debug, Clone)]
struct Field {
    name: &'static str,
    attributes: &'static str,
    is_mutable: bool,
    /// The type, or if it is an option what it is of.
    ty: String,
    /// How the option of it is written.
    option: Option<&'static str>,
}

impl Field {
    /// The static member of the record that gives its default.
    fn default(&self) -> String {
        format!("Default{}", self.name)
    }

    fn declared(&self, ty: &str) -> String {
        let mutable = if self.is_mutable { "mutable " } else { "" };
        format!("{}{mutable}{} : {ty}", self.attributes, self.name)
    }
}

#[derive(Debug, Clone)]
struct Record {
    name: &'static str,
    marked: bool,
    attributes: &'static str,
    /// Before its name, and before its fields.
    access: [&'static str; 2],
    /// Whether it is one group with the record before it.
    is_and: bool,
    fields: Vec<Field>,
}

#[derive(Debug, Clone)]
struct Section {
    namespace: &'static str,
    /// Something else, and then a record.
    decls: Vec<(Option<&'static str>, Record)>,
}

/// An F# file.
#[derive(Debug, Clone)]
struct Source(Vec<Section>);

impl Source {
    fn text(&self) -> String {
        let mut out = PRELUDE.to_owned();
        let mut n = 0;
        for section in &self.0 {
            out += &format!(
                "\nnamespace {}\nopen WoofWare.Myriad.Plugins\n",
                section.namespace
            );
            let mut after_a_record = false;
            for (rest, record) in &section.decls {
                if let Some(rest) = rest {
                    n += 1;
                    out += &format!("{}\n", rest.replace('#', &n.to_string()));
                    after_a_record = false;
                }
                let [before_name, before_fields] = record.access;
                if after_a_record && record.is_and {
                    out += &format!("and {} {before_name}{} =", record.attributes, record.name);
                } else {
                    let (attributes, name) = (record.attributes, record.name);
                    out += &format!("{attributes}\ntype {before_name}{name} =");
                }
                after_a_record = true;
                out += &format!("\n    {before_fields}{{\n");
                for field in &record.fields {
                    let ty = match field.option {
                        Some(option) => option.replace('_', &field.ty),
                        None => field.ty.clone(),
                    };
                    out += &format!("        {}\n", field.declared(&ty));
                }
                out += "    }\n    member this.Self = this\n";
                for field in record.fields.iter().filter(|field| field.option.is_some()) {
                    let default = field.default();
                    out += &format!(
                        "    static member {default} () : {} = failwith \"\"\n",
                        field.ty
                    );
                }
            }
        }
        out
    }

    /// The records marked, each with its namespace.
    fn marked(&self) -> Vec<(&'static str, &Record)> {
        let records = self.0.iter().flat_map(|section| {
            let records = section.decls.iter().map(|(_, record)| record);
            records.map(|record| (section.namespace, record))
        });
        records.filter(|(_, record)| record.marked).collect()
    }

    /// The file that the plugin writes, but for its comments and the order of its sections.
    fn expected(&self) -> String {
        let mut out = String::new();
        for (namespace, record) in self.marked() {
            let fields = record.fields.iter();
            let declared = fields.clone().map(|f| f.declared(&f.ty));
            let values = fields.map(|field| {
                let default = format!("{}.{}", record.name, field.default());
                let or_default = match field.option {
                    Some(_) => format!(" |> Option.defaultWith {default}"),
                    None => String::new(),
                };
                format!("{0} = input.{0}{or_default}", field.name)
            });
            out += &format!(
                "\
namespace {namespace}

[<RequireQualifiedAccess>]
[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
module {name} =
    type {access}Short =
        {{
            {declared}
        }}

    let shorten (input : {name}) : Short =
        {{
            {values}
        }}

",
                name = record.name,
                access = record.access[1],
                declared = declared.collect::<Vec<_>>().join("\n            "),
                values = values.collect::<Vec<_>>().join("\n            "),
            );
        }
        out
    }
}

fn one_of(table: &'static [&'static str]) -> impl Strategy<Value = &'static str> {
    prop::sample::select(table)
}

fn field(name: &'static str) -> impl Strategy<Value = Field> {
    let ty = one_of(TYPES).boxed();
    let ty = (one_of(OTHERS), ty).prop_map(|(other, ty)| match other {
        "_" => ty.to_owned(),
        // An argument of a type is in no parentheses of its own.
        other => other.replace('_', &format!("({ty})")),
    });
    let option = prop::option::of(one_of(OPTIONS));
    (one_of(FIELD_ATTRIBUTES), any::<bool>(), ty, option).prop_map(
        move |(attributes, is_mutable, ty, option)| {
            let (ty, option) = match option {
                None if ty == "int option" => ("int".to_owned(), Some(OPTIONS[0])),
                option => (ty, option),
            };
            Field {
                name,
                attributes,
                is_mutable,
                ty,
                option,
            }
        },
    )
}

fn record(name: &'static str) -> impl Strategy<Value = Record> {
    let fields = prop::sample::subsequence(FIELDS, 1..5)
        .prop_shuffle()
        .prop_flat_map(|names| names.into_iter().map(field).collect::<Vec<_>>());
    let marked = prop_oneof![
        3 => one_of(MARKS).prop_map(|mark| (true, mark)),
        1 => one_of(UNMARKED).prop_map(|other| (false, other)),
    ];
    let access = [one_of(&["", "public "]), one_of(&["", "public "])];
    (marked, access, any::<bool>(), fields).prop_map(
        move |((marked, attributes), access, is_and, fields)| Record {
            name,
            marked,
            attributes,
            access,
            is_and,
            fields,
        },
    )
}

fn source() -> impl Strategy<Value = Source> {
    let sections = prop::sample::subsequence(RECORDS, 1..5)
        .prop_shuffle()
        .prop_flat_map(|names| {
            let decl = |name| (prop::option::of(one_of(REST)), record(name));
            let decls = names.into_iter().map(decl).collect::<Vec<_>>();
            let section_of_each = prop::collection::vec(0..3_usize, decls.len());
            let namespaces = prop::collection::vec(one_of(NAMESPACES), 3);
            (decls, section_of_each, namespaces)
        });
    sections.prop_map(|(decls, section_of_each, namespaces)| {
        let sections = namespaces.into_iter().enumerate().map(|(i, namespace)| {
            let mine = decls.iter().zip(&section_of_each);
            let mine = mine.filter(|(_, section)| **section == i);
            let decls = mine.map(|(decl, _)| decl.clone()).collect();
            Section { namespace, decls }
        });
        Source(
            sections
                .filter(|section| !section.decls.is_empty())
                .collect(),
        )
    })
}

/// The codes of the errors F# has for `text`.
fn errors(text: &str) -> BTreeSet<i64> {
    match check(text, SourceKind::File) {
        Check::Rejected(codes) => codes,
        Check::Clean(_) => BTreeSet::new(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    /// Exactness. The file is the one that the plugin writes, or there is none where the
    /// source marks nothing.
    #[test]
    fn the_file_is_the_plugins(source in source()) {
        let text = source.text();
        match generated(&text) {
            Ok(file) => prop_assert_eq!(file, tree_of(&source.expected()), "{}", text),
            Err(refusal) => {
                prop_assert!(source.marked().is_empty(), "{refusal} of:\n{text}");
                prop_assert!(refusal.to_string().contains("no type"), "{refusal}");
            }
        }
    }

    /// Refusals. One marked type that is refused is no file at all, whatever is beside it.
    #[test]
    fn a_file_is_whole_or_refused(source in source(), refused in 0..REFUSED.len(), at in 0..4_usize) {
        let refused = &REFUSED[refused];
        let parts = refused.source();
        let text = source.text();
        // Between two sections of the file, or before or after them all.
        let starts: Vec<usize> = text.match_indices("\nnamespace ").map(|(i, _)| i + 1).collect();
        let at = starts.get(at + 1).copied().unwrap_or(text.len());
        let text = format!("{}\n{parts}\n{}", &text[..at], &text[at..]);
        let refusal = generated(&text).expect_err("no file");
        prop_assert!(refusal.to_string().contains(refused.says), "{refusal} of:\n{text}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// F#'s checker takes the file, printed, after what it was generated from.
    #[test]
    fn the_file_checks_beside_its_source(source in source()) {
        prop_assume!(!source.marked().is_empty());
        let text = source.text();
        let file = generated(&text).expect("a file").print();
        let whole = format!("{text}\n{file}");
        prop_assert_eq!(errors(&whole), BTreeSet::new(), "{}", whole);
    }
}

/// A marked type that is refused.
struct Refused {
    /// A `namespace` with the type, `[<!>]` marking it.
    source: &'static str,
    /// What the refusal says, after the type's name.
    says: &'static str,
    /// What the plugin writes, but for the attributes of the module, and the errors F# has
    /// for it after the source. None if the plugin writes nothing for the type, or the refusal is of `borzoi-print`'s tree.
    plugins: Option<(&'static str, &'static [i64])>,
}

impl Refused {
    fn source(&self) -> String {
        self.source
            .replace("[<!>]", "[<WoofWare.Myriad.Plugins.RemoveOptions>]")
    }
}

/// A marked type for each reason to refuse one.
const REFUSED: &[Refused] = &[
    Refused {
        source: "namespace Z\n[<!>]\ntype private Bad = { F : int }",
        says: "is private",
        plugins: Some((
            "module Bad =\n type Short = { F : int }\n let shorten (input : Bad) : Short = { F = input.F }",
            &[410],
        )),
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype internal Bad = { F : int }",
        says: "is internal",
        plugins: Some((
            "module Bad =\n type Short = { F : int }\n let shorten (input : Bad) : Short = { F = input.F }",
            &[410],
        )),
    },
    // The plugin gives the copy the access of the record's fields.
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = private { F : int }",
        says: "is private",
        plugins: Some((
            "module Bad =\n type private Short = { F : int }\n let shorten (input : Bad) : Short = { F = input.F }",
            &[410],
        )),
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = internal { F : int }",
        says: "is internal",
        plugins: Some((
            "module Bad =\n type internal Short = { F : int }\n let shorten (input : Bad) : Short = { F = input.F }",
            &[410],
        )),
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad<'a> = { F : 'a }",
        says: "has type parameters",
        plugins: Some((
            "module Bad =\n type Short<'a> = { F : 'a }\n let shorten (input : Bad) : Short = { F = input.F }",
            &[33],
        )),
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Short = { F : int option ; G : int }\n    with static member DefaultF () = 1",
        says: "has the name of the copy, Short",
        plugins: Some((
            "module Short =\n type Short = { F : int ; G : int }\n let shorten (input : Short) : Short = { F = input.F |> Option.defaultWith Short.DefaultF ; G = input.G }",
            &[1],
        )),
    },
    // In the function, the name is its parameter's.
    Refused {
        source: "namespace Z\n[<!>]\ntype input = { F : int option }\n    with static member DefaultF () = 1",
        says: "has the name of the parameter of shorten, input",
        plugins: Some((
            "module input =\n type Short = { F : int }\n let shorten (input : input) : Short = { F = input.F |> Option.defaultWith input.DefaultF }",
            &[493],
        )),
    },
    Refused {
        source: "namespace Z\ntype Short = { F : int }\n[<!>]\ntype Bad = { F : Short }",
        says: "has a field F: its type is of a Short",
        plugins: Some((
            "module Bad =\n type Short = { F : Short }\n let shorten (input : Bad) : Short = { F = input.F }",
            &[1],
        )),
    },
    // The plugin loses the backticks of some names, and what is left may be other names.
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { ``a.b`` : int option }\n    with static member ``Defaulta.b`` () = 1",
        says: "has a field ``a.b``: the name ``a.b`` in backticks",
        plugins: Some((
            "module Bad =\n type Short = { ``a.b`` : int }\n let shorten (input : Bad) : Short = { ``a.b`` = input.``a.b`` |> Option.defaultWith Bad.Defaulta.b }",
            &[39],
        )),
    },
    Refused {
        source: "namespace ``a b``.Z\n[<!>]\ntype Bad = { F : int }",
        says: "has the name ``a b`` in backticks",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype ``Bad`` = { F : int }",
        says: "has the name ``Bad`` in backticks",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : ``Short`` }",
        says: "has a field F: the name ``Short`` in backticks",
        plugins: None,
    },
    Refused {
        source: "namespace Z\nmodule M =\n    [<!>]\n    type Bad = { F : int }",
        says: "is in a module",
        plugins: None,
    },
    Refused {
        source: "namespace Z\nmodule M =\n  module N =\n    [<!>]\n    type Bad = { F : int }",
        says: "is in a module",
        plugins: None,
    },
    Refused {
        source: "namespace global\n[<!>]\ntype Bad = { F : int }",
        says: "is in `namespace global`",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = | F of int",
        says: "is not a record",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = int option",
        says: "is not a record",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\nexception Bad of int",
        says: "is an exception, and not a record",
        plugins: None,
    },
    Refused {
        source: "namespace Z\nmodule M =\n    [<!>]\n    exception Bad",
        says: "is an exception, and not a record",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad () = class end",
        says: "is not a record",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { [<System.Obsolete \"no\">] F : int }",
        says: "has a field F: an argument of the attribute System.Obsolete",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { [<field: System.Obsolete>] F : int }",
        says: "has a field F: a target of the attribute System.Obsolete",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : struct (int * int) option }",
        says: "has a field F: a struct tuple type",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : list<{| X : int |}> }",
        says: "has a field F: an anonymous record type",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : string | null }",
        says: "has a field F: a type with `null`",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : global.System.Int32 option }",
        says: "has a field F: a path from `global`",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { [<global.System.Obsolete>] F : int }",
        says: "has a field F: a path from `global`",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : float<Attrs.kg / Attrs.kg> }",
        says: "has a field F: a quotient of units of measure",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : float<Attrs.kg ^ 2> }",
        says: "has a field F: a power of a unit of measure",
        plugins: None,
    },
    // F# refuses the source itself.
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : int ; F : int }",
        says: "is refused: DuplicateField",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : 'a }",
        says: "has a field F: a type variable",
        plugins: None,
    },
    Refused {
        source: "namespace Z\n[<!>]\ntype Bad = { F : _ list }",
        says: "has a field F: a type `_`",
        plugins: None,
    },
];

/// Each refusal says what it refuses; and where the plugin writes a file, F# refuses that,
/// while it takes the source.
#[test]
fn what_is_refused_the_plugin_writes_no_good_file_for() {
    for refused in REFUSED {
        let source = refused.source();
        let refusal = generated(&source).expect_err("no file").to_string();
        let said = format!("which is marked RemoveOptions, {}", refused.says);
        assert!(refusal.contains(&said), "{refusal} of:\n{source}");
        let Some((plugins, wanted)) = refused.plugins else {
            continue;
        };
        let source = format!("{PRELUDE}\n{source}\n");
        assert_eq!(errors(&source), BTreeSet::new(), "{source}");
        let suffixed = "CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)";
        let whole = format!("{source}\nnamespace Z\n[<{suffixed}>]\n{plugins}\n");
        assert_eq!(errors(&whole), wanted.iter().copied().collect(), "{whole}");
    }
}

/// A field is refused wherever in its type the copy's name is, and not for a name that only
/// has it as a part.
#[test]
fn the_copys_name_is_refused_in_any_type() {
    let source = |ty: &str| format!("namespace Z\n[<RemoveOptions>]\ntype R = {{ F : {ty} }}\n");
    for ty in [
        "Short",
        "Short option",
        "Short list",
        "Map<int, Short>",
        "Short[]",
        "int * Short",
        "Short -> int",
        "int -> Short",
    ] {
        let refusal = generated(&source(ty)).expect_err("no file").to_string();
        assert!(
            refusal.contains("its type is of a Short"),
            "{refusal} of {ty}"
        );
    }
    for ty in ["Shorter", "Short<int>", "Short.T", "M.Short"] {
        assert!(generated(&source(ty)).is_ok(), "{ty}");
    }
}

/// The records are those that the symbols leave in the file. (The plugin takes none to be
/// defined.)
#[test]
fn the_symbols_say_what_is_in_the_file() {
    let record = |name: &str| format!("[<RemoveOptions>]\ntype {name} = {{ F : int }}\n");
    let (one, two) = (record("One"), record("Two"));
    for (symbol, assigned, is_defined) in [
        ("FLAG", Some(true), true),
        ("FLAG", Some(false), false),
        ("COMPILED", None, true),
    ] {
        let text = format!("namespace N\n#if {symbol}\n{one}#else\n{two}#endif\n");
        let symbols = assigned.map(|value| (symbol.to_owned(), value));
        let given = generated_under(symbols.into_iter().collect(), &text, FileKind::Impl);
        let kept = if is_defined { &one } else { &two };
        assert_eq!(given, generated(&format!("namespace N\n{kept}")));
    }
}

/// A file that is no list of namespaces, or marks nothing.
#[test]
fn a_file_with_nothing_to_generate_is_refused() {
    let marked = "[<RemoveOptions>]\ntype R = { F : int }\n";
    let refused = |text: &str, kind, says: &str| {
        let refusal = generated_of(text, kind).expect_err("no file").to_string();
        assert!(refusal.contains(says), "{refusal} of:\n{text}");
    };
    let nothing = "no type in the input \"source\" is marked RemoveOptions";
    refused("", FileKind::Impl, nothing);
    refused(
        "namespace N\ntype R = { F : int }\n",
        FileKind::Impl,
        nothing,
    );
    refused(marked, FileKind::Impl, "is in a module");
    refused(
        &format!("module M\n{marked}"),
        FileKind::Impl,
        "is in a module",
    );
    refused(
        &format!("namespace N\n{marked}"),
        FileKind::Sig,
        "is a signature file",
    );

    let given = run(
        |input| Ok(step(input)),
        Table::from([("a".to_owned(), Value::Boolean(true))]),
        &Declared::default(),
    );
    let refusal = given.expect_err("no file").to_string();
    assert!(refusal.contains("it takes no parameters"), "{refusal}");
}
