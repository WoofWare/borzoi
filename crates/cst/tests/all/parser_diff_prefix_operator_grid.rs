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
//! * **Our parser agrees with FCS.** No cell both accept, or both reject with
//!   FS1208 alone, has differing trees.
//!   The manifest pins every cell's verdict on each side, and FCS's tree where
//!   ours is compared with it, at every version; so the cells where the two
//!   verdicts differ are pinned exactly. Each is a diagnostic of FCS's that our
//!   parser does not model, or one it reports that FCS's parser leaves to its
//!   checker:
//!     * FS1208, an operator the grammar takes before an operand that is not a
//!       valid prefix operator (`~-p`), or a `~` name that defines none
//!       (`(~++)`). Where FCS's only error is FS1208 we report it too, with
//!       FCS's tree, but where our parser rejects such an operator for a
//!       reason of its own (`++p`) the trees are not compared (#1639);
//!     * FS1141, a `!` glued to the identifier before it (`a!p`): #1059;
//!     * `^p` outside an index, which FCS's parser accepts and its checker
//!       rejects; ours reports the checker's error below `preview`
//!       (`parser::feature_gates`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_oracle_harness::manifest::Manifest;
use serde_json::Value;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::fcs_record::read_fcs_record;
use crate::common::normalised_ast::{
    NormalisedDecl, NormalisedExpr, NormalisedRoot, normalise_fcs_dump, normalise_parse,
};
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors, par_map};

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
/// an `OriginalNotation`, applied, at the start of a path, and in backticks.
const NEIGHBOURS: &[&str] = &["global p", "``global`` p", "global.p", "``global``.p", "p"];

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
    /// Whether each side's only error is FS1208: our trees are compared
    /// there, as where both accept.
    only_fs1208: bool,
    /// Whether our normalised tree equals FCS's.
    same_tree: bool,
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

    /// The cell's manifest value: each side's verdict, and FCS's tree where
    /// ours is compared with it. A rejection by both is `only-it its-tree`
    /// where each side's only error is FS1208 and the trees are compared,
    /// so a cell that leaves that group moves a line.
    fn pin(&self) -> String {
        let codes = self
            .fcs_errors
            .iter()
            .map(|n| format!("FS{n:04}"))
            .collect::<Vec<_>>()
            .join(",");
        let verdict = match (self.fcs_rejects(), self.we_reject, self.same_tree) {
            (false, false, _) => "agree".to_string(),
            (false, true, _) => "fcs-accepts we-reject".to_string(),
            // Each side's only error is FS1208: the trees are compared, and
            // a cell whose trees differ fails the test.
            (true, true, _) if self.only_fs1208 => {
                format!("both-reject({codes}) only-it its-tree")
            }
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

/// Our message for FS1208 at a prefix application.
const FS1208_USE: &str = "Invalid prefix operator";

/// Our message for FS1208 at a parenthesised operator name.
const FS1208_DEFINITION: &str = "Invalid operator definition. Prefix operator definitions must use a valid prefix operator name.";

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
    let we_reject = !parse.errors.is_empty();
    let only_fs1208 = fcs_errors.iter().eq([&1208])
        && we_reject
        && parse
            .errors
            .iter()
            .all(|e| e.message == FS1208_USE || e.message == FS1208_DEFINITION);
    // A tree with another error is compared with nothing, and can have an operator
    // with no operand, which the normalised tree has no form for.
    let ours = (!we_reject || only_fs1208).then(|| normalise_parse(&parse));
    Graded {
        fcs_errors: fcs_errors.iter().copied().collect(),
        we_reject,
        only_fs1208,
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
/// both accept or both report FS1208 alone, and each cell's verdicts are
/// pinned.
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
            let compared = (!graded.fcs_rejects() && !graded.we_reject) || graded.only_fs1208;
            if compared && !graded.same_tree {
                failures.push(format!("{rhs:?} at {lang}\n  {}", graded.both));
            }
            pins.push(graded.pin());
        }
    }
    assert!(
        failures.is_empty(),
        "{} cells both parsers accept, or reject with FS1208 alone, have different trees:\n{}",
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
