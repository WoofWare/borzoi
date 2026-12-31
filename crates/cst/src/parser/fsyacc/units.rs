//! Read the module-level declarations that F#'s parser tables build, from a
//! replay of the engine's reductions ([`super::engine::Run::events`]).
//!
//! F#'s grammar builds a file's declarations in 13 nonterminals, from
//! `implementationFile` to `wrappedNamedModuleDefn` (pars.fsy 1135 to 1492).
//! [`RULES`] has one row for each of their 48 productions, saying what its
//! action makes: a declaration's kind, its first and last terminal, and the
//! modules around it. A reduction with no row is a bug here, so we panic.
//!
//! We don't tell a module abbreviation from a module that holds one
//! expression, because that needs F#'s expression builder. We always make
//! the module with the expression in it, and the test reads F#'s
//! abbreviation the same way.
//!
//! The replay runs none of F#'s actions, so where an action raises instead
//! of returning, F# and the replay part ways: F# pops to a state that
//! shifts `error` and skips tokens, and the replay goes on. Within the
//! family, that's a named module before a namespace (pars.fsy:1162), and
//! `module rec`, a dotted name, attributes or an access on what would be an
//! abbreviation (1361-1366, 1370); outside it, any action or helper that
//! raises (ParseHelpers.fs has several). F# then drops a declaration that we
//! keep, or recovers elsewhere. We also don't see what F# changes after the
//! parser (`PostParseModuleImpl` in ParseAndCheckInputs.fs). So these
//! declarations can differ from F#'s, and nothing here rules it out: the
//! tests measure it, and over the corpus files that F# rejects, 0.83% differ
//! (`fsyacc_units_over_the_corpus`). When the run ends with a throw, F#
//! returns an empty file, and so do we.

use super::engine::{End, Event, Run};
use super::tables::{NONTERMINALS, PRODUCTION_TO_NON_TERMINAL_TABLE, REDUCTION_SYMBOL_COUNTS};

/// A unit's enclosing module, outermost first.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// The `n`th namespace or top-level module of the file.
    Module(usize),
    /// The nested module whose declaration's first terminal is this one.
    Nested(usize),
}

/// One module-level declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// FCS's `SynModuleDecl` case name, or `Module` for a namespace or
    /// top-level module.
    pub kind: &'static str,
    /// The input indices of its first and last terminals; for a `Module`,
    /// `first` is its ordinal and `last` unused.
    pub first: usize,
    pub last: usize,
    /// Its enclosing modules.
    pub scope: Vec<Scope>,
}

/// A value on the replayed stack: a terminal, the `error` terminal, or a
/// reduction.
#[derive(Debug)]
struct Node {
    production: Option<u16>,
    /// Whether it is the `error` terminal.
    error: bool,
    children: Vec<usize>,
    first: Option<usize>,
    last: Option<usize>,
}

fn lhs(production: u16) -> &'static str {
    NONTERMINALS[usize::from(PRODUCTION_TO_NON_TERMINAL_TABLE[usize::from(production)])]
}

/// What a production of the module family makes, beyond what its children
/// of the family make: the declarations pars.fsy's action builds itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Makes {
    /// Nothing of its own.
    Nothing,
    /// A top-level module or namespace (`Module`), whose declarations are
    /// scoped in it.
    Module,
    /// One empty anonymous module, for a file nothing else was read of.
    EmptyModule,
    /// Its first child is the file's first fragment, before namespaces: an
    /// anonymous or namespace fragment keeps only its hash directives, as
    /// the file's, so it makes no declaration (a named module raises); the
    /// rest are read.
    FileFragmentThenNamespaces,
    /// A `HashDirective`.
    HashDirective,
    /// `Attributes` of child 0 if it has any, then an `Expr` of child 2.
    AttributesThenExpr,
    /// `Attributes` of child 0 if it has any.
    Attributes,
    /// A `Let`.
    Let,
    /// `Attributes` if child 0 has any, at child 2's range (`mkDefnBindings`
    /// gives free attributes its `attrsm`, the binding's range), then a
    /// `Let`.
    FreeAttributesThenLet,
    /// `Types`.
    Types,
    /// An `Exception`.
    Exception,
    /// A `NestedModule`, whose declarations are scoped in it.
    NestedModule,
    /// An `Open`.
    Open,
    /// An `Expr` of the whole reduction: an abbreviation's path, read as the
    /// expression of a nested module.
    PathAsExpr,
}

