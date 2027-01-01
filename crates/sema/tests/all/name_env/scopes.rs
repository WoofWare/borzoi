//! The part of the walk that is inside expressions: what each binds, and where that
//! is in scope (`TcExpr` and `TcPat`, CheckExpressions.fs and CheckPatterns.fs).
//!
//! A form that binds nothing is only descended through. Computation expressions
//! and the members of an object expression aren't followed, and nothing is known
//! inside them.

use std::rc::Rc;

use borzoi_assembly::op_name::compile_op_name;
use borzoi_cst::syntax::*;

use super::declared::*;
use super::environment::Table;
use super::lookup::{Meaning, Position, look_up};
use super::walk::{GLOBAL, Walk, active_name, names, text};

/// What a pattern may bind.
enum Bound {
    Name(SyntaxToken),
    /// A parameter that is an active pattern.
    Active(ActivePatName),
    /// Whether it does isn't known.
    Perhaps(SyntaxToken, Mark),
}

impl Bound {
    fn name(&self) -> Name {
        match self {
            Bound::Name(token) | Bound::Perhaps(token, _) => text(token),
            Bound::Active(pattern) => active_name(pattern),
        }
    }
}

impl Walk<'_> {
    /// An expression in the environment as it is.
    pub(super) fn expression(&mut self, node: &SyntaxNode) {
        self.site(node);
        self.part(node);
    }

    /// An expression, or part of one, that the site around it covers.
    fn part(&mut self, node: &SyntaxNode) {
        let around = self.environment.clone();
        if node.children().any(|c| RecordSpread::can_cast(c.kind())) {
            // The spread's type joins the names of the record's other parts.
            return self.unknown_site(node);
        }
        if let Some(clause) = MatchClause::cast(node.clone()) {
            self.bind(clause.pat());
            self.expressions([clause.guard(), clause.result()]);
            self.environment = around;
            return;
        }
        match Expr::cast(node.clone()) {
            Some(Expr::Fun(function)) => {
                self.parameters(function.args(), false);
                self.expressions([function.body()]);
            }
            Some(Expr::ForEach(each)) => {
                self.expressions([each.enum_expr()]);
                self.bind(each.pat());
                self.expressions([each.body()]);
            }
            Some(Expr::For(count)) => {
                self.expressions([count.from_expr(), count.to_expr()]);
                if let Some(token) = count.ident() {
                    self.add_local(&token);
                }
                self.expressions([count.body()]);
            }
            Some(Expr::LetOrUse(local)) if !local.is_bang() => self.local(&local),
            Some(Expr::LetOrUse(_) | Expr::Computation(_)) => self.unknown_site(node),
            Some(Expr::ObjExpr(object)) => {
                self.expressions([object.arg()]);
                for member in object.members().chain(object.extra_impls()) {
                    self.unknown_site(member.syntax());
                }
                for binding in object.bindings() {
                    self.unknown_site(binding.syntax());
                }
            }
            _ => node.children().for_each(|child| self.part(&child)),
        }
        self.environment = around;
    }

    fn expressions<const N: usize>(&mut self, all: [Option<Expr>; N]) {
        for expression in all.into_iter().flatten() {
            self.expression(expression.syntax());
        }
    }

    /// `let ... in ...` and `use`.
    fn local(&mut self, declaration: &LetOrUseExpr) {
        let public: Access = Rc::from([]);
        let bindings: Vec<Binding> = declaration.bindings().collect();
        let mut heads = Vec::new();
        for binding in &bindings {
            let attributes = self.attributes(binding.attributes());
            if attributes.unknown || attributes.literal {
                // F# allows no attribute here, and makes a constant of it if it can.
                return self.unknown_site(declaration.syntax());
            }
            heads.push(self.value(&public, binding, false));
        }
        let values = |heads: &[Option<(Option<Value>, SyntaxNode)>]| -> Vec<Rc<Value>> {
            let values = heads
                .iter()
                .flatten()
                .filter_map(|(value, _)| value.clone());
            values.map(Rc::new).collect()
        };
        if declaration.is_rec() {
            for binding in &bindings {
                self.unknown_site(binding.syntax());
            }
            for value in values(&heads).iter().rev() {
                self.environment.add_value(value);
            }
        }
        for (binding, head) in bindings.iter().zip(&heads) {
            self.binding(binding, head.as_ref(), declaration.is_rec());
        }
        if !declaration.is_rec() {
            for value in &values(&heads) {
                self.environment.add_value(value);
            }
        }
        // One whose head isn't a name binds what its pattern does.
        let patterns = bindings
            .iter()
            .zip(&heads)
            .filter(|(_, head)| head.is_none());
        let patterns: Vec<Pat> = patterns.filter_map(|(b, _)| b.pat()).collect();
        self.bind(patterns);
        self.expressions([declaration.body()]);
    }

    /// What is inside a binding, whose head is given if it's a name.
    pub(super) fn binding(
        &mut self,
        binding: &Binding,
        head: Option<&(Option<Value>, SyntaxNode)>,
        is_rec: bool,
    ) {
        let around = self.environment.clone();
        let cases = head.and_then(|(value, _)| Some(&value.as_ref()?.cases));
        let cases = cases.filter(|cases| !cases.is_empty());
        if let Some(cases) = cases {
            self.environment.add_active_pattern_results(cases);
        }
        if !is_rec {
            self.site(binding.syntax());
        }
        for attributes in binding.attributes().filter(|_| cases.is_some()) {
            self.unknown_site(attributes.syntax());
        }
        if let Some((_, head)) = head
            && let Some(Pat::LongIdent(function)) = Pat::cast(head.clone())
        {
            self.parameters(function.args(), is_rec);
        }
        if let Some(of) = binding.return_type().filter(|_| !is_rec) {
            // It's the type of the body.
            self.site(of.syntax());
        }
        if !is_rec {
            // The attributes of parameters, and of what is returned, are read outside.
            // A lambda's parameters are the function's too.
            let inside = std::mem::replace(&mut self.environment, around.clone());
            let own =
                |n: &SyntaxNode| Pat::can_cast(n.kind()) || BindingReturnInfo::can_cast(n.kind());
            let mut signature: Vec<SyntaxNode> = binding.syntax().children().filter(own).collect();
            let mut value = binding.expr();
            while let Some(Expr::Fun(function)) = value {
                signature.extend(function.args().map(|p| p.syntax().clone()));
                value = function.body();
            }
            let attributes = signature.iter().flat_map(|n| n.descendants());
            for list in attributes.filter_map(AttributeList::cast) {
                self.site(list.syntax());
            }
            self.environment = inside;
        }
        self.expressions([binding.expr()]);
        self.environment = around;
    }

    // ---- patterns ------------------------------------------------------------------

    fn add_local(&mut self, token: &SyntaxToken) {
        let value = Value {
            name: compile_op_name(&text(token)).into(),
            place: self.place(token),
            access: Rc::from([]),
            literal: false,
            cases: Vec::new(),
        };
        self.environment.add_value(&Rc::new(value));
    }

    fn bind(&mut self, patterns: impl IntoIterator<Item = Pat>) {
        let mut bound = Vec::new();
        for pattern in patterns {
            self.bound_by(&pattern, &mut bound);
        }
        for name in &bound {
            match name {
                Bound::Name(token) => self.add_local(token),
                Bound::Active(pattern) => {
                    if let Some(value) = self.active(Rc::from([]), pattern) {
                        self.environment.add_value(&Rc::new(value));
                    }
                }
                Bound::Perhaps(token, mark) => self.environment.add_unknown(Mark {
                    cause: mark.cause,
                    hides: Hides::Expressions,
                    name: Some(text(token)),
                }),
            }
        }
    }

    /// A function's parameters, which are functions of one another
    /// (`PushCurriedPatternsToExpr`, SyntaxTreeOps.fs:436): each is in scope at the
    /// next one's type. One that isn't just a name is matched in the body, after all
    /// of the others, but for its type.
    fn parameters(&mut self, parameters: impl Iterator<Item = Pat>, is_rec: bool) {
        // Those of a recursive function are read before its name is there, and some
        // of them again after.
        let site = |walk: &mut Self, node: &SyntaxNode| {
            if !is_rec {
                walk.site(node);
            }
        };
        let mut later = Vec::new();
        for parameter in parameters {
            // The types of a tuple are read before any of its names is there.
            site(self, parameter.syntax());
            let mut names = Vec::new();
            for pattern in parts_of_tuple(parameter).into_iter().map(without_type) {
                let is_name = self.is_just_names(&pattern);
                if is_name {
                    names.push(pattern.clone());
                } else if let Pat::As(whole) = &pattern
                    && let Some(name @ Pat::Named(_)) = whole.rhs()
                {
                    // It names the parameter as well.
                    names.push(name);
                }
                // A name with a capital is bound once more, as it might have been a
                // case (`SynSimplePatAlternativeIdInfo`).
                if !is_name || matches!(pattern, Pat::LongIdent(_)) {
                    later.push(pattern);
                }
            }
            self.bind(names);
        }
        for pattern in later {
            site(self, pattern.syntax());
            self.bind([pattern]);
        }
    }

    /// Whether a parameter, [`without_type`], is a name. One that means something in
    /// a pattern isn't.
    fn is_just_names(&self, pattern: &Pat) -> bool {
        match pattern {
            Pat::Named(_) => true,
            Pat::LongIdent(path) => {
                let mut bound = Vec::new();
                self.bound_by(pattern, &mut bound);
                let alone = path.args().next().is_none() && path.name_pat_pairs().is_none();
                alone && matches!(bound.as_slice(), [Bound::Name(_)])
            }
            Pat::OptionalVal(_) | Pat::Wildcard(_) => true,
            _ => false,
        }
    }

    fn bound_by(&self, pattern: &Pat, out: &mut Vec<Bound>) {
        match pattern {
            Pat::Named(named) => match named.active_pat_name() {
                Some(active) => out.push(Bound::Active(active)),
                None => out.extend(named.ident().map(Bound::Name)),
            },
            Pat::OptionalVal(named) => out.extend(named.ident().map(Bound::Name)),
            Pat::LongIdent(path) => self.bound_by_path(path, out),
            Pat::Record(record) => {
                for field in record.fields() {
                    let mut bound = Vec::new();
                    field
                        .pat()
                        .iter()
                        .for_each(|p| self.bound_by(p, &mut bound));
                    let label = field.name().and_then(|n| n.idents().last());
                    let labels = label.map(|l| self.environment.entries(Table::Labels, &text(&l)));
                    if labels.is_some_and(|l| l.known.is_empty()) {
                        // F# leaves the field out if no type has the label, but one may
                        // that has it only by its path, or by the type of the value.
                        let (cause, hides, name) = (Cause::NotCopied, Hides::Expressions, None);
                        bound = perhaps(bound, &Mark { cause, hides, name });
                    }
                    out.extend(bound);
                }
            }
            Pat::Or(either) => {
                // One name for both sides, which the first declares.
                let mut right = Vec::new();
                either.lhs().iter().for_each(|p| self.bound_by(p, out));
                either
                    .rhs()
                    .iter()
                    .for_each(|p| self.bound_by(p, &mut right));
                let left: Vec<Name> = out.iter().map(Bound::name).collect();
                out.extend(right.into_iter().filter(|b| !left.contains(&b.name())));
            }
            _ => self.bound_in(pattern.syntax(), out),
        }
    }

    /// By the patterns in `node`, which isn't one that binds a name itself.
    fn bound_in(&self, node: &SyntaxNode, out: &mut Vec<Bound>) {
        for child in node.children() {
            if let Some(pattern) = Pat::cast(child.clone()) {
                self.bound_by(&pattern, out);
            } else {
                self.bound_in(&child, out);
            }
        }
    }

    /// `TcPatLongIdent`, CheckPatterns.fs: a name alone is bound, unless it's of
    /// something that a pattern may be.
    fn bound_by_path(&self, pattern: &LongIdentPat, out: &mut Vec<Bound>) {
        let path: Vec<SyntaxToken> = pattern.head().iter().flat_map(|h| h.idents()).collect();
        let alone = pattern.args().next().is_none() && pattern.name_pat_pairs().is_none();
        if let ([name], true) = (path.as_slice(), alone) {
            let entries = self.environment.entries(Table::Pattern, &text(name));
            if entries.known.is_empty() {
                let name = name.clone();
                out.push(match entries.mark {
                    None => Bound::Name(name),
                    Some(mark) => Bound::Perhaps(name, mark),
                });
            }
            return;
        }
        let path = pattern.head().map(|h| names(&h)).unwrap_or_default();
        if path.len() == 1 && &*path[0] == "nameof" {
            // Its argument is an expression.
            return;
        }
        let global = usize::from(path.first().is_some_and(|n| **n == *GLOBAL));
        let answer = look_up(&self.environment, &path, Position::Pattern);
        let cause = match answer.name(path.len().saturating_sub(1 + global)) {
            Ok(Some(Meaning::UnionCase(_) | Meaning::Exception(_))) => None,
            // F# reports the arguments of a constant, and reads them all the same
            // (`CheckNoArgsForLiteral`, CheckPatterns.fs:556).
            Ok(Some(Meaning::Value(value))) if value.literal => None,
            Ok(Some(Meaning::Field(of))) if of.labels.is_empty() && !of.is_exception() => None,
            // Some of an active pattern's arguments may be parameters, and so be
            // expressions, which bind nothing.
            Ok(Some(Meaning::ActivePatternCase(_))) => Some(Cause::NotCopied),
            Err(mark) => Some(mark.cause),
            // F# reports a name that it doesn't know, and reads the arguments all the
            // same (`TcPatLongIdentNewDef`, CheckPatterns.fs:631).
            Ok(None | Some(Meaning::New)) if path.len() == 1 => None,
            // It's no pattern. F# reports that, and leaves out all of it.
            Ok(_) => return,
        };
        let mut arguments = Vec::new();
        self.bound_in(pattern.syntax(), &mut arguments);
        out.extend(match cause {
            Some(cause) => {
                let (hides, name) = (Hides::Expressions, None);
                perhaps(arguments, &Mark { cause, hides, name })
            }
            None => arguments,
        });
    }
}

