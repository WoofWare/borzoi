//! What a source generator is written with (`borzoi-generator-author`): its reading of the
//! types and attributes of a syntax tree, held to the lowering that the printer's own
//! oracle reads a file with ([`lower`]), over those of the two corpora; its reading of a
//! name, held to the lexer, as the lowering's names have lost their backticks; and what a function written with it does as a generator. That one
//! exported with it runs as a module, [`super::module`] holds.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::{Token, lex};
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use borzoi_generator::{Input, Language, Output, Request};
use borzoi_generator_author::syntax::{MAX_PARTS, attributes, ident, long_ident, ty, unquoted};
use borzoi_generator_author::{Given, Stop, step};
use borzoi_print::names::Ident;
use borzoi_print::tree::{Expr, ImplFile, ModuleDecl, ModuleDecls, Type};
use borzoi_print::version::V11_0;
use borzoi_syntax_wire::{WriteError, v11};

use crate::common::normalised_ast::{
    NormalisedAttribute, NormalisedDecl, NormalisedRecordDeclItem, NormalisedRoot, NormalisedType,
    NormalisedTypeDefn, NormalisedTypeRepr, normalise_parse,
};
use crate::common::{
    catch_unwind_silent, collect_fsharp_corpus_files, corpus_root, myriad_corpus_root, par_map,
    read_corpus_source,
};
use crate::print_roundtrip::names::{RELEASED_WORDS, fcs_keywords, lexer_words};
use crate::print_roundtrip::{lower, panic_message};
use crate::syntax_wire::bounds::{node, v11 as facade};
use crate::syntax_wire::schema::{File, Schema, Value};

/// The type definitions of `decls`, and of the modules in them, in order.
fn defns<'t>(
    decls: &mut dyn Iterator<Item = v11::ModuleDecl<'t>>,
    out: &mut Vec<v11::TypeDefn<'t>>,
) {
    for decl in decls {
        match decl {
            v11::ModuleDecl::Types(types) => out.extend(types.defns()),
            v11::ModuleDecl::NestedModule(module) => defns(&mut module.decls(), out),
            _ => {}
        }
    }
}

/// [`defns`], of the oracle's tree.
fn wanted_defns<'t>(decls: &'t [NormalisedDecl], out: &mut Vec<&'t NormalisedTypeDefn>) {
    for decl in decls {
        match decl {
            NormalisedDecl::Types(types) => out.extend(types),
            NormalisedDecl::NestedModule { decls, .. } => wanted_defns(decls, out),
            _ => {}
        }
    }
}

/// How many were read, and how many were not.
#[derive(Debug, Default, Clone, Copy)]
struct Tally {
    types: [usize; 2],
    attributes: [usize; 2],
}

/// What the library must read where the lowering reads `wanted`, in a file of the text
/// `src`: the same, but for a path from `global`, which the lowering reads as the name
/// ``` ``global`` ``` (#1562).
fn expected<T: std::fmt::Debug>(wanted: Option<T>, src: &str) -> Option<T> {
    wanted.filter(|wanted| {
        let is_rooted = format!("{wanted:?}").contains("Ident(\"global\")");
        assert!(
            !(is_rooted && src.contains("``global``")),
            "either, in:\n{src}"
        );
        !is_rooted
    })
}

impl Tally {
    /// A type is read if and only if the lowering reads it, as the same.
    fn check_type(&mut self, got: v11::Type<'_>, wanted: &NormalisedType, src: &str) {
        let read = ty(got);
        let wanted = expected(lower::ty(wanted).ok(), src);
        assert_eq!(read.clone().ok(), wanted, "{read:?}");
        self.types[usize::from(read.is_err())] += 1;
    }

