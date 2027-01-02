//! Encode an F# implementation file as specified in `docs/print-wire.md`.
//!
//! The writer matches every variant and names every public field. This lets
//! the compiler flag missing cases when a new variant or field needs an
//! encoding. For private fields, the writer uses the tree's accessors and
//! the reader supplies the corresponding constructor arguments.

use borzoi_print::doc::DocComment;
use borzoi_print::names::{
    EntityPath, EntityRef, Ident, LongIdent, TyparName, ValueName, ValueRef,
};
use borzoi_print::tree::{
    AbstractSlot, Access, Accessors, AndBang, Args, AsAlias, Attribute, Binding, BindingHead, Comp,
    CompClause, CompItem, Const, ConstructorArgs, Context, ExceptionDefn, Expr, FileContents,
    ForDirection, ForSource, Getter, ImplFile, InstanceMember, InterfaceImpl, LetBang, LetBindings,
    ListBody, MatchClause, Member, MemberBody, MemberDefn, ModuleBody, ModuleDecl, NamedArg,
    NamedModule, NamedType, Namespace, NamespaceName, NestedModule, ParamGroup, ParamLabel, Pat,
    Range, RecordField, SelfId, Setter, SlotAccessors, SlotParam, SlotSignature, Stmt, Type,
    TypeAppHead, TypeDefn, TypeExtension, TypeMember, TypeRepr, UnionCase, UnionField, UseBang,
    UseBinding, UseName,
};
use borzoi_print::version::{Gate, LanguageVersion, Version};

use crate::MAX_DEPTH;

/// [`write()`] reached a node beyond the [`MAX_DEPTH`] limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooDeep;

impl std::fmt::Display for TooDeep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the tree exceeds the nesting limit of {MAX_DEPTH} levels"
        )
    }
}

impl std::error::Error for TooDeep {}

/// Encodes a generated F# file, including its target language version.
/// Pass the bytes to [`read()`](crate::read()) to recover the tree.
///
/// Use a thread with [`STACK_BYTES`](crate::STACK_BYTES) of stack for
/// deeply nested files.
///
/// # Errors
///
/// Returns [`TooDeep`] if the tree exceeds [`MAX_DEPTH`] levels.
pub fn write<V: Version>(file: &ImplFile<V>) -> Result<Vec<u8>, TooDeep> {
    let mut w = Writer {
        out: Vec::new(),
        depth: 0,
    };
    w.tag(match V::LANGUAGE {
        LanguageVersion::V4_6 => 0,
        LanguageVersion::V4_7 => 1,
        LanguageVersion::V5_0 => 2,
        LanguageVersion::V6_0 => 3,
        LanguageVersion::V7_0 => 4,
        LanguageVersion::V8_0 => 5,
        LanguageVersion::V9_0 => 6,
        LanguageVersion::V10_0 => 7,
        LanguageVersion::V11_0 => 8,
        LanguageVersion::Preview => 9,
    });
    w.impl_file(file)?;
    Ok(w.out)
}

type Written = Result<(), TooDeep>;

struct Writer {
    out: Vec<u8>,
    /// Number of enclosing nodes that count towards [`MAX_DEPTH`].
    depth: usize,
}

/// Encode the primitive values and track the nesting depth.
impl Writer {
    fn uint(&mut self, mut n: u64) {
        while n >= 0x80 {
            self.out.push((n & 0x7f) as u8 | 0x80);
            n >>= 7;
        }
        self.out.push(n as u8);
    }

    fn sint(&mut self, n: i64) {
        self.uint(((n << 1) ^ (n >> 63)) as u64);
    }

    fn tag(&mut self, tag: u8) {
        self.uint(u64::from(tag));
    }

    fn bool(&mut self, b: bool) {
        self.out.push(u8::from(b));
    }

    fn string(&mut self, s: &str) {
        self.uint(s.len() as u64);
        self.out.extend(s.as_bytes());
    }

    fn list<T>(&mut self, items: &[T], item: impl Fn(&mut Self, &T) -> Written) -> Written {
        self.uint(items.len() as u64);
        items.iter().try_for_each(|i| item(self, i))
    }

    fn option<T>(
        &mut self,
        value: Option<T>,
        write: impl FnOnce(&mut Self, T) -> Written,
    ) -> Written {
        self.bool(value.is_some());
        value.map_or(Ok(()), |v| write(self, v))
    }

    fn enter(&mut self) -> Written {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(TooDeep)
        } else {
            Ok(())
        }
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }
}

