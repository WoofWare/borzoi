//! FCS's module-level declarations, read off the engine's reductions
//! ([`super::engine::Run::events`]): each reduction of the module family
//! (`implementationFile` down to `moduleDefn`, `namedModuleDefnBlock` and
//! `wrappedNamedModuleDefn`) that makes a `SynModuleDecl` is a unit, with
//! its kind, its first and last terminal, its enclosing modules, and whether
//! it is in the tree the parse ends with (kept) or was popped off the stack
//! by error recovery. Only the module family's values are modelled; every
//! other reduction is a node with no meaning but its terminals, so a module
//! abbreviation is told from a module of one expression by those (see
//! `is_abbreviation` for the abbreviations that misses).

use super::engine::{Event, Run};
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
    /// Its enclosing modules; empty for a popped unit, whose ancestors were
    /// never built.
    pub scope: Vec<Scope>,
    /// Whether it is in the tree the parse ends with.
    pub kept: bool,
}

/// A value on the replayed stack: a terminal or a reduction.
#[derive(Debug)]
struct Node {
    production: Option<u16>,
    children: Vec<usize>,
    first: Option<usize>,
    last: Option<usize>,
}

fn lhs(production: u16) -> &'static str {
    NONTERMINALS[usize::from(PRODUCTION_TO_NON_TERMINAL_TABLE[usize::from(production)])]
}

