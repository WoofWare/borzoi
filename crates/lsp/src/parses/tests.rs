//! Memo ≡ recompute (`docs/incremental-lsp-plan.md`, D7): over generated
//! sequences of lookups, every parse [`ParseMemo::parse`] hands back equals a
//! fresh [`SourceParse::new`] of the same inputs, and the memo parses exactly
//! when a model that remembers each file's last text under each set of inputs
//! says it holds no parse of this one.
//!
//! The sequences revisit texts, so a text is often looked up again after the
//! memo replaced its parse with another's (the ABA case, where a stale hit
//! would hide), and they spell one file two ways and look up byte-equal texts
//! in fresh allocations.

use std::cell::RefCell;
use std::collections::BTreeSet;

use borzoi_cst::syntax::Structure;
use proptest::prelude::*;

use super::*;
use crate::diagnostics::{FileDiagnostics, syntactic_diagnostics};

/// The files a lookup names: one spelt in two cases (one key on a
/// case-folding platform, two elsewhere), one spelt plainly and through a `.`
/// and a `..`, and none.
const PATHS: [Option<&str>; 5] = [
    Some("/w/A.fs"),
    Some("/w/a.fs"),
    Some("/w/./sub/../B.fs"),
    Some("/w/B.fs"),
    None,
];

/// Texts whose parses differ by the symbols (`#if X`), the language version
/// (`#elif`, the offside rule, and a `$$"""` string, which lexes otherwise
/// below F# 8, so the preprocessor's report differs too), the grammar (a
/// signature), and the preprocessor's report (a lex error, an unclosed `#if`,
/// a `#line`, and an unclosed `#if` under one, whose error the `#line` moves to
/// another file); and one edit of the first.
const TEXTS: &[&str] = &[
    "module A\n\nlet a = 1\n",
    "module A\n\nlet a = 1\n// typed\n",
    "let x = \"unterminated\n#line 7 \"g.fs\"\nlet y = (\n",
    "#if X\nlet a = 1\n#else\nlet a = `\n#endif\n#if\n",
    "#if X\n#elif Y\nlet q = 1\n#endif\n",
    "type T =\n  abstract M : int -> int\nval f : int\n",
    "let f x =\n  match x with\n  | _ ->\n  ()\n",
    "let s = $$\"\"\"{`}\"\"\"\n",
    "let x = 1\n#line 7 \"g.fs\"\n#if X\nlet y = (\n",
];

/// The symbol sets a lookup parses under. The texts read `X` and `Y`, so some
/// pairs agree on every name a text reads and some don't.
const SYMBOL_SETS: usize = 4;

fn symbol_set(i: usize) -> HashSet<String> {
    match i {
        0 => HashSet::new(),
        1 => HashSet::from(["X".to_string()]),
        2 => HashSet::from(["Y".to_string()]),
        _ => HashSet::from(["X".to_string(), "Y".to_string()]),
    }
}

/// Whether the parse of `text` under the symbol set `held` looks up only names
/// on which `held` and `wanted` agree, so the memo may reuse it for `wanted`.
fn agree_on_what_it_read(
    text: &str,
    file_kind: FileKind,
    held: usize,
    wanted: usize,
    lang: LanguageVersion,
) -> bool {
    let (held, wanted) = (symbol_set(held), symbol_set(wanted));
    #[expect(
        clippy::disallowed_methods,
        reason = "the model's own parse, to see what it looks up"
    )]
    let parse = SourceParse::new(Arc::from(text), file_kind, &held, lang);
    parse.parse().is_some_and(|p| {
        p.preprocessor
            .queried_symbols
            .iter()
            .all(|name| held.contains(name) == wanted.contains(name))
    })
}

const LANGS: [LanguageVersion; 3] = [
    LanguageVersion::MIN,
    LanguageVersion::DEFAULT,
    LanguageVersion::MAX,
];

#[derive(Clone, Debug)]
struct Lookup {
    path: usize,
    text: usize,
    /// Whether the text is a fresh allocation rather than the case's shared
    /// one for that text.
    fresh: bool,
    signature: bool,
    symbols: usize,
    lang: usize,
}

fn lookup() -> impl Strategy<Value = Lookup> {
    (
        0..PATHS.len(),
        0..TEXTS.len(),
        any::<bool>(),
        prop::bool::weighted(0.2),
        0..SYMBOL_SETS,
        0..LANGS.len(),
    )
        .prop_map(|(path, text, fresh, signature, symbols, lang)| Lookup {
            path,
            text,
            fresh,
            signature,
            symbols,
            lang,
        })
}

