//! The doc comments of a file, as F# attaches them and as the `doc` accessors of
//! our tree answer.
//!
//! They are compared apart from the normalised trees, which hold none: a printed
//! tree is compared with the one that it was printed from, and the printer's trees
//! are made without comments.

use std::collections::BTreeSet;

use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::{
    AstNode, AutoProperty, Binding, EnumCase, ExceptionDefnDecl, ExternDecl, GetSetMember,
    ImplicitCtor, LongIdent, ModuleOrNamespace, NestedModuleDecl, Pat, RecordFieldDecl, SyntaxKind,
    SyntaxNode, SyntaxToken, TypeDefn, UnionCase, UnionCaseField, ValField, ValSig,
};
use serde_json::Value;

use super::decode::strip_backticks;
use super::from_cst::{
    active_pat_id_text, impl_module_header, long_ident_pat_head_segments, normalise_named_pat,
};
use super::from_fcs::{
    case_name, fcs_component_info_long_id, fcs_impl_module_header, fcs_opt, fcs_syn_ident_name,
    fcs_syn_long_ident_segments, fields,
};
use crate::common::fcs_record::read_fcs_record;

/// A declaration with a doc comment.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Documented {
    /// The line of the file that the comment starts on, or 0 if a `#line` may
    /// have renumbered it.
    pub line: usize,
    /// F#'s type for the declaration.
    pub kind: &'static str,
    /// The declaration's name, or nothing if it has none.
    pub name: String,
    pub text: String,
}

/// What F# documents in the file of the `fcs-dump ast` record `json`, whose text
/// is `source`.
pub fn fcs_docs(json: &str, source: &str) -> BTreeSet<Documented> {
    let record = read_fcs_record(json);
    let mut docs = BTreeSet::new();
    let mut work = vec![&record];
    while let Some(value) = work.pop() {
        match value {
            Value::Object(object) => {
                if let Some(Value::Array(parts)) = object.get("Fields") {
                    docs.extend(parts.iter().filter_map(|part| {
                        let text = fcs_text(part.get("Lines")?.as_array()?)?;
                        let (kind, name) = fcs_declaration(value);
                        let line = match is_renumbered(source) {
                            true => 0,
                            false => part["Range"]["Start"]["Line"].as_u64().unwrap() as usize,
                        };
                        Some(Documented {
                            line,
                            kind,
                            name,
                            text,
                        })
                    }));
                }
                work.extend(object.values());
            }
            Value::Array(values) => work.extend(values),
            _ => {}
        }
    }
    docs
}

/// The text of a comment from the lines that F# gives, as the documentation of
/// `Binding::doc` says.
fn fcs_text(lines: &[Value]) -> Option<String> {
    let line = |line: &Value| {
        let line = line.as_str().expect("a line is a string");
        line.strip_prefix(' ').unwrap_or(line).to_owned()
    };
    (!lines.is_empty()).then(|| lines.iter().map(line).collect::<Vec<_>>().join("\n"))
}

/// A `#line` changes the numbers of the lines after it.
fn is_renumbered(source: &str) -> bool {
    source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix('#'))
        .map(|rest| rest.strip_prefix("line").unwrap_or(rest).trim_start())
        .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// F#'s type for the declaration `v`, a union case with a doc comment in its
/// fields, and its name.
fn fcs_declaration(v: &Value) -> (&'static str, String) {
    let f = fields(v);
    let ident = |v: &Value| v["idText"].as_str().expect("an Ident").to_owned();
    match case_name(v) {
        "SynModuleOrNamespace" | "SynModuleOrNamespaceSig" => (
            "SynModuleOrNamespace",
            format!("{:?}", fcs_impl_module_header(v).kind),
        ),
        "SynComponentInfo" => (
            "SynComponentInfo",
            fcs_component_info_long_id(&f[3]).join("."),
        ),
        "SynExceptionDefnRepr" => (
            "SynExceptionDefnRepr",
            fcs_syn_ident_name(&fields(&f[1])[1]),
        ),
        "SynBinding" => ("SynBinding", fcs_pattern_name(&f[7])),
        "SynValSig" => ("SynValSig", fcs_syn_ident_name(&f[1])),
        "SynField" => ("SynField", fcs_opt(&f[2]).map_or_else(String::new, ident)),
        // `([])` is called `op_Nil`, as our `operator_name` says.
        "SynUnionCase" => ("SynUnionCase", ident(&fields(&f[1])[0])),
        "SynEnumCase" => ("SynEnumCase", fcs_syn_ident_name(&f[1])),
        "AutoProperty" => ("AutoProperty", ident(&f[2])),
        "ImplicitCtor" => ("ImplicitCtor", String::new()),
        other => panic!("F# documents a {other}, which our tree can't say"),
    }
}

/// The name that a binding's pattern starts with, if it is one.
fn fcs_pattern_name(pat: &Value) -> String {
    let f = fields(pat);
    match case_name(pat) {
        "Named" => fcs_syn_ident_name(&f[0]),
        "LongIdent" => fcs_syn_long_ident_segments(&f[0]).join("."),
        _ => String::new(),
    }
}

