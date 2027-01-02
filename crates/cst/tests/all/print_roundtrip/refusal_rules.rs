//! Holds "What a reader refuses", in `docs/print-wire.md`, to the code.
//!
//! An author who doesn't read Rust has only that section to learn the rules from. So:
//!
//! * It has a rule for each reason that a file can be refused for, and no others. The reasons are
//!   those of [`refusals`](super::wire::refusals), which has a refused file for each.
//! * A rule starts with words of the message that Doggerel gives.
//! * The examples in it are refused for the reason that they illustrate.
//! * In every version of F#, the tree refuses the example if the rule is for that version, and
//!   accepts it otherwise.
//! * The latest F# that the rule is for reports what the rule says, and no other error. If the rule
//!   says nothing of F#, then that version accepts the example or can't parse it.
//!
//! What a rule says beside its message, its versions, its examples and F#'s number is prose, which
//! nothing here checks.

use std::collections::{BTreeMap, BTreeSet};

use borzoi_print::names::{
    EntityName, ExceptionName, Ident, InfixOperator, Operator, PrefixOperator, TyparName,
    UnionCaseName, VarName,
};
use borzoi_print::tree::{
    FileContents, ModuleBody, Namespace, NamespaceName, RecDecls, WarningNumber,
};
use borzoi_print::version::{
    LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};
use borzoi_print_wire::{Constructor, Refusal, read};

use super::check::check_standalone;
use super::lower::{self, Decline, lower_file_lossy, refused};
use super::nowarn;
use super::wire::file_bytes;
use super::wire::refusals::{Row, rows};
use super::wire::schema::DOCUMENT;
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
    /// What is after "F# accepts", which the tree refuses all the same.
    accepted: Vec<String>,
    /// The versions that it is for.
    applies: When,
    /// What F# reports.
    reported: Option<Reported>,
    text: String,
}

/// What the latest F# that a rule is for says of a file.
#[derive(Debug, Clone, Copy)]
enum Verdict<'a> {
    Reports(&'a Reported),
    Accepts,
    AcceptsOrCannotParse,
}

#[derive(Debug)]
struct Reported {
    /// As F# spells it.
    severity: &'static str,
    code: i64,
}

/// Some versions of F#.
#[derive(Debug, Clone, Copy)]
enum When {
    Always,
    From(LanguageVersion),
    Before(LanguageVersion),
}

impl When {
    /// Reads `from F# 9.0` or `before F# 5.0`.
    fn read(text: &str) -> Option<When> {
        let (word, version) = text.split_once(" F# ")?;
        let version = LanguageVersion::from_lang_version_text(version)?;
        match word {
            "from" => Some(When::From(version)),
            "before" => Some(When::Before(version)),
            _ => None,
        }
    }

    fn has(self, version: LanguageVersion) -> bool {
        match self {
            When::Always => true,
            When::From(first) => version >= first,
            When::Before(end) => version < end,
        }
    }

    /// The latest of them that has a number.
    fn latest(self) -> LanguageVersion {
        let numbered = LanguageVersion::NUMBERED.into_iter();
        let latest = numbered.filter(|version| self.has(*version)).max();
        latest.expect("a version")
    }
}

impl Reported {
    /// Reads `FS0023`, or the same with `warning` or `information` before it.
    fn read(text: &str) -> Option<Reported> {
        let (kind, rest) = text.split_once("FS")?;
        let severity = match kind {
            "" => "Error",
            "warning " => "Warning",
            "information " => "Info",
            _ => return None,
        };
        let code = rest.parse().unwrap_or_else(|_| panic!("no number: {text}"));
        Some(Reported { severity, code })
    }
}

/// Examples for the rules that say what F# reports, and that have none because it would be long.
const LONG_EXAMPLES: &[(&str, &str)] = &[
    ("AliasPat", "let f x = match x with (_ as (|Even|)) -> 1"),
    (
        "DuplicateInterface",
        "type T =
  | A
  interface System.IDisposable with
    member this.Dispose () = ()
  interface System.IDisposable with
    member this.Dispose () = ()",
    ),
    (
        "InterfaceAtTwoTypes",
        "type I<'a> =
  abstract M : 'a -> int
type T =
  | A
  interface I<int> with
    member this.M x = x
  interface I<string> with
    member this.M x = 1",
    ),
];

