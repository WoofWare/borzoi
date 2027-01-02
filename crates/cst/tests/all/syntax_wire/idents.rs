//! What a path of the wire can have that isn't a name, held to the table in
//! `docs/syntax-wire.md` ("Names and paths").
//!
//! Each token of our lexer, and some of each other kind, is put in the place of each
//! name of some files that between them have every field that holds a path. Where
//! both parsers take the file, each part of each path that isn't an identifier is one
//! that the document lists for that place.

use std::collections::{BTreeMap, BTreeSet};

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
/// that a print tree's `Ident` refuses as an operator, as the document says it does.
fn word(text: &str) -> &str {
    match Ident::new(text) {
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
    let (idents, active) = (at("idents"), at("active_pat_names"));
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
                for (i, part) in parts.iter().enumerate() {
                    let Value::Text(text) = part else {
                        panic!("{part:?} is no text");
                    };
                    if is_name(text) {
                        continue;
                    }
                    let part = match i {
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

/// What of each file our parser takes at `lang` has in a place for a name that isn't one,
/// where F# takes the file too.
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
            let names = lex(file).filter(|(token, _)| {
                matches!(token, Ok(Token::Ident(name))
                    if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase())
            });
            for (_, span) in names {
                for token in [tokens[i].clone(), format!("( {} )", tokens[i])] {
                    let text = format!("{}{token}{}", &file[..span.start], &file[span.end..]);
                    let Ok(parse) = catch_unwind_silent(|| parse_at(&text, *kind, lang)) else {
                        continue;
                    };
                    let Ok(wire) = write(&parse) else { continue };
                    let wire = File::decode(schema, &wire).expect("a file");
                    let mut found = Found::new();
                    paths(schema, &wire, &mut found);
                    if found.is_empty() || dump(&text, *kind, lang).is_none() {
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

/// The places of each word but `global`, and the parts of a path that it is there.
const PLACES: &str = "\
_: GetSetMember.name First; LongIdentPat.head First Only
an operator: DotGetExpr.long_ident First Middle Last Only; GetSetMember.name Last Only; \
    LongIdentExpr.long_ident First Middle Last Only; LongIdentPat.head Last Only; \
    RecordField.field_name First Middle Last Only
base: LongIdentExpr.long_ident First; RecordField.field_name First
mod: DotGetExpr.long_ident First Middle Last Only; GetSetMember.name Last Only; \
    LongIdentExpr.long_ident First Middle Last Only; LongIdentPat.head Last Only; \
    RecordField.field_name First Middle Last Only
new: LongIdentPat.head Only
";

/// The document's table says what isn't a name, and [`PLACES`] and the rule for `global`
/// are what it says of where each can be.
#[test]
fn the_document_lists_what_a_path_has_that_is_no_name() {
    let mut found = Found::new();
    for lang in [LanguageVersion::V4_6, LanguageVersion::V11_0] {
        merge(&mut found, search(lang));
    }

    let (_, table) = DOCUMENT
        .split_once("| not a name | where it can be |\n| --- | --- |\n")
        .expect("the document has the table");
    let rows = table.lines().take_while(|line| line.starts_with('|'));
    let documented: BTreeSet<&str> = rows
        .map(|row| {
            row.split('|')
                .nth(1)
                .expect("a column")
                .trim()
                .trim_matches('`')
        })
        .collect();
    assert_eq!(documented, found.keys().map(String::as_str).collect());

    let global = found.remove("global").expect("a path from `global`");
    for (place, parts) in global {
        let is_start = parts.iter().all(|p| matches!(p, Part::First | Part::Only));
        assert!(is_start, "`global` is {parts:?} of {place}");
    }
    let places: String = found
        .iter()
        .map(|(word, places)| {
            let places = places.iter().map(|(place, parts)| {
                let parts: Vec<String> = parts.iter().map(|part| format!("{part:?}")).collect();
                format!("{place} {}", parts.join(" "))
            });
            format!("{word}: {}\n", places.collect::<Vec<_>>().join("; "))
        })
        .collect();
    assert_eq!(places, PLACES);
}

/// What the document says of copying each: a print tree takes a word for a name, and
/// refuses an operator and `_`; and F# gives `base` and `mod` the tree that it gives them
/// in double backticks, but not `global`.
#[test]
fn the_words_that_are_no_names_in_a_print_tree() {
    for word in ["global", "base", "mod", "new"] {
        assert!(Ident::new(word).is_ok(), "{word}");
    }
    for other in ["_", "+", "~-", "?<-", ".[]", ".. ..", "..   ..", "<@ @>"] {
        assert!(Ident::new(other).is_err(), "{other}");
    }
    let tree = |text: &str| {
        let json = dump(text, FileKind::Impl, LanguageVersion::V11_0);
        program_of(&json.expect("F# takes it"))
    };
    for (bare, quoted, is_same) in [
        ("base.P", "``base``.P", true),
        ("L.(mod)", "L.``mod``", true),
        ("global.P", "``global``.P", false),
    ] {
        let [bare, quoted] = [bare, quoted].map(|path| tree(&format!("let a = {path}\n")));
        assert_eq!(bare == quoted, is_same, "{bare}\n{quoted}");
    }
}
