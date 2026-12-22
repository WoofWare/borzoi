//! The symbols a text is read under where its check is compared with its
//! printing's: the oracle's own, for each symbol the text reads.
//!
//! A text with a conditional-compilation directive is a different program
//! under different symbols, and the check-level comparison has two readers of
//! it: FCS, which checks the text as written, and our parser, whose tree is
//! printed. The verdict compares a program with its printing only if both
//! read one program.
//!
//! No list of the oracle's symbols is written here. FCS is asked, a symbol at
//! a time ([`defines`]), through the request every text is checked with
//! ([`check`]): the same op, file name and language version. A parse reads
//! its symbol set only through the names its preprocessor asks about
//! (`Preprocessed::queried_symbols`, which `preprocessor_queried_symbols`
//! holds to that), so a parse under a set that agrees with the oracle on each
//! of those names is the parse under the oracle's whole set, whatever else
//! that holds. [`read_as_checked`] parses until it has one.
//!
//! That is a reading under the oracle's symbols if the names recorded are all
//! the names read, if FCS defines for a text what it defines for the two
//! texts it was asked with, and if the two readers make one thing of a
//! condition. [`hold_branches`] takes none of the three on trust: it asks FCS
//! about the text itself, a branch at a time. A line that is an error where
//! it is read and nothing where it is skipped is put under each directive
//! that opens a branch, and FCS must report an error exactly where our
//! parser reads the line under the symbols the oracle answered for; and the
//! tree handed to it must be the tree of that parse, node for node. So the two
//! read the same lines of every branch the tree printed sees, whatever made
//! it so, and the corpus sweep holds each file with a directive to it before
//! it pins the file's verdict. A text whose lines the two lexers split
//! differently (one with a carriage return that no line feed follows) is
//! refused, held on no branch: a line put under a directive is under it for
//! both only where they agree what a line is. What it leaves to the parser
//! differentials (`parser_diff_ifdef`, `parser_corpus_diff`) is a line FCS
//! takes for a directive and our lexer does not, which opens a branch this
//! never marks; a line our lexer takes for a directive, in a branch it skips,
//! that FCS reads inside a string or a comment, where no line is an error;
//! and what each parser makes of the lines both read.
//!
//! [`conditionals`] holds both to FCS on texts whose branches are known:
//! each row is a text with a directive and the text of each of its branches,
//! FCS's check of the row must compare `same` with its check of exactly one
//! branch, and that must be the branch [`read_as_checked`]'s tree is the tree
//! of. [`PINNED`] pins which of a list of symbols FCS defines, so a change of
//! FCS's shows there by name. [`conditions`] is a closed grid of conditions
//! over three of those symbols, each read as a plain evaluation of it under
//! the oracle's answers decides, which holds the reading to finding every
//! symbol a condition comes to ask about.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_print::print_impl_file;

use super::check_level::{Check, SourceKind, check, compare};
use super::corpus::lower_whole;
use crate::common::{catch_unwind_silent, par_map};

/// FS0001, a type mismatch.
const TYPE_MISMATCH: i64 = 1;

/// A text that FCS's checker accepts exactly where `#if symbol` is
/// `accepted_where_defined`: its other branch binds a string to an `int`.
fn probe(symbol: &str, accepted_where_defined: bool) -> String {
    let (then, otherwise) = if accepted_where_defined {
        ("1", "\"\"")
    } else {
        ("\"\"", "1")
    };
    format!("#if {symbol}\nlet x: int = {then}\n#else\nlet x: int = {otherwise}\n#endif\n")
}

/// Whether `check`, the oracle's of a [`probe`] of `symbol`, accepts it.
///
/// # Panics
///
/// Panics if the oracle rejects the text for anything but its ill-typed
/// branch (FS0001): that is no reading of the directive as a condition.
fn accepts(symbol: &str, check: &Check) -> bool {
    match check {
        Check::Clean(_) => true,
        Check::Rejected(codes) if codes.iter().eq([&TYPE_MISMATCH]) => false,
        Check::Rejected(codes) => panic!(
            "the oracle rejects a text conditional on `{symbol}` for more than its ill-typed \
             branch: {codes:?}"
        ),
        Check::Unanswered(error) => {
            panic!("the oracle gives a text conditional on `{symbol}` no check: {error}")
        }
    }
}