    /// Attributes are read if and only if the lowering reads them and none has a target or
    /// an argument, as the same.
    fn check_attributes<'t>(
        &mut self,
        got: impl Iterator<Item = v11::AttributeList<'t>> + Clone,
        wanted: &[Vec<NormalisedAttribute>],
        src: &str,
    ) {
        let read = attributes::<V11_0>(got.clone());
        let has_more = |a: v11::Attribute<'_>| a.target().is_some() || a.arg().is_some();
        let has_more = got.flat_map(|list| list.attributes()).any(has_more);
        let wanted = expected(lower::attributes_of::<V11_0>(wanted).ok(), src);
        assert_eq!(read.clone().ok(), wanted.filter(|_| !has_more), "{read:?}");
        self.attributes[usize::from(read.is_err())] += 1;
    }

    fn check_defn(&mut self, got: v11::TypeDefn<'_>, wanted: &NormalisedTypeDefn, src: &str) {
        let lists = |lists: Vec<_>| lists.into_iter();
        self.check_attributes(lists(got.attributes().collect()), &wanted.attributes, src);
        match (got.repr(), &wanted.repr) {
            (Some(v11::TypeDefnRepr::Abbrev(got)), NormalisedTypeRepr::Abbrev(wanted)) => {
                self.check_type(got.ty().expect("a type"), wanted, src);
            }
            (Some(v11::TypeDefnRepr::Record(got)), NormalisedTypeRepr::Record { fields, .. }) => {
                assert_eq!(got.items().count(), fields.len());
                for pair in got.items().zip(fields) {
                    let (v11::RecordReprItem::Field(got), NormalisedRecordDeclItem::Field(wanted)) =
                        pair
                    else {
                        continue;
                    };
                    self.check_attributes(
                        lists(got.attributes().collect()),
                        &wanted.attributes,
                        src,
                    );
                    self.check_type(got.ty().expect("a type"), &wanted.ty, src);
                }
            }
            _ => {}
        }
    }
}

fn sweep(path: &Path) -> Tally {
    let mut tally = Tally::default();
    let Some((src, parse)) = parsed(path) else {
        return tally;
    };
    let wire = match borzoi_syntax_wire::write(&parse) {
        Ok(wire) => wire,
        Err(WriteError::HasErrors) => return tally,
        Err(error) => panic!("{error:?}"),
    };
    let wanted = match catch_unwind_silent(|| normalise_parse(&parse)) {
        Ok(NormalisedRoot::Impl(wanted)) => wanted,
        Ok(NormalisedRoot::Sig(_)) => return tally,
        // The oracle does not model a type given as inline IL, `(# … #)`.
        Err(payload) if panic_message(&*payload).contains("LibraryOnlyILAssembly") => return tally,
        Err(payload) => std::panic::resume_unwind(payload),
    };
    let file = v11::File::read(&wire).expect("a wire");
    let v11::ParsedInput::ImplFile(got) = file.root() else {
        panic!("an implementation file");
    };
    let (mut found, mut expected) = (Vec::new(), Vec::new());
    for module in got.modules() {
        defns(&mut module.decls(), &mut found);
    }
    for module in &wanted.modules {
        wanted_defns(&module.decls, &mut expected);
    }
    assert_eq!(found.len(), expected.len(), "{path:?}");
    for (got, wanted) in found.into_iter().zip(expected) {
        tally.check_defn(got, wanted, &src);
    }
    tally
}

/// Whether `token` is one name, to our lexer: an identifier, in backticks or not.
fn is_name(token: &str) -> bool {
    let tokens: Vec<_> = lex(token).map(|(token, _)| token).collect();
    matches!(tokens[..], [Ok(Token::Ident(_) | Token::QuotedIdent(_))])
}

/// Whether [`ident`] is right about `token`: it reads each name that [`Ident`] holds, but
/// for a bare word of `keywords`, which may be a name to F#, and nothing else.
fn is_read_as_the_lexer_says(token: &str, keywords: &BTreeSet<String>) -> bool {
    match ident(token) {
        Ok(name) => is_name(token) && name == Ident::new(unquoted(token)).unwrap(),
        Err(_) => {
            !is_name(token) || keywords.contains(token) || Ident::new(unquoted(token)).is_err()
        }
    }
}

/// F#'s keywords and the words it reserves or once did, and our lexer's.
fn keywords() -> BTreeSet<String> {
    let released = RELEASED_WORDS.iter().map(|&word| word.to_owned());
    let words = fcs_keywords().into_iter().chain(lexer_words());
    words.chain(released).collect()
}

