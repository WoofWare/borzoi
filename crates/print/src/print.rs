//! Layout rules for printing F# source.
//!
//! Parentheses usually make grouping explicit. For example, the result of
//! `if c then a else b` can be the first expression in a sequence. Without
//! parentheses, F# would read the rest of the sequence as part of `else`.
//!
//! In computation expressions, F# uses line breaks and indentation to tell
//! where one statement ends and the next begins. We leave control statements
//! unparenthesised and line up the start of each statement. For expressions
//! that look like statements, see [`crate::tree::needs_parentheses`].
//!
//! Indent a multiline expression relative to its parent. Aligning it with
//! the end of a long line would repeat the width of that line on every
//! subsequent line. A chain of calls, sequences or `let … in` expressions
//! uses a single indentation level. Nested operators such as `+` and `::`
//! can add a level at each step.

use crate::doc::DocComment;
use crate::names::{
    EntityPath, EntityRef, Ident, LongIdent, Operator, PrefixOperator, TyparName, ValueName,
    ValueRef,
};
use crate::tree::{
    AbstractSlot, Access, Accessors, Args, AsAlias, Attribute, Binding, BindingHead, Comp,
    CompClause, CompItem, Const, ConstructorArgs, Context, Expr, FileContents, ForDirection,
    ForSource, ImplFile, InstanceMember, InterfaceImpl, LetBindings, ListBody, MatchClause, Member,
    MemberBody, MemberDefn, ModuleDecl, NamedType, NamespaceName, NestedModule, ParamGroup, Pat,
    Range, SelfId, SlotAccessors, SlotParam, SlotSignature, Stmt, Type, TypeAppHead, TypeDefn,
    TypeMember, TypeRepr, UnionField, UseName, needs_parentheses,
};
use crate::version::{Gate, Version};

/// Renders an implementation file as F# source code.
///
/// Expect extra parentheses and explicit keywords such as `let … in` and
/// `do … done`. They preserve the grouping you chose when you built the
/// tree. The printer doesn't resolve names or check types.
///
/// Deeply nested trees can use a lot of stack space. Indentation can also
/// make the output grow quadratically. For example, each nested `else if`
/// can add indentation to every line of the remaining branches.
pub fn print_impl_file<V: Version>(file: &ImplFile<V>) -> String {
    print_file(file, 64).out
}

/// Exercises the line breaks in [`print_impl_file`] for round-trip tests.
/// Even a single name gets its own line wherever the layout allows it.
#[doc(hidden)]
pub fn print_impl_file_with_every_break<V: Version>(file: &ImplFile<V>) -> String {
    print_file(file, 0).out
}

/// Inspect at most `one_line_nodes` nodes to decide whether an expression
/// fits on one line. Set the limit to zero to force every optional break.
fn print_file<V: Version>(file: &ImplFile<V>, one_line_nodes: usize) -> Printer {
    let mut p = Printer {
        out: String::new(),
        counted: 0,
        column_at_counted: 0,
        home: 0,
        one_line_nodes,
        breaks: 0,
        #[cfg(test)]
        scanned: 0,
    };
    for number in file.nowarn.numbers() {
        // F# obeys a directive from its line on, and before F# 9 it rejects a
        // number without quotes.
        p.out.push_str(&format!("#nowarn \"{}\"\n", number.get()));
    }
    match &file.contents {
        FileContents::AnonModule(decls) => p.decls(decls.decls(), 0),
        FileContents::NamedModule(m) => {
            p.doc_lines(m.doc.as_ref());
            p.own_line_attributes(&m.attributes);
            p.out.push_str("module");
            p.access(m.access);
            if m.body.is_rec() {
                p.out.push_str(" rec");
            }
            p.out.push(' ');
            p.entity_path(&m.name);
            p.out.push('\n');
            p.decls(m.body.decls(), 0);
        }
        FileContents::Namespaces(namespaces) => {
            for ns in namespaces.as_slice() {
                p.out.push_str("namespace");
                if ns.body().is_rec() {
                    p.out.push_str(" rec");
                }
                p.out.push(' ');
                match ns.name() {
                    NamespaceName::Global => p.out.push_str("global"),
                    NamespaceName::Named(name) => p.entity_path(name),
                }
                p.out.push('\n');
                p.decls(ns.body().decls(), 0);
            }
        }
    }
    p
}

struct Printer {
    out: String,
    /// Byte offset up to which [`Printer::column`] has counted.
    counted: usize,
    /// Column at `counted`. Repeated calls only scan newly written text.
    column_at_counted: usize,
    /// Starting column of the current declaration, statement or expression.
    /// Continuation lines start here or two columns further in.
    home: usize,
    /// Maximum number of nodes to inspect in one call to [`Printer::on_one_line`].
    one_line_nodes: usize,
    /// Number of line breaks inserted by [`Printer::newline_at`].
    breaks: usize,
    /// How many bytes [`Printer::column`] has scanned in all.
    #[cfg(test)]
    scanned: usize,
}

impl Printer {
    /// Indent a declaration by two spaces per level of nesting.
    fn indent(&mut self, depth: usize) {
        for _ in 0..depth {
            self.out.push_str("  ");
        }
        self.home = 2 * depth;
    }

    /// Use the current column as the starting column while `write` runs.
    fn starting_here(&mut self, write: impl FnOnce(&mut Self)) {
        self.starting_after(0, write);
    }

    /// Like [`Printer::starting_here`], but allow a prefix of `width` columns
    /// that F# requires on the same line as the text that follows.
    fn starting_after(&mut self, width: usize, write: impl FnOnce(&mut Self)) {
        // A wide prefix, such as a named argument and its `=`, adds its
        // width to every continuation line. The assertion catches places
        // where we could have broken the line before the prefix instead.
        let here = self.column();
        let home = std::mem::replace(&mut self.home, here);
        let breaks = self.breaks;
        write(self);
        // `let rec [<` is the widest of the keywords and brackets.
        debug_assert!(
            self.breaks == breaks || here <= home + width + 10,
            "lines broken {here} columns in, from something at {home}"
        );
        self.home = home;
    }

    /// Start a new line two spaces in if the contents might span several
    /// lines and we've already written something on this line.
    fn block(&mut self, on_one_line: bool, write: impl FnOnce(&mut Self)) {
        if !on_one_line && self.column() > self.home {
            self.newline_at(self.home + 2);
        }
        self.starting_here(write);
    }

    /// Returns `true` only if `e` is certain to fit on one line.
    /// Running out of nodes to inspect counts as `false`.
    fn on_one_line<V: Version>(&self, e: &Expr<V>) -> bool {
        // The fixed budget keeps the total work linear even if we ask
        // this question about every subtree.
        let mut budget = self.one_line_nodes;
        one_line(e, &mut budget)
    }

    fn comp_on_one_line<V: Version, K: Context>(&self, c: &Comp<V, K>) -> bool {
        let mut budget = self.one_line_nodes;
        comp_on_one_line(c, &mut budget)
    }

    fn args_on_one_line<V: Version>(&self, args: &Args<V>) -> bool {
        let mut budget = self.one_line_nodes;
        arg_values(args).all(|e| one_line(e, &mut budget))
    }

    fn attributes_on_one_line<V: Version>(&self, attrs: &[Attribute<V>]) -> bool {
        let mut budget = self.one_line_nodes;
        attrs.iter().all(|a| match &a.args {
            ConstructorArgs::Value(e) => one_line(e, &mut budget),
            ConstructorArgs::List(args) => arg_values(args).all(|e| one_line(e, &mut budget)),
        })
    }

    // ---- declarations: one per line, at `depth` ----

    fn decls<V: Version>(&mut self, decls: &[ModuleDecl<V>], depth: usize) {
        for decl in decls {
            self.decl(decl, depth);
        }
    }

    fn decl<V: Version>(&mut self, decl: &ModuleDecl<V>, depth: usize) {
        if let ModuleDecl::NestedModule(m) = decl {
            return self.nested_module(m, depth);
        }
        self.indent(depth);
        match decl {
            ModuleDecl::Let(bindings) => self.let_bindings(bindings.bindings()),
            // `()` and `do ()` bare: a namespace takes them, and refuses them
            // parenthesised (FS0201).
            ModuleDecl::Expr(Expr::Const(Const::Unit)) => self.out.push_str("()"),
            ModuleDecl::Expr(Expr::Do(e)) if matches!(**e, Expr::Const(Const::Unit)) => {
                self.out.push_str("do ()")
            }
            ModuleDecl::Expr(e) => self.expr(e),
            ModuleDecl::Open(target) => {
                self.out.push_str("open ");
                self.entity_ref(target);
            }
            ModuleDecl::NestedModule(_) => unreachable!("printed above"),
            ModuleDecl::ModuleAbbrev { name, target } => {
                self.out.push_str("module ");
                self.ident(name);
                self.out.push_str(" = ");
                self.entity_ref(target);
            }
            ModuleDecl::Types(defns) => {
                for (i, defn) in defns.as_slice().iter().enumerate() {
                    if i > 0 {
                        self.out.push('\n');
                        self.indent(depth);
                    }
                    self.doc_lines(defn.doc());
                    self.out.push_str(if i > 0 { "and" } else { "type" });
                    self.type_defn(defn, depth);
                }
            }
            ModuleDecl::Extension(e) => {
                self.out.push_str("type ");
                self.entity_ref(e.name());
                self.typars(e.typars());
                self.members(e.members(), depth, |p, m, _| p.member(m));
            }
            ModuleDecl::Exception(exn) => {
                self.doc_lines(exn.doc());
                self.out.push_str("exception ");
                self.case(exn.name().ident(), exn.fields());
            }
        }
        self.out.push('\n');
    }

    fn nested_module<V: Version>(&mut self, m: &NestedModule<V>, depth: usize) {
        self.indent(depth);
        self.doc_lines(m.doc.as_ref());
        self.own_line_attributes(&m.attributes);
        self.out.push_str("module");
        self.access(m.access);
        if m.body.is_rec() {
            self.out.push_str(" rec");
        }
        self.out.push(' ');
        self.ident(m.name.ident());
        if m.body.decls().is_empty() {
            self.out.push_str(" = begin end\n");
        } else {
            self.out.push_str(" =\n");
            self.decls(m.body.decls(), depth + 1);
        }
    }

    /// The column of the next character, in UTF-16 code units as F# counts them.
    fn column(&mut self) -> usize {
        let fresh = &self.out[self.counted..];
        #[cfg(test)]
        {
            self.scanned += fresh.len();
        }
        self.column_at_counted = match fresh.rfind('\n') {
            Some(i) => fresh[i + 1..].encode_utf16().count(),
            None => self.column_at_counted + fresh.encode_utf16().count(),
        };
        self.counted = self.out.len();
        self.column_at_counted
    }

    /// Print a `let` or `let rec` group, aligning each `and` with the `let`.
    fn let_bindings<V: Version>(&mut self, bindings: &LetBindings<V>) {
        // F# still expects the previous binding's body to continue if
        // `and` appears on the same line.
        match bindings {
            LetBindings::NonRec(b) => {
                self.doc_lines(b.doc());
                self.out.push_str("let");
                self.binding(b);
            }
            LetBindings::Rec(bs) => {
                for (i, b) in bs.as_slice().iter().enumerate() {
                    if i > 0 {
                        self.newline_at(self.home);
                    }
                    self.doc_lines(b.doc());
                    self.out.push_str(if i > 0 { "and" } else { "let rec" });
                    self.binding(b);
                }
            }
        }
    }

    /// A binding after its `let`/`and` keyword: ` [attrs] [inline] head = body`.
    fn binding<V: Version>(&mut self, b: &Binding<V>) {
        self.attributes(b.attributes());
        if b.is_inline() {
            self.out.push_str(" inline");
        }
        match b.head() {
            BindingHead::Name {
                is_mutable,
                access,
                name,
            } => {
                if *is_mutable {
                    self.out.push_str(" mutable");
                }
                self.access(*access);
                self.out.push(' ');
                self.value_name(name);
            }
            BindingHead::Function {
                access,
                name,
                params,
            } => {
                self.access(*access);
                self.out.push(' ');
                self.value_name(name);
                for p in params.pats().as_slice() {
                    self.out.push(' ');
                    self.parameter(p);
                }
            }
            // `_` bare, as F# refuses a parenthesised head in a recursive
            // group (FS3521).
            BindingHead::Pattern(p) if matches!(p.pat(), Pat::Wildcard) => self.out.push_str(" _"),
            BindingHead::Pattern(p) => {
                self.out.push(' ');
                self.pat(p.pat());
            }
        }
        self.out.push_str(" = ");
        self.binding_body(b.body());
    }

    /// Print the right-hand side of a binding.
    fn binding_body<V: Version>(&mut self, body: &Expr<V>) {
        // F# gets a compiled method's parameter names from a lambda
        // immediately after `=`. Parentheses can make it invent a name
        // for a parameter that is a pattern.
        match body {
            Expr::Lambda { .. } => self.block(self.on_one_line(body), |p| p.expr_bare(body)),
            _ => self.expr(body),
        }
    }

