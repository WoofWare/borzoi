//! Panic-freedom under layout damage: break a source's line before one of its
//! tokens and reparse.
//!
//! `bump_into` refuses to stamp a real token's kind onto a layout virtual
//! (debug builds panic), and the class of production that does so is one that
//! approves a token through a *raw*-stream lookahead while the filtered cursor
//! is parked on a virtual LexFilter inserted in front of it. Layout virtuals
//! come from line breaks: a token pushed to column 0 is offside of nearly
//! every context, so LexFilter closes blocks or separates statements right
//! before it. The token-soup sweeps (`parser_panic_sweep`) reach that state
//! only by chance; real F# puts every production in front of it. Two sweeps
//! supply that F#.
//!
//! **Corpus files, sparsely.** For every corpus file, at
//! [`POSITIONS_PER_FILE`] token starts drawn evenly through it, break the line
//! there — the token landing at column 0, column 1, or one column past its own
//! line's indentation ([`line_breaks`]:
//! offside of nearly everything, of all but the outermost context, or of only
//! the innermost ones) — and parse at the oldest and the newest
//! language versions (the offside rules differ across them). No parse may
//! panic or drop bytes. Failures are bucketed by panic message, each with the
//! first witness: the file, the byte offset of the inserted newline, and the
//! version.
//!
//! **Snippets, densely.** A corpus file has thousands of token gaps, so the
//! sweep above misses a production that breaks at only one of its own. The
//! crate's own tests spell nearly every construct in a line or two, which is
//! short enough to damage at *every* gap: for each string literal of
//! [`SNIPPET_DIRS`] of up to [`MAX_SNIPPET_LEN`] bytes, at each of its
//! [`gaps`], insert each of [`GAP_FILLS`] and parse at every one of
//! [`snippet_settings`]. The literals are read out of the sources with rustc's
//! lexer when the sweep runs, so a new test's sources are swept without being
//! listed anywhere. They include the tests' assertion messages, which are as
//! fair an input as any: no text may panic the parser. What the snippets must
//! not do is quietly stop covering a construct, so
//! [`the_snippets_hold_every_syntax_kind`] requires each [`SyntaxKind`] the
//! parser emits to be in the tree of one of them.
//!
//! **Snippets, at random.** Some mistakes need two edits: a line break that
//! closes a block, and a missing token after it. So a third sweep makes two to
//! four random edits to a random snippet: it inserts one of [`GAP_FILLS`] or
//! [`KEYWORDS`] at a gap, or deletes the text between two neighbouring gaps.
//! It takes a new seed each run and prints it, as `parser_panic_sweep`'s
//! fresh-seed sweeps do, and `BORZOI_PARSER_PANIC_SEED` repeats a run.
//!
//! `#[ignore]`d: the first walks the pinned corpus (`BORZOI_CORPUS`, set under
//! `nix develop`), and the others are millions of parses. Run them with
//! `--profile gate`, which keeps the debug assertions they exist to trip.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::lex;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_oracle_harness::panic_silence::take_silenced_panic;
use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};

use crate::common::{
    catch_unwind_silent, collect_fsharp_corpus_files, corpus_root, par_map, read_utf8_corpus_source,
};
use crate::parser_panic_sweep::{
    Census, SplitMix64, assert_no_failures, fresh_seed, fresh_seed_cases, probe_at,
};

/// Newline insertion points per file, spread evenly over its tokens.
const POSITIONS_PER_FILE: usize = 8;

/// The offside rules change at F# 6 and again at F# 8, so the two ends of the
/// range take different paths through LexFilter.
const VERSIONS: [LanguageVersion; 2] = [LanguageVersion::MIN, LanguageVersion::MAX];

