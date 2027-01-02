//! Holds "What a reader refuses", in `docs/print-wire.md`, to the code.
//!
//! An author who doesn't read Rust has only that section to learn the rules from. So:
//!
//! * It has a rule for each reason that a file can be refused for, and no others. The reasons are
//!   those of [`refusals`](super::refusals), which has a refused file for each.
//! * A rule starts with words of the message that Doggerel gives.
//! * The examples in it are refused for the reason that they illustrate.
//! * F# reports what the rule says of its example, from the version that it says. If the rule says
//!   nothing, then F# accepts the example or can't parse it.

use std::collections::{BTreeMap, BTreeSet};

use borzoi_print::names::{
    EntityName, ExceptionName, Ident, InfixOperator, Operator, PrefixOperator, TyparName,
    UnionCaseName, VarName,
};
use borzoi_print::tree::WarningNumber;
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};
use borzoi_print_wire::{Constructor, Refusal, read};

use super::super::check::check_standalone;
use super::super::lower::{self, Decline, lower_file_strict_with, refused};
use super::super::nowarn;
use super::file_bytes;
use super::refusals::{Row, rows};
use super::schema::DOCUMENT;
use crate::common::par_map;

/// A bullet of the section.
#[derive(Debug)]
struct Rule {
    /// What the paragraph before the bullets is about: its first word in backticks.
    about: String,
    /// What is in bold.
    messages: Vec<String>,
    /// The lines after "as in", if it has an example.
    example: Option<String>,
    /// What F# reports.
    reported: Option<Reported>,
    text: String,
}

#[derive(Debug)]
struct Reported {
    /// As F# spells it.
    severity: &'static str,
    code: i64,
    /// The first version that reports it.
    from: Option<LanguageVersion>,
}

impl Reported {
    /// Reads `FS0023 from F# 9.0`, or the same with `warning` or `information` before it.
    fn read(text: &str) -> Option<Reported> {
        let (kind, rest) = text.split_once("FS")?;
        let severity = match kind {
            "" => "Error",
            "warning " => "Warning",
            "information " => "Info",
            _ => return None,
        };
        let (code, when) = rest.split_at(4);
        let version = |text: &str| {
            let version = LanguageVersion::from_lang_version_text(text);
            version.unwrap_or_else(|| panic!("no version of F#: {text}"))
        };
        let from = match when.strip_prefix(" from F# ") {
            Some(from) => Some(version(from)),
            None if when.is_empty() => None,
            None => {
                // The only rule like this has no example.
                version(when.strip_prefix(" before F# ").expect("a version"));
                None
            }
        };
        let code = code.parse().unwrap_or_else(|_| panic!("no number: {text}"));
        Some(Reported {
            severity,
            code,
            from,
        })
    }
}

/// The text between the first `open` in `text` and the `close` after it, with what is after that.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    text.split_once(open)?.1.split_once(close)
}

impl Rule {
    fn read(about: &str, text: String) -> Rule {
        let (bold, rest) = text.split_once(": ").expect("a rule after its message");
        let messages = bold.split(", ").map(|bold| {
            let message = bold.strip_prefix("**").and_then(|b| b.strip_suffix("**"));
            message
                .unwrap_or_else(|| panic!("not in bold: {text}"))
                .to_owned()
        });
        let mut example = None;
        if let Some((_, after)) = rest.split_once("as in `") {
            let mut lines = Vec::new();
            let mut after = after;
            loop {
                let (line, next) = after.split_once('`').expect("the example ends");
                lines.push(line);
                match next.strip_prefix(" and then `") {
                    Some(next) => after = next,
                    None => break,
                }
            }
            example = Some(lines.join("\n"));
        }
        let in_brackets = rest.split('(').skip(1).filter_map(|t| t.split(')').next());
        let reported = in_brackets.filter_map(Reported::read).next();
        assert_eq!(
            reported.is_some(),
            rest.contains("(FS") || rest.contains(" FS"),
            "{text}"
        );
        Rule {
            about: about.to_owned(),
            messages: messages.collect(),
            example,
            reported,
            text: text.clone(),
        }
    }
}