    /// `<'a, 'b>`, or nothing.
    fn typars(&mut self, typars: &[TyparName]) {
        if typars.is_empty() {
            return;
        }
        self.out.push('<');
        for (i, t) in typars.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.typar(t);
        }
        self.out.push('>');
    }

    /// Enclose a nonempty list of members in `with … end`. Call `member`
    /// once per member with the depth at which it should print.
    fn members<M>(
        &mut self,
        members: &[M],
        depth: usize,
        mut member: impl FnMut(&mut Self, &M, usize),
    ) {
        // Without `with … end`, F# expects members to line up with the
        // first field or union case and can report FS0010.
        if members.is_empty() {
            return;
        }
        self.out.push('\n');
        self.indent(depth + 1);
        self.out.push_str("with\n");
        for m in members {
            self.indent(depth + 2);
            member(self, m, depth + 2);
            self.out.push('\n');
        }
        self.indent(depth + 1);
        self.out.push_str("end");
    }

    /// A definition after its `type`/`and` keyword.
    fn type_defn<V: Version>(&mut self, d: &TypeDefn<V>, depth: usize) {
        self.attributes(d.attributes());
        self.access(d.access());
        self.out.push(' ');
        self.ident(d.name().ident());
        self.typars(d.typars());
        self.out.push_str(" =");
        match d.repr() {
            TypeRepr::Abbrev(ty) => {
                self.out.push(' ');
                self.ty(ty);
            }
            TypeRepr::Record { fields, .. } => {
                // A doc comment has to be at the start of a line, so if any field has one, start
                // a line for every field.
                let has_doc = fields.as_slice().iter().any(|f| f.doc.is_some());
                let one_line = !has_doc
                    && (fields.as_slice().iter())
                        .all(|f| self.attributes_on_one_line(&f.attributes));
                self.out.push(' ');
                self.block(one_line, |p| {
                    p.out.push_str("{ ");
                    p.starting_here(|p| {
                        p.separated(fields.as_slice(), "; ", |p, f| {
                            if has_doc {
                                p.newline_at(p.home);
                                p.doc_lines(f.doc.as_ref());
                            }
                            p.leading_attributes(&f.attributes);
                            if f.is_mutable {
                                p.out.push_str("mutable ");
                            }
                            p.ident(&f.name);
                            p.out.push_str(" : ");
                            p.ty(&f.ty);
                        })
                    });
                    p.out.push_str(" }");
                });
            }
            TypeRepr::Union { cases, .. } => {
                let has_doc = cases.as_slice().iter().any(|case| {
                    case.doc().is_some() || case.fields().iter().any(|f| f.doc.is_some())
                });
                for case in cases.as_slice() {
                    if has_doc {
                        self.newline_at(self.home + 2);
                    } else {
                        self.out.push(' ');
                    }
                    self.starting_here(|p| {
                        p.doc_lines(case.doc());
                        p.out.push_str("| ");
                        p.case(case.name().ident(), case.fields());
                    });
                }
            }
            TypeRepr::Slots(slots) => {
                for slot in slots.as_slice() {
                    self.out.push('\n');
                    self.indent(depth + 1);
                    self.abstract_slot(slot);
                }
            }
        }
        self.members(d.repr().members(), depth, |p, m, depth| match m {
            TypeMember::Member(m) => p.member(m),
            TypeMember::Interface(i) => p.interface_impl(i, depth),
        });
    }

    /// Print an abstract member signature. Parenthesise each parameter
    /// type and the return type separately.
    fn abstract_slot<V: Version>(&mut self, slot: &AbstractSlot<V>) {
        // A tuple can be one argument. A function can be the return
        // type. Removing parentheses can add parameters in either case.
        self.doc_lines(slot.doc.as_ref());
        self.own_line_attributes(&slot.attributes);
        self.out.push_str("abstract ");
        self.ident(&slot.name);
        self.out.push_str(" : ");
        match &slot.signature {
            SlotSignature::Method {
                params,
                return_type,
            } => {
                for group in params.groups() {
                    self.slot_params(group.as_slice());
                }
                self.ty(return_type);
            }
            SlotSignature::Property {
                index,
                accessors,
                ty,
            } => {
                let index = index.params();
                if !index.is_empty() {
                    self.slot_params(index);
                }
                self.ty(ty);
                self.out.push_str(match (accessors, index) {
                    (SlotAccessors::Get, []) => "",
                    // Without this it would be a method.
                    (SlotAccessors::Get, _) => " with get",
                    (SlotAccessors::Set, _) => " with set",
                    (SlotAccessors::GetSet, _) => " with get, set",
                });
            }
        }
    }

    /// Print `a : int * b : int -> `, one group of parameters.
    fn slot_params<V: Version>(&mut self, group: &[SlotParam<V>]) {
        // F# holds the parameters after a line broken in a group to its
        // column, so one after a `*` starts further in than the next group.
        let home = self.home;
        for (i, param) in group.iter().enumerate() {
            if i > 0 {
                self.out.push_str(" * ");
                self.home = home + 2;
            }
            self.slot_param(param);
        }
        self.home = home;
        self.out.push_str(" -> ");
    }

    fn slot_param<V: Version>(&mut self, param: &SlotParam<V>) {
        if let Some(label) = &param.label {
            self.leading_attributes(&label.attributes);
            if label.is_optional {
                self.out.push('?');
            }
            self.ident(&label.name);
            self.out.push_str(" : ");
        }
        self.ty(&param.ty);
    }

    fn member<V: Version>(&mut self, member: &Member<V>) {
        match member {
            Member::Static(m) => {
                self.doc_lines(m.doc.as_ref());
                self.own_line_attributes(&m.attributes);
                self.out.push_str("static member ");
                self.member_defn(m);
            }
            Member::Instance(m) => self.instance_member(m),
        }
    }

    fn instance_member<V: Version>(
        &mut self,
        InstanceMember { self_id, member }: &InstanceMember<V>,
    ) {
        self.doc_lines(member.doc.as_ref());
        self.own_line_attributes(&member.attributes);
        self.out.push_str("member ");
        match self_id {
            SelfId::Name(name) => self.ident(name),
            SelfId::Underscore(_) => self.out.push('_'),
        }
        self.out.push('.');
        self.member_defn(member);
    }

    /// Print an interface implementation. Omit `with … end` if it has no members.
    fn interface_impl<V: Version>(&mut self, i: &InterfaceImpl<V>, depth: usize) {
        self.out.push_str("interface ");
        self.named_type(&i.interface);
        if i.members.is_empty() {
            return;
        }
        self.out.push_str(" with\n");
        for member in &i.members {
            self.indent(depth + 1);
            self.instance_member(member);
            self.out.push('\n');
        }
        self.indent(depth);
        self.out.push_str("end");
    }

    fn named_type(&mut self, i: &NamedType) {
        self.entity_ref(&i.name);
        if !i.args.is_empty() {
            self.type_args(&i.args);
        }
    }

    /// A member from its name on.
    fn member_defn<V: Version>(&mut self, m: &MemberDefn<V>) {
        self.ident(&m.name);
        match &m.body {
            MemberBody::Expr {
                params,
                return_type,
                expr,
            } => {
                for group in params.groups() {
                    self.out.push(' ');
                    self.param_group(group);
                }
                self.member_result(return_type.as_ref(), expr);
            }
            MemberBody::Accessors(accessors) => {
                self.newline_at(self.home + 2);
                self.starting_here(|p| p.accessors(accessors));
            }
        }
    }

    /// Print ` : ty = body`.
    fn member_result<V: Version>(&mut self, return_type: Option<&Type>, body: &Expr<V>) {
        if let Some(ty) = return_type {
            self.out.push_str(" : ");
            self.ty(ty);
        }
        self.out.push_str(" = ");
        self.expr(body);
    }

    /// Print `with get … = …` and `and set … = …`, each on a line of its own.
    fn accessors<V: Version>(&mut self, accessors: &Accessors<V>) {
        let (get, set) = match accessors {
            Accessors::Get(get) => (Some(get), None),
            Accessors::Set(set) => (None, Some(set)),
            Accessors::GetSet { get, set } => (Some(get), Some(set)),
        };
        self.out.push_str("with ");
        // F# compares the lines of a body with the column of `get` or `set`,
        // which is further in than the `with` or `and` before it.
        if let Some(get) = get {
            self.starting_here(|p| {
                p.out.push_str("get (");
                p.separated(get.index.pats(), ", ", Self::pat);
                p.out.push(')');
                p.member_result(get.return_type.as_ref(), &get.body);
            });
            if set.is_some() {
                self.newline_at(self.home);
                self.out.push_str("and ");
            }
        }
        if let Some(set) = set {
            self.starting_here(|p| {
                p.out.push_str("set (");
                if !set.params.index().is_empty() {
                    p.separated(set.params.index(), ", ", Self::pat);
                    p.out.push_str(") (");
                }
                p.pat(set.params.value());
                p.out.push(')');
                p.member_result(set.return_type.as_ref(), &set.body);
            });
        }
    }

    /// Print a parameter group. For example, `((a, b))` takes one tuple
    /// and `(())` takes one value of type `unit`.
    fn param_group<V: Version>(&mut self, group: &ParamGroup<V>) {
        match group {
            ParamGroup::Unit => self.out.push_str("()"),
            ParamGroup::Args(args) => {
                self.out.push('(');
                self.separated(args.as_slice(), ", ", Self::pat);
                self.out.push(')');
            }
        }
    }

    /// A union case or an exception, `name of fields`.
    fn case(&mut self, name: &Ident, fields: &[UnionField]) {
        // As in a record, if any field has a doc comment, start a line for every
        // field.
        let has_doc = fields.iter().any(|field| field.doc.is_some());
        self.ident(name);
        for (i, field) in fields.iter().enumerate() {
            self.out.push_str(if i == 0 { " of " } else { " * " });
            if has_doc {
                self.newline_at(self.home + 4);
            }
            self.starting_here(|p| {
                p.doc_lines(field.doc.as_ref());
                if let Some(name) = &field.name {
                    p.ident(name);
                    p.out.push_str(" : ");
                }
                p.ty(&field.ty);
            });
        }
    }

    /// ` [<A; B(arg)>]`, or nothing.
    fn attributes<V: Version>(&mut self, attrs: &[Attribute<V>]) {
        if attrs.is_empty() {
            return;
        }
        self.out.push(' ');
        self.starting_here(|p| p.attribute_list(attrs));
    }

    /// `[<A; B(arg)>] `, or nothing.
    fn leading_attributes<V: Version>(&mut self, attrs: &[Attribute<V>]) {
        if attrs.is_empty() {
            return;
        }
        self.block(self.attributes_on_one_line(attrs), |p| {
            p.attribute_list(attrs)
        });
        self.out.push(' ');
    }

    /// Print a doc comment above the declaration that follows, which starts in
    /// the current column.
    fn doc_lines(&mut self, doc: Option<&DocComment>) {
        let Some(doc) = doc else { return };
        // F# warns about a comment after other text on its line (FS3879), such as
        // the `(` before a `let` in an expression.
        let before = self.out.trim_end_matches(' ');
        if !before.is_empty() && !before.ends_with('\n') {
            self.newline_at(self.home);
        }
        for line in doc.lines() {
            self.out.push_str("///");
            if !line.is_empty() {
                // Without the space, a line that starts with `/` would make this
                // an ordinary comment.
                self.out.push(' ');
                self.out.push_str(line);
            }
            self.newline_after_text(self.home);
        }
    }

    /// Put any attributes on a line above the module, member or abstract slot.
    fn own_line_attributes<V: Version>(&mut self, attrs: &[Attribute<V>]) {
        // F# uses the column of the member keyword to check indentation. After
        // `module`, F# can misread a `let` inside an attribute argument.
        if attrs.is_empty() {
            return;
        }
        self.attribute_list(attrs);
        self.newline_at(self.home);
    }

    /// `[<A; B(arg)>]`.
    fn attribute_list<V: Version>(&mut self, attrs: &[Attribute<V>]) {
        self.out.push_str("[<");
        self.starting_here(|p| {
            p.separated(attrs, "; ", |p, a| {
                p.entity_ref(&a.name);
                match &a.args {
                    ConstructorArgs::List(Args::Empty) => {}
                    // `argument` parenthesises, so this is `A(arg)`.
                    ConstructorArgs::Value(e) => p.argument(e),
                    ConstructorArgs::List(args) => p.args(args),
                }
            })
        });
        self.out.push_str(">]");
    }

    /// ` private`, or nothing.
    fn access(&mut self, access: Option<Access>) {
        self.out.push_str(match access {
            None => "",
            Some(Access::Public) => " public",
            Some(Access::Internal) => " internal",
            Some(Access::Private) => " private",
        });
    }

    // ---- expressions: each `(…)`, and a line of its own if it breaks lines ----

    fn expr<V: Version>(&mut self, e: &Expr<V>) {
        self.block(self.on_one_line(e), |p| p.parenthesised(e));
    }

    /// `(e)`, from the next column on.
    fn parenthesised<V: Version>(&mut self, e: &Expr<V>) {
        self.out.push('(');
        self.starting_here(|p| p.expr_bare(e));
        self.out.push(')');
    }

    /// Print `e` without outer parentheses. Keep parentheses around its operands.
    fn expr_bare<V: Version>(&mut self, e: &Expr<V>) {
        debug_assert_eq!(self.column(), self.home, "an expression away from home");
        match e {
            Expr::Const(c) => self.constant(c),
            Expr::Null => self.out.push_str("null"),
            Expr::Name(name) => self.value_ref(name),
            Expr::OpValue(op) => self.operator_value(op),
            Expr::App { func, arg } => {
                self.application_head(func);
                self.out.push(' ');
                self.argument(arg);
            }
            Expr::MethodApp { func, args } => {
                self.application_head(func);
                self.out.push(' ');
                self.args(args);
            }
            // The operand in parentheses, so the operator is adjacent to `(`:
            // `-(1)` is no literal, `-(f x)` applies `-` to the application,
            // and `-(-(x))` is no `--` (FS1208).
            Expr::Prefix { op, arg } => {
                self.out.push_str(op.as_str());
                self.starting_after(op.as_str().len(), |p| p.parenthesised(arg));
            }
            Expr::Infix { op, lhs, rhs } => {
                self.expr(lhs);
                self.out.push(' ');
                self.out.push_str(op.operator().as_str());
                self.out.push(' ');
                self.expr(rhs);
            }
            Expr::Tuple(items) => self.separated(items.as_slice(), ", ", Self::expr),
            Expr::List(body) => self.bracketed("[", body.as_deref(), "]"),
            Expr::Array(body) => self.bracketed("[|", body.as_deref(), "|]"),
            Expr::Record { copy, fields } => {
                self.out.push_str("{ ");
                // F# holds the fields to the column of the record copied, and
                // each one's value to the first field's.
                self.starting_here(|p| {
                    if let Some(copy) = copy {
                        p.original_record(copy);
                        p.out.push_str(" with ");
                    }
                    p.block(p.on_one_line(e), |p| {
                        p.rows(
                            fields.as_slice(),
                            |(_, e)| e,
                            |p, (name, value)| {
                                p.long_ident(name);
                                p.out.push_str(" = ");
                                p.expr(value);
                            },
                        )
                    });
                });
                self.out.push_str(" }");
            }
            Expr::FieldGet { expr, field } => self.member_access(expr, field),
            Expr::TypeApp { head, args } => {
                match head {
                    TypeAppHead::Name(name) => self.value_ref(name),
                    TypeAppHead::Member { expr, name } => self.member_access(expr, name),
                }
                // The `<` must touch the name, or it is a less-than.
                self.out.push('<');
                self.separated(args.as_slice(), ", ", Self::type_argument);
                self.out.push('>');
            }
            // The index in parentheses, or F# reads a tuple's elements as an
            // index each and `x = e` as the argument named `x`. The dot, as
            // `(e)[i]` is an index only from F# 6.0.
            Expr::Index { expr, index } => {
                self.expr(expr);
                self.out.push_str(".[");
                self.expr(index);
                self.out.push(']');
            }
            Expr::New { ty, args } => {
                self.out.push_str("new ");
                self.named_type(ty);
                self.out.push(' ');
                match &**args {
                    ConstructorArgs::Value(e) => self.argument(e),
                    ConstructorArgs::List(args) => self.args(args),
                }
            }
            Expr::Slice { expr, from, to } => {
                self.expr(expr);
                self.out.push_str(".[");
                match (from, to) {
                    // F# reads no range of no bounds written `..`.
                    (None, None) => self.out.push('*'),
                    (None, Some(to)) => {
                        self.out.push_str(".. ");
                        self.expr(to);
                    }
                    (Some(from), None) => {
                        self.expr(from);
                        self.out.push_str(" ..");
                    }
                    (Some(from), Some(to)) => self.bounds(&[from, to]),
                }
                self.out.push(']');
            }
            // F# separates members only by layout, and refuses an attribute on
            // one that follows `with` on its line, so each has a line of its
            // own.
            Expr::Object(object) => {
                self.out.push_str("{ new ");
                self.named_type(&object.interface);
                for (i, member) in object.members.iter().enumerate() {
                    if i == 0 {
                        self.out.push_str(" with");
                    }
                    self.newline_at(self.home + 4);
                    self.starting_here(|p| p.instance_member(member));
                }
                self.out.push_str(" }");
            }
            Expr::Set { target, value } => {
                self.value_ref(target);
                self.out.push_str(" <- ");
                self.expr(value);
            }
            Expr::Lambda { params, body } => {
                self.out.push_str("fun");
                for p in params.pats().as_slice() {
                    self.out.push(' ');
                    self.parameter(p);
                }
                self.out.push_str(" -> ");
                self.lambda_body(body);
            }
            Expr::Function(clauses) => {
                self.out.push_str("function");
                self.clauses(clauses.as_slice(), self.on_one_line(e));
            }
            Expr::Match { scrutinee, clauses } => {
                self.out.push_str("match ");
                self.expr(scrutinee);
                self.out.push_str(" with");
                self.clauses(clauses.as_slice(), self.on_one_line(e));
            }
            Expr::IfThenElse {
                cond,
                then_branch,
                else_branch,
            } => {
                self.out.push_str("if ");
                self.expr(cond);
                self.out.push_str(" then ");
                self.expr(then_branch);
                if let Some(e) = else_branch {
                    self.out.push_str(" else ");
                    self.expr(e);
                }
            }
            Expr::LetIn { bindings, body } => {
                self.let_bindings(bindings.bindings());
                self.out.push_str(" in ");
                self.sequence_tail(body);
            }
            Expr::Sequential(a, b) => {
                self.expr(a);
                self.out.push_str("; ");
                self.sequence_tail(b);
            }
            Expr::Typed { expr, ty } => {
                self.annotated_expr(expr);
                self.out.push_str(" : ");
                self.ty(ty);
            }
            Expr::TypeTest { expr, ty } => self.expr_and_type(expr, " :? ", ty),
            Expr::Upcast { expr, ty } => self.expr_and_type(expr, " :> ", ty),
            Expr::Downcast { expr, ty } => self.expr_and_type(expr, " :?> ", ty),
            Expr::Cons { head, tail } => {
                self.expr(head);
                self.out.push_str(" :: ");
                self.expr(tail);
            }
            Expr::TryWith { body, clauses } => {
                self.out.push_str("try ");
                self.expr(body);
                self.out.push_str(" with");
                self.clauses(clauses.as_slice(), self.on_one_line(e));
            }
            Expr::TryFinally { body, finally } => {
                self.out.push_str("try ");
                self.expr(body);
                self.out.push_str(" finally ");
                self.expr(finally);
            }
            Expr::While { cond, body } => {
                self.out.push_str("while ");
                self.expr(cond);
                self.out.push_str(" do ");
                self.expr(body);
                self.out.push_str(" done");
            }
            Expr::For {
                var,
                from,
                direction,
                to,
                body,
            } => {
                self.out.push_str("for ");
                self.ident(var);
                self.out.push_str(" = ");
                self.expr(from);
                self.out.push_str(match direction {
                    ForDirection::To => " to ",
                    ForDirection::Downto => " downto ",
                });
                self.expr(to);
                self.out.push_str(" do ");
                self.expr(body);
                self.out.push_str(" done");
            }
            Expr::ForEach { pat, source, body } => {
                self.out.push_str("for ");
                self.pat(pat.pat());
                self.out.push_str(" in ");
                self.for_source(source);
                self.out.push_str(" do ");
                self.expr(body);
                self.out.push_str(" done");
            }
            Expr::Lazy(e) => self.keyword_expr("lazy ", e),
            Expr::Assert(e) => self.keyword_expr("assert ", e),
            Expr::Do(e) => self.keyword_expr("do ", e),
            Expr::DotLambda { gate: _, path } => {
                self.out.push_str("_.");
                self.long_ident(path);
            }
            Expr::Computation { builder, body } => {
                match &**builder {
                    Expr::Name(name) => self.value_ref(name),
                    other => self.expr(other),
                }
                self.out.push_str(" { ");
                self.comp(body);
                self.out.push_str(" }");
            }
        }
    }

    /// Print the expression after `a;` or `let … in`. Keep consecutive
    /// sequences and `let` expressions at the same indentation.
    fn sequence_tail<V: Version>(&mut self, e: &Expr<V>) {
        // Both forms extend as far to the right as possible, so the
        // outermost parentheses delimit the entire chain.
        match e {
            Expr::LetIn { .. } | Expr::Sequential(..) => {
                if !self.on_one_line(e) {
                    self.newline_at(self.home);
                }
                self.starting_here(|p| p.expr_bare(e));
            }
            _ => self.expr(e),
        }
    }

    /// Print the body of a lambda, leaving nested functions unparenthesised.
    fn lambda_body<V: Version>(&mut self, body: &Expr<V>) {
        // F# counts consecutive lambdas to determine how many arguments
        // a function takes when resolving overloads. Parentheses between
        // the lambdas stop the count.
        match body {
            Expr::Lambda { .. } | Expr::Function(_) | Expr::DotLambda { .. } => {
                self.block(self.on_one_line(body), |p| p.expr_bare(body))
            }
            _ => self.expr(body),
        }
    }

    /// Print the original record in an update such as `{ r with X = 1 }`.
    fn original_record<V: Version>(&mut self, e: &Expr<V>) {
        // F# reads unchanged fields directly from `r`. Even writing
        // `(r)` makes it copy the record to a local first.
        match e {
            Expr::Name(name) => self.value_ref(name),
            _ => self.expr(e),
        }
    }

    /// Print the expression to the left of `:` in a type annotation.
    fn annotated_expr<V: Version>(&mut self, e: &Expr<V>) {
        // F# recognises `nameof (x : t)` but can't find the name in
        // `nameof ((x) : t)`. It stops looking through parentheses once
        // it reaches the type annotation.
        match e {
            Expr::Name(_) | Expr::OpValue(_) => self.expr_bare(e),
            _ if e.starts_with_type_app() => self.expr_bare(e),
            _ => self.expr(e),
        }
    }

    /// Print a chain of member accesses, including the final `.name`.
    fn member_access<V: Version>(&mut self, e: &Expr<V>, name: &Ident) {
        // In `C<int>.A.B`, both `C<int>` and `C<int>.A` might name
        // types. Parentheses would force F# to treat them as values.
        // Look at the root before deciding how to print the whole chain.
        let mut root = e;
        let mut names = vec![name];
        while let Expr::FieldGet { expr, field } = root {
            root = expr;
            names.push(field);
        }
        let bare = matches!(root, Expr::TypeApp { .. });
        if bare {
            self.expr_bare(root);
        } else {
            for _ in 1..names.len() {
                self.out.push('(');
            }
            self.starting_after(names.len(), |p| p.parenthesised(root));
        }
        for (i, name) in names.into_iter().rev().enumerate() {
            if i > 0 && !bare {
                self.out.push(')');
            }
            self.out.push('.');
            self.ident(name);
        }
    }

    /// Print a type argument, leaving type variables unparenthesised.
    fn type_argument(&mut self, t: &Type) {
        // F# accepts `nameof<'T>` but rejects `nameof<('T)>` (FS3250).
        match t {
            Type::Var(name) => self.typar(name),
            _ => self.ty(t),
        }
    }

    /// Print the part of a call that precedes the argument list.
    fn application_head<V: Version>(&mut self, func: &Expr<V>) {
        // Keep a method and its arguments together. Parenthesising the
        // method turns it into a function value, so F# loses overloads
        // and named or optional arguments. Similarly, `(C<int>) ()`
        // doesn't call the constructor. F# also needs the entire call
        // to recognise custom operations such as `pick (1) (2)`.
        // Application associates to the left. A prefix-only operator
        // binds more tightly, so `!(f) (a)` applies `!(f)` to `a`.
        // But `-(f) (a)` negates the result of `f a`, so wrap `-(f)`.
        match func {
            Expr::Name(name) => self.value_ref(name),
            Expr::FieldGet { .. }
            | Expr::TypeApp { .. }
            | Expr::App { .. }
            | Expr::MethodApp { .. }
            | Expr::Prefix {
                op: PrefixOperator::PrefixOnly(_),
                ..
            } => self.expr_bare(func),
            _ => self.expr(func),
        }
    }

    /// Print a single argument. A tuple needs extra parentheses so that
    /// F# treats it as one argument.
    fn argument<V: Version>(&mut self, e: &Expr<V>) {
        if let Expr::Tuple(_) = e {
            self.block(self.on_one_line(e), |p| {
                p.out.push('(');
                p.parenthesised(e);
                p.out.push(')');
            });
        } else {
            self.expr(e);
        }
    }

    /// Print an argument list such as `((a), (b), x = (c))`.
    fn args<V: Version>(&mut self, args: &Args<V>) {
        self.block(self.args_on_one_line(args), |p| {
            p.out.push('(');
            p.starting_here(|p| match args {
                Args::Empty => {}
                Args::Positional(items) => p.separated(items.as_slice(), ", ", Self::expr),
                Args::Named { positional, named } => {
                    for e in positional {
                        p.expr(e);
                        p.out.push_str(", ");
                    }
                    p.separated(named.as_slice(), ", ", |p, arg| {
                        // F# takes no line break after the `=`.
                        p.block(p.on_one_line(&arg.value), |p| {
                            if arg.as_option {
                                p.out.push('?');
                            }
                            p.ident(&arg.name);
                            p.out.push_str(" = ");
                            let width = p.column() - p.home;
                            p.starting_after(width, |p| p.parenthesised(&arg.value));
                        });
                    });
                }
            });
            p.out.push(')');
        });
    }

    /// `open body close`, or `open close` (`[]`, `[||]`) with no body.
    fn bracketed<V: Version>(&mut self, open: &str, body: Option<&ListBody<V>>, close: &str) {
        self.out.push_str(open);
        self.starting_here(|p| p.list_body(body));
        self.out.push_str(close);
    }

    fn list_body<V: Version>(&mut self, body: Option<&ListBody<V>>) {
        match body {
            None => {}
            Some(ListBody::Elements(items)) => self.rows(items.as_slice(), |e| e, Self::expr),
            Some(ListBody::Range(r)) => self.range(r),
            Some(ListBody::Comp(c)) => self.comp(c.comp()),
        }
    }

    /// Separate adjacent list elements or record fields with `;` if both
    /// fit on one line. Otherwise align them on separate lines.
    fn rows<T, V: Version>(
        &mut self,
        items: &[T],
        value: impl Fn(&T) -> &Expr<V>,
        mut each: impl FnMut(&mut Self, &T),
    ) {
        // After a multiline field value, F# can read a semicolon
        // as part of the value itself.
        let one_line: Vec<bool> = items
            .iter()
            .map(|item| self.on_one_line(value(item)))
            .collect();
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                if one_line[i - 1] && one_line[i] {
                    self.out.push_str("; ");
                } else {
                    self.newline_at(self.home);
                }
            }
            each(self, item);
        }
    }

    /// A line break, then spaces to `column`.
    fn newline_at(&mut self, column: usize) {
        self.out.truncate(self.out.trim_end_matches(' ').len());
        self.newline_after_text(column);
    }

    /// Like [`Printer::newline_at`], but keep any spaces at the end of the line.
    fn newline_after_text(&mut self, column: usize) {
        self.out.push('\n');
        self.breaks += 1;
        self.out.extend(std::iter::repeat_n(' ', column));
        self.counted = self.out.len();
        self.column_at_counted = column;
    }

    /// Print the body of a computation expression, one statement per line.
    fn comp<V: Version, K: Context>(&mut self, c: &Comp<V, K>) {
        self.block(self.comp_on_one_line(c), |p| p.comp_items(c));
    }

    fn comp_items<V: Version, K: Context>(&mut self, c: &Comp<V, K>) {
        // A semicolon can join the next statement to this one. For
        // example, `do! a; b` passes the whole sequence to `do!`.
        for item in &c.init {
            match item {
                CompItem::Stmt(s) => self.stmt(s),
                CompItem::Let(bindings) => self.let_bindings(bindings.bindings()),
                CompItem::Use(u) => {
                    self.doc_lines(u.doc.as_ref());
                    self.use_binding("use ", &u.name, &u.value);
                }
                CompItem::UseBang(u) => self.use_binding("use! ", &u.name, &u.value),
                CompItem::LetBang(b) => {
                    self.out.push_str("let! ");
                    self.pat(b.pat());
                    self.out.push_str(" = ");
                    self.expr(b.value());
                    // Like `and` after `let rec`, `and!` starts a line in its
                    // `let!`'s column.
                    for and in b.ands() {
                        self.newline_at(self.home);
                        self.out.push_str("and! ");
                        self.pat(&and.pat);
                        self.out.push_str(" = ");
                        self.expr(&and.value);
                    }
                }
            }
            self.newline_at(self.home);
        }
        self.stmt(&c.last);
    }

    /// `use x = e` or `use! _ = e`: the name bare, as F# requires.
    fn use_binding<V: Version, G: Gate>(
        &mut self,
        keyword: &str,
        name: &UseName<G>,
        value: &Expr<V>,
    ) {
        self.out.push_str(keyword);
        match name {
            UseName::Named(name) => self.value_name(name),
            UseName::Discard(_) => self.out.push('_'),
        }
        self.out.push_str(" = ");
        self.expr(value);
    }

    /// Align each `else`, `|`, `with` and `finally` with the start of
    /// its statement.
    fn stmt<V: Version, K: Context>(&mut self, s: &Stmt<V, K>) {
        // Alignment keeps an `else` from attaching to a nested `if`.
        // Keep `done` on the preceding line because F# would read it
        // as a new statement if it started a line in this column.
        match s {
            // Bare, or a builder's checker refuses it as ambiguous; one F#
            // would not read bare as an expression statement keeps its
            // parentheses where the context accepts them.
            Stmt::Expr(e) => {
                if needs_parentheses::<V, K>(e.expr()) {
                    self.expr(e.expr());
                } else {
                    self.expr_bare(e.expr());
                }
            }
            Stmt::DoBang { expr, .. } => self.keyword_expr("do! ", expr),
            Stmt::Return { expr, .. } => self.keyword_expr("return ", expr),
            Stmt::ReturnFrom { expr, .. } => self.keyword_expr("return! ", expr),
            Stmt::Yield(e) => self.keyword_expr("yield ", e),
            Stmt::YieldFrom(e) => self.keyword_expr("yield! ", e),
            Stmt::IfThenElse {
                cond,
                then_branch,
                else_branch,
            } => {
                self.out.push_str("if ");
                self.expr(cond);
                self.out.push_str(" then ");
                self.comp(then_branch);
                if let Some(e) = else_branch {
                    self.newline_at(self.home);
                    // An `if` starts a line of its own as a branch that breaks
                    // lines does, or F# would read `elif`.
                    self.out.push_str("else ");
                    self.comp(e);
                }
            }
            Stmt::Match { scrutinee, clauses } => {
                self.keyword_expr("match ", scrutinee);
                self.out.push_str(" with");
                self.comp_clauses(clauses.as_slice());
            }
            Stmt::MatchBang {
                scrutinee, clauses, ..
            } => {
                self.keyword_expr("match! ", scrutinee);
                self.out.push_str(" with");
                self.comp_clauses(clauses.as_slice());
            }
            Stmt::While { cond, body } => self.comp_loop("while ", cond, body),
            Stmt::WhileBang { cond, body, .. } => self.comp_loop("while! ", cond, body),
            Stmt::For {
                var,
                from,
                direction,
                to,
                body,
            } => {
                self.out.push_str("for ");
                self.ident(var);
                self.out.push_str(" = ");
                self.expr(from);
                self.out.push_str(match direction {
                    ForDirection::To => " to ",
                    ForDirection::Downto => " downto ",
                });
                self.expr(to);
                self.out.push_str(" do ");
                self.comp(body);
                self.out.push_str(" done");
            }
            Stmt::ForEach { pat, source, body } => {
                self.out.push_str("for ");
                self.pat(pat.pat());
                self.out.push_str(" in ");
                self.for_source(source);
                self.out.push_str(" do ");
                self.comp(body);
                self.out.push_str(" done");
            }
            Stmt::TryWith { body, clauses, .. } => {
                self.out.push_str("try ");
                self.comp(body);
                self.newline_at(self.home);
                self.out.push_str("with");
                self.comp_clauses(clauses.as_slice());
            }
            Stmt::TryFinally { body, finally } => {
                self.out.push_str("try ");
                self.comp(body);
                self.newline_at(self.home);
                self.keyword_expr("finally ", finally);
            }
        }
    }

    fn for_source<V: Version>(&mut self, source: &ForSource<V>) {
        match source {
            ForSource::Expr(e) => self.expr(e),
            ForSource::Range(r) => self.range(r),
        }
    }

    /// Print `(a) .. (b)` or `(a) .. (step) .. (b)`. F# only accepts the
    /// parentheses around the individual bounds.
    fn range<V: Version>(&mut self, r: &Range<V>) {
        match &r.step {
            Some(step) => self.bounds(&[&r.from, step, &r.to]),
            None => self.bounds(&[&r.from, &r.to]),
        }
    }

    /// Keep each `..` on the same line as the start of the next bound.
    fn bounds<V: Version>(&mut self, bounds: &[&Expr<V>]) {
        // F# disallows a line break after `..`. If we break before it,
        // indent the dots so they don't start another list element.
        let mut budget = self.one_line_nodes;
        let one_line = bounds.iter().all(|e| one_line(e, &mut budget));
        self.block(one_line, |p| {
            for (i, bound) in bounds.iter().enumerate() {
                if i == 0 {
                    p.expr(bound);
                } else {
                    p.out.push(' ');
                    p.block(p.on_one_line(bound), |p| {
                        p.out.push_str(".. ");
                        p.parenthesised(bound);
                    });
                }
            }
        });
    }

    /// `while c do body done`.
    fn comp_loop<V: Version, K: Context>(
        &mut self,
        keyword: &str,
        cond: &Expr<V>,
        body: &Comp<V, K>,
    ) {
        self.keyword_expr(keyword, cond);
        self.out.push_str(" do ");
        self.comp(body);
        self.out.push_str(" done");
    }

    /// Each `| pat [when guard] -> body` on a line of its own in the statement's
    /// column.
    fn comp_clauses<V: Version, K: Context>(&mut self, clauses: &[CompClause<V, K>]) {
        for c in clauses {
            self.newline_at(self.home);
            self.out.push_str("| ");
            self.pat(c.pat.pat());
            self.guard(c.guard.as_ref());
            self.out.push_str(" -> ");
            self.comp(&c.body);
        }
    }

    fn keyword_expr<V: Version>(&mut self, keyword: &str, e: &Expr<V>) {
        self.out.push_str(keyword);
        self.expr(e);
    }

    fn expr_and_type<V: Version>(&mut self, e: &Expr<V>, op: &str, ty: &Type) {
        self.expr(e);
        self.out.push_str(op);
        self.ty(ty);
    }

    /// Print match clauses inline or align each `|` on a new line.
    fn clauses<V: Version>(&mut self, clauses: &[MatchClause<V>], on_one_line: bool) {
        for c in clauses {
            if on_one_line {
                self.out.push(' ');
            } else {
                self.newline_at(self.home);
            }
            self.out.push_str("| ");
            self.pat(c.pat.pat());
            self.guard(c.guard.as_ref());
            self.out.push_str(" -> ");
            self.expr(&c.result);
        }
    }

    /// Start `when` on its own line if the guard might span multiple lines.
    fn guard<V: Version>(&mut self, guard: Option<&Expr<V>>) {
        let Some(guard) = guard else { return };
        self.out.push(' ');
        self.block(self.on_one_line(guard), |p| p.keyword_expr("when ", guard));
    }

    // ---- patterns: each `(…)` ----

    /// Print a function or lambda parameter. Leave `()` as written.
    fn parameter<V: Version>(&mut self, p: &Pat<V>) {
        // F# compiles `f ()` with no parameter. For `f (())` it
        // generates a parameter and matches it against `()`.
        if let Pat::Const(Const::Unit) = p {
            self.out.push_str("()");
        } else {
            self.pat(p);
        }
    }

    fn pat<V: Version>(&mut self, p: &Pat<V>) {
        self.out.push('(');
        match p {
            Pat::Wildcard => self.out.push('_'),
            Pat::Name(name) => self.value_ref(name),
            Pat::Ctor { name, exprs, last } => {
                self.value_ref(name);
                for e in exprs {
                    self.out.push(' ');
                    self.pat(e.pat());
                }
                self.out.push(' ');
                self.pat(last);
            }
            Pat::Const(c) => self.constant(c),
            Pat::Null => self.out.push_str("null"),
            Pat::Tuple(items) => self.separated(items.as_slice(), ", ", Self::pat),
            Pat::List(items) => {
                self.out.push('[');
                self.separated(items, "; ", Self::pat);
                self.out.push(']');
            }
            Pat::Array(items) => {
                self.out.push_str("[|");
                self.separated(items, "; ", Self::pat);
                self.out.push_str("|]");
            }
            Pat::Cons { head, tail } => {
                self.pat(head);
                self.out.push_str(" :: ");
                self.pat(tail);
            }
            Pat::Typed { pat, ty } => {
                self.pat(pat);
                self.out.push_str(" : ");
                self.ty(ty);
            }
            Pat::As { pat, alias } => {
                // `:? t as x` bare: F# binds `x` at `t` only then, and at the
                // matched type after `(:? t)`.
                if let Pat::IsInst(ty) = &**pat {
                    self.out.push_str(":? ");
                    self.ty(ty);
                } else {
                    self.pat(pat);
                }
                self.out.push_str(" as ");
                match alias {
                    // Bare: before F# 6, FCS's checker refuses `p as (x)`.
                    AsAlias::Var(name) => self.ident(name.ident()),
                    AsAlias::Pat(alias) => self.pat(alias.pat()),
                }
            }
            Pat::Or(a, b) => {
                self.pat(a);
                self.out.push_str(" | ");
                self.pat(b);
            }
            Pat::Ands(items) => self.separated(items.as_slice(), " & ", Self::pat),
            Pat::Record(fields) => {
                self.out.push_str("{ ");
                for (i, (name, pat)) in fields.as_slice().iter().enumerate() {
                    if i > 0 {
                        self.out.push_str("; ");
                    }
                    self.long_ident(name);
                    self.out.push_str(" = ");
                    self.pat(pat);
                }
                self.out.push_str(" }");
            }
            Pat::IsInst(ty) => {
                self.out.push_str(":? ");
                self.ty(ty);
            }
        }
        self.out.push(')');
    }

    // ---- types: each `(…)` ----

    /// A type's arguments, `<(int), (string)>`. The `<` must touch the name
    /// before it, or it is a less-than.
    fn type_args(&mut self, args: &[Type]) {
        self.out.push('<');
        self.separated(args, ", ", Self::ty);
        self.out.push('>');
    }

    fn ty(&mut self, t: &Type) {
        self.out.push('(');
        match t {
            Type::Name(name) => self.entity_ref(name),
            Type::App { head, args } => {
                self.entity_ref(head);
                self.type_args(args.as_slice());
            }
            Type::Var(name) => self.typar(name),
            Type::Fun { arg, ret } => {
                self.ty(arg);
                self.out.push_str(" -> ");
                self.ty(ret);
            }
            Type::Tuple(items) => self.separated(items.as_slice(), " * ", Self::ty),
            Type::Array { rank, elem } => {
                self.ty(elem);
                self.out.push('[');
                for _ in 1..rank.get() {
                    self.out.push(',');
                }
                self.out.push(']');
            }
            Type::Anon => self.out.push('_'),
        }
        self.out.push(')');
    }

    fn separated<T>(&mut self, items: &[T], sep: &str, mut each: impl FnMut(&mut Self, &T)) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.out.push_str(sep);
            }
            each(self, item);
        }
    }

    // ---- leaves ----

    fn ident(&mut self, id: &Ident) {
        if id.is_plain() {
            self.out.push_str(id.as_str());
        } else {
            self.out.push_str("``");
            self.out.push_str(id.as_str());
            self.out.push_str("``");
        }
    }

    fn entity_ref(&mut self, name: &EntityRef) {
        if let EntityRef::Global(_) = name {
            self.out.push_str("global.");
        }
        self.long_ident(name.path());
    }

    fn value_ref(&mut self, name: &ValueRef) {
        match name {
            ValueRef::Plain(path) => self.long_ident(path),
            ValueRef::Global(segments) => {
                self.out.push_str("global");
                for segment in segments.as_slice() {
                    self.out.push('.');
                    self.ident(segment);
                }
            }
        }
    }

    fn long_ident(&mut self, name: &LongIdent) {
        for (i, id) in name.segments().iter().enumerate() {
            if i > 0 {
                self.out.push('.');
            }
            self.ident(id);
        }
    }

    fn entity_path(&mut self, path: &EntityPath) {
        for (i, name) in path.segments().iter().enumerate() {
            if i > 0 {
                self.out.push('.');
            }
            self.ident(name.ident());
        }
    }

    fn typar(&mut self, t: &TyparName) {
        self.out.push('\'');
        self.out.push_str(t.as_str());
    }

    /// `( op )`. The spaces keep `( * )` from opening a comment.
    fn operator_value(&mut self, op: &Operator) {
        self.out.push_str("( ");
        self.out.push_str(op.as_str());
        self.out.push_str(" )");
    }

    fn value_name(&mut self, name: &ValueName) {
        match name {
            ValueName::Ident(id) => self.ident(id),
            ValueName::Operator(op) => self.operator_value(op),
        }
    }

    fn constant(&mut self, c: &Const) {
        use std::fmt::Write;
        let out = &mut self.out;
        // Writing to a `String` cannot fail.
        let _ = match c {
            Const::Unit => write!(out, "()"),
            Const::Bool(b) => write!(out, "{b}"),
            Const::SByte(n) => write!(out, "{n}y"),
            Const::Byte(n) => write!(out, "{n}uy"),
            Const::Int16(n) => write!(out, "{n}s"),
            Const::UInt16(n) => write!(out, "{n}us"),
            Const::Int32(n) => write!(out, "{n}"),
            Const::UInt32(n) => write!(out, "{n}u"),
            Const::Int64(n) => write!(out, "{n}L"),
            Const::UInt64(n) => write!(out, "{n}UL"),
            Const::NativeInt(n) => write!(out, "{n}n"),
            Const::UNativeInt(n) => write!(out, "{n}un"),
            Const::Single(f) => {
                let v = f.value();
                if v.is_finite() {
                    // `{:?}` is the shortest text that reads back as `v`, and
                    // always has a `.` or an exponent, so it lexes as a float.
                    write!(out, "{v:?}f")
                } else {
                    write!(out, "0x{:08X}lf", f.0)
                }
            }
            Const::Double(f) => {
                let v = f.value();
                if v.is_finite() {
                    write!(out, "{v:?}")
                } else {
                    write!(out, "0x{:016X}LF", f.0)
                }
            }
            Const::Char(c) => {
                out.push('\'');
                match char::from_u32(u32::from(*c)) {
                    Some('\'') => out.push_str("\\'"),
                    Some('\\') => out.push_str("\\\\"),
                    Some(ch) if (' '..='~').contains(&ch) => out.push(ch),
                    _ => {
                        let _ = write!(out, "\\u{c:04X}");
                    }
                }
                write!(out, "'")
            }
            Const::String(s) => {
                out.push('"');
                for ch in s.chars() {
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        ' '..='~' => out.push(ch),
                        _ if u32::from(ch) <= 0xFFFF => {
                            let _ = write!(out, "\\u{:04X}", u32::from(ch));
                        }
                        _ => {
                            let _ = write!(out, "\\U{:08X}", u32::from(ch));
                        }
                    }
                }
                write!(out, "\"")
            }
        };
    }
}

