//! Check which properties F# exposes on records, exceptions and unions.
//!
//! For example, two properties can swap their compiled names using
//! `[<CompiledName>]`. The compiler keeps the original accessor names, and
//! the reader takes each property's F# name from those. Two properties can
//! also compile to one, with an accessor of each. We expect the reader to
//! give none of the type's members then but its constructors, and to say so.

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity, Member};

use crate::common::ensure_renamed_members_built;

fn entity<'a>(types: &'a [Entity], name: &str) -> &'a Entity {
    types
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no entity {name}"))
}

/// Each property's F# name with its compiled one, and whether it can be read
/// and set.
fn properties(e: &Entity) -> Vec<(&str, &str, bool, bool)> {
    let mut found: Vec<_> = e
        .members
        .iter()
        .filter_map(|m| match m {
            Member::Property(p) => Some((
                p.source_name.as_ref().unwrap_or(&p.name).as_str(),
                p.name.as_str(),
                p.has_getter,
                p.has_setter,
            )),
            _ => None,
        })
        .collect();
    found.sort();
    found
}

fn skipped_names(e: &Entity) -> Vec<&str> {
    let mut names: Vec<&str> = e.skipped_members.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    names
}

#[test]
fn renamed_record_and_union_properties_have_their_fsharp_names() {
    let bytes = std::fs::read(ensure_renamed_members_built()).expect("read RenamedMembers.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse RenamedMembers.dll");
    let types = view
        .enumerate_type_defs()
        .expect("enumerate RenamedMembers");

    let swapped = entity(&types, "Swapped");
    assert_eq!(
        properties(swapped),
        [
            ("Both", "Both", true, true),
            ("First", "Second", true, false),
            ("Plain", "Plain", true, false),
            ("Second", "First", true, false),
            ("Sink", "Drain", false, true),
            ("Stay", "Moved", true, true),
            ("Sunk", "Sunk", false, true),
        ]
    );
    assert_eq!(skipped_names(swapped), Vec::<&str>::new());
    assert!(!swapped.members_withheld);

    let coin = entity(&types, "Coin");
    assert!(
        properties(coin).contains(&("Renamed", "Other", true, false)),
        "{:?}",
        properties(coin)
    );
    assert_eq!(skipped_names(coin), Vec::<&str>::new());
}

#[test]
fn a_type_with_properties_that_share_has_only_constructors() {
    let bytes = std::fs::read(ensure_renamed_members_built()).expect("read RenamedMembers.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse RenamedMembers.dll");
    let types = view
        .enumerate_type_defs()
        .expect("enumerate RenamedMembers");
    for (name, constructors) in [("Sharing", None), ("SharingClass", Some(2))] {
        let sharing = entity(&types, name);
        assert!(sharing.members_withheld, "{name}");
        assert!(sharing.may_have_skipped("any name"), "{name}");
        let are_constructors = sharing
            .members
            .iter()
            .all(|m| matches!(m, Member::Method(m) if m.is_constructor));
        assert!(are_constructors, "{name}: {:?}", sharing.members);
        if let Some(constructors) = constructors {
            assert_eq!(sharing.members.len(), constructors, "{name}");
        }
    }
}
