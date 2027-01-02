//! Checks that a doc comment documents the declaration it is on, and changes nothing else.
//!
//! [`documented`] adds a numbered doc comment to the declarations of a file. F# must parse the
//! result as the file without them, and its syntax tree must have each comment on the declaration
//! that we gave it to. If the file also type-checks, then F# must give each comment to the symbols
//! that the declaration defines, and must not report a doc comment that isn't on a declaration
//! (FS3520).
//!
//! [`read`] goes the other way: it takes the comments from F#'s syntax tree and puts them on the
//! tree of the same file. The corpus round trip ([`super::corpus`]) uses it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_print::doc::{DocComment, DocError, DocText, DocXml};
use borzoi_print::names::ValueName;
use borzoi_print::tree::{
    BindingHead, ExceptionDefn, Expr, FileContents, ImplFile, InstanceMember, InterfaceImpl,
    LetBindings, Member, MemberDefn, ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls,
    Namespace, RecDecls, Sections, TypeDefn, TypeExtension, TypeMember, TypeRepr, UnionCase,
    UnionField,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::{DefaultVersion, LanguageVersion, Preview, V4_6, V8_0, V11_0, Version};
use borzoi_print::{print_impl_file, print_impl_file_with_every_break};
use proptest::prelude::*;
use serde::Deserialize;
use serde_json::Value as Json;

use super::check::PRELUDE;
use super::generated::config;
use super::local_docs;
use super::lower::Fate;
use super::{check_printed_at, generate, lower, typed};
use crate::common::fcs_record::{on_deep_stack, read_fcs_record};
use crate::common::fcs_xml_docs;
use crate::common::normalised_ast::docs::{compare_docs, our_docs};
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

/// The declarations that [`documented`] has reached so far, in the order that they are printed.
struct Docs<'a> {
    /// Decides whether each declaration gets a comment, and what the comment says. After the last
    /// one, start again from the first.
    choices: &'a [u16],
    declarations: Vec<Declaration>,
}

struct Declaration {
    /// The text of its comment, if it has one. The text contains the declaration's index here.
    comment: Option<String>,
    /// The names that F# should report with this comment ([`Give`]).
    names: BTreeSet<String>,
}

impl Declaration {
    /// The lines of the comment as F# should report them.
    fn lines(&self) -> Vec<String> {
        self.comment.as_deref().map_or(Vec::new(), expected_lines)
    }
}

impl<'a> Docs<'a> {
    fn new(choices: &'a [u16]) -> Self {
        Docs {
            choices,
            declarations: Vec::new(),
        }
    }

    /// The comment for the next declaration, if it gets one.
    fn next(&mut self, names: Vec<String>) -> Option<DocComment> {
        let id = self.declarations.len();
        let choice = usize::from(self.choices[id % self.choices.len()]);
        let text = (!choice.is_multiple_of(4)).then(|| {
            let line = |n: usize| (n > 0).then(|| LINES[n % LINES.len()].to_owned());
            let numbered = if choice % 4 == 1 {
                format!("<summary>doc {id}.</summary>")
            } else {
                format!("doc {id}.")
            };
            let lines = [line(choice / 4 % 32), Some(numbered), line(choice / 128)];
            lines.into_iter().flatten().collect::<Vec<_>>().join("\n")
        });
        self.declarations.push(Declaration {
            comment: text.clone(),
            names: names.into_iter().collect(),
        });
        text.map(|text| match DocText::new(&text) {
            Ok(text) => DocComment::Text(text),
            Err(DocError::ReadAsXml) => DocComment::Xml(DocXml::new(&text).expect("read as XML")),
            Err(why) => panic!("{text:?}: {why:?}"),
        })
    }
}

/// Gives the comment for the next declaration, if it gets one. The argument is the names that F#
/// reports for the declaration. There are none for `let _ = …`, for a member of an object
/// expression, or for a `use` in a computation expression or a list, so F# can't document those.
type Give<'a> = dyn FnMut(Vec<String>) -> Option<DocComment> + 'a;

