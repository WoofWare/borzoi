//! Generate F# records that use default values for missing optional fields.
//!
//! Give Doggerel one F# implementation file under the input name `source` and
//! leave the generator parameters empty. Mark each record you want to convert
//! with `[<RemoveOptions>]`. For each optional field, provide a static member
//! named `Default` followed by the field name.
//!
//! For example, a record `R` with an optional field `A` might use 3 as its default.
//!
//! ```fsharp
//! namespace N
//! open WoofWare.Myriad.Plugins
//!
//! [<RemoveOptions>]
//! type R =
//!     { A : int option ; B : string }
//!     static member DefaultA () : int = 3
//! ```
//!
//! The generator creates a module named `R` in the same namespace. It contains
//! a new record type, `R.Short`, and a function, `R.shorten`, that converts an
//! `R` to an `R.Short`.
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
//! If `input.A` is `Some 7`, the result has `A = 7`. If it's `None`, `shorten`
//! calls `R.DefaultA ()` and gets 3. In both cases it copies `B` unchanged.
//!
//! # Which fields get defaults?
//!
//! The generator recognises optional fields by their syntax. It looks for an
//! unqualified `option` with one type argument, ignoring case. For example,
//! `int option`, `option<int>` and `Option<int>` all become `int`.
//!
//! Only the outermost `option` is removed. A field of type `int option option`
//! becomes `int option`, so its default must also have type `int option`.
//! The generator leaves the `option` in place for `int option list`,
//! `(int option)` and `Microsoft.FSharp.Core.option<int>`.
//!
//! # Which declarations can I mark?
//!
//! The generator needs at least one marked record. If any marked `type` or
//! `exception` is unsupported, generation fails for the whole file. Attributes
//! on modules, values and members are ignored.
//!
//! * Declare the record directly in a named namespace. Modules and
//!   `namespace global` are unsupported.
//! * Make both the record and its representation public. A `private` or
//!   `internal` declaration would make `shorten` expose a less accessible
//!   type (FS0410).
//! * Declare every field explicitly. Records with type parameters or fields
//!   spread from another record are unsupported.
//! * Avoid the record names `Short` and `input`. The generated type and the
//!   parameter of `shorten` use those names. A field type that refers to an
//!   unqualified `Short`, even inside `Short list`, would also clash.
//! * Use names that need no backticks in namespaces, record names, field
//!   names, field types and field attributes.
//! * Use field types and attributes that the generator can copy. It rejects
//!   struct tuples and field attributes with an explicit target or argument.
//!
//! # Syntax from a newer version of F#
//!
//! A later Doggerel can give this generator a file that uses syntax newer than
//! F# 11. That syntax is then marked as unsupported in the tree. Generation fails if
//! a marked record's fields contain some. It also fails if a whole declaration is
//! marked as unsupported and mentions the name `RemoveOptions`, since that
//! declaration might be a marked record. Anywhere else it makes no difference.
//!
//! # Compiling the result
//!
//! Compile the generated file after the source. Generation can succeed even
//! when the F# compiler will report an error. Check that each optional field
//! has a default and that the generated module won't clash with an existing
//! module `R` or type `RModule`. The generator omits the source file's `open`
//! declarations, so you may need to qualify names in field types and attributes.
//! A name such as `global.System.Int32` is copied as it is.
//! When multiplying units of measure, use `kg * m`. The generator reads
//! `kg m` as a generic type and writes `m<kg>`, which F# rejects (FS0707).
//!
//! # Compatibility with WoofWare.Myriad
//!
//! This generator follows WoofWare.Myriad's `RemoveOptions` plugin with three
//! differences. It omits comments, preserves the order of records across
//! namespaces and uses the host's conditional compilation symbols. The plugin
//! groups records by namespace and treats all symbols as undefined.

mod read;

