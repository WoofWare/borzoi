//! FCS's parser tables, checked in at `src/parser/fsyacc/tables.rs`
//! (`borzoi_cst::parser::fsyacc::tables`, the `fsyacc-reference` feature).
//!
//! * [`checked_in_tables_are_fcs_s`]: every array and scalar is the one
//!   inside the FSharp.Compiler.Service the differentials run against, read
//!   by `fcs-dump parser-tables`, and so is the package's version. With
//!   `BORZOI_REGENERATE_FSYACC_TABLES=1` it rewrites the file instead.
//! * [`productions_are_pars_fsy_s`]: with no .NET, each production's length
//!   and left-hand side are the ones pars.fsy (`$BORZOI_CORPUS`) writes. When
//!   regenerating, that is asked of the new tables, before they are written.

// FCS's parser tables (`parser::fsyacc`) are behind the test-only
// `fsyacc-reference` feature, which this crate's tests turn on. A revision
// that predates them has no such feature, so `tools/cst-grid-base.sh`, which
// compiles these tests against an older parser, compiles this group empty.
#![cfg(feature = "fsyacc-reference")]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use borzoi_cst::parser::fsyacc::tables;
use borzoi_oracle_harness::BoundedCommand;

use crate::common::fcs_dump_command;

const REGENERATE: &str = "BORZOI_REGENERATE_FSYACC_TABLES=1 nix develop -c cargo test -p borzoi-cst --test all fsyacc_tables::";

/// The scalars, in the order `fcs-dump parser-tables` writes them, each with
/// the checked-in constant's name.
const SCALARS: &[(&str, &str)] = &[
    ("numTerminals", "NUM_TERMINALS"),
    ("endOfInputTag", "END_OF_INPUT_TAG"),
    ("tagOfErrorTerminal", "TAG_OF_ERROR_TERMINAL"),
    (
        "implementationFileStartState",
        "IMPLEMENTATION_FILE_START_STATE",
    ),
];

/// The arrays, likewise.
const ARRAYS: &[(&str, &str)] = &[
    ("actionTableElements", "ACTION_TABLE_ELEMENTS"),
    ("actionTableRowOffsets", "ACTION_TABLE_ROW_OFFSETS"),
    ("gotos", "GOTOS"),
    ("sparseGotoTableRowOffsets", "SPARSE_GOTO_TABLE_ROW_OFFSETS"),
    ("immediateActions", "IMMEDIATE_ACTIONS"),
    ("reductionSymbolCounts", "REDUCTION_SYMBOL_COUNTS"),
    (
        "productionToNonTerminalTable",
        "PRODUCTION_TO_NON_TERMINAL_TABLE",
    ),
    (
        "stateToProdIdxsTableElements",
        "STATE_TO_PROD_IDXS_TABLE_ELEMENTS",
    ),
    (
        "stateToProdIdxsTableRowOffsets",
        "STATE_TO_PROD_IDXS_TABLE_ROW_OFFSETS",
    ),
];

/// One copy of the tables: FCS's, or the checked-in one.
#[derive(Debug, PartialEq, Eq)]
struct Tables {
    version: String,
    scalars: BTreeMap<String, usize>,
    arrays: BTreeMap<String, Vec<u16>>,
    terminals: Vec<String>,
    nonterminals: Vec<String>,
}

/// `fcs-dump parser-tables`'s output, read strictly: every line known, every
/// scalar and array present once.
fn parse_dump(text: &str) -> Tables {
    let mut version = None;
    let mut scalars = BTreeMap::new();
    let mut arrays = BTreeMap::new();
    let mut terminals = None;
    let mut nonterminals = None;
    for line in text.lines() {
        let mut words = line.split(' ');
        match (words.next(), words.next()) {
            (Some("version"), Some(v)) => {
                assert!(version.replace(v.to_string()).is_none(), "two versions");
            }
            (Some("scalar"), Some(name)) => {
                let value: usize = words
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| panic!("scalar {name} has no value: {line}"));
                assert!(
                    scalars.insert(name.to_string(), value).is_none(),
                    "two {name}"
                );
            }
            (Some("array"), Some(name)) => {
                let values: Vec<u16> = words
                    .map(|v| {
                        v.parse()
                            .unwrap_or_else(|_| panic!("{name}: {v} is not a u16"))
                    })
                    .collect();
                assert!(
                    arrays.insert(name.to_string(), values).is_none(),
                    "two {name}"
                );
            }
            (Some("names"), Some(which)) => {
                let (prefix, slot) = match which {
                    "terminals" => ("TOKEN_", &mut terminals),
                    "nonterminals" => ("NONTERM_", &mut nonterminals),
                    _ => panic!("unknown names line: {line}"),
                };
                let names: Vec<String> = words
                    .map(|w| w.strip_prefix(prefix).unwrap_or(w).to_string())
                    .collect();
                assert!(slot.replace(names).is_none(), "two {which}");
            }
            _ => panic!("unknown fcs-dump parser-tables line: {line}"),
        }
    }
    let tables = Tables {
        version: version.expect("a version line"),
        scalars,
        arrays,
        terminals: terminals.expect("a terminals line"),
        nonterminals: nonterminals.expect("a nonterminals line"),
    };
    let names =
        |items: &[(&str, &str)]| items.iter().map(|(n, _)| n.to_string()).collect::<Vec<_>>();
    assert_eq!(tables.scalars.keys().cloned().collect::<Vec<_>>(), {
        let mut n = names(SCALARS);
        n.sort();
        n
    });
    assert_eq!(tables.arrays.keys().cloned().collect::<Vec<_>>(), {
        let mut n = names(ARRAYS);
        n.sort();
        n
    });
    tables
}