/// A body of one statement that is an expression, with or without a keyword.
/// Other statements have parts on lines of their own.
fn comp_on_one_line<V: Version, K: Context>(c: &Comp<V, K>, budget: &mut usize) -> bool {
    c.init.is_empty()
        && match &c.last {
            Stmt::Expr(e) => one_line(e.expr(), budget),
            Stmt::DoBang { expr: e, .. }
            | Stmt::Return { expr: e, .. }
            | Stmt::ReturnFrom { expr: e, .. }
            | Stmt::Yield(e)
            | Stmt::YieldFrom(e) => one_line(e, budget),
            _ => false,
        }
}

/// The arguments of a list, in the order they are written.
fn arg_values<V: Version>(args: &Args<V>) -> impl Iterator<Item = &Expr<V>> {
    let (positional, named) = match args {
        Args::Empty => (&[][..], &[][..]),
        Args::Positional(items) => (items.as_slice(), &[][..]),
        Args::Named { positional, named } => (positional.as_slice(), named.as_slice()),
    };
    positional.iter().chain(named.iter().map(|arg| &arg.value))
}

fn one_line<V: Version>(e: &Expr<V>, budget: &mut usize) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    let mut all = |es: &mut dyn Iterator<Item = &Expr<V>>| {
        for e in es {
            if !one_line(e, budget) {
                return false;
            }
        }
        true
    };
    match e {
        Expr::Computation { builder, body } => {
            one_line(builder, budget) && comp_on_one_line(body, budget)
        }
        Expr::List(Some(body)) | Expr::Array(Some(body)) => match &**body {
            ListBody::Elements(items) => all(&mut items.as_slice().iter()),
            ListBody::Range(r) => all(&mut [&r.from, &r.to].into_iter().chain(r.step.as_ref())),
            ListBody::Comp(c) => comp_on_one_line(c.comp(), budget),
        },
        // A doc comment starts a line, and a recursive group breaks the line before
        // each `and`.
        Expr::LetIn { bindings, body } => match bindings.bindings() {
            LetBindings::NonRec(b) => {
                b.doc().is_none() && all(&mut [b.body(), &**body].into_iter())
            }
            LetBindings::Rec(_) => false,
        },
        Expr::Object(object) => object.members.is_empty(),
        Expr::New { args, .. } => match &**args {
            ConstructorArgs::Value(e) => one_line(e, budget),
            ConstructorArgs::List(args) => all(&mut arg_values(args)),
        },
        Expr::Slice { expr, from, to } => {
            let bounds = [from, to].into_iter().flatten();
            all(&mut std::iter::once(&**expr).chain(bounds.map(|bound| &**bound)))
        }
        Expr::Const(_)
        | Expr::Null
        | Expr::Name(_)
        | Expr::OpValue(_)
        | Expr::List(None)
        | Expr::Array(None)
        | Expr::DotLambda { .. } => true,
        Expr::App { func, arg } => all(&mut [&**func, &**arg].into_iter()),
        Expr::MethodApp { func, args } => {
            all(&mut std::iter::once(&**func).chain(arg_values(args)))
        }
        Expr::Infix { lhs, rhs, .. } => all(&mut [&**lhs, &**rhs].into_iter()),
        Expr::Tuple(items) => all(&mut items.as_slice().iter()),
        Expr::Record { copy, fields } => all(&mut copy
            .as_deref()
            .into_iter()
            .chain(fields.as_slice().iter().map(|(_, e)| e))),
        Expr::TypeApp {
            head: TypeAppHead::Name(_),
            ..
        } => true,
        Expr::TypeApp {
            head: TypeAppHead::Member { expr, .. },
            ..
        }
        | Expr::FieldGet { expr, .. }
        | Expr::Typed { expr, .. }
        | Expr::TypeTest { expr, .. }
        | Expr::Upcast { expr, .. }
        | Expr::Downcast { expr, .. } => one_line(expr, budget),
        Expr::Set { value, .. } | Expr::Prefix { arg: value, .. } => one_line(value, budget),
        Expr::Lambda { body, .. } | Expr::Lazy(body) | Expr::Assert(body) | Expr::Do(body) => {
            one_line(body, budget)
        }
        Expr::Function(clauses) => clauses_one_line(clauses.as_slice(), None, budget),
        Expr::Match { scrutinee, clauses }
        | Expr::TryWith {
            body: scrutinee,
            clauses,
        } => clauses_one_line(clauses.as_slice(), Some(scrutinee), budget),
        Expr::IfThenElse {
            cond,
            then_branch,
            else_branch,
        } => all(&mut [&**cond, &**then_branch]
            .into_iter()
            .chain(else_branch.as_deref())),
        Expr::Sequential(a, b)
        | Expr::Cons { head: a, tail: b }
        | Expr::Index { expr: a, index: b }
        | Expr::TryFinally {
            body: a,
            finally: b,
        }
        | Expr::While { cond: a, body: b } => all(&mut [&**a, &**b].into_iter()),
        Expr::For { from, to, body, .. } => all(&mut [&**from, &**to, &**body].into_iter()),
        Expr::ForEach { source, body, .. } => {
            let source: Vec<&Expr<V>> = match &**source {
                ForSource::Expr(e) => vec![e],
                ForSource::Range(r) => [&r.from, &r.to]
                    .into_iter()
                    .chain(r.step.as_ref())
                    .collect(),
            };
            all(&mut source.into_iter().chain(std::iter::once(&**body)))
        }
    }
}

