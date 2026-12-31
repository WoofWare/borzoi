//! Differential test (`parser::parse` against FCS): numbers among a `#`
//! directive's arguments (#2152).
//!
//! F#'s grammar takes only an `INT32` there (`hashDirectiveArg` in
//! `pars.fsy`): a decimal, hexadecimal, octal or binary integer, with no
//! suffix or with `l`. Any other number is a syntax error (FS0010) over the
//! number. We report an error over the same number. Where F# accepts a
//! directive, we must read it exactly as F# does. Where F# rejects one, we
//! don't match what F# keeps after the error (it drops the rest of the
//! directive, and the next declaration with it), so those cells are listed in
//! a manifest, with every way each one differs.

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use tempfile::NamedTempFile;

use crate::common::{
    catch_unwind_silent, fcs_all_diagnostics, fcs_ast_batch_at, fcs_parse_had_errors,
    normalised_ast, par_map,
};

/// A literal of every numeric kind, with ASCII digits: integers with each
/// suffix, each radix, floats of each form and suffix, decimals, big
/// integers, and an integer glued to `..`.
const LITERALS: &[&str] = &[
    "1",
    "11",
    "1_1",
    "1y",
    "1uy",
    "1s",
    "1us",
    "1l",
    "1u",
    "1ul",
    "1n",
    "1un",
    "1L",
    "1UL",
    "1uL",
    "1.0",
    "1.",
    "1e5",
    "1.0e5",
    "1f",
    "1F",
    "1.0f",
    "1m",
    "1M",
    "1.0m",
    "1I",
    "1N",
    "1Z",
    "1Q",
    "1R",
    "1G",
    "0x1",
    "0x1F",
    "0x1l",
    "0x1L",
    "0x1uy",
    "0x1lf",
    "0x1LF",
    "0o7",
    "0b1",
    "1x",
    "1..",
    "2147483648",
    "+2147483648",
    "2147483648l",
    "+2147483648l",
    "2_147_483_648l",
    "2147483648..",
];

/// Directives that F# accepts, with the arguments it accepts.
const VALID_DIRECTIVES: &[&str] = &[
    "#nowarn \"40\"",
    "#nowarn 40",
    "#nowarn 40l",
    "#nowarn 0x28",
    "#nowarn FS0040",
    "#nowarn \"40\" \"64\"",
    "#nowarn 40 64",
    "#warnon \"3370\"",
    "#warnon 3370",
    "#line 10",
    "#line 10 \"a.fs\"",
    "# 10 \"a.fs\"",
    "#r \"System.dll\"",
    "#r @\"System.dll\"",
    "#r \"\"\"System.dll\"\"\"",
    "#load \"a.fsx\"",
    "#load \"a.fsx\" \"b.fsx\"",
    "#time",
    "#time \"on\"",
    "#time on",
    "#I \"lib\"",
    "#I __SOURCE_DIRECTORY__",
    "#help",
    "#help \"List.map\"",
    "#foo 1l",
    "#foo 0b1",
];

/// A number out of its type's range, of each kind. F#'s lexer reports each
/// one, wherever it is, except a signed integer one more than its type's
/// largest value (`128y`, `2147483648`): it reads that as the type's minimum,
/// and its parser reports it, except in a directive.
const TOO_LARGE: &[&str] = &[
    "128y",
    "+128y",
    "0128y",
    "129y",
    "1000y",
    "256uy",
    "0x100uy",
    "32768s",
    "32769s",
    "65536us",
    "2147483649",
    "2147483649l",
    "0x1FFFFFFFF",
    "0x1FFFFFFFFl",
    "3000000000..",
    "4294967296u",
    "4294967296ul",
    "9223372036854775808L",
    "+9223372036854775808L",
    "9223372036854775809L",
    "0x1FFFFFFFFFFFFFFFFL",
    "18446744073709551616UL",
    "9223372036854775808n",
    "9223372036854775809n",
    "18446744073709551616un",
    "0x1FFFFFFFFlf",
    "0x1FFFFFFFFFFFFFFFFLF",
];

/// Where a number stands among a directive's arguments: alone, twice, where
/// the name should be, after a line number, and before `..`.
const SHAPES: &[&str] = &[
    "#foo N\nlet x = 0\n",
    "#foo N N\nlet x = 0\n",
    "#N\nlet x = 0\n",
    "# N\nlet x = 0\n",
    "# 1 N\nlet x = 0\n",
    "#foo N..\nlet x = 0\n",
    "#foo N \"hi\"\nlet x = 0\n",
    "#foo \"hi\" N\nlet x = 0\n",
    "#foo N ; let y = 1\n",
    "#foo N ;; let y = 1\n",
];