/// Byte offsets of up to [`POSITIONS_PER_FILE`] token starts, evenly spaced,
/// skipping tokens that already begin a line.
fn insertion_points(src: &str) -> Vec<usize> {
    let starts: Vec<usize> = lex(src)
        .filter(|(tok, _)| tok.is_ok())
        .map(|(_, span)| span.start)
        .filter(|&start| start > 0 && src.as_bytes()[start - 1] != b'\n')
        .collect();
    if starts.is_empty() {
        return Vec::new();
    }
    let n = POSITIONS_PER_FILE.min(starts.len());
    (0..n).map(|i| starts[i * starts.len() / n]).collect()
}

/// The first witness of one failure cause.
struct Witness {
    file: PathBuf,
    offset: usize,
    line_break: String,
    lang: LanguageVersion,
    count: usize,
}

/// Parse `src` with each line break at each insertion point, recording each
/// failure under its cause.
fn sweep_file(file: &Path, src: &str, failures: &Mutex<BTreeMap<String, Witness>>) -> usize {
    let mut probes = 0;
    let kind = if file.extension().is_some_and(|e| e == "fsi") {
        FileKind::Sig
    } else {
        FileKind::Impl
    };
    for offset in insertion_points(src) {
        for line_break in line_breaks(src, offset) {
            let damaged = format!("{}{line_break}{}", &src[..offset], &src[offset..]);
            probes += sweep_damaged(file, kind, &damaged, offset, &line_break, failures);
        }
    }
    probes
}

/// The line breaks inserted before the token at `offset`: a newline then the
/// token at column 0, at column 1, and one column past the indentation of the
/// line it was on (when that is another column again).
fn line_breaks(src: &str, offset: usize) -> Vec<String> {
    let line_start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
    let indent = src[line_start..].bytes().take_while(|&b| b == b' ').count();
    let mut breaks = vec!["\n".to_string(), "\n ".to_string()];
    if indent > 0 {
        breaks.push(format!("\n{}", " ".repeat(indent + 1)));
    }
    breaks
}

/// Parse one damaged source at each version, recording each failure under its
/// cause.
fn sweep_damaged(
    file: &Path,
    kind: FileKind,
    damaged: &str,
    offset: usize,
    line_break: &str,
    failures: &Mutex<BTreeMap<String, Witness>>,
) -> usize {
    let symbols = std::collections::HashSet::new();
    let mut probes = 0;
    for lang in VERSIONS {
        probes += 1;
        let parsed = catch_unwind_silent(|| {
            parse_with_options(
                damaged,
                ParseOptions {
                    file_kind: kind,
                    symbols: &symbols,
                    lang,
                },
            )
        });
        let cause = match parsed {
            Ok(parse) if parse.root.text() == damaged => continue,
            Ok(_) => "lossless round-trip violated".to_string(),
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                // The stamp check appends the span; the cause is the rest.
                let message = message.split(" at ").next().unwrap_or_default();
                format!("panic: {message}")
            }
        };
        let mut failures = failures.lock().expect("no poisoning: panics are caught");
        failures
            .entry(cause)
            .or_insert_with(|| Witness {
                file: file.to_path_buf(),
                offset,
                line_break: line_break.to_string(),
                lang,
                count: 0,
            })
            .count += 1;
    }
    probes
}

