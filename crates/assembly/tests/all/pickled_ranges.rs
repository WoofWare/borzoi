//! Check the definition ranges of F# module bindings and types against the
//! source that produced each assembly. Lines start at one, columns start
//! at zero and a range should cover just the declared identifier.
//!
//! For example, `let answer = 42` compiles to a property whose getter reads
//! a backing field. That getter has no PDB sequence point, so go-to-definition
//! needs the location recorded in the F# signature.
//!
//! The Nix development shell provides the .NET 10 SDK for these tests.

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity, Member, MethodLike};

use crate::common::{ensure_entity_ranges_built, ensure_minilib_built, ensure_minilib_fs_built};

fn load_fs() -> Vec<Entity> {
    let dll = ensure_minilib_fs_built();
    let bytes = std::fs::read(dll).expect("read MiniLibFs.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse MiniLibFs");
    view.enumerate_type_defs()
        .expect("enumerate MiniLibFs types")
}

fn hello_method(entities: &[Entity], il_name: &str) -> MethodLike {
    let hello = entities
        .iter()
        .find(|e| e.name == "Hello")
        .expect("MiniLibFs has a Hello module");
    *hello
        .members
        .iter()
        .find_map(|m| match m {
            Member::Method(m) if m.name == il_name => Some(m.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("method {il_name:?} not found on Hello"))
}

/// Read the source used to build MiniLibFs so the expected positions
/// follow edits to the fixture.
fn fixture_source() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/assembly/MiniLibFs/Library.fs");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"))
}

/// Find the first declaration of `ident` immediately after `prefix`.
/// For example, use `"let mutable "` for a mutable module binding.
/// Return the one-based line and zero-based column of the identifier.
fn binder_position(src: &str, prefix: &str, ident: &str) -> (u32, u32) {
    for (i, line) in src.lines().enumerate() {
        if let Some(p) = line.find(prefix) {
            let col = p + prefix.len();
            // The binder must be followed by a non-identifier char, so
            // `inc` doesn't match a line declaring `incremented`.
            let rest = &line[col..];
            if rest.starts_with(ident)
                && !rest[ident.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                return (i as u32 + 1, col as u32);
            }
        }
    }
    panic!("no `{prefix}{ident}` binder in the fixture source");
}

#[test]
fn module_value_carries_the_pickled_definition_range() {
    // `let answer = 42` — a plain module value: its property getter has no
    // sequence point, so this range is go-to-definition's only source.
    let entities = load_fs();
    let m = hello_method(&entities, "answer");
    assert!(m.module_value.is_some(), "answer is a value binding");
    let range = m
        .definition_range
        .expect("a pickled module value carries its definition range");
    assert!(
        range.file.ends_with("Library.fs"),
        "range names the fixture source; got {}",
        range.file
    );

    let (line, col) = binder_position(&fixture_source(), "let ", "answer");
    assert_eq!(
        (range.start_line, range.start_column),
        (line, col),
        "1-based line, 0-based column of the binder identifier"
    );
    assert_eq!(
        (range.end_line, range.end_column),
        (line, col + "answer".len() as u32),
        "the range spans exactly the identifier"
    );
}

#[test]
fn mutable_module_value_carries_the_pickled_definition_range() {
    let entities = load_fs();
    let m = hello_method(&entities, "counter");
    assert!(m.module_value.is_some(), "counter is a (mutable) value");
    let range = m.definition_range.expect("counter carries a range");
    let (line, col) = binder_position(&fixture_source(), "let mutable ", "counter");
    assert_eq!((range.start_line, range.start_column), (line, col));
}

#[test]
fn module_function_carries_the_pickled_definition_range() {
    // Functions have PDB sequence points, so the range is a consistency
    // bonus rather than a necessity — but the pickle records it identically
    // and the claim stamps it uniformly.
    let entities = load_fs();
    let m = hello_method(&entities, "inc");
    assert!(m.module_value.is_none(), "inc is a function");
    let range = m.definition_range.expect("inc carries a range");
    let (line, col) = binder_position(&fixture_source(), "let ", "inc");
    assert_eq!((range.start_line, range.start_column), (line, col));
    assert_eq!(range.end_column, col + "inc".len() as u32);
}

