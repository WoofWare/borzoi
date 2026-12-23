//! The **completion differential**: every name dot-completion offers on a value
//! of a library type ([`AssemblyEnv::public_instance_member_names`]) is in the
//! F# compiler service's own completion list for the same receiver.
//!
//! One direction only. A name FCS lists and we do not is a decline. Nor is a
//! *use* of a name graded: FCS lists some names whose use it rejects.
//!
//! The receivers are every public, non-generic, top-level type of the .NET
//! reference pack, and of two C# fixture libraries: the name-hiding corpus
//! ([`crate::common::member_hiding_corpus`]), and one of member kinds. A type of
//! an F# library is not compared: nothing is claimed of its names.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::common::member_hiding_corpus::corpus;
use crate::common::{
    ensure_assembly_fixture_built, ensure_fsharp_core_dll, ensure_member_hiding_corpus_built,
    ensure_system_runtime_dll, fixture_file, invoke_fcs_dump_with_refs,
};
use crate::infer_corpus_diff::ref_pack_env;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_assembly::{Access, MemberMeasures};
use borzoi_sema::AssemblyEnv;

/// The names we offer on each receiver of `env`, by the type's full name. A type
/// we offer nothing on is left out. `only`: just the types of that assembly.
fn offered<'env>(
    env: &'env AssemblyEnv,
    only: Option<&str>,
) -> BTreeMap<String, BTreeSet<&'env str>> {
    env.all_handles()
        .filter(|&h| {
            let entity = env.entity(h);
            entity.access == Access::Public
                && entity.member_measures == MemberMeasures::NotFSharp
                && only.is_none_or(|name| entity.assembly.name == name)
                // A nested type is not found by its own name, and neither is
                // the second of two types of one name.
                && entity.generic_parameters.is_empty()
                && env.lookup_type(&entity.namespace, &entity.name, 0) == Some(h)
        })
        .map(|h| {
            let entity = env.entity(h);
            let mut path = entity.namespace.clone();
            path.push(entity.name.clone());
            let names = env.public_instance_member_names(h).into_iter().collect();
            (path.join("."), names)
        })
        // No value has the type `System.Void`: F# rejects it as an annotation
        // (FS0411).
        .filter(|(ty, _)| ty != "System.Void")
        .filter(|(_, names): &(_, BTreeSet<_>)| !names.is_empty())
        .collect()
}

/// Every `(type, name)` of `offered` that FCS, given `refs`, does not list.
fn unlisted(
    offered: &BTreeMap<String, BTreeSet<&str>>,
    refs: &[&Path],
) -> BTreeSet<(String, String)> {
    let mut src = String::from("module Completion\n");
    for (i, ty) in offered.keys().enumerate() {
        let quoted: Vec<String> = ty.split('.').map(|s| format!("``{s}``")).collect();
        src.push_str(&format!(
            "let f{i} (x: global.{}) = x.ToString()\n",
            quoted.join(".")
        ));
    }
    let path = fixture_file("completion_names", &src);
    let json = invoke_fcs_dump_with_refs("names-after-dot", &path, refs);
    let answer: serde_json::Value = serde_json::from_str(&json).expect("names-after-dot JSON");
    // A receiver FCS cannot resolve would be completed on as something else.
    assert_eq!(answer["Errors"], serde_json::json!([]));
    let lines = answer["Lines"].as_array().expect("one answer per line");
    assert_eq!(
        lines.len(),
        offered.len() + 2,
        "one answer for the header, for each receiver and for the empty last line"
    );
    assert!(lines[0].is_null(), "the header holds no dot");
    let mut out = BTreeSet::new();
    for ((ty, names), listed) in offered.iter().zip(&lines[1..]) {
        let listed: BTreeSet<&str> = listed
            .as_array()
            .unwrap_or_else(|| panic!("no answer for {ty}"))
            .iter()
            .map(|n| n.as_str().expect("a name is a string"))
            .collect();
        for name in names {
            if !listed.contains(name) {
                out.insert((ty.clone(), (*name).to_owned()));
            }
        }
    }
    out
}

/// Fail unless FCS, given `refs`, lists every name of `offered`.
fn assert_listed(compared: &str, offered: &BTreeMap<String, BTreeSet<&str>>, refs: &[&Path]) {
    let unlisted: Vec<_> = unlisted(offered, refs).into_iter().collect();
    assert!(
        unlisted.is_empty(),
        "{compared}: {} offered but not listed: {:#?}",
        unlisted.len(),
        &unlisted[..unlisted.len().min(40)],
    );
}

#[test]
fn every_offered_name_is_in_fcs_list_over_the_reference_pack() {
    let offered = offered(ref_pack_env(), None);
    let names: usize = offered.values().map(BTreeSet::len).sum();
    assert!(
        offered.len() > 2_000 && names > 30_000,
        "too little is offered to compare: {names} names on {} types",
        offered.len()
    );
    // Its own, its base's, and `System.Object`'s.
    for name in ["Parent", "FullName", "GetType"] {
        assert!(offered["System.IO.DirectoryInfo"].contains(name), "{name}");
    }
    // All of the pack: FCS's script check references only some of it.
    let bcl = ensure_system_runtime_dll();
    let pack: Vec<PathBuf> = std::fs::read_dir(bcl.parent().expect("reference pack"))
        .expect("read the reference pack")
        .map(|entry| entry.expect("a reference pack entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "dll"))
        .collect();
    let refs: Vec<&Path> = pack.iter().map(PathBuf::as_path).collect();
    assert_listed("the reference pack", &offered, &refs);
}

#[test]
fn every_offered_name_is_in_fcs_list_over_the_fixtures() {
    let core = ensure_fsharp_core_dll();
    let bcl = ensure_system_runtime_dll();
    for (assembly, dll) in [
        (
            "MemberHiding",
            ensure_member_hiding_corpus_built(&corpus().csharp),
        ),
        ("SemaAssemblyEnvFixture", ensure_assembly_fixture_built()),
    ] {
        let env = env_of(&[&core, &bcl, dll]);
        let offered = offered(&env, Some(assembly));
        assert!(!offered.is_empty(), "nothing is offered for {assembly}");
        assert_listed(assembly, &offered, &[dll]);
    }
}
