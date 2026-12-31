//! Check that find-references answers an empty list only for a symbol that
//! nothing outside its own file can use, whose name appears nowhere else in
//! that file. The grid crosses kinds of declaration with forms of use, and FCS
//! decides which are uses.
//!
//! Each kind of declaration ([`kinds`]) is named `limit` (or `Limit`). It is
//! crossed with each form of use that kind allows: none, bare, in backticks, in
//! parentheses, qualified, opened from a later file, through `nameof`, in an
//! interpolated string, in a quotation, as a named argument's label, with its
//! generic arity, as an attribute, through a union case's tester (`IsLimit`,
//! `get_IsLimit ()`), and through a property's accessor (`get_Limit ()`). A
//! kind the rule allows is crossed only with forms in its own file.
//!
//! A use is an FCS record that isn't a definition and isn't compiler-generated,
//! whose declaration is exactly the declaration's range ([`fcs_uses`]). (A
//! record's generated `Equals` starts where its type does, so matching on the
//! start alone would count it as a use of the type.)
//!
//! For each cell we ask at the declaration, without it, and require:
//! - an empty list only where FCS reports no use;
//! - a list only of uses FCS reports: each location is a place in the project's
//!   files ([`crate::common::located`]), non-empty, inside a use FCS reports and
//!   ending where it ends;
//! - for the kinds the rule allows, every use FCS reports is written as the
//!   declaration's name, without backticks. The rule relies on this.
//!
//! Then, for each kind: every allowed kind reaches both an empty list and a
//! refusal where FCS reports a use, and no other kind ever gets an empty list.
//!
//! [`another_file_cannot_use_an_allowed_kind`] checks the other half of the
//! rule: a second file that tries to use each allowed kind (qualified, opened,
//! through `[<AutoOpen>]`, from a namespace the files share, as a named
//! argument, or through a signature) is rejected by F#, which reports no use.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::position::offset_to_position;
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::BatchChild;
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use serde_json::json;
use tempfile::TempDir;

use crate::common::{FileUses, fcs_dump_batch_child, parse_fcs_uses_project};

/// A kind of declaration: its name in the census, whether the rule may give
/// it an empty list, the files that try to use it from outside, `A.fs` with `{use}` where an expression using it
/// stands in its scope, the name it is declared by, and the forms of use it
/// takes.
struct Kind {
    name: &'static str,
    allowed: bool,
    /// For an allowed kind, later files that try to use it, each of which F#
    /// must reject.
    attempts: &'static [&'static str],
    a: &'static str,
    word: &'static str,
    forms: &'static [Form],
}

/// A form of use: its name, and where and how it is written. `{use}` in
/// `A.fs` takes `in_a`; `B.fs`, which follows `A.fs` and opens nothing, is
/// `in_b` (empty for none).
#[derive(Clone, Copy)]
struct Form {
    name: &'static str,
    in_a: &'static str,
    in_b: &'static str,
}

const NONE: Form = Form {
    name: "none",
    in_a: "0",
    in_b: "",
};

/// The forms of an expression of the name, in its own file.
const EXPRESSION: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore limit; 0)",
        in_b: "",
    },
    Form {
        name: "backticked",
        in_a: "(ignore ``limit``; 0)",
        in_b: "",
    },
    Form {
        name: "parenthesised",
        in_a: "(ignore (limit); 0)",
        in_b: "",
    },
    Form {
        name: "nameof",
        in_a: "(nameof limit).Length",
        in_b: "",
    },
    Form {
        name: "interpolated",
        in_a: "($\"{limit}\").Length",
        in_b: "",
    },
    Form {
        name: "quoted",
        in_a: "(ignore <@ limit @>; 0)",
        in_b: "",
    },
    Form {
        name: "equality in a method's argument",
        in_a: "(System.Convert.ToString((limit = 1))).Length",
        in_b: "",
    },
    Form {
        name: "in a sequence expression",
        in_a: "(Seq.length (seq { yield limit }))",
        in_b: "",
    },
    Form {
        name: "in an object expression",
        in_a: "({ new System.Object() with member _.ToString() = string limit }).GetHashCode()",
        in_b: "",
    },
];

