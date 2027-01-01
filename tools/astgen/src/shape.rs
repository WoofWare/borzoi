//! Describe the Rust types that an accessor can return or an enum field
//! can hold. Astgen calls each description a *shape*.
//!
//! For example, `ParenExpr::inner` returns `Option<Expr>`. The lock file
//! records this as `option enum Expr`. The word `option` describes the
//! container and `enum Expr` identifies the type of its contents.
//!
//! ```
//! use borzoi_astgen::shape::{Names, classify_str, parse_shape};
//!
//! let mut names = Names::default();
//! names.enums.insert("Expr".to_owned());
//! let shape = classify_str("Option<Expr>", &names).unwrap();
//! assert_eq!(shape.render(), "option enum Expr");
//! assert_eq!(parse_shape("option enum Expr").unwrap(), shape);
//! ```
//!
//! Astgen uses the shape to convert an accessor's result to the types for
//! the requested F# version. For example, for F# 11 it converts the `Expr`
//! inside `Some` to `v11::Expr`. An accessor that returns `bool` needs no
//! conversion. See `docs/ast-versioning-plan.md` (D4).

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Types declared in a syntax tree API, grouped by how they represent syntax.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Names {
    /// Types that wrap a syntax node, such as `ParenExpr`.
    pub nodes: BTreeSet<String>,
    /// Dispatch enums such as `Expr`. Each variant holds one node.
    pub enums: BTreeSet<String>,
    /// Enums that describe values computed by accessors, such as `TyparDeclsForm`.
    pub values: BTreeSet<String>,
}

impl Names {
    fn elem_for(&self, name: &str) -> Option<Elem> {
        if self.nodes.contains(name) {
            Some(Elem::Node(name.to_string()))
        } else if self.enums.contains(name) {
            Some(Elem::Enum(name.to_string()))
        } else if self.values.contains(name) {
            Some(Elem::Value(name.to_string()))
        } else {
            None
        }
    }

    /// Returns true if each node or enum in `shape` is declared in the right group.
    /// For example, `enum Expr` requires `Expr` in [`Names::enums`].
    pub fn resolves(&self, shape: &Shape) -> bool {
        shape.elem().leaves().iter().all(|elem| match elem {
            Elem::Node(n) => self.nodes.contains(n),
            Elem::Enum(n) => self.enums.contains(n),
            Elem::Value(n) => self.values.contains(n),
            _ => true,
        })
    }
}

/// A single type that can appear on its own or inside a container.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Elem {
    /// A node type such as `LongIdent`.
    Node(String),
    /// A dispatch enum such as `Expr`.
    Enum(String),
    /// A value enum such as `TyparDeclsForm`.
    Value(String),
    /// `SyntaxToken`.
    Token,
    /// `bool`.
    Bool,
    /// `usize`.
    Usize,
    /// `i32`.
    I32,
    /// `TextRange`.
    TextRange,
    /// `&'static str`.
    StaticStr,
    /// `String`: text that an accessor makes, where a token would not do.
    String,
    /// A tuple of two or more elements.
    Tuple(Vec<Elem>),
}

/// An [`Elem`] with at most one container. For example, wrapping `Expr` in
/// a vector is valid. Astgen rejects nested containers such as `Vec<Option<Expr>>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Shape {
    /// The element itself.
    One(Elem),
    /// `Option<_>`.
    Option(Elem),
    /// `impl Iterator<Item = _>` (with or without a `+ '_` bound).
    Iter(Elem),
    /// `Vec<_>`.
    Vec(Elem),
}

impl Elem {
    /// Returns this element in a list. For a tuple, returns all its non-tuple
    /// elements in order, including those in nested tuples.
    pub fn leaves(&self) -> Vec<&Elem> {
        match self {
            Elem::Tuple(items) => items.iter().flat_map(Elem::leaves).collect(),
            other => vec![other],
        }
    }

    fn render(&self, out: &mut String) {
        match self {
            Elem::Node(n) => write!(out, "node {n}").unwrap(),
            Elem::Enum(n) => write!(out, "enum {n}").unwrap(),
            Elem::Value(n) => write!(out, "value {n}").unwrap(),
            Elem::Token => out.push_str("token"),
            Elem::Bool => out.push_str("bool"),
            Elem::Usize => out.push_str("usize"),
            Elem::I32 => out.push_str("i32"),
            Elem::TextRange => out.push_str("text-range"),
            Elem::StaticStr => out.push_str("static-str"),
            Elem::String => out.push_str("string"),
            Elem::Tuple(items) => {
                out.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.render(out);
                }
                out.push(')');
            }
        }
    }
}

