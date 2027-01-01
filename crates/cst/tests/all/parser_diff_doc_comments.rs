//! Differential test: which declaration F# attaches a `///` comment to, and what
//! the `doc` accessors of our tree answer.
//!
//! Two things decide it, and each has a test that tries every case of a closed
//! list. [`diff_a_comment_in_every_gap`] puts comments between any two tokens of
//! every kind of declaration, so it covers where each kind looks for its comment.
//! [`diff_every_short_run_of_trivia`] puts every short run of comments, directives
//! and blank lines before one declaration, so it covers which lines are then found.
//! [`diff_every_short_block_comment`] is about what F# finds in an ordinary comment.
//! [`diff_a_directive_in_every_gap`] is about what is between the lines of a comment
//! in the middle of a declaration.
//! [`diff_a_comment_above_every_line_of_the_corpus`] does the first for real files.
//!
//! A file that F# accepts and we don't is a failure here. No file has a directive that
//! F#'s lexer skips and ours doesn't, such as `#light`: a generator gets no tree of a
//! file with one, which `generator::skipped_directives` is about.
//!
//! The corpus sweep (`parser_corpus_diff`) compares the comments that its files
//! have.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use borzoi_cst::syntax::{NodeOrToken, SyntaxToken};
use borzoi_generator::skipped_directive;
use tempfile::NamedTempFile;

use crate::common::normalised_ast::docs::{Documented, compare_docs};
use crate::common::{
    collect_fsharp_corpus_files, corpus_root, fcs_ast_batch, fcs_ast_batch_at,
    fcs_parse_had_errors, is_fcs_script_path, par_map, read_utf8_corpus_source,
};

/// The declarations of an implementation file: every kind, with what can be written
/// before its first keyword, and between its parts.
const IMPLEMENTATIONS: &[&str] = &[
    "module M\nlet x = 1\n",
    "[<AutoOpen>]\nmodule rec A.B\nlet x = 1\n",
    "module [<AutoOpen>] internal M\nlet x = 1\n",
    "namespace N\ntype T = int\nnamespace global\ntype U = int\n",
    "namespace rec N.O\nmodule M = let x = 1\n",
    "module M =\n    let x = 1\nmodule private N = begin end\n",
    "[<A>]\nmodule [<B>] M =\n    [<C>]\n    module N =\n        let x = 1\n",
    "module L = System.Collections.Generic\nopen L\n",
    "let f x y = x + y\n",
    "[<A>] [<B>]\nlet private x : int = 1\n",
    "let inline (+.) x y = x\nlet (|A|B|) x = A\nlet (*) x y = x\nlet mutable z = 1\n",
    "let a, b = 1, 2\nlet (Some c) = d\nlet _ = 1\nlet (e : int) = 1\n",
    "let rec f x = g x\nand [<A>] g x = f x\nand h = 1\n",
    "let f x =\n    let y = 1\n    let rec g z = z\n    and h z = z\n    use w = k\n    y\n",
    "let f = async {\n    let! x = y\n    and! z = y\n    use! w = y\n    let v = 1\n    return x }\n",
    "let f = async {\n    use x = y\n    let rec a = 1\n    and b = 2\n    return x }\n",
    "type I =\n    abstract X : int -> int\n    abstract X : string -> int\n    abstract (*) : int -> int\n",
    "type T =\n    | [<A>] ([])\n    | [<A>] (::) of int * T\n    static member (*) (x, y) = x\n",
    "let f x = match x with | 1 -> (let y = 1 in y) | _ -> 2\n",
    "[<Literal>]\nlet X = 1 in X\ndo f ()\n",
    "let f (x : int) = fun y -> let z = 1 in z\n",
    "[<DllImport \"a\">]\nextern int f (int x, [<A>] string y)\n",
    "type T = int\nand [<A>] U = string\nand V = T\n",
    "[<A>]\ntype [<B>] internal T<'a when 'a : equality> = 'a list\n",
    "type T =\n    | A\n    | [<A>] B of int * s : string\n    | C of (int * int) * ``a b`` : int\n",
    "type T = A | B of x : int\ntype U = C of int | D\ntype V = E of int\n",
    "type T = private | A | B with member x.P = 1\n",
    "type E =\n    | A = 0\n    | [<A>] B = 1\ntype F = C = 0 | D = 1\n",
    "type R = { x : int; mutable y : string }\n",
    "type R =\n    private {\n        [<A>] x : int\n        [<A>]\n        mutable y : int\n        z : int -> int\n    }\n    member r.P = 1\n",
    "type I =\n    abstract M : int -> int\n    [<A>]\n    abstract member P : int with get, set\n    static abstract (+) : x : int * y : int -> int\n    inherit J\n",
    "type C [<A>] private (x : int, y) as this =\n    inherit D (x)\n    let z = 1\n    [<A>]\n    static let mutable w = 1\n    let rec f x = x\n    and g x = x\n    do f ()\n    member _.P = 1\n",
    "type C () =\n    class\n        member x.M (y : int) : int = y\n        static member N<'a> () = 1\n        [<A>] member private x.O = 1\n        override x.Q = 1\n        default x.R () = 1\n        member inline _.(+) (a, b) = 1\n    end\n",
    "type C () =\n    member x.P with get () = 1 and set (v : int) = ()\n    [<A>]\n    static member Q\n        with [<B>] get () = 1\n        and private set v = ()\n    member x.Item with get (i : int) = i\n",
    "type C () =\n    member val P = 1 with get, set\n    [<A>]\n    static member val private Q : int = 1\n    abstract A : int\n    default val B = 1 with get\n",
    "type S =\n    struct\n        val x : int\n        [<A>]\n        val mutable private y : int\n        static val mutable z : int\n        new (a) = { x = a; y = a }\n        private new () = { x = 1 }\n    end\n",
    "type C () =\n    interface I with\n        member x.M () = 1\n        [<A>]\n        member x.P with get () = 1\n    interface J\n",
    "type D = delegate of x : int * int -> int\ntype C = class end\ntype T = | A of int\n",
    "type System.String with\n    member x.P = 1\n    static member Q () = 1\n[<A>]\ntype C<'a> with member x.P = 1\n",
    "let o = { new I with\n            member x.M () = 1\n            [<A>]\n            member x.N = 1\n          interface J with\n            member x.O = 1 }\n",
    "let r = { new R with x = 1 and y = 2\n                      and z = 3 }\n",
    "type T =\n    | ([])\n    | (::) of int * T\n",
    "let o = { new C () with override x.P with get () = 1 and set v = () }\n",
    "exception E\nexception F of int * s : string\n[<A>]\nexception [<B>] internal G of string with\n    member x.P = 1\nexception H = E\n",
    "type T = { a : {| b : int |} }\nlet x : {| c : int |} = {| c = 1 |}\n",
    "let inline f (x : ^a when ^a : (member P : int with get)) = (^a : (static member M : int -> int) 1)\n",
    "[<assembly : A>]\ndo ()\n[<B>]\nlet x = 1\n",
    "#nowarn \"40\"\n#r \"a\"\nlet x = 1\n",
];

