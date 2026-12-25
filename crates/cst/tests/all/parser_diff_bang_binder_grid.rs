//! Differential test (`parser::parse` vs FCS): a `let!` or `use!` with up to
//! two `and!` followers, generated as a grid of the binder keyword × the
//! number of followers × how each binding ends (an `in` with the next part on
//! its line, an `in` and a line break, or a line break alone) × the column of
//! each following line × where the binder sits (an infix operator's right
//! operand on its line, in parentheses alone or as an argument) × the frame
//! around it (a `let` body, or a module-level expression).
//!
//! The lex filter decides which form a binder takes: where it opens a block
//! (after `(`), the keywords arrive as `Virtual::Binder`/`Virtual::AndBang` and
//! FCS reads its block production; where it opens none (an infix operand on
//! the operator's line), they stay raw and FCS reads `BINDER … IN …`
//! (`pars.fsy:4607`) and `AND_BANG … IN moreBinders` (`pars.fsy:4209`), whose
//! `in` is required. A follower indented left of its head leaves the head's
//! context, so one binder group can mix the two forms. The column of each
//! following line is the dimension that moves those decisions.
//!
//! Each cell goes to [`assert_parse_verdicts_match`], so a cell we wrongly
//! reject, wrongly accept, or accept with a divergent tree fails. Nothing here
//! hard-codes which cells FCS accepts.
//!
//! The recovery grid ([`recover_bang_binder_grid_keeps_declarations`]) puts
//! every cell, and every cut of its binder group after each token, before two
//! module-level declarations, and holds the declarations we keep to FCS's:
//! none may be lost where `main`'s parser keeps it.

use crate::common::assert_parse_verdicts_match;
use crate::common::recovery::{fcs_units, our_units};
use std::collections::HashSet;

use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The hole a context's binder group fills.
const HOLE: &str = "@";

/// The head binder keywords.
const BINDERS: &[&str] = &["let!", "use!"];

/// Where the binder group sits, at its [`Frame`]'s column: an infix
/// operator's right operand on the operator's own line (raw keywords), and in
/// parentheses alone and as an application's argument (a block).
const CONTEXTS: &[&str] = &["a + @", "(@)", "f (@)"];

/// The bindings of a group, head first: the pattern and right-hand side after
/// each keyword.
const BINDINGS: &[&str] = &["x = m", "y = n", "z = o"];

/// How a binding ends before what follows it: an `in` with the rest on the
/// line, or a line break, after an `in` or alone, whose next line starts at
/// the column [`Column`] gives.
#[derive(Clone, Copy, Debug)]
enum End {
    In,
    InBreak(Column),
    Break(Column),
}

/// The column of a line after a line break: the enclosing `let r =`'s body's,
/// one left of the head binder (the same column where the binder is right after
/// a `(` that starts the body), the head binder's, and right of it.
#[derive(Clone, Copy, Debug)]
enum Column {
    Body,
    Left,
    Head,
    Right,
}

/// Every way a binding can end.
const ENDS: &[End] = &[
    End::In,
    End::InBreak(Column::Body),
    End::InBreak(Column::Left),
    End::InBreak(Column::Head),
    End::InBreak(Column::Right),
    End::Break(Column::Body),
    End::Break(Column::Left),
    End::Break(Column::Head),
    End::Break(Column::Right),
];

/// What the binder group's line starts with, and its column: the body of a
/// `let r =`, on the line after it at column 4, and a module-level
/// expression at column 0, where a line back at the body's column is the next
/// declaration.
#[derive(Clone, Copy)]
struct Frame {
    head: &'static str,
    column: usize,
}

/// Every frame.
const FRAMES: &[Frame] = &[
    Frame {
        head: "let r =\n    ",
        column: 4,
    },
    Frame {
        head: "",
        column: 0,
    },
];

/// The source of one cell: `context`'s hole filled with `binder`, one binding
/// for each entry of `ends`, the first the head and the rest `and!`
/// followers, each ended as its entry says, then the body `x`.
fn cell(frame: Frame, context: &'static str, binder: &str, ends: &[End]) -> String {
    let parts = cell_parts(frame, context, binder, ends);
    format!("{}{}{}\n", parts.prefix, parts.group, parts.closer)
}

/// A cell in three pieces: the text before the binder group, the group up to
/// and including its body `x`, and what the context puts after it (a `)` or
/// nothing).
struct CellParts {
    prefix: String,
    group: String,
    closer: &'static str,
}

/// [`cell`]'s pieces.
fn cell_parts(frame: Frame, context: &'static str, binder: &str, ends: &[End]) -> CellParts {
    let (before, after) = context.split_once(HOLE).expect("a context has a hole");
    let prefix = format!("{}{before}", frame.head);
    let head_column = prefix.len() - prefix.rfind('\n').map_or(0, |i| i + 1);
    assert!(
        frame.column < head_column,
        "{context:?} leaves no column left of its binder"
    );
    let mut out = String::new();
    for (i, (binding, end)) in BINDINGS.iter().zip(ends).enumerate() {
        out.push_str(if i == 0 { binder } else { "and!" });
        out.push(' ');
        out.push_str(binding);
        let column = |c: Column| match c {
            Column::Body => frame.column,
            Column::Left => head_column - 1,
            Column::Head => head_column,
            Column::Right => head_column + 4,
        };
        match *end {
            End::In => out.push_str(" in "),
            End::InBreak(c) => {
                out.push_str(" in\n");
                out.push_str(&" ".repeat(column(c)));
            }
            End::Break(c) => {
                out.push('\n');
                out.push_str(&" ".repeat(column(c)));
            }
        }
    }
    out.push('x');
    CellParts {
        prefix,
        group: out,
        closer: after,
    }
}

