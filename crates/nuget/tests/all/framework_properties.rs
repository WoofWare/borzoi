//! Check that parsing, compatibility and framework selection agree with
//! one another. The tests in `framework_diff.rs` also compare the results
//! with NuGet.

use crate::common::FRAMEWORK_ZOO;
use borzoi_nuget::NuGetFramework;
use proptest::prelude::*;

/// Choose a concrete target from `FRAMEWORK_ZOO`.
fn specific_framework() -> impl Strategy<Value = NuGetFramework> {
    proptest::sample::select(FRAMEWORK_ZOO).prop_filter_map("parseable specific framework", |s| {
        NuGetFramework::parse(s)
            .ok()
            .filter(NuGetFramework::is_specific_framework)
    })
}

/// Choose a concrete target written in short form. A long name can
/// contain an arbitrary identifier that we cannot recover by parsing
/// the corresponding folder name. For example, NuGet reads `net8,0` as
/// a framework named `net8`.
fn short_form_framework() -> impl Strategy<Value = (String, NuGetFramework)> {
    proptest::sample::select(FRAMEWORK_ZOO).prop_filter_map(
        "parseable specific short-form framework",
        |s| {
            if s.contains(',') {
                return None;
            }
            NuGetFramework::parse(s)
                .ok()
                .filter(NuGetFramework::is_specific_framework)
                .map(|f| (s.to_string(), f))
        },
    )
}

proptest! {
    /// A project can always use a library built for its own target.
    #[test]
    fn compat_is_reflexive(f in specific_framework()) {
        prop_assert!(NuGetFramework::is_compatible(&f, &f));
    }

    /// Parsing a framework's short name should recover the same framework.
    #[test]
    fn short_name_round_trips((_s, f) in short_form_framework()) {
        if let Some(short) = f.short_folder_name() {
            let reparsed = NuGetFramework::parse(&short)
                .unwrap_or_else(|e| panic!("short name {short:?} should parse: {e}"));
            prop_assert_eq!(reparsed, f);
        }
    }

    /// When the package has just one build, choose it if and only if
    /// the project can use it.
    #[test]
    fn nearest_single_candidate(p in specific_framework(), c in specific_framework()) {
        let got = NuGetFramework::get_nearest(&p, std::slice::from_ref(&c));
        prop_assert_eq!(got.is_some(), NuGetFramework::is_compatible(&p, &c));
    }

    /// A framework is its own nearest match.
    #[test]
    fn self_is_nearest(f in specific_framework()) {
        prop_assert_eq!(
            NuGetFramework::get_nearest(&f, std::slice::from_ref(&f)),
            Some(0)
        );
    }

    /// Choose a compatible candidate whenever one exists. Return `None`
    /// when none of the candidates is compatible.
    #[test]
    fn nearest_picks_a_compatible_candidate(
        p in specific_framework(),
        cs in proptest::collection::vec(specific_framework(), 0..6),
    ) {
        let any_compatible = cs.iter().any(|c| NuGetFramework::is_compatible(&p, c));
        match NuGetFramework::get_nearest(&p, &cs) {
            Some(i) => prop_assert!(NuGetFramework::is_compatible(&p, &cs[i])),
            None => prop_assert!(!any_compatible),
        }
    }
}
