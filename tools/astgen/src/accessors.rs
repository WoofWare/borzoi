//! Read the public methods in `crates/cst/src/syntax/union.rs`.
//!
//! The union defines the syntax node types for all supported F# versions.
//! To add an accessor, write a method on a node type in `union.rs`. For
//! example, `impl ParenExpr` defines `pub fn inner(&self) -> Option<Expr>`
//! to get the expression inside parentheses.
//!
//! Astgen uses the signature to generate the entry in the union's lock file.
//! You write the method body by hand. See `docs/ast-versioning-plan.md` (D4).

use std::collections::BTreeMap;

use crate::shape::{Names, Shape, classify};

/// The signature of a public method that reads part of a syntax node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Accessor {
    /// The node type that defines the method, such as `ParenExpr`.
    pub owner: String,
    /// The method name, such as `inner`.
    pub name: String,
    /// The return type, in the form used in the lock file.
    pub shape: Shape,
}

/// Path to the handwritten accessors, relative to the repository root.
pub const UNION_PATH: &str = "crates/cst/src/syntax/union.rs";

/// Contents of [`UNION_PATH`] when astgen was compiled.
pub const UNION_SOURCE: &str = include_str!("../../../crates/cst/src/syntax/union.rs");

fn is_public(vis: &syn::Visibility) -> bool {
    matches!(vis, syn::Visibility::Public(_))
}

/// Checks the method signature and returns the type after `->`.
fn accessor_return_type(sig: &syn::Signature) -> Result<&syn::Type, String> {
    if sig.constness.is_some()
        || sig.asyncness.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
    {
        return Err(
            "accessors cannot be `const`, `async`, `unsafe`, `extern` or variadic".to_string(),
        );
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err("accessors cannot have generic parameters or a `where` clause".to_string());
    }
    let receiver_only = sig.inputs.len() == 1
        && sig.receiver().is_some_and(|r| {
            r.reference.as_ref().is_some_and(|(_, lt)| lt.is_none())
                && r.mutability.is_none()
                && r.colon_token.is_none()
        });
    if !receiver_only {
        return Err("an accessor must take `&self` as its only parameter".to_string());
    }
    match &sig.output {
        syn::ReturnType::Type(_, ty) => Ok(ty),
        syn::ReturnType::Default => Err("an accessor must declare a return type".to_string()),
    }
}

/// Returns the type name for a simple declaration such as `impl ParenExpr`.
fn impl_owner(imp: &syn::ItemImpl) -> Option<String> {
    let syn::Type::Path(p) = &*imp.self_ty else {
        return None;
    };
    if p.qself.is_some() || p.path.segments.len() != 1 || !imp.generics.params.is_empty() {
        return None;
    }
    let segment = &p.path.segments[0];
    matches!(segment.arguments, syn::PathArguments::None).then(|| segment.ident.to_string())
}

