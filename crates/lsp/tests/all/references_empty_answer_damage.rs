//! Check that find-references never answers an empty list where FCS reports a
//! use, in source that has been damaged in many ways.
//!
//! Asked without the declaration, an empty list says the symbol has no uses, so
//! we may only give one when we have searched every place a use could be.
//! Damaged source is where a search can miss places: parser recovery can turn
//! the rest of a file into one `ERROR` token, a lexer error can swallow text,
//! and an interpolated string holds code inside a string. FCS still reports the
//! uses it can read there.
//!
//! The cells are written as a declaring file `A.fs`, which declares `limit`,
//! and a later file `B.fs` that opens it and uses it. We give the empty list
//! only for a symbol nothing outside its file can use, so each cell is moved
//! into one file ([`in_one_file`]): `limit` is declared `private`, and `B.fs`'s
//! body follows it in `A.fs`, leaving `B.fs` empty. The cells cross:
//!
//! - the damage ([`DAMAGE`]): deep nesting, unclosed and stray delimiters,
//!   unterminated strings and comments, unknown characters, a line indented too
//!   little, an incomplete `match`, an unclosed attribute, an inactive `#if`
//!   branch;
//! - where the damage is: before the use, after it, or after the declaration;
//! - the use ([`USES`]): none, bare, qualified, in an interpolated string, in a
//!   tuple, in a list and in parentheses.
//!
//! We also try:
//! - what stands right next to the name on each side ([`LEFT`], [`RIGHT`]): a
//!   character literal, a string, a number, a delimiter, a comment, a backtick
//!   name, an operator, a unit of measure, a non-ASCII letter, and the program
//!   `printfn "%c%d" 'a'limit`, which FCS accepts;
//! - everything that can be applied or indexed ([`HEADS`]) with `limit = true`
//!   as its argument, with a parameter, field or property named `limit` beside
//!   a module value `limit`, asked from both (FCS decides whether the left of
//!   the `=` is a label or the value);
//! - a union case used only through its tester property (`u.IsLimit`), which
//!   FCS reports as a use of the case ([`TESTERS`]);
//! - the neighbours on each side, including literals whose suffix is a letter
//!   ([`SUFFIXED`]), each with damage before the use;
//! - a directive after code on its line ([`MISPLACED_DIRECTIVES`]), which F#
//!   rejects and reads past, with a comment or a string left open nearby
//!   ([`UNCLOSED`]);
//! - what can stand in a block comment ([`IN_A_BLOCK_COMMENT`]: character
//!   literals, one above U+FFFF, strings of each kind, `(*)`, nesting) followed
//!   by different text ([`AFTER_A_BLOCK_COMMENT`]), where our lexer and F#'s
//!   may end the comment in different places;
//! - `f 'x'limit`, `f "x"Blimit` and `f 'x'Blimit` after such a comment, and
//!   `f 'x'BBB` for the name `BB`, whose matches overlap;
//! - a script that loads a file with `#load`.
//!
//! The oracle refuses a file that may hold a line directive, or a script with
//! `#load`, so for those cells we check the handler alone: it must refuse where
//! the name appears again, and may not list a use where it doesn't. (A file a
//! script loads comes before it, so it can't use the script's `private`
//! value.)
//!
//! For each cell we compare the answer from `limit`'s declaration (asked
//! without it) with FCS's uses of it (`uses-project`). A use is a record that
//! isn't a definition and isn't compiler-generated, whose declaration is
//! exactly the declaration's range, as `references_by_name_grid` and the corpus
//! measurement count them. We require:
//!
//! - an empty list only where FCS reports no use;
//! - a list only of uses FCS reports, when FCS accepts the program. (What FCS
//!   reports after rejecting a program tells us nothing about it.)
//!
//! The test also checks that the grid reaches an empty list (so refusing
//! everything doesn't pass) and a cell where FCS reports a use the list can't
//! hold (so listing everything doesn't pass).

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::position::offset_to_position;
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::BatchChild;
use borzoi_oracle_harness::hostile::{coverage, source};
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use serde_json::json;
use tempfile::TempDir;

