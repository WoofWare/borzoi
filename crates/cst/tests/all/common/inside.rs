//! What a file's declarations hold, on both sides: members, the members of object
//! expressions, and what follows an `and`.
//!
//! [`super::recovery`] compares declarations by where they start and what kind they
//! are, so one that is kept without half of what it holds would show no difference.
//! Here each thing inside one is an [`Item`] with a start, a kind and a holder of
//! its own. Both sides are read from the raw trees, FCS's dump and our syntax
//! nodes, and no normaliser is asked: a construct that one does not model hides
//! nothing.

use std::collections::BTreeSet;
use std::ops::Range;

use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::{
    AstNode, Binding, ExceptionDefnDecl, LetDecl, MemberDefn, ObjExpr, SyntaxKind, SyntaxNode,
    TypeDefn, TypeDefnRepr, TypeDefnsDecl,
};
use serde_json::Value;

use super::LineIndex;
use super::normalised_ast::fcs_component_info_idents;
use super::range_audit::{fcs_byte_range, node_source_range};

/// One thing inside a declaration.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Item {
    /// Where it starts.
    pub start: usize,
    /// `member`, `object member`, `type after and` or `binding after and`.
    pub what: &'static str,
    /// The `SynMemberDefn` case of a member; empty for what has one kind only.
    pub kind: &'static str,
    /// Where the type, exception, object expression, interface block or `let` that
    /// holds it starts.
    pub holder: usize,
}

impl std::fmt::Display for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.what)?;
        if !self.kind.is_empty() {
            write!(f, " {}", self.kind)?;
        }
        write!(f, "@{}", self.start)
    }
}

/// The two kinds of member, by what holds them.
const MEMBER: &str = "member";
const OBJECT_MEMBER: &str = "object member";

/// Everything inside the declarations of our tree.
pub fn our_items(parse: &Parse) -> BTreeSet<Item> {
    let mut out = BTreeSet::new();
    for node in parse.root.descendants() {
        let holder = match TypeDefn::cast(node.clone()) {
            Some(defn) => our_type_start(&defn),
            None => start_of(&node),
        };
        if let Some(types) = TypeDefnsDecl::cast(node.clone()) {
            for defn in types.defns().skip(1) {
                add(
                    &mut out,
                    "type after and",
                    "",
                    our_type_start(&defn),
                    holder,
                );
            }
        } else if let Some(defn) = TypeDefn::cast(node.clone()) {
            if defn.implicit_ctor().is_some() {
                add(&mut out, MEMBER, "ImplicitCtor", holder, holder);
            }
            if let Some(TypeDefnRepr::ObjectModel(model)) = defn.repr() {
                our_members(&mut out, MEMBER, model.members(), holder);
            }
            our_members(&mut out, MEMBER, defn.members(), holder);
        } else if let Some(defn) = ExceptionDefnDecl::cast(node.clone()) {
            our_members(&mut out, MEMBER, defn.members(), holder);
        } else if let Some(decl) = LetDecl::cast(node.clone()) {
            our_bindings_after_and(&mut out, decl.bindings(), holder);
        } else if let Some(object) = ObjExpr::cast(node.clone()) {
            for binding in object.bindings() {
                add(
                    &mut out,
                    OBJECT_MEMBER,
                    "Binding",
                    our_binding_start(&binding),
                    holder,
                );
            }
            our_members(&mut out, OBJECT_MEMBER, object.members(), holder);
            our_members(&mut out, OBJECT_MEMBER, object.extra_impls(), holder);
        }
    }
    out
}

fn add(
    out: &mut BTreeSet<Item>,
    what: &'static str,
    kind: &'static str,
    start: usize,
    holder: usize,
) {
    out.insert(Item {
        start,
        what,
        kind,
        holder,
    });
}