/// Files, modules and declarations.
impl Writer {
    fn impl_file<V: Version>(&mut self, file: &ImplFile<V>) -> Written {
        let ImplFile { nowarn, contents } = file;
        self.list(nowarn.numbers(), |w, number| {
            w.uint(u64::from(number.get()));
            Ok(())
        })?;
        match contents {
            FileContents::AnonModule(decls) => {
                self.tag(0);
                self.list(decls.decls(), Self::module_decl)
            }
            FileContents::NamedModule(NamedModule {
                doc,
                attributes,
                access,
                name,
                body,
            }) => {
                self.tag(1);
                self.doc(doc.as_ref())?;
                self.attributes(attributes)?;
                self.access(*access);
                self.entity_path(name);
                self.module_body(body)
            }
            FileContents::Namespaces(sections) => {
                self.tag(2);
                self.list(sections.as_slice(), Self::namespace)
            }
        }
    }

    fn namespace<V: Version>(&mut self, n: &Namespace<V>) -> Written {
        match n.name() {
            NamespaceName::Global => self.tag(0),
            NamespaceName::Named(path) => {
                self.tag(1);
                self.entity_path(path);
            }
        }
        self.module_body(n.body())
    }

    fn module_body<V: Version>(&mut self, body: &ModuleBody<V>) -> Written {
        self.tag(match body {
            ModuleBody::NonRec(_) => 0,
            ModuleBody::Rec(_) => 1,
        });
        self.list(body.decls(), Self::module_decl)
    }

    fn module_decl<V: Version>(&mut self, decl: &ModuleDecl<V>) -> Written {
        self.enter()?;
        match decl {
            ModuleDecl::Let(group) => {
                self.tag(0);
                self.let_bindings(group.bindings())?;
            }
            ModuleDecl::Expr(e) => {
                self.tag(1);
                self.expr(e)?;
            }
            ModuleDecl::Open(name) => {
                self.tag(2);
                self.entity_ref(name);
            }
            ModuleDecl::NestedModule(NestedModule {
                doc,
                attributes,
                access,
                name,
                body,
            }) => {
                self.tag(3);
                self.doc(doc.as_ref())?;
                self.attributes(attributes)?;
                self.access(*access);
                self.string(name.as_str());
                self.module_body(body)?;
            }
            ModuleDecl::ModuleAbbrev { name, target } => {
                self.tag(4);
                self.ident(name);
                self.entity_ref(target);
            }
            ModuleDecl::Types(defs) => {
                self.tag(5);
                self.list(defs.as_slice(), Self::type_defn)?;
            }
            ModuleDecl::Exception(e) => {
                self.tag(6);
                self.exception(e)?;
            }
            ModuleDecl::Extension(extension) => {
                self.tag(7);
                self.type_extension(extension)?;
            }
        }
        self.leave();
        Ok(())
    }

    fn access(&mut self, access: Option<Access>) {
        self.bool(access.is_some());
        if let Some(access) = access {
            self.tag(match access {
                Access::Public => 0,
                Access::Internal => 1,
                Access::Private => 2,
            });
        }
    }

    fn doc(&mut self, doc: Option<&DocComment>) -> Written {
        self.option(doc, |w, doc| {
            match doc {
                DocComment::Text(text) => {
                    w.tag(0);
                    w.string(text.as_str());
                }
                DocComment::Xml(xml) => {
                    w.tag(1);
                    w.string(xml.as_str());
                }
            }
            Ok(())
        })
    }

    fn attributes<V: Version>(&mut self, attributes: &[Attribute<V>]) -> Written {
        self.list(attributes, |w, Attribute { name, args }| {
            w.entity_ref(name);
            w.constructor_args(args)
        })
    }

    fn constructor_args<V: Version>(&mut self, args: &ConstructorArgs<V>) -> Written {
        match args {
            ConstructorArgs::Value(e) => {
                self.tag(0);
                self.expr(e)
            }
            ConstructorArgs::List(args) => {
                self.tag(1);
                self.args(args)
            }
        }
    }

    fn args<V: Version>(&mut self, args: &Args<V>) -> Written {
        match args {
            Args::Positional(es) => {
                self.tag(0);
                self.list(es.as_slice(), Self::expr)
            }
            Args::Named { positional, named } => {
                self.tag(1);
                self.list(positional, Self::expr)?;
                self.list(named.as_slice(), |w, arg| {
                    let NamedArg {
                        name,
                        as_option,
                        value,
                    } = arg;
                    w.ident(name);
                    w.bool(*as_option);
                    w.expr(value)
                })
            }
            Args::Empty => {
                self.tag(2);
                Ok(())
            }
        }
    }