impl Shape {
    /// Returns the element type, ignoring any surrounding container.
    pub fn elem(&self) -> &Elem {
        match self {
            Shape::One(e) | Shape::Option(e) | Shape::Iter(e) | Shape::Vec(e) => e,
        }
    }

    /// Returns the text to write in a lock file. For example, an iterator
    /// over expressions becomes `iter enum Expr`.
    pub fn render(&self) -> String {
        let mut out = String::new();
        self.render_into(&mut out);
        out
    }

    pub(crate) fn render_into(&self, out: &mut String) {
        match self {
            Shape::One(_) => {}
            Shape::Option(_) => out.push_str("option "),
            Shape::Iter(_) => out.push_str("iter "),
            Shape::Vec(_) => out.push_str("vec "),
        }
        self.elem().render(out);
    }
}

/// Accepts either a bare name or one with exactly the given prefix.
/// For instance, with `["crate", "syntax"]`, both `Expr` and
/// `crate::syntax::Expr` yield the segment `Expr`.
fn type_segment<'a>(ty: &'a syn::TypePath, prefixes: &[&str]) -> Option<&'a syn::PathSegment> {
    if ty.qself.is_some() || ty.path.leading_colon.is_some() {
        return None;
    }
    let segments: Vec<&syn::PathSegment> = ty.path.segments.iter().collect();
    let (last, init) = segments.split_last()?;
    let plain = |s: &&syn::PathSegment| matches!(s.arguments, syn::PathArguments::None);
    let prefix_ok = init.is_empty()
        || (init.len() == prefixes.len()
            && init.iter().all(plain)
            && init.iter().zip(prefixes).all(|(s, p)| s.ident == p));
    prefix_ok.then_some(*last)
}

/// Returns `T` if the argument list contains just one type, as in `Vec<T>`.
fn single_type_arg(segment: &syn::PathSegment) -> Option<&syn::Type> {
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    let mut iter = args.args.iter();
    match (iter.next(), iter.next()) {
        (Some(syn::GenericArgument::Type(t)), None) => Some(t),
        _ => None,
    }
}

/// Identifies a scalar, syntax type or tuple in a Rust signature.
fn classify_elem(ty: &syn::Type, names: &Names) -> Result<Elem, String> {
    match ty {
        syn::Type::Path(p) => {
            let Some(segment) = type_segment(p, &["crate", "syntax"]) else {
                return Err(
                    "expected a type name such as `Expr` or `crate::syntax::Expr`".to_string(),
                );
            };
            if !matches!(segment.arguments, syn::PathArguments::None) {
                return Err(format!(
                    "type arguments are unsupported on element type `{}`",
                    segment.ident
                ));
            }
            let name = segment.ident.to_string();
            let elem = match name.as_str() {
                "SyntaxToken" => Some(Elem::Token),
                "bool" => Some(Elem::Bool),
                "usize" => Some(Elem::Usize),
                "i32" => Some(Elem::I32),
                "TextRange" => Some(Elem::TextRange),
                "String" => Some(Elem::String),
                _ => names.elem_for(&name),
            };
            elem.ok_or_else(|| {
                format!(
                    "unknown type `{name}`. Check the syntax tree declarations in \
                     `tools/astgen/src/lib.rs` and the supported types in `shape.rs`"
                )
            })
        }
        syn::Type::Reference(r)
            if r.mutability.is_none()
                && r.lifetime.as_ref().is_some_and(|l| l.ident == "static") =>
        {
            match &*r.elem {
                syn::Type::Path(p)
                    if type_segment(p, &[]).is_some_and(|s| {
                        s.ident == "str" && matches!(s.arguments, syn::PathArguments::None)
                    }) =>
                {
                    Ok(Elem::StaticStr)
                }
                _ => Err("the only supported reference type is `&'static str`".to_string()),
            }
        }
        syn::Type::Tuple(t) if t.elems.len() >= 2 => t
            .elems
            .iter()
            .map(|e| classify_elem(e, names))
            .collect::<Result<Vec<_>, _>>()
            .map(Elem::Tuple),
        _ => Err("unsupported element type (see `tools/astgen/src/shape.rs`)".into()),
    }
}

