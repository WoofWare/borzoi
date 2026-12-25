//! The reference printer.
//!
//! It favours being obviously right over being readable:
//!
//! * Every expression, pattern and type is parenthesised, so precedence,
//!   associativity and what a trailing construct swallows never arise
//!   (`if c then a else b; d`, `a :: b : T`, a `match` inside a `match`).
//!   Computation-expression statements are the exception: F#'s checker refuses
//!   a control construct in parentheses there, so statements are bare and only
//!   their operands are parenthesised. An expression statement is bare too,
//!   unless bare F# would read it otherwise (an `if` as the statement, `a = b`
//!   in a builder's braces as a record's field), which only a list takes in
//!   parentheses ([`crate::tree::needs_parentheses`]).
//! * An expression that may break lines, or a record type whose fields'
//!   attributes may, has a line of its own, two columns in
//!   from what it is part of (`Printer::block`), so its column is by how deep it
//!   is nested and not by what stands before it; one surely on one line stays on
//!   the line it is met on. A line in between is F#'s only where nothing on the
//!   line before opened an offside context further right, and where a break is
//!   not itself read:
//!   * a `|` clause, a `when` guard, a member's or a slot's keyword and a `..`
//!     start the line they would share, as F# holds what follows each to its
//!     column;
//!   * a named argument's value and a range's bound stay beside the `=` or the
//!     `..`, after which F# takes no break;
//!   * the elements of a list and the fields of a record that break lines start
//!     lines in the first's column with no `;`, which F# would read as inside the
//!     value before it.
//!
//!   Three constructs break lines whatever is in them: `let rec … and …` (and
//!   `let! … and! …`), whose `and` F# accepts only at the start of a line in its
//!   `let`'s column; the members of an object expression; and a computation
//!   expression's body, whose statements F# separates only by layout, one per
//!   line in the column of the first (a list's comprehension too), with each
//!   later part of a statement (`else`, a `|` clause, `with`, `finally`) starting
//!   a line in the statement's column.
//! * Expressions use the verbose forms (`let … in`, `do … done`), which need no
//!   layout.
//!
//! So the text is linear in the size of the tree times the depth of its nesting:
//! a line is indented by a few columns for each expression it is inside, and by
//! the name an argument it is inside is passed by, or the prefix operator applied
//! to it. A chain of
//! applications, of sequences or of `let … in` is one level however long it is.
//! A chain of anything else (`a + b + c`, `a :: b :: c`, `else if`) nests, a level
//! for each link, so one whose links break lines prints to text quadratic in its
//! length.
//!
//! Elsewhere layout matters only between declarations: each starts its own
//! line, and a nested module's declarations are indented two columns past it.

use crate::names::{EntityPath, Ident, LongIdent, Operator, PrefixOperator, TyparName, ValueName};
use crate::tree::{
    AbstractSlot, Access, Args, AsAlias, Attribute, Binding, BindingHead, Comp, CompClause,
    CompItem, Const, ConstructorArgs, Context, Expr, ForDirection, ForSource, ImplFile,
    InstanceMember, InterfaceImpl, LetBindings, ListBody, MatchClause, Member, MemberDefn,
    ModuleDecl, NamedType, NamespaceName, NestedModule, ParamGroup, Pat, Range, SelfId, SlotParam,
    Stmt, Type, TypeAppHead, TypeDefn, TypeMember, TypeRepr, UnionField, UseName,
    needs_parentheses,
};
use crate::version::{Gate, Version};

/// `file` as F# source.
///
/// The output favours being obviously right over being readable. Every
/// expression, pattern and type is parenthesised, and expressions use the verbose
/// forms (`let … in`, `do … done`); the module docs of the printer say why each
/// choice is made, and what bounds the length of the text.
pub fn print_impl_file<V: Version>(file: &ImplFile<V>) -> String {
    print_file(file, 64).out
}

/// [`print_impl_file`], but with every expression on a line of its own, down to
/// each name. What a line break may stand before is what this layout breaks
/// before, so a test that holds it to F# holds every break the other makes.
#[doc(hidden)]
pub fn print_impl_file_with_every_break<V: Version>(file: &ImplFile<V>) -> String {
    print_file(file, 0).out
}

