//! Choose the F# language rules that apply to a file.
//!
//! Read a project's `<LangVersion>` with [`LanguageVersion::from_lang_version_text`].
//! If the project doesn't set one, use [`LanguageVersion::DEFAULT`]. Pass
//! the result in [`ParseOptions`](crate::parser::ParseOptions).

/// An F# language version. Versions sort in release order, with
/// [`Preview`](Self::Preview) after every numbered release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LanguageVersion {
    /// F# 4.6.
    V4_6,
    /// F# 4.7.
    V4_7,
    /// F# 5.0.
    V5_0,
    /// F# 6.0.
    V6_0,
    /// F# 7.0.
    V7_0,
    /// F# 8.0.
    V8_0,
    /// F# 9.0.
    V9_0,
    /// F# 10.0.
    V10_0,
    /// F# 11.0, the default language version.
    V11_0,
    /// Enable preview features as well as those in numbered releases.
    Preview,
}

impl LanguageVersion {
    /// The version selected by `default`, `latest` and `latestmajor`.
    pub const DEFAULT: LanguageVersion = LanguageVersion::V11_0;

    /// The earliest language version this parser supports.
    pub const MIN: LanguageVersion = LanguageVersion::V4_6;

    /// The latest language version, including preview features.
    pub const MAX: LanguageVersion = LanguageVersion::Preview;

    /// Can source written for this version use `feature`?
    ///
    /// ```
    /// use borzoi_cst::language_version::{LanguageFeature, LanguageVersion};
    ///
    /// let feature = LanguageFeature::ExtendedStringInterpolation;
    /// assert!(!LanguageVersion::V7_0.supports(feature));
    /// assert!(LanguageVersion::V8_0.supports(feature));
    /// ```
    pub fn supports(self, feature: LanguageFeature) -> bool {
        self >= feature.introduced()
    }

    /// One version for each set of rules that can affect the shape of a tree.
    /// Compare parses at these versions if [`Parse::shape_depends_on_language_version`](crate::parser::Parse::shape_depends_on_language_version)
    /// is true and you need to know whether the tree actually changes.
    ///
    /// F# 6 changed the whitespace rules. F# 8 added strict indentation and
    /// extended string interpolation. Other features can change the diagnostics
    /// without changing the token stream.
    pub const SHAPE_REPRESENTATIVES: [LanguageVersion; 3] = [
        LanguageVersion::V5_0,
        LanguageVersion::V7_0,
        LanguageVersion::DEFAULT,
    ];

    /// The version in [`Self::SHAPE_REPRESENTATIVES`] that produces the same
    /// token stream as this version.
    pub fn shape_representative(self) -> LanguageVersion {
        match (
            self.supports(LanguageFeature::RelaxWhitespace2),
            self.supports(LanguageFeature::StrictIndentation),
        ) {
            (false, _) => LanguageVersion::V5_0,
            (true, false) => LanguageVersion::V7_0,
            (true, true) => LanguageVersion::DEFAULT,
        }
    }

    /// Numbered releases in ascending order, excluding [`Self::Preview`].
    pub const NUMBERED: [LanguageVersion; 9] = [
        LanguageVersion::V4_6,
        LanguageVersion::V4_7,
        LanguageVersion::V5_0,
        LanguageVersion::V6_0,
        LanguageVersion::V7_0,
        LanguageVersion::V8_0,
        LanguageVersion::V9_0,
        LanguageVersion::V10_0,
        LanguageVersion::V11_0,
    ];

    /// Read the value of `<LangVersion>`. Names are case insensitive.
    /// Returns `None` for empty or unrecognised values.
    ///
    /// ```
    /// use borzoi_cst::language_version::LanguageVersion as V;
    ///
    /// assert_eq!(V::from_lang_version_text("8"), Some(V::V8_0));
    /// assert_eq!(V::from_lang_version_text("8.0"), Some(V::V8_0));
    /// assert_eq!(V::from_lang_version_text("8.00"), None);
    /// assert_eq!(V::from_lang_version_text("LatestMajor"), Some(V::DEFAULT));
    /// assert_eq!(V::from_lang_version_text("preview"), Some(V::Preview));
    /// ```
    pub fn from_lang_version_text(text: &str) -> Option<LanguageVersion> {
        // Mirrors getVersionFromString in LanguageFeatures.fs. `<LangVersion>`
        // values are ASCII, so ASCII-uppercasing matches FCS's
        // `ToUpperInvariant` without locale surprises.
        Some(match text.to_ascii_uppercase().as_str() {
            "PREVIEW" => LanguageVersion::Preview,
            // FCS: latestVersion = latestMajorVersion = defaultVersion = 11.0.
            "DEFAULT" | "LATEST" | "LATESTMAJOR" => LanguageVersion::DEFAULT,
            "4.6" => LanguageVersion::V4_6,
            "4.7" => LanguageVersion::V4_7,
            "5.0" | "5" => LanguageVersion::V5_0,
            "6.0" | "6" => LanguageVersion::V6_0,
            "7.0" | "7" => LanguageVersion::V7_0,
            "8.0" | "8" => LanguageVersion::V8_0,
            "9.0" | "9" => LanguageVersion::V9_0,
            "10.0" | "10" => LanguageVersion::V10_0,
            "11.0" | "11" => LanguageVersion::V11_0,
            _ => return None,
        })
    }
}

