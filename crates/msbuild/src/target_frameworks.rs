//! Read the declared `<TargetFramework>` or `<TargetFrameworks>` from a
//! parsed fsproj.
//!
//! MSBuild's multi-targeting model treats `<TargetFrameworks>` (plural,
//! semicolon-separated) and `<TargetFramework>` (singular) as siblings:
//! if both are non-empty, the plural value drives an *outer build* that
//! dispatches per-TFM *inner builds* with `TargetFramework=X` set. For
//! a pure-parse view ("which TFMs does this project declare?") the
//! preference is therefore plural-when-non-empty, singular-as-fallback.
//!
//! This entry point is enumeration-only. Policy — whether to auto-pick
//! when there's exactly one, or error when the caller hasn't
//! disambiguated — belongs to the consumer (e.g. the LSP layer that
//! decides what TFM to ask the C# sidecar for). Keeping the parser
//! policy-free matches the [`find_global_json`](crate::find_global_json)
//! / [`parse_global_json`](crate::parse_global_json) split: discovery
//! is one concern, selection another.
//!
//! See [`docs/completed/fsproj-parser-plan.md`](../../../docs/completed/fsproj-parser-plan.md)
//! D9 for the rationale.

use crate::ParsedProject;

/// Extract the target framework(s) the project declares, after the
/// usual `$(...)` substitution / condition evaluation has run.
///
/// Preference order matches MSBuild:
/// 1. If `<TargetFrameworks>` is declared and resolves to at least one
///    non-empty entry (after splitting on `;` and trimming), those
///    entries are returned in document order.
/// 2. Otherwise, if `<TargetFramework>` is declared and non-empty after
///    trimming, it is returned as a single-element vec.
/// 3. Otherwise, an empty vec.
///
/// The function is total: a [`ParsedProject`] always has a properties
/// map, and reading a property is infallible. Callers that need to
/// distinguish "no TFM declared" from "valid empty result" should
/// branch on `Vec::is_empty`.
pub fn target_frameworks(project: &ParsedProject) -> Vec<String> {
    // The list is computed by the evaluator, where the values are still escaped:
    // MSBuild splits a property into a list on the semicolons of the *escaped*
    // text, so `net8.0%3bnet9.0` is one framework named `net8.0;net9.0` rather
    // than two. `project.properties` is unescaped for its own consumers, so
    // splitting it here would be splitting on the wrong side of the boundary.
    if !project.target_frameworks.is_empty() {
        return project.target_frameworks.clone();
    }
    if let Some(singular) = lookup_ci(project, "TargetFramework") {
        let trimmed = singular.trim();
        if !trimmed.is_empty() {
            return vec![trimmed.to_string()];
        }
    }
    Vec::new()
}

