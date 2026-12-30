//! Checks that a doc comment documents the declaration it is on, and changes nothing else.
//!
//! [`documented`] adds a numbered doc comment to the declarations of a file. F# must parse the
//! result as the file without them. If the file also type-checks, then each number must be on the
//! declaration that we gave it to, with exactly the lines that the tree has, and F# must not report
//! a doc comment that isn't on a declaration (FS3520).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

use borzoi_print::doc::{DocComment, DocError, DocText, DocXml};
use borzoi_print::names::ValueName;
use borzoi_print::tree::{
    BindingHead, ExceptionDefn, Expr, ImplFile, InstanceMember, InterfaceImpl, LetBindings, Member,
    MemberDefn, ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, Namespace, RecDecls, Sections,
    TypeDefn, TypeExtension, TypeMember, TypeRepr, UnionCase,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::{DefaultVersion, LanguageVersion, Preview, V4_6, V8_0, V11_0, Version};
use borzoi_print::{print_impl_file, print_impl_file_with_every_break};
use proptest::prelude::*;
use serde::Deserialize;

use super::check::PRELUDE;
use super::generated::config;
use super::{check_printed_at, generate, lower, typed};
use crate::common::fcs_record::on_deep_stack;
use crate::common::fcs_xml_docs;
use crate::common::normalised_ast::normalise_fcs_dump;

/// Lines that F# would read differently outside a comment, or that are easy to change by accident.
const LINES: &[&str] = &[
    "",
    " ",
    "  spaces around  ",
    "/",
    "// a comment",
    "*)",
    "(*",
    "\"\"\"",
    "``",
    "#if A",
    "#endif",
    "#nowarn \"20\"",
    "let x = 1",
    "and",
    "end",
    "[<A>]",
    "\ttabs\t",
    "é 😀 \u{85} \u{2028}",
    "<b>&amp; </c",
    "<",
    "\\",
];

/// The doc comments that [`documented`] has added so far.
struct Docs<'a> {
    /// Decides whether each declaration gets a comment, and what the comment says. After the last
    /// one, start again from the first.
    choices: &'a [u16],
    declarations: usize,
    added: Vec<Added>,
}

struct Added {
    comment: DocComment,
    /// The names that F# should report with this comment. There are none for `let _ = …`, or for
    /// a member of an object expression.
    names: BTreeSet<String>,
}

impl<'a> Docs<'a> {
    fn new(choices: &'a [u16]) -> Self {
        Docs {
            choices,
            declarations: 0,
            added: Vec::new(),
        }
    }

    /// The comment for the next declaration, if it gets one.
    fn next(&mut self, names: impl IntoIterator<Item = String>) -> Option<DocComment> {
        let choice = usize::from(self.choices[self.declarations % self.choices.len()]);
        self.declarations += 1;
        if choice.is_multiple_of(4) {
            return None;
        }
        let line = |n: usize| (n > 0).then(|| LINES[n % LINES.len()].to_owned());
        let id = self.added.len();
        let numbered = if choice % 4 == 1 {
            format!("<summary>doc {id}.</summary>")
        } else {
            format!("doc {id}.")
        };
        let lines = [line(choice / 4 % 32), Some(numbered), line(choice / 128)];
        let text = lines.into_iter().flatten().collect::<Vec<_>>().join("\n");
        let comment = match DocText::new(&text) {
            Ok(text) => DocComment::Text(text),
            Err(DocError::ReadAsXml) => DocComment::Xml(DocXml::new(&text).expect("read as XML")),
            Err(why) => panic!("{text:?}: {why:?}"),
        };
        self.added.push(Added {
            comment: comment.clone(),
            names: names.into_iter().collect(),
        });
        Some(comment)
    }
}

/// `file` with a doc comment on some of its declarations. This includes the members of an object
/// expression if it is the whole value of a module's `let`, but no others.
fn documented<V: Version>(file: &ImplFile<V>, docs: &mut Docs<'_>) -> ImplFile<V> {
    match file.clone() {
        ImplFile::AnonModule(d) => ImplFile::AnonModule(decls(d, docs)),
        ImplFile::NamedModule(mut m) => {
            let name = m.name.0.as_slice().last().unwrap().as_str().to_owned();
            m.doc = docs.next([name]);
            m.body = body(m.body, docs);
            ImplFile::NamedModule(m)
        }
        ImplFile::Namespaces(sections) => {
            let sections = sections.into_vec().into_iter().map(|section| {
                let body = body(section.body().clone(), docs);
                Namespace::new(section.name().clone(), body).expect("the same declarations")
            });
            let sections = Vec1::from_vec(sections.collect()).expect("as many sections");
            ImplFile::Namespaces(Sections::new(sections).expect("the same sections"))
        }
    }
}