/// The same of a signature file.
const SIGNATURES: &[&str] = &[
    "namespace N\ntype T =\n    | [<A>] ([])\n    | [<A>] (::) of int * T\n    abstract (*) : int -> int\n",
    "module M\nval x : int\n",
    "[<AutoOpen>]\nmodule internal A.B\n[<A>]\nval inline private f : x : int -> int\nval mutable y : int\nval (+.) : int -> int\nval (*) : int -> int\nval (|A|_|) : int -> int option\n[<Literal>]\nval Z : int = 1\n",
    "namespace N\ntype T = int\nmodule M =\n    val x : int\n[<A>]\nmodule O =\n    begin\n        val y : int\n    end\n",
    "namespace rec global\ntype T\nand [<A>] U = class end\nand V = { x : int }\n",
    "namespace N\ntype C =\n    new : int -> C\n    private new : unit -> C\n    member M : int -> int\n    [<A>]\n    static member P : int with get, set\n    member private Q : int\n    abstract R : int\n    override S : int\n    default T : int\n    val x : int\n    [<A>]\n    val mutable y : int\n    interface I\n    inherit D\n",
    "namespace N\ntype T =\n    | A\n    | B of int * s : string\n    | C : int -> T\n    member P : int\ntype E = A = 0 | B = 1\ntype R = { [<A>] x : int; mutable y : int } with member P : int\n",
    "namespace N\nexception E\nexception F of int * s : string\n[<A>]\nexception G of int with member P : int\n",
    "namespace N\ntype System.String with\n    member P : int\ntype D = delegate of int -> int\nmodule L = System.Collections\n",
];

type Case = (String, FileKind);

fn read(source: &str, kind: FileKind, is_script: bool, lang: LanguageVersion) -> Parse {
    // What F#'s parser service defines for a file.
    let symbols = [
        "EDITING",
        if is_script { "INTERACTIVE" } else { "COMPILED" },
    ];
    parse_with_options(
        source,
        ParseOptions {
            file_kind: kind,
            symbols: &symbols.map(str::to_owned).into(),
            lang,
        },
    )
}

