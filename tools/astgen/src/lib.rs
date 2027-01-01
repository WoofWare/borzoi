//! Generate the Rust types that Borzoi uses to read F# syntax trees.
//!
//! Different versions of F# support different syntax. For example, F# 5
//! introduced interpolated strings. Code that reads an F# 5 tree can match
//! on `v5::Expr::InterpString`. Code that reads an F# 4.7 tree never needs
//! to handle that variant.
//!
//! Each version has a module called a *facade* that exposes the types and
//! methods for that version. The *union* includes syntax from every version.
//! A *lock* lists the types, variants and accessors in one of these APIs.
//! For example, `crates/cst/facades/v5.lock` lists the API for F# 5.
//!
//! # Updating the generated files
//!
//! Run `cargo run -p borzoi-astgen --example generate` from the repository
//! root. Commit the generated files alongside the change that required them.
//! Run `cargo test -p borzoi-astgen` to check that they agree.
//!
//! Which file to edit depends on what you're changing.
//!
//! - To add a node or enum to the union, edit the tables in [`CATEGORIES`].
//! - To add an accessor, implement it in `crates/cst/src/syntax/union.rs`.
//!   For example, [`accessors`] reads the signature of `ParenExpr::inner`
//!   and [`shape`] records that the method returns an optional expression.
//! - To specify when F# introduced a syntax kind, edit
//!   `crates/cst/language-features.tsv`. Both the parser and the [`facade`]
//!   generator use this [table](features).
//!
//! # Published versions
//!
//! The generator derives the preview API from the union. For a published
//! version it reads the existing lock so that changes to the union don't
//! silently change the API. A [test program](consumer) written at publication
//! time must still compile. The same lock defines the [binary format](wire)
//! that source generators use to read a tree.
//!
//! See “Publishing a facade” in `docs/ast-versioning-plan.md` for how to
//! publish a version or add an accessor to a published API.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use borzoi_spawn::BoundedCommand;

pub mod accessors;
pub mod consumer;
pub mod facade;
pub mod features;
pub mod lock;
pub mod shape;
pub mod views;
pub mod wire;

use lock::{Line, Lock, Payload};
use shape::{Elem, Names};

/// Describes a Rust type that wraps a `SyntaxNode`, such as `AppExpr`.
pub struct Node {
    /// The name of the Rust type.
    pub name: &'static str,
    /// The syntax kinds this type accepts. Leave this empty to derive a
    /// single kind from [`Self::name`] using [`screaming_snake`]. For example,
    /// `LongIdentType` accepts `LONG_IDENT_TYPE`. List the kinds explicitly
    /// for exceptions such as `AppExpr`, which accepts both `APP_EXPR` and
    /// `INFIX_APP_EXPR`.
    pub kinds: &'static [&'static str],
}

/// Describes an enum such as `Expr` that lets callers match on a node's type.
/// Each variant wraps one [`Node`]. We call this a *dispatch enum*.
pub struct Enum {
    /// The name of the Rust enum.
    pub name: &'static str,
    /// Pairs of variant names and node types in declaration order.
    /// For example, `("Hash", "HashConstraintType")` generates the variant
    /// `Type::Hash(HashConstraintType)`.
    pub variants: &'static [(&'static str, &'static str)],
}

/// Describes an enum that an accessor computes from the syntax it finds.
/// For example, `ModuleOrNamespace::kind` uses the header of an F# file to
/// distinguish a named module from an anonymous one.
pub struct ValueEnum {
    /// The enum's Rust name.
    pub name: &'static str,
    /// Its doc comment, one entry per line.
    pub doc: &'static [&'static str],
    /// The traits it derives, in `#[derive]` order.
    pub derives: &'static [&'static str],
    /// Its variants, in declaration order.
    pub variants: &'static [ValueVariant],
}

/// One variant of a [`ValueEnum`].
pub struct ValueVariant {
    /// The variant's name.
    pub name: &'static str,
    /// Its doc comment, one entry per line (empty for none).
    pub doc: &'static [&'static str],
    /// The fields of this variant, if any.
    pub fields: Fields,
}

/// The fields of a [`ValueVariant`]. Write each type as Rust source that
/// [`shape::classify`] can recognise.
pub enum Fields {
    /// A variant without fields.
    Unit,
    /// Positional fields.
    Tuple(&'static [&'static str]),
    /// Named fields, `(name, type)`.
    Named(&'static [(&'static str, &'static str)]),
}

/// The nodes and enums that belong together in one generated Rust module.
pub struct Category {
    /// Path of the generated file relative to the repository root.
    pub path: &'static str,
    /// First line of the module documentation.
    pub summary: &'static str,
    /// All the node types that the dispatch enums in this module can wrap.
    pub nodes: &'static [Node],
    /// Enums that let callers match on those node types.
    pub enums: &'static [Enum],
    /// Enums computed by accessors, such as `TupleSegment`.
    pub value_enums: &'static [ValueEnum],
}

/// The union's generated modules, one entry per file.
pub const CATEGORIES: &[Category] = &[
    Category {
        path: "crates/cst/src/syntax/generated/union_types.rs",
        summary: "F# types and the nodes that each `Type` variant wraps.",
        nodes: TYPE_NODES,
        enums: TYPE_ENUMS,
        value_enums: &[],
    },
    Category {
        path: "crates/cst/src/syntax/generated/union_pats.rs",
        summary: "F# patterns and the nodes that each `Pat` variant wraps.",
        nodes: PAT_NODES,
        enums: PAT_ENUMS,
        value_enums: &[],
    },
    Category {
        path: "crates/cst/src/syntax/generated/union_exprs.rs",
        summary: "F# expressions and the nodes that each `Expr` variant wraps.",
        nodes: EXPR_NODES,
        enums: EXPR_ENUMS,
        value_enums: &[],
    },
    Category {
        path: "crates/cst/src/syntax/generated/union_decls.rs",
        summary: "Declarations in implementation and signature files, measures and rational constants.",
        nodes: DECL_NODES,
        enums: DECL_ENUMS,
        value_enums: &[],
    },
    Category {
        path: "crates/cst/src/syntax/generated/union_standalone.rs",
        summary: "File roots, bindings, qualified names and values returned by accessors.",
        nodes: STANDALONE_NODES,
        enums: STANDALONE_ENUMS,
        value_enums: VALUE_ENUMS,
    },
];