use crate::common::{fcs_dump_batch_child, parse_fcs_uses_project};

/// The damage, each a few top-level lines.
const DAMAGE: &[(&str, &str)] = &[
    ("none", ""),
    ("deep parentheses", "DEEP_PARENS"),
    ("deep brackets", "DEEP_BRACKETS"),
    ("unclosed parenthesis", "let r = (1 +\n"),
    ("stray closing parenthesis", "let r = 1)\n"),
    ("stray end", "end\n"),
    ("unterminated string", "let s = \"abc\n"),
    ("unterminated triple string", "let s = \"\"\"abc\n"),
    ("unterminated comment", "(* abc\n"),
    ("unknown character", "let u = 1 ¬ 2\n"),
    ("lone backtick", "let u = `x\n"),
    ("offside undentation", "let q =\n1\n"),
    ("incomplete match", "let m = match 1 with\n"),
    ("unclosed attribute", "[<Obsolete\n"),
    ("empty type", "type T =\n"),
    ("bad number", "let z = 0x\n"),
    ("tab indentation", "let t =\n\t1\n"),
    (
        "inactive branch",
        "#if NOT_DEFINED\nlet ia = (limit\n#endif\n",
    ),
];

/// How `B.fs` uses `limit`, as a top-level binding.
const USES: &[(&str, &str)] = &[
    ("no use", ""),
    ("bare", "let a = limit\n"),
    ("qualified", "let a = A.limit\n"),
    ("interpolated", "let a = $\"x {limit} y\"\n"),
    ("tuple", "let a = (limit, 1)\n"),
    ("list", "let a = [ limit ]\n"),
    ("parenthesised", "let a = (limit + 1)\n"),
];

/// What stands right before `limit` in a use.
const LEFT: &[&str] = &[
    "", " ", "'a'", "\"s\"", "1", ")", "]", "}", "(* c *)", "``x``", "+", "1<", "é", "A.",
];

/// Literals whose suffix is a letter, right before `limit`.
const SUFFIXED: &[&str] = &["\"a\"B", "1uy", "1L", "1m", "1.0f"];

/// What stands right after `limit` in a use.
const RIGHT: &[&str] = &[
    "", " ", "'a'", "\"s\"", "1", "(", "[", "{", "(* c *)", "``x``", "+", "<m>", "é", ".",
];

/// Everything that can be applied or indexed with `limit = true` as its
/// argument, each declared with a parameter, field or property named
/// `limit`, and then used, beside a module value also named `limit`: the
/// head's name, its declaration, its use.
const HEADS: &[(&str, &str, &str)] = &[
    (
        "function",
        "let f (limit: bool) = 1\n",
        "let r = f (limit = true)\n",
    ),
    (
        "function, tupled",
        "let f (limit: bool, y: int) = 1\n",
        "let r = f (limit = true, 2)\n",
    ),
    (
        "method",
        "type T() =\n    static member M(limit: bool) = 1\n",
        "let r = T.M(limit = true)\n",
    ),
    (
        "method, optional",
        "type T() =\n    static member M(?limit: bool) = 1\n",
        "let r = T.M(?limit = Some true)\n",
    ),
    (
        "constructor",
        "type C(limit: bool) =\n    member _.X = 1\n",
        "let r = C(limit = true)\n",
    ),
    (
        "constructor with new",
        "type C(limit: bool) =\n    member _.X = 1\n",
        "let r = new C(limit = true)\n",
    ),
    (
        "union case",
        "type U = Case of limit: bool\n",
        "let r = Case(limit = true)\n",
    ),
    (
        "exception",
        "exception E of limit: bool\n",
        "let r = E(limit = true)\n",
    ),
    (
        "indexer, dotted",
        "type Ix() =\n    member _.Item with get (limit: bool) = 1\n",
        "let ix = Ix()\nlet r = ix.[limit = true]\n",
    ),
    (
        "indexer",
        "type Ix() =\n    member _.Item with get (limit: bool) = 1\n",
        "let ix = Ix()\nlet r = ix[limit = true]\n",
    ),
    (
        "attribute",
        "type MyAttribute(limit: bool) =\n    inherit System.Attribute()\n",
        "[<My(limit = true)>]\nlet r = 1\n",
    ),
    (
        "dot-lambda",
        "type D() =\n    member _.M(limit: bool) = 1\n",
        "let r : D -> int = _.M(limit = true)\n",
    ),
    (
        "property setter",
        "type S() =\n    member val limit = false with get, set\n",
        "let r = S(limit = true)\n",
    ),
    (
        "indexed setter",
        "type W() =\n    member _.Item with set (limit: bool) (v: int) = ()\n",
        "let w = W()\nw.[limit = true] <- 1\n",
    ),
    (
        "computed head",
        "let f (limit: bool) = 1\n",
        "let r = (if true then f else f) (limit = true)\n",
    ),
    (
        "parenthesised head",
        "let f (limit: bool) = 1\n",
        "let r = (f) (limit = true)\n",
    ),
    (
        "type application",
        "let g<'a> (limit: bool) = 1\n",
        "let r = g<int> (limit = true)\n",
    ),
    (
        "record field",
        "type R = { limit: bool }\n",
        "let r = { limit = true }\n",
    ),
];