/// The comments of `source`, or `None` if F# refuses it, or how we differ. Which files
/// only we accept is for the tests of the parser.
fn grade(
    (source, kind): &Case,
    lang: LanguageVersion,
) -> Result<Option<BTreeSet<Documented>>, String> {
    let suffix = match kind {
        FileKind::Impl => ".fs",
        FileKind::Sig => ".fsi",
    };
    let mut file = NamedTempFile::with_suffix(suffix).expect("create tempfile");
    file.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch_at(file.path(), &lang.to_string());
    let parse = read(source, *kind, false, lang);
    let skipped = skipped_directive(&parse.root);
    assert_eq!(skipped, None, "{source}");
    if fcs_parse_had_errors(&json) {
        return Ok(None);
    }
    if !parse.errors.is_empty() {
        return Err(format!(
            "only F# at {lang} accepts:\n{source}{:?}",
            parse.errors
        ));
    }
    compare_docs(&parse, &json, source)
        .map(Some)
        .map_err(|why| format!("at {lang}:\n{source}{why}"))
}

/// The tokens of the file that have any text, other than trivia.
fn tokens(parse: &Parse) -> impl Iterator<Item = SyntaxToken> + '_ {
    parse
        .root
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| !token.kind().is_trivia() && !token.text().is_empty())
}

/// Where the line that `at` is in starts. A byte-order mark is before the first line.
fn start_of_line(source: &str, at: usize) -> usize {
    let first = source.len() - source.trim_start_matches('\u{feff}').len();
    source[..at]
        .rfind('\n')
        .map_or(first, |newline| newline + 1)
}

/// `source` with each of `comments` on a line of its own before the place that it is
/// with, which is the start of a token. The token stays in its column.
fn with_comments(source: &str, comments: &[(usize, &str)]) -> String {
    let (mut out, mut done) = (String::new(), 0);
    for &(at, comment) in comments {
        let line = start_of_line(source, at);
        let indent = " ".repeat(source[line..at].chars().count());
        let is_first = source[line..at].trim().is_empty();
        out += &source[done..if is_first { line } else { at }];
        if !is_first {
            out.push('\n');
        }
        out += &format!("{indent}{comment}\n{indent}");
        done = at;
    }
    out + &source[done..]
}

