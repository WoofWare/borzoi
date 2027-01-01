//! Vary the text of an F# implementation file ([`Kind::SourceText`]).
//!
//! For example, `#line 1 "Other.fs"` changes the locations reported in
//! diagnostics. The same characters inside a comment shouldn't change
//! them. Use a [`Mutation`] to try such cases on source you already have.
//!
//! Compare the tool and the F# compiler on the *same modified file*.
//! Some changes make valid files invalid. For example, appending a module
//! after an `[<EntryPoint>]` declaration can produce a compiler error.
//! These mutations are intended for implementation files (`.fs`). A
//! signature file (`.fsi`) can't contain the same declarations.
//!
//! Use [`sweep`] when the tool takes a complete string, [`sweep_lines`]
//! when it processes individual lines, or [`Mutation::apply`] when you need
//! the raw bytes, including malformed UTF-8.

use std::sync::OnceLock;

use super::{Alphabet, Dimension, Entry, Kind};

/// One change to a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mutation {
    /// Insert these bytes at the start of the file.
    Prepend(&'static [u8]),
    /// Append these bytes, inserting a line feed first if needed.
    Append(&'static [u8]),
    /// Replace each line ending (LF, CR or CRLF) with this string.
    /// Also give the file a final line ending if it lacks one.
    LineEnds(&'static str),
    /// Append this byte sequence the specified number of times, starting
    /// on a new line.
    AppendRepeated(&'static [u8], usize),
    /// Append a prefix, repeated bytes and a suffix on a new line.
    /// For example, put a long string of spaces inside a comment.
    AppendRun(&'static [u8], &'static [u8], usize, &'static [u8]),
}

impl Mutation {
    /// Returns `true` if applying this mutation changes any bytes.
    /// For example, converting a file with only CRLF endings and a final
    /// line break to CRLF leaves it unchanged.
    pub fn varies(&self, source: &str) -> bool {
        self.apply(source) != source.as_bytes()
    }

    /// Returns the bytes of the modified file, which may contain invalid UTF-8.
    pub fn apply(&self, source: &str) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Mutation::Prepend(bytes) => {
                out.extend(*bytes);
                out.extend(source.as_bytes());
            }
            Mutation::Append(bytes) => {
                out.extend(source.as_bytes());
                if !source.ends_with('\n') {
                    out.push(b'\n');
                }
                out.extend(*bytes);
            }
            Mutation::LineEnds(end) => {
                // Each line end once, however the source spelt it.
                let mut unix = source.replace("\r\n", "\n").replace('\r', "\n");
                // A file of one line has a line end to spell too.
                if !unix.ends_with('\n') {
                    unix.push('\n');
                }
                out.extend(unix.replace('\n', end).as_bytes());
            }
            Mutation::AppendRepeated(bytes, n) => {
                out.extend(source.as_bytes());
                if !source.ends_with('\n') {
                    out.push(b'\n');
                }
                for _ in 0..*n {
                    out.extend(*bytes);
                }
            }
            Mutation::AppendRun(before, run, n, after) => {
                out.extend(source.as_bytes());
                if !source.ends_with('\n') {
                    out.push(b'\n');
                }
                out.extend(*before);
                for _ in 0..*n {
                    out.extend(*run);
                }
                out.extend(*after);
            }
        }
        out
    }
}

use Mutation::{Append, AppendRepeated, AppendRun, LineEnds, Prepend};

const TABLE: &[(Dimension, Mutation, &str)] = &[
    // A top-level module fits after either a namespace or a module.
    // A top-level `let` would be invalid inside a namespace.
    (
        Dimension::LineDirective,
        Append(b"#line 1 \"Other.fs\"\nmodule HostileAfterLine =\n    let x = 1\n"),
        "a line directive naming another file: diagnostics after it are reported there",
    ),
    (
        Dimension::LineDirective,
        Append(b"# 1 \"Other.fs\"\nmodule HostileAfterShortLine =\n    let x = 1\n"),
        "the short form of the directive",
    ),
    // A top-level module fits after either a namespace or a module.
    // A top-level `let` would be invalid inside a namespace.
    (
        Dimension::LineDirective,
        Append(b"#line 100000\nmodule HostileAfterFarLine =\n    let x = 1\n"),
        "a directive that moves the line and keeps the file",
    ),
    (
        Dimension::LineDirective,
        Append(b"(* c *) #line 1 \"Other.fs\"\nmodule HostileAfterLateLine =\n    let x = 1\n"),
        "a directive after a comment on its line, which a scan of line starts misses",
    ),
    (
        Dimension::DirectiveLookalike,
        Append(b"// C# 12+ and #line 1 \"Other.fs\" in a comment\n"),
        "directive-shaped text in a comment: a pattern matched it and refused a real project",
    ),
    (
        Dimension::DirectiveLookalike,
        Append(b"module HostileText =\n    let text = \"\n#line 1 \\\"Other.fs\\\"\n\"\n"),
        "directive-shaped text at the start of a line inside a string",
    ),
    (
        Dimension::DirectiveLookalike,
        Append(b"module HostileOperator =\n    let (+//) a b = a + b\n"),
        "an operator holding the characters that start a line comment",
    ),
    (
        Dimension::DirectiveLookalike,
        Append(b"module HostileTriple =\n    let text = \"\"\"\n#r \"Lib.dll\"\n#if EDITING\n\"\"\"\n"),
        "directives inside a triple-quoted string",
    ),
    (
        Dimension::ScriptDirective,
        Append(b"#r \"Hostile.dll\"\n"),
        "a reference directive: a script's, and an error or a no-op in a compiled source",
    ),
    (
        Dimension::ScriptDirective,
        Append(b"#load \"Hostile.fsx\"\n"),
        "a load directive",
    ),
    (
        Dimension::ScriptDirective,
        Append(b"#if EDITING\n#r \"Hostile.dll\"\n#endif\n"),
        "a reference only an editing tool sees",
    ),
    (
        Dimension::ToolDefine,
        Append(b"#if EDITING\nmodule HostileOnlyWhenEditing =\n    let x = 1\n#endif\n"),
        "a symbol FCS's editor services define and fsc does not",
    ),
    (
        Dimension::ToolDefine,
        Append(b"#if COMPILED\nmodule HostileOnlyWhenCompiled =\n    let x = 1\n#else\nmodule HostileOnlyWhenNot =\n    let x = 1\n#endif\n"),
        "a symbol fsc defines and a script host does not",
    ),
    (
        Dimension::ToolDefine,
        Append(b"#if INTERACTIVE\nmodule HostileOnlyWhenInteractive =\n    let x = 1\n#endif\n"),
        "a symbol only F# Interactive defines",
    ),
    (
        Dimension::LongRun,
        AppendRepeated(b" ", 32_768),
        "tens of thousands of blanks on one line, on which a backtracking pattern is quadratic",
    ),
    (
        Dimension::LongRun,
        AppendRepeated(b"\n", 100_000),
        "a hundred thousand empty lines",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", b"a", 100_000, b"\n"),
        "an identifier of a hundred thousand ASCII letters",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", "\u{e9}".as_bytes(), 100_000, b"\n"),
        "an identifier of a hundred thousand two-byte letters: a lexer that matches a run of a \
         Unicode class by recursion overflows its stack",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", "\u{4e2d}".as_bytes(), 100_000, b"\n"),
        "an identifier of a hundred thousand three-byte letters",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"x", "a\u{e9}\u{4e2d}_'1".as_bytes(), 20_000, b"\n"),
        "an identifier of a hundred and twenty thousand mixed identifier characters",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"// ", "\u{e9}".as_bytes(), 100_000, b"\n"),
        "a line comment of a hundred thousand two-byte characters",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"module ``", "\u{e9}".as_bytes(), 100_000, b"`` =\n    let x = 1\n"),
        "a backticked module name of a hundred thousand two-byte characters",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", b"1", 100_000, b"\n"),
        "a number of a hundred thousand ASCII digits",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", "\u{663}".as_bytes(), 100_000, b"\n"),
        "a number of a hundred thousand Arabic-Indic digits, two bytes each (F# accepts every \
         BMP decimal digit in a number)",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", "\u{ff13}".as_bytes(), 100_000, b"\n"),
        "a number of a hundred thousand fullwidth digits, three bytes each",
    ),
    (
        Dimension::LongRun,
        AppendRun("let x = \u{663}'".as_bytes(), "\u{663}".as_bytes(), 100_000, b"\n"),
        "`let x = ٣'` and a hundred thousand digits, which make one malformed literal ending \
         in a long run of identifier characters",
    ),
    (
        Dimension::ByteOrderMark,
        Prepend("\u{feff}".as_bytes()),
        "a UTF-8 byte order mark, which is no part of the first token",
    ),
    (
        Dimension::LineEnds,
        LineEnds("\r\n"),
        "Windows line ends: one line end each, two characters to a position",
    ),
    (
        Dimension::LineEnds,
        LineEnds("\r"),
        "bare carriage returns, which .NET's line reader splits at",
    ),
    (
        Dimension::LineEnds,
        Append("// \u{2028} and \u{85} in a comment\n".as_bytes()),
        "Unicode line separators, which are line ends to some line counters and not to the compiler",
    ),
    (
        Dimension::NotText,
        Append(b"// \xff in a comment\n"),
        "a byte that is not UTF-8",
    ),
    (
        Dimension::NotText,
        Append(b"// \0 in a comment\n"),
        "a NUL",
    ),
];

