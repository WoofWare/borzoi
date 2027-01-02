//! Typed accessors for syntax from all supported F# versions.
//! Enable `unstable-union` to use them through [`crate::syntax`].
//! A new construct can add an enum variant and require an extra arm
//! in an exhaustive match.
//!
//! The tree preserves incomplete code. A missing child can indicate
//! an optional part of the syntax or a parse error. Check the
//! [diagnostics](crate::parser::Parse) when the distinction matters.

// astgen reads these accessor signatures to build facades/union.lock.
// Keep public declarations in the generated modules and accessors here
// as pub fn (&self) with return types supported by tools/astgen/src/shape.rs.
//
// It also copies the doc comments into the schemas of crates/syntax-wire, for authors
// of generators who may not read Rust. So describe the F#, and say when something
// optional is missing. A file with an error has no wire, so put what is only about
// errors in a paragraph that starts with "If the file has an error,".
use super::{AstNode, SyntaxKind, SyntaxNode, SyntaxToken};
use crate::doc_comment;

pub use super::generated::union_decls::*;
pub use super::generated::union_exprs::*;
pub use super::generated::union_pats::*;
pub use super::generated::union_standalone::*;
pub use super::generated::union_types::*;
// Without `unstable-union` nothing in the crate but the `view-reference` check
// reads the views.
#[cfg_attr(not(feature = "unstable-union"), allow(unused_imports))]
pub use super::generated::union_views::*;

/// The first child node that can be read as `N`.
fn child<N: AstNode>(parent: &SyntaxNode) -> Option<N> {
    parent.children().find_map(N::cast)
}

/// All child nodes that can be read as `N`, in source order.
fn children<'a, N: AstNode + 'a>(parent: &'a SyntaxNode) -> impl Iterator<Item = N> + 'a {
    parent.children().filter_map(N::cast)
}

/// The first direct child token of the requested kind.
#[allow(dead_code)] // wired up per accessor as kinds land
fn token(parent: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    parent
        .children_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| t.kind() == kind)
}

/// The access modifier `parent` is given: its first direct
/// [`SyntaxKind::ACCESS_TOK`], whose text is the keyword (`private`, `internal` or
/// `public`), unless a child of one of the kinds `end` comes first. What is after
/// such a child is not `parent`'s own.
fn access_before(parent: &SyntaxNode, end: &[SyntaxKind]) -> Option<SyntaxToken> {
    parent
        .children_with_tokens()
        .take_while(|child| !end.contains(&child.kind()))
        .filter_map(|child| child.into_token())
        .find(|t| t.kind() == SyntaxKind::ACCESS_TOK)
}

/// The modifier just before `pattern`, unless an accessor of its parent answers with it.
fn pattern_access(pattern: &SyntaxNode) -> Option<SyntaxToken> {
    let parent = pattern.parent()?;
    if matches!(
        parent.kind(),
        SyntaxKind::BINDING | SyntaxKind::GET_SET_MEMBER
    ) {
        return None;
    }
    let mut before = pattern.prev_sibling_or_token();
    while let Some(trivia) = before.as_ref().filter(|b| b.kind().is_trivia()) {
        before = trivia.prev_sibling_or_token();
    }
    before?
        .into_token()
        .filter(|t| t.kind() == SyntaxKind::ACCESS_TOK)
}

/// Whether `text` is an operator written as symbols.
fn is_symbolic(text: &str) -> bool {
    text.starts_with(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '`')))
}

/// Which accessors the `with` clause of `member` names. The clause's tokens are
/// `member`'s own.
fn accessors_written(member: &SyntaxNode) -> AutoPropertyKind {
    let has = |kind| token(member, kind).is_some();
    match (has(SyntaxKind::GET_TOK), has(SyntaxKind::SET_TOK)) {
        (true, true) => AutoPropertyKind::PropertyGetSet,
        (true, false) => AutoPropertyKind::PropertyGet,
        (false, true) => AutoPropertyKind::PropertySet,
        (false, false) => AutoPropertyKind::Member,
    }
}

/// The modifier that the `with` clause of `member` gives its accessor `GET_TOK` or
/// `SET_TOK` alone. The clause's tokens are `member`'s own.
fn accessor_access(member: &SyntaxNode, accessor: SyntaxKind) -> Option<SyntaxToken> {
    let mut access = None;
    let clause = member
        .children_with_tokens()
        .skip_while(|child| child.kind() != SyntaxKind::WITH_TOK)
        .filter_map(|child| child.into_token());
    for token in clause {
        match token.kind() {
            kind if kind == accessor => return access,
            SyntaxKind::ACCESS_TOK => access = Some(token),
            SyntaxKind::GET_TOK | SyntaxKind::SET_TOK | SyntaxKind::COMMA_TOK => access = None,
            _ => {}
        }
    }
    None
}

/// The keywords that introduce `member`, if its own tokens have any.
/// [`MemberLeading::New`] is never the answer: a constructor's keyword is in its
/// pattern.
fn member_leading(member: &SyntaxNode) -> Option<MemberLeading> {
    member
        .children_with_tokens()
        .filter_map(|el| el.into_token())
        .find_map(|t| match t.kind() {
            SyntaxKind::STATIC_TOK => Some(MemberLeading::StaticMember),
            SyntaxKind::OVERRIDE_TOK => Some(MemberLeading::Override),
            SyntaxKind::DEFAULT_TOK => Some(MemberLeading::Default),
            SyntaxKind::MEMBER_TOK => Some(MemberLeading::Member),
            _ => None,
        })
}

/// Whether this nested conditional begins with `elif`. If a `then`
/// branch is missing, as in `if a then elif b then c`, the `elif`
/// still belongs to the alternative branch.
fn is_elif_node(node: &SyntaxNode) -> bool {
    node.kind() == SyntaxKind::IF_THEN_ELSE_EXPR && token(node, SyntaxKind::ELIF_TOK).is_some()
}

/// Strip paired double backticks to compare an identifier by name.
fn unquote_identifier(text: &str) -> &str {
    text.strip_prefix("``")
        .and_then(|t| t.strip_suffix("``"))
        .unwrap_or(text)
}

/// The directives in `file` before its first namespace. They are in no module, so the
/// parser keeps them in an `ERROR` node, though they are legal.
fn leading_directives(file: &SyntaxNode) -> Vec<HashDirectiveDecl> {
    file.children()
        .filter(|part| part.kind() == SyntaxKind::ERROR)
        .flat_map(|part| children(&part).collect::<Vec<_>>())
        .collect()
}

impl ImplFile {
    /// The directives before the first `namespace`, such as `#I "lib"`. One that is
    /// anywhere else is a declaration, [`ModuleDecl::HashDirective`].
    pub fn hash_directives(&self) -> impl Iterator<Item = HashDirectiveDecl> + '_ {
        accessor!("ImplFile::hash_directives");
        leading_directives(&self.0).into_iter()
    }

    /// The implementation file's modules and namespaces in source order.
    pub fn modules(&self) -> impl Iterator<Item = ModuleOrNamespace> + '_ {
        accessor!("ImplFile::modules");
        children(&self.0)
    }
}

impl SigFile {
    /// The directives before the first `namespace`. See
    /// [`ImplFile::hash_directives`].
    pub fn hash_directives(&self) -> impl Iterator<Item = HashDirectiveDecl> + '_ {
        accessor!("SigFile::hash_directives");
        leading_directives(&self.0).into_iter()
    }

    /// The signature file's modules and namespaces. Use
    /// [`ModuleOrNamespace::sig_decls`] to read their contents.
    pub fn modules(&self) -> impl Iterator<Item = ModuleOrNamespace> + '_ {
        accessor!("SigFile::modules");
        children(&self.0)
    }
}

impl ModuleOrNamespace {
    /// The text of the module's doc comment. See [`Binding::doc`] for what is in
    /// it. F# forgets a comment on a namespace, so a namespace has none.
    pub fn doc(&self) -> Option<String> {
        accessor!("ModuleOrNamespace::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The access modifier on the module itself, such as `internal` in
    /// `module internal M`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("ModuleOrNamespace::access");
        access_before(&self.0, &[SyntaxKind::LONG_IDENT])
    }

    /// Implementation declarations in source order. For a signature file, use
    /// [`Self::sig_decls`].
    pub fn decls(&self) -> impl Iterator<Item = ModuleDecl> + '_ {
        accessor!("ModuleOrNamespace::decls");
        children(&self.0)
    }

    /// Signature declarations in source order. For an implementation file, use
    /// [`Self::decls`].
    pub fn sig_decls(&self) -> impl Iterator<Item = SigDecl> + '_ {
        accessor!("ModuleOrNamespace::sig_decls");
        children(&self.0)
    }

    /// The leading header keyword token, if any: [`SyntaxKind::MODULE_TOK`]
    /// (a named module) or [`SyntaxKind::NAMESPACE_TOK`] (a namespace). An
    /// anonymous module has neither.
    fn header_keyword(&self) -> Option<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::MODULE_TOK | SyntaxKind::NAMESPACE_TOK))
    }

    /// Whether the header declares a named module, a namespace or
    /// `namespace global`. A file without a header has an anonymous module.
    pub fn kind(&self) -> ModuleOrNamespaceKind {
        accessor!("ModuleOrNamespace::kind");
        match self.header_keyword().map(|t| t.kind()) {
            None => ModuleOrNamespaceKind::Anon,
            Some(SyntaxKind::MODULE_TOK) => ModuleOrNamespaceKind::NamedModule,
            Some(SyntaxKind::NAMESPACE_TOK) => {
                if self
                    .0
                    .children_with_tokens()
                    .filter_map(|el| el.into_token())
                    .any(|t| t.kind() == SyntaxKind::GLOBAL_TOK)
                {
                    ModuleOrNamespaceKind::GlobalNamespace
                } else {
                    ModuleOrNamespaceKind::DeclaredNamespace
                }
            }
            Some(_) => unreachable!("header_keyword only returns MODULE_TOK / NAMESPACE_TOK"),
        }
    }

    /// Whether the file has an implicit module with no header.
    pub fn is_anon(&self) -> bool {
        accessor!("ModuleOrNamespace::is_anon");
        self.kind() == ModuleOrNamespaceKind::Anon
    }

    /// Whether the header says `module rec` or `namespace rec`.
    pub fn is_rec(&self) -> bool {
        accessor!("ModuleOrNamespace::is_rec");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::REC_TOK)
    }

    /// The path in the header, such as `A.B` in `namespace A.B`. Anonymous
    /// modules and `namespace global` have no path.
    pub fn long_id(&self) -> Option<LongIdent> {
        accessor!("ModuleOrNamespace::long_id");
        child(&self.0)
    }

    /// Attribute lists on the header, such as `[<AutoOpen>]` before
    /// `module Foo`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ModuleOrNamespace::attributes");
        let named_module = self.kind() == ModuleOrNamespaceKind::NamedModule;
        self.0
            .children_with_tokens()
            .take_while(|el| el.kind() != SyntaxKind::LONG_IDENT)
            .filter_map(|el| el.into_node())
            .filter_map(AttributeList::cast)
            .take(if named_module { usize::MAX } else { 0 })
    }
}

impl ValDecl {
    /// The name and type declared by `val`.
    pub fn val_sig(&self) -> Option<ValSig> {
        accessor!("ValDecl::val_sig");
        child(&self.0)
    }

    /// Attribute lists before `val`, such as `[<Literal>]`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ValDecl::attributes");
        children(&self.0)
    }
}

impl TypeDefnsDecl {
    /// The type after `type` and any further types declared with `and`, in
    /// order.
    pub fn defns(&self) -> impl Iterator<Item = TypeDefn> + '_ {
        accessor!("TypeDefnsDecl::defns");
        children(&self.0)
    }
}

impl AttributesDecl {
    /// Standalone attribute lists, such as assembly attributes.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("AttributesDecl::attributes");
        children(&self.0)
    }
}

impl TupleTypeExtensionHead {
    /// Whether this extends a struct tuple, as in
    /// `type struct (int * int) with …`.
    pub fn is_struct(&self) -> bool {
        accessor!("TupleTypeExtensionHead::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }

    /// The tuple between the parentheses. When recovering from `struct (T)`,
    /// this gives `T`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("TupleTypeExtensionHead::ty");
        child(&self.0)
    }
}

impl TypeDefn {
    /// The text of the type's doc comment, or of the one on an extension of it.
    /// See [`Binding::doc`] for what is in it.
    pub fn doc(&self) -> Option<String> {
        accessor!("TypeDefn::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The access modifier before the type name. For example, in
    /// `type internal T = private { X: int }` this is `internal`, and
    /// [`RecordRepr::access`] is `private`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("TypeDefn::access");
        access_before(
            &self.0,
            &[
                SyntaxKind::LONG_IDENT,
                SyntaxKind::TUPLE_TYPE_EXTENSION_HEAD,
            ],
        )
    }

    /// Attribute lists on the type declaration itself.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("TypeDefn::attributes");
        children(&self.0)
    }

    /// The type's name, such as `T` in `type T = int`. An extension can have a path, as in
    /// `type System.String with …`.
    pub fn long_id(&self) -> Option<LongIdent> {
        accessor!("TypeDefn::long_id");
        child(&self.0)
    }

    /// The tuple being extended in `type (int * int) with …`. See
    /// [`Self::long_id`] for named types.
    pub fn tuple_type_head(&self) -> Option<TupleTypeExtensionHead> {
        accessor!("TypeDefn::tuple_type_head");
        child(&self.0)
    }

    /// The declared type parameters, if any. For example, `type Pair<'a> = …`
    /// declares one.
    pub fn typar_decls(&self) -> Option<TyparDecls> {
        accessor!("TypeDefn::typar_decls");
        child(&self.0)
    }

    /// How this type is defined, for example by a record or union. There is none in a
    /// declaration without a body, such as `[<Measure>] type m`, or `type T` in a signature
    /// file. An extension in a signature file has none either.
    ///
    /// If the file has an error, this is also `None` if the body could not be parsed.
    pub fn repr(&self) -> Option<TypeDefnRepr> {
        accessor!("TypeDefn::repr");
        child(&self.0)
    }

    /// A constructor in the type header, as in `type T(args) as self = …`.
    pub fn implicit_ctor(&self) -> Option<ImplicitCtor> {
        accessor!("TypeDefn::implicit_ctor");
        child(&self.0)
    }

    /// Members after the body of the type, as in `type R = { X : int } with member …`, or
    /// those of an extension. For members inside a class body, use
    /// [`ObjectModelRepr::members`].
    pub fn members(&self) -> impl Iterator<Item = MemberDefn> + '_ {
        accessor!("TypeDefn::members");
        children(&self.0)
    }

    /// Constraints in the header, in source order, including those inside angle
    /// brackets and in a trailing `when` clause. A member's return type can
    /// have its own constraints.
    pub fn constraints(&self) -> impl Iterator<Item = TyparConstraint> + '_ {
        accessor!("TypeDefn::constraints");
        // inside-`<>` clause (nested in the header's `TyparDecls`), then the
        // after-decls clause (a direct `TyparConstraints` child of the
        // `TYPE_DEFN`). Both are owned newtypes, so collect into a `Vec` to
        // sidestep borrowing the temporary `TyparConstraints`.
        let inside = self
            .typar_decls()
            .and_then(|d| d.constraint_clause())
            .map(|c| c.constraints().collect::<Vec<_>>())
            .unwrap_or_default();
        let after = child::<TyparConstraints>(&self.0)
            .map(|c| c.constraints().collect::<Vec<_>>())
            .unwrap_or_default();
        inside.into_iter().chain(after)
    }
}

impl TyparDecls {
    /// The type parameters in declaration order.
    pub fn typars(&self) -> impl Iterator<Item = TyparDecl> + '_ {
        accessor!("TyparDecls::typars");
        children(&self.0)
    }

    /// The `when` clause inside angle brackets, if present.
    pub fn constraint_clause(&self) -> Option<TyparConstraints> {
        accessor!("TyparDecls::constraint_clause");
        child(&self.0)
    }

    /// Whether the list ends in `..`, as in `let f<'a, .. > x = …`. Then F# may
    /// give the function more type parameters than are written.
    pub fn can_infer_more(&self) -> bool {
        accessor!("TyparDecls::can_infer_more");
        token(&self.0, SyntaxKind::DOT_DOT_TOK).is_some()
    }

    /// How the parameters are written, as in `T<'a>`, `'a T` or `('a, 'b) T`.
    pub fn form(&self) -> TyparDeclsForm {
        accessor!("TyparDecls::form");
        if token(&self.0, SyntaxKind::LESS_TOK).is_some() {
            TyparDeclsForm::Postfix
        } else if token(&self.0, SyntaxKind::LPAREN_TOK).is_some() {
            TyparDeclsForm::PrefixList
        } else {
            TyparDeclsForm::SinglePrefix
        }
    }
}