/// Holds `cases` to F#, and gives the comments of each that F# takes.
fn hold(cases: &[Case], lang: LanguageVersion) -> Vec<BTreeSet<Documented>> {
    let graded = par_map(cases.len(), |i| grade(&cases[i], lang));
    let (mut taken, mut failures) = (Vec::new(), Vec::new());
    for result in graded {
        match result {
            Ok(docs) => taken.extend(docs),
            Err(why) => failures.push(why),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases fail:\n\n{}",
        failures.len(),
        cases.len(),
        failures[..failures.len().min(20)].join("\n\n")
    );
    taken
}

fn files() -> impl Iterator<Item = (&'static str, FileKind)> {
    let implementations = IMPLEMENTATIONS.iter().map(|text| (*text, FileKind::Impl));
    implementations.chain(SIGNATURES.iter().map(|text| (*text, FileKind::Sig)))
}

/// Every file of the lists, with a comment in every gap between two tokens. If
/// `in_pairs`, then also with a second one up to three gaps later.
fn with_a_comment_in_every_gap(in_pairs: bool) -> Vec<Case> {
    let mut cases = Vec::new();
    for (source, kind) in files() {
        let parse = read(source, kind, false, LanguageVersion::MAX);
        assert!(parse.errors.is_empty(), "{source}{:?}", parse.errors);
        let plain = grade(&(source.to_owned(), kind), LanguageVersion::MAX);
        assert_eq!(plain, Ok(Some(BTreeSet::new())), "{source}");
        let gaps: Vec<usize> = tokens(&parse)
            .map(|token| token.text_range().start().into())
            .collect();
        for (i, &first) in gaps.iter().enumerate() {
            for comment in ["/// one", "///"] {
                cases.push((with_comments(source, &[(first, comment)]), kind));
            }
            // One token apart is where a declaration may have a second place to look.
            for &second in gaps[i + 1..].iter().take(if in_pairs { 3 } else { 0 }) {
                let comments = [(first, "/// one"), (second, "///two")];
                cases.push((with_comments(source, &comments), kind));
            }
        }
    }
    cases
}

#[test]
fn diff_a_comment_in_every_gap() {
    let cases = with_a_comment_in_every_gap(true);
    let taken = hold(&cases, LanguageVersion::MAX);
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for doc in taken.iter().flatten() {
        *kinds.entry(doc.kind).or_default() += 1;
    }
    let expected = [
        "AutoProperty",
        "ImplicitCtor",
        "SynBinding",
        "SynComponentInfo",
        "SynEnumCase",
        "SynExceptionDefnRepr",
        "SynField",
        "SynModuleOrNamespace",
        "SynUnionCase",
        "SynValSig",
    ];
    assert!(kinds.keys().eq(&expected), "{kinds:?}");
    // Some are refused, as what follows a comment is on a new line.
    assert!(
        taken.len() * 2 > cases.len(),
        "F# took {} of {} cases",
        taken.len(),
        cases.len()
    );
    assert!(taken.iter().any(BTreeSet::is_empty));
}

/// What can be between two declarations. A piece is one or more whole lines, each
/// without the line break that ends it.
const TRIVIA: &[&str] = &[
    "",
    "/// one",
    "///two  ",
    "///",
    "  ///\tthree é 😀",
    "/// <b>four</b>\r",
    "//// not a doc comment",
    "// not one",
    "(* block *)",
    "(* block *) /// after a block",
    "(* (*) *)",
    "(* \"(*)\" *)",
    "(* '(' (* (*) *) *)",
    "(* @\"\\\" (*) \"\"\" (*) \"\"\" *)",
    "(* /// inside\n/// inside *)",
    "/// lost\r ",
    "/// lost\r/// kept",
    "// plain\r/// kept",
    "#if COMPILED\n/// live\n#endif",
    "#if UNDEFINED\n/// dead\n#else\n/// live\n#endif",
    "#if UNDEFINED\n/// dead\n#endif",
    "#nowarn \"40\"",
    "(* c *) #r \"b\"",
    "#r \"b\" // six",
    "#r \"b\" /// six",
    "#nowarn \"40\" // seven",
    "#line 1 \"a.fs\"",
    "# 1",
    "#:property A=B",
    "#r \"a\"",
];

/// A declaration after every run of up to `longest` pieces.
fn after_every_run_of_trivia(longest: usize) -> Vec<Case> {
    let mut runs: Vec<Vec<&str>> = vec![Vec::new()];
    let mut cases = Vec::new();
    for _ in 0..longest {
        runs = runs
            .iter()
            .flat_map(|run| {
                TRIVIA
                    .iter()
                    .map(move |piece| [&run[..], &[piece]].concat())
            })
            .collect();
        cases.extend(runs.iter().map(|run| {
            let trivia: String = run.iter().map(|piece| format!("{piece}\n")).collect();
            (format!("let a = 1\n{trivia}let b = 1\n"), FileKind::Impl)
        }));
    }
    cases
}

/// Every short ordinary comment between a doc comment and a declaration. F# reads
/// strings and characters in a comment, which decide where it ends, and whether a
/// `(*)` in it is one. That takes the doc comment.
#[test]
fn diff_every_short_block_comment() {
    let pieces = [
        "'", "\"", "\"\"\"", "\\", "@", "(*)", "(*", "*)", "a", "é", "😀", "\n", " ",
    ];
    let mut bodies = vec![String::new()];
    let mut done = 0;
    for _ in 0..4 {
        let end = bodies.len();
        for i in done..end {
            bodies.extend(pieces.map(|piece| bodies[i].clone() + piece));
        }
        done = end;
    }
    let done = bodies.len();
    // Longer ones, with a `(*)` that is or isn't in a literal, by what is before it.
    for end in ["(*)'\"'", "'(*)'\"'"] {
        bodies.extend_from_within(..done);
        let longer = bodies.len() - done;
        bodies[longer..].iter_mut().for_each(|body| *body += end);
    }
    let case = |body| {
        (
            format!("/// one\n(* {body} *)\nlet x = 1\n"),
            FileKind::Impl,
        )
    };
    let cases: Vec<Case> = bodies.iter().map(case).collect();
    let taken = hold(&cases, LanguageVersion::MAX);
    let counts: BTreeSet<usize> = taken.iter().map(BTreeSet::len).collect();
    assert_eq!(counts, BTreeSet::from([0, 1]));
}

/// F#'s lexer and grammar depend on the version of F#, so the versions before the
/// last one have a smaller search of both kinds.
#[test]
fn diff_older_versions() {
    let mut cases = with_a_comment_in_every_gap(false);
    cases.extend(after_every_run_of_trivia(2));
    for lang in ["4.6", "4.7", "5", "6", "7", "8", "9", "10", "11"] {
        let lang = LanguageVersion::from_lang_version_text(lang).expect("a version");
        let taken = hold(&cases, lang);
        assert!(taken.len() * 2 > cases.len(), "{lang}: {}", taken.len());
    }
}

#[test]
fn diff_every_short_run_of_trivia() {
    let cases = after_every_run_of_trivia(3);
    let taken = hold(&cases, LanguageVersion::MAX);
    let texts: HashSet<&str> = taken.iter().flatten().map(|doc| &*doc.text).collect();
    for text in [
        "",
        "one",
        "two  ",
        "\tthree é 😀",
        "<b>four</b>",
        "kept",
        "live",
        "after a block",
    ] {
        assert!(texts.contains(text), "no case documents with {text:?}");
    }
    assert!(taken.len() * 2 > cases.len());
}

/// What F#'s lexer skips, between the lines of a comment in every gap between two
/// tokens. Each is a line or more.
#[test]
fn diff_a_directive_in_every_gap() {
    let skipped = [
        "#line 1 \"a.fs\"",
        "# 1",
        "#nowarn \"40\"",
        "#if COMPILED",
        "#if UNDEFINED\n/// dead\n#endif",
    ];
    let mut cases = Vec::new();
    for lines in skipped {
        let end = if lines == "#if COMPILED" {
            "\n#endif"
        } else {
            ""
        };
        let comment = format!("/// one\n{lines}\n/// two{end}");
        for (source, kind) in files() {
            let parse = read(source, kind, false, LanguageVersion::MAX);
            cases.extend(tokens(&parse).map(|token| {
                let at = token.text_range().start().into();
                (with_comments(source, &[(at, &comment)]), kind)
            }));
        }
    }
    let taken = hold(&cases, LanguageVersion::MAX);
    assert!(taken.len() * 2 > cases.len(), "{}", taken.len());
    let is_both = |doc: &Documented| doc.text == "one\ntwo";
    assert!(taken.iter().flatten().any(is_both));
}

/// Every file of the corpus that a generator can be given, with a comment above every
/// line that starts with a token.
#[test]
#[ignore = "parses the corpus with F#; run explicitly"]
fn diff_a_comment_above_every_line_of_the_corpus() {
    let root = corpus_root();
    let files = collect_fsharp_corpus_files(&root).expect("the corpus");
    assert!(!files.is_empty());
    let graded = par_map(files.len(), |i| {
        let path = &files[i];
        let source = read_utf8_corpus_source(path)?;
        let extension = path.extension()?.to_str()?;
        let kind = if extension.eq_ignore_ascii_case("fsi") {
            FileKind::Sig
        } else {
            FileKind::Impl
        };
        let is_script = is_fcs_script_path(path);
        let parse = read(&source, kind, is_script, LanguageVersion::MAX);
        if !parse.errors.is_empty() || skipped_directive(&parse.root).is_some() {
            return None;
        }
        let mut comments = Vec::new();
        for token in tokens(&parse) {
            let at: usize = token.text_range().start().into();
            let line = start_of_line(&source, at);
            if source[line..at].bytes().all(|byte| byte == b' ') {
                comments.push((at, format!("/// {}", comments.len())));
            }
        }
        let comments: Vec<_> = comments.iter().map(|(at, text)| (*at, &**text)).collect();
        let source = with_comments(&source, &comments);
        let parse = read(&source, kind, is_script, LanguageVersion::MAX);
        let mut file = NamedTempFile::with_suffix(format!(".{extension}")).unwrap();
        file.write_all(source.as_bytes()).unwrap();
        let json = fcs_ast_batch(file.path());
        // An oracle that gives no tree has no status either.
        let record = json.contains("\"ParseHadErrors\":false");
        record.then(|| {
            let docs = match parse.errors.first() {
                Some(error) => Err(format!("only F# accepts it: {error:?}")),
                None => compare_docs(&parse, &json, &source).map(|docs| docs.len()),
            };
            docs.map_err(|why| format!("{}: {why}", path.display()))
        })
    });
    let (mut compared, mut documented, mut failures) = (0, 0, Vec::new());
    for result in graded.into_iter().flatten() {
        compared += 1;
        match result {
            Ok(docs) => documented += docs,
            Err(why) => failures.push(why),
        }
    }
    eprintln!(
        "compared {compared} of {} files, with {documented} comments",
        files.len()
    );
    assert!(
        failures.is_empty(),
        "{} files differ:\n{}",
        failures.len(),
        failures[..failures.len().min(20)].join("\n")
    );
    assert!(compared * 4 > files.len() * 3);
}