/// Cells that F# rejects and we accept, for a reason outside this test. F#
/// reads `#N` and `# N` as a `#line` directive when `N` is only digits, and
/// reports a line number that doesn't fit an `int32`. We read the number as 0
/// and report nothing (`parse_line_number` in `directives/line.rs`).
const KNOWN_VERDICT_GAPS: &[&str] = &[
    "# 2147483648\nlet x = 0\n",
    "# 2147483649\nlet x = 0\n",
    "#2147483648\nlet x = 0\n",
    "#2147483649\nlet x = 0\n",
];

/// `source` in a temporary `.fs` file whose name is a valid module name.
fn temp_source(source: &str) -> NamedTempFile {
    let mut tmp = tempfile::Builder::new()
        .prefix("Directive")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    tmp
}

fn parse_at(source: &str, lang: LanguageVersion) -> Parse {
    let symbols = HashSet::new();
    parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &symbols,
            lang,
        },
    )
}

/// Our diagnostics and F#'s, as (span, severity), sorted.
#[expect(clippy::type_complexity, reason = "two lists of the same pairs")]
fn diagnostic_lists(
    source: &str,
    json: &str,
    parse: &Parse,
) -> (Vec<(Range<usize>, String)>, Vec<(Range<usize>, String)>) {
    let mut fcs: Vec<(Range<usize>, String)> = fcs_all_diagnostics(json, source)
        .into_iter()
        .map(|(span, _, severity)| (span, severity))
        .collect();
    let mut ours: Vec<(Range<usize>, String)> = parse
        .errors
        .iter()
        .map(|e| (e.span.clone(), "Error".to_string()))
        .chain(
            parse
                .warnings
                .iter()
                .map(|w| (w.span.clone(), "Warning".to_string())),
        )
        .collect();
    for d in [&mut fcs, &mut ours] {
        d.sort_by(|a, b| (a.0.start, a.0.end, &a.1).cmp(&(b.0.start, b.0.end, &b.1)));
    }
    (ours, fcs)
}

