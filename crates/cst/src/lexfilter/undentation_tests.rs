//! Equivalence tests for the cache-accelerated `undentation_limit`.
//!
//! `Filter::undentation_limit` is made linear by jumping over maximal runs of
//! "pure-skip" offside contexts via the `undentation_skip` cache instead of
//! stepping through them one at a time. Passing `skip: None` turns the jump off,
//! leaving the stepwise walk — the behavioural spec — as the **reference
//! oracle** [`undentation_limit_reference`]; a property test asserts the two
//! agree for arbitrary offside stacks, `new_ctxt`, `strict` and language-version
//! gates.
//!
//! The corpus diff can't catch a deep-walk divergence (real source is shallow),
//! so this generator-driven equivalence check is the real correctness gate for
//! the optimisation: a mismatch means the jump (or the skip cache) is wrong.

use super::*;
use proptest::prelude::*;

thread_local! {
    /// Number of contexts examined by the offside walk on this test thread.
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A concrete `Filter` instantiation, only used to name the pure associated
/// functions `undentation_limit` / `is_pure_skip` (neither touches the
/// borrow `'a`). Never constructed.
type RefFilter = Filter<'static>;

/// Every gate on: the language versions from F# 6.0 up.
const ALL_GATES: UndentationGates = UndentationGates {
    relax_whitespace: true,
    relax_whitespace2: true,
};

/// The stepwise walk: `Filter::undentation_limit` with the skip-cache jump off.
fn undentation_limit_reference(
    gates: UndentationGates,
    strict: bool,
    new_ctxt: &Context,
    stack: &[Context],
) -> PositionWithColumn {
    RefFilter::undentation_limit(gates, strict, new_ctxt, stack, None)
}
/// Rebuild the `undentation_skip` cache for a stand-alone stack, mirroring
/// `Filter::push_undentation_skip` applied in push order.
fn build_skip(stack: &[Context]) -> Vec<u32> {
    let mut skip: Vec<u32> = Vec::with_capacity(stack.len());
    for (i, ctxt) in stack.iter().enumerate() {
        let entry = if RefFilter::is_pure_skip(ctxt) {
            if i == 0 { u32::MAX } else { skip[i - 1] }
        } else {
            i as u32
        };
        skip.push(entry);
    }
    skip
}

fn assert_cache_matches(
    strict: bool,
    new_ctxt: &Context,
    stack: &[Context],
    expected: PositionWithColumn,
    expected_visits: usize,
) {
    let skip = build_skip(stack);
    VISITS.set(0);
    let cached = RefFilter::undentation_limit(ALL_GATES, strict, new_ctxt, stack, Some(&skip));
    let visits = VISITS.get();
    let reference = undentation_limit_reference(ALL_GATES, strict, new_ctxt, stack);
    assert_eq!(cached, reference, "strict={strict} new_ctxt={new_ctxt:?}");
    assert_eq!(cached, expected);
    assert_eq!(visits, expected_visits, "strict={strict}");
}

// ---- generators ---------------------------------------------------------

fn pos_strategy() -> impl Strategy<Value = Pos> {
    // Only `col` decides the limit; keep it small so many contexts share /
    // straddle columns. `line` is carried through to the returned
    // `PositionWithColumn` (it feeds the FS0058 message), so vary it enough
    // that a wrong-context `pos` shows up in the equivalence check.
    (1u32..3, 0u32..12).prop_map(|(line, col)| Pos { line, col })
}

fn opener_strategy() -> impl Strategy<Value = Opener> {
    prop_oneof![
        Just(Opener::Paren),
        Just(Opener::Brace),
        Just(Opener::Brack),
        Just(Opener::BrackBar),
        Just(Opener::BraceBar),
        Just(Opener::Begin),
        Just(Opener::Sig),
        Just(Opener::Class),
        Just(Opener::Struct),
        Just(Opener::Interface),
        Just(Opener::Quote),
        Just(Opener::TyparAngle),
        Just(Opener::InterpFill),
    ]
}

/// One arbitrary `Context`. Fields `undentation_limit` ignores
/// (`add_block_end`, `depth`, `block_let`, `leading_bar`, `is_long_ident_equals`,
/// `prev`, `attrs`, `nested`, `equals_end`) are fixed; the ones it reads
/// (`pos.col`, `Paren.opener`, `SeqBlock.first`, `ModuleBody.whole_file`) vary.
fn ctxt_strategy() -> impl Strategy<Value = Context> {
    prop_oneof![
        (any::<bool>(), pos_strategy()).prop_map(|(first, pos)| Context::SeqBlock {
            first,
            pos,
            add_block_end: AddBlockEnd::Yes,
        }),
        pos_strategy().prop_map(|pos| Context::LetDecl {
            block_let: false,
            pos
        }),
        pos_strategy().prop_map(|pos| Context::For { pos, depth: 0 }),
        pos_strategy().prop_map(|pos| Context::Do { pos }),
        pos_strategy().prop_map(|pos| Context::While { pos, depth: 0 }),
        pos_strategy().prop_map(|pos| Context::Fun { pos, depth: 0 }),
        pos_strategy().prop_map(|pos| Context::Function { pos }),
        pos_strategy().prop_map(|pos| Context::If { pos }),
        pos_strategy().prop_map(|pos| Context::Then { pos }),
        pos_strategy().prop_map(|pos| Context::Else { pos }),
        pos_strategy().prop_map(|pos| Context::Match { pos }),
        pos_strategy().prop_map(|pos| Context::MatchClauses {
            leading_bar: false,
            pos
        }),
        pos_strategy().prop_map(|pos| Context::When { pos }),
        pos_strategy().prop_map(|pos| Context::Vanilla {
            pos,
            is_long_ident_equals: false
        }),
        (pos_strategy(), opener_strategy())
            .prop_map(|(pos, opener)| Context::Paren { pos, opener }),
        pos_strategy().prop_map(|pos| Context::Try { pos }),
        pos_strategy().prop_map(|pos| Context::WithAsLet { pos }),
        pos_strategy().prop_map(|pos| Context::NamespaceHead {
            pos,
            prev: NamespacePrev::Keyword
        }),
        pos_strategy().prop_map(|pos| Context::NamespaceBody { pos }),
        pos_strategy().prop_map(|pos| Context::ModuleHead {
            pos,
            prev: ModuleHeadPrev::Module,
            attrs: false,
            nested: false,
        }),
        (any::<bool>(), pos_strategy())
            .prop_map(|(whole_file, pos)| Context::ModuleBody { pos, whole_file }),
        pos_strategy().prop_map(|pos| Context::TypeDefns {
            pos,
            equals_end: None
        }),
        pos_strategy().prop_map(|pos| Context::MemberHead { pos }),
        pos_strategy().prop_map(|pos| Context::MemberBody { pos }),
        pos_strategy().prop_map(|pos| Context::WithAsAugment { pos }),
        pos_strategy().prop_map(|pos| Context::Exception { pos }),
        pos_strategy().prop_map(|pos| Context::InterfaceHead { pos }),
    ]
}

fn stack_strategy() -> impl Strategy<Value = Vec<Context>> {
    prop::collection::vec(ctxt_strategy(), 0..40)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    /// The cache-accelerated production walk must equal the stepwise reference
    /// for any stack / new_ctxt / strict / gates.
    #[test]
    fn undentation_cache_matches_reference(
        stack in stack_strategy(),
        new_ctxt in ctxt_strategy(),
        strict in any::<bool>(),
        relax_whitespace in any::<bool>(),
        relax_whitespace2 in any::<bool>(),
    ) {
        let gates = UndentationGates { relax_whitespace, relax_whitespace2 };
        let skip = build_skip(&stack);
        prop_assert_eq!(
            RefFilter::undentation_limit(gates, strict, &new_ctxt, &stack, Some(&skip)),
            undentation_limit_reference(gates, strict, &new_ctxt, &stack),
        );
    }
}

// ---- deterministic checks that the jump path is actually exercised -------

/// A long run of pure-skip contexts (the deep-nesting case) over a
/// limit-imposing bottom must resolve to the bottom's limit via the jump.
#[test]
fn deep_pure_skip_run_jumps_to_limit() {
    let mut stack = vec![Context::LetDecl {
        block_let: false,
        pos: Pos { line: 1, col: 0 },
    }];
    for _ in 0..5000 {
        stack.push(Context::Paren {
            pos: Pos { line: 1, col: 7 },
            opener: Opener::Paren,
        });
        stack.push(Context::SeqBlock {
            first: false,
            pos: Pos { line: 1, col: 7 },
            add_block_end: AddBlockEnd::Yes,
        });
    }
    let new_ctxt = Context::Paren {
        pos: Pos { line: 1, col: 7 },
        opener: Opener::Paren,
    };
    // `let` (line 1, col 0) requires col+1 = 1, anchored at the `let`.
    let expected = PositionWithColumn {
        pos: Pos { line: 1, col: 0 },
        col: 1,
    };
    // A strict push consumes the innermost SeqBlock and Paren before
    // relaxing. A non-strict push can jump on its first visit.
    assert_cache_matches(true, &new_ctxt, &stack, expected, 3);
    assert_cache_matches(false, &new_ctxt, &stack, expected, 2);
}

/// Growing the nesting depth can only add a constant number of visits
/// per delimiter. Exercise the cache built by the filter itself.
#[test]
fn paren_nesting_bounds_offside_work_per_level() {
    for depth in [64, 512, 4096] {
        let src = format!("let x = {}0{}", "(".repeat(depth), ")".repeat(depth));
        VISITS.set(0);
        let count = filter(&src, crate::lexer::lex(&src)).count();
        assert_eq!(count, depth + 7);
        let visits = VISITS.get();
        assert!(
            (depth..=10 * depth + 16).contains(&visits),
            "{visits} visits for {depth} levels"
        );
    }
}

/// A deep pure-skip run with a `new_ctxt`-sensitive `Else :: If` just above the
/// bottom: the jump must stop at the `Else` (not skip past it) so arm L866 fires.
#[test]
fn deep_run_preserves_new_ctxt_arm() {
    let mut stack = vec![
        Context::If {
            pos: Pos { line: 1, col: 0 },
        },
        Context::Else {
            pos: Pos { line: 2, col: 5 },
        },
    ];
    for _ in 0..3000 {
        stack.push(Context::Paren {
            pos: Pos { line: 3, col: 9 },
            opener: Opener::Paren,
        });
        stack.push(Context::SeqBlock {
            first: false,
            pos: Pos { line: 3, col: 9 },
            add_block_end: AddBlockEnd::Yes,
        });
    }
    // Pushing a SeqBlock: the walk skips the deep paren run, reaches `Else` with
    // `If` below → arm returns the `if`'s column (0), not the catch-all `col+1`.
    let new_ctxt = Context::SeqBlock {
        first: false,
        pos: Pos { line: 99, col: 0 },
        add_block_end: AddBlockEnd::Yes,
    };
    assert_cache_matches(
        false,
        &new_ctxt,
        &stack,
        PositionWithColumn {
            pos: Pos { line: 1, col: 0 },
            col: 0,
        },
        2,
    );
}

/// The filtered stream and the offside diagnostics of `source`, with every
/// span equal to `keyword` (the loop keyword's own) narrowed to `while`'s five
/// bytes, so a `while!` source and its `while ` twin compare equal exactly
/// when the filter treats the two keywords alike.
fn while_stream(source: &str, keyword: Span) -> (Vec<(String, Span)>, Vec<OffsideDiagnostic>) {
    let narrow = |span: Span| {
        if span == keyword {
            span.start..span.start + "while".len()
        } else {
            span
        }
    };
    let raw = RawTokens::from_active(source, crate::lexer::lex(source));
    let run = filter_collect(&raw, LanguageVersion::DEFAULT);
    let diagnostics = run
        .diagnostics
        .into_iter()
        .map(|d| OffsideDiagnostic {
            span: narrow(d.span),
            ..d
        })
        .collect();
    let tokens = run
        .tokens
        .into_items()
        .map(|(tok, span)| {
            let kind = match tok {
                Ok(FilteredToken::Raw(t))
                    if matches!(t.kind(), TokenKind::While | TokenKind::WhileBang) =>
                {
                    "loop keyword".to_string()
                }
                other => format!("{other:?}"),
            };
            (kind, narrow(span))
        })
        .collect();
    (tokens, diagnostics)
}

/// `while!` pushes the same `CtxtWhile` as `while` (LexFilter.fs:2534), so
/// over a grid of body columns and `done` placements inside a computation
/// expression, replacing `while!` by `while ` (the same width, so every other
/// column is equal) leaves the filtered stream and the FS0058s unchanged.
#[test]
fn while_bang_filters_as_while() {
    let mut cases = vec!["let f () = async {\n    while! c do\n  ()\n    return 1 }\n".to_string()];
    for body_col in 0..=8 {
        for done in ["", "\n    done", "\n  done", " done"] {
            cases.push(format!(
                "let f () = async {{\n    while! c do\n{}()\n{done}\n    return 1 }}\n",
                " ".repeat(body_col),
            ));
        }
    }
    for bang in cases {
        let at = bang.find("while!").expect("keyword");
        let plain = bang.replacen("while!", "while ", 1);
        assert_eq!(
            while_stream(&bang, at..at + "while!".len()),
            while_stream(&plain, at..at + "while".len()),
            "{bang:?}",
        );
    }
}
