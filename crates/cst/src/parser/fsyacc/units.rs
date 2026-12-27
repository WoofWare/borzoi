//! FCS's module-level declarations, read off the engine's reductions
//! ([`super::engine::Run::events`]): each reduction of the module family
//! (pars.fsy's 13 nonterminals from `implementationFile` to
//! `wrappedNamedModuleDefn`) in the tree the parse ends with makes the
//! declarations its row of [`RULES`] says, with its kind, its first and last
//! terminal and its enclosing modules. There is a row for every production
//! of the family and no fallback: a reduction of the family with no row is a
//! fault. A module abbreviation is not told from a module of one expression
//! (that would take F#'s expression builder): the units make a nested module
//! with the expression in it, and the test reads FCS's abbreviation as that.
//! Where the run ends in a throw, F#'s parse ends with an empty file, and
//! there are no units.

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
    /// Its first child is the file's first fragment, before namespaces:
    /// only its hash directives are kept, as the file's, so it makes no
    /// declaration; the rest are read.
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
    if let End::Threw(_) = run.end {
        return Vec::new();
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
    // The tree the parse ends with: the accepted start production's value.
    // What error recovery popped is in no unit.
    let mut out = Vec::new();
    let mut modules = 0;
    let mut walker = Walker {
        nodes: &nodes,
        input,
        modules: &mut modules,
        out: &mut out,
    };
    for &root in &stack {
        walker.descend(root, &mut Vec::new());
    }
    out
}

struct Walker<'a, 'b> {
    nodes: &'a [Node],
    input: &'a [&'b str],
    modules: &'a mut usize,
    out: &'a mut Vec<Unit>,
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

    /// Read the units under `at`: the rows of the family's reductions, from
    /// the start symbol down through the family; a reduction outside the
    /// family is not entered.
    fn descend(&mut self, at: usize, scope: &mut Vec<Scope>) {
        let node = &self.nodes[at];
        let Some(production) = node.production else {
            return;
        };
        let name = lhs(production);
        if !in_family(name) {
            for &c in &node.children {
                self.descend(c, scope);
            }
            return;
        }
        let rhs: Vec<&str> = node.children.iter().map(|&c| self.symbol(c)).collect();
        let &(_, _, makes) = RULES
            .iter()
            .find(|&&(l, r, _)| l == name && r == rhs.as_slice())
            .unwrap_or_else(|| panic!("no row for the module family's {name}: {rhs:?}"));
        let span = |at: usize| {
            let n = &self.nodes[at];
            n.first.zip(n.last)
        };
        let whole = node.first.zip(node.last);
        let children = node.children.clone();
        let mut own: Vec<(&'static str, Option<(usize, usize)>)> = Vec::new();
        let mut inner = None;
        match makes {
            Makes::Nothing => {}
            Makes::Module => {
                let ordinal = *self.modules;
                *self.modules += 1;
                self.out.push(Unit {
                    kind: "Module",
                    first: ordinal,
                    last: ordinal,
                    scope: Vec::new(),
                });
                inner = Some(Scope::Module(ordinal));
            }
            Makes::EmptyModule => {
                let ordinal = *self.modules;
                *self.modules += 1;
                self.out.push(Unit {
                    kind: "Module",
                    first: ordinal,
                    last: ordinal,
                    scope: Vec::new(),
                });
                return;
            }
            Makes::FileFragmentThenNamespaces => {
                self.descend(children[1], scope);
                return;
            }
            Makes::HashDirective => own.push(("HashDirective", whole)),
            Makes::AttributesThenExpr => {
                own.push(("Attributes", span(children[0])));
                own.push(("Expr", span(children[2])));
            }
            Makes::Attributes => own.push(("Attributes", span(children[0]))),
            Makes::Let => own.push(("Let", whole)),
            Makes::FreeAttributesThenLet => {
                if span(children[0]).is_some() {
                    own.push(("Attributes", span(children[2])));
                }
                own.push(("Let", whole));
            }
            Makes::Types => own.push(("Types", whole)),
            Makes::Exception => own.push(("Exception", whole)),
            Makes::NestedModule => {
                own.push(("NestedModule", whole));
                inner = whole.map(|(first, _)| Scope::Nested(first));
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
        if let Some(s) = &inner {
            scope.push(s.clone());
        }
        for &c in &children {
            self.descend(c, scope);
        }
        if inner.is_some() {
            scope.pop();
        }
    }
}
