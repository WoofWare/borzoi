//! Which types a file declares, before anything is resolved.

use borzoi_cst::syntax::{
    AstNode, ExceptionDefnDecl, SyntaxKind, SyntaxNode, TextRange, TypeDefn, TypeDefnRepr,
};

use crate::def::id_text;
use crate::hash::HashMap;

/// How often each module or block of a namespace declares a type, by name and
/// number of type parameters.
///
/// F# rejects it if that is more than once (FS0037), and then keeps only one of
/// the declarations. Which one depends on how they are written. For this an
/// exception is a type too. An augmentation (`type R with …`) declares nothing.
#[derive(Debug)]
pub(crate) struct TypeDeclarations(HashMap<(TextRange, String, usize), usize>);

impl TypeDeclarations {
    /// Those of the file whose root is `root`.
    pub(crate) fn of(root: &SyntaxNode) -> TypeDeclarations {
        let mut counts = HashMap::default();
        for node in root.descendants() {
            let (names, arity): (Vec<_>, _) = if let Some(defn) = TypeDefn::cast(node.clone()) {
                if matches!(defn.repr(), Some(TypeDefnRepr::ObjectModel(om)) if om.is_augmentation())
                {
                    continue;
                }
                let arity = defn.typar_decls().map_or(0, |t| t.typars().count());
                let name = defn.long_id().into_iter();
                (
                    name.flat_map(|n| n.idents().collect::<Vec<_>>()).collect(),
                    arity,
                )
            } else if let Some(defn) = ExceptionDefnDecl::cast(node.clone()) {
                let name = defn.union_case().and_then(|case| case.ident());
                (name.into_iter().collect(), 0)
            } else {
                continue;
            };
            let Some(container) = container_of(&node) else {
                continue;
            };
            for name in names {
                let key = (container, id_text(&name).to_string(), arity);
                *counts.entry(key).or_default() += 1;
            }
        }
        TypeDeclarations(counts)
    }

    /// Whether the module or block of a namespace around `node` declares a type
    /// `name` of `arity` parameters more than once.
    pub(crate) fn repeats(&self, node: &SyntaxNode, name: &str, arity: usize) -> bool {
        container_of(node)
            .and_then(|at| self.0.get(&(at, name.to_owned(), arity)))
            .is_some_and(|&n| n > 1)
    }
}

/// Where the module or block of a namespace that `node` is in is. `node` itself
/// doesn't count.
fn container_of(node: &SyntaxNode) -> Option<TextRange> {
    let mut around = node.ancestors().skip(1);
    let container = around.find(|a| {
        matches!(
            a.kind(),
            SyntaxKind::NESTED_MODULE_DECL | SyntaxKind::MODULE_OR_NAMESPACE
        )
    })?;
    Some(container.text_range())
}
