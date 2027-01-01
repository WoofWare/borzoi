//! Differential test (`parser::parse` vs FCS): the quotation operators' names
//! `(<@ @>)` and `(<@@ @@>)` (FCS's `operatorName: LQUOTE RQUOTE`), their near
//! misses, and the single-token operators that look like them, in each place
//! an operator name may stand, whole and cut short, between other
//! declarations.
//!
//! Three properties, the first and last from `docs/parser-recovery-oracle.md`:
//!
//! - **Clean input is exact.** Every cell FCS accepts must parse to FCS's
//!   verdict and tree, but for the spellings `docs/fcs-divergences.md`
//!   records ("A comment or line break inside a two-token operator name is
//!   an error"): a comment or a line break between the two markers. Those we
//!   may reject, and nothing else: accepting one with another tree fails.
//! - **No name that FCS doesn't read,** on any input: ours has a quotation
//!   operator's name only where FCS's tree has one. A name read into broken
//!   code takes the uses of that operator after it. Each cell where we do
//!   read one is pinned in the manifest, with the reason.
//! - **On broken input, no declaration FCS keeps is lost** where `main`'s
//!   parser keeps it. Each unit (every declaration, the first included; not
//!   the module header) FCS's tree holds and ours lacks under its key is
//!   pinned in `tests/manifests/quotation_op_name_grid.txt`, and must be one
//!   `main`'s parser loses too (`quotation_op_name_grid.base.txt`, from
//!   `tools/cst-grid-base.sh`).

use crate::common::assert_verdicts_match_on;
use crate::common::recovery::{fcs_units, our_units};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The operator names, and the spellings that are near them.
const OPS: &[&str] = &[
    "(<@ @>)",
    "(<@@ @@>)",
    "( <@   @> )",
    // A mismatched pair: an error on both sides.
    "(<@ @@>)",
    "(<@@ @>)",
    // Trivia other than spaces between the markers: FCS reads the name, we
    // do not (a recorded divergence).
    "(<@ (* c *) @>)",
    "(<@\n @>)",
    // Single-token operators, not quotation names.
    "(<@@>)",
    "(<@@@@>)",
    // A closer with something joined to it, which the lexer reads as one token
    // with it (`@>.`, `@>|}`) or as two.
    "(<@ @>.)",
    "(<@@ @@>.)",
    "(<@ @>|})",
    "(<@@ @@>|})",
    "(<@ @>])",
    "(<@@ @@>])",
    "(<@ @>|])",
    "(<@@ @@>|])",
    "(<@ @>})",
    "(<@ @>>)",
    "(<@ @>+)",
    "(<@ @>..)",
    // The same after the opener, and a third token.
    "(<@. @>)",
    "(<@ . @>)",
    "(<@ @> .)",
    "(<@ @> @>)",
];

/// Where an operator name stands, `{op}` marking it.
const CONTEXTS: &[&str] = &[
    "let x = {op}",
    "let {op} a = a",
    "let y = M.{op} 1",
    "type T() =\n    static member {op} (a: T) = a",
    "let inline g (x: ^a) = (^a : (static member {op} : ^a -> ^a) x)",
];

/// What comes before and after the declaration holding the operator.
const SURROUNDS: &[(&str, &str)] = &[
    ("", "let b = 2\n"),
    ("let a = 1\n", "let b = 2\n"),
    ("let a = 1\n", ";\nlet b = 2\n"),
    ("let a = 1\n", "do ()\n"),
    (";\n", "let b = 2\n"),
];

/// The declaration texts for `op` in `context`: whole, and cut short at the
/// end of each of the operator's tokens, as the lexer reads them (after the
/// `(`, after each marker, and after the `)`).
fn declarations(context: &str, op: &str) -> Vec<String> {
    let at = context.find("{op}").expect("a context marks its operator");
    let whole = context.replace("{op}", op);
    let mut out: Vec<String> = borzoi_cst::lexer::lex(op)
        .map(|(_, span)| whole[..at + span.end].to_string())
        .collect();
    out.push(whole);
    out.sort();
    out.dedup();
    out
}

