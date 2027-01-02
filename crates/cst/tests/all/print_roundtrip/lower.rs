//! Reading a normalised AST back as a `borzoi_print` tree.
//!
//! This is the oracle's inverse of the printer: what the printed text parses to
//! (in the currency FCS and our parser are compared in) must lower to the tree
//! that was printed. It is also how the corpus sweep gets realistic trees to
//! print, by lowering each corpus file and dropping the declarations that use
//! something the tree does not model.
//!
//! Parentheses are dropped everywhere but eight places: the tree has none, and
//! the printer adds its own. One exception is an argument, where F#'s checker
//! reads them: `f (a, b)` and `f (x = c)` apply `f` to an argument list, and
//! `f ((a, b))` to one tuple ([`application`]). Another is an application's
//! head, which the checker also reads them round: `(f a) b` is declined, as
//! the printer writes that head bare ([`written_bare`]). Declined for the same
//! reason are a lambda's body that is a function, `fun x -> (fun y -> y)`
//! ([`lambda`]), an annotated name, `((x) : t)` ([`annotated`]), a copied
//! record's name, `{ (t) with … }` ([`copied`]), and a lambda a `let` binds,
//! `let x = (fun y -> y)` ([`bound`]). The seventh is a unit parameter: `let f
//! () = …` has no parameter and `let f (()) = …` has one ([`param`]). The
//! eighth is a member's argument that is an alias, declined as `p as (x)`
//! ([`argument`]).

use borzoi_print::names::{
    EntityName, EntityPath, EntityRef, ExceptionName, Ident, IdentError, InfixOperator, LongIdent,
    Operator, PrefixOperator, TyparName, UnionCaseName, ValueName, ValueRef, VarName,
    is_active_pattern_spelling,
};
use borzoi_print::tree::{
    AbstractSlot, Access, Accessors, AliasPat, AndBang, Args, ArrayRank, AsAlias, Attribute,
    Binding, BindingHead, Comp, CompClause, CompItem, Const, ConstructorArgs, Context, DeclRefusal,
    ExceptionDefn, Expr, ExprArg, FileContents, Float32, Float64, ForDirection, ForSource, Getter,
    GetterIndex, ImplFile, InstanceMember, InterfaceImpl, LetBang, LetBindings, LinearPat,
    ListBody, ListComp, LocalBindings, MatchClause, Member, MemberBody, MemberDefn, MemberParams,
    ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, NamedArg, NamedArgs, NamedModule,
    NamedType, Namespace, NamespaceName, NestedModule, NoWarn, ParamGroup, ParamLabel, Params, Pat,
    PatRefusal, Range, RecDecls, RecordField, Sections, SelfId, Setter, SetterParams,
    SlotAccessors, SlotIndex, SlotParam, SlotParams, SlotSignature, Stmt, StmtExpr, Type,
    TypeAppHead, TypeDefn, TypeExtension, TypeMember, TypeRepr, UnionCase, UnionField, UseBang,
    UseBinding, UseName,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{Gate, Version};

use crate::common::normalised_ast::{
    GLOBAL_KEYWORD, NamedKind, NormalisedAccess, NormalisedAccessor, NormalisedArgPats,
    NormalisedAttribute, NormalisedBinding, NormalisedConst, NormalisedDecl, NormalisedExpr,
    NormalisedLeadingKeyword, NormalisedMatchClause, NormalisedMember, NormalisedModule,
    NormalisedModuleKind, NormalisedOpenTarget, NormalisedPat, NormalisedPropKind,
    NormalisedRecordDeclItem, NormalisedRecordItem, NormalisedRoot, NormalisedTupleSegment,
    NormalisedTypar, NormalisedType, NormalisedTypeDefn, NormalisedTypeDefnKind,
    NormalisedTypeRepr, NormalisedUnionCase, NormalisedUnionCaseKind, fun_body_scaffold,
};

/// Why something has no tree: the construct the tree does not model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decline(pub &'static str);

type L<T> = Result<T, Decline>;

fn decline<T>(what: &'static str) -> L<T> {
    Err(Decline(what))
}

/// What the tree refuses of a pattern after `as` ([`AliasPat::new`]).
pub const ALIAS_REFUSED: Decline = Decline("pat: an alias the tree refuses");

/// What the tree refuses of a pattern site that binds a name twice (FS0038).
pub const BOUND_TWICE: Decline = Decline("a pattern binding a name twice");

/// What the tree refuses of a pattern site holding an or-pattern whose sides
/// bind different names (FS0018), and no name twice.
pub const SIDES_BIND_DIFFERENTLY: Decline =
    Decline("an or-pattern whose sides bind different names");

/// What the tree refuses of a constructor pattern with an argument before
/// its last that F# does not read as an expression (FS0723).
pub const NOT_AN_EXPRESSION: Decline =
    Decline("pat: an argument before the last that is no expression");

/// What the lowering refuses of a prefix operator's application whose
/// operator is no [`PrefixOperator`]: `?+p`, as the tree's operator names
/// hold no `?` (#1562), and an operator F# refuses before an operand (`~-p`,
/// FS1208).
pub const PREFIX_OPERATOR: Decline = Decline("expr: a prefix operator the tree cannot name");

/// The decline for the tree's refusal of a pattern site.
pub fn pat_refused(why: PatRefusal) -> Decline {
    match why {
        PatRefusal::BoundTwice => BOUND_TWICE,
        PatRefusal::SidesBindDifferently => SIDES_BIND_DIFFERENTLY,
    }
}

/// What the tree refuses of a pattern binding that may bind several values
/// marked by an attribute that may be `CompiledName` (FS0755).
pub const RENAMES_SEVERAL_VALUES: Decline =
    Decline("let: an attribute that may be CompiledName on a pattern of several values");

/// What the tree refuses of a value that may claim a name another value of
/// its list claims ([`DeclRefusal::MayDuplicateValue`]).
pub const MAY_DUPLICATE_VALUE: Decline = Decline("module: a value that may claim another's name");

/// What the tree refuses of a `_` binding whose attribute may name another
/// value of its list ([`DeclRefusal::WildcardMayClaimValue`]).
pub const WILDCARD_MAY_CLAIM_VALUE: Decline =
    Decline("module: a `_` binding whose attribute may name another value");

fn linear<V: Version>(p: &NormalisedPat) -> L<LinearPat<V>> {
    LinearPat::new(pat(p)?).map_err(|(why, _)| pat_refused(why))
}

/// What the tree has no form for: a unit pattern in parentheses of its own
/// as a parameter, `let f (()) = …` or `fun (()) -> …`. F# matches it against
/// a parameter it generates, where the tree's unit parameter is `()`, which
/// F# reads as no parameter.
pub const UNIT_PARAMETER_IN_PARENTHESES: Decline = Decline("pat: a unit parameter in parentheses");

/// A parameter of a function or of a lambda: its pattern, but that a unit in
/// parentheses of its own, `(())` or deeper, is declined. The pattern `()`
/// is itself the unit constant in one pair.
fn param<V: Version>(p: &NormalisedPat) -> L<Pat<V>> {
    let mut inner = p;
    let mut pairs = 0usize;
    while let NormalisedPat::Paren(next) = inner {
        inner = next;
        pairs += 1;
    }
    if pairs > 1 && matches!(inner, NormalisedPat::Const(NormalisedConst::Unit)) {
        return Err(UNIT_PARAMETER_IN_PARENTHESES);
    }
    pat(p)
}

fn params<V: Version>(ps: Vec1<Pat<V>>) -> L<Params<V>> {
    Params::new(ps).map_err(|(why, _)| pat_refused(why))
}

/// What lowering a file kept and dropped.
#[derive(Debug, Default)]
pub struct Tally {
    /// Declarations lowered, nested modules' own declarations counted instead
    /// of the module.
    pub kept: usize,
    /// Why each dropped declaration was dropped.
    pub dropped: Vec<Decline>,
    /// What became of each declaration, in the order of the text: a list for
    /// each module or namespace section of the file.
    pub fates: Vec<Vec<Fate>>,
}

/// What lowering made of a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    Dropped,
    Kept,
    /// A nested module that was kept, with what became of its own declarations.
    KeptModule(Vec<Fate>),
}

/// `root` as a tree, dropping every declaration that does not lower. `nowarn` is the warnings that
/// the file turns off ([`super::nowarn`]), which `root` doesn't say. If the tree can't hold the
/// file's directives, that counts as one more thing dropped.
pub fn lower_file_lossy<V: Version>(
    root: &NormalisedRoot,
    nowarn: L<NoWarn>,
) -> L<(ImplFile<V>, Tally)> {
    let mut tally = Tally::default();
    let contents = file(root, &mut tally)?;
    let nowarn = nowarn.unwrap_or_else(|why| {
        tally.dropped.push(why);
        NoWarn::none()
    });
    Ok((ImplFile { nowarn, contents }, tally))
}

/// `root`, a file with no `#nowarn`, as a tree, or why some part of it has none.
pub fn lower_file_strict<V: Version>(root: &NormalisedRoot) -> L<ImplFile<V>> {
    let directives = match root {
        NormalisedRoot::Impl(file) => &file.warn_directives,
        NormalisedRoot::Sig(file) => &file.warn_directives,
    };
    match directives.as_slice() {
        [] => lower_file_strict_with(root, Ok(NoWarn::none())),
        _ => decline("file: a directive about warnings"),
    }
}

/// `root` as a tree, or why some part of it has none. `nowarn` is as in [`lower_file_lossy`].
pub fn lower_file_strict_with<V: Version>(
    root: &NormalisedRoot,
    nowarn: L<NoWarn>,
) -> L<ImplFile<V>> {
    let (file, tally) = lower_file_lossy(root, nowarn)?;
    match tally.dropped.first() {
        Some(&d) => Err(d),
        None => Ok(file),
    }
}

/// The pattern of `let (p) = …`, `root`'s one declaration, lowered alone,
/// with no check of the names it binds: how the tree reads `p` wherever it
/// sits.
pub fn lone_binding_pattern<V: Version>(root: &NormalisedRoot) -> L<Pat<V>> {
    let NormalisedRoot::Impl(f) = root else {
        return decline("signature file");
    };
    let [NormalisedModule { decls, .. }] = f.modules.as_slice() else {
        return decline("file shape");
    };
    let [NormalisedDecl::Let { bindings, .. }] = decls.as_slice() else {
        return decline("not one let");
    };
    let [b] = bindings.as_slice() else {
        return decline("not one binding");
    };
    pat(&b.pat)
}

/// The parameters of `let g = fun p1 … -> …`, `root`'s one declaration,
/// lowered alone, with no check of the names they bind: how the tree reads
/// them wherever they sit.
pub fn lambda_params<V: Version>(root: &NormalisedRoot) -> L<Vec<Pat<V>>> {
    let NormalisedRoot::Impl(f) = root else {
        return decline("signature file");
    };
    let [NormalisedModule { decls, .. }] = f.modules.as_slice() else {
        return decline("file shape");
    };
    let [NormalisedDecl::Let { bindings, .. }] = decls.as_slice() else {
        return decline("not one let");
    };
    let [b] = bindings.as_slice() else {
        return decline("not one binding");
    };
    let NormalisedExpr::Lambda { args, .. } = &b.expr else {
        return decline("not a lambda");
    };
    args.iter().map(pat).collect()
}

fn file<V: Version>(root: &NormalisedRoot, tally: &mut Tally) -> L<FileContents<V>> {
    let NormalisedRoot::Impl(f) = root else {
        return decline("signature file");
    };
    if !f.hash_directives.is_empty() {
        return decline("a hash directive before the first namespace");
    }
    match f.modules.as_slice() {
        [
            NormalisedModule {
                kind: NormalisedModuleKind::Anon,
                is_rec: false,
                attributes,
                access: None,
                decls,
            },
        ] if attributes.is_empty() => {
            let (decls, fates) = decls_lossy(decls, tally, false);
            tally.fates.push(fates);
            Ok(FileContents::AnonModule(decls))
        }
        [
            NormalisedModule {
                kind:
                    NormalisedModuleKind::Named {
                        long_id,
                        kind: NamedKind::Module,
                    },
                is_rec,
                attributes,
                access,
                decls,
            },
        ] => {
            let (decls, fates) = decls_lossy(decls, tally, *is_rec);
            tally.fates.push(fates);
            Ok(FileContents::NamedModule(NamedModule {
                doc: None,
                attributes: attributes_of(attributes)?,
                access: access.map(lower_access),
                name: entity_path(long_id)?,
                body: module_body(*is_rec, decls)?,
            }))
        }
        modules => {
            let mut namespaces = Vec::new();
            for m in modules {
                let NormalisedModuleKind::Named { long_id, kind } = &m.kind else {
                    return decline("file shape");
                };
                if !m.attributes.is_empty() || m.access.is_some() {
                    return decline("namespace attributes or access");
                }
                let name = match kind {
                    NamedKind::Namespace => NamespaceName::Named(entity_path(long_id)?),
                    NamedKind::GlobalNamespace => NamespaceName::Global,
                    NamedKind::Module => return decline("file shape"),
                };
                // A namespace holds no value (FS0201): each `let` or
                // expression in one, but a bare `()` or `do ()`, is dropped
                // on its own, judged as written, before lowering strips its
                // parentheses.
                let (taken, values): (Vec<&NormalisedDecl>, Vec<&NormalisedDecl>) =
                    m.decls.iter().partition(|d| namespace_takes(d));
                tally
                    .dropped
                    .extend(values.iter().map(|_| Decline("namespace: a value")));
                let (decls, fates) = decls_lossy(taken, tally, m.is_rec);
                let mut fates = fates.into_iter();
                let fates = m.decls.iter().map(|d| match namespace_takes(d) {
                    true => fates.next().expect("a fate for each declaration"),
                    false => Fate::Dropped,
                });
                tally.fates.push(fates.collect());
                namespaces
                    .push(Namespace::new(name, module_body(m.is_rec, decls)?).map_err(refused)?);
            }
            let sections = Vec1::from_vec(namespaces).ok_or(Decline("file shape"))?;
            Sections::new(sections)
                .map(FileContents::Namespaces)
                .map_err(refused)
        }
    }
}