/// Every cell, once: each context, each binder, zero to two followers, and
/// each end for each binding.
fn cells() -> Vec<String> {
    let mut out = Vec::new();
    for_each_cell(|frame, context, binder, ends| out.push(cell(frame, context, binder, ends)));
    let mut seen = HashSet::new();
    out.retain(|source| seen.insert(source.clone()));
    out
}

/// Call `f` with each context, binder and choice of ends, as [`cells`] takes
/// them.
fn for_each_cell(mut f: impl FnMut(Frame, &'static str, &'static str, &[End])) {
    for &frame in FRAMES {
        for context in CONTEXTS {
            for binder in BINDERS {
                for bindings in 1..=BINDINGS.len() {
                    let mut ends = vec![0usize; bindings];
                    loop {
                        let chosen: Vec<End> = ends.iter().map(|&i| ENDS[i]).collect();
                        f(frame, context, binder, &chosen);
                        // Advance the odometer over `ends`.
                        let mut digit = 0;
                        loop {
                            if digit == bindings {
                                break;
                            }
                            ends[digit] += 1;
                            if ends[digit] < ENDS.len() {
                                break;
                            }
                            ends[digit] = 0;
                            digit += 1;
                        }
                        if digit == bindings {
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Cells that diverge from FCS, each with its reason. Each must still
/// diverge, so the list cannot outlive the defect it records.
const KNOWN: &[&str] = &[];

/// Run every cell through the verdict oracle, collecting (rather than stopping
/// at) divergences, and assert both verdicts were exercised.
#[test]
fn diff_bang_binder_grid() {
    let mut total = 0;
    let mut accepted = 0;
    let mut failures = Vec::new();
    let mut known_now_agreeing = Vec::new();
    for source in cells() {
        total += 1;
        let is_known = KNOWN.contains(&source.as_str());
        match catch_unwind_silent(|| assert_parse_verdicts_match(&source)) {
            Ok(verdict) => {
                if verdict {
                    accepted += 1;
                }
                if is_known {
                    known_now_agreeing.push(source);
                }
            }
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                if !is_known {
                    let first_line = message.lines().next().unwrap_or_default().to_owned();
                    failures.push(format!("{source:?}: {first_line}"));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {total} cells diverge from FCS:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        known_now_agreeing.is_empty(),
        "these cells are listed as known divergences but now agree with FCS; \
         remove them from the list:\n{known_now_agreeing:#?}",
    );
    assert!(
        accepted > 0 && accepted < total,
        "the sweep should both accept and reject, but accepted {accepted} of {total}",
    );
}

/// What follows every recovery cell's binder group, on the next line: two
/// module-level declarations, alone, after a stray `;` line, and after a
/// `do ()` declaration. Whatever the group before them does, FCS keeps the
/// declarations.
const TAILS: &[&str] = &[
    "let after = 2\nlet last = 0\n",
    ";\nlet after = 2\nlet last = 0\n",
    "do ()\nlet after = 2\nlet last = 0\n",
];

/// Every recovery cell, once: each grid cell, accepted or rejected, and each
/// grid cell's binder group cut after every token, with and without the
/// context's closing `)`, each before each of [`TAILS`].
fn recovery_cells() -> Vec<String> {
    let mut bodies = Vec::new();
    for_each_cell(|frame, context, binder, ends| {
        let parts = cell_parts(frame, context, binder, ends);
        bodies.push(format!("{}{}{}", parts.prefix, parts.group, parts.closer));
        let token_ends = parts
            .group
            .char_indices()
            .filter(|&(i, c)| {
                !c.is_whitespace()
                    && parts.group[i + c.len_utf8()..]
                        .chars()
                        .next()
                        .is_none_or(char::is_whitespace)
            })
            .map(|(i, c)| i + c.len_utf8());
        for end in token_ends {
            for closer in ["", parts.closer] {
                bodies.push(format!("{}{}{closer}", parts.prefix, &parts.group[..end]));
            }
        }
    });
    let mut seen = HashSet::new();
    bodies.retain(|body| seen.insert(body.clone()));
    bodies
        .iter()
        .flat_map(|body| TAILS.iter().map(move |tail| format!("{body}\n{tail}")))
        .collect()
}

/// Grade one recovery cell. Where FCS accepts it, our verdict and tree must
/// be FCS's: `Err` with the divergence. Otherwise, `Ok` with the declarations
/// FCS keeps that our parse loses (none with its scope, start and kind), one
/// key each: the cell and the declaration's first line. The anonymous
/// module's header unit is left out: it is not a declaration, and a lookup
/// that found it would hide a lost declaration that starts the file.
fn grade_recovery(source: &str) -> Result<Vec<String>, String> {
    let json = {
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        crate::common::fcs_ast_batch(tmp.path())
    };
    let parse = borzoi_cst::parser::parse(source);
    if !crate::common::fcs_parse_had_errors(&json) {
        return match catch_unwind_silent(|| {
            crate::common::assert_verdicts_match_on(source, &json, &parse)
        }) {
            Ok(_) => Ok(Vec::new()),
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                let first_line = message.lines().next().unwrap_or_default().to_owned();
                Err(format!("{source:?}: {first_line}"))
            }
        };
    }
    let ours: Vec<_> = our_units(&parse)
        .into_iter()
        .filter(|u| !u.key.scope.is_empty())
        .collect();
    Ok(fcs_units(&json, source)
        .into_iter()
        .filter(|unit| !unit.key.scope.is_empty() && !ours.iter().any(|o| o.key == unit.key))
        .map(|unit| {
            let line = source[unit.key.start..].lines().next().unwrap_or("");
            format!("{source:?} | loses `{line}`")
        })
        .collect())
}

/// The recovery manifest's and base file's name.
const RECOVERY: &str = "bang_binder_recovery";

/// `text` with every bang keyword spelled as a plain `let` padded to the same
/// width, so every column stays where it was: a recovery cell's plain-`let`
/// twin, or a key of one.
fn plain_let_twin(text: &str) -> String {
    text.replace("let!", "let ")
        .replace("use!", "let ")
        .replace("and!", "let ")
}

/// The keys of `worse` (lost here, kept on `main`) whose cell's plain-`let`
/// twin loses the same declaration. This change leaves plain `let`'s parse
/// alone, so the twin graded here is graded as on `main`: there `main` keeps
/// the declaration only because it fails earlier, on the bang binder itself,
/// and the binder now recovers as its finished twin does
/// (`docs/parser-recovery-oracle.md`, the unfinished-constructs rule).
fn accepted_as_twins(worse: &[&str]) -> Vec<String> {
    let mut twin_losses: HashSet<String> = HashSet::new();
    let mut graded: HashSet<String> = HashSet::new();
    for key in worse {
        let (cell, _) = key.rsplit_once(" | loses ").expect("a recovery key");
        let source: String = parse_debug_string(cell);
        let twin = plain_let_twin(&source);
        if graded.insert(twin.clone())
            && let Ok(keys) = grade_recovery(&twin)
        {
            twin_losses.extend(keys);
        }
    }
    worse
        .iter()
        .filter(|key| twin_losses.contains(&plain_let_twin(key)))
        .map(|key| (*key).to_string())
        .collect()
}

/// The string a `{:?}`-quoted recovery cell spells (`"…"` with `\n` and `\"`
/// escapes, the only ones a cell holds).
fn parse_debug_string(quoted: &str) -> String {
    let inner = quoted
        .strip_prefix('"')
        .and_then(|q| q.strip_suffix('"'))
        .expect("a quoted cell");
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => panic!("a trailing backslash in {quoted}"),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The recovery grid: where FCS accepts a cell, our verdict and tree are
/// FCS's; where it rejects one, each declaration FCS keeps must be ours too,
/// in the same scope and of the same kind. Every lost declaration is pinned in
/// the manifest, and none may be where `main`'s parser keeps it
/// (`check_no_worse_than_base`).
#[test]
fn recover_bang_binder_grid_keeps_declarations() {
    use borzoi_oracle_harness::manifest::Manifest;
    let cells = recovery_cells();
    assert!(
        cells.len() > 10_000,
        "the recovery grid shrank to {} cells",
        cells.len()
    );
    let mut lost = Vec::new();
    let mut clean_divergences = Vec::new();
    for source in &cells {
        match grade_recovery(source) {
            Ok(keys) => lost.extend(keys),
            Err(divergence) => clean_divergences.push(divergence),
        }
    }
    let actual = Manifest::from_entries(lost.clone()).expect("one line per cell and declaration");
    crate::common::corpus_manifest::check_manifest(
        RECOVERY,
        &actual,
        &crate::common::corpus_manifest::regenerate(
            "parser_diff_bang_binder_grid::recover_bang_binder_grid_keeps_declarations",
        ),
    );
    let worse = crate::common::corpus_manifest::not_in_base(RECOVERY, &lost);
    let worse: Vec<&str> = worse.iter().map(String::as_str).collect();
    let accepted = accepted_as_twins(&worse);
    let accepted: Vec<&str> = accepted.iter().map(String::as_str).collect();
    crate::common::corpus_manifest::check_no_worse_than_base(RECOVERY, &lost, &accepted);
    // Last, so that `tools/cst-grid-base.sh` writes `main`'s base before
    // `main`'s parser, which rejects clean cells, fails here.
    assert!(
        clean_divergences.is_empty(),
        "{} recovery cells FCS accepts diverge from it:\n{}",
        clean_divergences.len(),
        clean_divergences.join("\n"),
    );
}
