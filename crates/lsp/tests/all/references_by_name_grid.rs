//! An empty references list is given only for a value, a parameter or a
//! pattern's local whose name is written nowhere else, over generated
//! declarations and forms of use, with FCS deciding which are uses.
//!
//! The grid crosses each kind of declaration ([`kinds`]), all named `limit`
//! (or `Limit`), with each form of use the kind allows: none, bare, in
//! backticks, in parentheses, qualified, opened from a later file, through
//! `nameof`, in an interpolated string's fill, in a quotation, as a named
//! argument's label, with its generic arity, as an attribute, as a union
//! case's tester (`IsLimit`, `get_IsLimit ()`), and as a property's accessor
//! (`get_Limit ()`).
//!
//! A use is an FCS record that is not a definition and not
//! compiler-generated, whose declaration is the declaration's own range
//! exactly ([`fcs_uses`]): a record's generated `Equals` shares its type's
//! range, so a match on where the declaration starts alone would take it
//! for the type's.
//!
//! For each cell, asked at the declaration without it:
//! - an empty list only where FCS reports no use;
//! - a list only of uses FCS reports: each location non-empty, inside a use
//!   FCS reports and ending where it ends;
//! - and for the kinds the rule allows, every use FCS reports is written as
//!   the declaration's own name, without backticks: the premise the rule
//!   rests on.
//!
//! Then, per kind: each allowed kind reaches an empty list and a refusal
//! where FCS reports a use, and no other kind ever reaches an empty list.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::position::{offset_to_position, position_to_offset};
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
/// it an empty list, `A.fs` with `{use}` where an expression using it
/// stands in its scope, the name it is declared by, and the forms of use it
/// takes.
struct Kind {
    name: &'static str,
    allowed: bool,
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

fn kinds() -> Vec<Kind> {
    vec![
        Kind {
            name: "module value",
            allowed: true,
            a: "module A\nlet limit = 1\nlet r = {use}\n",
            word: "limit",
            forms: MODULE_VALUE,
        },
        Kind {
            name: "module function",
            allowed: true,
            a: "module A\nlet limit (x: int) = x\nlet r = {use}\n",
            word: "limit",
            forms: MODULE_FUNCTION,
        },
        Kind {
            name: "mutable module value",
            allowed: true,
            a: "module A\nlet mutable limit = 1\nlet r = {use}\n",
            word: "limit",
            forms: MODULE_VALUE,
        },
        Kind {
            name: "function's parameter",
            allowed: true,
            a: "module A\nlet f (limit: int) = {use}\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "lambda's parameter",
            allowed: true,
            a: "module A\nlet f = fun (limit: int) -> {use}\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "local value",
            allowed: true,
            a: "module A\nlet f () =\n    let limit = 1\n    {use}\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "match local",
            allowed: true,
            a: "module A\nlet f (x: int option) =\n    match x with\n    | Some limit -> {use}\n    | None -> 0\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "as-pattern local",
            allowed: true,
            a: "module A\nlet f (x: int) =\n    match x with\n    | _ as limit -> {use}\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "for loop's variable",
            allowed: true,
            a: "module A\nlet f () =\n    for limit in [ 1 ] do\n        ignore ({use})\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "class let",
            allowed: true,
            a: "module A\ntype C() =\n    let limit = 1\n    member _.R = {use}\n",
            word: "limit",
            forms: EXPRESSION,
        },
        Kind {
            name: "method's parameter",
            allowed: true,
            a: "module A\ntype C =\n    static member M(limit: int) = 0\nlet r = {use}\n",
            word: "limit",
            forms: METHOD_PARAMETER,
        },
        Kind {
            name: "union case",
            allowed: false,
            a: "module A\ntype U =\n    | Limit\n    | Other\nlet r = {use}\n",
            word: "Limit",
            forms: CASE,
        },
        Kind {
            name: "type",
            allowed: false,
            a: "module A\ntype Limit() =\n    inherit System.Attribute()\nlet r = {use}\n",
            word: "Limit",
            forms: TYPE,
        },
        Kind {
            name: "attribute type",
            allowed: false,
            a: "module A\ntype LimitAttribute() =\n    inherit System.Attribute()\nlet r = {use}\n",
            word: "LimitAttribute",
            forms: ATTRIBUTE_TYPE,
        },
        Kind {
            name: "generic type",
            allowed: false,
            a: "module A\ntype Limit<'T> = { V: 'T }\nlet r = {use}\n",
            word: "Limit",
            forms: GENERIC_TYPE,
        },
        Kind {
            name: "property",
            allowed: false,
            a: "module A\ntype C() =\n    member _.Limit = 1\nlet r = {use}\n",
            word: "Limit",
            forms: PROPERTY,
        },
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
        for form in kind.forms {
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
    state.docs.insert(a_uri.clone(), cell.a.clone());
    state
        .docs
        .insert(Uri::from_file_path(&b).unwrap(), cell.b.clone());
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
            let listed: Vec<(String, usize, usize)> = locations
                .iter()
                .map(|l| {
                    let path = l.uri.to_file_path().unwrap();
                    let text = if path.file_name() == a.file_name() {
                        &cell.a
                    } else {
                        &cell.b
                    };
                    (
                        path.file_name().unwrap().to_string_lossy().into_owned(),
                        position_to_offset(text, l.range.start),
                        position_to_offset(text, l.range.end),
                    )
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
