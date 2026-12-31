//! Format .NET types and members for an F# reader, for example in a hover.
//!
//! Use [`format_type`] for a type expression such as `int list`, `string ->
//! bool` or `Dictionary<int, string>.Enumerator`. Use [`format_member`] for a
//! signature and [`format_entity_header`] for the start of a declaration.
//!
//! The output uses short names and F# aliases. It omits some metadata, so two
//! different types can look alike. For example, an array with explicit bounds
//! such as `T[2..5, *]` displays as `T[,]`. For comparison with F# Compiler
//! Service output, use the normaliser in `test_support`.

use crate::model::{
    ArgGroups, Augmentation, ConstantValue, Entity, EntityKind, Event, Field, IndexParameter,
    Member, MethodLike, Nullability, NullableType, ParamDefault, Parameter, Primitive, Property,
    TypeParameter, TypeRef,
};

/// The type and method parameters available when printing a type. These give
/// [`TypeRef::Var`] a name such as `'T`.
pub struct TyparScope<'a> {
    pub type_typars: &'a [TypeParameter],
    pub method_typars: &'a [TypeParameter],
}

impl<'a> TyparScope<'a> {
    /// Pass the enclosing type's parameters first and the method's parameters
    /// second. Outside a method, pass an empty second slice.
    pub fn new(type_typars: &'a [TypeParameter], method_typars: &'a [TypeParameter]) -> Self {
        Self {
            type_typars,
            method_typars,
        }
    }

    /// Returns an empty scope. Variables then appear as placeholders, such as
    /// `'?0` for a type parameter or `'?M0` for a method parameter.
    pub fn empty() -> TyparScope<'static> {
        TyparScope {
            type_typars: &[],
            method_typars: &[],
        }
    }

    /// Returns the F# name of the parameter at `index`, or a placeholder if the
    /// index is out of range.
    fn var_name(&self, index: u16, is_method: bool) -> String {
        let list = if is_method {
            self.method_typars
        } else {
            self.type_typars
        };
        match list.get(index as usize) {
            Some(tp) => format!("'{}", tp.name),
            None => format!("'?{}{}", if is_method { "M" } else { "" }, index),
        }
    }
}

/// Words the F# lexer treats specially. Use `keywordList` in `LexHelpers.fs` as
/// the reference. The shorter tooltip list omits reserved words such as
/// `fixed`, `mod` and `tailcall`, as well as `_`. The lexer also recognises
/// source-location literals and synthetic tokens. Names containing `!` already
/// fail the identifier check.
const FSHARP_LEXER_WORDS: &[&str] = &[
    "_",
    "__LINE__",
    "__SOURCE_DIRECTORY__",
    "__SOURCE_FILE__",
    "__token_OBLOCKSEP",
    "__token_ODECLEND",
    "__token_ODO",
    "__token_OELSE",
    "__token_OEND",
    "__token_OLET",
    "__token_OTHEN",
    "__token_OWITH",
    "__token_constraint",
    "abstract",
    "and",
    "as",
    "assert",
    "base",
    "begin",
    "break",
    "checked",
    "class",
    "component",
    "const",
    "constraint",
    "continue",
    "default",
    "delegate",
    "do",
    "done",
    "downcast",
    "downto",
    "elif",
    "else",
    "end",
    "exception",
    "extern",
    "false",
    "finally",
    "fixed",
    "for",
    "fori",
    "fun",
    "function",
    "global",
    "if",
    "in",
    "include",
    "inherit",
    "inline",
    "interface",
    "internal",
    "lazy",
    "let",
    "match",
    "member",
    "mixin",
    "mod",
    "module",
    "mutable",
    "namespace",
    "new",
    "null",
    "of",
    "open",
    "or",
    "override",
    "parallel",
    "params",
    "private",
    "process",
    "protected",
    "public",
    "pure",
    "rec",
    "return",
    "sealed",
    "sig",
    "static",
    "struct",
    "tailcall",
    "then",
    "to",
    "trait",
    "true",
    "try",
    "type",
    "upcast",
    "use",
    "val",
    "virtual",
    "void",
    "when",
    "while",
    "with",
    "yield",
];
/// Formats one identifier for display in F# source. Pass the name as stored in
/// metadata, without any surrounding quotes. For example, `Count` stays
/// unchanged and `Circle Case` gets double backticks at each end.
///
/// Keywords, active patterns and non-ASCII names also get quotes. A name
/// containing two consecutive backticks has no faithful F# spelling. The result
/// still shows the original text inside quotes.
///
/// For a value or member that might be an operator, use
/// [`format_fsharp_value_name`]. For a qualified name, use [`join_quoted`].
pub fn format_fsharp_name(name: &str) -> std::borrow::Cow<'_, str> {
    if is_writable_bare(name) {
        std::borrow::Cow::Borrowed(name)
    } else {
        std::borrow::Cow::Owned(format!("``{name}``"))
    }
}

/// Formats a value or member name for display. For example, `op_Addition`
/// becomes `(+)`. Other names follow [`format_fsharp_name`] when
/// [`operator_display_name`](crate::op_name::operator_display_name) finds no
/// operator.
pub fn format_fsharp_value_name(name: &str) -> std::borrow::Cow<'_, str> {
    match crate::op_name::operator_display_name(name) {
        Some(shown) => std::borrow::Cow::Owned(shown),
        None => format_fsharp_name(name),
    }
}

