//! A character that starts no token, right before a keyword that starts a
//! declaration or a member.
//!
//! The parser decides what such a keyword starts by looking ahead in the raw
//! tokens, which passes over the character, and then takes the tokens from the
//! filtered ones, where the character or a layout token may stand in between.
//!
//! Each cell puts one of [`BAD`], on one of [`PLACES`], before one of
//! [`STARTS`] in one of [`CONTEXTS`], with a declaration after it. No cell may
//! panic or lose text, at any file kind or language version.

use borzoi_cst::syntax::SyntaxKind;

use crate::common::par_map;
use crate::parser_panic_sweep::{Census, assert_no_failures, probe};

/// The bad characters. F# reads a lone backtick as an identifier with an
/// error, and a backslash as a token that no rule of its grammar takes.
const BAD: &[&str] = &["`", "\\"];

/// Where the bad character (`!`) goes, before a keyword that starts at column
/// `|`: on a line of its own at the keyword's column, there but further left or
/// right, on the keyword's line, and at the end of the line before (where `~`
/// stands for taking back the line break).
const PLACES: &[(&str, &str)] = &[
    ("own-line", "!\n|"),
    ("own-line-left", "\n !\n|"),
    ("own-line-right", "\n                !\n|"),
    ("same-line", "! "),
    ("line-before", "~!\n|"),
];

/// Where a declaration or a member can start: a name, the text, with `@` for
/// the start, and the column of the start.
const CONTEXTS: &[(&str, &str, usize)] = &[
    ("file", "let a = 0\n@", 0),
    ("nested-module", "module N =\n    @", 4),
    ("open-attribute", "type T with\n [<\n@", 0),
    (
        "attribute",
        "type T() =\n    [<A>]\n    @\n    member _.Last = 1",
        4,
    ),
    ("class", "type T() =\n    @\n    member _.Last = 1", 4),
    (
        "class-second",
        "type T() =\n    member _.A = 0\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "abstract-class",
        "type T =\n    abstract A : int\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "augmentation",
        "type T with\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "record-members",
        "type T =\n    { F : int }\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "object-expression",
        "let o =\n    { new I with\n        @\n        member _.Last = 1 }",
        8,
    ),
    (
        "interface",
        "type T() =\n    interface I with\n        @\n    member _.Last = 1",
        8,
    ),
    (
        "accessor",
        "type T() =\n    member _.P\n        with get () = 1\n        and @",
        8,
    ),
    // The lex filter drops the `)` or `}` that the bad character follows.
    ("after-parens", "f()\n@", 0),
    ("after-braces", "let a = { F = 1 }\n@", 0),
    (
        "class-after-parens",
        "type T() =\n    member _.A = f()\n    @\n    member _.Last = 1",
        4,
    ),
    // The bad character is all that a binding has for a body.
    ("open-binding", "let a =\n@", 0),
    (
        "open-member",
        "type T() =\n    member _.A =\n    @\n    member _.Last = 1",
        4,
    ),
];

/// What starts there.
const STARTS: &[&str] = &[
    "let x = 1",
    "let rec x = 1",
    "use x = 1",
    "do ()",
    "open System",
    "type U = int",
    "and U = int",
    "module M = int",
    "exception E",
    "extern int f()",
    "namespace N",
    "[<A>] let x = 1",
    "member val V = 1",
    "member _.M = 1",
    "member M : int",
    "override _.M = 1",
    "override val V = 1",
    "default _.M = 1",
    "abstract M : int",
    "abstract member M : int",
    "static member M = 1",
    "static member val V = 1",
    "static val mutable F : int",
    "static let x = 1",
    "static do ()",
    "static abstract M : int",
    "val F : int",
    "new() = T()",
    "private new() = T()",
    "inherit B()",
    "interface J",
    "[<A>] member val V = 1",
    "set v = ()",
    // Not a keyword: an operator at the start of a line gets no separator, and
    // so can look like the body of the `let` before it.
    "+ x",
];