fn clauses_one_line<V: Version>(
    clauses: &[MatchClause<V>],
    scrutinee: Option<&Expr<V>>,
    budget: &mut usize,
) -> bool {
    scrutinee.is_none_or(|e| one_line(e, budget))
        && clauses.iter().all(|c| {
            c.guard.as_ref().is_none_or(|g| one_line(g, budget)) && one_line(&c.result, budget)
        })
}

/// These examples check the exact spelling of the output. The round-trip
/// tests in `borzoi-cst` also check how the F# compiler reads it.
#[cfg(test)]
mod tests {
    use super::print_impl_file;
    use crate::names::{EntityRef, Ident, InfixOperator, LongIdent, Operator, ValueName, ValueRef};
    use crate::tree::{
        AbstractSlot, Accessors, Attribute, Const, ConstructorArgs, FileContents, Getter,
        GetterIndex, InBuilder, InCollection, InstanceMember, InterfaceImpl, ListBody, MemberBody,
        MemberDefn, MemberParams, NamedArgs, NamedType, ParamLabel, RecordField, SelfId, Setter,
        SetterParams, SlotParam, SlotParams, SlotSignature, Type, TypeDefn, TypeRepr,
    };
    type ForSource = crate::tree::ForSource<DefaultVersion>;
    use crate::vec::{Vec1, Vec2};
    use crate::version::{Available, DefaultVersion};