impl TyparConstraints {
    /// The constraints joined by `and` in source order.
    pub fn constraints(&self) -> impl Iterator<Item = TyparConstraint> + '_ {
        accessor!("TyparConstraints::constraints");
        children(&self.0)
    }
}

impl TyparConstraint {
    /// The parameter being constrained, such as `'a` in `'a : comparison`. There is none
    /// for a choice such as `(^a or ^b)`, which [`Self::support_types`] has, or for a
    /// constraint such as `when IFoo<'T>`.
    pub fn typar(&self) -> Option<TyparDecl> {
        accessor!("TyparConstraint::typar");
        child(&self.0)
    }

    /// The alternatives in a member constraint such as `(Witnesses or ^T) : (member …)`.
    /// One in parentheses is here too. For a parameter without them, use [`Self::typar`].
    /// For a subtype constraint, use [`Self::ty`].
    pub fn support_types(&self) -> impl Iterator<Item = Type> + '_ {
        accessor!("TyparConstraint::support_types");
        // A `:>` subtype constraint's direct `Type` child is the target, read via
        // `ty`; it is not an SRTP support alternative.
        let is_subtype = token(&self.0, SyntaxKind::COLON_GREATER_TOK).is_some();
        children(&self.0).filter(move |_| !is_subtype)
    }

    /// The required supertype `T` in `'a :> T`. Other constraints have none.
    pub fn ty(&self) -> Option<Type> {
        accessor!("TyparConstraint::ty");
        if token(&self.0, SyntaxKind::COLON_GREATER_TOK).is_some() {
            child(&self.0)
        } else {
            None
        }
    }

    /// The arguments inside `enum<…>` or `delegate<…>`. Empty for other
    /// constraints.
    pub fn type_args(&self) -> impl Iterator<Item = Type> {
        accessor!("TyparConstraint::type_args");
        let args: Vec<Type> = self
            .0
            .children()
            .find(|n| n.kind() == SyntaxKind::CONSTRAINT_TYPE_ARGS)
            .map(|wrapper| children(&wrapper).collect())
            .unwrap_or_default();
        args.into_iter()
    }

    /// The member required by a constraint such as
    /// `^T : (static member M : …)`.
    pub fn member_sig(&self) -> Option<MemberSig> {
        accessor!("TyparConstraint::member_sig");
        child(&self.0)
    }

    /// The type written on its own in a constraint such as `when IFoo<'T>`.
    pub fn self_constraint(&self) -> Option<Type> {
        accessor!("TyparConstraint::self_constraint");
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::SELF_CONSTRAINT)
            .and_then(|n| child::<Type>(&n))
    }

    /// Which constraint was written. There is none for a member constraint, which
    /// [`Self::member_sig`] has, and for a constraint such as `when IFoo<'T>`, which
    /// [`Self::self_constraint`] has.
    ///
    /// If the file has an error, a malformed or unsupported constraint has none either.
    pub fn kind(&self) -> Option<TyparConstraintKind> {
        accessor!("TyparConstraint::kind");
        if token(&self.0, SyntaxKind::COLON_GREATER_TOK).is_some() {
            return Some(TyparConstraintKind::SubtypeOf);
        }
        // A *direct* `IDENT_TOK` reading `not` (de-quoted, so `` ``not`` `` also
        // matches). The subject typar's own ident is nested in the [`TyparDecl`]
        // child, so it is not seen here.
        let has_not = self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::IDENT_TOK && unquote_identifier(t.text()) == "not");
        if token(&self.0, SyntaxKind::STRUCT_TOK).is_some() {
            return Some(if has_not {
                TyparConstraintKind::ReferenceType
            } else {
                TyparConstraintKind::ValueType
            });
        }
        if token(&self.0, SyntaxKind::NULL_TOK).is_some() {
            return Some(if has_not {
                TyparConstraintKind::NotSupportsNull
            } else {
                TyparConstraintKind::SupportsNull
            });
        }
        // `'a : delegate<…>` — the `delegate` keyword is its own `DELEGATE_TOK`,
        // not an `IDENT_TOK`, so it must be checked before the ident lookup below
        // (which `?`-returns `None` when no direct ident is present).
        if token(&self.0, SyntaxKind::DELEGATE_TOK).is_some() {
            return Some(TyparConstraintKind::Delegate);
        }
        let ident = self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)?;
        match unquote_identifier(ident.text()) {
            "comparison" => Some(TyparConstraintKind::Comparable),
            "equality" => Some(TyparConstraintKind::Equatable),
            "unmanaged" => Some(TyparConstraintKind::Unmanaged),
            // `'a : enum<…>` — a bare `enum` ident (not a keyword) followed by a
            // type-argument list (read via [`Self::type_args`]).
            "enum" => Some(TyparConstraintKind::Enum),
            _ => None,
        }
    }
}

impl TyparDecl {
    /// Attributes on the type parameter, such as `[<Measure>]` in
    /// `T<[<Measure>] 'u>`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("TyparDecl::attributes");
        children(&self.0)
    }

    /// The parameter's name without its prefix, as in `a` in `'a` or `^a`.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("TyparDecl::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Whether the parameter is statically resolved (`^a`) or ordinary (`'a`).
    /// Returns `true` for `^a`.
    pub fn is_head_type(&self) -> bool {
        accessor!("TyparDecl::is_head_type");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::QUOTE_TOK | SyntaxKind::HAT_TOK))
            .map(|t| t.kind() == SyntaxKind::HAT_TOK)
            .unwrap_or(false)
    }

    /// The types after `&`, in order. For example,
    /// `'t & #seq<int> & #IDisposable` contributes two constraints.
    pub fn intersection_constraints(&self) -> impl Iterator<Item = Type> + '_ {
        accessor!("TyparDecl::intersection_constraints");
        children(&self.0)
    }
}

impl TypeAbbrev {
    /// The type after `=`, such as `int` in `type Count = int`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("TypeAbbrev::ty");
        child(&self.0)
    }
}

impl DelegateRepr {
    /// The function type after `of` in `delegate of int -> string`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("DelegateRepr::ty");
        child(&self.0)
    }
}

impl RecordRepr {
    /// The access modifier before the record body, such as `private` in
    /// `type T = private { X: int }`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("RecordRepr::access");
        access_before(&self.0, &[])
    }

    /// Only the explicitly declared fields. Use [`Self::items`] to include
    /// spreads.
    pub fn fields(&self) -> impl Iterator<Item = RecordFieldDecl> + '_ {
        accessor!("RecordRepr::fields");
        children(&self.0)
    }

    /// Fields and record spreads in source order.
    pub fn items(&self) -> impl Iterator<Item = RecordReprItem> + '_ {
        accessor!("RecordRepr::items");
        children(&self.0)
    }
}

impl RecordSpreadDecl {
    /// The type after `...`.
    ///
    /// If the file has an error, a bare spread can have no type.
    pub fn ty(&self) -> Option<Type> {
        accessor!("RecordSpreadDecl::ty");
        child(&self.0)
    }
}

impl RecordFieldDecl {
    /// The text of the field's doc comment. See [`Binding::doc`] for what is in
    /// it.
    pub fn doc(&self) -> Option<String> {
        accessor!("RecordFieldDecl::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// Attribute lists attached to this field.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("RecordFieldDecl::attributes");
        children(&self.0)
    }

    /// The field name.
    ///
    /// If the file has an error, a malformed field can have no name.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("RecordFieldDecl::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Whether the field is declared with `mutable`.
    pub fn is_mutable(&self) -> bool {
        accessor!("RecordFieldDecl::is_mutable");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::MUTABLE_TOK)
    }

    /// The declared type of the field.
    pub fn ty(&self) -> Option<Type> {
        accessor!("RecordFieldDecl::ty");
        child(&self.0)
    }
}

impl UnionRepr {
    /// The union cases in declaration order.
    pub fn cases(&self) -> impl Iterator<Item = UnionCase> + '_ {
        accessor!("UnionRepr::cases");
        children(&self.0)
    }

    /// The access modifier before the union cases, such as `private` in
    /// `type T = private A | B`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("UnionRepr::access");
        access_before(&self.0, &[])
    }
}

impl UnionCase {
    /// The text of the case's doc comment. See [`Binding::doc`] for what is in it.
    /// The case of an exception has none, as its comment is the
    /// [`ExceptionDefnDecl`]'s.
    pub fn doc(&self) -> Option<String> {
        accessor!("UnionCase::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// Attribute lists on this case, as in `type T = | [<A>] X`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("UnionCase::attributes");
        children(&self.0)
    }

    /// The name of an ordinary union case. Use [`Self::operator_name`] for an
    /// operator.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("UnionCase::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Fields after `of`, in order. Empty for a case with no fields or a case
    /// written with [`Self::full_type`].
    pub fn fields(&self) -> impl Iterator<Item = UnionCaseField> + '_ {
        accessor!("UnionCase::fields");
        children(&self.0)
    }

    /// The signature after `:` in a case such as
    /// `Some : Value:'T -> option<'T>`. For the `of` form, use
    /// [`Self::fields`].
    pub fn full_type(&self) -> Option<Type> {
        accessor!("UnionCase::full_type");
        child(&self.0)
    }

    /// The compiled name of an operator case. For example, `([])` gives `op_Nil` and
    /// `( :: )` gives `op_ColonColon`. For an ordinary name use [`Self::ident`].
    pub fn operator_name(&self) -> Option<(&'static str, crate::syntax::TextRange)> {
        accessor!("UnionCase::operator_name");
        operator_case_name(&self.0)
    }
}

/// Return the compiled name and range of an operator case. The list
/// constructors `([])` and `( :: )` can name union cases or enum cases.
fn operator_case_name(node: &SyntaxNode) -> Option<(&'static str, crate::syntax::TextRange)> {
    let mut lbrack = None;
    let mut rbrack = None;
    for tok in node.children_with_tokens().filter_map(|el| el.into_token()) {
        match tok.kind() {
            SyntaxKind::COLON_COLON_TOK => return Some(("op_ColonColon", tok.text_range())),
            SyntaxKind::LBRACK_TOK => lbrack = Some(tok.text_range()),
            SyntaxKind::RBRACK_TOK => rbrack = Some(tok.text_range()),
            _ => {}
        }
    }
    match (lbrack, rbrack) {
        (Some(l), Some(r)) => Some(("op_Nil", l.cover(r))),
        _ => None,
    }
}

impl UnionCaseField {
    /// The text of the field's doc comment. See [`Binding::doc`] for what is in
    /// it.
    pub fn doc(&self) -> Option<String> {
        accessor!("UnionCaseField::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The name `x` in `x : T`. An unnamed field such as `T` has no name.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("UnionCaseField::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// This field's type. In `Case of int * string` the star separates two
    /// fields.
    pub fn ty(&self) -> Option<Type> {
        accessor!("UnionCaseField::ty");
        child(&self.0)
    }
}

impl EnumRepr {
    /// The enumeration cases in declaration order.
    pub fn cases(&self) -> impl Iterator<Item = EnumCase> + '_ {
        accessor!("EnumRepr::cases");
        children(&self.0)
    }
}

impl EnumCase {
    /// The text of the case's doc comment. See [`Binding::doc`] for what is in it.
    pub fn doc(&self) -> Option<String> {
        accessor!("EnumCase::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// Attribute lists on the enum case, as in `type E = | [<A>] A = 0`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("EnumCase::attributes");
        children(&self.0)
    }

    /// The case name. Use [`Self::operator_name`] for an operator.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("EnumCase::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// The expression after `=`, such as `0` in `Red = 0`.
    pub fn value(&self) -> Option<Expr> {
        accessor!("EnumCase::value");
        child(&self.0)
    }

    /// The compiled name of an operator case, such as `op_ColonColon` in `| ( :: ) = 1`.
    /// For an ordinary name use [`Self::ident`].
    pub fn operator_name(&self) -> Option<(&'static str, crate::syntax::TextRange)> {
        accessor!("EnumCase::operator_name");
        operator_case_name(&self.0)
    }
}

impl ObjectModelRepr {
    /// Members inside the type body, in source order. For members added outside
    /// it, see [`TypeDefn::members`].
    pub fn members(&self) -> impl Iterator<Item = MemberDefn> + '_ {
        accessor!("ObjectModelRepr::members");
        children(&self.0)
    }

    /// Whether this is a type extension, as in `type T with member …`. Its members are in
    /// [`TypeDefn::members`]. In a signature file an extension has no body at all.
    pub fn is_augmentation(&self) -> bool {
        accessor!("ObjectModelRepr::is_augmentation");
        token(&self.0, SyntaxKind::WITH_TOK).is_some()
    }

    /// Whether the declaration explicitly uses `class … end`. For a class without those
    /// words this is `false`.
    pub fn is_class(&self) -> bool {
        accessor!("ObjectModelRepr::is_class");
        token(&self.0, SyntaxKind::CLASS_TOK).is_some()
    }

    /// Whether the declaration explicitly uses `struct … end`.
    pub fn is_struct(&self) -> bool {
        accessor!("ObjectModelRepr::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }

    /// Whether the declaration explicitly uses `interface … end`. For one without those
    /// words, such as `type I = abstract M : int`, this is `false`.
    pub fn is_interface(&self) -> bool {
        accessor!("ObjectModelRepr::is_interface");
        token(&self.0, SyntaxKind::INTERFACE_TOK).is_some()
    }
}

impl MemberMethod {
    /// The member's pattern and body.
    ///
    /// If the file has an error, the parser may not have been able to read the binding.
    pub fn binding(&self) -> Option<Binding> {
        accessor!("MemberMethod::binding");
        child(&self.0)
    }

    /// Attribute lists on the member declaration.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("MemberMethod::attributes");
        children(&self.0)
    }

    /// Whether the declaration starts with `static member`.
    pub fn is_static(&self) -> bool {
        accessor!("MemberMethod::is_static");
        self.leading_keyword() == MemberLeading::StaticMember
    }

    /// How this member is introduced, including `new` for an explicit constructor.
    ///
    /// If the file has an error, a declaration with no keyword gives
    /// [`MemberLeading::Member`].
    pub fn leading_keyword(&self) -> MemberLeading {
        accessor!("MemberMethod::leading_keyword");
        if let Some(k) = member_leading(&self.0) {
            return k;
        }
        if self.is_explicit_constructor() {
            return MemberLeading::New;
        }
        MemberLeading::Member
    }

    /// Whether `new` introduces this member. A constructor call inside
    /// the body doesn't count.
    fn is_explicit_constructor(&self) -> bool {
        self.binding()
            .and_then(|b| b.pat())
            .and_then(|p| match p {
                Pat::LongIdent(l) => l.head(),
                _ => None,
            })
            .and_then(|head| head.idents().next())
            .is_some_and(|t| t.kind() == SyntaxKind::NEW_TOK)
    }
}

impl AbstractSlot {
    /// The signature of the abstract member.
    pub fn val_sig(&self) -> Option<ValSig> {
        accessor!("AbstractSlot::val_sig");
        child(&self.0)
    }

    /// Attribute lists on the abstract member.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("AbstractSlot::attributes");
        children(&self.0)
    }

    /// Whether the declaration includes the word `member` after `abstract`.
    pub fn is_abstract_member(&self) -> bool {
        accessor!("AbstractSlot::is_abstract_member");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::MEMBER_TOK)
    }

    /// Whether the declaration includes `static` before `abstract`.
    pub fn is_static(&self) -> bool {
        accessor!("AbstractSlot::is_static");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STATIC_TOK)
    }

    /// Which accessors the `with` clause names: `abstract P : int with get, set` is
    /// [`AutoPropertyKind::PropertyGetSet`], in whichever order they are written.
    ///
    /// [`AutoPropertyKind::Member`] says only that there is no clause. Then F# reads a
    /// method if [`ValSig::ty`] is a [`FunType`], or a [`ConstrainedType`] whose
    /// [`ConstrainedType::base`] is one, and otherwise a property with a getter. So
    /// `abstract P : int` is the same property as `abstract P : int with get`, and
    /// `abstract P : int -> int with get` is an indexer.
    pub fn prop_kind(&self) -> AutoPropertyKind {
        accessor!("AbstractSlot::prop_kind");
        accessors_written(&self.0)
    }
}

