//! Differential test (`parser::parse` against FCS): numbers among a `#`
//! directive's arguments (#2152).
//!
//! F#'s grammar takes only an `INT32` there (`hashDirectiveArg` in
//! `pars.fsy`): a decimal, hexadecimal, octal or binary integer, with no
//! suffix or with `l`. Any other number is a syntax error (FS0010) over the
//! number. We end the directive at such a number and, in an implementation
//! file, report an error over it where it is on the directive's own line and
//! has no error of its own (a value its type can't hold). We don't yet take `1l` or `2147483648` as arguments, or a dotted name, and
//! we don't check what follows the arguments (#2459), so the cells that need
//! those are named below and listed in the manifests.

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
/// the name should be, after a line number, before `..`, and after a keyword
/// the lex filter swallows (`type`).
const SHAPES: &[&str] = &[
    "#foo N\nlet x = 0\n",
    "#foo type N\nlet x = 0\n",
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

/// Numbers that F# reads as an `INT32` argument and we don't: we end the
/// directive before an `l` integer, and we report a range error for the
/// decimal `2147483648` (F#'s lexer reads it as -2147483648, with a mark that
/// only its parser reports, and a directive doesn't). The number then stands as
/// a declaration of its own (#2459). Cells built from these are listed in the
/// manifest however they differ.
const NOT_YET_ARGUMENTS: &[&str] = &[
    "1l",
    "0x1l",
    "2147483648",
    "+2147483648",
    "2147483648l",
    "+2147483648l",
    "2_147_483_648l",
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
fn temp_source(source: &str, kind: FileKind) -> NamedTempFile {
    let mut tmp = tempfile::Builder::new()
        .prefix("Directive")
        .suffix(match kind {
            FileKind::Impl => ".fs",
            FileKind::Sig => ".fsi",
        })
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    tmp
}

fn parse_at(source: &str, lang: LanguageVersion, kind: FileKind) -> Parse {
    let symbols = HashSet::new();
    parse_with_options(
        source,
        ParseOptions {
            file_kind: kind,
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
fn differences(source: &str, kind: FileKind) -> (bool, Vec<String>) {
    use crate::common::recovery::{fcs_units, our_units};
    let tmp = temp_source(source, kind);
    let json = fcs_ast_batch_at(tmp.path(), "preview");
    let parse = parse_at(source, LanguageVersion::Preview, kind);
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
    // F# reads a dotted or operator name as a `LongIdent` argument, which
    // the FCS normaliser doesn't model yet (#2459).
    let fcs = catch_unwind_silent(|| normalised_ast::normalise_fcs_dump(&json))
        .map_or("unnormalisable".to_string(), |tree| {
            format!("{:016x}", hash(&format!("{tree:?}")))
        });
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
/// the file, we must read it exactly as F# does, and where F# rejects it, we
/// must reject it too, except in the cells built from [`NOT_YET_ARGUMENTS`]
/// and in [`KNOWN_VERDICT_GAPS`]. Every cell that differs from F# in some way
/// is listed in `tests/manifests/directive_number_grid.txt`, with every way it
/// differs, so that any change to it moves the line. We don't match what F#
/// keeps after the error, so the cells F# rejects differ in their
/// declarations and tree.
#[test]
fn directive_numbers_read_as_fcs_reads_them() {
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    let mut cells: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    for lit in LITERALS.iter().chain(TOO_LARGE) {
        for shape in SHAPES {
            let not_yet = NOT_YET_ARGUMENTS.contains(lit);
            *cells.entry(shape.replace('N', lit)).or_default() |= not_yet;
        }
    }
    let cells: Vec<(String, bool)> = cells.into_iter().collect();
    let graded = par_map(cells.len(), |i| differences(&cells[i].0, FileKind::Impl));
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for ((source, not_yet), (fcs_rejects, differs)) in cells.iter().zip(graded) {
        if differs.is_empty() {
            continue;
        }
        let known = *not_yet || KNOWN_VERDICT_GAPS.contains(&source.as_str());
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

/// What may follow a directive's argument: another argument of each kind, a
/// dotted or operator name, a sign with a number, a bracket, a keyword, `;`,
/// `;;` and a line break, after each kind of argument F# accepts. We check
/// only the numbers here; the rest is #2459. Every cell that differs from F#
/// is listed in `tests/manifests/directive_number_followers.txt`, with every
/// way it differs.
#[test]
fn what_follows_an_argument_reads_as_before() {
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    const ARGUMENTS: &[&str] = &[
        "1",
        "1l",
        "2147483648",
        "\"s\"",
        "foo",
        "Foo.bar",
        "__LINE__",
    ];
    const FOLLOWERS: &[&str] = &[
        "",
        " 1",
        " 1l",
        " \"t\"",
        " bar",
        " A.b",
        " A.",
        " (+)",
        " +",
        " -1",
        " - 1",
        " -1uy",
        " +1",
        " (",
        " [",
        " do ()",
        " let z = 2",
        " ;",
        " ;;",
        " 1L",
        " 1uy",
        " 1.0",
        " .",
        " ..",
        " =",
        " :",
        " __SOURCE_FILE__",
        " ()",
        " if",
        " 1L 1000y",
    ];
    let cells: Vec<String> = ARGUMENTS
        .iter()
        .flat_map(|arg| {
            FOLLOWERS
                .iter()
                .map(move |follow| format!("module M\n#foo {arg}{follow}\nlet y = 1\n"))
        })
        .collect();
    let graded = par_map(cells.len(), |i| differences(&cells[i], FileKind::Impl));
    let lines: Vec<String> = cells
        .iter()
        .zip(graded)
        .filter(|(_, (_, differs))| !differs.is_empty())
        .map(|(source, (_, differs))| format!("{source:?} | {}", differs.join(" | ")))
        .collect();
    let actual = Manifest::from_entries(lines).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "directive_number_followers",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_directive_numbers::what_follows_an_argument_reads_as_before"
        ),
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
    let graded = par_map(cells.len(), |i| differences(&cells[i], FileKind::Impl));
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
        let tmp = temp_source(source, FileKind::Impl);
        let json = fcs_ast_batch_at(tmp.path(), lang_text);
        let parse = parse_at(source, *lang, FileKind::Impl);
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

/// The error we report for a number F# rejects among a directive's arguments.
const DIRECTIVE_NUMBER_ERROR: &str = "only `int32` numbers are allowed in a directive's arguments";

/// A directive with a number on its own line, on the next line, or on the
/// next line indented, after each first line that changes how F# reads the
/// rest (`#light`, `#light "on"`, `#indent "on"`, a `namespace`, a `module`)
/// and after none, at two indents, in an implementation file and in a
/// signature file.
///
/// We report the error only where F# rejects the file, and never at a place
/// that already has an error. We report it only for a number on the
/// directive's own line, and only in an implementation file; the signature
/// file's loop reports the number itself. So a number on a later line reads
/// as it did before, F# accepting it or not (`#foo` then an indented `1L`,
/// which F# rejects, is among them). Every cell that differs from F# is
/// listed in `tests/manifests/directive_number_first_lines.txt`, with every
/// way it differs.
#[test]
fn directives_after_a_first_line_read_as_fcs_reads_them() {
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    const FIRST_LINES: &[&str] = &[
        "",
        "#light\n",
        "#light \"on\"\n",
        "#indent \"on\"\n",
        "namespace N\n",
        "module M\n",
    ];
    // `#light "on"` and `#indent "off"` are read by F#'s lexer, so a number
    // after one on the same line is ordinary code.
    const DIRECTIVES: &[&str] = &["#foo", "#time \"on\"", "#light \"on\"", "#indent \"off\""];
    const NUMBERS: &[&str] = &["1", "1l", "1L", "1.0", "128y", ".."];
    // `D` is the directive and `N` the number.
    const PLACES: &[&str] = &["D N", "D\nN", "D\n  N"];
    let mut cells: Vec<(FileKind, String)> = Vec::new();
    for kind in [FileKind::Impl, FileKind::Sig] {
        let declaration = match kind {
            FileKind::Impl => "let y = 1",
            FileKind::Sig => "val y : int",
        };
        for first in FIRST_LINES {
            for indent in ["", "  "] {
                for directive in DIRECTIVES {
                    for number in NUMBERS {
                        for place in PLACES {
                            let body = format!(
                                "{}\n{declaration}",
                                place.replace('D', directive).replace('N', number)
                            );
                            let body: String =
                                body.lines().map(|l| format!("{indent}{l}\n")).collect();
                            cells.push((kind, format!("{first}{body}")));
                        }
                    }
                }
            }
        }
    }
    let graded = par_map(cells.len(), |i| {
        let (kind, source) = &cells[i];
        let (fcs_rejects, differs) = differences(source, *kind);
        let parse = parse_at(source, LanguageVersion::Preview, *kind);
        (fcs_rejects, differs, parse.errors)
    });
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for ((kind, source), (fcs_rejects, differs, errors)) in cells.iter().zip(graded) {
        let ext = match kind {
            FileKind::Impl => "fs",
            FileKind::Sig => "fsi",
        };
        for ours in errors
            .iter()
            .filter(|e| e.message == DIRECTIVE_NUMBER_ERROR)
        {
            if !fcs_rejects {
                failures.push(format!("{ext} {source:?}: F# accepts it"));
            }
            if errors
                .iter()
                .filter(|e| e.span.start == ours.span.start)
                .count()
                > 1
            {
                failures.push(format!(
                    "{ext} {source:?}: another error at {:?}",
                    ours.span
                ));
            }
        }
        if !differs.is_empty() {
            lines.push(format!("{ext} {source:?} | {}", differs.join(" | ")));
        }
    }
    let actual = Manifest::from_entries(lines).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "directive_number_first_lines",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_directive_numbers::directives_after_a_first_line_read_as_fcs_reads_them"
        ),
    );
    assert!(
        failures.is_empty(),
        "{} cells have our error where F# accepts, or beside another error:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}

const ALLOC_CHILD: &str = "parser_diff_directive_numbers::count_literal_allocations_child";
const ALLOC_CASE_VAR: &str = "BORZOI_DIRECTIVE_NUMBERS_ALLOC_CASE";

/// How many allocations parsing `let x = [ L; L; ... ]` with `n` copies of
/// `literal` makes on this thread.
fn allocations_parsing(literal: &str, n: usize) -> usize {
    use borzoi_oracle_harness::alloc_limit;
    let source = format!("let x = [ {} ]\n", vec![literal; n].join("; "));
    let before = alloc_limit::thread_allocations();
    let parsed = parse_at(&source, LanguageVersion::DEFAULT, FileKind::Impl);
    let after = alloc_limit::thread_allocations();
    assert!(
        parsed.errors.is_empty(),
        "{literal}: {:?}",
        parsed.errors.first()
    );
    drop(parsed);
    after - before
}

#[test]
#[ignore = "child-process entry for literal_allocations_grow_as_with_a_plain_integer"]
fn count_literal_allocations_child() {
    use borzoi_oracle_harness::{alloc_limit, stack_probe};
    if stack_probe::requested_case(ALLOC_CASE_VAR).is_none() {
        return;
    }
    alloc_limit::count_from_now();
    let mut facts = Vec::new();
    for literal in ["1", "1uy"] {
        let small = allocations_parsing(literal, 10_000);
        let large = allocations_parsing(literal, 20_000);
        facts.push(format!("{literal}={}", large - small));
    }
    stack_probe::report(&facts.join(" "));
}

/// A suffixed integer is read once, as a plain integer is: 10,000 more
/// `1uy` literals cost no more allocations than 10,000 more `1` literals.
/// Counted in a child copy of this binary, since the count is the process's.
#[test]
fn literal_allocations_grow_as_with_a_plain_integer() {
    use borzoi_oracle_harness::stack_probe::{self, Outcome};
    let Outcome::Survived(facts) = stack_probe::run_case(ALLOC_CHILD, ALLOC_CASE_VAR, "count")
    else {
        panic!("parsing a long list overflowed")
    };
    eprintln!("allocations per 10,000 more literals: {facts}");
    let grown: Vec<usize> = facts
        .split(' ')
        .map(|f| {
            f.split_once('=')
                .expect("literal=count")
                .1
                .parse()
                .expect("a count")
        })
        .collect();
    let [plain, suffixed] = grown[..] else {
        panic!("two counts: {facts}")
    };
    assert!(plain > 0, "nothing was counted: {facts}");
    assert!(
        suffixed <= plain,
        "10,000 more `1uy` cost {suffixed} allocations, and 10,000 more `1` {plain}"
    );
}
