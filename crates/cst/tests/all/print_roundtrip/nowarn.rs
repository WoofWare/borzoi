//! The warnings that a file turns off with `#nowarn`.
//!
//! F# reads `#nowarn` and `#warnon` outside its grammar, so neither its syntax tree nor ours says
//! more than where they are. [`of_parse`] and [`of_record`] read them from the text, for the
//! lowering.
//!
//! The tree holds only the warnings that a whole file turns off ([`NoWarn`]). So a directive has to
//! be before everything that can cause a warning, which even a doc comment can (FS3390). A file with
//! any other directive counts as one that the tree can't hold. The tests here check three things
//! with FCS:
//!
//! * **What a file's directives are** ([`KEPT`] and [`DECLINED`]). A file that the tree holds reports
//!   the same warnings as its printing. Of every short line that starts with `#nowarn`, the ones
//!   that we can read turn off the warnings that we say.
//! * **Where the printer writes them.** At every version, a directive at the top turns the warning
//!   off in the whole file, whatever the file starts with ([`FILES`]).
//! * **How the printer writes them.** Older versions reject a number that has no quotes.

use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::SyntaxKind;
use borzoi_print::print_impl_file;
use borzoi_print::tree::{NoWarn, WarningNumber};
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};
use serde_json::Value as Json;

use super::check::check_standalone;
use super::check_level::{SourceKind, check, compare};
use super::corpus::lower_whole;
use super::lower::{Decline, lower_file_strict_with, refused};
use super::members::{clean, reading, report, tree_of};
use super::round_trips;
use crate::common::fcs_record::read_fcs_record;
use crate::common::par_map;

const WARNON: Decline = Decline("file: `#warnon`");
const PART: Decline = Decline("file: `#nowarn` in part of the file");
const TWICE: Decline = Decline("file: a warning turned off twice");
const ARGUMENT: Decline = Decline("file: `#nowarn` of something other than numbers");

/// A directive as it is written, without its line break.
struct Directive<'a> {
    text: &'a str,
    /// Whether nothing that could cause a warning is before it.
    is_first: bool,
}

fn read<'a>(directives: impl IntoIterator<Item = Directive<'a>>) -> Result<NoWarn, Decline> {
    let mut numbers = Vec::new();
    for Directive { text, is_first } in directives {
        // A file's byte order mark is in its first token.
        let text = text.trim_start_matches(['\u{feff}', ' ']);
        let Some(arguments) = text.strip_prefix("#nowarn") else {
            return Err(WARNON);
        };
        if !is_first {
            return Err(PART);
        }
        numbers.extend(all_numbers(arguments).ok_or(ARGUMENT)?);
    }
    NoWarn::new(numbers).map_err(refused)
}

/// The numbers in what follows `#nowarn`, if that is numbers with a space before each, and then
/// nothing but `;;` and a comment. F# finds the directive in its line with a regular expression, and
/// can find less or something else in other lines.
fn all_numbers(mut rest: &str) -> Option<Vec<WarningNumber>> {
    let mut numbers = Vec::new();
    loop {
        let after_spaces = rest.trim_start_matches(' ');
        let is_end = |rest: &str| rest.is_empty() || rest.starts_with("//");
        if is_end(after_spaces) {
            break;
        }
        if let Some(rest) = rest.strip_prefix(";;") {
            if !is_end(rest.trim_start_matches(' ')) {
                return None;
            }
            break;
        }
        if after_spaces.len() == rest.len() {
            return None;
        }
        let end = after_spaces.find([' ', ';', '/']);
        let (argument, after) = after_spaces.split_at(end.unwrap_or(after_spaces.len()));
        numbers.push(number(argument)?);
        rest = after;
    }
    (!numbers.is_empty()).then_some(numbers)
}

/// The number that F# 9 and later read in an argument: `44`, `FS0044`, or either in quotes.
fn number(argument: &str) -> Option<WarningNumber> {
    let quotes = ["\"\"\"", "\""].into_iter();
    let unquoted = quotes
        .filter_map(|quote| argument.strip_prefix(quote)?.strip_suffix(quote))
        .next()
        .unwrap_or(argument);
    let digits = unquoted.strip_prefix("FS").unwrap_or(unquoted);
    let is_number = digits.bytes().all(|b| b.is_ascii_digit());
    let number = is_number.then(|| digits.parse().ok())??;
    WarningNumber::new(number)
}