/// Where the damage sits.
#[derive(Debug, Clone, Copy)]
enum Place {
    BeforeTheUse,
    AfterTheUse,
    InTheDeclaringFile,
}

fn damage_text(damage: &str) -> String {
    match damage {
        "DEEP_PARENS" => format!("let r = {}1{}\n", "(".repeat(300), ")".repeat(300)),
        "DEEP_BRACKETS" => format!("let r = {}1{}\n", "[".repeat(300), "]".repeat(300)),
        other => other.to_string(),
    }
}

struct Cell {
    name: String,
    /// The declaring file's name: `A.fs`, or `Helpers.fsx`, a headerless
    /// script whose module the resolver does not serve across files, so a
    /// use there is answered by the search alone.
    a_name: &'static str,
    a: String,
    b: String,
    /// Which occurrence of `limit` in the declaring file is the binder asked
    /// from: 0 for the first.
    nth: usize,
}

/// Directives after code on their line, where F# rejects them (FS1163 and
/// its kin) and still reads on.
const MISPLACED_DIRECTIVES: &[&str] = &[
    "#if NOT_DEFINED",
    "#else",
    "#endif",
    "#nowarn \"40\"",
    "#line 3",
];

/// An opener left unclosed, and a line that closes it later.
const UNCLOSED: &[(&str, &str)] = &[
    ("(*", "// *)"),
    ("\"", "// \""),
    ("@\"", "// \""),
    ("\"\"\"", "// \"\"\""),
];

/// Where a comment or a string ends is the lexer's to say, and F#'s lexer
/// reads strings and nesting inside a comment: shapes where a lexer that did
/// not would put the use on the other side of the comment's end.
const COMMENT_SHAPES: &[&str] = &[
    "(* \"*)\" *)\n",
    "(* @\"*)\" *)\n",
    "(* \"\"\" *) \"\"\" *)\n",
    "(* (* *) *)\n",
    "(* '\"' *)\n",
    "(* // *)\n",
    "// (*\n",
    "let s = \"(*\"\n",
    "let o = (*)\n",
    "(*) *)\n",
];

/// What can stand inside a block comment: F#'s comment lexer reads
/// character literals (one above U+FFFF among them, two UTF-16 units to F#),
/// strings of each kind, `(*)` and nesting inside it, so each may move where
/// the comment ends.
const IN_A_BLOCK_COMMENT: &[&str] = &[
    "'a'",
    "'\"'",
    "'\\''",
    "'😀'",
    "'😀'\"'",
    "'é'\"'",
    "\"",
    "\"*)\"",
    "@\"",
    "@\"*)\"",
    "\"\"\"",
    "\"\"\" *) \"\"\"",
    "$\"",
    "'",
    "(*)",
    "(* (*",
    "(* *)",
    "//",
];