/// [`EXPRESSION`], and from the later file.
const MODULE_VALUE: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore limit; 0)",
        in_b: "",
    },
    Form {
        name: "backticked",
        in_a: "(ignore ``limit``; 0)",
        in_b: "",
    },
    Form {
        name: "nameof",
        in_a: "(nameof limit).Length",
        in_b: "",
    },
    Form {
        name: "interpolated",
        in_a: "($\"{limit}\").Length",
        in_b: "",
    },
    Form {
        name: "qualified, later file",
        in_a: "0",
        in_b: "let b = ignore A.limit",
    },
    Form {
        name: "backticked, later file",
        in_a: "0",
        in_b: "let b = ignore A.``limit``",
    },
    Form {
        name: "opened, later file",
        in_a: "0",
        in_b: "open A\nlet b = ignore limit",
    },
    Form {
        name: "interpolated, later file",
        in_a: "0",
        in_b: "let b = $\"{A.limit}\"",
    },
    Form {
        name: "equality in a method's argument",
        in_a: "(System.Convert.ToString((limit = 1))).Length",
        in_b: "",
    },
    Form {
        name: "in a sequence expression",
        in_a: "(Seq.length (seq { yield limit }))",
        in_b: "",
    },
    Form {
        name: "in an object expression",
        in_a: "({ new System.Object() with member _.ToString() = string limit }).GetHashCode()",
        in_b: "",
    },
    Form {
        name: "equality in a method's argument, later file",
        in_a: "0",
        in_b: "let b = System.Convert.ToString((A.limit = 1))",
    },
];

/// A module function's forms: [`MODULE_VALUE`]'s that type-check for a
/// function.
const MODULE_FUNCTION: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore limit; 0)",
        in_b: "",
    },
    Form {
        name: "applied",
        in_a: "limit 1",
        in_b: "",
    },
    Form {
        name: "nameof",
        in_a: "(nameof limit).Length",
        in_b: "",
    },
    Form {
        name: "in a sequence expression",
        in_a: "(Seq.length (seq { yield limit 1 }))",
        in_b: "",
    },
    Form {
        name: "in an object expression",
        in_a: "({ new System.Object() with member _.ToString() = string (limit 1) }).GetHashCode()",
        in_b: "",
    },
    Form {
        name: "equality of its result in a method's argument",
        in_a: "(System.Convert.ToString(limit 1 = 1)).Length",
        in_b: "",
    },
    Form {
        name: "qualified, later file",
        in_a: "0",
        in_b: "let b = A.limit 1",
    },
    Form {
        name: "opened, later file",
        in_a: "0",
        in_b: "open A\nlet b = limit 1",
    },
    Form {
        name: "piped, later file",
        in_a: "0",
        in_b: "let b = 1 |> A.limit",
    },
];

/// A method's parameter: its body's uses, and a named argument's label.
const METHOD_PARAMETER: &[Form] = &[
    NONE,
    Form {
        name: "label",
        in_a: "C.M(limit = 1)",
        in_b: "",
    },
    Form {
        name: "label, later file",
        in_a: "0",
        in_b: "let b = A.C.M(limit = 1)",
    },
    Form {
        name: "backticked label, later file",
        in_a: "0",
        in_b: "let b = A.C.M(``limit`` = 1)",
    },
];

/// A union case's forms.
const CASE: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore Limit; 0)",
        in_b: "",
    },
    Form {
        name: "tester",
        in_a: "(if (U.Other).IsLimit then 1 else 0)",
        in_b: "",
    },
    Form {
        name: "tester's accessor",
        in_a: "(if (U.Other).get_IsLimit () then 1 else 0)",
        in_b: "",
    },
    Form {
        name: "tester, later file",
        in_a: "0",
        in_b: "let b = A.U.Other.IsLimit",
    },
];