/// Every production of pars.fsy's module family (1135 to 1492), by its
/// left-hand side and right-hand side, with what it makes. The test reads
/// pars.fsy's productions and holds this table to them, and pins each
/// action's text.
pub static RULES: &[(&str, &[&str], Makes)] = &[
    (
        "implementationFile",
        &["fileNamespaceImpls", "EOF"],
        Makes::Nothing,
    ),
    (
        "implementationFile",
        &["fileNamespaceImpls", "error", "EOF"],
        Makes::Nothing,
    ),
    ("implementationFile", &["error", "EOF"], Makes::EmptyModule),
    ("fileNamespaceImpls", &["fileModuleImpl"], Makes::Nothing),
    (
        "fileNamespaceImpls",
        &["fileModuleImpl", "fileNamespaceImplList"],
        Makes::FileFragmentThenNamespaces,
    ),
    (
        "fileNamespaceImplList",
        &["fileNamespaceImpl", "fileNamespaceImplList"],
        Makes::Nothing,
    ),
    (
        "fileNamespaceImplList",
        &["fileNamespaceImpl"],
        Makes::Nothing,
    ),
    (
        "fileNamespaceImpl",
        &["namespaceIntro", "deprecated_opt_equals", "fileModuleImpl"],
        Makes::Nothing,
    ),
    (
        "fileModuleImpl",
        &[
            "opt_attributes",
            "opt_access",
            "moduleIntro",
            "moduleDefnsOrExprPossiblyEmptyOrBlock",
        ],
        Makes::Module,
    ),
    (
        "fileModuleImpl",
        &["moduleDefnsOrExprPossiblyEmptyOrBlock"],
        Makes::Module,
    ),
    (
        "moduleDefnsOrExprPossiblyEmptyOrBlock",
        &[
            "OBLOCKBEGIN",
            "moduleDefnsOrExprPossiblyEmpty",
            "oblockend",
            "opt_OBLOCKSEP",
        ],
        Makes::Nothing,
    ),
    (
        "moduleDefnsOrExprPossiblyEmptyOrBlock",
        &["OBLOCKBEGIN", "moduleDefnsOrExprPossiblyEmpty", "recover"],
        Makes::Nothing,
    ),
    (
        "moduleDefnsOrExprPossiblyEmptyOrBlock",
        &["OBLOCKBEGIN", "error", "oblockend"],
        Makes::Nothing,
    ),
    (
        "moduleDefnsOrExprPossiblyEmptyOrBlock",
        &["moduleDefnsOrExprPossiblyEmpty"],
        Makes::Nothing,
    ),
    (
        "moduleDefnsOrExprPossiblyEmpty",
        &["moduleDefnsOrExpr"],
        Makes::Nothing,
    ),
    ("moduleDefnsOrExprPossiblyEmpty", &[], Makes::Nothing),
    (
        "moduleDefnsOrExpr",
        &[
            "opt_attributes",
            "opt_access",
            "declExpr",
            "topSeparators",
            "moduleDefnsOrExpr",
        ],
        Makes::AttributesThenExpr,
    ),
    (
        "moduleDefnsOrExpr",
        &["opt_attributes", "opt_access", "declExpr", "topSeparators"],
        Makes::AttributesThenExpr,
    ),
    (
        "moduleDefnsOrExpr",
        &["opt_attributes", "opt_access", "declExpr"],
        Makes::AttributesThenExpr,
    ),
    ("moduleDefnsOrExpr", &["moduleDefns"], Makes::Nothing),
    (
        "moduleDefnsOrExpr",
        &["opt_attributes", "error"],
        Makes::Attributes,
    ),
    (
        "moduleDefns",
        &["moduleDefnOrDirective", "moduleDefnOrDirective"],
        Makes::Nothing,
    ),
    (
        "moduleDefns",
        &["moduleDefnOrDirective", "moduleDefns"],
        Makes::Nothing,
    ),
    (
        "moduleDefns",
        &[
            "moduleDefnOrDirective",
            "topSeparators",
            "moduleDefnsOrExpr",
        ],
        Makes::Nothing,
    ),
    ("moduleDefns", &["moduleDefnOrDirective"], Makes::Nothing),
    (
        "moduleDefns",
        &["moduleDefnOrDirective", "topSeparators"],
        Makes::Nothing,
    ),
    (
        "moduleDefns",
        &["error", "topSeparators", "moduleDefnsOrExpr"],
        Makes::Nothing,
    ),
    ("moduleDefnOrDirective", &["moduleDefn"], Makes::Nothing),
    (
        "moduleDefnOrDirective",
        &["hashDirective"],
        Makes::HashDirective,
    ),
    (
        "moduleDefn",
        &["opt_attributes", "opt_access", "defnBindings"],
        Makes::Let,
    ),
    (
        "moduleDefn",
        &["opt_attributes", "opt_access", "hardwhiteLetBindings"],
        Makes::Let,
    ),
    (
        "moduleDefn",
        &["opt_attributes", "opt_access", "doBinding"],
        Makes::FreeAttributesThenLet,
    ),
    (
        "moduleDefn",
        &[
            "opt_attributes",
            "opt_access",
            "typeKeyword",
            "tyconDefn",
            "tyconDefnList",
        ],
        Makes::Types,
    ),
    (
        "moduleDefn",
        &["opt_attributes", "opt_access", "exconDefn"],
        Makes::Exception,
    ),
    (
        "moduleDefn",
        &[
            "opt_attributes",
            "opt_access",
            "moduleIntro",
            "EQUALS",
            "namedModuleDefnBlock",
        ],
        Makes::NestedModule,
    ),
    (
        "moduleDefn",
        &["opt_attributes", "opt_access", "moduleIntro", "error"],
        Makes::NestedModule,
    ),
    ("moduleDefn", &["attributes", "recover"], Makes::Attributes),
    ("moduleDefn", &["openDecl"], Makes::Open),
    (
        "namedModuleDefnBlock",
        &["OBLOCKBEGIN", "wrappedNamedModuleDefn", "oblockend"],
        Makes::Nothing,
    ),
    (
        "namedModuleDefnBlock",
        &["OBLOCKBEGIN", "wrappedNamedModuleDefn", "recover"],
        Makes::Nothing,
    ),
    (
        "namedModuleDefnBlock",
        &["OBLOCKBEGIN", "moduleDefnsOrExpr", "oblockend"],
        Makes::Nothing,
    ),
    (
        "namedModuleDefnBlock",
        &["OBLOCKBEGIN", "moduleDefnsOrExpr", "recover"],
        Makes::Nothing,
    ),
    (
        "namedModuleDefnBlock",
        &["OBLOCKBEGIN", "error", "oblockend"],
        Makes::Nothing,
    ),
    (
        "namedModuleDefnBlock",
        &["wrappedNamedModuleDefn"],
        Makes::Nothing,
    ),
    ("namedModuleDefnBlock", &["path"], Makes::PathAsExpr),
    (
        "wrappedNamedModuleDefn",
        &["BEGIN", "moduleDefnsOrExprPossiblyEmpty", "END"],
        Makes::Nothing,
    ),
    (
        "wrappedNamedModuleDefn",
        &["BEGIN", "moduleDefnsOrExprPossiblyEmpty", "recover"],
        Makes::Nothing,
    ),
    (
        "wrappedNamedModuleDefn",
        &["BEGIN", "error", "END"],
        Makes::Nothing,
    ),
];

