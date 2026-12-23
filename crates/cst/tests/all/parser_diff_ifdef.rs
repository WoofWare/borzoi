//! Differential test (`parser::parse` vs FCS): conditional compilation —
//! `#if`/`#else`/`#elif`/`#endif` branch selection (with and without defined
//! symbols) and `#nowarn`/`#line` trivia. Split out of the former monolithic
//! `parser_diff.rs`.

use crate::common::{
    assert_asts_match, assert_asts_match_allow_errors, assert_asts_match_with_defines,
};

// ---- conditional compilation (stage C3, docs/completed/parser-ifdef-plan.md) ---------
//
// `fcs-dump ast` parses with no `--define` flags, so every `#if <ident>` is
// false and the active branch is the `#else` / post-`#endif` code. Our parser
// uses an empty symbol set (`parse`), so it selects the same branch — the two
// agree by construction. The directive lines and dead branches are trivia, so
// the projected AST is exactly that of the active branch.

/// `#if FOO … #else … #endif` with `FOO` undefined selects the `#else` arm.
#[test]
fn diff_ast_ifdef_else_selected() {
    assert_asts_match("#if FOO\nlet x = 1\n#else\nlet y = 2\n#endif\n");
}

/// `#if FOO … #endif` (no `#else`): the dead then-branch contributes nothing;
/// only the code after `#endif` is active.
#[test]
fn diff_ast_ifdef_no_else_then_dead() {
    assert_asts_match("#if FOO\nlet x = 1\n#endif\nlet z = 3\n");
}

/// `#elif` chain, all conditions false → the `#else` arm is active.
#[test]
fn diff_ast_ifdef_elif_chain_falls_to_else() {
    assert_asts_match("#if FOO\nlet x = 1\n#elif BAR\nlet y = 2\n#else\nlet z = 3\n#endif\n");
}

/// Nested `#if` inside a dead branch is wholly inactive; the outer `#else`
/// is active.
#[test]
fn diff_ast_ifdef_nested_in_dead_branch() {
    assert_asts_match("#if FOO\n#if BAR\nlet x = 1\n#endif\n#else\nlet y = 2\n#endif\n");
}

/// A directive splitting an expression: the binding RHS comes from the active
/// `#else` arm (`2`), with the `#if`/dead-`1`/`#else` lines as trivia. Exercises
/// the offside layer across the inactive gap.
#[test]
fn diff_ast_ifdef_inside_let_rhs() {
    assert_asts_match("let x =\n#if FOO\n    1\n#else\n    2\n#endif\n");
}

/// `#nowarn` in active code is a trivia directive (FCS's `WARN_DIRECTIVE`
/// hidden token), not an AST node — the projected AST is just the `let`.
#[test]
fn diff_ast_nowarn_is_trivia() {
    assert_asts_match("#nowarn \"40\"\nlet x = 1\n");
}

/// `#warnon` is the symmetric warning-scope trivia directive.
#[test]
fn diff_ast_warnon_is_trivia() {
    assert_asts_match("#warnon \"40\"\nlet x = 1\n");
}

/// `#line` in active code is a trivia directive (FCS's `HASH_LINE`), not an
/// AST node.
#[test]
fn diff_ast_line_directive_is_trivia() {
    assert_asts_match("#line 1 \"orig.fs\"\nlet x = 1\n");
}

/// A malformed `#if` condition — `*COMPILED*` is not a valid preprocessor
/// expression — is an error on *both* sides (FCS emits FS3182/FS3184; we emit
/// a directive-condition parse error). FCS treats the bad condition as false,
/// so the dead `#if` arm contributes nothing and only `exit 1` is active; the
/// projected ASTs must still match. Mirrors FCS's
/// `Conformance/LexicalAnalysis/ConditionalCompilation/E_MustBeIdent01.fs`.
#[test]
fn diff_ast_ifdef_malformed_condition_is_error() {
    assert_asts_match_allow_errors("#if *COMPILED*\nexit 0\n#endif\nexit 1\n");
}

// ---- conditional compilation with defined symbols (stage C4) ---------------
//
// `fcs-dump ast <file> SYM…` defines each `SYM`, and our parser parses with
// the same `{SYM…}`, so `#if SYM` selects the *then* branch on both sides.
// The symmetric counterpart to the undefined-symbol fixtures above.