/// `decls` as a module's declarations, dropping each that does not lower,
/// with what became of each; `in_rec` if the module is recursive, itself or
/// in a recursive group.
///
/// Every declaration that lowers is tried first as one list, as F#'s
/// checker judges a list whole: a prefix the list refuses may belong to a
/// list it takes. Only a list that is refused whole is built a declaration
/// at a time, each the list so far refuses dropped.
fn decls_lossy<'a, V: Version>(
    decls: impl IntoIterator<Item = &'a NormalisedDecl>,
    tally: &mut Tally,
    in_rec: bool,
) -> (ModuleDecls<V>, Vec<Fate>) {
    let mut fates = Vec::new();
    let lowered: Vec<_> = decls.into_iter().map(|d| lower_one(d, in_rec)).collect();
    // In a recursive group, the rank of the last declaration kept: opens
    // first, then module abbreviations, then the rest.
    let rank_after = |d: &ModuleDecl<V>, rank: u8| {
        if in_rec {
            rec_rank_after(d, rank)
        } else {
            Ok(rank)
        }
    };
    let all: Vec<ModuleDecl<V>> = lowered
        .iter()
        .filter_map(|(d, _)| d.as_ref().ok().cloned())
        .collect();
    let whole = Some(all)
        .filter(|all| {
            all.iter()
                .try_fold(0, |rank, d| rank_after(d, rank))
                .is_ok()
        })
        .and_then(|all| ModuleDecls::new(all).ok());
    if let Some(list) = whole {
        for (d, inner) in lowered {
            match d {
                Ok(_) => fates.push(keep(tally, inner)),
                Err(why) => fates.push(lose(tally, why, inner)),
            }
        }
        return (list, fates);
    }
    let mut out = ModuleDecls::default();
    let mut rank = 0;
    for (d, inner) in lowered {
        let kept = d.and_then(|d| {
            let after = rank_after(&d, rank)?;
            out.push(d).map_err(|(why, _)| refused(why))?;
            Ok(after)
        });
        match kept {
            Ok(after) => {
                fates.push(keep(tally, inner));
                rank = after;
            }
            Err(d) => fates.push(lose(tally, d, inner)),
        }
    }
    (out, fates)
}

/// The tally of a nested module's own declarations, and what became of each.
type Inner = (Tally, Vec<Fate>);

/// `d` lowered on its own, with, for a nested module, the tally of its own
/// declarations and what became of each.
fn lower_one<V: Version>(d: &NormalisedDecl, in_rec: bool) -> (L<ModuleDecl<V>>, Option<Inner>) {
    let NormalisedDecl::NestedModule {
        long_id,
        is_rec,
        attributes,
        access,
        decls,
    } = d
    else {
        return (decl(d, in_rec), None);
    };
    let mut inner = Tally::default();
    let (body, fates) = decls_lossy(decls, &mut inner, in_rec || *is_rec);
    let module = (|| {
        let [name] = long_id.as_slice() else {
            return decline("dotted nested module name");
        };
        Ok(ModuleDecl::NestedModule(NestedModule {
            doc: None,
            attributes: attributes_of(attributes)?,
            access: access.map(lower_access),
            name: entity_name(name)?,
            body: module_body(*is_rec, body)?,
        }))
    })();
    (module, Some((inner, fates)))
}

/// Count a kept declaration: a nested module's own declarations in its
/// place.
fn keep(tally: &mut Tally, inner: Option<Inner>) -> Fate {
    match inner {
        Some((inner, fates)) => {
            tally.kept += inner.kept;
            tally.dropped.extend(inner.dropped);
            Fate::KeptModule(fates)
        }
        None => {
            tally.kept += 1;
            Fate::Kept
        }
    }
}

/// Count a dropped declaration, for `why`. A nested module loses each
/// declaration it would have kept, and is one loss if it had none to keep
/// or drop.
fn lose(tally: &mut Tally, why: Decline, inner: Option<Inner>) -> Fate {
    match inner {
        Some((inner, _)) => {
            let lost = if inner.kept == 0 && inner.dropped.is_empty() {
                1
            } else {
                inner.kept
            };
            tally.dropped.extend(std::iter::repeat_n(why, lost));
            tally.dropped.extend(inner.dropped);
        }
        None => tally.dropped.push(why),
    }
    Fate::Dropped
}

/// Whether a namespace takes `d` as written: anything but a `let` or an
/// expression, and of expressions only a bare `()` or `do ()` (FS0201).
fn namespace_takes(d: &NormalisedDecl) -> bool {
    use NormalisedExpr as E;
    let unit = |e: &E| matches!(e, E::Const(NormalisedConst::Unit));
    match d {
        NormalisedDecl::Let { .. } => false,
        NormalisedDecl::Expr(e) => unit(e) || matches!(e, E::Do(inner) if unit(inner)),
        _ => true,
    }
}

/// The rank a recursive group reaches after `d`, or why the group refuses
/// it: an open or module abbreviation after a declaration of a later rank
/// (FS3200, FS3201), or a mutable or pattern `let` (FS0874, FS3521). Each
/// such declaration is dropped alone, so its module's others are kept.
fn rec_rank_after<V: Version>(d: &ModuleDecl<V>, rank: u8) -> L<u8> {
    let this = match d {
        ModuleDecl::Open(_) => 0,
        ModuleDecl::ModuleAbbrev { .. } => 1,
        _ => 2,
    };
    if this < rank {
        return decline("module rec: an open or abbreviation after a declaration");
    }
    if let ModuleDecl::Let(group) = d {
        let refused = group.bindings().as_slice().iter().any(|b| match b.head() {
            BindingHead::Name { is_mutable, .. } => *is_mutable,
            BindingHead::Function { .. } => false,
            BindingHead::Pattern(p) => !matches!(p.pat(), Pat::Wildcard),
        });
        if refused {
            return decline("module rec: a mutable or pattern let");
        }
    }
    Ok(this)
}

/// A declaration, `in_rec` if it sits in a recursive module.
fn decl<V: Version>(d: &NormalisedDecl, in_rec: bool) -> L<ModuleDecl<V>> {
    match d {
        NormalisedDecl::Expr(e) => Ok(ModuleDecl::Expr(expr(e)?)),
        NormalisedDecl::Let { is_rec, bindings } => {
            let group = let_bindings(*is_rec, in_rec, bindings)?;
            ModuleBindings::new(group)
                .map(ModuleDecl::Let)
                .map_err(|_| Decline("let: a group F# refuses in a module"))
        }
        NormalisedDecl::Open {
            target: NormalisedOpenTarget::ModuleOrNamespace(path),
        } => Ok(ModuleDecl::Open(entity_ref(path)?)),
        NormalisedDecl::Open {
            target: NormalisedOpenTarget::Type(_),
        } => decline("open type"),
        NormalisedDecl::NestedModule { .. } => unreachable!("handled by decls_lossy"),
        NormalisedDecl::ModuleAbbrev {
            ident: name,
            long_id,
        } => Ok(ModuleDecl::ModuleAbbrev {
            name: ident(name)?,
            target: entity_ref(long_id)?,
        }),
        NormalisedDecl::Types(defns) => match defns.as_slice() {
            [d] if is_extension(d) => type_extension(d).map(ModuleDecl::Extension),
            defns if defns.iter().any(is_extension) => decline("type extension: in a group"),
            _ => Ok(ModuleDecl::Types(vec1(defns, type_defn)?)),
        },
        NormalisedDecl::Exception(exn) => {
            if !exn.attributes.is_empty()
                || exn.access.is_some()
                || exn.abbrev.is_some()
                || !exn.members.is_empty()
            {
                return decline("exception attributes, access, abbreviation or members");
            }
            let (name, fields) = case_parts(&exn.case)?;
            let name =
                ExceptionName::new(name).map_err(|_| Decline("name: refused for an exception"))?;
            ExceptionDefn::new(name, fields)
                .map(ModuleDecl::Exception)
                .map_err(refused)
        }
        NormalisedDecl::Attributes(_) => decline("standalone attributes"),
        NormalisedDecl::HashDirective { .. } => decline("hash directive"),
    }
}

/// Whether `d` is `type T with …`.
fn is_extension(d: &NormalisedTypeDefn) -> bool {
    matches!(
        d.repr,
        NormalisedTypeRepr::ObjectModel {
            kind: NormalisedTypeDefnKind::Augmentation,
            ..
        }
    )
}

fn type_extension<V: Version>(d: &NormalisedTypeDefn) -> L<TypeExtension<V>> {
    // Every field by name, so that one the normalised AST gains is one this
    // must read or decline.
    let NormalisedTypeDefn {
        attributes,
        access,
        long_id,
        head_type,
        typars,
        typar_form: _,
        constraints,
        implicit_ctor,
        repr: _,
        members,
    } = d;
    if head_type.is_some() {
        return decline("type extension of a tuple type");
    }
    // F# takes an access and reads nothing off it, and refuses attributes
    // (FS3246).
    if access.is_some() {
        return decline("type extension: access");
    }
    if !attributes.is_empty() {
        return decline("type extension: attributes");
    }
    if !constraints.is_empty() {
        return decline("type parameter constraints");
    }
    if let Some(ctor) = implicit_ctor {
        return Err(member_kind(ctor));
    }
    let members = members.iter().map(member).collect::<L<Vec<_>>>()?;
    TypeExtension::new(
        entity_ref(long_id)?,
        typars.iter().map(typar_decl).collect::<L<_>>()?,
        Vec1::from_vec(members).ok_or(Decline("type extension: no members"))?,
    )
    .map_err(refused)
}

fn type_defn<V: Version>(d: &NormalisedTypeDefn) -> L<TypeDefn<V>> {
    if d.head_type.is_some() {
        return decline("type definition named by a type");
    }
    if !d.constraints.is_empty() {
        return decline("type parameter constraints");
    }
    if let Some(ctor) = &d.implicit_ctor {
        return Err(member_kind(ctor));
    }
    let members = match (&d.repr, d.members.first()) {
        (NormalisedTypeRepr::Record { .. } | NormalisedTypeRepr::Union { .. }, _) => {
            d.members.iter().map(type_member).collect::<L<Vec<_>>>()?
        }
        (_, Some(first)) => return Err(member_kind(first)),
        (_, None) => Vec::new(),
    };
    let [name] = d.long_id.as_slice() else {
        return decline("dotted type name");
    };
    let repr = match &d.repr {
        NormalisedTypeRepr::Abbrev(t) => TypeRepr::Abbrev(ty(t)?),
        NormalisedTypeRepr::Record {
            access: None,
            fields,
        } => TypeRepr::Record {
            fields: vec1(fields, record_field)?,
            members,
        },
        NormalisedTypeRepr::Union {
            access: None,
            cases,
        } => TypeRepr::Union {
            cases: vec1(cases, union_case)?,
            members,
        },
        NormalisedTypeRepr::Record { .. } | NormalisedTypeRepr::Union { .. } => {
            return decline("representation access");
        }
        NormalisedTypeRepr::None => return decline("type without representation"),
        NormalisedTypeRepr::Enum(_) => return decline("enum type"),
        NormalisedTypeRepr::ObjectModel { kind, members } => {
            if let Some(why) = object_model(*kind, members) {
                return Err(why);
            }
            TypeRepr::Slots(vec1(members, abstract_slot)?)
        }
        NormalisedTypeRepr::Delegate(_) => return decline("delegate type"),
    };
    TypeDefn::new(
        attributes_of(&d.attributes)?,
        d.access.map(lower_access),
        entity_name(name)?,
        d.typars.iter().map(typar_decl).collect::<L<_>>()?,
        repr,
    )
    .map_err(refused)
}

fn record_field<V: Version>(f: &NormalisedRecordDeclItem) -> L<RecordField<V>> {
    let NormalisedRecordDeclItem::Field(f) = f else {
        return decline("record spread in a definition");
    };
    // No text parses to a record field with either of these.
    if f.access.is_some() {
        return decline("record field access");
    }
    if f.is_static {
        return decline("static record field");
    }
    let Some(name) = &f.name else {
        return decline("unnamed record field");
    };
    Ok(RecordField {
        doc: None,
        attributes: attributes_of(&f.attributes)?,
        is_mutable: f.is_mutable,
        name: ident(name)?,
        ty: ty(&f.ty)?,
    })
}

