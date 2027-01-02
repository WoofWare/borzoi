//! Converts a record's names, field types and attributes from the host's F#
//! syntax tree to the tree that `borzoi-print` uses to generate code.
//!
//! Only use these functions on declarations in a file the host parsed without
//! errors. In these declarations, each name is an identifier, a quoted
//! identifier or the keyword `global`, and the parser limits the nesting depth.
//! Neither guarantee holds for paths in expressions (WoofWare/borzoi#2252).
//!
//! Unsupported syntax usually produces an error here. One exception is a
//! product of units of measure written without `*`. For example, `kg m` has
//! the same syntax as a generic type like `int list`. The printer produces
//! `m<kg>`, which F# rejects (FS0707, WoofWare/borzoi#1562).

use borzoi_print::names::{EntityRef, Ident, LongIdent};
use borzoi_print::tree::{Args, ArrayRank, Attribute, ConstructorArgs, Type};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::Version;
use borzoi_syntax_wire::v11;

/// Reports a missing part of a syntax node that should be complete after parsing.
fn required<T>(part: Option<T>, of: &str) -> Result<T, String> {
    part.ok_or_else(|| format!("{of} is missing a part"))
}

/// Removes the surrounding pairs of backticks from a quoted identifier.
/// Returns an unquoted identifier unchanged.
pub fn unquoted(token: &str) -> &str {
    token
        .strip_prefix("``")
        .and_then(|token| token.strip_suffix("``"))
        .unwrap_or(token)
}

/// Converts a field name or one part of a qualified name to an identifier.
/// Rejects quoted identifiers and the keyword `global`.
pub fn identifier(token: &str) -> Result<Ident, String> {
    // Myriad drops backticks from namespace names and default members.
    // For example, the default member for a field named ``a.b`` would
    // become Defaulta.b, which F# reads as two names.
    if token.starts_with("``") {
        return Err(format!("the name {token} in backticks"));
    }
    if token == GLOBAL {
        return Err("`global` where a name should be".to_owned());
    }
    Ident::new(token).map_err(|error| format!("the name {token}: {error:?}"))
}

/// The keyword that a full name can start with. A name like that in backticks is
/// an ordinary name.
const GLOBAL: &str = "global";

/// Converts the name of a declaration, preserving all its qualifiers.
pub fn long_ident(path: v11::LongIdent<'_>) -> Result<LongIdent, String> {
    names(path.idents())
}

/// Converts the name of a type or an attribute, preserving all its qualifiers
/// and a `global.` before them.
fn entity_ref(path: v11::LongIdent<'_>) -> Result<EntityRef, String> {
    let mut idents = path.idents().peekable();
    if idents.next_if_eq(&GLOBAL).is_some() {
        names(idents).map(EntityRef::Global)
    } else {
        names(idents).map(EntityRef::Plain)
    }
}

fn names<'t>(tokens: impl Iterator<Item = &'t str>) -> Result<LongIdent, String> {
    let names = tokens.map(identifier).collect::<Result<_, _>>()?;
    required(Vec1::from_vec(names), "a path").map(LongIdent)
}

/// Converts a field type to the printer's syntax tree. The resulting tree
/// preserves the grouping of nested types but omits parentheses.
pub fn field_type(ty: v11::Type<'_>) -> Result<Type, String> {
    use v11::Type as T;
    let part = |part: Option<T<'_>>| field_type(required(part, "a type")?);
    let boxed = |inner| part(inner).map(Box::new);
    let unsupported = match ty {
        T::Paren(inner) => return part(inner.inner()),
        T::LongIdent(name) => {
            return entity_ref(required(name.long_ident(), "a type")?).map(Type::Name);
        }
        T::Fun(function) => {
            return Ok(Type::Fun {
                arg: boxed(function.arg())?,
                ret: boxed(function.ret())?,
            });
        }
        T::Tuple(tuple) if !tuple.is_struct() => {
            let mut items = Vec::new();
            for segment in tuple.segments() {
                match segment {
                    v11::TupleSegment::Type(item) => items.push(field_type(item)?),
                    v11::TupleSegment::Star(_) => {}
                    v11::TupleSegment::Slash(_) => {
                        return Err("a quotient of units of measure".to_owned());
                    }
                }
            }
            return required(Vec2::from_vec(items), "a tuple type").map(Type::Tuple);
        }
        T::App(app) => {
            let head = match required(app.type_name(), "a type")? {
                T::LongIdent(head) => head,
                hidden @ T::Unsupported(_) => return field_type(hidden),
                _ => return Err("type arguments must follow a named type".to_owned()),
            };
            let args = app.type_args().into_iter().map(field_type);
            return Ok(Type::App {
                head: entity_ref(required(head.long_ident(), "a type")?)?,
                args: required(
                    Vec1::from_vec(args.collect::<Result<_, _>>()?),
                    "a generic type",
                )?,
            });
        }
        T::Array(array) => {
            let rank = u8::try_from(array.rank()).ok().and_then(ArrayRank::new);
            return Ok(Type::Array {
                rank: rank.ok_or_else(|| format!("an array of rank {}", array.rank()))?,
                elem: boxed(array.element_type())?,
            });
        }
        T::Tuple(_) => "a struct tuple type",
        // The record has no type parameters to bind these variables.
        T::Var(_) => "a type variable",
        T::Anon(_) => "a type `_`",
        T::AnonRecd(_) => "an anonymous record type",
        T::Constrained(_) | T::Hash(_) | T::Intersection(_) => "a type with a constraint",
        T::LongIdentApp(_) => "a type inside a generic type",
        T::MeasurePower(_) => "a power of a unit of measure",
        T::SignatureParameter(_) => "a named parameter's type",
        T::StaticConst(_)
        | T::StaticConstExpr(_)
        | T::StaticConstNamed(_)
        | T::StaticConstNull(_) => "a constant in a type",
        T::WithNull(_) => "a type with `null`",
        T::Unsupported(hidden) => {
            return Err(format!("syntax that F# 11 doesn't have: {}", hidden.what()));
        }
    };
    Err(unsupported.to_owned())
}

/// Copies a field's attributes in source order. An explicit attribute
/// target or argument makes the entire field unsupported.
pub fn attributes<'t, V: Version>(
    lists: impl IntoIterator<Item = v11::AttributeList<'t>>,
) -> Result<Vec<Attribute<V>>, String> {
    let all = lists.into_iter().flat_map(|list| list.attributes());
    all.map(|attribute| {
        let path = required(attribute.type_name(), "an attribute")?;
        let name = entity_ref(path)?;
        let written = || path.idents().collect::<Vec<_>>().join(".");
        if attribute.target().is_some() {
            return Err(format!("a target of the attribute {}", written()));
        }
        if attribute.arg().is_some() {
            return Err(format!("an argument of the attribute {}", written()));
        }
        Ok(Attribute {
            name,
            args: ConstructorArgs::List(Args::Empty),
        })
    })
    .collect()
}