/// Errors that F# reports beside the one that the rule names, and that have another reason.
const OTHER_ERRORS: &[(&str, &[i64])] = &[
    // The two interfaces implement the same member.
    ("DuplicateInterface", &[362, 855]),
];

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
        let versions = rest.split_once(", ").and_then(|(v, _)| When::read(v));
        let has_versions = ["from ", "before "].iter().any(|w| rest.starts_with(w));
        assert_eq!(versions.is_some(), has_versions, "which versions? {text}");
        let applies = versions.unwrap_or(When::Always);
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
        let examples = rest.matches("as in ").count();
        assert_eq!(usize::from(example.is_some()), examples, "{text}");
        let messages: Vec<String> = messages.collect();
        assert!(
            messages.len() == 1 || messages == ["ModuleBindings", "LocalBindings"],
            "only `binding_fault` checks each message: {text}"
        );
        let accepted = rest.split("F# accepts `").skip(1);
        let accepted = accepted.map(|text| text.split('`').next().expect("an example").to_owned());
        let accepted: Vec<String> = accepted.collect();
        assert!(
            accepted.is_empty() || example.is_some(),
            "nothing checks what F# accepts: {text}"
        );
        if let Some((_, long)) = LONG_EXAMPLES.iter().find(|(m, _)| messages[0] == *m) {
            assert!(example.is_none(), "it has an example: {text}");
            example = Some((*long).to_owned());
        }
        assert!(
            matches!(applies, When::Always) || example.is_some(),
            "nothing checks the versions: {text}"
        );
        let in_brackets = rest.split('(').skip(1).filter_map(|t| t.split(')').next());
        let reported = in_brackets.filter_map(Reported::read).next();
        let numbers = rest.matches("FS").count();
        assert_eq!(usize::from(reported.is_some()), numbers, "{text}");
        assert!(
            reported.is_none() || example.is_some(),
            "nothing checks the number: {text}"
        );
        Rule {
            about: about.to_owned(),
            messages,
            example,
            accepted,
            applies,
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
    let (_, section) = section.split_once("\n### ").expect("its first part");
    for paragraph in section.split("\n\n") {
        if !paragraph.starts_with("- ") {
            about = between(paragraph, "`", "`").map_or("", |(name, _)| name);
            continue;
        }
        for bullet in paragraph[2..].split("\n- ") {
            // Only the line breaks: an example's other spaces are part of it.
            let lines: Vec<&str> = bullet.lines().map(str::trim_start).collect();
            rules.push(Rule::read(about, lines.join(" ")));
        }
    }
    // Markdown also has a list straight after a line of text, and lists with other marks.
    let is_bullet = |line: &&str| {
        ["- ", "* ", "+ "]
            .iter()
            .any(|m| line.trim_start().starts_with(m))
    };
    let bullets = section.lines().filter(is_bullet).count();
    assert_eq!(rules.len(), bullets, "some of the bullets aren't read");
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

/// The first whole word or phrase of `message` that a rule has in bold.
fn first_in_bold<'a>(message: &str, rules: &'a [Rule]) -> Option<&'a str> {
    let is_whole = |start: usize, bold: &str| {
        let (before, after) = (&message[..start], &message[start + bold.len()..]);
        !before.ends_with(char::is_alphanumeric) && !after.starts_with(char::is_alphanumeric)
    };
    let bold = rules.iter().flat_map(|rule| &rule.messages);
    let found = bold.filter_map(|bold| {
        let mut starts = message.match_indices(bold.as_str()).map(|(start, _)| start);
        Some((starts.find(|start| is_whole(*start, bold))?, bold.as_str()))
    });
    found.min().map(|(_, bold)| bold)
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
            let found = first_in_bold(&message, &rules);
            assert_eq!(found, Some(key.1.as_str()), "{message:?}");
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
        ("InfixOperator", _) => format!("let f a b = a {name} b\n"),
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

/// The lowering checks the declarations of a recursive module and of a namespace itself, before it
/// calls the constructor. So these are the examples to give to the constructor directly.
#[derive(Debug, Clone, Copy)]
enum Header {
    RecursiveModule,
    Namespace,
}

impl Header {
    /// The constructor that `rule` is about, if it is one of these.
    fn of(rule: &Rule) -> Option<Header> {
        match rule.messages[0].as_str() {
            "RecDecls" => Some(Header::RecursiveModule),
            "ValueInNamespace" => Some(Header::Namespace),
            _ => None,
        }
    }

    /// `text` with the header of an ordinary module, which can have any of the declarations.
    fn replaced(self, text: &str) -> String {
        let header = match self {
            Header::RecursiveModule => "module rec ",
            Header::Namespace => "namespace ",
        };
        let rest = text.strip_prefix(header);
        format!("module {}", rest.expect("the example has the header"))
    }