/// Join the parts of a qualified name with dots. Only the parts that
/// need quoting get double backticks.
///
/// ```
/// use borzoi_assembly::join_quoted;
///
/// assert_eq!(join_quoted(["Ns", "Odd Type"]), "Ns.``Odd Type``");
/// ```
pub fn join_quoted<'a>(segments: impl IntoIterator<Item = &'a str>) -> String {
    segments
        .into_iter()
        .map(|segment| format_fsharp_name(segment).into_owned())
        .collect::<Vec<_>>()
        .join(".")
}

/// Whether [`format_fsharp_name`] may emit `name` without backticks.
fn is_writable_bare(name: &str) -> bool {
    if FSHARP_LEXER_WORDS.contains(&name) {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    // Rust considers ² in A² alphanumeric. F# doesn't accept it there.
    // Quote non-ASCII names so we don't need to reproduce the F# lexer.
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c == '\'' || c.is_ascii_alphanumeric())
}

/// Formats a type as an F# expression. Type arguments and array elements keep
/// their nullable annotations. For example, an array of nullable strings
/// displays as `string?[]`. A [`TypeRef`] has no annotation for the outermost
/// type. If you have that annotation, use [`format_nullable_type`].
pub fn format_type(ty: &TypeRef, scope: &TyparScope) -> String {
    render(ty, scope).0
}

/// Formats a type with its nullable reference annotation.
/// [`Nullability::Annotated`] adds a question mark, as in `string?` or `(int
/// list)?`. For a managed reference the annotation applies to the value, as in
/// `byref<string?>`. Other annotations give the same output as [`format_type`].
pub fn format_nullable_type(nt: &NullableType, scope: &TyparScope) -> String {
    render_nullable(nt, scope).0
}

/// Why [`format_member`] cannot render a member's signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureUnknown {
    /// The reader couldn't match the F# argument groups to the IL parameters.
    /// For example, two parameters could be one tuple or two curried arguments.
    ArgGroupsUnknown,
    /// The reader couldn't tell which type parameters belong to the extension
    /// and which belong to the type it extends.
    TargetTyparsUnknown,
}

/// Formats a one-line F# signature, such as `static member WriteLine: value:
/// string -> unit`. Pass the declaring type or module as `owner` so the
/// formatter can name its type parameters and choose between `member`, `val`
/// and `new`.
///
/// For example, `let f a (b, c) = …` can display as `val f: a: int -> b: int *
/// c: int -> int`. Parentheses distinguish a function result from another
/// argument group, as in `val f: a: int -> (int -> int)`.
///
/// An optional F# parameter appears as `?name: T`. A .NET optional parameter
/// shows its default (`name: int = 5`) or `[<Optional>]`. Display the
/// `required` and `extension` flags separately if needed.
///
/// Returns [`SignatureUnknown`] when the argument groups or an extension's own
/// type parameters are ambiguous. Use [`format_member_untyped`] when you can't
/// rely on the types.
pub fn format_member(member: &Member, owner: &Entity) -> Result<String, SignatureUnknown> {
    match member {
        Member::Method(m) => format_method(m, owner),
        Member::Field(f) => Ok(format_field(f, owner)),
        Member::Property(p) => Ok(format_property(p, owner)),
        Member::Event(e) => Ok(format_event(e, owner)),
    }
}

/// Shows a member's name and modifiers without any types, as in `member Count
/// with get`, `val mutable x` or `new`.
///
/// Use this when the IL signature may have lost information. For example,
/// `float<m>` looks like an ordinary `float64` in IL and a measure parameter
/// can disappear altogether.
pub fn format_member_untyped(member: &Member, owner: &Entity) -> String {
    let module = owner.kind == EntityKind::Module;
    match member {
        Member::Method(m) => {
            if m.is_constructor {
                return "new".to_string();
            }
            let name = format_fsharp_value_name(m.source_name.as_deref().unwrap_or(&m.name));
            match m.module_value {
                Some(mv) if mv.is_mutable => format!("val mutable {name}"),
                _ => format!("{} {name}", method_keyword(m, owner)),
            }
        }
        Member::Field(f) => format!("{}{}", field_prefix(f), format_fsharp_name(field_name(f))),
        Member::Property(p) if module => {
            let mutable = if p.has_setter { "mutable " } else { "" };
            format!(
                "val {mutable}{}",
                format_fsharp_value_name(property_name(p))
            )
        }
        Member::Property(p) => format!(
            "{} {}{}",
            property_keyword(p),
            format_fsharp_name(property_name(p)),
            property_accessors(p)
        ),
        Member::Event(e) => format!(
            "[<CLIEvent>] {} {}",
            if e.is_static {
                "static member"
            } else {
                "member"
            },
            format_fsharp_name(&e.name)
        ),
    }
}