/// A type's forms.
const TYPE: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore typeof<Limit>; 0)",
        in_b: "",
    },
    Form {
        name: "attribute",
        in_a: "0",
        in_b: "[<A.Limit>]\nlet b = 1",
    },
];

/// An attribute type's forms, its name ending in `Attribute`.
const ATTRIBUTE_TYPE: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore typeof<LimitAttribute>; 0)",
        in_b: "",
    },
    Form {
        name: "attribute",
        in_a: "0",
        in_b: "[<A.Limit>]\nlet b = 1",
    },
    Form {
        name: "attribute in full",
        in_a: "0",
        in_b: "[<A.LimitAttribute>]\nlet b = 1",
    },
];

/// A generic type's forms.
const GENERIC_TYPE: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "(ignore typeof<Limit<int>>; 0)",
        in_b: "",
    },
    Form {
        name: "with its arity",
        in_a: "(ignore typeof<``Limit`1``<int>>; 0)",
        in_b: "",
    },
];

/// A property's forms.
const PROPERTY: &[Form] = &[
    NONE,
    Form {
        name: "bare",
        in_a: "C().Limit",
        in_b: "",
    },
    Form {
        name: "accessor",
        in_a: "C().get_Limit ()",
        in_b: "",
    },
    Form {
        name: "accessor, later file",
        in_a: "0",
        in_b: "let b = A.C().get_Limit ()",
    },
];

/// What a later file tries, to use a local `limit` of `A.fs`.
const ATTEMPTS: &[&str] = &[
    "module B\nlet r = A.limit\n",
    "module B\nopen A\nlet r = limit\n",
];

/// What a later file tries, to use a parameter `limit` of `A.f`.
const PARAMETER_ATTEMPTS: &[&str] = &[
    "module B\nlet r = A.limit\n",
    "module B\nopen A\nlet r = limit\n",
    "module B\nlet r = A.f (limit = 1)\n",
];

