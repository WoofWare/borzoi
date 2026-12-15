use super::*;

/// The path of a library named `file` in `host/fxr/<version>` under `root`.
fn at(root: &str, version: &str, file: &str) -> HostfxrPath {
    HostfxrPath::parse(format!("{root}/host/fxr/{version}/{file}").as_bytes()).unwrap()
}

fn listed() -> &'static str {
    verified_hostfxr_versions()
        .next()
        .expect("a listed version")
}

/// The list's lines are canonical versions, sorted and distinct.
#[test]
fn the_list_is_canonical_sorted_and_distinct() {
    let versions: Vec<&str> = verified_hostfxr_versions().collect();
    assert!(!versions.is_empty());
    for version in &versions {
        assert!(canonical_version(version).is_some(), "{version}");
    }
    let mut sorted = versions.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, versions);
}

/// A listed version's library, in its `host/fxr/<version>` directory, is
/// answered in the server, under any root.
#[test]
fn a_listed_library_in_its_layout_is_answered_in_server() {
    for root in ["", "/nix/store/x-dotnet/share/dotnet", "/a b/c", "//r"] {
        assert!(
            answered_in_server(&at(root, listed(), HOSTFXR_LIBRARY)),
            "{root}"
        );
    }
}

/// Every path one component away from the layout (the layout is read from
/// the bytes, so `.`, `..`, a doubled or trailing `/` inside it are away
/// from it too), or naming a version the list does not hold (including
/// another spelling of a listed one), is answered in a fork.
#[test]
fn every_other_library_is_answered_in_a_fork() {
    let v = listed();
    let lib = HOSTFXR_LIBRARY;
    let other_spellings = [
        format!("0{v}"),
        format!("{v}+build"),
        format!("{v}-rc.1"),
        format!("v{v}"),
        format!("{v}."),
        format!("{v} "),
    ];
    let mut paths: Vec<String> = vec![
        format!("/r/host/fxr/{v}/libhostfxr.so.1"),
        format!("/r/host/fxr/{v}/lib{lib}"),
        format!("/r/host/fxr/{v}/{lib}/"),
        format!("/r/host/fxr/{v}/x/{lib}"),
        format!("/r/host/fxrs/{v}/{lib}"),
        format!("/r/hosts/fxr/{v}/{lib}"),
        format!("/r/Host/fxr/{v}/{lib}"),
        format!("/r/fxr/{v}/{lib}"),
        format!("/host/{v}/{lib}"),
        format!("/{v}/{lib}"),
        format!("/{lib}"),
        format!("/r/host/fxr/{v}/../{v}/{lib}"),
        format!("/r/host/fxr/{v}/./{lib}"),
        format!("/r/host/fxr/{v}//{lib}"),
        format!("/r/host//fxr/{v}/{lib}"),
        format!("/r/host/./fxr/{v}/{lib}"),
        format!("/r/host/fxr/x/../{v}/{lib}"),
        format!("/r/host/fxr/0.0.1/{lib}"),
        format!("/r/host/fxr/99.0.0/{lib}"),
    ];
    paths.extend(
        other_spellings
            .iter()
            .map(|s| format!("/r/host/fxr/{s}/{lib}")),
    );
    for path in paths {
        let library = HostfxrPath::parse(path.as_bytes()).unwrap();
        assert!(!answered_in_server(&library), "{path}");
    }
}