/// A parse as its readers see it: the tree by shape, kinds and text, and
/// everything else by value, with the diagnostics read from it.
type Observed = (
    String,
    FileKind,
    BTreeSet<String>,
    LanguageVersion,
    Option<(
        Structure,
        Vec<borzoi_cst::parser::ParseDiagnostic>,
        Vec<borzoi_cst::parser::ParseDiagnostic>,
        LanguageVersion,
        bool,
        Preprocessed,
    )>,
    Preprocessed,
    Vec<FileDiagnostics>,
);

fn observed(parse: &SourceParse) -> Observed {
    (
        parse.text().to_string(),
        parse.file_kind(),
        parse.symbols().iter().cloned().collect(),
        parse.lang(),
        parse.parse().map(|p| {
            (
                p.root.structure(),
                p.errors.clone(),
                p.warnings.clone(),
                p.lang,
                p.shape_depends_on_language_version,
                p.preprocessor.clone(),
            )
        }),
        parse.preprocessed().into_owned(),
        syntactic_diagnostics(parse),
    )
}

/// What the generated lookups reached, summed over cases.
#[derive(Debug, Default)]
struct Exercised {
    /// Hits on the allocation the memo holds.
    pointer_hits: u64,
    /// Hits on a byte-equal text in another allocation.
    byte_hits: u64,
    /// Misses that replaced a parse under the same inputs.
    replaced: u64,
    /// Misses on a text the memo once held under the same inputs, since
    /// replaced: the ABA case.
    aba: u64,
    /// Lookups naming no file.
    unremembered: u64,
    /// Lookups under a second set of inputs for a file.
    second_inputs: u64,
    /// Hits on a parse held under other symbols that agree on every name it
    /// read.
    agreeing_hits: u64,
}

type Inputs = (bool, usize, usize);

fn run(lookups: &[Lookup], exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let shared: Vec<Arc<str>> = TEXTS.iter().map(|t| Arc::from(*t)).collect();
    let mut memo = ParseMemo::default();
    // The model: per file key and inputs, the last text parsed, and every
    // text ever parsed.
    let mut last: HashMap<(crate::paths::PathKey, Inputs), usize> = HashMap::new();
    let mut ever: HashMap<(crate::paths::PathKey, Inputs), BTreeSet<usize>> = HashMap::new();
    for l in lookups {
        let text = if l.fresh {
            Arc::from(TEXTS[l.text])
        } else {
            Arc::clone(&shared[l.text])
        };
        let file_kind = if l.signature {
            FileKind::Sig
        } else {
            FileKind::Impl
        };
        let symbols = symbol_set(l.symbols);
        let lang = LANGS[l.lang];
        let path = PATHS[l.path].map(Path::new);
        let inputs = (l.signature, l.symbols, l.lang);
        let key = path.map(|p| path_dedup_key(&lexically_normalize(p)));
        let held = key
            .as_ref()
            .and_then(|k| last.get(&(k.clone(), inputs)))
            .copied();
        let exact_hit = held == Some(l.text);
        // A parse of this text held under other symbols that agree with these
        // on every name it read.
        let agreeing_hit = !exact_hit
            && key.as_ref().is_some_and(|k| {
                (0..SYMBOL_SETS).any(|other| {
                    other != l.symbols
                        && last.get(&(k.clone(), (l.signature, other, l.lang))) == Some(&l.text)
                        && agree_on_what_it_read(TEXTS[l.text], file_kind, other, l.symbols, lang)
                })
            });
        let expect_hit = exact_hit || agreeing_hit;

        let before = memo.counts;
        let got = memo.parse(path, &text, file_kind, &symbols, lang);
        let after = memo.counts;
        #[expect(
            clippy::disallowed_methods,
            reason = "the fresh parse the memo's must equal"
        )]
        let want = SourceParse::new(Arc::clone(&text), file_kind, &symbols, lang);
        prop_assert_eq!(observed(&got), observed(&want), "{:?}", l);
        prop_assert_eq!(
            (after.reused - before.reused, after.parsed - before.parsed),
            if expect_hit { (1, 0) } else { (0, 1) },
            "{:?}: the model {} a parse of this text",
            l,
            if expect_hit { "holds" } else { "holds no" }
        );

        match &key {
            None => exercised.unremembered += 1,
            Some(k) => {
                let seen = ever.entry((k.clone(), inputs)).or_default();
                if agreeing_hit {
                    exercised.agreeing_hits += 1;
                } else if expect_hit {
                    if Arc::ptr_eq(got.text(), &text) {
                        exercised.pointer_hits += 1;
                    } else {
                        exercised.byte_hits += 1;
                    }
                } else {
                    if held.is_some() {
                        exercised.replaced += 1;
                    }
                    if seen.contains(&l.text) {
                        exercised.aba += 1;
                    }
                }
                if seen.is_empty() && ever.keys().any(|(k2, i2)| k2 == k && *i2 != inputs) {
                    exercised.second_inputs += 1;
                }
                ever.entry((k.clone(), inputs)).or_default().insert(l.text);
                last.insert((k.clone(), inputs), l.text);
            }
        }
        // The memo holds one parse per file and inputs, no more.
        for parses in memo.files.values() {
            for (i, (_, a)) in parses.iter().enumerate() {
                for (_, b) in &parses[i + 1..] {
                    prop_assert!(
                        !a.has_inputs(b.file_kind, &b.symbols, b.lang),
                        "two parses under the same inputs"
                    );
                }
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn the_memo_hands_back_what_a_fresh_parse_computes(
        lookups in prop::collection::vec(lookup(), 1..40),
    ) {
        run(&lookups, &mut Exercised::default())?;
    }
}

/// The property above must reach the cases it exists for: over a fixed
/// seed's worth of generated sequences, hits on the held allocation and on a
/// byte-equal copy, a parse replaced under the same inputs, a text looked up
/// again after its parse was replaced, a lookup naming no file, a file read
/// under a second set of inputs, and a hit on a parse held under other
/// symbols that agree on every name it read.
#[test]
fn the_generator_reaches_every_kind_of_lookup() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 64,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[11; 32]),
    );
    let exercised = RefCell::new(Exercised::default());
    runner
        .run(&prop::collection::vec(lookup(), 1..40), |lookups| {
            run(&lookups, &mut exercised.borrow_mut())
        })
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(
        e.pointer_hits > 0
            && e.byte_hits > 0
            && e.replaced > 0
            && e.aba > 0
            && e.unremembered > 0
            && e.second_inputs > 0
            && e.agreeing_hits > 0,
        "{e:?}"
    );
}

