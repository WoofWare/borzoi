//! What is written of a parse, read back, answers as the parse does.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_syntax_wire::{WriteError, write};

use super::drawn::places;
use super::schema::File;
use super::{CASES, Id, case_of, compare};
use crate::common::{collect_fsharp_corpus_files, corpus_root, par_map, read_corpus_source};

pub fn parse_at(src: &str, file_kind: FileKind, lang: LanguageVersion) -> Parse {
    let options = ParseOptions {
        file_kind,
        symbols: &HashSet::new(),
        lang,
    };
    parse_with_options(src, options)
}

/// Every published language version.
fn published() -> impl Iterator<Item = LanguageVersion> {
    CASES.iter().flat_map(|(case, _)| case.versions).copied()
}

/// The nodes that no accessor answers with, each in the node whose accessors say what is in
/// it, as `Binding`'s `return_type` does of a `BINDING_RETURN_INFO`.
const THROUGH_THE_PARENT: &[(SyntaxKind, SyntaxKind)] = &[
    (SyntaxKind::ATTRIBUTE_TARGET, SyntaxKind::ATTRIBUTE),
    (SyntaxKind::BINDING_RETURN_INFO, SyntaxKind::BINDING),
    (
        SyntaxKind::BINDING_RETURN_INFO,
        SyntaxKind::GET_SET_ACCESSOR,
    ),
    (
        SyntaxKind::CONSTRAINT_TYPE_ARGS,
        SyntaxKind::TYPAR_CONSTRAINT,
    ),
    (SyntaxKind::CONST_EXPR, SyntaxKind::HASH_DIRECTIVE_DECL),
    (SyntaxKind::DO_EXPR, SyntaxKind::MEMBER_DO),
    // The directives before a file's first namespace.
    (SyntaxKind::ERROR, SyntaxKind::IMPL_FILE),
    (SyntaxKind::ERROR, SyntaxKind::SIG_FILE),
    (SyntaxKind::NEW_EXPR, SyntaxKind::OBJ_EXPR),
    (SyntaxKind::SELF_CONSTRAINT, SyntaxKind::TYPAR_CONSTRAINT),
    (SyntaxKind::TYPAR_CONSTRAINTS, SyntaxKind::TYPE_DEFN),
];

/// Holds `parse` to its wire, and gives the file it is, or `None` if the parse has
/// an error and so no wire.
fn check_parse(parse: &Parse) -> Result<Option<File>, String> {
    let has_errors = !parse.errors.is_empty() || !parse.preprocessor.errors.is_empty();
    let bytes = match write(parse) {
        Err(WriteError::HasErrors) if has_errors => return Ok(None),
        Ok(bytes) if !has_errors => bytes,
        other => return Err(format!("{has_errors} errors, and {other:?}")),
    };
    let (case, schema) = case_of(parse.lang).expect("a published version");
    let file = File::decode(schema, &bytes).ok_or("the wire is no file of the schema")?;
    let mut compared = Err("nothing was read".to_owned());
    (case.read)(&bytes, &mut |root| {
        compared = compare((case.parsed)(parse), root);
    })
    .map_err(|e| e.to_string())?;
    let compared = compared?;
    let nodes = compared.len();
    for node in parse.root.descendants() {
        let under = node.parent().map(|parent| parent.kind());
        if !compared.contains_key(&Id::Parsed(node.clone()))
            && !THROUGH_THE_PARENT.contains(&(node.kind(), under.expect("a parent")))
        {
            return Err(format!(
                "no accessor reaches the {:?} in a {under:?}",
                node.kind()
            ));
        }
    }
    let marker = schema.types("Unsupported")[0];
    if file.nodes.iter().any(|(ty, _)| *ty == marker) {
        return Err("the wire has an `Unsupported`".to_owned());
    }
    // Nothing is written that no accessor reaches, and nothing twice.
    if nodes != file.nodes.len() {
        return Err(format!("{nodes} nodes in a file of {}", file.nodes.len()));
    }
    Ok(Some(file))
}

