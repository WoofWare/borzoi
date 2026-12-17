//! A copy of a project's sources with non-ASCII text put where it changes no
//! meaning — the input to the handler differential's perturbed run
//! ([`crate::handler_diff`]).
//!
//! The pinned corpus is almost all ASCII, and on ASCII a byte offset, a UTF-16
//! column and a character count are the same number. An LSP that counted
//! columns in bytes would answer every question on it correctly. So the
//! differential asks its questions a second time, of a copy with two kinds of
//! edit:
//!
//! - **Substitution.** Inside comments and plain string literals, ASCII letters
//!   are replaced by non-ASCII text of the same **UTF-16 width**: a pair of
//!   letters by one astral-plane character (two UTF-16 units, four bytes, one
//!   character), a single letter by a two- or three-byte BMP character (one
//!   unit). Every LSP position in the file is unchanged — the line structure is
//!   untouched and every column is the same number of UTF-16 units — while the
//!   bytes before a use on the same line, and the characters, are not. The
//!   offside rule reads columns in the same units, so layout is unchanged too.
//!   Whatever the server answers at a position, it must answer identically on
//!   the copy: a server counting bytes or characters would not.
//! - **Appended code.** Each implementation file gains a module at its end
//!   whose identifiers are backticked non-ASCII names, used after non-ASCII
//!   comments and strings on the same line. These uses carry non-ASCII inside
//!   the name itself, and their columns genuinely shift; nothing in the
//!   unperturbed project answers for them, so they are graded against the
//!   oracle's verdict on the copy alone.
//!
//! The copy is type-checked by FCS too: that is what licenses the claim that
//! the edits changed no meaning, rather than this module's say-so (see
//! [`crate::handler_diff`]'s inertness check).
//!
//! Strings are left alone where their content can matter to the compiler: a
//! format string (any `%`), an escape (any `\`), a byte string, an
//! interpolated string, and the argument of a `#` directive (`#line` names a
//! file, `#nowarn` a warning). A `///` doc comment is left alone because its
//! content matters to the server: hover shows it.

use borzoi::xml_doc::source::doc_line_text;
use borzoi_cst::syntax::{SyntaxKind, SyntaxNode};

/// One replacement of the original text: `len` bytes at `at` become `with`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub at: usize,
    pub len: usize,
    pub with: String,
}

/// A perturbed source text and how it was made from the original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perturbed {
    pub text: String,
    /// The substitutions, in order and non-overlapping. The appended module is
    /// not among them: it is after the end of the original text.
    pub edits: Vec<Edit>,
    /// Where the appended module starts in [`Self::text`], if one was appended.
    pub appended_at: Option<usize>,
}

impl Perturbed {
    /// Where original byte `offset` is in the copy. `offset` must not fall
    /// inside an edit.
    pub fn map(&self, offset: usize) -> usize {
        let mut shift: isize = 0;
        for edit in &self.edits {
            if edit.at + edit.len <= offset {
                shift += edit.with.len() as isize - edit.len as isize;
            } else {
                debug_assert!(offset <= edit.at, "offset {offset} is inside {edit:?}");
                break;
            }
        }
        offset
            .checked_add_signed(shift)
            .expect("an edit never shrinks the text")
    }

    /// Whether some substitution lies on the same line as `offset` (an
    /// original offset), before it.
    pub fn substituted_before_on_line(&self, original: &str, offset: usize) -> bool {
        let line_start = original[..offset].rfind(['\n', '\r']).map_or(0, |i| i + 1);
        self.edits
            .iter()
            .any(|edit| edit.at >= line_start && edit.at + edit.len <= offset)
    }
}