fn kinds() -> Vec<Kind> {
    let allowed = |name, a, forms, attempts| Kind {
        name,
        allowed: true,
        attempts,
        a,
        word: "limit",
        forms,
    };
    let refused = |name, a, word, forms| Kind {
        name,
        allowed: false,
        attempts: &[],
        a,
        word,
        forms,
    };
    vec![
        allowed(
            "local value",
            "module A\nlet f () =\n    let limit = 1\n    {use}\n",
            EXPRESSION,
            ATTEMPTS,
        ),
        allowed(
            "local function",
            "module A\nlet f () =\n    let limit (x: int) = x\n    {use}\n",
            MODULE_FUNCTION,
            ATTEMPTS,
        ),
        allowed(
            "local function's parameter",
            "module A\nlet f () =\n    let g (limit: int) = {use}\n    g 1\n",
            EXPRESSION,
            ATTEMPTS,
        ),
        allowed(
            "module function's parameter",
            "module A\nlet f (limit: int) = {use}\n",
            EXPRESSION,
            PARAMETER_ATTEMPTS,
        ),
        allowed(
            "lambda's parameter",
            "module A\nlet f = fun (limit: int) -> {use}\n",
            EXPRESSION,
            PARAMETER_ATTEMPTS,
        ),
        allowed(
            "match local",
            "module A\nlet f (x: int option) =\n    match x with\n    | Some limit -> {use}\n    | None -> 0\n",
            EXPRESSION,
            ATTEMPTS,
        ),
        allowed(
            "as-pattern local",
            "module A\nlet f (x: int) =\n    match x with\n    | _ as limit -> {use}\n",
            EXPRESSION,
            ATTEMPTS,
        ),
        allowed(
            "for loop's variable",
            "module A\nlet f () =\n    for limit in [ 1 ] do\n        ignore ({use})\n",
            EXPRESSION,
            ATTEMPTS,
        ),
        allowed(
            "private module value",
            "module A\nlet private limit = 1\nlet r = {use}\n",
            MODULE_VALUE,
            ATTEMPTS,
        ),
        allowed(
            "private module function",
            "module A\nlet private limit (x: int) = x\nlet r = {use}\n",
            MODULE_FUNCTION,
            ATTEMPTS,
        ),
        allowed(
            "private mutable module value",
            "module A\nlet mutable private limit = 1\nlet r = {use}\n",
            MODULE_VALUE,
            ATTEMPTS,
        ),
        allowed(
            "private value of an auto-opened module",
            "[<AutoOpen>]\nmodule A\nlet private limit = 1\nlet r = {use}\n",
            MODULE_VALUE,
            &["module B\nlet r = limit\n", "module B\nlet r = A.limit\n"],
        ),
        allowed(
            "private value of a recursive module",
            "module rec A\nlet private limit = 1\nlet r = {use}\n",
            MODULE_VALUE,
            ATTEMPTS,
        ),
        allowed(
            "private value of a namespace's module",
            "namespace N\nmodule A =\n    let private limit = 1\n    let r = {use}\n",
            MODULE_VALUE,
            &[
                "namespace N\nmodule B =\n    let r = A.limit\n",
                "namespace N\nmodule B =\n    open A\n    let r = limit\n",
            ],
        ),
        refused(
            "module value",
            "module A\nlet limit = 1\nlet r = {use}\n",
            "limit",
            MODULE_VALUE,
        ),
        refused(
            "module function",
            "module A\nlet limit (x: int) = x\nlet r = {use}\n",
            "limit",
            MODULE_FUNCTION,
        ),
        refused(
            "internal module value",
            "module A\nlet internal limit = 1\nlet r = {use}\n",
            "limit",
            MODULE_VALUE,
        ),
        refused(
            "class let",
            "module A\ntype C() =\n    let limit = 1\n    member _.R = {use}\n",
            "limit",
            EXPRESSION,
        ),
        refused(
            "method's parameter",
            "module A\ntype C =\n    static member M(limit: int) = 0\nlet r = {use}\n",
            "limit",
            METHOD_PARAMETER,
        ),
        refused(
            "union case",
            "module A\ntype U =\n    | Limit\n    | Other\nlet r = {use}\n",
            "Limit",
            CASE,
        ),
        refused(
            "type",
            "module A\ntype Limit() =\n    inherit System.Attribute()\nlet r = {use}\n",
            "Limit",
            TYPE,
        ),
        refused(
            "attribute type",
            "module A\ntype LimitAttribute() =\n    inherit System.Attribute()\nlet r = {use}\n",
            "LimitAttribute",
            ATTRIBUTE_TYPE,
        ),
        refused(
            "generic type",
            "module A\ntype Limit<'T> = { V: 'T }\nlet r = {use}\n",
            "Limit",
            GENERIC_TYPE,
        ),
        refused(
            "property",
            "module A\ntype C() =\n    member _.Limit = 1\nlet r = {use}\n",
            "Limit",
            PROPERTY,
        ),
    ]
}

/// One cell: its name, the kind, and the two files.
struct Cell {
    name: String,
    kind: &'static str,
    allowed: bool,
    word: &'static str,
    a: String,
    b: String,
}

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for kind in kinds() {
        // An allowed kind's uses are all in its own file.
        for form in kind
            .forms
            .iter()
            .filter(|form| !kind.allowed || form.in_b.is_empty())
        {
            out.push(Cell {
                name: format!("{}, {}", kind.name, form.name),
                kind: kind.name,
                allowed: kind.allowed,
                word: kind.word,
                a: kind.a.replace("{use}", form.in_a),
                b: format!("module B\n{}\n", form.in_b),
            });
        }
    }
    out
}

fn params(uri: &Uri, text: &str, byte: usize) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(text, byte),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration: false,
        },
    }
}