/// The units of the run whose input is `input` (terminal names, as the
/// engine read them).
pub fn units(run: &Run, input: &[&str]) -> Vec<Unit> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut reductions: Vec<usize> = Vec::new();
    for event in &run.events {
        match *event {
            Event::Shift { input, .. } => {
                stack.push(nodes.len());
                nodes.push(Node {
                    production: None,
                    children: Vec::new(),
                    first: input,
                    last: input,
                });
            }
            Event::ShiftError { .. } => {
                stack.push(nodes.len());
                nodes.push(Node {
                    production: None,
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
                reductions.push(nodes.len());
                stack.push(nodes.len());
                nodes.push(Node {
                    production: Some(production),
                    children,
                    first,
                    last,
                });
            }
            Event::Raise | Event::Pop { .. } => {
                stack.pop();
            }
            Event::Error { .. } | Event::Discard { .. } | Event::Accept => {}
        }
    }
    // The kept tree: what is on the stack when the engine stops, the
    // accepted start production's value when it accepts.
    let mut kept = vec![false; nodes.len()];
    let mut out = Vec::new();
    let mut modules = 0;
    for &root in &stack {
        walk(
            &nodes,
            root,
            &mut Vec::new(),
            &mut modules,
            &mut kept,
            input,
            &mut out,
        );
    }
    for &r in &reductions {
        if !kept[r] {
            for (kind, first, last) in node_units(&nodes, r, input) {
                out.push(Unit {
                    kind,
                    first,
                    last,
                    scope: Vec::new(),
                    kept: false,
                });
            }
        }
    }
    out
}

fn walk(
    nodes: &[Node],
    at: usize,
    scope: &mut Vec<Scope>,
    modules: &mut usize,
    kept: &mut [bool],
    input: &[&str],
    out: &mut Vec<Unit>,
) {
    kept[at] = true;
    let node = &nodes[at];
    let Some(production) = node.production else {
        return;
    };
    let name = lhs(production);
    if name == "implementationFile"
        && node.children.len() == 2
        && nodes[node.children[0]].production.is_none()
    {
        // `error EOF`: pars.fsy makes one empty anonymous module, as the
        // compiler assumes a file has a fragment.
        out.push(Unit {
            kind: "Module",
            first: *modules,
            last: *modules,
            scope: Vec::new(),
            kept: true,
        });
        *modules += 1;
        mark_kept(nodes, at, kept);
        return;
    }
    if name == "fileNamespaceImpls" && node.children.len() == 2 {
        // With namespaces after it, the file's first fragment is no module:
        // pars.fsy keeps its hash directives as the file's and reports
        // anything else in it.
        mark_kept(nodes, node.children[0], kept);
        walk(nodes, node.children[1], scope, modules, kept, input, out);
        return;
    }
    if name == "fileModuleImpl" {
        let ordinal = *modules;
        *modules += 1;
        out.push(Unit {
            kind: "Module",
            first: ordinal,
            last: ordinal,
            scope: Vec::new(),
            kept: true,
        });
        scope.push(Scope::Module(ordinal));
        for &c in &node.children {
            walk(nodes, c, scope, modules, kept, input, out);
        }
        scope.pop();
        return;
    }
    let own = node_units(nodes, at, input);
    if own.iter().any(|&(kind, ..)| kind == "ModuleAbbrev") {
        // An abbreviation's block is its path, not declarations.
        for &(kind, first, last) in &own {
            out.push(Unit {
                kind,
                first,
                last,
                scope: scope.clone(),
                kept: true,
            });
        }
        mark_kept(nodes, at, kept);
        return;
    }
    let nested = own
        .iter()
        .find(|(kind, ..)| *kind == "NestedModule")
        .map(|&(_, f, _)| f);
    for &(kind, first, last) in &own {
        out.push(Unit {
            kind,
            first,
            last,
            scope: scope.clone(),
            kept: true,
        });
    }
    if let Some(first) = nested {
        scope.push(Scope::Nested(first));
    }
    for &c in &node.children {
        walk(nodes, c, scope, modules, kept, input, out);
    }
    if nested.is_some() {
        scope.pop();
    }
}

/// Mark `at`'s subtree kept, reading no units off it.
fn mark_kept(nodes: &[Node], at: usize, kept: &mut [bool]) {
    kept[at] = true;
    for &c in &nodes[at].children {
        mark_kept(nodes, c, kept);
    }
}

/// The units a reduction makes itself, as `(kind, first, last)`.
fn node_units(nodes: &[Node], at: usize, input: &[&str]) -> Vec<(&'static str, usize, usize)> {
    let node = &nodes[at];
    let Some(production) = node.production else {
        return Vec::new();
    };
    let (Some(first), Some(last)) = (node.first, node.last) else {
        return Vec::new();
    };
    let symbol = |i: usize| nodes[node.children[i]].production.map(lhs);
    let span = |i: usize| {
        let c = &nodes[node.children[i]];
        c.first.zip(c.last)
    };
    match lhs(production) {
        "moduleDefnOrDirective" if symbol(0) == Some("hashDirective") => {
            vec![("HashDirective", first, last)]
        }
        "moduleDefnsOrExpr" => {
            // `opt_attributes opt_access declExpr …` and `opt_attributes
            // error`: the attributes are their own `Attributes` decl.
            if symbol(0) != Some("opt_attributes") {
                return Vec::new();
            }
            let mut units = Vec::new();
            if let Some((f, l)) = span(0) {
                units.push(("Attributes", f, l));
            }
            if node.children.len() >= 3
                && symbol(2) == Some("declExpr")
                && let Some((f, l)) = span(2)
            {
                units.push(("Expr", f, l));
            }
            units
        }
        "moduleDefn" => {
            let rhs: Vec<Option<&str>> = (0..node.children.len()).map(symbol).collect();
            let has = |name: &str| rhs.contains(&Some(name));
            let kind = if has("defnBindings") || has("hardwhiteLetBindings") || has("doBinding") {
                "Let"
            } else if has("typeKeyword") {
                "Types"
            } else if has("exconDefn") {
                "Exception"
            } else if has("namedModuleDefnBlock") {
                let block = node.children[node.children.len() - 1];
                if is_abbreviation(nodes, block, input) {
                    "ModuleAbbrev"
                } else {
                    "NestedModule"
                }
            } else if has("moduleIntro") {
                "NestedModule"
            } else if has("attributes") {
                "Attributes"
            } else if has("openDecl") {
                "Open"
            } else {
                return Vec::new();
            };
            vec![(kind, first, last)]
        }
        _ => Vec::new(),
    }
}

/// Whether a `namedModuleDefnBlock` is a module abbreviation's path: its
/// `path` alternative, or `OBLOCKBEGIN moduleDefnsOrExpr oblockend` holding
/// one unattributed `declExpr` with nothing after it but separators, whose
/// terminals are names (`IDENT`, `GLOBAL`) with a `DOT` between each two, and
/// perhaps one after the last.
///
/// pars.fsy's rule is wider: its block's declarations are one `Expr` that is
/// a long identifier (`LongOrSingleIdent`). Two shapes it calls an
/// abbreviation are read here as a module of one expression, and no claim is
/// made about them: a path that ends in an operator's name (`A.(+)`), and a
/// path before an error that leaves no declaration (`A.B⏎ private`).
fn is_abbreviation(nodes: &[Node], block: usize, input: &[&str]) -> bool {
    let node = &nodes[block];
    let symbols = |n: &Node| -> Vec<Option<&'static str>> {
        n.children
            .iter()
            .map(|&c| nodes[c].production.map(lhs))
            .collect()
    };
    let children = symbols(node);
    if children == [Some("path")] {
        return true;
    }
    if children != [None, Some("moduleDefnsOrExpr"), Some("oblockend")] {
        return false;
    }
    let decls = &nodes[node.children[1]];
    let single_expr = matches!(
        symbols(decls).as_slice(),
        [Some("opt_attributes"), Some("opt_access"), Some("declExpr")]
            | [
                Some("opt_attributes"),
                Some("opt_access"),
                Some("declExpr"),
                Some("topSeparators")
            ]
    );
    if !single_expr || nodes[decls.children[0]].first.is_some() {
        return false;
    }
    let expr = &nodes[decls.children[2]];
    let (Some(f), Some(l)) = (expr.first, expr.last) else {
        return false;
    };
    let expr = &input[f..=l];
    expr.iter()
        .all(|&t| matches!(t, "IDENT" | "DOT" | "GLOBAL"))
        && expr.windows(2).all(|w| (w[0] == "DOT") != (w[1] == "DOT"))
}