/// What a set of files filled of each facade's schema.
type Filled = BTreeMap<&'static str, BTreeSet<String>>;

/// Holds each of `files` to its wire at every published version, and gives what
/// they filled and how many wires there were.
fn check_files(files: &[PathBuf]) -> (Filled, usize) {
    let checked = par_map(files.len(), |i| {
        let path: &Path = &files[i];
        let src = match read_corpus_source(path) {
            Ok(src) => src,
            Err(err) if err.is_non_utf8() => return (Filled::new(), 0),
            Err(err) => panic!("{err}"),
        };
        let is_sig = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("fsi"));
        let kind = if is_sig {
            FileKind::Sig
        } else {
            FileKind::Impl
        };
        let (mut filled, mut wires) = (Filled::new(), 0);
        for lang in published() {
            let file = check_parse(&parse_at(&src, kind, lang))
                .unwrap_or_else(|e| panic!("{} at {lang}: {e}", path.display()));
            if let Some(file) = file {
                let (case, schema) = case_of(lang).expect("a published version");
                places(schema, &file, filled.entry(case.module).or_default());
                wires += 1;
            }
        }
        (filled, wires)
    });
    let mut all = Filled::new();
    let mut wires = 0;
    for (filled, n) in checked {
        for (module, places) in filled {
            all.entry(module).or_default().extend(places);
        }
        wires += n;
    }
    (all, wires)
}

pub fn corpus_files() -> Vec<PathBuf> {
    collect_fsharp_corpus_files(&corpus_root()).expect("walk the corpus")
}

#[test]
fn a_sample_of_the_corpus_answers_alike() {
    let files: Vec<PathBuf> = corpus_files().into_iter().step_by(40).collect();
    let (_, wires) = check_files(&files);
    assert!(
        wires > files.len(),
        "{wires} wires of {} files",
        files.len()
    );
}

/// F# for the places of a schema that no corpus file our parser takes fills, each
/// with the places it is for.
const FIXTURES: &[(&str, FileKind, &[&str])] = &[
    (
        "module M\nuse x = f ()\n",
        FileKind::Impl,
        &["LetDecl.is_use true"],
    ),
    (
        "type T() =\n    use x = f ()\n    member _.M = 1\n",
        FileKind::Impl,
        &["MemberLetBindings.is_use true"],
    ),
    (
        "type T = (# \"int32\" #)\n",
        FileKind::Impl,
        &["InlineIlRepr"],
    ),
    (
        "type E =\n    | ( :: ) = 1\n",
        FileKind::Impl,
        &["EnumCase.operator_name? true"],
    ),
    (
        "let f (x: C<int>.D<string>) = x\n",
        FileKind::Impl,
        &["LongIdentAppType.type_args[] true"],
    ),
    (
        "let f x = match x with 1<m> -> 0 | _ -> 1\n",
        FileKind::Impl,
        &[
            "MeasureLitPat",
            "MeasureLitPat.const_pat? true",
            "MeasureLitPat.measure? true",
        ],
    ),
    (
        "let x = 1.0<^u>\n",
        FileKind::Impl,
        &["MeasureVar.is_head_type true"],
    ),
    (
        "extern void* Read()\n",
        FileKind::Impl,
        &["ExternRet.c_type_suffixes[] true"],
    ),
    (
        "/// A comment.\nextern int private f()\n",
        FileKind::Impl,
        &["ExternDecl.access? true", "ExternDecl.doc? true"],
    ),
    (
        "let inline f x =\n    g x\n    when 'T struct = h x\n",
        FileKind::Impl,
        &["StaticOptCondition.is_struct true"],
    ),
    (
        "namespace N\ntype I =\n  static abstract M : int\n",
        FileKind::Sig,
        &["MemberSigLeading::StaticAbstract"],
    ),
    (
        "namespace N\ntype I =\n  static abstract member M : int\n",
        FileKind::Sig,
        &["MemberSigLeading::StaticAbstractMember"],
    ),
    (
        "let inline f< ^T when ^T : (static M : int -> int)> (x: ^T) = x\n",
        FileKind::Impl,
        &["MemberSigLeading::Static"],
    ),
    (
        "namespace N\ntype T =\n  member P : int with private get, set\n",
        FileKind::Sig,
        &["MemberSig.getter_access? true"],
    ),
    (
        "namespace N\ntype T =\n  member P : int with get, private set\n",
        FileKind::Sig,
        &["MemberSig.setter_access? true"],
    ),
    (
        "let f<'a, .. > (x : 'a) = x\n",
        FileKind::Impl,
        &["TyparDecls.can_infer_more true"],
    ),
    (
        "let f (private A b) = b\n",
        FileKind::Impl,
        &["LongIdentPat.access? true"],
    ),
    (
        "#I \"a\"\nnamespace N\ntype T = int\n",
        FileKind::Sig,
        &["SigFile.hash_directives[] true"],
    ),
    (
        "extern string | null f(string | null x)\n",
        FileKind::Impl,
        &[
            "ExternArg.null_positions[] true",
            "ExternRet.null_positions[] true",
        ],
    ),
];