/// FCS's uses of the declaration at `range` of the file named `declared_in`:
/// the records that are not definitions, whose declaration is that range
/// exactly, by file name, range and the text written there.
pub fn fcs_uses(
    fcs: &[FileUses],
    sources: &[(PathBuf, String)],
    declared_in: &str,
    range: (usize, usize),
) -> BTreeSet<(String, usize, usize, String)> {
    fcs.iter()
        .flat_map(|file| {
            let text = &sources
                .iter()
                .find(|(p, _)| p.file_name() == file.path.file_name())
                .expect("FCS reports a source")
                .1;
            let name = file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            file.uses
                .iter()
                .filter(|u| {
                    !u.is_from_definition
                        && !u.is_compiler_generated
                        && u.decl.as_ref().is_some_and(|d| {
                            d.file.file_name().is_some_and(|n| n == declared_in)
                                && (d.start, d.end) == range
                        })
                })
                .map(move |u| {
                    (
                        name.clone(),
                        u.start,
                        u.end,
                        text.get(u.start..u.end).unwrap_or("?").to_string(),
                    )
                })
        })
        .collect()
}

/// What the grid came to, per kind.
#[derive(Default)]
struct Tally {
    wrong: Vec<String>,
    empty: BTreeMap<&'static str, usize>,
    refused_over_a_use: BTreeMap<&'static str, usize>,
}

