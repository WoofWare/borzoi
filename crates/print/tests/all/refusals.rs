//! The tree's refusals are a closed list, each with what it prevents.
//!
//! A tree may hold a program F#'s checker refuses with an error, so a
//! constructor in `src/tree.rs` refuses a value only where, without the
//! refusal, the tree could print a text that does not read back as the tree,
//! or a program F# silently reads as another; or, for [`StmtExpr`] alone, a
//! program F# accepts that the printer would write in a form F# refuses
//! (`AGENTS.md` states the contract). Only the constructors are held to that:
//! an error borzoi detects in a file's source, and reports, is no refusal. This group parses `src/tree.rs` and
//! holds the set of functions callable from outside it (public, a trait
//! impl's, or a public trait's provided method) that can refuse, any
//! returning a `Result` or an `Option` of their own type, to [`REFUSALS`]
//! ([`collect`] has the rule). A refusal added without a reason here fails
//! it.
//!
//! [`StmtExpr`]: borzoi_print::tree::StmtExpr

use std::collections::{BTreeMap, BTreeSet};

use quote::ToTokens;
use syn::visit::Visit;
use syn::{
    Attribute, GenericArgument, ImplItem, Item, PathArguments, ReturnType, Signature, TraitItem,
    Type, Visibility,
};

/// Each function of `src/tree.rs` callable from outside it that can refuse, as
/// `Type::function`, with what its refusal prevents.
const REFUSALS: &[(&str, &str)] = &[
    (
        "ListComp::new",
        "a body of a literal's elements, which reads back as ListBody::Elements",
    ),
    (
        "AliasPat::new",
        "a single name, which `p as (x)` reads back as AsAlias::Var",
    ),
    (
        "ArrayRank::new",
        "a rank outside 1 to 32, which F#'s grammar has not",
    ),
    (
        "ModuleDecls::new",
        "a value whose name starts `op_`, through which F# silently reads an operator",
    ),
    (
        "ModuleDecls::push",
        "a value whose name starts `op_`, through which F# silently reads an operator",
    ),
    (
        "Params::new",
        "a name F# gives a parameter it makes, or an alias the parameters spell elsewhere, \
         through which it silently reads another value",
    ),
    (
        "StmtExpr::new",
        "`a = b` in a builder and `e : t`, which F# takes bare and refuses as printed",
    ),
];

/// A type with any `Box` around it taken off.
fn unboxed(ty: &Type) -> &Type {
    if let Type::Path(p) = ty
        && let Some(last) = p.path.segments.last()
        && last.ident == "Box"
        && let PathArguments::AngleBracketed(args) = &last.arguments
        && let [GenericArgument::Type(inner)] = args.args.iter().collect::<Vec<_>>()[..]
    {
        return unboxed(inner);
    }
    ty
}

/// The last segment of a type's path, and its generic arguments' types.
fn head(ty: &Type) -> Option<(String, Vec<&Type>)> {
    let Type::Path(p) = unboxed(ty) else {
        return None;
    };
    let last = p.path.segments.last()?;
    let args = match &last.arguments {
        PathArguments::AngleBracketed(a) => a
            .args
            .iter()
            .filter_map(|g| match g {
                GenericArgument::Type(t) => Some(t),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    Some((last.ident.to_string(), args))
}

/// Whether `ty` names, anywhere in it, one of `own`.
fn mentions(ty: &Type, own: &BTreeSet<String>) -> bool {
    struct Finder<'a> {
        own: &'a BTreeSet<String>,
        found: bool,
    }
    impl<'ast> Visit<'ast> for Finder<'_> {
        fn visit_path_segment(&mut self, seg: &'ast syn::PathSegment) {
            if self.own.contains(&seg.ident.to_string()) {
                self.found = true;
            }
            syn::visit::visit_path_segment(self, seg);
        }
    }
    let mut f = Finder { own, found: false };
    f.visit_type(ty);
    f.found
}

/// Whether a signature can refuse: it returns a `Result` (by any path, or an
/// alias whose name ends `Result`), or an `Option` of a type that names one
/// of `own`.
fn can_refuse(sig: &Signature, own: &BTreeSet<String>) -> bool {
    let ReturnType::Type(_, ty) = &sig.output else {
        return false;
    };
    match head(ty) {
        Some((name, _)) if name.ends_with("Result") => true,
        Some((name, args)) if name == "Option" => args.iter().any(|a| mentions(a, own)),
        _ => false,
    }
}

/// Whether `attrs` hold `#[cfg(test)]`.
fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.parse_args::<syn::Meta>()
                .is_ok_and(|m| m.path().is_ident("test"))
    })
}

