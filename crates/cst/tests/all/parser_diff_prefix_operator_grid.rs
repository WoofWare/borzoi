//! Differential test (`parser::parse` vs FCS), and a test of the currency the
//! differential compares in: a prefix operator applied to an operand, beside
//! the application of the operator's function value, generated as a grid of
//! the operators × the forms an operator is written in, at every language
//! version.
//!
//! FCS's grammar builds `-p` with `mkSynPrefix` and `(-) p` as an ordinary
//! application, and the two trees have one shape: a `SynExpr.App` whose
//! function is a `SynExpr.LongIdent` of one identifier. They differ inside
//! that identifier, in its trivia (`OriginalNotation "-"` against
//! `OriginalNotationWithParen "-"`) and, for an operator the grammar renames
//! in prefix position, in its text (`op_UnaryNegation` against
//! `op_Subtraction`). A normalised tree that reads only the notation out of
//! the identifier spells both `App(LongIdent ["-"], p)`, and a differential in
//! that currency cannot tell a parser that reads `-p` as `(-) p` from one that
//! reads it as FCS does. So the currency has a node of its own for the prefix
//! application, [`NormalisedExpr::PrefixApp`], and this grid holds it there.
//!
//! # The operators
//!
//! [`CLASSES`] has every class of token FCS's grammar takes before an operand
//! (`pars.fsy`: `minusExpr`'s `MINUS`, `PLUS_MINUS_OP`, `ADJACENT_PREFIX_OP`,
//! `PERCENT_OP`, `AMP`, `AMP_AMP` and `INFIX_AT_HAT_OP` productions, `argExpr`'s
//! `ADJACENT_PREFIX_OP`, and `atomicExpr`'s `PREFIX_OP`), as `lex.fsl` and
//! `LexFilter.fs` class the spellings. A class of unboundedly many spellings
//! has every spelling FCS's `PrettyNaming.fs` names
//! (`IsValidPrefixOperatorUse`, `IsValidPrefixOperatorDefinitionName`) and
//! spellings either side of each rule those two apply.
//!
//! # What is held
//!
//! * **The currency loses nothing FCS's tree holds.** At each version, two
//!   cells whose right-hand sides differ in FCS's tree have different
//!   normalised trees. (A range is no difference, nor is the name of the
//!   grammar production an error was recovered in.) FCS's tree of a prefix
//!   application and of the function value's application always differ, so
//!   this is the claim; it is stated over every pair of cells, so it also
//!   holds the neighbours apart (a negative literal, the infix use, the
//!   operator named in backticks).
//! * **FCS's tree reads each form as what it is.** FCS accepts both forms of
//!   every prefix operator F# has. Where it accepts `op p` its normalised
//!   tree is a prefix application (or the address-of or from-the-end index
//!   FCS builds instead), and where it accepts `(op) p` it is an application
//!   of the path `op`.
//! * **Our parser agrees with FCS.** Where both accept a cell, the trees
//!   must be the same. Where FCS's only error is FS1208, our tree must be
//!   FCS's, and our only errors must be FS1208 and feature gates. (F# reports
//!   FS1208 from a rule's action and builds the tree anyway: for an operator
//!   before an operand that isn't a valid prefix operator, such as `~-p`, and
//!   for a `~` name that defines no prefix operator, such as `(~++)`.) The
//!   manifest records each cell's verdict on both sides at every version, and
//!   FCS's tree wherever we compare ours with it, so the cells where the
//!   verdicts differ are recorded exactly. Each such cell has an error that
//!   F#'s parser reports and ours doesn't model, or one that ours reports
//!   and F# leaves to its type checker:
//!     * FS1141, a `!` glued to the identifier before it (`a!p`): #1059;
//!     * `^p` outside an index, which FCS's parser accepts and its checker
//!       rejects; ours reports the checker's error below `preview`
//!       (`parser::feature_gates`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;
use std::ops::Range;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_oracle_harness::manifest::Manifest;
use serde_json::Value;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::fcs_record::read_fcs_record;
use crate::common::normalised_ast::{
    NormalisedDecl, NormalisedExpr, NormalisedRoot, normalise_fcs_dump, normalise_parse,
};
use crate::common::{fcs_ast_batch_at, fcs_diagnostic_spans, fcs_parse_had_errors, par_map};

/// The hole a form's operator goes in.
const HOLE: &str = "@";

/// Operator spellings FCS's lexer and lex-filter give one class of token, and
/// its `PrettyNaming.fs` one verdict.
struct Class {
    /// Whether FCS's parser must accept each spelling both before an operand
    /// and, in parentheses, as a function value: the prefix operators F# has.
    /// What it makes of the other spellings is pinned, not required.
    fcs_accepts_both_forms: bool,
    spellings: &'static [&'static str],
}

/// Operators FCS's parser accepts before an operand.
const fn accepted(spellings: &'static [&'static str]) -> Class {
    Class {
        fcs_accepts_both_forms: true,
        spellings,
    }
}

/// Spellings beside those.
const fn beside(spellings: &'static [&'static str]) -> Class {
    Class {
        fcs_accepts_both_forms: false,
        spellings,
    }
}