/// The text a substituted run of ASCII letters becomes: pairs of letters as one
/// astral-plane character, singles as BMP characters of two and three bytes,
/// cycling so a long run mixes all three. The UTF-16 width always equals the
/// number of letters replaced.
fn substitute_run(letters: usize) -> String {
    let mut out = String::new();
    let mut remaining = letters;
    let mut phase = 0;
    while remaining > 0 {
        match phase % 3 {
            0 if remaining >= 2 => {
                out.push('𝔸');
                remaining -= 2;
            }
            1 => {
                out.push('中');
                remaining -= 1;
            }
            _ => {
                out.push('é');
                remaining -= 1;
            }
        }
        phase += 1;
    }
    out
}

/// The substitutions inside one token's text, `start` being the token's
/// offset. Only runs of ASCII letters are replaced, so delimiters, quotes and
/// nested-comment markers keep their places.
fn substitutions_in(text: &str, start: usize, edits: &mut Vec<Edit>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let run_start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let with = substitute_run(i - run_start);
            debug_assert_eq!(with.encode_utf16().count(), i - run_start);
            edits.push(Edit {
                at: start + run_start,
                len: i - run_start,
                with,
            });
        } else {
            i += 1;
        }
    }
}

/// Whether a string literal's content is inert: no format specifier, no
/// escape, and not the argument of a `#` directive.
fn inert_string(token: &borzoi_cst::syntax::SyntaxToken) -> bool {
    let text = token.text();
    !text.contains(['%', '\\'])
        && !token
            .parent_ancestors()
            .any(|node| node.kind() == SyntaxKind::HASH_DIRECTIVE_DECL)
}

/// The letters of a token that may be substituted, as a byte range within it:
/// a comment's body and a string's content, delimiters excluded. A `///` doc
/// comment is not inert — hover shows its text — so it is left alone, by the
/// predicate hover reads it with.
fn substitutable_body(token: &borzoi_cst::syntax::SyntaxToken) -> Option<(usize, usize)> {
    let text = token.text();
    let len = text.len();
    match token.kind() {
        SyntaxKind::LINE_COMMENT if doc_line_text(text).is_some() => None,
        SyntaxKind::LINE_COMMENT => Some((2.min(len), len)),
        SyntaxKind::BLOCK_COMMENT if len >= 4 => Some((2, len - 2)),
        SyntaxKind::STRING_LIT if len >= 2 && inert_string(token) => Some((1, len - 1)),
        SyntaxKind::VERBATIM_STRING_LIT if len >= 3 && inert_string(token) => Some((2, len - 1)),
        SyntaxKind::TRIPLE_STRING_LIT if len >= 6 && inert_string(token) => Some((3, len - 3)),
        _ => None,
    }
}

/// The module appended to implementation file number `index` of the project:
/// backticked non-ASCII names, used after non-ASCII comments and strings on
/// their own lines. Unique per file, so two files in one namespace cannot
/// collide.
pub fn appended_module(index: usize) -> String {
    format!(
        "\n\nmodule ``Perturbed𝔸{index}`` =\n    \
         let ``café🦀`` = \"ü🦀\"\n    \
         let ``naïve𝔸`` (``x中`` : int) = (* é🦀 *) ``x中`` + String.length ``café🦀``\n    \
         let ``Ωmega`` = (* 𝔸𝔸 *) ``naïve𝔸`` 1 + ``naïve𝔸`` (List.length [ \"é\"; \"🦀\" ])\n"
    )
}

