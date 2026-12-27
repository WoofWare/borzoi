//! The names, types and attributes of a record, as those of the copy to print.
//!
//! Each is of the tree the host gives of a file with no error, so what it has where F#
//! writes a name in these places is a word, one in backticks, or `global` at a path's start,
//! which is no name; and it is no deeper than the parser goes. Of an expression's path
//! neither is so (WoofWare/borzoi#2252).
//!
//! `borzoi-print`'s tree holds less than F# has. Each of these gives what the source says,
//! or says what there is no tree of; but for a product of units of measure written with no
//! `*`, `kg m`, which F#'s syntax has as the generic type `kg list` is one. That is printed
//! `m<kg>`, which F# refuses (FS0707, WoofWare/borzoi#1562).

use borzoi_print::names::{Ident, LongIdent};
use borzoi_print::tree::{Args, ArrayRank, Attribute, ConstructorArgs, Type};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::Version;
use borzoi_syntax_wire::v11;

/// What a tree has where a program with no error has something: the host gives no tree
/// of a file with an error.
fn whole<T>(part: Option<T>, of: &str) -> Result<T, String> {
    part.ok_or_else(|| format!("{of} is missing a part"))
}

/// The text of the identifier `token`, without the backticks that quote it.
pub fn unquoted(token: &str) -> &str {
    token
        .strip_prefix("``")
        .and_then(|token| token.strip_suffix("``"))
        .unwrap_or(token)
}

/// The name `token`, a field's or one of a path's. One in backticks is refused: the plugin
/// loses them of a namespace's and of a default's, `Default` before the field's name, and
/// what is left may be another name.
pub fn name_of_token(token: &str) -> Result<Ident, String> {
    if token.starts_with("``") {
        return Err(format!("the name {token} in backticks"));
    }
    if token == "global" {
        return Err("a path from `global`".to_owned());
    }
    Ident::new(token).map_err(|error| format!("the name {token}: {error:?}"))
}

/// The path `path`, a namespace's, a type's or an attribute's name.
pub fn long_ident(path: v11::LongIdent<'_>) -> Result<LongIdent, String> {
    let names = path.idents().map(name_of_token).collect::<Result<_, _>>()?;
    whole(Vec1::from_vec(names), "a path").map(LongIdent)
}

/// The type `ty` of a field. Parentheses are not part of one.
pub fn ty(ty: v11::Type<'_>) -> Result<Type, String> {
    use v11::Type as T;
    let part = |part: Option<T<'_>>| self::ty(whole(part, "a type")?);
    let boxed = |inner| part(inner).map(Box::new);
    let unsupported = match ty {
        T::Paren(inner) => return part(inner.inner()),
        T::LongIdent(name) => {
            return long_ident(whole(name.long_ident(), "a type")?).map(Type::Name);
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
                    v11::TupleSegment::Type(item) => items.push(self::ty(item)?),
                    v11::TupleSegment::Star(_) => {}
                    v11::TupleSegment::Slash(_) => {
                        return Err("a quotient of units of measure".to_owned());
                    }
                }
            }
            return whole(Vec2::from_vec(items), "a tuple type").map(Type::Tuple);
        }
        T::App(app) => {
            let T::LongIdent(head) = whole(app.type_name(), "a type")? else {
                return Err("type arguments given to what is no name".to_owned());
            };
            let args = app.type_args().into_iter().map(self::ty);
            return Ok(Type::App {
                head: long_ident(whole(head.long_ident(), "a type")?)?,
                args: whole(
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
        // A record with no type parameters has neither.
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
    };
    Err(unsupported.to_owned())
}

/// The attributes of `lists`, a field's, in order.
pub fn attributes<'t, V: Version>(
    lists: impl IntoIterator<Item = v11::AttributeList<'t>>,
) -> Result<Vec<Attribute<V>>, String> {
    let all = lists.into_iter().flat_map(|list| list.attributes());
    all.map(|attribute| {
        let name = long_ident(whole(attribute.type_name(), "an attribute")?)?;
        let written = || {
            let names = name.segments().iter().map(Ident::as_str);
            names.collect::<Vec<_>>().join(".")
        };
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