/// The operator spellings, by class.
const CLASSES: &[Class] = &[
    // `MINUS`.
    accepted(&["-"]),
    // The `PLUS_MINUS_OP`s `IsValidPrefixOperatorUse` names.
    accepted(&["+", "+.", "-.", "?+", "?-"]),
    // `PLUS_MINUS_OP`s it does not name: longer spellings, and one behind
    // each character the lexer ignores when it classes an operator (`.`, `?`
    // and `$`).
    beside(&["++", "--", "-+", "+-", "+..", ".+", ".-", "??+", "$+"]),
    // `PERCENT_OP`, which is these two spellings.
    accepted(&["%", "%%"]),
    // A longer run of `%` is an infix operator.
    beside(&["%%%"]),
    // `AMP` and `AMP_AMP`, which the grammar reads as address-of.
    accepted(&["&", "&&"]),
    // A longer run of `&` is an infix operator.
    beside(&["&&&"]),
    // `PREFIX_OP`s led by `!`, which `IsValidPrefixOperatorUse` accepts
    // whatever follows.
    accepted(&["!", "!!", "!+", "!-", "!~", "!%", "!."]),
    // `!=` leads an `INFIX_COMPARE_OP`, and so does `!` behind a `$`.
    beside(&["!=", "!==", "$!"]),
    // One `~` is no operator: the lexer reserves it.
    beside(&["~"]),
    // `PREFIX_OP`s of `~` alone, which `IsValidPrefixOperatorUse` accepts.
    accepted(&["~~", "~~~", "~~~~"]),
    // The `PREFIX_OP`s `IsValidPrefixOperatorDefinitionName` names: how the
    // prefix form of an operator that is also infix is named, valid in
    // parentheses and invalid before an operand.
    beside(&[
        "~-", "~+", "~-.", "~+.", "~?+", "~?-", "~%", "~%%", "~&", "~&&",
    ]),
    // `PREFIX_OP`s neither function accepts: `~` before another operator, and
    // each kind behind a character the lexer ignores.
    beside(&["~!", "~~-", "~*", ".!", "?!", ".~", "?~"]),
    // `INFIX_AT_HAT_OP`: `^` before an operand is an index from the end,
    // which FCS's parser accepts anywhere.
    accepted(&["^"]),
    // Every other spelling of the class is an invalid prefix operator.
    beside(&["^^", "@"]),
];

/// Every operator spelling of the grid.
fn ops() -> impl Iterator<Item = &'static str> {
    CLASSES
        .iter()
        .flat_map(|class| class.spellings.iter().copied())
}

/// The form the operators are applied prefix in.
const PREFIX: &str = "@p";

/// The form the operators are applied as function values in.
const VALUE: &str = "(@) p";

/// The right-hand sides an operator is written in: before an operand, glued
/// and spaced; as a function value, alone and applied; named in backticks;
/// infix; as an argument, where the lex-filter reads a glued operator after a
/// space as prefix (`f -p`) and anything else as infix (`f - p`, `f-p`,
/// `f- p`); before an application, a member access and a literal, where it
/// folds a glued sign into the literal (`-1`, and not `- 1` or `-p`); and
/// twice.
const FORMS: &[&str] = &[
    PREFIX, "@ p", VALUE, "( @ ) p", "(~@) p", "(@)", "(@) a p", "``@`` p", "a @ p", "a@p", "f @p",
    "f@ p", "@f p", "@(f p)", "@f(p)", "@x.y", "@1", "@ 1", "@1.0", "@ 1.0", "f @1", "f @ 1",
    "f@1", "@ @p", "@@p",
];

/// Right-hand sides beside the grid: the other identifier FCS's grammar gives
/// an `OriginalNotation`, applied, and in backticks.
const NEIGHBOURS: &[&str] = &["global p", "``global`` p", "global.p", "p"];

/// `op` in `form`.
fn fill(form: &str, op: &str) -> String {
    assert!(form.contains(HOLE), "{form:?} has no hole");
    form.replace(HOLE, op)
}

/// Every right-hand side of the grid, each once: two forms can spell one text
/// (`(~@) p` of `-` and `(@) p` of `~-`).
fn cells() -> Vec<String> {
    let grid = ops().flat_map(|op| FORMS.iter().map(move |form| fill(form, op)));
    grid.chain(NEIGHBOURS.iter().map(|rhs| rhs.to_string()))
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}

/// Every language version, oldest first.
fn versions() -> Vec<LanguageVersion> {
    LanguageVersion::NUMBERED
        .into_iter()
        .chain([LanguageVersion::Preview])
        .collect()
}