/// All the source mutations to try.
pub fn alphabet() -> &'static Alphabet<Mutation> {
    static ALPHABET: OnceLock<Alphabet<Mutation>> = OnceLock::new();
    ALPHABET.get_or_init(|| {
        Alphabet::new(
            Kind::SourceText,
            TABLE
                .iter()
                .map(|(dimension, value, why)| Entry {
                    dimension: *dimension,
                    value: *value,
                    why,
                })
                .collect(),
        )
    })
}

/// Chooses a mutation for a randomly generated case. Returns `None`
/// when you should use the unmodified input.
///
/// With uniformly random `entropy`, one case in [`RATE`](super::RATE)
/// receives a mutation on average. Each dimension has the same chance
/// of selection, even if it has many more examples than another.
pub fn draw(entropy: u64) -> Option<&'static Entry<Mutation>> {
    if !entropy.is_multiple_of(super::RATE) {
        return None;
    }
    let entries = alphabet().entries();
    let dimensions: std::collections::BTreeSet<Dimension> =
        entries.iter().map(|e| e.dimension).collect();
    // Choose the dimension first. Otherwise long runs, which have
    // many examples, would dominate cases like the byte order mark.
    let n = entropy / super::RATE;
    let count = dimensions.len() as u64;
    let dimension = *dimensions.iter().nth((n % count) as usize)?;
    let of: Vec<&Entry<Mutation>> = entries
        .iter()
        .filter(|e| e.dimension == dimension)
        .collect();
    of.get(((n / count) % of.len() as u64) as usize).copied()
}