/// The nodes wrapped by `Type`, in variant order.
pub const TYPE_NODES: &[Node] = &[
    Node {
        name: "LongIdentType",
        kinds: &[],
    },
    Node {
        name: "AnonType",
        kinds: &[],
    },
    Node {
        name: "ParenType",
        kinds: &[],
    },
    Node {
        name: "VarType",
        kinds: &[],
    },
    Node {
        name: "FunType",
        kinds: &[],
    },
    Node {
        name: "TupleType",
        kinds: &[],
    },
    Node {
        name: "AppType",
        kinds: &[],
    },
    Node {
        name: "LongIdentAppType",
        kinds: &[],
    },
    Node {
        name: "ArrayType",
        kinds: &[],
    },
    Node {
        name: "HashConstraintType",
        kinds: &[],
    },
    Node {
        name: "AnonRecdType",
        kinds: &[],
    },
    Node {
        name: "WithNullType",
        kinds: &[],
    },
    Node {
        name: "ConstrainedType",
        kinds: &[],
    },
    Node {
        name: "IntersectionType",
        kinds: &[],
    },
    Node {
        name: "MeasurePowerType",
        kinds: &[],
    },
    Node {
        name: "StaticConstType",
        kinds: &[],
    },
    Node {
        name: "StaticConstExprType",
        kinds: &[],
    },
    Node {
        name: "StaticConstNamedType",
        kinds: &[],
    },
    Node {
        name: "StaticConstNullType",
        kinds: &[],
    },
    Node {
        name: "SignatureParameterType",
        kinds: &[],
    },
];

/// The variants of `Type` and the nodes they wrap.
pub const TYPE_ENUMS: &[Enum] = &[Enum {
    name: "Type",
    variants: &[
        ("LongIdent", "LongIdentType"),
        ("Anon", "AnonType"),
        ("Paren", "ParenType"),
        ("Var", "VarType"),
        ("Fun", "FunType"),
        ("Tuple", "TupleType"),
        ("App", "AppType"),
        ("LongIdentApp", "LongIdentAppType"),
        ("Array", "ArrayType"),
        ("Hash", "HashConstraintType"),
        ("AnonRecd", "AnonRecdType"),
        ("WithNull", "WithNullType"),
        ("Constrained", "ConstrainedType"),
        ("Intersection", "IntersectionType"),
        ("MeasurePower", "MeasurePowerType"),
        ("StaticConst", "StaticConstType"),
        ("StaticConstExpr", "StaticConstExprType"),
        ("StaticConstNamed", "StaticConstNamedType"),
        ("StaticConstNull", "StaticConstNullType"),
        ("SignatureParameter", "SignatureParameterType"),
    ],
}];

/// The nodes wrapped by `Pat`, in variant order.
pub const PAT_NODES: &[Node] = &[
    Node {
        name: "NamedPat",
        kinds: &[],
    },
    Node {
        name: "LongIdentPat",
        kinds: &[],
    },
    Node {
        name: "WildcardPat",
        kinds: &[],
    },
    Node {
        name: "ParenPat",
        kinds: &[],
    },
    Node {
        name: "ConstPat",
        kinds: &[],
    },
    Node {
        name: "MeasureLitPat",
        kinds: &[],
    },
    Node {
        name: "NullPat",
        kinds: &[],
    },
    Node {
        name: "TypedPat",
        kinds: &[],
    },
    Node {
        name: "TuplePat",
        kinds: &[],
    },
    Node {
        name: "AsPat",
        kinds: &[],
    },
    Node {
        name: "ArrayOrListPat",
        kinds: &[],
    },
    Node {
        name: "RecordPat",
        kinds: &[],
    },
    Node {
        name: "IsInstPat",
        kinds: &[],
    },
    Node {
        name: "ListConsPat",
        kinds: &[],
    },
    Node {
        name: "AndsPat",
        kinds: &[],
    },
    Node {
        name: "OrPat",
        kinds: &[],
    },
    Node {
        name: "AttribPat",
        kinds: &[],
    },
    Node {
        name: "OptionalValPat",
        kinds: &[],
    },
    Node {
        name: "QuotePat",
        kinds: &[],
    },
];

/// The variants of `Pat` and the nodes they wrap.
pub const PAT_ENUMS: &[Enum] = &[Enum {
    name: "Pat",
    variants: &[
        ("Named", "NamedPat"),
        ("LongIdent", "LongIdentPat"),
        ("Wildcard", "WildcardPat"),
        ("Paren", "ParenPat"),
        ("Const", "ConstPat"),
        ("MeasureLit", "MeasureLitPat"),
        ("Null", "NullPat"),
        ("Typed", "TypedPat"),
        ("Tuple", "TuplePat"),
        ("As", "AsPat"),
        ("ArrayOrList", "ArrayOrListPat"),
        ("Record", "RecordPat"),
        ("IsInst", "IsInstPat"),
        ("ListCons", "ListConsPat"),
        ("Ands", "AndsPat"),
        ("Or", "OrPat"),
        ("Attrib", "AttribPat"),
        ("OptionalVal", "OptionalValPat"),
        ("Quote", "QuotePat"),
    ],
}];

/// The nodes wrapped by `Expr`. Each of `AppExpr` and `YieldExpr` accepts two kinds.
pub const EXPR_NODES: &[Node] = &[
    Node {
        name: "ConstExpr",
        kinds: &[],
    },
    Node {
        name: "MeasureLitExpr",
        kinds: &[],
    },
    Node {
        name: "NullExpr",
        kinds: &[],
    },
    Node {
        name: "IdentExpr",
        kinds: &[],
    },
    Node {
        name: "LongIdentExpr",
        kinds: &[],
    },
    Node {
        name: "TyparExpr",
        kinds: &[],
    },
    Node {
        name: "ParenExpr",
        kinds: &[],
    },
    Node {
        name: "TupleExpr",
        kinds: &[],
    },
    Node {
        name: "AppExpr",
        kinds: &["APP_EXPR", "INFIX_APP_EXPR"],
    },
    Node {
        name: "DotGetExpr",
        kinds: &[],
    },
    Node {
        name: "DynamicExpr",
        kinds: &[],
    },
    Node {
        name: "DotLambdaExpr",
        kinds: &[],
    },
    Node {
        name: "DotIndexedGetExpr",
        kinds: &[],
    },
    Node {
        name: "TypeAppExpr",
        kinds: &[],
    },
    Node {
        name: "IndexRangeExpr",
        kinds: &[],
    },
    Node {
        name: "IndexFromEndExpr",
        kinds: &[],
    },
    Node {
        name: "AddressOfExpr",
        kinds: &[],
    },
    Node {
        name: "NewExpr",
        kinds: &[],
    },
    Node {
        name: "ObjExpr",
        kinds: &[],
    },
    Node {
        name: "InferredUpcastExpr",
        kinds: &[],
    },
    Node {
        name: "InferredDowncastExpr",
        kinds: &[],
    },
    Node {
        name: "LazyExpr",
        kinds: &[],
    },
    Node {
        name: "AssertExpr",
        kinds: &[],
    },
    Node {
        name: "FixedExpr",
        kinds: &[],
    },
    Node {
        name: "AssignExpr",
        kinds: &[],
    },
    Node {
        name: "TypedExpr",
        kinds: &[],
    },
    Node {
        name: "TypeTestExpr",
        kinds: &[],
    },
    Node {
        name: "UpcastExpr",
        kinds: &[],
    },
    Node {
        name: "DowncastExpr",
        kinds: &[],
    },
    Node {
        name: "ConsExpr",
        kinds: &[],
    },
    Node {
        name: "JoinInExpr",
        kinds: &[],
    },
    Node {
        name: "IfThenElseExpr",
        kinds: &[],
    },
    Node {
        name: "SequentialExpr",
        kinds: &[],
    },
    Node {
        name: "InterpStringExpr",
        kinds: &[],
    },
    Node {
        name: "FunExpr",
        kinds: &[],
    },
    Node {
        name: "QuoteExpr",
        kinds: &[],
    },
    Node {
        name: "InlineIlExpr",
        kinds: &[],
    },
    Node {
        name: "TraitCallExpr",
        kinds: &[],
    },
    Node {
        name: "StaticOptimizationExpr",
        kinds: &[],
    },
    Node {
        name: "LibraryOnlyFieldGetExpr",
        kinds: &[],
    },
    Node {
        name: "DotMissingExpr",
        kinds: &[],
    },
    Node {
        name: "ComputationExpr",
        kinds: &[],
    },
    Node {
        name: "RecordExpr",
        kinds: &[],
    },
    Node {
        name: "AnonRecdExpr",
        kinds: &[],
    },
    Node {
        name: "ArrayOrListExpr",
        kinds: &[],
    },
    Node {
        name: "YieldExpr",
        kinds: &["YIELD_OR_RETURN_EXPR", "YIELD_OR_RETURN_FROM_EXPR"],
    },
    Node {
        name: "DoBangExpr",
        kinds: &[],
    },
    Node {
        name: "DoExpr",
        kinds: &[],
    },
    Node {
        name: "LetOrUseExpr",
        kinds: &[],
    },
    Node {
        name: "MatchExpr",
        kinds: &[],
    },
    Node {
        name: "MatchLambdaExpr",
        kinds: &[],
    },
    Node {
        name: "MatchBangExpr",
        kinds: &[],
    },
    Node {
        name: "WhileExpr",
        kinds: &[],
    },
    Node {
        name: "WhileBangExpr",
        kinds: &[],
    },
    Node {
        name: "ForEachExpr",
        kinds: &[],
    },
    Node {
        name: "ForExpr",
        kinds: &[],
    },
    Node {
        name: "TryExpr",
        kinds: &[],
    },
];