/// Whether `name` is one of the module family's nonterminals, the left-hand
/// sides of [`RULES`].
fn in_family(name: &str) -> bool {
    RULES.iter().any(|&(l, ..)| l == name)
}

/// The units of the run whose input is `input` (terminal names, as the
/// engine read them). None where the run ends in a throw: F#'s parse then
/// gives an empty file.
pub fn units(run: &Run, input: &[&str]) -> Vec<Unit> {
    units_and_rows(run, input).0
}

/// [`units`], and the rows of [`RULES`] (by index) that the walk read them
/// by, once for each reduction it read, in the order it read them. A
/// reduction the walk doesn't enter, such as the file fragment before a
/// namespace, has none.
pub fn units_and_rows(run: &Run, input: &[&str]) -> (Vec<Unit>, Vec<usize>) {
    let mut rows = Vec::new();
    if let End::Threw(_) = run.end {
        return (Vec::new(), rows);
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for event in &run.events {
        match *event {
            Event::Shift { input, .. } => {
                stack.push(nodes.len());
                nodes.push(Node {
                    production: None,
                    error: false,
                    children: Vec::new(),
                    first: input,
                    last: input,
                });
            }
            Event::ShiftError { .. } => {
                stack.push(nodes.len());
                nodes.push(Node {
                    production: None,
                    error: true,
                    children: Vec::new(),
                    first: None,
                    last: None,
                });
            }
            Event::Reduce {
                production,
                first,
                last,
            } => {
                let n = usize::from(REDUCTION_SYMBOL_COUNTS[usize::from(production)]);
                let children = stack.split_off(stack.len() - n);
                stack.push(nodes.len());
                nodes.push(Node {
                    production: Some(production),
                    error: false,
                    children,
                    first,
                    last,
                });
            }
            Event::Pop { .. } => {
                stack.pop();
            }
            Event::Error { .. } | Event::Discard { .. } | Event::Accept => {}
        }
    }
    // The tree the parse ends with: `implementationFile`, on top of the
    // stack where the table accepts, or the one child of the start
    // production where that reduces. What error recovery popped is in no
    // unit.
    let mut out = Vec::new();
    let Some(&top) = stack.last() else {
        return (out, rows);
    };
    let file = match nodes[top].production.map(lhs) {
        Some(name) if name.starts_with("_start") => nodes[top].children[0],
        _ => top,
    };
    let mut walker = Walker {
        nodes: &nodes,
        input,
        modules: 0,
        out: &mut out,
        rows: &mut rows,
    };
    walker.walk(file);
    (out, rows)
}

struct Walker<'a, 'b> {
    nodes: &'a [Node],
    input: &'a [&'b str],
    modules: usize,
    out: &'a mut Vec<Unit>,
    /// The rows of [`RULES`] read, by index.
    rows: &'a mut Vec<usize>,
}