fn cells() -> Vec<String> {
    let mut out = Vec::new();
    for &context in CONTEXTS {
        for &op in OPS {
            for decl in declarations(context, op) {
                for &(before, after) in SURROUNDS {
                    out.push(format!("module M\n{before}{decl}\n{after}"));
                }
            }
        }
    }
    // Cutting different spellings short can leave the same text.
    out.sort();
    out.dedup();
    out
}

/// A cell whose operator is split by trivia FCS reads through and we do not
/// (`docs/fcs-divergences.md`).
fn is_recorded_divergence(source: &str) -> bool {
    source.contains("<@ (* c *) @>") || source.contains("<@\n @>")
}

/// How our answer for a source differs from FCS's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Difference {
    WeReject,
    WeAccept,
    /// Both accept it, with different trees.
    Tree,
}

impl Difference {
    fn name(self) -> &'static str {
        match self {
            Difference::WeReject => "we reject, FCS accepts",
            Difference::WeAccept => "we accept, FCS rejects",
            Difference::Tree => "both accept, the trees differ",
        }
    }
}

/// What grading one cell found.
struct Graded {
    fcs_accepts: bool,
    difference: Option<Difference>,
    /// We read a quotation operator's name, and FCS reads none.
    invents_a_name: bool,
    reads_a_name: bool,
    /// The keys of the units FCS keeps and we lose.
    lost: Vec<String>,
}

/// Whether FCS's tree, in its record `json`, has a quotation operator's name.
fn fcs_reads_a_name(json: &str) -> bool {
    /// Whether `v` has an identifier that is one of the names, but for the
    /// operator that FCS makes up for a quotation (`SynExpr.Quote`'s first
    /// field), which the source doesn't spell.
    fn names_one(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(o) => {
                if o.get("idText")
                    .and_then(|t| t.as_str())
                    .is_some_and(|t| t.starts_with("op_Quotation"))
                {
                    return true;
                }
                let is_quote = o.get("Case").and_then(|c| c.as_str()) == Some("Quote");
                o.iter().any(|(key, v)| match v {
                    serde_json::Value::Array(fields) if is_quote && key == "Fields" => {
                        fields.iter().skip(1).any(names_one)
                    }
                    _ => names_one(v),
                })
            }
            serde_json::Value::Array(a) => a.iter().any(names_one),
            _ => false,
        }
    }
    let record = crate::common::fcs_record::read_fcs_record(json);
    names_one(&record)
}

/// The operator of a quotation is no name that FCS reads: it rejects `(<@ @>+)`,
/// and its tree has a `Quote` with an `op_Quotation` that nothing in the file
/// spells. A name that we read there would be a line of the manifest.
#[test]
fn a_quotations_own_operator_is_no_name() {
    let source = "module M\nlet x = (<@ @>+)\nlet b = 2\n";
    assert!(cells().iter().any(|cell| cell == source));
    let json = fcs_json(source);
    assert!(json.contains("op_Quotation"));
    assert!(!fcs_reads_a_name(&json));
    for source in [
        "module M\nlet (<@\n @>) a = a\n",
        "module M\nlet x = (<@@ @@>)\n",
    ] {
        assert!(fcs_reads_a_name(&fcs_json(source)), "{source:?}");
    }
}

/// Why we read a name in `source` where FCS reads none, as a note in the
/// manifest: it excuses nothing, as each such cell is a line there.
fn why_invented(source: &str) -> &'static str {
    if source.starts_with("module M\n;\n") {
        "FCS keeps nothing after a leading `;`"
    } else if source.contains(" (^a : (static member ") && !source.contains(": ^a -> ^a") {
        "an unfinished constraint, #2137"
    } else {
        "no known reason"
    }
}

