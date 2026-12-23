//! The walk of a signature file (`.fsi`): its explicit type parameters.
//!
//! A type parameter declared in the explicit list of a `val` in a module, a
//! type definition's header, or a method's abstract slot or member
//! signature in a type definition resolves to itself, and so does each use
//! of it in that declaration that FCS certainly checks. A name two open
//! lists declare declines, as in an implementation (`lookup_typar`).
//! Nothing else in the file is answered: an implicit parameter, a type
//! name, a case.
//!
//! The claim covers declarations FCS checks. FCS abandons the rest of a
//! type, of its `and` group, and of a `module rec` or `namespace rec`, when
//! a declaration before it raises (an earlier member's undeclared
//! constraint variable, or a type name it cannot resolve), and records
//! nothing in what it never reaches. A declaration after one that fails
//! this way is outside the claim, and the walk may answer there.
//!
//! Where FCS's reading is not known, the walk declines:
//!
//! - A list FCS rejects or reads otherwise answers nothing, though it still
//!   counts as declaring its names: an augmentation's or a bodyless type's
//!   header (the signature grammar spells an augmentation with `with` where
//!   a definition has `=`), a member's list in either (an augmentation's
//!   members see the augmented type's parameters, which win over the
//!   member's own, and FCS abandons a bodyless type it cannot resolve), a
//!   property's list (FCS's `CheckDeclaredTyparsPermitted`), a `val`
//!   directly in a namespace, a list with an attribute on a parameter (a
//!   unit of measure's) or a constraint beside one (`'a & #seq<int>`), a
//!   list inside a constraint, and a list FCS may not check through
//!   ([`clause_is_checked`]): one that repeats a name, or whose `when`
//!   clause names another list's variable, constrains a variable twice,
//!   or, on a `val` or member, names a type.
//! - FCS abandons the rest of a type when a name in it fails
//!   (`TcTypeOrMeasureAndRecover`), and the walk resolves no type name, so a
//!   use answers only in a type built of type variables alone: functions,
//!   tuples, arrays, parentheses and labelled arguments of them, every
//!   variable of which some open list declares. A constraint's subject
//!   answers only in a constraint that names no type.
//! - FCS checks an attribute's arguments, and a literal `val`'s value,
//!   outside the list, so a use in either answers nothing.
//!
//! The walk is iterative, entering and leaving nodes in preorder, so it
//! needs no stack for any depth of nesting. Its definitions go in the
//! file's local arena: nothing a later file reads changes.

use borzoi_cst::syntax::{
    AstNode, Expr, ModuleOrNamespace, ModuleOrNamespaceKind, SigFile, SyntaxKind, SyntaxNode,
    TyparConstraint, TyparDecls, Type, TypeDefn, ValSig, WalkEvent,
};

use super::model::{Resolution, ResolvedFile};
use super::types::typar_occurrence;
use crate::def::{Def, DefId, DefKind, id_text};
use crate::names::NameTable;

/// One open list: each name it declares, with its definition, or `None` for
/// a list that answers nothing.
type Frame = Vec<(String, Option<DefId>)>;

/// Record the explicit type parameters of `sig` and their uses into `rf`.
pub(super) fn walk(sig: &SigFile, names: &NameTable, rf: &mut ResolvedFile) {
    // Each open list, with the node whose subtree it covers.
    let mut frames: Vec<(SyntaxNode, Frame)> = Vec::new();
    for event in sig.syntax().preorder() {
        match event {
            WalkEvent::Enter(node) => {
                if let Some((decls, answers)) = declaring_list(&node) {
                    let frame = declare(&decls, answers, names, rf);
                    frames.push((node, frame));
                } else if let Some(id) = use_target(&node, &frames)
                    && let Some((range, _)) = typar_occurrence(&node)
                {
                    rf.resolutions.insert(range, Resolution::Local(id));
                }
            }
            WalkEvent::Leave(node) => {
                if frames.last().is_some_and(|(n, _)| *n == node) {
                    frames.pop();
                }
            }
        }
    }
}

