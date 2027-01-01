//! Match each declaration in an F# signature to the type the compiler
//! emitted for it. For example, `V` and ``V`0`` both display as `V`.
//! Each union must keep its own cases. We use [`Entity::metadata_name`]
//! to check which row received each set of cases.

use borzoi_assembly::{
    AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity, EntityKind, JoinVerdict, UnionCases,
};

use crate::common::{ensure_row_identity_built, ensure_row_identity_dotted_built};

fn assembly() -> Ecma335Assembly {
    let bytes = std::fs::read(ensure_row_identity_built()).expect("read fixture dll");
    Ecma335Assembly::parse(&bytes).expect("parse fixture dll")
}

fn project() -> (Vec<Entity>, AssemblyProjectionSkips) {
    assembly()
        .enumerate_type_defs_with_skips()
        .expect("enumerate fixture types")
}

/// The row whose namespace is `namespace` and whose metadata names, from the
/// outermost row in, are `path`.
fn row<'a>(entities: &'a [Entity], namespace: &[&str], path: &[&str]) -> &'a Entity {
    let (top, nested) = path.split_first().expect("a non-empty path");
    let mut current = entities
        .iter()
        .find(|e| e.namespace == namespace && e.metadata_name.as_deref() == Some(top))
        .unwrap_or_else(|| panic!("no row {namespace:?} {top}"));
    for segment in nested {
        current = current
            .nested_types
            .iter()
            .find(|e| e.metadata_name.as_deref() == Some(segment))
            .unwrap_or_else(|| panic!("no row {segment} in {path:?}"));
    }
    current
}

fn case_names(e: &Entity) -> Option<Vec<&str>> {
    match &e.union_cases {
        UnionCases::Known(cases) => Some(cases.iter().map(|c| c.name.as_str()).collect()),
        UnionCases::Unknowable => None,
    }
}

const NS: &[&str] = &["RowIdentity"];

/// Each declaration that needs a `TypeDef` should match exactly one row.
/// Check that this still holds when we omit one type from the result.
#[test]
fn every_entity_of_one_compilation_is_joined_to_its_row() {
    let census = assembly()
        .pickle_join_census()
        .expect("read the pickle")
        .expect("the fixture has a host pickle");
    let unjoined: Vec<_> = census
        .verdicts
        .iter()
        .filter(|(v, _)| !matches!(v, JoinVerdict::Joined | JoinVerdict::NoOwnTypeDef))
        .collect();
    assert!(unjoined.is_empty(), "unjoined entities: {unjoined:?}");
    assert!(
        census
            .verdicts
            .get(&JoinVerdict::Joined)
            .copied()
            .unwrap_or(0)
            >= 8,
        "the fixture's types and module are all counted: {census:?}"
    );

    let (_, skips) = project();
    assert!(!skips.fsharp_signature_non_authoritative);
    assert!(
        skips.dropped_types.iter().any(|d| d.name.contains("Dr`1")),
        "precondition: `Dr<'T>`'s row is dropped: {:?}",
        skips.dropped_types
    );
}

/// Unions with the same display name must each keep their own cases.
#[test]
fn every_union_keeps_its_own_cases() {
    let (entities, _) = project();
    for (namespace, path, cases) in [
        (NS, &["V"][..], vec!["X", "Y"]),
        (NS, &["V`0"], vec!["R", "S"]),
        // Beside the dropped ``Dr`1``, whose cases must not move in.
        (NS, &["Dr`2"], vec!["SqA", "SqB"]),
        (NS, &["M`1"], vec!["V", "Other"]),
        (NS, &["M", "V"], vec!["MA", "MB"]),
    ] {
        let union = row(&entities, namespace, path);
        assert_eq!(union.kind, EntityKind::Union, "{path:?}");
        assert_eq!(case_names(union), Some(cases), "{path:?}");
    }
    // The case class `V` that fsc nests in ``M`1`` is a namesake of `M.V`, not
    // a union.
    let case_class = row(&entities, NS, &["M`1", "V"]);
    assert_eq!(case_class.union_cases, UnionCases::Unknowable);
}