impl MemberSig {
    /// The modifier on the member or constructor, such as `private` in
    /// `private new : …`. In `with private get` the modifier belongs to the
    /// getter.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("MemberSig::access");
        access_before(&self.0, &[SyntaxKind::VAL_SIG])
            .or_else(|| child::<ValSig>(&self.0).and_then(|sig| sig.access()))
    }

    /// The name and type declared by this signature.
    pub fn val_sig(&self) -> Option<ValSig> {
        accessor!("MemberSig::val_sig");
        child(&self.0)
    }

    /// Attribute lists on this member signature.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("MemberSig::attributes");
        children(&self.0)
    }

    /// Which keyword or combination of keywords introduces the signature, as in
    /// `static member` or `abstract`.
    pub fn leading_keyword(&self) -> MemberSigLeading {
        accessor!("MemberSig::leading_keyword");
        let mut has_static = false;
        let mut has_abstract = false;
        let mut has_member = false;
        for tok in self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
        {
            match tok.kind() {
                SyntaxKind::STATIC_TOK => has_static = true,
                SyntaxKind::ABSTRACT_TOK => has_abstract = true,
                SyntaxKind::MEMBER_TOK => has_member = true,
                // A `new`-ctor sig (`new : … -> T`) — the `new` keyword is the
                // leading marker and the (synthetic) name; FCS's `New` leading
                // keyword on a `SynMemberSig.Member` with `CtorMemberFlags`.
                SyntaxKind::NEW_TOK => return MemberSigLeading::New,
                // `override M : …` / `default M : …` — a standalone leading
                // keyword (never combined with `static`/`abstract`/`member`);
                // FCS's `SynLeadingKeyword.Override` / `.Default`. Both share the
                // `IsOverrideOrExplicitImpl` member flags, so the keyword is the
                // only distinguisher.
                SyntaxKind::OVERRIDE_TOK => return MemberSigLeading::Override,
                SyntaxKind::DEFAULT_TOK => return MemberSigLeading::Default,
                _ => {}
            }
        }
        match (has_static, has_abstract, has_member) {
            (true, true, true) => MemberSigLeading::StaticAbstractMember,
            (true, true, false) => MemberSigLeading::StaticAbstract,
            (false, true, true) => MemberSigLeading::AbstractMember,
            (false, true, false) => MemberSigLeading::Abstract,
            (true, false, true) => MemberSigLeading::StaticMember,
            // `static` with no `member` — FCS's `SynLeadingKeyword.Static` (a
            // distinct keyword from `StaticMember`), e.g. `static Zero : ^T` in
            // an SRTP member constraint.
            (true, false, false) => MemberSigLeading::Static,
            _ => MemberSigLeading::Member,
        }
    }

    /// Which accessors the `with` clause names: `member P : int with get, set` is
    /// [`AutoPropertyKind::PropertyGetSet`], in whichever order they are written.
    ///
    /// [`AutoPropertyKind::Member`] says only that there is no clause. If
    /// [`Self::leading_keyword`] is [`MemberSigLeading::New`], this is a constructor.
    /// Otherwise F# reads a method if [`ValSig::ty`] is a [`FunType`], or a
    /// [`ConstrainedType`] whose [`ConstrainedType::base`] is one, and a property with a
    /// getter if not. So `member P : int` is the same property as
    /// `member P : int with get`, and `member P : int -> int with get` is an indexer.
    pub fn prop_kind(&self) -> AutoPropertyKind {
        accessor!("MemberSig::prop_kind");
        accessors_written(&self.0)
    }

    /// The modifier on the getter alone, such as `private` in
    /// `member P : int with private get, set`.
    pub fn getter_access(&self) -> Option<SyntaxToken> {
        accessor!("MemberSig::getter_access");
        accessor_access(&self.0, SyntaxKind::GET_TOK)
    }

    /// The modifier on the setter alone, such as `private` in
    /// `member P : int with get, private set`.
    pub fn setter_access(&self) -> Option<SyntaxToken> {
        accessor!("MemberSig::setter_access");
        accessor_access(&self.0, SyntaxKind::SET_TOK)
    }
}

impl ValSig {
    /// The text of the doc comment on the abstract slot, `val` or signature of a
    /// member that this is part of. See [`Binding::doc`] for what is in it.
    pub fn doc(&self) -> Option<String> {
        accessor!("ValSig::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The modifier before the name in `val internal x : int`. For a
    /// constructor signature use [`MemberSig::access`].
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("ValSig::access");
        access_before(&self.0, &[SyntaxKind::IDENT_TOK])
    }

    /// Whether the declaration includes `inline`, as in
    /// `val inline f : int -> int` or `member inline M : int -> int`.
    pub fn is_inline(&self) -> bool {
        accessor!("ValSig::is_inline");
        token(&self.0, SyntaxKind::INLINE_TOK).is_some()
    }

    /// Whether the declaration includes `mutable`, as in `val mutable x : int`.
    /// Only a `val` can.
    pub fn is_mutable(&self) -> bool {
        accessor!("ValSig::is_mutable");
        token(&self.0, SyntaxKind::MUTABLE_TOK).is_some()
    }

    /// The declared name, such as `M` in `abstract M : int`. An active pattern has
    /// [`Self::active_pat_name`] instead. A constructor such as `new : int -> T` has
    /// neither.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("ValSig::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// The active pattern name, such as `(|Foo|_|)` or `(|Foo|Bar|)`, if
    /// present.
    pub fn active_pat_name(&self) -> Option<ActivePatName> {
        accessor!("ValSig::active_pat_name");
        child(&self.0)
    }

    /// The declared type. For example, `val f : int -> int` gives the function
    /// type `int -> int`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("ValSig::ty");
        child(&self.0)
    }

    /// The type parameters written after the name, as in `val f<'T> : …`.
    pub fn typar_decls(&self) -> Option<TyparDecls> {
        accessor!("ValSig::typar_decls");
        child(&self.0)
    }

    /// Constraints inside the angle brackets, as in `val f<'T when 'T : comparison> : …`.
    /// If there is a `when` after the type, then [`Self::ty`] is a [`ConstrainedType`],
    /// which has those constraints.
    pub fn constraints(&self) -> impl Iterator<Item = TyparConstraint> + '_ {
        accessor!("ValSig::constraints");
        self.typar_decls()
            .and_then(|d| d.constraint_clause())
            .into_iter()
            .flat_map(|c| c.constraints().collect::<Vec<_>>())
    }

    /// The value after `=` in a literal signature, if present.
    pub fn literal_value(&self) -> Option<Expr> {
        accessor!("ValSig::literal_value");
        child(&self.0)
    }
}

impl MemberLetBindings {
    /// Bindings inside the class, including each additional binding after
    /// `and`.
    pub fn bindings(&self) -> impl Iterator<Item = Binding> + '_ {
        accessor!("MemberLetBindings::bindings");
        children(&self.0)
    }

    /// Attribute lists before the first binding in the group.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("MemberLetBindings::attributes");
        children(&self.0)
    }

    /// Whether `rec` follows `let`.
    pub fn is_rec(&self) -> bool {
        accessor!("MemberLetBindings::is_rec");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::REC_TOK)
    }

    /// Whether the group starts with `use`.
    pub fn is_use(&self) -> bool {
        accessor!("MemberLetBindings::is_use");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::LET_TOK)
            .is_some_and(|t| t.text() == "use")
    }

    /// Whether this group starts with `static let` or `static let rec`.
    pub fn is_static(&self) -> bool {
        accessor!("MemberLetBindings::is_static");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STATIC_TOK)
    }
}

impl MemberDo {
    /// The expression following `do` in the type body.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("MemberDo::expr");
        child::<DoExpr>(&self.0).and_then(|d| d.inner())
    }

    /// Whether the binding starts with `static do`.
    pub fn is_static(&self) -> bool {
        accessor!("MemberDo::is_static");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STATIC_TOK)
    }
}

impl ValField {
    /// The text of the field's doc comment. See [`Binding::doc`] for what is in
    /// it.
    pub fn doc(&self) -> Option<String> {
        accessor!("ValField::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The access modifier on the field, such as `internal` in
    /// `val mutable internal x : int`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("ValField::access");
        access_before(&self.0, &[])
    }

    /// Attribute lists before the field, as in
    /// `[<DefaultValue>] val mutable x : int`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ValField::attributes");
        children(&self.0)
    }

    /// The field name.
    ///
    /// If the file has an error, a malformed field can have no name.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("ValField::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Whether the declaration includes `mutable`.
    pub fn is_mutable(&self) -> bool {
        accessor!("ValField::is_mutable");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::MUTABLE_TOK)
    }

    /// Whether the declaration starts with `static val`.
    pub fn is_static(&self) -> bool {
        accessor!("ValField::is_static");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STATIC_TOK)
    }

    /// The declared type of the field.
    pub fn ty(&self) -> Option<Type> {
        accessor!("ValField::ty");
        child(&self.0)
    }
}

impl InheritMember {
    /// The type following `inherit`.
    pub fn base_type(&self) -> Option<Type> {
        accessor!("InheritMember::base_type");
        child(&self.0)
    }

    /// The constructor argument in `inherit Base(args)`, including the parentheses. There
    /// is none in `inherit Base`.
    pub fn args(&self) -> Option<Expr> {
        accessor!("InheritMember::args");
        child(&self.0)
    }

    /// Whether the declaration passes constructor arguments, as in
    /// `inherit Base()`.
    pub fn is_implicit(&self) -> bool {
        accessor!("InheritMember::is_implicit");
        self.args().is_some()
    }
}

impl InterfaceImpl {
    /// The type following `interface`.
    pub fn interface_type(&self) -> Option<Type> {
        accessor!("InterfaceImpl::interface_type");
        child(&self.0)
    }

    /// Whether the declaration includes `with` before its members.
    pub fn has_with(&self) -> bool {
        accessor!("InterfaceImpl::has_with");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::WITH_TOK)
    }

    /// The members defined for this interface, in order.
    pub fn members(&self) -> impl Iterator<Item = MemberDefn> + '_ {
        accessor!("InterfaceImpl::members");
        children(&self.0)
    }
}

impl GetSetMember {
    /// The text of the property's doc comment. See [`Binding::doc`] for what is in
    /// it. F# forgets a comment on just the getter or setter.
    pub fn doc(&self) -> Option<String> {
        accessor!("GetSetMember::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The access modifier on the property. Use [`GetSetAccessor::access`] for
    /// a modifier on just the getter or setter.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("GetSetMember::access");
        access_before(&self.0, &[])
    }

    /// Attribute lists on the property itself.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("GetSetMember::attributes");
        children(&self.0)
    }

    /// The property's path, as in `this.Name`. Use [`Self::head_pat`] for the
    /// full spelling of an operator or active pattern.
    pub fn name(&self) -> Option<LongIdent> {
        accessor!("GetSetMember::name");
        child::<LongIdentPat>(&self.0).and_then(|p| child(p.syntax()))
    }

    /// The complete property name pattern, including forms such as `x.(+)` or
    /// `x.(|Foo|_|)`.
    pub fn head_pat(&self) -> Option<LongIdentPat> {
        accessor!("GetSetMember::head_pat");
        child(&self.0)
    }

    /// Whether the property is declared with `static member`.
    pub fn is_static(&self) -> bool {
        accessor!("GetSetMember::is_static");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STATIC_TOK)
    }

    /// Whether the property is declared with `inline`, as in
    /// `member inline x.P with …`. See [`GetSetAccessor::is_inline`] for the
    /// accessors.
    pub fn is_inline(&self) -> bool {
        accessor!("GetSetMember::is_inline");
        token(&self.0, SyntaxKind::INLINE_TOK).is_some()
    }

    /// Whether the setter is written before the getter, as in
    /// `with set v = … and get () = …`. F# checks the two in the order in which
    /// they are written, so what it infers from the first holds in the second.
    pub fn is_setter_first(&self) -> bool {
        accessor!("GetSetMember::is_setter_first");
        let mut accessors = children::<GetSetAccessor>(&self.0);
        let (first, second) = (accessors.next(), accessors.next());
        first.is_some_and(|first| !first.is_get()) && second.is_some_and(|second| second.is_get())
    }

    /// How this property is introduced: `member`, `static member`, `override`
    /// or `default`. Never [`MemberLeading::New`].
    pub fn leading_keyword(&self) -> MemberLeading {
        accessor!("GetSetMember::leading_keyword");
        member_leading(&self.0).unwrap_or(MemberLeading::Member)
    }

    /// The getter, if the property has one.
    pub fn getter(&self) -> Option<GetSetAccessor> {
        accessor!("GetSetMember::getter");
        children::<GetSetAccessor>(&self.0).find(|a| a.is_get())
    }

    /// The setter, if the property has one.
    pub fn setter(&self) -> Option<GetSetAccessor> {
        accessor!("GetSetMember::setter");
        children::<GetSetAccessor>(&self.0).find(|a| !a.is_get())
    }
}

impl GetSetAccessor {
    /// The modifier on this accessor alone, such as `private` in
    /// `and private set v = …`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("GetSetAccessor::access");
        access_before(&self.0, &[SyntaxKind::GET_TOK, SyntaxKind::SET_TOK])
    }

    /// Whether this accessor is the getter.
    pub fn is_get(&self) -> bool {
        accessor!("GetSetAccessor::is_get");
        token(&self.0, SyntaxKind::GET_TOK).is_some()
    }

    /// Whether this accessor alone has `inline`, as in `with inline get () = …`.
    pub fn is_inline(&self) -> bool {
        accessor!("GetSetAccessor::is_inline");
        token(&self.0, SyntaxKind::INLINE_TOK).is_some()
    }

    /// Attribute lists on this accessor, as in `with [<A>] get() = …`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("GetSetAccessor::attributes");
        children(&self.0)
    }

    /// Argument patterns in order. For example, `set v` has the single argument
    /// `v`, while `get(i)` has a parenthesised pattern.
    pub fn args(&self) -> impl Iterator<Item = Pat> + '_ {
        accessor!("GetSetAccessor::args");
        children(&self.0)
    }

    /// The expression after `=`.
    pub fn body(&self) -> Option<Expr> {
        accessor!("GetSetAccessor::body");
        child(&self.0)
    }

    /// The type `T` in `get() : T = …`, if present.
    pub fn return_type(&self) -> Option<Type> {
        accessor!("GetSetAccessor::return_type");
        child::<BindingReturnInfo>(&self.0).and_then(|ri| ri.ty())
    }
}

impl AutoProperty {
    /// The text of the property's doc comment. See [`Binding::doc`] for what is in
    /// it.
    pub fn doc(&self) -> Option<String> {
        accessor!("AutoProperty::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The modifier before the property name, as in `member val private X = 0`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("AutoProperty::access");
        access_before(&self.0, &[SyntaxKind::IDENT_TOK])
    }

    /// Attribute lists attached to this property.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("AutoProperty::attributes");
        children(&self.0)
    }

    /// The name `X` in `member val X = 0`.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("AutoProperty::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Whether the declaration says `static member val`.
    pub fn is_static(&self) -> bool {
        accessor!("AutoProperty::is_static");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STATIC_TOK)
    }

    /// What is before `val`: `member`, `static member`, `override` or `default`.
    /// Never [`MemberLeading::New`].
    pub fn leading_keyword(&self) -> MemberLeading {
        accessor!("AutoProperty::leading_keyword");
        member_leading(&self.0).unwrap_or(MemberLeading::Member)
    }

    /// The optional annotation `T` in `member val X : T = …`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("AutoProperty::ty");
        child(&self.0)
    }

    /// The expression that initialises the property.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("AutoProperty::expr");
        child(&self.0)
    }

    /// Which accessors the `with` clause names, as in `member val X = 0 with get, set`.
    /// [`AutoPropertyKind::Member`] says that there is no clause, and then the property has
    /// a getter.
    pub fn prop_kind(&self) -> AutoPropertyKind {
        accessor!("AutoProperty::prop_kind");
        accessors_written(&self.0)
    }

    /// The modifier on the getter alone, such as `private` in
    /// `member val X = 0 with private get, set`.
    pub fn getter_access(&self) -> Option<SyntaxToken> {
        accessor!("AutoProperty::getter_access");
        accessor_access(&self.0, SyntaxKind::GET_TOK)
    }

    /// The modifier on the setter alone, such as `private` in
    /// `member val X = 0 with get, private set`.
    pub fn setter_access(&self) -> Option<SyntaxToken> {
        accessor!("AutoProperty::setter_access");
        accessor_access(&self.0, SyntaxKind::SET_TOK)
    }
}

