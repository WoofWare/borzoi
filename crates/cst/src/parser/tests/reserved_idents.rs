//! FS0046 "The identifier '…' is reserved for future use by F#".
//!
//! F#'s ML-compatibility reserved words (`break`, `sealed`, `tailcall`, … — see
//! [`crate::lexer::RESERVED_IDENTS`]) lex as ordinary identifiers, but FCS's
//! `KeywordOrIdentifierToken` emits a *warning* for each occurrence before
//! handing the parser an `IDENT` (`dotnet/fsharp/src/Compiler/SyntaxTree/LexHelpers.fs`).
//! So `ParseHadErrors` stays false; we surface the warning on `Parse::warnings`
//! (not `errors`) — see [`super::super::reserved_ident_diagnostics`].
//!
//! Cross-checked against FCS's *acceptance* by the differential suite in
//! `tests/all/parser_diff_reserved_idents.rs`; these are the local-only tests for
//! the warning payload and the negative cases the differential helper (which
//! ignores warnings) can't express.

use super::super::*;

/// The (message, span) of every reserved-identifier warning emitted for `source`.
fn reserved_warnings(source: &str) -> Vec<(String, std::ops::Range<usize>)> {
    parse(source)
        .warnings
        .into_iter()
        .filter(|w| w.message.contains("reserved for future use"))
        .map(|w| (w.message, w.span))
        .collect()
}

#[test]
fn reserved_let_binding_warns_at_the_word() {
    // `let break = 10` — the word is bytes 4..9.
    assert_eq!(
        reserved_warnings("let break = 10\n"),
        vec![(
            "The identifier 'break' is reserved for future use by F#".to_string(),
            4..9,
        )],
    );
    // A warning, never an error — `ParseHadErrors` (our `errors`) stays clean.
    assert!(parse("let break = 10\n").errors.is_empty());
}

#[test]
fn every_reserved_word_warns() {
    for word in crate::lexer::RESERVED_IDENTS {
        let source = format!("let {word} = 10\n");
        let warns = reserved_warnings(&source);
        assert_eq!(
            warns.len(),
            1,
            "expected one warning for {word:?}: {warns:?}"
        );
        assert!(
            warns[0].0.contains(&format!("'{word}'")),
            "warning {:?} should name {word:?}",
            warns[0].0,
        );
        assert!(parse(&source).errors.is_empty(), "{word:?} must not error",);
    }
}

#[test]
fn multiple_reserved_words_each_warn() {
    // Two reserved words → two warnings, one per occurrence, in source order.
    let warns = reserved_warnings("let f sealed pure = 1\n");
    assert_eq!(warns.len(), 2, "{warns:?}");
    assert_eq!(warns[0].1, 6..12); // `sealed`
    assert_eq!(warns[1].1, 13..17); // `pure`
}

#[test]
fn backtick_quoted_reserved_word_does_not_warn() {
    // ``break`` is an explicit quoted identifier (a `Token::QuotedIdent`), not a
    // bare reserved word — FCS issues no FS0046.
    assert!(reserved_warnings("let ``break`` = 10\n").is_empty());
}

#[test]
fn reserved_word_in_inactive_region_does_not_warn() {
    // Inside a false `#if`, the word never lexes to `Token::Ident`, so no warning
    // — matching FCS, which doesn't lex inactive code.
    let source = "#if UNDEFINED\nlet break = 10\n#endif\nlet x = 1\n";
    assert!(reserved_warnings(source).is_empty(), "{source:?}");
}

#[test]
fn reserved_word_as_substring_of_ident_does_not_warn() {
    // `breakpoint` / `sealedThing` are ordinary identifiers that merely *contain*
    // a reserved word — the scan matches whole lexemes only.
    assert!(reserved_warnings("let breakpoint = 1\n").is_empty());
    assert!(reserved_warnings("let sealedThing = 1\n").is_empty());
}

