//! What the scope a type-qualified call reads for static extensions
//! ([`StaticExtensionScope`](crate::assembly_env::StaticExtensionScope))
//! costs: it is built once per file and grows by what each namespace and
//! `open` adds, so neither the number of calls nor the number of sibling
//! modules that open the same namespace moves how many paths it
//! canonicalises.

use borzoi_assembly::{Entity, EntityKind};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};

use super::unread_reference::static_method;
use crate::assembly_env::existence::SCOPE_PATHS_CANONICALISED;
use crate::assembly_env::from_views_tests::module_entity;
use crate::{AssemblyEnv, ProjectItems, Resolution, SyntaxRecovery, resolve_file};

/// One assembly declaring the class `Demo.Calc`, whose one static is `Zero`.
fn env() -> AssemblyEnv {
    AssemblyEnv::from_entities(vec![Entity {
        kind: EntityKind::Class,
        members: vec![static_method("Zero")],
        ..module_entity("Demo", &["Demo"], "Calc")
    }])
}

/// `siblings` modules that each `open Demo` and call `Calc.Zero`, then one
/// that opens it and makes `calls` calls.
fn program(siblings: usize, calls: usize) -> String {
    let mut src = String::from("module P\n\n");
    for i in 0..siblings {
        src.push_str(&format!(
            "module S{i} =\n    open Demo\n    let f () = Calc.Zero ()\n\n"
        ));
    }
    src.push_str("module Calls =\n    open Demo\n");
    for i in 0..calls {
        src.push_str(&format!("    let c{i} = Calc.Zero ()\n"));
    }
    src
}

/// How many paths resolving `program(siblings, calls)` canonicalised, and
/// how many of its calls committed `Calc.Zero`.
fn cost(env: &AssemblyEnv, siblings: usize, calls: usize) -> (usize, usize) {
    let src = program(siblings, calls);
    let parsed = parse(&src);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an impl file");
    SCOPE_PATHS_CANONICALISED.with(|n| n.set(0));
    let rf = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let built = SCOPE_PATHS_CANONICALISED.with(std::cell::Cell::get);
    let committed = rf
        .resolutions()
        .values()
        .filter(|res| matches!(res, Resolution::Member { .. }))
        .count();
    (built, committed)
}

#[test]
fn the_scope_costs_what_its_opens_add_not_what_calls_it() {
    let env = env();
    let (n, m) = (8, 4);
    let (base, committed) = cost(&env, m, n);
    // Every call reaches the gate, and the gate lets it commit: a gate that
    // was never asked would cost nothing here.
    assert_eq!(committed, m + n, "every call commits `Calc.Zero`");
    assert!(base > 0, "the scope was never built");
    assert_eq!(
        cost(&env, m, 8 * n),
        (base, m + 8 * n),
        "eight times the calls"
    );
    assert_eq!(
        cost(&env, 8 * m, n),
        (base, 8 * m + n),
        "eight times the sibling modules opening `Demo`"
    );
}
