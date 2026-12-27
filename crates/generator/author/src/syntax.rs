//! The names, types and attributes of a syntax tree, as those of a file to print.
//!
//! `borzoi-print`'s tree holds less than F# has. Each of these gives what the source says,
//! or says what there is no tree of; but for a product of units of measure written with no
//! `*`, `kg m`, which F#'s syntax has as the generic type `kg list` is one. That is printed
//! `m<kg>`, which F# refuses (FS0707).

use std::cell::Cell;

use borzoi_print::names::{Ident, LongIdent, TyparName};
use borzoi_print::tree::{Args, ArrayRank, Attribute, ConstructorArgs, Type};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::Version;
use borzoi_print_wire::MAX_DEPTH;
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

/// The identifier that `token` is.
///
/// # Errors
///
/// If it is none, by [`Ident::of_token`]: a path may hold a keyword or an operator, which is
/// not the name that its text would be in backticks.
pub fn ident(token: &str) -> Result<Ident, String> {
    Ident::of_token(token).ok_or_else(|| format!("`{token}`, which is read as no name"))
}

/// The path `path` spells.
///
/// # Errors
///
/// If a name in it is no [`Ident`], as an active pattern's, `(|A|_|)`, is not.
pub fn long_ident(path: v11::LongIdent<'_>) -> Result<LongIdent, String> {
    // It is not among the path's identifiers, so without it this would be another path.
    if path.active_pat_names().next().is_some() {
        return Err("the name of an active pattern".to_owned());
    }
    let names = path.idents().map(ident).collect::<Result<_, _>>()?;
    whole(Vec1::from_vec(names), "a path").map(LongIdent)
}

/// The type `ty`, of a value. Parentheses are not part of one: in the signature of an
/// abstract member they are, where `(a * b) -> c` takes a pair and `a * b -> c` takes two
/// arguments, and this reads both as the same.
///
/// # Errors
///
/// If it is of a kind that [`Type`] does not have, or is nested deeper than a file may be,
/// [`MAX_DEPTH`], or is of more parts than [`MAX_PARTS`].
pub fn ty(ty: v11::Type<'_>) -> Result<Type, String> {
    ty_within(ty, MAX_DEPTH, &Cell::new(MAX_PARTS))
}

/// The most parts, each a type, that [`ty`] reads a type of. A wire may have one node in
/// many places, which is a type for each, so its length is no bound on them. The host's
/// wire of a file has a type's node in one place.
pub const MAX_PARTS: usize = 1 << 16;

/// [`ty`], of a type of no more than `levels` levels, a pair of parentheses being one, which
/// takes a part from `parts` for each type in it.
fn ty_within<'t>(ty: v11::Type<'t>, levels: usize, parts: &Cell<usize>) -> Result<Type, String> {
    use v11::Type as T;
    let left = parts.get().checked_sub(1);
    parts.set(left.ok_or_else(|| format!("a type of more than {MAX_PARTS} parts"))?);
    let inside = levels
        .checked_sub(1)
        .ok_or_else(|| format!("a type nested deeper than {MAX_DEPTH}"))?;
    let read = |ty: T<'t>| ty_within(ty, inside, parts);
    let part = |part: Option<T<'t>>| read(whole(part, "a type")?);
    let boxed = |inner| part(inner).map(Box::new);
    let unsupported = match ty {
        T::Paren(inner) => return part(inner.inner()),
        T::LongIdent(name) => {
            return long_ident(whole(name.long_ident(), "a type")?).map(Type::Name);
        }
        T::Anon(_) => return Ok(Type::Anon),
        T::Var(var) if !var.is_head_type() => {
            let name = unquoted(whole(var.ident(), "a type variable")?);
            let name = TyparName::new(name);
            return name
                .map(Type::Var)
                .map_err(|error| format!("a type variable: {error:?}"));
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
                    v11::TupleSegment::Type(item) => items.push(read(item)?),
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
            let args = app.type_args().into_iter().map(read);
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
        T::Var(_) => "a statically resolved type variable",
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

/// The attributes of `lists`, in order.
///
/// # Errors
///
/// If one has a target or an argument.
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