    fn let_bindings<V: Version>(&mut self, bindings: &LetBindings<V>) -> Written {
        match bindings {
            LetBindings::NonRec(b) => {
                self.tag(0);
                self.binding(b)
            }
            LetBindings::Rec(bs) => {
                self.tag(1);
                self.list(bs.as_slice(), Self::binding)
            }
        }
    }

    fn binding<V: Version>(&mut self, b: &Binding<V>) -> Written {
        self.doc(b.doc())?;
        self.attributes(b.attributes())?;
        self.bool(b.is_inline());
        match b.head() {
            BindingHead::Name {
                is_mutable,
                access,
                name,
            } => {
                self.tag(0);
                self.bool(*is_mutable);
                self.access(*access);
                self.value_name(name);
            }
            BindingHead::Function {
                access,
                name,
                params,
            } => {
                self.tag(1);
                self.access(*access);
                self.value_name(name);
                self.list(params.pats().as_slice(), Self::pat)?;
            }
            BindingHead::Pattern(p) => {
                self.tag(2);
                self.pat(p.pat())?;
            }
        }
        self.expr(b.body())
    }
}

/// Type definitions.
impl Writer {
    fn type_defn<V: Version>(&mut self, t: &TypeDefn<V>) -> Written {
        self.doc(t.doc())?;
        self.attributes(t.attributes())?;
        self.access(t.access());
        self.string(t.name().as_str());
        self.typars(t.typars());
        match t.repr() {
            TypeRepr::Abbrev(ty) => {
                self.tag(0);
                self.ty(ty)
            }
            TypeRepr::Record { fields, members } => {
                self.tag(1);
                self.list(fields.as_slice(), Self::record_field)?;
                self.list(members, Self::type_member)
            }
            TypeRepr::Union { cases, members } => {
                self.tag(2);
                self.list(cases.as_slice(), Self::union_case)?;
                self.list(members, Self::type_member)
            }
            TypeRepr::Slots(slots) => {
                self.tag(3);
                self.list(slots.as_slice(), Self::abstract_slot)
            }
        }
    }

    fn record_field<V: Version>(&mut self, field: &RecordField<V>) -> Written {
        let RecordField {
            doc,
            attributes,
            is_mutable,
            name,
            ty,
        } = field;
        self.doc(doc.as_ref())?;
        self.attributes(attributes)?;
        self.bool(*is_mutable);
        self.ident(name);
        self.ty(ty)
    }

    fn union_case(&mut self, case: &UnionCase) -> Written {
        self.doc(case.doc())?;
        self.string(case.name().as_str());
        self.list(case.fields(), Self::union_field)
    }

    fn union_field(&mut self, UnionField { doc, name, ty }: &UnionField) -> Written {
        self.doc(doc.as_ref())?;
        self.option(name.as_ref(), |w, name| {
            w.ident(name);
            Ok(())
        })?;
        self.ty(ty)
    }

    fn exception(&mut self, e: &ExceptionDefn) -> Written {
        self.doc(e.doc())?;
        self.string(e.name().as_str());
        self.list(e.fields(), Self::union_field)
    }

    fn abstract_slot<V: Version>(&mut self, slot: &AbstractSlot<V>) -> Written {
        let AbstractSlot {
            doc,
            attributes,
            name,
            signature,
        } = slot;
        self.doc(doc.as_ref())?;
        self.attributes(attributes)?;
        self.ident(name);
        match signature {
            SlotSignature::Method {
                params,
                return_type,
            } => {
                self.tag(0);
                self.list(params.groups(), |w, group| {
                    w.list(group.as_slice(), Self::slot_param)
                })?;
                self.ty(return_type)
            }
            SlotSignature::Property {
                index,
                accessors,
                ty,
            } => {
                self.tag(1);
                self.list(index.params(), Self::slot_param)?;
                self.tag(match accessors {
                    SlotAccessors::Get => 0,
                    SlotAccessors::Set => 1,
                    SlotAccessors::GetSet => 2,
                });
                self.ty(ty)
            }
        }
    }

