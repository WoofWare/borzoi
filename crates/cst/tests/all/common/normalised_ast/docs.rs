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
    ImplicitCtor, LongIdent, ModuleOrNamespace, NestedModuleDecl, NodeOrToken, RecordFieldDecl,
    SyntaxKind, SyntaxNode, SyntaxToken, TypeDefn, UnionCase, UnionCaseField, ValField, ValSig,
};
use serde_json::Value;

use super::from_fcs::{case_name, fcs_opt, fields};
use crate::common::LineIndex;
use crate::common::fcs_record::read_fcs_record;

/// A declaration with a doc comment.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Documented {
    /// Where the declaration's name starts, or if it has no name, its pattern or
    /// its type. It is 0 if a `#line` may have renumbered F#'s lines.
    pub at: usize,
    /// Where the comment starts, or 0 too.
    pub comment_at: usize,
    /// F#'s type for the declaration.
    pub kind: &'static str,
    pub text: String,
}

/// What F# documents in the file of the `fcs-dump ast` record `json`, whose text
/// is `source`.
///
/// F# has a property's comment on both the getter and the setter, which have one
/// name, so they are one here.
pub fn fcs_docs(json: &str, source: &str) -> BTreeSet<Documented> {
    let record = read_fcs_record(json);
    let lines = LineIndex::new(source);
    let offset = |(line, column)| match is_renumbered(source) {
        true => 0,
        false => lines.offset(line, column),
    };
    let mut docs = BTreeSet::new();
    let mut work = vec![&record];
    while let Some(value) = work.pop() {
        match value {
            Value::Object(object) => {
                if let Some(Value::Array(parts)) = object.get("Fields") {
                    docs.extend(parts.iter().filter_map(|part| {
                        let text = fcs_text(part.get("Lines")?.as_array()?)?;
                        let (kind, name) = fcs_declaration(value);
                        Some(Documented {
                            at: offset(start(name).expect("a name is somewhere")),
                            comment_at: offset(start(part).expect("a comment is somewhere")),
                            kind,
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

/// The line and column where the part `v` of F#'s tree starts, which is where the
/// first range in it does.
fn start(v: &Value) -> Option<(u32, u32)> {
    let of_range = |range: &Value| {
        let start = range.get("Start")?;
        let number = |name| Some(start.get(name)?.as_u64()? as u32);
        (range.get("File")? != "unknown").then_some((number("Line")?, number("Col")?))
    };
    match v {
        Value::Object(object) if object.contains_key("Start") => of_range(v),
        Value::Object(object) => object.values().filter_map(start).min(),
        Value::Array(values) => values.iter().filter_map(start).min(),
        _ => None,
    }
}

/// F#'s type for the declaration `v`, a case of a union with a doc comment in its
/// fields, and the part that [`Documented::at`] is the start of.
fn fcs_declaration(v: &Value) -> (&'static str, &Value) {
    let f = fields(v);
    // The first field of a `SynIdent` is the name, without the parentheses that an
    // operator has around it.
    match case_name(v) {
        "SynModuleOrNamespace" | "SynModuleOrNamespaceSig" => ("SynModuleOrNamespace", &f[0]),
        "SynComponentInfo" => ("SynComponentInfo", &f[3]),
        "SynExceptionDefnRepr" => ("SynExceptionDefnRepr", &fields(&fields(&f[1])[1])[0]),
        // The access modifier of a pattern is in it.
        "SynBinding" => match case_name(&f[7]) {
            "Named" | "LongIdent" => ("SynBinding", &fields(&f[7])[0]),
            _ => ("SynBinding", &f[7]),
        },
        "SynValSig" => ("SynValSig", &fields(&f[1])[0]),
        "SynField" => ("SynField", fcs_opt(&f[2]).unwrap_or(&f[3])),
        // `([])` starts at the parenthesis.
        "SynUnionCase" => ("SynUnionCase", &f[1]),
        "SynEnumCase" => ("SynEnumCase", &f[1]),
        "AutoProperty" => ("AutoProperty", &f[2]),
        "ImplicitCtor" => ("ImplicitCtor", &f[2]),
        other => panic!("F# documents a {other}, which our tree can't say"),
    }
}

/// What the `doc` accessors of our tree answer.
pub fn our_docs(parse: &Parse, source: &str) -> BTreeSet<Documented> {
    let offset = |token: &SyntaxToken| match is_renumbered(source) {
        true => 0,
        false => token.text_range().start().into(),
    };
    let mut docs = BTreeSet::new();
    for node in parse.root.descendants() {
        let Some((kind, name, Some(text))) = our_declaration(&node) else {
            continue;
        };
        let name = name.unwrap_or_else(|| panic!("a documented {kind} is somewhere"));
        let lines = borzoi_cst::doc_comment::of_declaration(&node);
        docs.insert(Documented {
            at: offset(&name),
            comment_at: offset(&lines[0]),
            kind,
            text,
        });
    }
    docs
}

/// F#'s type for the declaration `node`, the token that [`Documented::at`] is the
/// start of, and what the node's `doc` answers.
fn our_declaration(
    node: &SyntaxNode,
) -> Option<(&'static str, Option<SyntaxToken>, Option<String>)> {
    let node = node.clone();
    let path = |path: Option<LongIdent>| path.and_then(|path| path.idents().next());
    Some(match node.kind() {
        SyntaxKind::MODULE_OR_NAMESPACE => {
            let m = ModuleOrNamespace::cast(node)?;
            ("SynModuleOrNamespace", path(m.long_id()), m.doc())
        }
        SyntaxKind::NESTED_MODULE_DECL => {
            let m = NestedModuleDecl::cast(node)?;
            ("SynComponentInfo", path(m.long_id()), m.doc())
        }
        SyntaxKind::TYPE_DEFN => {
            let t = TypeDefn::cast(node)?;
            let head = || t.tuple_type_head().and_then(|head| first(&head));
            ("SynComponentInfo", path(t.long_id()).or_else(head), t.doc())
        }
        SyntaxKind::EXCEPTION_DEFN => {
            let e = ExceptionDefnDecl::cast(node)?;
            let name = e.union_case().and_then(|case| case.ident());
            ("SynExceptionDefnRepr", name, e.doc())
        }
        SyntaxKind::BINDING => {
            let b = Binding::cast(node)?;
            ("SynBinding", b.pat().and_then(|pat| first(&pat)), b.doc())
        }
        SyntaxKind::EXTERN_DECL => {
            let e = ExternDecl::cast(node)?;
            ("SynBinding", path(e.name()), e.doc())
        }
        SyntaxKind::GET_SET_MEMBER => {
            let p = GetSetMember::cast(node)?;
            let name = p.head_pat().and_then(|pat| first(&pat));
            ("SynBinding", name, p.doc())
        }
        SyntaxKind::VAL_SIG => {
            let v = ValSig::cast(node)?;
            // F#'s name for `(|A|_|)` starts at the first `|`.
            let active = || v.active_pat_name().and_then(|name| tokens(&name).nth(1));
            // A constructor's signature has only the keyword, which is before it.
            let new = || v.syntax().parent().and_then(|member| keyword(&member));
            let name = v.ident().or_else(active).or_else(new);
            ("SynValSig", name, v.doc())
        }
        SyntaxKind::AUTO_PROPERTY => {
            let p = AutoProperty::cast(node)?;
            ("AutoProperty", p.ident(), p.doc())
        }
        SyntaxKind::IMPLICIT_CTOR => {
            let c = ImplicitCtor::cast(node)?;
            let args = c.args().and_then(|args| first(&args));
            ("ImplicitCtor", args, c.doc())
        }
        SyntaxKind::RECORD_FIELD_DECL => {
            let f = RecordFieldDecl::cast(node)?;
            ("SynField", f.ident(), f.doc())
        }
        SyntaxKind::VAL_FIELD => {
            let f = ValField::cast(node)?;
            ("SynField", f.ident(), f.doc())
        }
        SyntaxKind::UNION_CASE_FIELD => {
            let f = UnionCaseField::cast(node)?;
            let ty = || f.ty().and_then(|ty| first(&ty));
            ("SynField", f.ident().or_else(ty), f.doc())
        }
        SyntaxKind::UNION_CASE => {
            let c = UnionCase::cast(node)?;
            ("SynUnionCase", c.ident().or_else(|| first(&c)), c.doc())
        }
        SyntaxKind::ENUM_CASE => {
            let c = EnumCase::cast(node)?;
            ("SynEnumCase", c.ident().or_else(|| first(&c)), c.doc())
        }
        _ => return None,
    })
}

/// The tokens of `node`, other than trivia and those with no text.
fn tokens(node: &impl AstNode) -> impl Iterator<Item = SyntaxToken> {
    node.syntax()
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| !token.kind().is_trivia() && !token.text().is_empty())
}

fn first(node: &impl AstNode) -> Option<SyntaxToken> {
    tokens(node).next()
}

/// The `new` of a constructor's signature.
fn keyword(member: &SyntaxNode) -> Option<SyntaxToken> {
    member
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|token| token.kind() == SyntaxKind::NEW_TOK)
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