/// Number of additional source files [`sweep`] asks the test to generate.
pub const GENERATED_TEXTS: usize = 256;

/// Applies a mutation to `base`. Returns `None` for unchanged output or
/// invalid UTF-8. A string can still contain NUL bytes.
pub fn mutated(mutation: &Mutation, base: &str) -> Option<String> {
    if !mutation.varies(base) {
        return None;
    }
    String::from_utf8(mutation.apply(base)).ok()
}

/// Runs `check` on complete source files and records the results in `census`.
///
/// For each string in `fixed`, checks the original and every variant that
/// [`mutated`] can produce. Then checks [`GENERATED_TEXTS`] cases from
/// `generated`, using [`draw`] to decide whether to vary each one.
///
/// Return `Ok` with a short label for the report, or `Err` with the reason
/// the test failed. The sweep finishes the census for you. Pass the
/// manifest update command as `regenerate`.
///
/// # Panics
///
/// Panics if the census doesn't require exactly the source dimensions,
/// `generated` fails to produce a value, `check` reports an error, or the
/// generated cases alone leave a source dimension untested. The checks in
/// [`Census::finish`](super::census::Census::finish) also apply.
pub fn sweep(
    census: super::census::Census,
    regenerate: &str,
    fixed: &[&str],
    generated: impl proptest::strategy::Strategy<Value = String>,
    check: impl FnMut(&str) -> Result<&'static str, String>,
) {
    sweep_pieces(
        census,
        regenerate,
        fixed,
        generated,
        |text| vec![text],
        check,
    );
}

/// Like [`sweep`], but passes one line at a time to `check`. Splits at
/// line feeds only, so a carriage return stays at the end of the line.
///
/// For each modified text, checks each distinct line once. Only a
/// nonempty line absent from the original text counts towards the
/// mutation's dimension. For example, adding many empty lines earns no
/// coverage, but adding a long line of spaces can.
///
/// # Panics
///
/// Panics under the same conditions as [`sweep`].
pub fn sweep_lines(
    census: super::census::Census,
    regenerate: &str,
    fixed: &[&str],
    generated: impl proptest::strategy::Strategy<Value = String>,
    check: impl FnMut(&str) -> Result<&'static str, String>,
) {
    sweep_pieces(census, regenerate, fixed, generated, lines, check);
}

