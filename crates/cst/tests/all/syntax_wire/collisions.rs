//! Two files with the same wire have the same tree in F#'s own parser, but for what
//! [`ACCEPTED`] lists.
//!
//! A source generator reads the wire and nothing else of a file. So where two
//! programs have one wire, a generator that copies code writes one of them where it
//! was given the other, and neither it nor anybody else can see that. Comparing our
//! parse with F#'s can't find this: that comparison reads our whole tree, and the
//! wire has only what the accessors of a facade answer.
//!
//! The search changes one small thing in a seed (it deletes a token, writes another
//! beside it, swaps it with the next, moves it nearer or further, or puts parentheses
//! round some), writes the wire of each result, and asks F# about those that have a
//! wire in common. It can only find two texts that are both within one change of one
//! seed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::{Token, lex};
use borzoi_cst::parser::FileKind;
use borzoi_cst::syntax::{NodeOrToken, SyntaxKind, WalkEvent};
use borzoi_oracle_harness::panic_silence::catch_unwind_silent;
use borzoi_syntax_wire::write;
use serde_json::Value;

use super::written::{corpus_files, parse_at};
use crate::common::fcs_record::read_fcs_record;
use crate::common::normalised_ast::is_adjacent_list_app;
use crate::common::oracle::ORACLE_SUPPORT_FLOOR;
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors, par_map, read_corpus_source};
use crate::print_roundtrip::generated::printed_files;

/// Something that F#'s tree says and no wire does.
struct Accepted {
    name: &'static str,
    /// Why no program can show it, or how a generator can tell that the wire leaves it
    /// out.
    why: &'static str,
    /// Two implementation files that have the same wire, and differ in this alone.
    pair: (&'static str, &'static str),
    /// Which of [`ENDS`] take the pair.
    at: &'static [LanguageVersion],
    /// Takes the difference out of F#'s tree: it is given each union case, as its name
    /// and then its fields.
    forget: fn(&mut Vec<Value>),
}

const ACCEPTED: &[Accepted] = &[
    Accepted {
        name: "the arrow of a `for`",
        why: "`for x in s -> e` is `for x in s do yield e`. F# only remembers the arrow to warn \
              about a `for` that isn't in a list, an array or a sequence, where neither of \
              the two compiles.",
        pair: (
            "let a = [ for i in b -> i ]\n",
            "let a = [ for i in b do yield i ]\n",
        ),
        at: ENDS,
        forget: |case| {
            if case[0] == "ForEach" {
                case.retain(|field| field[0] != "SeqExprOnly");
            }
        },
    },
    Accepted {
        name: "a separator after the last field",
        why: "F# keeps the separator after each field for tools that format code, and its type \
              checker never reads it.",
        pair: ("let { B = b } = a\n", "let { B = b; } = a\n"),
        at: ENDS,
        forget: |case| {
            fn forget(value: &mut Value) {
                match value {
                    Value::Array(items) => items.iter_mut().for_each(forget),
                    Value::String(text) if text == SEPARATOR => *value = Value::Null,
                    _ => {}
                }
            }
            case.iter_mut().for_each(forget);
        },
    },
    Accepted {
        name: "the value of `__LINE__`",
        why: "No position is on the wire. The word itself is, so a generator that meets it can \
              see that it doesn't know the value.",
        pair: ("let a = __LINE__\n", "\nlet a = __LINE__\n"),
        at: ENDS,
        forget: |case| {
            if case[0] == "SourceIdentifier" {
                case.truncate(2);
            }
        },
    },
    Accepted {
        name: "a directive about warnings",
        why: "From F# 10, `#nowarn` and `#warnon` can be anywhere between two tokens, and F# \
              keeps them beside its tree. They change only which warnings it reports.",
        pair: ("let a = 1\n", "#nowarn \"1\"\nlet a = 1\n"),
        at: &[LanguageVersion::V11_0],
        forget: |case| {
            let trivia = case.iter_mut().filter_map(Value::as_object_mut);
            for of in trivia.filter(|of| of.contains_key("WarnDirectives")) {
                of.remove("WarnDirectives");
            }
        },
    },
    Accepted {
        name: "parentheses round the type of a trait call",
        why: "`(^a)` is the type `^a`.",
        pair: (
            "let inline f (x: ^a) = (^a : (static member M : ^a -> int) x)\n",
            "let inline f (x: ^a) = ((^a) : (static member M : ^a -> int) x)\n",
        ),
        at: ENDS,
        forget: |case| {
            if case[0] == "TraitCall" && case[1][0] == "Paren" {
                case[1] = case[1][1].take();
            }
        },
    },
];