/// The cells' keys and sources.
fn cells() -> Vec<(String, String)> {
    let mut cells = Vec::new();
    for bad in BAD {
        for (place, spelling) in PLACES {
            for (context, text, column) in CONTEXTS {
                let damage = spelling
                    .replace('!', bad)
                    .replace('|', &" ".repeat(*column));
                for start in STARTS {
                    let body = text.replace('@', &format!("{damage}{start}"));
                    let body = take_back_line_breaks(&body);
                    cells.push((
                        format!("{bad} {place} {context} {start}"),
                        format!("{body}\nlet after = 1\n"),
                    ));
                }
            }
        }
    }
    cells
}

/// `text` with each `~` taken out, and the line break and indentation before it.
fn take_back_line_breaks(text: &str) -> String {
    let mut out = String::new();
    for piece in text.split('~') {
        out.truncate(out.trim_end().len());
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(piece);
    }
    out
}

#[test]
fn a_bad_character_before_a_keyword_parses_without_panicking() {
    let cells = cells();
    let censuses = par_map(cells.len(), |i| {
        let mut census = Census::default();
        probe(&cells[i].1, &mut census);
        census
    });
    let mut census = Census::default();
    for one in censuses {
        census.absorb(one);
    }
    assert_no_failures("a bad character before a keyword", &census);
}

/// F# rejects every one of these files, and so must we.
#[test]
fn a_bad_character_before_a_keyword_is_an_error() {
    let accepted: Vec<String> = cells()
        .into_iter()
        .filter(|(_, source)| borzoi_cst::parser::parse(source).errors.is_empty())
        .map(|(key, _)| key)
        .collect();
    assert!(accepted.is_empty(), "no error in {accepted:#?}");
}

/// What the parser reports where a bad character after attributes stops it.
const STOPS: &str = "expected a member after these attributes; the rest of the file isn't read";

/// Attributes in a type's body and then a bad character, with no member after it
/// that can carry them. Everything from the character on is one error: no
/// declaration, member or attribute list is read from it, whatever follows.
#[test]
fn nothing_is_read_past_a_bad_character_that_stops_the_parser() {
    let mut sources: Vec<String> = cells().into_iter().map(|(_, source)| source).collect();
    for bad in BAD {
        for run in [
            bad.to_string(),
            format!("{bad} {bad}"),
            format!("{bad} [<A>] {bad} [<A>]"),
            format!("{bad} (fun x -> x)"),
            format!("{bad} [<"),
        ] {
            for item in ["inherit B()", "interface I", "x", ")", "}", "end", ""] {
                for (head, tail) in [
                    ("type T() =\n", ""),
                    ("type T with\n", ""),
                    ("type T = struct\n", "    end\n"),
                    (
                        "module M =\n  type T() =\n    let z = (1)\n",
                        "  module N =\n    let w = 1\n",
                    ),
                ] {
                    sources.push(format!(
                        "{head}    [<A>] {run} {item}\n    let x = 1\n{tail}module O =\n    \
                         let after = 1\ntype U = int\n"
                    ));
                }
            }
        }
    }
    let mut stopped = 0;
    for source in &sources {
        let parse = borzoi_cst::parser::parse(source);
        assert_eq!(parse.root.text().to_string(), *source);
        let stops: Vec<_> = parse.errors.iter().filter(|e| e.message == STOPS).collect();
        let [stop] = stops[..] else {
            assert!(stops.is_empty(), "stopped twice in {source:?}");
            continue;
        };
        stopped += 1;
        assert_eq!(stop.span.end, source.trim_end().len(), "{source:?}");
        for token in parse.root.descendants_with_tokens() {
            let start = usize::from(token.text_range().start());
            if start < stop.span.start || token.text_range().is_empty() {
                continue;
            }
            let token = token
                .into_token()
                .unwrap_or_else(|| panic!("a node at {start} in {source:?}"));
            assert!(
                token.kind() == SyntaxKind::ERROR || token.kind().is_trivia(),
                "{token:?} in {source:?}"
            );
        }
    }
    assert!(stopped > 300, "only {stopped} files stop the parser");
}
