//! FCS's grammar and token spellings, read from the F# compiler source under
//! `BORZOI_CORPUS` ([`super::corpus_root`]), so a grid can take an axis from
//! the grammar instead of from a hand list.
//!
//! - [`Grammar`] reads `src/Compiler/pars.fsy`'s productions (the action code,
//!   comments and `%prec` annotations dropped) and computes FIRST sets.
//! - [`spellings`] reads the source text each token is lexed from: the keyword
//!   table in `SyntaxTree/LexHelpers.fs`, the literal rules of `lex.fsl`, and
//!   `lex.fsl`'s `ident '!'` rule, which lexes a `let`-token keyword followed
//!   by `!` to `BINDER`.
//! - [`public_kinds`] reads `Service/ServiceLexing.fs`'s map from a parser
//!   token to the public `FSharpTokenKind` name, which is what `fcs-dump`'s
//!   token streams report.
//!
//! Each reader panics on text it does not understand rather than skipping it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The `src/Compiler` directory of the pinned F# compiler source.
pub fn compiler_src() -> PathBuf {
    super::corpus_root().join("src/Compiler")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The productions of `pars.fsy`: each nonterminal's alternatives, as the
/// sequences of symbols they derive.
pub struct Grammar {
    /// The `%token` declarations.
    terminals: BTreeSet<String>,
    /// Nonterminal → its alternatives.
    rules: BTreeMap<String, Vec<Vec<String>>>,
}

/// The FIRST sets of a [`Grammar`].
pub struct First {
    first: BTreeMap<String, BTreeSet<String>>,
}

impl First {
    /// The terminals a derivation of `nonterminal` can begin with.
    pub fn of(&self, nonterminal: &str) -> &BTreeSet<String> {
        self.first
            .get(nonterminal)
            .unwrap_or_else(|| panic!("pars.fsy has no nonterminal {nonterminal}"))
    }
}

/// One lexeme of `pars.fsy`'s rules section.
#[derive(Debug, PartialEq, Eq)]
enum Lexeme {
    /// A symbol, or a `%`-directive such as `%prec`.
    Word(String),
    Colon,
    Bar,
    /// A `{ … }` action, its content dropped.
    Action,
}

impl Grammar {
    /// Read `src/Compiler/pars.fsy`.
    pub fn read_pars_fsy() -> Grammar {
        Grammar::parse(&read(&compiler_src().join("pars.fsy")))
    }

    /// Parse the text of an fsyacc grammar.
    pub fn parse(text: &str) -> Grammar {
        let mut sections = text.split("\n%%");
        let header = sections.next().expect("split yields one section");
        let rules_text = sections.next().expect("pars.fsy has a `%%` line");
        assert!(
            sections.next().is_none(),
            "pars.fsy has more than one `%%` line; the reader expects a header and the rules"
        );
        let terminals = read_terminals(header);
        let rules = read_rules(&lex_rules(rules_text));
        let grammar = Grammar { terminals, rules };
        for (name, alternatives) in &grammar.rules {
            for symbol in alternatives.iter().flatten() {
                assert!(
                    grammar.rules.contains_key(symbol)
                        || grammar.terminals.contains(symbol)
                        || symbol == "error",
                    "pars.fsy: `{symbol}` in a production of `{name}` is neither a %token nor a nonterminal"
                );
            }
        }
        grammar
    }

    /// The alternatives of `nonterminal`.
    pub fn productions(&self, nonterminal: &str) -> &[Vec<String>] {
        self.rules
            .get(nonterminal)
            .unwrap_or_else(|| panic!("pars.fsy has no nonterminal {nonterminal}"))
    }

    /// Every nonterminal's FIRST set, by the textbook fixed point over the
    /// productions (a symbol's FIRST set flows into its rule's while every
    /// symbol before it can derive the empty string). `error` is fsyacc's
    /// recovery pseudo-token, and counts as a terminal.
    pub fn first(&self) -> First {
        let mut first: BTreeMap<String, BTreeSet<String>> = self
            .rules
            .keys()
            .map(|name| (name.clone(), BTreeSet::new()))
            .collect();
        let mut nullable: BTreeSet<String> = BTreeSet::new();
        let mut changed = true;
        while changed {
            changed = false;
            for (name, alternatives) in &self.rules {
                for alternative in alternatives {
                    let mut all_nullable = true;
                    for symbol in alternative {
                        let gained: BTreeSet<String> = if self.rules.contains_key(symbol) {
                            first[symbol].clone()
                        } else {
                            BTreeSet::from([symbol.clone()])
                        };
                        let entry = first.get_mut(name).expect("every rule has an entry");
                        let before = entry.len();
                        entry.extend(gained);
                        changed |= entry.len() != before;
                        if !nullable.contains(symbol) {
                            all_nullable = false;
                            break;
                        }
                    }
                    if all_nullable {
                        changed |= nullable.insert(name.clone());
                    }
                }
            }
        }
        First { first }
    }
}

/// `text` with its `/* … */` and `// …` comments removed.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('/') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(body) = rest.strip_prefix("/*") {
            let end = body
                .find("*/")
                .unwrap_or_else(|| panic!("pars.fsy: unclosed `/*` in the header"));
            rest = &body[end + 2..];
        } else if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else {
            out.push('/');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The names the header's `%token` lines declare.
fn read_terminals(header: &str) -> BTreeSet<String> {
    let mut terminals = BTreeSet::new();
    for line in strip_comments(header).lines() {
        let Some(rest) = line.strip_prefix("%token") else {
            continue;
        };
        let mut rest = rest.trim_start();
        if rest.starts_with('<') {
            // The payload type, which may nest angle brackets.
            let mut depth = 0usize;
            let end = rest
                .char_indices()
                .find_map(|(i, c)| {
                    match c {
                        '<' => depth += 1,
                        '>' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(i + 1);
                            }
                        }
                        _ => {}
                    }
                    None
                })
                .unwrap_or_else(|| panic!("pars.fsy: unclosed payload type in {line:?}"));
            rest = &rest[end..];
        }
        for name in rest.split_whitespace() {
            assert!(
                is_symbol(name),
                "pars.fsy: unexpected `{name}` in the %token line {line:?}"
            );
            terminals.insert(name.to_owned());
        }
    }
    assert!(!terminals.is_empty(), "pars.fsy declares no %token");
    terminals
}