/// A name is a name. Over every keyword of F#'s own table and of our lexer, and every text of
/// up to three characters of a pool with one of each kind, bare and in backticks.
#[test]
fn a_token_is_read_as_a_name_where_the_lexer_has_one() {
    const POOL: &str = "Az_0'`.+-*()|!?: @#é中\"/<&";
    let keywords = keywords();
    let mut texts: Vec<String> = keywords.iter().cloned().collect();
    let mut last = vec![String::new()];
    for _ in 0..3 {
        let longer = last
            .iter()
            .flat_map(|text| POOL.chars().map(move |c| format!("{text}{c}")));
        last = longer.collect();
        texts.extend(last.iter().cloned());
    }
    texts.extend([".. ..", "..   ..", "``", "````"].map(str::to_owned));
    let mut read = 0;
    for text in texts {
        for token in [format!("``{text}``"), text] {
            assert!(is_read_as_the_lexer_says(&token, &keywords), "{token:?}");
            read += usize::from(ident(&token).is_ok());
        }
    }
    assert!(read > 5000, "{read}");
}

/// The same, over every name of every path that the two corpora hold.
#[test]
fn the_corpora_paths_are_read_as_the_lexer_says() {
    let keywords = keywords();
    let (_, schema): &(_, Schema) = facade();
    let ty = schema.types("LongIdent")[0];
    let idents = schema.nodes[ty].1.iter().position(|f| f.name == "idents");
    let idents = idents.expect("a path has names");
    let files = corpora();
    let checked = par_map(files.len(), |i| {
        let Some((_, parse)) = parsed(&files[i]) else {
            return 0;
        };
        let wire = match borzoi_syntax_wire::write(&parse) {
            Ok(wire) => wire,
            Err(WriteError::HasErrors) => return 0,
            Err(error) => panic!("{error:?}"),
        };
        let file = File::decode(schema, &wire).expect("a wire");
        let paths = file.nodes.iter().filter(|(of, _)| *of == ty);
        let mut names = 0;
        for name in paths.flat_map(|(_, fields)| match &fields[idents] {
            Value::List(names) => names,
            other => panic!("{other:?}"),
        }) {
            let Value::Text(name) = name else {
                panic!("{name:?}");
            };
            assert!(is_read_as_the_lexer_says(name, &keywords), "{name:?}");
            names += 1;
        }
        names
    });
    let checked: usize = checked.into_iter().sum();
    assert!(checked > 500_000, "{checked}");
}

/// The files of the two corpora.
fn corpora() -> Vec<PathBuf> {
    let roots = [corpus_root(), myriad_corpus_root()];
    roots
        .map(|root| collect_fsharp_corpus_files(&root).expect("a corpus"))
        .concat()
}

/// The file at `path` and the parse of it, unless it is not UTF-8.
fn parsed(path: &Path) -> Option<(String, Parse)> {
    let src = match read_corpus_source(path) {
        Ok(src) => src,
        Err(error) if error.is_non_utf8() => return None,
        Err(error) => panic!("{error}"),
    };
    let is_sig = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fsi"));
    let options = ParseOptions {
        file_kind: if is_sig {
            FileKind::Sig
        } else {
            FileKind::Impl
        },
        symbols: &HashSet::new(),
        lang: LanguageVersion::V11_0,
    };
    let parse = parse_with_options(&src, options);
    Some((src, parse))
}

/// Exactness. Every type that a record's field or an abbreviation has, and every attribute
/// of a type or a field, is read as the lowering reads it or not at all.
#[test]
fn types_and_attributes_are_read_as_the_lowering_reads_them() {
    let files = corpora();
    let mut total = Tally::default();
    for tally in par_map(files.len(), |i| sweep(&files[i])) {
        for (total, one) in [
            (&mut total.types, tally.types),
            (&mut total.attributes, tally.attributes),
        ] {
            total[0] += one[0];
            total[1] += one[1];
        }
    }
    assert!(
        total.types[0] > 3000 && total.attributes[0] > 3000,
        "{total:?}"
    );
}