/// MSBuild property names are case-insensitive, but
/// [`ParsedProject::properties`] preserves the project's spelling (see the
/// evaluator's `into_parsed` comment). Look up the value with an ASCII
/// case-insensitive comparison so `<targetframeworks>` and `<TargetFrameworks>`
/// alike resolve.
fn lookup_ci<'a>(project: &'a ParsedProject, name: &str) -> Option<&'a str> {
    project
        .properties
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use crate::parse_fsproj;

    use super::target_frameworks;

    fn parse(source: &str) -> crate::ParsedProject {
        parse_fsproj(
            &crate::ProjectFile::buffer(Path::new("/repo/proj/Demo.fsproj"), source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
        )
        .expect("well-formed XML parses")
    }

    #[test]
    fn singular_target_framework() {
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(target_frameworks(&p), vec!["net10.0".to_string()]);
    }

    #[test]
    fn plural_single_value() {
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks>net10.0</TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(target_frameworks(&p), vec!["net10.0".to_string()]);
    }

    #[test]
    fn plural_multiple_values() {
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks>net8.0;net10.0;net472</TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec![
                "net8.0".to_string(),
                "net10.0".to_string(),
                "net472".to_string()
            ],
        );
    }

    #[test]
    fn plural_wins_when_both_declared() {
        // `<TargetFrameworks>` is the outer-build selector; `<TargetFramework>`
        // would only be the inner-build pick. Our enumeration view follows
        // MSBuild's preference and reports the plural list.
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks>net8.0;net10.0</TargetFrameworks>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec!["net8.0".to_string(), "net10.0".to_string()],
        );
    }

    #[test]
    fn neither_declared_yields_empty() {
        let p = parse(r#"<Project><PropertyGroup/></Project>"#);
        assert!(target_frameworks(&p).is_empty());
    }

    #[test]
    fn empty_plural_falls_through_to_singular() {
        // An empty `<TargetFrameworks>` after substitution is effectively
        // "not declared" — MSBuild's own SDK targets explicitly guard on
        // `'$(TargetFrameworks)' == ''` to mean "treat as undeclared and
        // use TargetFramework instead". Match that semantic so a
        // conditional rewrite that evaluates to nothing doesn't shadow a
        // valid singular value.
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks></TargetFrameworks>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(target_frameworks(&p), vec!["net10.0".to_string()]);
    }

    #[test]
    fn whitespace_around_semicolons_is_trimmed() {
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks> net8.0 ; net10.0 </TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec!["net8.0".to_string(), "net10.0".to_string()],
        );
    }

    #[test]
    fn empty_entries_in_plural_are_dropped() {
        // Trailing / doubled semicolons are common when callers concatenate
        // lists conditionally (the FSC pattern below). Drop the empties
        // rather than carry an empty TFM string downstream.
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks>net8.0;;net10.0;</TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec!["net8.0".to_string(), "net10.0".to_string()],
        );
    }

    #[test]
    fn substitution_inside_value() {
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <MyTfm>net8.0</MyTfm>
    <TargetFrameworks>$(MyTfm);net10.0</TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec!["net8.0".to_string(), "net10.0".to_string()],
        );
    }

    #[test]
    fn conditional_declaration_evaluates() {
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <Configuration>Release</Configuration>
    <TargetFrameworks Condition="'$(Configuration)' == 'Release'">net10.0</TargetFrameworks>
    <TargetFrameworks Condition="'$(Configuration)' == 'Debug'">net8.0</TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(target_frameworks(&p), vec!["net10.0".to_string()]);
    }

    use proptest::prelude::*;

    /// A TFM-shaped identifier: starts with a letter, then letters/digits/dots.
    /// Deliberately *excludes* `;` (would split into multiple TFMs) and
    /// whitespace (would be trimmed). Covers the realistic moniker shape
    /// without needing a complete monikers RFC.
    fn tfm_strategy() -> impl Strategy<Value = String> {
        "[a-z][a-z0-9.]{0,12}"
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

        /// For any list of TFM-shaped strings, joining with `;` and round-
        /// tripping through the parser must yield the original list. This
        /// is the order-preserving, lossless invariant the LSP consumer
        /// will rely on when it eventually maps "which TFM to ask the
        /// sidecar for?" onto an MSBuild project's declarations.
        #[test]
        fn join_then_parse_round_trips(
            tfms in proptest::collection::vec(tfm_strategy(), 0..=6),
        ) {
            let joined = tfms.join(";");
            let source = format!(
                "<Project><PropertyGroup><TargetFrameworks>{joined}</TargetFrameworks></PropertyGroup></Project>"
            );
            let p = parse(&source);
            prop_assert_eq!(target_frameworks(&p), tfms);
        }

        /// Adding up to three literal spaces, tabs and line feeds on either
        /// side of each semicolon must not change the parsed output.
        /// MSBuild's own outer-build machinery trims; we have to mirror that
        /// or a project authored with stylistic spacing would parse to
        /// different TFMs than MSBuild sees.
        #[test]
        fn whitespace_around_semicolons_is_invariant(
            tfms in proptest::collection::vec(tfm_strategy(), 1..=6),
            // One padding per separator: a list of six has five.
            pad_left in proptest::collection::vec("[ \t\n]{0,3}", 5),
            pad_right in proptest::collection::vec("[ \t\n]{0,3}", 5),
        ) {
            // Build a joined string with random padding around each separator.
            let mut joined = String::new();
            for (i, tfm) in tfms.iter().enumerate() {
                if i > 0 {
                    let pl = pad_left[i - 1].as_str();
                    let pr = pad_right[i - 1].as_str();
                    joined.push_str(pl);
                    joined.push(';');
                    joined.push_str(pr);
                }
                joined.push_str(tfm);
            }
            let source = format!(
                "<Project><PropertyGroup><TargetFrameworks>{joined}</TargetFrameworks></PropertyGroup></Project>"
            );
            let p = parse(&source);
            prop_assert_eq!(target_frameworks(&p), tfms);
        }

        /// Empty segments — leading, trailing, or interspersed — must
        /// drop out. This is the canonical "doubled semicolon"
        /// idiom MSBuild itself uses when conditionally appending to a
        /// TFM list (`$(MyOptionalTfm);$(TargetFrameworks)` when
        /// `MyOptionalTfm` is empty).
        #[test]
        fn empty_segments_are_filtered(
            tfms in proptest::collection::vec(tfm_strategy(), 1..=4),
            empties_before in 0usize..=3,
            empties_between in 0usize..=3,
            empties_after in 0usize..=3,
        ) {
            let mut joined = String::new();
            for _ in 0..empties_before { joined.push(';'); }
            for (i, tfm) in tfms.iter().enumerate() {
                if i > 0 {
                    joined.push(';');
                    for _ in 0..empties_between { joined.push(';'); }
                }
                joined.push_str(tfm);
            }
            for _ in 0..empties_after { joined.push(';'); }
            let source = format!(
                "<Project><PropertyGroup><TargetFrameworks>{joined}</TargetFrameworks></PropertyGroup></Project>"
            );
            let p = parse(&source);
            prop_assert_eq!(target_frameworks(&p), tfms);
        }
    }

    #[test]
    fn lowercase_property_name_is_recognised() {
        // MSBuild property names are case-insensitive, and our evaluator's
        // [`PropertyMap`] resolves substitution case-insensitively too. The
        // exported `ParsedProject::properties` preserves the project's
        // spelling, though — so a `<targetframeworks>` element lands in the
        // map under the lowercase key. A consumer doing exact `.get("TargetFrameworks")`
        // would miss it; mirror MSBuild's case-insensitivity at this layer
        // so the enumeration view matches what MSBuild would see.
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <targetframeworks>net8.0;net10.0</targetframeworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec!["net8.0".to_string(), "net10.0".to_string()],
        );
    }

    #[test]
    fn mixed_case_singular_is_recognised() {
        // Same rationale as the lowercase-plural case above, applied to the
        // singular fallback. `TARGETFRAMEWORK` and `TargetFramework` are the
        // same property to MSBuild.
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TARGETFRAMEWORK>net10.0</TARGETFRAMEWORK>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(target_frameworks(&p), vec!["net10.0".to_string()]);
    }

    #[test]
    fn self_reference_rewrites_in_place() {
        // The shape `FSharp.Compiler.Service.fsproj` uses: redefine
        // `<TargetFrameworks>` in terms of its existing value plus a new
        // entry. Our evaluator should treat the right-hand `$(TargetFrameworks)`
        // as the value at the point of evaluation, producing a concatenation.
        let p = parse(
            r#"<Project>
  <PropertyGroup>
    <TargetFrameworks>net8.0</TargetFrameworks>
    <TargetFrameworks>net10.0;$(TargetFrameworks)</TargetFrameworks>
  </PropertyGroup>
</Project>"#,
        );
        assert_eq!(
            target_frameworks(&p),
            vec!["net10.0".to_string(), "net8.0".to_string()],
        );
    }

    /// A fragment of a property body: its text as written in the project,
    /// and the text it decodes to.
    type Fragment = (&'static str, &'static str);

    /// The pieces a `<TargetFrameworks>` list is cut from, at each boundary
    /// of the split-decode-trim-filter rule: a bare framework; one padded with
    /// literal spaces; one padded with escaped space, tab and no-break space
    /// (U+00A0, whitespace to `str::trim` and not to `trim_ascii`), which
    /// survive the split and are trimmed only after decoding; an empty
    /// segment; and segments that are only literal or escaped whitespace, so
    /// empty once decoded and trimmed.
    const SEGMENTS: &[Fragment] = &[
        ("net8.0", "net8.0"),
        (" net10.0 ", " net10.0 "),
        ("%20net472%09%A0", " net472\t\u{a0}"),
        ("", ""),
        ("%20", " "),
        (" ", " "),
    ];

    /// The `<TargetFramework>` bodies, at each boundary of the singular
    /// fallback: a bare framework; one padded with escaped space, tab and
    /// no-break space; only escaped whitespace, and empty, both of which
    /// fall through to nothing; and a body holding a `;`, which the fallback
    /// does not split.
    const SINGULARS: &[Fragment] = &[
        ("net9.0", "net9.0"),
        ("%20net6.0%09%A0", " net6.0\t\u{a0}"),
        ("%20", " "),
        ("", ""),
        ("net5.0;net7.0", "net5.0;net7.0"),
    ];

    /// The spellings each property name is written in, taken in turn.
    const PLURAL_NAMES: &[&str] = &["TargetFrameworks", "targetframeworks", "TARGETFRAMEWORKS"];
    const SINGULAR_NAMES: &[&str] = &["TargetFramework", "TARGETFRAMEWORK", "targetFramework"];

    /// The module's rule, from the decoded bodies: the plural list split on
    /// `;`, each entry trimmed and the empty ones dropped, when any is left;
    /// otherwise the trimmed singular when it is not empty; otherwise
    /// nothing.
    fn reference(plural: Option<&[Fragment]>, singular: Option<Fragment>) -> Vec<String> {
        let plural: Vec<String> = plural
            .into_iter()
            .flatten()
            .map(|(_, decoded)| decoded.trim().to_string())
            .filter(|entry| !entry.is_empty())
            .collect();
        if !plural.is_empty() {
            return plural;
        }
        singular
            .map(|(_, decoded)| decoded.trim())
            .filter(|singular| !singular.is_empty())
            .map(|singular| vec![singular.to_string()])
            .unwrap_or_default()
    }

    /// Every plural declaration of no to three [`SEGMENTS`] (and none at
    /// all), with every [`SINGULARS`] body (and none), the plural written
    /// before the singular and after it, each name in a spelling taken in
    /// turn: [`target_frameworks`] answers as the [`reference`] does.
    #[test]
    fn every_declaration_of_the_boundary_grid_answers_as_the_reference() {
        let mut plurals: Vec<Option<Vec<Fragment>>> = vec![None, Some(Vec::new())];
        let mut frontier: Vec<Vec<Fragment>> = vec![Vec::new()];
        for _ in 0..3 {
            frontier = frontier
                .iter()
                .flat_map(|list| {
                    SEGMENTS.iter().map(move |segment| {
                        let mut list = list.clone();
                        list.push(*segment);
                        list
                    })
                })
                .collect();
            plurals.extend(frontier.iter().cloned().map(Some));
        }
        let singulars: Vec<Option<Fragment>> = std::iter::once(None)
            .chain(SINGULARS.iter().copied().map(Some))
            .collect();
        let mut case = 0;
        for plural in &plurals {
            for singular in &singulars {
                for plural_first in [true, false] {
                    let plural_name = PLURAL_NAMES[case % PLURAL_NAMES.len()];
                    let singular_name = SINGULAR_NAMES[case % SINGULAR_NAMES.len()];
                    case += 1;
                    let plural_element = plural.as_ref().map(|segments| {
                        let body: Vec<&str> = segments.iter().map(|(text, _)| *text).collect();
                        format!("<{plural_name}>{}</{plural_name}>", body.join(";"))
                    });
                    let singular_element = singular
                        .map(|(text, _)| format!("<{singular_name}>{text}</{singular_name}>"));
                    let elements: Vec<String> = if plural_first {
                        [plural_element, singular_element]
                    } else {
                        [singular_element, plural_element]
                    }
                    .into_iter()
                    .flatten()
                    .collect();
                    let source = format!(
                        "<Project><PropertyGroup>{}</PropertyGroup></Project>",
                        elements.concat()
                    );
                    assert_eq!(
                        target_frameworks(&parse(&source)),
                        reference(plural.as_deref(), *singular),
                        "{source}"
                    );
                }
            }
        }
    }

    /// The name match is ASCII-case-insensitive and no wider: a name whose
    /// `K` is the Kelvin sign (U+212A), which Unicode lowercases to `k`, is
    /// not `TargetFramework`. (MSBuild refuses the name, and the walk records
    /// that rejection, but the property table still holds the write.)
    #[test]
    fn a_name_equal_only_under_unicode_case_folding_is_not_recognised() {
        let p = parse(
            "<Project><PropertyGroup>\
             <TargetFramewor\u{212a}>net8.0</TargetFramewor\u{212a}>\
             </PropertyGroup></Project>",
        );
        assert_eq!(
            p.properties
                .get("TargetFramewor\u{212a}")
                .map(String::as_str),
            Some("net8.0"),
            "the write reaches the property table"
        );
        assert!(target_frameworks(&p).is_empty());
    }
}