/// What [`program`] adds to an application that F# may read as an index, as nothing is
/// between the function and a list.
const INDEX: &str = "an index";

/// What [`program`] has for a separator that F# keeps after a field.
const SEPARATOR: &str = "a separator";

/// What [`program`] has for a word that F# keeps the place of, where there might be none.
const KEYWORD: &str = "a keyword";

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// F#'s tree of a file as `fcs-dump` writes it, as `[case, field, …]` for each union
/// case, without what is no part of the program: ranges, and the trivia but for the
/// keyword that a declaration starts with. An application that F# reads as an index by
/// its ranges says so. Two things that F# computes from the rest
/// go too: the names and number of a function's arguments (`SynValInfo`), and the
/// body that a `fun` is lowered to, whose source F# keeps beside it.
fn program(dump: &Value) -> Value {
    match dump {
        Value::Object(of) if of.contains_key("Start") && of.contains_key("End") => {
            Value::from("a range")
        }
        Value::Object(of) if of.contains_key("Line") && of.contains_key("Col") => {
            Value::from("a position")
        }
        Value::Object(of) => {
            if let Some(Value::String(case)) = of.get("Case") {
                let fields = of.get("Fields").and_then(Value::as_array);
                return union_case(dump, case, fields.map_or(&[], Vec::as_slice));
            }
            let kept = of.iter().filter(|(name, _)| {
                // A doc comment is on the wire, and other tests hold it to F#'s. The rest are
                // trivia.
                name.as_str() == "LeadingKeyword" || name.as_str() == "idText" || {
                    !name.ends_with("Keyword")
                        && !name.ends_with("Range")
                        && !name.ends_with("Ranges")
                        && !matches!(
                            name.as_str(),
                            "ConditionalDirectives" | "CodeComments" | "Lines"
                        )
                }
            });
            let kept = kept.map(|(name, value)| {
                // F# has nothing but the places of these.
                let value = match value {
                    Value::Array(all) if name == "WarnDirectives" => Value::from(all.len()),
                    _ => program(value),
                };
                (name.clone(), value)
            });
            Value::Object(kept.collect())
        }
        Value::Array(items) => {
            let items = items.iter().map(program);
            Value::Array(items.filter(|item| !is_position(item)).collect())
        }
        other => other.clone(),
    }
}

fn is_position(value: &Value) -> bool {
    matches!(text(value), "a range" | "a position")
}

