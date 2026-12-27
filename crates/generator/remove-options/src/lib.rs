//! A source generator that does what WoofWare.Myriad's `RemoveOptions` plugin does: for
//! each record of a file that is marked `[<RemoveOptions>]`, a copy of it whose optional
//! fields are not, and the function to it.
//!
//! ```fsharp
//! namespace N
//!
//! [<RemoveOptions>]
//! type R =
//!     { A : int option ; B : string }
//!     static member DefaultA () : int = 3
//! ```
//!
//! gives
//!
//! ```fsharp
//! namespace N
//!
//! [<RequireQualifiedAccess>]
//! [<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
//! module R =
//!     type Short = { A : int ; B : string }
//!
//!     let shorten (input : R) : Short =
//!         { A = input.A |> Option.defaultWith R.DefaultA ; B = input.B }
//! ```
//!
//! It has one input, `source`, and no parameters.
//!
//! # What it reads
//!
//! Syntax alone, as the plugin does. A field is optional if its type is written `t option`,
//! `option<t>` or `Option<t>`, with no path before it and no parentheses round it, and
//! loses the outermost `option`. A type is written in the copy as it is in the record.
//!
//! It does not promise that the file compiles beside the source, any more than the plugin
//! does. The file has none of the source's `open`s, so a type may need one; the module may
//! clash with one that the project has of the name, `module R`, or a type `RModule`; and a
//! default may be missing. F# reports each.
//!
//! The file is the plugin's but for three things. It has no comments, as `borzoi-print`'s tree
//! has none, and the plugin copies the record's and writes its own. Its sections are in the
//! order of the records, where the plugin puts those of one namespace together. And the
//! records are those that the conditional compilation symbols leave in the file, as the host
//! is told them, where the plugin takes no symbol to be defined.
//!
//! # What it refuses
//!
//! A file with no marked record; and, wherever it is in the file, a marked type, whether a
//! `type` or an `exception`, that is
//!
//! * no record, or one with type parameters or a field spread from another;
//! * `private` or `internal`, or a record whose fields are: `shorten` would say more of it
//!   than F# lets it (FS0410);
//! * in a module, or in `namespace global`;
//! * named `Short`, or with a field of a type `Short`: in the file generated that is the
//!   copy;
//! * named `input`, as the parameter of `shorten` is, which hides the record's defaults;
//! * in a namespace, or of a name, a field's or one in a field's type or attribute, that is
//!   written in backticks: the plugin loses those of a namespace and of a field's default;
//! * of a field whose type or attribute `borzoi-print`'s tree does not hold: an attribute
//!   with an argument is one.
//!
//! A mark on anything else, a module, a value or a member, is not looked for: the plugin
//! passes over it.

mod read;