/// Whether the oracle defines `symbol`, from whether it accepts the probe
/// well typed where the symbol is defined and the one well typed where it is
/// not.
///
/// # Panics
///
/// Panics if it accepts both or neither: one reading of the directive
/// accepts exactly one, and there is no answer to fall back on.
fn answer(symbol: &str, where_defined: bool, where_undefined: bool) -> bool {
    match (where_defined, where_undefined) {
        (true, false) => true,
        (false, true) => false,
        (both, _) => panic!(
            "the oracle reads `#if {symbol}` as no condition: of two texts with the branches \
             exchanged it {} both",
            if both { "accepts" } else { "rejects" }
        ),
    }
}

/// Whether `symbol` is defined where the oracle checks a text of `kind`:
/// FCS's own answer, through [`check`]. Two texts are checked, one well
/// typed only where `#if symbol` holds and one only where it does not; the
/// oracle must accept one and reject the other for its ill-typed branch
/// (FS0001), and which it accepts is the answer. Each answer is asked for
/// once in a process ([`once_per_key`]), so a run adds two checks for each
/// symbol its texts of a kind read.
///
/// # Panics
///
/// Panics if the two checks are not those of one reading of the directive
/// ([`accepts`], [`answer`]), as they are not for a `symbol` FCS reads as no
/// identifier.
pub fn defines(symbol: &str, kind: SourceKind) -> bool {
    static ANSWERS: Answers<(SourceKind, String), bool> = Mutex::new(BTreeMap::new());
    once_per_key(&ANSWERS, (kind, symbol.to_owned()), || {
        let accepted =
            |where_defined: bool| accepts(symbol, &check(&probe(symbol, where_defined), kind));
        answer(symbol, accepted(true), accepted(false))
    })
}

/// Answers by key, each computed once ([`once_per_key`]).
type Answers<K, V> = Mutex<BTreeMap<K, Arc<OnceLock<V>>>>;

/// The answer for `key`, which `compute` gives the first time the key is
/// asked for: callers that ask for one key at once wait for the one
/// computation, and callers that ask for different keys do not wait for each
/// other. A computation that panics leaves its key unanswered.
fn once_per_key<K: Ord, V: Copy>(
    answers: &Answers<K, V>,
    key: K,
    compute: impl FnOnce() -> V,
) -> V {
    let answer = Arc::clone(answers.lock().expect("the answers").entry(key).or_default());
    *answer.get_or_init(compute)
}

/// A text as the oracle reads it.
pub struct Reading {
    /// The text's parse at the version the oracle checks at, under the
    /// symbols of [`Reading::asked`] that the oracle defines.
    pub parse: Parse,
    /// Each symbol asked of the oracle, with its answer: every name the
    /// preprocessing of [`Reading::parse`] asked about, and every name an
    /// earlier parse on the way to it did.
    pub asked: BTreeMap<String, bool>,
}

/// `src` parsed as the oracle reads a text of `kind`: at the version it
/// checks at, with each symbol the parse's preprocessing asks about defined
/// exactly where the oracle defines it ([`defines`]).
///
/// A parse under the symbols known so far may ask about a name not yet asked
/// of the oracle: the preprocessor does not ask about an operand that `&&` or
/// `||` decides without (the `B` of `#if A && B` where `A` is undefined), and
/// does once the symbols found since leave the condition to it. So the parse
/// is repeated until it asks about none. Each repeat adds a name the text
/// holds, so there is a last.
pub fn read_as_checked(src: &str, kind: SourceKind) -> Reading {
    let mut asked: BTreeMap<String, bool> = BTreeMap::new();
    loop {
        let parse = parse_under(src, &defined_of(&asked));
        let unasked: Vec<String> = parse
            .preprocessor
            .queried_symbols
            .iter()
            .filter(|symbol| !asked.contains_key(*symbol))
            .cloned()
            .collect();
        if unasked.is_empty() {
            return Reading { parse, asked };
        }
        for symbol in unasked {
            let answer = defines(&symbol, kind);
            asked.insert(symbol, answer);
        }
    }
}

/// The symbols of `asked` that the oracle defines.
fn defined_of(asked: &BTreeMap<String, bool>) -> HashSet<String> {
    asked
        .iter()
        .filter(|&(_, &defined)| defined)
        .map(|(symbol, _)| symbol.clone())
        .collect()
}

/// `src` parsed at the version the oracle checks at, under `symbols`.
fn parse_under(src: &str, symbols: &HashSet<String>) -> Parse {
    parse_with_options(
        src,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols,
            lang: LanguageVersion::DEFAULT,
        },
    )
}