/// `members`, and what an interface block or a class's `let` among them holds.
fn our_members(
    out: &mut BTreeSet<Item>,
    what: &'static str,
    members: impl Iterator<Item = MemberDefn>,
    holder: usize,
) {
    for member in members {
        // An interface block starts at its type: FCS starts it at the attributes that
        // it may not have.
        let interface_type = match &member {
            MemberDefn::Interface(interface) => interface.interface_type(),
            _ => None,
        };
        let start =
            interface_type.map_or_else(|| start_of(member.syntax()), |ty| start_of(ty.syntax()));
        // FCS has a `do` in a class as a `LetBindings` too.
        let kind = match &member {
            MemberDefn::AbstractSlot(_) => "AbstractSlot",
            MemberDefn::AutoProperty(_) => "AutoProperty",
            MemberDefn::Do(_) | MemberDefn::LetBindings(_) => "LetBindings",
            MemberDefn::GetSetMember(_) => "GetSetMember",
            MemberDefn::Inherit(_) => "Inherit",
            MemberDefn::Interface(_) => "Interface",
            MemberDefn::Member(_) => "Member",
            MemberDefn::MemberSig(_) => "MemberSig",
            MemberDefn::ValField(_) => "ValField",
        };
        add(out, what, kind, start, holder);
        match member {
            MemberDefn::Interface(interface) => our_members(out, what, interface.members(), start),
            MemberDefn::LetBindings(bindings) => {
                our_bindings_after_and(out, bindings.bindings(), start);
            }
            _ => {}
        }
    }
}

fn our_bindings_after_and(
    out: &mut BTreeSet<Item>,
    bindings: impl Iterator<Item = Binding>,
    holder: usize,
) {
    for binding in bindings.skip(1) {
        add(
            out,
            "binding after and",
            "",
            our_binding_start(&binding),
            holder,
        );
    }
}

/// Where a type starts: at its name, or with no name at the first token after its
/// `type` or `and`. FCS starts one after its attributes or its type parameters or at
/// them, by its form.
fn our_type_start(defn: &TypeDefn) -> usize {
    if let Some(name) = defn.long_id().and_then(|path| path.idents().last()) {
        return usize::from(name.text_range().start());
    }
    let mut tokens = defn
        .syntax()
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia() && !t.text_range().is_empty())
        .skip_while(|t| matches!(t.kind(), SyntaxKind::TYPE_TOK | SyntaxKind::AND_TOK));
    tokens.next().map_or_else(
        || start_of(defn.syntax()),
        |t| usize::from(t.text_range().start()),
    )
}

/// Where a binding starts: at its pattern. FCS starts one there or at a modifier
/// before it, by its form.
fn our_binding_start(binding: &Binding) -> usize {
    start_of(
        binding
            .pat()
            .as_ref()
            .map_or(binding.syntax(), |pat| pat.syntax()),
    )
}

/// The first token of `node` that is no comment.
fn start_of(node: &SyntaxNode) -> usize {
    node_source_range(node).start
}

/// Everything inside the declarations of an FCS dump of `source`.
pub fn fcs_items(json: &str, source: &str) -> BTreeSet<Item> {
    let mut reader = Reader {
        source,
        lines: LineIndex::new(source),
        out: BTreeSet::new(),
    };
    reader.walk(&super::fcs_record::read_fcs_record(json)["ParseTree"]);
    reader.out
}

struct Reader<'a> {
    source: &'a str,
    lines: LineIndex<'a>,
    out: BTreeSet<Item>,
}

