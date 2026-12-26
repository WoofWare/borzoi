//! An empty references list is never given where FCS reports a use, over
//! generated damage to the source.
//!
//! An empty list asked without the declaration says the target has no uses,
//! so it may be given only where every place that could hold a use was
//! searched. Damaged source is where a search by spelling goes blind: parser
//! recovery can drain the rest of a file into one `ERROR` token, a lexer
//! error can swallow text, and an interpolated string holds code inside a
//! string's fragments. FCS still reports the uses it can read there.
//!
//! The grid: a two-file project, `A.fs` declaring `limit` and `B.fs` opening
//! `A`, crossed with
//!
//! - the damage ([`DAMAGE`]): deep nesting, unclosed and stray delimiters,
//!   unterminated strings and comments, unknown characters, an offside
//!   undentation, an incomplete `match`, an unclosed attribute, an inactive
//!   `#if` branch;
//! - where it sits: before the use in `B.fs`, after it, or in `A.fs` after
//!   the declaration;
//! - the use ([`USES`]): none, a bare use, a qualified one, one in an
//!   interpolated string's fill, one in a tuple, a list and a parenthesised
//!   expression.
//!
//! Then the use in `B.fs` with what stands right against the name on each
//! side ([`LEFT`], [`RIGHT`]): a character literal, a string, a number, a
//! closing or opening delimiter, a comment, a backtick name, an operator, a
//! unit of measure and a letter outside ASCII, crossed, and the program
//! `printfn "%c%d" 'a'limit`, which FCS accepts. Where a name ends in raw
//! text is what these put in doubt.
//!
//! For each cell, the answer from `limit`'s binder without the declaration
//! is held to FCS's uses of it (`uses-project`):
//!
//! - an empty list only where FCS reports no use;
//! - a list only of uses FCS reports, where FCS accepts the program (what
//!   its recovery reports of a program it rejects is no answer about it).
//!
//! The test also asserts that the grid reaches an empty list (so the
//! property is not met by refusing everything), and a cell where FCS reports
//! a use the list cannot hold (so it is not met by listing everything).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::position::{offset_to_position, position_to_offset};
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::BatchChild;
use borzoi_oracle_harness::hostile::{Dimension, coverage, source};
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

/// What stands right after `limit` in a use.
const RIGHT: &[&str] = &[
    "", " ", "'a'", "\"s\"", "1", "(", "[", "{", "(* c *)", "``x``", "+", "<m>", "é", ".",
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
}

fn cells() -> Vec<Cell> {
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
                });
            }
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
                });
            }
        }
        cells.push(Cell {
            name: format!("{a_name}, a character literal against a use FCS accepts"),
            a_name,
            a: a.to_string(),
            b: format!("module B\nopen {module}\nlet r = printfn \"%c%d\" 'a'limit\n"),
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
    empty: usize,
    refused_over_a_use: usize,
    unchecked: Vec<String>,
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
        tally.unchecked.push(format!("{}: {response}", cell.name));
        return false;
    }
    let fcs = parse_fcs_uses_project(&response, &sources);

    // FCS's uses of the binder `limit`, by file name and byte range.
    let binder = cell.a.find("limit").unwrap();
    let fcs_uses: BTreeSet<(PathBuf, usize, usize)> = fcs
        .iter()
        .flat_map(|file| {
            file.uses
                .iter()
                .filter(|u| {
                    !u.is_from_definition
                        && u.decl.as_ref().is_some_and(|d| {
                            d.file.file_name() == a.file_name() && d.start == binder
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
    state.docs.insert(a_uri.clone(), cell.a.clone());
    state
        .docs
        .insert(Uri::from_file_path(&b).unwrap(), cell.b.clone());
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
            let listed: BTreeSet<(PathBuf, usize, usize)> = locations
                .iter()
                .map(|l| {
                    let path = l.uri.to_file_path().unwrap();
                    let name = PathBuf::from(path.file_name().unwrap());
                    let text = if name == Path::new(cell.a_name) {
                        &cell.a
                    } else {
                        &cell.b
                    };
                    (
                        name,
                        position_to_offset(text, l.range.start),
                        position_to_offset(text, l.range.end),
                    )
                })
                .collect();
            // A program FCS rejects is graded only by the clause above: what
            // its recovery reports is no answer about the program.
            let clean = fcs.iter().all(|file| file.errors.is_empty());
            if clean && !listed.is_subset(&fcs_uses) {
                tally.wrong.push(format!(
                    "listed {listed:?}, FCS reports {fcs_uses:?}: {}",
                    describe()
                ));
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

/// The command that regenerates the census's manifest.
const REGENERATE: &str =
    "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all references_empty_answer_damage::";

/// [`DAMAGE`] crossed with [`USES`] and the places, and then every hostile
/// source mutation (`hostile::source`, the `references_empty_answer_source`
/// census) of `B.fs` holding a bare use, and of `A.fs`: a mutation is drawn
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
    let census = coverage::open(
        file!(),
        "references_empty_answer_source",
        &[(
            Dimension::LineDirective,
            "the oracle's project check refuses a file that may hold a line directive, \
             which moves the ranges it reports away from the text",
        )],
    );
    let a = "module A\nlet limit = 2\n";
    let b = "module B\nopen A\nlet a = limit\n";
    census.reached(&BTreeSet::new(), "graded");
    let mut drawn = 0usize;
    for entry in source::alphabet().entries() {
        for in_declaring_file in [false, true] {
            let base = if in_declaring_file { a } else { b };
            if !entry.value.varies(base) {
                continue;
            }
            let Ok(mutated) = String::from_utf8(entry.value.apply(base)) else {
                continue;
            };
            let (a, b) = if in_declaring_file {
                (mutated, b.to_string())
            } else {
                (a.to_string(), mutated)
            };
            let cell = Cell {
                name: format!("{:?} ({})", entry.value, entry.why),
                a_name: "A.fs",
                a,
                b,
            };
            if check(&mut oracle, &cell, &mut tally) {
                census.reached(&BTreeSet::from([entry.dimension]), "graded");
                drawn += 1;
            }
        }
    }
    eprintln!(
        "{} cells and {drawn} hostile sources: {} empty lists, {} refused where FCS reports a use",
        cells.len(),
        tally.empty,
        tally.refused_over_a_use
    );
    assert!(
        tally
            .unchecked
            .iter()
            .all(|refusal| refusal.contains("line directive")),
        "the oracle refused: {:#?}",
        tally.unchecked
    );
    assert!(
        tally.wrong.is_empty(),
        "{} answers disagree with FCS:\n{}",
        tally.wrong.len(),
        tally.wrong.join("\n\n")
    );
    assert!(tally.empty > 0, "the grid reaches an empty list");
    assert!(
        tally.refused_over_a_use > 0,
        "the grid reaches a use the search cannot settle"
    );
    census.finish(REGENERATE);
}
