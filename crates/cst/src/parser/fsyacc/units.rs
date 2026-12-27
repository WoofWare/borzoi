//! FCS's module-level declarations, read off the engine's reductions
//! ([`super::engine::Run::events`]): each reduction of the module family
//! (`implementationFile` down to `moduleDefn`, `namedModuleDefnBlock` and
//! `wrappedNamedModuleDefn`) in the tree the parse ends with that makes a
//! `SynModuleDecl` is a unit, with its kind, its first and last terminal and
//! its enclosing modules. A module abbreviation is told from a module of one
//! expression as pars.fsy's action tells them, by what the expression's
//! reductions build (`is_abbreviation`). Every other reduction is a node
//! with no meaning but its terminals.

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
    /// Its enclosing modules.
    pub scope: Vec<Scope>,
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
                stack.push(nodes.len());
                nodes.push(Node {
                    production: Some(production),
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
    // The tree the parse ends with: what is on the stack when the engine
    // stops, the accepted start production's value when it accepts. What
    // error recovery popped is in no unit.
    let mut out = Vec::new();
    let mut modules = 0;
    for &root in &stack {
        walk(&nodes, root, &mut Vec::new(), &mut modules, input, &mut out);
    }
    out
}

fn walk(
    nodes: &[Node],
    at: usize,
    scope: &mut Vec<Scope>,
    modules: &mut usize,
    input: &[&str],
    out: &mut Vec<Unit>,
) {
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
        });
        *modules += 1;
        return;
    }
    if name == "fileNamespaceImpls" && node.children.len() == 2 {
        // With namespaces after it, the file's first fragment is no module:
        // pars.fsy keeps its hash directives as the file's and reports
        // anything else in it.
        walk(nodes, node.children[1], scope, modules, input, out);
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
        });
        scope.push(Scope::Module(ordinal));
        for &c in &node.children {
            walk(nodes, c, scope, modules, input, out);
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
            });
        }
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
        });
    }
    if let Some(first) = nested {
        scope.push(Scope::Nested(first));
    }
    for &c in &node.children {
        walk(nodes, c, scope, modules, input, out);
    }
    if nested.is_some() {
        scope.pop();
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
            // `doBinding` (`DO`) and `namedModuleDefnBlock: path` are
            // pars.fsy's for sources without the layout, which the lex
            // filter never hands the parser at the default language version:
            // it sends `ODO`, and opens a block after `module M =`, even
            // under `#light "off"`. They make no unit here.
            let kind = if has("defnBindings") || has("hardwhiteLetBindings") {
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

/// The symbols of `node`'s right-hand side: a nonterminal's name, a
/// terminal's as the engine read it, `error` for the error terminal.
fn rhs<'a>(nodes: &[Node], node: &Node, input: &[&'a str]) -> Vec<&'a str> {
    node.children
        .iter()
        .map(|&c| {
            let child = &nodes[c];
            match (child.production, child.first) {
                (Some(p), _) => lhs(p),
                (None, Some(i)) => input[i],
                (None, None) => "error",
            }
        })
        .collect()
}

/// What an expression's reductions build, as far as pars.fsy's test for a
/// module abbreviation reads it (`LongOrSingleIdent`, SyntaxTreeOps.fs:145).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    /// `SynExpr.Ident`.
    Ident,
    /// `SynExpr.LongIdent` that is not optional.
    LongIdent,
    /// `SynExpr.DiscardAfterMissingQualificationAfterDot` of one of those.
    Discard,
    /// Anything else.
    Other,
}

/// What the expression reduced at `at` builds, read off its reductions as
/// pars.fsy's actions build it: the chain `declExpr: minusExpr` (5014),
/// `minusExpr: appExpr` (5361), `appExpr: atomicExpr` (5368) and
/// `atomicExpr: identExpr` (5466) passes its child's value up;
/// `identExpr: ident` is an `Ident` (7181) and `identExpr: opName` a
/// `LongIdent` (7187); `atomicExpr: GLOBAL` is a `LongIdent` (5460);
/// `atomicExpr DOT atomicExprQualification` (5443) and `BASE DOT
/// atomicExprQualification` (5447, the `base` an `Ident`) apply the
/// qualification ([`qualified`]). Any other reduction builds something else.
fn path(nodes: &[Node], at: usize, input: &[&str]) -> Path {
    let node = &nodes[at];
    let Some(production) = node.production else {
        return Path::Other;
    };
    let child = |i: usize| node.children[i];
    match (lhs(production), rhs(nodes, node, input).as_slice()) {
        ("declExpr", ["minusExpr"])
        | ("minusExpr", ["appExpr"])
        | ("appExpr", ["atomicExpr"])
        | ("atomicExpr", ["identExpr"]) => path(nodes, child(0), input),
        ("identExpr", ["ident"]) => Path::Ident,
        ("identExpr", ["opName"]) | ("atomicExpr", ["GLOBAL"]) => Path::LongIdent,
        ("atomicExpr", ["atomicExpr", "DOT", "atomicExprQualification"]) => {
            qualified(nodes, path(nodes, child(0), input), child(2), input)
        }
        ("atomicExpr", ["BASE", "DOT", "atomicExprQualification"]) => {
            qualified(nodes, Path::Ident, child(2), input)
        }
        _ => Path::Other,
    }
}