impl ImplicitCtor {
    /// The text of the constructor's doc comment, which is between the type's name
    /// and the constructor's arguments. See [`Binding::doc`] for what is in it.
    pub fn doc(&self) -> Option<String> {
        accessor!("ImplicitCtor::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The constructor's modifier, such as `private` in
    /// `type T private () = …`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("ImplicitCtor::access");
        access_before(&self.0, &[])
    }

    /// Attribute lists on the constructor itself.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ImplicitCtor::attributes");
        children(&self.0)
    }

    /// The argument pattern in the type header. Empty parentheses give a unit
    /// pattern. A list such as `(x: int, y)` gives a parenthesised pattern.
    pub fn args(&self) -> Option<Pat> {
        accessor!("ImplicitCtor::args");
        child(&self.0)
    }

    /// The name `self` in `type T(args) as self = …`, if present.
    pub fn self_id(&self) -> Option<SyntaxToken> {
        accessor!("ImplicitCtor::self_id");
        // The only direct `IDENT_TOK` child (the args pattern's idents nest
        // inside the pat node), present only after an `as`.
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }
}

impl ExprDecl {
    /// The expression used as a declaration.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("ExprDecl::expr");
        child(&self.0)
    }
}

impl OpenDecl {
    /// Whether this declaration opens a type, as in `open type T`.
    pub fn is_type(&self) -> bool {
        accessor!("OpenDecl::is_type");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::TYPE_TOK)
    }

    /// The path opened by a module or namespace declaration such as
    /// `open System.IO`. For `open type`, use [`Self::ty`].
    pub fn long_ident(&self) -> Option<LongIdent> {
        accessor!("OpenDecl::long_ident");
        child(&self.0)
    }

    /// The type opened by `open type T`. For a module or namespace, use
    /// [`Self::long_ident`].
    pub fn ty(&self) -> Option<Type> {
        accessor!("OpenDecl::ty");
        child(&self.0)
    }
}

impl NestedModuleDecl {
    /// The text of the module's doc comment. See [`Binding::doc`] for what is in
    /// it.
    pub fn doc(&self) -> Option<String> {
        accessor!("NestedModuleDecl::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The module's modifier, such as `internal` in `module internal M = …`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("NestedModuleDecl::access");
        access_before(&self.0, &[SyntaxKind::LONG_IDENT])
    }

    /// Attribute lists on the nested module's header.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("NestedModuleDecl::attributes");
        self.0
            .children_with_tokens()
            .take_while(|el| el.kind() != SyntaxKind::LONG_IDENT)
            .filter_map(|el| el.into_node())
            .filter_map(AttributeList::cast)
    }

    /// The nested module's name, including any qualification.
    pub fn long_id(&self) -> Option<LongIdent> {
        accessor!("NestedModuleDecl::long_id");
        child(&self.0)
    }

    /// Whether the module is declared with `module rec`.
    pub fn is_rec(&self) -> bool {
        accessor!("NestedModuleDecl::is_rec");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::REC_TOK)
    }

    /// Implementation declarations in the nested module. Use
    /// [`Self::sig_decls`] in a signature file.
    pub fn decls(&self) -> impl Iterator<Item = ModuleDecl> + '_ {
        accessor!("NestedModuleDecl::decls");
        children(&self.0)
    }

    /// Signature declarations in the nested module. Use [`Self::decls`] in an
    /// implementation file.
    pub fn sig_decls(&self) -> impl Iterator<Item = SigDecl> + '_ {
        accessor!("NestedModuleDecl::sig_decls");
        children(&self.0)
    }
}

impl ModuleAbbrevDecl {
    /// The short name `IO` in `module IO = System.IO`.
    pub fn ident(&self) -> Option<LongIdent> {
        accessor!("ModuleAbbrevDecl::ident");
        children::<LongIdent>(&self.0).next()
    }

    /// The full path `System.IO` in `module IO = System.IO`.
    pub fn long_id(&self) -> Option<LongIdent> {
        accessor!("ModuleAbbrevDecl::long_id");
        children::<LongIdent>(&self.0).nth(1)
    }
}

impl ExceptionDefnDecl {
    /// The text of the exception's doc comment. See [`Binding::doc`] for what is
    /// in it.
    pub fn doc(&self) -> Option<String> {
        accessor!("ExceptionDefnDecl::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The exception's modifier, such as `internal` in `exception internal E`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("ExceptionDefnDecl::access");
        access_before(&self.0, &[])
    }

    /// Attribute lists on this exception declaration.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ExceptionDefnDecl::attributes");
        children(&self.0)
    }

    /// The exception's name and fields, using the same structure as a union
    /// case.
    pub fn union_case(&self) -> Option<UnionCase> {
        accessor!("ExceptionDefnDecl::union_case");
        child(&self.0)
    }

    /// The path after `=` when the declaration abbreviates another exception.
    pub fn abbrev_path(&self) -> Option<LongIdent> {
        accessor!("ExceptionDefnDecl::abbrev_path");
        child(&self.0)
    }

    /// Members defined for the exception after `with`.
    pub fn members(&self) -> impl Iterator<Item = MemberDefn> + '_ {
        accessor!("ExceptionDefnDecl::members");
        children(&self.0)
    }
}

impl LetDecl {
    /// Whether this declaration starts with `let rec`.
    pub fn is_rec(&self) -> bool {
        accessor!("LetDecl::is_rec");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::REC_TOK)
    }

    /// Whether the binding group starts with `use`.
    pub fn is_use(&self) -> bool {
        accessor!("LetDecl::is_use");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::LET_TOK)
            .is_some_and(|t| t.text() == "use")
    }

    /// The first binding and each additional binding joined by `and`.
    pub fn bindings(&self) -> impl Iterator<Item = Binding> + '_ {
        accessor!("LetDecl::bindings");
        children(&self.0)
    }

    /// Attributes before `let`, which apply to the first binding. See
    /// [`Binding::attributes`] for attributes after `let` or `and`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("LetDecl::attributes");
        children(&self.0)
    }
}

impl ExternDecl {
    /// The text of the function's doc comment. See [`Binding::doc`] for what is in
    /// it.
    pub fn doc(&self) -> Option<String> {
        accessor!("ExternDecl::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The modifier on the imported function, such as `private` in
    /// `extern int private f()`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("ExternDecl::access");
        access_before(&self.0, &[])
    }

    /// Attribute lists before `extern`, typically including `DllImport`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ExternDecl::attributes");
        children(&self.0)
    }

    /// The imported function's return type.
    pub fn return_info(&self) -> Option<ExternRet> {
        accessor!("ExternDecl::return_info");
        child(&self.0)
    }

    /// The imported function's name.
    pub fn name(&self) -> Option<LongIdent> {
        accessor!("ExternDecl::name");
        child(&self.0)
    }

    /// The function's arguments in declaration order.
    pub fn args(&self) -> impl Iterator<Item = ExternArg> + '_ {
        accessor!("ExternDecl::args");
        children(&self.0)
    }
}

fn extern_c_type_base(node: &SyntaxNode) -> Option<ExternCTypeBase> {
    node.children_with_tokens().find_map(|el| match el {
        crate::syntax::NodeOrToken::Node(n) => LongIdent::cast(n).map(ExternCTypeBase::Path),
        crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::VOID_TOK => {
            Some(ExternCTypeBase::Void(t))
        }
        _ => None,
    })
}

fn extern_c_type_suffixes(node: &SyntaxNode) -> impl Iterator<Item = ExternCTypeSuffix> + '_ {
    node.children_with_tokens()
        .filter_map(|el| match el.into_token()? {
            t if t.kind() == SyntaxKind::AMP_TOK => Some(ExternCTypeSuffix::Byref(t)),
            t if t.kind() == SyntaxKind::STAR_TOK => Some(ExternCTypeSuffix::Pointer(t)),
            t if t.kind() == SyntaxKind::LBRACK_TOK => Some(ExternCTypeSuffix::Array(t)),
            _ => None,
        })
}

/// How many of [`extern_c_type_suffixes`] come before each `| null` of the type.
fn extern_null_positions(node: &SyntaxNode) -> Vec<usize> {
    let mut suffixes = 0;
    let mut nulls = Vec::new();
    for part in node.children_with_tokens() {
        match part.kind() {
            SyntaxKind::AMP_TOK | SyntaxKind::STAR_TOK | SyntaxKind::LBRACK_TOK => suffixes += 1,
            SyntaxKind::NULL_TOK => nulls.push(suffixes),
            _ => {}
        }
    }
    nulls
}

impl ExternRet {
    /// Attribute lists before the return type, as in `extern [<A>] int f()`.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ExternRet::attributes");
        children(&self.0)
    }

    /// Whether the return type is exactly `void`. For a pointer such as `void*` this is
    /// `false`.
    pub fn is_void(&self) -> bool {
        accessor!("ExternRet::is_void");
        matches!(self.c_type_base(), Some(ExternCTypeBase::Void(_)))
            && self.c_type_suffixes().next().is_none()
    }

    /// The return type's base path. Both `void` and `void*` have none. Use
    /// [`Self::c_type_base`] and [`Self::c_type_suffixes`] to tell them apart.
    pub fn ty(&self) -> Option<LongIdent> {
        accessor!("ExternRet::ty");
        match self.c_type_base() {
            Some(ExternCTypeBase::Path(path)) => Some(path),
            Some(ExternCTypeBase::Void(_)) | None => None,
        }
    }

    /// The return type's base (`void` or a path), before C-style suffixes.
    pub fn c_type_base(&self) -> Option<ExternCTypeBase> {
        accessor!("ExternRet::c_type_base");
        extern_c_type_base(&self.0)
    }

    /// The C-style suffixes (`&`, `*`, `[]`) attached to the return type, in
    /// source order. [`Self::null_positions`] has any `| null` among them.
    pub fn c_type_suffixes(&self) -> impl Iterator<Item = ExternCTypeSuffix> + '_ {
        accessor!("ExternRet::c_type_suffixes");
        extern_c_type_suffixes(&self.0)
    }

    /// Where the return type has a `| null`: for each, how many of
    /// [`Self::c_type_suffixes`] come before it. For `byte[] | null` this is
    /// `[1]`, and for a type without one it is empty.
    pub fn null_positions(&self) -> Vec<usize> {
        accessor!("ExternRet::null_positions");
        extern_null_positions(&self.0)
    }
}

impl ExternArg {
    /// Attribute lists attached to this argument.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("ExternArg::attributes");
        children(&self.0)
    }

    /// The base type path before pointer or other suffixes. For a type based on
    /// `void` use [`Self::c_type_base`].
    pub fn ty(&self) -> Option<LongIdent> {
        accessor!("ExternArg::ty");
        match self.c_type_base() {
            Some(ExternCTypeBase::Path(path)) => Some(path),
            Some(ExternCTypeBase::Void(_)) | None => None,
        }
    }

    /// The argument type's base (`void` or a path), before C-style suffixes.
    pub fn c_type_base(&self) -> Option<ExternCTypeBase> {
        accessor!("ExternArg::c_type_base");
        extern_c_type_base(&self.0)
    }

    /// The C-style suffixes (`&`, `*`, `[]`) attached to the argument type, in
    /// source order. A `| null` among them (`byte[] | null`) is left out.
    pub fn c_type_suffixes(&self) -> impl Iterator<Item = ExternCTypeSuffix> + '_ {
        accessor!("ExternArg::c_type_suffixes");
        extern_c_type_suffixes(&self.0)
    }

    /// Where the argument's type has a `| null`. See [`ExternRet::null_positions`].
    pub fn null_positions(&self) -> Vec<usize> {
        accessor!("ExternArg::null_positions");
        extern_null_positions(&self.0)
    }

    /// The name after the type, if present.
    pub fn name(&self) -> Option<SyntaxToken> {
        accessor!("ExternArg::name");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }
}

impl AttributeList {
    /// The attributes in this `[< … >]` group, in order.
    pub fn attributes(&self) -> impl Iterator<Item = Attribute> + '_ {
        accessor!("AttributeList::attributes");
        children(&self.0)
    }
}

impl Attribute {
    /// The path identifying the attribute's type.
    pub fn type_name(&self) -> Option<LongIdent> {
        accessor!("Attribute::type_name");
        child(&self.0)
    }

    /// The expression supplied to the attribute, such as `(1, 2)` in `[<Foo(1, 2)>]`. A
    /// bare attribute has none.
    pub fn arg(&self) -> Option<Expr> {
        accessor!("Attribute::arg");
        child(&self.0)
    }

    /// The target before the colon, as in `assembly` in `[<assembly: Foo>]`, if one is
    /// written.
    pub fn target(&self) -> Option<SyntaxToken> {
        accessor!("Attribute::target");
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::ATTRIBUTE_TARGET)
            .and_then(|n| {
                n.children_with_tokens()
                    .filter_map(|el| el.into_token())
                    .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
            })
    }
}

impl Binding {
    /// The text of the doc comment on this `let`, `use` or member.
    ///
    /// Each line is without its `///`, and without one space after that if it has one. The
    /// lines are separated by `\n`. So `/// Adds one.` gives `Adds one.`, and a comment of
    /// one empty line gives an empty text. A declaration without a comment has none.
    ///
    /// This is the comment that F# attaches to the declaration, which may be one that isn't
    /// just before it: blank lines, ordinary comments and directives can be between them.
    /// F# forgets a comment that is after the declaration's attributes, and one that is
    /// before something that can't have a comment, such as `let!`.
    ///
    /// [`crate::doc_comment`] says why the answer can be wrong in a file with a directive
    /// such as `#light` after other code on its line, or with a line longer than 4,194,303
    /// columns.
    pub fn doc(&self) -> Option<String> {
        accessor!("Binding::doc");
        doc_comment::text(&doc_comment::of_declaration(&self.0))
    }

    /// The access modifier on this binding, as in `let private x = …`.
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("Binding::access");
        access_before(&self.0, &[])
    }

    /// The name `this` in a secondary constructor such as `new () as this = …`.
    pub fn ctor_self_id(&self) -> Option<SyntaxToken> {
        accessor!("Binding::ctor_self_id");
        let mut tokens = self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| !t.kind().is_trivia());
        tokens.find(|t| t.kind() == SyntaxKind::AS_TOK)?;
        tokens.next().filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Attributes between `let` or `and` and the pattern. Use [`LetDecl::attributes`] for
    /// attributes before `let`, [`MemberLetBindings::attributes`] for those in a class, and
    /// [`MemberMethod::attributes`] for a member's. A pattern can also have attributes of
    /// its own.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("Binding::attributes");
        children(&self.0)
    }

    /// Whether this binding includes `mutable`.
    pub fn is_mutable(&self) -> bool {
        accessor!("Binding::is_mutable");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::MUTABLE_TOK)
    }

    /// Whether this binding includes `inline`.
    pub fn is_inline(&self) -> bool {
        accessor!("Binding::is_inline");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::INLINE_TOK)
    }

    /// The pattern on the left of `=`, such as `x` in `let x = …` or `f x` in
    /// `let f x = …`.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("Binding::pat");
        child(&self.0)
    }

    /// The expression on the right of `=`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("Binding::expr");
        child(&self.0)
    }

    /// The type annotation before `=`, as in `let f x : int = …`. If it has attributes, as
    /// in `let f x : [<A>] int = …`, it is a [`SignatureParameterType`].
    pub fn return_type(&self) -> Option<Type> {
        accessor!("Binding::return_type");
        child::<BindingReturnInfo>(&self.0).and_then(|ri| ri.ty())
    }
}

impl BindingReturnInfo {
    /// The declared return type.
    pub fn ty(&self) -> Option<Type> {
        accessor!("BindingReturnInfo::ty");
        child(&self.0)
    }
}