/// The explicit list `node` declares over its subtree, and whether it
/// answers.
fn declaring_list(node: &SyntaxNode) -> Option<(TyparDecls, bool)> {
    let (decls, permitted, constraints) = if let Some(sig) = ValSig::cast(node.clone()) {
        let decls = sig.typar_decls()?;
        let permitted = match node.parent().map(|p| p.kind()) {
            Some(SyntaxKind::VAL_DECL) => in_a_module(node),
            Some(SyntaxKind::MEMBER_SIG | SyntaxKind::ABSTRACT_SLOT) => {
                is_method(&sig) && in_a_definition(node)
            }
            _ => false,
        };
        let constraints = decls
            .constraint_clause()
            .map(|c| c.constraints().collect::<Vec<_>>())
            .unwrap_or_default();
        (decls, permitted, constraints)
    } else {
        let defn = TypeDefn::cast(node.clone())?;
        (
            defn.typar_decls()?,
            defines(node),
            defn.constraints().collect::<Vec<_>>(),
        )
    };
    // An attribute on a parameter (a unit of measure's), or a constraint
    // written beside it (`'a & #seq<int>`), which FCS checks before the
    // type without recovery and which names a type.
    let attributed = decls.typars().any(|d| {
        d.syntax()
            .children()
            .any(|c| c.kind() == SyntaxKind::ATTRIBUTE_LIST || Type::can_cast(c.kind()))
    });
    let in_a_constraint = node
        .ancestors()
        .any(|a| a.kind() == SyntaxKind::TYPAR_CONSTRAINT);
    let checked = clause_is_checked(&decls, &constraints, node.kind() == SyntaxKind::VAL_SIG);
    Some((
        decls,
        permitted && !attributed && !in_a_constraint && checked,
    ))
}

/// Whether FCS certainly checks `decls`' declarations and their uses: its
/// names are distinct (a type's duplicate is an error), and its
/// `constraints` name only its own parameters, constrain each at most once
/// (two constraints may conflict), and, on a `val` or member, name no type.
/// A `val`'s or member's constraints are checked before its type without
/// recovery, so one that fails leaves every use unchecked.
fn clause_is_checked(
    decls: &TyparDecls,
    constraints: &[TyparConstraint],
    value_or_member: bool,
) -> bool {
    let names: Vec<String> = decls.typars().filter_map(|d| name_of(d.syntax())).collect();
    let distinct = names
        .iter()
        .enumerate()
        .all(|(i, n)| !names[..i].contains(n));
    let subjects: Vec<String> = constraints
        .iter()
        .filter_map(|c| c.typar())
        .filter_map(|t| name_of(t.syntax()))
        .collect();
    let once = subjects
        .iter()
        .enumerate()
        .all(|(i, n)| !subjects[..i].contains(n));
    let inside = || constraints.iter().flat_map(|c| c.syntax().descendants());
    let own = inside()
        .filter(|d| matches!(d.kind(), SyntaxKind::VAR_TYPE | SyntaxKind::TYPAR_DECL))
        .all(|v| name_of(&v).is_some_and(|n| names.contains(&n)));
    let names_a_type =
        inside().any(|d| Type::can_cast(d.kind()) && !is_variables_only_kind(d.kind()));
    distinct && once && own && !(value_or_member && names_a_type)
}

/// Whether a type node of `kind` is built of type variables alone.
fn is_variables_only_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::VAR_TYPE
            | SyntaxKind::FUN_TYPE
            | SyntaxKind::TUPLE_TYPE
            | SyntaxKind::ARRAY_TYPE
            | SyntaxKind::PAREN_TYPE
            | SyntaxKind::SIGNATURE_PARAMETER_TYPE
    )
}

/// Whether the `val` signature `node` is declared in a module, not directly
/// in a namespace (FCS's `tcNamespaceCannotContainValues`).
fn in_a_module(node: &SyntaxNode) -> bool {
    for ancestor in node.ancestors() {
        if ancestor.kind() == SyntaxKind::NESTED_MODULE_DECL {
            return true;
        }
        if let Some(fragment) = ModuleOrNamespace::cast(ancestor) {
            return matches!(
                fragment.kind(),
                ModuleOrNamespaceKind::NamedModule | ModuleOrNamespaceKind::Anon
            );
        }
    }
    false
}