/// The variants of `Expr` and the nodes they wrap.
pub const EXPR_ENUMS: &[Enum] = &[Enum {
    name: "Expr",
    variants: &[
        ("Const", "ConstExpr"),
        ("MeasureLit", "MeasureLitExpr"),
        ("Null", "NullExpr"),
        ("Ident", "IdentExpr"),
        ("LongIdent", "LongIdentExpr"),
        ("Typar", "TyparExpr"),
        ("Paren", "ParenExpr"),
        ("Tuple", "TupleExpr"),
        ("App", "AppExpr"),
        ("DotGet", "DotGetExpr"),
        ("Dynamic", "DynamicExpr"),
        ("DotLambda", "DotLambdaExpr"),
        ("DotIndexedGet", "DotIndexedGetExpr"),
        ("TypeApp", "TypeAppExpr"),
        ("IndexRange", "IndexRangeExpr"),
        ("IndexFromEnd", "IndexFromEndExpr"),
        ("AddressOf", "AddressOfExpr"),
        ("New", "NewExpr"),
        ("ObjExpr", "ObjExpr"),
        ("InferredUpcast", "InferredUpcastExpr"),
        ("InferredDowncast", "InferredDowncastExpr"),
        ("Lazy", "LazyExpr"),
        ("Assert", "AssertExpr"),
        ("Fixed", "FixedExpr"),
        ("Assign", "AssignExpr"),
        ("Typed", "TypedExpr"),
        ("TypeTest", "TypeTestExpr"),
        ("Upcast", "UpcastExpr"),
        ("Downcast", "DowncastExpr"),
        ("Cons", "ConsExpr"),
        ("JoinIn", "JoinInExpr"),
        ("IfThenElse", "IfThenElseExpr"),
        ("Sequential", "SequentialExpr"),
        ("InterpString", "InterpStringExpr"),
        ("Fun", "FunExpr"),
        ("Quote", "QuoteExpr"),
        ("InlineIl", "InlineIlExpr"),
        ("TraitCall", "TraitCallExpr"),
        ("StaticOptimization", "StaticOptimizationExpr"),
        ("LibraryOnlyFieldGet", "LibraryOnlyFieldGetExpr"),
        ("DotMissing", "DotMissingExpr"),
        ("Computation", "ComputationExpr"),
        ("Record", "RecordExpr"),
        ("AnonRecd", "AnonRecdExpr"),
        ("ArrayOrList", "ArrayOrListExpr"),
        ("Yield", "YieldExpr"),
        ("DoBang", "DoBangExpr"),
        ("Do", "DoExpr"),
        ("LetOrUse", "LetOrUseExpr"),
        ("Match", "MatchExpr"),
        ("MatchLambda", "MatchLambdaExpr"),
        ("MatchBang", "MatchBangExpr"),
        ("While", "WhileExpr"),
        ("WhileBang", "WhileBangExpr"),
        ("ForEach", "ForEachExpr"),
        ("For", "ForExpr"),
        ("Try", "TryExpr"),
    ],
}];

/// Nodes for declarations, measures and rational constants. A node shared by
/// `ModuleDecl` and `SigDecl` appears only once here.
pub const DECL_NODES: &[Node] = &[
    // ModuleDecl / SigDecl members.
    Node {
        name: "ExprDecl",
        kinds: &[],
    },
    Node {
        name: "LetDecl",
        kinds: &[],
    },
    Node {
        name: "OpenDecl",
        kinds: &[],
    },
    Node {
        name: "NestedModuleDecl",
        kinds: &[],
    },
    Node {
        name: "ModuleAbbrevDecl",
        kinds: &[],
    },
    Node {
        name: "TypeDefnsDecl",
        kinds: &["TYPE_DEFNS"],
    },
    Node {
        name: "ExceptionDefnDecl",
        kinds: &["EXCEPTION_DEFN"],
    },
    Node {
        name: "ExternDecl",
        kinds: &["EXTERN_DECL"],
    },
    Node {
        name: "ExternArg",
        kinds: &["EXTERN_ARG"],
    },
    Node {
        name: "ExternRet",
        kinds: &["EXTERN_RET"],
    },
    Node {
        name: "AttributesDecl",
        kinds: &[],
    },
    Node {
        name: "HashDirectiveDecl",
        kinds: &["HASH_DIRECTIVE_DECL"],
    },
    Node {
        name: "ValDecl",
        kinds: &[],
    },
    // TypeDefnRepr members.
    Node {
        name: "TypeAbbrev",
        kinds: &[],
    },
    Node {
        name: "RecordRepr",
        kinds: &[],
    },
    Node {
        name: "UnionRepr",
        kinds: &[],
    },
    Node {
        name: "EnumRepr",
        kinds: &[],
    },
    Node {
        name: "ObjectModelRepr",
        kinds: &[],
    },
    Node {
        name: "DelegateRepr",
        kinds: &[],
    },
    Node {
        name: "InlineIlRepr",
        kinds: &[],
    },
    // MemberDefn members.
    Node {
        name: "MemberMethod",
        kinds: &["MEMBER_DEFN"],
    },
    Node {
        name: "MemberLetBindings",
        kinds: &[],
    },
    Node {
        name: "MemberDo",
        kinds: &[],
    },
    Node {
        name: "ValField",
        kinds: &[],
    },
    Node {
        name: "InheritMember",
        kinds: &[],
    },
    Node {
        name: "InterfaceImpl",
        kinds: &[],
    },
    Node {
        name: "GetSetMember",
        kinds: &[],
    },
    Node {
        name: "AutoProperty",
        kinds: &[],
    },
    Node {
        name: "AbstractSlot",
        kinds: &[],
    },
    Node {
        name: "MemberSig",
        kinds: &[],
    },
    // Measure members.
    Node {
        name: "MeasureSeq",
        kinds: &[],
    },
    Node {
        name: "MeasureNamed",
        kinds: &[],
    },
    Node {
        name: "MeasureProduct",
        kinds: &[],
    },
    Node {
        name: "MeasureDivide",
        kinds: &[],
    },
    Node {
        name: "MeasurePower",
        kinds: &[],
    },
    Node {
        name: "MeasureOne",
        kinds: &[],
    },
    Node {
        name: "MeasureAnon",
        kinds: &[],
    },
    Node {
        name: "MeasureVar",
        kinds: &[],
    },
    Node {
        name: "MeasureParen",
        kinds: &[],
    },
    // RationalConst members.
    Node {
        name: "RationalConstInteger",
        kinds: &[],
    },
    Node {
        name: "RationalConstRational",
        kinds: &[],
    },
    Node {
        name: "RationalConstNegate",
        kinds: &[],
    },
    Node {
        name: "RationalConstParen",
        kinds: &[],
    },
];