    fn slot_param<V: Version>(&mut self, param: &SlotParam<V>) -> Written {
        let SlotParam { label, ty } = param;
        self.option(label.as_ref(), |w, label| {
            let ParamLabel {
                attributes,
                is_optional,
                name,
            } = label;
            w.attributes(attributes)?;
            w.bool(*is_optional);
            w.ident(name);
            Ok(())
        })?;
        self.ty(ty)
    }

    fn type_member<V: Version>(&mut self, member: &TypeMember<V>) -> Written {
        match member {
            TypeMember::Member(member) => {
                self.tag(0);
                self.member(member)
            }
            TypeMember::Interface(implementation) => {
                self.tag(1);
                self.interface_impl(implementation)
            }
        }
    }

    fn interface_impl<V: Version>(&mut self, implementation: &InterfaceImpl<V>) -> Written {
        let InterfaceImpl { interface, members } = implementation;
        self.named_type(interface)?;
        self.list(members, Self::instance_member)
    }

    fn named_type(&mut self, NamedType { name, args }: &NamedType) -> Written {
        self.entity_ref(name);
        self.list(args, Self::ty)
    }

    fn type_extension<V: Version>(&mut self, extension: &TypeExtension<V>) -> Written {
        self.entity_ref(extension.name());
        self.typars(extension.typars());
        self.list(extension.members(), Self::member)
    }

    fn member<V: Version>(&mut self, member: &Member<V>) -> Written {
        match member {
            Member::Static(member) => {
                self.tag(0);
                self.member_defn(member)
            }
            Member::Instance(member) => {
                self.tag(1);
                self.instance_member(member)
            }
        }
    }

    fn instance_member<V: Version>(&mut self, member: &InstanceMember<V>) -> Written {
        let InstanceMember { self_id, member } = member;
        match self_id {
            SelfId::Name(name) => {
                self.tag(0);
                self.ident(name);
            }
            SelfId::Underscore(_) => self.tag(1),
        }
        self.member_defn(member)
    }

    fn member_defn<V: Version>(&mut self, member: &MemberDefn<V>) -> Written {
        let MemberDefn {
            doc,
            attributes,
            name,
            body,
        } = member;
        self.doc(doc.as_ref())?;
        self.attributes(attributes)?;
        self.ident(name);
        match body {
            MemberBody::Expr {
                params,
                return_type,
                expr,
            } => {
                self.tag(0);
                self.list(params.groups(), |w, group| match group {
                    ParamGroup::Unit => {
                        w.tag(0);
                        Ok(())
                    }
                    ParamGroup::Args(args) => {
                        w.tag(1);
                        w.list(args.as_slice(), Self::pat)
                    }
                })?;
                self.option(return_type.as_ref(), Self::ty)?;
                self.expr(expr)
            }
            MemberBody::Accessors(accessors) => {
                self.tag(1);
                self.accessors(accessors)
            }
        }
    }

    fn accessors<V: Version>(&mut self, accessors: &Accessors<V>) -> Written {
        match accessors {
            Accessors::Get(get) => {
                self.tag(0);
                self.getter(get)
            }
            Accessors::Set(set) => {
                self.tag(1);
                self.setter(set)
            }
            Accessors::GetSet { get, set } => {
                self.tag(2);
                self.getter(get)?;
                self.setter(set)
            }
        }
    }

    fn getter<V: Version>(&mut self, getter: &Getter<V>) -> Written {
        let Getter {
            index,
            return_type,
            body,
        } = getter;
        self.list(index.pats(), Self::pat)?;
        self.option(return_type.as_ref(), Self::ty)?;
        self.expr(body)
    }

    fn setter<V: Version>(&mut self, setter: &Setter<V>) -> Written {
        let Setter {
            params,
            return_type,
            body,
        } = setter;
        self.list(params.index(), Self::pat)?;
        self.pat(params.value())?;
        self.option(return_type.as_ref(), Self::ty)?;
        self.expr(body)
    }
}

/// Names and constants.
impl Writer {
    fn ident(&mut self, name: &Ident) {
        self.string(name.as_str());
    }

    fn long_ident(&mut self, path: &LongIdent) {
        self.uint(path.segments().len() as u64);
        path.segments().iter().for_each(|i| self.ident(i));
    }

    fn entity_ref(&mut self, name: &EntityRef) {
        match name {
            EntityRef::Plain(path) => {
                self.tag(0);
                self.long_ident(path);
            }
            EntityRef::Global(path) => {
                self.tag(1);
                self.long_ident(path);
            }
        }
    }