/// The warnings that the text `parse` is the parse of turns off, or why the tree can't hold its
/// directives.
pub fn of_parse(parse: &Parse) -> Result<NoWarn, Decline> {
    let tokens = parse.root.descendants_with_tokens();
    let mut are_first = true;
    let mut directives = Vec::new();
    for token in tokens.filter_map(|element| element.into_token()) {
        match token.kind() {
            SyntaxKind::WARN_DIRECTIVE => directives.push((token, are_first)),
            // `////` starts an ordinary comment.
            SyntaxKind::LINE_COMMENT => {
                let doc = token.text().strip_prefix("///");
                are_first &= doc.is_none_or(|doc| doc.starts_with('/'));
            }
            SyntaxKind::WHITESPACE
            | SyntaxKind::NEWLINE
            | SyntaxKind::BLOCK_COMMENT
            | SyntaxKind::HASH_IF
            | SyntaxKind::HASH_ELSE
            | SyntaxKind::HASH_ELIF
            | SyntaxKind::HASH_ENDIF
            | SyntaxKind::INACTIVECODE => {}
            _ => are_first &= token.text().is_empty(),
        }
    }
    read(directives.iter().map(|(token, is_first)| Directive {
        text: token.text(),
        is_first: *is_first,
    }))
}

/// The warnings that `text` turns off, or why the tree can't hold its directives. `record` is FCS's
/// parse of it. Unlike [`of_parse`], this only takes a directive as one of the whole file if nothing
/// but others like it are before it, as in everything that the printer writes.
pub fn of_record(record: &str, text: &str) -> Result<NoWarn, Decline> {
    if !text.contains("#nowarn") && !text.contains("#warnon") {
        return Ok(NoWarn::none());
    }
    let record = read_fcs_record(record);
    let trivia = &record["ParseTree"]["Fields"][0]["Fields"][6];
    let directives = trivia["WarnDirectives"].as_array().expect("a list");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut are_first = true;
    let mut next = 0;
    let directives = directives.iter().map(|directive| {
        let range = &directive["Fields"][0];
        let at = |end: &str, part: &str| {
            let n: &Json = &range[end][part];
            usize::try_from(n.as_u64().expect("a position")).expect("a position")
        };
        // F# counts lines from one.
        let line = at("Start", "Line") - 1;
        let between = lines[next..line].iter().all(|line| line.trim().is_empty());
        are_first &= between;
        next = line + 1;
        Directive {
            text: lines[line],
            is_first: are_first,
        }
    });
    read(directives.collect::<Vec<_>>())
}

/// What causes warning 44 on its first line, and 25 on its second.
const DECLARATIONS: &str = "let used x = Warned.old x\nlet partial x = match x with 1 -> 2\n";

/// The module with the obsolete value that [`DECLARATIONS`] use.
const WARNED: &str =
    "module Warned =\n  [<System.Obsolete \"use another\">]\n  let old (x : int) = x\n";

/// Files that the tree holds, with the warnings that they turn off.
const KEPT: &[(&str, &[u32])] = &[
    ("#nowarn \"44\"\n", &[44]),
    ("#nowarn \"44\"\n#nowarn \"25\"\n", &[44, 25]),
    ("#nowarn \"44\" \"25\"\n", &[44, 25]),
    ("#nowarn 25 FS0044\n", &[25, 44]),
    ("#nowarn \"FS0025\" // why\n", &[25]),
    ("#nowarn \"44\"// #nowarn \"25\"\n", &[44]),
    ("#nowarn \"\"\"44\"\"\"\n", &[44]),
    ("#nowarn \"0044\";;\n", &[44]),
    ("// A comment.\n\n  #nowarn \"44\"\n", &[44]),
    ("//// Another.\n(* A third. *)\n#nowarn \"44\"\n", &[44]),
    ("\u{feff}#nowarn \"44\"\n", &[44]),
    ("#nowarn \"44\"\r\n#nowarn \"25\"\r\n", &[44, 25]),
    // F# has no warning with this number.
    ("#nowarn \"65000\"\n", &[65000]),
    (
        "#if UNDEFINED\n#nowarn \"25\"\n#else\n#nowarn \"44\"\n#endif\n",
        &[44],
    ),
];