/// What a record or a union holds after its fields or cases.
fn type_member<V: Version>(m: &NormalisedMember) -> L<TypeMember<V>> {
    let NormalisedMember::Interface {
        interface_type,
        members,
    } = m
    else {
        return member(m).map(TypeMember::Member);
    };
    // F# checks `interface I with`, of no members, against the slots of `I`, and
    // reads it beside the type's other implementations; `interface I` it does
    // neither with.
    if members.as_ref().is_some_and(Vec::is_empty) {
        return decline("interface implementation: `with` and no members");
    }
    interface_impl(interface_type, members.iter().flatten()).map(TypeMember::Interface)
}

/// `of` implemented by `members`.
fn interface_impl<'a, V: Version>(
    of: &NormalisedType,
    members: impl Iterator<Item = &'a NormalisedMember>,
) -> L<InterfaceImpl<V>> {
    Ok(InterfaceImpl {
        interface: named_type(of)?.ok_or(Decline("interface implementation: of no named type"))?,
        members: members
            .map(|m| match member(m)? {
                Member::Instance(member) => Ok(member),
                Member::Static(_) => decline("interface implementation: static member"),
            })
            .collect::<L<_>>()?,
    })
}

/// `t`, if it is a name, applied to types or not.
fn named_type(t: &NormalisedType) -> L<Option<NamedType>> {
    Ok(match ty(t)? {
        Type::Name(name) => Some(NamedType {
            name,
            args: Vec::new(),
        }),
        Type::App { head, args } => Some(NamedType {
            name: head,
            args: args.into_vec(),
        }),
        _ => None,
    })
}

/// A member of a type or an extension.
fn member<V: Version>(m: &NormalisedMember) -> L<Member<V>> {
    use NormalisedLeadingKeyword as K;
    let (is_static, (path, member)) = match m {
        NormalisedMember::Member(b) => {
            let is_static = match b.leading_keyword {
                K::StaticMember => true,
                K::Member => false,
                _ => return Err(member_kind(m)),
            };
            (is_static, member_defn(b)?)
        }
        NormalisedMember::GetSetMember {
            name,
            is_static,
            is_setter_first,
            leading_keyword,
            get,
            set,
        } => {
            if !matches!(leading_keyword, K::Member | K::StaticMember) {
                return Err(member_kind(m));
            }
            // The printer writes the getter first, and F# infers types in the order of the text.
            if *is_setter_first {
                return decline("member: a setter before the getter");
            }
            (*is_static, property(name, get.as_deref(), set.as_deref())?)
        }
        _ => return Err(member_kind(m)),
    };
    match path {
        [] if is_static => Ok(Member::Static(member)),
        [name] if !is_static => Ok(Member::Instance(InstanceMember {
            self_id: self_id(name)?,
            member,
        })),
        _ => decline("member: dotted name"),
    }
}

/// `this` in `member this.M`.
fn self_id<V: Version>(name: &str) -> L<SelfId<V>> {
    if name == "_" {
        return V::SingleUnderscorePattern::WITNESS
            .map(SelfId::Underscore)
            .ok_or(Decline("member: `_.` before its version"));
    }
    if name == GLOBAL_KEYWORD {
        return decline("member: the keyword `global` as a self identifier");
    }
    ident(name).map(SelfId::Name)
}

/// A member but for its leading keyword, and what its name has before it.
fn member_defn<V: Version>(b: &NormalisedBinding) -> L<(&[String], MemberDefn<V>)> {
    // Every field by name, so that one the normalised AST gains is one this
    // must read or decline.
    let NormalisedBinding {
        leading_keyword: _,
        is_mutable,
        is_inline,
        attributes,
        access,
        self_id,
        pat: head,
        return_type,
        extern_return_attributes: _,
        expr: body,
    } = b;
    if *is_inline {
        return decline("member: inline");
    }
    if access.is_some() {
        return decline("member: access");
    }
    // No text parses to a member with either of these: `self_id` is a
    // constructor's, `new () as this`.
    if *is_mutable || self_id.is_some() {
        return decline("member: mutable or a constructor's self identifier");
    }
    let (path, args) = match head {
        NormalisedPat::Named(name) => (std::slice::from_ref(name), [].as_slice()),
        NormalisedPat::LongIdent {
            head,
            typars,
            args: NormalisedArgPats::Pats(args),
        } => {
            if typars.is_some() {
                return decline("member: type parameters");
            }
            (head.as_slice(), args.as_slice())
        }
        _ => return decline("member: named arguments or no name"),
    };
    let (name, before) = member_name(path)?;
    let groups = args.iter().map(param_group).collect::<L<Vec<_>>>()?;
    let (return_type, expr) = member_result(return_type.as_ref(), body)?;
    let member = MemberDefn {
        doc: None,
        attributes: attributes_of(attributes)?,
        name,
        body: MemberBody::Expr {
            params: MemberParams::new(groups).map_err(|(why, _)| pat_refused(why))?,
            return_type,
            expr,
        },
    };
    Ok((before, member))
}

/// The name of a member, and what its path has before that.
fn member_name(path: &[String]) -> L<(Ident, &[String])> {
    let (name, before) = path.split_last().ok_or(Decline("name: empty path"))?;
    // A quoted name an operator is spelled as, ``` ``?`` ```, counts with the
    // operator: the normalised AST holds both alike.
    let name = Ident::new(name).map_err(|why| match why {
        IdentError::OperatorLike => Decline("member: named by an operator"),
        _ => NOT_AN_IDENTIFIER,
    })?;
    Ok((name, before))
}

/// The return type and the body of a member or an accessor.
fn member_result<V: Version>(
    return_type: Option<&NormalisedType>,
    body: &NormalisedExpr,
) -> L<(Option<Type>, Expr<V>)> {
    // FCS keeps the body of a member annotated with a type in a `Typed` of it.
    let (return_type, body) = match (return_type, body) {
        (Some(of_member), NormalisedExpr::Typed { expr, ty: of_body }) if of_member == of_body => {
            (Some(ty(of_member)?), &**expr)
        }
        (Some(_), body) => panic!("an annotated member's body is not annotated: {body:?}"),
        (None, body) => (None, body),
    };
    Ok((return_type, expr(body)?))
}

/// A property with accessors but for its leading keyword, and what its name has before it.
fn property<'a, V: Version>(
    path: &'a [String],
    get: Option<&NormalisedAccessor>,
    set: Option<&NormalisedAccessor>,
) -> L<(&'a [String], MemberDefn<V>)> {
    let (name, before) = member_name(path)?;
    for accessor in [get, set].into_iter().flatten() {
        if accessor.is_inline {
            return decline("member: inline");
        }
        if accessor.access.is_some() {
            return decline("member: access");
        }
        if accessor.own_attributes != 0 {
            return decline("member: attributes of an accessor");
        }
    }
    // With none of its own, each accessor has the property's.
    let attributes = get.or(set).expect("an accessor");
    let accessors = match (get.map(getter).transpose()?, set.map(setter).transpose()?) {
        (Some(get), None) => Accessors::Get(get),
        (None, Some(set)) => Accessors::Set(set),
        (Some(get), Some(set)) => Accessors::GetSet { get, set },
        (None, None) => unreachable!("an accessor"),
    };
    let member = MemberDefn {
        doc: None,
        attributes: attributes_of(&attributes.attributes)?,
        name,
        body: MemberBody::Accessors(Box::new(accessors)),
    };
    Ok((before, member))
}

fn getter<V: Version>(accessor: &NormalisedAccessor) -> L<Getter<V>> {
    let [index] = accessor.args.as_slice() else {
        return decline("member: a getter of several groups");
    };
    let index = match param_group(index)? {
        ParamGroup::Unit => Vec::new(),
        ParamGroup::Args(index) => index.into_vec(),
    };
    let (return_type, body) = member_result(accessor.return_type.as_ref(), &accessor.body)?;
    Ok(Getter {
        index: GetterIndex::new(index).map_err(|(why, _)| pat_refused(why))?,
        return_type,
        body,
    })
}

fn setter<V: Version>(accessor: &NormalisedAccessor) -> L<Setter<V>> {
    // FCS has `set (i, j) v` as one argument, the tuple `i, j, v` in no
    // parentheses, and `set (i) v` and `set i v` as `(i), v` and `i, v`.
    let (index, value) = match accessor.args.as_slice() {
        [
            NormalisedPat::Tuple {
                is_struct: false,
                elements,
            },
        ] => {
            let (value, index) = elements.split_last().expect("a tuple has elements");
            let index = match index {
                [NormalisedPat::Paren(alone)] => std::slice::from_ref(&**alone),
                index => index,
            };
            (index, value)
        }
        // F# compiles a parameter of another name for `set (a, b)` than for `set ((a, b))`, and
        // for `set ()` than for `set (())`. The printer writes the second of each.
        [NormalisedPat::Paren(value)]
            if matches!(
                **value,
                NormalisedPat::Tuple {
                    is_struct: false,
                    ..
                } | NormalisedPat::Const(NormalisedConst::Unit)
            ) =>
        {
            return decline("member: a setter of a pair or `()` in one pair of parentheses");
        }
        [value] => ([].as_slice(), value),
        _ => return decline("member: a setter of several groups"),
    };
    let value = match value {
        NormalisedPat::Paren(inner) => inner,
        bare => bare,
    };
    let index = index.iter().map(argument).collect::<L<Vec<_>>>()?;
    let (return_type, body) = member_result(accessor.return_type.as_ref(), &accessor.body)?;
    Ok(Setter {
        params: SetterParams::new(index, argument(value)?).map_err(|(why, _)| pat_refused(why))?,
        return_type,
        body,
    })
}

/// What the lowering declines of a member's argument `p as (x)`: F# makes up
/// the name of that parameter, and names the parameter of `p as x`, which is
/// how the tree prints a variable after `as`, `x`.
pub const MEMBER_ALIAS: Decline = Decline("member: an argument's alias in parentheses");

/// One argument of a member.
fn argument<V: Version>(p: &NormalisedPat) -> L<Pat<V>> {
    // F# names a parameter after the pattern under its parentheses and
    // annotations (`SimplePatOfPat`).
    let mut named = p;
    while let NormalisedPat::Paren(inner) | NormalisedPat::Typed { pat: inner, .. } = named {
        named = inner;
    }
    if let NormalisedPat::As { rhs, .. } = named
        && matches!(**rhs, NormalisedPat::Paren(_))
        && matches!(as_alias::<V>(rhs)?, AsAlias::Var(_))
    {
        return Err(MEMBER_ALIAS);
    }
    pat(p)
}

/// A group of a member's parameters: the outermost parentheses are the
/// argument list's, and any inside them an argument's own.
fn param_group<V: Version>(p: &NormalisedPat) -> L<ParamGroup<V>> {
    let args = match p {
        NormalisedPat::Paren(inner) => match &**inner {
            NormalisedPat::Const(NormalisedConst::Unit) => return Ok(ParamGroup::Unit),
            NormalisedPat::Tuple {
                is_struct: false,
                elements,
            } => elements.as_slice(),
            alone => std::slice::from_ref(alone),
        },
        alone => std::slice::from_ref(alone),
    };
    vec1(args, argument).map(ParamGroup::Args)
}

/// Why a type definition holding `m` has no tree: the kind of member `m` is.
/// Of a definition's members the first is the one whose kind it is dropped
/// for. `static` makes another kind of a `member` alone: a `static let`, say,
/// counts with a `let`.
fn member_kind(m: &NormalisedMember) -> Decline {
    use NormalisedMember as M;
    Decline(match m {
        M::Member(b) => binding_kind(b.leading_keyword),
        M::ImplicitCtor { .. } => "type member: primary constructor",
        M::LetBindings { bindings, .. } => {
            let head = bindings.first().expect("a binding group holds a binding");
            binding_kind(head.leading_keyword)
        }
        M::ValField(_) => "type member: val field",
        M::Inherit { .. } | M::ImplicitInherit { .. } => "type member: inherit",
        M::Interface { .. } => "type member: interface implementation",
        M::GetSetMember {
            leading_keyword:
                NormalisedLeadingKeyword::Member | NormalisedLeadingKeyword::StaticMember,
            ..
        } => "type member: property with accessors",
        M::GetSetMember {
            leading_keyword, ..
        } => binding_kind(*leading_keyword),
        M::AutoProperty { .. } => "type member: auto-property",
        M::AbstractSlot { .. } => "type member: abstract slot",
    })
}

/// The kind of a type's member that is a binding, or a group of them, opened
/// by `keyword`. Panics on a keyword that opens no such member.
fn binding_kind(keyword: NormalisedLeadingKeyword) -> &'static str {
    use NormalisedLeadingKeyword as K;
    match keyword {
        K::Member => "type member: instance",
        K::StaticMember => "type member: static",
        K::Override => "type member: override",
        K::Default => "type member: default",
        K::New => "type member: explicit constructor",
        K::Let | K::LetRec | K::StaticLet | K::StaticLetRec => "type member: let",
        K::Use | K::UseRec => "type member: use",
        K::Do | K::StaticDo => "type member: do",
        K::And
        | K::LetBang
        | K::UseBang
        | K::AndBang
        | K::Synthetic
        | K::Static
        | K::Abstract
        | K::AbstractMember
        | K::StaticAbstract
        | K::StaticAbstractMember
        | K::Val
        | K::Extern => unreachable!("{keyword:?} opens no member of a type"),
    }
}