/// A line that is an error wherever F# reads it and nothing where it does
/// not: a closing parenthesis, which a text whose parentheses balance has no
/// place for, and which a branch that is skipped is skipped with.
const READ_OR_SKIPPED: &str = ")";

/// Every node and token of `parse`'s tree in order, each by its kind and
/// extent: two parses of one text with one of these read the same lines of it.
fn shape(parse: &Parse) -> Vec<(SyntaxKind, usize, usize)> {
    parse
        .root
        .descendants_with_tokens()
        .map(|element| {
            let range = element.text_range();
            (
                element.kind(),
                usize::from(range.start()),
                usize::from(range.end()),
            )
        })
        .collect()
}

/// Why [`hold_branches`] holds no branch of a text with a carriage return
/// that no line feed follows.
const LINES_SPLIT_DIFFERENTLY: &str = "the text holds a carriage return that no line feed \
    follows, which ends a line for our lexer and not for FCS's: a line put under a directive \
    is under it for both only where they split the text into the same lines";

/// Whether `src` holds a carriage return that no line feed follows.
fn holds_a_bare_carriage_return(src: &str) -> bool {
    let bytes = src.as_bytes();
    (0..bytes.len()).any(|at| bytes[at] == b'\r' && bytes.get(at + 1) != Some(&b'\n'))
}

/// Whether `parse`, of a text with [`READ_OR_SKIPPED`] at `at`, reads it: a
/// region the preprocessor skips is one token of the tree
/// ([`SyntaxKind::INACTIVECODE`]), and the line is read exactly if it is in
/// none.
fn reads_the_line_at(parse: &Parse, at: usize) -> bool {
    !parse.root.descendants_with_tokens().any(|element| {
        let range = element.text_range();
        element.kind() == SyntaxKind::INACTIVECODE
            && usize::from(range.start()) <= at
            && at < usize::from(range.end())
    })
}

/// Holds `reading`, of the text `src` of `kind`, to the oracle on each branch
/// it sees, and says how many it held.
///
/// The reading's tree must be that of `src` parsed under the symbols the
/// oracle answered that it defines ([`shape`]). Then, for each directive of
/// that parse that opens a branch (`#if`, `#elif`, `#else`), `src` with
/// [`READ_OR_SKIPPED`] on a line under that directive must be an error to FCS
/// exactly if our parser, under those symbols, reads the line
/// ([`reads_the_line_at`]). A directive in a branch our parser skips is none
/// of the parse's; FCS skips it too, with the branch around it, which is held.
///
/// `src` must be a text that parses with no error under `reading` and that
/// the oracle checks with no error, so that an error is the line's.
///
/// # Errors
///
/// Says that the tree is of another parse, or names the first directive whose
/// branch one reader reads and the other skips. A text with such a directive
/// and a carriage return that no line feed follows is refused, held on no
/// branch ([`LINES_SPLIT_DIFFERENTLY`]).
///
/// # Panics
///
/// Panics if the reading has a parse error, or if our parser reads the line
/// added and reports no error: the line is then no mark of a branch read.
pub fn hold_branches(src: &str, kind: SourceKind, reading: &Reading) -> Result<usize, String> {
    let openers: Vec<usize> = reading
        .parse
        .root
        .descendants_with_tokens()
        .filter(|element| {
            matches!(
                element.kind(),
                SyntaxKind::HASH_IF | SyntaxKind::HASH_ELIF | SyntaxKind::HASH_ELSE
            )
        })
        .map(|element| usize::from(element.text_range().start()))
        .collect();
    if !openers.is_empty() && holds_a_bare_carriage_return(src) {
        return Err(LINES_SPLIT_DIFFERENTLY.to_owned());
    }
    assert!(
        reading.parse.errors.is_empty(),
        "a reading with a parse error has no branch to hold"
    );
    let defined = defined_of(&reading.asked);
    if shape(&parse_under(src, &defined)) != shape(&reading.parse) {
        return Err(
            "the tree is not that of the text under the symbols the oracle answered for".to_owned(),
        );
    }
    let mut held = 0;
    for &opener in &openers {
        // The line's end for both lexers: the text holds no other.
        let line_end = src[opener..].find('\n').map_or(src.len(), |at| opener + at);
        let marked = format!(
            "{}\n{READ_OR_SKIPPED}{}",
            &src[..line_end],
            &src[line_end..]
        );
        let ours = parse_under(&marked, &defined);
        assert_eq!(
            ours.preprocessor.queried_symbols, reading.parse.preprocessor.queried_symbols,
            "the line added reads no symbol"
        );
        let we_read = reads_the_line_at(&ours, line_end + 1);
        assert!(
            !we_read || !ours.errors.is_empty(),
            "our parser reads the line added under the directive at {opener} and reports no error"
        );
        let fcs_reads = matches!(check(&marked, kind), Check::Rejected(_));
        if we_read != fcs_reads {
            let line = src[..opener].matches('\n').count() + 1;
            let (reader, skipper) = if fcs_reads {
                ("FCS", "our parser")
            } else {
                ("our parser", "FCS")
            };
            return Err(format!(
                "{reader} reads the branch that the directive on line {line} opens, and \
                 {skipper} skips it"
            ));
        }
        held += 1;
    }
    Ok(held)
}