/// Files that it doesn't.
const DECLINED: &[(&str, Decline)] = &[
    ("let x = 1\n#nowarn \"44\"\n", PART),
    ("#nowarn \"44\"\nlet x = 1\n#nowarn \"25\"\n", PART),
    ("module M\n#nowarn \"44\"\nlet x = 1\n", PART),
    ("/// On M.\n#nowarn \"44\"\nmodule M\nlet x = 1\n", PART),
    (
        "module M\nmodule N =\n  #nowarn \"44\"\n  let x = 1\n",
        PART,
    ),
    ("#nowarn \"44\"\nlet x = 1\n#warnon \"44\"\n", WARNON),
    ("#warnon \"44\"\nlet x = 1\n", WARNON),
    ("#nowarn \"-1\"\nlet x = 1\n", ARGUMENT),
    ("#nowarn \"44\"\n#nowarn \"44\"\nlet x = 1\n", TWICE),
    // F# reads the second of these.
    ("#nowarn \"25\" ;; // #nowarn \"44\"\nlet x = 1\n", ARGUMENT),
];

/// Each of [`KEPT`] turns off the warnings beside it, and its printing checks as it does. Without
/// the directives F# reports both.
#[test]
fn a_file_and_its_printing_turn_off_the_same_warnings() {
    let file = |start: &str| format!("{start}{WARNED}{DECLARATIONS}");
    assert_eq!(clean(&file("")).warning_codes(), [25, 44]);
    let failures = par_map(KEPT.len(), |i| {
        let (start, numbers) = KEPT[i];
        let text = file(start);
        let whole = lower_whole(&text, SourceKind::File).expect("the tree holds it");
        let found: Vec<u32> = whole.nowarn.numbers().iter().map(|n| n.get()).collect();
        if found != numbers {
            return Some(format!("{found:?}, not {numbers:?}:\n{text}"));
        }
        let of_text = clean(&text);
        let left = [25, 44].into_iter().filter(|n| !numbers.contains(n));
        if !of_text.warning_codes().into_iter().eq(left.map(i64::from)) {
            return Some(format!("{:?}:\n{text}", of_text.warning_codes()));
        }
        if let Err(why) = round_trips(&whole) {
            return Some(why);
        }
        let printed = print_impl_file(&whole);
        let verdict = compare(&of_text, &check(&printed, SourceKind::File)).to_string();
        (verdict != "same").then(|| format!("{verdict}:\n{text}--- printed ---\n{printed}"))
    });
    report(failures.into_iter().flatten().collect());
}

/// Every line that starts with `#nowarn` and has up to three of a few pieces after it: if we can
/// say which warnings the line turns off, then F# turns off those and no others.
#[test]
fn a_directive_turns_off_the_warnings_that_we_read() {
    const PIECES: [&str; 9] = [
        " ", " \"25\"", " 44", "\"44\"", ";;", ";", "//", " #nowarn", "\t",
    ];
    let mut lines = vec!["#nowarn".to_owned()];
    let mut last = 0;
    for _ in 0..3 {
        let longer = lines[last..].iter();
        let longer = longer.flat_map(|line| PIECES.map(|piece| format!("{line}{piece}")));
        let longer: Vec<String> = longer.collect();
        last = lines.len();
        lines.extend(longer);
    }
    let found = par_map(lines.len(), |i| {
        let text = format!("{}\n{WARNED}{DECLARATIONS}", lines[i]);
        let Ok(off) = of_parse(&borzoi_cst::parser::parse(&text)) else {
            return Ok(false);
        };
        let off: Vec<i64> = off.numbers().iter().map(|n| n.get().into()).collect();
        let mut on = codes(&text, DefaultVersion::LANGUAGE);
        on.sort_unstable();
        match on.iter().eq([25, 44].iter().filter(|n| !off.contains(n))) {
            true => Ok(true),
            false => Err(format!(
                "{:?} turns off {off:?}, and F# reports {on:?}",
                lines[i]
            )),
        }
    });
    let (read, failures): (Vec<_>, Vec<_>) = found.into_iter().partition(Result::is_ok);
    report(failures.into_iter().filter_map(Result::err).collect());
    let read = read.into_iter().flatten().filter(|read| *read).count();
    assert!(read > 40, "we read {read} of {} lines", lines.len());
}