/// Enums for declarations, measures and rational constants.
pub const DECL_ENUMS: &[Enum] = &[
    Enum {
        name: "ModuleDecl",
        variants: &[
            ("Expr", "ExprDecl"),
            ("Let", "LetDecl"),
            ("Open", "OpenDecl"),
            ("NestedModule", "NestedModuleDecl"),
            ("ModuleAbbrev", "ModuleAbbrevDecl"),
            ("Types", "TypeDefnsDecl"),
            ("Exception", "ExceptionDefnDecl"),
            ("Extern", "ExternDecl"),
            ("Attributes", "AttributesDecl"),
            ("HashDirective", "HashDirectiveDecl"),
        ],
    },
    Enum {
        name: "SigDecl",
        variants: &[
            ("Open", "OpenDecl"),
            ("NestedModule", "NestedModuleDecl"),
            ("ModuleAbbrev", "ModuleAbbrevDecl"),
            ("Val", "ValDecl"),
            ("Types", "TypeDefnsDecl"),
            ("Exception", "ExceptionDefnDecl"),
            ("HashDirective", "HashDirectiveDecl"),
        ],
    },
    Enum {
        name: "TypeDefnRepr",
        variants: &[
            ("Abbrev", "TypeAbbrev"),
            ("Record", "RecordRepr"),
            ("Union", "UnionRepr"),
            ("Enum", "EnumRepr"),
            ("ObjectModel", "ObjectModelRepr"),
            ("Delegate", "DelegateRepr"),
            ("InlineIl", "InlineIlRepr"),
        ],
    },
    Enum {
        name: "MemberDefn",
        variants: &[
            ("Member", "MemberMethod"),
            ("LetBindings", "MemberLetBindings"),
            ("Do", "MemberDo"),
            ("ValField", "ValField"),
            ("Inherit", "InheritMember"),
            ("Interface", "InterfaceImpl"),
            ("GetSetMember", "GetSetMember"),
            ("AutoProperty", "AutoProperty"),
            ("AbstractSlot", "AbstractSlot"),
            ("MemberSig", "MemberSig"),
        ],
    },
    Enum {
        name: "Measure",
        variants: &[
            ("Seq", "MeasureSeq"),
            ("Named", "MeasureNamed"),
            ("Product", "MeasureProduct"),
            ("Divide", "MeasureDivide"),
            ("Power", "MeasurePower"),
            ("One", "MeasureOne"),
            ("Anon", "MeasureAnon"),
            ("Var", "MeasureVar"),
            ("Paren", "MeasureParen"),
        ],
    },
    Enum {
        name: "RationalConst",
        variants: &[
            ("Integer", "RationalConstInteger"),
            ("Rational", "RationalConstRational"),
            ("Negate", "RationalConstNegate"),
            ("Paren", "RationalConstParen"),
        ],
    },
];

/// Nodes such as `Binding` that an accessor can return directly, plus the
/// nodes wrapped by [`STANDALONE_ENUMS`].
pub const STANDALONE_NODES: &[Node] = &[
    // Files and their modules.
    Node {
        name: "ImplFile",
        kinds: &[],
    },
    Node {
        name: "SigFile",
        kinds: &[],
    },
    Node {
        name: "ModuleOrNamespace",
        kinds: &[],
    },
    // Type definitions and their parts.
    Node {
        name: "TypeDefn",
        kinds: &[],
    },
    Node {
        name: "TupleTypeExtensionHead",
        kinds: &[],
    },
    Node {
        name: "TyparDecls",
        kinds: &[],
    },
    Node {
        name: "TyparDecl",
        kinds: &[],
    },
    Node {
        name: "TyparConstraints",
        kinds: &[],
    },
    Node {
        name: "TyparConstraint",
        kinds: &[],
    },
    Node {
        name: "RecordFieldDecl",
        kinds: &[],
    },
    Node {
        name: "RecordSpreadDecl",
        kinds: &[],
    },
    Node {
        name: "UnionCase",
        kinds: &[],
    },
    Node {
        name: "UnionCaseField",
        kinds: &[],
    },
    Node {
        name: "EnumCase",
        kinds: &[],
    },
    Node {
        name: "ImplicitCtor",
        kinds: &[],
    },
    Node {
        name: "GetSetAccessor",
        kinds: &[],
    },
    Node {
        name: "ValSig",
        kinds: &[],
    },
    Node {
        name: "Binding",
        kinds: &[],
    },
    Node {
        name: "BindingReturnInfo",
        kinds: &[],
    },
    // Parts of patterns.
    Node {
        name: "ActivePatName",
        kinds: &[],
    },
    Node {
        name: "NamePatPairs",
        kinds: &[],
    },
    Node {
        name: "NamePatPair",
        kinds: &[],
    },
    Node {
        name: "RecordPatField",
        kinds: &[],
    },
    // Parts of expressions, types and attributes.
    Node {
        name: "LongIdent",
        kinds: &[],
    },
    Node {
        name: "AttributeList",
        kinds: &[],
    },
    Node {
        name: "Attribute",
        kinds: &[],
    },
    Node {
        name: "AnonRecdTypeField",
        kinds: &[],
    },
    Node {
        name: "RecordField",
        kinds: &[],
    },
    Node {
        name: "RecordSpread",
        kinds: &[],
    },
    Node {
        name: "MatchClause",
        kinds: &[],
    },
    // The two child nodes of a `STATIC_OPTIMIZATION_EXPR`.
    Node {
        name: "StaticOptWhenClause",
        kinds: &[],
    },
    Node {
        name: "StaticOptCondition",
        kinds: &[],
    },
];