/// Formats the start of an F# declaration, such as `type List<'T>`, `module
/// Operators`, `exception MyError` or `[<Measure>] type kg`. The result uses
/// the short source name and includes attributes such as `[<Struct>]` and
/// `[<AutoOpen>]`.
///
/// Supply the namespace separately. Check [`Entity::kind`] if you need to
/// distinguish declarations that all start with `type`, such as records and
/// unions.
pub fn format_entity_header(entity: &Entity) -> String {
    let mut attrs: Vec<&str> = Vec::new();
    if entity.kind == EntityKind::Measure {
        attrs.push("Measure");
    }
    // `[<Struct>]` conveys the value-type-ness the `type` keyword can't — for a
    // plain struct and for `[<Struct>]` records/unions. An enum is already a
    // value type and `[<Struct>]` is not valid on it.
    if entity.is_struct && entity.kind != EntityKind::Enum {
        attrs.push("Struct");
    }
    if entity.is_readonly {
        attrs.push("IsReadOnly");
    }
    if entity.is_byref_like {
        attrs.push("IsByRefLike");
    }
    if entity.is_auto_open {
        attrs.push("AutoOpen");
    }
    if entity.is_require_qualified_access {
        attrs.push("RequireQualifiedAccess");
    }
    let prefix = if attrs.is_empty() {
        String::new()
    } else {
        format!("[<{}>] ", attrs.join("; "))
    };

    let keyword = match entity.kind {
        EntityKind::Module => "module",
        EntityKind::Exception => "exception",
        _ => "type",
    };
    let name = format_fsharp_name(entity.source_name.as_deref().unwrap_or(&entity.name));
    format!(
        "{prefix}{keyword} {name}{}",
        format_typar_list(&entity.generic_parameters)
    )
}

fn format_method(m: &MethodLike, owner: &Entity) -> Result<String, SignatureUnknown> {
    let scope = TyparScope::new(&owner.generic_parameters, &m.generic_parameters);
    let params = format_arg_groups(&method_arg_groups(m)?, &scope);

    // A constructor returns its declaring type, not the `void` the IL records.
    if m.is_constructor {
        return Ok(format!(
            "new: {params} -> {}",
            owner_name_with_typars(owner)
        ));
    }

    let keyword = method_keyword(m, owner);
    let name = format_fsharp_value_name(m.source_name.as_deref().unwrap_or(&m.name));
    let typars = format_typar_list(own_typars(m)?);
    let ret = format_return(
        &m.signature.return_type,
        m.signature.return_nullability,
        &scope,
    );

    // An F# module-level `let` *value* — a property the projector rebranded as a
    // 0-parameter method — renders as a value (`val [mutable] x: T`), not a
    // function. `is_mutable` recovers the `let mutable` setter the rebrand drops.
    // This covers *non-generic* values, which F# emits as property getters.
    if let Some(mv) = m.module_value {
        let mutable = if mv.is_mutable { "mutable " } else { "" };
        return Ok(format!("{keyword} {mutable}{name}{typars}: {ret}"));
    }
    // A *generic* module value (`let empty<'T> = …`) is emitted as a 0-parameter
    // generic *method*, not a property, so the rebrand above never tags it — yet
    // it is still a value (`val empty<'T>: 'T[]`), not a unit function.
    // `is_module_value_binding` is the authoritative value/function split: it is
    // set from the pickle's argument-group *count* (0 groups ⇒ value), which — as
    // the sema classifier already relies on (`AssemblyEnv::member_class`) —
    // distinguishes a value (0 groups) from a 0-parameter *unit-function*
    // (`let f<'T> () = …`, one zero-length `unit` group). The group *count* is the
    // discriminator, not `val_il_arity`'s *sum*: both sum to 0, since a `unit`
    // group is empty. So a unit-function correctly falls through to the arrow form.
    if owner.kind == EntityKind::Module
        && m.signature.parameters.is_empty()
        && m.is_module_value_binding
    {
        return Ok(format!("{keyword} {name}{typars}: {ret}"));
    }
    // Otherwise a genuine function/method. A 0-parameter module function
    // (`let f () = …`) is `val f: unit -> T`: its one group is empty, which
    // `format_arg_groups` renders `unit`.
    Ok(format!("{keyword} {name}{typars}: {params} -> {ret}"))
}

/// The type parameters the method itself declares. For example, `type G<'t>
/// with member x.M<'u>` contributes only `'u` to `member M<'u>`.
fn own_typars(m: &MethodLike) -> Result<&[TypeParameter], SignatureUnknown> {
    match m.augmentation {
        Augmentation::Certain { target_typars } => target_typars
            .and_then(|n| m.generic_parameters.get(n..))
            .ok_or(SignatureUnknown::TargetTyparsUnknown),
        Augmentation::No | Augmentation::Possible => Ok(&m.generic_parameters),
    }
}

/// One IL parameter with the name F# shows for that argument.
struct ShownArg<'a> {
    param: &'a Parameter,
    name: Option<&'a str>,
}

/// Groups a method's parameters as F# callers supply them, excluding any
/// extension receiver. For a non-F# method the IL parameters form a single
/// group.
///
/// If the F# signature is missing, a constructor or a method with at most one
/// parameter still has an unambiguous grouping. F# forbids curried
/// constructors, and only a lone `()` group can disappear from the IL
/// parameters.
fn method_arg_groups(m: &MethodLike) -> Result<Vec<Vec<ShownArg<'_>>>, SignatureUnknown> {
    let params = &m.signature.parameters;
    let il_named = || {
        vec![
            params
                .iter()
                .map(|param| ShownArg {
                    param,
                    name: param.name.as_deref(),
                })
                .collect(),
        ]
    };
    match &m.arg_groups {
        ArgGroups::NotFSharp => Ok(il_named()),
        ArgGroups::Unknowable if params.len() <= 1 || m.is_constructor => Ok(il_named()),
        ArgGroups::Unknowable => Err(SignatureUnknown::ArgGroupsUnknown),
        ArgGroups::Read(curried) => {
            let split = curried
                .split(params)
                .ok_or(SignatureUnknown::ArgGroupsUnknown)?;
            Ok(split
                .groups
                .iter()
                .zip(&curried.groups)
                .map(|(params, group)| {
                    params
                        .iter()
                        .zip(&group.args)
                        .map(|(param, arg)| ShownArg {
                            param,
                            name: arg.name.as_deref(),
                        })
                        .collect()
                })
                .collect())
        }
    }
}

