//! Check how `Ecma335Assembly::parse` reads default members from `MiniLib`.
//! Roslyn typically names an indexer `Item`. A type can also specify
//! another name or even an empty string. An attribute with the same name
//! in a different namespace should have no effect.
//!
//! See `src/reader/attributes_tests.rs` for hand-written metadata with
//! named arguments or a null constructor argument.
//!
//! These tests use the .NET 10 SDK from the Nix development shell.

use borzoi_assembly::{DefaultMember, Ecma335Assembly, EcmaView, Entity};

use crate::common::ensure_minilib_built;

fn load() -> Vec<Entity> {
    let dll = ensure_minilib_built();
    let bytes = std::fs::read(dll).expect("read MiniLib.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse MiniLib");
    view.enumerate_type_defs().expect("enumerate MiniLib types")
}

fn entity<'a>(entities: &'a [Entity], name: &str) -> &'a Entity {
    entities.iter().find(|e| e.name == name).unwrap_or_else(|| {
        panic!(
            "entity {name:?} not found among {:?}",
            entities.iter().map(|e| &e.name).collect::<Vec<_>>()
        )
    })
}

#[test]
fn indexer_host_decodes_default_member_item() {
    // `public int this[int i] => i;` — Roslyn auto-emits
    // `[DefaultMember("Item")]` on any type declaring an indexer.
    let entities = load();
    assert_eq!(
        entity(&entities, "IndexerHost").default_member,
        Some(DefaultMember::Named("Item".to_string())),
    );
}

#[test]
fn explicit_default_member_attribute_decodes_string_arg() {
    // `[System.Reflection.DefaultMember("CustomThing")]` written by hand —
    // the same decode path as the implicit `"Item"`, just with an
    // arbitrary positional string that is not an indexer name. The type
    // declares `Before` ahead of `CustomThing`, so the name can only have
    // come from the attribute.
    let entities = load();
    assert_eq!(
        entity(&entities, "ExplicitDefaultMember").default_member,
        Some(DefaultMember::Named("CustomThing".to_string())),
    );
}

#[test]
fn entity_without_default_member_attribute_projects_none() {
    // `Counter` declares no indexer and carries no `[DefaultMember]`, so the
    // absence path must project `None` even on a member-heavy type — a stray
    // `Some` would mean the decoder is picking up an unrelated attribute.
    let entities = load();
    assert_eq!(entity(&entities, "Counter").default_member, None);
}

#[test]
fn explicit_empty_default_member_name_projects_named_empty() {
    // `[System.Reflection.DefaultMember("")]`: an empty string is a present,
    // non-null name, so it projects as one rather than as absence.
    let entities = load();
    assert_eq!(
        entity(&entities, "EmptyDefaultMember").default_member,
        Some(DefaultMember::Named(String::new())),
    );
}

#[test]
fn same_named_attribute_from_another_namespace_projects_none() {
    // `ForeignDefaultMember` carries `[MiniLib.Decoys.DefaultMember("Decoy")]`
    // and no `System.Reflection` one: the decoder matches the attribute by
    // namespace as well as name, so it projects `None`.
    let entities = load();
    assert_eq!(
        entity(&entities, "ForeignDefaultMember").default_member,
        None
    );
}