/// What follows such a comment: the use, and a line that would close what
/// the comment may have left open.
const AFTER_A_BLOCK_COMMENT: &[&str] = &[
    " *)\nlet a = limit\n// \" *)\n",
    " *)\nlet a = limit\n// *)\n",
    " *)\nlet a = limit\n(* \" *)\n",
    " *) let a = limit\n",
];

/// The union-case cells: a case `Limit` used by its tester property alone,
/// beside its other uses, or not at all. FCS reports `x.IsLimit` as a use of
/// the case. Asked from the case, the name these cells' [`Cell::nth`] counts
/// is `Limit`.
const TESTERS: &[(&str, &str)] = &[
    ("by its tester alone", "let r (u : A.U) = u.IsLimit\n"),
    (
        "by its tester, dotted twice",
        "type H = { U : A.U }\nlet r (h : H) = h.U.IsLimit\n",
    ),
    ("not at all", "let r (u : A.U) = u.IsPlain\n"),
    ("by name", "let r = A.Limit\n"),
];

fn cells() -> Vec<Cell> {
    two_file_cells().into_iter().map(in_one_file).collect()
}

/// Move `cell` into its declaring file: the first `let limit` (the module
/// value the cell declares) becomes `let private limit`, and `B.fs`'s body,
/// without its `module` line and the `open` after it, follows. `B.fs` is left
/// with only its `module` line.
fn in_one_file(cell: Cell) -> Cell {
    let a = cell.a.replacen("let limit", "let private limit", 1);
    let body = cell.b.strip_prefix("module B\n").unwrap_or(&cell.b);
    let body = match body.strip_prefix("open ") {
        Some(rest) => rest.split_once('\n').map_or("", |(_, after)| after),
        None => body,
    };
    Cell {
        a: format!("{a}{body}"),
        b: "module B\n".to_string(),
        ..cell
    }
}