#[test]
fn reserved_word_immediately_followed_by_hash_does_not_warn() {
    // FCS lexes `break#` as one `ident '#'` lexeme and looks *that* up — `break#`
    // isn't reserved, so it emits only FS1141, no FS0046 (verified via fcs-dump).
    assert!(reserved_warnings("let y = break#\n").is_empty());
    // A space breaks the composite: `break #` lexes `break` (→ FS0046) then `#`.
    assert_eq!(reserved_warnings("let y = break #\n").len(), 1);
}

#[test]
fn reserved_word_followed_by_bang_warns_over_the_whole_lexeme() {
    // FCS's `ident '!'` rule looks up the *trimmed* `break` (so FS0046 fires
    // alongside FS1141) but keeps the full `break!` `LexemeRange`. Verified via
    // fcs-dump: `break!` → FS0046 over cols 8..14 (the `!` included).
    let warns = reserved_warnings("let y = break! x\n");
    assert_eq!(warns.len(), 1, "{warns:?}");
    assert_eq!(warns[0].1, 8..14); // `break!`, bang included

    // A space breaks the composite: the warning covers just `break`.
    let spaced = reserved_warnings("let y = break ! x\n");
    assert_eq!(spaced.len(), 1, "{spaced:?}");
    assert_eq!(spaced[0].1, 8..13); // `break`
}

#[test]
fn reserved_word_glued_to_multichar_bang_op_warns_over_one_bang() {
    // FCS's `ident '!'` consumes exactly one `!`, and so does our identifier
    // token: `break!!` is `break!` then `!`, so FS0046 spans `break!` (cols
    // 8..14) — verified via fcs-dump for `!!`, `!=`, `!+`.
    for src in [
        "let y = break!! x\n",
        "let y = break!= x\n",
        "let y = break!+ x\n",
    ] {
        let warns = reserved_warnings(src);
        assert_eq!(warns.len(), 1, "{src:?}: {warns:?}");
        assert_eq!(warns[0].1, 8..14, "{src:?}"); // `break!`, one bang only
    }
}

/// FCS hides a warning whose number the file's own `#nowarn` turns off on a
/// line before the warning's (`WarnScopes.fs`, applied by
/// `CompilerDiagnostics.fs`' `AdjustSeverity`).
#[test]
fn a_nowarn_hides_the_reserved_identifier_warning() {
    assert_eq!(
        reserved_warnings("#nowarn \"46\"\nlet break = 10\n"),
        vec![]
    );
}

/// A `#warnon` closes the `#nowarn`'s scope, so a warning after it is shown
/// again, from 10.0 (below it a top-level `#warnon` is only an error).
#[test]
fn a_warnon_closes_the_nowarn_scope() {
    let source = "#nowarn \"46\"\n#warnon \"46\"\nlet break = 10\n";
    for lang in [
        LanguageVersion::V10_0,
        LanguageVersion::V11_0,
        LanguageVersion::Preview,
    ] {
        let warnings = at(source, lang).warnings;
        assert_eq!(
            warnings.iter().map(|w| w.span.clone()).collect::<Vec<_>>(),
            vec![30..35],
            "{lang}: {warnings:?}"
        );
    }
    // Below 10.0 the `#warnon` is ignored (it is an error), so the scope
    // stays open.
    let parse = at(source, LanguageVersion::V9_0);
    assert!(parse.warnings.is_empty(), "{:?}", parse.warnings);
    assert!(!parse.errors.is_empty());
}

/// The offside warning FS0058 is added last of all the warnings, and is hidden
/// too; the FS0010 error beside it stays.
#[test]
fn a_nowarn_hides_the_offside_warning_but_not_the_error() {
    let source = "#nowarn \"58\"\nlet f = function\n";
    let parse = at(source, LanguageVersion::V7_0);
    assert!(parse.warnings.is_empty(), "{:?}", parse.warnings);
    assert!(!parse.errors.is_empty());
    // Without the directive the warning is there.
    let unsilenced = at("let f = function\n", LanguageVersion::V7_0);
    assert!(!unsilenced.warnings.is_empty());
}