    fn value_ref(&mut self, name: &ValueRef) {
        match name {
            ValueRef::Plain(path) => {
                self.tag(0);
                self.long_ident(path);
            }
            ValueRef::Global(segments) => {
                self.tag(1);
                self.uint(segments.as_slice().len() as u64);
                segments.as_slice().iter().for_each(|i| self.ident(i));
            }
        }
    }

    fn typars(&mut self, typars: &[TyparName]) {
        self.uint(typars.len() as u64);
        typars.iter().for_each(|t| self.string(t.as_str()));
    }

    fn entity_path(&mut self, path: &EntityPath) {
        self.uint(path.segments().len() as u64);
        path.segments().iter().for_each(|n| self.string(n.as_str()));
    }

    fn value_name(&mut self, name: &ValueName) {
        match name {
            ValueName::Ident(i) => {
                self.tag(0);
                self.ident(i);
            }
            ValueName::Operator(op) => {
                self.tag(1);
                self.string(op.as_str());
            }
        }
    }

    fn constant(&mut self, c: &Const) {
        match c {
            Const::Unit => self.tag(0),
            Const::Bool(b) => {
                self.tag(1);
                self.bool(*b);
            }
            Const::SByte(n) => {
                self.tag(2);
                self.sint(i64::from(*n));
            }
            Const::Byte(n) => {
                self.tag(3);
                self.uint(u64::from(*n));
            }
            Const::Int16(n) => {
                self.tag(4);
                self.sint(i64::from(*n));
            }
            Const::UInt16(n) => {
                self.tag(5);
                self.uint(u64::from(*n));
            }
            Const::Int32(n) => {
                self.tag(6);
                self.sint(i64::from(*n));
            }
            Const::UInt32(n) => {
                self.tag(7);
                self.uint(u64::from(*n));
            }
            Const::Int64(n) => {
                self.tag(8);
                self.sint(*n);
            }
            Const::UInt64(n) => {
                self.tag(9);
                self.uint(*n);
            }
            Const::NativeInt(n) => {
                self.tag(10);
                self.sint(*n);
            }
            Const::UNativeInt(n) => {
                self.tag(11);
                self.uint(*n);
            }
            Const::Single(x) => {
                self.tag(12);
                self.out.extend(x.0.to_le_bytes());
            }
            Const::Double(x) => {
                self.tag(13);
                self.out.extend(x.0.to_le_bytes());
            }
            Const::Char(c) => {
                self.tag(14);
                self.uint(u64::from(*c));
            }
            Const::String(s) => {
                self.tag(15);
                self.string(s);
            }
        }
    }
}