/// The type names an item list defines, and each type alias's target's.
fn defined_types(items: &[Item], out: &mut BTreeMap<String, Option<String>>) {
    for item in items {
        match item {
            Item::Struct(s) => {
                out.insert(s.ident.to_string(), None);
            }
            Item::Enum(e) => {
                out.insert(e.ident.to_string(), None);
            }
            Item::Type(t) => {
                out.insert(t.ident.to_string(), head(&t.ty).map(|(n, _)| n));
            }
            Item::Mod(m) if !is_test(&m.attrs) => {
                if let Some((_, items)) = &m.content {
                    defined_types(items, out);
                }
            }
            _ => {}
        }
    }
}

/// A type's own name and every alias of it.
fn own_names(ty: &str, types: &BTreeMap<String, Option<String>>) -> BTreeSet<String> {
    let mut own = BTreeSet::from(["Self".to_owned(), ty.to_owned()]);
    own.extend(
        types
            .iter()
            .filter(|(_, target)| target.as_deref() == Some(ty))
            .map(|(alias, _)| alias.clone()),
    );
    own
}

/// Each function in `items` callable from outside the file (public at any
/// scope, a trait impl's method, or a public trait's provided method) that
/// can refuse ([`can_refuse`]), as `Type::function` (or `function` outside
/// an `impl`). An `Option` is a refusal of its own type: in an `impl`, the
/// impl's type or an alias of it; elsewhere, any type the file defines.
/// Panics on an item macro, which could hide a function.
fn collect(items: &[Item], types: &BTreeMap<String, Option<String>>, out: &mut BTreeSet<String>) {
    let everything: BTreeSet<String> = types.keys().cloned().collect();
    for item in items {
        match item {
            Item::Fn(f) if !matches!(f.vis, Visibility::Inherited) => {
                if can_refuse(&f.sig, &everything) {
                    out.insert(f.sig.ident.to_string());
                }
            }
            Item::Impl(i) => {
                let ty = head(&i.self_ty).map(|(n, _)| n).unwrap_or_else(|| {
                    panic!("an impl of no named type: {}", i.self_ty.to_token_stream())
                });
                let own = own_names(&ty, types);
                let is_trait = i.trait_.is_some();
                for impl_item in &i.items {
                    match impl_item {
                        ImplItem::Fn(f) => {
                            let callable = is_trait || !matches!(f.vis, Visibility::Inherited);
                            if callable && can_refuse(&f.sig, &own) {
                                out.insert(format!("{ty}::{}", f.sig.ident));
                            }
                        }
                        ImplItem::Macro(m) => {
                            panic!("a macro in an impl of {ty}: {}", m.to_token_stream())
                        }
                        _ => {}
                    }
                }
            }
            Item::Trait(t) if !matches!(t.vis, Visibility::Inherited) => {
                let own = own_names(&t.ident.to_string(), types);
                for trait_item in &t.items {
                    if let TraitItem::Fn(f) = trait_item
                        && f.default.is_some()
                        && can_refuse(&f.sig, &own)
                    {
                        out.insert(format!("{}::{}", t.ident, f.sig.ident));
                    }
                }
            }
            Item::Mod(m) if !is_test(&m.attrs) => {
                if let Some((_, items)) = &m.content {
                    collect(items, types, out);
                }
            }
            Item::Macro(m) => panic!("an item macro: {}", m.to_token_stream()),
            _ => {}
        }
    }
}

