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
//! move shows in that one member (or accessor), at each of its uses of `'K`,
//! and the last such annotation wins.
//!
//! # What is undone
//!
//! Exactly that. [`undo`] works out from the source which place each such member
//! gives each parameter, and changes a record only if FCS gave that very place.
//! It must also have declared the parameter in the type's header. Any other
//! place is left as FCS gave it, so a wrong answer of ours still shows. The
//! same rule lets an annotated parameter of a lambda, or of an object
//! expression's member, move the place for the whole `let` or member around it
//! (#1857). Those aren't undone here. Nor is a move in an augmentation (`type
//! A<'K> with`): F# counts its `'K` as the original type's, whose header can be
//! in another file.

use std::collections::HashMap;

use borzoi_cst::syntax::{SyntaxKind, SyntaxNode, SyntaxToken, TextRange};

use crate::{DeclSite, FileUses, UseDecl};

/// A type's parameter that one member moves.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Moved {
    /// The member, or one accessor of a property.
    member: TextRange,
    /// The parameter's name, without its `'`.
    name: String,
    /// Where FCS says it is declared: the last annotation that is just `'K`.
    to: TextRange,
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
        for i in of(moved.to) {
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

/// Every type's parameter that a member of the type moves, by F#'s rule.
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
        let Some(owner) = owner_whose_slot_it_fills(&member) else {
            continue;
        };
        for (name, declared) in names(&owner) {
            let last = params
                .children()
                .flat_map(|param| bare_annotations(&param))
                .filter(|(annotated, _)| *annotated == name)
                .last();
            if let Some((_, to)) = last {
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

/// The type parameters that `node` declares itself (`<'K, 'V>`), each with the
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

/// The annotations of one curried parameter that are just a type variable,
/// where F# checks each as a simple pattern: the parameter itself, or an element
/// of its one tuple. A tuple inside that tuple isn't one. They come in the
/// order F# reads them: of `(a: 'K): 'K`, the outer first.
fn bare_annotations(param: &SyntaxNode) -> Vec<(String, TextRange)> {
    let param = unwrapped(param);
    let elements = if param.kind() == SyntaxKind::TUPLE_PAT {
        param.children().collect()
    } else {
        vec![param]
    };
    let mut found = Vec::new();
    for element in elements {
        let mut pat = unwrapped(&element);
        // `?a: 'K` expects an option, so its type isn't a variable.
        while pat.kind() == SyntaxKind::TYPED_PAT
            && child(&pat, SyntaxKind::OPTIONAL_VAL_PAT).is_none()
        {
            found.extend(child(&pat, SyntaxKind::VAR_TYPE).and_then(|ty| variable(&ty)));
            let Some(inner) = pat.children().next() else {
                break;
            };
            pat = unwrapped(&inner);
        }
    }
    found
}

/// `pat` without the parentheses and attributes around it.
fn unwrapped(pat: &SyntaxNode) -> SyntaxNode {
    let mut pat = pat.clone();
    while matches!(pat.kind(), SyntaxKind::PAREN_PAT | SyntaxKind::ATTRIB_PAT) {
        let Some(inner) = pat
            .children()
            .find(|c| c.kind() != SyntaxKind::ATTRIBUTE_LIST)
        else {
            break;
        };
        pat = inner;
    }
    pat
}