fn body<V: Version>(body: ModuleBody<V>, docs: &mut Docs<'_>) -> ModuleBody<V> {
    match body {
        ModuleBody::NonRec(d) => ModuleBody::NonRec(decls(d, docs)),
        ModuleBody::Rec(d) => {
            let decls = decls(d.into_decls(), docs);
            ModuleBody::Rec(RecDecls::new(decls).expect("the same declarations"))
        }
    }
}

fn decls<V: Version>(decls: ModuleDecls<V>, docs: &mut Docs<'_>) -> ModuleDecls<V> {
    let decls = decls.into_decls().into_iter().map(|decl| match decl {
        ModuleDecl::Let(bindings) => {
            let bindings = match bindings.into_bindings() {
                LetBindings::NonRec(b) => LetBindings::NonRec(Box::new(binding(*b, docs))),
                LetBindings::Rec(bs) => LetBindings::Rec(each(bs, |b| binding(b, docs))),
            };
            ModuleDecl::Let(ModuleBindings::new(bindings).expect("the same bindings"))
        }
        ModuleDecl::NestedModule(mut m) => {
            m.doc = docs.next([m.name.as_str().to_owned()]);
            m.body = body(m.body, docs);
            ModuleDecl::NestedModule(m)
        }
        ModuleDecl::Types(types) => ModuleDecl::Types(each(types, |t| type_defn(t, docs))),
        ModuleDecl::Extension(e) => {
            let members = Vec1::from_vec(e.members().to_vec()).expect("at least one member");
            let members = each(members, |m| member(m, docs));
            let extension = TypeExtension::new(e.name().clone(), e.typars().to_vec(), members);
            ModuleDecl::Extension(extension.expect("the same extension"))
        }
        ModuleDecl::Exception(e) => {
            let doc = docs.next([e.name().as_str().to_owned()]);
            let same = ExceptionDefn::new(e.name().clone(), e.fields().to_vec());
            ModuleDecl::Exception(same.expect("the same exception").with_doc(doc))
        }
        other @ (ModuleDecl::Expr(_) | ModuleDecl::Open(_) | ModuleDecl::ModuleAbbrev { .. }) => {
            other
        }
    });
    ModuleDecls::new(decls.collect()).expect("the same declarations")
}

fn each<T>(items: Vec1<T>, f: impl FnMut(T) -> T) -> Vec1<T> {
    Vec1::from_vec(items.into_vec().into_iter().map(f).collect()).expect("as many items")
}

fn binding<V: Version>(
    b: borzoi_print::tree::Binding<V>,
    docs: &mut Docs<'_>,
) -> borzoi_print::tree::Binding<V> {
    let names = match b.head() {
        BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => {
            vec![match name {
                ValueName::Ident(name) => name.as_str().to_owned(),
                ValueName::Operator(name) => name.as_str().to_owned(),
            }]
        }
        BindingHead::Pattern(p) => {
            let mut names = Vec::new();
            typed::pat_names(p.pat(), &mut names);
            names
        }
    };
    let doc = docs.next(names);
    let value = match b.body() {
        Expr::Object(object) => {
            let first = docs.added.len();
            let object = interface((**object).clone(), docs);
            // F# doesn't report these members, so it can't document them.
            for added in &mut docs.added[first..] {
                added.names.clear();
            }
            Expr::Object(Box::new(object))
        }
        other => other.clone(),
    };
    super::binding(
        b.attributes().to_vec(),
        b.is_inline(),
        b.head().clone(),
        value,
    )
    .with_doc(doc)
}