/// An abstract slot of a type that holds nothing else.
fn abstract_slot<V: Version>(m: &NormalisedMember) -> L<AbstractSlot<V>> {
    // Every field by name, so that one the normalised AST gains is one this
    // must read or decline.
    let NormalisedMember::AbstractSlot {
        name,
        typars,
        is_inline,
        accessors: written,
        prop_kind,
        // What F# makes of the rest.
        member_kind: _,
        ty: signature,
        leading_keyword,
        attributes,
        literal,
        access,
    } = m
    else {
        return Err(member_kind(m));
    };
    match leading_keyword {
        NormalisedLeadingKeyword::Abstract | NormalisedLeadingKeyword::AbstractMember => {}
        _ => return decline("abstract slot: static"),
    }
    if typars.is_some() {
        return decline("abstract slot: type parameters");
    }
    if *is_inline {
        return decline("abstract slot: inline");
    }
    // No text F# accepts parses to a slot with any of these.
    let accessors_access = written.iter().any(|accessor| accessor.access.is_some());
    if literal.is_some() || access.is_some() || accessors_access {
        return decline("abstract slot: value or access");
    }
    let name = Ident::new(name).map_err(|why| match why {
        IdentError::OperatorLike => Decline("abstract slot: named by an operator"),
        _ => NOT_AN_IDENTIFIER,
    })?;
    // The groups are those no parentheses stand around, which is what F#
    // reads them by.
    let mut params = Vec::new();
    let mut rest = signature;
    while let NormalisedType::Fun { arg, ret } = rest {
        params.push(slot_group(arg)?);
        rest = ret;
    }
    if let NormalisedType::SignatureParameter { .. } = rest {
        return decline("abstract slot: named or attributed result");
    }
    let ty = slot_type(rest)?;
    let accessors = match prop_kind {
        NormalisedPropKind::Member | NormalisedPropKind::PropertyGet => SlotAccessors::Get,
        NormalisedPropKind::PropertySet => SlotAccessors::Set,
        NormalisedPropKind::PropertyGetSet => SlotAccessors::GetSet,
    };
    let signature = match (prop_kind, Vec1::from_vec(params)) {
        (NormalisedPropKind::Member, Some(params)) => SlotSignature::Method {
            params: SlotParams::new(params).map_err(refused)?,
            return_type: ty,
        },
        (_, None) => SlotSignature::Property {
            index: SlotIndex::none(),
            accessors,
            ty,
        },
        (_, Some(index)) => match <[_; 1]>::try_from(index.into_vec()) {
            Ok([index]) => SlotSignature::Property {
                index: SlotIndex::new(index.into_vec()).map_err(refused)?,
                accessors,
                ty,
            },
            Err(_) => return decline("abstract slot: a property with groups of parameters"),
        },
    };
    Ok(AbstractSlot {
        doc: None,
        attributes: attributes_of(attributes)?,
        name,
        signature,
    })
}

/// One group of a slot's arguments.
fn slot_group<V: Version>(t: &NormalisedType) -> L<Vec1<SlotParam<V>>> {
    let NormalisedType::Tuple {
        is_struct: false,
        path,
    } = t
    else {
        return Ok(Vec1::new(slot_param(t)?, Vec::new()));
    };
    let mut args = Vec::new();
    for (i, segment) in path.iter().enumerate() {
        match (i % 2, segment) {
            (0, NormalisedTupleSegment::Type(t)) => args.push(slot_param(t)?),
            (1, NormalisedTupleSegment::Star) => {}
            _ => return decline("type: measure tuple"),
        }
    }
    Vec1::from_vec(args).ok_or(Decline("type: tuple arity"))
}

/// One of a slot's arguments.
fn slot_param<V: Version>(t: &NormalisedType) -> L<SlotParam<V>> {
    let NormalisedType::SignatureParameter {
        attributes,
        is_optional,
        id,
        used_type,
    } = t
    else {
        return Ok(SlotParam {
            label: None,
            ty: slot_type(t)?,
        });
    };
    // F# refuses the attributes of one with no name (FS0640).
    let Some(id) = id else {
        return decline("abstract slot: attributed parameter with no name");
    };
    Ok(SlotParam {
        label: Some(ParamLabel {
            attributes: attributes_of(attributes)?,
            is_optional: *is_optional,
            name: ident(id)?,
        }),
        ty: slot_type(used_type)?,
    })
}

/// The type of a slot's argument, or of what it gives.
fn slot_type(t: &NormalisedType) -> L<Type> {
    match t {
        NormalisedType::WithGlobalConstraints { .. } => decline("abstract slot: constraints"),
        t => ty(t),
    }
}

/// Why a type definition that is a `kind` of `members` has no tree, unless it
/// is a type of abstract slots, written without `class`, `struct` or
/// `interface` and holding nothing else. One that holds something else is
/// dropped for its first member that is no abstract slot.
fn object_model(kind: NormalisedTypeDefnKind, members: &[NormalisedMember]) -> Option<Decline> {
    use NormalisedTypeDefnKind as K;
    match kind {
        K::Augmentation => unreachable!("`type_extension` reads it"),
        K::Class => Some(Decline("type: class … end")),
        K::Struct => Some(Decline("type: struct … end")),
        K::Interface => Some(Decline("type: interface … end")),
        K::Unspecified => members
            .iter()
            .find(|m| !matches!(m, NormalisedMember::AbstractSlot { .. }))
            .map(member_kind),
    }
}

/// `decls` as a module's body, recursive if `is_rec`.
fn module_body<V: Version>(is_rec: bool, decls: ModuleDecls<V>) -> L<ModuleBody<V>> {
    if !is_rec {
        return Ok(ModuleBody::NonRec(decls));
    }
    RecDecls::new(decls)
        .map(ModuleBody::Rec)
        .map_err(|_| Decline("module rec: declarations out of order, or a mutable"))
}

/// What a declaration constructor's refusal declines.
pub fn refused(r: DeclRefusal) -> Decline {
    Decline(match r {
        DeclRefusal::DuplicateWarning(_) => "file: a warning turned off twice",
        DeclRefusal::DuplicateTypar(_) => "type: a type parameter twice",
        DeclRefusal::UnusedTypar(_) => "type: an abbreviation's unused type parameter",
        DeclRefusal::DuplicateField(_) => "type: a field twice",
        DeclRefusal::DuplicateCase(_) => "type: a union case twice",
        DeclRefusal::DuplicateInterface(_) => "type: an interface twice",
        DeclRefusal::InterfaceAtTwoTypes(_) => "type: an interface at two types",
        DeclRefusal::DuplicateParameter(_) => "abstract slot: a parameter's name twice",
        DeclRefusal::OptionalInCurried(_) => "abstract slot: an optional parameter among groups",
        DeclRefusal::CaseNamedTags => "type: a union case named Tags",
        DeclRefusal::FieldNamedAsGenerated(_) => "type: a field named as an unnamed one",
        DeclRefusal::AnonymousType => "type: `_` in a declaration",
        DeclRefusal::ValueInNamespace => "namespace: a value",
        DeclRefusal::CaseNamedAsTester(_) => "type: a union case named as a tester",
        DeclRefusal::UndeclaredTypar(_) => "type: an undeclared type parameter",
        DeclRefusal::DuplicateTester(_) => "type: two union cases with one tester",
        DeclRefusal::DuplicateValue(_) => "module: a value declared twice",
        DeclRefusal::DuplicateEntity(_) => "module: a type, exception or module declared twice",
        DeclRefusal::MayDuplicateValue(_) => MAY_DUPLICATE_VALUE.0,
        DeclRefusal::WildcardMayClaimValue => WILDCARD_MAY_CLAIM_VALUE.0,
        DeclRefusal::UnreadableName(_) => "module: an attribute that may rename what it marks",
        DeclRefusal::UnmodelledName(_) => {
            "module: a value whose name F# spells as the tree does not"
        }
        DeclRefusal::MayDuplicateEntity(_) => {
            "module: a type, exception or module that may claim another's name"
        }
        DeclRefusal::RenamesSeveralValues => RENAMES_SEVERAL_VALUES.0,
        DeclRefusal::SectionsClash(_) => "namespace: sections that clash",
        DeclRefusal::SectionsMayClash(_) => "namespace: sections that may clash",
    })
}

fn typar_decl(t: &NormalisedTypar) -> L<TyparName> {
    if t.head_type || !t.attributes.is_empty() || !t.intersection_constraints.is_empty() {
        return decline("type parameter attributes or static requirement");
    }
    typar_name(&t.name)
}

fn union_case(c: &NormalisedUnionCase) -> L<UnionCase> {
    let (name, fields) = case_parts(c)?;
    let name = UnionCaseName::new(name).map_err(|_| Decline("name: refused for a union case"))?;
    UnionCase::new(name, fields).map_err(refused)
}

/// A union case's or an exception's name and fields.
fn case_parts(c: &NormalisedUnionCase) -> L<(Ident, Vec<UnionField>)> {
    if !c.attributes.is_empty() {
        return decline("union case attributes");
    }
    let NormalisedUnionCaseKind::Fields(fields) = &c.kind else {
        return decline("union case with a full type");
    };
    Ok((
        ident(&c.ident)?,
        fields
            .iter()
            .map(|f| {
                if !f.attributes.is_empty() || f.access.is_some() || f.is_mutable || f.is_static {
                    return decline("union field attributes or modifiers");
                }
                Ok(UnionField {
                    doc: None,
                    name: f.name.as_deref().map(ident).transpose()?,
                    ty: ty(&f.ty)?,
                })
            })
            .collect::<L<_>>()?,
    ))
}

/// A `let` group, recursive if `is_rec`; `in_rec_module` if it sits in a
/// recursive module, whose `let`s are all recursive.
fn let_bindings<V: Version>(
    is_rec: bool,
    in_rec_module: bool,
    bindings: &[NormalisedBinding],
) -> L<LetBindings<V>> {
    if (is_rec || in_rec_module) && bindings.iter().any(|b| is_parenthesised_wildcard(&b.pat)) {
        // The tree prints `_` bare, which a recursive group admits and
        // `(_)` it refuses (FS3521).
        return decline("pat: a parenthesised `_` binding in a recursive group");
    }
    if is_rec {
        Ok(LetBindings::Rec(vec1(bindings, binding)?))
    } else {
        match bindings {
            [b] => Ok(LetBindings::NonRec(Box::new(binding(b)?))),
            _ => decline("non-recursive let … and"),
        }
    }
}

fn binding<V: Version>(b: &NormalisedBinding) -> L<Binding<V>> {
    use NormalisedLeadingKeyword as K;
    if !matches!(b.leading_keyword, K::Let | K::LetRec | K::And) {
        return decline("binding keyword other than let/and");
    }
    binding_body(b)
}

/// A binding whatever its keyword, which the caller has checked.
fn binding_body<V: Version>(b: &NormalisedBinding) -> L<Binding<V>> {
    if b.self_id.is_some() {
        return decline("binding self identifier");
    }
    let access = b.access.map(lower_access);
    let head = match &b.pat {
        NormalisedPat::Named(name) => BindingHead::Name {
            is_mutable: b.is_mutable,
            access,
            name: value_name(name)?,
        },
        NormalisedPat::LongIdent {
            head,
            typars,
            args: NormalisedArgPats::Pats(args),
        } if typars.is_none() => {
            let [name] = head.as_slice() else {
                return decline("dotted binding name");
            };
            let name = value_name(name)?;
            match Vec1::from_vec(args.iter().map(param).collect::<L<Vec<_>>>()?) {
                None => BindingHead::Name {
                    is_mutable: b.is_mutable,
                    access,
                    name,
                },
                Some(ps) => {
                    if b.is_mutable {
                        return decline("mutable function");
                    }
                    BindingHead::Function {
                        access,
                        name,
                        params: params(ps)?,
                    }
                }
            }
        }
        p => {
            if b.is_mutable || access.is_some() {
                return decline("mutable or access on a pattern binding");
            }
            BindingHead::Pattern(linear(p)?)
        }
    };
    Binding::new(
        attributes_of(&b.attributes)?,
        b.is_inline,
        head,
        bound(&b.expr)?,
    )
    .map_err(|(why, _)| refused(why))
}

/// What a `let` binds.
///
/// One in parentheses is refused where it is a lambda, which the printer
/// writes bare: FCS names the parameters of `let x = fun (1 | 2) -> 1` and of
/// `let x = (fun (1 | 2) -> 1)` differently (`InferLambdaArgs` in its
/// `SyntaxTreeOps.fs`), and the parse is all the oracle sees of that.
fn bound<V: Version>(e: &NormalisedExpr) -> L<Expr<V>> {
    let read = expr(e)?;
    if matches!(e, NormalisedExpr::Paren(_)) && matches!(read, Expr::Lambda { .. }) {
        return decline("a bound lambda in parentheses");
    }
    Ok(read)
}

fn attributes_of<V: Version>(lists: &[Vec<NormalisedAttribute>]) -> L<Vec<Attribute<V>>> {
    lists
        .iter()
        .flatten()
        .map(|a| {
            if a.target.is_some() {
                return decline("attribute target");
            }
            Ok(Attribute {
                name: entity_ref(&a.type_name)?,
                args: match argument_list(&a.arg) {
                    Some(elements) => ConstructorArgs::List(args(elements)?),
                    None => ConstructorArgs::Value(expr(&a.arg)?),
                },
            })
        })
        .collect()
}