/// The checked-in tables, in the same shape.
fn checked_in() -> Tables {
    let scalar_values = [
        tables::NUM_TERMINALS,
        tables::END_OF_INPUT_TAG,
        tables::TAG_OF_ERROR_TERMINAL,
        tables::IMPLEMENTATION_FILE_START_STATE,
    ];
    let array_values: [&[u16]; 9] = [
        tables::ACTION_TABLE_ELEMENTS,
        tables::ACTION_TABLE_ROW_OFFSETS,
        tables::GOTOS,
        tables::SPARSE_GOTO_TABLE_ROW_OFFSETS,
        tables::IMMEDIATE_ACTIONS,
        tables::REDUCTION_SYMBOL_COUNTS,
        tables::PRODUCTION_TO_NON_TERMINAL_TABLE,
        tables::STATE_TO_PROD_IDXS_TABLE_ELEMENTS,
        tables::STATE_TO_PROD_IDXS_TABLE_ROW_OFFSETS,
    ];
    Tables {
        version: tables::FCS_VERSION.to_string(),
        scalars: SCALARS
            .iter()
            .zip(scalar_values)
            .map(|((name, _), v)| (name.to_string(), v))
            .collect(),
        arrays: ARRAYS
            .iter()
            .zip(array_values)
            .map(|((name, _), v)| (name.to_string(), v.to_vec()))
            .collect(),
        terminals: tables::TERMINALS.iter().map(|s| s.to_string()).collect(),
        nonterminals: tables::NONTERMINALS.iter().map(|s| s.to_string()).collect(),
    }
}

/// The text of `src/parser/fsyacc/tables.rs` for `t`.
fn render(t: &Tables) -> String {
    let mut out = String::new();
    out.push_str(
        "//! FCS's parser tables (FsYacc's output for pars.fsy), as\n\
         //! FSharp.Compiler.Service holds them. Generated by\n\
         //! `tests/all/fsyacc_tables.rs` from `fcs-dump parser-tables`; do not\n\
         //! edit. Regenerate with:\n",
    );
    writeln!(out, "//!\n//! ```text\n//! {REGENERATE}\n//! ```\n").unwrap();
    out.push_str("/// The FSharp.Compiler.Service these tables were read from.\n");
    writeln!(out, "pub const FCS_VERSION: &str = {:?};\n", t.version).unwrap();
    for (dump_name, name) in SCALARS {
        writeln!(out, "/// FsYacc's `{dump_name}`.").unwrap();
        writeln!(
            out,
            "pub const {name}: usize = {};\n",
            t.scalars[*dump_name]
        )
        .unwrap();
    }
    for (dump_name, name) in ARRAYS {
        writeln!(out, "/// FsYacc's `_fsyacc_{dump_name}`.").unwrap();
        writeln!(out, "pub static {name}: &[u16] = &[").unwrap();
        for chunk in t.arrays[*dump_name].chunks(20) {
            let line: Vec<String> = chunk.iter().map(u16::to_string).collect();
            writeln!(out, "    {},", line.join(", ")).unwrap();
        }
        out.push_str("];\n\n");
    }
    out.push_str(
        "/// Each terminal's name by its tag: pars.fsy's tokens, `error`, `<none>`\n\
         /// for FsYacc's dummy lookahead, which no action row keys on, and\n\
         /// `end_of_input`.\n",
    );
    out.push_str("pub static TERMINALS: &[&str] = &[\n");
    for name in &t.terminals {
        writeln!(out, "    {name:?},").unwrap();
    }
    out.push_str("];\n\n");
    out.push_str(
        "/// Each nonterminal's name by its index: FsYacc's start symbols\n\
         /// (`_start…`), then pars.fsy's.\n",
    );
    out.push_str("pub static NONTERMINALS: &[&str] = &[\n");
    for name in &t.nonterminals {
        writeln!(out, "    {name:?},").unwrap();
    }
    out.push_str("];\n");
    out
}