/// What the fixtures fill, at every published version.
fn check_fixtures() -> Filled {
    let mut filled = Filled::new();
    let mut unfilled = Vec::new();
    for (src, kind, wanted) in FIXTURES {
        let mut own = BTreeSet::new();
        for lang in published() {
            let file = check_parse(&parse_at(src, *kind, lang))
                .unwrap_or_else(|e| panic!("{src:?} at {lang}: {e}"));
            if let Some(file) = file {
                let (case, schema) = case_of(lang).expect("a published version");
                let filled = filled.entry(case.module).or_default();
                places(schema, &file, filled);
                places(schema, &file, &mut own);
            }
        }
        let missed: Vec<_> = wanted.iter().filter(|p| !own.contains(**p)).collect();
        if !missed.is_empty() {
            unfilled.push(format!("{src:?} does not fill {missed:?}"));
        }
    }
    assert!(unfilled.is_empty(), "{unfilled:#?}");
    filled
}

#[test]
fn the_fixtures_answer_alike_and_fill_what_they_are_for() {
    let filled = check_fixtures();
    assert_eq!(filled.len(), CASES.len());
}

/// The places that no parse without an error fills in any facade.
const UNFILLED: &[&str] = &[
    // `x.` with no name after it, which only recovery leaves.
    "DotMissingExpr",
    "DotMissingExpr.receiver? true",
    "Expr::DotMissing",
    // `x.( :: ).1`, which F# takes only of its core library.
    "Expr::LibraryOnlyFieldGet",
    "LibraryOnlyFieldGetExpr",
    "LibraryOnlyFieldGetExpr.field_num? true",
    "LibraryOnlyFieldGetExpr.object? true",
    // Syntax that the facade doesn't have, which is an error in the parse.
    "Expr::Unsupported",
    "Measure::Unsupported",
    "MemberDefn::Unsupported",
    "ModuleDecl::Unsupported",
    "Pat::Unsupported",
    "RationalConst::Unsupported",
    "SigDecl::Unsupported",
    "Type::Unsupported",
    "TypeDefnRepr::Unsupported",
    "Unsupported",
    "Unsupported.identifiers[] true",
];

/// Those that none fills in one facade, as the syntax is newer than each version it
/// is of: `static abstract` is from F# 7, `'T & #I` from F# 8, and `| null` from F# 9.
const TOO_NEW: &[(&str, &str)] = &[
    ("v4_6", "ExternArg.null_positions[] true"),
    ("v4_6", "ExternRet.null_positions[] true"),
    ("v5", "ExternArg.null_positions[] true"),
    ("v5", "ExternRet.null_positions[] true"),
    ("v8", "ExternArg.null_positions[] true"),
    ("v8", "ExternRet.null_positions[] true"),
    ("v4_6", "AbstractSlot.is_static true"),
    ("v4_6", "MemberSigLeading::StaticAbstract"),
    ("v4_6", "MemberSigLeading::StaticAbstractMember"),
    ("v4_6", "TyparDecl.intersection_constraints[] true"),
    ("v5", "TyparDecl.intersection_constraints[] true"),
];