use borzoi_generator_author::{Given, Stop};
use borzoi_print::names::{
    EntityName, EntityPath, Ident, InfixOperator, LongIdent, Operator, ValueName,
};
use borzoi_print::tree::{
    Access, Args, Attribute, Binding, BindingHead, ConstructorArgs, Expr, ImplFile, LetBindings,
    ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, Namespace, NamespaceName, NestedModule,
    Params, Pat, RecordField, Sections, Type, TypeDefn, TypeRepr,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::V4_6;
use borzoi_syntax_wire::v11;

use read::{attributes, long_ident, name_of_token, ty, unquoted};

/// The file whose records are copied.
const INPUT: &str = "source";

/// The type generated in each record's module.
const COPY: &str = "Short";

/// The function generated beside it, and the function's parameter.
const FUNCTION: &str = "shorten";
const PARAMETER: &str = "input";

/// The version of F# that the generated file needs, which is the earliest there is.
type V = V4_6;

borzoi_generator_author::export!();

/// The generator, as the function that a host calls (`docs/generator-protocol.md`).
pub fn step(input: &[u8]) -> Vec<u8> {
    borzoi_generator_author::step(input, generate)
}

fn generate(given: &Given) -> Result<ImplFile<V>, Stop> {
    if !given.parameters().is_empty() {
        return Err("it takes no parameters, and was given some"
            .to_owned()
            .into());
    }
    let file = given.syntax_tree(INPUT)?;
    let v11::ParsedInput::ImplFile(file) = file.root() else {
        return Err(format!("the input {INPUT:?} is a signature file").into());
    };
    let mut found = Vec::new();
    for section in file.modules() {
        let namespace = match (section.kind(), section.long_id()) {
            (v11::ModuleOrNamespaceKind::DeclaredNamespace, Some(name)) => Ok(name),
            (v11::ModuleOrNamespaceKind::GlobalNamespace, _) => Err("is in `namespace global`"),
            _ => Err(IN_A_MODULE),
        };
        find_marked(section.decls(), namespace, &mut found);
    }
    let sections = found.into_iter().map(|marked| {
        let section = match marked {
            Marked::Type(defn, place) => section_of(defn, place),
            Marked::Exception(_) => Err("is an exception, and not a record".to_owned()),
        };
        section.map_err(|why| format!("{}, which is marked RemoveOptions, {why}", marked.name()))
    });
    let sections = sections.collect::<Result<_, _>>()?;
    let sections = Vec1::from_vec(sections)
        .ok_or_else(|| format!("no type in the input {INPUT:?} is marked RemoveOptions"))?;
    let sections = Sections::new(sections).map_err(|why| format!("the file: {why:?}"))?;
    Ok(ImplFile::Namespaces(sections))
}

const IN_A_MODULE: &str = "is in a module";

/// Where a type is: the namespace it is directly in, or why it is in none.
type Place<'t> = Result<v11::LongIdent<'t>, &'static str>;

/// What is marked.
#[derive(Clone, Copy)]
enum Marked<'t> {
    Type(v11::TypeDefn<'t>, Place<'t>),
    Exception(v11::ExceptionDefnDecl<'t>),
}

impl Marked<'_> {
    /// Its name, to say in a refusal.
    fn name(self) -> String {
        let name = match self {
            Marked::Type(defn, _) => defn.long_id().map(|name| {
                let names = name.idents().collect::<Vec<_>>();
                names.join(".")
            }),
            Marked::Exception(defn) => defn
                .union_case()
                .and_then(|case| case.ident().map(str::to_owned)),
        };
        name.unwrap_or_default()
    }
}

/// Adds to `found` each marked type or exception of `decls`, which are at `place`, and of the modules
/// in them, in order.
fn find_marked<'t>(
    decls: impl Iterator<Item = v11::ModuleDecl<'t>>,
    place: Place<'t>,
    found: &mut Vec<Marked<'t>>,
) {
    for decl in decls {
        match decl {
            v11::ModuleDecl::Types(types) => {
                let marked = types.defns().filter(|defn| is_marked(defn.attributes()));
                found.extend(marked.map(|defn| Marked::Type(defn, place)));
            }
            v11::ModuleDecl::Exception(defn) if is_marked(defn.attributes()) => {
                found.push(Marked::Exception(defn));
            }
            v11::ModuleDecl::NestedModule(module) => {
                find_marked(module.decls(), Err(IN_A_MODULE), found);
            }
            _ => {}
        }
    }
}

/// Whether an attribute's name in `lists`, after any path, is `RemoveOptions`, or that with
/// the `Attribute` that F# lets an attribute's name leave out.
fn is_marked<'t>(lists: impl Iterator<Item = v11::AttributeList<'t>>) -> bool {
    let mut names = lists
        .flat_map(|list| list.attributes())
        .filter_map(|attribute| attribute.type_name()?.idents().last());
    names.any(|name| matches!(unquoted(name), "RemoveOptions" | "RemoveOptionsAttribute"))
}

/// A field of the record.
struct Field {
    /// What it is in the copy.
    copied: RecordField<V>,
    /// Whether it was an option in the record.
    was_option: bool,
}