fn tables_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/parser/fsyacc/tables.rs")
}

#[test]
fn checked_in_tables_are_fcs_s() {
    let out =
        BoundedCommand::new(fcs_dump_command("parser-tables")).run_ok("fcs-dump parser-tables");
    let fcs = parse_dump(&String::from_utf8(out.stdout).expect("fcs-dump stdout is UTF-8"));
    if std::env::var_os("BORZOI_REGENERATE_FSYACC_TABLES").is_some() {
        // The copy compiled into this binary is the old one, so the grammar is
        // checked against the tables about to be written.
        assert_productions_are_pars_fsy_s(&fcs);
        std::fs::write(tables_path(), render(&fcs)).expect("write tables.rs");
        return;
    }
    let ours = checked_in();
    assert_eq!(
        ours.version, fcs.version,
        "the checked-in parser tables are FSharp.Compiler.Service {}'s, but fcs-dump runs {}. \
         Regenerate them:\n  {REGENERATE}",
        ours.version, fcs.version
    );
    let mut differences = Vec::new();
    for (name, value) in &fcs.scalars {
        if ours.scalars[name] != *value {
            differences.push(format!(
                "{name}: ours {}, FCS's {value}",
                ours.scalars[name]
            ));
        }
    }
    for (name, value) in &fcs.arrays {
        let mine = &ours.arrays[name];
        if mine != value {
            let first = mine.iter().zip(value).position(|(a, b)| a != b);
            differences.push(format!(
                "{name}: lengths ours {}, FCS's {}; first difference at {first:?}",
                mine.len(),
                value.len()
            ));
        }
    }
    if ours.terminals != fcs.terminals {
        differences.push("the terminals' names".to_string());
    }
    if ours.nonterminals != fcs.nonterminals {
        differences.push("the nonterminals' names".to_string());
    }
    assert!(
        differences.is_empty(),
        "the checked-in parser tables differ from FSharp.Compiler.Service {}'s:\n  {}\n\
         Regenerate them:\n  {REGENERATE}",
        fcs.version,
        differences.join("\n  ")
    );
    // The file is exactly what the generator writes, so a hand edit that
    // keeps the values shows too.
    assert_eq!(
        std::fs::read_to_string(tables_path()).expect("read tables.rs"),
        render(&fcs),
        "tables.rs is not the generator's output. Regenerate it:\n  {REGENERATE}"
    );
}

#[test]
fn productions_are_pars_fsy_s() {
    // Regeneration checks the tables it writes, not the copy compiled in here
    // ([`checked_in_tables_are_fcs_s`]).
    if std::env::var_os("BORZOI_REGENERATE_FSYACC_TABLES").is_none() {
        assert_productions_are_pars_fsy_s(&checked_in());
    }
}

/// Each production of `t` has the length and the left-hand side that pars.fsy
/// writes.
fn assert_productions_are_pars_fsy_s(t: &Tables) {
    let lengths = &t.arrays["reductionSymbolCounts"];
    let left = &t.arrays["productionToNonTerminalTable"];
    let nonterminal = |i: usize| t.nonterminals[usize::from(left[i])].as_str();
    let all = crate::common::pars_fsy::all_productions();
    assert_eq!(
        all.len(),
        lengths.len(),
        "pars.fsy has {} productions, the tables {}",
        all.len(),
        lengths.len()
    );
    let mismatched: Vec<String> = all
        .iter()
        .enumerate()
        .filter(|(i, p)| usize::from(lengths[*i]) != p.rhs.len() || nonterminal(*i) != p.lhs)
        .map(|(i, p)| {
            format!(
                "{i}: pars.fsy {}: {} ({} symbols); tables {} with {}",
                p.lhs,
                p.rhs.join(" "),
                p.rhs.len(),
                nonterminal(i),
                lengths[i]
            )
        })
        .collect();
    assert!(
        mismatched.is_empty(),
        "{} productions differ:\n{}",
        mismatched.len(),
        mismatched.join("\n")
    );
}