fn check(oracle: &mut BatchChild, cell: &Cell, tally: &mut Tally) {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    fs::write(
        tmp.path().join("P.fsproj"),
        "<Project><ItemGroup><Compile Include=\"A.fs\" /><Compile Include=\"B.fs\" /></ItemGroup></Project>",
    )
    .unwrap();
    fs::write(&a, &cell.a).unwrap();
    fs::write(&b, &cell.b).unwrap();
    let sources: Vec<(PathBuf, String)> =
        vec![(a.clone(), cell.a.clone()), (b.clone(), cell.b.clone())];
    let request = json!({ "paths": [a.display().to_string(), b.display().to_string()] });
    let response = oracle.request(&request.to_string());
    let fcs = parse_fcs_uses_project(&response, &sources);
    let errors: Vec<String> = fcs
        .iter()
        .flat_map(|f| f.errors.iter().map(|e| e.message.to_string()))
        .collect();
    assert!(
        errors.is_empty(),
        "{}: FCS rejects the cell: {errors:?}\nA.fs:\n{}\nB.fs:\n{}",
        cell.name,
        cell.a,
        cell.b
    );
    let binder = cell
        .a
        .match_indices(cell.word)
        .map(|(at, _)| at)
        .find(|&at| {
            !cell.a[at + cell.word.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
        })
        .expect("the declaration");
    let range = (binder, binder + cell.word.len());
    let uses = fcs_uses(&fcs, &sources, "A.fs", range);
    let describe = || format!("{}\nA.fs:\n{}\nB.fs:\n{}", cell.name, cell.a, cell.b);
    if cell.allowed {
        for (file, start, _, written) in &uses {
            let unticked = written
                .rsplit('.')
                .next()
                .unwrap_or(written)
                .trim_start_matches("``")
                .trim_end_matches("``");
            if unticked != cell.word {
                tally.wrong.push(format!(
                    "the premise: FCS reports a use at {file}:{start} written {written:?}: {}",
                    describe()
                ));
            }
        }
    }
    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    state.docs.insert(a_uri.clone(), cell.a.clone());
    state.docs.insert(b_uri.clone(), cell.b.clone());
    let answer = references::handle(&mut state, params(&a_uri, &cell.a, binder));
    match &answer {
        Ok(locations) if locations.is_empty() => {
            *tally.empty.entry(cell.kind).or_default() += 1;
            if !cell.allowed {
                tally.wrong.push(format!(
                    "`[]` for a kind the rule does not allow: {}",
                    describe()
                ));
            }
            if !uses.is_empty() {
                tally
                    .wrong
                    .push(format!("`[]`, where FCS reports {uses:?}: {}", describe()));
            }
        }
        Ok(locations) => {
            // Each location, by file and byte range: a use FCS reports must
            // end where it ends and hold it, non-empty, as the corpus
            // grading (`handler_diff::grade_references`) holds a location.
            let files = [(&a_uri, cell.a.as_str()), (&b_uri, cell.b.as_str())];
            let names = ["A.fs", "B.fs"];
            let listed: Vec<(String, usize, usize)> = locations
                .iter()
                .filter_map(|l| match crate::common::located(&files, l) {
                    Ok((file, start, end)) => Some((names[file].to_string(), start, end)),
                    Err(why) => {
                        tally.wrong.push(format!("{why}: {}", describe()));
                        None
                    }
                })
                .collect();
            let held = |(file, start, end): &(String, usize, usize)| {
                start < end
                    && uses
                        .iter()
                        .any(|(f, s, e, _)| f == file && e == end && s <= start)
            };
            if !listed.iter().all(held) {
                tally.wrong.push(format!(
                    "listed {listed:?}, FCS reports {uses:?}: {}",
                    describe()
                ));
            }
        }
        Err(why) => {
            if !uses.is_empty() {
                *tally.refused_over_a_use.entry(cell.kind).or_default() += 1;
            }
            if matches!(why, UsesUnknown::NameWrittenElsewhere { .. }) && !cell.allowed {
                tally.wrong.push(format!(
                    "searched by name for a kind the rule does not allow: {why:?}: {}",
                    describe()
                ));
            }
        }
    }
}

#[test]
fn an_empty_list_is_given_only_for_an_allowed_kind_whose_name_is_written_once() {
    let mut oracle = fcs_dump_batch_child("uses-project-batch");
    let mut tally = Tally::default();
    let cells = cells();
    for cell in &cells {
        check(&mut oracle, cell, &mut tally);
    }
    eprintln!(
        "{} cells: empty lists {:?}, refused over a use {:?}",
        cells.len(),
        tally.empty,
        tally.refused_over_a_use
    );
    assert!(
        tally.wrong.is_empty(),
        "{} answers disagree with FCS or the rule:\n{}",
        tally.wrong.len(),
        tally.wrong.join("\n\n")
    );
    for kind in kinds().iter().filter(|k| k.allowed) {
        assert!(
            tally.empty.get(kind.name).is_some_and(|&n| n > 0),
            "{} reaches an empty list",
            kind.name
        );
        assert!(
            tally
                .refused_over_a_use
                .get(kind.name)
                .is_some_and(|&n| n > 0),
            "{} reaches a refusal where FCS reports a use",
            kind.name
        );
    }
}

/// One try to use a symbol from outside its file: its name, the project's
/// files (name and text) in order, the file declaring the symbol, and the
/// symbol's name.
type Attempt = (
    String,
    Vec<(&'static str, String)>,
    &'static str,
    &'static str,
);

/// A later file that tries to use an allowed kind, in each way the kind's
/// `attempts` list, is rejected by F# (which still records `A.limit` as a use
/// of a `private` value, in the program it rejects); and the
/// handler, which doesn't search other files, gives the empty list. So does
/// a signature that declares a `private` value as public.
#[test]
fn another_file_cannot_use_an_allowed_kind() {
    let mut oracle = fcs_dump_batch_child("uses-project-batch");
    let mut cases: Vec<Attempt> = Vec::new();
    for kind in kinds().into_iter().filter(|k| k.allowed) {
        let a = kind.a.replace("{use}", "0");
        for attempt in kind.attempts {
            cases.push((
                format!("{}, {attempt:?}", kind.name),
                vec![("A.fs", a.clone()), ("B.fs", (*attempt).to_string())],
                "A.fs",
                kind.word,
            ));
        }
    }
    cases.push((
        "a signature that makes a private value public".to_string(),
        vec![
            ("A.fsi", "module A\nval limit: int\n".to_string()),
            ("A.fs", "module A\nlet private limit = 1\n".to_string()),
        ],
        "A.fs",
        "limit",
    ));
    let mut wrong = Vec::new();
    let mut recorded_anyway = Vec::new();
    for (name, files, declared_in, word) in &cases {
        let tmp = TempDir::new().unwrap();
        let items: String = files
            .iter()
            .map(|(file, _)| format!("<Compile Include=\"{file}\" />"))
            .collect();
        fs::write(
            tmp.path().join("P.fsproj"),
            format!("<Project><ItemGroup>{items}</ItemGroup></Project>"),
        )
        .unwrap();
        let sources: Vec<(PathBuf, String)> = files
            .iter()
            .map(|(file, text)| {
                let path = tmp.path().join(file);
                fs::write(&path, text).unwrap();
                (path, text.clone())
            })
            .collect();
        let paths: Vec<String> = sources
            .iter()
            .map(|(p, _)| p.display().to_string())
            .collect();
        let response = oracle.request(&json!({ "paths": paths }).to_string());
        let fcs = parse_fcs_uses_project(&response, &sources);
        let errors = fcs.iter().map(|f| f.errors.len()).sum::<usize>();
        let declared = files
            .iter()
            .position(|(file, _)| file == declared_in)
            .unwrap();
        let text = &files[declared].1;
        let goes_on = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
        let binder = text
            .match_indices(word)
            .map(|(at, _)| at)
            .find(|&at| {
                !text[..at].ends_with(goes_on) && !text[at + word.len()..].starts_with(goes_on)
            })
            .expect("the declaration");
        let range = (binder, binder + word.len());
        let uses = fcs_uses(&fcs, &sources, declared_in, range);
        if errors == 0 {
            wrong.push(format!("{name}: F# accepts it, with uses {uses:?}"));
        }
        if !uses.is_empty() {
            recorded_anyway.push(name.clone());
        }
        let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
        let uris: Vec<Uri> = sources
            .iter()
            .map(|(path, text)| {
                let uri = Uri::from_file_path(path).unwrap();
                state.docs.insert(uri.clone(), text.clone());
                uri
            })
            .collect();
        let answer = references::handle(&mut state, params(&uris[declared], text, binder));
        // A signature pairs with the file, so the handler refuses there.
        let expected_empty = !files.iter().any(|(file, _)| file.ends_with(".fsi"));
        if expected_empty && answer != Ok(Vec::new()) {
            wrong.push(format!("{name}: the handler answers {answer:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // F# rejects `A.limit` for a `private` value, and FCS still records it as
    // a use. That program doesn't compile, so its records say nothing of one
    // that does. Pinned, so a change in what FCS records is seen.
    recorded_anyway.sort();
    let qualified = |kind: &str, b: &str| format!("{kind}, {b:?}");
    let plain = "module B\nlet r = A.limit\n";
    let mut expected: Vec<String> = [
        "private module value",
        "private module function",
        "private mutable module value",
        "private value of an auto-opened module",
        "private value of a recursive module",
    ]
    .iter()
    .map(|kind| qualified(kind, plain))
    .collect();
    expected.push(qualified(
        "private value of a namespace's module",
        "namespace N\nmodule B =\n    let r = A.limit\n",
    ));
    expected.sort();
    assert_eq!(recorded_anyway, expected);
}

/// A location is a place of the project's only where its URI is one of its
/// files' (the same name in another directory is not) and its positions are
/// on their lines, not past their ends, which would clamp onto the line's end.
#[test]
fn a_location_is_a_place_only_in_the_files_and_on_their_lines() {
    use lsp_types::{Location, Position, Range};
    let a = Uri::from_file_path("/p/A.fs").unwrap();
    let b = Uri::from_file_path("/p/B.fs").unwrap();
    let files = [(&a, "module A\nlet limit = 2\n"), (&b, "module B\n")];
    let at = |uri: &Uri, (l0, c0): (u32, u32), (l1, c1): (u32, u32)| Location {
        uri: uri.clone(),
        range: Range {
            start: Position::new(l0, c0),
            end: Position::new(l1, c1),
        },
    };
    assert_eq!(
        crate::common::located(&files, &at(&a, (1, 4), (1, 9))),
        Ok((0, 13, 18))
    );
    let elsewhere = Uri::from_file_path("/q/A.fs").unwrap();
    assert!(crate::common::located(&files, &at(&elsewhere, (1, 4), (1, 9))).is_err());
    assert!(crate::common::located(&files, &at(&a, (1, 4), (1, 40))).is_err());
    assert!(crate::common::located(&files, &at(&b, (0, 99), (0, 100))).is_err());
}