/// Every way our reading of `source` differs from F#'s, each with what both
/// sides gave: the verdict, the diagnostics (span and severity), the
/// declarations kept, and the tree (as a hash of each side's normalised
/// tree), and whether F# rejects `source`. The list is empty if we agree.
/// Each part is compared on its own, so one known difference can't hide
/// another.
fn differences(source: &str) -> (bool, Vec<String>) {
    use crate::common::recovery::{fcs_units, our_units};
    let tmp = temp_source(source);
    let json = fcs_ast_batch_at(tmp.path(), "preview");
    let parse = parse_at(source, LanguageVersion::Preview);
    let mut out = Vec::new();
    let verdict = |rejects: bool| if rejects { "rejects" } else { "accepts" };
    let fcs_rejects = fcs_parse_had_errors(&json);
    let (ours, fcs) = (!parse.errors.is_empty(), fcs_rejects);
    if ours != fcs {
        out.push(format!(
            "verdict: we {}, F# {}",
            verdict(ours),
            verdict(fcs)
        ));
    }
    let show = |d: &[(Range<usize>, String)]| {
        d.iter()
            .map(|(span, severity)| format!("{}..{} {severity}", span.start, span.end))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (ours, fcs) = diagnostic_lists(source, &json, &parse);
    if ours != fcs {
        out.push(format!(
            "diagnostics: we [{}], F# [{}]",
            show(&ours),
            show(&fcs)
        ));
    }
    let keys = |units: Vec<crate::common::recovery::Unit>| {
        let mut keys: Vec<String> = units.iter().map(|u| u.key.to_string()).collect();
        keys.sort();
        keys.join(" ")
    };
    let (ours, fcs) = (keys(our_units(&parse)), keys(fcs_units(&json, source)));
    if ours != fcs {
        out.push(format!("declarations: we [{ours}], F# [{fcs}]"));
    }
    // FNV-1a, so that the hash is the same on every run and every machine.
    let hash = |tree: &str| {
        tree.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    let fcs = format!(
        "{:016x}",
        hash(&format!("{:?}", normalised_ast::normalise_fcs_dump(&json)))
    );
    let ours = catch_unwind_silent(|| normalised_ast::normalise_parse(&parse))
        .map_or("unnormalisable".to_string(), |tree| {
            format!("{:016x}", hash(&format!("{tree:?}")))
        });
    if ours != fcs {
        out.push(format!("tree: we {ours}, F# {fcs}"));
    }
    (fcs_rejects, out)
}

/// Put a number of every kind ([`LITERALS`] and [`TOO_LARGE`]) among a
/// directive's arguments ([`SHAPES`]), and compare with F#. Where F# accepts
/// the file, we must read it exactly as F# does. Where F# rejects a number, we
/// must reject it too, with an error over the same number, and keep each range
/// error. Every cell that F# rejects and that still differs from F# in some
/// way is listed in `tests/manifests/directive_number_grid.txt`, with every way
/// it differs, so that any change to it moves the line. We don't match what F#
/// keeps after the error, so those cells differ in their declarations and tree.
/// The cells in [`KNOWN_VERDICT_GAPS`] are listed there too.
#[test]
fn directive_numbers_read_as_fcs_reads_them() {
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    let cells: Vec<String> = LITERALS
        .iter()
        .chain(TOO_LARGE)
        .flat_map(|lit| SHAPES.iter().map(move |shape| shape.replace('N', lit)))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let graded = par_map(cells.len(), |i| differences(&cells[i]));
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for (source, (fcs_rejects, differs)) in cells.iter().zip(graded) {
        if differs.is_empty() {
            continue;
        }
        let known = KNOWN_VERDICT_GAPS.contains(&source.as_str());
        if !known && (!fcs_rejects || differs.iter().any(|d| d.starts_with("verdict:"))) {
            failures.push(format!("{source:?}: {}", differs.join(" | ")));
        } else {
            lines.push(format!("{source:?} | {}", differs.join(" | ")));
        }
    }
    let actual = Manifest::from_entries(lines).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "directive_number_grid",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_directive_numbers::directive_numbers_read_as_fcs_reads_them"
        ),
    );
    assert!(
        failures.is_empty(),
        "{} cells are accepted by F# and read differently by us, or accepted by one of us \
         and rejected by the other:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}

/// A number of every kind on the line after a directive that F# accepts, then
/// a declaration, both indented or neither. F#'s lexer reads some directives
/// itself (`#light "on"`, `#nowarn`, `#line`, `#if`), and the number after
/// one of them is ordinary code. After any other directive, an indented number
/// is one of its arguments.
///
/// We read the `#light` and `#indent` forms that F#'s lexer reads as
/// directives, and our layout rules see them, so some cells after them still
/// differ from F#. Every cell that F# accepts and that we read differently, or
/// that one of us accepts and the other rejects, is listed in
/// `tests/manifests/directive_number_after_directive.txt`, with every way it
/// differs.
#[test]
fn numbers_after_a_valid_directive_read_as_fcs_reads_them() {
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    let directives = VALID_DIRECTIVES.iter().chain(&[
        "#light",
        "#light \"on\"",
        "#light\t\"on\"",
        "#indent \"on\"",
        "#: foo",
        "#if FOO\n#endif",
        "#if FOO\n#else\n#endif",
    ]);
    let cells: Vec<String> = directives
        .flat_map(|d| {
            LITERALS.iter().chain(TOO_LARGE).flat_map(move |lit| {
                ["  ", ""].map(|indent| format!("{d}\n{indent}{lit}\n{indent}let y = 1\n"))
            })
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let graded = par_map(cells.len(), |i| differences(&cells[i]));
    let lines: Vec<String> = cells
        .iter()
        .zip(graded)
        .filter(|(_, (fcs_rejects, differs))| {
            differs
                .iter()
                .any(|d| !fcs_rejects || d.starts_with("verdict:"))
        })
        .map(|(source, (_, differs))| format!("{source:?} | {}", differs.join(" | ")))
        .collect();
    let actual = Manifest::from_entries(lines).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "directive_number_after_directive",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_directive_numbers::numbers_after_a_valid_directive_read_as_fcs_reads_them"
        ),
    );
}

/// Directives that F# accepts, with the arguments it accepts, give the same
/// diagnostics from us as from F# (by span and severity), at every language
/// version we support. Most give none. A dotted path as an argument
/// (`#help List.map`) is left out: we don't read one yet, and report errors
/// where F# reports none.
#[test]
fn valid_directives_stay_clean_at_every_version() {
    const VERSIONS: &[(LanguageVersion, &str)] = &[
        (LanguageVersion::V4_6, "4.6"),
        (LanguageVersion::V4_7, "4.7"),
        (LanguageVersion::V5_0, "5.0"),
        (LanguageVersion::V6_0, "6.0"),
        (LanguageVersion::V7_0, "7.0"),
        (LanguageVersion::V8_0, "8.0"),
        (LanguageVersion::V9_0, "9.0"),
        (LanguageVersion::V10_0, "10.0"),
        (LanguageVersion::V11_0, "11.0"),
        (LanguageVersion::Preview, "preview"),
    ];
    let cells: Vec<(String, LanguageVersion, &str)> = VALID_DIRECTIVES
        .iter()
        .flat_map(|d| {
            VERSIONS
                .iter()
                .map(move |&(lang, text)| (format!("{d}\nlet x = 0\n"), lang, text))
        })
        .collect();
    let graded = par_map(cells.len(), |i| {
        let (source, lang, lang_text) = &cells[i];
        let tmp = temp_source(source);
        let json = fcs_ast_batch_at(tmp.path(), lang_text);
        let parse = parse_at(source, *lang);
        let (ours, fcs) = diagnostic_lists(source, &json, &parse);
        (ours != fcs).then(|| format!("{source:?} at {lang_text}: we {ours:?}, F# {fcs:?}"))
    });
    let failures: Vec<String> = graded.into_iter().flatten().collect();
    assert!(
        failures.is_empty(),
        "{} directives that F# accepts get other diagnostics from us:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}