/// Symbols with whether FCS defines each where it checks a text, of either
/// kind: its answer, pinned. `INTERACTIVE` and `EDITING` are a script's and
/// an editor's; the others are ones a compiler, a build or an SDK defines
/// elsewhere, and one nothing defines.
const PINNED: &[(&str, bool)] = &[
    ("INTERACTIVE", true),
    ("EDITING", true),
    ("COMPILED", false),
    ("DEBUG", false),
    ("TRACE", false),
    ("RELEASE", false),
    ("NET", false),
    ("NETCOREAPP", false),
    ("NETSTANDARD", false),
    ("NETFRAMEWORK", false),
    ("NET10_0", false),
    ("NET10_0_OR_GREATER", false),
    ("FSHARP", false),
    ("BORZOI_UNDEFINED", false),
];

/// A text with a conditional-compilation directive, and the text of each
/// branch it could be read as. No two branches check alike: each binds `x` at
/// a type of its own.
struct Conditional {
    text: String,
    branches: Vec<&'static str>,
    /// The branch FCS's check must take, where the row pins one.
    pinned: Option<&'static str>,
}

const INT: &str = "let x = 1\n";
const STRING: &str = "let x = \"one\"\n";
const FLOAT: &str = "let x = 1.0\n";

/// Each symbol of [`PINNED`] deciding between two branches (the text of
/// #1586 among them), and texts whose reading takes more than one symbol:
/// nested directives, an `#elif`, and conditions over several symbols, two
/// of them with operands a parse asks about only once it knows the oracle
/// defines the ones before ([`HIDDEN_BY_ONE`], [`HIDDEN_BY_TWO`]).
fn conditionals() -> Vec<Conditional> {
    let mut rows: Vec<Conditional> = PINNED
        .iter()
        .map(|&(symbol, defined)| Conditional {
            text: format!("#if {symbol}\n{INT}#else\n{STRING}#endif\n"),
            branches: vec![INT, STRING],
            pinned: Some(if defined { INT } else { STRING }),
        })
        .collect();
    let unpinned = |text: &str, branches: &[&'static str]| Conditional {
        text: text.to_owned(),
        branches: branches.to_vec(),
        pinned: None,
    };
    let pinned = |text: &str, taken: &'static str| Conditional {
        text: text.to_owned(),
        branches: vec![INT, STRING],
        pinned: Some(taken),
    };
    rows.extend([
        pinned(HIDDEN_BY_ONE, INT),
        pinned(HIDDEN_BY_TWO, STRING),
        unpinned(
            "\
#if INTERACTIVE
#if COMPILED
let x = 1
#else
let x = \"one\"
#endif
#else
let x = 1.0
#endif
",
            &[INT, STRING, FLOAT],
        ),
        unpinned(
            "\
#if COMPILED
let x = 1
#else
#if EDITING
let x = \"one\"
#else
let x = 1.0
#endif
#endif
",
            &[INT, STRING, FLOAT],
        ),
        unpinned(
            "\
#if COMPILED
let x = 1
#elif INTERACTIVE
let x = \"one\"
#else
let x = 1.0
#endif
",
            &[INT, STRING, FLOAT],
        ),
        unpinned(
            "#if INTERACTIVE && !COMPILED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            &[INT, STRING],
        ),
        unpinned(
            "#if COMPILED || BORZOI_UNDEFINED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            &[INT, STRING],
        ),
        unpinned(
            "#if !EDITING\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            &[INT, STRING],
        ),
    ]);
    rows
}

/// A text whose second symbol a parse asks about only under the first, which
/// the oracle defines.
const HIDDEN_BY_ONE: &str =
    "#if INTERACTIVE && EDITING\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n";

