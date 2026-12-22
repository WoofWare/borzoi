//! The tier corpus replayed **without .NET**: every case of
//! [`tier_corpus`](crate::common::tier_corpus), in both reference orders,
//! resolved against hand-built entities ([`tier_corpus::synthetic_env`]) and
//! held to the `ours=` column of `tests/manifests/tier_order.txt`.
//!
//! `tier_order_diff` builds the two fixture DLLs, asks FCS about every case and
//! pins both answers in that manifest. Here the FCS column is read back from
//! it, and our column is recomputed from entities the test builds itself, so a
//! change to the order names are looked up in is graded against FCS by a run
//! that needs no SDK, no build and no oracle. The replay and the sweep go
//! through one [`tier_corpus::our_target`], so the only thing that differs
//! between them is where the entities come from; a line that moves here and
//! not there is a difference between the hand-built entities and what
//! `borzoi-assembly` projects from the DLLs, and is fixed in
//! [`tier_corpus::synthetic_env`].
//!
//! The replay never rewrites the manifest: regenerating it from here would
//! copy the FCS column it was given. `tier_order_diff` is the one writer.

use std::collections::BTreeMap;

use crate::common::corpus_manifest::{manifest_path, regenerate};
use crate::common::tier_corpus::{self, Order, Ours, Plant};
use borzoi_oracle_harness::manifest::{Manifest, compare_text, key_of};

/// The checked-in manifest, as `key -> (fcs, ours)`.
fn pinned() -> (String, BTreeMap<String, (String, String)>) {
    let path = manifest_path(tier_corpus::MANIFEST);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let manifest = Manifest::parse(&text).expect("tier manifest parses");
    let cases = manifest
        .entries()
        .iter()
        .map(|entry| {
            let key = key_of(entry);
            let value = &entry[key.len() + 1..];
            let (fcs, ours) = value
                .strip_prefix("fcs=")
                .and_then(|v| v.split_once(" ours="))
                .unwrap_or_else(|| panic!("tier manifest entry {entry:?} is not fcs=… ours=…"));
            (key.to_string(), (fcs.to_string(), ours.to_string()))
        })
        .collect();
    (text, cases)
}

/// Our verdict, over the hand-built entities, for every case `selected`
/// takes by its key.
fn replay(selected: impl Fn(&str) -> bool) -> BTreeMap<String, (Plant, Ours)> {
    let plants = tier_corpus::corpus();
    let mut out = BTreeMap::new();
    for order in Order::ALL {
        let cases: Vec<&Plant> = plants
            .iter()
            .filter(|p| selected(&p.key(order.label())))
            .collect();
        if cases.is_empty() {
            continue;
        }
        let env = tier_corpus::synthetic_env(&plants, order);
        for plant in cases {
            let src = tier_corpus::probe_source(plant);
            let ours = tier_corpus::our_target(&env, &src, plant);
            out.insert(plant.key(order.label()), (plant.clone(), ours));
        }
    }
    out
}

/// The enclosing namespace against an implicitly opened one. FCS binds
/// `Tier.Enclosing.TEnNs` (the enclosing namespace enters the environment
/// after every imported assembly); we commit the implicit open's, which is
/// wrong and which `tier_order_diff` records in `KNOWN_DIVERGENCES`.
#[test]
fn enclosing_against_implicit_open_is_pinned_wrong() {
    let (_, pinned) = pinned();
    let key = "TEnNs/contributor-first";
    let (fcs, ours) = &pinned[key];
    assert_eq!(fcs, "Enclosing", "{key}: FCS's pinned answer");
    let (plant, replayed) = &replay(|k| k == key)[key];
    assert_eq!(tier_corpus::show_ours(plant, replayed), "NsAuto");
    assert_eq!(ours, "NsAuto", "{key}: the manifest's pinned verdict");
}

/// Every case: the run over hand-built entities gives the verdict, decline
/// cause and tier the sweep over the real DLLs pinned, and the manifest holds
/// exactly the corpus's cases. FCS's column is the manifest's own, copied
/// into the comparison: only `tier_order_diff` grades it.
#[test]
fn replay_reproduces_the_pinned_verdicts() {
    let (text, pinned) = pinned();
    let replayed = replay(|_| true);
    assert_eq!(
        replayed.len(),
        pinned.len(),
        "the manifest pins {} cases and the corpus has {}",
        pinned.len(),
        replayed.len()
    );
    let actual = Manifest::from_keyed(replayed.iter().map(|(key, (plant, ours))| {
        // A case the manifest lacks keeps a column no FCS run wrote, so the
        // comparison below reports it rather than this lookup hiding it.
        let fcs = pinned
            .get(key)
            .map_or("<not in the manifest>", |(fcs, _)| fcs.as_str());
        (
            key.clone(),
            tier_corpus::manifest_value(fcs, &tier_corpus::show_ours(plant, ours)),
        )
    }))
    .expect("tier replay entries are single lines");
    if let Err(message) = compare_text(
        &text,
        &manifest_path(tier_corpus::MANIFEST).display().to_string(),
        &actual,
        &regenerate("tier_order_diff::tier_ladder_is_sound_against_fcs"),
    ) {
        panic!(
            "the replay over hand-built entities disagrees with the verdicts pinned from the \
             real DLLs. If tier_order_diff agrees with the manifest, the hand-built entities \
             differ from the projection (fix tier_corpus::synthetic_env); otherwise regenerate \
             the manifest from tier_order_diff.\n{message}"
        );
    }
}

/// The comparison that holds the hand-built entities to the projection
/// (`tier_order_diff::hand_built_entities_match_the_projection`) sees an
/// entity planted in another namespace's module of the same name, a namespace
/// split into other segments, and an entity that is there twice.
#[test]
fn a_misplaced_or_repeated_entity_is_a_difference() {
    let plants = tier_corpus::corpus();
    let roots = || {
        let [contributor, _] = tier_corpus::synthetic_assemblies(&plants);
        contributor.roots
    };
    assert_eq!(
        tier_corpus::shape_differences(&roots(), &roots()),
        Vec::<String>::new()
    );

    let mut moved = roots();
    let hidden: Vec<usize> = (0..moved.len())
        .filter(|&i| moved[i].name == "Hidden" && !moved[i].nested_types.is_empty())
        .collect();
    let [from, to, ..] = hidden[..] else {
        panic!("two namespaces hold a `Hidden` module with something in it: {hidden:?}")
    };
    assert_ne!(moved[from].namespace, moved[to].namespace);
    let entity = moved[from].nested_types.pop().expect("a nested entity");
    moved[to].nested_types.push(entity);
    assert_ne!(
        tier_corpus::shape_differences(&roots(), &moved),
        Vec::<String>::new(),
        "an entity in another namespace's `Hidden`"
    );

    let mut flattened = roots();
    let root = flattened
        .iter_mut()
        .find(|e| e.namespace.len() > 1)
        .expect("a root in a namespace of two segments");
    root.namespace = vec![root.namespace.join(".")];
    assert_ne!(
        tier_corpus::shape_differences(&roots(), &flattened),
        Vec::<String>::new(),
        "a namespace of one segment that holds the dots"
    );

    let mut repeated = roots();
    repeated.push(repeated[0].clone());
    assert_ne!(
        tier_corpus::shape_differences(&roots(), &repeated),
        Vec::<String>::new(),
        "an entity twice"
    );
}