impl NamedPat {
    /// The bound name. An operator such as `(*)` gives just `*`. If the name is an active
    /// pattern's, [`Self::active_pat_name`] has it instead.
    ///
    /// Use [`crate::syntax::fcs_ident_range`] for the range F# reports.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("NamedPat::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// The modifier before this name, if the name is part of a larger pattern,
    /// as in `let private a, b = …`. A modifier on the whole of a binding is
    /// [`Binding::access`].
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("NamedPat::access");
        pattern_access(&self.0)
    }

    /// An active pattern name without arguments, as in `let (|Foo|Bar|) = …`.
    pub fn active_pat_name(&self) -> Option<ActivePatName> {
        accessor!("NamedPat::active_pat_name");
        child(&self.0)
    }
}

impl OptionalValPat {
    /// The name after the `?`, as in `name` in `?name`.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("OptionalValPat::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }
}

impl LongIdentPat {
    /// The modifier before this pattern, if it is part of a larger one. See
    /// [`NamedPat::access`].
    pub fn access(&self) -> Option<SyntaxToken> {
        accessor!("LongIdentPat::access");
        pattern_access(&self.0)
    }

    /// The name at the start of the pattern, with its path, such as `this.M` in
    /// `member this.M x = …`. For an active pattern this has only what is before its name,
    /// such as `x` in `x.(|Foo|_|)`, or there is none.
    pub fn head(&self) -> Option<LongIdent> {
        accessor!("LongIdentPat::head");
        child(&self.0)
    }

    /// The name of the active pattern that this pattern starts with, if it does.
    pub fn active_pat_name(&self) -> Option<ActivePatName> {
        accessor!("LongIdentPat::active_pat_name");
        child(&self.0)
    }

    /// The type parameters written after the name, as in `let f<'T> x = …`.
    pub fn typar_decls(&self) -> Option<TyparDecls> {
        accessor!("LongIdentPat::typar_decls");
        child(&self.0)
    }

    /// Positional argument patterns in order. Use [`Self::name_pat_pairs`] for
    /// named fields.
    pub fn args(&self) -> impl Iterator<Item = Pat> + '_ {
        accessor!("LongIdentPat::args");
        children(&self.0)
    }

    /// The named fields in a pattern such as `Case(field = x)`.
    pub fn name_pat_pairs(&self) -> Option<NamePatPairs> {
        accessor!("LongIdentPat::name_pat_pairs");
        child(&self.0)
    }
}

impl ActivePatName {
    /// Case names in order, including the final `_` for a partial pattern. For
    /// example, `(|Foo|_|)` yields `Foo` and `_`.
    pub fn case_tokens(&self) -> impl Iterator<Item = SyntaxToken> + '_ {
        accessor!("ActivePatName::case_tokens");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| matches!(t.kind(), SyntaxKind::IDENT_TOK | SyntaxKind::UNDERSCORE_TOK))
    }

    /// The range from the first bar through the last. In `(|Foo|Bar|)` it
    /// covers `|Foo|Bar|`, excluding parentheses. A malformed name with no bars
    /// returns `None`.
    pub fn name_range(&self) -> Option<crate::syntax::TextRange> {
        accessor!("ActivePatName::name_range");
        let mut bars = self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| t.kind() == SyntaxKind::BAR_TOK);
        let first = bars.next()?;
        let last = bars.last().unwrap_or_else(|| first.clone());
        Some(crate::syntax::TextRange::new(
            first.text_range().start(),
            last.text_range().end(),
        ))
    }
}

impl NamePatPairs {
    /// Named fields and their patterns, in order.
    pub fn pairs(&self) -> impl Iterator<Item = NamePatPair> + '_ {
        accessor!("NamePatPairs::pairs");
        children(&self.0)
    }
}

impl NamePatPair {
    /// The single field name before `=`.
    pub fn name(&self) -> Option<SyntaxToken> {
        accessor!("NamePatPair::name");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// The pattern after `=`.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("NamePatPair::pat");
        child(&self.0)
    }
}

impl WildcardPat {
    /// The `_` token in this wildcard.
    pub fn underscore(&self) -> Option<SyntaxToken> {
        accessor!("WildcardPat::underscore");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::UNDERSCORE_TOK)
    }
}

impl ParenPat {
    /// The pattern inside the parentheses.
    pub fn inner(&self) -> Option<Pat> {
        accessor!("ParenPat::inner");
        child(&self.0)
    }
}

impl ConstPat {
    /// The literal token, including quotes or suffixes. The unit pattern has none, as in
    /// `fun () -> 1`, where the parentheses are a [`ParenPat`]. But in the header of a type
    /// such as `type T() = …` it is the opening parenthesis.
    pub fn literal(&self) -> Option<SyntaxToken> {
        accessor!("ConstPat::literal");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| !t.kind().is_trivia())
    }
}

impl MeasureLitPat {
    /// The number without its unit, such as `0` in `0<m>`.
    pub fn const_pat(&self) -> Option<ConstPat> {
        accessor!("MeasureLitPat::const_pat");
        child(&self.0)
    }

    /// The unit attached to the number.
    pub fn measure(&self) -> Option<Measure> {
        accessor!("MeasureLitPat::measure");
        child(&self.0)
    }
}

impl NullPat {
    /// The `null` token in this pattern.
    pub fn keyword(&self) -> Option<SyntaxToken> {
        accessor!("NullPat::keyword");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::NULL_TOK)
    }
}

impl TypedPat {
    /// The pattern before the colon.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("TypedPat::pat");
        child(&self.0)
    }

    /// The type after the colon.
    pub fn ty(&self) -> Option<Type> {
        accessor!("TypedPat::ty");
        child(&self.0)
    }
}

impl TuplePat {
    /// The tuple's element patterns in source order.
    pub fn elements(&self) -> impl Iterator<Item = Pat> + '_ {
        accessor!("TuplePat::elements");
        children(&self.0)
    }

    /// Whether this is a struct tuple pattern such as `struct (x, y)`.
    pub fn is_struct(&self) -> bool {
        accessor!("TuplePat::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }
}

impl AsPat {
    /// The pattern before `as`.
    pub fn lhs(&self) -> Option<Pat> {
        accessor!("AsPat::lhs");
        children(&self.0).next()
    }

    /// The pattern after `as`.
    pub fn rhs(&self) -> Option<Pat> {
        accessor!("AsPat::rhs");
        children(&self.0).nth(1)
    }

    /// The `as` keyword itself.
    pub fn as_token(&self) -> Option<SyntaxToken> {
        accessor!("AsPat::as_token");
        token(&self.0, SyntaxKind::AS_TOK)
    }
}

impl ArrayOrListPat {
    /// Whether this is an array pattern (`[| … |]`). Returns `false` for lists.
    pub fn is_array(&self) -> bool {
        accessor!("ArrayOrListPat::is_array");
        token(&self.0, SyntaxKind::LBRACK_BAR_TOK).is_some()
    }

    /// Element patterns in order. Empty lists and arrays have none.
    pub fn elements(&self) -> impl Iterator<Item = Pat> + '_ {
        accessor!("ArrayOrListPat::elements");
        children(&self.0)
    }
}

impl RecordPat {
    /// Field patterns in source order.
    pub fn fields(&self) -> impl Iterator<Item = RecordPatField> + '_ {
        accessor!("RecordPat::fields");
        children(&self.0)
    }
}

impl RecordPatField {
    /// The field's path, including any qualification, as in `M.X` in
    /// `{ M.X = x }`.
    pub fn name(&self) -> Option<LongIdent> {
        accessor!("RecordPatField::name");
        child(&self.0)
    }

    /// The pattern that matches the field's value.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("RecordPatField::pat");
        child(&self.0)
    }
}

impl IsInstPat {
    /// The type after `:?` in a runtime type test.
    pub fn ty(&self) -> Option<Type> {
        accessor!("IsInstPat::ty");
        child(&self.0)
    }
}

impl QuotePat {
    /// The complete quotation, including its delimiters.
    ///
    /// If the file has an error, an unclosed quotation may have no node to return.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("QuotePat::inner");
        child(&self.0)
    }
}

impl ListConsPat {
    /// The pattern for the head of the list.
    pub fn lhs(&self) -> Option<Pat> {
        accessor!("ListConsPat::lhs");
        children(&self.0).next()
    }

    /// The pattern for the rest of the list.
    pub fn rhs(&self) -> Option<Pat> {
        accessor!("ListConsPat::rhs");
        children(&self.0).nth(1)
    }

    /// The `::` token separating the patterns.
    pub fn cons_token(&self) -> Option<SyntaxToken> {
        accessor!("ListConsPat::cons_token");
        token(&self.0, SyntaxKind::COLON_COLON_TOK)
    }
}

impl AndsPat {
    /// All the patterns joined by `&`, in order.
    pub fn operands(&self) -> impl Iterator<Item = Pat> + '_ {
        accessor!("AndsPat::operands");
        children(&self.0)
    }
}

impl OrPat {
    /// The alternative before `|`.
    pub fn lhs(&self) -> Option<Pat> {
        accessor!("OrPat::lhs");
        children(&self.0).next()
    }

    /// The alternative after `|`.
    pub fn rhs(&self) -> Option<Pat> {
        accessor!("OrPat::rhs");
        children(&self.0).nth(1)
    }

    /// The `|` separating the alternatives.
    pub fn bar_token(&self) -> Option<SyntaxToken> {
        accessor!("OrPat::bar_token");
        token(&self.0, SyntaxKind::BAR_TOK)
    }
}

impl AttribPat {
    /// The pattern the attributes apply to.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("AttribPat::pat");
        child(&self.0)
    }

    /// Attribute lists before this pattern, in order.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("AttribPat::attributes");
        children(&self.0)
    }
}

impl MeasureLitExpr {
    /// The number without its unit, such as `3.0` in `3.0<m>`.
    pub fn const_expr(&self) -> Option<ConstExpr> {
        accessor!("MeasureLitExpr::const_expr");
        child(&self.0)
    }

    /// The unit attached to the number.
    pub fn measure(&self) -> Option<Measure> {
        accessor!("MeasureLitExpr::measure");
        child(&self.0)
    }
}

impl MeasureSeq {
    /// Units written side by side, in source order.
    pub fn measures(&self) -> impl Iterator<Item = Measure> + '_ {
        accessor!("MeasureSeq::measures");
        children(&self.0)
    }
}

impl MeasureNamed {
    /// The full name of the unit, including any qualification.
    pub fn path(&self) -> Option<LongIdent> {
        accessor!("MeasureNamed::path");
        child(&self.0)
    }
}

impl MeasureProduct {
    /// The unit to the left of `*`.
    pub fn lhs(&self) -> Option<Measure> {
        accessor!("MeasureProduct::lhs");
        children(&self.0).next()
    }

    /// The unit to the right of `*`.
    pub fn rhs(&self) -> Option<Measure> {
        accessor!("MeasureProduct::rhs");
        children(&self.0).nth(1)
    }
}

impl MeasureDivide {
    /// The unit before `/`. A reciprocal such as `/s` has no numerator.
    pub fn numerator(&self) -> Option<Measure> {
        accessor!("MeasureDivide::numerator");
        let mut seen_slash = false;
        for el in self.0.children_with_tokens() {
            match el {
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::SLASH_TOK => {
                    seen_slash = true;
                }
                crate::syntax::NodeOrToken::Node(n) if Measure::can_cast(n.kind()) => {
                    return if seen_slash { None } else { Measure::cast(n) };
                }
                _ => {}
            }
        }
        None
    }

    /// The unit after `/`.
    pub fn denominator(&self) -> Option<Measure> {
        accessor!("MeasureDivide::denominator");
        let mut seen_slash = false;
        for el in self.0.children_with_tokens() {
            match el {
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::SLASH_TOK => {
                    seen_slash = true;
                }
                crate::syntax::NodeOrToken::Node(n)
                    if seen_slash && Measure::can_cast(n.kind()) =>
                {
                    return Measure::cast(n);
                }
                _ => {}
            }
        }
        None
    }
}

impl MeasurePower {
    /// The unit raised to a power.
    pub fn base(&self) -> Option<Measure> {
        accessor!("MeasurePower::base");
        child(&self.0)
    }

    /// Whether the operator is `^-`. For example, this is `true` for `m^-2`, and the
    /// exponent is `2`.
    pub fn is_negated(&self) -> bool {
        accessor!("MeasurePower::is_negated");
        token(&self.0, SyntaxKind::MEASURE_POWER_OP_TOK).is_some_and(|t| t.text() == "^-")
    }

    /// The exponent after `^` or `^-`. Check [`Self::is_negated`] for a minus
    /// sign in the operator.
    pub fn exponent(&self) -> Option<RationalConst> {
        accessor!("MeasurePower::exponent");
        child(&self.0)
    }
}

impl MeasureVar {
    /// The name `u` in `'u` or `^u`.
    pub fn name(&self) -> Option<SyntaxToken> {
        accessor!("MeasureVar::name");
        token(&self.0, SyntaxKind::IDENT_TOK)
    }

    /// Whether the measure variable is statically resolved (`^u`).
    pub fn is_head_type(&self) -> bool {
        accessor!("MeasureVar::is_head_type");
        token(&self.0, SyntaxKind::HAT_TOK).is_some()
    }
}

impl MeasureParen {
    /// The unit expression inside the parentheses.
    pub fn inner(&self) -> Option<Measure> {
        accessor!("MeasureParen::inner");
        child(&self.0)
    }
}

impl HashDirectiveDecl {
    /// The word after `#`, such as `r` in `#r "a.dll"`.
    pub fn name(&self) -> Option<SyntaxToken> {
        accessor!("HashDirectiveDecl::name");
        self.parts()
            .next()
            .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// What follows the name, in source order: strings, numbers, identifiers and
    /// words such as `__SOURCE_DIRECTORY__`, each as it is written. So a string
    /// has its quotes, and an identifier in double backticks has those.
    pub fn args(&self) -> impl Iterator<Item = SyntaxToken> + '_ {
        accessor!("HashDirectiveDecl::args");
        let has_name = self
            .parts()
            .next()
            .is_some_and(|t| t.kind() == SyntaxKind::IDENT_TOK);
        self.parts()
            .skip(usize::from(has_name))
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// The name, unless it is missing, and the arguments.
    fn parts(&self) -> impl Iterator<Item = SyntaxToken> + '_ {
        self.0.children_with_tokens().filter_map(|part| match part {
            crate::syntax::NodeOrToken::Token(t) => {
                (t.kind() == SyntaxKind::IDENT_TOK).then_some(t)
            }
            crate::syntax::NodeOrToken::Node(n) => ConstExpr::cast(n)?
                .0
                .children_with_tokens()
                .filter_map(|el| el.into_token())
                .find(|t| !t.kind().is_trivia()),
        })
    }
}

impl ConstExpr {
    /// The literal's first token, such as `1.5` or `"a"`. In `-1` and `f -1` the sign is
    /// part of it. In `x-1` and `- 1` it is an operator, and also in `-1u`, as an unsigned
    /// number can't have a sign. For the unit value `()` this is the opening parenthesis.
    pub fn literal(&self) -> Option<SyntaxToken> {
        accessor!("ConstExpr::literal");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| !t.kind().is_trivia())
    }
}

impl NullExpr {
    /// The `null` keyword itself.
    pub fn keyword(&self) -> Option<SyntaxToken> {
        accessor!("NullExpr::keyword");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::NULL_TOK)
    }
}

impl IdentExpr {
    /// The name used as an expression.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("IdentExpr::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }
}

impl TyparExpr {
    /// The parameter name `T` in `'T.Member`, without the apostrophe.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("TyparExpr::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }
}

impl LongIdentExpr {
    /// The path of names and dots, such as `A.B`.
    pub fn long_ident(&self) -> Option<LongIdent> {
        accessor!("LongIdentExpr::long_ident");
        child(&self.0)
    }

    /// Whether this is written with a `?`, as the name of the argument is in
    /// `f(?x = e)`. That gives an optional argument the option `e`, where
    /// `f(x = e)` gives it the value `e`.
    pub fn is_optional(&self) -> bool {
        accessor!("LongIdentExpr::is_optional");
        token(&self.0, SyntaxKind::QMARK_TOK).is_some()
    }
}

impl ParenExpr {
    /// The expression inside the parentheses.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("ParenExpr::inner");
        child(&self.0)
    }
}