/// `text` cut at line feeds only.
fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// Lists the distinct pieces of the modified input. Marks a piece as new
/// if it's nonempty and didn't occur in `base`.
fn classify_pieces<'a>(
    base: &str,
    mutated: &'a str,
    cut: impl Fn(&str) -> Vec<&str>,
) -> std::collections::BTreeMap<&'a str, bool> {
    let before: std::collections::BTreeSet<&str> = cut(base).into_iter().collect();
    cut(mutated)
        .into_iter()
        .map(|piece| (piece, !piece.is_empty() && !before.contains(piece)))
        .collect()
}

/// Runs a sweep on each part of the input selected by `cut`.
fn sweep_pieces(
    census: super::census::Census,
    regenerate: &str,
    fixed: &[&str],
    generated: impl proptest::strategy::Strategy<Value = String>,
    cut: impl Fn(&str) -> Vec<&str>,
    mut check: impl FnMut(&str) -> Result<&'static str, String>,
) {
    use proptest::prelude::Rng as _;
    use proptest::strategy::ValueTree as _;
    use std::collections::BTreeSet;
    let owed = census.owed();
    assert_eq!(
        owed,
        Kind::SourceText.dimensions().collect::<BTreeSet<_>>(),
        "sweep draws every source dimension, so its census excludes none"
    );
    let entries = alphabet().entries();
    let mut run = |hostile: BTreeSet<Dimension>, piece: &str| match check(piece) {
        Ok(outcome) => census.reached(&hostile, outcome),
        Err(why) => panic!("{hostile:?}, {piece:?}: {why}"),
    };
    // Return whether the checker saw a new, nonempty piece.
    // A mutation can change a whole file without adding such a line.
    let mut check_input = |base: &str, drawn: Option<(Dimension, &str)>| {
        let mut carried = false;
        match drawn {
            Some((dimension, text)) => {
                for (piece, new) in classify_pieces(base, text, &cut) {
                    run(new.then_some(dimension).into_iter().collect(), piece);
                    carried |= new;
                }
            }
            None => {
                for piece in cut(base) {
                    run(BTreeSet::new(), piece);
                }
            }
        }
        carried
    };
    for base in fixed {
        check_input(base, None);
        for entry in entries {
            if let Some(text) = mutated(&entry.value, base) {
                check_input(base, Some((entry.dimension, &text)));
            }
        }
    }
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut mixed = BTreeSet::new();
    for _ in 0..GENERATED_TEXTS {
        let base = generated
            .new_tree(&mut runner)
            .expect("a generated text")
            .current();
        let entropy = runner.rng().next_u64();
        let drawn =
            draw(entropy).and_then(|entry| Some((entry.dimension, mutated(&entry.value, &base)?)));
        let drawn = drawn.as_ref().map(|(d, text)| (*d, text.as_str()));
        if check_input(&base, drawn) {
            mixed.extend(drawn.map(|(dimension, _)| dimension));
        }
    }
    assert_eq!(
        mixed, owed,
        "the generated pass reached these of the owed source dimensions"
    );
    census.finish(regenerate);
}

#[cfg(test)]
mod tests {
    use super::super::census::{Census, Declared};
    use super::*;
    use proptest::strategy::{Just, NewTree, Strategy};
    use proptest::test_runner::TestRunner;
    use std::collections::BTreeSet;

    /// Check that the alphabet contains every row in the source table
    /// and covers every source dimension.
    #[test]
    fn the_alphabet_covers_every_source_dimension() {
        let alphabet = alphabet();
        assert_eq!(alphabet.kind(), Kind::SourceText);
        let entries: Vec<_> = alphabet
            .entries()
            .iter()
            .map(|e| (e.dimension, e.value, e.why))
            .collect();
        assert_eq!(entries, TABLE.to_vec());
        let covered: BTreeSet<_> = entries.iter().map(|(d, _, _)| *d).collect();
        assert_eq!(covered, Kind::SourceText.dimensions().collect());
    }