/// A text whose third symbol a parse asks about only under the first two,
/// which the oracle defines, and its second only under the first.
const HIDDEN_BY_TWO: &str =
    "#if INTERACTIVE && EDITING && COMPILED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n";

/// How the oracle's reading of `row`, as a text of `kind`, and ours are not
/// one reading.
fn misread(row: &Conditional, kind: SourceKind) -> Result<(), String> {
    let Check::Clean(original) = check(&row.text, kind) else {
        return Err("FCS reports an error in the text".to_owned());
    };
    let same_as = |text: &str| compare(&original, &check(text, kind)).to_string() == "same";
    let taken: Vec<&str> = row
        .branches
        .iter()
        .copied()
        .filter(|branch| same_as(branch))
        .collect();
    let &[taken] = taken.as_slice() else {
        return Err(format!(
            "FCS's check of the text compares `same` with its check of {} of the branches",
            taken.len()
        ));
    };
    if row.pinned.is_some_and(|pinned| pinned != taken) {
        return Err(format!(
            "FCS checks the branch {taken:?}, not the one pinned"
        ));
    }
    let Some(ours) = lower_whole(&row.text, kind) else {
        return Err("the text does not lower whole".to_owned());
    };
    if Some(&ours) != lower_whole(taken, kind).as_ref() {
        return Err(format!(
            "FCS checks the branch {taken:?}, and our tree prints {:?}",
            print_impl_file(&ours)
        ));
    }
    if !same_as(&print_impl_file(&ours)) {
        return Err("FCS's check of the printing differs from its check of the text".to_owned());
    }
    let held = hold_branches(&row.text, kind, &read_as_checked(&row.text, kind))?;
    if held == 0 {
        return Err("the reading sees no directive that opens a branch".to_owned());
    }
    Ok(())
}

/// The tree printed for a text with a directive is the tree of the branch
/// FCS checks, for a file and for a script, and FCS defines the symbols
/// [`PINNED`] says it does.
#[test]
fn a_conditional_text_is_read_as_the_branch_fcs_checks() {
    let rows = conditionals();
    let cells: Vec<(&Conditional, SourceKind)> = rows
        .iter()
        .flat_map(|row| [(row, SourceKind::File), (row, SourceKind::Script)])
        .collect();
    let misreadings = par_map(cells.len(), |i| {
        let (row, kind) = cells[i];
        misread(row, kind).map_err(|why| format!("{kind:?} {:?}: {why}", row.text))
    });
    let misreadings: Vec<String> = misreadings.into_iter().filter_map(Result::err).collect();
    assert!(misreadings.is_empty(), "{}", misreadings.join("\n"));
}

/// The names `parse`'s preprocessing asked about.
fn queried(parse: &Parse) -> Vec<&str> {
    parse
        .preprocessor
        .queried_symbols
        .iter()
        .map(String::as_str)
        .collect()
}

/// A symbol a parse does not ask about under the symbols known so far is
/// asked of the oracle once a parse does. An operand of `&&` is not read
/// while the one before it is undefined, so a parse under no symbol asks
/// about the first name alone, and each answer found brings the next into
/// view: the reading asks about every one.
#[test]
fn a_symbol_another_hides_is_asked_once_a_parse_reads_it() {
    let chains: [(&str, &[&str]); 2] = [
        (HIDDEN_BY_ONE, &["EDITING", "INTERACTIVE"]),
        (HIDDEN_BY_TWO, &["COMPILED", "EDITING", "INTERACTIVE"]),
    ];
    for (text, names) in chains {
        assert_eq!(
            queried(&parse_under(text, &HashSet::new())),
            ["INTERACTIVE"],
            "{text:?}"
        );
        let under_the_first = HashSet::from(["INTERACTIVE".to_owned()]);
        assert_eq!(
            queried(&parse_under(text, &under_the_first)),
            ["EDITING", "INTERACTIVE"],
            "{text:?}"
        );
        for kind in [SourceKind::File, SourceKind::Script] {
            let reading = read_as_checked(text, kind);
            let asked: Vec<&str> = reading.asked.keys().map(String::as_str).collect();
            assert_eq!(asked, names, "{kind:?} {text:?}");
            assert_eq!(queried(&reading.parse), names, "{kind:?} {text:?}");
        }
    }
}