use borzoi_generator_author::{Given, Stop};
use borzoi_print::names::{
    EntityName, EntityPath, EntityRef, Ident, InfixOperator, LongIdent, Operator, ValueName,
    ValueRef,
};
use borzoi_print::tree::{
    Access, Args, Attribute, Binding, BindingHead, ConstructorArgs, Expr, FileContents, ImplFile,
    LetBindings, ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, Namespace, NamespaceName,
    NestedModule, Params, Pat, RecordField, Sections, Type, TypeDefn, TypeRepr,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::V4_6;
use borzoi_syntax_wire::v11;

use read::{attributes, field_type, identifier, long_ident, unquoted};

/// The name the host uses for the F# implementation file.
const INPUT: &str = "source";

/// The name of the generated record type in each module.
const COPY: &str = "Short";

/// The name of the function that converts the original record to `Short`.
const FUNCTION: &str = "shorten";

/// The name of the argument to `shorten`.
const PARAMETER: &str = "input";

/// The generated code targets F# 4.6, the earliest version the printer supports.
type V = V4_6;

borzoi_generator_author::export!();

/// Handles one call from the generator host using the message format in
/// `docs/generator-protocol.md`.
///
/// The response can request the syntax tree for `source`, return the generated
/// file or explain why generation failed. If the generator requests the tree,
/// call `step` again with the tree in the input's answers.
///
/// Native callers need the stack space specified by [`borzoi_generator_author::step`].
pub fn step(input: &[u8]) -> Vec<u8> {
    borzoi_generator_author::step(input, generate)
}

/// Generates one file containing a module for each marked record, in source order.
fn generate(given: &Given) -> Result<ImplFile<V>, Stop> {
    if !given.parameters().is_empty() {
        return Err(
            "omit `parameters` for RemoveOptions because it takes no parameters"
                .to_owned()
                .into(),
        );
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
        collect_marked_declarations(section.decls(), namespace, &mut found);
    }
    let sections = found.into_iter().map(|marked| {
        let section = match marked {
            MarkedDeclaration::Type(defn, namespace) => generate_record_section(defn, namespace),
            MarkedDeclaration::Exception(_) => Err("is an exception, and not a record".to_owned()),
            MarkedDeclaration::Hidden(hidden) => {
                return Err(format!(
                    "a declaration in the input {INPUT:?} mentions RemoveOptions, and has syntax \
                     that F# 11 doesn't have: {}",
                    hidden.what()
                ));
            }
        };
        section.map_err(|why| format!("{}, which is marked RemoveOptions, {why}", marked.name()))
    });
    let sections = sections.collect::<Result<_, _>>()?;
    let sections = Vec1::from_vec(sections)
        .ok_or_else(|| format!("no type in the input {INPUT:?} is marked RemoveOptions"))?;
    let sections = Sections::new(sections).map_err(|why| format!("the file: {why:?}"))?;
    Ok(ImplFile::from(FileContents::Namespaces(sections)))
}

const IN_A_MODULE: &str = "is in a module";

/// The namespace that directly contains a type, or the reason its location
/// prevents generation.
type RecordNamespace<'t> = Result<v11::LongIdent<'t>, &'static str>;

/// A type or exception declaration with the `RemoveOptions` attribute, or a
/// declaration that might be or contain one.
#[derive(Clone, Copy)]
enum MarkedDeclaration<'t> {
    Type(v11::TypeDefn<'t>, RecordNamespace<'t>),
    Exception(v11::ExceptionDefnDecl<'t>),
    Hidden(v11::Unsupported<'t>),
}

impl MarkedDeclaration<'_> {
    /// The name to include in an error, or an empty string if the name is missing.
    fn name(self) -> String {
        let name = match self {
            MarkedDeclaration::Type(defn, _) => defn.long_id().map(|name| {
                let names = name.idents().collect::<Vec<_>>();
                names.join(".")
            }),
            MarkedDeclaration::Exception(defn) => defn
                .union_case()
                .and_then(|case| case.ident().map(str::to_owned)),
            MarkedDeclaration::Hidden(_) => None,
        };
        name.unwrap_or_default()
    }
}

/// Appends marked types and exceptions to `found` in source order, including
/// declarations inside nested modules.
fn collect_marked_declarations<'t>(
    decls: impl Iterator<Item = v11::ModuleDecl<'t>>,
    namespace: RecordNamespace<'t>,
    found: &mut Vec<MarkedDeclaration<'t>>,
) {
    for decl in decls {
        match decl {
            v11::ModuleDecl::Types(types) => {
                let marked = types
                    .defns()
                    .filter(|defn| has_remove_options(defn.attributes()));
                found.extend(marked.map(|defn| MarkedDeclaration::Type(defn, namespace)));
            }
            v11::ModuleDecl::Exception(defn) => {
                if has_remove_options(defn.attributes()) {
                    found.push(MarkedDeclaration::Exception(defn));
                }
            }
            v11::ModuleDecl::NestedModule(module) => {
                // Records inside modules are unsupported. Look for marked
                // declarations here so we can report them to the caller.
                collect_marked_declarations(module.decls(), Err(IN_A_MODULE), found);
            }
            v11::ModuleDecl::Unsupported(hidden) => {
                // It can only hide the attribute if it mentions its name.
                if hidden.identifiers().any(is_remove_options) {
                    found.push(MarkedDeclaration::Hidden(hidden));
                }
            }
            v11::ModuleDecl::Attributes(_)
            | v11::ModuleDecl::Expr(_)
            | v11::ModuleDecl::Extern(_)
            | v11::ModuleDecl::HashDirective(_)
            | v11::ModuleDecl::Let(_)
            | v11::ModuleDecl::ModuleAbbrev(_)
            | v11::ModuleDecl::Open(_) => {}
        }
    }
}