/// The cells as two files: `A.fs` declares `limit`, and `B.fs` opens it.
fn two_file_cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for (damage_name, damage) in DAMAGE {
        let damage = damage_text(damage);
        for (use_name, use_text) in USES {
            for place in [
                Place::BeforeTheUse,
                Place::AfterTheUse,
                Place::InTheDeclaringFile,
            ] {
                let mut a = "module A\nlet limit = 2\n".to_string();
                let mut b = "module B\nopen A\n".to_string();
                match place {
                    Place::BeforeTheUse => {
                        b.push_str(&damage);
                        b.push_str(use_text);
                    }
                    Place::AfterTheUse => {
                        b.push_str(use_text);
                        b.push_str(&damage);
                    }
                    Place::InTheDeclaringFile => {
                        a.push_str(&damage);
                        b.push_str(use_text);
                    }
                }
                cells.push(Cell {
                    name: format!("{damage_name}, {use_name}, {place:?}"),
                    a_name: "A.fs",
                    a,
                    b,
                    nth: 0,
                });
            }
        }
    }
    for (how, use_text) in TESTERS {
        cells.push(Cell {
            name: format!("union case Limit, used {how}"),
            a_name: "A.fs",
            a: "module A\ntype U =\n    | Plain\n    | Limit\n".to_string(),
            b: format!("module B\n{use_text}"),
            nth: 0,
        });
    }
    for (head, declaration, use_text) in HEADS {
        for (nth, target) in [(0, "the module value"), (1, "the parameter")] {
            cells.push(Cell {
                name: format!("{head}, asked from {target}"),
                a_name: "A.fs",
                a: format!("module A\nlet limit = false\n{declaration}"),
                b: format!("module B\nopen A\n{use_text}"),
                nth,
            });
        }
    }
    for (a_name, a, module) in [
        ("A.fs", "module A\nlet limit = 2\n", "A"),
        ("Helpers.fsx", "let limit = 2\n", "Helpers"),
    ] {
        for left in LEFT {
            for right in RIGHT {
                cells.push(Cell {
                    name: format!("{a_name}, {left:?} limit {right:?}"),
                    a_name,
                    a: a.to_string(),
                    b: format!("module B\nopen {module}\nlet a = {left}limit{right}\n"),
                    nth: 0,
                });
            }
        }
        // What stands against the name, crossed with the damage before it:
        // in recovered text a literal's suffix is a letter against the name.
        for (damage_name, damage) in DAMAGE {
            let damage = damage_text(damage);
            for (side, around) in LEFT
                .iter()
                .chain(SUFFIXED)
                .map(|left| ("left", (*left, "")))
                .chain(RIGHT.iter().map(|right| ("right", ("", *right))))
            {
                cells.push(Cell {
                    name: format!("{a_name}, {damage_name}, {side} {around:?}"),
                    a_name,
                    a: a.to_string(),
                    b: format!(
                        "module B\nopen {module}\n{damage}let z = printfn \"%A%d\" {}limit{}\n",
                        around.0, around.1
                    ),
                    nth: 0,
                });
            }
        }
        // A directive after code on its line, with an opener left unclosed
        // on either side of it, and the use after: in the file of the use,
        // and in the declaring file after the declaration.
        let decl = a.strip_suffix("let limit = 2\n").unwrap_or_default();
        for directive in MISPLACED_DIRECTIVES {
            for (open, close) in UNCLOSED {
                let shapes = [
                    (
                        "opened after, then #endif",
                        format!("let q = 1 {directive}\n{open}\n#endif\nlet y = limit\n{close}\n"),
                    ),
                    (
                        "opened after",
                        format!("let q = 1 {directive}\n{open}\nlet y = limit\n{close}\n"),
                    ),
                    (
                        "opened on its line",
                        format!("let q = 1 {directive} {open}\nlet y = limit\n{close}\n"),
                    ),
                    (
                        "opened before",
                        format!("let s = {open}\nlet q = 1 {directive}\n{close}\nlet y = limit\n"),
                    ),
                    (
                        "opened before it on its line",
                        format!("let q = {open} 1 {directive}\nlet y = limit\n{close}\n"),
                    ),
                ];
                for (shape, damage) in shapes {
                    cells.push(Cell {
                        name: format!("{a_name}, {directive:?} after code, {open:?} {shape}"),
                        a_name,
                        a: a.to_string(),
                        b: format!("module B\nopen {module}\n{damage}"),
                        nth: 0,
                    });
                    cells.push(Cell {
                        name: format!(
                            "{a_name}, {directive:?} after code, {open:?} {shape}, in the declaring file"
                        ),
                        a_name,
                        a: format!("{decl}let limit = 2\n{damage}"),
                        b: "module B\n".to_string(),
                        nth: 0,
                    });
                }
            }
        }
        for inside in IN_A_BLOCK_COMMENT {
            for after in AFTER_A_BLOCK_COMMENT {
                let comment = format!("(* {inside}{after}");
                cells.push(Cell {
                    name: format!("{a_name}, {inside:?} in a block comment, then {after:?}"),
                    a_name,
                    a: a.to_string(),
                    b: format!("module B\nopen {module}\n{comment}"),
                    nth: 0,
                });
                cells.push(Cell {
                    name: format!(
                        "{a_name}, {inside:?} in a block comment, then {after:?}, in the declaring file"
                    ),
                    a_name,
                    a: format!("{decl}let limit = 2\n{comment}"),
                    b: "module B\n".to_string(),
                    nth: 0,
                });
            }
        }
        // A use against a literal's end, inside text our lexer takes for a
        // comment (#2250): `f 'x'limit`, `f "x"Blimit` and `f 'x'Blimit`, which
        // F# reads as `f` applied to a literal and to `limit`.
        for literal in ["'x'", "\"x\"B", "'x'B"] {
            let shape =
                format!("let f _ _ = ()\n(* '😀'\"' *)\nlet b = f {literal}limit\n// \" *)\n");
            cells.push(Cell {
                name: format!("{a_name}, {literal:?} against the use, after a misread comment"),
                a_name,
                a: a.to_string(),
                b: format!("module B\nopen {module}\n{shape}"),
                nth: 0,
            });
            cells.push(Cell {
                name: format!(
                    "{a_name}, {literal:?} against the use, after a misread comment, in the declaring file"
                ),
                a_name,
                a: format!("{decl}let limit = 2\n{shape}"),
                b: "module B\n".to_string(),
                nth: 0,
            });
        }
        // A script that loads a file no Compile item is, which the build
        // compiles: the oracle refuses it, and the handler must refuse too.
        if a_name.ends_with(".fsx") {
            cells.push(Cell {
                name: format!("{a_name} loads a file, the name written once"),
                a_name,
                a: format!("#load \"Extra.fs\"\n{a}"),
                b: "module B\n".to_string(),
                nth: 0,
            });
        }
        // A name that overlaps itself, used against a literal's end inside
        // the misread comment: in `f 'x'BBB`, F# reads `'x'B` and then `BB`.
        let shape = "let f _ _ = ()\n(* '😀'\"' *)\nlet b = f 'x'BBB\n// \" *)\n";
        cells.push(Cell {
            name: format!("overlapping name BB, {a_name}, used after a misread comment"),
            a_name,
            a: format!("{decl}let BB = 2\n"),
            b: format!("module B\nopen {module}\n{shape}"),
            nth: 0,
        });
        cells.push(Cell {
            name: format!(
                "overlapping name BB, {a_name}, used after a misread comment, in the declaring file"
            ),
            a_name,
            a: format!("{decl}let BB = 2\n{shape}"),
            b: "module B\n".to_string(),
            nth: 0,
        });
        for shape in COMMENT_SHAPES {
            cells.push(Cell {
                name: format!("{a_name}, {shape:?} before the use"),
                a_name,
                a: a.to_string(),
                b: format!("module B\nopen {module}\n{shape}let y = limit\n"),
                nth: 0,
            });
            cells.push(Cell {
                name: format!("{a_name}, {shape:?} before the use, in the declaring file"),
                a_name,
                a: format!("{decl}let limit = 2\n{shape}let y = limit\n"),
                b: "module B\n".to_string(),
                nth: 0,
            });
        }
        cells.push(Cell {
            name: format!("{a_name}, a character literal against a use FCS accepts"),
            a_name,
            a: a.to_string(),
            b: format!("module B\nopen {module}\nlet r = printfn \"%c%d\" 'a'limit\n"),
            nth: 0,
        });
    }
    cells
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