fn lower_access(a: NormalisedAccess) -> Access {
    match a {
        NormalisedAccess::Public => Access::Public,
        NormalisedAccess::Internal => Access::Internal,
        NormalisedAccess::Private => Access::Private,
    }
}

/// Whether `( e )` is the operator's value `( * )`, whose parentheses are part
/// of its spelling. It cannot be an operator token, as `(*` opens a comment, so
/// FCS parses it as a parenthesised `*` wildcard and its checker reads that as
/// the operator (`CheckExpressions.fs`, `TcExprUndelayed`).
fn is_star(e: &NormalisedExpr) -> bool {
    matches!(
        e,
        NormalisedExpr::IndexRange {
            lower: None,
            upper: None
        }
    )
}

fn expr<V: Version>(e: &NormalisedExpr) -> L<Expr<V>> {
    use NormalisedExpr as N;
    let b = |e: &NormalisedExpr| expr(e).map(Box::new);
    Ok(match e {
        N::Paren(inner) if is_star(inner) => {
            Expr::OpValue(Operator::new("*").expect("an operator"))
        }
        N::Paren(inner) => return expr(inner),
        N::Const(c) => Expr::Const(constant(c)?),
        N::Null => Expr::Null,
        N::Ident(name) => Expr::Name(ValueRef::single(ident(name)?)),
        N::LongIdent(path) => match path.as_slice() {
            [single] if single == GLOBAL_KEYWORD => return decline("expr: `global` alone"),
            [single] if Ident::new(single).is_err() => {
                Expr::OpValue(Operator::new(single).map_err(|_| Decline("operator name"))?)
            }
            // FCS parses a name as `SynExpr.Ident`. The only other name it parses
            // as a path of one is an active pattern's, `(|X|_|)`.
            [single] if !is_active_pattern_spelling(single) => {
                return decline("expr: a path of one name");
            }
            _ => Expr::Name(value_ref(path)?),
        },
        N::OptionalLongIdent(_) => return decline("expr: `?x` that names no argument"),
        N::Tuple {
            is_struct: false,
            elements,
        } => Expr::Tuple(vec2(elements, expr)?),
        N::App {
            is_infix: false,
            bracket_indexer: false,
            func,
            arg,
            ..
        } => match &**func {
            N::App {
                is_infix: true,
                bracket_indexer: false,
                func: op,
                arg: lhs,
                ..
            } => {
                let N::LongIdent(op) = &**op else {
                    return decline("infix application of a non-operator");
                };
                let [op] = op.as_slice() else {
                    return decline("qualified infix operator");
                };
                let op = Operator::new(op)
                    .ok()
                    .and_then(InfixOperator::new)
                    .ok_or(Decline("infix operator name"))?;
                Expr::Infix {
                    op,
                    lhs: b(lhs)?,
                    rhs: b(arg)?,
                }
            }
            _ => juxtaposition(func, arg)?,
        },
        N::PrefixApp { op, arg } => {
            let op = PrefixOperator::new(op).map_err(|_| PREFIX_OPERATOR)?;
            match &**arg {
                // `!!{ … }` is a computation expression, whose builder is the
                // value the operator applies, as FCS's checker reads an
                // application to braces.
                N::ComputationExpr(body) => Expr::Computation {
                    builder: Box::new(Expr::OpValue(op.applies())),
                    body: Box::new(comp(body)?),
                },
                _ => Expr::Prefix { op, arg: b(arg)? },
            }
        }
        N::App {
            is_infix: true,
            bracket_indexer: false,
            func,
            arg,
            ..
        } => match (&**func, &**arg) {
            (
                N::LongIdent(op),
                N::Tuple {
                    is_struct: false,
                    elements,
                },
            ) if op.as_slice() == ["::"] => match elements.as_slice() {
                [head, tail] => Expr::Cons {
                    head: b(head)?,
                    tail: b(tail)?,
                },
                _ => return decline("cons arity"),
            },
            _ => return decline("partial infix application"),
        },
        N::DotGet {
            expr: e,
            long_dot_id,
        } => members_of(receiver(e)?, long_dot_id)?,
        N::TypeApp { expr: e, type_args } => type_application(e, type_args)?,
        N::DotIndexedGet { object, index } => index_get(object, index)?,
        N::New {
            is_protected: false,
            ty: of,
            arg,
        } => new(of, arg)?,
        N::ObjExpr {
            ty: of,
            arg,
            bindings,
            members,
            extra_impls,
        } => {
            if arg.is_some() {
                return decline("object expression: of a class");
            }
            if !bindings.is_empty() {
                return decline("object expression: a binding for a member");
            }
            if !extra_impls.is_empty() {
                return decline("object expression: of several interfaces");
            }
            Expr::Object(Box::new(interface_impl(of, members.iter())?))
        }
        N::IfThenElse {
            condition,
            then_branch,
            else_branch,
        } => Expr::IfThenElse {
            cond: b(condition)?,
            then_branch: b(then_branch)?,
            else_branch: else_branch.as_deref().map(b).transpose()?,
        },
        N::Sequential { after_then, .. } if !after_then.is_empty() => {
            return decline("sequential: `then`");
        }
        N::Sequential {
            statements: items,
            after_then: _,
        } => {
            // The currency flattens `a; b; c`; the tree nests to the right, as
            // F# does. A nested sequence the source parenthesised stays nested.
            let mut items = items.iter().rev();
            let mut acc = expr(items.next().ok_or(Decline("empty sequential"))?)?;
            let mut any = false;
            for item in items {
                any = true;
                acc = Expr::Sequential(b(item)?, Box::new(acc));
            }
            if !any {
                return decline("one-element sequential");
            }
            acc
        }
        N::Lambda { args, body } => lambda(args, body)?,
        N::Match { scrutinee, clauses } => Expr::Match {
            scrutinee: b(scrutinee)?,
            clauses: vec1(clauses, match_clause)?,
        },
        N::MatchLambda { clauses } => Expr::Function(vec1(clauses, match_clause)?),
        N::While { cond, body } => Expr::While {
            cond: b(cond)?,
            body: b(body)?,
        },
        N::For {
            ident: var,
            from,
            ascending,
            to,
            body,
        } => Expr::For {
            var: ident(var)?,
            from: b(from)?,
            direction: if *ascending {
                ForDirection::To
            } else {
                ForDirection::Downto
            },
            to: b(to)?,
            body: b(body)?,
        },
        N::ForEach {
            pat: p,
            enum_expr,
            body,
        } => Expr::ForEach {
            pat: linear(p)?,
            source: Box::new(for_source(enum_expr)?),
            body: b(body)?,
        },
        N::TryWith { body, clauses } => Expr::TryWith {
            body: b(body)?,
            clauses: vec1(clauses, match_clause)?,
        },
        N::TryFinally { body, finally } => Expr::TryFinally {
            body: b(body)?,
            finally: b(finally)?,
        },
        N::Record {
            inherit_info: None,
            copy,
            fields,
        } => Expr::Record {
            copy: copy.as_deref().map(copied).transpose()?.map(Box::new),
            fields: vec1(fields, |f| match f {
                NormalisedRecordItem::Field(f) => {
                    let Some(value) = &f.value else {
                        return decline("record field without a value");
                    };
                    Ok((long_ident(&f.name)?, expr(value)?))
                }
                NormalisedRecordItem::Spread(_) => decline("record spread"),
            })?,
        },
        N::ArrayOrList { is_array, elements } => {
            if !elements.is_empty() {
                return decline("expr: list of elements outside a body");
            }
            if *is_array {
                Expr::Array(None)
            } else {
                Expr::List(None)
            }
        }
        N::ArrayOrListComputed { is_array, inner } => {
            let body = Some(Box::new(list_body(inner)?));
            if *is_array {
                Expr::Array(body)
            } else {
                Expr::List(body)
            }
        }
        N::Typed { expr: e, ty: t } => Expr::Typed {
            expr: Box::new(annotated(e)?),
            ty: ty(t)?,
        },
        N::TypeTest { expr: e, ty: t } => Expr::TypeTest {
            expr: b(e)?,
            ty: ty(t)?,
        },
        N::Upcast { expr: e, ty: t } => Expr::Upcast {
            expr: b(e)?,
            ty: ty(t)?,
        },
        N::Downcast { expr: e, ty: t } => Expr::Downcast {
            expr: b(e)?,
            ty: ty(t)?,
        },
        N::LetOrUse {
            is_rec,
            bindings,
            body,
        } => Expr::LetIn {
            bindings: local_bindings(*is_rec, bindings)?,
            body: b(body)?,
        },
        N::LongIdentSet { long_dot_id, value } => Expr::Set {
            target: value_ref(long_dot_id)?,
            value: b(value)?,
        },
        N::Lazy { expr: e } => Expr::Lazy(b(e)?),
        N::Assert { expr: e } => Expr::Assert(b(e)?),
        N::Do(e) => Expr::Do(b(e)?),
        N::DotLambda { expr: body } => {
            let path = match &**body {
                N::Ident(name) => LongIdent::single(ident(name)?),
                N::LongIdent(path) => long_ident(path)?,
                _ => return decline("expr: dot lambda of a non-path"),
            };
            Expr::DotLambda {
                gate: V::AccessorFunctionShorthand::WITNESS
                    .ok_or(Decline("expr: dot lambda before its version"))?,
                path,
            }
        }
        other => return decline(expr_kind(other)),
    })
}

/// The record a copy-and-update copies, `e` in `{ e with … }`.
///
/// A single name is refused unless FCS parses it as one, as it does the bare
/// name the printer writes: FCS reads the fields `{ t with … }` keeps from
/// `t`, and binds any record but a `SynExpr.Ident` to a local first
/// (`BindOriginalRecdExpr` in its `CheckRecordSyntaxHelpers.fs`), that of
/// `{ (t) with … }` and of an active pattern's name, `{ (|X|) with … }`, among
/// them. The parse is all the oracle sees of that.
fn copied<V: Version>(e: &NormalisedExpr) -> L<Expr<V>> {
    let read = expr(e)?;
    if !matches!(e, NormalisedExpr::Ident(_))
        && matches!(&read, Expr::Name(ValueRef::Plain(name)) if name.segments().len() == 1)
    {
        return decline("expr: copy of a name not written bare");
    }
    Ok(read)
}

/// What an annotation annotates, `e` in `e : t`.
///
/// One in parentheses is refused where it is a name, an operator's value, or a
/// type application or a member of one, which the printer writes bare: F#'s checker finds the name of `nameof (x :
/// t)` and none in `nameof ((x) : t)`, and the parse is all the oracle sees of
/// that. The parentheses `( * )` is spelled with ([`is_star`]) are not such.
fn annotated<V: Version>(e: &NormalisedExpr) -> L<Expr<V>> {
    let read = expr(e)?;
    if matches!(e, NormalisedExpr::Paren(inner) if !is_star(inner))
        && (matches!(read, Expr::Name(_) | Expr::OpValue(_)) || read.starts_with_type_app())
    {
        return decline("expr: annotation of a parenthesised name");
    }
    Ok(read)
}

/// What a member is read of, `e` in `e.f`.
///
/// One in parentheses is refused where it starts with a type application,
/// which the printer writes bare: `(c.M<int>).f` is of the function `c.M<int>`
/// is as a value, and `c.M<int>.f` of a method, and the parse is all the oracle
/// sees of that.
fn receiver<V: Version>(e: &NormalisedExpr) -> L<Expr<V>> {
    let read = expr(e)?;
    if matches!(e, NormalisedExpr::Paren(_)) && read.starts_with_type_app() {
        return decline("expr: member of a parenthesised type application");
    }
    Ok(read)
}

/// `e.a.b…`
fn members_of<V: Version>(e: Expr<V>, path: &[String]) -> L<Expr<V>> {
    path.iter().try_fold(e, |acc, field| {
        Ok(Expr::FieldGet {
            expr: Box::new(acc),
            field: ident(field)?,
        })
    })
}

/// `head<args>`
fn type_application<V: Version>(head: &NormalisedExpr, args: &[NormalisedType]) -> L<Expr<V>> {
    let head = match head {
        NormalisedExpr::DotGet {
            expr: e,
            long_dot_id,
        } => {
            let (last, before) = long_dot_id
                .split_last()
                .ok_or(Decline("name: empty path"))?;
            TypeAppHead::Member {
                expr: Box::new(members_of(receiver(e)?, before)?),
                name: ident(last)?,
            }
        }
        NormalisedExpr::Ident(_) | NormalisedExpr::LongIdent(_) => match expr::<V>(head)? {
            Expr::Name(name) => TypeAppHead::Name(name),
            _ => return decline("expr: type arguments of no name"),
        },
        _ => return decline("expr: type arguments of no name"),
    };
    Ok(Expr::TypeApp {
        head,
        args: Vec1::from_vec(args.iter().map(ty).collect::<L<Vec<_>>>()?)
            .ok_or(Decline("expr: no type arguments"))?,
    })
}

