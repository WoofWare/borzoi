//! Undo a side effect of F#'s checker, which moves the place of a type's
//! parameter to an annotation inside some of the type's members.
//!
//! ```fsharp
//! type A<'K>() =
//!     interface System.IEquatable<'K> with
//!         member _.Equals(a: 'K) = (Unchecked.defaultof<'K>, a) |> ignore; false
//! ```
//!
//! F# Compiler Service (FCS) says that both `'K`s in `Equals` are declared at
//! `a: 'K`. To the compiler they are the type's own `'K`, and the first line is
//! the place that a reader wants, and that borzoi gives.
//!
//! # F#'s rule
//!
//! `TcSimplePat` (`CheckPatterns.fs`) checks a parameter annotated with a type.
//! Where the annotation is a bare type variable, and the type expected of the
//! parameter is a type variable already, it runs
//! `typedTp.SetIdent(untypedIdent)`, under the comment "Ensure the untyped typar
//! name sticks". The identifier it sets holds a place as well as a name. The
//! expected type is known before the parameters are checked only where the
//! member fills a slot: in an interface's implementation, or with `override`
//! or `default`. The member has its own copy of the type's parameters, so the
//! move shows in that one member (or accessor), at each of its uses of `'K`.
//!
//! # What is undone
//!
//! [`undo`] doesn't work out which annotation wins. It changes the record of a
//! `'K` in such a member where FCS places it at any annotation, on a parameter
//! of that same member, that is just the type's `'K`, and also has the
//! parameter declared in the type's header. Every such place names the same
//! parameter as the header. Any other place is left as FCS gave it, so a wrong
//! answer of ours still shows: one in another member, a return type or a body.
//!
//! A member that writes type parameters of its own (`member _.M<'A>(a: 'K)`) is
//! left alone, whatever they are called, since one of them can take the name.
//! In any other member, a `'K` is the type's. A name is compared as it is
//! written, so one in backticks that it doesn't need is left alone too: FCS
//! gives it without them.
//!
//! The same rule of F#'s lets an annotated parameter of a lambda, or of an object
//! expression's member, move the place for the whole `let` or member around it
//! (#1857). Those aren't undone here. Nor is a move in an augmentation (`type
//! A<'K> with`): F# counts its `'K` as the original type's, whose header can be
//! in another file.

use std::collections::HashMap;

use borzoi_cst::syntax::{SyntaxKind, SyntaxNode, SyntaxToken, TextRange};

use crate::{DeclSite, FileUses, UseDecl};

/// A type's parameter that one member can move.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Moved {
    /// The member, or one accessor of a property.
    member: TextRange,
    /// The parameter's name, without its `'`.
    name: String,
    /// Where F# can say it is declared: the annotations that are just `'K`.
    to: Vec<TextRange>,
    /// Where it is declared: in the header of the type.
    declared: TextRange,
}

/// Put the declaration of each type parameter that `files` say a member moved
/// back in its type's header. `roots` holds each file's syntax tree, in the
/// same order.
///
/// # Panics
///
/// Panics if the two lists differ in length.
pub fn undo(files: &mut [FileUses], roots: &[&SyntaxNode]) {
    assert_eq!(files.len(), roots.len(), "one tree for each file");
    for (file, root) in files.iter_mut().zip(roots) {
        let moves = moved_in(root);
        if !moves.is_empty() {
            undo_in(file, &moves);
        }
    }
}

fn undo_in(file: &mut FileUses, moves: &[Moved]) {
    let FileUses { path, uses, .. } = file;
    // The file's records of type parameters, by where FCS says it declares them.
    let mut declared_at: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (i, u) in uses.iter().enumerate() {
        if let UseDecl::InProject(d) = &u.decl
            && u.symbol_kind.as_deref() == Some("genericparameter")
            && d.file == *path
        {
            declared_at.entry((d.start, d.end)).or_default().push(i);
        }
    }
    let of = |place: TextRange| {
        declared_at
            .get(&bytes(place))
            .into_iter()
            .flatten()
            .copied()
    };
    for moved in moves {
        let is_header = |i: usize| {
            uses[i].name == moved.name && (uses[i].start, uses[i].end) == bytes(moved.declared)
        };
        if !of(moved.declared).any(is_header) {
            continue;
        }
        let (from, until) = bytes(moved.member);
        let (start, end) = bytes(moved.declared);
        for i in moved.to.iter().flat_map(|place| of(*place)) {
            if uses[i].name == moved.name && (from..until).contains(&uses[i].start) {
                uses[i].decl = UseDecl::InProject(DeclSite {
                    file: path.clone(),
                    start,
                    end,
                });
            }
        }
    }
}