    type Args = crate::tree::Args<DefaultVersion>;
    type MatchClause = crate::tree::MatchClause<DefaultVersion>;
    type NamedArg = crate::tree::NamedArg<DefaultVersion>;
    type Binding = crate::tree::Binding<DefaultVersion>;
    type BindingHead = crate::tree::BindingHead<DefaultVersion>;
    type Pat = crate::tree::Pat<DefaultVersion>;
    type LinearPat = crate::tree::LinearPat<DefaultVersion>;
    type LetBang = crate::tree::LetBang<DefaultVersion, InBuilder>;
    type Comp = crate::tree::Comp<DefaultVersion, InBuilder>;
    type CompItem = crate::tree::CompItem<DefaultVersion, InBuilder>;
    type Stmt = crate::tree::Stmt<DefaultVersion, InBuilder>;
    type CollectionComp = crate::tree::Comp<DefaultVersion, InCollection>;
    type ListItem = crate::tree::CompItem<DefaultVersion, InCollection>;
    type ListStmt = crate::tree::Stmt<DefaultVersion, InCollection>;
    type StmtExpr<K> = crate::tree::StmtExpr<DefaultVersion, K>;
    type Expr = crate::tree::Expr<DefaultVersion>;
    type LetBindings = crate::tree::LetBindings<DefaultVersion>;
    type ModuleDecl = crate::tree::ModuleDecl<DefaultVersion>;
    type NestedModule = crate::tree::NestedModule<DefaultVersion>;
    type ModuleBindings = crate::tree::ModuleBindings<DefaultVersion>;
    type ModuleBody = crate::tree::ModuleBody<DefaultVersion>;
    use crate::names::EntityName;

    fn id(s: &str) -> Ident {
        Ident::new(s).unwrap()
    }

    fn name(s: &str) -> Expr {
        Expr::Name(ValueRef::single(id(s)))
    }

    fn binding(head: BindingHead, body: Expr) -> Binding {
        Binding::new(Vec::new(), false, head, body).expect("a binding")
    }

    fn value(n: &str, body: Expr) -> Binding {
        binding(
            BindingHead::Name {
                is_mutable: false,
                access: None,
                name: ValueName::Ident(id(n)),
            },
            body,
        )
    }

    fn file(decls: Vec<ModuleDecl>) -> String {
        let decls = crate::tree::ModuleDecls::new(decls).expect("one list");
        print_impl_file(&FileContents::AnonModule(decls).into())
    }

    /// Print `let x = body`. Check that it prints the same way after
    /// another declaration, so we catch column counts that span lines.
    fn let_x(body: Expr) -> String {
        let decl = || {
            ModuleDecl::Let(
                ModuleBindings::new(LetBindings::NonRec(Box::new(value("x", body.clone()))))
                    .unwrap(),
            )
        };
        let alone = file(vec![decl()]);
        let after_a_line = file(vec![ModuleDecl::Expr(Expr::Const(Const::Unit)), decl()]);
        assert_eq!(
            after_a_line,
            format!("()\n{alone}"),
            "the declaration prints otherwise on a later line"
        );
        alone
    }

    #[test]
    fn a_keyword_or_non_ascii_name_is_quoted() {
        assert_eq!(let_x(name("type")), "let x = (``type``)\n");
        assert_eq!(let_x(name("é")), "let x = (``é``)\n");
        assert_eq!(let_x(name("x'")), "let x = (x')\n");
    }

    /// Try names of one to three characters at each boundary of the
    /// ASCII identifier grammar. Also check every entry in
    /// [`crate::names::QUOTED_WORDS`] and every reserved word in our lexer.
    #[test]
    fn only_unreserved_ascii_identifiers_print_without_quotes() {
        const POOL: &[char] = &[
            'A', 'Z', 'a', 'z', '_', '0', '9', '\'', '/', ':', '[', '{', '\u{7F}', 'é', '中', '😀',
        ];
        fn plain_shape(s: &str) -> bool {
            let letter = |c: char| c.is_ascii_uppercase() || c.is_ascii_lowercase() || c == '_';
            let mut chars = s.chars();
            chars.next().is_some_and(letter)
                && chars.all(|c| letter(c) || c.is_ascii_digit() || c == '\'')
        }
        let expected = |s: &str| {
            if plain_shape(s) && !crate::names::QUOTED_WORDS.contains(&s) {
                format!("let x = ({s})\n")
            } else {
                format!("let x = (``{s}``)\n")
            }
        };
        let mut words: Vec<String> = vec![String::new()];
        let (mut bare, mut quoted, mut quoted_after_a_plain_start) = (0, 0, 0);
        for _ in 0..3 {
            words = words
                .iter()
                .flat_map(|w| POOL.iter().map(move |c| format!("{w}{c}")))
                .collect();
            for w in &words {
                // The pool's names `Ident` refuses are exactly the wildcard
                // and the operator-like.
                let refused = w == "_" || w.chars().all(|c| matches!(c, '/' | ':'));
                assert_eq!(Ident::new(w).is_err(), refused, "{w:?}");
                let Ok(ident) = Ident::new(w) else { continue };
                let printed = file(vec![ModuleDecl::Let(
                    ModuleBindings::new(LetBindings::NonRec(Box::new(value(
                        "x",
                        Expr::Name(ValueRef::single(ident)),
                    ))))
                    .unwrap(),
                )]);
                assert_eq!(printed, expected(w), "{w:?}");
                if plain_shape(w) {
                    bare += 1;
                } else {
                    quoted += 1;
                    if plain_shape(&w.chars().take(1).collect::<String>()) {
                        quoted_after_a_plain_start += 1;
                    }
                }
            }
        }
        assert!(
            bare > 0 && quoted > 0 && quoted_after_a_plain_start > 0,
            "{bare} bare, {quoted} quoted, {quoted_after_a_plain_start} quoted after a plain start"
        );
        for &word in crate::names::QUOTED_WORDS
            .iter()
            .chain(borzoi_cst::lexer::RESERVED_IDENTS)
        {
            assert_eq!(let_x(name(word)), format!("let x = (``{word}``)\n"));
        }
    }

    #[test]
    fn a_string_is_one_escaped_line() {
        let s = Expr::Const(Const::String("a\"\\\n\u{e9}\u{1F600}".to_owned()));
        assert_eq!(
            let_x(s),
            "let x = (\"a\\\"\\\\\\u000A\\u00E9\\U0001F600\")\n"
        );
    }

