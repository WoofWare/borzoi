//! What a path of the wire can have that isn't a name, held to the table in
//! `docs/syntax-wire.md` ("Names and paths").
//!
//! Each token of our lexer, and some of each other kind, is put in the place of each
//! name of some files that between them have every field that holds a path. Where our
//! parser takes the file, and so a generator can be given it, each part of each path that
//! isn't an identifier is one that the document lists for that place. F# refuses some of
//! these files, such as those with `(or)`.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::{Token, TokenKind, lex};
use borzoi_cst::parser::FileKind;
use borzoi_oracle_harness::panic_silence::catch_unwind_silent;
use borzoi_print::names::{Ident, IdentError};
use borzoi_syntax_wire::write;

use super::case_of;
use super::collisions::{dump, tree as program_of};
use super::schema::{DOCUMENT, File, Schema, Ty, Value};
use super::written::parse_at;
use crate::common::par_map;

/// Files in which each name of one capital letter stands for any token.
const FILES: &[(&str, FileKind)] = &[
    ("module A.B.C\nlet x = 1\n", FileKind::Impl),
    ("namespace A.B.C\ntype T = int\n", FileKind::Impl),
    (
        "module rec A\nmodule B = C.D\nmodule E =\n    let x = 1\nopen F.G.H\nopen type I.J.K\n",
        FileKind::Impl,
    ),
    (
        "[<A.B.C>]\ntype D = E.F.G\ntype H = | I of J.K\n",
        FileKind::Impl,
    ),
    (
        "type A.B with\n    member C.D = 1\n    member E.F with get () = 1 and set (v: int) = ()\n",
        FileKind::Impl,
    ),
    (
        "type A() =\n    inherit B.C()\n    member D.E F = G.H\n    static member I = 1\n    static member J with get () = 1\n    interface K.L with\n        member M.N = 1\n    new O = A()\n",
        FileKind::Impl,
    ),
    ("exception A = B.C.D\n", FileKind::Impl),
    ("extern A.B C(D.E F, G H)\n", FileKind::Impl),
    ("extern A B()\n", FileKind::Impl),
    (
        "let a = A.B.C\nlet b = D\nlet c = f(1).E.F.G\nlet d = H I\nlet e = f(?J = 1)\nlet g = (K).L\n",
        FileKind::Impl,
    ),
    (
        "let a = 1 A 2\nlet b = B 2\nlet c = C.D.E 1\nlet d = (F.G)\n",
        FileKind::Impl,
    ),
    (
        "let A B = 1\nlet C = 1\nlet D.E F = 1\nlet G<'a> (x: 'a) = 1\n",
        FileKind::Impl,
    ),
    (
        "let f x =\n    match x with\n    | A.B.C y -> 1\n    | D.E -> 2\n    | F z -> 3\n    | { G.H = 1; I = 2 } -> 4\n    | :? J.K -> 5\n    | _ as L -> 6\n",
        FileKind::Impl,
    ),
    (
        "let a = { A.B.C = 1; D = 2 }\nlet b = { a with E.F = 1 }\n",
        FileKind::Impl,
    ),
    ("let a = {| A = 1; B = 2 |}\n", FileKind::Impl),
    (
        "let a = (|Even|_|).A\nlet b = B.(|Even|_|)\nlet c = C.(|Even|_|).D\n",
        FileKind::Impl,
    ),
    (
        "let a : A.B.C = 1\nlet b : D = 1\nlet c : E.F<G.H> = 1\nlet d : I<J>.K<L>.M.N = 1\n",
        FileKind::Impl,
    ),
    (
        "let a = 1.0<A.B.C>\nlet b = 1.0<D E/F^2 * G>\n",
        FileKind::Impl,
    ),
    (
        "module A.B.C\nval D : E.F\nmodule G =\n    val H : int\nmodule I = J.K\nopen L.M\nexception N = O.P\ntype Q =\n    member R : S.T\n    abstract U : int\n",
        FileKind::Sig,
    ),
];