/// The memo holds at most [`MOST_VARIANTS`] parses of a file. Parsed under
/// one more symbol set than that, it forgets the parse used longest ago:
/// that of the first set, unless it was used again since.
#[test]
fn a_file_holds_at_most_its_bound_of_parses() {
    let mut memo = ParseMemo::default();
    let text: Arc<str> = Arc::from("#if X\nlet a = 1\n#endif\n");
    let path = Path::new("/w/A.fs");
    let set = |i: usize| HashSet::from(["X".to_string(), format!("N{i}")]);
    let holds = |memo: &ParseMemo, i: usize| {
        memo.files
            .get(&path_dedup_key(path))
            .is_some_and(|held| held.iter().any(|(_, parse)| parse.symbols == set(i)))
    };
    for i in 0..MOST_VARIANTS {
        memo.parse(
            Some(path),
            &text,
            FileKind::Impl,
            &set(i),
            LanguageVersion::DEFAULT,
        );
    }
    // The first set is used again, so the second is now the oldest.
    memo.parse(
        Some(path),
        &text,
        FileKind::Impl,
        &set(0),
        LanguageVersion::DEFAULT,
    );
    memo.parse(
        Some(path),
        &text,
        FileKind::Impl,
        &set(MOST_VARIANTS),
        LanguageVersion::DEFAULT,
    );
    assert_eq!(memo.held(path), MOST_VARIANTS);
    assert!(holds(&memo, 0) && !holds(&memo, 1) && holds(&memo, MOST_VARIANTS));
}

/// The counts are per generation: beginning one forgets the last one's, and
/// a lookup between two generations counts in neither.
#[test]
fn the_counts_are_per_generation() {
    let mut memo = ParseMemo::default();
    let text: Arc<str> = Arc::from("let a = 1\n");
    let path = Some(Path::new("/w/A.fs"));
    let symbols = HashSet::new();
    let lang = LanguageVersion::DEFAULT;
    memo.begin_generation();
    memo.parse(path, &text, FileKind::Impl, &symbols, lang);
    memo.parse(path, &text, FileKind::Impl, &symbols, lang);
    assert_eq!(
        memo.end_generation(),
        ParseCounts {
            parsed: 1,
            reused: 1
        }
    );
    memo.parse(path, &text, FileKind::Impl, &symbols, lang);
    memo.begin_generation();
    memo.parse(path, &text, FileKind::Impl, &symbols, lang);
    assert_eq!(
        memo.end_generation(),
        ParseCounts {
            parsed: 0,
            reused: 1
        }
    );
}

