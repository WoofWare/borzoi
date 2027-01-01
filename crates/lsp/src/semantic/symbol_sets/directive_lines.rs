//! [`on_a_directive_line`] is wider than the preprocessor: every byte of a
//! conditional directive's token, in a parse under any symbols, is on a line
//! it refuses (asked at the token's first, middle and last byte, which its
//! line's answer holds for throughout). Held over fixed lines, hostile source text
//! (`hostile::source`, the `directive_lines` census) and generated texts of
//! directive-like lines, well-formed, broken and hidden.

use std::collections::HashSet;

use borzoi_cst::syntax::SyntaxKind;
use proptest::prelude::*;

use super::on_a_directive_line;

/// Symbol sets each text is parsed under, so that either branch of an `#if`
/// over these names is active in one of them.
fn symbol_sets() -> [HashSet<String>; 2] {
    [
        HashSet::new(),
        ["X", "A", "NET8_0"].map(String::from).into_iter().collect(),
    ]
}

/// Whether every byte of each conditional directive's token in `text`,
/// parsed under each of [`symbol_sets`], is on a line [`on_a_directive_line`]
/// refuses: `Ok` with whether there was such a token, or the first byte that
/// isn't.
#[expect(
    clippy::disallowed_methods,
    reason = "the raw parse under chosen symbols, and its tokens' byte ranges, are what is tested"
)]
fn directives_are_refused(text: &str) -> Result<&'static str, String> {
    let mut seen = false;
    for symbols in symbol_sets() {
        let parse = borzoi_cst::parser::parse_with_symbols(text, &symbols);
        for token in parse
            .root
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
        {
            if !matches!(
                token.kind(),
                SyntaxKind::HASH_IF
                    | SyntaxKind::HASH_ELIF
                    | SyntaxKind::HASH_ELSE
                    | SyntaxKind::HASH_ENDIF
            ) {
                continue;
            }
            seen = true;
            let range = token.text_range();
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            assert!(
                !token.text().contains(['\n', '\r']),
                "a directive token over a line end: {:?}",
                token.text()
            );
            // A token holds no line end, and the answer is its line's at every
            // byte of it, so its first, middle and last bytes stand for all:
            // asking at each byte reads a long line once per byte.
            let middle = (start..=end)
                .skip((end - start) / 2)
                .find(|&byte| text.is_char_boundary(byte))
                .unwrap_or(end);
            for byte in [start, middle, end] {
                if !on_a_directive_line(text, byte) {
                    return Err(format!(
                        "byte {byte} of {:?} ({:?}) is not refused in {text:?}",
                        token.text(),
                        token.kind()
                    ));
                }
            }
        }
    }
    Ok(if seen {
        "every directive's line refused"
    } else {
        "no directive"
    })
}

/// Lines that look like directives, in every way the preprocessor might or
/// might not take one, with plain code among them.
const LINES: [&str; 22] = [
    "#if X",
    "#if(A.a)",
    "\u{feff}#if(A.a)",
    " #elseX",
    "#else",
    "  #else // c",
    "#endif",
    "\t#endif(x)",
    "#elif A",
    "#elif(X)",
    "#if !X && (A || NET8_0)",
    "#ifdef X",
    "(* #if X *)",
    "// #endif",
    "let s = \"#if\"",
    "let a = 1",
    "let b = A.a",
    "  1",
    "#load \"a.fsx\"",
    "#nowarn \"40\"",
    "x #if A",
    "",
];

/// Texts of [`LINES`], joined by any line end.
fn text() -> impl Strategy<Value = String> {
    (
        prop::collection::vec(prop::sample::select(LINES.to_vec()), 0..12),
        prop::sample::select(vec!["\n", "\r\n", "\r"]),
    )
        .prop_map(|(lines, end)| lines.join(end))
}

/// The check by hand, where a wrong answer is plain to see.
#[test]
fn a_line_holding_a_directive_word_is_refused() {
    for (line, refused) in [
        ("#if NET8_0", true),
        ("\u{feff}#if(A.a)", true),
        (" #elseX", true),
        ("#endif // done", true),
        ("let s = \"#if\"", true),
        ("x #elif A", true),
        ("(* #else *)", true),
        ("#ifdef A", true),
        ("let a = 1", false),
        ("#load \"a.fsx\"", false),
        ("# if X", false),
    ] {
        let text = format!("let z = 1\n{line}\r\nlet y = 2\r");
        let start = text.find(line).unwrap();
        for byte in (start..=start + line.len()).filter(|&b| text.is_char_boundary(b)) {
            assert_eq!(
                on_a_directive_line(&text, byte),
                refused,
                "{line:?} at {}",
                byte - start
            );
        }
        assert!(!on_a_directive_line(&text, 3), "{line:?}");
        assert!(!on_a_directive_line(&text, text.len() - 2), "{line:?}");
    }
}

/// Every directive's token is on a refused line, over hostile source text
/// and generated texts of directive-like lines.
#[test]
fn every_directive_token_is_on_a_refused_line() {
    use borzoi_oracle_harness::hostile::{coverage, source};
    let census = coverage::open(file!(), "directive_lines", &[]);
    let fixed = [
        "",
        "module M\n#if X\nlet a = 1\n#else\nlet a = 2\n#endif\n",
        "let b =\n#if(A.a)\n    1\n#endif\n",
        "\u{feff}#if(A.a)\nlet c = 1\n#endif\n",
        "#if NET8_0\n #elseX\n#endif\n",
    ];
    source::sweep(
        census,
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
         semantic::symbol_sets::directive_lines::every_directive_token_is_on_a_refused_line",
        &fixed,
        text(),
        directives_are_refused,
    );
}