/// Extracts `T` from `impl Iterator<Item = T>`. Lifetime bounds are allowed.
fn iterator_item(
    bounds: &syn::punctuated::Punctuated<syn::TypeParamBound, syn::Token![+]>,
) -> Result<&syn::Type, String> {
    let mut item = None;
    for bound in bounds {
        match bound {
            syn::TypeParamBound::Lifetime(_) => {}
            syn::TypeParamBound::Trait(t)
                if item.is_none()
                    && matches!(t.modifier, syn::TraitBoundModifier::None)
                    && t.lifetimes.is_none() =>
            {
                let [segment] = t.path.segments.iter().collect::<Vec<_>>()[..] else {
                    return Err("expected the unqualified trait name `Iterator`".to_string());
                };
                if segment.ident != "Iterator" || t.path.leading_colon.is_some() {
                    return Err(format!(
                        "expected `impl Iterator<Item = T>`, found `impl {}`",
                        segment.ident
                    ));
                }
                let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
                    return Err("specify the item type as `impl Iterator<Item = T>`".to_string());
                };
                let [syn::GenericArgument::AssocType(assoc)] =
                    args.args.iter().collect::<Vec<_>>()[..]
                else {
                    return Err("expected only `Item = T` inside `Iterator<...>`".to_string());
                };
                if assoc.ident != "Item" || assoc.generics.is_some() {
                    return Err("expected only `Item = T` inside `Iterator<...>`".to_string());
                }
                item = Some(&assoc.ty);
            }
            _ => {
                return Err(
                    "only lifetime bounds can accompany `impl Iterator<Item = T>`".to_string(),
                );
            }
        }
    }
    item.ok_or_else(|| "expected an `Iterator` bound on the `impl` type".to_string())
}

/// Identifies the shape of a Rust type parsed by `syn`.
///
/// # Errors
///
/// Returns an error for unsupported types, including nested containers
/// and syntax tree types missing from `names`.
pub fn classify(ty: &syn::Type, names: &Names) -> Result<Shape, String> {
    match ty {
        syn::Type::ImplTrait(imp) => {
            let item = iterator_item(&imp.bounds)?;
            classify_elem(item, names).map(Shape::Iter)
        }
        syn::Type::Path(p) => {
            if let Some(segment) = type_segment(p, &[]) {
                let container = segment.ident.to_string();
                if container == "Option" || container == "Vec" {
                    let inner = single_type_arg(segment).ok_or_else(|| {
                        format!("`{container}` requires exactly one type argument")
                    })?;
                    let elem = classify_elem(inner, names)?;
                    return Ok(if container == "Option" {
                        Shape::Option(elem)
                    } else {
                        Shape::Vec(elem)
                    });
                }
            }
            classify_elem(ty, names).map(Shape::One)
        }
        _ => classify_elem(ty, names).map(Shape::One),
    }
}

/// Parses a Rust type such as `Option<Expr>` and identifies its shape.
///
/// # Errors
///
/// Returns an error for invalid Rust syntax or a type that [`classify`]
/// does not support.
pub fn classify_str(ty: &str, names: &Names) -> Result<Shape, String> {
    let parsed: syn::Type =
        syn::parse_str(ty).map_err(|e| format!("`{ty}` is not a Rust type: {e}"))?;
    classify(&parsed, names)
}

/// A word or punctuation mark in a lock file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tok<'a> {
    Word(&'a str),
    Punct(char),
}

pub(crate) fn tokenize(text: &str) -> Result<Vec<Tok<'_>>, String> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, ch) in text.char_indices() {
        let word_char = ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';
        if word_char {
            start.get_or_insert(i);
            continue;
        }
        if let Some(s) = start.take() {
            out.push(Tok::Word(&text[s..i]));
        }
        match ch {
            ' ' => {}
            '(' | ')' | '{' | '}' | ',' | '=' => out.push(Tok::Punct(ch)),
            _ => return Err(format!("unexpected {ch:?} in {text:?}")),
        }
    }
    if let Some(s) = start {
        out.push(Tok::Word(&text[s..]));
    }
    Ok(out)
}

/// Tracks the next token to read in a shape or an enum variant's fields.
pub(crate) struct Cursor<'a> {
    pub(crate) toks: Vec<Tok<'a>>,
    pub(crate) pos: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn peek(&self) -> Option<Tok<'a>> {
        self.toks.get(self.pos).copied()
    }

    pub(crate) fn next(&mut self) -> Result<Tok<'a>, String> {
        let tok = self.peek().ok_or("unexpected end of lock field")?;
        self.pos += 1;
        Ok(tok)
    }

    pub(crate) fn word(&mut self) -> Result<&'a str, String> {
        match self.next()? {
            Tok::Word(w) => Ok(w),
            Tok::Punct(p) => Err(format!("expected a word, found {p:?}")),
        }
    }

    pub(crate) fn punct(&mut self, want: char) -> Result<(), String> {
        match self.next()? {
            Tok::Punct(p) if p == want => Ok(()),
            other => Err(format!("expected {want:?}, found {other:?}")),
        }
    }

    pub(crate) fn at_end(&self) -> bool {
        self.pos == self.toks.len()
    }
}

fn type_name(word: &str) -> Result<String, String> {
    let ok = word.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(word.to_string())
    } else {
        Err(format!("{word:?} is not a type name"))
    }
}