/// `v` with what is not syntax removed: every range (FCS's `range` is the one
/// record with a `Start` and an `End`), and the `debugStr` of a
/// `SynExpr.ArbitraryAfterError`, which names the grammar production that
/// recovered.
fn syntax_of(v: &Value) -> Value {
    match v {
        Value::Object(map) if map.contains_key("Start") && map.contains_key("End") => Value::Null,
        Value::Object(map)
            if map.get("Case").and_then(Value::as_str) == Some("ArbitraryAfterError") =>
        {
            Value::String("ArbitraryAfterError".to_string())
        }
        Value::Object(map) => {
            Value::Object(map.iter().map(|(k, v)| (k.clone(), syntax_of(v))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(syntax_of).collect()),
        other => other.clone(),
    }
}

/// The first `SynBinding` of `v`, in the order the record lists it.
fn first_binding(v: &Value) -> Option<&Value> {
    match v {
        Value::Object(map) => {
            if map.get("Case").and_then(Value::as_str) == Some("SynBinding") {
                return Some(v);
            }
            map.values().find_map(first_binding)
        }
        Value::Array(items) => items.iter().find_map(first_binding),
        _ => None,
    }
}

/// The index of `expr` among `SynBinding`'s fields.
const SYN_BINDING_EXPR: usize = 9;

/// The right-hand side of `root`'s one `let`, when `root` is one module
/// holding one `let` of one binding.
fn right_hand_side(root: &NormalisedRoot) -> Option<&NormalisedExpr> {
    let NormalisedRoot::Impl(file) = root else {
        return None;
    };
    let [module] = file.modules.as_slice() else {
        return None;
    };
    let [NormalisedDecl::Let { bindings, .. }] = module.decls.as_slice() else {
        return None;
    };
    let [binding] = bindings.as_slice() else {
        return None;
    };
    Some(&binding.expr)
}

/// One cell at one version.
struct Graded {
    /// The numbers of the errors FCS's parser reports, sorted, each once;
    /// empty when it accepts.
    fcs_errors: Vec<i64>,
    /// Whether our parser reports an error.
    we_reject: bool,
    /// Whether our parser reports FS1208 and, beside it, only the errors of a
    /// language version's feature gate.
    we_report_only_fs1208: bool,
    /// Each feature gate our parser reports, with its span, in source order:
    /// pinned with the cell at each version.
    gates: Vec<String>,
    /// Whether our normalised tree equals FCS's: never where our parser
    /// reports an error besides FS1208 and the gates.
    same_tree: bool,
    /// The byte span of each FS1208 FCS reports, in source order.
    fcs_fs1208: Vec<Range<usize>>,
    /// The byte span of each FS1208 our parser reports, in source order.
    our_fs1208: Vec<Range<usize>>,
    /// FCS's normalised tree, whole, for [`assert_currency_keeps_fcs_trees_apart`].
    fcs_tree: String,
    /// The right-hand side of FCS's normalised tree.
    fcs_rhs: Option<NormalisedExpr>,
    /// The right-hand side of FCS's own tree, as [`syntax_of`] keeps it.
    fcs_raw: String,
    /// Both normalised trees, for a failure's message.
    both: String,
}

impl Graded {
    fn fcs_rejects(&self) -> bool {
        !self.fcs_errors.is_empty()
    }

    /// Whether FCS's only error is FS1208. F# reports that from a rule's
    /// action and builds its tree anyway, so our tree must then match FCS's,
    /// as it must where FCS accepts.
    fn fcs_rejects_only_fs1208(&self) -> bool {
        self.fcs_errors == [1208]
    }

    /// Whether we report FS1208 at exactly FCS's spans, as many times.
    fn same_fs1208(&self) -> bool {
        self.fcs_fs1208 == self.our_fs1208
    }

    /// Whether our tree must be FCS's: where both accept, and where FCS's
    /// only error is FS1208.
    fn trees_compared(&self) -> bool {
        (!self.fcs_rejects() && !self.we_reject) || self.fcs_rejects_only_fs1208()
    }

    /// The cell's manifest value: each side's verdict, FCS's tree where ours
    /// is compared with it, the FS1208s where they differ, and our feature
    /// gates.
    fn pin(&self) -> String {
        let mut pin = self.verdict_pin();
        if !self.same_fs1208() {
            pin = format!(
                "{pin} | FS1208 ours {:?} fcs {:?}",
                self.our_fs1208, self.fcs_fs1208
            );
        }
        if !self.gates.is_empty() {
            pin = format!("{pin} | gates {}", self.gates.join(", "));
        }
        pin
    }

    /// [`Self::pin`] without the FS1208 spans.
    fn verdict_pin(&self) -> String {
        let codes = self
            .fcs_errors
            .iter()
            .map(|n| format!("FS{n:04}"))
            .collect::<Vec<_>>()
            .join(",");
        let verdict = match (self.fcs_rejects(), self.we_reject, self.same_tree) {
            (false, false, _) => "agree".to_string(),
            (false, true, _) => "fcs-accepts we-reject".to_string(),
            (true, true, _) if self.fcs_rejects_only_fs1208() => format!("both-reject({codes})"),
            (true, true, _) => return format!("both-reject({codes})"),
            (true, false, true) => format!("fcs-rejects({codes}) we-accept-its-tree"),
            (true, false, false) => return format!("fcs-rejects({codes}) we-accept-another-tree"),
        };
        let tree = self
            .fcs_rhs
            .as_ref()
            .expect("a tree our parser's is compared with holds the cell's binding");
        format!("{verdict}: {tree:?}")
    }
}

/// Our error for a prefix operator with no operand, where FCS reports FS0010.
const MISSING_OPERAND_MESSAGE: &str = "expected operand after prefix operator";

/// FS1208's two messages (`FSComp.txt`: `parsInvalidPrefixOperator`,
/// `parsInvalidPrefixOperatorDefinition`), as our parser reports them.
const FS1208_MESSAGES: &[&str] = &[
    "Invalid prefix operator",
    "Invalid operator definition. Prefix operator definitions must use a valid prefix operator name.",
];

/// `let x = <rhs>` through FCS and our parser at `lang`.
fn grade(rhs: &str, lang: LanguageVersion) -> Graded {
    let source = format!("let x = {rhs}\n");
    let mut tmp = tempfile::Builder::new()
        .prefix("Cell")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch_at(tmp.path(), &lang.to_string());
    let record = read_fcs_record(&json);
    let fcs_errors: BTreeSet<i64> = record["Diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics for {source:?} at {lang}: {json}"))
        .iter()
        .filter(|d| d["Severity"] == "Error")
        .map(|d| d["ErrorNumber"].as_i64().expect("an error number"))
        .collect();
    assert_eq!(
        fcs_parse_had_errors(&json),
        !fcs_errors.is_empty(),
        "FCS's verdict on {source:?} at {lang} is not its errors: {json}"
    );
    let fcs_raw = first_binding(&record["ParseTree"])
        .map(|binding| syntax_of(&binding["Fields"][SYN_BINDING_EXPR]).to_string())
        .unwrap_or_else(|| panic!("FCS's tree of {source:?} at {lang} has no binding"));
    let fcs = normalise_fcs_dump(&json);

    let parse = parse_with_options(
        &source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    let we_report_only_fs1208 = parse
        .errors
        .iter()
        .any(|e| FS1208_MESSAGES.contains(&e.message.as_str()))
        && parse
            .errors
            .iter()
            .all(|e| e.gate.is_some() || FS1208_MESSAGES.contains(&e.message.as_str()));
    // A tree with other errors has recovery holes the normaliser does not
    // read, and is never compared.
    let ours = (parse.errors.is_empty() || we_report_only_fs1208).then(|| normalise_parse(&parse));
    let mut our_fs1208: Vec<Range<usize>> = parse
        .errors
        .iter()
        .filter(|e| FS1208_MESSAGES.contains(&e.message.as_str()))
        .map(|e| e.span.clone())
        .collect();
    our_fs1208.sort_by_key(|r| (r.start, r.end));
    let mut fcs_fs1208 = fcs_diagnostic_spans(&json, &source, 1208);
    fcs_fs1208.sort_by_key(|r| (r.start, r.end));
    let mut gated: Vec<_> = parse
        .errors
        .iter()
        .filter_map(|e| e.gate.map(|gate| (e.span.start, e.span.end, gate)))
        .collect();
    gated.sort_by_key(|&(start, end, _)| (start, end));
    let gates = gated
        .into_iter()
        .map(|(start, end, gate)| format!("{gate:?} {start}..{end}"))
        .collect();
    Graded {
        gates,
        fcs_fs1208,
        our_fs1208,
        fcs_errors: fcs_errors.into_iter().collect(),
        we_reject: !parse.errors.is_empty(),
        we_report_only_fs1208,
        same_tree: ours.as_ref() == Some(&fcs),
        fcs_tree: format!("{fcs:?}"),
        fcs_rhs: right_hand_side(&fcs).cloned(),
        fcs_raw,
        both: format!("ours: {ours:?}\n  fcs:  {fcs:?}"),
    }
}

/// The currency loses nothing: two cells whose normalised FCS trees are equal
/// have equal right-hand sides in FCS's own tree ([`syntax_of`]).
fn assert_currency_keeps_fcs_trees_apart(lang: LanguageVersion, cells: &[String], at: &[Graded]) {
    let mut by_normalised: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, graded) in at.iter().enumerate() {
        by_normalised.entry(&graded.fcs_tree).or_default().push(i);
    }
    let conflated: Vec<String> = by_normalised
        .values()
        .filter(|same| {
            same.iter()
                .map(|&i| at[i].fcs_raw.as_str())
                .collect::<BTreeSet<_>>()
                .len()
                > 1
        })
        .map(|same| {
            let texts: Vec<&str> = same.iter().map(|&i| cells[i].as_str()).collect();
            format!("{texts:?}")
        })
        .collect();
    assert!(
        conflated.is_empty(),
        "at {lang} the normalised tree spells alike {} groups of cells whose FCS trees differ:\n{}",
        conflated.len(),
        conflated.join("\n"),
    );
}

/// What FCS's grammar builds for `op` before the operand `p`.
fn prefix_application(op: &str) -> NormalisedExpr {
    let p = Box::new(NormalisedExpr::Ident("p".to_string()));
    match op {
        "&" => NormalisedExpr::AddressOf {
            is_byref: true,
            expr: p,
        },
        "&&" => NormalisedExpr::AddressOf {
            is_byref: false,
            expr: p,
        },
        "^" => NormalisedExpr::IndexFromEnd { expr: p },
        _ => NormalisedExpr::PrefixApp {
            op: op.to_string(),
            arg: p,
        },
    }
}

/// The application of `op`'s function value to `p`.
fn value_application(op: &str) -> NormalisedExpr {
    NormalisedExpr::App {
        is_atomic: false,
        is_infix: false,
        bracket_indexer: false,
        func: Box::new(NormalisedExpr::LongIdent(vec![op.to_string()])),
        arg: Box::new(NormalisedExpr::Ident("p".to_string())),
    }
}

/// Each operator's two forms are read as what they are, FCS's own trees of
/// the two differ, so [`assert_currency_keeps_fcs_trees_apart`] has them to
/// hold apart, and FCS accepts both forms of every prefix operator F# has.
fn assert_forms_read_as_they_are(lang: LanguageVersion, cells: &[String], at: &[Graded]) {
    let cell = |rhs: String| -> &Graded {
        let i = cells
            .binary_search(&rhs)
            .unwrap_or_else(|_| panic!("{rhs:?} is not a cell"));
        &at[i]
    };
    for class in CLASSES {
        for op in class.spellings {
            let (prefix, value) = (cell(fill(PREFIX, op)), cell(fill(VALUE, op)));
            assert_ne!(
                prefix.fcs_raw, value.fcs_raw,
                "at {lang} FCS's trees of {op:?} applied prefix and as a function value are the same"
            );
            if class.fcs_accepts_both_forms {
                assert!(
                    !prefix.fcs_rejects() && !value.fcs_rejects(),
                    "at {lang} FCS rejects the prefix operator {op:?}: applied prefix {:?}, as a function value {:?}",
                    prefix.fcs_errors,
                    value.fcs_errors,
                );
            }
            if !prefix.fcs_rejects() {
                assert_eq!(
                    prefix.fcs_rhs,
                    Some(prefix_application(op)),
                    "at {lang}, FCS's tree of {op:?} applied prefix"
                );
            }
            if !value.fcs_rejects() {
                assert_eq!(
                    value.fcs_rhs,
                    Some(value_application(op)),
                    "at {lang}, FCS's tree of {op:?}'s function value applied"
                );
            }
        }
    }
}

/// `pins`, one value per version in order, as the runs of versions that share
/// a value: `(first, last, value)`.
fn runs(
    versions: &[LanguageVersion],
    pins: &[String],
) -> Vec<(LanguageVersion, LanguageVersion, String)> {
    let mut out: Vec<(LanguageVersion, LanguageVersion, String)> = Vec::new();
    for (&lang, pin) in versions.iter().zip(pins) {
        match out.last_mut() {
            Some((_, last, value)) if value == pin => *last = lang,
            _ => out.push((lang, lang, pin.clone())),
        }
    }
    out
}

/// Every cell at every version: the currency keeps FCS's trees apart, the
/// two forms are read as what they are, our parser's tree is FCS's wherever
/// both accept, and each cell's verdicts are pinned.
#[test]
fn diff_prefix_operator_grid() {
    let cells = cells();
    let versions = versions();
    let mut failures = Vec::new();
    // Each cell's pin at each version, in `versions`' order.
    let mut pins: Vec<Vec<String>> = vec![Vec::new(); cells.len()];
    for &lang in &versions {
        let at = par_map(cells.len(), |i| grade(&cells[i], lang));
        assert_currency_keeps_fcs_trees_apart(lang, &cells, &at);
        assert_forms_read_as_they_are(lang, &cells, &at);
        for ((rhs, graded), pins) in cells.iter().zip(&at).zip(&mut pins) {
            if graded.trees_compared() && !graded.same_tree {
                failures.push(format!("{rhs:?} at {lang}\n  {}", graded.both));
            }
            if graded.fcs_rejects_only_fs1208()
                && !(graded.we_reject && graded.we_report_only_fs1208)
            {
                failures.push(format!(
                    "{rhs:?} at {lang}: FCS reports only FS1208, and we do not"
                ));
            }
            if graded.fcs_errors.iter().all(|&n| n == 1208) && !graded.same_fs1208() {
                failures.push(format!(
                    "{rhs:?} at {lang}: FS1208 ours {:?}, FCS's {:?}",
                    graded.our_fs1208, graded.fcs_fs1208
                ));
            }
            pins.push(graded.pin());
        }
    }
    assert!(
        failures.is_empty(),
        "{} cells whose trees are compared have different trees:\n{}",
        failures.len(),
        failures.join("\n"),
    );

    let entries = cells.iter().zip(&pins).flat_map(|(rhs, pins)| {
        let runs = runs(&versions, pins);
        let whole = runs.len() == 1;
        runs.into_iter().map(move |(first, last, pin)| {
            let key = match (whole, first == last) {
                (true, _) => format!("{rhs:?}"),
                (false, true) => format!("{rhs:?} at {first}"),
                (false, false) => format!("{rhs:?} at {first}..{last}"),
            };
            (key, pin)
        })
    });
    let manifest = Manifest::from_keyed(entries).expect("one line per cell and run of versions");
    check_manifest(
        "prefix_operator_grid",
        &manifest,
        &regenerate("parser_diff_prefix_operator_grid::"),
    );
}

/// `( & )` names an operator only when the `&` touches the `)` (#1640), in
/// every position that takes a parenthesised operator name: each source's
/// verdict, and where FCS accepts its tree, held to FCS's, in an
/// implementation file and in a signature.
#[test]
fn diff_amp_operator_name_spacing() {
    let impls = [
        "let x = (&) p\n",
        "let x = ( &) p\n",
        "let x = ( & ) p\n",
        "let x = (& ) p\n",
        "let x = (&(* c *)) p\n",
        "let x = (&\n         ) p\n",
        "let x = (& // c\n         ) p\n",
        "let x = (\n         &) p\n",
        "let x = ( && ) p\n",
        "let x = a.(&)\n",
        "let x = a.( & )\n",
        "let (&) a b = a\n",
        "let ( & ) a b = a\n",
        "let f (& ) = 1\n",
        "let f a =\n    match a with\n    | (&) -> 1\n",
        "let f a =\n    match a with\n    | ( & ) -> 1\n",
        "let inline f (x: ^a when ^a : (static member (&) : ^a * ^a -> ^a)) = x\n",
        "let inline f (x: ^a when ^a : (static member ( & ) : ^a * ^a -> ^a)) = x\n",
        "type T() =\n    static member (&) (a: T, b: T) = a\n",
        "type T() =\n    static member ( & ) (a: T, b: T) = a\n",
    ];
    for source in impls {
        crate::common::assert_parse_verdicts_match(source);
    }
    let sigs = [
        "module M\ntype T =\n    abstract (&) : int\n",
        "module M\ntype T =\n    abstract ( & ) : int\n",
        "module M\nval (&) : int -> int -> int\n",
        "module M\nval ( & ) : int -> int -> int\n",
        "module M\nval (&\n     ) : int -> int -> int\n",
    ];
    for source in sigs {
        let mut tmp = tempfile::Builder::new()
            .suffix(".fsi")
            .tempfile()
            .expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = crate::common::fcs_ast_batch(tmp.path());
        let ours = borzoi_cst::parser::parse_sig(source);
        assert_eq!(
            !ours.errors.is_empty(),
            fcs_parse_had_errors(&json),
            "verdicts differ on {source:?}: ours {:?}",
            ours.errors
        );
        if !fcs_parse_had_errors(&json) {
            assert_eq!(
                normalise_parse(&ours),
                normalise_fcs_dump(&json),
                "{source:?}"
            );
        }
    }
}

/// The operands [`diff_prefix_operand_grid`] puts after each operator: every
/// kind of literal, with and without a suffix; ranges, type applications,
/// indexers, `?name`, the expressions that start with a keyword (`do`, `if`,
/// `fun`, `let`, `match`, `lazy`, …), interpolated strings, and the atomic and
/// prefix forms beside them.
const OPERANDS: &[&str] = &[
    // Literals.
    "1",
    "1y",
    "1uy",
    "1s",
    "1us",
    "1l",
    "1u",
    "1L",
    "1UL",
    "1ul",
    "1n",
    "1un",
    "1I",
    "0x1",
    "0x1L",
    "0b1",
    "0o1",
    "1.0",
    "1.",
    "1e3",
    "1.0f",
    "1.0F",
    "1.0m",
    "1.0M",
    "1.0e3f",
    "'c'",
    "'c'B",
    "\"s\"",
    "\"s\"B",
    "@\"s\"",
    "\"\"\"s\"\"\"",
    "true",
    "()",
    "null",
    // Interpolated strings.
    "$\"s\"",
    "$\"s{p}\"",
    "$@\"s{p}\"",
    "$\"\"\"s{p}\"\"\"",
    // Ranges.
    "1..2",
    "1 .. 2",
    "p..q",
    "1..p",
    "p..2",
    // Type applications.
    "f<int>",
    "f<int> p",
    "f<int>(p)",
    "typeof<int>",
    // Indexers.
    "p[0]",
    "p.[0]",
    "p[0..1]",
    "p.[0..]",
    // `?name`, and what continues it: an application keeps the name's start,
    // a qualification takes the `?`'s.
    "?foo",
    "?foo.bar",
    "?foo()",
    "?foo p",
    "?foo<int>",
    "?foo[0]",
    "?foo.[0]",
    "?foo.bar()",
    "?foo.bar p",
    "?foo(p).q",
    "?foo[0].q",
    "?foo<int>.q",
    "?foo?bar",
    // Keyword-led expressions.
    "do ()",
    "if a then b else c",
    "if a then b",
    "fun x -> x",
    "function _ -> p",
    "let a = 1 in a",
    "match p with _ -> p",
    "lazy p",
    "assert p",
    "upcast p",
    "downcast p",
    "new T()",
    "try p with _ -> p",
    "while a do ()",
    "for a in b do ()",
    "yield p",
    "return p",
    // Atomic forms and applications.
    "p",
    "(p)",
    "p.q",
    "p.q()",
    "f(p)",
    "f p",
    "[p]",
    "[|p|]",
    "{| A = p |}",
    "struct (p, q)",
    "<@ p @>",
    "``p``",
    "global.p",
    // Brackets around an operand with an error inside. F# recovers from the
    // error inside each kind of bracket, so it finishes reading the bracket
    // and reports FS1208 for an invalid operator before it.
    "(a, !)",
    "(f !)",
    "(- if a then b else c)",
    "(a, - if a then b else c)",
    "[!]",
    "[a; !]",
    "[- if a then b else c]",
    "[|!|]",
    "{ A = ! }",
    "{| A = ! |}",
    "begin ! end",
    "begin f ! end",
    "struct (a, !)",
    "<@ ! @>",
    "p.[!]",
    "p[!]",
    "f(a, !)",
    // Operands that F# may or may not finish reading after an error: a dot
    // with nothing after it, an application whose argument has no operand or
    // starts with a keyword, `new` with no type or no closing bracket, an
    // error inside an interpolated string's fill, empty braces, unclosed
    // brackets, and a lone `?`.
    "p.",
    "(p).",
    "f !",
    "f if a then b else c",
    "new",
    "new T(",
    "$\"{!}\"",
    "{ }",
    "f(",
    "f(a",
    "(a, ",
    "[a; ",
    "?",
    // Prefix forms.
    "-p",
    "-1",
    "~~~p",
    "!p",
    "&p",
    "^p",
    "%p",
    "++p",
];

/// The places [`diff_prefix_operand_grid`] puts an operator and its operand,
/// where FCS's grammar has a rule of its own: a binding's right-hand side
/// (`minusExpr`), an argument (`argExpr`), a range's ends, inside brackets, an
/// index, after an infix operator and before one. `{}` is the hole.
const CONTEXTS: &[&str] = &[
    "{}",
    "f {}",
    "[{} .. 2]",
    "[1 .. {}]",
    "({})",
    "[{}]",
    "[|{}|]",
    "a.[{}]",
    "a + {}",
    "{} + b",
];

/// The contexts where an operator is also written spaced from its operand:
/// where the lex filter reads a glued operator differently (an argument), and
/// where the grammar does not (a right-hand side, after an infix operator).
const SPACED_CONTEXTS: &[&str] = &["{}", "f {}", "a + {}"];

/// The brackets an operator with no operand is put last inside, alone and
/// after an infix operator, each kind the grammar has: the lex filter drops a
/// closing `)` or `}` from the stream the grammar reads, and the operator must
/// not take what follows it as an operand. `{}` is the hole.
const CLOSED_CONTEXTS: &[&str] = &[
    "({})",
    "(a + {})",
    "(a, {})",
    "f ({})",
    "[{}]",
    "[a + {}]",
    "[|{}|]",
    "[|a + {}|]",
    "a.[{}]",
    "a.[a + {}]",
    "{| A = {} |}",
    "{| A = a + {} |}",
    "{ A = {} }",
    "begin {} end",
    "begin a + {} end",
    "struct (a, {})",
    "<@ {} @>",
];

/// What follows the closing bracket of a [`CLOSED_CONTEXTS`] cell: a name, a
/// bracketed expression, a member, an infix operator, and a new line aligned
/// with the right-hand side and indented past it.
const AFTER_CLOSER: &[&str] = &[
    "",
    " y",
    " (y)",
    "(y)",
    " [y]",
    ".x",
    " + y",
    "\n        y",
    "\n          y",
];

/// The prefix operators a chain is made of: one of each kind of token
/// FCS's grammar takes before an operand, valid and invalid.
const CHAIN_LINKS: &[&str] = &["-", "++", "%", "&", "!", "~-", ".!", "^", "@"];

/// The places [`diff_prefix_operand_grid`] puts a chain of prefix operators.
const CHAIN_CONTEXTS: &[&str] = &["{}", "f {}", "[{}]", "a.[{}]"];

/// Each expression led by a keyword that FCS's grammar has only at
/// `declExpr` level, so that no prefix operator takes it as an operand.
const DECL_KEYWORD_FORMS: &[&str] = &[
    "if a then b else c",
    "fun x -> x",
    "function _ -> p",
    "fixed p",
    "lazy p",
    "assert p",
    "match p with _ -> p",
    "match! p with _ -> p",
    "try p with _ -> p",
    "while a do ()",
    "while! a do ()",
    "for a in b do ()",
    "let a = 1 in a",
    "yield p",
    "return p",
    "yield! p",
    "return! p",
];

/// The operators of the longer chains that end in a keyword form: valid and
/// invalid, of each rule.
const KEYWORD_CHAIN_LINKS: &[&str] = &["-", "++", "!", "@"];

/// The places [`diff_prefix_operand_grid`] puts a chain that ends in a
/// keyword form.
const KEYWORD_CHAIN_CONTEXTS: &[&str] = &["{}", "[{}]"];

/// The operands of a chain that ends in a keyword form: one more operator
/// from [`CHAIN_LINKS`], or two from [`KEYWORD_CHAIN_LINKS`], then each of
/// [`DECL_KEYWORD_FORMS`], spaced.
fn keyword_chain_operands() -> Vec<String> {
    let mut out = Vec::new();
    for form in DECL_KEYWORD_FORMS {
        for a in CHAIN_LINKS {
            out.push(format!(" {a} {form}"));
        }
        for a in KEYWORD_CHAIN_LINKS {
            for b in KEYWORD_CHAIN_LINKS {
                out.push(format!(" {a} {b} {form}"));
            }
        }
    }
    out
}

/// The operands of a chain: one or two more operators from [`CHAIN_LINKS`],
/// spaced, with an operand after the last (whole) and without (cut short).
fn chain_operands() -> Vec<String> {
    let mut out = Vec::new();
    for a in CHAIN_LINKS {
        out.push(format!(" {a}"));
        out.push(format!(" {a} p"));
        for b in CHAIN_LINKS {
            out.push(format!(" {a} {b}"));
            out.push(format!(" {a} {b} p"));
        }
    }
    out
}

/// Every cell of [`diff_prefix_operand_grid`], each text once:
/// * each operator before each operand, glued (and spaced in
///   [`SPACED_CONTEXTS`]), and before no operand, in each context;
/// * each operator with no operand last inside each bracket, with each thing
///   that can follow the bracket ([`CLOSED_CONTEXTS`], [`AFTER_CLOSER`]);
/// * each operator before chains of one or two more ([`chain_operands`]),
///   and before chains that end in a keyword form
///   ([`keyword_chain_operands`]).
fn operand_cells() -> Vec<String> {
    let mut cells = BTreeSet::new();
    let chains = chain_operands();
    let keyword_chains = keyword_chain_operands();
    for op in ops() {
        for context in CONTEXTS {
            cells.insert(context.replace("{}", op));
            for operand in OPERANDS {
                cells.insert(context.replace("{}", &format!("{op}{operand}")));
                if SPACED_CONTEXTS.contains(context) {
                    cells.insert(context.replace("{}", &format!("{op} {operand}")));
                }
            }
        }
        for context in CLOSED_CONTEXTS {
            for after in AFTER_CLOSER {
                cells.insert(format!("{}{after}", context.replace("{}", op)));
            }
        }
        for context in CHAIN_CONTEXTS {
            for chain in &chains {
                cells.insert(context.replace("{}", &format!("{op}{chain}")));
            }
        }
        for context in KEYWORD_CHAIN_CONTEXTS {
            for chain in &keyword_chains {
                cells.insert(context.replace("{}", &format!("{op}{chain}")));
            }
        }
    }
    cells.into_iter().collect()
}

/// Every cell of [`operand_cells`], at the default language version, followed
/// by a declaration, through FCS and our parser.
///
/// * Where FCS's only errors are FS1208, our only errors must be FS1208, our
///   tree must be FCS's, and our FS1208s must be at FCS's places, as many
///   times. The test fails otherwise.
/// * `tests/manifests/prefix_operand_grid.txt` records every cell that differs
///   from FCS in any way: the verdict, the FS1208s, where we report a missing
///   operand against where FCS reports FS0010, the tree where we compare it,
///   and each declaration FCS keeps that we lose.
/// * Where FCS accepts a cell and `main`'s parser reads it as FCS does, we
///   must too. We must not lose a declaration that FCS and `main` both keep
///   (`prefix_operand_limits.base.txt`).
#[test]
fn diff_prefix_operand_grid() {
    use crate::common::fcs_ast_batch;
    use crate::common::recovery::{fcs_units, our_units};

    let cells = operand_cells();
    let graded = par_map(cells.len(), |i| {
        let rhs = &cells[i];
        let source = format!("let x = {rhs}\nlet after = 2\n");
        let mut tmp = tempfile::Builder::new()
            .prefix("Cell")
            .suffix(".fs")
            .tempfile()
            .expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let record = read_fcs_record(&json);
        let fcs_errors: BTreeSet<i64> = record["Diagnostics"]
            .as_array()
            .unwrap_or_else(|| panic!("no diagnostics for {source:?}: {json}"))
            .iter()
            .filter(|d| d["Severity"] == "Error")
            .map(|d| d["ErrorNumber"].as_i64().expect("an error number"))
            .collect();
        let parse = borzoi_cst::parser::parse(&source);
        let mut our_fs1208: Vec<Range<usize>> = parse
            .errors
            .iter()
            .filter(|e| FS1208_MESSAGES.contains(&e.message.as_str()))
            .map(|e| e.span.clone())
            .collect();
        our_fs1208.sort_by_key(|r| (r.start, r.end));
        let mut fcs_fs1208 = fcs_diagnostic_spans(&json, &source, 1208);
        fcs_fs1208.sort_by_key(|r| (r.start, r.end));
        // Where we find an operand missing, our errors for it and FCS's
        // FS0010s, by place.
        let mut our_missing: Vec<Range<usize>> = parse
            .errors
            .iter()
            .filter(|e| e.message == MISSING_OPERAND_MESSAGE)
            .map(|e| e.span.clone())
            .collect();
        our_missing.sort_by_key(|r| (r.start, r.end));
        let mut fcs_fs0010 = fcs_diagnostic_spans(&json, &source, 10);
        fcs_fs0010.sort_by_key(|r| (r.start, r.end));
        let fcs_rejects = !fcs_errors.is_empty();
        let we_reject = !parse.errors.is_empty();
        let only_fs1208 = fcs_errors.iter().all(|&n| n == 1208);
        let ours_only_fs1208 = parse
            .errors
            .iter()
            .all(|e| FS1208_MESSAGES.contains(&e.message.as_str()));
        // A tree with errors other than FS1208 has recovery holes the
        // normaliser does not read, so it is compared only where both sides
        // report FS1208 alone.
        let trees_compared = (!fcs_rejects && !we_reject)
            || (fcs_rejects && we_reject && only_fs1208 && ours_only_fs1208);
        let same_tree = !trees_compared || normalise_parse(&parse) == normalise_fcs_dump(&json);
        let ours = our_units(&parse);
        let lost: Vec<String> = fcs_units(&json, &source)
            .into_iter()
            .filter(|unit| !(unit.key.kind == "Module" && unit.key.scope.is_empty()))
            .filter(|unit| {
                !ours
                    .iter()
                    .any(|o| o.key.start == unit.key.start && o.key.kind == unit.key.kind)
            })
            .map(|unit| {
                let line = source[unit.key.start..].lines().next().unwrap_or("");
                format!("loses {} `{line}`", unit.key.kind)
            })
            .collect();

        let codes = fcs_errors
            .iter()
            .map(|n| format!("FS{n:04}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut notes = Vec::new();
        match (fcs_rejects, we_reject) {
            (false, false) => {}
            (false, true) => notes.push("fcs-accepts we-reject".to_string()),
            (true, false) => notes.push(format!("fcs-rejects({codes}) we-accept")),
            (true, true) => {}
        }
        if fcs_rejects && we_reject && only_fs1208 && !ours_only_fs1208 {
            notes.push("errors besides FS1208".to_string());
        }
        if !same_tree {
            notes.push("other tree".to_string());
        }
        if fcs_fs1208 != our_fs1208 {
            notes.push(format!("FS1208 ours {our_fs1208:?} fcs {fcs_fs1208:?}"));
        }
        if !our_missing.is_empty() && our_missing != fcs_fs0010 {
            notes.push(format!(
                "missing operand ours {our_missing:?} FS0010 fcs {fcs_fs0010:?}"
            ));
        }
        notes.extend(lost.iter().cloned());
        // The limits: `main`'s parser is held to them through the base.
        let mut limits = Vec::new();
        if !fcs_rejects && (we_reject || !same_tree) {
            limits.push(format!(
                "{rhs:?} | fcs-accepts, we reject or read otherwise"
            ));
        }
        limits.extend(lost.iter().map(|l| format!("{rhs:?} | {l}")));
        let hard = only_fs1208
            && fcs_rejects
            && (!ours_only_fs1208 || !same_tree || fcs_fs1208 != our_fs1208);
        (notes, limits, hard)
    });

    let limits: Vec<String> = graded
        .iter()
        .flat_map(|(_, limits, _)| limits.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    crate::common::corpus_manifest::check_no_worse_than_base("prefix_operand_limits", &limits, &[]);

    let entries = cells
        .iter()
        .zip(&graded)
        .filter(|(_, (notes, _, _))| !notes.is_empty())
        .map(|(rhs, (notes, _, _))| (format!("{rhs:?}"), notes.join(" | ")));
    let manifest = Manifest::from_keyed(entries).expect("one line per cell");
    check_manifest(
        "prefix_operand_grid",
        &manifest,
        &regenerate("parser_diff_prefix_operator_grid::diff_prefix_operand_grid"),
    );

    let hard: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter(|(_, (_, _, hard))| *hard)
        .map(|(rhs, (notes, _, _))| format!("{rhs:?}: {}", notes.join(" | ")))
        .collect();
    assert!(
        hard.is_empty(),
        "{} cells where FCS's only error is FS1208 differ from FCS:\n{}",
        hard.len(),
        hard.join("\n")
    );
}