/// `object.[index]`, where F#'s checker reads `index` as one index, or a range
/// of them. Bare, it reads a tuple's elements as an index each, and `x = e` as
/// an argument named `x` where the index is a member's; in parentheses, either
/// is one index. A range's bound is one value however it is written, as it is
/// passed in an option.
fn index_get<V: Version>(object: &NormalisedExpr, index: &NormalisedExpr) -> L<Expr<V>> {
    if let NormalisedExpr::IndexRange { lower, upper } = index {
        let bound = |bound: &Option<Box<NormalisedExpr>>| -> L<Option<Box<Expr<V>>>> {
            bound.as_deref().map(|e| expr(e).map(Box::new)).transpose()
        };
        return Ok(Expr::Slice {
            expr: Box::new(expr(object)?),
            from: bound(lower)?,
            to: bound(upper)?,
        });
    }
    if matches!(
        index,
        NormalisedExpr::Tuple {
            is_struct: false,
            ..
        }
    ) {
        return decline("expr: several indices");
    }
    if named_argument(index).is_some() {
        return decline("expr: a named index");
    }
    Ok(Expr::Index {
        expr: Box::new(expr(object)?),
        index: Box::new(expr(index)?),
    })
}

/// `func` written before `arg`: a computation expression when `arg` is its
/// braces, and otherwise an [`application`].
fn juxtaposition<V: Version>(func: &NormalisedExpr, arg: &NormalisedExpr) -> L<Expr<V>> {
    match arg {
        NormalisedExpr::ComputationExpr(body) => Ok(Expr::Computation {
            builder: Box::new(expr(func)?),
            body: Box::new(comp(body)?),
        }),
        _ => application(func, arg),
    }
}

/// `func` applied to `arg`, read as F#'s checker reads an argument: `()` is an
/// empty argument list; in parentheses, a tuple's elements are an argument
/// list, and so is a single named argument; anything else, however many parentheses it is in, is one
/// argument passed whole.
///
/// A head in parentheses is refused where it is [`written_bare`]: the
/// checker tells `(f a) b` from the `f a b` the tree would print, and the
/// parse is all the oracle sees of that.
fn application<V: Version>(func: &NormalisedExpr, arg: &NormalisedExpr) -> L<Expr<V>> {
    let head = expr(func)?;
    if matches!(func, NormalisedExpr::Paren(_))
        && let Some(why) = written_bare(&head)
    {
        return Err(why);
    }
    let func = Box::new(head);
    Ok(match argument_list(arg) {
        Some(elements) => Expr::MethodApp {
            func,
            args: args(elements)?,
        },
        None => Expr::App {
            func,
            arg: Box::new(expr(arg)?),
        },
    })
}

/// `new of arg`, its argument read as an [`application`]'s is.
fn new<V: Version>(of: &NormalisedType, arg: &NormalisedExpr) -> L<Expr<V>> {
    Ok(Expr::New {
        ty: named_type(of)?.ok_or(Decline("expr: new of no named type"))?,
        args: Box::new(match argument_list(arg) {
            Some(elements) => ConstructorArgs::List(args(elements)?),
            None => ConstructorArgs::Value(expr(arg)?),
        }),
    })
}

/// Why `head` is declined as an application's head in parentheses, if the
/// printer writes it there without any.
fn written_bare<V: Version>(head: &Expr<V>) -> Option<Decline> {
    match head {
        Expr::Name(_) | Expr::FieldGet { .. } | Expr::TypeApp { .. } => {
            Some(Decline("expr: application of a parenthesised name"))
        }
        Expr::App { .. }
        | Expr::MethodApp { .. }
        | Expr::Prefix {
            op: PrefixOperator::PrefixOnly(_),
            ..
        } => Some(Decline("expr: application of a parenthesised application")),
        _ => None,
    }
}

/// The elements of `arg` if F#'s checker reads it as an argument list. `()` is
/// one of none, as F#'s parser gives an attribute written without any, and
/// `(())` is none, however many parentheses it has.
fn argument_list(arg: &NormalisedExpr) -> Option<&[NormalisedExpr]> {
    let inner = match arg {
        NormalisedExpr::Const(NormalisedConst::Unit) => return Some(&[]),
        NormalisedExpr::Paren(inner) => inner,
        _ => return None,
    };
    match &**inner {
        NormalisedExpr::Tuple {
            is_struct: false,
            elements,
        } => Some(elements),
        one if named_argument(one).is_some() => Some(std::slice::from_ref(one)),
        _ => None,
    }
}

/// `x = e` with `x` a single name out of parentheses, as `x` and `e`: in an
/// argument list, the argument named `x`.
///
/// Read as F#'s checker reads it (`IsNamedArg` in its `CheckExpressions.fs`),
/// by the names alone: `(=) x e` and `op_Equality x e` name an argument as `x =
/// e` does, and `?x = e` names an optional one.
fn named_argument(e: &NormalisedExpr) -> Option<(&NormalisedExpr, &NormalisedExpr)> {
    use NormalisedExpr as N;
    let N::App {
        func, arg: value, ..
    } = e
    else {
        return None;
    };
    let N::App {
        func: op, arg: lhs, ..
    } = &**func
    else {
        return None;
    };
    let is_equals = match &**op {
        N::LongIdent(op) => op.as_slice() == ["="],
        N::Ident(op) => op == "op_Equality",
        _ => false,
    };
    let is_single = match &**lhs {
        N::Ident(_) => true,
        N::LongIdent(path) | N::OptionalLongIdent(path) => path.len() == 1,
        _ => false,
    };
    (is_equals && is_single).then_some((&**lhs, &**value))
}

/// An argument list's elements as [`Args`].
fn args<V: Version>(elements: &[NormalisedExpr]) -> L<Args<V>> {
    if elements.is_empty() {
        return Ok(Args::Empty);
    }
    let mut positional = Vec::new();
    let mut named = Vec::new();
    for e in elements {
        match named_argument(e) {
            Some((name, value)) => {
                let (name, as_option) = match name {
                    NormalisedExpr::Ident(name) => (name, false),
                    NormalisedExpr::OptionalLongIdent(path) => (&path[0], true),
                    _ => return decline("expr: an argument whose name is no identifier"),
                };
                named.push(NamedArg {
                    name: ident(name)?,
                    as_option,
                    value: expr(value)?,
                });
            }
            None if named.is_empty() => positional.push(expr(e)?),
            None => return decline("expr: positional argument after a named one"),
        }
    }
    Ok(match Vec1::from_vec(named) {
        Some(named) => Args::Named {
            positional,
            named: NamedArgs::new(named).map_err(|_| Decline("expr: an argument named twice"))?,
        },
        None => Args::Positional(Vec2::from_vec(positional).ok_or(Decline("short list"))?),
    })
}

/// A computation expression's body. FCS nests a binding over the statements
/// after it, and flattens the rest of a sequence; the tree keeps the block
/// flat, each binding scoping over what follows it. A binding before the end
/// of a sequence scopes over less than the rest of the block, which the tree
/// cannot say.
fn comp<V: Version, K: Context>(e: &NormalisedExpr) -> L<Comp<V, K>> {
    use NormalisedExpr as N;
    let mut init = Vec::new();
    let mut e = e;
    loop {
        match e {
            N::Sequential {
                statements: items,
                after_then,
            } if after_then.is_empty() => {
                let (last, before) = items.split_last().ok_or(Decline("empty sequential"))?;
                for item in before {
                    if let N::LetOrUse { .. } = item {
                        return decline("comp: binding scoped short of the block");
                    }
                    init.push(CompItem::Stmt(stmt(item)?));
                }
                e = last;
            }
            N::LetOrUse {
                is_rec,
                bindings,
                body,
            } => {
                init.push(comp_binding(*is_rec, bindings)?);
                e = body;
            }
            other => {
                return Ok(Comp {
                    init,
                    last: stmt(other)?,
                });
            }
        }
    }
}

/// A `let` group in an expression or a computation expression.
fn local_bindings<V: Version>(is_rec: bool, bindings: &[NormalisedBinding]) -> L<LocalBindings<V>> {
    LocalBindings::new(let_bindings(is_rec, false, bindings)?)
        .map_err(|_| Decline("local binding: a group F# refuses in an expression"))
}

/// A list's or array's body: a whole range, a literal's elements, or a
/// comprehension. F# reads a body as elements exactly when each of its
/// statements is simple ([`is_list_element`]).
fn list_body<V: Version>(e: &NormalisedExpr) -> L<ListBody<V>> {
    let items = match e {
        NormalisedExpr::IndexRange { .. } => return Ok(ListBody::Range(range(e)?)),
        NormalisedExpr::Sequential {
            statements,
            after_then,
        } if after_then.is_empty() => statements.as_slice(),
        other => std::slice::from_ref(other),
    };
    if items.iter().all(is_list_element) {
        let elements = items.iter().map(expr).collect::<L<Vec<_>>>()?;
        return Ok(ListBody::Elements(
            Vec1::from_vec(elements).ok_or(Decline("list: no elements"))?,
        ));
    }
    Ok(ListBody::Comp(ListComp::new(comp(e)?).map_err(|_| {
        Decline("list: a literal with an `if` before implicit yields")
    })?))
}

/// Whether F# reads `e`, a list body's statement, as a literal's element
/// (FCS's `IsSimpleSemicolonSequenceElement` from F# 4.7, which accepts no
/// `if`).
fn is_list_element(e: &NormalisedExpr) -> bool {
    use NormalisedExpr as N;
    !matches!(
        e,
        N::IfThenElse { .. }
            | N::TryWith { .. }
            | N::Match { .. }
            | N::For { .. }
            | N::ForEach { .. }
            | N::TryFinally { .. }
            | N::YieldOrReturn { .. }
            | N::LetOrUse { .. }
            | N::Do(_)
            | N::MatchBang { .. }
            | N::While { .. }
            | N::WhileBang { .. }
    )
}

/// `K`'s gate for a builder's own statements, or a decline.
fn bang<K: Context>() -> L<K::Bang> {
    K::Bang::WITNESS.ok_or(Decline("comp: builder statement in a list"))
}

/// What a `use` or `use!` binds, where `G` gates the discard.
fn use_name<G: Gate>(b: &NormalisedBinding) -> L<UseName<G>> {
    use NormalisedPat as P;
    if !b.attributes.is_empty() || b.is_mutable || b.is_inline || b.access.is_some() {
        return decline("comp: use binding with modifiers");
    }
    let mut p = &b.pat;
    while let P::Paren(inner) = p {
        p = inner;
    }
    Ok(match p {
        P::Wildcard => {
            UseName::Discard(G::WITNESS.ok_or(Decline("comp: use discard before its version"))?)
        }
        P::Named(name) => UseName::Named(value_name(name)?),
        P::LongIdent {
            head,
            typars,
            args: NormalisedArgPats::Pats(args),
        } if typars.is_none() && args.is_empty() => match head.as_slice() {
            [name] => UseName::Named(value_name(name)?),
            _ => return decline("comp: use binding of a dotted name"),
        },
        _ => return decline("comp: use binding of a pattern"),
    })
}

/// A computation expression's binding group.
fn comp_binding<V: Version, Ctx: Context>(
    is_rec: bool,
    bindings: &[NormalisedBinding],
) -> L<CompItem<V, Ctx>> {
    use NormalisedLeadingKeyword as K;
    let [first, others @ ..] = bindings else {
        return decline("comp: binding group without bindings");
    };
    if first.self_id.is_some() {
        return decline("comp: binding self identifier");
    }
    Ok(match first.leading_keyword {
        K::Let | K::LetRec => CompItem::Let(local_bindings(is_rec, bindings)?),
        K::Use if !is_rec && others.is_empty() => CompItem::Use(UseBinding {
            doc: None,
            name: use_name(first)?,
            value: expr(&first.expr)?,
        }),
        K::UseBang if !is_rec && others.is_empty() => CompItem::UseBang(UseBang {
            gate: bang::<Ctx>()?,
            name: use_name(first)?,
            value: expr(&first.expr)?,
        }),
        K::LetBang => {
            let simple = |b: &NormalisedBinding| {
                b.attributes.is_empty()
                    && !b.is_mutable
                    && !b.is_inline
                    && b.access.is_none()
                    && b.self_id.is_none()
            };
            if is_rec || !bindings.iter().all(simple) {
                return decline("comp: bang binding with modifiers");
            }
            let ands = others
                .iter()
                .map(|b| {
                    if b.leading_keyword != K::AndBang {
                        return decline("comp: bang group keyword");
                    }
                    Ok(AndBang {
                        gate: V::AndBang::WITNESS
                            .ok_or(Decline("comp: and! before its version"))?,
                        pat: pat(&b.pat)?,
                        value: expr(&b.expr)?,
                    })
                })
                .collect::<L<Vec<_>>>()?;
            CompItem::LetBang(
                LetBang::new(bang::<Ctx>()?, pat(&first.pat)?, expr(&first.expr)?, ands)
                    .map_err(|(why, _)| pat_refused(why))?,
            )
        }
        _ => return decline("comp: binding keyword"),
    })
}