/// `#if FOO … #else … #endif` with `FOO` defined selects the *then* arm.
#[test]
fn diff_ast_ifdef_then_selected_when_defined() {
    assert_asts_match_with_defines("#if FOO\nlet x = 1\n#else\nlet y = 2\n#endif\n", &["FOO"]);
}

/// `#if FOO … #endif` (no `#else`) with `FOO` defined: the then-branch is
/// active, plus the code after `#endif`.
#[test]
fn diff_ast_ifdef_then_active_no_else() {
    assert_asts_match_with_defines("#if FOO\nlet x = 1\n#endif\nlet z = 3\n", &["FOO"]);
}

// No defined-symbol `#elif` fixture: FCS's `fcs-dump ast` parses with its
// default editing language version, which does not enable
// `LanguageFeature.PreprocessorElif` — it rejects `#elif` as an unknown
// directive and treats every `#elif` arm as inactive (verified: `#if FOO
// (false) / #elif BAR (BAR defined) / #endif` selects *neither* branch under
// FCS). Our parser implements modern-F# `#elif`, so a defined-symbol elif
// fixture would diverge on the dump config, not on parser correctness.
// Enabling the feature in the dump would mean threading a language version
// through every `ast` dump and re-validating all the non-directive fixtures —
// disproportionate for this optional stage. The shared falls-through-to-`#else`
// behaviour is already pinned by `diff_ast_ifdef_elif_chain_falls_to_else`.

/// Nested `#if`, both symbols defined → the innermost then-branch is active.
#[test]
fn diff_ast_ifdef_nested_both_defined() {
    assert_asts_match_with_defines(
        "#if FOO\n#if BAR\nlet x = 1\n#endif\n#endif\nlet z = 3\n",
        &["FOO", "BAR"],
    );
}