    /// Decode the escape sequences our printer uses. Panic on any other
    /// escape or an unescaped quote.
    fn read_string(literal: &str) -> String {
        let body = literal
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or_else(|| panic!("{literal:?} is not in quotes"));
        let mut value = String::new();
        let mut chars = body.chars();
        let hex = |chars: &mut std::str::Chars<'_>, digits: usize| {
            let hex: String = chars.by_ref().take(digits).collect();
            assert!(
                hex.len() == digits && hex.chars().all(|c| c.is_ascii_hexdigit()),
                "{hex:?} in {literal:?}"
            );
            char::from_u32(u32::from_str_radix(&hex, 16).expect("hex digits")).expect("a char")
        };
        while let Some(c) = chars.next() {
            match c {
                '"' => panic!("an unescaped quote in {literal:?}"),
                '\\' => match chars.next() {
                    Some('"') => value.push('"'),
                    Some('\\') => value.push('\\'),
                    Some('u') => value.push(hex(&mut chars, 4)),
                    Some('U') => value.push(hex(&mut chars, 8)),
                    other => panic!("escape {other:?} in {literal:?}"),
                },
                c => value.push(c),
            }
        }
        value
    }

    /// Try characters on either side of each boundary, including the
    /// transition from `\u` to `\U`. Check that each escape is as short as
    /// possible and the entire string fits on one printable ASCII line.
    #[test]
    fn escaped_strings_round_trip_at_character_boundaries() {
        let boundaries = [
            '\0',
            '\u{1F}',
            ' ',
            '!',
            '"',
            '#',
            '[',
            '\\',
            ']',
            '}',
            '~',
            '\u{7F}',
            '\u{80}',
            'é',
            '\u{D7FF}',
            '\u{E000}',
            '\u{FFFF}',
            '\u{10000}',
            '😀',
            '\u{10FFFF}',
        ];
        let literal_of = |s: &str| {
            let printed = let_x(Expr::Const(Const::String(s.to_owned())));
            printed
                .strip_prefix("let x = (")
                .and_then(|p| p.strip_suffix(")\n"))
                .unwrap_or_else(|| panic!("{printed:?}"))
                .to_owned()
        };
        for c in boundaries {
            let literal = literal_of(&c.to_string());
            assert!(
                literal.chars().all(|p| (' '..='~').contains(&p)),
                "{c:?} prints as {literal:?}"
            );
            assert_eq!(read_string(&literal), c.to_string(), "{literal:?}");
            let spelling = &literal[1..literal.len() - 1];
            let expected = match c {
                '"' | '\\' => format!("\\{c}"),
                ' '..='~' => c.to_string(),
                _ if u32::from(c) <= 0xFFFF => format!("\\u{:04X}", u32::from(c)),
                _ => format!("\\U{:08X}", u32::from(c)),
            };
            assert_eq!(spelling, expected, "{c:?}");
        }
        let all: String = boundaries.iter().collect();
        assert_eq!(read_string(&literal_of(&all)), all);
        assert_eq!(literal_of(""), "\"\"");
    }

    #[test]
    fn parentheses_distinguish_field_access_from_a_float_literal() {
        let e = Expr::FieldGet {
            expr: Box::new(Expr::FieldGet {
                expr: Box::new(Expr::Const(Const::Int32(1))),
                field: id("A"),
            }),
            field: id("B"),
        };
        assert_eq!(let_x(e), "let x = (((1).A).B)\n");
        // As an application's head too, where the access itself is bare.
        let call = Expr::App {
            func: Box::new(Expr::FieldGet {
                expr: Box::new(Expr::Const(Const::Int32(1))),
                field: id("A"),
            }),
            arg: Box::new(name("b")),
        };
        assert_eq!(let_x(call), "let x = ((1).A (b))\n");
    }

    #[test]
    fn constructors_and_methods_use_the_same_argument_syntax() {
        let new = |args| Expr::New {
            ty: NamedType {
                name: EntityRef::Plain(LongIdent(Vec1::new(id("A"), vec![id("T")]))),
                args: Vec::new(),
            },
            args: Box::new(args),
        };
        let pair = || Vec2::new(name("a"), name("b"), Vec::new());
        for (args, text) in [
            (ConstructorArgs::List(Args::Empty), "()"),
            (ConstructorArgs::Value(Expr::Const(Const::Unit)), "(())"),
            (ConstructorArgs::Value(name("a")), "(a)"),
            (ConstructorArgs::Value(Expr::Tuple(pair())), "(((a), (b)))"),
            (
                ConstructorArgs::List(Args::Positional(pair())),
                "((a), (b))",
            ),
            (
                ConstructorArgs::List(Args::Named {
                    positional: vec![name("a")],
                    named: NamedArgs::one(id("X"), name("b")),
                }),
                "((a), X = (b))",
            ),
        ] {
            assert_eq!(let_x(new(args)), format!("let x = (new A.T {text})\n"));
        }
    }

    #[test]
    fn slice_parentheses_enclose_each_bound_separately() {
        let slice = |from: Option<&str>, to: Option<&str>| Expr::Slice {
            expr: Box::new(name("e")),
            from: from.map(|bound| Box::new(name(bound))),
            to: to.map(|bound| Box::new(name(bound))),
        };
        for (e, text) in [
            (slice(Some("a"), Some("b")), "(e).[(a) .. (b)]"),
            (slice(Some("a"), None), "(e).[(a) ..]"),
            (slice(None, Some("b")), "(e).[.. (b)]"),
            (slice(None, None), "(e).[*]"),
        ] {
            assert_eq!(let_x(e), format!("let x = ({text})\n"));
        }
    }

    #[test]
    fn an_index_is_in_parentheses_inside_its_brackets() {
        let index = |expr, index| Expr::Index {
            expr: Box::new(expr),
            index: Box::new(index),
        };
        assert_eq!(
            let_x(index(index(name("a"), name("b")), name("c"))),
            "let x = (((a).[(b)]).[(c)])\n"
        );
        // A pair is one index, and a comparison no named argument.
        let pair = Expr::Tuple(Vec2::new(name("b"), name("c"), Vec::new()));
        assert_eq!(
            let_x(index(name("a"), pair)),
            "let x = ((a).[((b), (c))])\n"
        );
        // As an application's head, in parentheses.
        let call = Expr::App {
            func: Box::new(index(name("a"), name("b"))),
            arg: Box::new(name("c")),
        };
        assert_eq!(let_x(call), "let x = (((a).[(b)]) (c))\n");
    }

    #[test]
    fn a_type_application_is_bare_before_a_member_and_an_argument() {
        use crate::tree::{Type, TypeAppHead};
        let int = || Vec1::new(Type::Name(EntityRef::single(id("int"))), Vec::new());
        let applied = |head| Expr::TypeApp { head, args: int() };
        let c = || applied(TypeAppHead::Name(ValueRef::single(id("C"))));
        let get = |e, f: &str| Expr::FieldGet {
            expr: Box::new(e),
            field: id(f),
        };
        let unit = |func| Expr::MethodApp {
            func: Box::new(func),
            args: Args::Empty,
        };
        assert_eq!(let_x(c()), "let x = (C<(int)>)\n");
        assert_eq!(let_x(unit(c())), "let x = (C<(int)> ())\n");
        assert_eq!(let_x(get(get(c(), "A"), "B")), "let x = (C<(int)>.A.B)\n");
        let method = |e| {
            applied(TypeAppHead::Member {
                expr: Box::new(e),
                name: id("M"),
            })
        };
        assert_eq!(
            let_x(unit(method(name("c")))),
            "let x = ((c).M<(int)> ())\n"
        );
        assert_eq!(
            let_x(unit(method(get(c(), "S")))),
            "let x = (C<(int)>.S.M<(int)> ())\n"
        );
        // A call of one is a value, in parentheses as every other.
        assert_eq!(let_x(get(unit(c()), "A")), "let x = ((C<(int)> ()).A)\n");
        let var = Vec1::new(
            Type::Var(crate::names::TyparName::new("T").unwrap()),
            vec![Type::Anon],
        );
        assert_eq!(
            let_x(Expr::TypeApp {
                head: TypeAppHead::Name(ValueRef::single(id("f"))),
                args: var
            }),
            "let x = (f<'T, (_)>)\n"
        );
    }

    #[test]
    fn chained_calls_need_no_intermediate_parentheses() {
        let app = |func, arg| Expr::App {
            func: Box::new(func),
            arg: Box::new(arg),
        };
        let list = |func| Expr::MethodApp {
            func: Box::new(func),
            args: Args::Positional(Vec2::new(name("a"), name("b"), Vec::new())),
        };
        let empty = |func| Expr::MethodApp {
            func: Box::new(func),
            args: Args::Empty,
        };
        let unit = || Expr::Const(Const::Unit);
        for (e, printed) in [
            (app(app(name("f"), name("a")), name("b")), "f (a) (b)"),
            (
                app(app(app(name("f"), name("a")), unit()), name("b")),
                "f (a) (()) (b)",
            ),
            (
                app(empty(app(name("f"), name("a"))), name("b")),
                "f (a) () (b)",
            ),
            (app(list(name("f")), name("c")), "f ((a), (b)) (c)"),
            (list(app(name("f"), name("c"))), "f (c) ((a), (b))"),
            // An argument keeps its parentheses, and so does a head that is
            // no application.
            (app(name("f"), app(name("g"), name("a"))), "f (g (a))"),
            (
                app(app(Expr::Lazy(Box::new(name("f"))), name("a")), name("b")),
                "(lazy (f)) (a) (b)",
            ),
            (
                app(app(computation(ret("f")), name("a")), name("b")),
                "(async { return (f) }) (a) (b)",
            ),
        ] {
            assert_eq!(let_x(e), format!("let x = ({printed})\n"));
        }
    }

    #[test]
    fn nested_lambdas_need_no_extra_parentheses() {
        let fun = |x: &str, body| Expr::Lambda {
            params: crate::tree::Params::new(Vec1::new(
                Pat::Name(ValueRef::single(id(x))),
                Vec::new(),
            ))
            .unwrap(),
            body: Box::new(body),
        };
        let function = || {
            Expr::Function(Vec1::new(
                crate::tree::MatchClause {
                    pat: LinearPat::new(Pat::Wildcard).unwrap(),
                    guard: None,
                    result: name("b"),
                },
                Vec::new(),
            ))
        };
        let accessor = Expr::DotLambda {
            gate: Available,
            path: LongIdent::single(id("B")),
        };
        for (e, printed) in [
            (
                fun("x", fun("y", fun("z", name("a")))),
                "fun (x) -> fun (y) -> fun (z) -> (a)",
            ),
            (fun("x", function()), "fun (x) -> function | (_) -> (b)"),
            (fun("x", accessor), "fun (x) -> _.B"),
            // Any other body, and a function anywhere else, is in
            // parentheses.
            (
                fun("x", Expr::Lazy(Box::new(function()))),
                "fun (x) -> (lazy (function | (_) -> (b)))",
            ),
        ] {
            assert_eq!(let_x(e), format!("let x = {printed}\n"));
        }
    }

    #[test]
    fn let_omits_parentheses_around_a_lambda() {
        let lambda = Expr::Lambda {
            params: crate::tree::Params::new(Vec1::new(Pat::Wildcard, Vec::new())).unwrap(),
            body: Box::new(name("a")),
        };
        assert_eq!(let_x(lambda.clone()), "let x = fun (_) -> (a)\n");
        assert_eq!(
            let_x(Expr::Lazy(Box::new(lambda))),
            "let x = (lazy (fun (_) -> (a)))\n"
        );
        let function = Expr::Function(Vec1::new(
            crate::tree::MatchClause {
                pat: LinearPat::new(Pat::Wildcard).unwrap(),
                guard: None,
                result: name("a"),
            },
            Vec::new(),
        ));
        assert_eq!(let_x(function), "let x = (function | (_) -> (a))\n");
    }

    #[test]
    fn parentheses_distinguish_pattern_bindings_from_functions() {
        let some_x = Pat::Ctor {
            name: ValueRef::single(id("Some")),
            exprs: Vec::new(),
            last: Box::new(Pat::Name(ValueRef::single(id("x")))),
        };
        let decl = ModuleDecl::Let(
            ModuleBindings::new(LetBindings::NonRec(Box::new(binding(
                BindingHead::Pattern(LinearPat::new(some_x).unwrap()),
                name("y"),
            ))))
            .unwrap(),
        );
        assert_eq!(file(vec![decl]), "let (Some (x)) = (y)\n");
    }

    #[test]
    fn multiplication_is_spaced_so_it_does_not_open_a_comment() {
        assert_eq!(
            let_x(Expr::OpValue(Operator::new("*").unwrap())),
            "let x = (( * ))\n"
        );
    }

    #[test]
    fn a_negative_literal_is_one_token() {
        assert_eq!(let_x(Expr::Const(Const::Int32(-1))), "let x = (-1)\n");
    }

    fn prefix(op: &str, arg: Expr) -> Expr {
        Expr::Prefix {
            op: crate::names::PrefixOperator::new(op).unwrap(),
            arg: Box::new(arg),
        }
    }

    #[test]
    fn prefix_operators_precede_a_parenthesised_operand() {
        // Not the literal `-1`.
        assert_eq!(
            let_x(prefix("-", Expr::Const(Const::Int32(1)))),
            "let x = (-(1))\n"
        );
        // Not `--`, one operator, nor `!!`, another.
        assert_eq!(
            let_x(prefix("-", prefix("-", name("p")))),
            "let x = (-(-(p)))\n"
        );
        assert_eq!(
            let_x(prefix("!", prefix("!", name("p")))),
            "let x = (!(!(p)))\n"
        );
        // An argument, apart from its function.
        assert_eq!(
            let_x(Expr::App {
                func: Box::new(name("f")),
                arg: Box::new(prefix("~~~", name("p"))),
            }),
            "let x = (f (~~~(p)))\n"
        );
    }

    #[test]
    fn and_lines_up_with_let() {
        let group = LetBindings::Rec(Vec1::new(
            value("f", Expr::Const(Const::Int32(1))),
            vec![value("g", Expr::Const(Const::Int32(2)))],
        ));
        let e = Expr::App {
            func: Box::new(name("h")),
            arg: Box::new(Expr::LetIn {
                bindings: crate::tree::LocalBindings::new(group).unwrap(),
                body: Box::new(name("f")),
            }),
        };
        assert_eq!(
            let_x(e),
            "let x =\n  (h\n     (let rec f = (1)\n      and g = (2) in (f)))\n"
        );
    }

    /// Put a named argument before `let`. Its name includes characters
    /// taking one to four UTF-8 bytes and one or two UTF-16 code units.
    #[test]
    fn and_aligns_with_let_in_utf16_columns() {
        for head in ["f", "é", "中", "😀", "a😀é中"] {
            let group = LetBindings::Rec(Vec1::new(
                value("f", Expr::Const(Const::Int32(1))),
                vec![value("g", Expr::Const(Const::Int32(2)))],
            ));
            let group = Expr::LetIn {
                bindings: crate::tree::LocalBindings::new(group).unwrap(),
                body: Box::new(name("f")),
            };
            let e = Expr::MethodApp {
                func: Box::new(name("M")),
                args: Args::Named {
                    positional: Vec::new(),
                    named: NamedArgs::one(id(head), group),
                },
            };
            let printed = let_x(e);
            let before = printed.find("let rec").expect("a `let rec`");
            let line = printed[..before].rfind('\n').expect("an earlier line") + 1;
            let (first, second) = printed[line..].split_once('\n').expect("two lines");
            let let_at = before - line;
            let column = first[..let_at].encode_utf16().count();
            assert_eq!(
                second,
                format!("{}and g = (2) in (f))))\n", " ".repeat(column)),
                "after {head:?}"
            );
        }
    }

    /// The body of the first binding counts columns too. The next `and`
    /// must still line up with the outer `let`.
    #[test]
    fn nested_bindings_preserve_the_outer_indentation() {
        let group = LetBindings::Rec(Vec1::new(
            value("f", computation(ret("a"))),
            vec![value("g", Expr::Const(Const::Int32(2)))],
        ));
        let e = Expr::LetIn {
            bindings: crate::tree::LocalBindings::new(group).unwrap(),
            body: Box::new(name("f")),
        };
        assert_eq!(
            let_x(e),
            "let x =\n  (let rec f = (async { return (a) })\n   and g = (2) in (f))\n"
        );
    }

    #[test]
    fn a_single_tuple_argument_needs_extra_parentheses() {
        let pair = || Expr::Tuple(Vec2::new(name("a"), name("b"), Vec::new()));
        let one_tuple = Expr::App {
            func: Box::new(name("M")),
            arg: Box::new(pair()),
        };
        assert_eq!(let_x(one_tuple), "let x = (M (((a), (b))))\n");
        let two_args = Expr::MethodApp {
            func: Box::new(name("M")),
            args: Args::Positional(Vec2::new(name("a"), name("b"), Vec::new())),
        };
        assert_eq!(let_x(two_args), "let x = (M ((a), (b)))\n");
    }

    /// `x = value`, the value a name.
    fn named_arg(x: &str, value: &str) -> NamedArg {
        NamedArg {
            name: id(x),
            as_option: false,
            value: name(value),
        }
    }

    #[test]
    fn optional_arguments_put_the_question_mark_before_the_name() {
        let option = |x: &str, value: &str| NamedArg {
            as_option: true,
            ..named_arg(x, value)
        };
        let e = Expr::MethodApp {
            func: Box::new(name("M")),
            args: Args::Named {
                positional: vec![name("a")],
                named: NamedArgs::new(Vec1::new(
                    option("type", "b"),
                    vec![named_arg("c", "d"), option("e", "f")],
                ))
                .expect("three names"),
            },
        };
        assert_eq!(
            let_x(e),
            "let x = (M ((a), ?``type`` = (b), c = (d), ?e = (f)))\n"
        );
    }

    #[test]
    fn named_arguments_leave_the_name_unparenthesised() {
        let e = Expr::MethodApp {
            func: Box::new(name("M")),
            args: Args::Named {
                positional: vec![name("a")],
                named: NamedArgs::one(id("type"), name("b")),
            },
        };
        assert_eq!(let_x(e), "let x = (M ((a), ``type`` = (b)))\n");
    }

    #[test]
    fn each_named_argument_keeps_its_name() {
        let named = || {
            NamedArgs::new(Vec1::new(named_arg("type", "b"), vec![named_arg("c", "d")]))
                .expect("two names")
        };
        let call = |positional| Expr::MethodApp {
            func: Box::new(name("M")),
            args: Args::Named {
                positional,
                named: named(),
            },
        };
        assert_eq!(
            let_x(call(Vec::new())),
            "let x = (M (``type`` = (b), c = (d)))\n"
        );
        assert_eq!(
            let_x(call(vec![name("a"), name("e")])),
            "let x = (M ((a), (e), ``type`` = (b), c = (d)))\n"
        );
    }

    #[test]
    fn duplicate_argument_names_return_the_original_list() {
        for as_option in [false, true] {
            let x = NamedArg {
                as_option,
                ..named_arg("x", "c")
            };
            let twice = Vec1::new(named_arg("x", "a"), vec![named_arg("y", "b"), x]);
            assert_eq!(NamedArgs::new(twice.clone()), Err(twice));
        }
    }

    fn ret(s: &str) -> Comp {
        Comp::stmt(Stmt::Return {
            gate: Available,
            expr: name(s),
        })
    }

    fn stmt_expr<K: crate::tree::Context>(e: Expr) -> StmtExpr<K> {
        StmtExpr::new(e).expect("an expression statement")
    }

    fn list_comp(c: CollectionComp) -> ListBody<DefaultVersion> {
        ListBody::Comp(crate::tree::ListComp::<DefaultVersion>::new(c).expect("a list body"))
    }

    fn computation(body: Comp) -> Expr {
        Expr::Computation {
            builder: Box::new(name("async")),
            body: Box::new(body),
        }
    }

    /// Where a body's statements start in [`in_async`].
    const BODY: &str = "     ";

    /// Expected output for `let x = async { … }` with a multiline body.
    fn in_async(body: &str) -> String {
        format!("let x =\n  (async {{\n{BODY}{body} }})\n")
    }

    #[test]
    fn computation_expressions_put_each_statement_on_its_own_line() {
        let body = Comp {
            init: vec![
                CompItem::LetBang(
                    LetBang::new(
                        Available,
                        Pat::Name(ValueRef::single(id("x"))),
                        name("a"),
                        Vec::new(),
                    )
                    .unwrap(),
                ),
                CompItem::Stmt(Stmt::DoBang {
                    gate: Available,
                    expr: name("b"),
                }),
                CompItem::Stmt(Stmt::Expr(stmt_expr(Expr::App {
                    func: Box::new(name("f")),
                    arg: Box::new(name("y")),
                }))),
            ],
            last: Stmt::Return {
                gate: Available,
                expr: name("x"),
            },
        };
        assert_eq!(
            let_x(computation(body)),
            in_async("let! (x) = (a)\n     do! (b)\n     f (y)\n     return (x)")
        );
    }

    /// Try both a simple binding and one whose value needs its own
    /// column calculations.
    #[test]
    fn and_bang_lines_up_with_let_bang() {
        let and = |p: &str, e: &str| crate::tree::AndBang::<DefaultVersion> {
            gate: Available,
            pat: Pat::Name(ValueRef::single(id(p))),
            value: name(e),
        };
        for (value, text) in [
            (name("a"), "(a)"),
            (computation(ret("a")), "(async { return (a) })"),
        ] {
            let let_bang = LetBang::new(
                Available,
                Pat::Name(ValueRef::single(id("x"))),
                value,
                vec![and("y", "b"), and("z", "c")],
            )
            .unwrap();
            let body = Comp {
                init: vec![CompItem::LetBang(let_bang)],
                last: Stmt::Return {
                    gate: Available,
                    expr: name("x"),
                },
            };
            assert_eq!(
                let_x(computation(body)),
                in_async(&format!(
                    "let! (x) = {text}\n{BODY}and! (y) = (b)\n{BODY}and! (z) = (c)\n{BODY}return (x)"
                ))
            );
        }
    }

    #[test]
    fn parentheses_distinguish_an_if_expression_from_an_if_statement() {
        let if_expr = Expr::IfThenElse {
            cond: Box::new(name("c")),
            then_branch: Box::new(name("a")),
            else_branch: Some(Box::new(name("b"))),
        };
        // In a builder it would be refused, and bare it would be the `if`
        // statement.
        assert!(StmtExpr::<InBuilder>::new(if_expr.clone()).is_err());
        let comprehension = Expr::List(Some(Box::new(list_comp(CollectionComp {
            init: vec![ListItem::Stmt(ListStmt::Expr(stmt_expr(if_expr)))],
            last: ListStmt::Yield(name("d")),
        }))));
        assert_eq!(
            let_x(comprehension),
            "let x =\n  ([(if (c) then (a) else (b))\n    yield (d)])\n"
        );
    }

    #[test]
    fn parentheses_distinguish_a_do_element_from_a_do_statement() {
        let do_u = || Expr::Do(Box::new(name("u")));
        // `[()]`: one element.
        let literal = Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
            do_u(),
            Vec::new(),
        )))));
        assert_eq!(let_x(literal), "let x = ([(do (u))])\n");
        // `[]` with an effect: no element.
        assert!(
            crate::tree::ListComp::<DefaultVersion>::new(CollectionComp::stmt(ListStmt::Expr(
                stmt_expr(name("u"))
            )))
            .is_err()
        );
        let comprehension = Expr::List(Some(Box::new(list_comp(CollectionComp::stmt(
            ListStmt::Expr(stmt_expr(do_u())),
        )))));
        assert_eq!(let_x(comprehension), "let x = ([do (u)])\n");
    }

    /// Try every list of one to three expressions drawn from `do u` and
    /// `v`. A bare `do` anywhere in the list requires one statement per line.
    #[test]
    fn a_bare_do_turns_a_list_of_expressions_into_a_comprehension() {
        let statement = |is_do: bool| {
            ListStmt::Expr(stmt_expr(if is_do {
                Expr::Do(Box::new(name("u")))
            } else {
                name("v")
            }))
        };
        let mut shapes: Vec<Vec<bool>> = vec![Vec::new()];
        for _ in 0..3 {
            shapes = shapes
                .iter()
                .flat_map(|s| {
                    [false, true].map(|d| {
                        let mut s = s.clone();
                        s.push(d);
                        s
                    })
                })
                .collect();
            for shape in &shapes {
                let (last, init) = shape.split_last().expect("one or more");
                let body = CollectionComp {
                    init: init.iter().map(|&d| ListItem::Stmt(statement(d))).collect(),
                    last: statement(*last),
                };
                match crate::tree::ListComp::<DefaultVersion>::new(body) {
                    Ok(comp) => {
                        assert!(shape.contains(&true), "{shape:?} taken as a comprehension");
                        let lines: Vec<&str> = shape
                            .iter()
                            .map(|&d| if d { "do (u)" } else { "v" })
                            .collect();
                        assert_eq!(
                            let_x(Expr::List(Some(Box::new(ListBody::Comp(comp))))),
                            match lines.as_slice() {
                                [line] => format!("let x = ([{line}])\n"),
                                _ => format!("let x =\n  ([{}])\n", lines.join("\n    ")),
                            },
                            "{shape:?}"
                        );
                    }
                    Err(_) => assert!(!shape.contains(&true), "{shape:?} refused"),
                }
            }
        }
    }

    #[test]
    fn else_lines_up_with_the_matching_if() {
        let inner_if = Stmt::IfThenElse {
            cond: name("d"),
            then_branch: Box::new(ret("a")),
            else_branch: None,
        };
        let body = Comp::stmt(Stmt::IfThenElse {
            cond: name("c"),
            then_branch: Box::new(Comp::stmt(inner_if.clone())),
            else_branch: Some(Box::new(Comp {
                init: vec![CompItem::Stmt(inner_if)],
                last: Stmt::Return {
                    gate: Available,
                    expr: name("b"),
                },
            })),
        });
        // The outer `else` is not the inner `if`'s, and the second branch's
        // `if` is not an `elif`.
        assert_eq!(
            let_x(computation(body)),
            in_async(
                "if (c) then\n       if (d) then return (a)\n     else\n       if (d) then return (a)\n       return (b)"
            )
        );
    }

    /// One example of every statement a builder accepts. Use an `if`
    /// without an `else`. The exhaustive match in `index` makes the
    /// compiler flag new statement variants.
    fn one_of_each_statement() -> Vec<Stmt> {
        let clauses = || {
            Vec1::new(
                crate::tree::CompClause::<DefaultVersion, InBuilder> {
                    pat: LinearPat::new(Pat::Name(ValueRef::single(id("p")))).unwrap(),
                    guard: None,
                    body: ret("a"),
                },
                Vec::new(),
            )
        };
        let body = || Box::new(ret("a"));
        let statements = vec![
            Stmt::Expr(stmt_expr(name("e"))),
            Stmt::DoBang {
                gate: Available,
                expr: name("e"),
            },
            Stmt::Return {
                gate: Available,
                expr: name("e"),
            },
            Stmt::ReturnFrom {
                gate: Available,
                expr: name("e"),
            },
            Stmt::Yield(name("e")),
            Stmt::YieldFrom(name("e")),
            Stmt::IfThenElse {
                cond: name("d"),
                then_branch: body(),
                else_branch: None,
            },
            Stmt::Match {
                scrutinee: name("e"),
                clauses: clauses(),
            },
            Stmt::MatchBang {
                gate: Available,
                scrutinee: name("e"),
                clauses: clauses(),
            },
            Stmt::While {
                cond: name("e"),
                body: body(),
            },
            Stmt::WhileBang {
                gate: Available,
                bang: Available,
                cond: name("e"),
                body: body(),
            },
            Stmt::For {
                var: id("i"),
                from: name("e"),
                direction: crate::tree::ForDirection::To,
                to: name("e"),
                body: body(),
            },
            Stmt::ForEach {
                pat: LinearPat::new(Pat::Name(ValueRef::single(id("i")))).unwrap(),
                source: ForSource::Expr(name("e")),
                body: body(),
            },
            Stmt::TryWith {
                gate: Available,
                body: body(),
                clauses: clauses(),
            },
            Stmt::TryFinally {
                body: body(),
                finally: name("e"),
            },
        ];
        fn index(s: &Stmt) -> usize {
            match s {
                Stmt::Expr(_) => 0,
                Stmt::DoBang { .. } => 1,
                Stmt::Return { .. } => 2,
                Stmt::ReturnFrom { .. } => 3,
                Stmt::Yield(_) => 4,
                Stmt::YieldFrom(_) => 5,
                Stmt::IfThenElse { .. } => 6,
                Stmt::Match { .. } => 7,
                Stmt::MatchBang { .. } => 8,
                Stmt::While { .. } => 9,
                Stmt::WhileBang { .. } => 10,
                Stmt::For { .. } => 11,
                Stmt::ForEach { .. } => 12,
                Stmt::TryWith { .. } => 13,
                Stmt::TryFinally { .. } => 14,
            }
        }
        let indices: Vec<usize> = statements.iter().map(index).collect();
        assert_eq!(
            indices,
            (0..15).collect::<Vec<_>>(),
            "one statement of each kind"
        );
        statements
    }

    /// One example of each binding allowed in a computation expression.
    fn one_of_each_binding() -> Vec<CompItem> {
        let items = vec![
            CompItem::Let(
                crate::tree::LocalBindings::new(LetBindings::NonRec(Box::new(value(
                    "y",
                    name("e"),
                ))))
                .unwrap(),
            ),
            CompItem::Use(crate::tree::UseBinding {
                doc: None,
                name: crate::tree::UseName::Named(ValueName::Ident(id("y"))),
                value: name("e"),
            }),
            CompItem::LetBang(
                LetBang::new(
                    Available,
                    Pat::Name(ValueRef::single(id("y"))),
                    name("e"),
                    Vec::new(),
                )
                .unwrap(),
            ),
            CompItem::UseBang(crate::tree::UseBang {
                gate: Available,
                name: crate::tree::UseName::Named(ValueName::Ident(id("y"))),
                value: name("e"),
            }),
        ];
        let kinds: Vec<usize> = items
            .iter()
            .map(|item| match item {
                CompItem::Stmt(_) => 0,
                CompItem::Let(_) => 1,
                CompItem::Use(_) => 2,
                CompItem::LetBang(_) => 3,
                CompItem::UseBang(_) => 4,
            })
            .collect();
        assert_eq!(
            kinds,
            (1..5).collect::<Vec<_>>(),
            "one binding of each kind"
        );
        items
    }

    /// The text of each of [`one_of_each_binding`]'s items, in order.
    const BINDING_TEXTS: [&str; 4] = [
        "let y = (e)",
        "use y = (e)",
        "let! (y) = (e)",
        "use! y = (e)",
    ];

    /// Expected output for [`one_of_each_statement`], indented by `col`.
    /// The flag says whether the printer can guarantee a single line.
    fn statement_texts(col: &str) -> [(String, bool); 15] {
        [
            ("e".to_owned(), true),
            ("do! (e)".to_owned(), true),
            ("return (e)".to_owned(), true),
            ("return! (e)".to_owned(), true),
            ("yield (e)".to_owned(), true),
            ("yield! (e)".to_owned(), true),
            ("if (d) then return (a)".to_owned(), false),
            (format!("match (e) with\n{col}| (p) -> return (a)"), false),
            (format!("match! (e) with\n{col}| (p) -> return (a)"), false),
            ("while (e) do return (a) done".to_owned(), false),
            ("while! (e) do return (a) done".to_owned(), false),
            ("for i = (e) to (e) do return (a) done".to_owned(), false),
            ("for (i) in (e) do return (a) done".to_owned(), false),
            (
                format!("try return (a)\n{col}with\n{col}| (p) -> return (a)"),
                false,
            ),
            (format!("try return (a)\n{col}finally (e)"), false),
        ]
    }

    /// Each kind of statement, alone in a body, prints with its own keywords.
    #[test]
    fn each_statement_kind_prints_its_own_keywords() {
        for (s, (text, one_line)) in one_of_each_statement()
            .into_iter()
            .zip(statement_texts(BODY))
        {
            let expected = if one_line {
                format!("let x = (async {{ {text} }})\n")
            } else {
                in_async(&text)
            };
            assert_eq!(let_x(computation(Comp::stmt(s))), expected);
        }
    }

    /// An `if` at the start of a branch needs its own line. F# reads
    /// `else if` on one line as `elif`.
    #[test]
    fn multiline_branches_start_below_else() {
        let with_else = |branch: Comp| {
            let_x(computation(Comp::stmt(Stmt::IfThenElse {
                cond: name("c"),
                then_branch: Box::new(ret("b")),
                else_branch: Some(Box::new(branch)),
            })))
        };
        let head = format!("if (c) then return (b)\n{BODY}else");
        let deeper = format!("{BODY}  ");
        for (s, (text, one_line)) in one_of_each_statement()
            .into_iter()
            .zip(statement_texts(&deeper))
        {
            let alone = if one_line {
                format!("{head} {text}")
            } else {
                format!("{head}\n{deeper}{text}")
            };
            assert_eq!(with_else(Comp::stmt(s.clone())), in_async(&alone));
            let first = Comp {
                init: vec![CompItem::Stmt(s)],
                ..ret("e")
            };
            assert_eq!(
                with_else(first),
                in_async(&format!("{head}\n{deeper}{text}\n{deeper}return (e)"))
            );
        }
        for (item, text) in one_of_each_binding().into_iter().zip(BINDING_TEXTS) {
            let first = Comp {
                init: vec![item],
                ..ret("e")
            };
            assert_eq!(
                with_else(first),
                in_async(&format!("{head}\n{deeper}{text}\n{deeper}return (e)"))
            );
        }
    }

    /// Check alignment at the top level and inside a `then` branch.
    #[test]
    fn clauses_with_and_finally_align_with_the_enclosing_statement() {
        let clause = |p: &str, r: &str| crate::tree::CompClause::<DefaultVersion, InBuilder> {
            pat: LinearPat::new(Pat::Name(ValueRef::single(id(p)))).unwrap(),
            guard: None,
            body: ret(r),
        };
        let clauses = || Vec1::new(clause("p", "a"), vec![clause("q", "b")]);
        /// The statement's text, given its column's indentation.
        type Text = fn(&str) -> String;
        let statements: [(Stmt, Text); 4] = [
            (
                Stmt::Match {
                    scrutinee: name("s"),
                    clauses: clauses(),
                },
                |col| format!("match (s) with\n{col}| (p) -> return (a)\n{col}| (q) -> return (b)"),
            ),
            (
                Stmt::MatchBang {
                    gate: Available,
                    scrutinee: name("s"),
                    clauses: clauses(),
                },
                |col| {
                    format!("match! (s) with\n{col}| (p) -> return (a)\n{col}| (q) -> return (b)")
                },
            ),
            (
                Stmt::TryWith {
                    gate: Available,
                    body: Box::new(ret("t")),
                    clauses: clauses(),
                },
                |col| {
                    format!(
                        "try return (t)\n{col}with\n{col}| (p) -> return (a)\n{col}| (q) -> return (b)"
                    )
                },
            ),
            (
                Stmt::TryFinally {
                    body: Box::new(ret("t")),
                    finally: name("f"),
                },
                |col| format!("try return (t)\n{col}finally (f)"),
            ),
        ];
        for (stmt, text) in statements {
            assert_eq!(
                let_x(computation(Comp::stmt(stmt.clone()))),
                in_async(&text(BODY))
            );
            let nested = Stmt::IfThenElse {
                cond: name("c"),
                then_branch: Box::new(Comp::stmt(stmt)),
                else_branch: None,
            };
            assert_eq!(
                let_x(computation(Comp::stmt(nested))),
                in_async(&format!(
                    "if (c) then\n{BODY}  {}",
                    text(&format!("{BODY}  "))
                ))
            );
        }
    }

    #[test]
    fn single_line_elements_share_a_line_and_statements_take_one_each() {
        let literal = Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
            name("a"),
            vec![name("b")],
        )))));
        assert_eq!(let_x(literal), "let x = ([(a); (b)])\n");
        let comprehension = Expr::Array(Some(Box::new(list_comp(CollectionComp::stmt(
            ListStmt::ForEach {
                pat: LinearPat::new(Pat::Name(ValueRef::single(id("y")))).unwrap(),
                source: ForSource::Expr(name("ys")),
                body: Box::new(CollectionComp {
                    init: vec![ListItem::Stmt(ListStmt::Yield(name("y")))],
                    last: ListStmt::Expr(stmt_expr(name("z"))),
                }),
            },
        )))));
        assert_eq!(
            let_x(comprehension),
            "let x =\n  ([|for (y) in (ys) do\n       yield (y)\n       z done|])\n"
        );
        assert_eq!(let_x(Expr::Array(None)), "let x = ([||])\n");
    }

    /// Try all lists of one to three elements drawn from names and
    /// two-line computation expressions.
    #[test]
    fn a_multiline_element_forces_breaks_on_both_sides() {
        let two_lines = || {
            computation(Comp {
                init: vec![CompItem::Stmt(Stmt::DoBang {
                    gate: Available,
                    expr: name("a"),
                })],
                last: Stmt::Return {
                    gate: Available,
                    expr: name("b"),
                },
            })
        };
        let col = "    ";
        let text = |multi: bool| {
            if multi {
                format!("(async {{\n{col}   do! (a)\n{col}   return (b) }})")
            } else {
                "(n)".to_owned()
            }
        };
        let mut shapes: Vec<Vec<bool>> = vec![Vec::new()];
        for _ in 0..3 {
            shapes = shapes
                .iter()
                .flat_map(|s| {
                    [false, true].map(|m| {
                        let mut s = s.clone();
                        s.push(m);
                        s
                    })
                })
                .collect();
            for shape in &shapes {
                let items: Vec<Expr> = shape
                    .iter()
                    .map(|&m| if m { two_lines() } else { name("n") })
                    .collect();
                let literal = Expr::List(Some(Box::new(ListBody::Elements(
                    Vec1::from_vec(items).expect("one or more"),
                ))));
                let open = if shape.contains(&true) {
                    "let x =\n  (["
                } else {
                    "let x = (["
                };
                let mut expected = format!("{open}{}", text(shape[0]));
                for pair in shape.windows(2) {
                    if pair[0] || pair[1] {
                        expected.push('\n');
                        expected.push_str(col);
                    } else {
                        expected.push_str("; ");
                    }
                    expected.push_str(&text(pair[1]));
                }
                expected.push_str("])\n");
                assert_eq!(let_x(literal), expected, "{shape:?}");
            }
        }
    }

    /// A tuple of 63 names uses all 64 nodes the printer can inspect.
    /// Adding one more name forces a break before and after the tuple,
    /// even if the tuple itself prints on one line.
    #[test]
    fn an_element_of_more_than_64_nodes_starts_a_line() {
        for (names, separator) in [(63, "; "), (64, "\n    ")] {
            let tuple = Expr::Tuple(
                Vec2::from_vec((0..names).map(|_| name("a")).collect()).expect("two or more"),
            );
            let literal = Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
                name("b"),
                vec![tuple, name("c")],
            )))));
            let tuple_text = format!("({})", vec!["(a)"; names].join(", "));
            assert_eq!(
                let_x(literal),
                format!("let x =\n  ([(b){separator}{tuple_text}{separator}(c)])\n"),
                "{names} names"
            );
        }
    }

    /// A list literal of `n` integers.
    fn long_list(n: i32) -> Expr {
        let items = (1..n).map(|i| Expr::Const(Const::Int32(i))).collect();
        Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
            Expr::Const(Const::Int32(0)),
            items,
        )))))
    }

    /// A list literal of `n` copies of `element`.
    fn list_of(n: usize, element: &Expr) -> Expr {
        let items = vec![element.clone(); n - 1];
        Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
            element.clone(),
            items,
        )))))
    }

    /// A computation expression of two lines.
    fn two_statements() -> Expr {
        computation(Comp {
            init: vec![CompItem::Stmt(Stmt::DoBang {
                gate: Available,
                expr: name("a"),
            })],
            last: Stmt::Return {
                gate: Available,
                expr: name("b"),
            },
        })
    }

    /// `{ new I with member this.M = (a) }`, on two lines.
    fn one_member() -> Expr {
        object(
            1,
            MemberBody::Expr {
                params: MemberParams::none(),
                return_type: None,
                expr: name("a"),
            },
        )
    }

    /// An object expression of an interface, with `n` members that each have this body.
    fn object(n: usize, body: MemberBody<DefaultVersion>) -> Expr {
        let member = InstanceMember {
            self_id: SelfId::Name(id("this")),
            member: MemberDefn {
                doc: None,
                attributes: Vec::new(),
                name: id("M"),
                body,
            },
        };
        Expr::Object(Box::new(InterfaceImpl {
            interface: NamedType {
                name: EntityRef::single(id("I")),
                args: Vec::new(),
            },
            members: vec![member; n],
        }))
    }

    #[test]
    fn a_wide_prefix_is_not_repeated_per_element() {
        // `(s, [0; 0; …])`, the prefix and the list growing together.
        let tuple = |n: usize| {
            let prefix = Expr::Const(Const::String("x".repeat(n)));
            let items = (1..n).map(|_| Expr::Const(Const::Int32(0))).collect();
            let list = Expr::List(Some(Box::new(ListBody::Elements(Vec1::new(
                Expr::Const(Const::Int32(0)),
                items,
            )))));
            let_x(Expr::Tuple(Vec2::new(prefix, list, Vec::new()))).len()
        };
        let (small, large) = (tuple(100), tuple(1000));
        assert!(
            large <= 11 * small,
            "{small} bytes for 100, {large} for 1000"
        );
    }

    /// Build an expression containing a given number of copies of another.
    type Siblings = fn(usize, &Expr) -> Expr;

    /// Each builder returns an expression containing `n` copies of the
    /// same subexpression. Try both adjacent elements and nested chains.
    fn siblings() -> Vec<(&'static str, Siblings)> {
        fn copies(n: usize, e: &Expr) -> Vec<Expr> {
            vec![e.clone(); n]
        }
        fn two(n: usize, e: &Expr) -> Vec2<Expr> {
            Vec2::from_vec(copies(n, e)).expect("two or more")
        }
        fn one<T>(items: Vec<T>) -> Vec1<T> {
            Vec1::from_vec(items).expect("one or more")
        }
        fn clauses(n: usize, e: &Expr, guarded: bool) -> Vec1<MatchClause> {
            let clause = || MatchClause {
                pat: LinearPat::new(Pat::Wildcard).unwrap(),
                guard: guarded.then(|| e.clone()),
                result: if guarded { name("r") } else { e.clone() },
            };
            one((0..n).map(|_| clause()).collect())
        }
        fn chain(n: usize, e: &Expr, link: fn(Box<Expr>, Expr) -> Expr) -> Expr {
            copies(n, e)
                .into_iter()
                .fold(name("f"), |rest, e| link(Box::new(rest), e))
        }
        vec![
            ("tuple", |n, e| Expr::Tuple(two(n, e))),
            ("list", list_of),
            ("record", |n, e| Expr::Record {
                copy: None,
                fields: one(copies(n, e)
                    .into_iter()
                    .map(|e| (LongIdent::single(id("A")), e))
                    .collect()),
            }),
            ("argument list", |n, e| Expr::MethodApp {
                func: Box::new(name("M")),
                args: Args::Positional(two(n, e)),
            }),
            ("named arguments", |n, e| Expr::MethodApp {
                func: Box::new(name("M")),
                args: Args::Named {
                    positional: Vec::new(),
                    named: NamedArgs::new(one((0..n)
                        .map(|i| NamedArg {
                            value: e.clone(),
                            ..named_arg(&format!("a{:04}", i), "e")
                        })
                        .collect()))
                    .expect("each its own name"),
                },
            }),
            ("application", |n, e| {
                chain(n, e, |func, arg| Expr::App {
                    func,
                    arg: Box::new(arg),
                })
            }),
            ("sequence", |n, e| {
                chain(n, e, |rest, e| Expr::Sequential(Box::new(e), rest))
            }),
            ("let", |n, e| {
                chain(n, e, |body, e| Expr::LetIn {
                    bindings: crate::tree::LocalBindings::new(LetBindings::NonRec(Box::new(
                        value("x", e),
                    )))
                    .unwrap(),
                    body,
                })
            }),
            ("let and sequence", |n, e| {
                chain(n / 2, e, |rest, e| Expr::LetIn {
                    bindings: crate::tree::LocalBindings::new(LetBindings::NonRec(Box::new(
                        value("x", e.clone()),
                    )))
                    .unwrap(),
                    body: Box::new(Expr::Sequential(Box::new(e), rest)),
                })
            }),
            ("recursive group", |n, e| {
                let bindings = (0..n).map(|i| value(&format!("x{i:04}"), e.clone()));
                let bindings = LetBindings::Rec(one(bindings.collect()));
                Expr::LetIn {
                    bindings: crate::tree::LocalBindings::new(bindings)
                        .unwrap_or_else(|_| panic!("each has its own name")),
                    body: Box::new(name("x")),
                }
            }),
            ("match", |n, e| Expr::Match {
                scrutinee: Box::new(name("s")),
                clauses: clauses(n, e, false),
            }),
            ("guards", |n, e| Expr::Function(clauses(n, e, true))),
            ("try with", |n, e| Expr::TryWith {
                body: Box::new(name("s")),
                clauses: clauses(n, e, false),
            }),
            ("statements", |n, e| {
                computation(Comp {
                    init: copies(n, e)
                        .into_iter()
                        .map(|e| CompItem::Stmt(Stmt::Yield(e)))
                        .collect(),
                    ..ret("a")
                })
            }),
            ("object", |n, e| {
                let body = MemberBody::Expr {
                    params: MemberParams::none(),
                    return_type: None,
                    expr: e.clone(),
                };
                object(n, body)
            }),
            ("accessors", |n, e| {
                let get = Getter {
                    index: GetterIndex::none(),
                    return_type: None,
                    body: e.clone(),
                };
                let set = Setter {
                    params: SetterParams::new(Vec::new(), Pat::Wildcard).expect("no name"),
                    return_type: None,
                    body: e.clone(),
                };
                object(
                    n,
                    MemberBody::Accessors(Box::new(Accessors::GetSet { get, set })),
                )
            }),
        ]
    }

    /// Ten times as many elements should take about ten times as much
    /// space. Try single-line elements, multiline elements and a mixture.
    #[test]
    fn siblings_print_in_linear_space() {
        // A chain of a thousand is deeper than a test thread prints.
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(check_siblings)
            .expect("spawn")
            .join()
            .expect("each form is linear");
    }

    fn check_siblings() {
        for (form, of) in siblings() {
            for element in [name("a"), two_statements(), one_member()] {
                let size = |n| let_x(of(n, &element)).len();
                let (small, large) = (size(100), size(1000));
                assert!(
                    large <= 11 * small,
                    "{form}: {small} bytes for 100, {large} for 1000 of {element:?}"
                );
            }
            // The siblings, and one expression of as many lines after them.
            let size = |n| {
                let lines = computation(Comp {
                    init: vec![CompItem::Stmt(Stmt::Yield(name("a"))); n],
                    ..ret("a")
                });
                let_x(Expr::Tuple(Vec2::new(of(n, &name("a")), lines, Vec::new()))).len()
            };
            let (small, large) = (size(100), size(1000));
            assert!(
                large <= 11 * small,
                "{form}: {small} bytes for 100, {large} for 1000, then as many lines"
            );
        }
    }

    /// Try multiline attributes on record fields and on abstract member
    /// parameters, both in a single group and in separate groups.
    #[test]
    fn attributes_that_break_lines_print_in_linear_space() {
        let attributes = || {
            vec![Attribute::<DefaultVersion> {
                name: EntityRef::single(id("A")),
                args: ConstructorArgs::Value(two_statements()),
            }]
        };
        let int = || Type::Name(EntityRef::single(id("int")));
        let label = |i: usize| id(&format!("x{i:04}"));
        let param = |i| SlotParam {
            label: Some(ParamLabel {
                attributes: attributes(),
                is_optional: false,
                name: label(i),
            }),
            ty: int(),
        };
        let slot = |groups: Vec1<Vec1<SlotParam<DefaultVersion>>>| {
            let slot = AbstractSlot {
                doc: None,
                attributes: Vec::new(),
                name: id("M"),
                signature: SlotSignature::Method {
                    params: SlotParams::new(groups).expect("each its own name"),
                    return_type: int(),
                },
            };
            TypeRepr::Slots(Vec1::new(slot, Vec::new()))
        };
        let fields = |n: usize| {
            let fields = (0..n).map(|i| RecordField {
                doc: None,
                attributes: attributes(),
                is_mutable: false,
                name: label(i),
                ty: int(),
            });
            TypeRepr::Record {
                fields: Vec1::from_vec(fields.collect()).expect("one or more"),
                members: Vec::new(),
            }
        };
        let one_group = |n: usize| {
            let group = Vec1::from_vec((0..n).map(param).collect());
            slot(Vec1::new(group.expect("one or more"), Vec::new()))
        };
        let one_each = |n: usize| {
            let groups = (0..n).map(|i| Vec1::new(param(i), Vec::new())).collect();
            slot(Vec1::from_vec(groups).expect("one or more"))
        };
        let size = |repr| {
            let name = EntityName::new(id("T")).expect("a type's name");
            let defn = TypeDefn::new(Vec::new(), None, name, Vec::new(), repr).expect("a type");
            file(vec![ModuleDecl::Types(Vec1::new(defn, Vec::new()))]).len()
        };
        for (what, small, large) in [
            ("fields", size(fields(100)), size(fields(1000))),
            ("one group", size(one_group(100)), size(one_group(1000))),
            ("a group each", size(one_each(100)), size(one_each(1000))),
        ] {
            assert!(
                large <= 11 * small,
                "{what}: {small} bytes for 100, {large} for 1000"
            );
        }
    }

    /// Changing the attributes, name or parameters of a record type
    /// must leave the indentation of its field attributes unchanged.
    #[test]
    fn a_wide_type_header_is_not_repeated_per_line() {
        let attribute = |e| Attribute::<DefaultVersion> {
            name: EntityRef::single(id("A")),
            args: ConstructorArgs::Value(e),
        };
        let text = |attributes: Vec<_>, name: &str, typars: Vec<crate::names::TyparName>| {
            let field = RecordField {
                doc: None,
                attributes: vec![attribute(two_statements())],
                is_mutable: false,
                name: id("x"),
                ty: Type::Name(EntityRef::single(id("int"))),
            };
            let repr = TypeRepr::Record {
                fields: Vec1::new(field, Vec::new()),
                members: Vec::new(),
            };
            let name = EntityName::new(id(name)).expect("a type's name");
            let defn = TypeDefn::new(attributes, None, name, typars, repr).expect("a type");
            file(vec![ModuleDecl::Types(Vec1::new(defn, Vec::new()))])
        };
        let below = |text: String| text.split_once('\n').expect("two lines").1.to_owned();
        let narrow = below(text(Vec::new(), "T", Vec::new()));
        let wide = "x".repeat(200);
        let string = Expr::Const(Const::String(wide.clone()));
        for wide in [
            text(vec![attribute(string)], "T", Vec::new()),
            text(Vec::new(), &wide.to_uppercase(), Vec::new()),
            text(
                Vec::new(),
                "T",
                vec![crate::names::TyparName::new(&wide).expect("a variable")],
            ),
        ] {
            assert_eq!(below(wide), narrow);
        }
    }

    /// Check that each level adds a fixed amount of indentation even
    /// when the neighbouring expressions are wide.
    #[test]
    fn a_level_of_nesting_indents_by_a_fixed_width() {
        type Nest = fn(Box<Expr>, Expr) -> Expr;
        let nests: [(&str, Nest); 5] = [
            ("left operand", |lhs, e| Expr::Infix {
                op: InfixOperator::new(Operator::new("+").unwrap()).unwrap(),
                lhs,
                rhs: Box::new(e),
            }),
            ("right operand", |rhs, e| Expr::Infix {
                op: InfixOperator::new(Operator::new("+").unwrap()).unwrap(),
                lhs: Box::new(e),
                rhs,
            }),
            ("tail", |tail, e| Expr::Cons {
                head: Box::new(e),
                tail,
            }),
            ("tuple", |e, wide| {
                Expr::Tuple(Vec2::new(wide, *e, Vec::new()))
            }),
            ("else", |rest, e| Expr::IfThenElse {
                cond: Box::new(name("c")),
                then_branch: Box::new(e),
                else_branch: Some(rest),
            }),
        ];
        let wide = Expr::Const(Const::String("x".repeat(200)));
        for (form, nest) in nests {
            for beside in [name("a"), wide.clone(), two_statements()] {
                let indentation = |depth: usize| {
                    let e =
                        (0..depth).fold(two_statements(), |e, _| nest(Box::new(e), beside.clone()));
                    let text = let_x(e);
                    let indent = |line: &str| line.len() - line.trim_start().len();
                    text.lines().map(indent).max().expect("a line")
                };
                let (shallow, deep) = (indentation(10), indentation(100));
                assert!(
                    deep - shallow <= 3 * 90,
                    "{form}: {shallow} columns at 10, {deep} at 100"
                );
            }
        }
    }

    #[test]
    fn a_long_list_drops_on_a_small_stack() {
        let list = long_list(256_000);
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || drop(list))
            .expect("spawn")
            .join()
            .expect("the drop does not overflow");
    }

    /// Count the bytes scanned by [`Printer::column`]. The printer
    /// should never have to scan a byte twice.
    #[test]
    fn the_column_is_counted_once_per_character() {
        // Each expression asks for its column, on one ever longer line.
        let items: Vec<Expr> = (0..20_000).map(|_| computation(ret("a"))).collect();
        let tuple = Expr::Tuple(Vec2::from_vec(items).expect("two or more"));
        let decls = crate::tree::ModuleDecls::new(vec![ModuleDecl::Expr(tuple)]);
        let file = FileContents::AnonModule(decls.expect("one list"));
        let p = super::print_file(&file.into(), 64);
        assert_eq!(p.out.lines().count(), 1);
        assert!(p.scanned <= p.out.len(), "{} of {}", p.scanned, p.out.len());
    }

    #[test]
    fn an_accessor_shorthand_is_a_bare_path() {
        let e = Expr::DotLambda {
            gate: Available,
            path: LongIdent(Vec1::new(id("A"), vec![id("type")])),
        };
        assert_eq!(let_x(e), "let x = (_.A.``type``)\n");
    }

    #[test]
    fn extra_parentheses_distinguish_unit_from_an_empty_argument_list() {
        let unit = || Expr::Const(Const::Unit);
        let given = Expr::App {
            func: Box::new(name("f")),
            arg: Box::new(unit()),
        };
        assert_eq!(let_x(given), "let x = (f (()))\n");
        let call = |args| Expr::MethodApp {
            func: Box::new(name("f")),
            args,
        };
        assert_eq!(let_x(call(Args::Empty)), "let x = (f ())\n");
        let pair = Args::Positional(Vec2::new(unit(), name("a"), Vec::new()));
        assert_eq!(let_x(call(pair)), "let x = (f ((()), (a)))\n");
    }

    #[test]
    fn attributes_without_arguments_omit_parentheses() {
        let marked = |args| {
            file(vec![ModuleDecl::NestedModule(NestedModule {
                doc: None,
                attributes: vec![crate::tree::Attribute {
                    name: EntityRef::single(id("A")),
                    args,
                }],
                access: None,
                name: EntityName::new(id("M")).unwrap(),
                body: ModuleBody::NonRec(crate::tree::ModuleDecls::default()),
            })])
        };
        let unit = ConstructorArgs::Value(Expr::Const(Const::Unit));
        assert_eq!(
            marked(ConstructorArgs::List(Args::Empty)),
            "[<A>]\nmodule M = begin end\n"
        );
        assert_eq!(marked(unit), "[<A(())>]\nmodule M = begin end\n");
    }

    #[test]
    fn only_nested_unit_patterns_need_extra_parentheses() {
        type Params = crate::tree::Params<DefaultVersion>;
        let unit = || Pat::Const(Const::Unit);
        let x = || Pat::Name(ValueRef::single(id("x")));
        let pair = Pat::Tuple(Vec2::new(unit(), x(), Vec::new()));
        let params = || Params::new(Vec1::new(unit(), vec![pair.clone(), unit()])).unwrap();

        let lambda = Expr::Lambda {
            params: params(),
            body: Box::new(name("x")),
        };
        assert_eq!(let_x(lambda), "let x = fun () ((()), (x)) () -> (x)\n");

        let function = ModuleDecl::Let(
            ModuleBindings::new(LetBindings::NonRec(Box::new(binding(
                BindingHead::Function {
                    access: None,
                    name: ValueName::Ident(id("f")),
                    params: params(),
                },
                name("x"),
            ))))
            .unwrap(),
        );
        assert_eq!(file(vec![function]), "let f () ((()), (x)) () = (x)\n");
    }

    #[test]
    fn nested_modules_indent_their_declarations() {
        let inner = NestedModule {
            doc: None,
            attributes: Vec::new(),
            access: None,
            name: EntityName::new(id("N")).unwrap(),
            body: ModuleBody::NonRec(crate::tree::ModuleDecls::default()),
        };
        let outer = NestedModule {
            doc: None,
            attributes: Vec::new(),
            access: None,
            name: EntityName::new(id("M")).unwrap(),
            body: ModuleBody::NonRec(
                crate::tree::ModuleDecls::new(vec![
                    ModuleDecl::NestedModule(inner),
                    ModuleDecl::Expr(Expr::Const(Const::Unit)),
                ])
                .expect("one list"),
            ),
        };
        assert_eq!(
            file(vec![ModuleDecl::NestedModule(outer)]),
            "module M =\n  module N = begin end\n  ()\n"
        );
    }

    /// Check indentation for both module attributes and declarations.
    #[test]
    fn each_nested_module_adds_two_spaces_of_indentation() {
        let module = |n: &str, with_attribute: bool, mut decls: Vec<ModuleDecl>| {
            decls.push(ModuleDecl::Expr(Expr::Const(Const::Unit)));
            let attributes = if with_attribute {
                vec![crate::tree::Attribute {
                    name: EntityRef::single(id("T")),
                    args: ConstructorArgs::List(Args::Empty),
                }]
            } else {
                Vec::new()
            };
            ModuleDecl::NestedModule(NestedModule {
                doc: None,
                attributes,
                access: None,
                name: EntityName::new(id(n)).unwrap(),
                body: ModuleBody::NonRec(crate::tree::ModuleDecls::new(decls).expect("one list")),
            })
        };
        for with_attribute in [false, true] {
            let nested = module(
                "A",
                with_attribute,
                vec![module(
                    "B",
                    with_attribute,
                    vec![module("C", with_attribute, Vec::new())],
                )],
            );
            let attr = |depth: usize| {
                if with_attribute {
                    format!("{}[<T>]\n", "  ".repeat(depth))
                } else {
                    String::new()
                }
            };
            assert_eq!(
                file(vec![nested]),
                format!(
                    "{}module A =\n{}  module B =\n{}    module C =\n      ()\n    ()\n  ()\n",
                    attr(0),
                    attr(1),
                    attr(2)
                )
            );
        }
    }
}