/// A computation expression's statement. A parenthesised one is an
/// expression, which `K` may refuse ([`StmtExpr`]).
fn stmt<V: Version, K: Context>(e: &NormalisedExpr) -> L<Stmt<V, K>> {
    use NormalisedExpr as N;
    let c = |e: &NormalisedExpr| comp(e).map(Box::new);
    Ok(match e {
        N::YieldOrReturn { flags, from, inner } => {
            let inner = expr(inner)?;
            match (flags, from) {
                ((true, false), false) => Stmt::Yield(inner),
                ((true, false), true) => Stmt::YieldFrom(inner),
                ((false, true), false) => Stmt::Return {
                    gate: bang::<K>()?,
                    expr: inner,
                },
                ((false, true), true) => Stmt::ReturnFrom {
                    gate: bang::<K>()?,
                    expr: inner,
                },
                _ => return decline("comp: yield or return flags"),
            }
        }
        N::DoBang(e) => Stmt::DoBang {
            gate: bang::<K>()?,
            expr: expr(e)?,
        },
        N::IfThenElse {
            condition,
            then_branch,
            else_branch,
        } => Stmt::IfThenElse {
            cond: expr(condition)?,
            then_branch: c(then_branch)?,
            else_branch: else_branch.as_deref().map(c).transpose()?,
        },
        N::Match { scrutinee, clauses } => Stmt::Match {
            scrutinee: expr(scrutinee)?,
            clauses: vec1(clauses, comp_clause)?,
        },
        N::MatchBang { scrutinee, clauses } => Stmt::MatchBang {
            gate: bang::<K>()?,
            scrutinee: expr(scrutinee)?,
            clauses: vec1(clauses, comp_clause)?,
        },
        N::While { cond, body } => Stmt::While {
            cond: expr(cond)?,
            body: c(body)?,
        },
        N::WhileBang { cond, body } => Stmt::WhileBang {
            gate: V::WhileBang::WITNESS.ok_or(Decline("comp: while! before its version"))?,
            bang: bang::<K>()?,
            cond: expr(cond)?,
            body: c(body)?,
        },
        N::For {
            ident: var,
            from,
            ascending,
            to,
            body,
        } => Stmt::For {
            var: ident(var)?,
            from: expr(from)?,
            direction: if *ascending {
                ForDirection::To
            } else {
                ForDirection::Downto
            },
            to: expr(to)?,
            body: c(body)?,
        },
        N::ForEach {
            pat: p,
            enum_expr,
            body,
        } => Stmt::ForEach {
            pat: linear(p)?,
            source: for_source(enum_expr)?,
            body: c(body)?,
        },
        N::IndexRange { .. } => return decline("comp: range as a statement"),
        N::TryWith { body, clauses } => Stmt::TryWith {
            gate: K::TryWith::<V>::WITNESS
                .ok_or(Decline("comp: try/with in a list before its version"))?,
            body: c(body)?,
            clauses: vec1(clauses, comp_clause)?,
        },
        N::TryFinally { body, finally } => Stmt::TryFinally {
            body: c(body)?,
            finally: expr(finally)?,
        },
        N::LetOrUse { .. } | N::Sequential { .. } => {
            return decline("comp: block where a statement belongs");
        }
        other if K::BRACED && binds_into(other) => return decline("comp: into"),
        other => Stmt::Expr(
            StmtExpr::new(expr(other)?)
                .map_err(|_| Decline("comp: statement-shaped expression in parentheses"))?,
        ),
    })
}

/// Whether `e` applies something to a bare `into` and the result to one thing
/// more, however each application is spelled. As a statement of a builder's
/// braces, F# may read that as `op … into p`, which binds `p` to what the
/// custom operation `op` makes; the printer writes an argument in parentheses,
/// where F# reads `into` as any other name.
///
/// Every `into` F# binds after has this shape, as FCS looks for it nowhere
/// else (`IntoSuffix` in its `CheckComputationExpressions.fs`). Which of the
/// others it binds nothing in depends on what `op` is and on what follows
/// `into`, and none of that is read here: `seq { max into 2 }`, which applies
/// a function to a value named `into`, is declined too.
fn binds_into(e: &NormalisedExpr) -> bool {
    use NormalisedExpr as N;
    let N::App { func, .. } = e else {
        return false;
    };
    let (N::App { arg, .. } | N::PrefixApp { arg, .. }) = &**func else {
        return false;
    };
    match &**arg {
        N::Ident(name) => name == "into",
        N::LongIdent(path) => matches!(path.as_slice(), [name] if name == "into"),
        _ => false,
    }
}

fn for_source<V: Version>(e: &NormalisedExpr) -> L<ForSource<V>> {
    Ok(match e {
        NormalisedExpr::IndexRange { .. } => ForSource::Range(range(e)?),
        other => ForSource::Expr(expr(other)?),
    })
}

/// `a .. b`, or `a .. s .. b`, which FCS nests as `(a .. s) .. b` with no
/// parentheses. A range missing a bound is a slice's, not this.
fn range<V: Version>(e: &NormalisedExpr) -> L<Range<V>> {
    let NormalisedExpr::IndexRange {
        lower: Some(lower),
        upper: Some(upper),
    } = e
    else {
        return decline("expr: index range without both bounds");
    };
    let to = expr(upper)?;
    Ok(match &**lower {
        NormalisedExpr::IndexRange {
            lower: Some(from),
            upper: Some(step),
        } => Range {
            from: expr(from)?,
            step: Some(expr(step)?),
            to,
        },
        from => Range {
            from: expr(from)?,
            step: None,
            to,
        },
    })
}

fn comp_clause<V: Version, K: Context>(cl: &NormalisedMatchClause) -> L<CompClause<V, K>> {
    Ok(CompClause {
        pat: linear(&cl.pat)?,
        guard: cl.when.as_deref().map(expr).transpose()?,
        body: comp(&cl.result)?,
    })
}

/// `fun args -> body`.
///
/// A body in parentheses is refused where it is a function, which the printer
/// writes bare: F#'s checker counts the arguments of `fun x -> fun y -> y` and
/// not those of `fun x -> (fun y -> y)`, and the parse is all the oracle sees
/// of that.
fn lambda<V: Version>(args: &[NormalisedPat], body: &NormalisedExpr) -> L<Expr<V>> {
    let params = params(vec1(args, param)?)?;
    let written = lambda_body(args, body)?;
    let body = expr(written)?;
    if matches!(written, NormalisedExpr::Paren(_))
        && matches!(
            body,
            Expr::Lambda { .. } | Expr::Function(_) | Expr::DotLambda { .. }
        )
    {
        return decline("expr: a lambda's body that is a parenthesised function");
    }
    Ok(Expr::Lambda {
        params,
        body: Box::new(body),
    })
}

/// The body a lambda was written with, under the `match` scaffold FCS's parser
/// wraps it in for each parameter that is not a simple pattern. The scaffold is
/// built by the normaliser's own [`fun_body_scaffold`] around a placeholder no
/// clean parse holds, and peeled off in step with it.
fn lambda_body<'a>(args: &[NormalisedPat], body: &'a NormalisedExpr) -> L<&'a NormalisedExpr> {
    fn peel<'a>(scaffold: &NormalisedExpr, body: &'a NormalisedExpr) -> L<&'a NormalisedExpr> {
        match (scaffold, body) {
            (NormalisedExpr::Error, _) => Ok(body),
            (
                NormalisedExpr::Match {
                    scrutinee: s,
                    clauses: sc,
                },
                NormalisedExpr::Match {
                    scrutinee: b,
                    clauses: bc,
                },
            ) if s == b => match (sc.as_slice(), bc.as_slice()) {
                ([sc], [bc]) if sc.pat == bc.pat && sc.when.is_none() && bc.when.is_none() => {
                    peel(&sc.result, &bc.result)
                }
                _ => decline("lambda scaffold mismatch"),
            },
            _ => decline("lambda scaffold mismatch"),
        }
    }
    peel(&fun_body_scaffold(args, NormalisedExpr::Error), body)
}

/// The name of an expression the tree does not model, for the decline census.
fn expr_kind(e: &NormalisedExpr) -> &'static str {
    use NormalisedExpr as N;
    match e {
        N::Typar(_) => "expr: typar",
        N::Tuple { .. } => "expr: struct tuple",
        N::App { .. } => "expr: indexer application",
        N::AdjacentListApp(_) => "expr: application to an adjacent list",
        N::Dynamic { .. } => "expr: dynamic",
        N::IndexRange { .. } => "expr: index range",
        N::IndexFromEnd { .. } => "expr: index from end",
        N::AddressOf { .. } => "expr: address of",
        N::InferredUpcast { .. } => "expr: upcast",
        N::InferredDowncast { .. } => "expr: downcast",
        N::Fixed { .. } => "expr: fixed",
        N::InterpolatedString { .. } => "expr: interpolated string",
        N::MatchBang { .. } => "expr: match!",
        N::WhileBang { .. } => "expr: while!",
        N::Quote { .. } => "expr: quotation",
        N::ComputationExpr(_) => "expr: computation expression",
        N::Record { .. } => "expr: record inherit",
        N::AnonRecd { .. } => "expr: anonymous record",
        N::YieldOrReturn { .. } => "expr: yield or return",
        N::DoBang(_) => "expr: do!",
        N::JoinIn { .. } => "expr: join in",
        N::Set { .. } => "expr: set",
        N::NamedIndexedPropertySet { .. } => "expr: named indexed property set",
        N::DotIndexedSet { .. } => "expr: dot indexed set",
        N::DotSet { .. } => "expr: dot set",
        N::DotNamedIndexedPropertySet { .. } => "expr: dot named indexed property set",
        N::TraitCall { .. } => "expr: trait call",
        N::InlineIl { .. } => "expr: inline IL",
        N::StaticOptimization { .. } => "expr: static optimization",
        N::LibraryOnlyUnionCaseFieldGet { .. } | N::LibraryOnlyUnionCaseFieldSet { .. } => {
            "expr: library-only"
        }
        N::Error | N::FromParseError(_) | N::DiscardAfterMissingQualificationAfterDot(_) => {
            "expr: error"
        }
        _ => "expr: other",
    }
}

fn match_clause<V: Version>(c: &NormalisedMatchClause) -> L<MatchClause<V>> {
    Ok(MatchClause {
        pat: linear(&c.pat)?,
        guard: c.when.as_deref().map(expr).transpose()?,
        result: expr(&c.result)?,
    })
}

fn pat<V: Version>(p: &NormalisedPat) -> L<Pat<V>> {
    use NormalisedPat as P;
    let b = |p: &NormalisedPat| pat(p).map(Box::new);
    Ok(match p {
        P::Paren(inner) => return pat(inner),
        P::Wildcard => Pat::Wildcard,
        P::Named(name) => Pat::Name(ValueRef::single(ident(name)?)),
        P::LongIdent {
            head,
            typars,
            args: NormalisedArgPats::Pats(args),
        } if typars.is_none() => {
            let name = value_ref(head)?;
            let mut args = args.iter().map(pat).collect::<L<Vec<_>>>()?;
            match args.pop() {
                None => Pat::Name(name),
                Some(last) => Pat::Ctor {
                    name,
                    exprs: args
                        .into_iter()
                        .map(|e| ExprArg::new(e).map_err(|_| NOT_AN_EXPRESSION))
                        .collect::<L<_>>()?,
                    last: Box::new(last),
                },
            }
        }
        P::LongIdent { .. } => return decline("pat: named arguments or type parameters"),
        P::Access { .. } => return decline("pat: access"),
        P::Const(c) => Pat::Const(constant(c)?),
        P::Null => Pat::Null,
        P::Typed { pat: p, ty: t } => Pat::Typed {
            pat: b(p)?,
            ty: ty(t)?,
        },
        P::Tuple {
            is_struct: false,
            elements,
        } => Pat::Tuple(vec2(elements, pat)?),
        P::Tuple { .. } => return decline("pat: struct tuple"),
        P::As { lhs, rhs } => {
            if is_parenthesised_type_test(lhs) {
                // `(:? t) as x` binds `x` at the matched type, `:? t as x` at
                // `t`; the tree's type test under `as` is the second.
                return decline("pat: a parenthesised type test under `as`");
            }
            Pat::As {
                pat: b(lhs)?,
                alias: as_alias(rhs)?,
            }
        }
        P::ArrayOrList { is_array, elements } => {
            let items = elements.iter().map(pat).collect::<L<Vec<_>>>()?;
            if *is_array {
                Pat::Array(items)
            } else {
                Pat::List(items)
            }
        }
        P::Record { fields } => {
            Pat::Record(vec1(fields, |(name, p)| Ok((long_ident(name)?, pat(p)?)))?)
        }
        P::IsInst { ty: t } => Pat::IsInst(ty(t)?),
        P::ListCons { lhs, rhs } => Pat::Cons {
            head: b(lhs)?,
            tail: b(rhs)?,
        },
        P::Ands { pats } => Pat::Ands(vec2(pats, pat)?),
        P::Or { lhs, rhs } => Pat::Or(b(lhs)?, b(rhs)?),
        P::Attrib { .. } => return decline("pat: attributes"),
        P::OptionalVal(_) => return decline("pat: optional"),
        P::QuoteExpr(_) => return decline("pat: quotation"),
        P::FromParseError(_) => return decline("pat: error"),
    })
}