/// A parse the parser panicked on (`parse: None`, which no text in [`TEXTS`]
/// reaches, so it is built here) reports exactly what a successful parse of
/// the same inputs records: the preprocessor's errors, `#line` directives and
/// queried symbols, at the file's own language version (#685). Its syntactic
/// diagnostics are the preprocessor's alone, grouped by those directives:
/// those of the successful parse with the parser's own diagnostics removed.
#[test]
fn a_panicked_parse_reports_what_the_parse_records() {
    let mut failures = Vec::new();
    let mut version_matters = false;
    let (mut errors, mut line_directives, mut queried) = (false, false, false);
    let mut remapped = false;
    for text in TEXTS {
        for file_kind in [FileKind::Impl, FileKind::Sig] {
            for symbols in (0..2).map(symbol_set) {
                let mut reports = Vec::new();
                for lang in LANGS {
                    let inputs = format!("{text:?}, {file_kind:?}, {symbols:?}, {lang:?}");
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "a test's parse of its own fixture"
                    )]
                    let fresh = SourceParse::new(Arc::from(*text), file_kind, &symbols, lang);
                    let Some(parse) = fresh.parse() else {
                        failures.push(format!("{inputs}: the parser panicked"));
                        continue;
                    };
                    let with_parse = |parse: Option<Parse>| SourceParse {
                        text: Arc::from(*text),
                        file_kind,
                        symbols: symbols.clone(),
                        lang,
                        parse,
                        outlines: Mutex::default(),
                    };
                    let panicked = with_parse(None);
                    if *panicked.preprocessed() != parse.preprocessor {
                        failures.push(format!(
                            "{inputs}: reported {:?}, the parse recorded {:?}",
                            panicked.preprocessed(),
                            parse.preprocessor
                        ));
                    }
                    let preprocessor_only = with_parse(Some(Parse {
                        errors: Vec::new(),
                        warnings: Vec::new(),
                        ..parse.clone()
                    }));
                    let (got, want) = (
                        syntactic_diagnostics(&panicked),
                        syntactic_diagnostics(&preprocessor_only),
                    );
                    if got != want {
                        failures.push(format!("{inputs}: diagnosed {got:?}, not {want:?}"));
                    }
                    remapped |= got
                        .iter()
                        .any(|g| g.file.is_some() && !g.diagnostics.is_empty());
                    errors |= !parse.preprocessor.errors.is_empty();
                    line_directives |= !parse.preprocessor.line_directives.is_empty();
                    queried |= !parse.preprocessor.queried_symbols.is_empty();
                    reports.push(parse.preprocessor.clone());
                }
                version_matters |= reports.windows(2).any(|pair| pair[0] != pair[1]);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        remapped,
        "no panicked parse reports an error under a `#line`'s file"
    );
    assert!(
        version_matters,
        "no text's preprocessor report differs by language version"
    );
    assert!(
        errors && line_directives && queried,
        "some report must hold each part: errors {errors}, `#line` directives \
         {line_directives}, queried symbols {queried}"
    );
}

/// Reading a project under a second set of symbols parses again only the files
/// that look up a name on which the two sets differ: here one file of three.
#[test]
fn a_second_symbol_set_parses_only_the_files_that_read_its_names() {
    let mut memo = ParseMemo::default();
    let files: [(&str, Arc<str>); 3] = [
        ("/w/A.fs", Arc::from("module A\nlet a = 1\n")),
        (
            "/w/B.fs",
            Arc::from("module B\n#if NET8_0_OR_GREATER\nlet b = 2\n#else\nlet b = 3\n#endif\n"),
        ),
        (
            "/w/C.fs",
            Arc::from("module C\n#if DEBUG\nlet c = 4\n#endif\n"),
        ),
    ];
    let lang = LanguageVersion::DEFAULT;
    let first = HashSet::from(["COMPILED".to_string(), "DEBUG".to_string()]);
    let mut second = first.clone();
    second.insert("NET8_0_OR_GREATER".to_string());
    for symbols in [&first, &second] {
        memo.begin_generation();
        for (path, text) in &files {
            let got = memo.parse(Some(Path::new(path)), text, FileKind::Impl, symbols, lang);
            assert_eq!(
                got.symbols(),
                symbols,
                "{path} reports the set it was asked for"
            );
        }
        let counts = memo.end_generation();
        let parsed = if std::ptr::eq(symbols, &first) { 3 } else { 1 };
        assert_eq!(
            counts,
            ParseCounts {
                parsed,
                reused: 3 - parsed
            }
        );
    }
}