/// Whether a member's or abstract slot's signature is a method's: a function
/// type, not a property (`with get, set`, or no arguments).
fn is_method(sig: &ValSig) -> bool {
    let accessors = sig.syntax().parent().is_some_and(|m| {
        m.children_with_tokens()
            .any(|c| c.kind() == SyntaxKind::WITH_TOK)
    });
    matches!(sig.ty(), Some(Type::Fun(_))) && !accessors
}

/// Whether a type definition node has its `=`: an augmentation has `with`
/// in its place, and a bodyless type neither.
fn defines(defn: &SyntaxNode) -> bool {
    defn.children_with_tokens()
        .any(|c| c.kind() == SyntaxKind::EQUALS_TOK)
}

/// Whether the member signature `node` is in a type definition, not an
/// augmentation, whose members see the augmented type's parameters (and
/// those win over the member's own, FCS's `TcValSpec`), nor a bodyless
/// type.
fn in_a_definition(node: &SyntaxNode) -> bool {
    node.ancestors()
        .find(|a| a.kind() == SyntaxKind::TYPE_DEFN)
        .is_some_and(|d| defines(&d))
}

/// Intern each parameter `decls` declares, self-recorded, when the list
/// answers.
fn declare(decls: &TyparDecls, answers: bool, names: &NameTable, rf: &mut ResolvedFile) -> Frame {
    let mut frame = Vec::new();
    for decl in decls.typars() {
        let Some(name) = name_of(decl.syntax()) else {
            continue;
        };
        let id = match (answers, typar_occurrence(decl.syntax())) {
            (true, Some((range, text))) => {
                let id =
                    rf.local_defs
                        .push(Def::from_range(names, &text, range, DefKind::TypeParam));
                rf.resolutions.insert(range, Resolution::Local(id));
                Some(id)
            }
            _ => None,
        };
        frame.push((name, id));
    }
    frame
}

/// The definition a use at `node` names, if it answers: a type variable in
/// a type of variables alone, or a constraint's subject in a constraint that
/// names no type, outside any attribute.
fn use_target(node: &SyntaxNode, frames: &[(SyntaxNode, Frame)]) -> Option<DefId> {
    let scope = match node.kind() {
        SyntaxKind::VAR_TYPE => top_type(node),
        // A subject in a list's or a definition's clause; one in a type's
        // trailing `when` falls with the type.
        SyntaxKind::TYPAR_DECL => node
            .parent()
            .filter(|p| p.kind() == SyntaxKind::TYPAR_CONSTRAINT)
            .filter(|p| {
                !p.ancestors()
                    .any(|a| a.kind() == SyntaxKind::CONSTRAINED_TYPE)
            })?,
        _ => return None,
    };
    // FCS checks an attribute's arguments, and a literal `val`'s value,
    // outside the list.
    if node
        .ancestors()
        .any(|a| a.kind() == SyntaxKind::ATTRIBUTE_LIST || Expr::can_cast(a.kind()))
    {
        return None;
    }
    let variables_only = scope
        .descendants()
        .filter(|d| Type::can_cast(d.kind()))
        .all(|d| is_variables_only_kind(d.kind()));
    let all_declared = scope
        .descendants()
        .filter(|d| d.kind() == SyntaxKind::VAR_TYPE)
        .all(|v| name_of(&v).is_some_and(|n| lookup(frames, &n).is_some()));
    if !(variables_only && all_declared) {
        return None;
    }
    lookup(frames, &name_of(node)?)
}

/// The outermost type expression `node` is part of.
fn top_type(node: &SyntaxNode) -> SyntaxNode {
    let mut top = node.clone();
    while let Some(parent) = top.parent().filter(|p| Type::can_cast(p.kind())) {
        top = parent;
    }
    top
}

/// The bare name of a type-parameter node (`a` of `'a`).
fn name_of(node: &SyntaxNode) -> Option<String> {
    node.children_with_tokens()
        .filter_map(|c| c.into_token())
        .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .map(|t| id_text(&t).to_string())
}

/// The definition `name` names: only when exactly one open list declares
/// it, and that list answers.
fn lookup(frames: &[(SyntaxNode, Frame)], name: &str) -> Option<DefId> {
    let mut hits = frames
        .iter()
        .flat_map(|(_, f)| f.iter())
        .filter(|(n, _)| n == name);
    let (_, id) = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    *id
}