fn at(source: &str, lang: LanguageVersion) -> Parse {
    let symbols = std::collections::HashSet::new();
    parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &symbols,
            lang,
        },
    )
}

/// FCS's `ident '!'` and `ident '#'` rules (`lex.fsl`) take an identifier and
/// one glued suffix as one lexeme, and report FS1141 over it.
#[test]
fn a_glued_suffix_is_part_of_the_identifier_and_reports_fs1141() {
    let fs1141 = |source: &str| -> Vec<(String, std::ops::Range<usize>)> {
        parse(source)
            .errors
            .into_iter()
            .filter(|e| e.message.starts_with("Identifiers followed by"))
            .map(|e| (e.message, e.span))
            .collect()
    };
    let bang = "Identifiers followed by '!' are reserved for future use".to_string();
    let hash = "Identifiers followed by '#' are reserved for future use".to_string();
    let parsed = parse("let x = a!p\n");
    assert_eq!(
        parsed
            .errors
            .iter()
            .map(|e| (e.message.clone(), e.span.clone()))
            .collect::<Vec<_>>(),
        vec![(bang.clone(), 8..10)]
    );
    assert_eq!(fs1141("let x = foo#\n"), vec![(hash, 8..12)]);
    // `break!` is FS1141 and FS0046, both over the whole lexeme.
    assert_eq!(fs1141("let y = break! x\n"), vec![(bang, 8..14)]);
    // `let!` is FCS's `BINDER`, not a suffixed identifier.
    assert_eq!(
        fs1141("let f () = async {\n    let! x = async { return 1 }\n    return x }\n"),
        vec![]
    );
}

/// FCS's `__token_*` words are its offside tokens. FCS's grammar accepts a few
/// uses of them (`() __token_OBLOCKSEP 1`); we reject every use on purpose, as
/// a parse error over the word, which the lexical scan reports whatever the
/// productions recover to.
#[test]
fn an_offside_keyword_is_an_error_over_the_word() {
    let lexical = |source: &str| -> Vec<std::ops::Range<usize>> {
        parse(source)
            .errors
            .into_iter()
            .filter(|e| e.message.starts_with("'__token_"))
            .map(|e| e.span)
            .collect()
    };
    assert_eq!(lexical("let __token_ODO = 1\n"), vec![4..15]);
    assert_eq!(lexical("let x = __token_OEND\n"), vec![8..20]);
    assert_eq!(lexical("let x = f __token_constraint 1\n"), vec![10..28]);
    // No token in a comment, in dead code, or in a condition, where FCS
    // reports nothing either.
    for source in [
        "let x = 1 // __token_ODO\n",
        "#if FOO\nlet __token_ODO = 1\n#endif\n",
        "#if __token_ODO\nlet x = 1\n#endif\n",
        "let ``__token_ODO`` = 1\n",
    ] {
        assert_eq!(parse(source).errors, vec![], "{source:?}");
    }
}

/// A `~` that is a whole operator run is FCS's `RESERVED` token: its lexer
/// reports FS3563 over it (`lex.fsl`'s `"~"`, `lexInvalidIdentifier`).
#[test]
fn a_lone_tilde_is_not_a_valid_identifier() {
    let errors = |source: &str| -> Vec<(String, std::ops::Range<usize>)> {
        parse(source)
            .errors
            .into_iter()
            .map(|e| (e.message, e.span))
            .collect()
    };
    let fs3563 = "This is not a valid identifier".to_string();
    let got = errors("let x = foo~\n");
    assert!(got.contains(&(fs3563.clone(), 11..12)), "{got:?}");
    // A longer operator that starts with `~` is no `RESERVED`.
    assert!(!errors("let x = ~~~1\n").iter().any(|(m, _)| *m == fs3563));
}