/// `file` with the doc comments that `docs` gives to its declarations, and then those that it gives
/// to each `let` and `use` in an expression ([`local_docs`]). The declarations include the members
/// of an object expression if it is the whole value of a module's `let`, but no others. In a file
/// that is nested very deeply, nothing in an expression gets a comment.
fn documented<V: Version>(file: &ImplFile<V>, docs: &mut Give<'_>) -> ImplFile<V> {
    let contents = match file.contents.clone() {
        FileContents::AnonModule(d) => FileContents::AnonModule(decls(d, docs)),
        FileContents::NamedModule(mut m) => {
            let name = m.name.0.as_slice().last().unwrap().as_str().to_owned();
            m.doc = docs(vec![name]);
            m.body = body(m.body, docs);
            FileContents::NamedModule(m)
        }
        FileContents::Namespaces(sections) => {
            let sections = sections.into_vec().into_iter().map(|section| {
                let body = body(section.body().clone(), docs);
                Namespace::new(section.name().clone(), body).expect("the same declarations")
            });
            let sections = Vec1::from_vec(sections.collect()).expect("as many sections");
            FileContents::Namespaces(Sections::new(sections).expect("the same sections"))
        }
    };
    let file = ImplFile {
        nowarn: file.nowarn.clone(),
        contents,
    };
    local_docs::documented(&file, docs).unwrap_or(file)
}

fn body<V: Version>(body: ModuleBody<V>, docs: &mut Give<'_>) -> ModuleBody<V> {
    match body {
        ModuleBody::NonRec(d) => ModuleBody::NonRec(decls(d, docs)),
        ModuleBody::Rec(d) => {
            let decls = decls(d.into_decls(), docs);
            ModuleBody::Rec(RecDecls::new(decls).expect("the same declarations"))
        }
    }
}