/// Expressions.
impl Writer {
    fn expr<V: Version>(&mut self, e: &Expr<V>) -> Written {
        self.enter()?;
        match e {
            Expr::Const(c) => {
                self.tag(0);
                self.constant(c);
            }
            Expr::Null => self.tag(1),
            Expr::Name(name) => {
                self.tag(2);
                self.value_ref(name);
            }
            Expr::OpValue(op) => {
                self.tag(3);
                self.string(op.as_str());
            }
            Expr::App { func, arg } => {
                self.tag(4);
                self.expr(func)?;
                self.expr(arg)?;
            }
            Expr::MethodApp { func, args } => {
                self.tag(5);
                self.expr(func)?;
                self.args(args)?;
            }
            Expr::Prefix { op, arg } => {
                self.tag(6);
                self.string(op.as_str());
                self.expr(arg)?;
            }
            Expr::Infix { op, lhs, rhs } => {
                self.tag(7);
                self.string(op.operator().as_str());
                self.expr(lhs)?;
                self.expr(rhs)?;
            }
            Expr::Tuple(es) => {
                self.tag(8);
                self.list(es.as_slice(), Self::expr)?;
            }
            Expr::List(body) => {
                self.tag(9);
                self.option(body.as_deref(), Self::list_body)?;
            }
            Expr::Array(body) => {
                self.tag(10);
                self.option(body.as_deref(), Self::list_body)?;
            }
            Expr::Record { copy, fields } => {
                self.tag(11);
                self.option(copy.as_deref(), Self::expr)?;
                self.list(fields.as_slice(), |w, (name, e)| {
                    w.long_ident(name);
                    w.expr(e)
                })?;
            }
            Expr::FieldGet { expr, field } => {
                self.tag(12);
                self.expr(expr)?;
                self.ident(field);
            }
            Expr::Set { target, value } => {
                self.tag(13);
                self.value_ref(target);
                self.expr(value)?;
            }
            Expr::Lambda { params, body } => {
                self.tag(14);
                self.list(params.pats().as_slice(), Self::pat)?;
                self.expr(body)?;
            }
            Expr::Function(clauses) => {
                self.tag(15);
                self.list(clauses.as_slice(), Self::match_clause)?;
            }
            Expr::Match { scrutinee, clauses } => {
                self.tag(16);
                self.expr(scrutinee)?;
                self.list(clauses.as_slice(), Self::match_clause)?;
            }
            Expr::IfThenElse {
                cond,
                then_branch,
                else_branch,
            } => {
                self.tag(17);
                self.expr(cond)?;
                self.expr(then_branch)?;
                self.option(else_branch.as_deref(), Self::expr)?;
            }
            Expr::LetIn { bindings, body } => {
                self.tag(18);
                self.let_bindings(bindings.bindings())?;
                self.expr(body)?;
            }
            Expr::Sequential(first, second) => {
                self.tag(19);
                self.expr(first)?;
                self.expr(second)?;
            }
            Expr::Typed { expr, ty } => {
                self.tag(20);
                self.expr(expr)?;
                self.ty(ty)?;
            }
            Expr::TypeTest { expr, ty } => {
                self.tag(21);
                self.expr(expr)?;
                self.ty(ty)?;
            }
            Expr::Upcast { expr, ty } => {
                self.tag(22);
                self.expr(expr)?;
                self.ty(ty)?;
            }
            Expr::Downcast { expr, ty } => {
                self.tag(23);
                self.expr(expr)?;
                self.ty(ty)?;
            }
            Expr::Cons { head, tail } => {
                self.tag(24);
                self.expr(head)?;
                self.expr(tail)?;
            }
            Expr::TryWith { body, clauses } => {
                self.tag(25);
                self.expr(body)?;
                self.list(clauses.as_slice(), Self::match_clause)?;
            }
            Expr::TryFinally { body, finally } => {
                self.tag(26);
                self.expr(body)?;
                self.expr(finally)?;
            }
            Expr::While { cond, body } => {
                self.tag(27);
                self.expr(cond)?;
                self.expr(body)?;
            }
            Expr::For {
                var,
                from,
                direction,
                to,
                body,
            } => {
                self.tag(28);
                self.ident(var);
                self.expr(from)?;
                self.direction(*direction);
                self.expr(to)?;
                self.expr(body)?;
            }
            Expr::ForEach { pat, source, body } => {
                self.tag(29);
                self.pat(pat.pat())?;
                self.for_source(source)?;
                self.expr(body)?;
            }
            Expr::Lazy(e) => {
                self.tag(30);
                self.expr(e)?;
            }
            Expr::Assert(e) => {
                self.tag(31);
                self.expr(e)?;
            }
            Expr::Do(e) => {
                self.tag(32);
                self.expr(e)?;
            }
            Expr::DotLambda { gate: _, path } => {
                self.tag(33);
                self.long_ident(path);
            }
            Expr::Computation { builder, body } => {
                self.tag(34);
                self.expr(builder)?;
                self.comp(body)?;
            }
            Expr::Index { expr, index } => {
                self.tag(35);
                self.expr(expr)?;
                self.expr(index)?;
            }
            Expr::TypeApp { head, args } => {
                self.tag(36);
                self.type_app_head(head)?;
                self.list(args.as_slice(), Self::ty)?;
            }
            Expr::Slice { expr, from, to } => {
                self.tag(37);
                self.expr(expr)?;
                self.option(from.as_deref(), Self::expr)?;
                self.option(to.as_deref(), Self::expr)?;
            }
            Expr::Object(implementation) => {
                self.tag(38);
                self.interface_impl(implementation)?;
            }
            Expr::New { ty, args } => {
                self.tag(39);
                self.named_type(ty)?;
                self.constructor_args(args)?;
            }
        }
        self.leave();
        Ok(())
    }

    fn type_app_head<V: Version>(&mut self, head: &TypeAppHead<V>) -> Written {
        match head {
            TypeAppHead::Name(name) => {
                self.tag(0);
                self.value_ref(name);
            }
            TypeAppHead::Member { expr, name } => {
                self.tag(1);
                self.expr(expr)?;
                self.ident(name);
            }
        }
        Ok(())
    }

    fn match_clause<V: Version>(&mut self, clause: &MatchClause<V>) -> Written {
        let MatchClause { pat, guard, result } = clause;
        self.pat(pat.pat())?;
        self.option(guard.as_ref(), Self::expr)?;
        self.expr(result)
    }