#[test]
#[ignore = "walks the pinned corpus; run with `--profile gate`"]
fn a_line_break_before_any_token_parses_without_panicking() {
    let root = corpus_root();
    let files = collect_fsharp_corpus_files(&root).expect("walk the corpus");
    let failures = Mutex::new(BTreeMap::new());
    let counts = par_map(files.len(), |i| {
        let path = &files[i];
        let src = read_utf8_corpus_source(path)?;
        Some(sweep_file(path, &src, &failures))
    });
    let read = counts.iter().flatten().count();
    let probes: usize = counts.iter().flatten().sum();
    eprintln!(
        "{probes} parses of perturbed sources from {read} UTF-8 files among {} files",
        files.len()
    );
    assert!(
        probes > 0,
        "no layout perturbations in {read} readable files"
    );
    let failures = failures.into_inner().expect("no poisoning");
    let report: Vec<String> = failures
        .iter()
        .map(|(cause, w)| {
            format!(
                "{cause} ({} cases)\n    first seen: {} with {:?} inserted at byte {}, {:?}",
                w.count,
                w.file.display(),
                w.line_break,
                w.offset,
                w.lang
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} distinct failure cause(s) over {probes} probes of {read} files:\n{}",
        failures.len(),
        report.join("\n")
    );
}

/// Where the snippets are written, from the crate's directory: the string
/// literals of every `.rs` file at any depth.
const SNIPPET_DIRS: [&str; 2] = ["tests/all", "src/parser/tests"];

/// The longest literal, in bytes, taken as a snippet: the parses a snippet
/// costs grow with its gaps and each parse with its length, and nearly all of
/// the literals are shorter than this.
const MAX_SNIPPET_LEN: usize = 160;

/// What is inserted before a token: a line break to a column on each side of
/// those a short snippet's contexts open, a closer LexFilter may swallow,
/// trivia the raw lookaheads must see through, and a character that starts no
/// token, on the token's line and on a line of its own at each kind of column.
const GAP_FILLS: [&str; 14] = [
    "\n",
    "\n ",
    "\n   ",
    "\n     ",
    "\n         ",
    " ) ",
    " } ",
    " (* c *) ",
    " ` ",
    "\n`",
    "\n`\n",
    "\n`\n    ",
    "\n    `\n",
    "\n    `\n    ",
];

/// What a random edit may insert besides [`GAP_FILLS`]: each keyword the
/// parser finds by looking ahead in the raw tokens, on a line of its own or
/// straight after the token before it.
const KEYWORDS: &[&str] = &[
    "let ",
    "use ",
    "let! ",
    "and ",
    "and! ",
    "in ",
    "do ",
    "do! ",
    "done ",
    "type ",
    "module ",
    "namespace ",
    "open ",
    "exception ",
    "extern ",
    "[<",
    ">] ",
    "[<A>] ",
    "member ",
    "val ",
    "static ",
    "abstract ",
    "override ",
    "default ",
    "new",
    "private ",
    "inherit ",
    "interface ",
    "with ",
    "get ",
    "set ",
    "end ",
    "begin ",
    "struct ",
    "if ",
    "then ",
    "else ",
    "elif ",
    "match ",
    "fun ",
    "function ",
    "try ",
    "finally ",
    "lazy ",
    "yield ",
    "(",
    ")",
    "{ ",
    " }",
    "{|",
    "|}",
    "[|",
    "|]",
    "(#",
    "#",
    "= ",
    ": ",
    "| ",
    ", ",
    "; ",
    ".",
    "..",
    "'",
    "^",
    "?",
    "*",
    "_",
    "x ",
    "1 ",
    "\"",
    "$\"{",
    "\\",
];

/// The versions a damaged snippet is parsed at: the ends of the range, and
/// F# 6, where the offside rules change between them.
const SNIPPET_VERSIONS: [LanguageVersion; 3] = [
    LanguageVersion::MIN,
    LanguageVersion::V6_0,
    LanguageVersion::MAX,
];

/// Every setting a damaged snippet is parsed at: both file kinds, at each of
/// [`SNIPPET_VERSIONS`].
fn snippet_settings() -> impl Iterator<Item = (FileKind, LanguageVersion)> {
    [FileKind::Impl, FileKind::Sig]
        .into_iter()
        .flat_map(|kind| SNIPPET_VERSIONS.map(|lang| (kind, lang)))
}

/// Whether `group` is the `[doc = "…"]` that a doc comment is lexed as.
fn is_doc_attribute(group: &Group) -> bool {
    let mut tokens = group.stream().into_iter();
    group.delimiter() == Delimiter::Bracket
        && matches!(tokens.next(), Some(TokenTree::Ident(name)) if name == "doc")
        && matches!(tokens.next(), Some(TokenTree::Punct(equals)) if equals.as_char() == '=')
}

/// The values of the string literals in `tokens`, at any depth of nesting, and
/// so inside macro calls too, but not the text of doc comments.
fn string_literals(tokens: TokenStream, out: &mut BTreeSet<String>) {
    for token in tokens {
        match token {
            TokenTree::Group(group) if is_doc_attribute(&group) => {}
            TokenTree::Group(group) => string_literals(group.stream(), out),
            TokenTree::Literal(literal) => {
                if let syn::Lit::Str(string) = syn::Lit::new(literal) {
                    out.insert(string.value());
                }
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
}

/// Every distinct snippet in [`SNIPPET_DIRS`].
fn snippets() -> Vec<String> {
    fn visit(dir: &Path, out: &mut BTreeSet<String>) {
        let entries =
            std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("read a directory entry").path();
            if path.is_dir() {
                visit(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
                let tokens = text
                    .parse()
                    .unwrap_or_else(|e| panic!("{} does not lex: {e}", path.display()));
                string_literals(tokens, out);
            }
        }
    }
    let mut literals = BTreeSet::new();
    for dir in SNIPPET_DIRS {
        visit(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join(dir),
            &mut literals,
        );
    }
    literals.retain(|literal| literal.len() <= MAX_SNIPPET_LEN);
    literals.into_iter().collect()
}

/// The byte offsets a snippet is damaged at: before every character past the
/// first, unless it is blank or it and the one before it are both of a word.
///
/// The rule reads text and not tokens because what a token is depends on who
/// is asked: F# 8 lexes `$$"""` anew, the preprocessor hides a branch that is
/// not taken, and LexFilter splits `1..`. Each of them starts its tokens here,
/// or where a break would cut a word in two. A break before a blank is left out
/// because it differs from one after it only in what trails the line or leads
/// the token.
fn gaps(src: &str) -> Vec<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let chars = src.char_indices();
    chars
        .clone()
        .zip(chars.skip(1))
        .filter(|&((_, before), (_, after))| {
            !matches!(after, ' ' | '\t' | '\r' | '\n') && !(is_word(before) && is_word(after))
        })
        .map(|(_, (offset, _))| offset)
        .collect()
}

/// Each snippet is written with a `¦` at each of its gaps.
#[test]
fn the_gaps_are_around_words_and_beside_every_other_character() {
    for marked in [
        "let ¦x_1 ¦=\n  ¦f¦(¦é¦, ¦b¦)\n",
        // LexFilter splits the `1..` that the lexer reads.
        "let ¦r ¦= ¦1¦.¦.¦10\n",
        // `{b}` is a fill below F# 8, and text of the string from it.
        "$¦$¦\"¦\"¦\"¦a¦{¦b¦}¦c¦\"¦\"¦\"\n",
        // The comment opens in a branch that is not taken.
        "#¦if ¦A\n¦(¦* ¦open\n¦#¦else\n¦let ¦y ¦= ¦1\n¦#¦endif\n",
    ] {
        let mut snippet = String::new();
        let mut expected = Vec::new();
        for (i, piece) in marked.split('¦').enumerate() {
            if i > 0 {
                expected.push(snippet.len());
            }
            snippet.push_str(piece);
        }
        assert_eq!(gaps(&snippet), expected, "{snippet:?}");
    }
}

#[test]
fn string_literals_are_read_as_rust_reads_them() {
    let source = r##"
        /// A doc comment with a "quoted" word.
        #[ignore = "an attribute"]
        fn f() {
            // "a comment"
            check("escaped \"quote\"\n", 'c', b"bytes", 1);
            nested!([(r#"raw "quote"\n"#, "continued \
                over a line")]);
            check(doc, "beside a name");
            check([doc, "in an array"]);
        }
    "##;
    let mut found = BTreeSet::new();
    string_literals(source.parse().expect("lexes"), &mut found);
    let expected = [
        "an attribute",
        "beside a name",
        "continued over a line",
        "escaped \"quote\"\n",
        "in an array",
        "raw \"quote\"\\n",
    ];
    assert_eq!(found, expected.map(str::to_string).into());
}

#[test]
#[ignore = "parses every snippet; run with `--profile gate`"]
fn the_snippets_hold_every_syntax_kind() {
    let snippets = snippets();
    let symbols = HashSet::new();
    let mut held = BTreeSet::new();
    for snippet in &snippets {
        for (file_kind, lang) in snippet_settings() {
            let options = ParseOptions {
                file_kind,
                symbols: &symbols,
                lang,
            };
            let root = parse_with_options(snippet, options).root;
            held.extend(root.descendants_with_tokens().map(|e| e.kind()));
        }
    }
    let missing: Vec<SyntaxKind> = (0..)
        .map_while(SyntaxKind::from_raw)
        .filter(|kind| !held.contains(kind))
        .collect();
    // Reserved in the enum; no production emits it.
    assert_eq!(missing, [SyntaxKind::WITH_GLOBAL_CONSTRAINTS_TYPE]);
}

#[test]
#[ignore = "millions of parses; run with `--profile gate`"]
fn damage_at_every_gap_of_a_snippet_parses_without_panicking() {
    let snippets = snippets();
    let censuses = par_map(snippets.len(), |i| {
        let snippet = &snippets[i];
        let mut census = Census::default();
        for gap in gaps(snippet) {
            let (before, after) = snippet.split_at(gap);
            for fill in GAP_FILLS {
                let damaged = format!("{before}{fill}{after}");
                probe_at(&damaged, snippet_settings(), &mut census);
            }
        }
        census
    });
    let mut census = Census::default();
    for one in censuses {
        census.absorb(one);
    }
    assert_no_failures("snippet gaps", &census);
}

/// `snippet` after one random edit, or unchanged if it has no gap.
fn edited(snippet: &str, rng: &mut SplitMix64) -> String {
    let gaps = gaps(snippet);
    let mut below = |n: usize| (rng.next() % n as u64) as usize;
    if gaps.is_empty() {
        return snippet.to_string();
    }
    let at = below(gaps.len());
    let (before, after) = snippet.split_at(gaps[at]);
    match below(4) {
        0 => {
            let end = gaps.get(at + 1).copied().unwrap_or(snippet.len());
            format!("{before}{}", &snippet[end..])
        }
        1 => format!("{before}{}{after}", KEYWORDS[below(KEYWORDS.len())]),
        2 => format!("{before}\n{}{after}", KEYWORDS[below(KEYWORDS.len())]),
        _ => format!("{before}{}{after}", GAP_FILLS[below(GAP_FILLS.len())]),
    }
}

#[test]
#[ignore = "fresh-seed sweep of millions of parses; run with `--profile gate`"]
fn fresh_seed_edits_to_a_snippet_parse_without_panicking() {
    let snippets = snippets();
    let seed = fresh_seed();
    let cases = fresh_seed_cases(300_000);
    eprintln!("snippet edits seed: {seed} (cases={cases})");
    // Each case has a generator of its own, so the cases can run in any order.
    const CASES_PER_JOB: usize = 1_000;
    let censuses = par_map(cases.div_ceil(CASES_PER_JOB), |job| {
        let mut census = Census::default();
        for case in (job * CASES_PER_JOB..cases).take(CASES_PER_JOB) {
            let mut rng = SplitMix64(seed.wrapping_add((case as u64).wrapping_mul(0x1_0001)));
            let mut source = snippets[(rng.next() % snippets.len() as u64) as usize].clone();
            for _ in 0..2 + rng.next() % 3 {
                source = edited(&source, &mut rng);
            }
            probe_at(&source, snippet_settings(), &mut census);
        }
        census
    });
    let mut census = Census::default();
    for one in censuses {
        census.absorb(one);
    }
    assert_no_failures(&format!("snippet edits, fresh seed {seed}"), &census);
}