/// The section's rules.
fn document() -> Vec<Rule> {
    let (section, _) = between(DOCUMENT, "\n## What a reader refuses\n", "\n## ").expect("it");
    let mut rules = Vec::new();
    let mut about = "";
    for paragraph in section.split("\n\n") {
        let paragraph = paragraph.trim_start_matches('\n');
        if !paragraph.starts_with("- ") {
            about = between(paragraph, "`", "`").map_or("", |(name, _)| name);
            continue;
        }
        for bullet in paragraph[2..].split("\n- ") {
            if bullet.starts_with("**") {
                let words: Vec<&str> = bullet.split_whitespace().collect();
                rules.push(Rule::read(about, words.join(" ")));
            }
        }
    }
    assert!(rules.len() > 60, "{} rules", rules.len());
    rules
}

/// What a message says for `why`, as a rule writes it, and what the rule's paragraph is about if
/// two rules have the same message.
fn rule_of(why: &Refusal) -> (Option<&'static str>, String) {
    let variant = |debug: String| {
        let end = debug.find(['(', ' ']).unwrap_or(debug.len());
        debug[..end].to_owned()
    };
    match why {
        Refusal::Ident(why) => (Some("Ident"), variant(format!("{why:?}"))),
        Refusal::Operator(why) => (Some("Operator"), variant(format!("{why:?}"))),
        Refusal::PrefixOperator(why) => (None, variant(format!("{why:?}"))),
        Refusal::Typar(why) => (None, variant(format!("{why:?}"))),
        Refusal::Doc(why) => (None, variant(format!("{why:?}"))),
        Refusal::Declaration(why) => (None, variant(format!("{why:?}"))),
        Refusal::Unexplained(by) => (None, format!("{by:?}")),
        Refusal::Pattern(borzoi_print::tree::PatRefusal::BoundTwice) => {
            (None, "a name is bound twice".to_owned())
        }
        Refusal::Pattern(borzoi_print::tree::PatRefusal::SidesBindDifferently) => {
            (None, "bind different names".to_owned())
        }
        Refusal::Unavailable(_) => (None, "doesn't support".to_owned()),
        Refusal::OnlyInBuilder => (None, "requires a computation expression builder".to_owned()),
    }
}

/// The refused files of each rule's message.
fn refused_files() -> BTreeMap<(Option<&'static str>, String), Vec<Row>> {
    let mut files: BTreeMap<_, Vec<Row>> = BTreeMap::new();
    for row in rows() {
        files.entry(rule_of(&row.why)).or_default().push(row);
    }
    files
}

/// Whether `rule` is for the files at `key`.
fn is_for(rule: &Rule, (about, message): &(Option<&str>, String)) -> bool {
    rule.messages.contains(message) && about.is_none_or(|about| rule.about == about)
}

#[test]
fn the_document_has_a_rule_for_each_reason_and_no_others() {
    let (rules, files) = (document(), refused_files());
    for (key, rows) in &files {
        assert!(
            rules.iter().any(|rule| is_for(rule, key)),
            "no rule for {key:?}"
        );
        for Row { language, file, .. } in rows {
            let message = read(&file_bytes(language, file))
                .expect_err("refused")
                .to_string();
            assert!(message.contains(&key.1), "{:?} isn't in {message:?}", key.1);
        }
    }
    let twice = files[&(None, "DuplicateTypar".to_owned())].iter();
    let messages = twice.map(|Row { language, file, .. }| {
        let refused = read(&file_bytes(language, file)).expect_err("refused");
        format!("\n```text\n{refused}\n```\n")
    });
    let messages: Vec<String> = messages.collect();
    let is_quoted = messages.iter().any(|message| DOCUMENT.contains(message));
    assert!(is_quoted, "the section has none of {messages:#?}");
    for rule in &rules {
        for message in &rule.messages {
            let is_known = files
                .keys()
                .any(|key| key.1 == *message && is_for(rule, key));
            assert!(
                is_known,
                "nothing is refused for {message:?}: {}",
                rule.text
            );
        }
    }
}

