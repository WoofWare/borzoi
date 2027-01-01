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

use std::io::Write as _;

use borzoi_cst::syntax::SyntaxKind;

use crate::common::{fcs_ast_batch, par_map, recovery};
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

/// After a broken attribute list in a type's members, a bad character ends the
/// parser's look-ahead as the end of the file does. The declarations after it are
/// still there, and no fewer than F# keeps.
#[test]
fn a_bad_character_after_a_broken_attribute_does_not_end_the_file() {
    for bad in BAD {
        let source = format!("type T with\n [<\n{bad}\nlet x = 1\nlet after = 1\n");
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let lets = |units: Vec<recovery::Unit>| -> Vec<usize> {
            units
                .iter()
                .filter(|unit| unit.key.kind == "Let")
                .map(|unit| unit.key.start)
                .collect()
        };
        let ours = lets(recovery::our_units(&borzoi_cst::parser::parse(&source)));
        let fcs = lets(recovery::fcs_units(&fcs_ast_batch(tmp.path()), &source));
        assert_eq!(ours.len(), 2, "{source:?}");
        for start in fcs {
            assert!(
                ours.contains(&start),
                "F# keeps the one at {start}: {source:?}"
            );
        }
    }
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

/// What the parser reports where a bad character after attributes ends the members
/// of a type.
const MEMBERS_END: &str = "expected a member after these attributes";

/// Attributes and then a bad character, before an item that can't have any. The
/// type's members end at the character, so none is made of it or past it. It is
/// reported, and the declarations after the type are kept.
#[test]
fn a_bad_character_after_attributes_ends_the_members() {
    for bad in BAD {
        for run in [
            bad.to_string(),
            format!("{bad} {bad} {bad}"),
            format!("{bad}\n    {bad}"),
            format!("{bad} [<A>] {bad} [<A>] {bad}"),
        ] {
            for item in ["inherit B()", "interface I"] {
                let source = format!("type T() =\n    [<A>] {run} {item}\nlet after = 1\n");
                let parse = borzoi_cst::parser::parse(&source);
                assert_eq!(parse.root.text().to_string(), source);
                let nodes = |kinds: &[SyntaxKind]| -> Vec<String> {
                    parse
                        .root
                        .descendants()
                        .filter(|node| kinds.contains(&node.kind()))
                        .map(|node| node.text().to_string().trim().to_string())
                        .collect()
                };
                let items = nodes(&[SyntaxKind::INHERIT_MEMBER, SyntaxKind::INTERFACE_IMPL]);
                assert!(items.is_empty(), "{source:?}: {items:?}");
                assert_eq!(
                    nodes(&[SyntaxKind::LET_DECL]),
                    ["let after = 1"],
                    "{source:?}"
                );
                for (at, _) in source.match_indices(bad) {
                    assert!(
                        parse
                            .errors
                            .iter()
                            .any(|e| e.span.start <= at && at < e.span.end),
                        "nothing is reported at {at} in {source:?}: {:?}",
                        parse.errors
                    );
                }
            }
        }
    }
}

/// Where the members of a type end at a bad character, the rest of the type's body
/// goes with them. None of it is read as a declaration of the module.
#[test]
fn the_rest_of_the_body_goes_with_the_members() {
    let mut ended = 0;
    let mut cells = cells();
    for bad in BAD {
        for start in STARTS {
            for (head, tail) in [
                ("type T() =\n", ""),
                ("type T() =\n    let z = (1)\n", ""),
                ("type T with\n", ""),
                ("type T =\n    struct\n", "    end\n"),
                ("type T =\n    class\n", "    end\n"),
                (
                    "type T() =\n    interface I with\n        member _.A = 1\n",
                    "",
                ),
            ] {
                let source = format!(
                    "let first = 1\n{head}    [<A>] {bad} {start}\n    let x = (1)\n    \
                     member _.M = {{ F = 1 }}\n{tail}let after = 1\n"
                );
                cells.push((format!("{bad} {head:?} {start}"), source));
            }
        }
    }
    for (key, source) in &cells {
        let parse = borzoi_cst::parser::parse(source);
        for error in parse.errors.iter().filter(|e| e.message == MEMBERS_END) {
            ended += 1;
            // The body is every line from the character's on that is indented
            // further than the type.
            let line_start = |at: usize| source[..at].rfind('\n').map_or(0, |nl| nl + 1);
            let column = |line: &str| line.len() - line.trim_start().len();
            let head = source[..error.span.start]
                .lines()
                .rfind(|line| line.trim_start().starts_with("type "))
                .expect("a type");
            let mut body_end = line_start(error.span.start);
            for line in source[body_end..].split_inclusive('\n') {
                if !line.trim().is_empty() && column(line) <= column(head) {
                    break;
                }
                body_end += line.len();
            }
            let inside: Vec<String> = recovery::our_units(&parse)
                .iter()
                .filter(|unit| (error.span.start..body_end).contains(&unit.key.start))
                .map(|unit| unit.key.to_string())
                .collect();
            assert!(inside.is_empty(), "{key}: {inside:?} in {source:?}");
            // And nothing after the body goes with it.
            if let Some(after) = source.rfind("\nlet after") {
                let kept = recovery::our_units(&parse)
                    .iter()
                    .any(|unit| unit.key.kind == "Let" && unit.key.start == after + 1);
                assert!(
                    kept && error.span.end <= after + 1,
                    "{key}: the declaration after the type is lost in {source:?}"
                );
            }
        }
    }
    assert!(ended > 100, "only {ended} types end at a bad character");
}

/// Many such types take time in proportion to their number: each of them is skipped
/// once, and nothing is looked at again for the next.
#[test]
fn types_that_end_at_a_bad_character_are_skipped_once_each() {
    let counts = |types: usize| {
        let source =
            "type T() =\n    [<A>] \\ x\n    let local = (1)\n    member _.M = 2\n".repeat(types);
        let parse = borzoi_cst::parser::parse(&source);
        let nodes = |kind: SyntaxKind| {
            let all = parse.root.descendants();
            all.filter(|node| node.kind() == kind).count()
        };
        [
            nodes(SyntaxKind::TYPE_DEFN),
            nodes(SyntaxKind::ATTRIBUTE_LIST),
            parse.root.descendants().count() - 2,
            parse.errors.len(),
        ]
    };
    let one = counts(1);
    assert_eq!(one[..2], [1, 1]);
    for types in [3, 50] {
        assert_eq!(
            counts(types),
            one.map(|count| count * types),
            "{types} types"
        );
    }
}

/// The parser looks for the end of a broken attribute list up to the end of the
/// file. Since the members end at the first bad character, it does so once, and not
/// on every line.
#[test]
fn a_bad_character_in_a_broken_attribute_is_met_once() {
    for lines in [3, 50] {
        let source = format!("type T() =\n{}", "    [< \\ [< inherit B\n".repeat(lines));
        let lists = borzoi_cst::parser::parse(&source)
            .root
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::ATTRIBUTE_LIST)
            .count();
        assert_eq!(lists, 1, "{lines} lines");
    }
}