/// A line-start `#else` or `#endif` followed on its line by something other
/// than white space or a `//` comment, graded against FCS on the raw tokens,
/// the verdict and the spans of the preprocessor's diagnostics (#1335).
///
/// The grid crosses the two keywords, what follows them (each operator
/// character but `~`, whose token the harness names otherwise (#1321), `#`, a
/// bracket, a spaced word, a word after a tab, and non-ASCII characters that
/// are no part of an identifier), what comes
/// before the `#` (nothing, spaces, a tab), and four states: no `#if` open, a
/// live branch, a dead branch at depth 0, and a dead branch nested one deeper.
/// `#if` and `#elif` with the same text after them are controls, graded on
/// the tokens and the verdict alone: the spans of their own diagnostics
/// differ from FCS's (an indented one starts at the line, FCS's at the `#`
/// or the condition), a divergence of their rules, not this one's. One more
/// control is pinned as known and required still to diverge: an `#elif` whose
/// condition does not parse in a branch nested in dead code, which FCS still
/// evaluates and reports, and we do not. It is a verdict alone: the tokens
/// agree.
///
/// By `lex.fsl`: with no `#if` open the keyword (with its white space) is an
/// error and lexing goes on after it; with a frame open the rest of the line
/// is FS1171 and lexing resumes live, whatever the branch; in dead code the
/// directive competes with the word rule `[^ ' ' '\n' '\r']+`, so `#endif!`
/// and `#endif<TAB>X` are text there unless spaces indent the line.
#[test]
fn diff_else_endif_with_trailing_text_grid() {
    use crate::common::{
        NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors,
        fcs_tokens_raw_batch, fmt_token, is_trivia, par_map, parse_fcs_dump, rust_kind_name,
    };
    use borzoi_cst::directives::{PreprocError, lex_with_symbols};
    use std::collections::{BTreeSet, HashSet};
    use std::io::Write;

    /// FCS's messages for the preprocessor diagnostics graded here. Its parser
    /// reports a `LEX_FAILURE` as FS0010 with the place appended (`… in
    /// implementation file`), so these are prefixes.
    const PREPROCESSOR_MESSAGES: &[&str] = &[
        "#else has no matching #if",
        "#endif has no matching #if",
        "#endif required for #else",
        "#elif has no matching #if",
        "Expected single line comment or end of line",
        "Incomplete conditional. Expected '#endif' or '#else'",
        "#if directive should be immediately followed by an identifier",
        "#elif directive should be immediately followed by an identifier",
        "#elif is not allowed after #else",
        "Unexpected character '",
        "Unexpected token '",
        "Incomplete preprocessor expression",
        "Missing token '",
    ];
    const KEYWORDS: &[&str] = &["#else", "#endif", "#if", "#elif"];
    const FOLLOWING: &[&str] = &[
        "!", "$", "%", "&", "*", "+", "-", ".", "/", "<", "=", ">", "?", "@", "^", "|", ":", "#",
        "(", "[", "{", " X", " (", "\tX", " X Y",
        // A symbol, a space, a digit that is no decimal digit, an enclosing
        // mark, a line separator and a supplementary-plane character.
        "→", "\u{a0}", "²", "\u{20dd}", "\u{2028}", "😀",
    ];
    const INDENTS: &[&str] = &["", "  ", "\t"];
    // `@` is the line under test; nothing is defined, so `#if !U` is live.
    const STATES: &[&str] = &[
        "@\nlet x = 1\n",
        "#if !U\n@\nlet x = 1\n#endif\nlet y = 2\n",
        "#if U\n@\nlet x = 1\n#endif\nlet y = 2\n",
        "#if U\n#if A\n@\nlet x = 1\n#endif\n#endif\nlet y = 2\n",
    ];
    let mut cells: Vec<(String, bool)> = Vec::new();
    for state in STATES {
        for keyword in KEYWORDS {
            for following in FOLLOWING {
                for indent in INDENTS {
                    let control = matches!(*keyword, "#if" | "#elif");
                    let source = state.replace('@', &format!("{indent}{keyword}{following}"));
                    cells.push((source, control));
                }
            }
        }
    }
    // Whether we reject the source and whether FCS does, once the tokens and
    // (but for a control) the diagnostics' spans agree.
    let grade = |source: &str, control: bool| -> Result<(bool, bool), String> {
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
        let mut ours = Vec::new();
        let mut our_spans = BTreeSet::new();
        for (tok, span) in lex_with_symbols(source, &HashSet::new()) {
            match tok {
                Ok(tok) if is_trivia(&tok) => {}
                Ok(tok) => ours.push(NormalisedToken {
                    kind: rust_kind_name(&tok),
                    start: span.start,
                    end: span.end,
                }),
                // A non-ASCII character lexed after the keyword is its own
                // lex error, whose span the lexer's grids grade.
                Err(PreprocError::Lex(_)) if !source[span.clone()].is_ascii() => {}
                Err(PreprocError::Lex(e)) => return Err(format!("{source:?}: lex error {e:?}")),
                Err(e) => {
                    let r = e.reporting_span(span);
                    our_spans.insert((r.start, r.end));
                }
            }
        }
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        if ours != fcs_tokens {
            return Err(format!(
                "{source:?}: tokens differ\n  rust: {}\n  fcs:  {}",
                show(&ours),
                show(&fcs_tokens)
            ));
        }
        let json = fcs_ast_batch(tmp.path());
        let fcs_spans: BTreeSet<(usize, usize)> = fcs_all_diagnostics(&json, source)
            .into_iter()
            .filter(|(_, message, _)| PREPROCESSOR_MESSAGES.iter().any(|m| message.starts_with(m)))
            .map(|(span, _, _)| (span.start, span.end))
            .collect();
        if !control && our_spans != fcs_spans {
            return Err(format!(
                "{source:?}: preprocessor diagnostics differ\n  rust: {our_spans:?}\n  fcs:  {fcs_spans:?}"
            ));
        }
        let we_reject = !borzoi_cst::parser::parse(source).errors.is_empty();
        Ok((we_reject, fcs_parse_had_errors(&json)))
    };
    /// The line under test of `source` when it is in `state`, unindented.
    fn line_after<'s>(source: &'s str, state: &str) -> Option<&'s str> {
        let prefix = state.split('@').next().expect("a state has its line");
        source
            .strip_prefix(prefix)
            .map(|line| line.trim_start_matches([' ', '\t']))
    }
    // Whether we reject a source on whose verdict FCS is known to differ.
    let known = |source: &str| -> Option<bool> {
        line_after(source, STATES[3])
            .is_some_and(|line| line.starts_with("#elif (") || line.starts_with("#elif X Y"))
            .then_some(false)
    };
    let failures: Vec<String> = par_map(cells.len(), |i| -> Result<(), String> {
        let (source, control) = &cells[i];
        let (ours, fcs) = grade(source, *control)?;
        let expected = known(source);
        if expected.is_none_or(|we_reject| we_reject == ours) && (ours != fcs) == expected.is_some()
        {
            Ok(())
        } else {
            Err(format!(
                "{source:?}: we reject: {ours}, FCS rejects: {fcs}, known: {expected:?}"
            ))
        }
    })
    .into_iter()
    .filter_map(Result::err)
    .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}