fn bytes(range: TextRange) -> (usize, usize) {
    (range.start().into(), range.end().into())
}

/// Every type's parameter that a member of the type can move, by F#'s rule.
fn moved_in(root: &SyntaxNode) -> Vec<Moved> {
    let mut out = Vec::new();
    for node in root.descendants() {
        // The node whose `'K`s move together, and the one that holds its
        // parameters: the pattern of a method's head, or an accessor.
        let (member, params) = match node.kind() {
            SyntaxKind::MEMBER_DEFN => {
                let Some(head) = child(&node, SyntaxKind::BINDING)
                    .and_then(|binding| child(&binding, SyntaxKind::LONG_IDENT_PAT))
                else {
                    continue;
                };
                (node.clone(), head)
            }
            SyntaxKind::GET_SET_ACCESSOR => {
                let Some(property) = node.parent() else {
                    continue;
                };
                (property, node.clone())
            }
            _ => continue,
        };
        // Type parameters of its own. F# allows a property none, and any other
        // member an empty list of them (`< >`).
        if child(&params, SyntaxKind::TYPAR_DECLS)
            .is_some_and(|list| child(&list, SyntaxKind::TYPAR_DECL).is_some())
        {
            continue;
        }
        let Some(owner) = owner_whose_slot_it_fills(&member) else {
            continue;
        };
        let annotations = bare_annotations(&params);
        for (name, declared) in names(&owner) {
            let to: Vec<TextRange> = annotations
                .iter()
                .filter(|(annotated, _)| *annotated == name)
                .map(|(_, place)| *place)
                .collect();
            if !to.is_empty() {
                out.push(Moved {
                    member: node.text_range(),
                    name,
                    to,
                    declared,
                });
            }
        }
    }
    out
}

/// What `member` belongs to, if the member fills a slot: it says `override` or
/// `default`, or implements an interface. That can be an object expression,
/// which declares no type parameters. `None` in an augmentation.
fn owner_whose_slot_it_fills(member: &SyntaxNode) -> Option<SyntaxNode> {
    let says_so = member
        .children_with_tokens()
        .any(|e| matches!(e.kind(), SyntaxKind::OVERRIDE_TOK | SyntaxKind::DEFAULT_TOK));
    let mut implements = false;
    let owner = member.ancestors().skip(1).find(|a| {
        implements |= a.kind() == SyntaxKind::INTERFACE_IMPL;
        matches!(a.kind(), SyntaxKind::TYPE_DEFN | SyntaxKind::OBJ_EXPR)
    })?;
    let augments = child_token(&owner, SyntaxKind::EQUALS_TOK).is_none();
    ((says_so || implements) && !augments).then_some(owner)
}

/// The type parameters that the type `node` declares (`<'K, 'V>`), each with the
/// place FCS gives it, which has the `'`.
fn names(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    node.children()
        .filter(|c| c.kind() == SyntaxKind::TYPAR_DECLS)
        .flat_map(|list| list.children().collect::<Vec<_>>())
        .filter(|c| c.kind() == SyntaxKind::TYPAR_DECL)
        .filter_map(|decl| variable(&decl))
        .collect()
}

/// The type variable that `node` is, with its place.
fn variable(node: &SyntaxNode) -> Option<(String, TextRange)> {
    let quote = child_token(node, SyntaxKind::QUOTE_TOK)?;
    let name = child_token(node, SyntaxKind::IDENT_TOK)?;
    Some((
        name.text().to_string(),
        TextRange::new(quote.text_range().start(), name.text_range().end()),
    ))
}

fn child_token(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == kind)
}

fn child(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxNode> {
    node.children().find(|c| c.kind() == kind)
}

/// The annotations that are just a type variable, on the parameters that `node`
/// holds. An accessor holds its return type and its body too, after them.
fn bare_annotations(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    node.children_with_tokens()
        .take_while(|e| {
            !matches!(
                e.kind(),
                SyntaxKind::BINDING_RETURN_INFO | SyntaxKind::EQUALS_TOK
            )
        })
        .filter_map(|e| e.into_node())
        .flat_map(|param| param.descendants().collect::<Vec<_>>())
        .filter(|pat| pat.kind() == SyntaxKind::TYPED_PAT)
        .filter_map(|pat| variable(&child(&pat, SyntaxKind::VAR_TYPE)?))
        .collect()
}