/// What [`program`] gives for `dump`, which is the union case `name` with `fields`.
fn union_case(dump: &Value, name: &str, fields: &[Value]) -> Value {
    match name {
        "OriginalNotation" | "OriginalNotationWithParen" | "HasParenthesis" | "SynValInfo" => {
            return Value::from("a range");
        }
        // The path of the file, which each text has its own of.
        "ParsedImplFileInput" | "ParsedSigFileInput" => {
            let fields = fields.iter().skip(1).map(program);
            return Value::Array([Value::from(name)].into_iter().chain(fields).collect());
        }
        // The word, and what it stands for, which for the other two is where this file is.
        "SourceIdentifier" if fields[0] != "__LINE__" => {
            return Value::from(vec![name, text(&fields[0])]);
        }
        // The fields are two flags, the lowered arguments and body, and then those of the
        // source, if it is a `fun` that was written.
        "Lambda" if !fields[4].is_null() => {
            return Value::Array(vec![Value::from(name), program(&fields[4])]);
        }
        _ => {}
    }
    // The one place where F#'s checker gives a meaning to a range.
    // (`SynType.App` has no flag for its first field.)
    let index = name == "App" && fields[0].is_number() && is_adjacent_list_app(dump);
    let fields: Vec<Value> = fields.iter().map(program).collect();
    if name == "Some"
        && let [only] = fields.as_slice()
    {
        // `(range, position option)`, after a field, whose range is gone.
        if let Value::Array(pair) = only
            && let [position] = pair.as_slice()
            && (position.is_null() || *position == KEYWORD)
        {
            return Value::from(SEPARATOR);
        }
        if is_position(only) {
            return Value::from(KEYWORD);
        }
    }
    let fields = fields.into_iter().filter(|field| !is_position(field));
    let index = index.then(|| Value::from(INDEX));
    let case = [Value::from(name)].into_iter().chain(fields).chain(index);
    Value::Array(case.collect())
}

/// `tree` without the differences that `accepted` are.
fn forget(tree: &mut Value, accepted: &[&Accepted]) {
    match tree {
        Value::Array(items) => {
            if items.first().is_some_and(Value::is_string) {
                for one in accepted {
                    (one.forget)(items);
                }
            }
            items.iter_mut().for_each(|item| forget(item, accepted));
        }
        Value::Object(of) => of.values_mut().for_each(|value| forget(value, accepted)),
        _ => {}
    }
}

/// What F#'s parser says of `source`, or `None` if it reports an error.
fn dump(source: &str, kind: FileKind, lang: LanguageVersion) -> Option<String> {
    let dir = tempfile::tempdir().expect("a directory");
    // F# names a file without a module after the file, so all have one name.
    let path = dir.path().join(match kind {
        FileKind::Impl => "A.fs",
        FileKind::Sig => "A.fsi",
    });
    std::fs::write(&path, source).expect("write a file");
    let json = fcs_ast_batch_at(&path, &lang.to_string());
    (!fcs_parse_had_errors(&json)).then_some(json)
}

fn tree(json: &str) -> Value {
    program(&read_fcs_record(json)["ParseTree"])
}

/// Where two trees first differ: the cases around it, and what each has there.
fn difference(one: &Value, other: &Value, path: &mut Vec<String>) -> Option<String> {
    if one == other {
        return None;
    }
    let name = |value: &Value| match value {
        Value::Array(items) => match items.first().and_then(Value::as_str) {
            Some(case) => case.to_owned(),
            None => format!("a list of {}", items.len()),
        },
        other => other.to_string(),
    };
    if let (Value::Array(a), Value::Array(b)) = (one, other)
        && a.len() == b.len()
        && name(one) == name(other)
    {
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            path.push(format!("{}.{i}", name(one)));
            if let Some(found) = difference(x, y, path) {
                return Some(found);
            }
            path.pop();
        }
    }
    if let (Value::Object(a), Value::Object(b)) = (one, other)
        && a.keys().eq(b.keys())
    {
        for (key, x) in a {
            path.push(key.clone());
            if let Some(found) = difference(x, &b[key], path) {
                return Some(found);
            }
            path.pop();
        }
    }
    let around = &path[path.len().saturating_sub(4)..];
    Some(format!(
        "{}: {} and {}",
        around.join(" > "),
        name(one),
        name(other)
    ))
}