/// The section generated for `defn`, or what is wrong with it: words that follow its name.
fn section_of(defn: v11::TypeDefn<'_>, place: Place<'_>) -> Result<Namespace<V>, String> {
    let namespace = place?;
    let Some(v11::TypeDefnRepr::Record(record)) = defn.repr() else {
        return Err("is not a record".to_owned());
    };
    if defn.typar_decls().is_some() {
        return Err("has type parameters".to_owned());
    }
    for access in [defn.access(), record.access()].into_iter().flatten() {
        if access != "public" {
            return Err(format!("is {access}"));
        }
    }
    let path = |path| long_ident(path).map_err(|why| format!("has {why}"));
    let name = defn.long_id().map(path).transpose()?;
    let name = name.as_ref().map_or(&[][..], LongIdent::segments);
    let [name] = name else {
        return Err("has no name of one part".to_owned());
    };
    if name.as_str() == COPY {
        return Err(format!("has the name of the copy, {COPY}"));
    }
    if name.as_str() == PARAMETER {
        return Err(format!(
            "has the name of the parameter of {FUNCTION}, {PARAMETER}"
        ));
    }
    let mut fields = Vec::new();
    for item in record.items() {
        let v11::RecordReprItem::Field(field) = item else {
            return Err("has the fields of another type".to_owned());
        };
        let token = field.ident().unwrap_or_default();
        fields.push(field_of(field).map_err(|why| format!("has a field {token}: {why}"))?);
    }
    let entity = |name: Ident| {
        EntityName::new(name).map_err(|name| format!("has a name F# refuses, {}", name.as_str()))
    };
    let path = path(namespace)?.0.into_vec().into_iter().map(entity);
    let path = Vec1::from_vec(path.collect::<Result<_, _>>()?).ok_or("has no namespace")?;
    let module = NestedModule {
        attributes: vec![
            Attribute {
                name: path_of(["RequireQualifiedAccess"]),
                args: ConstructorArgs::List(Args::Empty),
            },
            Attribute {
                name: path_of(["CompilationRepresentation"]),
                args: ConstructorArgs::Value(Expr::Name(path_of([
                    "CompilationRepresentationFlags",
                    "ModuleSuffix",
                ]))),
            },
        ],
        access: None,
        name: entity(name.clone())?,
        body: ModuleBody::NonRec(refused(ModuleDecls::new(vec![
            copy_of(record.access().map(|_| Access::Public), &fields)?,
            ModuleDecl::Let(function_of(name, &fields)?),
        ]))?),
    };
    let decls = refused(ModuleDecls::new(vec![ModuleDecl::NestedModule(module)]))?;
    let name = NamespaceName::Named(EntityPath(path));
    refused(Namespace::new(name, ModuleBody::NonRec(decls)))
}

/// A constructor's refusal as a reason.
fn refused<T, E: std::fmt::Debug>(built: Result<T, E>) -> Result<T, String> {
    built.map_err(|why| format!("is refused: {why:?}"))
}

fn field_of(field: v11::RecordFieldDecl<'_>) -> Result<Field, String> {
    let written = field.ty().ok_or("it has no type")?;
    let option = option_of(written);
    let ty = ty(option.unwrap_or(written))?;
    if names_the_copy(&ty) {
        return Err(format!("its type is of a {COPY}, which is the copy's name"));
    }
    Ok(Field {
        copied: RecordField {
            attributes: attributes(field.attributes())?,
            is_mutable: field.is_mutable(),
            name: name_of_token(field.ident().ok_or("it has no name")?)?,
            ty,
        },
        was_option: option.is_some(),
    })
}