/// A line-start directive keyword with an identifier character glued after it
/// is no directive but a longer word, ASCII or not: graded against FCS on the
/// verdict and on the tokens after the line. (FCS's token for the line itself,
/// `HASH_IDENT`, is ours in two pieces and has no public kind.) The line is
/// indented only in dead code, whose rules turn on it: in live code, what an
/// indented unknown directive does to the layout is not about where its word
/// ends.
///
/// Pinned as known, and required still to diverge: `#else` and `#endif`
/// indented by spaces in a dead branch. FCS's dead-code rules have no such
/// longer word, so there the keyword acts, and the rest is FS1171: it reads
/// the lines after it that we leave dead, and rejects the source we accept.
#[test]
fn diff_directive_keyword_with_glued_identifier_character() {
    use crate::common::{
        NormalisedToken, fcs_ast_batch, fcs_parse_had_errors, fcs_tokens_raw_batch, fmt_token,
        is_trivia, par_map, parse_fcs_dump, rust_kind_name,
    };
    use borzoi_cst::directives::lex_with_symbols;
    use std::collections::HashSet;
    use std::io::Write;

    const FOLLOWING: &[&str] = &["5", "_", "'", "é", "\u{301}", "\u{663}", "\u{203f}"];
    // Each state's text before the line, whether the line is dead, and the
    // text after it.
    const STATES: &[(&str, bool, &str)] = &[
        ("", false, "let x = 1\n"),
        ("#if !U\n", false, "let x = 1\n#endif\nlet y = 2\n"),
        ("#if U\n", true, "let x = 1\n#endif\nlet y = 2\n"),
        (
            "#if U\n#if A\n",
            true,
            "let x = 1\n#endif\n#endif\nlet y = 2\n",
        ),
    ];
    let mut cells: Vec<(String, usize, bool)> = Vec::new();
    for (before, dead, after) in STATES {
        for keyword in ["#else", "#endif", "#if", "#elif"] {
            for following in FOLLOWING {
                let indents: &[&str] = if *dead { &["", "  ", "\t"] } else { &[""] };
                for &indent in indents {
                    let head = format!("{before}{indent}{keyword}{following}\n");
                    let known = *dead && indent == "  " && matches!(keyword, "#else" | "#endif");
                    cells.push((format!("{head}{after}"), head.len(), known));
                }
            }
        }
    }
    let grade = |source: &str, from: usize, known: bool| -> Result<(), String> {
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let mut fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
        fcs.retain(|t| t.start >= from);
        let ours: Vec<NormalisedToken> = lex_with_symbols(source, &HashSet::new())
            .filter(|(_, span)| span.start >= from)
            .filter_map(|(tok, span)| {
                let tok = tok.ok().filter(|t| !is_trivia(t))?;
                Some(NormalisedToken {
                    kind: rust_kind_name(&tok),
                    start: span.start,
                    end: span.end,
                })
            })
            .collect();
        let we_reject = !borzoi_cst::parser::parse(source).errors.is_empty();
        let fcs_rejects = fcs_parse_had_errors(&fcs_ast_batch(tmp.path()));
        let as_expected = if known {
            let read_the_dead_lines = fcs.first().is_some_and(|t| t.start == from)
                && ours.first().is_some_and(|t| t.start > from)
                && fcs.ends_with(&ours);
            read_the_dead_lines && fcs_rejects && !we_reject
        } else {
            ours == fcs && we_reject == fcs_rejects
        };
        if as_expected {
            return Ok(());
        }
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        Err(format!(
            "{source:?} (known to diverge: {known})\n  rust: rejects: {we_reject}, {}\n  \
             fcs:  rejects: {fcs_rejects}, {}",
            show(&ours),
            show(&fcs)
        ))
    };
    let failures: Vec<String> = par_map(cells.len(), |i| {
        let (source, from, known) = &cells[i];
        grade(source, *from, *known)
    })
    .into_iter()
    .filter_map(Result::err)
    .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}