fn is_symbol(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Lex the rules section: symbols, `:`, `|`, `%` directives and `{ … }`
/// actions, dropping whitespace and comments.
fn lex_rules(text: &str) -> Vec<Lexeme> {
    let bytes = text.as_bytes();
    let mut lexemes = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if let Some(comment) = rest.strip_prefix("/*") {
            i += 2
                + comment
                    .find("*/")
                    .unwrap_or_else(|| panic!("pars.fsy: unclosed `/*` at byte {i}"))
                + 2;
        } else if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if c == b'{' {
            i += action_len(rest);
            lexemes.push(Lexeme::Action);
        } else if c == b':' {
            lexemes.push(Lexeme::Colon);
            i += 1;
        } else if c == b'|' {
            lexemes.push(Lexeme::Bar);
            i += 1;
        } else {
            let start = usize::from(c == b'%');
            let len = rest[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len() - start)
                + start;
            assert!(
                len > start,
                "pars.fsy: unexpected text in the rules at byte {i}: {:?}",
                &rest[..rest.len().min(40)]
            );
            lexemes.push(Lexeme::Word(rest[..len].to_owned()));
            i += len;
        }
    }
    lexemes
}

/// The length of the `{ … }` action at the start of `text`: braces balanced,
/// skipping F# string literals and comments, whose braces do not count.
fn action_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        match bytes[i] {
            b'"' => {
                i += 1;
                while bytes.get(i).is_some_and(|&b| b != b'"') {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                continue;
            }
            b'/' if rest.starts_with("//") => {
                i += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            b'(' if rest.starts_with("(*") && !rest.starts_with("(*)") => {
                i += rest
                    .find("*)")
                    .unwrap_or_else(|| panic!("pars.fsy: unclosed `(*` in an action"))
                    + 2;
                continue;
            }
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
    panic!("pars.fsy: unclosed action")
}

/// Assemble `name : alt | alt …` rules from the lexemes. An alternative is
/// its symbols, then an optional `%prec X`, then its action.
fn read_rules(lexemes: &[Lexeme]) -> BTreeMap<String, Vec<Vec<String>>> {
    let mut rules: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    let mut i = 0;
    while i < lexemes.len() {
        let (Lexeme::Word(name), Some(Lexeme::Colon)) = (&lexemes[i], lexemes.get(i + 1)) else {
            panic!(
                "pars.fsy: expected `name:` at a rule's start, found {:?}",
                &lexemes[i..lexemes.len().min(i + 4)]
            );
        };
        i += 2;
        let mut alternatives = Vec::new();
        loop {
            if lexemes.get(i) == Some(&Lexeme::Bar) {
                i += 1;
            }
            let mut symbols = Vec::new();
            loop {
                match lexemes.get(i) {
                    Some(Lexeme::Word(w)) if w == "%prec" => {
                        assert!(
                            matches!(lexemes.get(i + 1), Some(Lexeme::Word(_))),
                            "pars.fsy: `%prec` without a name in `{name}`"
                        );
                        i += 2;
                    }
                    Some(Lexeme::Word(w)) => {
                        assert!(
                            is_symbol(w),
                            "pars.fsy: unexpected `{w}` in a production of `{name}`"
                        );
                        symbols.push(w.clone());
                        i += 1;
                    }
                    Some(Lexeme::Action) => {
                        i += 1;
                        break;
                    }
                    other => panic!(
                        "pars.fsy: `{name}` has an alternative without an action, at {other:?}"
                    ),
                }
            }
            alternatives.push(symbols);
            if lexemes.get(i) != Some(&Lexeme::Bar) {
                break;
            }
        }
        assert!(
            rules.insert(name.clone(), alternatives).is_none(),
            "pars.fsy defines `{name}` twice"
        );
    }
    rules
}

/// Token → the source texts FCS lexes to it: the keywords of `LexHelpers.fs`'s
/// keyword table, the quoted literals of `lex.fsl`'s rules whose action
/// starts with the token (`| "->" { RARROW }`, `| '*' { STAR }`), and the
/// `let`-token keywords followed by `!`, which `lex.fsl`'s `ident '!'` rule
/// lexes to `BINDER`, the names `KeywordOrIdentifierToken` lexes to
/// `KEYWORD_STRING` (`__LINE__`, …), and the reserved words the keyword list
/// maps to `RESERVED` (`break`, …), which lex as identifiers. Every string of
/// the keyword list is read.
///
/// The keyword table's `__token_*` rows (`__token_ODO`, `__token_OLET`, …)
/// are left out. FCS lexes each to the token it names, but borzoi's lexer
/// reads them all as identifiers (#1412), so no parser differential built on
/// these spellings can grade them.
pub fn spellings() -> BTreeMap<String, BTreeSet<String>> {
    let src = compiler_src();
    let mut spellings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    let helpers = read(&src.join("SyntaxTree/LexHelpers.fs"));
    let mut keywords = 0;
    for line in helpers.lines() {
        let line = line.trim_start();
        let Some(rest) = line
            .strip_prefix("ALWAYS,")
            .or_else(|| line.strip_prefix("FSHARP,"))
        else {
            continue;
        };
        let rest = rest.trim_start();
        let (text, rest) = string_literal(rest)
            .unwrap_or_else(|| panic!("LexHelpers.fs: a keyword row without a string: {line:?}"));
        let rest = rest
            .trim_start()
            .strip_prefix(',')
            .unwrap_or_else(|| panic!("LexHelpers.fs: a keyword row without a token: {line:?}"))
            .trim_start();
        let token = leading_token(rest)
            .unwrap_or_else(|| panic!("LexHelpers.fs: a keyword row without a token: {line:?}"));
        // The `__token_*` rows, which borzoi's lexer does not have (#1412).
        if !text.starts_with("__token_") {
            spellings.entry(token.to_owned()).or_default().insert(text);
            keywords += 1;
        }
    }
    assert!(
        keywords > 50,
        "LexHelpers.fs: read only {keywords} keywords"
    );

    // `@ List.map (fun s -> (FSHARP, s, RESERVED)) [ "break" … ]`: words that
    // lex as identifiers, with a warning.
    let reserved_map = "(fun s -> (FSHARP, s, RESERVED))";
    let at = helpers
        .find(reserved_map)
        .unwrap_or_else(|| panic!("LexHelpers.fs has no `{reserved_map}` list"));
    let list = &helpers[at + reserved_map.len()..];
    let list = &list[..list.find(']').expect("the reserved list closes")];
    let reserved: BTreeSet<String> = list
        .lines()
        .filter_map(|line| string_literal(line.trim()).map(|(text, _)| text))
        .collect();
    assert!(
        reserved.len() > 10,
        "LexHelpers.fs: read only {reserved:?} as reserved words"
    );
    spellings
        .entry("RESERVED".to_owned())
        .or_default()
        .extend(reserved);

    // Every string in `keywordList` is read above, or is a `__token_*` row.
    let start = helpers
        .find("keywordList =")
        .expect("LexHelpers.fs defines keywordList");
    let end = start
        + helpers[start..]
            .find("let keywordNames")
            .expect("LexHelpers.fs has keywordNames after keywordList");
    let read_so_far: BTreeSet<&String> = spellings.values().flatten().collect();
    let mut missed = Vec::new();
    let mut rest = &helpers[start..end];
    while let Some(quote) = rest.find('"') {
        let (text, after) = string_literal(&rest[quote..])
            .unwrap_or_else(|| panic!("LexHelpers.fs: an unclosed string in keywordList"));
        if !text.starts_with("__token_") && !read_so_far.contains(&text) {
            missed.push(text);
        }
        rest = after;
    }
    assert!(
        missed.is_empty(),
        "LexHelpers.fs's keywordList has strings this reader does not take: {missed:?}"
    );

    let lexer = read(&src.join("lex.fsl"));
    for (i, _) in lexer.match_indices('|') {
        let rest = lexer[i + 1..].trim_start();
        let Some((text, rest)) = string_literal(rest).or_else(|| char_literal(rest)) else {
            continue;
        };
        let Some(action) = rest.trim_start().strip_prefix('{') else {
            continue;
        };
        if let Some(token) = leading_token(action.trim_start()) {
            spellings.entry(token.to_owned()).or_default().insert(text);
        }
    }

    // `| ident '!' { … match tok with | LET _ -> BINDER (…) | _ -> fail … }`.
    assert!(
        lexer.contains("| ident '!'") && lexer.contains("| LET _ -> BINDER"),
        "lex.fsl's `ident '!'` rule has changed shape; the BINDER spellings need re-deriving"
    );
    let binders: BTreeSet<String> = spellings
        .get("LET")
        .expect("LexHelpers.fs has `let`")
        .iter()
        .map(|keyword| format!("{keyword}!"))
        .collect();
    spellings
        .entry("BINDER".to_owned())
        .or_default()
        .extend(binders);

    // `KeywordOrIdentifierToken`'s fallback for a name not in the keyword
    // table: `| "__SOURCE_DIRECTORY__" | "__SOURCE_FILE__" | "__LINE__" ->
    // KEYWORD_STRING(…)`, read up to its `| _ -> IdentifierToken` arm.
    let function = helpers
        .find("let KeywordOrIdentifierToken")
        .expect("LexHelpers.fs has KeywordOrIdentifierToken");
    let mut names = BTreeSet::new();
    let mut to_keyword_string = false;
    for line in helpers[function..].lines().map(str::trim) {
        if line.starts_with("| _ -> IdentifierToken") {
            break;
        }
        if let Some((text, rest)) = line.strip_prefix("| ").and_then(string_literal) {
            names.insert(text);
            to_keyword_string |= rest.trim_start().starts_with("-> KEYWORD_STRING");
        }
    }
    assert!(
        !names.is_empty() && to_keyword_string,
        "KeywordOrIdentifierToken in LexHelpers.fs has changed shape; read {names:?}"
    );
    spellings
        .entry("KEYWORD_STRING".to_owned())
        .or_default()
        .extend(names);
    spellings
}

/// Parser token → the public `FSharpTokenKind` name `ServiceLexing.fs` maps it
/// to (its `| TOKEN -> FSharpTokenKind.Name` and `| TOKEN _ -> …` arms).
pub fn public_kinds() -> BTreeMap<String, String> {
    let text = read(&compiler_src().join("Service/ServiceLexing.fs"));
    let mut kinds = BTreeMap::new();
    for line in text.lines() {
        let Some(arm) = line.trim_start().strip_prefix("| ") else {
            continue;
        };
        let Some((pattern, kind)) = arm.split_once(" -> FSharpTokenKind.") else {
            continue;
        };
        let token = pattern.trim().trim_end_matches(" _");
        if is_symbol(token) && is_symbol(kind.trim()) {
            kinds.insert(token.to_owned(), kind.trim().to_owned());
        }
    }
    assert!(
        kinds.len() > 100,
        "ServiceLexing.fs: read only {} token kinds",
        kinds.len()
    );
    kinds
}

/// The token name (an identifier in upper case) at the start of `text`, if
/// it starts with one.
fn leading_token(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let token = &text[..end];
    let upper = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
    (token.starts_with(|c: char| c.is_ascii_uppercase()) && token.chars().all(upper))
        .then_some(token)
}

/// The F# string literal `"…"` at the start of `text`, unescaped (only `\\`
/// and `\"` occur in the rows read here), and the text after it.
fn string_literal(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &text[i + 2..])),
            '\\' => out.push(chars.next()?.1),
            c => out.push(c),
        }
    }
    None
}

/// The F# character literal `'c'` at the start of `text`, and the text after
/// it.
fn char_literal(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('\'')?.chars();
    let c = chars.next()?;
    if c == '\\' {
        return None;
    }
    let rest = chars.as_str().strip_prefix('\'')?;
    Some((c.to_string(), rest))
}