/// What the search writes beside each token of a seed.
const WRITTEN: &[&str] = &[
    "-",
    "(-)",
    "+",
    "+.",
    "?+",
    "%",
    "(%)",
    "%%",
    "&",
    "&&",
    "!",
    "~~",
    "*",
    "?",
    "struct",
    "rec",
    "mutable",
    "inline",
    "static",
    "private",
    "new",
    "_",
    "in",
    ";",
    "lazy",
    "|",
    "#",
    "fixed",
    "const",
    "null",
    "as",
    "()",
    "1",
    "B",
    "``B``",
    ".B",
    ".(|B|_|)",
    "(|B|_|)",
    "<B>",
    ", ..",
    "[<A>]",
    "then",
    "->",
    "yield",
    "global.",
    "base.",
    ": B",
    "= B",
    "and",
    "override",
    "default",
    "abstract",
    "member",
    "val",
    "with",
    "\n",
    "\"\"",
    "when",
    "<-",
    "not struct",
];

/// Everything one small change from `seed`, and `seed`.
fn near(seed: &str) -> BTreeSet<String> {
    let is_trivia = |token: &Token| {
        matches!(
            token,
            Token::Whitespace | Token::Newline | Token::LineComment | Token::BlockComment
        )
    };
    let tokens: Vec<_> = lex(seed)
        .filter(|(token, _)| !token.as_ref().is_ok_and(is_trivia))
        .map(|(_, span)| span)
        .collect();
    let mut all = BTreeSet::from([seed.to_owned()]);
    for (i, here) in tokens.iter().enumerate() {
        let (before, token, after) = (&seed[..here.start], &seed[here.clone()], &seed[here.end..]);
        all.insert(format!(
            "{before}{}{after}",
            " ".repeat(token.chars().count())
        ));
        all.insert(format!("{before} {token}{after}"));
        all.insert(format!("{}{token}{after}", before.trim_end_matches(' ')));
        for last in tokens.iter().skip(i).take(4) {
            let (inside, after) = (&seed[here.start..last.end], &seed[last.end..]);
            all.insert(format!("{before}({inside}){after}"));
        }
        for close in tokens.iter().skip(i + 1) {
            if token == "(" && &seed[close.clone()] == ")" {
                let (inside, after) = (&seed[here.end..close.start], &seed[close.end..]);
                all.insert(format!("{before} {inside} {after}"));
            }
        }
        for written in WRITTEN {
            all.insert(format!("{before}{written} {token}{after}"));
            all.insert(format!("{before}{token} {written}{after}"));
            all.insert(format!("{before}{written}{after}"));
        }
        if let Some(next) = tokens.get(i + 1) {
            let (between, after) = (&seed[here.end..next.start], &seed[next.end..]);
            all.insert(format!(
                "{before}{}{between}{token}{after}",
                &seed[next.clone()]
            ));
        }
    }
    all
}

/// How much a search looked at.
#[derive(Debug, Default)]
struct Looked {
    texts: usize,
    wires: usize,
    /// The texts that F# was asked about, as another has the same wire.
    asked: usize,
    /// Two programs of which our parser makes one.
    of_our_parser: BTreeSet<(String, String)>,
}

/// What our parser made of a text, but for the places of its parts and the trivia.
fn shape(text: &str, kind: FileKind, lang: LanguageVersion) -> Vec<(usize, SyntaxKind, String)> {
    let mut depth = 0;
    let mut shape = Vec::new();
    for event in parse_at(text, kind, lang).root.preorder_with_tokens() {
        match event {
            WalkEvent::Enter(NodeOrToken::Node(node)) => {
                shape.push((depth, node.kind(), String::new()));
                depth += 1;
            }
            WalkEvent::Leave(NodeOrToken::Node(_)) => depth -= 1,
            WalkEvent::Enter(NodeOrToken::Token(token)) => {
                if !token.kind().is_trivia() && !token.text().is_empty() {
                    shape.push((depth, token.kind(), token.text().to_owned()));
                }
            }
            WalkEvent::Leave(NodeOrToken::Token(_)) => {}
        }
    }
    shape
}