/// `file`, with an expression surely on one line only if it is of at most
/// `one_line_nodes` nodes.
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
    match file {
        ImplFile::AnonModule(decls) => p.decls(decls.decls(), 0),
        ImplFile::NamedModule(m) => {
            p.attribute_line(&m.attributes, 0);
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
        ImplFile::Namespaces(namespaces) => {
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
    /// How far into `out` [`Printer::column`] has counted, and the column at
    /// that point: each character is counted once, so asking the column at
    /// every statement of a long line stays linear.
    counted: usize,
    column_at_counted: usize,
    /// The column of the first character of what is being written: a
    /// declaration, a statement, or an expression inside its parentheses. A line
    /// broken inside it starts here, or two columns in ([`Printer::block`]).
    home: usize,
    /// How many nodes one question of [`Printer::on_one_line`] looks at.
    one_line_nodes: usize,
    /// How many lines [`Printer::newline_at`] has broken.
    breaks: usize,
    /// How many bytes [`Printer::column`] has scanned in all.
    #[cfg(test)]
    scanned: usize,
}

impl Printer {
    /// The start of a line at `depth`, which what the line holds is written from.
    fn indent(&mut self, depth: usize) {
        for _ in 0..depth {
            self.out.push_str("  ");
        }
        self.home = 2 * depth;
    }

    /// What `write` writes, from the next column on, which is a few past
    /// [`Printer::home`] if it breaks lines.
    fn starting_here(&mut self, write: impl FnOnce(&mut Self)) {
        self.starting_after(0, write);
    }

    /// [`Printer::starting_here`], after something `width` columns wide that F#
    /// takes no line break after, so that the lines `write` breaks are indented
    /// past it. Nothing else a tree makes wide may stand between `home` and what
    /// breaks lines, or its width is repeated on each of them.
    fn starting_after(&mut self, width: usize, write: impl FnOnce(&mut Self)) {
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

    /// What `write` writes, on a line of its own two columns in from what it is
    /// part of, unless it prints `on_one_line` or starts where that does. So its
    /// column does not depend on what is written before it.
    fn block(&mut self, on_one_line: bool, write: impl FnOnce(&mut Self)) {
        if !on_one_line && self.column() > self.home {
            self.newline_at(self.home + 2);
        }
        self.starting_here(write);
    }

    /// Whether `e` surely prints without a line break. It may answer no for an
    /// expression that could, never yes for one that breaks lines; it looks at no
    /// more than a fixed number of nodes, so asking it of every expression costs
    /// time linear in the tree.
    fn on_one_line<V: Version>(&self, e: &Expr<V>) -> bool {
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
                self.long_ident(target);
            }
            ModuleDecl::NestedModule(_) => unreachable!("printed above"),
            ModuleDecl::ModuleAbbrev { name, target } => {
                self.out.push_str("module ");
                self.ident(name);
                self.out.push_str(" = ");
                self.long_ident(target);
            }
            ModuleDecl::Types(defns) => {
                for (i, defn) in defns.as_slice().iter().enumerate() {
                    if i > 0 {
                        self.out.push('\n');
                        self.indent(depth);
                        self.out.push_str("and");
                    } else {
                        self.out.push_str("type");
                    }
                    self.type_defn(defn, depth);
                }
            }
            ModuleDecl::Extension(e) => {
                self.out.push_str("type ");
                self.long_ident(e.name());
                self.typars(e.typars());
                self.members(e.members(), depth, |p, m, _| p.member(m));
            }
            ModuleDecl::Exception(exn) => {
                self.out.push_str("exception ");
                self.case(exn.name().ident(), exn.fields());
            }
        }
        self.out.push('\n');
    }

    fn nested_module<V: Version>(&mut self, m: &NestedModule<V>, depth: usize) {
        self.attribute_line(&m.attributes, depth);
        self.indent(depth);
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

    /// The column the next character lands in, in UTF-16 code units, which is
    /// how FCS's offside rule counts.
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

    /// A `let` group. Each `and` starts a line in the `let`'s column: on the
    /// `let`'s own line, the body's offside context is still open, and F#
    /// rejects the `and`.
    fn let_bindings<V: Version>(&mut self, bindings: &LetBindings<V>) {
        match bindings {
            LetBindings::NonRec(b) => {
                self.out.push_str("let");
                self.binding(b);
            }
            LetBindings::Rec(bs) => {
                for (i, b) in bs.as_slice().iter().enumerate() {
                    if i == 0 {
                        self.out.push_str("let rec");
                    } else {
                        self.newline_at(self.home);
                        self.out.push_str("and");
                    }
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
        self.bound(b.body());
    }

    /// What a `let` binds. A lambda is bare: F# takes the names of a compiled
    /// method's parameters off the lambdas written directly as its body, and
    /// stops at a parenthesis, where it makes up a name for a parameter that
    /// is a pattern.
    fn bound<V: Version>(&mut self, body: &Expr<V>) {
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

    /// The members of a type at `depth`, if it has any, on lines of their own
    /// between `with` and `end`: without them, F# places a member by the column
    /// of the definition's first field or case (FS0010). `member` writes one at
    /// the depth it is given.
    fn members<M>(
        &mut self,
        members: &[M],
        depth: usize,
        mut member: impl FnMut(&mut Self, &M, usize),
    ) {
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
                let one_line =
                    (fields.as_slice().iter()).all(|f| self.attributes_on_one_line(&f.attributes));
                self.out.push(' ');
                self.block(one_line, |p| {
                    p.out.push_str("{ ");
                    p.starting_here(|p| {
                        p.separated(fields.as_slice(), "; ", |p, f| {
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
                for case in cases.as_slice() {
                    self.out.push_str(" | ");
                    self.case(case.name().ident(), case.fields());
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

    /// An abstract slot. Each argument of a group, and the type the slot
    /// gives, has parentheses of its own, so that a tuple is one argument and a
    /// function given is no further group.
    fn abstract_slot<V: Version>(&mut self, slot: &AbstractSlot<V>) {
        self.own_line_attributes(&slot.attributes);
        self.out.push_str("abstract ");
        self.ident(&slot.name);
        self.out.push_str(" : ");
        for group in slot.params.groups() {
            // F# holds the parameters after a line broken in a group to its
            // column, so one after a `*` starts further in than the next group.
            let home = self.home;
            for (i, param) in group.as_slice().iter().enumerate() {
                if i > 0 {
                    self.out.push_str(" * ");
                    self.home = home + 2;
                }
                self.slot_param(param);
            }
            self.home = home;
            self.out.push_str(" -> ");
        }
        self.ty(&slot.ty);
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
        self.own_line_attributes(&member.attributes);
        self.out.push_str("member ");
        match self_id {
            SelfId::Name(name) => self.ident(name),
            SelfId::Underscore(_) => self.out.push('_'),
        }
        self.out.push('.');
        self.member_defn(member);
    }

    /// An implementation at `depth`, its members between `with` and `end`. One
    /// of none has neither, as F# takes no `with end`.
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
        self.long_ident(&i.name);
        if !i.args.is_empty() {
            self.type_args(&i.args);
        }
    }

    /// A member from its name on.
    fn member_defn<V: Version>(&mut self, m: &MemberDefn<V>) {
        self.ident(&m.name);
        for group in m.params.groups() {
            self.out.push(' ');
            self.param_group(group);
        }
        if let Some(ty) = &m.return_type {
            self.out.push_str(" : ");
            self.ty(ty);
        }
        self.out.push_str(" = ");
        self.expr(&m.body);
    }

    /// A group of a member's parameters. The outermost parentheses are the
    /// argument list's and each argument has its own, so that a tuple alone,
    /// `((a, b))`, is one argument, and `(())` one of type `unit`.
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
        self.ident(name);
        for (i, field) in fields.iter().enumerate() {
            self.out.push_str(if i == 0 { " of " } else { " * " });
            if let Some(name) = &field.name {
                self.ident(name);
                self.out.push_str(" : ");
            }
            self.ty(&field.ty);
        }
    }

    /// A module's attributes, on a line of their own at `depth`, or nothing.
    /// After the `module` keyword, FCS's offside rule misreads a `let` with
    /// attributes inside an attribute's argument.
    fn attribute_line<V: Version>(&mut self, attrs: &[Attribute<V>], depth: usize) {
        if attrs.is_empty() {
            return;
        }
        self.indent(depth);
        self.attribute_list(attrs);
        self.out.push('\n');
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

    /// `[<A; B(arg)>]` before a member or a slot, whose keyword starts the next
    /// line, or nothing. F# holds what the member is to the column of the keyword.
    fn own_line_attributes<V: Version>(&mut self, attrs: &[Attribute<V>]) {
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
                p.long_ident(&a.name);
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

    /// `e` without its own parentheses, at the column [`Printer::home`] says;
    /// its operands keep theirs.
    fn expr_bare<V: Version>(&mut self, e: &Expr<V>) {
        debug_assert_eq!(self.column(), self.home, "an expression away from home");
        match e {
            Expr::Const(c) => self.constant(c),
            Expr::Null => self.out.push_str("null"),
            Expr::Name(name) => self.long_ident(name),
            Expr::OpValue(op) => self.operator_value(op),
            Expr::App { func, arg } => {
                self.head(func);
                self.out.push(' ');
                self.argument(arg);
            }
            Expr::MethodApp { func, args } => {
                self.head(func);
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
                        p.copied(copy);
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
            Expr::FieldGet { expr, field } => self.member_of(expr, field),
            Expr::TypeApp { head, args } => {
                match head {
                    TypeAppHead::Name(name) => self.long_ident(name),
                    TypeAppHead::Member { expr, name } => self.member_of(expr, name),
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
                self.long_ident(target);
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
                self.rest(body);
            }
            Expr::Sequential(a, b) => {
                self.expr(a);
                self.out.push_str("; ");
                self.rest(b);
            }
            Expr::Typed { expr, ty } => {
                self.annotated(expr);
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
                    Expr::Name(name) => self.long_ident(name),
                    other => self.expr(other),
                }
                self.out.push_str(" { ");
                self.comp(body);
                self.out.push_str(" }");
            }
        }
    }

    /// What follows `a; ` or `let … in `. Another sequence or `let` is bare, on
    /// a line in the column of the one before it, so that a chain of them does
    /// not drift right: F# reads each to run as far right as it can, and the
    /// parentheses round the first end them all.
    fn rest<V: Version>(&mut self, e: &Expr<V>) {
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

    /// What a lambda gives. A function is bare: F#'s checker reads how many
    /// arguments a method's argument takes off the functions written directly
    /// in one another, stopping at a parenthesis, and chooses among the
    /// method's overloads by it. A lambda and a `function` run as far right as
    /// they can, so the parentheses round the outermost end each of them.
    fn lambda_body<V: Version>(&mut self, body: &Expr<V>) {
        match body {
            Expr::Lambda { .. } | Expr::Function(_) | Expr::DotLambda { .. } => {
                self.block(self.on_one_line(body), |p| p.expr_bare(body))
            }
            _ => self.expr(body),
        }
    }

    /// The record a copy-and-update copies. A name is bare: F# reads the
    /// fields it keeps straight from a value it is given by name, and binds
    /// anything else, `(t)` included, to a local first.
    fn copied<V: Version>(&mut self, e: &Expr<V>) {
        match e {
            Expr::Name(name) => self.long_ident(name),
            _ => self.expr(e),
        }
    }

    /// What an annotation annotates. A name, an operator's value, a type
    /// application or a member of one is bare: F#'s checker looks for the name
    /// `nameof (x : t)` gives through parentheses only until it meets the
    /// annotation, so `nameof ((x) : t)` has none. Each is atomic, an
    /// operator's value in its own parentheses.
    fn annotated<V: Version>(&mut self, e: &Expr<V>) {
        match e {
            Expr::Name(_) | Expr::OpValue(_) => self.expr_bare(e),
            _ if e.starts_with_type_app() => self.expr_bare(e),
            _ => self.expr(e),
        }
    }

    /// `(e).name`. A type application, and a member of one, is bare: in
    /// parentheses it is a value, and `C<(int)>` may be a type, whose member
    /// this is, or `C<(int)>.A` one nested in it. Which it is is by the root of
    /// the whole chain `((r).a).b`, so the chain is written in one go.
    fn member_of<V: Version>(&mut self, e: &Expr<V>, name: &Ident) {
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

    /// A type argument of an expression. A variable is bare: F# takes `'T` in
    /// `nameof<'T>` and refuses `('T)` (FS3250).
    fn type_argument(&mut self, t: &Type) {
        match t {
            Type::Var(name) => self.typar(name),
            _ => self.ty(t),
        }
    }

    /// What an application applies. A name, a member access, either with type
    /// arguments, or another application is bare: in parentheses, F#'s checker makes a method a
    /// function value before applying it, which loses its named and optional
    /// arguments and its overloads, and checks an application without the
    /// arguments that follow it, so that a custom operation (`pick (1) (2)`)
    /// is none and a function's arity is not met; and a type's name in
    /// parentheses, `(C<(int)>) ()`, constructs nothing. Each stays the head
    /// without parentheses: the first three are atomic, and application associates to
    /// the left. An operator that is only ever prefix is another application,
    /// and binds tighter than the one it heads (`!(f) (a)`); one that is also
    /// infix binds looser (`-(f) (a)` negates `f a`), so F# takes it as a head
    /// only in parentheses, as it does what is left but an operator's value,
    /// which it reads alike either way.
    fn head<V: Version>(&mut self, func: &Expr<V>) {
        match func {
            Expr::Name(name) => self.long_ident(name),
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

    /// One argument, passed whole. A tuple takes a second pair of parentheses,
    /// or F#'s checker reads its elements as an argument list.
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

    /// `(a, b, x = c)`. A named argument's name is bare, so it is not
    /// parenthesised like every other expression; a positional argument is.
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

    /// The elements of a list or the fields of a record. Those on one line share
    /// it, `; ` apart; one whose `value` may break lines starts a line of its own
    /// in the first's column, and so does the one after it. F# reads a `;` after a
    /// field's value that has a line of its own as one inside the value.
    fn rows<T, V: Version>(
        &mut self,
        items: &[T],
        value: impl Fn(&T) -> &Expr<V>,
        mut each: impl FnMut(&mut Self, &T),
    ) {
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
        self.out.push('\n');
        self.breaks += 1;
        self.out.extend(std::iter::repeat_n(' ', column));
        self.counted = self.out.len();
        self.column_at_counted = column;
    }

    /// A computation expression's body, its statements one per line in the
    /// column of the first. On one line, `do! a; b` is `do!` of the sequence,
    /// and `if c then a else b; d` puts `d` in the `else`; F# separates
    /// statements by layout, and by nothing else that keeps them statements.
    /// A list literal's elements are statements too, so each has a line.
    fn comp<V: Version, K: Context>(&mut self, c: &Comp<V, K>) {
        self.block(self.comp_on_one_line(c), |p| p.comp_items(c));
    }

    fn comp_items<V: Version, K: Context>(&mut self, c: &Comp<V, K>) {
        for item in &c.init {
            match item {
                CompItem::Stmt(s) => self.stmt(s),
                CompItem::Let(bindings) => self.let_bindings(bindings.bindings()),
                CompItem::Use(u) => self.use_binding("use ", &u.name, &u.value),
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

    /// A statement. A construct of several parts puts each later part
    /// (`else`, each `|` clause, `with`, `finally`) at the start of a line in
    /// the statement's column, so no part can read as the end of the statement
    /// nested in the part before it. `done` is the exception: at the start of a
    /// line in that column F# reads it as the next statement, and as a closing
    /// keyword it ends whatever is open before it on its line.
    fn stmt<V: Version, K: Context>(&mut self, s: &Stmt<V, K>) {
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

    /// `(a) .. (b)` or `(a) .. (s) .. (b)`, bare: in parentheses a range is
    /// an expression, which F# has no range as.
    fn range<V: Version>(&mut self, r: &Range<V>) {
        match &r.step {
            Some(step) => self.bounds(&[&r.from, step, &r.to]),
            None => self.bounds(&[&r.from, &r.to]),
        }
    }

    /// `(a) .. (b) .. (c)`. For a bound that breaks lines, the `..` before it
    /// starts a line, as F# takes no break after one, to the right of the first
    /// bound, where F# would read one in its column as the start of the next
    /// element.
    fn bounds<V: Version>(&mut self, bounds: &[&Expr<V>]) {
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

    /// Each `| pat [when guard] -> result`, all on the line of what they are part
    /// of if that prints `on_one_line`, or each on one of its own in its column:
    /// F# holds what a clause gives to the column of the first `|`.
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

    /// ` when guard`, or nothing. F# holds the guard to the column of the `when`,
    /// which starts a line for one that breaks lines.
    fn guard<V: Version>(&mut self, guard: Option<&Expr<V>>) {
        let Some(guard) = guard else { return };
        self.out.push(' ');
        self.block(self.on_one_line(guard), |p| p.keyword_expr("when ", guard));
    }

    // ---- patterns: each `(…)` ----

    /// A parameter of a function or of a lambda: its pattern, and `()` bare,
    /// as F# reads `f ()` as a function of no parameter and `f (())` as one
    /// of a parameter it generates and matches against `()`.
    fn parameter<V: Version>(&mut self, p: &Pat<V>) {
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
            Pat::Name(name) => self.long_ident(name),
            Pat::Ctor { name, exprs, last } => {
                self.long_ident(name);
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
            Type::Name(name) => self.long_ident(name),
            Type::App { head, args } => {
                self.long_ident(head);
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
        // A recursive group breaks the line before each `and`.
        Expr::LetIn { bindings, body } => match bindings.bindings() {
            LetBindings::NonRec(b) => all(&mut [b.body(), &**body].into_iter()),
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

/// Worked examples of the printer's spelling choices, one per hazard. The
/// round-trip oracle in `borzoi-cst`'s tests is what checks they are right;
/// these pin what the output looks like.
#[cfg(test)]
mod tests {
    use super::print_impl_file;
    use crate::names::{Ident, InfixOperator, LongIdent, Operator, ValueName};
    use crate::tree::{
        AbstractSlot, Attribute, Const, ConstructorArgs, InBuilder, InCollection, InstanceMember,
        InterfaceImpl, ListBody, MemberDefn, MemberParams, NamedArgs, NamedType, ParamLabel,
        RecordField, SelfId, SlotParam, SlotParams, Type, TypeDefn, TypeRepr,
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
    type ImplFile = crate::tree::ImplFile<DefaultVersion>;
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
        Expr::Name(LongIdent::single(id(s)))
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
        print_impl_file(&ImplFile::AnonModule(
            crate::tree::ModuleDecls::new(decls).expect("one list"),
        ))
    }

    /// `let x = body` as a file. It must print the same after a declaration
    /// on a line of its own, so a column counted from anywhere but the start
    /// of its line fails every case that prints through here.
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

    /// Every name of one to three characters from a pool holding each end of
    /// each character class of the plain shape `[A-Za-z_][A-Za-z0-9_']*` and
    /// a character past it where `Ident` takes one (`[` and `{` past the
    /// letters, `/` and `:` around the digits, `DEL`, and non-ASCII letters)
    /// prints bare exactly when it has that shape and is not in
    /// [`crate::names::QUOTED_WORDS`]; and every word of that list, and every
    /// reserved identifier `borzoi-cst`'s lexer lists, prints quoted. Which
    /// words F# reserves is held to FCS by `borzoi-cst`'s `print_roundtrip`
    /// tests.
    #[test]
    fn a_name_is_bare_exactly_when_it_has_the_plain_ascii_shape() {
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
                        Expr::Name(LongIdent::single(ident)),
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

    /// An F# string literal's value, for the escapes the printer writes: `\"`,
    /// `\\`, `\uXXXX` and `\UXXXXXXXX`. Panics on anything else, an
    /// unescaped quote included.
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

    /// For a character on each side of every boundary the escaping draws (the
    /// printable range's ends, the quote and the backslash and their
    /// neighbours, the last character `\u` spells and the first `\U` does,
    /// and the ends of the scalar values), a string of it prints as one line
    /// of printable ASCII that reads back as the string. A printable character
    /// other than the quote and the backslash is itself; any other is the
    /// shortest escape that holds it.
    #[test]
    fn a_string_of_each_boundary_character_reads_back_from_one_printable_line() {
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
    fn a_field_access_is_parenthesised_so_a_literal_is_not_a_float() {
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
    fn a_constructor_reads_its_arguments_as_a_call_does() {
        let new = |args| Expr::New {
            ty: NamedType {
                name: LongIdent(Vec1::new(id("A"), vec![id("T")])),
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
    fn each_bound_of_a_slice_is_in_parentheses_and_the_range_in_none() {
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
        let int = || Vec1::new(Type::Name(LongIdent::single(id("int"))), Vec::new());
        let applied = |head| Expr::TypeApp { head, args: int() };
        let c = || applied(TypeAppHead::Name(LongIdent::single(id("C"))));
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
                head: TypeAppHead::Name(LongIdent::single(id("f"))),
                args: var
            }),
            "let x = (f<'T, (_)>)\n"
        );
    }

    #[test]
    fn an_application_that_heads_an_application_is_bare() {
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
    fn a_lambdas_body_that_is_a_function_is_bare() {
        let fun = |x: &str, body| Expr::Lambda {
            params: crate::tree::Params::new(Vec1::new(
                Pat::Name(LongIdent::single(id(x))),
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
    fn a_let_binds_a_lambda_bare_and_any_other_function_in_parentheses() {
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
    fn a_pattern_binding_is_parenthesised_so_it_does_not_define_a_function() {
        let some_x = Pat::Ctor {
            name: LongIdent::single(id("Some")),
            exprs: Vec::new(),
            last: Box::new(Pat::Name(LongIdent::single(id("x")))),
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
    fn a_prefix_application_is_its_operator_before_its_parenthesised_operand() {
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
    fn each_and_starts_a_line_in_its_lets_column() {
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

    /// The `and` lines up with the `let` in UTF-16 code units, whatever the
    /// widths of what precedes it, here the name an argument is passed by: a
    /// character of one, two, three and four bytes in UTF-8, the last of them two
    /// code units.
    #[test]
    fn an_and_counts_its_column_in_utf16_code_units() {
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

    /// The `and` keeps its `let`'s column when the binding before it asks for
    /// columns of its own.
    #[test]
    fn an_and_keeps_its_column_after_a_body_that_counts_columns() {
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
    fn a_tuple_argument_is_parenthesised_twice_and_an_argument_list_once() {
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
    fn an_argument_given_as_an_option_is_marked_before_its_name() {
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
    fn a_named_arguments_name_is_bare() {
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
    fn each_named_argument_is_given_its_own_name() {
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
    fn a_list_that_names_an_argument_twice_is_handed_back() {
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

    /// What `let x = (async { … })` prints for a body that prints as `body` and
    /// takes more than one line.
    fn in_async(body: &str) -> String {
        format!("let x =\n  (async {{\n{BODY}{body} }})\n")
    }

    #[test]
    fn a_computation_expressions_statements_are_bare_and_one_per_line() {
        let body = Comp {
            init: vec![
                CompItem::LetBang(
                    LetBang::new(
                        Available,
                        Pat::Name(LongIdent::single(id("x"))),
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

    /// Each `and!` starts a line in its `let!`'s column, after a value that
    /// asks for no column and after one that asks for its own.
    #[test]
    fn each_and_bang_starts_a_line_in_its_let_bangs_column() {
        let and = |p: &str, e: &str| crate::tree::AndBang::<DefaultVersion> {
            gate: Available,
            pat: Pat::Name(LongIdent::single(id(p))),
            value: name(e),
        };
        for (value, text) in [
            (name("a"), "(a)"),
            (computation(ret("a")), "(async { return (a) })"),
        ] {
            let let_bang = LetBang::new(
                Available,
                Pat::Name(LongIdent::single(id("x"))),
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
    fn a_statement_shaped_expression_statement_keeps_its_parentheses() {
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
    fn a_do_element_is_parenthesised_and_a_do_statement_bare() {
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

    /// Every list body of one to three expression statements, each `do u` or
    /// `v`: it is a comprehension exactly when some statement is a bare `do`,
    /// wherever it stands, and then prints one statement per line, several of them
    /// on lines after the `let`'s.
    #[test]
    fn a_list_body_is_a_comprehension_exactly_when_a_statement_is_a_bare_do() {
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
    fn a_statements_later_parts_start_lines_in_its_column() {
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

    /// One statement of each kind a builder's body holds, `if` the only one
    /// without an `else`, and which kind each is: `index` matches on every
    /// kind, so the compiler holds the list to the enum.
    fn one_of_each_statement() -> Vec<Stmt> {
        let clauses = || {
            Vec1::new(
                crate::tree::CompClause::<DefaultVersion, InBuilder> {
                    pat: LinearPat::new(Pat::Name(LongIdent::single(id("p")))).unwrap(),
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
                pat: LinearPat::new(Pat::Name(LongIdent::single(id("i")))).unwrap(),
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

    /// One item of each kind that binds rather than states.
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
                name: crate::tree::UseName::Named(ValueName::Ident(id("y"))),
                value: name("e"),
            }),
            CompItem::LetBang(
                LetBang::new(
                    Available,
                    Pat::Name(LongIdent::single(id("y"))),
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

    /// The text of each of [`one_of_each_statement`]'s statements, in order,
    /// when it starts at the column `col` indents to, and whether that is all on
    /// one line for the printer: a statement of parts is not, though it may
    /// print on one.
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

    /// An `else` branch of one statement on one line shares the `else`'s, and any
    /// other starts the next line two columns in: so an `if` first in a branch is
    /// never on the `else`'s line, where F# reads `else if` as `elif`.
    #[test]
    fn an_else_ends_its_line_before_a_branch_that_may_break_lines() {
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

    /// Each `|` clause, `with` and `finally` starts a line in its statement's
    /// column, for the statement first in a body and for one in an `if`'s
    /// `then`, whose column is past the body's.
    #[test]
    fn each_clause_with_and_finally_starts_a_line_in_its_statements_column() {
        let clause = |p: &str, r: &str| crate::tree::CompClause::<DefaultVersion, InBuilder> {
            pat: LinearPat::new(Pat::Name(LongIdent::single(id(p)))).unwrap(),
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
                pat: LinearPat::new(Pat::Name(LongIdent::single(id("y")))).unwrap(),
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

    /// Every list literal of one to three elements, each a name or a
    /// two-line computation expression: two neighbours share a line, `; `
    /// apart, exactly when both are names, and otherwise the later starts a
    /// line in the first's column.
    #[test]
    fn neighbouring_elements_share_a_line_exactly_when_both_print_on_one() {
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

    /// An expression is taken to print on one line when the printer can tell so
    /// from 64 nodes: a tuple of 63 names shares its line with the names on
    /// either side of it, and one of 64, though it prints on one line too,
    /// starts a line of its own and so does the name after it.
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
        Expr::Object(Box::new(InterfaceImpl {
            interface: NamedType {
                name: LongIdent::single(id("I")),
                args: Vec::new(),
            },
            members: vec![InstanceMember {
                self_id: SelfId::Name(id("this")),
                member: MemberDefn {
                    attributes: Vec::new(),
                    name: id("M"),
                    params: MemberParams::new(Vec::new()).expect("no parameter"),
                    return_type: None,
                    body: name("a"),
                },
            }],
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

    /// An expression of a number of copies of another.
    type Siblings = fn(usize, &Expr) -> Expr;

    /// Each way an expression has any number of others in it, side by side or in a
    /// chain that nests: what it is of `n` copies of an expression.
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
                let Expr::Object(object) = one_member() else {
                    unreachable!("an object expression")
                };
                let mut member = object.members[0].clone();
                member.member.body = e.clone();
                Expr::Object(Box::new(InterfaceImpl {
                    members: vec![member; n],
                    ..*object
                }))
            }),
        ]
    }

    /// Ten times the siblings print to about ten times the text, if each breaks
    /// lines, if each alone is on one line, and if only what ends them breaks any.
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

    /// The fields of a record type, and the parameters of an abstract slot in one
    /// group and in one each, whose attributes break lines: ten times as many
    /// print to about ten times the text.
    #[test]
    fn attributes_that_break_lines_print_in_linear_space() {
        let attributes = || {
            vec![Attribute::<DefaultVersion> {
                name: LongIdent::single(id("A")),
                args: ConstructorArgs::Value(two_statements()),
            }]
        };
        let int = || Type::Name(LongIdent::single(id("int")));
        let label = |i: usize| id(&format!("x{i:04}"));
        let param = |i| SlotParam {
            label: Some(ParamLabel {
                attributes: attributes(),
                is_optional: false,
                name: label(i),
            }),
            ty: int(),
        };
        let slot = |groups: Vec<Vec1<SlotParam<DefaultVersion>>>| {
            let slot = AbstractSlot {
                attributes: Vec::new(),
                name: id("M"),
                params: SlotParams::new(groups).expect("each its own name"),
                ty: int(),
            };
            TypeRepr::Slots(Vec1::new(slot, Vec::new()))
        };
        let fields = |n: usize| {
            let fields = (0..n).map(|i| RecordField {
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
            slot(vec![
                Vec1::from_vec((0..n).map(param).collect()).expect("one or more"),
            ])
        };
        let one_each = |n: usize| slot((0..n).map(|i| Vec1::new(param(i), Vec::new())).collect());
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

    /// The attributes of a record's fields break lines in the same columns
    /// whatever the type's header is: its attributes, its name and its parameters.
    #[test]
    fn a_wide_type_header_is_not_repeated_per_line() {
        let attribute = |e| Attribute::<DefaultVersion> {
            name: LongIdent::single(id("A")),
            args: ConstructorArgs::Value(e),
        };
        let text = |attributes: Vec<_>, name: &str, typars: Vec<crate::names::TyparName>| {
            let field = RecordField {
                attributes: vec![attribute(two_statements())],
                is_mutable: false,
                name: id("x"),
                ty: Type::Name(LongIdent::single(id("int"))),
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

    /// What an expression is nested in moves its lines a fixed number of columns
    /// right for each level, whatever stands beside it at each: so text is at most
    /// quadratic in the depth of the nesting that no chain writes flat.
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

    /// `Printer::scanned` meters the text each count of a column reads, and
    /// adds up to no more than the output: each byte at most once. The meter
    /// sees that text only: a scan of anything else that gives the same
    /// column is invisible to it, and a count from anywhere but the start of
    /// the line fails `let_x`.
    #[test]
    fn the_column_is_counted_once_per_character() {
        // Each expression asks for its column, on one ever longer line.
        let items: Vec<Expr> = (0..20_000).map(|_| computation(ret("a"))).collect();
        let tuple = Expr::Tuple(Vec2::from_vec(items).expect("two or more"));
        let file = ImplFile::AnonModule(
            crate::tree::ModuleDecls::new(vec![ModuleDecl::Expr(tuple)]).expect("one list"),
        );
        let p = super::print_file(&file, 64);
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
    fn a_unit_argument_is_in_parentheses_and_no_argument_is_not() {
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
    fn an_attribute_given_nothing_has_no_parentheses() {
        let marked = |args| {
            file(vec![ModuleDecl::NestedModule(NestedModule {
                attributes: vec![crate::tree::Attribute {
                    name: LongIdent::single(id("A")),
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
    fn a_unit_parameter_is_bare_and_a_unit_pattern_inside_one_is_not() {
        type Params = crate::tree::Params<DefaultVersion>;
        let unit = || Pat::Const(Const::Unit);
        let x = || Pat::Name(LongIdent::single(id("x")));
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
    fn a_nested_modules_declarations_are_indented() {
        let inner = NestedModule {
            attributes: Vec::new(),
            access: None,
            name: EntityName::new(id("N")).unwrap(),
            body: ModuleBody::NonRec(crate::tree::ModuleDecls::default()),
        };
        let outer = NestedModule {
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

    /// Each level of nested module indents its declarations, and its
    /// attributes' line, two more columns.
    #[test]
    fn each_level_of_nested_module_indents_two_more_columns() {
        let module = |n: &str, with_attribute: bool, mut decls: Vec<ModuleDecl>| {
            decls.push(ModuleDecl::Expr(Expr::Const(Const::Unit)));
            let attributes = if with_attribute {
                vec![crate::tree::Attribute {
                    name: LongIdent::single(id("T")),
                    args: ConstructorArgs::List(Args::Empty),
                }]
            } else {
                Vec::new()
            };
            ModuleDecl::NestedModule(NestedModule {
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
