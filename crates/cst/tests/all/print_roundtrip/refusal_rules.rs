//! Holds "What a reader refuses", in `docs/print-wire.md`, to the code:
//!
//! * Each reason that a file can be refused for has a rule there, and each rule has a reason.
//! * Each example is refused for its rule's reason, in the versions that the rule is for.
//! * F# reports the number that the rule gives.
//!
//! The rest of the prose isn't checked, nor what else F# reports. The document has no room for
//! three of the examples, so they are this test's own ([`LONG_EXAMPLES`]).

use borzoi_print::version::{
    LanguageVersion, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};
use borzoi_print_wire::{Constructor, Refusal, read};

use super::check::check_standalone;
use super::lower::{self, lower_file_strict_with, refused};
use super::nowarn;
use super::wire::file_bytes;
use super::wire::refusals::{Row, rows};
use super::wire::schema::DOCUMENT;
use crate::common::par_map;

/// A bullet of the section.
struct Rule {
    /// The first word in backticks in the paragraph before the bullets.
    about: &'static str,
    /// What is in bold.
    messages: Vec<String>,
    /// The lines after "as in".
    example: Option<String>,
    /// The versions that it is for.
    versions: Vec<LanguageVersion>,
    /// The number that F# reports.
    number: Option<i64>,
}

const LONG_EXAMPLES: &[(&str, &str)] = &[
    ("AliasPat", "let f x = match x with (_ as (|Even|)) -> 1"),
    (
        "DuplicateInterface",
        "type T =
  | A
  interface System.IDisposable with member this.Dispose () = ()
  interface System.IDisposable with member this.Dispose () = ()",
    ),
    (
        "InterfaceAtTwoTypes",
        "type I<'a> = abstract M : 'a -> int
type T =
  | A
  interface I<int> with member this.M x = x
  interface I<string> with member this.M x = 1",
    ),
];

/// The rules whose examples are names or numbers, by a rule's message or by what it is about. Each
/// has a file of the grammar and a declaration in F#, with `…` for the example.
const NAMES: &str = r#"
EntityName; {[] (AnonModule [(Types [{- [] - "…" [] (Abbrev Anon)}])])}; type ``…`` = { X : int }
UnionCaseName; {[] (AnonModule [(Types [{- [] - "T" [] (Union [{- "…" []}] [])}])])}; type T = | …
ExceptionName; {[] (AnonModule [(Exception {- "…" []})])}; exception …
VarName; {[] (AnonModule [(Expr (Function [{(As Wildcard (Var "…")) - Null}]))])}; let f (_ as …) = 1
WarningNumber; {[…] (AnonModule [])}; #nowarn "…"
NotPrefix; {[] (AnonModule [(Expr (Prefix "…" Null))])}; let x = …1
InfixOperator; {[] (AnonModule [(Expr (Infix "…" Null Null))])}; let f a b = a … b
Ident; {[] (AnonModule [(Expr (Name (Plain ["…"])))])}; let ``…`` = 1
TyparName; {[] (AnonModule [(Types [{- [] - "T" ["…"] (Abbrev Anon)}])])}; type T<'…> = { X : int }
Operator; {[] (AnonModule [(Expr (OpValue "…"))])}; let (…) a = a
"#;

impl Rule {
    fn read(about: &'static str, text: &str) -> Rule {
        let (bold, rest) = text.split_once("**: ").expect("a rule after its message");
        let messages: Vec<String> = bold[2..].split("**, **").map(str::to_owned).collect();
        // A rule can start with `from F# 9.0, ` or `before F# 5.0, `.
        let limit = rest.split_once(", ").and_then(|(limit, _)| {
            let (word, version) = limit.split_once(" F# ")?;
            Some((word, LanguageVersion::from_lang_version_text(version)?))
        });
        let mut versions = LanguageVersion::NUMBERED.to_vec();
        versions.retain(|version| match limit {
            Some(("from", first)) => *version >= first,
            Some(("before", end)) => *version < end,
            _ => true,
        });
        let long = LONG_EXAMPLES.iter().find(|(m, _)| messages[0] == *m);
        let example = match rest.split_once("as in `") {
            Some((_, lines)) => {
                let lines = lines.replace("` and then `", "\n");
                lines.split('`').next().map(str::to_owned)
            }
            None => long.map(|(_, example)| (*example).to_owned()),
        };
        let number = rest.split_once("FS").and_then(|(_, n)| n[..4].parse().ok());
        assert!(number.is_none() || example.is_some(), "no example: {text}");
        Rule {
            about,
            messages,
            example,
            versions,
            number,
        }
    }

    /// Whether it is the rule for a message of the reader.
    fn is_for(&self, refused: &str) -> bool {
        let (what, _) = refused.split_once(" at ").expect("where it is");
        // `invalid identifier (Empty)`, `EntityName::new rejected its arguments`, or a sentence.
        let reason = match what.split_once('(') {
            Some((_, why)) => why.split(['(', ')']).next().expect("a reason"),
            None => what.split("::").next().expect("a constructor"),
        };
        let is_it = |bold: &String| reason == bold || bold.contains(' ') && reason.contains(bold);
        // `Ident` and `Operator` both have `Empty`.
        self.messages.iter().any(is_it)
            && (reason != "Empty" || what.contains("operator") == (self.about == "Operator"))
    }
}