impl TupleExpr {
    /// The tuple's elements in source order.
    pub fn elements(&self) -> impl Iterator<Item = Expr> + '_ {
        accessor!("TupleExpr::elements");
        children(&self.0)
    }

    /// Whether the tuple is written `struct (x, y)`.
    pub fn is_struct(&self) -> bool {
        accessor!("TupleExpr::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }
}

impl SequentialExpr {
    /// The expressions to evaluate, in order. A sequence such as `a; b; c`
    /// gives three statements at this level.
    pub fn statements(&self) -> impl Iterator<Item = Expr> + '_ {
        accessor!("SequentialExpr::statements");
        children(&self.0)
    }

    /// Where each `then` is, as the position in [`Self::statements`] of the first one after
    /// it. In `new () = T(1) then f ()` this is `[1]`. Everything from there on runs when
    /// the object has been made.
    pub fn after_then(&self) -> Vec<usize> {
        accessor!("SequentialExpr::after_then");
        let mut statements = 0;
        let mut after_then = Vec::new();
        for part in self.0.children_with_tokens() {
            match part {
                crate::syntax::NodeOrToken::Node(n) => {
                    statements += usize::from(Expr::cast(n).is_some());
                }
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::THEN_TOK => {
                    after_then.push(statements);
                }
                _ => {}
            }
        }
        after_then
    }
}

impl InterpStringExpr {
    /// The text fragments and embedded expressions in source order. In
    /// `$"x={x:N2}"` the middle part is a fill with format `N2`. A string
    /// without expressions has just one fragment.
    pub fn parts(&self) -> Vec<InterpStringPart> {
        accessor!("InterpStringExpr::parts");
        let mut parts: Vec<InterpStringPart> = Vec::new();
        for el in self.0.children_with_tokens() {
            match el {
                crate::syntax::NodeOrToken::Token(t)
                    if t.kind() == SyntaxKind::INTERP_STRING_FRAGMENT =>
                {
                    parts.push(InterpStringPart::Fragment(t));
                }
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::IDENT_TOK => {
                    // The only top-level `IDENT_TOK` in an interp-string is a
                    // fill's format qualifier; attach it to the fill it trails.
                    if let Some(InterpStringPart::Fill {
                        qualifier: slot @ None,
                        ..
                    }) = parts.last_mut()
                    {
                        *slot = Some(t);
                    }
                }
                crate::syntax::NodeOrToken::Node(n) => {
                    if let Some(expr) = Expr::cast(n) {
                        parts.push(InterpStringPart::Fill {
                            expr,
                            qualifier: None,
                        });
                    }
                }
                _ => {}
            }
        }
        parts
    }
}

impl AppExpr {
    /// Whether this is the inner application of an infix operator. In `a + b`
    /// the inner application applies `+` to `a`. Its parent applies the result
    /// to `b`.
    pub fn is_infix(&self) -> bool {
        accessor!("AppExpr::is_infix");
        self.0.kind() == SyntaxKind::INFIX_APP_EXPR
    }

    /// Whether the function is an operator written before its operand, as in `-x` or `!x`.
    /// In `(-) x` the function is the operator's value, so this is `false`: that is
    /// subtraction with only its first operand, and `-x` is negation.
    pub fn is_prefix(&self) -> bool {
        accessor!("AppExpr::is_prefix");
        if self.is_infix() {
            return false;
        }
        let Some(Expr::LongIdent(function)) = self.func() else {
            return false;
        };
        let Some(path) = child::<LongIdent>(&function.0) else {
            return false;
        };
        // The parentheses of an operator's value are tokens of the path.
        let mut parts = path
            .0
            .children_with_tokens()
            .filter(|part| !part.kind().is_trivia());
        match (
            parts.next().and_then(|part| part.into_token()),
            parts.next(),
        ) {
            (Some(only), None) => is_symbolic(only.text()),
            _ => false,
        }
    }

    /// Whether an adjacent parenthesis or bracket makes this an atomic
    /// application, as in `f(x)` or `a[i]`. Returns `false` for infix
    /// applications.
    pub fn is_atomic(&self) -> bool {
        accessor!("AppExpr::is_atomic");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| {
                matches!(
                    t.kind(),
                    SyntaxKind::HIGH_PRECEDENCE_PAREN_APP_TOK
                        | SyntaxKind::HIGH_PRECEDENCE_BRACK_APP_TOK
                )
            })
    }

    /// Whether nothing is between the function and its argument, not even a space,
    /// as in `f(x)` or `(f x)[0]`. Returns `false` for infix applications.
    ///
    /// This matters if the argument is a list: F# can read `(a : int list)[0]`
    /// as an index, and `(a : int list) [0]` only as a call.
    pub fn is_adjacent(&self) -> bool {
        accessor!("AppExpr::is_adjacent");
        if self.is_infix() {
            return false;
        }
        let (Some(function), Some(argument)) = (self.func(), self.arg()) else {
            return false;
        };
        // The filter's marks are tokens with no text.
        let has_text = |t: &SyntaxToken| !t.text_range().is_empty() && !t.kind().is_trivia();
        let (end, start) = (
            function.syntax().last_token(),
            argument.syntax().first_token(),
        );
        let end = std::iter::successors(end, SyntaxToken::prev_token).find(has_text);
        let start = std::iter::successors(start, SyntaxToken::next_token).find(has_text);
        end.zip(start)
            .is_some_and(|(end, start)| end.text_range().end() == start.text_range().start())
    }

    /// Whether the argument is a bracket right after the function, as in `a[i]`. A space in
    /// `a [i]` makes it a call with a list argument. This describes only the spelling. You
    /// still need the type of `a` to distinguish a call from an indexed lookup. For
    /// example, if `a` is a function, F# can read `a[i]` as a call. In an expression such
    /// as `(f x)[i]` this is `false`, though F# can read that as an indexed lookup too.
    pub fn is_bracket_indexer(&self) -> bool {
        accessor!("AppExpr::is_bracket_indexer");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::HIGH_PRECEDENCE_BRACK_APP_TOK)
    }

    /// The function being applied. For the inner application in `a + b` this is
    /// the operator `+`.
    pub fn func(&self) -> Option<Expr> {
        accessor!("AppExpr::func");
        // The tree keeps source order. In an infix expression the
        // operator comes second, even though it acts as the function.
        if self.is_infix() {
            children(&self.0).nth(1)
        } else {
            children(&self.0).next()
        }
    }

    /// The argument being passed. For `a + b` this is `a` on the inner
    /// application and `b` on the outer one.
    pub fn arg(&self) -> Option<Expr> {
        accessor!("AppExpr::arg");
        if self.is_infix() {
            children(&self.0).next()
        } else {
            children(&self.0).nth(1)
        }
    }
}

impl AssignExpr {
    /// The expression to update, before `<-`.
    pub fn target(&self) -> Option<Expr> {
        accessor!("AssignExpr::target");
        children(&self.0).next()
    }

    /// The new value after `<-`.
    pub fn value(&self) -> Option<Expr> {
        accessor!("AssignExpr::value");
        children(&self.0).nth(1)
    }
}

impl DotGetExpr {
    /// The receiver before the dot, such as `(f x)` in `(f x).Name`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("DotGetExpr::expr");
        child(&self.0)
    }

    /// The member path after the dot.
    pub fn long_ident(&self) -> Option<LongIdent> {
        accessor!("DotGetExpr::long_ident");
        child(&self.0)
    }
}

impl DynamicExpr {
    /// The expression to the left of `?`.
    pub fn lhs(&self) -> Option<Expr> {
        accessor!("DynamicExpr::lhs");
        children(&self.0).next()
    }

    /// The argument to the right of `?`.
    pub fn arg(&self) -> Option<Expr> {
        accessor!("DynamicExpr::arg");
        children(&self.0).nth(1)
    }
}

impl DotLambdaExpr {
    /// The expression after `_.`. For example, `_.Foo.Bar` gives the path
    /// `Foo.Bar`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("DotLambdaExpr::expr");
        child(&self.0)
    }
}

impl DotIndexedGetExpr {
    /// The value being indexed, as in `arr` in `arr.[i]`.
    pub fn object(&self) -> Option<Expr> {
        accessor!("DotIndexedGetExpr::object");
        children(&self.0).next()
    }

    /// The index expression. Multiple indices such as `i, j` in `arr.[i, j]`
    /// form a tuple.
    pub fn index(&self) -> Option<Expr> {
        accessor!("DotIndexedGetExpr::index");
        children(&self.0).nth(1)
    }
}

impl DotMissingExpr {
    /// The expression before a trailing dot in an incomplete member access.
    pub fn receiver(&self) -> Option<Expr> {
        accessor!("DotMissingExpr::receiver");
        child(&self.0)
    }
}

impl LibraryOnlyFieldGetExpr {
    /// The list cell whose field is read, as in `xs` in `xs.( :: ).0`.
    pub fn object(&self) -> Option<Expr> {
        accessor!("LibraryOnlyFieldGetExpr::object");
        child(&self.0)
    }

    /// The field number as a signed integer, such as `0` in `xs.( :: ).0`. A non-decimal
    /// literal denotes a 32-bit pattern, so `0xFFFFFFFF` gives `-1`.
    ///
    /// If the file has an error, a malformed number such as `0x_1` gives zero, and a
    /// missing one or one that is too large gives `None`.
    pub fn field_num(&self) -> Option<i32> {
        accessor!("LibraryOnlyFieldGetExpr::field_num");
        let tok = token(&self.0, SyntaxKind::INT32_LIT)?;
        if crate::lexer::is_malformed_numeric(tok.text()) {
            return Some(0);
        }
        let owned = tok.text().replace('_', "");
        let (minus, unsigned) = match owned.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, owned.strip_prefix('+').unwrap_or(&owned)),
        };
        // Drop the int32 `l`/`L` suffix if present (never a hex digit, so this is
        // unambiguous), then decode the decimal / `0x`/`0o`/`0b` body.
        let text = unsigned.strip_suffix(['l', 'L']).unwrap_or(unsigned);
        let (radix, digits) = match text.get(..2) {
            Some("0x" | "0X") => (16, &text[2..]),
            Some("0o" | "0O") => (8, &text[2..]),
            Some("0b" | "0B") => (2, &text[2..]),
            _ => (10, text),
        };
        // The magnitude of i32::MIN is one greater than i32::MAX.
        // F# accepts that spelling and negates the bits with wrapping.
        let magnitude = if radix == 10 {
            if digits == "2147483648" {
                i32::MIN
            } else {
                digits.parse::<i32>().ok()?
            }
        } else {
            u32::from_str_radix(digits, radix).ok()? as i32
        };
        Some(if minus {
            magnitude.wrapping_neg()
        } else {
            magnitude
        })
    }
}

impl IndexRangeExpr {
    /// The expression before `..`. An open lower bound such as `..n` has none. In
    /// `1 .. 2 .. 10` it is the range `1 .. 2`.
    pub fn lower(&self) -> Option<Expr> {
        accessor!("IndexRangeExpr::lower");
        let mut found = None;
        for el in self.0.children_with_tokens() {
            match el {
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::DOT_DOT_TOK => {
                    break;
                }
                crate::syntax::NodeOrToken::Node(n) => {
                    if let Some(e) = Expr::cast(n) {
                        found = Some(e);
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// The expression after `..`, or after the last one if there is a step. An open upper
    /// bound such as `n..` has none.
    pub fn upper(&self) -> Option<Expr> {
        accessor!("IndexRangeExpr::upper");
        let mut seen_dot_dot = false;
        for el in self.0.children_with_tokens() {
            match el {
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::DOT_DOT_TOK => {
                    seen_dot_dot = true;
                }
                crate::syntax::NodeOrToken::Node(n) if seen_dot_dot => {
                    if let Some(e) = Expr::cast(n) {
                        return Some(e);
                    }
                }
                _ => {}
            }
        }
        None
    }
}

impl IndexFromEndExpr {
    /// The expression after `^`, as in `1` in `arr.[^1]`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("IndexFromEndExpr::expr");
        child(&self.0)
    }
}

impl LongIdent {
    /// The identifiers in order, without the dots and with any double backticks. A
    /// constructor contributes `new`, and a parenthesised operator contributes the operator
    /// alone. Check [`Self::active_pat_names`] too when resolving a path. For example,
    /// `Foo.(|Bar|_|)` has only `Foo` here.
    pub fn idents(&self) -> impl Iterator<Item = SyntaxToken> + '_ {
        accessor!("LongIdent::idents");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| matches!(t.kind(), SyntaxKind::IDENT_TOK | SyntaxKind::NEW_TOK))
    }

    /// Active pattern names in this path, including the parentheses around each
    /// one.
    pub fn active_pat_names(&self) -> impl Iterator<Item = ActivePatName> + '_ {
        accessor!("LongIdent::active_pat_names");
        children(&self.0)
    }

    /// Where each of [`Self::active_pat_names`] is in the path: how many of
    /// [`Self::idents`] come before it. In `A.(|P|_|).B` this is `[1]`.
    pub fn active_pat_positions(&self) -> Vec<usize> {
        accessor!("LongIdent::active_pat_positions");
        let mut idents = 0;
        let mut positions = Vec::new();
        for part in self.0.children_with_tokens() {
            match part.kind() {
                SyntaxKind::IDENT_TOK | SyntaxKind::NEW_TOK => idents += 1,
                SyntaxKind::ACTIVE_PAT_NAME => positions.push(idents),
                _ => {}
            }
        }
        positions
    }
}

impl IfThenElseExpr {
    /// The expression between `if` or `elif` and `then`.
    pub fn condition(&self) -> Option<Expr> {
        accessor!("IfThenElseExpr::condition");
        self.0
            .children_with_tokens()
            .take_while(|el| el.kind() != SyntaxKind::THEN_TOK)
            .filter_map(|el| el.into_node())
            .find_map(Expr::cast)
    }

    /// The expression after `then`.
    pub fn then_branch(&self) -> Option<Expr> {
        accessor!("IfThenElseExpr::then_branch");
        self.0
            .children_with_tokens()
            .skip_while(|el| el.kind() != SyntaxKind::THEN_TOK)
            .skip(1)
            .take_while(|el| {
                el.kind() != SyntaxKind::ELSE_TOK && !el.as_node().is_some_and(is_elif_node)
            })
            .filter_map(|el| el.into_node())
            .find_map(Expr::cast)
    }

    /// The expression after `else`, or a nested conditional for `elif`. An `if` without
    /// either has none.
    ///
    /// If the file has an error, the expression can be missing after an `else`. Use
    /// [`Self::has_else`] to tell these apart.
    pub fn else_branch(&self) -> Option<Expr> {
        accessor!("IfThenElseExpr::else_branch");
        if token(&self.0, SyntaxKind::ELSE_TOK).is_some() {
            self.0
                .children_with_tokens()
                .skip_while(|el| el.kind() != SyntaxKind::ELSE_TOK)
                .skip(1)
                .filter_map(|el| el.into_node())
                .find_map(Expr::cast)
        } else {
            self.0.children().find(is_elif_node).and_then(Expr::cast)
        }
    }

    /// Whether there is an `else` or an `elif`.
    ///
    /// If the file has an error, as `if a then b else` has, this can be `true` when
    /// [`Self::else_branch`] returns `None`.
    pub fn has_else(&self) -> bool {
        accessor!("IfThenElseExpr::has_else");
        token(&self.0, SyntaxKind::ELSE_TOK).is_some()
            || self.0.children().any(|n| is_elif_node(&n))
    }
}

impl FunExpr {
    /// All parameter patterns before the arrow. For example, `fun x y -> x + y`
    /// yields `x` and `y` in order.
    pub fn args(&self) -> impl Iterator<Item = Pat> + '_ {
        accessor!("FunExpr::args");
        children(&self.0)
    }

    /// The expression after the lambda's arrow.
    pub fn body(&self) -> Option<Expr> {
        accessor!("FunExpr::body");
        children(&self.0).next()
    }
}

impl MatchExpr {
    /// The expression matched between `match` and `with`.
    pub fn scrutinee(&self) -> Option<Expr> {
        accessor!("MatchExpr::scrutinee");
        child(&self.0)
    }

    /// The clauses after `with`, in source order.
    pub fn clauses(&self) -> impl Iterator<Item = MatchClause> + '_ {
        accessor!("MatchExpr::clauses");
        children(&self.0)
    }
}

impl MatchBangExpr {
    /// The expression between `match!` and `with`.
    pub fn scrutinee(&self) -> Option<Expr> {
        accessor!("MatchBangExpr::scrutinee");
        child(&self.0)
    }

    /// The clauses after `with`, in source order.
    pub fn clauses(&self) -> impl Iterator<Item = MatchClause> + '_ {
        accessor!("MatchBangExpr::clauses");
        children(&self.0)
    }
}

