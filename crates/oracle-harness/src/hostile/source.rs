//! Hostile F# source text ([`Kind::SourceText`]).
//!
//! Not hostile *programs*: the generators of F# shapes are each harness's
//! own. These are the lexical states of a source file that a tool around the
//! compiler gets wrong while the compiler does not: a directive that moves
//! the positions a diagnostic reports, text that only looks like one, a
//! symbol only some tools define, bytes before or between the lines.
//!
//! A [`Mutation`] is applied to a source file a harness already has, which
//! must still mean what it meant. A mutation that adds a declaration adds a
//! module at column zero, which is a declaration a namespace takes as well
//! as a module does (a `let` is not), so the file it is appended to may end
//! in either. The mutations are for implementation files: a signature file
//! takes none of these declarations. Nor is every mutation one the compiler
//! accepts of every file (a module after an `[<EntryPoint>]` is an error, and
//! so are bare carriage returns between some tokens): a harness grades the
//! mutated file against its oracle's verdict on the mutated file, never
//! against the original's.

use std::sync::OnceLock;

use super::{Alphabet, Dimension, Entry, Kind};

/// One change to a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mutation {
    /// These bytes before the file.
    Prepend(&'static [u8]),
    /// These bytes after the file, which is first ended with a line feed.
    Append(&'static [u8]),
    /// Every line end (a line feed, a carriage return, or the two together)
    /// replaced by this, in the file ended with a line end if it had none.
    LineEnds(&'static str),
    /// These bytes this many times, after the file.
    AppendRepeated(&'static [u8], usize),
    /// After the file, the first bytes, the second this many times, then the
    /// third: a long run inside a construct (a comment, a backticked name).
    AppendRun(&'static [u8], &'static [u8], usize, &'static [u8]),
}

impl Mutation {
    /// Whether the mutation changes `source` at all. One that does not (line
    /// ends in a file that spells them so already) has put nothing hostile
    /// before the reader, and is no draw of its dimension.
    pub fn varies(&self, source: &str) -> bool {
        self.apply(source) != source.as_bytes()
    }

    /// The mutated file.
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
        "a number of a hundred thousand Arabic-Indic digits, two bytes each: F# reads every \
         BMP decimal digit as one",
    ),
    (
        Dimension::LongRun,
        AppendRun(b"", "\u{ff13}".as_bytes(), 100_000, b"\n"),
        "a number of a hundred thousand fullwidth digits, three bytes each",
    ),
    (
        Dimension::LongRun,
        AppendRun("let x = \u{663}'".as_bytes(), "\u{663}".as_bytes(), 100_000, b"\n"),
        "a number glued to a quote and a hundred thousand digits: a malformed literal whose tail \
         of identifier characters is the run",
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

/// The alphabet of hostile source mutations.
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

/// An entry of the alphabet chosen by `entropy` at [`RATE`](super::RATE), as
/// [`Alphabet::sample`](super::Alphabet::sample) chooses, but a dimension
/// first and then one of its entries: a dimension of many entries (the long
/// runs) is drawn no more often than one of a single entry (the byte order
/// mark), so that a harness's generated pass reaches every dimension
/// whatever their sizes. Every harness that draws source mutations at random
/// draws them here.
pub fn draw(entropy: u64) -> Option<&'static Entry<Mutation>> {
    if !entropy.is_multiple_of(super::RATE) {
        return None;
    }
    let entries = alphabet().entries();
    let dimensions: std::collections::BTreeSet<Dimension> =
        entries.iter().map(|e| e.dimension).collect();
    let n = entropy / super::RATE;
    let count = dimensions.len() as u64;
    let dimension = *dimensions.iter().nth((n % count) as usize)?;
    let of: Vec<&Entry<Mutation>> = entries
        .iter()
        .filter(|e| e.dimension == dimension)
        .collect();
    of.get(((n / count) % of.len() as u64) as usize).copied()
}

/// How many texts of a harness's own generator [`sweep`] draws.
pub const GENERATED_TEXTS: usize = 256;

/// `mutation` applied to `base`, when it changes it and leaves UTF-8 text: a
/// mutation that changes nothing is no draw of its dimension, and a subject
/// that takes a `&str` cannot be handed bytes that are not text (the
/// not-text dimension reaches it through its NUL).
pub fn mutated(mutation: &Mutation, base: &str) -> Option<String> {
    if !mutation.varies(base) {
        return None;
    }
    String::from_utf8(mutation.apply(base)).ok()
}

/// Hold `check` over hostile source text, for a harness whose subject reads
/// one text: each of `fixed` as it is and under every mutation of the
/// alphabet that [`mutated`] makes of it, then [`GENERATED_TEXTS`] texts of
/// the harness's own `generated`, a mutation applied to one in
/// [`RATE`](super::RATE). Each text that holds is recorded in `census`,
/// under the mutation's dimension or as the harness's own, with the outcome
/// `check` names (which properties held, say), and
/// the census is finished against its manifest (`regenerate` names the
/// command that rewrites it). The census must exclude nothing: a harness
/// whose subject cannot take a dimension draws by hand, so that a value of
/// the dimension reaching the subject still fails its census.
///
/// # Panics
///
/// If the census excludes a dimension; on the first text `check` refuses,
/// naming it, its dimension and why; if
/// the generated pass, not only the fixed texts, did not reach every owed
/// dimension; and as [`Census::finish`](super::census::Census::finish) does.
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

/// [`sweep`], for a harness whose subject reads one line at a time: `check`
/// is handed each different line of each text, cut at line feeds only (a
/// carriage return stays in its line), and a mutation is credited to its
/// dimension only for a line that carries it: one that is not empty, and is
/// no line of the text it mutates. The long-run dimension's hundred thousand
/// empty lines, say, are none, and the harness reaches that dimension by its
/// long line of blanks.
///
/// # Panics
///
/// As [`sweep`] does.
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

/// The different pieces of `mutated`, each with whether the mutation of
/// `base` that made it is what put it there: it is not empty, and is no
/// piece of `base`.
fn new_pieces<'a>(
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

/// [`sweep`] over the pieces that `cut` makes of each text.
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
    // Hand the subject `base` as it is, or as `drawn` mutates it, and say
    // whether a piece that the mutation put there reached it.
    let mut hand = |base: &str, drawn: Option<(Dimension, &str)>| {
        let mut carried = false;
        match drawn {
            Some((dimension, text)) => {
                for (piece, new) in new_pieces(base, text, &cut) {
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
        hand(base, None);
        for entry in entries {
            if let Some(text) = mutated(&entry.value, base) {
                hand(base, Some((entry.dimension, &text)));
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
        if hand(&base, drawn) {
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

    /// The alphabet is the table, row for row, so a harness that enumerates
    /// it reaches every dimension of the kind.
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

    /// A census of source text, excluding `excluded`.
    fn census(excluded: &[(Dimension, &'static str)]) -> Census {
        let declared = Declared {
            harness: "crates/demo/src/x.rs".into(),
            census: "test".into(),
            kinds: BTreeSet::from([Kind::SourceText]),
        };
        Census::new(declared, excluded)
    }

    /// A text the check refuses fails the sweep, naming its dimension, the
    /// text and the reason. The text is one only a mutation makes.
    #[test]
    #[should_panic(expected = r#"{LineEnds}, "x\r": no bare carriage return"#)]
    fn a_sweep_fails_on_a_text_its_check_refuses() {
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

    /// A strategy of `x` that starts the runner's random numbers over at
    /// each draw, so that the sweep takes the same number after every one.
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

    /// The generated pass must itself reach every dimension: here the fixed
    /// text reaches them all, and the generated texts at most one.
    #[test]
    #[should_panic(expected = "the generated pass reached these")]
    fn a_sweep_whose_generated_pass_misses_a_dimension_fails() {
        sweep(census(&[]), "regen", &["x"], StartsOver, |_| Ok("held"));
    }

    /// Every mutation of the alphabet puts a line there, but the hundred
    /// thousand empty ones; and what it puts there is no line of its base.
    #[test]
    fn only_the_empty_lines_carry_nothing_of_their_mutation() {
        for base in ["", "x", "x\n", "x\ny"] {
            for entry in alphabet().entries() {
                let Some(text) = mutated(&entry.value, base) else {
                    continue;
                };
                let pieces = new_pieces(base, &text, lines);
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

    /// A line sweep hands its check no line feed, and fails on a line that
    /// only a mutation makes.
    #[test]
    #[should_panic(expected = "{LongRun}")]
    fn a_line_sweep_hands_over_the_long_line() {
        sweep_lines(census(&[]), "regen", &["x"], Just("x".to_owned()), |line| {
            assert!(!line.contains('\n'), "{line:?}");
            if line.len() > 1000 && line.trim().is_empty() {
                Err("a long line of blanks".to_owned())
            } else {
                Ok("held")
            }
        });
    }

    /// [`Mutation::apply`], spelt another way: line ends are found by a scan
    /// of characters, not by replacement.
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

    /// Every mutation of the alphabet, and of a grid over `apply`'s own
    /// boundaries (no bytes and some, none to three repeats, each line end),
    /// against the model, on sources empty, of one line ended and not,
    /// spelling each line end and each pair of them, and holding the Unicode
    /// line separators.
    #[test]
    fn every_mutation_is_the_model_and_varies_where_it_changes_the_file() {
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

    /// The rows of the dimensions named here say what their reasons say, read
    /// off what they do to a file: the line directives in each spelling, each
    /// with a declaration after it to be reported in the other place; the
    /// long runs at their length; the line ends of each kind; the byte order
    /// mark before the file; and each not-text row's bytes as its reason
    /// names them. The rows of the other dimensions (lookalikes, script
    /// directives, tool defines) are F# text whose point no check of bytes
    /// can read, and are not checked here.
    #[test]
    fn the_byte_and_line_rows_are_what_their_reasons_say() {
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