    /// Creates a census for the source tests with the given exclusions.
    fn census(excluded: &[(Dimension, &'static str)]) -> Census {
        let declared = Declared {
            harness: "crates/demo/src/x.rs".into(),
            census: "test".into(),
            kinds: BTreeSet::from([Kind::SourceText]),
        };
        Census::new(declared, excluded)
    }

    /// Check that a failure on a modified input identifies the dimension,
    /// the text and the reason.
    #[test]
    #[should_panic(expected = r#"{LineEnds}, "x\r": no bare carriage return"#)]
    fn sweep_reports_a_failure_on_modified_text() {
        sweep(census(&[]), "regen", &["x"], Just("x".to_owned()), |text| {
            if text == "x\r" {
                Err("no bare carriage return".to_owned())
            } else {
                Ok("held")
            }
        });
    }

    #[test]
    #[should_panic(expected = "its census excludes none")]
    fn a_sweep_refuses_a_census_with_an_exclusion() {
        let excluded = [(Dimension::LineEnds, "the subject reads one line")];
        sweep(
            census(&excluded),
            "regen",
            &["x"],
            Just("x".to_owned()),
            |_| Ok("held"),
        );
    }

    /// Generates `x` and resets the random number generator on every
    /// draw, so the sweep chooses the same random number each time.
    #[derive(Debug)]
    struct StartsOver;

    impl Strategy for StartsOver {
        type Tree = Just<String>;
        type Value = String;

        fn new_tree(&self, runner: &mut TestRunner) -> NewTree<Self> {
            *runner = TestRunner::deterministic();
            Just("x".to_owned()).new_tree(runner)
        }
    }

    /// Even if the fixed cases cover every dimension, the generated
    /// cases must cover them too.
    #[test]
    #[should_panic(expected = "the generated pass reached these")]
    fn a_sweep_whose_generated_pass_misses_a_dimension_fails() {
        sweep(census(&[]), "regen", &["x"], StartsOver, |_| Ok("held"));
    }

    /// Only the mutation that adds empty lines should fail to produce
    /// a new nonempty line in these examples.
    #[test]
    fn adding_empty_lines_does_not_count_towards_coverage() {
        for base in ["", "x", "x\n", "x\ny"] {
            for entry in alphabet().entries() {
                let Some(text) = mutated(&entry.value, base) else {
                    continue;
                };
                let pieces = classify_pieces(base, &text, lines);
                assert_eq!(
                    pieces.values().any(|new| *new),
                    !matches!(entry.value, AppendRepeated(b"\n", _)),
                    "{base:?} under {:?}",
                    entry.value
                );
                for old in lines(base) {
                    assert_ne!(pieces.get(old), Some(&true), "{base:?}");
                }
            }
        }
    }

    /// Give the checker a long line of blanks without the line feed
    /// and verify that its failure is reported.
    #[test]
    #[should_panic(expected = "{LongRun}")]
    fn sweep_lines_checks_the_entire_long_line() {
        sweep_lines(census(&[]), "regen", &["x"], Just("x".to_owned()), |line| {
            assert!(!line.contains('\n'), "{line:?}");
            if line.len() > 1000 && line.trim().is_empty() {
                Err("a long line of blanks".to_owned())
            } else {
                Ok("held")
            }
        });
    }

    /// Reference implementation of [`Mutation::apply`] that scans the
    /// input one character at a time to recognise line endings.
    fn model(mutation: &Mutation, source: &str) -> Vec<u8> {
        let ended = if source.ends_with('\n') {
            source.to_owned()
        } else {
            format!("{source}\n")
        };
        match *mutation {
            Prepend(bytes) => [bytes, source.as_bytes()].concat(),
            Append(bytes) => [ended.as_bytes(), bytes].concat(),
            AppendRepeated(bytes, n) => [ended.as_bytes(), bytes.repeat(n).as_slice()].concat(),
            AppendRun(before, run, n, after) => {
                [ended.as_bytes(), before, run.repeat(n).as_slice(), after].concat()
            }
            LineEnds(end) => {
                let mut out = String::new();
                let mut last_was_end = false;
                let mut chars = source.chars().peekable();
                while let Some(c) = chars.next() {
                    last_was_end = c == '\n' || c == '\r';
                    if c == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    if last_was_end {
                        out.push_str(end);
                    } else {
                        out.push(c);
                    }
                }
                if !last_was_end {
                    out.push_str(end);
                }
                out.into_bytes()
            }
        }
    }

    /// Compare each mutation to the model. Vary the number of bytes,
    /// repeat counts and line endings, including empty files, missing
    /// final line endings, consecutive endings and Unicode separators.
    #[test]
    fn apply_and_varies_agree_with_the_reference_model() {
        let grid = [
            Prepend(b""),
            Prepend(b"x"),
            Append(b""),
            Append(b"x"),
            Append(b"x\n"),
            AppendRepeated(b"", 2),
            AppendRepeated(b"ab", 0),
            AppendRepeated(b"ab", 1),
            AppendRepeated(b"ab", 2),
            AppendRepeated(b"ab", 3),
            AppendRun(b"", b"", 0, b""),
            AppendRun(b"(", b"ab", 0, b")"),
            AppendRun(b"(", b"ab", 2, b")"),
            AppendRun(b"", b"a", 3, b""),
            LineEnds("\n"),
            LineEnds("\r"),
            LineEnds("\r\n"),
        ];
        let ends = ["\n", "\r", "\r\n"];
        // Each line end after each, bare and between text.
        let pairs = ends.iter().flat_map(|a| {
            ends.iter()
                .flat_map(move |b| [format!("{a}{b}"), format!("x{a}y{b}z")])
        });
        let sources = [
            "",
            "x",
            "\n",
            "\r",
            "x\n",
            "x\r",
            "x\r\n",
            "a\r\nb\rc\nd",
            "\r\r\n",
            // Line separators that are no line end to `apply`.
            "a\u{85}b\u{2028}c\u{2029}d",
            "module M\nlet x = 1",
            "\u{feff}\u{e9}\n",
        ]
        .map(String::from)
        .into_iter()
        .chain(pairs)
        .collect::<Vec<_>>();
        let table = alphabet().entries().iter().map(|e| e.value);
        for mutation in grid.into_iter().chain(table) {
            for source in &sources {
                let source = source.as_str();
                let want = model(&mutation, source);
                assert_eq!(mutation.apply(source), want, "{mutation:?} of {source:?}");
                assert_eq!(
                    mutation.varies(source),
                    want != source.as_bytes(),
                    "{mutation:?} of {source:?}"
                );
            }
        }

        // The model's answers, pinned where it could share a mistake.
        assert_eq!(Prepend(b"\xef\xbb\xbf").apply("x"), b"\xef\xbb\xbfx");
        assert_eq!(Append(b"B").apply("x"), b"x\nB");
        assert_eq!(Append(b"B").apply("x\n"), b"x\nB");
        assert_eq!(AppendRepeated(b"ab", 3).apply("x"), b"x\nababab");
        assert_eq!(AppendRepeated(b"ab", 2).apply("x\n"), b"x\nabab");
        assert_eq!(LineEnds("\r\n").apply(""), b"\r\n");
        assert_eq!(LineEnds("\r").apply("\r\r\n"), b"\r\r");
        assert!(!Append(b"").varies("a\n"));
        assert!(Append(b"").varies("a"));
        assert!(!Prepend(b"").varies("a"));
        assert!(!AppendRepeated(b"x", 0).varies("a\n"));
    }

    /// Check properties visible in the bytes of a modified file, including
    /// line directives, long runs, line endings and the byte order mark.
    /// The effects of script directives, conditional compilation and
    /// lookalike text depend on how the compiler interprets the source.
    #[test]
    fn source_mutations_produce_the_expected_bytes_and_lines() {
        let source = "module M\nlet x = 1\n";
        let appended = |dimension| -> BTreeSet<Vec<u8>> {
            alphabet()
                .of(dimension)
                .map(|e| e.value.apply(source)[source.len()..].to_vec())
                .collect()
        };
        let directives: BTreeSet<_> = appended(Dimension::LineDirective)
            .into_iter()
            .map(|added| {
                let added = String::from_utf8(added).unwrap();
                let mut lines = added.lines();
                let directive = lines.next().unwrap().to_owned();
                assert!(
                    lines.next().is_some_and(|l| l.starts_with("module ")),
                    "no declaration after {directive:?}"
                );
                directive
            })
            .collect();
        assert_eq!(
            directives,
            BTreeSet::from(
                [
                    "#line 1 \"Other.fs\"",
                    "# 1 \"Other.fs\"",
                    "#line 100000",
                    "(* c *) #line 1 \"Other.fs\"",
                ]
                .map(String::from)
            )
        );
        assert_eq!(
            appended(Dimension::LongRun),
            BTreeSet::from([
                vec![b' '; 32_768],
                vec![b'\n'; 100_000],
                format!("{}\n", "a".repeat(100_000)).into_bytes(),
                format!("{}\n", "\u{e9}".repeat(100_000)).into_bytes(),
                format!("{}\n", "\u{4e2d}".repeat(100_000)).into_bytes(),
                format!("x{}\n", "a\u{e9}\u{4e2d}_'1".repeat(20_000)).into_bytes(),
                format!("// {}\n", "\u{e9}".repeat(100_000)).into_bytes(),
                format!("module ``{}`` =\n    let x = 1\n", "\u{e9}".repeat(100_000)).into_bytes(),
                format!("{}\n", "1".repeat(100_000)).into_bytes(),
                format!("{}\n", "\u{663}".repeat(100_000)).into_bytes(),
                format!("{}\n", "\u{ff13}".repeat(100_000)).into_bytes(),
                format!("let x = \u{663}'{}\n", "\u{663}".repeat(100_000)).into_bytes(),
            ])
        );
        let line_ends: BTreeSet<_> = alphabet()
            .of(Dimension::LineEnds)
            .map(|e| e.value.apply("x\ny"))
            .collect();
        assert!(
            line_ends.contains(b"x\r\ny\r\n".as_slice()),
            "{line_ends:?}"
        );
        assert!(line_ends.contains(b"x\ry\r".as_slice()), "{line_ends:?}");
        assert!(
            line_ends.iter().any(|file| {
                let text = String::from_utf8_lossy(file);
                text.contains('\u{2028}') && text.contains('\u{85}')
            }),
            "{line_ends:?}"
        );
        for entry in alphabet().of(Dimension::ByteOrderMark) {
            assert_eq!(
                entry.value.apply(source),
                [b"\xef\xbb\xbf".as_slice(), source.as_bytes()].concat(),
                "{}",
                entry.why
            );
        }
        let (mut invalid, mut nul) = (0, 0);
        for entry in alphabet().of(Dimension::NotText) {
            let mutated = entry.value.apply(source);
            let not_utf8 = String::from_utf8(mutated.clone()).is_err();
            let has_nul = mutated.contains(&0);
            assert!(not_utf8 || has_nul, "{} is text", entry.why);
            // The reason names what the bytes are.
            assert_eq!(
                (entry.why.contains("not UTF-8"), entry.why.contains("NUL")),
                (not_utf8, has_nul),
                "{}",
                entry.why
            );
            invalid += usize::from(not_utf8);
            nul += usize::from(has_nul);
        }
        assert!(
            invalid > 0 && nul > 0,
            "{invalid} not UTF-8, {nul} with a NUL"
        );
    }

    #[test]
    fn every_mutation_changes_the_file_and_keeps_its_text() {
        let source = "module M\nlet x = 1";
        for entry in alphabet().entries() {
            let mutated = entry.value.apply(source);
            assert_ne!(mutated, source.as_bytes(), "{}", entry.why);
            assert!(entry.value.varies(source), "{}", entry.why);
            match entry.value {
                Mutation::Prepend(_) => assert!(mutated.ends_with(source.as_bytes())),
                Mutation::Append(_) | Mutation::AppendRepeated(..) | Mutation::AppendRun(..) => {
                    assert!(
                        mutated.starts_with(b"module M\nlet x = 1\n"),
                        "{}",
                        entry.why
                    )
                }
                Mutation::LineEnds(end) => {
                    assert_eq!(
                        String::from_utf8(mutated).unwrap().replace(end, "\n"),
                        format!("{source}\n")
                    );
                    // A source already spelt with other line ends has each
                    // replaced once, none doubled.
                    assert_eq!(
                        entry.value.apply("a\r\nb\rc\nd"),
                        format!("a{end}b{end}c{end}d{end}").into_bytes()
                    );
                    // A file of one line has a line end to spell too.
                    assert_eq!(
                        entry.value.apply("let x = 1"),
                        format!("let x = 1{end}").into_bytes()
                    );
                    // A source spelt this way already is not varied, and
                    // says so.
                    let already = format!("a{end}b{end}");
                    assert!(!entry.value.varies(&already), "{}", entry.why);
                }
            }
        }
    }
}