/// Whether `p` is `(_)`, `((_))`, ….
fn is_parenthesised_wildcard(p: &NormalisedPat) -> bool {
    let NormalisedPat::Paren(first) = p else {
        return false;
    };
    let mut inner: &NormalisedPat = first;
    while let NormalisedPat::Paren(next) = inner {
        inner = next;
    }
    matches!(inner, NormalisedPat::Wildcard)
}

/// Whether `p` is `(:? t)`, `((:? t))`, ….
fn is_parenthesised_type_test(p: &NormalisedPat) -> bool {
    let NormalisedPat::Paren(first) = p else {
        return false;
    };
    let mut inner: &NormalisedPat = first;
    while let NormalisedPat::Paren(next) = inner {
        inner = next;
    }
    matches!(inner, NormalisedPat::IsInst { .. })
}

/// What follows `as`: a variable, or from F# 6 another pattern.
fn as_alias<V: Version>(p: &NormalisedPat) -> L<AsAlias<V>> {
    let gate = V::NonVariablePatternsToRightOfAsPatterns::WITNESS;
    if gate.is_none() && matches!(p, NormalisedPat::Paren(_)) {
        // Before F# 6, `p as (x)` is a pattern after `as`, which only F# 6
        // admits; `p as x` is the variable.
        return decline("pat: a pattern after `as` before F# 6");
    }
    let p = pat(p)?;
    if let Pat::Name(name) = &p
        && let Some(only) = name.as_single()
        && let Ok(v) = VarName::new(only.clone())
    {
        return Ok(AsAlias::Var(v));
    }
    let Some(gate) = gate else {
        return decline("pat: a pattern after `as` before F# 6");
    };
    // Both constructors refuse a name spelled as an active pattern's.
    let alias = AliasPat::new(gate, p).map_err(|_| ALIAS_REFUSED)?;
    Ok(AsAlias::Pat(alias))
}

fn ty(t: &NormalisedType) -> L<Type> {
    use NormalisedType as T;
    let b = |t: &NormalisedType| ty(t).map(Box::new);
    Ok(match t {
        T::Paren(inner) => return ty(inner),
        T::LongIdent(path) => Type::Name(entity_ref(path)?),
        T::Anon => Type::Anon,
        T::Var {
            name,
            head_type: false,
        } => Type::Var(typar_name(name)?),
        T::Fun { arg, ret } => Type::Fun {
            arg: b(arg)?,
            ret: b(ret)?,
        },
        T::Tuple {
            is_struct: false,
            path,
        } => {
            let mut items = Vec::new();
            for (i, seg) in path.iter().enumerate() {
                match (i % 2, seg) {
                    (0, NormalisedTupleSegment::Type(t)) => items.push(ty(t)?),
                    (1, NormalisedTupleSegment::Star) => {}
                    _ => return decline("type: measure tuple"),
                }
            }
            Type::Tuple(Vec2::from_vec(items).ok_or(Decline("type: tuple arity"))?)
        }
        T::App {
            type_name,
            type_args,
            ..
        } => {
            let T::LongIdent(head) = &**type_name else {
                return decline("type: application of a non-name");
            };
            Type::App {
                head: entity_ref(head)?,
                args: vec1(type_args, ty)?,
            }
        }
        T::Array { rank, element_type } => Type::Array {
            rank: u8::try_from(*rank)
                .ok()
                .and_then(ArrayRank::new)
                .ok_or(Decline("type: array rank"))?,
            elem: b(element_type)?,
        },
        _ => return decline("type: other"),
    })
}

fn constant(c: &NormalisedConst) -> L<Const> {
    use NormalisedConst as C;
    Ok(match c {
        C::Unit => Const::Unit,
        C::Bool(v) => Const::Bool(*v),
        C::SByte(v) => Const::SByte(*v),
        C::Byte(v) => Const::Byte(*v),
        C::Int16(v) => Const::Int16(*v),
        C::UInt16(v) => Const::UInt16(*v),
        C::Int32(v) => Const::Int32(*v),
        C::UInt32(v) => Const::UInt32(*v),
        C::Int64(v) => Const::Int64(*v),
        C::UInt64(v) => Const::UInt64(*v),
        C::IntPtr(v) => Const::NativeInt(*v),
        C::UIntPtr(v) => Const::UNativeInt(*v),
        C::Single(bits) => Const::Single(Float32(*bits)),
        C::Double(bits) => Const::Double(Float64(*bits)),
        C::Char(v) => Const::Char(*v),
        // The string's kind (verbatim, triple-quoted) is only how it was
        // spelled.
        C::String { value, .. } => Const::String(
            String::from_utf16(value).map_err(|_| Decline("const: lone surrogate in string"))?,
        ),
        C::Bytes { .. } => return decline("const: byte string"),
        C::Decimal(_) => return decline("const: decimal"),
        C::UserNum { .. } => return decline("const: user numeric literal"),
        C::SourceIdentifier { .. } => return decline("const: source identifier"),
        C::Measure { .. } => return decline("const: unit of measure"),
    })
}

/// Why a name the tree has no identifier for has no tree.
const NOT_AN_IDENTIFIER: Decline = Decline("name: not an identifier");

fn ident(s: &str) -> L<Ident> {
    Ident::new(s).map_err(|_| NOT_AN_IDENTIFIER)
}

fn entity_name(s: &str) -> L<EntityName> {
    EntityName::new(ident(s)?).map_err(|_| Decline("name: refused for a type, module or case"))
}

fn entity_path(path: &[String]) -> L<EntityPath> {
    let names = path.iter().map(|s| entity_name(s)).collect::<L<Vec<_>>>()?;
    Vec1::from_vec(names)
        .map(EntityPath)
        .ok_or(Decline("name: empty path"))
}

fn entity_ref(path: &[String]) -> L<EntityRef> {
    match path.split_first() {
        Some((first, rest)) if first == GLOBAL_KEYWORD => long_ident(rest).map(EntityRef::Global),
        _ => long_ident(path).map(EntityRef::Plain),
    }
}

fn value_ref(path: &[String]) -> L<ValueRef> {
    match path.split_first() {
        Some((first, rest)) if first == GLOBAL_KEYWORD => {
            Vec2::from_vec(long_ident(rest)?.0.into_vec())
                .map(ValueRef::Global)
                .ok_or(Decline("name: `global.` with one name after it"))
        }
        _ => long_ident(path).map(ValueRef::Plain),
    }
}

fn long_ident(path: &[String]) -> L<LongIdent> {
    let idents = path.iter().map(|s| ident(s)).collect::<L<Vec<_>>>()?;
    Vec1::from_vec(idents)
        .map(LongIdent)
        .ok_or(Decline("name: empty path"))
}

fn value_name(s: &str) -> L<ValueName> {
    match Ident::new(s) {
        Ok(id) => Ok(ValueName::Ident(id)),
        Err(_) => Operator::new(s)
            .map(ValueName::Operator)
            .map_err(|_| Decline("name: neither identifier nor operator")),
    }
}

fn typar_name(s: &str) -> L<TyparName> {
    TyparName::new(s).map_err(|_| Decline("name: type variable"))
}

fn vec1<A, B>(items: &[A], f: impl Fn(&A) -> L<B>) -> L<Vec1<B>> {
    Vec1::from_vec(items.iter().map(f).collect::<L<Vec<_>>>()?).ok_or(Decline("empty list"))
}

fn vec2<A, B>(items: &[A], f: impl Fn(&A) -> L<B>) -> L<Vec2<B>> {
    Vec2::from_vec(items.iter().map(f).collect::<L<Vec<_>>>()?).ok_or(Decline("short list"))
}

#[cfg(test)]
mod tests {
    use borzoi_print::version::{V5_0, V11_0, Version};

    use super::{Decline, lower_file_strict};
    use crate::common::normalised_ast::normalise_parse;

    fn lowered<V: Version>(src: &str) -> Result<(), Decline> {
        let parse = borzoi_cst::parser::parse(src);
        assert!(parse.errors.is_empty(), "{src:?}: {:?}", parse.errors);
        lower_file_strict::<V>(&normalise_parse(&parse)).map(|_| ())
    }

    #[test]
    fn an_alias_both_constructors_refuse_declines() {
        let src = "let f x = match x with | _ as ``|x+y|`` -> ()\n";
        assert!(lowered::<V11_0>(src).is_err());
    }

    #[test]
    fn a_parenthesised_alias_declines_below_f_sharp_6() {
        let src = "let f x = match x with | _ as (y) -> y\n";
        assert!(lowered::<V5_0>(src).is_err());
        assert_eq!(lowered::<V11_0>(src), Ok(()));
    }

    #[test]
    fn a_parenthesised_wildcard_declines_only_in_a_recursive_group() {
        assert_eq!(lowered::<V11_0>("let (_) = 1\n"), Ok(()));
        assert_eq!(lowered::<V11_0>("let f () = let (_) = 1 in ()\n"), Ok(()));
        assert!(lowered::<V11_0>("let rec (_) = 1\n").is_err());
        assert!(lowered::<V11_0>("let f () = let rec (_) = 1 in ()\n").is_err());
        assert!(lowered::<V11_0>("module rec M =\n    let (_) = 1\n").is_err());
        assert!(lowered::<V11_0>("module rec M =\n    module N =\n        let (_) = 1\n").is_err());
        assert_eq!(lowered::<V11_0>("module rec M =\n    let _ = 1\n"), Ok(()));
    }

    #[test]
    fn a_unit_parameter_in_parentheses_of_its_own_declines() {
        let declined = Err(super::UNIT_PARAMETER_IN_PARENTHESES);
        for src in [
            "let f (()) = 1\n",
            "let f ((())) = 1\n",
            "let f (((()))) = 1\n",
            "let f (x: int) (()) = x\n",
            "let g = fun (()) -> 1\n",
            "let g = fun (x: int) ((())) -> x\n",
            "let Some (()) = Some ()\n",
        ] {
            assert_eq!(lowered::<V11_0>(src), declined, "{src}");
        }
        for src in [
            "let f () = 1\n",
            "let g = fun () -> 1\n",
            "let f ((), (x: int)) = x\n",
            "let f ((()), (x: int)) = x\n",
            "let f (() : unit) = 1\n",
            "let f ((()) : unit) = 1\n",
            "let f ((x: int)) = x\n",
            "let g = fun ((x: int, y: int)) -> x + y\n",
            "let f x = match x with (()) -> 1\n",
            "let (()) = ()\n",
        ] {
            assert_eq!(lowered::<V11_0>(src), Ok(()), "{src}");
        }
    }

    fn lossy(src: &str) -> super::Tally {
        let parse = borzoi_cst::parser::parse(src);
        assert!(parse.errors.is_empty(), "{src:?}: {:?}", parse.errors);
        super::lower_file_lossy::<V11_0>(
            &normalise_parse(&parse),
            Ok(borzoi_print::tree::NoWarn::none()),
        )
        .expect("a file")
        .1
    }

    #[test]
    fn a_recursive_group_drops_only_what_it_refuses() {
        let tally = lossy(
            "namespace rec A\nmodule M =\n    let mutable x = 1\n    let y = 2\n    open System\nnamespace B\ntype T = int\n",
        );
        assert_eq!(
            (tally.kept, tally.dropped.len()),
            (2, 2),
            "{:?}",
            tally.dropped
        );
    }

    /// The later type suffixes the module, so the list F# takes is every
    /// declaration that lowers, whole, though a prefix of it clashes.
    #[test]
    fn a_list_keeps_whole_what_lowers_beside_what_does_not() {
        let tally = lossy(
            "module XException =\n    let v = 1\nexception X\ntype XException = int\nopen type System.Math\n",
        );
        assert_eq!(
            (tally.kept, tally.dropped.clone()),
            (3, vec![Decline("open type")]),
        );
    }

    #[test]
    fn a_namespace_drops_only_its_values() {
        let tally = lossy("namespace N\nlet x = 1\ntype T = int\n");
        assert_eq!(
            (tally.kept, tally.dropped.len()),
            (1, 1),
            "{:?}",
            tally.dropped
        );
    }

    #[test]
    fn a_namespace_takes_unit_only_bare() {
        let tally = lossy("namespace N\ndo (())\n(do ())\n(())\ndo ()\n()\n");
        assert_eq!(
            (tally.kept, tally.dropped.len()),
            (2, 3),
            "{:?}",
            tally.dropped
        );
    }

    #[test]
    fn an_open_after_a_module_in_a_recursive_group_drops_alone() {
        let tally = lossy(
            "module rec M =\n    module N =\n        let y = 1\n    open System\n    let x = 1\n",
        );
        assert_eq!(
            (tally.kept, tally.dropped.len()),
            (2, 1),
            "{:?}",
            tally.dropped
        );
    }

    #[test]
    fn a_declaration_that_redeclares_a_name_drops_alone() {
        let tally = lossy(
            "let x = 1
let x = 2
type T = int
let y = 3
",
        );
        assert_eq!(
            (tally.kept, tally.dropped.len()),
            (3, 1),
            "{:?}",
            tally.dropped
        );
    }

    #[test]
    fn a_module_that_redeclares_a_name_drops_with_its_declarations() {
        let tally = lossy(
            "module M =
    let a = 1
module M =
    let b = 2
    let c = 3
let d = 4
",
        );
        assert_eq!(
            (tally.kept, tally.dropped.len()),
            (2, 2),
            "{:?}",
            tally.dropped
        );
    }
}
