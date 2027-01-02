//! The round-trip property's second half: FCS's checker must accept what the
//! tree's types allow.
//!
//! A parse sees only syntax, but F#'s checker refuses some of what parses: a
//! parenthesised control construct in a computation expression, `return` in a
//! list, a feature gated at a version only the checker knows. So trees whose
//! every name is one this module declares are type-checked too, after
//! [`PRELUDE`], and must draw no error. The statement table
//! ([`super::statements`]) and the gates ([`super::gates`]) are written over
//! these names; the generated and corpus trees use any name, so the checker
//! would only report them unbound.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;

use borzoi_print::print_impl_file;
use borzoi_print::tree::ImplFile;
use borzoi_print::version::{LanguageVersion, Version};

use crate::common::{
    fcs_check_diagnostics_at, fcs_check_diagnostics_beside, fcs_parse_had_errors, par_map,
};

/// The names a checked tree may use, each with the type its slot natively
/// takes (a condition `bool`, a loop's source a sequence, a statement or `do!`
/// operand `unit`, a bound or used value a disposable, a destructured one a
/// pair), and `builder`, with every method a computation expression can
/// call, over `obj`; and three active patterns that take expressions before
/// the value they match, which a tree cannot define: `DivBy`, partial and
/// giving nothing to match after its expression, `Keep`, partial and over
/// every type, and `Given`, total and of two expressions; and `picker`, a
/// builder whose one custom operation, `pick`, takes two arguments; and
/// `Meth.L`, whose overloads take functions of one argument and of two. A
/// checked tree that fails is one F# cannot express, whatever its leaves
/// meant.
pub const PRELUDE: &str = "\
type B() =
    member this.Bind (m: 'a, f: 'a -> obj) : obj = f m
    member this.BindReturn (m: 'a, f: 'a -> 'b) : obj = box (f m)
    member this.MergeSources (a: 'a, b: 'b) : 'a * 'b = (a, b)
    member this.Return (x: obj) : obj = x
    member this.ReturnFrom (x: obj) : obj = x
    member this.Yield (x: obj) : obj = x
    member this.YieldFrom (x: obj) : obj = x
    member this.Zero () : obj = null
    member this.Combine (a: obj, b: obj) : obj = b
    member this.Delay (f: unit -> obj) : obj = f ()
    member this.For (s: seq<'a>, f: 'a -> obj) : obj = null
    member this.While (g: unit -> bool, b: obj) : obj = b
    member this.TryWith (b: obj, h: exn -> obj) : obj = b
    member this.TryFinally (b: obj, f: unit -> unit) : obj = b
    member this.Using (r: 'a, f: 'a -> obj) : obj = f r
type Picker() =
    member this.Yield (x: unit) : obj = null
    [<CustomOperation(\"pick\")>]
    member this.Pick (s: obj, x: int, y: string) : obj = s
let builder = B ()
let picker = Picker ()
let c = true
let u = ()
let e : obj = null
let r : obj = null
let z : obj = null
let xs : seq<obj> = Seq.empty
let ss : seq<string> = Seq.empty
let a = 1
let b = 3
let s = 1
let f = ()
let v = { new System.IDisposable with member this.Dispose () = () }
let t = (1, 2)
let w = \"w\"
let ls = [ 1 ]
type R = { A: int; mutable C: int }
let rv = { A = 1; C = 2 }
type Meth =
    static member F (a: int, b: int, ?c: int) : int = a
    static member G (x: int) : int = x
    static member H () : int = 0
    static member H (x: obj) : string = \"\"
    static member L (f: string -> string -> int) : int = 0
    static member L (f: int -> int) : int = 1
[<System.AttributeUsage(System.AttributeTargets.All, AllowMultiple = true)>]
type AAttribute () =
    inherit System.Attribute ()
[<System.AttributeUsage(System.AttributeTargets.All, AllowMultiple = true)>]
type BAttribute (x: int) =
    inherit System.Attribute ()
let (|DivBy|_|) (n: int) (x: int) : unit option = if x % n = 0 then Some () else None
let (|Keep|_|) (k: bool) (x: 'x) : 'x option = if k then Some x else None
let (|Given|) (ns: int list * string array) (o: exn option) (x: string) : string = x
";

/// How many trees share one checked source.
const CHECK_CHUNK: usize = 64;

/// A tree FCS's checker rejected: its printing, and each error's code and
/// message.
pub type CheckFailure = (String, Vec<(i64, String)>);

/// Each of `files` that FCS's checker rejects at `lang`, with the errors it
/// reports.
pub fn check_failures<V: Version>(
    files: &[ImplFile<V>],
    lang: LanguageVersion,
) -> Vec<CheckFailure> {
    files
        .iter()
        .map(print_impl_file)
        .zip(check_errors(files, lang))
        .filter(|(_, errors)| !errors.is_empty())
        .collect()
}

/// The errors FCS's checker reports at `lang` in each of `files`, in order.
/// Warnings are not graded: the leaves' values go unused. The files are
/// checked [`CHECK_CHUNK`] at a time after [`PRELUDE`], each in a module of
/// its own, indented whole so its layout is unchanged.
pub fn check_errors<V: Version>(
    files: &[ImplFile<V>],
    lang: LanguageVersion,
) -> Vec<Vec<(i64, String)>> {
    let printed: Vec<String> = files.iter().map(print_impl_file).collect();
    check_text_errors(&printed, lang)
}

/// The errors FCS reports at `lang` in each of `texts`, in order:
/// [`check_errors`] for text that is no tree's printing. Each is an anonymous
/// module's declarations, checked as a tree's printing is. Each is parsed on
/// its own first. The errors of one FCS's parser rejects are the parser's, and
/// it is checked with no other: FCS may recover from an unclosed bracket by
/// dropping what follows it, and may read the texts between two unclosed quotes
/// as one string, and would report nothing of the texts there. The texts FCS's
/// checker reports nothing of are checked again without the others, until it
/// reports nothing at all: it looks for some errors only in a file with no
/// other, as it does for an optional parameter among curried ones (FS0440).
pub fn check_text_errors(texts: &[String], lang: LanguageVersion) -> Vec<Vec<(i64, String)>> {
    let chunks: Vec<&[String]> = texts.chunks(CHECK_CHUNK).collect();
    par_map(chunks.len(), |n| {
        let all: Vec<&String> = chunks[n].iter().collect();
        let mut errors: Vec<Vec<(i64, String)>> =
            all.iter().map(|text| parse_errors(text, lang)).collect();
        loop {
            let unreported: Vec<usize> = (0..all.len()).filter(|&i| errors[i].is_empty()).collect();
            let texts: Vec<&String> = unreported.iter().map(|&i| all[i]).collect();
            let of_check = errors_of_parsed(&texts, lang);
            if of_check.iter().all(Vec::is_empty) {
                return errors;
            }
            for (i, of_check) in unreported.into_iter().zip(of_check) {
                errors[i] = of_check;
            }
        }
    })
    .into_iter()
    .flatten()
    .collect()
}

/// [`PRELUDE`] and each of `texts` after it in a module of its own, indented
/// whole so its layout is unchanged, and the line each module starts on.
fn after_prelude(texts: &[&String]) -> (String, Vec<usize>) {
    let mut source = String::from(PRELUDE);
    let mut starts = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        starts.push(source.lines().count() + 1);
        source.push_str(&format!("module M{i} =\n"));
        for line in text.lines() {
            source.push_str("    ");
            source.push_str(line);
            source.push('\n');
        }
    }
    (source, starts)
}

/// An `ast-batch` record's diagnostics. Its tree is skipped unread, as it nests
/// deeper than a `serde_json::Value` may.
#[derive(serde::Deserialize)]
struct ParseRecord {
    #[serde(rename = "Diagnostics")]
    diagnostics: Vec<ParseDiagnostic>,
}

#[derive(serde::Deserialize)]
struct ParseDiagnostic {
    #[serde(rename = "Severity")]
    severity: String,
    #[serde(rename = "ErrorNumber")]
    code: i64,
    #[serde(rename = "Message")]
    message: String,
}

/// The errors FCS's parser reports at `lang` in `source`.
fn parse_errors(source: &str, lang: LanguageVersion) -> Vec<(i64, String)> {
    let json = super::fcs_record_at(source, lang);
    let record: ParseRecord = serde_json::from_str(&json).expect("a parse record");
    let errors: Vec<(i64, String)> = record
        .diagnostics
        .into_iter()
        .filter(|d| d.severity == "Error")
        .map(|d| (d.code, d.message))
        .collect();
    assert_eq!(
        !errors.is_empty(),
        fcs_parse_had_errors(&json),
        "FCS's parse failed with no error, or passed with one, at {lang}:\n{source}"
    );
    errors
}

/// The errors FCS's checker reports at `lang` in each of `texts`, which its
/// parser accepts.
fn errors_of_parsed(texts: &[&String], lang: LanguageVersion) -> Vec<Vec<(i64, String)>> {
    let (source, starts) = after_prelude(texts);
    let mut tmp = tempfile::Builder::new()
        .prefix("Checked")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_check_diagnostics_at(tmp.path(), &lang.to_string());
    let record: serde_json::Value = serde_json::from_str(&json).expect("check JSON");
    let diagnostics = record["Diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no check diagnostics: {json}"));
    let mut errors: Vec<Vec<(i64, String)>> = vec![Vec::new(); texts.len()];
    for d in diagnostics.iter().filter(|d| d["Severity"] == "Error") {
        let line = d["StartLine"].as_u64().expect("a line") as usize;
        let code = d["Code"].as_i64().expect("a code");
        let message = d["Message"].as_str().expect("a message").to_owned();
        let i = starts
            .iter()
            .rposition(|&start| start <= line)
            .unwrap_or_else(|| panic!("FCS rejects the prelude at {lang}: {code} {message}"));
        errors[i].push((code, message));
    }
    errors
}

/// An ill-typed text is reported whatever its neighbours: one whose brackets do
/// not close hides none of them, nor do two that hold the ends of one string or
/// comment, whose modules parse together.
#[test]
fn an_unparsed_text_hides_no_other_texts_errors() {
    let ill = "let v () = (1 + \"a\")\n".to_owned();
    let unclosed = ["(", "((", "[", "[|", "{", "(g ", "\"", "(* ", "<@ "];
    let mut files: Vec<Vec<String>> = vec![
        unclosed
            .iter()
            .flat_map(|open| [format!("let v () = {open}1\n"), ill.clone()])
            .collect(),
    ];
    let ends = [("\"", "\""), ("\"\"\"", "\"\"\""), ("1 (*", "*) 1")];
    files.extend(ends.iter().map(|(open, close)| {
        vec![
            format!("let v () = {open}\n"),
            ill.clone(),
            format!("let v () = {close}\n"),
        ]
    }));
    for texts in files {
        let errors = check_text_errors(&texts, LanguageVersion::V11_0);
        let silent: Vec<&String> = texts
            .iter()
            .zip(&errors)
            .filter_map(|(text, errors)| errors.is_empty().then_some(text))
            .collect();
        assert!(silent.is_empty(), "FCS reports nothing of: {silent:#?}");
    }
}

/// `failures`, grouped by error, with a few printed examples each.
pub fn check_report(failures: &[CheckFailure]) -> String {
    let mut groups: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (printed, errors) in failures {
        let mut keys: Vec<String> = errors
            .iter()
            .map(|(code, message)| {
                let first: String = message
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(90)
                    .collect();
                format!("FS{code:04} {first}")
            })
            .collect();
        keys.dedup();
        for key in keys {
            groups.entry(key).or_default().push(printed);
        }
    }
    groups
        .iter()
        .map(|(key, examples)| {
            let shown: Vec<&str> = examples.iter().take(3).copied().collect();
            format!("{} × {key}\n{}", examples.len(), shown.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The errors FCS's checker reports at `lang` in `source`, a whole file
/// checked on its own (a file with a `module` or `namespace` header cannot
/// sit in another module after [`PRELUDE`]): each error's line, from 1, code
/// and message.
pub fn check_standalone_errors(source: &str, lang: LanguageVersion) -> Vec<(u64, i64, String)> {
    check_standalone_errors_beside(source, &[], lang)
}

/// As [`check_standalone_errors`], with references to the assemblies `refs`.
pub fn check_standalone_errors_beside(
    source: &str,
    refs: &[&Path],
    lang: LanguageVersion,
) -> Vec<(u64, i64, String)> {
    let diagnostics = check_standalone(source, refs, lang).into_iter();
    let errors = diagnostics.filter(|d| d.severity == "Error");
    errors.map(|d| (d.start_line, d.code, d.message)).collect()
}

/// What FCS's checker reports of a file.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Diagnostic {
    /// From 1.
    pub start_line: u64,
    pub code: i64,
    pub message: String,
    pub severity: String,
}

/// Everything that FCS's checker reports at `lang` in `source`, as [`check_standalone_errors`]
/// checks it, with references to the assemblies `refs`.
pub fn check_standalone(source: &str, refs: &[&Path], lang: LanguageVersion) -> Vec<Diagnostic> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Record {
        diagnostics: Vec<Diagnostic>,
    }
    let mut tmp = tempfile::Builder::new()
        .prefix("Checked")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_check_diagnostics_beside(tmp.path(), refs, &lang.to_string());
    let record: Record =
        serde_json::from_str(&json).unwrap_or_else(|why| panic!("{why} in {json}"));
    record.diagnostics
}

/// An error FCS looks for only in a file with no other, as an optional
/// parameter among curried ones is (FS0440), is reported of a text whatever
/// its neighbours.
#[test]
fn an_ill_typed_text_hides_no_other_texts_errors() {
    let texts = [
        "let v () = 1\n",
        "type I =\n    abstract M : ?a: int -> int -> int\n",
        "let v () = (1 + \"a\")\n",
        "type I =\n    abstract M : int -> ?a: int -> int\n",
    ]
    .map(str::to_owned);
    let codes = |errors: Vec<(i64, String)>| -> Vec<i64> {
        errors.into_iter().map(|(code, _)| code).collect()
    };
    let lang = LanguageVersion::V11_0;
    let together: Vec<Vec<i64>> = check_text_errors(&texts, lang)
        .into_iter()
        .map(codes)
        .collect();
    let alone: Vec<Vec<i64>> = texts
        .iter()
        .flat_map(|text| check_text_errors(std::slice::from_ref(text), lang))
        .map(codes)
        .collect();
    assert_eq!(together, alone);
    assert_eq!(alone[1], [440]);
}