fn type_defn<V: Version>(t: TypeDefn<V>, docs: &mut Docs<'_>) -> TypeDefn<V> {
    let doc = docs.next([t.name().as_str().to_owned()]);
    let repr = match t.repr().clone() {
        TypeRepr::Abbrev(ty) => TypeRepr::Abbrev(ty),
        TypeRepr::Record { fields, members } => TypeRepr::Record {
            fields: each(fields, |mut f| {
                f.doc = docs.next([f.name.as_str().to_owned()]);
                f
            }),
            members: type_members(members, docs),
        },
        TypeRepr::Union { cases, members } => TypeRepr::Union {
            cases: each(cases, |case| {
                let doc = docs.next([case.name().as_str().to_owned()]);
                let same = UnionCase::new(case.name().clone(), case.fields().to_vec());
                same.expect("the same case").with_doc(doc)
            }),
            members: type_members(members, docs),
        },
        TypeRepr::Slots(slots) => TypeRepr::Slots(each(slots, |mut slot| {
            slot.doc = docs.next([slot.name.as_str().to_owned()]);
            slot
        })),
    };
    let (attributes, typars) = (t.attributes().to_vec(), t.typars().to_vec());
    let same = TypeDefn::new(attributes, t.access(), t.name().clone(), typars, repr);
    same.expect("the same type").with_doc(doc)
}

fn type_members<V: Version>(
    members: Vec<TypeMember<V>>,
    docs: &mut Docs<'_>,
) -> Vec<TypeMember<V>> {
    let members = members.into_iter().map(|m| match m {
        TypeMember::Member(m) => TypeMember::Member(member(m, docs)),
        TypeMember::Interface(i) => TypeMember::Interface(interface(i, docs)),
    });
    members.collect()
}

fn member<V: Version>(member: Member<V>, docs: &mut Docs<'_>) -> Member<V> {
    match member {
        Member::Static(m) => Member::Static(member_defn(m, docs)),
        Member::Instance(m) => Member::Instance(instance(m, docs)),
    }
}

fn instance<V: Version>(mut m: InstanceMember<V>, docs: &mut Docs<'_>) -> InstanceMember<V> {
    m.member = member_defn(m.member, docs);
    m
}

fn interface<V: Version>(mut i: InterfaceImpl<V>, docs: &mut Docs<'_>) -> InterfaceImpl<V> {
    i.members = i.members.into_iter().map(|m| instance(m, docs)).collect();
    i
}

fn member_defn<V: Version>(mut m: MemberDefn<V>, docs: &mut Docs<'_>) -> MemberDefn<V> {
    m.doc = docs.next([m.name.as_str().to_owned()]);
    m
}