/// What the grid's answers came to.
#[derive(Default)]
struct Tally {
    wrong: Vec<String>,
    /// The cells whose list holds a place FCS does not report as a use, by
    /// name: pinned in [`KNOWN_WRONG_LISTS`].
    wrong_lists: Vec<String>,
    empty: usize,
    refused_over_a_use: usize,
    unchecked: Vec<String>,
    /// The cells with a misplaced `#line`, which the oracle refuses, held to
    /// the server alone.
    line_directives: usize,
    /// The cells where a script loads code, which the oracle refuses, held to
    /// the server alone.
    loads: usize,
}

/// Ask `cell` of FCS and of the server, and hold the answer from `limit`'s
/// binder to FCS's uses of it. False where the oracle refused the cell, which
/// is then not graded.
fn check(oracle: &mut BatchChild, cell: &Cell, tally: &mut Tally) -> bool {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join(cell.a_name);
    let b = tmp.path().join("B.fs");
    fs::write(
        tmp.path().join("P.fsproj"),
        format!(
            "<Project><ItemGroup><Compile Include=\"{}\" /><Compile Include=\"B.fs\" /></ItemGroup></Project>",
            cell.a_name
        ),
    )
    .unwrap();
    fs::write(&a, &cell.a).unwrap();
    fs::write(&b, &cell.b).unwrap();
    let sources: Vec<(PathBuf, String)> =
        vec![(a.clone(), cell.a.clone()), (b.clone(), cell.b.clone())];
    let request = json!({ "paths": [a.display().to_string(), b.display().to_string()] });
    let response = oracle.request(&request.to_string());
    // A request the oracle refuses (a file FCS cannot read) is no answer
    // about the cell, and is counted, not graded.
    if !serde_json::from_str::<serde_json::Value>(&response)
        .is_ok_and(|value| value.get("Files").is_some())
    {
        // The oracle refuses a file whose text may hold a line directive, and
        // says so. Without FCS, the handler is still asked, and held to the
        // rule alone: where the name is written again in either file, in any
        // way, it refuses; where it is not, no use can be listed, so it gives
        // `[]` or refuses. Any other refusal of the oracle is not graded.
        let loads = response.contains("#load");
        if loads || response.contains("line directive") {
            let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
            let a_uri = Uri::from_file_path(&a).unwrap();
            state.docs.insert(a_uri.clone(), cell.a.clone());
            state
                .docs
                .insert(Uri::from_file_path(&b).unwrap(), cell.b.clone());
            let binder = cell.a.find("limit").expect("the declaration");
            let answer = references::handle(&mut state, params(&a_uri, &cell.a, binder));
            let written_again = cell.b.contains("limit") || cell.a.matches("limit").count() > 1;
            match &answer {
                Ok(locations) if locations.is_empty() && written_again => {
                    tally.wrong.push(format!(
                        "`[]` where the oracle refuses the file and the name is written \
                         again: {}",
                        cell.name
                    ));
                }
                Ok(locations) if !locations.is_empty() && !written_again => {
                    tally.wrong.push(format!(
                        "a list {locations:?} where the name is written once: {}",
                        cell.name
                    ));
                }
                _ => {}
            }
            if loads {
                tally.loads += 1;
            } else {
                tally.line_directives += 1;
            }
            return true;
        }
        tally.unchecked.push(format!("{}: {response}", cell.name));
        return false;
    }
    let fcs = parse_fcs_uses_project(&response, &sources);

    // FCS's uses of the binder `limit`, by file name and byte range.
    let word = if cell.name.starts_with("union case Limit") {
        "Limit"
    } else if cell.name.starts_with("overlapping name BB") {
        "BB"
    } else {
        "limit"
    };
    let binder = cell
        .a
        .match_indices(word)
        .map(|(at, _)| at)
        .nth(cell.nth)
        .unwrap_or_else(|| panic!("{}: no binder {}", cell.name, cell.nth));
    let fcs_uses: BTreeSet<(PathBuf, usize, usize)> = fcs
        .iter()
        .flat_map(|file| {
            file.uses
                .iter()
                .filter(|u| {
                    !u.is_from_definition
                        && !u.is_compiler_generated
                        && u.decl.as_ref().is_some_and(|d| {
                            d.file.file_name() == a.file_name()
                                && (d.start, d.end) == (binder, binder + word.len())
                        })
                })
                .map(|u| {
                    (
                        PathBuf::from(file.path.file_name().unwrap()),
                        u.start,
                        u.end,
                    )
                })
        })
        .collect();

    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    state.docs.insert(a_uri.clone(), cell.a.clone());
    state.docs.insert(b_uri.clone(), cell.b.clone());
    let answer = references::handle(&mut state, params(&a_uri, &cell.a, binder));
    let describe = || {
        format!(
            "{}\n{}:\n{}\nB.fs:\n{}",
            cell.name, cell.a_name, cell.a, cell.b
        )
    };
    match &answer {
        Ok(locations) if locations.is_empty() => {
            tally.empty += 1;
            if !fcs_uses.is_empty() {
                tally.wrong.push(format!(
                    "`[]`, where FCS reports {fcs_uses:?}: {}",
                    describe()
                ));
            }
        }
        Ok(locations) => {
            let files = [(&a_uri, cell.a.as_str()), (&b_uri, cell.b.as_str())];
            let names = [cell.a_name, "B.fs"];
            let listed: BTreeSet<(PathBuf, usize, usize)> = locations
                .iter()
                .filter_map(|l| match crate::common::located(&files, l) {
                    Ok((file, start, end)) => Some((PathBuf::from(names[file]), start, end)),
                    Err(why) => {
                        tally.wrong.push(format!("{why}: {}", describe()));
                        None
                    }
                })
                .collect();
            // A program FCS rejects is graded only by the clause above: what
            // its recovery reports is no answer about the program.
            let clean = fcs.iter().all(|file| file.errors.is_empty());
            if clean && !listed.is_subset(&fcs_uses) {
                if KNOWN_WRONG_LISTS.contains(&cell.name.as_str()) {
                    tally.wrong_lists.push(cell.name.clone());
                } else {
                    tally.wrong.push(format!(
                        "listed {listed:?}, FCS reports {fcs_uses:?}: {}",
                        describe()
                    ));
                }
            }
        }
        Err(reason) => {
            if !fcs_uses.is_empty() {
                tally.refused_over_a_use += 1;
            }
            if matches!(reason, UsesUnknown::NoText) {
                tally
                    .wrong
                    .push(format!("the buffer was not served: {}", describe()));
            }
        }
    }
    true
}