/// The same names, if it isn't known whether they are bound.
fn perhaps(bound: Vec<Bound>, mark: &Mark) -> Vec<Bound> {
    let each = |bound| match bound {
        Bound::Name(token) => Bound::Perhaps(token, mark.clone()),
        bound => bound,
    };
    bound.into_iter().map(each).collect()
}

/// `()`, which is a constant in parentheses to our parser.
fn is_unit(pattern: &Pat) -> bool {
    let Pat::Paren(inner) = pattern else {
        return false;
    };
    matches!(inner.inner(), Some(Pat::Const(unit)) if unit.syntax().text_range().is_empty())
}

/// What is left of a parameter without the parentheses, types and attributes around
/// it (`SimplePatOfPat`, SyntaxTreeOps.fs:325).
fn without_type(pattern: Pat) -> Pat {
    let inner = match &pattern {
        _ if is_unit(&pattern) => None,
        Pat::Typed(typed) => typed.pat(),
        Pat::Attrib(on) => on.pat(),
        Pat::Paren(inner) => inner.inner(),
        _ => None,
    };
    inner.map_or(pattern, without_type)
}

/// The parameters that a tuple of them is (`SimplePatsOfPat`, SyntaxTreeOps.fs:399).
fn parts_of_tuple(pattern: Pat) -> Vec<Pat> {
    if let Pat::Paren(inner) = &pattern
        && let Some(Pat::Tuple(tuple)) = inner.inner()
        && !tuple.is_struct()
    {
        return tuple.elements().collect();
    }
    vec![pattern]
}