/// Recognises `RemoveOptions` and `RemoveOptionsAttribute`, with or without a
/// namespace qualifier or backticks.
fn has_remove_options<'t>(lists: impl Iterator<Item = v11::AttributeList<'t>>) -> bool {
    let mut names = lists
        .flat_map(|list| list.attributes())
        .filter_map(|attribute| attribute.type_name()?.idents().last());
    names.any(is_remove_options)
}

/// Whether an attribute is `RemoveOptions` if this is the last part of its name.
fn is_remove_options(name: &str) -> bool {
    matches!(unquoted(name), "RemoveOptions" | "RemoveOptionsAttribute")
}

/// A field of `Short` and the information `shorten` needs to populate it.
struct Field {
    /// The generated field, with any outer `option` removed.
    copied: RecordField<V>,
    /// Whether `shorten` needs to supply a default for this field.
    was_option: bool,
}

/// Builds a namespace section containing one record's module. An error
/// describes the problem in words that follow the record's name.
fn generate_record_section(
    defn: v11::TypeDefn<'_>,
    namespace: RecordNamespace<'_>,
) -> Result<Namespace<V>, String> {
    let namespace = namespace?;
    let record = match defn.repr() {
        Some(v11::TypeDefnRepr::Record(record)) => record,
        Some(v11::TypeDefnRepr::Unsupported(hidden)) => {
            return Err(format!(
                "has syntax that F# 11 doesn't have: {}",
                hidden.what()
            ));
        }
        _ => return Err("is not a record".to_owned()),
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
        return Err("must have a single, unqualified name".to_owned());
    };
    if name.as_str() == COPY {
        return Err(format!("has the name of the copy, {COPY}"));
    }
    if name.as_str() == PARAMETER {
        // The parameter would hide the record's static members in shorten.
        return Err(format!(
            "has the name of the parameter of {FUNCTION}, {PARAMETER}"
        ));
    }
    let mut fields = Vec::new();
    for item in record.items() {
        let v11::RecordReprItem::Field(field) = item else {
            return Err(
                "includes fields from another type. Declare each field explicitly".to_owned(),
            );
        };
        let token = field.ident().unwrap_or_default();
        fields.push(copy_field(field).map_err(|why| format!("has a field {token}: {why}"))?);
    }
    let entity = |name: Ident| {
        EntityName::new(name).map_err(|name| format!("uses an invalid F# name, {}", name.as_str()))
    };
    let path = path(namespace)?.0.into_vec().into_iter().map(entity);
    let path = Vec1::from_vec(path.collect::<Result<_, _>>()?).ok_or("has no namespace")?;
    let module = NestedModule {
        doc: None,
        attributes: vec![
            Attribute {
                name: EntityRef::Plain(generated_path(["RequireQualifiedAccess"])),
                args: ConstructorArgs::List(Args::Empty),
            },
            Attribute {
                name: EntityRef::Plain(generated_path(["CompilationRepresentation"])),
                args: ConstructorArgs::Value(Expr::Name(ValueRef::Plain(generated_path([
                    "CompilationRepresentationFlags",
                    "ModuleSuffix",
                ])))),
            },
        ],
        access: None,
        name: entity(name.clone())?,
        body: ModuleBody::NonRec(report_constructor_error(ModuleDecls::new(vec![
            declare_short(record.access().map(|_| Access::Public), &fields)?,
            ModuleDecl::Let(define_shorten(name, &fields)?),
        ]))?),
    };
    let decls = report_constructor_error(ModuleDecls::new(vec![ModuleDecl::NestedModule(module)]))?;
    let name = NamespaceName::Named(EntityPath(path));
    report_constructor_error(Namespace::new(name, ModuleBody::NonRec(decls)))
}

/// Formats an error from a `borzoi-print` constructor for the diagnostic.
fn report_constructor_error<T, E: std::fmt::Debug>(built: Result<T, E>) -> Result<T, String> {
    built.map_err(|why| format!("is refused: {why:?}"))
}