/// The cells whose list from the module value `limit` holds an indexer's
/// label, which the resolver records as the module value and FCS as the
/// indexer's parameter (#2169, which this test does not fix). Pinned
/// exactly, so a fix fails here until it is removed.
const KNOWN_WRONG_LISTS: &[&str] = &[
    "indexed setter, asked from the module value",
    "indexer, asked from the module value",
    "indexer, dotted, asked from the module value",
];

/// The command that regenerates the census's manifest.
const REGENERATE: &str =
    "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all references_empty_answer_damage::";

/// [`DAMAGE`] crossed with [`USES`] and the places, and then every hostile
/// source mutation (`hostile::source`, the `references_empty_answer_source`
/// census) of a file declaring a `private` value and using it: a mutation is drawn
/// only where it changes the file and leaves UTF-8 text, which a client can
/// send.
#[test]
fn an_empty_list_is_given_only_where_fcs_reports_no_use() {
    let mut oracle = fcs_dump_batch_child("uses-project-batch");
    let mut tally = Tally::default();
    let cells = cells();
    for cell in &cells {
        assert!(
            check(&mut oracle, cell, &mut tally),
            "the oracle refused {}",
            cell.name
        );
    }
    // A source the oracle refuses for a line directive is held to the rule
    // without FCS ([`check`]), so it is graded too.
    let census = coverage::open(file!(), "references_empty_answer_source", &[]);
    let base = "module A\nlet private limit = 2\nlet a = limit\n";
    census.reached(&BTreeSet::new(), "graded");
    let mut drawn = 0usize;
    for entry in source::alphabet().entries() {
        if !entry.value.varies(base) {
            continue;
        }
        let Ok(a) = String::from_utf8(entry.value.apply(base)) else {
            continue;
        };
        let cell = Cell {
            name: format!("{:?} ({})", entry.value, entry.why),
            a_name: "A.fs",
            a,
            b: "module B\n".to_string(),
            nth: 0,
        };
        if check(&mut oracle, &cell, &mut tally) {
            census.reached(&BTreeSet::from([entry.dimension]), "graded");
            drawn += 1;
        }
    }
    eprintln!(
        "{} cells and {drawn} hostile sources: {} empty lists, {} refused where FCS reports a use, \
         {} with a misplaced `#line` and {} loading code held to the server alone",
        cells.len(),
        tally.empty,
        tally.refused_over_a_use,
        tally.line_directives,
        tally.loads
    );
    assert!(
        tally.line_directives > 0,
        "the grid reaches a misplaced `#line`"
    );
    assert!(tally.loads > 0, "the grid reaches a script that loads code");
    assert!(
        tally.unchecked.is_empty(),
        "the oracle refused: {:#?}",
        tally.unchecked
    );
    assert!(
        tally.wrong.is_empty(),
        "{} answers disagree with FCS:\n{}",
        tally.wrong.len(),
        tally.wrong.join("\n\n")
    );
    tally.wrong_lists.sort();
    assert_eq!(
        tally.wrong_lists, KNOWN_WRONG_LISTS,
        "the lists FCS contradicts moved (#2169)"
    );
    assert!(tally.empty > 0, "the grid reaches an empty list");
    assert!(
        tally.refused_over_a_use > 0,
        "the grid reaches a use the search cannot settle"
    );
    census.finish(REGENERATE);
}
