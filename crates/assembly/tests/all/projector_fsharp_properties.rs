//! Check which properties F# exposes on records, exceptions and unions.
//!
//! For example, two properties can swap their compiled names using
//! `[<CompiledName>]`. The compiler keeps the original accessor names.
//! Matching by accessor name alone could then give a property the other
//! property's type. We expect the reader to skip the ambiguous property
//! and report why.

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity, Member};

use crate::common::ensure_renamed_members_built;

fn entity<'a>(types: &'a [Entity], name: &str) -> &'a Entity {
    types
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no entity {name}"))
}

fn property_names(e: &Entity) -> Vec<&str> {
    let mut names: Vec<&str> = e
        .members
        .iter()
        .filter_map(|m| match m {
            Member::Property(p) => Some(p.name.as_str()),
            _ => None,
        })
        .collect();
    names.sort();
    names
}

/// The names of the properties that are left out, and no member is left out for
/// any other reason.
fn renamed_names(e: &Entity) -> Vec<&str> {
    assert_eq!(e.skipped_members, vec![]);
    let mut names: Vec<&str> = e.renamed_members.iter().map(|m| m.name.as_str()).collect();
    names.sort();
    names
}

#[test]
fn renamed_record_and_union_properties_are_refused_not_swapped() {
    let bytes = std::fs::read(ensure_renamed_members_built()).expect("read RenamedMembers.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse RenamedMembers.dll");
    let types = view
        .enumerate_type_defs()
        .expect("enumerate RenamedMembers");

    // Every way an accessor can name a property otherwise, each refused:
    // `First` and `Second` trade IL names through their getters, their only
    // accessors; `Drain` (the F# `Sink`) is named otherwise by its setter, its
    // only accessor; `Mixed` has a getter that names it and a setter
    // (`set_Other`) that does not; `Flipped` has a setter that names it and a
    // getter (`get_Flop`) that does not; and both of `Moved`'s accessors
    // (`get_Stay`, `set_Stay`) name another. `Plain` (a getter), `Sunk` (a
    // setter) and `Both` (a getter and a setter) name themselves, and the
    // pickle vouches for each through the accessor it has, so they are kept.
    let swapped = entity(&types, "Swapped");
    assert_eq!(property_names(swapped), vec!["Both", "Plain", "Sunk"]);
    assert_eq!(
        renamed_names(swapped),
        vec![
            "Drain", "First", "Flipped", "Flop", "Mixed", "Moved", "Other", "Second", "Sink",
            "Stay"
        ]
    );

    let coin = entity(&types, "Coin");
    assert!(
        !property_names(coin).contains(&"Other") && !property_names(coin).contains(&"Renamed"),
        "{:?}",
        property_names(coin)
    );
    assert_eq!(renamed_names(coin), vec!["Other", "Renamed"]);
}