/// `ParsedInput` distinguishes implementation files from signature files.
/// The record item enums preserve the source order of fields and spreads.
pub const STANDALONE_ENUMS: &[Enum] = &[
    Enum {
        name: "ParsedInput",
        variants: &[("ImplFile", "ImplFile"), ("SigFile", "SigFile")],
    },
    Enum {
        name: "RecordExprItem",
        variants: &[("Field", "RecordField"), ("Spread", "RecordSpread")],
    },
    Enum {
        name: "RecordReprItem",
        variants: &[("Field", "RecordFieldDecl"), ("Spread", "RecordSpreadDecl")],
    },
];

/// Traits for fieldless enums that can serve as hash keys.
const COPY_HASH: &[&str] = &["Debug", "Clone", "Copy", "PartialEq", "Eq", "Hash"];
/// Traits for fieldless enums.
const COPY: &[&str] = &["Debug", "Clone", "Copy", "PartialEq", "Eq"];
/// Traits for enums whose variants contain syntax nodes or tokens.
const HANDLES: &[&str] = &["Debug", "Clone", "PartialEq", "Eq", "Hash"];

/// A variant with no fields or separate documentation.
const fn unit(name: &'static str) -> ValueVariant {
    ValueVariant {
        name,
        doc: &[],
        fields: Fields::Unit,
    }
}