/// The optional fields that every file here has, if it has the node. The schemas say so in their
/// comments, where a generator's author looks.
const ALWAYS_SEEN: &str = include_str!("../../../../syntax-wire/always-seen.txt");

/// Ignored: it parses every file at every version.
///
/// Between them the corpus and the fixtures reach every node type and variant, and
/// give each accessor something to answer with. Of what an accessor answers with
/// where there is nothing, most is only what recovery leaves out, so those places
/// are not asked for.
#[test]
#[ignore]
fn the_corpus_answers_alike() {
    let files = corpus_files();
    let (mut filled, wires) = check_files(&files);
    println!("{wires} wires of {} files", files.len());
    for (module, places) in check_fixtures() {
        filled.entry(module).or_default().extend(places);
    }
    let of_any: BTreeSet<&str> = filled.values().flatten().map(String::as_str).collect();
    let seen = of_any
        .iter()
        .filter_map(|place| place.strip_suffix("? true"));
    let seen = seen.filter(|field| !of_any.contains(format!("{field}? false").as_str()));
    let listed: BTreeSet<&str> = ALWAYS_SEEN.lines().collect();
    assert_eq!(seen.collect::<BTreeSet<_>>(), listed, "always-seen.txt");
    for (case, schema) in CASES.iter() {
        let wanted = super::drawn::all_places(schema);
        let missed = wanted.difference(&filled[case.module]).map(String::as_str);
        let missed: BTreeSet<&str> = missed.filter(|p| !p.ends_with(" false")).collect();
        let newer = TOO_NEW.iter().filter(|(module, _)| *module == case.module);
        let known = UNFILLED
            .iter()
            .copied()
            .chain(newer.map(|(_, place)| *place));
        assert_eq!(missed, known.collect(), "{}", case.module);
    }
}

#[test]
fn a_file_with_an_error_has_no_wire() {
    for (src, what) in [
        ("let x = (1\n", "a syntax error"),
        ("let x = 1\n#endif\n", "a preprocessor's"),
    ] {
        let parse = parse_at(src, FileKind::Impl, LanguageVersion::V11_0);
        assert_eq!(write(&parse), Err(WriteError::HasErrors), "{what}");
    }
    // Nor one with syntax newer than its version, which the facade cannot show.
    let src = "let f (s: string | null) = s\n";
    let at = |lang| write(&parse_at(src, FileKind::Impl, lang));
    assert_eq!(at(LanguageVersion::V8_0), Err(WriteError::HasErrors));
    assert!(at(LanguageVersion::V9_0).is_ok());
}

#[test]
fn a_version_with_no_published_facade_has_no_wire() {
    let parse = parse_at("let x = 1\n", FileKind::Impl, LanguageVersion::Preview);
    let refused = WriteError::NoFacade(LanguageVersion::Preview);
    assert_eq!(write(&parse), Err(refused));
}

/// A record's `fields` are among its `items`, so a walk that follows both meets
/// the innermost of `n` records in one another `2^n` times. The wire holds each
/// once.
#[test]
fn records_in_records_are_written_in_linear_space() {
    let size = |depth: usize| {
        let src = format!(
            "let x = {}1{}\n",
            "{ A = ".repeat(depth),
            " }".repeat(depth)
        );
        let parse = parse_at(&src, FileKind::Impl, LanguageVersion::V11_0);
        check_parse(&parse).unwrap().expect("a file F# takes");
        write(&parse).unwrap().len()
    };
    let (small, large) = (size(10), size(100));
    assert!(large <= 11 * small, "{small} bytes for 10, {large} for 100");
}