/// F# parses the documented file as `file`, however the printer breaks its lines.
fn parses_as<V: Version>(file: &ImplFile<V>, choices: &[u16]) -> Result<(), String> {
    let documented = documented(file, &mut Docs::new(choices));
    for printed in [
        print_impl_file(&documented),
        print_impl_file_with_every_break(&documented),
    ] {
        for lang in [V::LANGUAGE, LanguageVersion::MAX] {
            check_printed_at(&printed, file, lang)
                .map_err(|why| format!("{why}\n--- printed ---\n{printed}--- end ---"))?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Response {
    batch_error: Option<String>,
    #[serde(default)]
    files: Vec<Checked>,
}

/// What F# says about a file.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Checked {
    diagnostics: Vec<Diagnostic>,
    uses: Vec<Use>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Diagnostic {
    severity: String,
    error_number: u32,
    message: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Use {
    name: String,
    range: Range,
    is_from_definition: bool,
    unprocessed: Option<Vec<String>>,
    elaborated: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Range {
    start: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Position {
    line: usize,
    col: usize,
}

impl Use {
    /// The name of the symbol. F# shows an operator as `( + )`, and quotes some other names.
    fn plain_name(&self) -> &str {
        let quotes = |c| matches!(c, '(' | ')' | ' ' | '`');
        self.name.trim_matches(quotes)
    }
}

fn source_file(name: &str, source: &str) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new()
        .prefix(name)
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    file.write_all(source.as_bytes()).expect("write source");
    file
}

/// Checks a file. Its project also contains [`PRELUDE`], whose names it can use.
fn checked(source: &str) -> Checked {
    let prelude = format!("[<AutoOpen>]\nmodule Prelude\n{PRELUDE}");
    let files = [
        source_file("Prelude", &prelude),
        source_file("Documented", source),
    ];
    let paths = files.each_ref().map(|file| file.path());
    let response = fcs_xml_docs(&paths, &DefaultVersion::LANGUAGE.to_string());
    let response: Response = serde_json::from_str(&response).expect("a response");
    assert_eq!(response.batch_error, None);
    let [_, file] = <[Checked; 2]>::try_from(response.files)
        .unwrap_or_else(|files| panic!("{} files", files.len()));
    file
}

/// The lines that F# should report for a comment. It keeps the space after `///`.
fn expected_lines(comment: &DocComment) -> Vec<String> {
    let lines = comment.lines().map(|line| {
        if line.is_empty() {
            String::new()
        } else {
            format!(" {line}")
        }
    });
    lines.collect()
}

/// The line of `printed` that follows each numbered comment, counting from 1.
fn lines_after_comments(printed: &str, count: usize) -> Vec<usize> {
    let lines: Vec<&str> = printed.lines().map(str::trim_start).collect();
    let after = (0..count).map(|id| {
        let is_numbered =
            |line: &&str| line.starts_with("///") && line.contains(&format!("doc {id}."));
        let numbered = lines.iter().position(is_numbered).expect("it is printed");
        let rest = lines[numbered..].iter();
        numbered + rest.take_while(|line| line.starts_with("///")).count() + 1
    });
    after.collect()
}

/// F# gives each comment to the declaration that has it in the tree, and to nothing else. This is
/// the first definition of the right name after the comment.
fn documents_its_declarations<V: Version>(
    file: &ImplFile<V>,
    choices: &[u16],
) -> Result<usize, String> {
    let mut docs = Docs::new(choices);
    let file = documented(file, &mut docs);
    let Docs { added, .. } = docs;
    for printed in [
        print_impl_file(&file),
        print_impl_file_with_every_break(&file),
    ] {
        let failed = |why: String| Err(format!("{why}\n--- printed ---\n{printed}--- end ---"));
        let answer = checked(&printed);
        let is_wrong = |d: &&Diagnostic| d.severity == "Error" || d.error_number == 3520;
        if let Some(d) = answer.diagnostics.iter().find(is_wrong) {
            return failed(format!("FS{:04}: {}", d.error_number, d.message));
        }
        let after = lines_after_comments(&printed, added.len());
        let first_after = |id: usize, name: &str| {
            let definitions = answer.uses.iter().filter(|u| u.is_from_definition);
            let named = definitions.filter(|u| u.plain_name() == name);
            let starts = named.map(|u| u.range.start);
            starts.filter(|start| start.line >= after[id]).min()
        };
        // The first definition of each name that has each comment. There can be others, since F#
        // counts `type T with` as a definition of `T`.
        let mut found: BTreeMap<usize, BTreeMap<String, Position>> = BTreeMap::new();
        for u in &answer.uses {
            let lines = u.unprocessed.clone().unwrap_or_default();
            let name = u.plain_name();
            // F# makes up a value called `doval@<line>` for `let rec _ = …`.
            let is_generated = name.starts_with("doval@");
            if !u.is_from_definition || lines.is_empty() || is_generated {
                continue;
            }
            let id = lines.iter().find_map(|line| {
                let (_, rest) = line.split_once("doc ")?;
                rest.split_once('.')?.0.parse::<usize>().ok()
            });
            let Some(id) = id else {
                return failed(format!("no number in {u:?}"));
            };
            if lines != expected_lines(&added[id].comment) {
                return failed(format!("{u:?} should have {:?}", added[id].comment));
            }
            let start = u.range.start;
            let first = found.entry(id).or_default().entry(name.to_owned());
            first
                .and_modify(|first| *first = start.min(*first))
                .or_insert(start);
        }
        for (id, Added { comment, names }) in added.iter().enumerate() {
            let found = found.remove(&id).unwrap_or_default();
            let expected = names.iter().map(|name| {
                let first = first_after(id, name);
                (name.clone(), first.expect("F# reports each declaration"))
            });
            let expected: BTreeMap<String, Position> = expected.collect();
            if found != expected {
                return failed(format!("{comment:?} is on {found:?}, not {expected:?}"));
            }
        }
    }
    Ok(added.len())
}

fn choices() -> impl Strategy<Value = Vec<u16>> {
    prop::collection::vec(any::<u16>(), 1..40)
}

fn parses<V: Version>(file: &ImplFile<V>, choices: &[u16]) -> Result<(), TestCaseError> {
    on_deep_stack(|| parses_as(file, choices)).map_err(TestCaseError::fail)
}

proptest! {
    #![proptest_config(config(24))]

    #[test]
    fn comments_do_not_change_a_file_at_4_6(
        file in generate::impl_file::<V4_6>(), choices in choices()
    ) {
        parses(&file, &choices)?;
    }

    #[test]
    fn comments_do_not_change_a_file_at_8_0(
        file in generate::impl_file::<V8_0>(), choices in choices()
    ) {
        parses(&file, &choices)?;
    }

    #[test]
    fn comments_do_not_change_a_file_at_11_0(
        file in generate::impl_file::<V11_0>(), choices in choices()
    ) {
        parses(&file, &choices)?;
    }

    #[test]
    fn comments_do_not_change_a_file_at_preview(
        file in generate::impl_file::<Preview>(), choices in choices()
    ) {
        parses(&file, &choices)?;
    }

    #[test]
    fn comments_document_the_declarations_of_a_generated_file(
        file in typed::impl_file::<DefaultVersion>(), choices in choices()
    ) {
        let checked = on_deep_stack(|| documents_its_declarations(&file, &choices));
        checked.map_err(TestCaseError::fail)?;
    }
}

/// Every kind of declaration that can have a comment, each with and without attributes where it
/// can have them.
const DECLARATIONS: &str = "
[<AutoOpen>]
module A.B

let value = 1
[<System.Obsolete>]
let annotated = 2
let f x = x
let (+.) a b = a + b
let (|Even|_|) x = if x = 0 then Some () else None
let (p, q) = (1, 2)
let _ = 3
let rec _ = 4
let rec r1 x = r2 x
and [<System.CLSCompliant(true)>] r2 x = r1 x

module N =
  let inner = 1
[<RequireQualifiedAccess>]
module rec O =
  type T = { X : int }
  let y = 1

type I =
  abstract Go : int -> int
  [<System.CLSCompliant(true)>]
  abstract Property : int
type R =
  { First : int
    [<System.CLSCompliant(true)>]
    mutable Second : string
    Third : int }
  with
    static member Static (a : int) = a
    [<System.CLSCompliant(true)>]
    static member StaticProperty = 1
    member this.Instance () = 1
    [<System.CLSCompliant(true)>]
    member _.InstanceProperty = 1
    interface I with
      member _.Go x = x
      member _.Property = 1
    end
  end
[<NoEquality; NoComparison>]
type U =
  | None'
  | One of int
  | Two of a : int * b : string
  with
    member _.M = 1
  end
and V = | Only
type Abbreviation = int
exception E of int
exception Empty
type R with
  static member Extra = 1
  member this.More = 2

let object =
  { new I with
      member _.Go x = x
      member _.Property = 1 }
";

/// Checks [`DECLARATIONS`] with a comment on every declaration, and then with some of them missing.
/// A record field or union case is printed differently if another one has a comment.
#[test]
fn comments_document_every_kind_of_declaration() {
    let record = super::fcs_record_at(DECLARATIONS, DefaultVersion::LANGUAGE);
    let file = lower::lower_file_strict::<DefaultVersion>(&normalise_fcs_dump(&record));
    let file = file.expect("the tree has every declaration");
    let all = documents_its_declarations(&file, &[2, 1, 3]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(all, 45);
    parses_as(&file, &[2, 1, 3]).unwrap_or_else(|e| panic!("{e}"));
    for (gap, offset) in [(2, 0), (2, 1), (3, 0), (3, 1), (3, 2)] {
        let choices: Vec<u16> = (0..gap).map(|i| u16::from(i == offset)).collect();
        documents_its_declarations(&file, &choices).unwrap_or_else(|e| panic!("{e}"));
        parses_as(&file, &choices).unwrap_or_else(|e| panic!("{e}"));
    }
}

/// The checks above depend on F# reporting FS3520, both when it only parses a file and when it
/// type-checks it.
#[test]
fn a_comment_on_nothing_is_reported() {
    let source = "module M\nlet x =\n  /// nothing\n  1\n";
    let answer = checked(source);
    assert!(
        answer.diagnostics.iter().any(|d| d.error_number == 3520),
        "{:?}",
        answer.diagnostics
    );
    let record = super::fcs_record_at(source, DefaultVersion::LANGUAGE);
    assert!(!super::fcs_all_diagnostics(&record, source).is_empty());
}

/// The allowed characters are those of XML 1.0, except for a carriage return. F# reads each of them
/// back from a comment.
#[test]
fn every_allowed_character_is_read_back() {
    // The definition of `Char` in https://www.w3.org/TR/xml/#charsets.
    let is_xml = |c: char| matches!(u32::from(c), 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF);
    let mut text = String::from("start");
    for c in '\0'..=char::MAX {
        let taken = DocText::new(&format!("a{c}b"));
        if is_xml(c) && c != '\r' {
            assert!(taken.is_ok(), "{c:?}");
            // F# reads all of the characters outside the basic plane in the same way.
            if c <= '\u{FFFF}' || u32::from(c) % 0x10000 == 0 {
                text += &format!("\n{c}a{c}b{c}");
            }
        } else {
            assert_eq!(taken, Err(DocError::Character(c)));
        }
    }
    let comment = DocComment::Text(DocText::new(&text).expect("allowed characters"));
    let source = "let x = 1\n";
    let record = super::fcs_record_at(source, DefaultVersion::LANGUAGE);
    let file = lower::lower_file_strict::<DefaultVersion>(&normalise_fcs_dump(&record));
    let Ok(ImplFile::AnonModule(decls)) = file else {
        panic!("one declaration");
    };
    let Ok([ModuleDecl::Let(bindings)]) = <[_; 1]>::try_from(decls.into_decls()) else {
        panic!("one binding");
    };
    let LetBindings::NonRec(b) = bindings.into_bindings() else {
        panic!("it is not recursive");
    };
    let b = LetBindings::NonRec(Box::new(b.with_doc(Some(comment.clone()))));
    let decl = ModuleDecl::Let(ModuleBindings::new(b).expect("a module's binding"));
    let printed = print_impl_file(&ImplFile::AnonModule(super::one_list(vec![decl])));
    let answer = checked(&printed);
    let found = answer.uses.iter().find(|u| u.name == "x").expect("a use");
    let wanted = expected_lines(&comment);
    assert!(wanted.len() > 60_000);
    assert!(found.unprocessed.as_deref() == Some(&wanted), "changed");
}

/// Checks which texts F# reads as XML, for every short text of a few characters.
#[test]
fn text_and_xml_are_told_apart_as_f_sharp_does() {
    let mut texts = vec![String::new()];
    let mut last = 0;
    for _ in 0..5 {
        let longer = texts[last..]
            .iter()
            .flat_map(|text| [' ', '\t', '\n', '<', 'a'].map(|c| format!("{text}{c}")));
        let longer: Vec<String> = longer.collect();
        last = texts.len();
        texts.extend(longer);
    }
    // Write the comments without using the printer, which can't write a blank one.
    let mut source = String::from("module M\n");
    for (i, text) in texts.iter().enumerate() {
        for line in text.split('\n') {
            source += &format!("/// {line}\n");
        }
        source += &format!("let x{i} = 1\n");
    }
    let answer = checked(&source);
    let uses: BTreeMap<&str, &Use> = answer.uses.iter().map(|u| (&*u.name, u)).collect();
    let mut counts = [0; 3];
    for (i, text) in texts.iter().enumerate() {
        let elaborated = uses[&*format!("x{i}")]
            .elaborated
            .clone()
            .unwrap_or_default();
        let (is_text, is_xml) = (DocText::new(text), DocXml::new(text));
        let blank = text.chars().all(char::is_whitespace);
        if blank {
            assert_eq!(is_text, Err(DocError::Blank), "{text:?}");
            assert_eq!(is_xml, Err(DocError::Blank), "{text:?}");
        } else if elaborated[0] == "<summary>" {
            assert!(is_text.is_ok(), "{text:?}");
            assert_eq!(is_xml, Err(DocError::ReadAsText), "{text:?}");
        } else {
            assert_eq!(is_text, Err(DocError::ReadAsXml), "{text:?}");
            assert!(is_xml.is_ok(), "{text:?}");
        }
        counts[if blank {
            0
        } else {
            1 + usize::from(is_xml.is_ok())
        }] += 1;
    }
    assert!(counts.iter().all(|n| *n > 100), "{counts:?}");
}