/// A condition of a directive.
#[derive(Clone, Debug)]
enum Condition {
    Symbol(&'static str),
    Not(Box<Condition>),
    Both(Box<Condition>, Box<Condition>),
    Either(Box<Condition>, Box<Condition>),
}

impl Condition {
    /// The condition as a directive writes it, each operand of an operator
    /// in parentheses.
    fn text(&self) -> String {
        match self {
            Condition::Symbol(symbol) => (*symbol).to_owned(),
            Condition::Not(operand) => format!("!({})", operand.text()),
            Condition::Both(left, right) => format!("({}) && ({})", left.text(), right.text()),
            Condition::Either(left, right) => format!("({}) || ({})", left.text(), right.text()),
        }
    }

    /// Whether the condition holds where `defined` says which symbols are.
    fn holds(&self, defined: &impl Fn(&str) -> bool) -> bool {
        match self {
            Condition::Symbol(symbol) => defined(symbol),
            Condition::Not(operand) => !operand.holds(defined),
            Condition::Both(left, right) => left.holds(defined) && right.holds(defined),
            Condition::Either(left, right) => left.holds(defined) || right.holds(defined),
        }
    }

    /// How many `&&` and `||` the condition holds.
    fn joins(&self) -> usize {
        match self {
            Condition::Symbol(_) => 0,
            Condition::Not(operand) => operand.joins(),
            Condition::Both(left, right) | Condition::Either(left, right) => {
                1 + left.joins() + right.joins()
            }
        }
    }
}

/// Every condition over two symbols the oracle defines and one it does not
/// that is a symbol or its negation, two of those under `&&` or `||`, the
/// negation of such a pair, or such a pair and a third under either operator
/// on either side.
fn conditions() -> Vec<Condition> {
    let literals: Vec<Condition> = ["INTERACTIVE", "EDITING", "COMPILED"]
        .into_iter()
        .flat_map(|symbol| {
            let symbol = Condition::Symbol(symbol);
            [symbol.clone(), Condition::Not(Box::new(symbol))]
        })
        .collect();
    let joined = |left: &Condition, right: &Condition| {
        let (left, right) = (Box::new(left.clone()), Box::new(right.clone()));
        [
            Condition::Both(left.clone(), right.clone()),
            Condition::Either(left, right),
        ]
    };
    let pairs: Vec<Condition> = literals
        .iter()
        .flat_map(|left| literals.iter().flat_map(|right| joined(left, right)))
        .collect();
    let negated = pairs
        .iter()
        .map(|pair| Condition::Not(Box::new(pair.clone())));
    let triples = pairs.iter().flat_map(|pair| {
        literals
            .iter()
            .flat_map(|third| [joined(pair, third), joined(third, pair)].concat())
    });
    literals
        .iter()
        .cloned()
        .chain(pairs.iter().cloned())
        .chain(negated)
        .chain(triples)
        .collect()
}

/// A text is read as its condition decides under the oracle's symbols,
/// whatever the condition asks about and in whatever order: each condition of
/// [`conditions`] between two branches, as a file and as a script, lowers to
/// the tree of the branch that a plain evaluation of it under the oracle's
/// answers takes. The cells with one `&&` or `||` or none are held to FCS
/// branch by branch too ([`hold_branches`]), which holds the evaluation to
/// FCS's on each operator.
///
/// Half the cells take each branch, and in 496 of the 1878 of each kind the
/// reading asks the oracle about a name that the parse under no symbol does
/// not ask about: the counts are pinned.
#[test]
fn a_condition_is_read_as_the_oracles_symbols_decide_it() {
    let conditions = conditions();
    let cells: Vec<(&Condition, SourceKind)> = conditions
        .iter()
        .flat_map(|condition| {
            [
                (condition, SourceKind::File),
                (condition, SourceKind::Script),
            ]
        })
        .collect();
    let outcomes = par_map(cells.len(), |i| {
        let (condition, kind) = cells[i];
        let text = format!("#if {}\n{INT}#else\n{STRING}#endif\n", condition.text());
        let holds = condition.holds(&|symbol| defines(symbol, kind));
        let taken = if holds { INT } else { STRING };
        let reading = read_as_checked(&text, kind);
        if lower_whole(&text, kind) != lower_whole(taken, kind) {
            return Err(format!(
                "{kind:?} {text:?}: the tree is not that of {taken:?}"
            ));
        }
        let held_to_fcs = condition.joins() <= 1;
        if held_to_fcs {
            let held = hold_branches(&text, kind, &reading);
            if held != Ok(2) {
                return Err(format!("{kind:?} {text:?}: held {held:?}"));
            }
        }
        let first = parse_under(&text, &HashSet::new());
        let found_later = reading
            .asked
            .keys()
            .any(|name| !first.preprocessor.queried_symbols.contains(name));
        Ok((holds, found_later, held_to_fcs))
    });
    let failures: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().err()).collect();
    assert!(failures.is_empty(), "{failures:#?}");
    let count = |of: fn(&(bool, bool, bool)) -> bool| {
        outcomes.iter().flatten().filter(|cell| of(cell)).count()
    };
    assert_eq!(
        (
            outcomes.len(),
            count(|&(holds, _, _)| holds),
            count(|&(_, found_later, _)| found_later),
            count(|&(_, _, held_to_fcs)| held_to_fcs),
        ),
        (2 * 1878, 2 * 939, 2 * 496, 2 * 150)
    );
}