pub use crate::syntax::features::{FcsEffect, FcsStage, LanguageFeature};

impl LanguageFeature {
    /// Format the F# compiler's FS3350 message for a feature that `lang`
    /// doesn't support. The message names the earliest version that supports it.
    pub fn not_available_message(self, lang: LanguageVersion) -> String {
        let introduced = match self.introduced() {
            LanguageVersion::Preview => "'PREVIEW'".to_string(),
            version => version.to_string(),
        };
        format!(
            "Feature '{}' is not available in F# {lang}. Please use language version {introduced} or greater.",
            self.display_name(),
        )
    }
}

impl std::fmt::Display for LanguageVersion {
    /// The canonical `<LangVersion>` spelling: `"4.6"` … `"11.0"`, and
    /// `"preview"`. Round-trips through [`from_lang_version_text`] for every
    /// variant.
    ///
    /// [`from_lang_version_text`]: LanguageVersion::from_lang_version_text
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            LanguageVersion::V4_6 => "4.6",
            LanguageVersion::V4_7 => "4.7",
            LanguageVersion::V5_0 => "5.0",
            LanguageVersion::V6_0 => "6.0",
            LanguageVersion::V7_0 => "7.0",
            LanguageVersion::V8_0 => "8.0",
            LanguageVersion::V9_0 => "9.0",
            LanguageVersion::V10_0 => "10.0",
            LanguageVersion::V11_0 => "11.0",
            LanguageVersion::Preview => "preview",
        };
        f.write_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::LanguageVersion::*;
    use super::*;

    /// The FS3350 message, as FCS's `chkFeatureNotLanguageSupported` words it:
    /// the `#elif` one `parser_diff_ifdef` holds to FCS, and a preview
    /// feature's, whose version FCS spells `'PREVIEW'`.
    #[test]
    fn not_available_message_matches_fcs() {
        assert_eq!(
            LanguageFeature::PreprocessorElif.not_available_message(V10_0),
            "Feature '#elif preprocessor directive' is not available in F# 10.0. \
             Please use language version 11.0 or greater.",
        );
        assert_eq!(
            LanguageFeature::FromEndSlicing.not_available_message(V4_6),
            "Feature 'from-end slicing' is not available in F# 4.6. \
             Please use language version 'PREVIEW' or greater.",
        );
    }

    /// [`LanguageFeature::ALL`] lists each feature once.
    #[test]
    fn all_features_are_listed_once() {
        let distinct: std::collections::HashSet<_> = LanguageFeature::ALL.into_iter().collect();
        assert_eq!(distinct.len(), LanguageFeature::ALL.len());
    }

    /// The full `getVersionFromString` mapping, transcribed from
    /// `LanguageFeatures.fs`. This table *is* the oracle: every recognised
    /// string, both numeric forms, every alias, and a sample of inputs FCS maps
    /// to its `0m` invalid sentinel (which we surface as `None`).
    #[test]
    fn fcs_string_mapping() {
        let cases: &[(&str, Option<LanguageVersion>)] = &[
            ("preview", Some(Preview)),
            ("default", Some(V11_0)),
            ("latest", Some(V11_0)),
            ("latestmajor", Some(V11_0)),
            ("4.6", Some(V4_6)),
            ("4.7", Some(V4_7)),
            ("5.0", Some(V5_0)),
            ("5", Some(V5_0)),
            ("6.0", Some(V6_0)),
            ("6", Some(V6_0)),
            ("7.0", Some(V7_0)),
            ("7", Some(V7_0)),
            ("8.0", Some(V8_0)),
            ("8", Some(V8_0)),
            ("9.0", Some(V9_0)),
            ("9", Some(V9_0)),
            ("10.0", Some(V10_0)),
            ("10", Some(V10_0)),
            ("11.0", Some(V11_0)),
            ("11", Some(V11_0)),
            // FCS's `0m` sentinel cases -> None for us.
            ("?", None),
            ("", None),
            ("5.00", None),
            ("4.6.0", None),
            ("12", None),
            ("12.0", None),
            ("3.0", None),
            ("latest-major", None),
            ("garbage", None),
        ];
        for (text, expected) in cases {
            assert_eq!(
                LanguageVersion::from_lang_version_text(text),
                *expected,
                "from_lang_version_text({text:?})"
            );
        }
    }

    /// FCS upper-cases via `ToUpperInvariant`; resolution must be
    /// case-insensitive for the alias keywords and the numeric forms alike.
    #[test]
    fn case_insensitive() {
        for text in ["PREVIEW", "Preview", "pReViEw", "DEFAULT", "Default"] {
            assert_eq!(
                LanguageVersion::from_lang_version_text(text),
                LanguageVersion::from_lang_version_text(&text.to_lowercase()),
                "case folding of {text:?}",
            );
        }
        assert_eq!(
            LanguageVersion::from_lang_version_text("LATESTMAJOR"),
            Some(V11_0)
        );
    }

    /// `default`/`latest`/`latestmajor` are all `defaultVersion` (11.0) in FCS,
    /// and that is our [`LanguageVersion::DEFAULT`] / supported surface.
    #[test]
    fn aliases_resolve_to_default() {
        assert_eq!(LanguageVersion::DEFAULT, V11_0);
        for alias in ["default", "latest", "latestmajor"] {
            assert_eq!(
                LanguageVersion::from_lang_version_text(alias),
                Some(LanguageVersion::DEFAULT),
                "{alias:?} should resolve to DEFAULT",
            );
        }
    }

    /// Ordering is by language surface: numbered versions ascend in declaration
    /// order and `Preview` sits above all of them (FCS's `9999`).
    #[test]
    fn ordering_is_ascending_with_preview_on_top() {
        let mut all: Vec<LanguageVersion> = LanguageVersion::NUMBERED.to_vec();
        all.push(Preview);
        let mut sorted = all.clone();
        sorted.sort();
        assert_eq!(all, sorted, "variants are declared in ascending order");

        assert!(V4_6 < V11_0);
        assert!(LanguageVersion::DEFAULT < Preview);
        assert!(V11_0 < Preview);
        assert!(*all.iter().max().unwrap() == Preview);
    }

    /// `#elif` is gated on F# 11.0 (FCS's `PreprocessorElif`): 11.0 and
    /// `Preview` support it; 10.0 and everything below do not.
    #[test]
    fn preprocessor_elif_gated_at_11() {
        assert!(LanguageVersion::DEFAULT.supports(LanguageFeature::PreprocessorElif));
        assert!(!V10_0.supports(LanguageFeature::PreprocessorElif));
        assert!(V11_0.supports(LanguageFeature::PreprocessorElif));
        assert!(Preview.supports(LanguageFeature::PreprocessorElif));
        for v in LanguageVersion::NUMBERED {
            assert_eq!(
                v.supports(LanguageFeature::PreprocessorElif),
                v >= V11_0,
                "{v:?}"
            );
        }
    }

    /// Each version maps to the representative of its shape band: the one in
    /// [`LanguageVersion::SHAPE_REPRESENTATIVES`] that answers every
    /// shape-affecting gate the same way, and each representative to itself.
    #[test]
    fn shape_representative_shares_the_gates() {
        let shape_gates = |v: LanguageVersion| {
            (
                v.supports(LanguageFeature::RelaxWhitespace2),
                v.supports(LanguageFeature::StrictIndentation),
                v.supports(LanguageFeature::ExtendedStringInterpolation),
            )
        };
        for v in LanguageVersion::NUMBERED.into_iter().chain([Preview]) {
            let rep = v.shape_representative();
            assert!(LanguageVersion::SHAPE_REPRESENTATIVES.contains(&rep), "{v}");
            assert_eq!(shape_gates(rep), shape_gates(v), "{v}");
        }
        for rep in LanguageVersion::SHAPE_REPRESENTATIVES {
            assert_eq!(rep.shape_representative(), rep);
        }
    }

    /// Every variant's [`Display`] round-trips through
    /// [`from_lang_version_text`], including `Preview`.
    #[test]
    fn display_roundtrips() {
        let mut all: Vec<LanguageVersion> = LanguageVersion::NUMBERED.to_vec();
        all.push(Preview);
        for v in all {
            let rendered = v.to_string();
            assert_eq!(
                LanguageVersion::from_lang_version_text(&rendered),
                Some(v),
                "{v:?} renders as {rendered:?} which should parse back",
            );
        }
    }
}