#[test]
fn renamed_function_range_covers_the_source_identifier() {
    // `[<CompiledName("RenamedAtIl")>] let renamed x = …`: the range is the
    // *source* binder `renamed`, not the IL name.
    let entities = load_fs();
    let m = hello_method(&entities, "RenamedAtIl");
    let range = m.definition_range.expect("renamed carries a range");
    let (line, col) = binder_position(&fixture_source(), "let ", "renamed");
    assert_eq!((range.start_line, range.start_column), (line, col));
    assert_eq!(range.end_column, col + "renamed".len() as u32);
}

#[test]
fn csharp_assembly_methods_have_no_definition_range() {
    // A C# assembly has no signature pickle: nothing may invent a range.
    let dll = ensure_minilib_built();
    let bytes = std::fs::read(dll).expect("read MiniLib.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse MiniLib");
    let entities = view.enumerate_type_defs().expect("enumerate MiniLib");
    fn sweep(entities: &[Entity]) {
        for e in entities {
            for m in &e.members {
                if let Member::Method(m) = m {
                    assert_eq!(
                        m.definition_range, None,
                        "C# method {}.{} must have no pickled range",
                        e.name, m.name
                    );
                }
            }
            sweep(&e.nested_types);
        }
    }
    sweep(&entities);
}

// ---------------------------------------------------------------------------
// Entity `definition_range` — the entity counterpart of the member ranges
// above, from the EntityRanges fixture (non-differential).
// ---------------------------------------------------------------------------

/// Read the source used to build the EntityRanges fixture.
fn entity_ranges_source() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/assembly/EntityRanges/Library.fs");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"))
}

fn load_entity_ranges() -> Vec<Entity> {
    let dll = ensure_entity_ranges_built();
    let bytes = std::fs::read(dll).expect("read EntityRanges.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse EntityRanges");
    view.enumerate_type_defs()
        .expect("enumerate EntityRanges types")
}

/// Find the unique top-level type or module with this IL name in
/// `EntityRangesNs`. Panics if the name is absent or ambiguous.
fn er_entity(entities: &[Entity], name: &str) -> Entity {
    let mut matches = entities.iter().filter(|e| {
        e.name == name
            && e.namespace
                .iter()
                .map(String::as_str)
                .eq(["EntityRangesNs"])
    });
    let found = matches
        .next()
        .unwrap_or_else(|| panic!("no entity {name:?} in EntityRangesNs"));
    assert!(
        matches.next().is_none(),
        "expected exactly one entity {name:?}"
    );
    found.clone()
}

/// Assert `entity`'s range spans exactly `ident`, whose binder is introduced by
/// `prefix` in the fixture source (1-based line, 0-based columns).
fn assert_entity_range_spans(entity: &Entity, prefix: &str, ident: &str) {
    let range = entity
        .definition_range
        .as_ref()
        .unwrap_or_else(|| panic!("{:?} carries a definition range", entity.name));
    assert!(
        range.file.ends_with("Library.fs"),
        "range names the fixture source; got {}",
        range.file
    );
    let (line, col) = binder_position(&entity_ranges_source(), prefix, ident);
    assert_eq!(
        (range.start_line, range.start_column),
        (line, col),
        "1-based line, 0-based column of the {ident:?} binder"
    );
    assert_eq!(
        (range.end_line, range.end_column),
        (line, col + ident.len() as u32),
        "the range spans exactly {ident:?}"
    );
}