/// Whether our parser is why the texts `a` and `b` have one wire, where F# gives each of
/// `a` one tree and each of `b` another: it made one tree of an `a` and a `b` too, so no
/// accessor could tell those apart. Whether an application is adjacent is in no shape,
/// but an accessor does say it.
fn is_of_our_parser(
    (a, of_a): (&[String], &Value),
    (b, of_b): (&[String], &Value),
    kind: FileKind,
    lang: LanguageVersion,
) -> bool {
    fn without_index(tree: &Value) -> Value {
        match tree {
            Value::Array(items) => {
                let items = items.iter().filter(|item| *item != INDEX);
                Value::Array(items.map(without_index).collect())
            }
            Value::Object(of) => {
                let fields = of.iter();
                let fields = fields.map(|(name, field)| (name.clone(), without_index(field)));
                Value::Object(fields.collect())
            }
            other => other.clone(),
        }
    }
    let shapes = |texts: &[String]| -> HashSet<_> {
        let texts = texts.iter();
        texts.map(|text| shape(text, kind, lang)).collect()
    };
    without_index(of_a) != without_index(of_b) && !shapes(a).is_disjoint(&shapes(b))
}

/// Searches near one seed. Gives each kind of collision that `accepted` has not, with a
/// pair of texts.
fn search(
    seed: &str,
    kind: FileKind,
    lang: LanguageVersion,
    accepted: &[&Accepted],
) -> (Looked, BTreeMap<String, (String, String)>) {
    let mut looked = Looked::default();
    let mut of_wire: HashMap<Vec<u8>, Vec<String>> = HashMap::new();
    for text in near(seed) {
        looked.texts += 1;
        // A parser that panics on a broken file is for other tests.
        let Ok(parse) = catch_unwind_silent(|| parse_at(&text, kind, lang)) else {
            continue;
        };
        if let Ok(wire) = write(&parse) {
            looked.wires += 1;
            of_wire.entry(wire).or_default().push(text);
        }
    }
    let tree = |text: &str, lang| {
        let mut tree = tree(&dump(text, kind, lang)?);
        forget(&mut tree, accepted);
        Some(tree)
    };
    let mut found = BTreeMap::new();
    for texts in of_wire.into_values().filter(|texts| texts.len() > 1) {
        looked.asked += texts.len();
        // The texts of each tree that F# has of these.
        let mut programs: Vec<(Value, Vec<String>)> = Vec::new();
        for text in texts {
            let Some(tree) = tree(&text, lang) else {
                continue;
            };
            match programs.iter_mut().find(|(other, _)| *other == tree) {
                Some((_, texts)) => texts.push(text),
                None => programs.push((tree, vec![text])),
            }
        }
        let Some(((of_a, a), others)) = programs.split_first() else {
            continue;
        };
        for (of_b, b) in others {
            let pair = (a[0].clone(), b[0].clone());
            // An older compiler reads the versions below the floor, and some of its rules of
            // layout aren't those of the newer one. Our parser follows the newer one at every
            // version (`docs/ast-versioning-plan.md`, D12), so it has to make two programs of
            // them too.
            if lang < ORACLE_SUPPORT_FLOOR {
                let newer = [&pair.0, &pair.1].map(|text| tree(text, ORACLE_SUPPORT_FLOOR));
                if newer.iter().any(Option::is_none) || newer[0] == newer[1] {
                    continue;
                }
            }
            if is_of_our_parser((a, of_a), (b, of_b), kind, lang) {
                looked.of_our_parser.insert(pair);
                continue;
            }
            let what = difference(of_a, of_b, &mut Vec::new()).expect("two trees");
            found.entry(what).or_insert(pair);
        }
    }
    (looked, found)
}

type Seed = (String, FileKind);