    fn list_body<V: Version>(&mut self, body: &ListBody<V>) -> Written {
        match body {
            ListBody::Elements(es) => {
                self.tag(0);
                self.list(es.as_slice(), Self::expr)
            }
            ListBody::Range(range) => {
                self.tag(1);
                self.range(range)
            }
            ListBody::Comp(comp) => {
                self.tag(2);
                self.comp(comp.comp())
            }
        }
    }

    fn range<V: Version>(&mut self, Range { from, step, to }: &Range<V>) -> Written {
        self.expr(from)?;
        self.option(step.as_ref(), Self::expr)?;
        self.expr(to)
    }

    fn for_source<V: Version>(&mut self, source: &ForSource<V>) -> Written {
        match source {
            ForSource::Expr(e) => {
                self.tag(0);
                self.expr(e)
            }
            ForSource::Range(range) => {
                self.tag(1);
                self.range(range)
            }
        }
    }

    fn direction(&mut self, direction: ForDirection) {
        self.tag(match direction {
            ForDirection::To => 0,
            ForDirection::Downto => 1,
        });
    }
}

/// Computation expressions.
impl Writer {
    fn comp<V: Version, K: Context>(&mut self, comp: &Comp<V, K>) -> Written {
        self.enter()?;
        let Comp { init, last } = comp;
        self.list(init, Self::comp_item)?;
        self.stmt(last)?;
        self.leave();
        Ok(())
    }

    fn comp_item<V: Version, K: Context>(&mut self, item: &CompItem<V, K>) -> Written {
        match item {
            CompItem::Stmt(s) => {
                self.tag(0);
                self.stmt(s)
            }
            CompItem::Let(bindings) => {
                self.tag(1);
                self.let_bindings(bindings.bindings())
            }
            CompItem::Use(UseBinding { doc, name, value }) => {
                self.tag(2);
                self.doc(doc.as_ref())?;
                self.use_name(name);
                self.expr(value)
            }
            CompItem::LetBang(let_bang) => {
                self.tag(3);
                self.let_bang(let_bang)
            }
            CompItem::UseBang(UseBang {
                gate: _,
                name,
                value,
            }) => {
                self.tag(4);
                self.use_name(name);
                self.expr(value)
            }
        }
    }

    fn use_name<G: Gate>(&mut self, name: &UseName<G>) {
        match name {
            UseName::Named(name) => {
                self.tag(0);
                self.value_name(name);
            }
            UseName::Discard(_) => self.tag(1),
        }
    }

    fn let_bang<V: Version, K: Context>(&mut self, b: &LetBang<V, K>) -> Written {
        self.pat(b.pat())?;
        self.expr(b.value())?;
        self.list(
            b.ands(),
            |w,
             AndBang {
                 gate: _,
                 pat,
                 value,
             }| {
                w.pat(pat)?;
                w.expr(value)
            },
        )
    }

    fn comp_clause<V: Version, K: Context>(&mut self, clause: &CompClause<V, K>) -> Written {
        let CompClause { pat, guard, body } = clause;
        self.pat(pat.pat())?;
        self.option(guard.as_ref(), Self::expr)?;
        self.comp(body)
    }

