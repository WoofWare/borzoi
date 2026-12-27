//! pars.fsy, FCS's grammar, read as FsYacc reads its rules: each
//! production's left-hand side, right-hand side and action, in FsYacc's
//! numbering (after one start production per `%start` symbol).

use std::path::PathBuf;

/// pars.fsy at the corpus pin (`$BORZOI_CORPUS`, which `nix develop` sets).
pub fn pars_fsy_text() -> String {
    let corpus = std::env::var("BORZOI_CORPUS").expect("BORZOI_CORPUS (nix develop sets it)");
    let path = PathBuf::from(corpus).join("src/Compiler/pars.fsy");
    std::fs::read_to_string(&path).expect("read pars.fsy")
}

/// Every production of pars.fsy in FsYacc's numbering: one start
/// production `_startX: X` per `%start` symbol, then the file's.
pub fn all_productions() -> Vec<Production> {
    let (starts, productions) = pars_fsy_productions(&pars_fsy_text());
    starts
        .iter()
        .map(|s| Production {
            lhs: format!("_start{s}"),
            rhs: vec![s.clone()],
            action: String::new(),
            action_column: 0,
        })
        .chain(productions)
        .collect()
}

/// One production of pars.fsy's rules: its left-hand side and the names of
/// its right-hand side's symbols.
#[derive(Debug)]
pub struct Production {
    pub lhs: String,
    pub rhs: Vec<String>,
    /// The action's code, between its braces.
    pub action: String,
    /// The column of the action's first character of code: its statements'
    /// indentation.
    pub action_column: usize,
}

/// pars.fsy's productions after FsYacc's start productions, in file order,
/// which is FsYacc's numbering. Reads the rules section (after `%%`): a rule
/// is `name:` then alternatives, each `| symbols… [%prec TOKEN] { action }`
/// (the first `|` optional), with `/* */` and `//` comments between them. An
/// action is F# code: its braces are counted outside string, character and
/// comment literals.
pub fn pars_fsy_productions(text: &str) -> (Vec<String>, Vec<Production>) {
    let start_line = text
        .lines()
        .find(|l| l.starts_with("%start "))
        .expect("a %start line");
    let starts: Vec<String> = start_line["%start ".len()..]
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let rules = &text[text.find("\n%%").expect("a %% line") + 3..];
    let b = rules.as_bytes();
    let mut i = 0;
    let mut productions = Vec::new();
    let mut lhs: Option<String> = None;
    let mut rhs: Vec<String> = Vec::new();
    // Whether symbols are being read for an alternative of `lhs`, and
    // whether that alternative is the one a rule's `name:` opens, whose
    // leading `|` is optional.
    let mut in_alternative = false;
    let mut after_colon = false;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if rules[i..].starts_with("/*") {
            i += rules[i..].find("*/").expect("a closed /* comment") + 2;
        } else if rules[i..].starts_with("//") {
            i += rules[i..].find('\n').unwrap_or(rules.len() - i);
        } else if c == b'|' {
            assert!(
                !in_alternative || (after_colon && rhs.is_empty()),
                "an alternative with no action before byte {i}"
            );
            in_alternative = true;
            after_colon = false;
            i += 1;
        } else if c == b'{' {
            assert!(lhs.is_some(), "an action outside a rule at byte {i}");
            let start = i;
            i = skip_action(rules, i);
            let action = &rules[start + 1..i - 1];
            let line_start = rules[..start].rfind('\n').map_or(0, |n| n + 1);
            let leading = action.len() - action.trim_start_matches([' ', '\t']).len();
            productions.push(Production {
                lhs: lhs.clone().unwrap(),
                rhs: std::mem::take(&mut rhs),
                action: action.to_string(),
                action_column: start + 1 + leading - line_start,
            });
            in_alternative = false;
            after_colon = false;
        } else if rules[i..].starts_with("%prec") {
            i += "%prec".len();
            while b[i].is_ascii_whitespace() {
                i += 1;
            }
            while b[i].is_ascii_alphanumeric() || b[i] == b'_' {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let word = &rules[start..i];
            let mut j = i;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if b.get(j) == Some(&b':') && !in_alternative && rhs.is_empty() {
                lhs = Some(word.to_string());
                in_alternative = true;
                after_colon = true;
                i = j + 1;
            } else {
                assert!(
                    in_alternative,
                    "symbol {word} outside an alternative at byte {start}"
                );
                after_colon = false;
                rhs.push(word.to_string());
            }
        } else {
            panic!(
                "unexpected {:?} in pars.fsy's rules at byte {i}",
                &rules[i..(i + 20).min(rules.len())]
            );
        }
    }
    assert!(
        !in_alternative && rhs.is_empty(),
        "pars.fsy ends inside an alternative"
    );
    (starts, productions)
}

/// The byte after the action `{ … }` that starts at `at`.
fn skip_action(text: &str, at: usize) -> usize {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = at;
    loop {
        let rest = &text[i..];
        if let Some(body) = rest.strip_prefix("\"\"\"") {
            i += 3 + body.find("\"\"\"").expect("a closed triple-quoted string") + 3;
        } else if rest.starts_with('"') || rest.starts_with("@\"") {
            let verbatim = rest.starts_with('@');
            i += if verbatim { 2 } else { 1 };
            loop {
                match b[i] {
                    b'\\' if !verbatim => i += 2,
                    b'"' if verbatim && b.get(i + 1) == Some(&b'"') => i += 2,
                    b'"' => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
        } else if rest.starts_with("(*") && !rest.starts_with("(*)") {
            i += rest.find("*)").expect("a closed (* comment") + 2;
        } else if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with('\'') {
            // A character literal (`'{'`, `'\n'`, `'\''`) or a type variable.
            if b.get(i + 1) == Some(&b'\\') {
                // Past the backslash and the character it escapes.
                i += 3 + rest[3..].find('\'').expect("a closed escaped character") + 1;
            } else if b.get(i + 2) == Some(&b'\'') {
                i += 3;
            } else {
                i += 1;
            }
        } else {
            match b[i] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}