fn parse_elem(cur: &mut Cursor<'_>) -> Result<Elem, String> {
    match cur.next()? {
        Tok::Word("node") => Ok(Elem::Node(type_name(cur.word()?)?)),
        Tok::Word("enum") => Ok(Elem::Enum(type_name(cur.word()?)?)),
        Tok::Word("value") => Ok(Elem::Value(type_name(cur.word()?)?)),
        Tok::Word("token") => Ok(Elem::Token),
        Tok::Word("bool") => Ok(Elem::Bool),
        Tok::Word("usize") => Ok(Elem::Usize),
        Tok::Word("i32") => Ok(Elem::I32),
        Tok::Word("text-range") => Ok(Elem::TextRange),
        Tok::Word("static-str") => Ok(Elem::StaticStr),
        Tok::Word("string") => Ok(Elem::String),
        Tok::Punct('(') => {
            let mut items = vec![parse_elem(cur)?];
            while cur.peek() == Some(Tok::Punct(',')) {
                cur.next()?;
                items.push(parse_elem(cur)?);
            }
            cur.punct(')')?;
            if items.len() < 2 {
                return Err("expected at least two types in the tuple".to_string());
            }
            Ok(Elem::Tuple(items))
        }
        other => Err(format!("expected an element type, found {other:?}")),
    }
}

pub(crate) fn parse_shape_at(cur: &mut Cursor<'_>) -> Result<Shape, String> {
    let wrap: fn(Elem) -> Shape = match cur.peek() {
        Some(Tok::Word("option")) => Shape::Option,
        Some(Tok::Word("iter")) => Shape::Iter,
        Some(Tok::Word("vec")) => Shape::Vec,
        _ => return parse_elem(cur).map(Shape::One),
    };
    cur.next()?;
    parse_elem(cur).map(wrap)
}

/// Parses one type description from a lock file, such as `option enum Expr`.
/// Use [`Names::resolves`] to check that the lock declares the types it names.
///
/// # Errors
///
/// Returns an error if the description is malformed or extra tokens follow it.
pub fn parse_shape(text: &str) -> Result<Shape, String> {
    let mut cur = Cursor {
        toks: tokenize(text)?,
        pos: 0,
    };
    let shape = parse_shape_at(&mut cur)?;
    if !cur.at_end() {
        return Err(format!("trailing text after the shape in {text:?}"));
    }
    Ok(shape)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            nodes: ["LongIdent", "ParenType"].map(String::from).into(),
            enums: ["Expr", "Type"].map(String::from).into(),
            values: ["TupleSegment"].map(String::from).into(),
        }
    }

    #[track_caller]
    fn lock_text_for(ty: &str) -> String {
        classify_str(ty, &names())
            .unwrap_or_else(|e| panic!("{ty}: {e}"))
            .render()
    }

    #[test]
    fn supported_rust_types_have_stable_lock_representations() {
        for (ty, want) in [
            ("bool", "bool"),
            ("usize", "usize"),
            ("Option<i32>", "option i32"),
            ("Option<Expr>", "option enum Expr"),
            ("Option<LongIdent>", "option node LongIdent"),
            ("Option<SyntaxToken>", "option token"),
            ("Option<String>", "option string"),
            ("Option<crate::syntax::TextRange>", "option text-range"),
            (
                "Option<(&'static str, crate::syntax::TextRange)>",
                "option (static-str, text-range)",
            ),
            ("impl Iterator<Item = Type> + '_", "iter enum Type"),
            ("impl Iterator<Item = Type>", "iter enum Type"),
            ("impl Iterator<Item = SyntaxToken> + '_", "iter token"),
            ("Vec<TupleSegment>", "vec value TupleSegment"),
            ("TupleSegment", "value TupleSegment"),
        ] {
            assert_eq!(lock_text_for(ty), want, "{ty}");
            assert_eq!(parse_shape(want).unwrap().render(), want);
        }
    }

    #[test]
    fn rejects_unsupported_rust_types() {
        for ty in [
            "&str",
            "Option<Option<Expr>>",
            "Vec<Vec<Type>>",
            "impl DoubleEndedIterator<Item = Type>",
            "impl Iterator<Item = Type> + Clone",
            "Box<dyn Iterator<Item = Type>>",
            "Unknown",
            "Option<Unknown>",
            "other::LongIdent",
            "()",
            "(Expr,)",
            "&'static Expr",
        ] {
            assert!(classify_str(ty, &names()).is_err(), "{ty} was classified");
        }
    }

    #[test]
    fn rejects_invalid_shapes_in_lock_files() {
        for text in [
            "",
            "option",
            "option option token",
            "node",
            "node Bad-Name",
            "(token)",
            "(token, bool",
            "token token",
            "str",
        ] {
            assert!(parse_shape(text).is_err(), "{text:?} parsed");
        }
    }
}