/// `left` qualified by the `atomicExprQualification` reduced at `at`, as
/// its action builds it (pars.fsy 5499 on): `identOrOp` is `mkSynDot`, a
/// `LongIdent` of an `Ident` or `LongIdent` and anything else of the rest
/// (SyntaxTreeOps.fs:549); `GLOBAL`, nothing and `recover` are
/// `mkSynDotMissing`, which discards (SyntaxTreeOps.fs:560); `LPAREN
/// typedSequentialExpr rparen` is `mkSynDot` with `*` when the expression
/// is a bare `*`, and an error expression otherwise; the rest are not
/// paths.
fn qualified(nodes: &[Node], left: Path, at: usize, input: &[&str]) -> Path {
    let node = &nodes[at];
    let named = matches!(left, Path::Ident | Path::LongIdent);
    let dot = if named { Path::LongIdent } else { Path::Other };
    let missing = if named { Path::Discard } else { Path::Other };
    match rhs(nodes, node, input).as_slice() {
        ["identOrOp"] => dot,
        ["GLOBAL"] | [] | ["recover"] => missing,
        ["LPAREN", "typedSequentialExpr", "rparen"] if is_star(nodes, node.children[1], input) => {
            dot
        }
        _ => Path::Other,
    }
}

/// Whether the expression reduced at `at` is a bare `*` (pars.fsy's
/// `declExpr: STAR`, an `IndexRange` with neither end), through
/// single-symbol reductions only.
fn is_star(nodes: &[Node], at: usize, input: &[&str]) -> bool {
    let node = &nodes[at];
    match rhs(nodes, node, input).as_slice() {
        ["STAR"] => true,
        [_] => is_star(nodes, node.children[0], input),
        _ => false,
    }
}

/// Whether a `namedModuleDefnBlock` is a module abbreviation's path, as
/// pars.fsy's action says: `OBLOCKBEGIN moduleDefnsOrExpr oblockend` (1440)
/// whose declarations are one
/// `SynModuleDecl.Expr` that is `LongOrSingleIdent(false, _, None, _)`. The
/// declarations are one `Expr` when `moduleDefnsOrExpr` is `opt_attributes
/// opt_access declExpr` with no attributes, perhaps with `topSeparators`
/// after it (1255, 1262; an access is reported and dropped), or with
/// `topSeparators` and a rest that makes no declaration (1248): the rest's
/// `opt_attributes error` with no attributes (1272), the one alternative
/// that makes none (every `moduleDefn` makes one). Every other block,
/// `OBLOCKBEGIN moduleDefnsOrExpr recover` (1466) among them, is a module.
/// The `path` alternative (1478) is one too, but only a source without the
/// layout reaches it, which the lex filter never hands the parser (see
/// [`node_units`]), so it is not read.
fn is_abbreviation(nodes: &[Node], block: usize, input: &[&str]) -> bool {
    let node = &nodes[block];
    if rhs(nodes, node, input) != ["OBLOCKBEGIN", "moduleDefnsOrExpr", "oblockend"] {
        return false;
    }
    let decls = &nodes[node.children[1]];
    let no_attributes = |at: usize| nodes[at].first.is_none();
    let one_expr = match rhs(nodes, decls, input).as_slice() {
        ["opt_attributes", "opt_access", "declExpr"]
        | ["opt_attributes", "opt_access", "declExpr", "topSeparators"] => true,
        [
            "opt_attributes",
            "opt_access",
            "declExpr",
            "topSeparators",
            "moduleDefnsOrExpr",
        ] => {
            let rest = &nodes[decls.children[4]];
            rhs(nodes, rest, input) == ["opt_attributes", "error"]
                && no_attributes(rest.children[0])
        }
        _ => false,
    };
    one_expr
        && no_attributes(decls.children[0])
        && matches!(
            path(nodes, decls.children[2], input),
            Path::Ident | Path::LongIdent | Path::Discard
        )
}