fn grade(source: &str) -> Graded {
    let json = fcs_json(source);
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !crate::common::fcs_parse_had_errors(&json);
    let differs = catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).is_err();
    let difference = differs.then(|| {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        assert!(
            message.contains("parse-verdict divergence for")
                || message.contains("AST divergence for source"),
            "{source:?} panicked outside the differential: {message}"
        );
        match (parse.errors.is_empty(), fcs_accepts) {
            (false, true) => Difference::WeReject,
            (true, false) => Difference::WeAccept,
            (true, true) => Difference::Tree,
            (false, false) => panic!("{source:?} differs with both sides rejecting: {message}"),
        }
    });
    let reads_a_name = parse
        .root
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .any(|t| {
            // With the gap between its two tokens, which `<@@>` doesn't have.
            t.kind() == SyntaxKind::IDENT_TOK
                && t.text().starts_with("<@")
                && t.text().contains(' ')
        });
    let invents_a_name = reads_a_name && !fcs_reads_a_name(&json);
    let ours = our_units(&parse);
    let lost = fcs_units(&json, source)
        .into_iter()
        // The module header is left out: every cell has the same one.
        .filter(|u| !u.key.scope.is_empty())
        .filter(|u| !ours.iter().any(|o| o.key == u.key))
        .map(|u| u.key.to_string())
        .collect();
    Graded {
        fcs_accepts,
        difference,
        invents_a_name,
        reads_a_name,
        lost,
    }
}

fn fcs_json(source: &str) -> String {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    crate::common::fcs_ast_batch(tmp.path())
}

#[test]
fn quotation_operator_names_whole_and_cut_short() {
    use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
    use crate::common::par_map;
    use borzoi_oracle_harness::manifest::Manifest;
    let cells = cells();
    // Every spelling is cut before its `)` (`(<@@ @@>`), in every place.
    for &context in CONTEXTS {
        for &op in OPS {
            let at = context.find("{op}").expect("a context marks its operator");
            let cut = format!("{}{}", &context[..at], op.trim_end_matches(')').trim_end());
            assert!(
                cells.iter().any(|c| c.contains(&format!("{cut}\n"))),
                "no cell cuts {op:?} before its `)` in {context:?}"
            );
        }
    }
    let graded = par_map(cells.len(), |i| grade(&cells[i]));
    let mut accepted = 0;
    let mut wrong = Vec::new();
    let mut divergent = Vec::new();
    let mut lost = Vec::new();
    let mut invented = Vec::new();
    for (source, g) in cells.iter().zip(&graded) {
        if g.fcs_accepts {
            accepted += 1;
        }
        if let Some(difference) = g.difference {
            let allowed = match difference {
                Difference::WeReject => is_recorded_divergence(source),
                Difference::WeAccept | Difference::Tree => false,
            };
            if !allowed {
                wrong.push(format!("{source:?}: {}", difference.name()));
            }
            divergent.push(format!("{source:?} | {}", difference.name()));
        }
        if g.invents_a_name {
            invented.push(format!(
                "{source:?} | reads a name that FCS does not ({})",
                why_invented(source)
            ));
        }
        for key in &g.lost {
            lost.push(format!("{source:?} | loses {key}"));
        }
    }
    // First, so that a run over `main`'s parser (`tools/cst-grid-base.sh`)
    // records its base before the checks below stop it.
    check_no_worse_than_base("quotation_op_name_grid", &lost, &[]);
    assert!(
        wrong.is_empty(),
        "these differ from FCS, and not as recorded:\n{}",
        wrong.join("\n")
    );
    let entries: Vec<String> = divergent
        .iter()
        .chain(&lost)
        .chain(&invented)
        .cloned()
        .collect();
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "quotation_op_name_grid",
        &actual,
        &regenerate("parser_diff_quotation_op_name_grid::"),
    );
    assert!(
        graded.iter().any(|g| g.reads_a_name && !g.fcs_accepts)
            && graded.iter().any(|g| g.reads_a_name && g.fcs_accepts),
        "no cell of one verdict has a quotation operator's name"
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    assert!(
        accepted > 0 && accepted < cells.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        cells.len()
    );
}