#[test]
fn a_file_that_turns_warnings_off_in_part_is_declined() {
    for (text, why) in DECLINED {
        let parse = borzoi_cst::parser::parse(text);
        assert!(parse.errors.is_empty(), "{text}: {:?}", parse.errors);
        assert_eq!(of_parse(&parse), Err(*why), "{text}");
        assert!(lower_whole(text, SourceKind::File).is_none(), "{text}");
        let root = reading(text, DefaultVersion::LANGUAGE);
        let lowered = lower_file_strict_with::<DefaultVersion>(&root, of_parse(&parse));
        assert_eq!(lowered.err(), Some(*why), "{text}");
    }
}

/// Everything that a file can start with, before a declaration that causes warning 25.
const FILES: &[&str] = &[
    "module M\n",
    "/// On M.\nmodule M\n",
    "[<AutoOpen>]\nmodule M\n",
    "module rec M\n",
    "module private A.M\n",
    "namespace N\nmodule A =\n  ",
    "namespace rec N\nmodule A =\n  ",
    "namespace global\nmodule A =\n  ",
    "namespace N\ntype T = { X : int }\nnamespace K\nmodule A =\n  module B =\n    ",
    "",
    "open System\n",
];

const PARTIAL: &str = "let partial x = match x with 1 -> 2\n";

/// The codes of what F# reports of `text` at `lang`.
fn codes(text: &str, lang: LanguageVersion) -> Vec<i64> {
    let diagnostics = check_standalone(text, &[], lang).into_iter();
    diagnostics.map(|diagnostic| diagnostic.code).collect()
}

/// At `V`, each of [`FILES`] causes a warning, and doesn't if the printer writes a `#nowarn` for it.
fn a_warning_is_turned_off_at<V: Version>() {
    let lang = V::LANGUAGE;
    let failures = par_map(FILES.len(), |i| {
        let text = format!("{}{PARTIAL}", FILES[i]);
        let mut tree = tree_of::<V>(&text);
        let without = codes(&print_impl_file(&tree), lang);
        let numbers = [44, 25].map(|n| WarningNumber::new(n).expect("a warning"));
        tree.nowarn = NoWarn::new(numbers.to_vec()).expect("two warnings");
        let printed = print_impl_file(&tree);
        let with = codes(&printed, lang);
        if let Err(why) = round_trips(&tree) {
            return Some(why);
        }
        (without != [25] || !with.is_empty())
            .then(|| format!("{lang}: {without:?}, and then {with:?}:\n{printed}"))
    });
    report(failures.into_iter().flatten().collect());
    // Why the printer writes the quotes.
    let unquoted = codes(&format!("#nowarn 25\n{PARTIAL}"), lang);
    assert_eq!(
        unquoted.contains(&3350),
        lang < LanguageVersion::V9_0,
        "{lang}: {unquoted:?}"
    );
}

#[test]
fn a_warning_is_turned_off_at_every_version() {
    a_warning_is_turned_off_at::<V4_6>();
    a_warning_is_turned_off_at::<V4_7>();
    a_warning_is_turned_off_at::<V5_0>();
    a_warning_is_turned_off_at::<V6_0>();
    a_warning_is_turned_off_at::<V7_0>();
    a_warning_is_turned_off_at::<V8_0>();
    a_warning_is_turned_off_at::<V9_0>();
    a_warning_is_turned_off_at::<V10_0>();
    a_warning_is_turned_off_at::<V11_0>();
    a_warning_is_turned_off_at::<Preview>();
}