/// The enums computed by accessors in `crates/cst/src/syntax/union.rs`.
/// Their documentation also appears in the generated facades and syntax tree readers.
pub const VALUE_ENUMS: &[ValueEnum] = &[
    ValueEnum {
        name: "ModuleOrNamespaceKind",
        doc: &[
            "How a top-level module or namespace begins in the source file.",
            "",
            "Use [`ModuleOrNamespace::long_id`] to read the name. It returns `None`",
            "both for an anonymous module and for `namespace global`. The kind",
            "distinguishes those two cases.",
        ],
        derives: COPY_HASH,
        variants: &[
            ValueVariant {
                name: "Anon",
                doc: &["An implicit module, as in a file that starts with `let x = 1`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "NamedModule",
                doc: &["`module Foo` — `SynModuleOrNamespaceKind.NamedModule`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "DeclaredNamespace",
                doc: &["`namespace Foo.Bar` — `SynModuleOrNamespaceKind.DeclaredNamespace`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "GlobalNamespace",
                doc: &["`namespace global` declares the global namespace."],
                fields: Fields::Unit,
            },
        ],
    },
    ValueEnum {
        name: "TyparDeclsForm",
        doc: &[
            "Where a declaration places its type parameters relative to the name.",
            "Only the postfix form can include a `when` clause in the parameter list.",
        ],
        derives: COPY,
        variants: &[
            ValueVariant {
                name: "Postfix",
                doc: &["After the name, as in `T<'a, 'b>`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "PrefixList",
                doc: &["In parentheses before the name, as in `('a, 'b) T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "SinglePrefix",
                doc: &["A single parameter before the name, as in `'a T`."],
                fields: Fields::Unit,
            },
        ],
    },
    ValueEnum {
        name: "TyparConstraintKind",
        doc: &[
            "The constraints that [`TyparConstraint::kind`] can identify.",
            "For example, in `'a :> IDisposable` the kind is [`Self::SubtypeOf`]",
            "and [`TyparConstraint::ty`] gives you `IDisposable`.",
            "",
            "For a member constraint, use [`TyparConstraint::member_sig`].",
            "For a constraint on the type itself, use [`TyparConstraint::self_constraint`].",
        ],
        derives: COPY,
        variants: &[
            ValueVariant {
                name: "SubtypeOf",
                doc: &["`'a :> T`. Use [`TyparConstraint::ty`] to read `T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "ValueType",
                doc: &["`'a : struct` — `WhereTyparIsValueType`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "ReferenceType",
                doc: &["`'a : not struct` — `WhereTyparIsReferenceType`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "SupportsNull",
                doc: &["`'a : null` — `WhereTyparSupportsNull`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "NotSupportsNull",
                doc: &["`'a : not null` — `WhereTyparNotSupportsNull`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Comparable",
                doc: &["`'a : comparison` — `WhereTyparIsComparable`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Equatable",
                doc: &["`'a : equality` — `WhereTyparIsEquatable`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Unmanaged",
                doc: &["`'a : unmanaged` — `WhereTyparIsUnmanaged`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Enum",
                doc: &[
                    "`'a : enum<'b>`. [`TyparConstraint::type_args`] yields the underlying type `'b`.",
                ],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Delegate",
                doc: &[
                    "`'a : delegate<args, ret>`. [`TyparConstraint::type_args`] yields",
                    "the argument and return types in that order.",
                ],
                fields: Fields::Unit,
            },
        ],
    },
    ValueEnum {
        name: "MemberLeading",
        doc: &[
            "The keywords that introduce a method, a property or a constructor.",
            "For example, `static member M() = 1` starts with [`Self::StaticMember`].",
            "Only an explicit constructor starts with [`Self::New`].",
        ],
        derives: COPY,
        variants: &[
            unit("Member"),
            unit("StaticMember"),
            unit("Override"),
            unit("Default"),
            unit("New"),
        ],
    },
    ValueEnum {
        name: "MemberSigLeading",
        doc: &[
            "The keywords that introduce a member signature.",
            "For example, `abstract M : int` and `abstract member M : int` have",
            "the same type but different leading keywords.",
        ],
        derives: COPY,
        variants: &[
            ValueVariant {
                name: "Member",
                doc: &["`member M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Static",
                doc: &[
                    "`static` without `member`, as in the constraint `^T : (static Zero : ^T)`.",
                ],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "StaticMember",
                doc: &["`static member M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Abstract",
                doc: &["`abstract M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "AbstractMember",
                doc: &["`abstract member M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "StaticAbstract",
                doc: &["`static abstract M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "StaticAbstractMember",
                doc: &["`static abstract member M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Override",
                doc: &["`override M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "Default",
                doc: &["`default M : T`."],
                fields: Fields::Unit,
            },
            ValueVariant {
                name: "New",
                doc: &["A constructor signature, such as `new : int -> T`."],
                fields: Fields::Unit,
            },
        ],
    },
    ValueEnum {
        name: "AutoPropertyKind",
        doc: &[
            "Which accessors the `with` clause of a member names, where the member is",
            "an auto-property, an abstract slot or a member of a signature file.",
            "",
            "For example, `member val X = 1` has kind [`Self::Member`], as it has no",
            "clause. Adding `with get` gives [`Self::PropertyGet`], and `with get, set`",
            "gives [`Self::PropertyGetSet`]. The parser also recognises `with set` alone",
            "as [`Self::PropertySet`], even though the type checker rejects it in an",
            "auto-property.",
        ],
        derives: COPY_HASH,
        variants: &[
            unit("Member"),
            unit("PropertyGet"),
            unit("PropertySet"),
            unit("PropertyGetSet"),
        ],
    },
    ValueEnum {
        name: "ExternCTypeBase",
        doc: &["The type before any `&`, `*` or `[]` suffixes in an `extern` declaration."],
        derives: HANDLES,
        variants: &[
            ValueVariant {
                name: "Void",
                doc: &["The C `void` keyword."],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
            ValueVariant {
                name: "Path",
                doc: &["A type name such as `int` or `System.IntPtr`."],
                fields: Fields::Tuple(&["LongIdent"]),
            },
        ],
    },
    ValueEnum {
        name: "ExternCTypeSuffix",
        doc: &["A suffix on a type in an `extern` declaration."],
        derives: HANDLES,
        variants: &[
            ValueVariant {
                name: "Byref",
                doc: &["A managed reference, as in `T&`."],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
            ValueVariant {
                name: "Pointer",
                doc: &["A native pointer, as in `T*` or `void*`."],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
            ValueVariant {
                name: "Array",
                doc: &["The array suffix (`T[]`), represented by the opening `[` token."],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
        ],
    },
    ValueEnum {
        name: "InterpStringPart",
        doc: &[
            "One part of an interpolated string, in source order.",
            "",
            "For example, `$\"Total = {total:N2}\"` has three parts. The first",
            "fragment contains `$\"Total = {`. The fill contains the expression",
            "`total` and its format qualifier `N2`. The last fragment contains `}\"`.",
        ],
        derives: &["Debug", "Clone"],
        variants: &[
            ValueVariant {
                name: "Fragment",
                doc: &["Literal text including the adjacent delimiters."],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
            ValueVariant {
                name: "Fill",
                doc: &[
                    "The expression inside the braces and its optional format qualifier.",
                    "For `{x}`, `qualifier` is `None`. For `{x:N2}` it contains the text",
                    "`N2`. A quoted qualifier keeps its backticks.",
                ],
                fields: Fields::Named(&[("expr", "Expr"), ("qualifier", "Option<SyntaxToken>")]),
            },
        ],
    },
    ValueEnum {
        name: "TupleSegment",
        doc: &[
            "One type or separator in the order it appears in a tuple type.",
            "",
            "For example, `int * string * bool` has five segments. The first,",
            "third and fifth are types. The other two are [`Self::Star`] separators.",
            "A unit of measure such as `float<1/s>` uses [`Self::Slash`].",
        ],
        derives: HANDLES,
        variants: &[
            ValueVariant {
                name: "Type",
                doc: &[],
                fields: Fields::Tuple(&["Type"]),
            },
            ValueVariant {
                name: "Star",
                doc: &[],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
            ValueVariant {
                name: "Slash",
                doc: &[],
                fields: Fields::Tuple(&["SyntaxToken"]),
            },
        ],
    },
];

/// Converts a Rust name such as `LongIdentType` to `LONG_IDENT_TYPE`.
/// Each uppercase letter starts a word, even in an acronym.
pub fn screaming_snake(camel: &str) -> String {
    let mut out = String::new();
    for (i, ch) in camel.char_indices() {
        if i > 0 && ch.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(ch.to_ascii_uppercase());
    }
    out
}

/// Returns every syntax kind that the generated node type accepts.
pub(crate) fn node_kinds(node: &Node) -> Vec<String> {
    if node.kinds.is_empty() {
        vec![screaming_snake(node.name)]
    } else {
        node.kinds.iter().map(|k| (*k).to_string()).collect()
    }
}

fn find_node<'a>(nodes: &'a [Node], name: &str) -> &'a Node {
    nodes
        .iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("enum references unknown node {name:?}"))
}

/// Generates a wrapper around `SyntaxNode` and implements `AstNode` for it.
fn generate_node(node: &Node, out: &mut String) {
    // Accessors in union.rs need access to the inner node through `self.0`.
    let kinds = node_kinds(node);
    let can_cast = kinds
        .iter()
        .map(|k| format!("SyntaxKind::{k}"))
        .collect::<Vec<_>>()
        .join(" | ");
    out.push_str(&format!(
        "#[derive(Debug, Clone, PartialEq, Eq, Hash)]\n\
         pub struct {name}(pub(crate) SyntaxNode);\n\n\
         impl AstNode for {name} {{\n\
         fn can_cast(kind: SyntaxKind) -> bool {{ matches!(kind, {can_cast}) }}\n\
         fn cast(node: SyntaxNode) -> Option<Self> {{\n\
         if Self::can_cast(node.kind()) {{ Some(Self(node)) }} else {{ None }}\n\
         }}\n\
         fn syntax(&self) -> &SyntaxNode {{ &self.0 }}\n\
         }}\n\n",
        name = node.name,
    ));
}

/// Generates a dispatch enum and implements `AstNode` for it.
fn generate_dispatch_enum(e: &Enum, nodes: &[Node], out: &mut String) {
    let variants: Vec<(&str, &str, Vec<String>)> = e
        .variants
        .iter()
        .map(|(variant, node)| (*variant, *node, node_kinds(find_node(nodes, node))))
        .collect();
    gen_enum_with_kinds(e.name, &variants, out);
}

/// Generates an enum from a list of variant names, node types and accepted
/// syntax kinds. Casting a node whose kind is absent returns `None`.
pub(crate) fn gen_enum_with_kinds(
    name: &str,
    variants: &[(&str, &str, Vec<String>)],
    out: &mut String,
) {
    let mut variant_decls = String::new();
    let mut all_kinds: Vec<String> = Vec::new();
    let mut cast_arms = String::new();
    let mut syntax_arms = String::new();
    for (variant, node_name, kinds) in variants {
        variant_decls.push_str(&format!("    {variant}({node_name}),\n"));
        syntax_arms.push_str(&format!(
            "            {name}::{variant}(n) => n.syntax(),\n"
        ));
        for kind in kinds.iter().cloned() {
            cast_arms.push_str(&format!(
                "            SyntaxKind::{kind} => {node_name}::cast(node).map({name}::{variant}),\n",
            ));
            all_kinds.push(kind);
        }
    }
    let can_cast = all_kinds
        .iter()
        .map(|k| format!("SyntaxKind::{k}"))
        .collect::<Vec<_>>()
        .join(" | ");
    out.push_str(&format!(
        "#[derive(Debug, Clone, PartialEq, Eq, Hash)]\n\
         pub enum {name} {{\n{variant_decls}}}\n\n\
         impl AstNode for {name} {{\n\
         fn can_cast(kind: SyntaxKind) -> bool {{ matches!(kind, {can_cast}) }}\n\
         fn cast(node: SyntaxNode) -> Option<Self> {{\n\
         match node.kind() {{\n{cast_arms}            _ => None,\n}}\n\
         }}\n\
         fn syntax(&self) -> &SyntaxNode {{\n\
         match self {{\n{syntax_arms}}}\n\
         }}\n\
         }}\n",
    ));
}

/// Appends a Rust doc comment with the given indentation.
fn push_doc(doc: &[&str], indent: &str, out: &mut String) {
    for line in doc {
        if line.is_empty() {
            out.push_str(&format!("{indent}///\n"));
        } else {
            out.push_str(&format!("{indent}/// {line}\n"));
        }
    }
}

/// Lists the Rust types of the fields across all variants.
fn field_types(v: &ValueEnum) -> impl Iterator<Item = &'static str> + '_ {
    v.variants.iter().flat_map(|variant| match variant.fields {
        Fields::Unit => Vec::new(),
        Fields::Tuple(types) => types.to_vec(),
        Fields::Named(fields) => fields.iter().map(|(_, ty)| *ty).collect(),
    })
}

/// Generates a value enum with documentation for its variants.
fn generate_value_enum(v: &ValueEnum, out: &mut String) {
    push_doc(v.doc, "", out);
    out.push_str(&format!(
        "#[derive({})]\npub enum {} {{\n",
        v.derives.join(", "),
        v.name
    ));
    for variant in v.variants {
        push_doc(variant.doc, "    ", out);
        match variant.fields {
            Fields::Unit => out.push_str(&format!("    {},\n", variant.name)),
            Fields::Tuple(types) => {
                out.push_str(&format!("    {}({}),\n", variant.name, types.join(", ")));
            }
            Fields::Named(fields) => {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(name, ty)| format!("{name}: {ty}"))
                    .collect();
                out.push_str(&format!(
                    "    {} {{ {} }},\n",
                    variant.name,
                    fields.join(", ")
                ));
            }
        }
    }
    out.push_str("}\n\n");
}

/// The category declaring the node, dispatch enum or value enum `name`.
fn category_for_type(name: &str) -> &'static Category {
    CATEGORIES
        .iter()
        .find(|c| {
            c.nodes.iter().any(|n| n.name == name)
                || c.enums.iter().any(|e| e.name == name)
                || c.value_enums.iter().any(|v| v.name == name)
        })
        .unwrap_or_else(|| panic!("no category declares the type `{name}`"))
}

/// Imports the common syntax types and any field types from other modules.
fn category_imports(category: &Category) -> String {
    let names = table_names();
    let mut substrate = vec!["AstNode", "SyntaxKind", "SyntaxNode"];
    let mut foreign: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for v in category.value_enums {
        for ty in field_types(v) {
            let shape = shape::classify_str(ty, &names)
                .unwrap_or_else(|e| panic!("invalid field type `{ty}` in enum `{}`: {e}", v.name));
            for elem in shape.elem().leaves() {
                match elem {
                    Elem::Token if !substrate.contains(&"SyntaxToken") => {
                        substrate.push("SyntaxToken");
                    }
                    Elem::Node(n) | Elem::Enum(n) | Elem::Value(n) => {
                        let home = category_for_type(n);
                        if home.path != category.path {
                            foreign
                                .entry(module_name_from_path(home.path))
                                .or_default()
                                .insert(n.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let mut out = format!("use crate::syntax::{{{}}};\n", substrate.join(", "));
    for (module, names) in foreign {
        let names: Vec<String> = names.into_iter().collect();
        out.push_str(&format!("use super::{module}::{{{}}};\n", names.join(", ")));
    }
    out.push('\n');
    out
}

/// Returns the formatted Rust source for one of the union's modules.
pub fn generate(category: &Category) -> String {
    let mut out = format!(
        "// Generated by `tools/astgen`. Do not edit by hand.\n\
         // Regenerate with `cargo run -p borzoi-astgen --example generate`.\n\
         //! {summary}\n\
         //!\n\
         //! See `crates/cst/src/syntax/union.rs` for the accessors.\n\n\
         {imports}",
        summary = category.summary,
        imports = category_imports(category),
    );
    for node in category.nodes {
        generate_node(node, &mut out);
    }
    for e in category.enums {
        generate_dispatch_enum(e, category.nodes, &mut out);
    }
    for v in category.value_enums {
        generate_value_enum(v, &mut out);
    }
    reformat(&out)
}

/// Groups the names in [`CATEGORIES`] by node, dispatch enum and value enum.
pub fn table_names() -> Names {
    let mut names = Names::default();
    for category in CATEGORIES {
        names
            .nodes
            .extend(category.nodes.iter().map(|n| n.name.to_string()));
        names
            .enums
            .extend(category.enums.iter().map(|e| e.name.to_string()));
        names
            .values
            .extend(category.value_enums.iter().map(|v| v.name.to_string()));
    }
    names
}

/// Path to the union lock file from the repository root.
pub const UNION_LOCK_PATH: &str = "crates/cst/facades/union.lock";

/// Builds a description of the union API from the tables in [`CATEGORIES`]
/// and the public methods in `crates/cst/src/syntax/union.rs`.
///
/// # Panics
///
/// Panics if [`lock_from`] cannot build a valid lock.
pub fn union_lock() -> Lock {
    lock_from(accessors::UNION_SOURCE)
}

/// Builds the union lock from the supplied contents of `union.rs`.
///
/// # Panics
///
/// Panics if [`accessors::read_accessors`] cannot read a method, a field
/// type is unsupported or [`lock::Lock::check`] reports an inconsistent API.
pub fn lock_from(union_source: &str) -> Lock {
    let names = table_names();
    let mut lines = BTreeSet::new();
    for category in CATEGORIES {
        for node in category.nodes {
            for kind in node_kinds(node) {
                lines.insert(Line::Node {
                    node: node.name.to_string(),
                    kind,
                });
            }
        }
        for e in category.enums {
            for (variant, node) in e.variants {
                lines.insert(Line::Enum {
                    name: e.name.to_string(),
                    variant: variant.to_string(),
                    node: node.to_string(),
                });
            }
        }
        for v in category.value_enums {
            for derive in v.derives {
                lines.insert(Line::Derive {
                    name: v.name.to_string(),
                    trait_: derive.to_string(),
                });
            }
            for variant in v.variants {
                let field = |ty: &str| {
                    shape::classify_str(ty, &names).unwrap_or_else(|e| {
                        panic!(
                            "invalid field type `{ty}` in `{}::{}`: {e}",
                            v.name, variant.name
                        )
                    })
                };
                let payload = match variant.fields {
                    Fields::Unit => Payload::Unit,
                    Fields::Tuple(types) => {
                        Payload::Tuple(types.iter().map(|t| field(t)).collect())
                    }
                    Fields::Named(fields) => Payload::Named(
                        fields
                            .iter()
                            .map(|(name, ty)| (name.to_string(), field(ty)))
                            .collect(),
                    ),
                };
                lines.insert(Line::Value {
                    name: v.name.to_string(),
                    variant: variant.name.to_string(),
                    payload,
                });
            }
        }
    }
    let read = accessors::read_accessors(union_source, &names).unwrap_or_else(|errors| {
        panic!(
            "cannot build the union lock from {}:\n  {}",
            accessors::UNION_PATH,
            errors.join("\n  ")
        )
    });
    for accessor in read {
        lines.insert(Line::Accessor {
            owner: accessor.owner,
            name: accessor.name,
            shape: accessor.shape,
            delegate: None,
        });
    }
    let lock = Lock { lines };
    let errors = lock.check();
    assert!(
        errors.is_empty(),
        "the union lock contains inconsistent declarations:\n  {}",
        errors.join("\n  ")
    );
    lock
}

/// The generated-module name for a category path, e.g. `union_types`.
fn module_name_from_path(path: &str) -> &str {
    path.rsplit('/')
        .next()
        .and_then(|f| f.strip_suffix(".rs"))
        .expect("category path is `…/<module>.rs`")
}

/// Returns the path and contents of each file the generator should write.
/// Paths are relative to the repository root. This includes the Rust
/// modules, locks, schemas and test data for the syntax tree APIs.
///
/// Published locks and their test programs stay out of the result unless
/// they need to be created or regenerated for a new [epoch](facade::FREEZE_EPOCH).
/// To find files to remove, see [`facade::obsolete_fixtures`].
pub fn all_outputs() -> Vec<(String, String)> {
    let rows = features::feature_table();
    let mut out: Vec<(String, String)> = CATEGORIES
        .iter()
        .map(|c| (c.path.to_string(), generate(c)))
        .collect();
    out.push((
        features::OUTPUT_PATH.to_string(),
        features::generate_features(&rows),
    ));
    let union = union_lock();
    out.push((UNION_LOCK_PATH.to_string(), lock::render("union", &union)));
    out.extend(facade::outputs(&rows, &union));
    out.push((views::OUTPUT_PATH.to_string(), views::generate()));
    out
}

/// Formats generated Rust source for edition 2024.
///
/// # Panics
///
/// Panics if `rustfmt` is missing from `PATH`, fails or returns invalid UTF-8.
pub fn reformat(src: &str) -> String {
    // A generated file can fill a pipe. BoundedCommand reads both output
    // streams while sending input so rustfmt can keep making progress.
    let mut cmd = Command::new("rustfmt");
    cmd.args(["--edition", "2024", "--emit", "stdout"]);
    let output = BoundedCommand::new(cmd)
        .stdin_bytes(src.as_bytes().to_vec())
        .run_ok("rustfmt");
    String::from_utf8(output.stdout).expect("rustfmt must return UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screaming_snake_matches_node_kinds() {
        assert_eq!(screaming_snake("LongIdentType"), "LONG_IDENT_TYPE");
        assert_eq!(
            screaming_snake("HashConstraintType"),
            "HASH_CONSTRAINT_TYPE"
        );
        assert_eq!(screaming_snake("OptionalValPat"), "OPTIONAL_VAL_PAT");
        assert_eq!(screaming_snake("WithNullType"), "WITH_NULL_TYPE");
    }

    #[test]
    fn every_enum_variant_has_a_node() {
        for category in CATEGORIES {
            for e in category.enums {
                for (_, node_name) in e.variants {
                    let _ = find_node(category.nodes, node_name);
                }
            }
        }
    }
}

#[cfg(test)]
mod lock_tests {
    use std::collections::BTreeMap;

    use syn::visit::Visit;

    use super::*;

    /// Counts every `pub fn` anywhere in a file, however deeply nested.
    #[derive(Default)]
    struct PubFns(usize);

    impl<'ast> Visit<'ast> for PubFns {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            self.0 += usize::from(matches!(f.vis, syn::Visibility::Public(_)));
            syn::visit::visit_item_fn(self, f);
        }

        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            self.0 += usize::from(matches!(f.vis, syn::Visibility::Public(_)));
            syn::visit::visit_impl_item_fn(self, f);
        }
    }

    #[test]
    fn the_lock_lists_every_public_function_in_union_rs() {
        // syn skips macro bodies. A separate line count catches public
        // functions written out inside those bodies.
        let locked = union_lock()
            .lines
            .iter()
            .filter(|l| matches!(l, Line::Accessor { .. }))
            .count();
        let mut walk = PubFns::default();
        walk.visit_file(&syn::parse_file(accessors::UNION_SOURCE).unwrap());
        let scanned = accessors::UNION_SOURCE
            .lines()
            .filter(|l| l.trim_start().starts_with("pub fn "))
            .count();
        assert!(locked > 300, "only {locked} accessors were read");
        assert_eq!(
            walk.0, locked,
            "public function count in the syntax tree differs from the lock"
        );
        assert_eq!(
            scanned, locked,
            "number of `pub fn` lines differs from the lock"
        );
    }

    #[test]
    fn each_kind_in_the_lock_exists_and_identifies_one_node_type() {
        let kinds_rs = include_str!("../../../crates/cst/src/syntax/kinds.rs");
        let file = syn::parse_file(kinds_rs).unwrap();
        let variants: BTreeSet<String> = file
            .items
            .iter()
            .find_map(|item| match item {
                syn::Item::Enum(e) if e.ident == "SyntaxKind" => {
                    Some(e.variants.iter().map(|v| v.ident.to_string()).collect())
                }
                _ => None,
            })
            .expect("kinds.rs declares `SyntaxKind`");
        let mut owner: BTreeMap<String, String> = BTreeMap::new();
        for line in &union_lock().lines {
            if let Line::Node { node, kind } = line {
                assert!(
                    variants.contains(kind),
                    "`{node}` accepts `{kind}`, but SyntaxKind has no such variant"
                );
                if let Some(other) = owner.insert(kind.clone(), node.clone()) {
                    panic!("`{other}` and `{node}` both accept `{kind}`");
                }
            }
        }
    }

    #[test]
    fn every_type_name_is_declared_once() {
        let mut seen = BTreeSet::new();
        for category in CATEGORIES {
            let names = category
                .nodes
                .iter()
                .map(|n| n.name)
                .chain(category.enums.iter().map(|e| e.name))
                .chain(category.value_enums.iter().map(|v| v.name));
            for name in names {
                assert!(seen.insert(name), "`{name}` is declared twice");
            }
        }
    }

    #[test]
    fn the_union_lock_round_trips() {
        let lock = union_lock();
        let text = lock::render("union", &lock);
        assert_eq!(lock::parse(&text).unwrap(), lock);
        let on_disk = include_str!("../../../crates/cst/facades/union.lock");
        let parsed = lock::parse(on_disk).unwrap_or_else(|e| panic!("{UNION_LOCK_PATH}: {e}"));
        assert!(parsed.check().is_empty(), "{:#?}", parsed.check());
    }

    #[test]
    fn an_unsupported_return_type_reports_the_accessor_name() {
        let source = format!(
            "{}\nimpl ParenExpr {{ pub fn label(&self) -> String {{ todo!() }} }}\n",
            accessors::UNION_SOURCE
        );
        let panic = std::panic::catch_unwind(|| lock_from(&source))
            .expect_err("an accessor returning String should prevent generation");
        let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(message.contains("ParenExpr::label"), "{message}");
    }
}