impl TryExpr {
    /// The protected expression after `try`.
    pub fn try_expr(&self) -> Option<Expr> {
        accessor!("TryExpr::try_expr");
        child(&self.0)
    }

    /// Exception handlers in order. A `try … finally` expression has none.
    pub fn with_clauses(&self) -> impl Iterator<Item = MatchClause> + '_ {
        accessor!("TryExpr::with_clauses");
        children(&self.0)
    }

    /// Whether this is a `try … finally` expression.
    pub fn is_try_finally(&self) -> bool {
        accessor!("TryExpr::is_try_finally");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::FINALLY_TOK)
    }

    /// The cleanup expression after `finally`. A `try … with` expression has
    /// none.
    pub fn finally_expr(&self) -> Option<Expr> {
        accessor!("TryExpr::finally_expr");
        children(&self.0).nth(1)
    }
}

impl WhileExpr {
    /// The condition between `while` and `do`.
    pub fn cond(&self) -> Option<Expr> {
        accessor!("WhileExpr::cond");
        child(&self.0)
    }

    /// The loop body after `do`.
    pub fn body(&self) -> Option<Expr> {
        accessor!("WhileExpr::body");
        children(&self.0).last()
    }
}

impl WhileBangExpr {
    /// The condition between `while!` and `do`.
    pub fn cond(&self) -> Option<Expr> {
        accessor!("WhileBangExpr::cond");
        child(&self.0)
    }

    /// The loop body after `do`.
    pub fn body(&self) -> Option<Expr> {
        accessor!("WhileBangExpr::body");
        children(&self.0).last()
    }
}

impl ForEachExpr {
    /// The pattern matched against each element, as in `(x, y)` in
    /// `for (x, y) in pairs do …`.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("ForEachExpr::pat");
        child(&self.0)
    }

    /// The sequence to iterate over, after `in`.
    pub fn enum_expr(&self) -> Option<Expr> {
        accessor!("ForEachExpr::enum_expr");
        child(&self.0)
    }

    /// The expression evaluated for each element.
    pub fn body(&self) -> Option<Expr> {
        accessor!("ForEachExpr::body");
        children(&self.0).last()
    }
}

impl ForExpr {
    /// The loop variable, such as `i` in `for i = 1 to 10 do …`.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("ForExpr::ident");
        token(&self.0, SyntaxKind::IDENT_TOK)
    }

    /// Whether the loop counts upwards (`to`). Returns `false` for `downto`.
    ///
    /// If the file has an error, and both keywords are missing, this is `true`.
    pub fn is_ascending(&self) -> bool {
        accessor!("ForExpr::is_ascending");
        token(&self.0, SyntaxKind::DOWNTO_TOK).is_none()
    }

    // Named for the `from` bound, not a conversion. Clippy exempts exported
    // API from this lint, so it fires only when `unstable-union` is off.
    /// The initial value after `=`.
    #[allow(clippy::wrong_self_convention)]
    pub fn from_expr(&self) -> Option<Expr> {
        accessor!("ForExpr::from_expr");
        children(&self.0).next()
    }

    /// The final value after `to` or `downto`.
    pub fn to_expr(&self) -> Option<Expr> {
        accessor!("ForExpr::to_expr");
        children(&self.0).nth(1)
    }

    /// The expression evaluated on each iteration.
    pub fn body(&self) -> Option<Expr> {
        accessor!("ForExpr::body");
        children(&self.0).nth(2)
    }
}

impl MatchClause {
    /// The pattern to match before any `when` guard.
    pub fn pat(&self) -> Option<Pat> {
        accessor!("MatchClause::pat");
        child(&self.0)
    }

    /// The optional condition between `when` and `->`.
    pub fn guard(&self) -> Option<Expr> {
        accessor!("MatchClause::guard");
        self.0
            .children_with_tokens()
            .skip_while(|el| el.kind() != SyntaxKind::WHEN_TOK)
            .skip(1)
            .take_while(|el| el.kind() != SyntaxKind::RARROW_TOK)
            .filter_map(|el| el.into_node())
            .find_map(Expr::cast)
    }

    /// The expression to evaluate after `->` if this clause matches.
    pub fn result(&self) -> Option<Expr> {
        accessor!("MatchClause::result");
        self.0
            .children_with_tokens()
            .skip_while(|el| el.kind() != SyntaxKind::RARROW_TOK)
            .skip(1)
            .filter_map(|el| el.into_node())
            .find_map(Expr::cast)
    }
}

impl MatchLambdaExpr {
    /// The clauses after `function`, in order.
    pub fn clauses(&self) -> impl Iterator<Item = MatchClause> + '_ {
        accessor!("MatchLambdaExpr::clauses");
        children(&self.0)
    }
}

impl AddressOfExpr {
    /// Whether `&` requests a managed reference. Returns `false` for the native
    /// pointer form `&&`.
    pub fn is_byref(&self) -> bool {
        accessor!("AddressOfExpr::is_byref");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::AMP_TOK | SyntaxKind::AMP_AMP_TOK))
            .map(|t| t.kind() == SyntaxKind::AMP_TOK)
            .expect("ADDRESS_OF_EXPR must contain an AMP_TOK or AMP_AMP_TOK")
    }

    /// The expression whose address is taken.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("AddressOfExpr::expr");
        child(&self.0)
    }
}

impl NewExpr {
    /// The type after `new`.
    pub fn target_type(&self) -> Option<Type> {
        accessor!("NewExpr::target_type");
        child(&self.0)
    }

    /// The constructor argument. Empty parentheses give unit. Multiple
    /// arguments such as `(x, y)` give a parenthesised tuple.
    pub fn arg(&self) -> Option<Expr> {
        accessor!("NewExpr::arg");
        child(&self.0)
    }
}

impl ObjExpr {
    /// The leading [`NewExpr`] child carrying the object type and the optional
    /// constructor argument. The object expression reuses the `NEW_EXPR` carrier
    /// (`{ new T(args) … }`) so the type/args parsing is shared with the
    /// object-*construction* `new T(args)`; `obj_type`/`arg` reach through it.
    fn base_call(&self) -> Option<NewExpr> {
        child(&self.0)
    }

    /// The type after `new` that this object implements or extends.
    pub fn obj_type(&self) -> Option<Type> {
        accessor!("ObjExpr::obj_type");
        self.base_call()?.target_type()
    }

    /// The constructor argument. The form `new T with …` has none, while
    /// `new T() with …` passes unit.
    pub fn arg(&self) -> Option<Expr> {
        accessor!("ObjExpr::arg");
        self.base_call()?.arg()
    }

    /// Members in the main `with member …` block.
    pub fn members(&self) -> impl Iterator<Item = MemberDefn> + '_ {
        accessor!("ObjExpr::members");
        children::<MemberDefn>(&self.0).filter(|m| !matches!(m, MemberDefn::Interface(_)))
    }

    /// Additional interfaces implemented by this object, in order.
    pub fn extra_impls(&self) -> impl Iterator<Item = MemberDefn> + '_ {
        accessor!("ObjExpr::extra_impls");
        children::<MemberDefn>(&self.0).filter(|m| matches!(m, MemberDefn::Interface(_)))
    }

    /// Value bindings in a `with` block, including those joined by `and`. For a
    /// `with member …` block use [`Self::members`].
    pub fn bindings(&self) -> impl Iterator<Item = Binding> + '_ {
        accessor!("ObjExpr::bindings");
        children::<Binding>(&self.0)
    }
}

impl InferredUpcastExpr {
    /// The value following `upcast`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("InferredUpcastExpr::expr");
        child(&self.0)
    }
}

impl InferredDowncastExpr {
    /// The value following `downcast`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("InferredDowncastExpr::expr");
        child(&self.0)
    }
}

impl LazyExpr {
    /// The expression whose evaluation `lazy` defers.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("LazyExpr::expr");
        child(&self.0)
    }
}

impl AssertExpr {
    /// The condition checked by `assert`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("AssertExpr::expr");
        child(&self.0)
    }
}

impl FixedExpr {
    /// The expression pinned by `fixed`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("FixedExpr::expr");
        child(&self.0)
    }
}

impl TypeAppExpr {
    /// The expression before the type arguments, such as `f` in `f<int>`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("TypeAppExpr::expr");
        child(&self.0)
    }

    /// Type arguments between the angle brackets, in order.
    pub fn type_args(&self) -> Vec<Type> {
        accessor!("TypeAppExpr::type_args");
        children::<Type>(&self.0).collect()
    }
}

impl TypedExpr {
    /// The expression before the colon.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("TypedExpr::expr");
        child(&self.0)
    }

    /// The type annotation after the colon.
    pub fn ty(&self) -> Option<Type> {
        accessor!("TypedExpr::ty");
        child(&self.0)
    }
}

impl TypeTestExpr {
    /// The value tested by `:?`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("TypeTestExpr::expr");
        child(&self.0)
    }

    /// The type after `:?`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("TypeTestExpr::ty");
        child(&self.0)
    }
}

impl UpcastExpr {
    /// The value before `:>`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("UpcastExpr::expr");
        child(&self.0)
    }

    /// The destination type after `:>`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("UpcastExpr::ty");
        child(&self.0)
    }
}

impl DowncastExpr {
    /// The value before `:?>`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("DowncastExpr::expr");
        child(&self.0)
    }

    /// The destination type after `:?>`.
    pub fn ty(&self) -> Option<Type> {
        accessor!("DowncastExpr::ty");
        child(&self.0)
    }
}

impl ConsExpr {
    /// The first element in `head :: rest`.
    pub fn lhs(&self) -> Option<Expr> {
        accessor!("ConsExpr::lhs");
        children(&self.0).next()
    }

    /// The remainder of the list in `head :: rest`.
    pub fn rhs(&self) -> Option<Expr> {
        accessor!("ConsExpr::rhs");
        children(&self.0).nth(1)
    }

    /// The `::` token itself.
    pub fn cons_token(&self) -> Option<SyntaxToken> {
        accessor!("ConsExpr::cons_token");
        token(&self.0, SyntaxKind::COLON_COLON_TOK)
    }
}

impl JoinInExpr {
    /// The expression before `in`, such as `join x` in `join x in xs`.
    pub fn lhs(&self) -> Option<Expr> {
        accessor!("JoinInExpr::lhs");
        children(&self.0).next()
    }

    /// Everything after `in`. In `join x in xs on (a = b)` this is `xs on (a = b)`, which
    /// is a call of `xs` with the arguments `on` and `(a = b)`.
    pub fn rhs(&self) -> Option<Expr> {
        accessor!("JoinInExpr::rhs");
        children(&self.0).nth(1)
    }

    /// The `in` keyword itself.
    pub fn in_token(&self) -> Option<SyntaxToken> {
        accessor!("JoinInExpr::in_token");
        token(&self.0, SyntaxKind::IN_TOK)
    }
}

impl QuoteExpr {
    /// Whether this quotation is untyped (`<@@ … @@>`). Returns `false` for
    /// `<@ … @>`.
    pub fn is_raw(&self) -> bool {
        accessor!("QuoteExpr::is_raw");
        token(&self.0, SyntaxKind::LQUOTE_TOK).is_some_and(|t| t.text() == "<@@")
    }

    /// The expression inside the quotation delimiters.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("QuoteExpr::inner");
        child(&self.0)
    }
}

impl InlineIlExpr {
    /// The string containing the IL instruction.
    pub fn instruction(&self) -> Option<SyntaxToken> {
        accessor!("InlineIlExpr::instruction");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| {
                matches!(
                    t.kind(),
                    SyntaxKind::STRING_LIT
                        | SyntaxKind::VERBATIM_STRING_LIT
                        | SyntaxKind::TRIPLE_STRING_LIT
                )
            })
    }

    /// Value arguments to the instruction, in source order.
    pub fn args(&self) -> impl Iterator<Item = Expr> + '_ {
        accessor!("InlineIlExpr::args");
        children(&self.0)
    }

    /// The operand types and then the return type, which
    /// [`Self::return_types`] gives alone.
    pub fn types(&self) -> impl Iterator<Item = Type> + '_ {
        accessor!("InlineIlExpr::types");
        children(&self.0)
    }

    /// Those of [`Self::types`] that are after the colon, as `int` is in
    /// `(# "add" x y : int #)`. There are none in `(# "sizeof !0" type ('T) #)`.
    pub fn return_types(&self) -> impl Iterator<Item = Type> + '_ {
        accessor!("InlineIlExpr::return_types");
        let parts = self.0.children_with_tokens();
        let after = parts.skip_while(|part| part.kind() != SyntaxKind::COLON_TOK);
        after.filter_map(|part| Type::cast(part.into_node()?))
    }
}
impl TraitCallExpr {
    /// The first type that can supply the member. For `(^a or int)` this is
    /// `^a`. See [`Self::support_types`] for all alternatives.
    pub fn support_type(&self) -> Option<Type> {
        accessor!("TraitCallExpr::support_type");
        child(&self.0)
    }

    /// The types that can supply the member, in order. A single type parameter
    /// yields just one entry.
    pub fn support_types(&self) -> impl Iterator<Item = Type> + '_ {
        accessor!("TraitCallExpr::support_types");
        children(&self.0)
    }

    /// The signature of the member to call.
    pub fn member_sig(&self) -> Option<MemberSig> {
        accessor!("TraitCallExpr::member_sig");
        child(&self.0)
    }

    /// The expression passed to the member.
    pub fn arg(&self) -> Option<Expr> {
        accessor!("TraitCallExpr::arg");
        child(&self.0)
    }
}

impl ComputationExpr {
    /// The computation inside the braces.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("ComputationExpr::inner");
        child(&self.0)
    }
}

impl StaticOptimizationExpr {
    /// The expression to use when no specialised clause matches.
    pub fn main_expr(&self) -> Option<Expr> {
        accessor!("StaticOptimizationExpr::main_expr");
        child(&self.0)
    }

    /// The specialised alternatives introduced by `when`, in order.
    pub fn clauses(&self) -> impl Iterator<Item = StaticOptWhenClause> + '_ {
        accessor!("StaticOptimizationExpr::clauses");
        children(&self.0)
    }
}

impl StaticOptWhenClause {
    /// The conditions joined by `and`, in order.
    pub fn conditions(&self) -> impl Iterator<Item = StaticOptCondition> + '_ {
        accessor!("StaticOptWhenClause::conditions");
        children(&self.0)
    }

    /// The expression after `=` to use if all conditions hold.
    pub fn branch(&self) -> Option<Expr> {
        accessor!("StaticOptWhenClause::branch");
        child(&self.0)
    }
}

impl StaticOptCondition {
    /// The type parameter tested by the condition.
    pub fn typar(&self) -> Option<TyparDecl> {
        accessor!("StaticOptCondition::typar");
        child(&self.0)
    }

    /// Whether this tests for a struct type, as in `'T struct`.
    pub fn is_struct(&self) -> bool {
        accessor!("StaticOptCondition::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }

    /// The required type `T` in `'a : T`. The `struct` form has none.
    pub fn ty(&self) -> Option<Type> {
        accessor!("StaticOptCondition::ty");
        child(&self.0)
    }
}

impl RecordExpr {
    /// The `inherit Base(args)` clause, if present.
    pub fn inherit(&self) -> Option<InheritMember> {
        accessor!("RecordExpr::inherit");
        child(&self.0)
    }

    /// The original record in a copy and update expression, such as `old` in
    /// `{ old with X = x }`.
    pub fn copy_source(&self) -> Option<Expr> {
        accessor!("RecordExpr::copy_source");
        token(&self.0, SyntaxKind::WITH_TOK)?;
        child(&self.0)
    }

    /// The field bindings in order, skipping spreads. See [`Self::items`] for
    /// both.
    pub fn fields(&self) -> impl Iterator<Item = RecordField> + '_ {
        accessor!("RecordExpr::fields");
        children(&self.0)
    }

    /// Fields and spreads in source order.
    pub fn items(&self) -> impl Iterator<Item = RecordExprItem> + '_ {
        accessor!("RecordExpr::items");
        children(&self.0)
    }
}