/// The words of a directive in a string are no directive, and ask for no
/// symbol.
#[test]
fn a_directive_in_a_string_asks_for_no_symbol() {
    let text = "let x = \"\"\"\n#if INTERACTIVE\n\"\"\"\n";
    for kind in [SourceKind::File, SourceKind::Script] {
        assert!(read_as_checked(text, kind).asked.is_empty(), "{kind:?}");
    }
}

/// A reading that is not the oracle's is not held, whichever half of it is
/// wrong: one whose answer for a symbol is not the oracle's, though its tree
/// is the parse under its answers, and one whose answers are the oracle's and
/// whose tree is the parse under other symbols.
#[test]
fn a_reading_that_is_not_the_oracles_is_not_held() {
    let text = "#if INTERACTIVE\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n";
    for kind in [SourceKind::File, SourceKind::Script] {
        let oracles = read_as_checked(text, kind);
        assert_eq!(hold_branches(text, kind, &oracles), Ok(2), "{kind:?}");

        let answered_wrongly = BTreeMap::from([("INTERACTIVE".to_owned(), false)]);
        let reading = Reading {
            parse: parse_under(text, &defined_of(&answered_wrongly)),
            asked: answered_wrongly,
        };
        assert_eq!(
            hold_branches(text, kind, &reading),
            Err(
                "FCS reads the branch that the directive on line 1 opens, and our parser skips it"
                    .to_owned()
            ),
            "{kind:?}"
        );

        let reading = Reading {
            parse: parse_under(text, &HashSet::new()),
            asked: oracles.asked,
        };
        assert_eq!(
            hold_branches(text, kind, &reading),
            Err(
                "the tree is not that of the text under the symbols the oracle answered for"
                    .to_owned()
            ),
            "{kind:?}"
        );
    }
}

/// `text` with its line ends spelt as `ends` gives them, in order: one for
/// each line feed of `text`.
fn with_line_ends(text: &str, ends: &[&str]) -> String {
    let lines: Vec<&str> = text.split_terminator('\n').collect();
    assert_eq!(lines.len(), ends.len(), "a line end for each line");
    lines
        .iter()
        .zip(ends)
        .flat_map(|(line, end)| [*line, *end])
        .collect()
}

/// Every way to spell `n` line ends, each a line feed, a carriage return and
/// a line feed, or a carriage return alone.
fn line_end_spellings(n: usize) -> Vec<Vec<&'static str>> {
    (0..n).fold(vec![Vec::new()], |spellings, _| {
        spellings
            .iter()
            .flat_map(|spelling| {
                ["\n", "\r\n", "\r"].map(|end| spelling.iter().copied().chain([end]).collect())
            })
            .collect()
    })
}