#[test]
fn module_entity_carries_the_pickled_range() {
    // A value-only module: its getter has no sequence point, so this range is
    // go-to-definition's only source for the module.
    let entities = load_entity_ranges();
    let m = er_entity(&entities, "ValueOnly");
    assert_eq!(m.kind, borzoi_assembly::EntityKind::Module);
    assert_entity_range_spans(&m, "module ", "ValueOnly");
}

#[test]
fn type_entity_carries_the_pickled_range() {
    let entities = load_entity_ranges();
    let t = er_entity(&entities, "ChoiceR");
    assert_entity_range_spans(&t, "type ", "ChoiceR");
}

#[test]
fn measure_entity_carries_the_pickled_range() {
    // `[<Measure>] type mr` — a method-less entity: only the range can navigate
    // it (the token sweep has nothing to sweep).
    let entities = load_entity_ranges();
    let m = er_entity(&entities, "mr");
    assert_eq!(m.kind, borzoi_assembly::EntityKind::Measure);
    assert!(
        m.method_def_tokens.is_empty(),
        "a measure has no methods; got {:?}",
        m.method_def_tokens
    );
    assert_entity_range_spans(&m, "type ", "mr");
}

#[test]
fn module_suffix_range_covers_the_source_binder() {
    // The IL name is `SuffixedRModule`, but the range spans the *source* binder
    // `SuffixedR` — renamed/suffixed modules navigate to the right identifier.
    let entities = load_entity_ranges();
    let m = er_entity(&entities, "SuffixedRModule");
    assert_eq!(m.source_name.as_deref(), Some("SuffixedR"));
    assert_entity_range_spans(&m, "module ", "SuffixedR");
}

#[test]
fn exception_abbreviation_marker_carries_the_pickled_range() {
    // `exception MyErrorAliasR = MyErrorR`: the synthesised Exception-kinded
    // marker has no ECMA row and no method tokens, so this range is its only
    // navigable source location.
    let entities = load_entity_ranges();
    let m = er_entity(&entities, "MyErrorAliasR");
    assert_eq!(m.kind, borzoi_assembly::EntityKind::Exception);
    assert!(
        m.method_def_tokens.is_empty(),
        "an abbreviation marker has no methods; got {:?}",
        m.method_def_tokens
    );
    assert_entity_range_spans(&m, "exception ", "MyErrorAliasR");
}

#[test]
fn arity_twins_each_carry_their_own_range() {
    // Two source types (`ArityTwin` and `[<CompiledName("ArityTwin`1")>]
    // ArityTwinG<'T>`) whose IL names both strip to `ArityTwin`. Their rows'
    // metadata names (`ArityTwin`, ``ArityTwin`1``) still tell them apart, so
    // each navigates to its own binder, never to its twin's.
    let entities = load_entity_ranges();
    let twins: Vec<&Entity> = entities
        .iter()
        .filter(|e| {
            e.name == "ArityTwin"
                && e.namespace
                    .iter()
                    .map(String::as_str)
                    .eq(["EntityRangesNs"])
        })
        .collect();
    assert_eq!(twins.len(), 2, "the fixture defines two arity twins");
    for t in twins {
        let binder = match t.metadata_name.as_deref() {
            Some("ArityTwin") => "ArityTwin",
            Some("ArityTwin`1") => "ArityTwinG",
            other => panic!("unexpected twin row {other:?}"),
        };
        assert_entity_range_spans(t, "type ", binder);
    }
}

#[test]
fn csharp_assembly_entities_have_no_definition_range() {
    // A C# assembly has no signature pickle: no entity may invent a range.
    let dll = ensure_minilib_built();
    let bytes = std::fs::read(dll).expect("read MiniLib.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse MiniLib");
    let entities = view.enumerate_type_defs().expect("enumerate MiniLib");
    fn sweep(entities: &[Entity]) {
        for e in entities {
            assert_eq!(
                e.definition_range, None,
                "C# entity {} must have no pickled range",
                e.name
            );
            sweep(&e.nested_types);
        }
    }
    sweep(&entities);
}