/// What a lone carriage return does beside a directive, against FCS on the
/// tokens and the verdict. In dead code it is text, so a directive after one
/// does not start a line and is text too. Straight after a directive it is
/// FS1171, as trailing text is, and lexing goes on live.
///
/// The grid crosses the `#if` state with what comes before the directive's
/// line, the directive, and the end of its line. A lone carriage return in
/// live code away from a directive is left out: FCS rejects it there and we
/// read a line break.
#[test]
fn diff_directive_beside_each_line_end() {
    use crate::common::{
        NormalisedToken, fcs_ast_batch, fcs_parse_had_errors, fcs_tokens_raw_batch, fmt_token,
        is_trivia, par_map, parse_fcs_dump, rust_kind_name,
    };
    use borzoi_cst::directives::lex_with_symbols;
    use std::collections::HashSet;
    use std::io::Write;

    // The text before, whether it leaves dead code, and the text after.
    const STATES: &[(&str, bool, &str)] = &[
        ("", false, "let x = 1\n"),
        ("#if !U\n", false, "let x = 1\n#endif\nlet y = 2\n"),
        ("#if U\n", true, "let x = 1\n#endif\nlet y = 2\n"),
        ("#if U\r", false, "let x = 1\n#endif\nlet y = 2\n"),
        (
            "#if U\n#if A\n",
            true,
            "let x = 1\n#endif\n#endif\nlet y = 2\n",
        ),
        ("#if U\n#if A\r", false, "let x = 1\n#endif\nlet y = 2\n"),
    ];
    const LIVE_BEFORE: &[&str] = &["", "let a = 0\n"];
    const DEAD_BEFORE: &[&str] = &[
        "",
        "x\n",
        "x\r\n",
        "x\r",
        "\r",
        "\r\r",
        "\n\r",
        "#endif!\r",
        "#nowarn \"40\"\r",
    ];
    const LINES: &[&str] = &[
        "#if A",
        "#if A // c",
        "#if (",
        "#if",
        "#elif !U",
        "#else",
        "#else X",
        "#else!",
        "#endif",
        "#endif X",
        "#endif!",
        "  #else",
        "  #endif!",
    ];
    let mut cells = Vec::new();
    for (open, dead, after) in STATES {
        for before in if *dead { DEAD_BEFORE } else { LIVE_BEFORE } {
            for line in LINES {
                for end in ["\n", "\r\n", "\r"] {
                    cells.push(format!("{open}{before}{line}{end}{after}"));
                }
            }
        }
    }
    let failures: Vec<String> = par_map(cells.len(), |i| -> Result<(), String> {
        let source = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
        let ours: Vec<NormalisedToken> = lex_with_symbols(source, &HashSet::new())
            .filter_map(|(tok, span)| {
                let tok = tok.ok().filter(|t| !is_trivia(t))?;
                Some(NormalisedToken {
                    kind: rust_kind_name(&tok),
                    start: span.start,
                    end: span.end,
                })
            })
            .collect();
        let we_reject = !borzoi_cst::parser::parse(source).errors.is_empty();
        let fcs_rejects = fcs_parse_had_errors(&fcs_ast_batch(tmp.path()));
        if ours == fcs && we_reject == fcs_rejects {
            return Ok(());
        }
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        Err(format!(
            "{source:?}\n  rust: rejects: {we_reject}, {}\n  fcs:  rejects: {fcs_rejects}, {}",
            show(&ours),
            show(&fcs)
        ))
    })
    .into_iter()
    .filter_map(Result::err)
    .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}