/// Copies a field's name, attributes and mutability, removing at most one
/// layer of `option` from its type.
fn copy_field(field: v11::RecordFieldDecl<'_>) -> Result<Field, String> {
    let written = field.ty().ok_or("it has no type")?;
    // Check the original syntax before converting the type. The printer
    // discards parentheses, but (int option) must keep its option.
    let option = option_argument(written);
    let ty = field_type(option.unwrap_or(written))?;
    if references_short(&ty) {
        return Err(format!(
            "its type is of a {COPY} that would clash with the generated type. \
             Qualify the reference to {COPY} with its namespace or module"
        ));
    }
    Ok(Field {
        copied: RecordField {
            doc: None,
            attributes: attributes(field.attributes())?,
            is_mutable: field.is_mutable(),
            name: identifier(field.ident().ok_or("it has no name")?)?,
            ty,
        },
        was_option: option.is_some(),
    })
}

/// Returns the argument of an unqualified `option` type, or `None` for other types.
fn option_argument(ty: v11::Type<'_>) -> Option<v11::Type<'_>> {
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

/// Checks whether the field type refers to an unqualified `Short` anywhere.
/// For example, `Short list` would refer to the generated record, but
/// `M.Short`, `global.Short` and `Short<int>` are distinct types.
fn references_short(ty: &Type) -> bool {
    match ty {
        Type::Name(name) => *name == EntityRef::single(generated_ident(COPY)),
        Type::App { args, .. } => args.as_slice().iter().any(references_short),
        Type::Fun { arg, ret } => references_short(arg) || references_short(ret),
        Type::Tuple(items) => items.as_slice().iter().any(references_short),
        Type::Array { elem, .. } => references_short(elem),
        Type::Var(_) | Type::Anon => false,
    }
}

/// Declares `Short` with the accessibility of the original record's representation.
fn declare_short(access: Option<Access>, fields: &[Field]) -> Result<ModuleDecl<V>, String> {
    let fields = fields.iter().map(|field| field.copied.clone()).collect();
    let repr = TypeRepr::Record {
        fields: Vec1::from_vec(fields).ok_or("has no fields")?,
        members: Vec::new(),
    };
    let name = EntityName::new(generated_ident(COPY)).expect("a type's name");
    let defn = report_constructor_error(TypeDefn::new(Vec::new(), access, name, Vec::new(), repr))?;
    Ok(ModuleDecl::Types(Vec1::new(defn, Vec::new())))
}

/// Builds `shorten` for a single record. It copies ordinary fields and
/// calls the corresponding `Default` member for each missing value.
fn define_shorten(record: &Ident, fields: &[Field]) -> Result<ModuleBindings<V>, String> {
    let input = || generated_ident(PARAMETER);
    let values = fields.iter().map(|Field { copied, was_option }| {
        let field = &copied.name;
        let value = Expr::Name(ValueRef::Plain(LongIdent(Vec1::new(
            input(),
            vec![field.clone()],
        ))));
        let value = if *was_option {
            let default =
                report_constructor_error(Ident::new(&format!("Default{}", field.as_str())))?;
            let default = LongIdent(Vec1::new(record.clone(), vec![default]));
            default_with(value, default)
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
        pat: Box::new(Pat::Name(ValueRef::single(input()))),
        ty: Type::Name(EntityRef::single(record.clone())),
    };
    let head = BindingHead::Function {
        access: None,
        name: ValueName::Ident(generated_ident(FUNCTION)),
        params: report_constructor_error(Params::new(Vec1::new(param, Vec::new())))?,
    };
    let body = Expr::Typed {
        expr: Box::new(copy),
        ty: Type::Name(EntityRef::Plain(generated_path([COPY]))),
    };
    let binding = report_constructor_error(Binding::new(Vec::new(), false, head, body))?;
    report_constructor_error(ModuleBindings::new(LetBindings::NonRec(Box::new(binding))))
}

/// Builds the expression `value |> Option.defaultWith default`.
fn default_with(value: Expr<V>, default: LongIdent) -> Expr<V> {
    let pipe = Operator::new("|>").ok().and_then(InfixOperator::new);
    Expr::Infix {
        op: pipe.expect("an infix operator"),
        lhs: Box::new(value),
        rhs: Box::new(Expr::App {
            func: Box::new(Expr::Name(ValueRef::Plain(generated_path([
                "Option",
                "defaultWith",
            ])))),
            arg: Box::new(Expr::Name(ValueRef::Plain(default))),
        }),
    }
}

/// Constructs an identifier from a name fixed by the generator.
fn generated_ident(text: &str) -> Ident {
    Ident::new(text).expect("a name")
}

/// Constructs a qualified name such as `Option.defaultWith`.
fn generated_path<const N: usize>(names: [&str; N]) -> LongIdent {
    let names = names.into_iter().map(generated_ident).collect();
    LongIdent(Vec1::from_vec(names).expect("a name or more"))
}