/// Formats an argument list such as `a: int -> b: string * c: float`. An empty
/// group displays as `unit`.
fn format_arg_groups(groups: &[Vec<ShownArg<'_>>], scope: &TyparScope) -> String {
    groups
        .iter()
        .map(|group| {
            if group.is_empty() {
                "unit".to_string()
            } else {
                group
                    .iter()
                    .map(|arg| format_param(arg.param, arg.name, scope))
                    .collect::<Vec<_>>()
                    .join(" * ")
            }
        })
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// Chooses `val` for an ordinary module binding and `member` with the
/// applicable modifiers for a method. Extensions use the keyword a caller would
/// see on the target type, even though the compiled method is static and
/// belongs to a module.
fn method_keyword(m: &MethodLike, owner: &Entity) -> String {
    if matches!(m.augmentation, Augmentation::Certain { .. }) {
        return if m.is_extension_method {
            "member"
        } else {
            "static member"
        }
        .to_string();
    }
    if owner.kind == EntityKind::Module {
        return "val".to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    if m.is_static {
        parts.push("static");
    }
    if m.is_abstract {
        parts.push("abstract");
    }
    parts.push("member");
    parts.join(" ")
}

/// Formats a parameter with its F# name, if known. F# optional parameters show
/// the type inside `FSharpOption<T>` as `?name: T`. A .NET optional parameter
/// shows either the default value or `[<Optional>]`. Any form can carry
/// `[<ParamArray>]`.
fn format_param(p: &Parameter, name: Option<&str>, scope: &TyparScope) -> String {
    // `[<ParamArray>]` (C#'s `params`) is *orthogonal* to the optional/default
    // forms, not exclusive with them: F# lets a params array also be `[<Optional>]`
    // or an F# `?optional`, and the compiler then emits `ParamArrayAttribute`
    // *alongside* the optional flag (checked with `dotnet fsi`; FCS itself renders
    // `[<ParamArray>] ?xs: 'T[]`). So the projector can set `is_param_array` under
    // any `ParamDefault`, and the marker is prepended to whatever the default arm
    // renders — never gated on a single arm, which would silently drop it.
    let param_array = if p.is_param_array {
        "[<ParamArray>] "
    } else {
        ""
    };
    let rendered = match &p.default {
        ParamDefault::FSharpOptional => {
            // Unwrap the `FSharpOption<T>` to its argument, keeping that
            // argument's own nullability (`?name: string?`). A malformed
            // `[<OptionalArgument>]` on a non-option type falls back to the
            // declared type with the parameter's nullability.
            let fallback = NullableType {
                ty: p.ty.clone(),
                nullability: p.nullability,
            };
            let inner = fsharp_option_inner(&p.ty).unwrap_or(&fallback);
            prefix_named("?", &wrap_nullable(Prec::Postfix, inner, scope), name)
        }
        // A C# default value renders inline (`name: T = 5`); the `= value`
        // already marks it a .NET default, so the `[<Optional>]` prefix is
        // dropped.
        ParamDefault::Optional(Some(value)) => {
            let ty = format_param_type(p, scope);
            let value = render_constant(value);
            match name {
                Some(name) => format!("{}: {ty} = {value}", format_fsharp_name(name)),
                None => format!("{ty} = {value}"),
            }
        }
        // A value-less `[Optional]` / COM optional keeps the attribute marker.
        ParamDefault::Optional(None) => {
            prefix_named("[<Optional>] ", &format_param_type(p, scope), name)
        }
        ParamDefault::None => prefix_named("", &format_param_type(p, scope), name),
    };
    format!("{param_array}{rendered}")
}

/// Formats a default value for an F# signature.
fn render_constant(value: &ConstantValue) -> String {
    match value {
        ConstantValue::Bool(b) => b.to_string(),
        // `Debug` quotes + escapes: `'c'` for chars, `"s"` for strings.
        ConstantValue::Char(c) => format!("{c:?}"),
        ConstantValue::Int(i) => i.to_string(),
        ConstantValue::UInt(u) => u.to_string(),
        ConstantValue::F32(bits) => f32::from_bits(*bits).to_string(),
        ConstantValue::F64(bits) => f64::from_bits(*bits).to_string(),
        ConstantValue::String(s) => format!("{s:?}"),
        ConstantValue::Null => "null".to_string(),
        ConstantValue::Decimal {
            negative,
            scale,
            mantissa,
        } => render_decimal(*negative, *scale, *mantissa),
        // No F# `DateTime` literal exists; render the ticks as the constructor
        // call F# would accept (`L` = the `int64` the ctor takes).
        ConstantValue::DateTime(ticks) => format!("System.DateTime({ticks}L)"),
    }
}

/// Formats a decimal literal with its original scale. For example, `1.50m`
/// displays as `1.50M`.
fn render_decimal(negative: bool, scale: u8, mantissa: u128) -> String {
    let digits = mantissa.to_string();
    let scale = scale as usize;
    let magnitude = if scale == 0 {
        digits
    } else if digits.len() > scale {
        let point = digits.len() - scale;
        format!("{}.{}", &digits[..point], &digits[point..])
    } else {
        // Fewer integer digits than the scale: pad with leading zeros after
        // `0.` (`mantissa = 5, scale = 3` ⇒ `0.005`).
        format!("0.{}{}", "0".repeat(scale - digits.len()), digits)
    };
    // A zero value has no sign (`-0` would be misleading); decimal's negative
    // zero is rendered as `0M`.
    let sign = if negative && mantissa != 0 { "-" } else { "" };
    format!("{sign}{magnitude}M")
}

/// `{prefix}{name}: {ty}`, or `{prefix}{ty}` for a nameless parameter. The name
/// is rendered as an F# identifier ([`format_fsharp_name`]) — a parameter can be
/// declared with a quoted identifier just as any other binding can.
fn prefix_named(prefix: &str, ty: &str, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{prefix}{}: {ty}", format_fsharp_name(name)),
        None => format!("{prefix}{ty}"),
    }
}

/// The `T` of an `FSharpOption<T>` — how F# types a `?x: T` optional parameter —
/// or `None` when `ty` is not a single-argument `FSharpOption`.
fn fsharp_option_inner(ty: &TypeRef) -> Option<&NullableType> {
    match ty {
        TypeRef::Named {
            namespace,
            name,
            type_args,
            ..
        } if name == "FSharpOption"
            && type_args.len() == 1
            && namespace.join(".") == "Microsoft.FSharp.Core" =>
        {
            Some(&type_args[0])
        }
        _ => None,
    }
}

/// Formats a parameter's type with `outref`, `inref` or `byref` as indicated by
/// its flags. Parentheses around a function type keep its arrows separate from
/// the method's own argument groups.
fn format_param_type(p: &Parameter, scope: &TyparScope) -> String {
    // The parameter's `[Nullable]` annotation describes the type (the referent,
    // for a byref/out), so it rides inside the `outref<>`/`byref<>` wrapper.
    let nt = NullableType {
        ty: p.ty.clone(),
        nullability: p.nullability,
    };
    if p.is_out {
        format!("outref<{}>", format_nullable_type(&nt, scope))
    } else if p.is_byref {
        format!(
            "{}<{}>",
            byref_tycon(p.is_readonly_ref),
            format_nullable_type(&nt, scope)
        )
    } else {
        wrap_nullable(Prec::Postfix, &nt, scope)
    }
}

/// Formats a result type. IL `void` becomes `unit`. A managed reference retains
/// its nullable annotation on the value, as in `byref<string?>`. Parentheses
/// around a function result distinguish it from additional arguments.
fn format_return(ret: &TypeRef, nullability: Nullability, scope: &TyparScope) -> String {
    match ret {
        TypeRef::Primitive(Primitive::Void) => "unit".to_string(),
        other => wrap_nullable(
            Prec::Postfix,
            &NullableType {
                ty: other.clone(),
                nullability,
            },
            scope,
        ),
    }
}

/// `<'a, 'b>` for a non-empty typar list, else empty.
fn format_typar_list(typars: &[TypeParameter]) -> String {
    if typars.is_empty() {
        return String::new();
    }
    let names = typars
        .iter()
        .map(|t| format!("'{}", t.name))
        .collect::<Vec<_>>()
        .join(", ");
    format!("<{names}>")
}

/// The owner's short F# name with its type parameters: `List<'T>`. Used as a
/// constructor's return type.
fn owner_name_with_typars(owner: &Entity) -> String {
    let name = format_fsharp_name(owner.source_name.as_deref().unwrap_or(&owner.name));
    format!("{name}{}", format_typar_list(&owner.generic_parameters))
}

/// What F# code calls a field.
fn field_name(f: &Field) -> &str {
    f.source_name.as_deref().unwrap_or(&f.name)
}

/// What F# code calls a property.
fn property_name(p: &Property) -> &str {
    p.source_name.as_deref().unwrap_or(&p.name)
}

fn format_field(f: &Field, owner: &Entity) -> String {
    let scope = TyparScope::new(&owner.generic_parameters, &[]);
    format!(
        "{}{}: {}",
        field_prefix(f),
        format_fsharp_name(field_name(f)),
        format_nullable_type(
            &NullableType {
                ty: f.ty.clone(),
                nullability: f.nullability,
            },
            &scope
        )
    )
}

/// A field's attributes, modifiers and `val` keyword, up to its name:
/// `[<Literal>] static val `, `val mutable `.
fn field_prefix(f: &Field) -> String {
    // A `[<Literal>]` const (C# `const`, F# `[<Literal>]`, an enum case) is a
    // compile-time constant — marked, and never `mutable` even though
    // `is_init_only` is false (the CLR uses the `Literal` flag, not `initonly`).
    let literal = if f.is_literal { "[<Literal>] " } else { "" };
    // A `volatile` field (`modreq(IsVolatile)` on its type) is F#'s
    // `[<VolatileField>]`. Without it the hover would read identically to an
    // ordinary mutable field, hiding the memory-model difference the projector
    // went to the trouble of not dropping. Mutually exclusive with `[<Literal>]`
    // (a constant has no storage to be volatile about).
    let volatile = if f.is_volatile {
        "[<VolatileField>] "
    } else {
        ""
    };
    let static_ = if f.is_static { "static " } else { "" };
    // Mutable unless read-only (`initonly`) or a literal constant — so a genuine
    // `static` mutable field now reads `mutable`, which the old `!is_static`
    // heuristic could not express.
    let mutable = if !f.is_init_only && !f.is_literal {
        "mutable "
    } else {
        ""
    };
    format!("{literal}{volatile}{static_}val {mutable}")
}

/// `static member` or `member`, for a non-module property.
fn property_keyword(p: &Property) -> &'static str {
    if p.is_static {
        "static member"
    } else {
        "member"
    }
}

/// The ` with get, set` suffix naming a property's accessors.
fn property_accessors(p: &Property) -> &'static str {
    match (p.has_getter, p.has_setter) {
        (true, true) => " with get, set",
        (true, false) => " with get",
        (false, true) => " with set",
        (false, false) => "",
    }
}