/// The section's rules.
fn document() -> Vec<Rule> {
    let mut parts = DOCUMENT.split("\n## ");
    let section = parts.find_map(|part| part.strip_prefix("What a reader refuses\n"));
    let (_, section) = section.unwrap().split_once("\n### ").unwrap();
    let mut rules = Vec::new();
    let mut about = "";
    for paragraph in section.split("\n\n") {
        let Some(bullets) = paragraph.strip_prefix("- ") else {
            about = paragraph.split('`').nth(1).unwrap_or("");
            continue;
        };
        let bullets = bullets.split("\n- ");
        rules.extend(bullets.map(|bullet| Rule::read(about, &bullet.replace("\n  ", " "))));
    }
    assert_eq!(rules.len(), section.matches("\n- **").count());
    rules
}

/// What the reader says of `file`, which it refuses.
fn message(language: &str, file: &str) -> String {
    read(&file_bytes(language, file)).unwrap_err().to_string()
}

#[test]
fn the_document_has_a_rule_for_each_reason_and_no_others() {
    let rules = document();
    let rows = rows().into_iter();
    let messages: Vec<String> = rows.map(|row| message(row.language, &row.file)).collect();
    for message in &messages {
        let has_rule = rules.iter().any(|rule| rule.is_for(message));
        assert!(has_rule, "no rule for {message}");
    }
    for rule in &rules {
        let is_used = messages.iter().any(|message| rule.is_for(message));
        assert!(is_used, "nothing is refused for {:?}", rule.messages);
    }
    let is_quoted = |message: &String| DOCUMENT.contains(&format!("\n```text\n{message}\n```\n"));
    assert!(messages.iter().any(is_quoted), "no real message");
}

/// Why the tree at `V` can't hold `text`, if it can't.
fn lowered<V: Version>(text: &str) -> (LanguageVersion, Option<&'static str>) {
    let options = borzoi_cst::parser::ParseOptions {
        file_kind: borzoi_cst::parser::FileKind::Impl,
        symbols: &Default::default(),
        lang: V::LANGUAGE,
    };
    let parse = borzoi_cst::parser::parse_with_options(text, options);
    assert!(parse.errors.is_empty(), "{text}: {:?}", parse.errors);
    let root = crate::common::normalised_ast::normalise_parse(&parse);
    let file = lower_file_strict_with::<V>(&root, nowarn::of_parse(&parse));
    (V::LANGUAGE, file.err().map(|why| why.0))
}

/// What the lowering can say of a text that the tree refuses for `why`.
fn declined(why: &Refusal) -> Vec<&'static str> {
    use Constructor::*;
    use Refusal::{Declaration, Pattern, Unexplained};
    match why {
        Declaration(why) => vec![refused(why.clone()).0],
        Pattern(why) => vec![lower::pat_refused(*why).0],
        Unexplained(ExprArg) => vec![lower::NOT_AN_EXPRESSION.0],
        // Before F# 6.0 there is no `Pat` after `as` to refuse.
        Unexplained(AliasPat) => vec![
            lower::ALIAS_REFUSED.0,
            "pat: a pattern after `as` before F# 6",
        ],
        Unexplained(NamedArgs) => vec!["expr: an argument named twice"],
        Unexplained(RecDecls) => vec![
            "module rec: an open or abbreviation after a declaration",
            "module rec: a mutable or pattern let",
        ],
        Unexplained(ModuleBindings) => vec!["let: a group F# refuses in a module"],
        Unexplained(LocalBindings) => vec!["local binding: a group F# refuses in an expression"],
        _ => Vec::new(),
    }
}

/// Checks `rule`'s example, and gives a file of F# that has it.
fn check_example(rule: &Rule, example: &str, rows: &[Row]) -> String {
    let names = NAMES.lines().filter_map(|line| line.split_once("; "));
    let mut names = names.filter(|(of, _)| rule.messages[0] == *of || rule.about == *of);
    if let Some((_, files)) = names.next() {
        let files = files.replace('…', example);
        let (file, text) = files.split_once("; ").expect("two files");
        let message = message("Preview", file);
        assert!(rule.is_for(&message), "{example}: {message}");
        return format!("{text}\n");
    }
    let is_expr = example.starts_with("fun") || example.starts_with("System.");
    let text = format!("{}{example}\n", if is_expr { "let example = " } else { "" });
    let rows = rows.iter();
    let rows = rows.filter(|row| rule.is_for(&message(row.language, &row.file)));
    let wanted: Vec<&str> = rows.flat_map(|row| declined(&row.why)).collect();
    let found = [
        lowered::<V4_6>,
        lowered::<V4_7>,
        lowered::<V5_0>,
        lowered::<V6_0>,
        lowered::<V7_0>,
        lowered::<V8_0>,
        lowered::<V9_0>,
        lowered::<V10_0>,
        lowered::<V11_0>,
    ];
    for (version, found) in found.map(|lowered| lowered(&text)) {
        let is_refused = found.is_some_and(|why| wanted.contains(&why));
        let is_wanted = rule.versions.contains(&version);
        assert_eq!(is_refused, is_wanted, "F# {version}, {found:?}: {text}");
    }
    text
}

#[test]
fn each_example_is_refused_as_its_rule_says() {
    let (mut rules, rows) = (document(), rows());
    rules.retain(|rule| rule.example.is_some());
    assert!(rules.len() > 40, "{} examples", rules.len());
    par_map(rules.len(), |i| {
        let rule = &rules[i];
        let text = check_example(rule, rule.example.as_deref().unwrap(), &rows);
        if let Some(number) = rule.number {
            let found = check_standalone(&text, &[], *rule.versions.last().unwrap());
            let found: Vec<i64> = found.into_iter().map(|d| d.code).collect();
            assert!(found.contains(&number), "{found:?}, not {number}: {text}");
        }
    });
}