/// How the rule's example is refused, if it is the text of a name or a number.
fn name_refusal(rule: &Rule, text: &str) -> Option<Option<Refusal>> {
    let ident = || Ident::new(text).expect("an identifier");
    let by = |refused: bool, by| refused.then_some(Refusal::Unexplained(by));
    Some(match (rule.messages[0].as_str(), rule.about.as_str()) {
        ("EntityName", _) => by(EntityName::new(ident()).is_err(), Constructor::EntityName),
        ("UnionCaseName", _) => by(
            UnionCaseName::new(ident()).is_err(),
            Constructor::UnionCaseName,
        ),
        ("ExceptionName", _) => by(
            ExceptionName::new(ident()).is_err(),
            Constructor::ExceptionName,
        ),
        ("WarningNumber", _) => {
            let number = text.parse().expect("a number");
            by(
                WarningNumber::new(number).is_none(),
                Constructor::WarningNumber,
            )
        }
        ("VarName", _) => by(VarName::new(ident()).is_err(), Constructor::VarName),
        ("InfixOperator", _) => {
            let op = Operator::new(text).expect("an operator");
            by(InfixOperator::new(op).is_none(), Constructor::InfixOperator)
        }
        (_, "Ident") => Ident::new(text).err().map(Refusal::Ident),
        (_, "TyparName") => TyparName::new(text).err().map(Refusal::Typar),
        (_, "Operator") => Operator::new(text).err().map(Refusal::Operator),
        (_, "InfixOperator") => PrefixOperator::new(text).err().map(Refusal::PrefixOperator),
        _ => return None,
    })
}

/// A file that uses `name` as the rule says.
fn file_of_name(rule: &Rule, name: &str) -> String {
    match (rule.messages[0].as_str(), rule.about.as_str()) {
        ("EntityName", _) => format!("type ``{name}`` = {{ X : int }}\n"),
        ("UnionCaseName", _) => format!("type T = | {name} | Other\n"),
        ("ExceptionName", _) => format!("exception {name}\n"),
        ("VarName", _) => format!("let f x = match x with _ as {name} -> 1\n"),
        ("WarningNumber", _) => format!("#nowarn \"{name}\"\nlet x = 1\n"),
        ("NotPrefix", _) => format!("let x = {name}1\n"),
        ("InfixOperator", _) => format!("let x = 1 {name} 2\n"),
        (_, "Ident") => format!("let ``{name}`` = 1\n"),
        (_, "TyparName") => format!("type T<'{name}> = {{ X : int }}\n"),
        (_, "Operator") => format!("let ({name}) a = a\n"),
        other => panic!("no file for {other:?}"),
    }
}

/// The example as a file.
fn file_of_example(example: &str) -> String {
    let declarations = [
        "let ",
        "type ",
        "exception ",
        "module ",
        "namespace ",
        "[<",
        "#nowarn ",
    ];
    match declarations.iter().any(|start| example.starts_with(start)) {
        true => format!("{example}\n"),
        false => format!("let example = {example}\n"),
    }
}

/// Why the tree at `lang` can't hold `text`, if it can't.
fn lowered(text: &str, lang: LanguageVersion) -> Option<Decline> {
    fn at<V: Version>(text: &str) -> Option<Decline> {
        let parse = borzoi_cst::parser::parse_with_options(
            text,
            borzoi_cst::parser::ParseOptions {
                file_kind: borzoi_cst::parser::FileKind::Impl,
                symbols: &Default::default(),
                lang: V::LANGUAGE,
            },
        );
        if !parse.errors.is_empty() {
            return Some(Decline("parse errors"));
        }
        let root = crate::common::normalised_ast::normalise_parse(&parse);
        lower_file_strict_with::<V>(&root, nowarn::of_parse(&parse)).err()
    }
    match lang {
        LanguageVersion::V4_6 => at::<V4_6>(text),
        LanguageVersion::V4_7 => at::<V4_7>(text),
        LanguageVersion::V5_0 => at::<V5_0>(text),
        LanguageVersion::V6_0 => at::<V6_0>(text),
        LanguageVersion::V7_0 => at::<V7_0>(text),
        LanguageVersion::V8_0 => at::<V8_0>(text),
        LanguageVersion::V9_0 => at::<V9_0>(text),
        LanguageVersion::V10_0 => at::<V10_0>(text),
        LanguageVersion::V11_0 => at::<V11_0>(text),
        LanguageVersion::Preview => at::<Preview>(text),
    }
}