/// Straight line. What is asked for and has not been given is the request, what has been
/// given is returned, and what cannot be read is a refusal that names it.
#[test]
fn an_input_is_asked_for_until_it_is_given() {
    let request = |path: &str| Request::SyntaxTree {
        path: path.to_owned(),
        language: Language::V11_0,
    };
    let generate = |given: &Given| {
        let both = [given.syntax_tree("a.fs")?, given.syntax_tree("b.fs")?];
        let count = |file: &v11::File| match file.root() {
            v11::ParsedInput::ImplFile(file) => file.modules().count(),
            v11::ParsedInput::SigFile(_) => 0,
        };
        let counts = both.iter().map(count);
        let counts: Vec<_> = counts.map(|n| n.to_string()).collect();
        let parameters = String::from_utf8_lossy(given.parameters());
        Err::<ImplFile<V11_0>, _>(Stop::Refuse(format!("{parameters} {}", counts.join(" "))))
    };
    let answered = |answers: &[(&str, &[u8])]| {
        let answers = answers.iter();
        let input = Input {
            parameters: b"p".to_vec(),
            answers: answers
                .map(|(path, answer)| (request(path), answer.to_vec()))
                .collect::<BTreeMap<_, _>>(),
        };
        Output::read(&step(&input.write(), generate)).expect("an output")
    };
    let wire = |text| {
        let options = ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang: LanguageVersion::V11_0,
        };
        borzoi_syntax_wire::write(&parse_with_options(text, options)).unwrap()
    };
    let (one, two) = (wire("module A\n"), wire("namespace A\nnamespace B\n"));
    assert_eq!(answered(&[]), Output::Need(request("a.fs"), Vec::new()));
    let first = answered(&[("a.fs", &one)]);
    assert_eq!(first, Output::Need(request("b.fs"), Vec::new()));
    let both = answered(&[("a.fs", &one), ("b.fs", &two)]);
    assert_eq!(both, Output::Refuse("p 1 2".to_owned()));

    let Output::Refuse(why) = answered(&[("a.fs", &one), ("b.fs", b"no wire")]) else {
        panic!("a refusal");
    };
    assert!(why.starts_with("the syntax tree of \"b.fs\": "), "{why}");
}

/// Any bytes are answered with an output, and so is a file too deep for the wire.
#[test]
fn a_step_always_gives_an_output() {
    let file = |depth| {
        let mut expr = Expr::Null;
        // A declaration is a level as well.
        for _ in 2..depth {
            expr = Expr::Lazy(Box::new(expr));
        }
        ModuleDecls::new(vec![ModuleDecl::Expr(expr)]).map(ImplFile::<V11_0>::AnonModule)
    };
    let given = move |input: &[u8], depth| {
        let output = step(input, |_| Ok(file(depth).expect("a file")));
        Output::read(&output).expect("an output")
    };
    let input = Input::default().write();
    assert!(matches!(given(b"no input", 2), Output::Refuse(_)));
    let on_its_stack = move || {
        let most = borzoi_print_wire::MAX_DEPTH;
        assert!(matches!(given(&input, most), Output::Done(_)));
        assert!(matches!(given(&input, most + 1), Output::Refuse(_)));
        // Deeper than there is stack to drop it with.
        assert!(matches!(given(&input, 400 * most), Output::Refuse(_)));
    };
    std::thread::Builder::new()
        .stack_size(borzoi_print_wire::STACK_BYTES)
        .spawn(on_its_stack)
        .unwrap()
        .join()
        .unwrap();
}

/// `text` as the host gives it.
fn read(text: &str) -> v11::File {
    let options = ParseOptions {
        file_kind: FileKind::Impl,
        symbols: &HashSet::new(),
        lang: LanguageVersion::V11_0,
    };
    let wire = borzoi_syntax_wire::write(&parse_with_options(text, options)).unwrap();
    v11::File::read(&wire).unwrap()
}

/// The declarations of `file`'s first module.
fn decls(file: &v11::File) -> Vec<v11::ModuleDecl<'_>> {
    let v11::ParsedInput::ImplFile(file) = file.root() else {
        panic!("an implementation file");
    };
    file.modules().next().expect("a module").decls().collect()
}