impl Walker<'_, '_> {
    /// The symbol of the node at `at`, as a right-hand side names it.
    fn symbol(&self, at: usize) -> &str {
        let node = &self.nodes[at];
        match (node.production, node.error, node.first) {
            (Some(p), ..) => lhs(p),
            (None, true, _) => "error",
            (None, false, Some(i)) => self.input[i],
            // A countdown copy of the end of the file repeats the input's
            // last terminal.
            (None, false, None) => self.input.last().copied().unwrap_or("EOF"),
        }
    }

    /// Read the units of the family's reductions under `file`, depth first
    /// and left to right, by a stack of its own (the family's lists are
    /// right-recursive, so the tree is as deep as a file is long), entering
    /// only the family's nonterminals.
    fn walk(&mut self, file: usize) {
        // The nodes left to read, each with its enclosing modules.
        let mut tasks: Vec<(usize, Vec<Scope>)> = vec![(file, Vec::new())];
        while let Some((at, scope)) = tasks.pop() {
            let node = &self.nodes[at];
            let Some(production) = node.production else {
                continue;
            };
            let name = lhs(production);
            if !in_family(name) {
                continue;
            }
            let rhs: Vec<&str> = node.children.iter().map(|&c| self.symbol(c)).collect();
            let row = RULES
                .iter()
                .position(|&(l, r, _)| l == name && r == rhs.as_slice())
                .unwrap_or_else(|| panic!("no row for the module family's {name}: {rhs:?}"));
            self.rows.push(row);
            let (_, _, makes) = RULES[row];
            let span = |at: usize| {
                let n = &self.nodes[at];
                n.first.zip(n.last)
            };
            let whole = node.first.zip(node.last);
            let children = node.children.clone();
            let mut own: Vec<(&'static str, Option<(usize, usize)>)> = Vec::new();
            let mut inner = scope.clone();
            let mut read: &[usize] = &children;
            match makes {
                Makes::Nothing => {}
                Makes::Module | Makes::EmptyModule => {
                    let ordinal = self.modules;
                    self.modules += 1;
                    self.out.push(Unit {
                        kind: "Module",
                        first: ordinal,
                        last: ordinal,
                        scope: Vec::new(),
                    });
                    inner.push(Scope::Module(ordinal));
                }
                Makes::FileFragmentThenNamespaces => read = &children[1..],
                Makes::HashDirective => own.push(("HashDirective", whole)),
                Makes::AttributesThenExpr => {
                    own.push(("Attributes", span(children[0])));
                    own.push(("Expr", span(children[2])));
                }
                Makes::Attributes => own.push(("Attributes", span(children[0]))),
                Makes::Let => own.push(("Let", whole)),
                Makes::FreeAttributesThenLet => {
                    // `mkDefnBindings` is given the binding's own range for
                    // both: the free attributes' and the `Let`'s.
                    if span(children[0]).is_some() {
                        own.push(("Attributes", span(children[2])));
                    }
                    own.push(("Let", span(children[2])));
                }
                Makes::Types => own.push(("Types", whole)),
                Makes::Exception => own.push(("Exception", whole)),
                Makes::NestedModule => {
                    own.push(("NestedModule", whole));
                    if let Some((first, _)) = whole {
                        inner.push(Scope::Nested(first));
                    }
                }
                Makes::Open => own.push(("Open", whole)),
                Makes::PathAsExpr => own.push(("Expr", whole)),
            }
            for (kind, place) in own {
                if let Some((first, last)) = place {
                    self.out.push(Unit {
                        kind,
                        first,
                        last,
                        scope: scope.clone(),
                    });
                }
            }
            // Last child first onto the stack, so the first is read first.
            for &c in read.iter().rev() {
                tasks.push((c, inner.clone()));
            }
        }
    }
}