/// What the lowering can say of a text that a constructor refuses for `why`.
fn declined(why: &Refusal) -> Vec<&'static str> {
    match why {
        Refusal::Declaration(why) => vec![refused(why.clone()).0],
        Refusal::Pattern(why) => vec![lower::pat_refused(*why).0],
        Refusal::Unexplained(by) => match by {
            Constructor::ExprArg => vec![lower::NOT_AN_EXPRESSION.0],
            Constructor::NamedArgs => vec!["expr: an argument named twice"],
            // It finds these out before it calls the constructor.
            Constructor::RecDecls => vec![
                "module rec: an open or abbreviation after a declaration",
                "module rec: a mutable or pattern let",
            ],
            Constructor::ModuleBindings => vec!["let: a group F# refuses in a module"],
            Constructor::LocalBindings => {
                vec!["local binding: a group F# refuses in an expression"]
            }
            other => panic!("no example for {other:?}"),
        },
        other => panic!("no example for {other:?}"),
    }
}

/// What is wrong with what `rule` says that F# reports of `text`, if anything is.
fn report_fault(rule: &Rule, text: &str) -> Option<String> {
    /// F# can't parse the file.
    const SYNTAX: i64 = 10;
    let at = |lang| -> BTreeSet<(String, i64)> {
        let diagnostics = check_standalone(text, &[], lang).into_iter();
        diagnostics.map(|d| (d.severity, d.code)).collect()
    };
    let latest = at(DefaultVersion::LANGUAGE);
    let Some(Reported {
        severity,
        code,
        from,
    }) = &rule.reported
    else {
        let other = |(severity, code): &(String, i64)| severity == "Error" && *code != SYNTAX;
        return latest
            .iter()
            .any(other)
            .then(|| format!("F# reports {latest:?}"));
    };
    let reported = ((*severity).to_owned(), *code);
    if !latest.contains(&reported) {
        return Some(format!("F# reports {latest:?}"));
    }
    let from = (*from)?;
    let first = at(from);
    if !first.contains(&reported) {
        return Some(format!("F# {from} reports {first:?}"));
    }
    let older = LanguageVersion::NUMBERED.into_iter().filter(|v| *v < from);
    let before = at(older.max().expect("an older version"));
    (!before.is_empty()).then(|| format!("before F# {from} it reports {before:?}"))
}

/// What is wrong with `rule`'s example, if anything is.
fn example_fault(
    rule: &Rule,
    files: &BTreeMap<(Option<&str>, String), Vec<Row>>,
) -> Option<String> {
    let example = rule.example.as_deref()?;
    if let Some(why) = name_refusal(rule, example) {
        if why
            .as_ref()
            .map(rule_of)
            .is_none_or(|key| !is_for(rule, &key))
        {
            return Some(format!("refused for {why:?}"));
        }
        return report_fault(rule, &file_of_name(rule, example));
    }
    let text = file_of_example(example);
    let wanted = files.iter().filter(|(key, _)| is_for(rule, key));
    let wanted: Vec<&str> = wanted
        .flat_map(|(_, rows)| declined(&rows[0].why))
        .collect();
    let is_refused = |lang| lowered(&text, lang).is_some_and(|found| wanted.contains(&found.0));
    if !is_refused(DefaultVersion::LANGUAGE) {
        let found = lowered(&text, DefaultVersion::LANGUAGE);
        return Some(format!("the tree says {found:?}, and not {wanted:?}"));
    }
    // A warning that is turned off twice is refused at every version.
    let errors_from = rule
        .reported
        .as_ref()
        .filter(|reported| reported.severity == "Error");
    if let Some(from) = errors_from.and_then(|reported| reported.from) {
        let older = LanguageVersion::NUMBERED.into_iter().filter(|v| *v < from);
        let before = older.max().expect("an older version");
        if !is_refused(from) || lowered(&text, before).is_some() {
            return Some(format!("the tree doesn't refuse it from F# {from}"));
        }
    }
    report_fault(rule, &text)
}

#[test]
fn each_example_is_refused_as_its_rule_says() {
    let (rules, files) = (document(), refused_files());
    let faults = par_map(rules.len(), |i| {
        example_fault(&rules[i], &files).map(|why| format!("{why}:\n  {}", rules[i].text))
    });
    let faults: Vec<String> = faults.into_iter().flatten().collect();
    assert!(faults.is_empty(), "{}", faults.join("\n"));
    let examples = rules.iter().filter(|rule| rule.example.is_some()).count();
    assert!(examples > 40, "{examples} examples");
}