fn format_property(p: &Property, owner: &Entity) -> String {
    let scope = TyparScope::new(&owner.generic_parameters, &[]);
    let ty = format_nullable_type(
        &NullableType {
            ty: p.ty.clone(),
            nullability: p.nullability,
        },
        &scope,
    );

    // An F# module-level `let`/`let mutable` value compiles to a property; read
    // it back as the `val` it was written as, not `member … with get`.
    if owner.kind == EntityKind::Module {
        let mutable = if p.has_setter { "mutable " } else { "" };
        return format!(
            "val {mutable}{}: {ty}",
            format_fsharp_value_name(property_name(p))
        );
    }

    let keyword = property_keyword(p);
    let accessors = property_accessors(p);
    // An indexer (`this[i]`) carries its index dimension before the element
    // type, exactly like a method's parameters: `member Item: i: int -> 'T`.
    // Multiple indices tuple with `*` (`x: int * y: int -> 'T`). An ordinary
    // property has no index dimension and renders `member Name: T`.
    if p.parameters.is_empty() {
        format!(
            "{keyword} {}: {ty}{accessors}",
            format_fsharp_name(property_name(p))
        )
    } else {
        let indices = format_index_params(&p.parameters, &scope);
        format!(
            "{keyword} {}: {indices} -> {ty}{accessors}",
            format_fsharp_name(property_name(p))
        )
    }
}