/// The `t` that `ty` is an option of, if it is one.
fn option_of(ty: v11::Type<'_>) -> Option<v11::Type<'_>> {
    let v11::Type::App(app) = ty else {
        return None;
    };
    let Some(v11::Type::LongIdent(head)) = app.type_name() else {
        return None;
    };
    let mut head = head.long_ident()?.idents();
    let (Some(name), None) = (head.next(), head.next()) else {
        return None;
    };
    let args = <[_; 1]>::try_from(app.type_args()).ok()?;
    unquoted(name)
        .eq_ignore_ascii_case("option")
        .then_some(args[0])
}

/// Whether `ty` holds a type written `Short`, which is another in the copy's module.
fn names_the_copy(ty: &Type) -> bool {
    match ty {
        Type::Name(name) => matches!(name.segments(), [only] if only.as_str() == COPY),
        Type::App { args, .. } => args.as_slice().iter().any(names_the_copy),
        Type::Fun { arg, ret } => names_the_copy(arg) || names_the_copy(ret),
        Type::Tuple(items) => items.as_slice().iter().any(names_the_copy),
        Type::Array { elem, .. } => names_the_copy(elem),
        Type::Var(_) | Type::Anon => false,
    }
}

/// `type Short = { … }`, with the access that is written before the record's fields.
fn copy_of(access: Option<Access>, fields: &[Field]) -> Result<ModuleDecl<V>, String> {
    let fields = fields.iter().map(|field| field.copied.clone()).collect();
    let repr = TypeRepr::Record {
        fields: Vec1::from_vec(fields).ok_or("has no fields")?,
        members: Vec::new(),
    };
    let name = EntityName::new(name(COPY)).expect("a type's name");
    let defn = refused(TypeDefn::new(Vec::new(), access, name, Vec::new(), repr))?;
    Ok(ModuleDecl::Types(Vec1::new(defn, Vec::new())))
}

/// `let shorten (input : R) : Short = { … }`, for the record `record`.
fn function_of(record: &Ident, fields: &[Field]) -> Result<ModuleBindings<V>, String> {
    let input = || name(PARAMETER);
    let values = fields.iter().map(|Field { copied, was_option }| {
        let field = &copied.name;
        let value = Expr::Name(LongIdent(Vec1::new(input(), vec![field.clone()])));
        let value = if *was_option {
            let default = refused(Ident::new(&format!("Default{}", field.as_str())))?;
            let default = LongIdent(Vec1::new(record.clone(), vec![default]));
            or_default(value, default)
        } else {
            value
        };
        Ok((LongIdent::single(field.clone()), value))
    });
    let copy = Expr::Record {
        copy: None,
        fields: Vec1::from_vec(values.collect::<Result<_, String>>()?).ok_or("has no fields")?,
    };
    let param = Pat::Typed {
        pat: Box::new(Pat::Name(LongIdent::single(input()))),
        ty: Type::Name(LongIdent::single(record.clone())),
    };
    let head = BindingHead::Function {
        access: None,
        name: ValueName::Ident(name(FUNCTION)),
        params: refused(Params::new(Vec1::new(param, Vec::new())))?,
    };
    let body = Expr::Typed {
        expr: Box::new(copy),
        ty: Type::Name(path_of([COPY])),
    };
    let binding = refused(Binding::new(Vec::new(), false, head, body))?;
    refused(ModuleBindings::new(LetBindings::NonRec(Box::new(binding))))
}

/// `value |> Option.defaultWith default`
fn or_default(value: Expr<V>, default: LongIdent) -> Expr<V> {
    let pipe = Operator::new("|>").ok().and_then(InfixOperator::new);
    Expr::Infix {
        op: pipe.expect("an infix operator"),
        lhs: Box::new(value),
        rhs: Box::new(Expr::App {
            func: Box::new(Expr::Name(path_of(["Option", "defaultWith"]))),
            arg: Box::new(Expr::Name(default)),
        }),
    }
}

/// `text`, one of this generator's own names.
fn name(text: &str) -> Ident {
    Ident::new(text).expect("a name")
}

/// A path of this generator's own names.
fn path_of<const N: usize>(names: [&str; N]) -> LongIdent {
    let names = names.into_iter().map(name).collect();
    LongIdent(Vec1::from_vec(names).expect("a name or more"))
}