/// Returns the accessors in source order. Pass [`UNION_SOURCE`] and the
/// type names declared in astgen's tables. The reader skips private methods
/// and methods with restricted visibility such as `pub(crate)`.
///
/// # Errors
///
/// Returns a syntax error if the source fails to parse. Otherwise, reports
/// unsupported declarations and invalid accessor signatures together.
/// Each accessor must belong to a known node type, take only `&self` and
/// return a type that [`classify`] recognises.
pub fn read_accessors(source: &str, names: &Names) -> Result<Vec<Accessor>, Vec<String>> {
    let file = syn::parse_file(source).map_err(|e| vec![format!("{UNION_PATH}: {e}")])?;
    let mut accessors = Vec::new();
    let mut errors = Vec::new();
    // Ignoring an unfamiliar item could silently leave a public method out
    // of the lock. In particular, we don't expand macros or visit submodules.
    for item in &file.items {
        match item {
            syn::Item::Use(_) => {}
            syn::Item::Fn(f) if !is_public(&f.vis) => {}
            syn::Item::Fn(f) => errors.push(format!(
                "declare `{}` as a method on a node type or make the function private",
                f.sig.ident
            )),
            syn::Item::Const(c) if !is_public(&c.vis) => {}
            syn::Item::Static(s) if !is_public(&s.vis) => {}
            syn::Item::Struct(s) if !is_public(&s.vis) => {}
            syn::Item::Enum(e) if !is_public(&e.vis) => {}
            syn::Item::Type(t) if !is_public(&t.vis) => {}
            syn::Item::Struct(syn::ItemStruct { ident, .. })
            | syn::Item::Enum(syn::ItemEnum { ident, .. })
            | syn::Item::Type(syn::ItemType { ident, .. })
            | syn::Item::Const(syn::ItemConst { ident, .. })
            | syn::Item::Static(syn::ItemStatic { ident, .. }) => errors.push(format!(
                "move the public declaration of `{ident}` out of `union.rs`. \
                 Declare public types in `tools/astgen/src/lib.rs`"
            )),
            syn::Item::Impl(imp) => read_impl(imp, names, &mut accessors, &mut errors),
            syn::Item::Macro(m) => errors.push(format!(
                "astgen cannot inspect items declared by the `{}!` macro",
                m.mac
                    .path
                    .segments
                    .last()
                    .map_or_else(String::new, |s| s.ident.to_string())
            )),
            syn::Item::Mod(m) => errors.push(format!(
                "astgen cannot read accessors inside module `{}`",
                m.ident
            )),
            _ => errors.push(
                "unsupported item in `union.rs` (for example, a trait, union or `extern` block)"
                    .to_string(),
            ),
        }
    }
    if errors.is_empty() {
        Ok(accessors)
    } else {
        Err(errors)
    }
}

fn read_impl(
    imp: &syn::ItemImpl,
    names: &Names,
    accessors: &mut Vec<Accessor>,
    errors: &mut Vec<String>,
) {
    let Some(owner) = impl_owner(imp) else {
        errors
            .push("the type in this `impl` is not a plain type name like `ParenExpr`".to_string());
        return;
    };
    if imp.trait_.is_some() {
        errors.push(format!(
            "move the trait implementation for `{owner}` out of `union.rs`"
        ));
        return;
    }
    if !names.nodes.contains(&owner) {
        errors.push(format!(
            "cannot read `impl {owner}` because astgen has no node type named `{owner}`"
        ));
        return;
    }
    for item in &imp.items {
        match item {
            syn::ImplItem::Fn(f) if !is_public(&f.vis) => {}
            syn::ImplItem::Fn(f) => {
                let name = f.sig.ident.to_string();
                let shape = accessor_return_type(&f.sig).and_then(|ty| classify(ty, names));
                match shape {
                    Ok(shape) => accessors.push(Accessor {
                        owner: owner.clone(),
                        name,
                        shape,
                    }),
                    Err(why) => errors.push(format!("invalid accessor `{owner}::{name}`: {why}")),
                }
            }
            syn::ImplItem::Const(c) if !is_public(&c.vis) => {}
            _ => errors.push(format!(
                "only methods and private constants are allowed in `impl {owner}`"
            )),
        }
    }
}

/// The doc comment of each public method in `source`, by its type's name and its own.
///
/// # Errors
///
/// Returns a syntax error if the source fails to parse.
pub fn read_docs(source: &str) -> Result<BTreeMap<(String, String), String>, String> {
    let file = syn::parse_file(source).map_err(|e| format!("{UNION_PATH}: {e}"))?;
    let mut docs = BTreeMap::new();
    for item in &file.items {
        let syn::Item::Impl(imp) = item else { continue };
        let Some(owner) = impl_owner(imp) else {
            continue;
        };
        for item in &imp.items {
            if let syn::ImplItem::Fn(f) = item
                && is_public(&f.vis)
            {
                docs.insert((owner.clone(), f.sig.ident.to_string()), doc_of(&f.attrs));
            }
        }
    }
    Ok(docs)
}

/// The doc comment of each variant of the public enums in `source`, by its name.
///
/// # Errors
///
/// Returns a syntax error if the source fails to parse.
pub fn read_variant_docs(source: &str) -> Result<BTreeMap<String, String>, String> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    let enums = file.items.iter().filter_map(|item| match item {
        syn::Item::Enum(item) if is_public(&item.vis) => Some(item),
        _ => None,
    });
    let variants = enums.flat_map(|item| &item.variants);
    Ok(variants
        .map(|variant| (variant.ident.to_string(), doc_of(&variant.attrs)))
        .collect())
}