/// Searches near every seed at every one of `langs`, and fails on a collision.
fn search_all(seeds: &[Seed], langs: &[LanguageVersion]) -> Looked {
    let accepted: Vec<&Accepted> = ACCEPTED.iter().collect();
    let found = par_map(seeds.len() * langs.len(), |i| {
        let (seed, kind) = &seeds[i / langs.len()];
        let lang = langs[i % langs.len()];
        let (looked, found) = search(seed, *kind, lang, &accepted);
        (looked, lang, found)
    });
    let mut total = Looked::default();
    let mut all = BTreeMap::new();
    for (looked, lang, found) in found {
        total.texts += looked.texts;
        total.wires += looked.wires;
        total.asked += looked.asked;
        total.of_our_parser.extend(looked.of_our_parser);
        for (what, (a, b)) in found {
            let shorter = |old: &(LanguageVersion, String, String)| a.len() < old.1.len();
            if all.get(&what).is_none_or(shorter) {
                all.insert(what, (lang, a, b));
            }
        }
    }
    println!(
        "{} texts, {} with a wire, and {} of those asked about",
        total.texts, total.wires, total.asked
    );
    for (a, b) in &total.of_our_parser {
        println!("our parser makes one program of these two:\n--\n{a}\n--\n{b}");
    }
    let failures: Vec<String> = all
        .iter()
        .map(|(what, (lang, a, b))| format!("{what}, at F# {lang}:\n--\n{a}\n--\n{b}"))
        .collect();
    assert!(
        failures.is_empty(),
        "{} differences in F#'s tree that no wire has. Give each an accessor:\n\n{}",
        failures.len(),
        failures.join("\n==========\n")
    );
    total
}

/// The oldest version and the newest that have a wire.
const ENDS: &[LanguageVersion] = &[LanguageVersion::V4_6, LanguageVersion::V11_0];

/// F# with each construct that has something to lose, in pieces that are small enough
/// to search near.
const SEEDS: &[&str] = &[
    "let a = -f\nlet b = x - -f\n",
    "let a = +f (-g) %h\nlet c = !y\n",
    "let a = f x y |> g\nlet b = x.Y(1).Z<int>.W\n",
    "let a = A.B.C (D.E, ?F = 1)\n",
    "let a = { b with C = 1; D.E = 2 }\nlet c = {| A = 1 |}\n",
    "let a = [ for i in 1 .. 3 -> i ]\n",
    "let f x =\n    match x with\n    | A (b, c) when a -> 2\n    | { X.Y = 1 } & _ -> 3\n    | :? int as i -> 4\n",
    "let x : float<kg m / s^2> = y\n",
    "let private a, b = 1, 2\nlet rec f<'a> (x : 'a) = x\n",
    "type T =\n    inherit B\n    val mutable x : int\n    new (a) = { inherit B(a); x = 1 } then f a\n",
    "type T() =\n    member x.P with get () = 1 and set v = ()\n    static member (+) (a, b) = a\n",
    "type T() =\n    static member (%) with get () = 1\n",
    "type T() =\n    member val A = 1 with get, set\n    override x.B() = 1\n",
    "[<D>]\nextern int f(int* x, [<A>] byte& y)\n",
    "#nowarn \"1\" FS2 3\nexception X of int * y: string\n",
    "open A.B\nmodule E = F.G\n",
    "let inline f< ^T when ^T : (static member Z : ^T)> (x : ^T) = (^T : (static member Z : ^T) ())\n",
    "let f (x: #I) (z: I<_>) (w: struct (a * b)) : int = 1\n",
    "let f = async {\n    let! a = b\n    do! h\n    return! b\n}\n",
    "let a = (b : int list)[0]\nlet c = d[0] (e f)[1]\n",
    "let a = __LINE__, __SOURCE_FILE__\n",
];

#[test]
fn one_wire_is_one_program() {
    let seeds: Vec<Seed> = SEEDS
        .iter()
        .map(|seed| ((*seed).to_owned(), FileKind::Impl))
        .collect();
    let looked = search_all(&seeds, ENDS);
    // A search whose seeds have no wire, or none in common, proves nothing.
    assert!(looked.asked > 1_000, "{looked:?}");
    assert_eq!(looked.of_our_parser, BTreeSet::new());
}