/// The tokens of a fixed spelling, as `lexer/mod.rs` has them, and some of each other kind.
fn tokens() -> BTreeSet<String> {
    let lexer = include_str!("../../../src/lexer/mod.rs");
    let spelled = lexer.split("#[token(\"").skip(1);
    let spelled = spelled.filter_map(|rest| rest.split('"').next());
    // The spelling of a string's start has a `\"` in it, and the strings are below.
    let spelled = spelled.filter(|text| !text.contains('\\'));
    let others = [
        "+",
        "-",
        "*",
        "/",
        "%",
        "%%",
        "**",
        "!",
        "~~",
        "~-",
        "<",
        "<=",
        "<>",
        ">>",
        "^",
        "@",
        "|>",
        "?",
        "?+",
        "+.",
        "!=",
        ".[]",
        ".()",
        ".()<-",
        ".. ..",
        "..   ..",
        "<@ @>",
        "<@@  @@>",
        "::",
        "..",
        "``a b``",
        "``+``",
        "``_``",
        "``global``",
        "params",
        "land",
        "sig",
        "__LINE__",
        "1",
        "1y",
        "1..",
        "0x1",
        "0x1y",
        "0x1lf",
        "0x1LF",
        "1I",
        "1m",
        "1f",
        "1.0",
        "1a",
        "\"s\"",
        "@\"s\"",
        "\"\"\"s\"\"\"",
        "'c'",
        "'a",
        "|A|_|",
        "$\"s\"",
        "$\"s\"B",
        "$@\"s\"",
        "$@\"s\"B",
        "$\"\"\"s\"\"\"",
        "$\"\"\"s\"\"\"B",
        "$$\"\"\"s\"\"\"",
    ];
    let all = spelled.chain(others).map(str::to_owned);
    all.collect()
}

/// The sweep has every kind of token, but for space and comments, and for the pieces of an
/// interpolated string that has something in its braces.
#[test]
fn the_tokens_are_of_every_kind() {
    let mut missed: BTreeSet<TokenKind> = TokenKind::ALL.iter().copied().collect();
    for text in tokens() {
        let mut tokens = lex(&text);
        if let (Some((Ok(token), _)), None) = (tokens.next(), tokens.next()) {
            missed.remove(&token.kind());
        }
    }
    use TokenKind::*;
    let left_out = [
        Whitespace,
        Newline,
        LineComment,
        BlockComment,
        InterpBegin,
        InterpPart,
        InterpEnd,
        InterpEndBytes,
        InterpTripleBegin,
        InterpVerbatimBegin,
        InterpExtendedBegin,
    ];
    assert_eq!(missed, BTreeSet::from(left_out));
}

/// Whether F# reads `text` as an identifier wherever it stands.
fn is_name(text: &str) -> bool {
    let mut tokens = lex(text).map(|(token, _)| token);
    let first = tokens.next();
    matches!(first, Some(Ok(Token::Ident(_) | Token::QuotedIdent(_)))) && tokens.next().is_none()
}