impl Reader<'_> {
    /// The first token of `range`, which starts at a doc comment where there is one.
    fn start(&self, range: &Value) -> usize {
        let Range { mut start, .. } = fcs_byte_range(range, &self.lines);
        while self.source[start..].starts_with("//") {
            let comment = self.source[start..].find('\n');
            let rest = &self.source[start + comment.unwrap_or(0)..];
            let code = rest.trim_start();
            if comment.is_none() || code.is_empty() {
                break;
            }
            start = self.source.len() - code.len();
        }
        start
    }

    /// The first start of any range in `value`, a `SynType` or a `SynPat`, whose cases
    /// have theirs in different fields.
    fn first_start_in(&self, value: &Value) -> Option<usize> {
        match value {
            Value::Array(items) => items.iter().filter_map(|v| self.first_start_in(v)).min(),
            Value::Object(object) if object.contains_key("Start") => {
                let placed = value["Start"]["Line"].as_u64().is_some_and(|line| line > 0);
                placed.then(|| self.start(value))
            }
            Value::Object(object) => object.values().filter_map(|v| self.first_start_in(v)).min(),
            _ => None,
        }
    }

    /// [`our_binding_start`] of the fields of a `SynBinding(accessibility, kind,
    /// isInline, isMutable, attributes, xmlDoc, valData, headPat, returnInfo, expr,
    /// range, …)`.
    fn binding_start(&self, f: &Value) -> usize {
        self.first_start_in(&f[7])
            .unwrap_or_else(|| self.start(&f[10]))
    }

    /// [`our_type_start`] of a `SynTypeDefn`'s fields, whose first is a
    /// `SynComponentInfo(attributes, typeParams, constraints, synType, …)`.
    fn type_start(&self, f: &[Value]) -> usize {
        match list(fcs_component_info_idents(&f[0]["Fields"][3])).last() {
            Some(name) => self.start(&name["idRange"]),
            None => self.start(&f[4]),
        }
    }

    fn walk(&mut self, value: &Value) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| self.walk(item)),
            Value::Object(object) => {
                if let (Some(case), Some(fields)) =
                    (value["Case"].as_str(), value["Fields"].as_array())
                {
                    self.case(case, fields);
                }
                object.values().for_each(|field| self.walk(field));
            }
            _ => {}
        }
    }

    /// The things that one union case holds itself; what they hold in turn has
    /// cases of its own, but for the members of an interface block.
    fn case(&mut self, case: &str, f: &[Value]) {
        match case {
            // `SynModuleDecl.Types(typeDefns, range)`
            "Types" => {
                let holder = self.start(&f[1]);
                for defn in list(&f[0]).iter().skip(1) {
                    let start = self.type_start(list(&defn["Fields"]));
                    add(&mut self.out, "type after and", "", start, holder);
                }
            }
            // `SynTypeDefn(typeInfo, typeRepr, members, implicitConstructor, range,
            // trivia)`, its representation maybe an `ObjectModel(kind, members,
            // range)`. A delegate's one member is not in the source.
            "SynTypeDefn" => {
                let holder = self.type_start(f);
                if f[1]["Case"] == "ObjectModel" && f[1]["Fields"][0]["Case"] != "Delegate" {
                    self.members(MEMBER, &f[1]["Fields"][1], holder);
                }
                self.members(MEMBER, &f[2], holder);
                if f[3]["Case"] == "Some" {
                    self.members(MEMBER, &f[3]["Fields"], holder);
                }
            }
            // `SynExceptionDefn(exnRepr, withKeyword, members, range)`
            "SynExceptionDefn" => {
                let holder = self.start(&f[3]);
                self.members(MEMBER, &f[2], holder);
            }
            // `SynModuleDecl.Let(isRecursive, bindings, range, trivia)`; a leading
            // keyword is a `Let` as well.
            "Let" if f.len() > 2 => {
                let holder = self.start(&f[2]);
                self.bindings_after_and(&f[1], holder);
            }
            // `SynExpr.ObjExpr(objType, argOptions, withKeyword, bindings, members,
            // extraImpls, newExprRange, range)`, with
            // `SynInterfaceImpl(interfaceTy, withKeyword, bindings, members, range)`
            "ObjExpr" => {
                let holder = self.start(&f[7]);
                self.object_bindings(&f[3], holder);
                self.members(OBJECT_MEMBER, &f[4], holder);
                for one in list(&f[5]) {
                    let one = list(&one["Fields"]);
                    let start = self
                        .first_start_in(&one[0])
                        .unwrap_or_else(|| self.start(&one[4]));
                    add(&mut self.out, OBJECT_MEMBER, "Interface", start, holder);
                    self.object_bindings(&one[2], start);
                    self.members(OBJECT_MEMBER, &one[3], start);
                }
            }
            _ => {}
        }
    }

    fn members(&mut self, what: &'static str, members: &Value, holder: usize) {
        for member in list(members) {
            let f = list(&member["Fields"]);
            let (kind, range) = match member["Case"].as_str().expect("a SynMemberDefn case") {
                "Open" => ("Open", 1),
                "Member" => ("Member", 1),
                "GetSetMember" => ("GetSetMember", 2),
                "ImplicitCtor" => ("ImplicitCtor", 5),
                "ImplicitInherit" => ("Inherit", 3),
                "LetBindings" => ("LetBindings", 3),
                "AbstractSlot" => ("AbstractSlot", 2),
                "Interface" => ("Interface", 3),
                "Inherit" => ("Inherit", 2),
                "ValField" => ("ValField", 1),
                "NestedType" => ("NestedType", 2),
                "AutoProperty" => ("AutoProperty", 10),
                other => panic!("unknown SynMemberDefn case {other:?}"),
            };
            // FCS starts a constructor at its type's name, or its access or
            // attributes.
            let start = match kind {
                "ImplicitCtor" => holder,
                "Interface" => self
                    .first_start_in(&f[0])
                    .unwrap_or_else(|| self.start(&f[range])),
                _ => self.start(&f[range]),
            };
            add(&mut self.out, what, kind, start, holder);
            match kind {
                // `Interface(interfaceType, withKeyword, members, range)`
                "Interface" if f[2]["Case"] == "Some" => {
                    self.members(what, &f[2]["Fields"][0], start);
                }
                // `LetBindings(bindings, isStatic, isRecursive, range, trivia)`
                "LetBindings" => self.bindings_after_and(&f[0], start),
                _ => {}
            }
        }
    }

    fn object_bindings(&mut self, bindings: &Value, holder: usize) {
        for binding in list(bindings) {
            let start = self.binding_start(&binding["Fields"]);
            add(&mut self.out, OBJECT_MEMBER, "Binding", start, holder);
        }
    }

    fn bindings_after_and(&mut self, bindings: &Value, holder: usize) {
        for binding in list(bindings).iter().skip(1) {
            let start = self.binding_start(&binding["Fields"]);
            add(&mut self.out, "binding after and", "", start, holder);
        }
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// What is inside each kind of declaration that can hold something, alike on both
/// sides.
#[test]
fn what_is_inside_a_declaration_is_found() {
    let cases: &[(&str, &[&str])] = &[
        (
            "type T() =\n    member _.M = 1\n    /// Doc.\n    [<A>] member _.N = 2\n",
            &[
                "member ImplicitCtor `T`",
                "member Member `member _.M`",
                "member Member `[<A>] member _.N`",
            ],
        ),
        (
            "type T = { X: int } with member _.M = 1\n",
            &["member Member `member _.M`"],
        ),
        (
            "type T() =\n    interface I with\n        member _.M = 1\n",
            &[
                "member ImplicitCtor `T`",
                "member Interface `I`",
                "member Member `member _.M`",
            ],
        ),
        (
            "exception E with\n    member _.M = 1\n",
            &["member Member `member _.M`"],
        ),
        (
            "module A =\n    exception E with\n        member _.M = 1\n",
            &["member Member `member _.M`"],
        ),
        (
            "type T = int\nand [<A>] U = int\nand 'a V = 'a\n",
            &["type after and `U`", "type after and `V`"],
        ),
        ("type D = delegate of int -> int\n", &[]),
        ("let rec f = 1\nand g = 2\n", &["binding after and `g = 2`"]),
        (
            "type T =\n    let rec f = 1\n    and g = 2\n",
            &[
                "member LetBindings `let rec f`",
                "binding after and `g = 2`",
            ],
        ),
        (
            "let o = f { new I with\n              member _.M = 1\n              member _.N = 2 }\n",
            &[
                "object member Member `member _.M`",
                "object member Member `member _.N`",
            ],
        ),
        (
            "let o = { new I with\n            member _.M = 1\n          interface J with\n            member _.N = 2 }\n",
            &[
                "object member Member `member _.M`",
                "object member Interface `J`",
                "object member Member `member _.N`",
            ],
        ),
        (
            "let o = { new T() with X = 1 and Y = 2 }\n",
            &[
                "object member Binding `X = 1`",
                "object member Binding `Y = 2`",
            ],
        ),
    ];
    for (source, wanted) in cases {
        let json = super::recovery::fcs_dump_of(source);
        assert!(!super::fcs_parse_had_errors(&json), "{source:?}");
        let ours = our_items(&borzoi_cst::parser::parse(source));
        assert_eq!(ours, fcs_items(&json, source), "{source:?}");
        assert_eq!(ours.len(), wanted.len(), "{source:?}: {ours:?}");
        for (item, wanted) in ours.iter().zip(*wanted) {
            let (kind, text) = wanted.split_once(" `").expect("a kind and a text");
            assert!(
                item.to_string().starts_with(&format!("{kind}@"))
                    && source[item.start..].starts_with(text.trim_end_matches('`')),
                "{source:?}: {item} is not {wanted}"
            );
        }
    }
}