    fn stmt<V: Version, K: Context>(&mut self, s: &Stmt<V, K>) -> Written {
        match s {
            Stmt::Expr(e) => {
                self.tag(0);
                self.expr(e.expr())
            }
            Stmt::DoBang { gate: _, expr } => {
                self.tag(1);
                self.expr(expr)
            }
            Stmt::Return { gate: _, expr } => {
                self.tag(2);
                self.expr(expr)
            }
            Stmt::ReturnFrom { gate: _, expr } => {
                self.tag(3);
                self.expr(expr)
            }
            Stmt::Yield(e) => {
                self.tag(4);
                self.expr(e)
            }
            Stmt::YieldFrom(e) => {
                self.tag(5);
                self.expr(e)
            }
            Stmt::IfThenElse {
                cond,
                then_branch,
                else_branch,
            } => {
                self.tag(6);
                self.expr(cond)?;
                self.comp(then_branch)?;
                self.option(else_branch.as_deref(), Self::comp)
            }
            Stmt::Match { scrutinee, clauses } => {
                self.tag(7);
                self.expr(scrutinee)?;
                self.list(clauses.as_slice(), Self::comp_clause)
            }
            Stmt::MatchBang {
                gate: _,
                scrutinee,
                clauses,
            } => {
                self.tag(8);
                self.expr(scrutinee)?;
                self.list(clauses.as_slice(), Self::comp_clause)
            }
            Stmt::While { cond, body } => {
                self.tag(9);
                self.expr(cond)?;
                self.comp(body)
            }
            Stmt::WhileBang {
                gate: _,
                bang: _,
                cond,
                body,
            } => {
                self.tag(10);
                self.expr(cond)?;
                self.comp(body)
            }
            Stmt::For {
                var,
                from,
                direction,
                to,
                body,
            } => {
                self.tag(11);
                self.ident(var);
                self.expr(from)?;
                self.direction(*direction);
                self.expr(to)?;
                self.comp(body)
            }
            Stmt::ForEach { pat, source, body } => {
                self.tag(12);
                self.pat(pat.pat())?;
                self.for_source(source)?;
                self.comp(body)
            }
            Stmt::TryWith {
                gate: _,
                body,
                clauses,
            } => {
                self.tag(13);
                self.comp(body)?;
                self.list(clauses.as_slice(), Self::comp_clause)
            }
            Stmt::TryFinally { body, finally } => {
                self.tag(14);
                self.comp(body)?;
                self.expr(finally)
            }
        }
    }
}

/// Patterns and types.
impl Writer {
    fn pat<V: Version>(&mut self, p: &Pat<V>) -> Written {
        self.enter()?;
        match p {
            Pat::Wildcard => self.tag(0),
            Pat::Name(name) => {
                self.tag(1);
                self.value_ref(name);
            }
            Pat::Ctor { name, exprs, last } => {
                self.tag(2);
                self.value_ref(name);
                self.list(exprs, |w, e| w.pat(e.pat()))?;
                self.pat(last)?;
            }
            Pat::Const(c) => {
                self.tag(3);
                self.constant(c);
            }
            Pat::Null => self.tag(4),
            Pat::Tuple(ps) => {
                self.tag(5);
                self.list(ps.as_slice(), Self::pat)?;
            }
            Pat::List(ps) => {
                self.tag(6);
                self.list(ps, Self::pat)?;
            }
            Pat::Array(ps) => {
                self.tag(7);
                self.list(ps, Self::pat)?;
            }
            Pat::Cons { head, tail } => {
                self.tag(8);
                self.pat(head)?;
                self.pat(tail)?;
            }
            Pat::Typed { pat, ty } => {
                self.tag(9);
                self.pat(pat)?;
                self.ty(ty)?;
            }
            Pat::As { pat, alias } => {
                self.tag(10);
                self.pat(pat)?;
                match alias {
                    AsAlias::Var(v) => {
                        self.tag(0);
                        self.string(v.as_str());
                    }
                    AsAlias::Pat(a) => {
                        self.tag(1);
                        self.pat(a.pat())?;
                    }
                }
            }
            Pat::Or(l, r) => {
                self.tag(11);
                self.pat(l)?;
                self.pat(r)?;
            }
            Pat::Ands(ps) => {
                self.tag(12);
                self.list(ps.as_slice(), Self::pat)?;
            }
            Pat::Record(fields) => {
                self.tag(13);
                self.list(fields.as_slice(), |w, (name, p)| {
                    w.long_ident(name);
                    w.pat(p)
                })?;
            }
            Pat::IsInst(ty) => {
                self.tag(14);
                self.ty(ty)?;
            }
        }
        self.leave();
        Ok(())
    }

    fn ty(&mut self, ty: &Type) -> Written {
        self.enter()?;
        match ty {
            Type::Name(name) => {
                self.tag(0);
                self.entity_ref(name);
            }
            Type::App { head, args } => {
                self.tag(1);
                self.entity_ref(head);
                self.list(args.as_slice(), Self::ty)?;
            }
            Type::Var(t) => {
                self.tag(2);
                self.string(t.as_str());
            }
            Type::Fun { arg, ret } => {
                self.tag(3);
                self.ty(arg)?;
                self.ty(ret)?;
            }
            Type::Tuple(ts) => {
                self.tag(4);
                self.list(ts.as_slice(), Self::ty)?;
            }
            Type::Array { rank, elem } => {
                self.tag(5);
                self.uint(u64::from(rank.get()));
                self.ty(elem)?;
            }
            Type::Anon => self.tag(6),
        }
        self.leave();
        Ok(())
    }
}