/// The doc comment that `attributes` hold. A paragraph is one line.
fn doc_of(attributes: &[syn::Attribute]) -> String {
    let lines: Vec<String> = attributes.iter().filter_map(doc_line).collect();
    let paragraphs = lines.split(|line| line.is_empty());
    let paragraphs: Vec<String> = paragraphs.map(|lines| lines.join(" ")).collect();
    paragraphs.join("\n")
}

/// The line of a doc comment that `attribute` is, if it is one.
fn doc_line(attribute: &syn::Attribute) -> Option<String> {
    let syn::Meta::NameValue(meta) = &attribute.meta else {
        return None;
    };
    match &meta.value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(text),
            ..
        }) if meta.path.is_ident("doc") => Some(text.value().trim().to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            nodes: ["ParenExpr", "LongIdent"].map(String::from).into(),
            enums: ["Expr"].map(String::from).into(),
            values: Default::default(),
        }
    }

    #[test]
    fn reads_only_public_methods_in_source_order() {
        let src = r#"
            use super::SyntaxNode;
            fn helper() {}
            impl ParenExpr {
                pub fn inner(&self) -> Option<Expr> { todo!() }
                fn private(&self) -> String { todo!() }
                pub(crate) fn crate_only(&self, x: u8) {}
                pub fn is_struct(&self) -> bool { todo!() }
            }
        "#;
        let read = read_accessors(src, &names()).unwrap();
        let got: Vec<String> = read
            .iter()
            .map(|a| format!("{}::{} {}", a.owner, a.name, a.shape.render()))
            .collect();
        assert_eq!(
            got,
            [
                "ParenExpr::inner option enum Expr",
                "ParenExpr::is_struct bool"
            ]
        );
    }

    #[track_caller]
    fn assert_error_mentions(src: &str, needle: &str) {
        let errors =
            read_accessors(src, &names()).expect_err("expected an error in the accessor source");
        assert!(
            errors.iter().any(|e| e.contains(needle)),
            "no error mentions {needle:?}: {errors:#?}"
        );
    }

    #[test]
    fn reports_unsupported_declarations_and_invalid_signatures() {
        assert_error_mentions(
            "impl ParenExpr { pub fn text(&self) -> &str { todo!() } }",
            "ParenExpr::text",
        );
        assert_error_mentions(
            "impl ParenExpr { pub fn nth(&self, n: usize) -> Option<Expr> { todo!() } }",
            "ParenExpr::nth",
        );
        assert_error_mentions(
            "impl ParenExpr { pub fn make() -> Option<Expr> { todo!() } }",
            "ParenExpr::make",
        );
        assert_error_mentions(
            "impl ParenExpr { pub fn go(&mut self) -> bool { todo!() } }",
            "ParenExpr::go",
        );
        assert_error_mentions(
            "impl ParenExpr { pub fn go<T>(&self) -> bool { todo!() } }",
            "ParenExpr::go",
        );
        assert_error_mentions("impl ParenExpr { pub fn go(&self) {} }", "ParenExpr::go");
        assert_error_mentions(
            "impl Unknown { pub fn go(&self) -> bool { todo!() } }",
            "Unknown",
        );
        assert_error_mentions("impl Expr { pub fn go(&self) -> bool { todo!() } }", "Expr");
        assert_error_mentions(
            "impl<T> Wrapper<T> { pub fn go(&self) -> bool { todo!() } }",
            "not a plain type name",
        );
        assert_error_mentions(
            "impl Clone for ParenExpr { fn clone(&self) -> Self { todo!() } }",
            "trait",
        );
        assert_error_mentions("pub struct Extra(SyntaxNode);", "Extra");
        assert_error_mentions("pub enum Extra { A }", "Extra");
        assert_error_mentions("ast_node!(Extra, EXTRA);", "ast_node");
        assert_error_mentions("mod inner { }", "inner");
        assert_error_mentions("pub fn free() -> bool { true }", "free");
        assert_error_mentions(
            "impl ParenExpr { pub const X: u8 = 0; }",
            "only methods and private constants",
        );
    }
}