/// Each renamed type's F# source name lands on its own row.
#[test]
fn every_renamed_type_keeps_its_own_source_name() {
    let (entities, _) = project();
    for (namespace, path, source) in [
        (NS, &["V"][..], None),
        (NS, &["V`0"], Some("W")),
        (NS, &["Dr`2"], Some("Squatter")),
        (NS, &["M`1"], Some("Q")),
        (NS, &["M"], None),
        (NS, &["M", "V"], None),
    ] {
        let e = row(&entities, namespace, path);
        assert_eq!(e.source_name.as_deref(), source, "{path:?}");
        assert!(e.definition_range.is_some(), "{path:?} has its range");
    }
}

/// A dotted compiled name puts the type's row in another namespace than its F#
/// path (`RowIdentityDotted`): the row is the entity's own, but nothing may make
/// it read as an F# entity — `RowIdentityDotted.Inner.Dotted.DA` is not a path
/// fsc accepts. The entity is displaced rather than joined, so the image's
/// pickle is not authoritative, and every completeness flag says so.
#[test]
fn a_displaced_row_takes_no_overlay_and_the_image_is_not_authoritative() {
    let bytes = std::fs::read(ensure_row_identity_dotted_built()).expect("read fixture dll");
    let assembly = Ecma335Assembly::parse(&bytes).expect("parse fixture dll");
    let census = assembly
        .pickle_join_census()
        .expect("read the pickle")
        .expect("the fixture has a host pickle");
    assert_eq!(
        census.verdicts.get(&JoinVerdict::Displaced),
        Some(&2),
        "{census:?}"
    );

    let (entities, skips) = assembly
        .enumerate_type_defs_with_skips()
        .expect("enumerate fixture types");
    assert!(skips.fsharp_signature_non_authoritative);
    assert!(skips.fsharp_abbreviations_unknowable);
    assert!(skips.fsharp_extension_index_unknowable);

    let dotted = row(&entities, &["RowIdentityDotted", "Inner"], &["Dotted"]);
    assert_eq!(dotted.union_cases, UnionCases::Unknowable);
    assert_eq!(dotted.source_name, None);
    assert_eq!(dotted.definition_range, None);
}

/// The names of a renamed property reach such a row all the same, by its accessors or,
/// where a reference assembly leaves those out, by the signature.
#[test]
fn a_displaced_row_has_its_renamed_properties() {
    let dll = ensure_row_identity_dotted_built();
    let project = (dll.ancestors().find(|d| d.join("obj").is_dir())).expect("the project");
    let reference = project.join("obj/Release/net10.0/refint/RowIdentityDotted.dll");
    for (dll, properties) in [(dll, 2), (&reference, 1)] {
        let bytes = std::fs::read(dll).expect("read fixture dll");
        let assembly = Ecma335Assembly::parse(&bytes).expect("parse fixture dll");
        let entities = assembly.enumerate_type_defs().expect("read its types");
        let split = row(&entities, &["RowIdentityDotted", "Inner"], &["Split"]);
        let read = split.members.iter();
        let read = read.filter(|m| matches!(m, borzoi_assembly::Member::Property(_)));
        assert_eq!(read.count(), properties, "{}", dll.display());
        // With an accessor's prefix, each is in the list as well.
        let renamed = split.renamed_properties.iter();
        let renamed = renamed.filter(|p| !p.name.contains('_'));
        let renamed: Vec<(&str, bool)> = renamed.map(|p| (&*p.name, p.is_static)).collect();
        assert_eq!(renamed, [("Hidden", true), ("Shown", true)]);
        let plain = row(&entities, &["RowIdentityDotted"], &["Plain"]);
        assert!(plain.renamed_properties.is_empty());
        // `Left` and `Right` can both be what the signature means, so both have the names.
        for (name, is_renaming) in [
            ("Twin", true),
            ("Other", false),
            ("Right", true),
            ("More", true),
        ] {
            let ty = row(&entities, &["RowIdentityDotted"], &[name]);
            let names = ty.renamed_properties.iter().map(|p| p.name.as_str());
            let names = names.filter(|name| !name.contains('_'));
            let expected: &[&str] = if is_renaming { &["Own", "Shared"] } else { &[] };
            assert_eq!(names.collect::<Vec<_>>(), expected, "{name}");
        }
    }
}