/// Formats an indexer's nonempty list of parameters, separating them with `*`
/// and including names where available.
fn format_index_params(params: &[IndexParameter], scope: &TyparScope) -> String {
    params
        .iter()
        .map(|p| {
            // A `params`/`[<ParamArray>]` indexer (`this[params int[] xs]`) carries
            // the marker on its index parameter, exactly like a method parameter.
            let param_array = if p.is_param_array {
                "[<ParamArray>] "
            } else {
                ""
            };
            prefix_named(
                param_array,
                &wrap_nullable(Prec::Postfix, &p.ty, scope),
                p.name.as_deref(),
            )
        })
        .collect::<Vec<_>>()
        .join(" * ")
}

fn format_event(e: &Event, owner: &Entity) -> String {
    let scope = TyparScope::new(&owner.generic_parameters, &[]);
    let keyword = if e.is_static {
        "static member"
    } else {
        "member"
    };
    // `[<CLIEvent>]` marks the member as an event rather than a plain member
    // returning a delegate — the F#-idiomatic way to declare a CLI event, and
    // the only way to keep the event-ness the signature would otherwise hide.
    format!(
        "[<CLIEvent>] {keyword} {}: {}",
        format_fsharp_name(&e.name),
        format_nullable_type(
            &NullableType {
                ty: e.delegate_type.clone(),
                nullability: e.nullability,
            },
            &scope
        )
    )
}

/// Precedence of a rendered type, used to decide parenthesisation. Lower
/// binds looser: a function (`a -> b`) must be parenthesised wherever a
/// tighter context is expected.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Prec {
    /// `a -> b` — the loosest.
    Arrow,
    /// `a name` — a postfix generic application (`int list`).
    Postfix,
    /// A self-delimiting form: primitive, typar, `Name<..>`, array, `byref<>`,
    /// or an always-parenthesised tuple.
    Atom,
}

/// Render `ty`, parenthesising it if its precedence is looser than `min`.
fn wrap(min: Prec, ty: &TypeRef, scope: &TyparScope) -> String {
    let (s, prec) = render(ty, scope);
    if prec < min { format!("({s})") } else { s }
}

/// Adds `?` to nullable references and reports the result's precedence. A
/// compound type needs parentheses, as in `(int list)?`. A managed reference
/// carries the annotation on the enclosed value, as in `byref<string?>`.
fn render_nullable(nt: &NullableType, scope: &TyparScope) -> (String, Prec) {
    match nt.nullability {
        Nullability::Annotated => match &nt.ty {
            TypeRef::ByRef { inner, readonly } => {
                let inner = NullableType {
                    ty: (**inner).clone(),
                    nullability: Nullability::Annotated,
                };
                (
                    format!(
                        "{}<{}>",
                        byref_tycon(*readonly),
                        render_nullable(&inner, scope).0
                    ),
                    Prec::Atom,
                )
            }
            _ => (format!("{}?", wrap(Prec::Atom, &nt.ty, scope)), Prec::Atom),
        },
        Nullability::NotAnnotated | Nullability::Oblivious => render(&nt.ty, scope),
    }
}

/// Like [`wrap`], but threading the position's nullability: render the type with
/// its `?` (if annotated), then parenthesise if looser than `min`.
fn wrap_nullable(min: Prec, nt: &NullableType, scope: &TyparScope) -> String {
    let (s, prec) = render_nullable(nt, scope);
    if prec < min { format!("({s})") } else { s }
}

/// Returns `inref` for a read-only reference and `byref` for a writable one.
/// The parameter formatter handles `outref` because only parameters have an
/// `out` flag.
fn byref_tycon(readonly: bool) -> &'static str {
    if readonly { "inref" } else { "byref" }
}