impl AnonRecdExpr {
    /// The original value in an update, such as `old` in `{| old with X = x |}`.
    ///
    /// If the file has an error, an application with neither a `with` nor an `=` after it
    /// (`{| f x |}`) is one too, as FCS reads it. One with an `=` after it
    /// (`{| f x = 1 |}`) stands for a field's name.
    pub fn copy_source(&self) -> Option<Expr> {
        accessor!("AnonRecdExpr::copy_source");
        let first: Expr = child(&self.0)?;
        let names_a_field = || {
            children::<RecordField>(&self.0)
                .next()
                .is_some_and(|field| field.field_name().is_none())
        };
        (token(&self.0, SyntaxKind::WITH_TOK).is_some() || !names_a_field()).then_some(first)
    }

    /// The field bindings in order, skipping spreads. See [`Self::items`] for
    /// both.
    pub fn fields(&self) -> impl Iterator<Item = RecordField> + '_ {
        accessor!("AnonRecdExpr::fields");
        children(&self.0)
    }

    /// Fields and spreads in source order.
    pub fn items(&self) -> impl Iterator<Item = RecordExprItem> + '_ {
        accessor!("AnonRecdExpr::items");
        children(&self.0)
    }

    /// Whether the expression begins with `struct {|`.
    pub fn is_struct(&self) -> bool {
        accessor!("AnonRecdExpr::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }
}

impl ArrayOrListExpr {
    /// Whether this is an array (`[| … |]`). Returns `false` for a list.
    pub fn is_array(&self) -> bool {
        accessor!("ArrayOrListExpr::is_array");
        token(&self.0, SyntaxKind::LBRACK_BAR_TOK).is_some()
    }

    /// The expression between the brackets. An empty list or array has none.
    /// Several elements form a single [`SequentialExpr`].
    pub fn inner(&self) -> Option<Expr> {
        accessor!("ArrayOrListExpr::inner");
        child(&self.0)
    }
}

impl RecordSpread {
    /// The expression following `...`.
    ///
    /// If the file has an error, a bare spread can have no expression.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("RecordSpread::expr");
        child(&self.0)
    }
}

impl RecordField {
    /// The field name, including any qualification.
    pub fn field_name(&self) -> Option<LongIdent> {
        accessor!("RecordField::field_name");
        child(&self.0)
    }

    /// The expression after `=`.
    pub fn value(&self) -> Option<Expr> {
        accessor!("RecordField::value");
        child(&self.0)
    }
}

impl YieldExpr {
    /// Whether the keyword ends with `!`, as in `yield!` or `return!`.
    pub fn is_from(&self) -> bool {
        accessor!("YieldExpr::is_from");
        self.0.kind() == SyntaxKind::YIELD_OR_RETURN_FROM_EXPR
    }

    /// Returns `true` for `yield`, `yield!` and an implicit yield such as
    /// `-> i` in `[for i in xs -> i]`. Returns `false` for `return` and
    /// `return!`.
    pub fn is_yield(&self) -> bool {
        accessor!("YieldExpr::is_yield");
        if token(&self.0, SyntaxKind::RARROW_TOK).is_some() {
            return true;
        }
        token(&self.0, SyntaxKind::YIELD_TOK)
            .or_else(|| token(&self.0, SyntaxKind::YIELD_BANG_TOK))
            .is_some_and(|t| t.text().starts_with("yield"))
    }

    /// The expression after the keyword or the `->` of an implicit yield.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("YieldExpr::inner");
        child(&self.0)
    }
}

impl DoBangExpr {
    /// The expression after `do!`.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("DoBangExpr::inner");
        child(&self.0)
    }
}

impl DoExpr {
    /// The expression after `do`.
    pub fn inner(&self) -> Option<Expr> {
        accessor!("DoExpr::inner");
        child(&self.0)
    }
}

impl LetOrUseExpr {
    /// The first binding and any further bindings introduced by `and` or
    /// `and!`, in order.
    pub fn bindings(&self) -> impl Iterator<Item = Binding> + '_ {
        accessor!("LetOrUseExpr::bindings");
        children(&self.0)
    }

    /// The expression evaluated with the bindings in scope.
    pub fn body(&self) -> Option<Expr> {
        accessor!("LetOrUseExpr::body");
        child(&self.0)
    }

    /// Whether the group starts with `use` or `use!`.
    pub fn is_use(&self) -> bool {
        accessor!("LetOrUseExpr::is_use");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::BINDER_TOK | SyntaxKind::LET_TOK))
            .is_some_and(|t| t.text().starts_with("use"))
    }

    /// Whether the group starts with `let rec`.
    pub fn is_rec(&self) -> bool {
        accessor!("LetOrUseExpr::is_rec");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::REC_TOK)
    }

    /// Whether the group starts with `let!` or `use!`.
    pub fn is_bang(&self) -> bool {
        accessor!("LetOrUseExpr::is_bang");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::BINDER_TOK)
    }

    /// The token that starts the group. Its text distinguishes `let`, `use`,
    /// `let!` and `use!`.
    pub fn keyword(&self) -> Option<SyntaxToken> {
        accessor!("LetOrUseExpr::keyword");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::BINDER_TOK | SyntaxKind::LET_TOK))
    }
}

impl LongIdentType {
    /// The name of the type, including any qualification.
    pub fn long_ident(&self) -> Option<LongIdent> {
        accessor!("LongIdentType::long_ident");
        child(&self.0)
    }
}

impl AnonType {
    /// The `_` token where F# infers the type.
    pub fn underscore(&self) -> Option<SyntaxToken> {
        accessor!("AnonType::underscore");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::UNDERSCORE_TOK)
    }
}

impl ParenType {
    /// The type between the parentheses.
    pub fn inner(&self) -> Option<Type> {
        accessor!("ParenType::inner");
        child(&self.0)
    }
}

impl FunType {
    /// The type before `->`.
    pub fn arg(&self) -> Option<Type> {
        accessor!("FunType::arg");
        children(&self.0).next()
    }

    /// The type after `->`. For `a -> b -> c` this is the function type
    /// `b -> c`.
    pub fn ret(&self) -> Option<Type> {
        accessor!("FunType::ret");
        children(&self.0).nth(1)
    }
}

impl TupleType {
    /// Whether the type uses the `struct (… * …)` form.
    pub fn is_struct(&self) -> bool {
        accessor!("TupleType::is_struct");
        token(&self.0, SyntaxKind::STRUCT_TOK).is_some()
    }

    /// Types and their `*` or `/` separators in source order, skipping
    /// whitespace and comments.
    pub fn segments(&self) -> Vec<TupleSegment> {
        accessor!("TupleType::segments");
        self.0
            .children_with_tokens()
            .filter_map(|el| match el {
                crate::syntax::NodeOrToken::Node(n) => Type::cast(n).map(TupleSegment::Type),
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::STAR_TOK => {
                    Some(TupleSegment::Star(t))
                }
                crate::syntax::NodeOrToken::Token(t) if t.kind() == SyntaxKind::SLASH_TOK => {
                    Some(TupleSegment::Slash(t))
                }
                crate::syntax::NodeOrToken::Token(_) => None,
            })
            .collect()
    }
}

impl AppType {
    /// Whether the argument comes before the type constructor, as in
    /// `int list`. Returns `false` for `list<int>`.
    pub fn is_postfix(&self) -> bool {
        accessor!("AppType::is_postfix");
        !self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::LESS_TOK)
    }

    /// The type constructor, such as `list` in both `int list` and `list<int>`.
    pub fn type_name(&self) -> Option<Type> {
        accessor!("AppType::type_name");
        let types: Vec<_> = children::<Type>(&self.0).collect();
        if self.is_postfix() {
            types.into_iter().next_back()
        } else {
            types.into_iter().next()
        }
    }

    /// The arguments in order. Both `int list` and `list<int>` have one
    /// argument, `int`.
    pub fn type_args(&self) -> Vec<Type> {
        accessor!("AppType::type_args");
        let types: Vec<_> = children::<Type>(&self.0).collect();
        if self.is_postfix() {
            let n = types.len();
            if n <= 1 {
                Vec::new()
            } else {
                types.into_iter().take(n - 1).collect()
            }
        } else {
            types.into_iter().skip(1).collect()
        }
    }
}

impl LongIdentAppType {
    /// The type before the dot, such as `Outer<int>` in
    /// `Outer<int>.Inner<string>`.
    pub fn root(&self) -> Option<Type> {
        accessor!("LongIdentAppType::root");
        children::<Type>(&self.0).next()
    }

    /// The path after the dot, such as `Inner` in `Outer<int>.Inner<string>`.
    pub fn path(&self) -> Option<LongIdent> {
        accessor!("LongIdentAppType::path");
        child(&self.0)
    }

    /// The arguments to the final path component, such as `string` in
    /// `Outer<int>.Inner<string>`.
    pub fn type_args(&self) -> Vec<Type> {
        accessor!("LongIdentAppType::type_args");
        children::<Type>(&self.0).skip(1).collect()
    }
}

impl StaticConstType {
    /// The literal supplied as a static type argument.
    pub fn literal(&self) -> Option<SyntaxToken> {
        accessor!("StaticConstType::literal");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| !t.kind().is_trivia())
    }
}

impl StaticConstExprType {
    /// The expression after `const`.
    pub fn expr(&self) -> Option<Expr> {
        accessor!("StaticConstExprType::expr");
        child(&self.0)
    }
}

impl StaticConstNamedType {
    /// The name before `=` as a type node, such as `N` in `N=42`.
    pub fn ident(&self) -> Option<Type> {
        accessor!("StaticConstNamedType::ident");
        children::<Type>(&self.0).next()
    }

    /// The value after `=` as a type node, such as `42` in `N=42`.
    pub fn value(&self) -> Option<Type> {
        accessor!("StaticConstNamedType::value");
        children::<Type>(&self.0).nth(1)
    }
}

impl ArrayType {
    /// The type before the array brackets.
    pub fn element_type(&self) -> Option<Type> {
        accessor!("ArrayType::element_type");
        child(&self.0)
    }

    /// The number of dimensions. For example, `int[]` has rank one and `int[,]`
    /// has rank two.
    pub fn rank(&self) -> usize {
        accessor!("ArrayType::rank");
        1 + self
            .0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| t.kind() == SyntaxKind::COMMA_TOK)
            .count()
    }
}

impl HashConstraintType {
    /// The type after `#` or `_ :>`. For example, both `#IDisposable` and
    /// `_ :> IDisposable` give you `IDisposable`.
    pub fn inner(&self) -> Option<Type> {
        accessor!("HashConstraintType::inner");
        child(&self.0)
    }
}

impl WithNullType {
    /// The type before `| null`.
    pub fn inner(&self) -> Option<Type> {
        accessor!("WithNullType::inner");
        child(&self.0)
    }

    /// The `|` token that introduces `null`.
    pub fn bar_token(&self) -> Option<SyntaxToken> {
        accessor!("WithNullType::bar_token");
        token(&self.0, SyntaxKind::BAR_TOK)
    }
}

impl SignatureParameterType {
    /// Attribute lists on the parameter.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeList> + '_ {
        accessor!("SignatureParameterType::attributes");
        children(&self.0)
    }

    /// Whether a `?` marks this parameter as optional.
    pub fn is_optional(&self) -> bool {
        accessor!("SignatureParameterType::is_optional");
        token(&self.0, SyntaxKind::QMARK_TOK).is_some()
    }

    /// The parameter's name, when written.
    pub fn name(&self) -> Option<SyntaxToken> {
        accessor!("SignatureParameterType::name");
        token(&self.0, SyntaxKind::IDENT_TOK)
    }

    /// The parameter's type, without its name, attributes or optional marker.
    pub fn value_type(&self) -> Option<Type> {
        accessor!("SignatureParameterType::value_type");
        child(&self.0)
    }
}

impl ConstrainedType {
    /// The type that the constraints apply to.
    pub fn base(&self) -> Option<Type> {
        accessor!("ConstrainedType::base");
        child(&self.0)
    }

    /// The trailing `when` clause, if present. For the `:>` shorthand use
    /// [`Self::subtype`].
    pub fn constraints(&self) -> Option<TyparConstraints> {
        accessor!("ConstrainedType::constraints");
        child(&self.0)
    }

    /// The required supertype `T` in the shorthand `'a :> T`. For a `when`
    /// clause use [`Self::constraints`].
    pub fn subtype(&self) -> Option<Type> {
        accessor!("ConstrainedType::subtype");
        children::<Type>(&self.0).nth(1)
    }
}

impl IntersectionType {
    /// The leading type parameter, such as `'T` in `'T & #IDisposable`. There is none in
    /// `#A & #B`, where both operands are flexible types.
    pub fn typar(&self) -> Option<VarType> {
        accessor!("IntersectionType::typar");
        match children::<Type>(&self.0).next() {
            Some(Type::Var(v)) => Some(v),
            _ => None,
        }
    }

    /// The types in the intersection, excluding a leading type parameter.
    /// For example, `#A & #B` gives you both types and `'T & #IDisposable`
    /// gives you just `#IDisposable`.
    pub fn types(&self) -> impl Iterator<Item = Type> + '_ {
        accessor!("IntersectionType::types");
        let skip = usize::from(matches!(
            children::<Type>(&self.0).next(),
            Some(Type::Var(_))
        ));
        children::<Type>(&self.0).skip(skip)
    }
}

impl MeasurePowerType {
    /// The unit before the exponent, such as `m` in `float<m^2>`.
    pub fn base(&self) -> Option<Type> {
        accessor!("MeasurePowerType::base");
        child(&self.0)
    }

    /// Whether the operator itself is `^-`. For example, this is `true` for `m^-2`, and the
    /// exponent is `2`.
    pub fn is_negated(&self) -> bool {
        accessor!("MeasurePowerType::is_negated");
        token(&self.0, SyntaxKind::MEASURE_POWER_OP_TOK).is_some_and(|t| t.text() == "^-")
    }

    /// The exponent following `^` or `^-`. Check [`Self::is_negated`] for a
    /// minus sign in the operator.
    pub fn exponent(&self) -> Option<RationalConst> {
        accessor!("MeasurePowerType::exponent");
        child(&self.0)
    }
}

impl RationalConstInteger {
    /// The integer token, including any sign written as part of it, such as
    /// `-1` in `m^(-1)`.
    pub fn value_token(&self) -> Option<SyntaxToken> {
        accessor!("RationalConstInteger::value_token");
        token(&self.0, SyntaxKind::INT32_LIT)
    }
}

impl RationalConstRational {
    /// The integer before `/`.
    pub fn numerator(&self) -> Option<SyntaxToken> {
        accessor!("RationalConstRational::numerator");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::INT32_LIT)
    }

    /// The integer after `/`.
    pub fn denominator(&self) -> Option<SyntaxToken> {
        accessor!("RationalConstRational::denominator");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| t.kind() == SyntaxKind::INT32_LIT)
            .nth(1)
    }
}

impl RationalConstNegate {
    /// The exponent following the minus sign.
    pub fn inner(&self) -> Option<RationalConst> {
        accessor!("RationalConstNegate::inner");
        child(&self.0)
    }
}

impl RationalConstParen {
    /// The exponent inside the parentheses.
    pub fn inner(&self) -> Option<RationalConst> {
        accessor!("RationalConstParen::inner");
        child(&self.0)
    }
}

impl AnonRecdType {
    /// Whether this is a struct record type, as in `struct {| X: int |}`.
    pub fn is_struct(&self) -> bool {
        accessor!("AnonRecdType::is_struct");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::STRUCT_TOK)
    }

    /// The fields in source order.
    pub fn fields(&self) -> impl Iterator<Item = AnonRecdTypeField> + '_ {
        accessor!("AnonRecdType::fields");
        children(&self.0)
    }
}

impl AnonRecdTypeField {
    /// The field name before the colon.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("AnonRecdTypeField::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// The field type after the colon.
    pub fn ty(&self) -> Option<Type> {
        accessor!("AnonRecdTypeField::ty");
        child(&self.0)
    }
}

impl VarType {
    /// The name without the leading apostrophe or caret, as in `a` in `'a`.
    pub fn ident(&self) -> Option<SyntaxToken> {
        accessor!("VarType::ident");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
    }

    /// Whether this is a statically resolved parameter (`^T`). Returns `false`
    /// for `'T`.
    pub fn is_head_type(&self) -> bool {
        accessor!("VarType::is_head_type");
        self.0
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::QUOTE_TOK | SyntaxKind::HAT_TOK))
            .map(|t| t.kind() == SyntaxKind::HAT_TOK)
            .expect("VAR_TYPE must contain a QUOTE_TOK or HAT_TOK")
    }
}