#[cfg(test)]
mod proptests {
    use super::LanguageVersion;
    use proptest::prelude::*;

    /// An ASCII-case perturbation of `text` cannot change what it resolves to:
    /// `text` as written, lower-cased and upper-cased all resolve alike.
    fn check_ascii_case_insensitive(text: &str) -> Result<(), TestCaseError> {
        case_insensitive_under(LanguageVersion::from_lang_version_text, text)
    }

    /// [`check_ascii_case_insensitive`] for the resolver `resolve`.
    fn case_insensitive_under(
        resolve: impl Fn(&str) -> Option<LanguageVersion>,
        text: &str,
    ) -> Result<(), TestCaseError> {
        let original = resolve(text);
        let lower = resolve(&text.to_ascii_lowercase());
        let upper = resolve(&text.to_ascii_uppercase());
        prop_assert_eq!(original, lower, "{:?} and its lower case", text);
        prop_assert_eq!(lower, upper, "{:?} lower- and upper-cased", text);
        Ok(())
    }

    /// The check reads the text as written: a resolver that refuses mixed
    /// case, and so agrees with itself on the lower- and upper-cased forms,
    /// fails it on `Preview`.
    #[test]
    fn the_case_check_reads_the_text_as_written() {
        let refuses_mixed_case = |text: &str| {
            let mixed = text.bytes().any(|b| b.is_ascii_lowercase())
                && text.bytes().any(|b| b.is_ascii_uppercase());
            if mixed {
                None
            } else {
                LanguageVersion::from_lang_version_text(text)
            }
        };
        assert!(case_insensitive_under(refuses_mixed_case, "Preview").is_err());
        assert!(check_ascii_case_insensitive("Preview").is_ok());
    }