    /// Why the constructor refuses what is in `file`, if it does.
    fn refusal<V: Version>(self, file: FileContents<V>) -> Option<Decline> {
        let FileContents::NamedModule(module) = file else {
            panic!("not a module: {file:?}");
        };
        let ModuleBody::NonRec(decls) = module.body else {
            panic!("a recursive module");
        };
        match self {
            Header::RecursiveModule => RecDecls::new(decls).err().map(|_| REC_DECLS),
            Header::Namespace => {
                let name = NamespaceName::Named(module.name);
                let section = Namespace::new(name, ModuleBody::NonRec(decls));
                section.err().map(refused)
            }
        }
    }
}

const REC_DECLS: Decline = Decline("RecDecls refuses it");

/// Before F# 6.0 there is no `Pat` after `as`, so nothing is an [`Constructor::AliasPat`].
const NO_ALIAS_PAT: Decline = Decline("pat: a pattern after `as` before F# 6");

/// Why the tree at `lang` can't hold `text`, if it can't.
fn lowered(text: &str, lang: LanguageVersion, header: Option<Header>) -> Option<Decline> {
    fn at<V: Version>(text: &str, header: Option<Header>) -> Option<Decline> {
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
        let (file, tally) = match lower_file_lossy::<V>(&root, nowarn::of_parse(&parse)) {
            Ok(lowered) => lowered,
            Err(why) => return Some(why),
        };
        match tally.dropped[..] {
            [] => header.and_then(|header| header.refusal(file.contents)),
            [why] => Some(why),
            // So an error that F# reports can only be for the one thing.
            _ => Some(Decline("more than one thing is refused")),
        }
    }
    let text = header.map_or(text.to_owned(), |header| header.replaced(text));
    let text = text.as_str();
    match lang {
        LanguageVersion::V4_6 => at::<V4_6>(text, header),
        LanguageVersion::V4_7 => at::<V4_7>(text, header),
        LanguageVersion::V5_0 => at::<V5_0>(text, header),
        LanguageVersion::V6_0 => at::<V6_0>(text, header),
        LanguageVersion::V7_0 => at::<V7_0>(text, header),
        LanguageVersion::V8_0 => at::<V8_0>(text, header),
        LanguageVersion::V9_0 => at::<V9_0>(text, header),
        LanguageVersion::V10_0 => at::<V10_0>(text, header),
        LanguageVersion::V11_0 => at::<V11_0>(text, header),
        LanguageVersion::Preview => at::<Preview>(text, header),
    }
}

/// What the lowering can say of a text that a constructor refuses for `why`.
fn declined(why: &Refusal) -> Vec<&'static str> {
    match why {
        Refusal::Declaration(why) => vec![refused(why.clone()).0],
        Refusal::Pattern(why) => vec![lower::pat_refused(*why).0],
        Refusal::Unexplained(by) => match by {
            Constructor::ExprArg => vec![lower::NOT_AN_EXPRESSION.0],
            Constructor::AliasPat => vec![lower::ALIAS_REFUSED.0],
            Constructor::NamedArgs => vec!["expr: an argument named twice"],
            Constructor::RecDecls => vec![REC_DECLS.0],
            Constructor::ModuleBindings => vec!["let: a group F# refuses in a module"],
            Constructor::LocalBindings => {
                vec!["local binding: a group F# refuses in an expression"]
            }
            other => panic!("no example for {other:?}"),
        },
        other => panic!("no example for {other:?}"),
    }
}

/// What is wrong with saying `verdict` of `text`, if anything is.
fn report_fault(rule: &Rule, text: &str, verdict: Verdict<'_>) -> Option<String> {
    /// F# can't parse the file.
    const SYNTAX: i64 = 10;
    let lang = rule.applies.latest();
    let diagnostics = check_standalone(text, &[], lang).into_iter();
    // F# can report an error twice in the same words. In other words, it is another error.
    let found: BTreeSet<(String, i64, String)> = diagnostics
        .map(|d| (d.severity, d.code, d.message))
        .collect();
    let errors = found.iter().filter(|(severity, _, _)| severity == "Error");
    let mut errors: Vec<i64> = errors.map(|(_, code, _)| *code).collect();
    errors.sort_unstable();
    let is_right = match verdict {
        Verdict::Reports(Reported {
            severity: "Error",
            code,
        }) => {
            let others = OTHER_ERRORS.iter().find(|(m, _)| rule.messages[0] == *m);
            let others = others.map_or(&[][..], |(_, others)| others);
            let mut wanted: Vec<i64> = others.iter().chain([code]).copied().collect();
            wanted.sort_unstable();
            errors == wanted
        }
        Verdict::Reports(Reported { severity, code }) => {
            let mut found = found.iter();
            errors.is_empty() && found.any(|(s, c, _)| s == severity && c == code)
        }
        Verdict::Accepts => errors.is_empty(),
        Verdict::AcceptsOrCannotParse => errors.iter().all(|code| *code == SYNTAX),
    };
    (!is_right).then(|| format!("F# {lang} reports {found:?}"))
}