/// A path is all of its names or is refused: the wire has an active pattern's apart from the
/// others, and has operators, `global` and `base` among them, which are no names.
#[test]
fn a_path_is_read_whole() {
    let path_of = |text: &str| {
        let file = read(text);
        let decls = decls(&file);
        let [v11::ModuleDecl::Expr(decl)] = decls[..] else {
            panic!("an expression");
        };
        let Some(v11::Expr::LongIdent(path)) = decl.expr() else {
            panic!("a path: {:?}", decl.expr());
        };
        let path = long_ident(path.long_ident().expect("a path"))?;
        let names = path.segments().iter().map(|name| name.as_str().to_owned());
        Ok::<_, String>(names.collect::<Vec<_>>())
    };
    let names = |names: &[&str]| Ok(names.iter().map(|&name| name.to_owned()).collect());
    assert_eq!(path_of("A.B.c\n"), names(&["A", "B", "c"]));
    assert_eq!(path_of("A.``b c``\n"), names(&["A", "b c"]));
    assert_eq!(path_of("A.``global``\n"), names(&["A", "global"]));
    assert_eq!(path_of("``base``.b\n"), names(&["base", "b"]));
    assert_eq!(path_of("A.``or``\n"), names(&["A", "or"]));
    for refused in [
        "A.B.(|C|_|)\n",
        "A.(|C|D|)\n",
        "global.A.b\n",
        "base.b\n",
        "A.(+)\n",
        "A.( * )\n",
        "A.(.. ..)\n",
        "A.(..   ..)\n",
        "A.(or)\n",
    ] {
        assert!(path_of(refused).is_err(), "{refused}");
    }
}

/// `_` inside `n` types, each a pair of parentheses, or `t -> t` if `is_function`, as an
/// abbreviation's: a wire may be deeper than the parser goes, and have a node in two places.
fn deep_type(n: usize, is_function: bool) -> Vec<u8> {
    let (_, schema): &(_, Schema) = facade();
    let mut nodes = Vec::new();
    let place = |ty: usize, field: &str| {
        let mut fields = schema.nodes[ty].1.iter();
        fields.position(|f| f.name == field).expect("a field")
    };
    let mut add = |ty: &str, field: Option<(&str, bool)>| {
        let ty = schema.types(ty)[0];
        let set = field.map(|(field, is_list)| {
            let field = place(ty, field);
            let before = Value::Node(nodes.len() - 1);
            let value = if is_list {
                Value::List(vec![before])
            } else {
                Value::Option(Some(Box::new(before)))
            };
            (field, value)
        });
        let mut made = node(schema, ty, nodes.len(), set.clone());
        if let Some((_, value)) = set
            && ty == schema.types("FunType")[0]
        {
            made.1[place(ty, "ret")] = value;
        }
        nodes.push(made);
    };
    add("AnonType", None);
    let (ty, field) = if is_function {
        ("FunType", "arg")
    } else {
        ("ParenType", "inner")
    };
    (0..n).for_each(|_| add(ty, Some((field, false))));
    add("TypeAbbrev", Some(("ty", false)));
    add("TypeDefn", Some(("repr", false)));
    add("TypeDefnsDecl", Some(("defns", true)));
    add("ModuleOrNamespace", Some(("decls", true)));
    add("ImplFile", Some(("modules", true)));
    File { nodes }.encoded(schema)
}

/// A type is read, or refused as too deep or too large, on the stack that the host has.
#[test]
fn a_type_of_any_size_is_answered() {
    let read = |levels: usize, is_function| {
        let file = v11::File::read(&deep_type(levels - 1, is_function)).expect("a wire");
        let mut found = Vec::new();
        defns(&mut decls(&file).into_iter(), &mut found);
        let Some(v11::TypeDefnRepr::Abbrev(abbrev)) = found[0].repr() else {
            panic!("an abbreviation");
        };
        ty(abbrev.ty().expect("a type"))
    };
    let on_its_stack = move || {
        let most = borzoi_print_wire::MAX_DEPTH;
        assert_eq!(read(most, false), Ok(Type::Anon));
        for deeper in [most + 1, 400 * most] {
            let refusal = read(deeper, false).expect_err("too deep");
            assert!(refusal.contains("nested deeper than"), "{refusal}");
        }
        // Functions of `n` levels are of `2^n - 1` parts.
        let levels = MAX_PARTS.ilog2() as usize;
        assert!(read(levels, true).is_ok());
        for larger in [levels + 1, most] {
            let refusal = read(larger, true).expect_err("too large");
            assert!(refusal.contains("more than"), "{refusal}");
        }
    };
    std::thread::Builder::new()
        .stack_size(borzoi_print_wire::STACK_BYTES)
        .spawn(on_its_stack)
        .unwrap()
        .join()
        .unwrap();
}