fn decls<V: Version>(decls: ModuleDecls<V>, docs: &mut Give<'_>) -> ModuleDecls<V> {
    let decls = decls.into_decls().into_iter().map(|decl| match decl {
        ModuleDecl::Let(bindings) => {
            let bindings = match bindings.into_bindings() {
                LetBindings::NonRec(b) => LetBindings::NonRec(Box::new(binding(*b, docs))),
                LetBindings::Rec(bs) => LetBindings::Rec(each(bs, |b| binding(b, docs))),
            };
            ModuleDecl::Let(ModuleBindings::new(bindings).expect("the same bindings"))
        }
        ModuleDecl::NestedModule(mut m) => {
            m.doc = docs(vec![m.name.as_str().to_owned()]);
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
            let doc = docs(vec![e.name().as_str().to_owned()]);
            let same = ExceptionDefn::new(e.name().clone(), fields(e.fields(), docs));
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
    docs: &mut Give<'_>,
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
    let doc = docs(names);
    let value = match b.body() {
        Expr::Object(object) => {
            // F# doesn't report these members.
            let object = interface((**object).clone(), &mut |_| docs(Vec::new()));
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

fn type_defn<V: Version>(t: TypeDefn<V>, docs: &mut Give<'_>) -> TypeDefn<V> {
    let doc = docs(vec![t.name().as_str().to_owned()]);
    let repr = match t.repr().clone() {
        TypeRepr::Abbrev(ty) => TypeRepr::Abbrev(ty),
        TypeRepr::Record { fields, members } => TypeRepr::Record {
            fields: each(fields, |mut f| {
                f.doc = docs(vec![f.name.as_str().to_owned()]);
                f
            }),
            members: type_members(members, docs),
        },
        TypeRepr::Union { cases, members } => TypeRepr::Union {
            cases: each(cases, |case| {
                let doc = docs(vec![case.name().as_str().to_owned()]);
                let same = UnionCase::new(case.name().clone(), fields(case.fields(), docs));
                same.expect("the same case").with_doc(doc)
            }),
            members: type_members(members, docs),
        },
        TypeRepr::Slots(slots) => TypeRepr::Slots(each(slots, |mut slot| {
            slot.doc = docs(vec![slot.name.as_str().to_owned()]);
            slot
        })),
    };
    let (attributes, typars) = (t.attributes().to_vec(), t.typars().to_vec());
    let same = TypeDefn::new(attributes, t.access(), t.name().clone(), typars, repr);
    same.expect("the same type").with_doc(doc)
}

fn fields(fields: &[UnionField], docs: &mut Give<'_>) -> Vec<UnionField> {
    let fields = fields.iter().cloned().map(|mut f| {
        f.doc = docs(f.name.iter().map(|name| name.as_str().to_owned()).collect());
        f
    });
    fields.collect()
}

fn type_members<V: Version>(
    members: Vec<TypeMember<V>>,
    docs: &mut Give<'_>,
) -> Vec<TypeMember<V>> {
    let members = members.into_iter().map(|m| match m {
        TypeMember::Member(m) => TypeMember::Member(member(m, docs)),
        TypeMember::Interface(i) => TypeMember::Interface(interface(i, docs)),
    });
    members.collect()
}

fn member<V: Version>(member: Member<V>, docs: &mut Give<'_>) -> Member<V> {
    match member {
        Member::Static(m) => Member::Static(member_defn(m, docs)),
        Member::Instance(m) => Member::Instance(instance(m, docs)),
    }
}

fn instance<V: Version>(mut m: InstanceMember<V>, docs: &mut Give<'_>) -> InstanceMember<V> {
    m.member = member_defn(m.member, docs);
    m
}

fn interface<V: Version>(mut i: InterfaceImpl<V>, docs: &mut Give<'_>) -> InterfaceImpl<V> {
    i.members = i.members.into_iter().map(|m| instance(m, docs)).collect();
    i
}

fn member_defn<V: Version>(mut m: MemberDefn<V>, docs: &mut Give<'_>) -> MemberDefn<V> {
    m.doc = docs(vec![m.name.as_str().to_owned()]);
    m
}

/// F# parses the documented file as `file`, with each comment on its own declaration. This doesn't
/// depend on how the printer breaks lines. Our own tree of it answers with the text that each
/// comment was made from, so a generator that copies a comment gets the same one.
fn parses_as<V: Version>(file: &ImplFile<V>, choices: &[u16]) -> Result<(), String> {
    let mut docs = Docs::new(choices);
    let documented = documented(file, &mut |names| docs.next(names));
    let wanted: Vec<Vec<String>> = docs.declarations.iter().map(Declaration::lines).collect();
    for printed in [
        print_impl_file(&documented),
        print_impl_file_with_every_break(&documented),
    ] {
        for lang in [V::LANGUAGE, LanguageVersion::MAX] {
            let failed = |why| format!("{why}\n--- printed ---\n{printed}--- end ---");
            let ours = parse_with_options(
                &printed,
                ParseOptions {
                    file_kind: FileKind::Impl,
                    symbols: &Default::default(),
                    lang,
                },
            );
            // Which declaration each is on is compared below.
            let mut texts: Vec<_> = our_docs(&ours).into_iter().map(|doc| doc.text).collect();
            let given = docs.declarations.iter().filter_map(|d| d.comment.clone());
            let mut given: Vec<_> = given.collect();
            texts.sort();
            given.sort();
            if texts != given {
                return Err(failed(format!("at {lang}, `doc` answers with other texts")));
            }
            check_printed_at(&printed, &documented, lang).map_err(|why| failed(why.to_string()))?;
            // F# reads the same declarations as `file` has, so they are in the same order.
            let json = super::fcs_record_at(&printed, lang);
            let record = read_fcs_record(&json);
            let parsed = Parsed::read(&record, None);
            let found: Vec<_> = parsed.declarations.iter().map(|d| d.lines()).collect();
            if found != wanted {
                let why = format!("at {lang}, the comments are {found:?}, not {wanted:?}");
                return Err(failed(why));
            }
            // So are ours, each on the declaration that F# has it on.
            compare_docs(&ours, &json, &printed).map_err(failed)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Position {
    line: usize,
    col: usize,
}

/// F#'s syntax tree for a file, without the declarations that were dropped from it.
#[derive(Default)]
struct Parsed<'a> {
    /// The declarations in the order that [`documented`] reaches them, and then each `let` and
    /// `use` in an expression.
    declarations: Vec<ParsedDeclaration<'a>>,
    /// How many of them aren't in an expression.
    outside_expressions: usize,
    /// Where each type extension names the type that it extends.
    extended: BTreeSet<Position>,
    /// The declarations that were dropped.
    dropped: Vec<&'a Json>,
    /// Where each `let` that is a declaration of a module has its keyword.
    of_modules: BTreeSet<Position>,
}

struct ParsedDeclaration<'a> {
    comment: &'a Json,
    names: ParsedNames,
}

impl ParsedDeclaration<'_> {
    /// The lines of its comment. This is empty if it doesn't have one.
    fn lines(&self) -> Vec<String> {
        let lines = items(&self.comment["Lines"]).iter();
        let lines = lines.map(|line| line.as_str().expect("a line").to_owned());
        lines.collect()
    }
}

/// A declaration's names, and where they are.
enum ParsedNames {
    One(String, Position),
    /// Every identifier in the pattern on the left of a `let`. Some of them may not be names that
    /// the pattern binds.
    Pattern(Vec<(String, Position)>),
}

impl ParsedNames {
    /// Whether the declaration could define `name` at `position`.
    fn defines(&self, name: &str, position: Position) -> bool {
        match self {
            ParsedNames::One(_, at) => *at == position,
            ParsedNames::Pattern(all) => all.iter().any(|(n, at)| n == name && *at == position),
        }
    }

    /// Whether the declaration could define `name`, as the tree spells it.
    fn mentions(&self, name: &str) -> bool {
        // F# has its own names for operators, such as `op_Addition`.
        let is_same = |n: &str| n == name || n.starts_with("op_");
        match self {
            ParsedNames::One(n, _) => is_same(n),
            ParsedNames::Pattern(all) => all.iter().any(|(n, _)| is_same(n)),
        }
    }
}

fn case(value: &Json) -> &str {
    value["Case"].as_str().expect("a union case")
}

fn items(value: &Json) -> &[Json] {
    value.as_array().expect("a list")
}

fn position(ident: &Json) -> Position {
    Position::deserialize(&ident["idRange"]["Start"]).expect("an identifier")
}

fn one(ident: &Json) -> ParsedNames {
    let name = ident["idText"].as_str().expect("an identifier");
    ParsedNames::One(name.to_owned(), position(ident))
}

/// The last part of a dotted name.
fn last(idents: &Json) -> &Json {
    items(idents).last().expect("a name has a part")
}

/// Whether `value` is a doc comment. The oracle writes one for each place that could have a
/// comment, and it has no lines if there isn't one.
fn is_comment(value: &serde_json::Map<String, Json>) -> bool {
    value.contains_key("IsEmpty") && value.contains_key("Lines")
}

/// Every identifier in `value`.
fn identifiers(value: &Json, out: &mut Vec<(String, Position)>) {
    match value {
        Json::Object(fields) => {
            if let Some(Json::String(text)) = fields.get("idText") {
                out.push((text.clone(), position(value)));
            }
            fields.values().for_each(|v| identifiers(v, out));
        }
        Json::Array(values) => values.iter().for_each(|v| identifiers(v, out)),
        _ => {}
    }
}

impl<'a> Parsed<'a> {
    /// Reads a file's record. `fates` says which declarations were dropped, for each module or
    /// namespace section of the file. `None` means that none were.
    fn read(record: &'a Json, fates: Option<&[Vec<Fate>]>) -> Self {
        let mut parsed = Parsed::default();
        let modules = items(&record["ParseTree"]["Fields"][0]["Fields"][4]);
        assert!(fates.is_none_or(|fates| fates.len() == modules.len()));
        for (i, module) in modules.iter().enumerate() {
            let module = &module["Fields"];
            if case(&module[2]) == "NamedModule" {
                parsed.declaration(&module[4], one(last(&module[0])));
            }
            parsed.decls(&module[3], fates.map(|fates| fates[i].as_slice()));
        }
        parsed.outside_expressions = parsed.declarations.len();
        let dropped = parsed.dropped.iter().map(|decl| std::ptr::from_ref(*decl));
        let mut locals = BTreeMap::new();
        parsed.locals(record, &dropped.collect(), &mut locals);
        for binding in locals.into_values() {
            parsed.binding(binding);
        }
        parsed
    }

    /// Adds each `let` and `use` in `value` that is in an expression to `found`, by where its keyword
    /// is. F#'s syntax tree has some parts of a file twice, such as the body of a lambda.
    /// Skips the declarations at the addresses `dropped`.
    fn locals(
        &self,
        value: &'a Json,
        dropped: &HashSet<*const Json>,
        found: &mut BTreeMap<Position, &'a Json>,
    ) {
        match value {
            Json::Object(fields) => {
                if dropped.contains(&std::ptr::from_ref(value)) {
                    return;
                }
                if fields.get("Case").and_then(Json::as_str) == Some("SynBinding") {
                    let binding = &value["Fields"];
                    if let Some(at) = let_or_use(binding)
                        && !self.of_modules.contains(&at)
                    {
                        found.insert(at, binding);
                    }
                }
                fields.values().for_each(|v| self.locals(v, dropped, found));
            }
            Json::Array(values) => values.iter().for_each(|v| self.locals(v, dropped, found)),
            _ => {}
        }
    }

    fn declaration(&mut self, comment: &'a Json, names: ParsedNames) {
        self.declarations.push(ParsedDeclaration { comment, names });
    }

    /// A `SynBinding`, which is a `let` or a member.
    fn binding(&mut self, binding: &'a Json) {
        let pattern = &binding[7];
        let names = match case(pattern) {
            "Named" => one(&pattern["Fields"][0]["Fields"][0]),
            "LongIdent" => one(last(&pattern["Fields"][0]["Fields"][0])),
            _ => {
                let mut all = Vec::new();
                identifiers(pattern, &mut all);
                ParsedNames::Pattern(all)
            }
        };
        self.declaration(&binding[5], names);
    }

    fn decls(&mut self, decls: &'a Json, fates: Option<&[Fate]>) {
        let decls = items(decls);
        assert!(fates.is_none_or(|fates| fates.len() == decls.len()));
        for (i, decl) in decls.iter().enumerate() {
            let fate = fates.map(|fates| &fates[i]);
            if fate == Some(&Fate::Dropped) {
                self.dropped.push(decl);
                continue;
            }
            let fields = &decl["Fields"];
            match case(decl) {
                "Let" => {
                    for binding in items(&fields[1]) {
                        let binding = &binding["Fields"];
                        self.of_modules.extend(let_or_use(binding));
                        self.binding(binding);
                        let mut value = &binding[9];
                        while case(value) == "Paren" {
                            value = &value["Fields"][0];
                        }
                        if case(value) == "ObjExpr" {
                            self.members(&value["Fields"][4]);
                        }
                    }
                }
                "NestedModule" => {
                    let header = &fields[0]["Fields"];
                    self.declaration(&header[4], one(header_name(header)));
                    let fates = fate.map(|fate| match fate {
                        Fate::KeptModule(fates) => fates.as_slice(),
                        other => panic!("{other:?} for a nested module"),
                    });
                    self.decls(&fields[2], fates);
                }
                "Types" => items(&fields[0]).iter().for_each(|t| self.type_defn(t)),
                "Exception" => {
                    let exception = &fields[0]["Fields"][0]["Fields"];
                    self.declaration(&exception[3], case_name(&exception[1]));
                    self.fields(&exception[1]);
                }
                "Expr" | "Open" | "ModuleAbbrev" => {}
                other => panic!("the printer writes no {other}"),
            }
        }
    }

    fn type_defn(&mut self, defn: &'a Json) {
        let fields = &defn["Fields"];
        let header = &fields[0]["Fields"];
        let name = header_name(header);
        let repr = &fields[1]["Fields"];
        if case(&fields[1]) == "ObjectModel" && case(&repr[0]) == "Augmentation" {
            self.extended.insert(position(name));
        } else {
            self.declaration(&header[4], one(name));
            match case(&fields[1]) {
                "ObjectModel" => self.members(&repr[1]),
                "Simple" => self.simple_repr(&repr[0]),
                other => panic!("the printer writes no {other}"),
            }
        }
        self.members(&fields[2]);
    }

    fn simple_repr(&mut self, repr: &'a Json) {
        let parts = &repr["Fields"][1];
        match case(repr) {
            "Record" => items(parts).iter().for_each(|field| {
                let field = &field["Fields"][0]["Fields"];
                self.declaration(&field[5], one(&field[2]["Fields"][0]));
            }),
            "Union" => items(parts).iter().for_each(|case| {
                self.declaration(&case["Fields"][3], case_name(case));
                self.fields(case);
            }),
            "TypeAbbrev" => {}
            other => panic!("the printer writes no {other}"),
        }
    }

    /// The fields of a `SynUnionCase`.
    fn fields(&mut self, case: &'a Json) {
        for field in items(&case["Fields"][2]["Fields"][0]) {
            let field = &field["Fields"];
            let names = match &field[2] {
                Json::Null => ParsedNames::Pattern(Vec::new()),
                name => one(&name["Fields"][0]),
            };
            self.declaration(&field[5], names);
        }
    }

    fn members(&mut self, members: &'a Json) {
        for member in items(members) {
            let fields = &member["Fields"];
            match case(member) {
                "Member" => self.binding(&fields[0]["Fields"]),
                // Both accessors have the name and the comment of the property.
                "GetSetMember" => {
                    let accessors = [&fields[0], &fields[1]];
                    let accessor = accessors.into_iter().find(|a| !a.is_null());
                    let accessor = &accessor.expect("an accessor")["Fields"][0];
                    self.binding(&accessor["Fields"]);
                }
                "AbstractSlot" => {
                    let slot = &fields[0]["Fields"];
                    self.declaration(&slot[7], one(&slot[1]["Fields"][0]));
                }
                "Interface" => {
                    if !fields[2].is_null() {
                        self.members(&fields[2]["Fields"][0]);
                    }
                }
                other => panic!("the printer writes no {other}"),
            }
        }
    }
}

/// The name in a `SynComponentInfo`, the header of a type or a nested module.
fn header_name(header: &Json) -> &Json {
    last(&header[3]["Fields"][0]["Fields"][0]["Fields"][0])
}

/// Where the keyword of a `SynBinding` is, if it is a `let`, a `use`, or an `and` after one. It isn't
/// for a member, or for a `let!`.
fn let_or_use(binding: &Json) -> Option<Position> {
    let keyword = &items(binding).last().expect("a binding has trivia")["LeadingKeyword"];
    let is_let = matches!(case(keyword), "Let" | "LetRec" | "And" | "Use" | "UseRec");
    is_let.then(|| Position::deserialize(&keyword["Fields"][0]["Start"]).expect("a range"))
}

/// The name of a `SynUnionCase`.
fn case_name(case: &Json) -> ParsedNames {
    one(&case["Fields"][1]["Fields"][0])
}

/// Where a comment is in the text. F#'s syntax tree has some parts of a file twice, such as the body
/// of a lambda, so this is what says whether two comments are the same one.
fn comment_range(comment: &Json) -> String {
    comment["Range"].to_string()
}

/// Adds each comment in `value` to `found`, by where it is in the text, with the last cases that it
/// is inside. `inside` is the cases that `value` is inside.
fn comments<'a>(
    value: &'a Json,
    inside: &mut Vec<&'a str>,
    found: &mut BTreeMap<String, Vec<&'a str>>,
) {
    match value {
        Json::Object(fields) if is_comment(fields) => {
            if !items(&value["Lines"]).is_empty() {
                let near = inside[inside.len().saturating_sub(3)..].to_vec();
                found.insert(comment_range(value), near);
            }
        }
        Json::Object(fields) => {
            let case = fields.get("Case").and_then(Json::as_str);
            inside.extend(case);
            fields.values().for_each(|v| comments(v, inside, found));
            if case.is_some() {
                inside.pop();
            }
        }
        Json::Array(values) => values.iter().for_each(|v| comments(v, inside, found)),
        _ => {}
    }
}

/// Why the tree has no place for a comment, from the cases that it is inside.
fn no_place(inside: &[&str]) -> &'static str {
    match inside {
        // A property with accessors in a type has a place.
        [.., "ObjExpr", "Member", "SynBinding"] | [.., "GetSetMember", "Some", "SynBinding"] => {
            "on a member of an object expression in an expression (F# ignores it)"
        }
        [.., "SynTypeDefn", "SynComponentInfo"] => "on a type extension (F# ignores it)",
        other => panic!("a doc comment somewhere unexpected, inside {other:?}"),
    }
}

/// The comment whose lines F# reads as `lines`, or why the printer can't write it. There is no
/// comment if there are no lines.
fn comment(lines: &[String]) -> Result<Option<DocComment>, &'static str> {
    if lines.is_empty() {
        return Ok(None);
    }
    let text = lines
        .iter()
        .map(|line| line.strip_prefix(' ').unwrap_or(line));
    let text = text.collect::<Vec<_>>().join("\n");
    if expected_lines(&text) != lines {
        return Err("spacing that the printer can't write");
    }
    let comment = match DocText::new(&text) {
        Ok(text) => DocComment::Text(text),
        Err(DocError::ReadAsXml) => DocComment::Xml(DocXml::new(&text).expect("read as XML")),
        Err(DocError::Blank) => return Err("only whitespace"),
        Err(DocError::Character(_)) => return Err("a character that XML can't represent"),
        Err(DocError::ReadAsText) => unreachable!("`DocText` takes text"),
    };
    Ok(Some(comment))
}

/// A file with the comments of its text.
pub struct Read<V: Version> {
    pub file: ImplFile<V>,
    /// How many declarations have a comment.
    pub kept: usize,
    /// Why each of the other comments is missing.
    pub lost: Vec<&'static str>,
}

impl<V: Version> Read<V> {
    /// `file`, whose text has no comments.
    pub fn of_none(file: ImplFile<V>) -> Self {
        let (kept, lost) = (0, Vec::new());
        Read { file, kept, lost }
    }
}

/// Puts the doc comments from F#'s parse of a text onto `file`, which was lowered from the same
/// parse and has none. `record` is F#'s parse, and `fates` is as for [`Parsed::read`]. Each comment
/// in the parse is either kept or lost, once.
///
/// # Panics
///
/// Panics if the declarations of `file` aren't those of the parse.
pub fn read<V: Version>(file: &ImplFile<V>, record: &str, fates: Option<&[Vec<Fate>]>) -> Read<V> {
    let record = read_fcs_record(record);
    let parsed = Parsed::read(&record, fates);
    let mut others = BTreeMap::new();
    comments(&record, &mut Vec::new(), &mut others);
    let mut lost = Vec::new();
    for decl in &parsed.dropped {
        let mut dropped = BTreeMap::new();
        comments(decl, &mut Vec::new(), &mut dropped);
        for range in dropped.keys() {
            others.remove(range).expect("counted once");
            lost.push("in a dropped declaration");
        }
    }
    let mut kept = 0;
    let mut declarations = parsed.declarations.iter();
    let file = documented(file, &mut |names| {
        let declaration = declarations.next().expect("the parse has each declaration");
        for name in names {
            assert!(
                declaration.names.mentions(&name),
                "{name:?} is out of order"
            );
        }
        let lines = declaration.lines();
        if !lines.is_empty() {
            let range = comment_range(declaration.comment);
            others.remove(&range).expect("counted once");
        }
        comment(&lines)
            .unwrap_or_else(|why| {
                lost.push(why);
                None
            })
            .inspect(|_| kept += 1)
    });
    let rest = declarations.as_slice();
    let in_expressions = parsed.declarations.len() - parsed.outside_expressions;
    assert!(
        rest.is_empty() || rest.len() == in_expressions,
        "the parse has more declarations"
    );
    for declaration in rest.iter().filter(|d| !d.lines().is_empty()) {
        let range = comment_range(declaration.comment);
        others.remove(&range).expect("counted once");
        lost.push("in an expression, in a file that is nested too deeply");
    }
    lost.extend(others.values().map(|inside| no_place(inside)));
    Read { file, kept, lost }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Response {
    batch_error: Option<String>,
    #[serde(default)]
    files: Vec<Checked>,
    /// Those that aren't about a place in a file. For example, FS0708 is one of these.
    #[serde(default)]
    diagnostics: Vec<Diagnostic>,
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
    /// Why the oracle couldn't read the symbol's documentation, if it couldn't.
    error: Option<String>,
    /// Whether the documentation would come from another assembly's XML file.
    from_file: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Range {
    start: Position,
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

/// Checks a file. Its project also contains [`PRELUDE`], whose names it can use. The diagnostics
/// are those of the whole project.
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
    let [prelude, mut file] = <[Checked; 2]>::try_from(response.files)
        .unwrap_or_else(|files| panic!("{} files", files.len()));
    file.diagnostics.extend(prelude.diagnostics);
    file.diagnostics.extend(response.diagnostics);
    for u in &file.uses {
        assert!(u.error.is_none() && !u.from_file, "{u:?}");
    }
    file
}

/// The lines that F# should report for a comment that says `text`. It keeps the space after `///`.
fn expected_lines(text: &str) -> Vec<String> {
    let lines = text.split('\n').map(|line| match line {
        "" => String::new(),
        line => format!(" {line}"),
    });
    lines.collect()
}

/// F# gives each comment to the symbols that its declaration defines, and to nothing else. Returns
/// how many declarations there are.
fn documents_its_symbols<V: Version>(file: &ImplFile<V>, choices: &[u16]) -> Result<usize, String> {
    let mut docs = Docs::new(choices);
    let file = documented(file, &mut |names| docs.next(names));
    let Docs { declarations, .. } = docs;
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
        let record = read_fcs_record(&super::fcs_record_at(&printed, V::LANGUAGE));
        let parsed = Parsed::read(&record, None);
        let mut found: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        for u in &answer.uses {
            let lines = u.unprocessed.clone().unwrap_or_default();
            // F# shows an operator as `( + )`, and quotes some other names.
            let name = u.name.trim_matches(|c| matches!(c, '(' | ')' | ' ' | '`'));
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
            let wanted = declarations[id].lines();
            if lines != wanted {
                return failed(format!("{u:?} should have {wanted:?}"));
            }
            // F# reports `type T with` as a definition of `T`, with the comment on `T`.
            let start = u.range.start;
            if parsed.extended.contains(&start) && declarations[id].names.contains(name) {
                continue;
            }
            if !parsed.declarations[id].names.defines(name, start) {
                return failed(format!("{u:?} is not in declaration {id}"));
            }
            found.entry(id).or_default().insert(name.to_owned());
        }
        for (id, Declaration { comment, names }) in declarations.iter().enumerate() {
            let found = found.remove(&id).unwrap_or_default();
            if let Some(comment) = comment
                && found != *names
            {
                return failed(format!("{comment:?} is on {found:?}, not {names:?}"));
            }
        }
    }
    Ok(declarations.len())
}

/// The symbols that `source` defines and F# documents, in the order of the text, with the lines that
/// it gives to each. `source` must type-check.
pub fn checked_documentation(source: &str) -> Vec<(String, Vec<String>)> {
    let answer = checked(source);
    let is_error = |d: &&Diagnostic| d.severity == "Error";
    assert!(!answer.diagnostics.iter().any(|d| is_error(&d)), "{source}");
    let definitions = answer.uses.into_iter().filter(|u| u.is_from_definition);
    let mut found: Vec<_> = definitions
        .filter_map(|u| Some((u.range.start, u.name, u.unprocessed?)))
        .filter(|(_, _, lines)| !lines.is_empty())
        .collect();
    found.sort();
    found
        .into_iter()
        .map(|(_, name, lines)| (name, lines))
        .collect()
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
        parses(&file, &choices)?;
        let checked = on_deep_stack(|| documents_its_symbols(&file, &choices));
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
    [<System.CLSCompliant(true)>]
    member _.Both with get () = 1 and set (a : int) = ()
    static member Set with set (a : int) (b : int) = ()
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

let locals a =
  let x = 1
  let mutable y = x
  let g b = b + a
  let rec h1 z = h2 z
  and h2 z = h1 z
  let (p, q) = (1, 2)
  let _ = 3
  let nested = (let inner = 1 in inner)
  List.map (fun z -> (let of_lambda = z in of_lambda)) [ x; y; g p; q; nested ]
let of_list = [ let x = 1 in yield x ]
let of_match a =
  match a with
  | 1 when (let b = a in b = 1) -> (let c = a in c)
  | _ -> if (let d = a in d = 2) then (let e = 1 in e) else 0
let of_resource = [ use s = new System.IO.MemoryStream () in yield s.Length ]
";

/// Checks [`DECLARATIONS`] with a comment on every declaration, and then with some of them missing.
/// A record field or union case is printed differently if another one has a comment.
#[test]
fn comments_document_every_kind_of_declaration() {
    let record = super::fcs_record_at(DECLARATIONS, DefaultVersion::LANGUAGE);
    let file = lower::lower_file_strict::<DefaultVersion>(&normalise_fcs_dump(&record));
    let file = file.expect("the tree has every declaration");
    let all = documents_its_symbols(&file, &[2, 1, 3]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(all, 71);
    parses_as(&file, &[2, 1, 3]).unwrap_or_else(|e| panic!("{e}"));
    for (gap, offset) in [(2, 0), (2, 1), (3, 0), (3, 1), (3, 2)] {
        let choices: Vec<u16> = (0..gap).map(|i| u16::from(i == offset)).collect();
        documents_its_symbols(&file, &choices).unwrap_or_else(|e| panic!("{e}"));
        parses_as(&file, &choices).unwrap_or_else(|e| panic!("{e}"));
    }
}

/// F# reports some errors without saying where they are. [`checked`] has to include those.
#[test]
fn an_error_without_a_location_is_reported() {
    let source = "
module M
type B () =
  [<CustomOperation(\"pick\")>]
  member this.Pick (s : obj, x : int) : obj = s
let b = B ()
let x = b { pick 1 }
";
    let answer = checked(source);
    assert!(
        answer.diagnostics.iter().any(|d| d.error_number == 708),
        "{:?}",
        answer.diagnostics
    );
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
    let Ok(FileContents::AnonModule(decls)) = file.map(|file| file.contents) else {
        panic!("one declaration");
    };
    let Ok([ModuleDecl::Let(bindings)]) = <[_; 1]>::try_from(decls.into_decls()) else {
        panic!("one binding");
    };
    let LetBindings::NonRec(b) = bindings.into_bindings() else {
        panic!("it is not recursive");
    };
    let b = LetBindings::NonRec(Box::new(b.with_doc(Some(comment))));
    let decl = ModuleDecl::Let(ModuleBindings::new(b).expect("a module's binding"));
    let printed = print_impl_file(&ImplFile::from(FileContents::AnonModule(super::one_list(
        vec![decl],
    ))));
    let answer = checked(&printed);
    let found = answer.uses.iter().find(|u| u.name == "x").expect("a use");
    let wanted = expected_lines(&text);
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