/// Each accepted difference is one: its pair has one wire at each end, and F#'s trees
/// differ there, by that difference and no other.
#[test]
fn each_accepted_difference_is_on_no_wire() {
    for one in ACCEPTED {
        for &lang in one.at {
            let (a, b) = one.pair;
            let wire = |text| write(&parse_at(text, FileKind::Impl, lang)).expect("a wire");
            assert!(
                wire(a) == wire(b),
                "a wire says {} at F# {lang}, so take it out of the list ({})",
                one.name,
                one.why
            );
            let tree = |text| tree(&dump(text, FileKind::Impl, lang).expect("no error"));
            let (mut of_a, mut of_b) = (tree(a), tree(b));
            assert_ne!(of_a, of_b, "{} at F# {lang}", one.name);
            forget(&mut of_a, &[one]);
            forget(&mut of_b, &[one]);
            let more = difference(&of_a, &of_b, &mut Vec::new());
            assert_eq!(more, None, "{} at F# {lang}", one.name);
        }
    }
}

/// The shortest declarations of the corpus that between them have each pair of
/// neighbours that any short declaration has in our tree.
fn from_the_corpus(lang: LanguageVersion) -> Vec<Seed> {
    let files = corpus_files();
    let all = par_map(files.len(), |i| {
        let mut seeds = Vec::new();
        let Ok(source) = read_corpus_source(&files[i]) else {
            return seeds;
        };
        let kind = match files[i].extension() {
            Some(e) if e == "fsi" => FileKind::Sig,
            _ => FileKind::Impl,
        };
        let parse = parse_at(&source, kind, lang);
        if write(&parse).is_err() {
            return seeds;
        }
        for declaration in parse.root.children().flat_map(|m| m.children()) {
            let range = declaration.text_range();
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            let starts_a_line = start == 0 || source.as_bytes()[start - 1] == b'\n';
            if end - start > 350 || !starts_a_line {
                continue;
            }
            let mut has = BTreeSet::new();
            for node in declaration.descendants() {
                let kinds = node.children_with_tokens().map(|child| child.kind());
                let kinds: Vec<_> = kinds.filter(|kind| !kind.is_trivia()).collect();
                has.insert((node.kind(), None, kinds.first().copied()));
                let pairs = kinds.windows(2);
                has.extend(pairs.map(|pair| (node.kind(), Some(pair[0]), Some(pair[1]))));
            }
            let text = &source[start..end];
            let text = match kind {
                FileKind::Impl => format!("{text}\n"),
                FileKind::Sig => format!("module M\n{text}\n"),
            };
            seeds.push((text, kind, has));
        }
        seeds
    });
    let mut all: Vec<_> = all.into_iter().flatten().collect();
    all.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
    let mut met = BTreeSet::new();
    let new = all.into_iter().filter(|(_, _, has)| {
        !has.is_subset(&met) && {
            met.extend(has.iter().copied());
            true
        }
    });
    new.map(|(text, kind, _)| (text, kind)).collect()
}

/// Ignored: it parses some millions of texts, and asks F# about some hundreds of
/// thousands.
///
/// `BORZOI_COLLISION_STRIDE=n` searches near every `n`th seed.
#[test]
#[ignore]
fn one_wire_is_one_program_near_the_corpus() {
    let stride = std::env::var("BORZOI_COLLISION_STRIDE");
    let stride: usize = stride.map_or(1, |n| n.parse().expect("a number"));
    let mut seeds = from_the_corpus(LanguageVersion::V11_0);
    assert!(seeds.len() > 1_000, "{} seeds", seeds.len());
    seeds.extend(
        printed_files(200)
            .into_iter()
            .map(|text| (text, FileKind::Impl)),
    );
    let seeds: Vec<Seed> = seeds.into_iter().step_by(stride).collect();
    println!("{} seeds", seeds.len());
    search_all(&seeds, ENDS);
}