/// Perturb one source file whose parse tree is `root`. `append` is the index to
/// append a module under, or `None` for a file that must not gain one (a
/// signature, or the file holding the entry point, which must stay last).
pub fn perturb(text: &str, root: &SyntaxNode, append: Option<usize>) -> Perturbed {
    let mut edits = Vec::new();
    for token in root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
    {
        if let Some((from, to)) = substitutable_body(&token) {
            let start = usize::from(token.text_range().start());
            substitutions_in(&token.text()[from..to], start + from, &mut edits);
        }
    }
    edits.sort_by_key(|edit| edit.at);
    let mut out = String::with_capacity(text.len() + 256);
    let mut copied = 0;
    for edit in &edits {
        out.push_str(&text[copied..edit.at]);
        out.push_str(&edit.with);
        copied = edit.at + edit.len;
    }
    out.push_str(&text[copied..]);
    let appended_at = append.map(|index| {
        let at = out.len();
        out.push_str(&appended_module(index));
        at
    });
    Perturbed {
        text: out,
        edits,
        appended_at,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn perturbed(src: &str) -> Perturbed {
        let parse = borzoi_cst::parser::parse(src);
        perturb(src, &parse.root, None)
    }

    /// What a run of 1 to 8 letters becomes, written out: the cycle of
    /// astral, three-byte and two-byte characters twice over, and the
    /// two-byte character where a pair is due but one letter is left.
    const RUNS: [&str; 8] = [
        "é",
        "𝔸",
        "𝔸中",
        "𝔸中é",
        "𝔸中éé",
        "𝔸中é𝔸",
        "𝔸中é𝔸中",
        "𝔸中é𝔸中é",
    ];

    #[test]
    fn a_substituted_run_keeps_its_utf16_width() {
        assert_eq!(substitute_run(0), "");
        for letters in 1..12 {
            let run = substitute_run(letters);
            assert_eq!(run.encode_utf16().count(), letters, "{run:?}");
            assert!(!run.is_ascii());
        }
        for (letters, want) in (1..).zip(RUNS) {
            assert_eq!(substitute_run(letters), want);
        }
        assert!(substitute_run(5).contains('𝔸'));
        assert!(substitute_run(5).contains('中'));
        assert!(substitute_run(5).contains('é'));
    }

    /// Lines of source, each with the line it must become: one per kind of
    /// token [`substitutable_body`] substitutes in, one per kind it leaves
    /// alone, and code. Every token closes on its own line, as F# reads lines,
    /// so a text made of these lines becomes the same lines' expectations,
    /// whatever breaks join them.
    ///
    /// F# ends a line only at LF or CRLF; a bare CR is content to it, but a
    /// line break to the LSP. So bare CRs appear inside a comment and a
    /// string, where they split what the LSP calls a line.
    const LINES: &[(&str, &str)] = &[
        // Substituted: a plain, verbatim and triple-quoted string, a line
        // comment, a `////` comment, a block comment and a nested one, and a
        // block comment and a string holding bare CRs.
        (
            "let x = \"ab cd\" // see here",
            "let x = \"𝔸 𝔸\" // 𝔸中 𝔸中é",
        ),
        ("let f = (* note\r*) x", "let f = (* 𝔸中é\r*) x"),
        (
            "let s = (\"ab\rcd\", x) (* ok\r *)",
            "let s = (\"𝔸\r𝔸\", x) (* 𝔸\r *)",
        ),
        ("let y = (* note *) x", "let y = (* 𝔸中é *) x"),
        ("let v = @\"ab cd\"", "let v = @\"𝔸 𝔸\""),
        ("let t = \"\"\"ab cd\"\"\"", "let t = \"\"\"𝔸 𝔸\"\"\""),
        ("let a = 1 //// four", "let a = 1 //// 𝔸中é"),
        ("// two", "// 𝔸中"),
        (
            "let d = 1 (* a (* bc *) def *)",
            "let d = 1 (* é (* 𝔸 *) 𝔸中 *)",
        ),
        ("let e = \"abcde\"", "let e = \"𝔸中éé\""),
        // Bodies whose letters abut their delimiters, digits, an underscore
        // and non-ASCII text, none of which is substituted.
        ("let g = \"Ab1cd_e\" //two", "let g = \"𝔸1𝔸_é\" //𝔸中"),
        ("let h = 1 (*ab*)", "let h = 1 (*𝔸*)"),
        ("let k = @\"éab\" // ü ab", "let k = @\"é𝔸\" // ü 𝔸"),
        // Left alone: a format string and an escaping string of each quoting,
        // a directive's argument, a doc comment, a byte string, an
        // interpolated string, and a quoted identifier.
        ("let z = sprintf \"%d\" 1", "let z = sprintf \"%d\" 1"),
        ("let w = \"a\\nb\"", "let w = \"a\\nb\""),
        ("let i = @\"%d ab\"", "let i = @\"%d ab\""),
        ("let j = @\"a\\b\"", "let j = @\"a\\b\""),
        ("let l = \"\"\"%d ab\"\"\"", "let l = \"\"\"%d ab\"\"\""),
        ("let m = \"\"\"a\\b\"\"\"", "let m = \"\"\"a\\b\"\"\""),
        ("#load \"helper.fs\"", "#load \"helper.fs\""),
        ("#load @\"helper.fs\"", "#load @\"helper.fs\""),
        ("#load \"\"\"helper.fs\"\"\"", "#load \"\"\"helper.fs\"\"\""),
        ("/// the doc", "/// the doc"),
        ("let b = \"abc\"B", "let b = \"abc\"B"),
        ("let c = $\"ab {x} cd\"", "let c = $\"ab {x} cd\""),
        ("let ``ab cd`` = 1", "let ``ab cd`` = 1"),
        ("", ""),
    ];

    /// The line breaks F# and the LSP agree on.
    const BREAKS: [&str; 2] = ["\n", "\r\n"];

    /// The source and the text it must become, from lines of [`LINES`] each
    /// ended by a break of [`BREAKS`].
    fn assemble(lines: &[(usize, usize)]) -> (String, String) {
        let mut src = String::new();
        let mut want = String::new();
        for &(line, brk) in lines {
            let (from, to) = LINES[line];
            src.push_str(from);
            src.push_str(BREAKS[brk]);
            want.push_str(to);
            want.push_str(BREAKS[brk]);
        }
        (src, want)
    }

    /// Everything [`Perturbed`] says about `src`, against what `want`, the
    /// text it must become, implies:
    ///
    /// - `src` parses without error, so its tokens are the ones F# reads;
    /// - the copy is `want`, and appending puts [`appended_module`] after it,
    ///   `appended_at` where it starts, and makes a copy whose last
    ///   declaration is that module ([`ends_in_the_appended_module`]);
    /// - each edit replaces a whole run of ASCII letters (no letter either
    ///   side of it), in order, without overlap;
    /// - [`Perturbed::map`] takes every byte offset outside an edit to where
    ///   splicing the edits into the original puts it, and that byte holds
    ///   what the original held there;
    /// - [`Perturbed::substituted_before_on_line`] holds exactly where an edit
    ///   ends at or before the offset with no line break between its start and
    ///   the offset.
    fn check(src: &str, want: &str) -> Result<(), TestCaseError> {
        let parse = borzoi_cst::parser::parse(src);
        prop_assert!(parse.errors.is_empty(), "{:?}: {:?}", src, parse.errors);
        let p = perturb(src, &parse.root, None);
        prop_assert_eq!(&p.text, want, "{:?}", src);
        prop_assert_eq!(p.appended_at, None);
        let appended = perturb(src, &parse.root, Some(7));
        prop_assert_eq!(&appended.edits, &p.edits);
        prop_assert_eq!(appended.appended_at, Some(want.len()));
        prop_assert_eq!(&appended.text, &format!("{want}{}", appended_module(7)));
        ends_in_the_appended_module(&appended.text, want.len(), 7)?;

        let mut previous_end = 0;
        for edit in &p.edits {
            prop_assert!(
                edit.at >= previous_end,
                "{:?} overlaps or is out of order",
                edit
            );
            prop_assert!(edit.len > 0);
            let replaced = &src[edit.at..edit.at + edit.len];
            prop_assert!(
                replaced.bytes().all(|b| b.is_ascii_alphabetic()),
                "{:?}",
                replaced
            );
            prop_assert_eq!(&edit.with, &substitute_run(edit.len));
            let end = edit.at + edit.len;
            let letter = |at: usize| src.as_bytes().get(at).is_some_and(u8::is_ascii_alphabetic);
            prop_assert!(
                !(edit.at > 0 && letter(edit.at - 1)) && !letter(end),
                "{:?} is part of a longer run in {:?}",
                edit,
                src
            );
            previous_end = end;
        }

        // Splice the edits into the original, noting where each original
        // byte offset lands: every offset outside an edit, its start and end
        // included.
        let mut spliced = String::new();
        let mut lands: Vec<Option<usize>> = vec![None; src.len() + 1];
        let mut copied = 0;
        for edit in &p.edits {
            for (offset, land) in lands.iter_mut().enumerate().take(edit.at + 1).skip(copied) {
                *land = Some(spliced.len() + offset - copied);
            }
            spliced.push_str(&src[copied..edit.at]);
            spliced.push_str(&edit.with);
            copied = edit.at + edit.len;
        }
        for (offset, land) in lands.iter_mut().enumerate().skip(copied) {
            *land = Some(spliced.len() + offset - copied);
        }
        spliced.push_str(&src[copied..]);
        prop_assert_eq!(&spliced, want);
        for (offset, land) in lands.iter().enumerate() {
            if let Some(land) = *land {
                prop_assert_eq!(p.map(offset), land, "{:?} at {}", src, offset);
            }
        }

        for offset in 0..=src.len() {
            if !src.is_char_boundary(offset) {
                continue;
            }
            let inside = p
                .edits
                .iter()
                .any(|edit| edit.at < offset && offset < edit.at + edit.len);
            prop_assert_eq!(lands[offset].is_none(), inside);
            if !inside {
                // The original from `offset` to the next edit is in the copy
                // from `map(offset)`, followed by that edit's replacement.
                let next = p.edits.iter().find(|edit| edit.at >= offset);
                let until = next.map_or(src.len(), |edit| edit.at);
                let at = p.map(offset);
                let copied = &p.text[at..];
                prop_assert!(
                    copied.starts_with(&src[offset..until]),
                    "{:?}: offset {} maps to {}",
                    src,
                    offset,
                    at
                );
                match next {
                    Some(edit) => {
                        prop_assert!(copied[until - offset..].starts_with(&edit.with));
                    }
                    // After the last edit, the rest of the copy is the rest
                    // of the original.
                    None => prop_assert_eq!(copied, &src[offset..]),
                }
            }
            let want_before = p.edits.iter().any(|edit| {
                edit.at + edit.len <= offset && !src[edit.at..offset].contains(['\n', '\r'])
            });
            prop_assert_eq!(
                p.substituted_before_on_line(src, offset),
                want_before,
                "{:?} at {}",
                src,
                offset
            );
        }
        Ok(())
    }

    /// `text`, a copy with module `index` appended at `at`, parses without
    /// error, and its suffix is that module's declaration and nothing else:
    /// one nested module, opening a line at the suffix's first non-blank
    /// byte, ending at the copy's last, holding no module of its own, and
    /// declaring every `let` the suffix holds.
    fn ends_in_the_appended_module(
        text: &str,
        at: usize,
        index: usize,
    ) -> Result<(), TestCaseError> {
        let parse = borzoi_cst::parser::parse(text);
        prop_assert!(parse.errors.is_empty(), "{:?}: {:?}", text, parse.errors);
        let suffix = &text[at..];
        let opens = at + suffix.len() - suffix.trim_start().len();
        prop_assert!(opens > 0 && matches!(text.as_bytes()[opens - 1], b'\n' | b'\r'));
        let module = parse.root.descendants().find(|node| {
            node.kind() == SyntaxKind::NESTED_MODULE_DECL
                && usize::from(node.text_range().start()) == opens
        });
        prop_assert!(module.is_some(), "no module opens at {}: {:?}", opens, text);
        let module = module.expect("checked");
        let declared = module.text().to_string();
        let header = format!("module ``Perturbed𝔸{index}`` =");
        prop_assert!(declared.starts_with(&header), "{:?}", declared);
        prop_assert_eq!(declared.trim_end(), text[opens..].trim_end());
        let modules = module
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::NESTED_MODULE_DECL)
            .count();
        prop_assert_eq!(modules, 1, "{:?}", declared);
        let lets = |s: &str| s.matches("let ").count();
        let nested_lets = module
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::LET_DECL)
            .count();
        prop_assert_eq!(nested_lets, lets(suffix));
        Ok(())
    }

    #[test]
    fn each_line_kind_becomes_its_expectation() {
        for (line, _) in LINES.iter().enumerate() {
            for brk in 0..BREAKS.len() {
                let (src, want) = assemble(&[(line, brk)]);
                check(&src, &want).unwrap();
            }
            // And with no break after it.
            let (src, want) = LINES[line];
            check(src, want).unwrap();
        }
    }

    proptest! {
        /// Any text made of [`LINES`] joined by any of [`BREAKS`] becomes its
        /// lines' expectations, and [`check`]'s properties hold of its edits.
        #[test]
        fn a_text_of_known_lines_perturbs_as_its_lines_do(
            lines in prop::collection::vec((0..LINES.len(), 0..BREAKS.len()), 0..10),
        ) {
            let (src, want) = assemble(&lines);
            check(&src, &want)?;
        }
    }

    #[test]
    fn comments_and_inert_strings_are_substituted_and_code_is_not() {
        let src = "let x = \"ab cd\" // see here\nlet y = (* note *) x\nlet z = sprintf \"%d\" 1\nlet w = \"a\\nb\"\n";
        let p = perturbed(src);
        let lines: Vec<&str> = p.text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("let x = \""), "{}", lines[0]);
        assert!(!lines[0].contains("ab"), "{}", lines[0]);
        assert!(!lines[0].contains("see"), "{}", lines[0]);
        assert!(lines[1].starts_with("let y = (* "), "{}", lines[1]);
        assert!(lines[1].ends_with(" *) x"), "{}", lines[1]);
        // A format string and an escaping string are left alone.
        assert_eq!(lines[2], "let z = sprintf \"%d\" 1");
        assert_eq!(lines[3], "let w = \"a\\nb\"");
        // Every column is the same number of UTF-16 units.
        for (a, b) in src.lines().zip(p.text.lines()) {
            assert_eq!(a.encode_utf16().count(), b.encode_utf16().count());
        }
        // Code after a substitution maps to where it now is.
        let x_use = src.rfind("x\n").unwrap();
        assert_eq!(&p.text[p.map(x_use)..p.map(x_use) + 1], "x");
        assert!(p.substituted_before_on_line(src, x_use));
        assert!(!p.substituted_before_on_line(src, src.find("let z").unwrap()));
    }

    #[test]
    fn a_doc_comment_is_not_substituted() {
        let src = "/// the doc\nlet a = 1 //// four\n// two\n";
        let p = perturbed(src);
        let lines: Vec<&str> = p.text.lines().collect();
        assert_eq!(lines[0], "/// the doc");
        assert!(!lines[1].contains("four"), "{}", lines[1]);
        assert!(!lines[2].contains("two"), "{}", lines[2]);
    }

    #[test]
    fn the_appended_module_is_after_the_original_text() {
        let src = "module M\nlet a = 1\n";
        let parse = borzoi_cst::parser::parse(src);
        let p = perturb(src, &parse.root, Some(3));
        let at = p.appended_at.unwrap();
        assert_eq!(&p.text[..at], src);
        assert!(p.text[at..].contains("``Perturbed𝔸3``"));
        ends_in_the_appended_module(&p.text, at, 3).unwrap();
        // And after a substitution, and with no line break ending the
        // original.
        let src = "module M\nlet a = 1 // note";
        let parse = borzoi_cst::parser::parse(src);
        let p = perturb(src, &parse.root, Some(3));
        let at = p.appended_at.unwrap();
        assert_eq!(&p.text[..at], "module M\nlet a = 1 // 𝔸中é");
        ends_in_the_appended_module(&p.text, at, 3).unwrap();
    }
}