/// A text with a directive is held whichever way its line ends are spelt
/// that both lexers split alike, and refused where one is a carriage return
/// alone: every spelling of the five line ends of a text FCS takes the `#if`
/// branch of, and of one it takes the `#else` branch of, as a file and as a
/// script. A spelling that is held is held as its text is, on both branches,
/// with the tree of the branch FCS checks.
#[test]
fn a_text_is_held_under_each_line_end_both_lexers_split_at() {
    let rows = [
        (
            "#if INTERACTIVE\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            INT,
        ),
        (
            "#if COMPILED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            STRING,
        ),
    ];
    let spellings = line_end_spellings(5);
    assert_eq!(spellings.len(), 243);
    let cells: Vec<(&str, &str, &Vec<&str>, SourceKind)> = rows
        .iter()
        .flat_map(|&(text, taken)| spellings.iter().map(move |ends| (text, taken, ends)))
        .flat_map(|(text, taken, ends)| {
            [SourceKind::File, SourceKind::Script].map(|kind| (text, taken, ends, kind))
        })
        .collect();
    let outcomes = par_map(cells.len(), |i| {
        let (text, taken, ends, kind) = cells[i];
        let spelt = with_line_ends(text, ends);
        let reading = read_as_checked(&spelt, kind);
        let held = hold_branches(&spelt, kind, &reading);
        let expected = if ends.contains(&"\r") {
            Err(LINES_SPLIT_DIFFERENTLY.to_owned())
        } else {
            Ok(2)
        };
        if held != expected {
            return Err(format!(
                "{kind:?} {spelt:?}: held {held:?}, not {expected:?}"
            ));
        }
        if held.is_ok() && lower_whole(&spelt, kind) != lower_whole(taken, kind) {
            return Err(format!(
                "{kind:?} {spelt:?}: the tree is not that of {taken:?}"
            ));
        }
        Ok(held.is_ok())
    });
    let failures: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().err()).collect();
    assert!(failures.is_empty(), "{failures:#?}");
    let held = outcomes.iter().filter(|o| **o == Ok(true)).count();
    assert_eq!((held, outcomes.len()), (2 * 2 * 32, 2 * 2 * 243));
}

/// A text whose lines the two lexers split differently is held on no
/// branch. Here a line feed ends the `#if` line and the `#else` line, and a
/// carriage return alone each line between, so a line put after the next
/// line feed is put under the `#else`, whichever of the three directives it
/// is meant for.
#[test]
fn a_text_the_lexers_split_differently_is_held_on_no_branch() {
    let text = "let y = 2\n#if U\nx\r#elif INTERACTIVE\r;;let x = 1\r#else\n#endif\n";
    for kind in [SourceKind::File, SourceKind::Script] {
        assert_eq!(
            hold_branches(text, kind, &read_as_checked(text, kind)),
            Err(LINES_SPLIT_DIFFERENTLY.to_owned()),
            "{kind:?}"
        );
    }
    assert!(holds_a_bare_carriage_return("a\rb\n"));
    assert!(holds_a_bare_carriage_return("a\r"));
    assert!(holds_a_bare_carriage_return("a\r\r\n"));
    assert!(!holds_a_bare_carriage_return("a\r\nb\n\r\n"));
    assert!(!holds_a_bare_carriage_return(""));
}

/// An answer is computed once for its key, however many ask for it at once,
/// and once for each key.
#[test]
fn an_answer_is_computed_once_for_its_key() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let answers: Answers<usize, usize> = Mutex::new(BTreeMap::new());
    let computed = AtomicUsize::new(0);
    let askers = std::sync::Barrier::new(16);
    let given: Vec<(usize, usize)> = std::thread::scope(|scope| {
        let asking: Vec<_> = (0..16)
            .map(|asker| {
                let (answers, computed, askers) = (&answers, &computed, &askers);
                scope.spawn(move || {
                    let key = asker % 2;
                    askers.wait();
                    let answer = once_per_key(answers, key, || {
                        computed.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        key + 10
                    });
                    (key, answer)
                })
            })
            .collect();
        asking
            .into_iter()
            .map(|asker| asker.join().expect("an asker"))
            .collect()
    });
    assert!(given.iter().all(|&(key, answer)| answer == key + 10));
    assert_eq!(computed.load(Ordering::SeqCst), 2);
}

/// Two checks that are not one reading of a directive give no answer: the
/// oracle accepting both probes or neither, or rejecting one for more than
/// its ill-typed branch, is a panic, and so is asking it of a condition that
/// is no symbol.
#[test]
fn checks_that_are_not_one_reading_are_no_answer() {
    assert!(answer("S", true, false));
    assert!(!answer("S", false, true));
    for both in [true, false] {
        assert!(catch_unwind_silent(|| answer("S", both, both)).is_err());
    }
    let rejected = |codes: &[i64]| Check::Rejected(codes.iter().copied().collect());
    assert!(!accepts("S", &rejected(&[TYPE_MISMATCH])));
    for codes in [&[TYPE_MISMATCH, 39][..], &[10]] {
        assert!(catch_unwind_silent(|| accepts("S", &rejected(codes))).is_err());
    }
    for kind in [SourceKind::File, SourceKind::Script] {
        assert!(catch_unwind_silent(|| defines("!", kind)).is_err());
    }
}