fn render(ty: &TypeRef, scope: &TyparScope) -> (String, Prec) {
    match ty {
        TypeRef::Primitive(p) => (primitive_name(*p).to_string(), Prec::Atom),
        TypeRef::Var { index, is_method } => (scope.var_name(*index, *is_method), Prec::Atom),
        // `sizes` / `lower_bounds` are dropped on purpose (see the module-level
        // "Deliberate approximations").
        TypeRef::Array { element, rank, .. } => {
            // `T[]`, `T[,]`, … — the element must read as an atom so a postfix
            // generic or function element is parenthesised (`(int list)[]`); a
            // nullable element keeps its `?` (`string?[]`).
            let elem = wrap_nullable(Prec::Atom, element, scope);
            let commas = ",".repeat((*rank as usize).saturating_sub(1));
            (format!("{elem}[{commas}]"), Prec::Atom)
        }
        // The `<..>` is self-delimiting, so the inner type renders plainly.
        TypeRef::ByRef { inner, readonly } => (
            format!("{}<{}>", byref_tycon(*readonly), render(inner, scope).0),
            Prec::Atom,
        ),
        TypeRef::Ptr(Some(inner)) => (format!("nativeptr<{}>", render(inner, scope).0), Prec::Atom),
        TypeRef::Ptr(None) => ("voidptr".to_string(), Prec::Atom),
        TypeRef::Named {
            namespace,
            name,
            type_args,
            segment_arities,
            ..
        } => render_named(namespace, name, type_args, segment_arities, scope),
    }
}

fn render_named(
    namespace: &[String],
    name: &str,
    type_args: &[NullableType],
    segment_arities: &[usize],
    scope: &TyparScope,
) -> (String, Prec) {
    let ns = namespace.join(".");

    // `FSharpFunc<A, B>` → `A -> B`. Right-associative: the codomain renders
    // plainly so curried functions chain (`a -> b -> c`); the domain renders
    // at postfix precedence so a function argument is parenthesised.
    if ns == "Microsoft.FSharp.Core" && name == "FSharpFunc" && type_args.len() == 2 {
        let from = wrap_nullable(Prec::Postfix, &type_args[0], scope);
        let to = render_nullable(&type_args[1], scope).0;
        return (format!("{from} -> {to}"), Prec::Arrow);
    }

    // `System.Tuple<..>` / `System.ValueTuple<..>` → `(a * b)` / `struct (a * b)`,
    // flattening the CLR `TRest` chain first. Always parenthesised, so the
    // result is an atom.
    if let Some(is_struct) = tuple_kind(&ns, name)
        && type_args.len() >= 2
    {
        let body = flatten_tuple(type_args)
            .iter()
            .map(|a| wrap_nullable(Prec::Postfix, a, scope))
            .collect::<Vec<_>>()
            .join(" * ");
        let s = if is_struct {
            format!("struct ({body})")
        } else {
            format!("({body})")
        };
        return (s, Prec::Atom);
    }

    // A nested type's IL name is the enclosing chain joined with `/`
    // (`Outer/Inner`, per `qualified_typedef_name`); F# accesses a nested type
    // with `.`, placing each generic argument on its declaring segment.
    if name.contains('/')
        && let Some(rendered) = render_nested(name, type_args, segment_arities, scope)
    {
        return (rendered, Prec::Atom);
    }

    // Single segment — or a nested name whose arities are inconsistent with
    // `type_args` (corrupt metadata; `render_nested` returned `None`), in which
    // case we fall back to the naive arrangement on the whole dotted name.
    // Abbreviations are all top-level, so a `/` only ever reaches this branch
    // via that fallback.
    // Each segment of the name is an identifier in its own right, so each is
    // spelled as F# would write it — an abbreviation (`list`, `option`) is our
    // own literal and needs no such treatment.
    let display = match abbreviation(&ns, name) {
        Some(abbr) => abbr.to_string(),
        None => join_quoted(name.split('/')),
    };
    match type_args.len() {
        0 => (display, Prec::Atom),
        // One argument: postfix (`int list`). The argument renders at postfix
        // precedence so a function argument is parenthesised but a nested
        // postfix generic chains (`int list option`).
        1 => {
            let arg = wrap_nullable(Prec::Postfix, &type_args[0], scope);
            (format!("{arg} {display}"), Prec::Postfix)
        }
        // Two or more: angle brackets, which delimit the arguments.
        _ => {
            let args = type_args
                .iter()
                .map(|a| render_nullable(a, scope).0)
                .collect::<Vec<_>>()
                .join(", ");
            (format!("{display}<{args}>"), Prec::Atom)
        }
    }
}

/// `Some(true)` for `System.ValueTuple`, `Some(false)` for `System.Tuple`,
/// `None` for any other type.
fn tuple_kind(ns: &str, name: &str) -> Option<bool> {
    match (ns, name) {
        ("System", "ValueTuple") => Some(true),
        ("System", "Tuple") => Some(false),
        _ => None,
    }
}

/// Returns the elements of a tuple, including those stored in nested `TRest`
/// arguments. A CLR tuple with more than seven elements stores the remaining
/// elements as a tuple in slot eight. Tuples in other slots remain nested.
fn flatten_tuple(args: &[NullableType]) -> Vec<&NullableType> {
    if args.len() == 8
        && let TypeRef::Named {
            namespace,
            name,
            type_args,
            ..
        } = &args[7].ty
        && tuple_kind(&namespace.join("."), name).is_some()
    {
        let mut out: Vec<&NullableType> = args[..7].iter().collect();
        out.extend(flatten_tuple(type_args));
        return out;
    }
    args.iter().collect()
}