    proptest! {
        /// Resolution never panics on arbitrary input — it either recognises a
        /// version or returns `None`. (The `0m` sentinel in FCS is total; so are we.)
        #[test]
        fn never_panics(text in ".*") {
            let _ = LanguageVersion::from_lang_version_text(&text);
        }

        /// Resolution is case-insensitive for *any* input, matching FCS's
        /// `ToUpperInvariant`: an ASCII-case perturbation cannot change the result.
        #[test]
        fn ascii_case_insensitive(text in "[A-Za-z0-9.?-]{0,12}") {
            check_ascii_case_insensitive(&text)?;
        }
    }

    /// How many values of the properties' own generator the hostile pass
    /// draws: enough that the values mixed in reach every dimension.
    const GENERATED_CASES: usize = 1024;

    /// Both properties over hostile `<LangVersion>` values
    /// (`hostile::value`, the `lang_version_values` census): every value an
    /// evaluation can leave around each of a few plain values (a number, an
    /// alias and none), then [`GENERATED_CASES`] values of
    /// `ascii_case_insensitive`'s generator, a hostile value rendered around
    /// one in `hostile::RATE`.
    #[test]
    fn resolution_holds_over_hostile_values() {
        use borzoi_oracle_harness::hostile::{Dimension, coverage, sample, value};
        use proptest::strategy::{Strategy as _, ValueTree as _};
        use proptest::test_runner::TestRunner;
        use std::collections::BTreeSet;
        let census = coverage::open(
            file!(),
            "lang_version_values",
            &[(
                Dimension::OverwrittenLater,
                "one string is resolved: no later write reaches it",
            )],
        );
        let entries = value::alphabet().filtered(|e| e.value.write != value::Write::ThenPlain);
        let check = |hostile: BTreeSet<_>, text: &str| {
            let _ = LanguageVersion::from_lang_version_text(text);
            if let Err(e) = check_ascii_case_insensitive(text) {
                panic!("{hostile:?}, {text:?}: {e}");
            }
            census.reached(&hostile, "case-insensitive");
        };
        for plain in ["8.0", "preview", ""] {
            check(BTreeSet::new(), plain);
            for entry in &entries {
                check(
                    BTreeSet::from([entry.dimension]),
                    &entry.value.render(plain),
                );
            }
        }
        let generated = "[A-Za-z0-9.?-]{0,12}";
        let mut runner = TestRunner::deterministic();
        let mut mixed = BTreeSet::new();
        for _ in 0..GENERATED_CASES {
            let plain = generated.new_tree(&mut runner).expect("a value").current();
            let entropy = runner.rng().next_u64();
            match sample(&entries, entropy) {
                Some(entry) => {
                    check(
                        BTreeSet::from([entry.dimension]),
                        &entry.value.render(&plain),
                    );
                    mixed.insert(entry.dimension);
                }
                None => check(BTreeSet::new(), &plain),
            }
        }
        assert_eq!(
            mixed,
            census.owed(),
            "the generated pass reached these dimensions"
        );
        census.finish(
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --lib \
             language_version::proptests::resolution_holds_over_hostile_values",
        );
    }
}