/// Each function of `source` that can refuse, by [`collect`]'s rule.
fn refusing_functions(source: &str) -> BTreeSet<String> {
    let file = syn::parse_file(source).expect("src/tree.rs parses");
    let mut types = BTreeMap::new();
    defined_types(&file.items, &mut types);
    let mut out = BTreeSet::new();
    collect(&file.items, &types, &mut out);
    out
}

#[test]
fn the_tree_refuses_only_what_it_names() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tree.rs");
    let source = std::fs::read_to_string(path).expect("read src/tree.rs");
    let found = refusing_functions(&source);
    let named: BTreeSet<String> = REFUSALS.iter().map(|(f, _)| (*f).to_owned()).collect();
    assert_eq!(
        found, named,
        "the functions of src/tree.rs that can refuse are not the ones REFUSALS names"
    );
}

/// The reader finds what it is meant to: a `Result` across lines, by a
/// path or an alias, an `Option` of its own type (boxed, wrapped, in a
/// tuple or by an alias) and not of another, behind any visibility or
/// qualifier, a trait impl's, an impl nested in a module or with its brace
/// on a later line, past a parameter or a generic of function type and a
/// brace in a literal, a free function's `Option` of a type the file
/// defines; and nothing of a private function outside a trait impl or of a
/// test module.
#[test]
fn the_reader_finds_each_kind_of_refusal() {
    let source = "\
impl<V: Version> A<V> {
    pub fn new(x: u8) -> Result<Self, u8> {
        todo!()
    }
    pub fn get(&self) -> Option<Access> {
        todo!()
    }
    fn private(x: u8) -> Result<Self, u8> {
        todo!()
    }
    pub fn apply(f: impl Fn(u8) -> u8) -> std::result::Result<Self, u8> {
        todo!()
    }
}
impl B {
    pub const fn new(rank: u8) -> Option<Self> {
        todo!()
    }
    pub fn push(
        &mut self,
        x: u8,
    ) -> Result<(), u8> {
        todo!()
    }
    pub(crate) fn boxed(x: u8) -> Option<Box<B>> {
        todo!()
    }
    pub fn aliased(x: u8) -> io::Result<u8> {
        todo!()
    }
}
impl<V: Version, K: Context> C<V, K> {
    pub fn new(x: u8) -> Option<C<V, K>> {
        todo!()
    }
}
impl<F: Fn() -> u8> TryFrom<u8> for D<F> {
    type Error = u8;
    fn try_from(x: u8) -> Result<Self, u8> {
        todo!()
    }
}
impl<V> F<V>
where
    V: Version,
{
    pub fn new<G: Fn(u8) -> u8>(g: G) -> Option<
        Box<Self>,
    > {
        todo!()
    }
}
impl<V: Version> TryFrom<SomeLongTypeName<V>>
    for G<V>
{
    type Error = u8;
    fn try_from(x: SomeLongTypeName<V>) -> Result<Self, u8> {
        let s = \"}//{\";
        todo!()
    }
}
pub struct H;
type HAlias = H;
impl H {
    pub fn new(x: u8) -> Option<(HAlias, u8)> {
        let c = '}';
        todo!()
    }
}
pub fn make(x: u8) -> Option<H> {
    todo!()
}
#[cfg(test)]
mod tests {
    pub fn helper() -> Result<(), ()> {
        todo!()
    }
}
mod inner {
    impl E {
        pub fn new(x: u8) -> Option<E> {
            todo!()
        }
    }
    fn helper() -> Result<(), ()> {
        todo!()
    }
}
";
    let found: Vec<String> = refusing_functions(source).into_iter().collect();
    assert_eq!(
        found,
        [
            "A::apply",
            "A::new",
            "B::aliased",
            "B::boxed",
            "B::new",
            "B::push",
            "C::new",
            "D::try_from",
            "E::new",
            "F::new",
            "G::try_from",
            "H::new",
            "make",
        ]
    );
}