/// How the document's table names what isn't a name: by its text, unless it is one of those
/// that a print tree's `Ident` refuses as an operator. The document says that it refuses them
/// all but `.. ..` with more than one space.
fn word(text: &str) -> &str {
    let is_range_step = text.split_whitespace().eq(["..", ".."]);
    match Ident::new(if is_range_step { ".. .." } else { text }) {
        Err(IdentError::OperatorLike | IdentError::CompilerGenerated) => "an operator",
        _ => text,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// The first of several parts.
    First,
    /// Neither.
    Middle,
    /// The last of several.
    Last,
    /// The whole path.
    Only,
}

type Found = BTreeMap<String, BTreeMap<String, BTreeSet<Part>>>;

fn nodes(value: &Value, out: &mut Vec<usize>) {
    match value {
        Value::Node(at) => out.push(*at),
        Value::Option(Some(value)) => nodes(value, out),
        Value::List(values) | Value::Variant(_, values) => {
            values.iter().for_each(|value| nodes(value, out));
        }
        _ => {}
    }
}

/// Adds the parts of each path of `file` that aren't names, by what they are and then by
/// the field that has the path. Gives the fields that have one.
fn paths(schema: &Schema, file: &File, found: &mut Found) -> BTreeSet<String> {
    let path = schema.types("LongIdent")[0];
    let (_, fields) = &schema.nodes[path];
    let at = |name| fields.iter().position(|f| f.name == name).expect("a field");
    let (idents, active) = (at("idents"), at("active_pat_positions"));
    let mut of = BTreeSet::new();
    for (ty, values) in &file.nodes {
        let (owner, fields) = &schema.nodes[*ty];
        for (value, field) in values.iter().zip(fields) {
            let mut there = Vec::new();
            nodes(value, &mut there);
            for node in there.into_iter().filter(|node| file.nodes[*node].0 == path) {
                let place = format!("{owner}.{}", field.name);
                of.insert(place.clone());
                let values = &file.nodes[node].1;
                let (Value::List(parts), Value::List(active)) = (&values[idents], &values[active])
                else {
                    panic!("a path has two lists");
                };
                let last = parts.len() + active.len() - 1;
                // How many names of active patterns come before the `i`th identifier.
                let before = |i: usize| {
                    let is_before =
                        |at: &&Value| matches!(at, Value::Number(at) if *at <= i as i64);
                    active.iter().filter(is_before).count()
                };
                for (i, part) in parts.iter().enumerate() {
                    let Value::Text(text) = part else {
                        panic!("{part:?} is no text");
                    };
                    if is_name(text) {
                        continue;
                    }
                    let part = match i + before(i) {
                        0 if last == 0 => Part::Only,
                        0 => Part::First,
                        i if i == last => Part::Last,
                        _ => Part::Middle,
                    };
                    let word = found.entry(word(text).to_owned()).or_default();
                    word.entry(place.clone()).or_default().insert(part);
                }
            }
        }
    }
    of
}

/// The fields of `schema` that hold a path.
fn fields_of_paths(schema: &Schema) -> BTreeSet<String> {
    fn holds(ty: &Ty, schema: &Schema) -> bool {
        match ty {
            Ty::Ref(name) => name == "LongIdent",
            Ty::Option(ty) | Ty::List(ty) => holds(ty, schema),
            Ty::Value(name) => {
                let variants = schema.values[name].iter();
                variants.flat_map(|(_, f)| f).any(|f| holds(&f.ty, schema))
            }
            _ => false,
        }
    }
    let nodes = schema.nodes.iter();
    let fields = nodes.flat_map(|(owner, fields)| fields.iter().map(move |f| (owner, f)));
    let fields = fields.filter(|(_, field)| holds(&field.ty, schema));
    fields
        .map(|(owner, field)| format!("{owner}.{}", field.name))
        .collect()
}

/// The names in `file` that stand for any token.
fn places(file: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let names = lex(file).filter(|(token, _)| {
        matches!(token, Ok(Token::Ident(name))
            if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase())
    });
    names.map(|(_, span)| span)
}

/// What the wire of each file that our parser takes at `lang` has in a place for a name,
/// and isn't one.
fn search(lang: LanguageVersion) -> Found {
    let (_, schema) = case_of(lang).expect("a published version");
    let mut of = BTreeSet::new();
    for (file, kind) in FILES {
        let wire = write(&parse_at(file, *kind, lang)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let wire = File::decode(schema, &wire).expect("a file");
        of.extend(paths(schema, &wire, &mut Found::new()));
        let taken = dump(file, *kind, lang);
        assert!(taken.is_some(), "F# {lang} refuses {file:?}");
    }
    assert_eq!(of, fields_of_paths(schema), "the files have every path");

    let tokens: Vec<String> = tokens().into_iter().collect();
    let found = par_map(tokens.len(), |i| {
        let mut all = Found::new();
        for (file, kind) in FILES {
            for span in places(file) {
                for token in [tokens[i].clone(), format!("( {} )", tokens[i])] {
                    let text = format!("{}{token}{}", &file[..span.start], &file[span.end..]);
                    let Ok(parse) = catch_unwind_silent(|| parse_at(&text, *kind, lang)) else {
                        continue;
                    };
                    let Ok(wire) = write(&parse) else { continue };
                    let wire = File::decode(schema, &wire).expect("a file");
                    let mut found = Found::new();
                    paths(schema, &wire, &mut found);
                    if found.is_empty() {
                        continue;
                    }
                    merge(&mut all, found);
                }
            }
        }
        all
    });
    let mut all = Found::new();
    found.into_iter().for_each(|found| merge(&mut all, found));
    all
}

fn merge(all: &mut Found, found: Found) {
    for (word, places) in found {
        let all = all.entry(word).or_default();
        for (place, parts) in places {
            all.entry(place).or_default().extend(parts);
        }
    }
}

/// The rows of the document's table that say what `found` has: what isn't a name, and
/// which part it is of the path in which field. `all` is every field that has a path.
fn rows(found: &Found, all: &BTreeSet<String>) -> String {
    let mut rows = String::new();
    for (word, places) in found {
        let mut fields: BTreeMap<&str, BTreeSet<&String>> = BTreeMap::new();
        for (place, parts) in places {
            // The only part of a path is its first and its last.
            let several: Vec<Part> = parts.iter().copied().filter(|p| *p != Part::Only).collect();
            let which = match several.as_slice() {
                [] => "the whole of",
                [Part::First] => "the first part of",
                [Part::Last] => "the last part of",
                [Part::First, Part::Middle, Part::Last] => "any part of",
                _ => panic!("the document has no words for {word} in {place}: {parts:?}"),
            };
            fields.entry(which).or_default().insert(place);
        }
        let list = |fields: &mut dyn Iterator<Item = &String>| {
            let fields: Vec<String> = fields.map(|field| format!("`{field}`")).collect();
            fields.join(", ")
        };
        let places: Vec<String> = fields
            .iter()
            .map(|(which, fields)| {
                if fields.len() * 2 > all.len() {
                    let others = list(&mut all.iter().filter(|field| !fields.contains(field)));
                    format!("{which} any path, but for {others}")
                } else {
                    format!("{which} {}", list(&mut fields.iter().copied()))
                }
            })
            .collect();
        let word = if word == "an operator" {
            word.clone()
        } else {
            format!("`{word}`")
        };
        rows.push_str(&format!("| {word} | {} |\n", places.join("; ")));
    }
    rows
}

/// The document's table is what the sweep finds.
#[test]
fn the_document_lists_what_a_path_has_that_is_no_name() {
    let mut found = Found::new();
    for lang in [LanguageVersion::V4_6, LanguageVersion::V11_0] {
        merge(&mut found, search(lang));
    }
    let (_, newest) = case_of(LanguageVersion::V11_0).expect("a published version");
    let rows = rows(&found, &fields_of_paths(newest));
    let table = format!("| not a name | where it can be |\n| --- | --- |\n{rows}\n");
    assert!(
        DOCUMENT.contains(&table),
        "the document's table should be:\n{table}"
    );
}

/// For each line of [`FILES`] with the name of an active pattern in the place of one of its
/// names, the field that has it, and how many of the path's `idents` come before it.
const ACTIVE_PATTERNS: &str = r"module B = (|B|_|).D    LongIdent.active_pat_names 0
module B = C.(|B|_|)    LongIdent.active_pat_names 1
member C.(|B|_|) = 1    LongIdentPat.active_pat_name 1
member E.(|B|_|) with get () = 1 and set (v: int) = ()    LongIdentPat.active_pat_name 1
member D.(|B|_|) F = G.H    LongIdentPat.active_pat_name 1
member D.E (|B|_|) = G.H    NamedPat.active_pat_name 0
member D.E F = (|B|_|).H    LongIdent.active_pat_names 0
member D.E F = G.(|B|_|)    LongIdent.active_pat_names 1
static member (|B|_|) = 1    NamedPat.active_pat_name 0
static member (|B|_|) with get () = 1    LongIdentPat.active_pat_name 0
member M.(|B|_|) = 1    LongIdentPat.active_pat_name 1
new (|B|_|) = A()    NamedPat.active_pat_name 0
new O = (|B|_|)()    LongIdent.active_pat_names 0
let a = (|B|_|).B.C    LongIdent.active_pat_names 0
let a = A.(|B|_|).C    LongIdent.active_pat_names 1
let a = A.B.(|B|_|)    LongIdent.active_pat_names 2
let b = (|B|_|)    LongIdent.active_pat_names 0
let c = f(1).(|B|_|).F.G    LongIdent.active_pat_names 0
let c = f(1).E.(|B|_|).G    LongIdent.active_pat_names 1
let c = f(1).E.F.(|B|_|)    LongIdent.active_pat_names 2
let d = (|B|_|) I    LongIdent.active_pat_names 0
let d = H (|B|_|)    LongIdent.active_pat_names 0
let g = ((|B|_|)).L    LongIdent.active_pat_names 0
let g = (K).(|B|_|)    LongIdent.active_pat_names 0
let a = 1 (|B|_|) 2    LongIdent.active_pat_names 0
let b = (|B|_|) 2    LongIdent.active_pat_names 0
let c = (|B|_|).D.E 1    LongIdent.active_pat_names 0
let c = C.(|B|_|).E 1    LongIdent.active_pat_names 1
let c = C.D.(|B|_|) 1    LongIdent.active_pat_names 2
let d = ((|B|_|).G)    LongIdent.active_pat_names 0
let d = (F.(|B|_|))    LongIdent.active_pat_names 1
let (|B|_|) B = 1    LongIdentPat.active_pat_name 0
let A (|B|_|) = 1    NamedPat.active_pat_name 0
let (|B|_|) = 1    NamedPat.active_pat_name 0
let D.(|B|_|) F = 1    LongIdentPat.active_pat_name 1
let D.E (|B|_|) = 1    NamedPat.active_pat_name 0
let (|B|_|)<'a> (x: 'a) = 1    LongIdentPat.active_pat_name 0
| A.B.(|B|_|) y -> 1    LongIdentPat.active_pat_name 2
| D.(|B|_|) -> 2    LongIdentPat.active_pat_name 1
| (|B|_|) z -> 3    LongIdentPat.active_pat_name 0
| _ as (|B|_|) -> 6    NamedPat.active_pat_name 0
let a = { (|B|_|).B.C = 1; D = 2 }    LongIdent.active_pat_names 0
let a = { A.(|B|_|).C = 1; D = 2 }    LongIdent.active_pat_names 1
let a = { A.B.(|B|_|) = 1; D = 2 }    LongIdent.active_pat_names 2
let a = {| (|B|_|) = 1; B = 2 |}    LongIdent.active_pat_names 0
let a = (|Even|_|).(|B|_|)    LongIdent.active_pat_names 0
let b = (|B|_|).(|Even|_|)    LongIdent.active_pat_names 0
let c = (|B|_|).(|Even|_|).D    LongIdent.active_pat_names 0
let c = C.(|Even|_|).(|B|_|)    LongIdent.active_pat_names 1
val (|B|_|) : E.F    ValSig.active_pat_name 0
val (|B|_|) : int    ValSig.active_pat_name 0
member (|B|_|) : S.T    ValSig.active_pat_name 0
abstract (|B|_|) : int    ValSig.active_pat_name 0
";

/// Where the name of an active pattern is, in the place of each name that it can stand for.
/// The document lists the fields.
#[test]
fn the_document_lists_where_the_name_of_an_active_pattern_is() {
    let lang = LanguageVersion::V11_0;
    let (_, schema) = case_of(lang).expect("a published version");
    let name = schema.types("ActivePatName")[0];
    let (mut all, mut fields) = (String::new(), BTreeSet::new());
    for (file, kind) in FILES {
        for span in places(file) {
            let text = format!("{}(|B|_|){}", &file[..span.start], &file[span.end..]);
            let Ok(wire) = write(&parse_at(&text, *kind, lang)) else {
                continue;
            };
            let wire = File::decode(schema, &wire).expect("a file");
            let is_it = |node: usize| {
                let cases = Value::List(["B", "_"].map(|c| Value::Text(c.to_owned())).into());
                wire.nodes[node] == (name, vec![cases])
            };
            let mut of = Vec::new();
            for (ty, values) in &wire.nodes {
                let (owner, types) = &schema.nodes[*ty];
                let value = |name| &values[types.iter().position(|f| f.name == name).unwrap()];
                for (field, had) in types.iter().zip(values) {
                    let mut there = Vec::new();
                    nodes(had, &mut there);
                    let Some(nth) = there.iter().position(|node| is_it(*node)) else {
                        continue;
                    };
                    let before = match (owner.as_str(), field.name.as_str()) {
                        ("LongIdent", "active_pat_names") => match value("active_pat_positions") {
                            Value::List(at) => match at[nth] {
                                Value::Number(before) => before,
                                ref other => panic!("{other:?}"),
                            },
                            other => panic!("{other:?}"),
                        },
                        ("LongIdentPat", "active_pat_name") => {
                            let mut head = Vec::new();
                            nodes(value("head"), &mut head);
                            let parts = head.first().map_or(0, |head| {
                                let (ty, values) = &wire.nodes[*head];
                                let fields = &schema.nodes[*ty].1;
                                let at = fields.iter().position(|f| f.name == "idents");
                                match &values[at.expect("a field")] {
                                    Value::List(idents) => idents.len(),
                                    other => panic!("{other:?}"),
                                }
                            });
                            parts as i64
                        }
                        _ => {
                            assert_eq!(value("ident"), &Value::Option(None), "{text}");
                            0
                        }
                    };
                    of.push((format!("{owner}.{}", field.name), before));
                }
            }
            let [(field, before)] = of.as_slice() else {
                panic!("{text}: {of:?}");
            };
            let start = text[..span.start].rfind('\n').map_or(0, |at| at + 1);
            let line = text[start..].lines().next().expect("a line").trim_start();
            all.push_str(&format!("{line}    {field} {before}\n"));
            fields.insert(field.clone());
        }
    }
    assert_eq!(all, ACTIVE_PATTERNS, "{all}");

    let (_, table) = DOCUMENT
        .split_once("| field | where the name is |\n| --- | --- |\n")
        .expect("the document has the table");
    let rows = table.lines().take_while(|line| line.starts_with('|'));
    let documented = rows.map(|row| row.split('`').nth(1).expect("a field").to_owned());
    assert_eq!(documented.collect::<BTreeSet<_>>(), fields);
}

/// What the document says that a tree leaves out, where F#'s tree has no more than the
/// place of it, or has it beside the program. `collisions.rs` has the rest of that list.
#[test]
fn what_the_document_says_that_a_tree_leaves_out() {
    for (one, other) in [
        ("let a = 1 // b\n", "let a = 1\n"),
        (
            "#if C\nlet b = 2\n#else\nlet a = 1\n#endif\n",
            "let a = 1\n",
        ),
        ("type T =\n    | A\n    | B\n", "type T = A | B\n"),
        (
            "let a = function | 1 -> 2 | _ -> 3\n",
            "let a = function 1 -> 2 | _ -> 3\n",
        ),
        (
            "let a = let b = 1 in b\n",
            "let a =\n    let b = 1\n    b\n",
        ),
        ("let a = 1;;\nlet b = 2\n", "let a = 1\nlet b = 2\n"),
    ] {
        for lang in [LanguageVersion::V4_6, LanguageVersion::V11_0] {
            let wire = |text| {
                assert!(dump(text, FileKind::Impl, lang).is_some(), "{text}");
                write(&parse_at(text, FileKind::Impl, lang)).expect("a wire")
            };
            assert!(wire(one) == wire(other), "{one}\n{other}");
        }
    }
}

/// What the document says of copying each: a print tree takes a word for a name, and
/// refuses `_` and each operator but a `.. ..` with more than one space; and F# gives `base` and `mod` the tree that it gives them
/// in double backticks, but not `global`.
#[test]
fn the_words_that_are_no_names_in_a_print_tree() {
    for word in ["global", "base", "mod", "new"] {
        assert!(Ident::new(word).is_ok(), "{word}");
    }
    for other in ["_", "+", "~-", "?<-", ".[]", ".. ..", "<@ @>"] {
        assert!(Ident::new(other).is_err(), "{other}");
    }
    assert!(Ident::new("..   ..").is_ok(), "the document says so");
    assert!(Ident::new("|E|_|").is_ok(), "the document says so");
    // Our parser takes `or` in parentheses alone, and F# doesn't take that.
    let parse = |text| write(&parse_at(text, FileKind::Impl, LanguageVersion::V11_0));
    assert!(parse("let a = b or c\n").is_err());
    for text in ["let a = (or) b c\n", "let (or) a b = c\n"] {
        assert!(parse(text).is_ok(), "{text}");
        let taken = dump(text, FileKind::Impl, LanguageVersion::V11_0);
        assert!(taken.is_none(), "{text}");
    }
    let tree = |text: &str| {
        let json = dump(text, FileKind::Impl, LanguageVersion::V11_0);
        program_of(&json.expect("F# takes it"))
    };
    for (bare, quoted, is_same) in [
        ("base.P", "``base``.P", true),
        ("L.(mod)", "L.``mod``", true),
        ("L.(|E|_|)", "L.``|E|_|``", true),
        ("global.P", "``global``.P", false),
    ] {
        let [bare, quoted] = [bare, quoted].map(|path| tree(&format!("let a = {path}\n")));
        assert_eq!(bare == quoted, is_same, "{bare}\n{quoted}");
    }
}