/// The versions that a file can be for.
fn versions() -> impl Iterator<Item = LanguageVersion> {
    let numbered = LanguageVersion::NUMBERED.into_iter();
    numbered.chain([LanguageVersion::Preview])
}

/// Whether the `let` of `rule`'s example is refused in a module if the rule has `ModuleBindings`,
/// and in an expression if it has `LocalBindings`, and is accepted otherwise.
fn binding_fault(rule: &Rule, example: &str) -> Option<String> {
    let places = [Constructor::ModuleBindings, Constructor::LocalBindings];
    let is_listed = |by: Constructor| rule.messages.contains(&format!("{by:?}"));
    if !places.into_iter().any(is_listed) {
        return None;
    }
    let group = match is_listed(Constructor::ModuleBindings) {
        true => example,
        // It is in parentheses, in a function.
        false => {
            between(example, " = (", " in ")
                .expect("a `let` in an expression")
                .0
        }
    };
    let lines: String = group.lines().map(|line| format!("  {line}\n")).collect();
    let texts = [
        format!("{group}\n"),
        format!("let outer () =\n{lines}  ()\n"),
    ];
    let mut wrong = places.into_iter().zip(texts).flat_map(|(by, text)| {
        let wanted = is_listed(by).then(|| declined(&Refusal::Unexplained(by))[0]);
        versions().filter_map(move |lang| {
            let found = lowered(&text, lang, None).map(|why| why.0);
            (found != wanted)
                .then(|| format!("{by:?} at {lang} says {found:?}, and not {wanted:?}"))
        })
    });
    wrong.next()
}

/// What is wrong with `rule`'s example, if anything is.
fn example_fault(
    rule: &Rule,
    files: &BTreeMap<(Option<&str>, String), Vec<Row>>,
) -> Option<String> {
    let example = rule.example.as_deref()?;
    let reported = rule.reported.as_ref();
    let verdict = reported.map_or(Verdict::AcceptsOrCannotParse, Verdict::Reports);
    if let Some(why) = name_refusal(rule, example) {
        if why
            .as_ref()
            .map(rule_of)
            .is_none_or(|key| !is_for(rule, &key))
        {
            return Some(format!("refused for {why:?}"));
        }
        // What makes a name or a number is given no version.
        if !matches!(rule.applies, When::Always) {
            return Some("refused at every version".to_owned());
        }
        if !rule.accepted.is_empty() {
            return Some("nothing checks a name that F# accepts".to_owned());
        }
        return report_fault(rule, &file_of_name(rule, example), verdict);
    }
    let wanted = files.iter().filter(|(key, _)| is_for(rule, key));
    let wanted: Vec<&str> = wanted
        .flat_map(|(_, rows)| declined(&rows[0].why))
        .collect();
    let has_form = |lang| rule.messages[0] != "AliasPat" || lang >= LanguageVersion::V6_0;
    let tree_fault = |text: &str, lang| {
        let found = lowered(text, lang, Header::of(rule));
        let is_right = match &found {
            Some(found) if !has_form(lang) => found.0 == NO_ALIAS_PAT.0,
            Some(found) => rule.applies.has(lang) && wanted.contains(&found.0),
            None => !rule.applies.has(lang),
        };
        (!is_right).then(|| format!("at {lang} the tree says {found:?}, and not {wanted:?}"))
    };
    let accepted = rule
        .accepted
        .iter()
        .map(|text| (text.as_str(), Verdict::Accepts));
    let mut examples = accepted.chain([(example, verdict)]);
    let wrong = examples.find_map(|(example, verdict)| {
        let text = file_of_example(example);
        let wrong = versions().find_map(|lang| tree_fault(&text, lang));
        wrong.or_else(|| report_fault(rule, &text, verdict))
    });
    wrong.or_else(|| binding_fault(rule, example))
}

#[test]
fn each_example_is_refused_as_its_rule_says() {
    let (rules, files) = (document(), refused_files());
    let long = LONG_EXAMPLES.iter().map(|(message, _)| message);
    for message in long.chain(OTHER_ERRORS.iter().map(|(message, _)| message)) {
        let is_used = rules.iter().any(|rule| rule.messages[0] == *message);
        assert!(is_used, "no rule for {message}");
    }
    let faults = par_map(rules.len(), |i| {
        example_fault(&rules[i], &files).map(|why| format!("{why}:\n  {}", rules[i].text))
    });
    let faults: Vec<String> = faults.into_iter().flatten().collect();
    assert!(faults.is_empty(), "{}", faults.join("\n"));
    let examples = rules.iter().filter(|rule| rule.example.is_some()).count();
    assert!(examples > 40, "{examples} examples");
}