/// What the `doc` accessors of our tree answer.
pub fn our_docs(parse: &Parse, source: &str) -> BTreeSet<Documented> {
    let mut docs = BTreeSet::new();
    for node in parse.root.descendants() {
        let Some((kind, name, Some(text))) = our_declaration(&node) else {
            continue;
        };
        let lines = borzoi_cst::doc_comment::of_declaration(&node);
        let start: usize = lines[0].text_range().start().into();
        let line = match is_renumbered(source) {
            true => 0,
            false => source[..start].matches('\n').count() + 1,
        };
        docs.insert(Documented {
            line,
            kind,
            name,
            text,
        });
    }
    docs
}

/// F#'s type for the declaration `node`, its name, and what its `doc` answers.
fn our_declaration(node: &SyntaxNode) -> Option<(&'static str, String, Option<String>)> {
    let node = node.clone();
    let path = |path: Option<LongIdent>| {
        let names = path.iter().flat_map(LongIdent::idents);
        let names = names.map(|t| strip_backticks(t.text()).to_owned());
        names.collect::<Vec<_>>().join(".")
    };
    let word = |token: Option<SyntaxToken>| {
        token.map_or_else(String::new, |t| strip_backticks(t.text()).to_owned())
    };
    Some(match node.kind() {
        SyntaxKind::MODULE_OR_NAMESPACE => {
            let m = ModuleOrNamespace::cast(node)?;
            let name = format!("{:?}", impl_module_header(&m).kind);
            ("SynModuleOrNamespace", name, m.doc())
        }
        SyntaxKind::NESTED_MODULE_DECL => {
            let m = NestedModuleDecl::cast(node)?;
            ("SynComponentInfo", path(m.long_id()), m.doc())
        }
        SyntaxKind::TYPE_DEFN => {
            let t = TypeDefn::cast(node)?;
            ("SynComponentInfo", path(t.long_id()), t.doc())
        }
        SyntaxKind::EXCEPTION_DEFN => {
            let e = ExceptionDefnDecl::cast(node)?;
            let name = e.union_case().map(|case| union_case_name(&case));
            ("SynExceptionDefnRepr", name.unwrap_or_default(), e.doc())
        }
        SyntaxKind::BINDING => {
            let b = Binding::cast(node)?;
            let name = match b.pat() {
                Some(Pat::Named(p)) => normalise_named_pat(&p),
                Some(Pat::LongIdent(p)) => long_ident_pat_head_segments(&p).join("."),
                _ => String::new(),
            };
            ("SynBinding", name, b.doc())
        }
        SyntaxKind::EXTERN_DECL => {
            let e = ExternDecl::cast(node)?;
            ("SynBinding", path(e.name()), e.doc())
        }
        SyntaxKind::GET_SET_MEMBER => {
            let p = GetSetMember::cast(node)?;
            let name = p.head_pat().map(|p| long_ident_pat_head_segments(&p));
            ("SynBinding", name.unwrap_or_default().join("."), p.doc())
        }
        SyntaxKind::VAL_SIG => {
            let v = ValSig::cast(node)?;
            let name = match (v.active_pat_name(), v.ident()) {
                (Some(name), _) => active_pat_id_text(&name),
                // A constructor's signature has only the keyword.
                (None, None) => "new".to_owned(),
                (None, name) => word(name),
            };
            ("SynValSig", name, v.doc())
        }
        SyntaxKind::AUTO_PROPERTY => {
            let p = AutoProperty::cast(node)?;
            ("AutoProperty", word(p.ident()), p.doc())
        }
        SyntaxKind::IMPLICIT_CTOR => (
            "ImplicitCtor",
            String::new(),
            ImplicitCtor::cast(node)?.doc(),
        ),
        SyntaxKind::RECORD_FIELD_DECL => {
            let f = RecordFieldDecl::cast(node)?;
            ("SynField", word(f.ident()), f.doc())
        }
        SyntaxKind::VAL_FIELD => {
            let f = ValField::cast(node)?;
            ("SynField", word(f.ident()), f.doc())
        }
        SyntaxKind::UNION_CASE_FIELD => {
            let f = UnionCaseField::cast(node)?;
            ("SynField", word(f.ident()), f.doc())
        }
        SyntaxKind::UNION_CASE => {
            let c = UnionCase::cast(node)?;
            ("SynUnionCase", union_case_name(&c), c.doc())
        }
        SyntaxKind::ENUM_CASE => {
            let c = EnumCase::cast(node)?;
            ("SynEnumCase", word(c.ident()), c.doc())
        }
        _ => return None,
    })
}

fn union_case_name(case: &UnionCase) -> String {
    match (case.operator_name(), case.ident()) {
        (Some((name, _)), _) => name.to_owned(),
        (None, name) => name.map_or_else(String::new, |t| strip_backticks(t.text()).to_owned()),
    }
}

/// Compares the doc comments of a file that F# and our parser both accept, and
/// gives them.
pub fn compare_docs(
    parse: &Parse,
    json: &str,
    source: &str,
) -> Result<BTreeSet<Documented>, String> {
    let (ours, theirs) = (our_docs(parse, source), fcs_docs(json, source));
    if ours == theirs {
        return Ok(ours);
    }
    let only = |one: &BTreeSet<Documented>, other| {
        let only = one.difference(other).take(5);
        only.map(|doc| format!("\n    {doc:?}")).collect::<String>()
    };
    Err(format!(
        "the doc comments differ\n  only F# has:{}\n  only we have:{}",
        only(&theirs, &ours),
        only(&ours, &theirs)
    ))
}