/// Places each type argument on the part of the name that declares it. For
/// example, `Dictionary/Enumerator` with arities `[2, 0]` becomes
/// `Dictionary<int, string>.Enumerator`.
///
/// Returns `None` if the number of arities differs from the number of name
/// components or if the counts don't account for all the arguments.
fn render_nested(
    name: &str,
    type_args: &[NullableType],
    segment_arities: &[usize],
    scope: &TyparScope,
) -> Option<String> {
    let segments: Vec<&str> = name.split('/').collect();
    // Saturating, not `sum()`: adversarial metadata can carry arity suffixes
    // whose sum overflows `usize` (an unchecked `sum()` panics in debug, wraps
    // in release). A saturated sum can never equal a real `type_args.len()`, so
    // the mismatch check below routes such input to the fallback as documented.
    let arity_sum = segment_arities
        .iter()
        .fold(0usize, |acc, &a| acc.saturating_add(a));
    if segment_arities.len() != segments.len() || arity_sum != type_args.len() {
        return None;
    }
    let mut args = type_args.iter();
    let mut out = Vec::with_capacity(segments.len());
    for (seg, &arity) in segments.iter().zip(segment_arities) {
        let seg = format_fsharp_name(seg);
        if arity == 0 {
            out.push(seg.into_owned());
        } else {
            let mut seg_args = Vec::with_capacity(arity);
            for _ in 0..arity {
                // The `<..>` delimits the arguments, so each renders plainly.
                seg_args.push(render_nullable(args.next()?, scope).0);
            }
            out.push(format!("{seg}<{}>", seg_args.join(", ")));
        }
    }
    Some(out.join("."))
}

/// Returns the F# alias for a .NET type. Pass the dotted namespace and simple
/// type name separately. For example, `fsharp_alias("System", "Int32")` returns
/// `Some("int")`.
///
/// Returns `None` for types without a known alias and for F# types such as
/// `list` and `option`.
pub fn fsharp_alias(namespace: &str, name: &str) -> Option<&'static str> {
    Some(match (namespace, name) {
        ("System", "Void") => "unit",
        ("System", "Boolean") => "bool",
        ("System", "Char") => "char",
        ("System", "SByte") => "sbyte",
        ("System", "Byte") => "byte",
        ("System", "Int16") => "int16",
        ("System", "UInt16") => "uint16",
        ("System", "Int32") => "int",
        ("System", "UInt32") => "uint",
        ("System", "Int64") => "int64",
        ("System", "UInt64") => "uint64",
        ("System", "Single") => "float32",
        ("System", "Double") => "float",
        ("System", "IntPtr") => "nativeint",
        ("System", "UIntPtr") => "unativeint",
        ("System", "Object") => "obj",
        ("System", "String") => "string",
        ("System", "Decimal") => "decimal",
        _ => return None,
    })
}

/// Returns the namespace and type name that [`fsharp_alias`] expects for a
/// primitive.
fn primitive_fqn(p: Primitive) -> (&'static str, &'static str) {
    match p {
        Primitive::Void => ("System", "Void"),
        Primitive::Bool => ("System", "Boolean"),
        Primitive::Char => ("System", "Char"),
        Primitive::I1 => ("System", "SByte"),
        Primitive::U1 => ("System", "Byte"),
        Primitive::I2 => ("System", "Int16"),
        Primitive::U2 => ("System", "UInt16"),
        Primitive::I4 => ("System", "Int32"),
        Primitive::U4 => ("System", "UInt32"),
        Primitive::I8 => ("System", "Int64"),
        Primitive::U8 => ("System", "UInt64"),
        Primitive::R4 => ("System", "Single"),
        Primitive::R8 => ("System", "Double"),
        Primitive::IntPtr => ("System", "IntPtr"),
        Primitive::UIntPtr => ("System", "UIntPtr"),
        Primitive::Object => ("System", "Object"),
        Primitive::String => ("System", "String"),
    }
}

/// F# alias for an ECMA-335 primitive. Every primitive has one (see
/// [`fsharp_alias`] / [`primitive_fqn`]), so the lookup is total.
fn primitive_name(p: Primitive) -> &'static str {
    let (ns, name) = primitive_fqn(p);
    fsharp_alias(ns, name).expect("every primitive has an F# alias")
}

/// Looks up an F# abbreviation or .NET alias by namespace and simple name,
/// without the arity suffix. A missing match leaves the short IL name for
/// display.
fn abbreviation(ns: &str, name: &str) -> Option<&'static str> {
    Some(match (ns, name) {
        ("Microsoft.FSharp.Collections", "FSharpList") => "list",
        ("Microsoft.FSharp.Core", "FSharpOption") => "option",
        ("Microsoft.FSharp.Core", "FSharpRef") => "ref",
        ("Microsoft.FSharp.Collections", "FSharpMap") => "Map",
        ("System.Collections.Generic", "IEnumerable") => "seq",
        ("System.Numerics", "BigInteger") => "bigint",
        ("Microsoft.FSharp.Core", "Unit") => "unit",
        ("System", "Object") | ("System", "String") | ("System", "Decimal") => {
            return fsharp_alias(ns, name);
        }
        _ => return None,
    })
}
