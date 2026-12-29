//! Generative differential: **certainty implies exactness** for the target
//! executor (stage A₁.3c of `docs/nuget-dgspec-boundary-plan.md`).
//!
//! The executor runs targets on the walk's end state and answers with the
//! targets that executed, in order, and the properties and items the run
//! leaves, or declines. This harness writes small projects over what decides
//! a run:
//! - the schedule: `DependsOnTargets` (literal, or read from a property),
//!   `BeforeTargets` and `AfterTargets`, cycles among them, and a target's
//!   `Condition` on properties earlier targets write;
//! - target bodies: `PropertyGroup`s and `ItemGroup` `Include`s with
//!   conditions and `$(…)` values, `Message`, and what the executor declines
//!   (another task, `Inputs`/`Outputs`);
//! - item elements batched over the metadata their condition reads;
//! - `RemoveDuplicates`, its `Inputs` and the `Output`s that gather it;
//! - an untrusted property (written under a condition the walk cannot decide).
//!
//! Every run the executor commits to must be MSBuild's (the oracle's
//! `runTargets` op): the same targets in the same order, the same properties,
//! the same items with the same metadata and, where the executor claims one,
//! the same escaped spelling. A build MSBuild fails must decline.

use crate::common;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use borzoi_msbuild::document::attribute;
use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::test_support::{ExecutionProbe, ExecutionRead, ReadProbe, parse_fsproj_reads};
use common::{Oracle, SplitMix64};

const TARGETS: [&str; 4] = ["T0", "T1", "T2", "T3"];
const PROPERTIES: [&str; 3] = ["A", "B", "C"];
/// Values a target writes.
/// Padding is significant; a backslash is one MSBuild's Unix path fixup may
/// respell in an item; a literal tab survives in MSBuild where XML attribute
/// normalisation would turn it into a space. `@` and `(I)` assemble an item
/// reference as `$(A)$(B)`, which MSBuild expands as such.
/// `@(I)` and `@(J)` read item lists (an `Include` copies them), and a
/// transform is an item expression the executor declines.
const VALUES: [&str; 21] = [
    "x",
    "y",
    "$(A)z",
    "$(B)",
    "",
    "$(Gated)",
    " x ",
    "a\\b",
    "x\ty",
    "@",
    "(I)",
    "$(A)$(B)",
    "@(I)",
    "@(J)",
    "@(I->'%(M)')",
    // Literal text in MSBuild, which does not expand `@(0)`; and a read of a
    // property no project can write.
    "@(0)",
    "$(-ItemList-J)",
    // A list run into text: with `J` holding a lone `%`, MSBuild reads `A`.
    "@(J)41",
    // Property functions: one the walk models, a static one, and one MSBuild
    // throws on.
    "$(A.ToUpper())",
    "$([System.String]::Concat('p', $(A)))",
    "$(A.Substring(9))",
];
const CONDITIONS: [&str; 17] = [
    "'$(A)' == 'x'",
    "'$(A)' != 'x'",
    "'$(B)' == ''",
    "'$(C)' == 'y'",
    "'$(Gated)' == 'g'",
    "'@(I)' == ''",
    "@(J) != ''",
    // Property functions, which the walk's expression evaluator decides.
    "'$(A.ToUpper())' == 'X'",
    "$(A.EndsWith('x'))",
    // An entity, and line breaks outside and inside a quoted string.
    "'$(A)' != '&lt;'",
    "'$(A)' == 'x'\n   and '$(B)' == ''",
    // False in MSBuild, which keeps the line break; true once an XML reader
    // normalises it to a space.
    "'x\ny' == 'x y'",
    // The same with its quotes spelt as entities.
    "&apos;x\ny&apos; == &apos;x y&apos;",
    // A property function's quoted argument breaking a line: with `A` as
    // " x ", false in MSBuild and true once normalised; and its quotes spelt
    // as entities.
    "$(A.Contains(`x\n`))",
    "$(A.Contains(&quot;x\n&quot;))",
    // MSBuild passes a function the item reference as text.
    "$([System.String]::IsNullOrEmpty('@(J)'))",
    "Exists('nowhere')",
];
/// A condition MSBuild accepts and this evaluator cannot decide, so that
/// `Gated` is untrusted.
const UNDECIDABLE: &str = "'É' == 'é'";

/// A value: mostly one of the first seven, which the executor runs, and now
/// and then any, many of which it declines.
fn value(rng: &mut SplitMix64) -> &'static str {
    if rng.below(5) == 0 {
        rng.pick(&VALUES)
    } else {
        rng.pick(&VALUES[..7])
    }
}

/// The structural `Label` attribute, now and then: it is not metadata.
fn label(rng: &mut SplitMix64) -> &'static str {
    if rng.below(8) == 0 {
        " Label=\"l\""
    } else {
        ""
    }
}

fn condition(rng: &mut SplitMix64) -> String {
    if rng.below(3) == 0 {
        // Mostly one of the first five, which the executor decides; now and
        // then any but the last; `Exists` (which it declines) rarely.
        let pick = if rng.below(20) == 0 {
            CONDITIONS.len() - 1
        } else if rng.below(3) == 0 {
            rng.below(CONDITIONS.len() - 1)
        } else {
            rng.below(5)
        };
        format!(" Condition=\"{}\"", CONDITIONS[pick])
    } else {
        String::new()
    }
}

/// Targets other than the `of`th: mostly on the `later` side of it, so that
/// most graphs are acyclic (a target depends on later ones, and hooks onto
/// earlier ones), and now and then any.
fn others(rng: &mut SplitMix64, of: usize, later: bool) -> Vec<&'static str> {
    let any = rng.below(10) == 0;
    TARGETS
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != of && (any || (*i > of) == later) && rng.below(2) == 0)
        .map(|(_, t)| *t)
        .collect()
}

fn project(rng: &mut SplitMix64) -> String {
    // `InitialTargets` run before any target the build asks for.
    let initial = if rng.below(25) == 0 {
        " InitialTargets=\"T3\""
    } else {
        ""
    };
    let mut out = format!("<Project{initial}>\n  <PropertyGroup>\n");
    // `A=@` and `B=(I)` assemble an item reference as `$(A)$(B)`; a padded
    // `A` tells a line break in a quoted argument from a space.
    out.push_str(&format!(
        "    <A>{}</A>\n",
        rng.pick(&["x", "y", "x", "y", "@", " x "])
    ));
    match rng.below(8) {
        0..=3 => out.push_str("    <B>b</B>\n"),
        4 => out.push_str("    <B>(I)</B>\n"),
        5 => out.push_str("    <B>(I->DoesNotExist())</B>\n"),
        _ => {}
    }
    if rng.below(3) == 0 {
        out.push_str(&format!(
            "    <Gated Condition=\"{UNDECIDABLE}\">g</Gated>\n"
        ));
    }
    out.push_str("    <Deps>T2;T3</Deps>\n    <Hook>T1</Hook>\n  </PropertyGroup>\n");
    if rng.below(2) == 0 {
        out.push_str("  <ItemGroup>\n    <I Include=\"e\" M=\"m\" />\n  </ItemGroup>\n");
    }
    // Another list, with metadata of its own, for a target to copy.
    if rng.below(2) == 0 {
        out.push_str("  <ItemGroup>\n    <J Include=\"j1;j2\" N=\"n\" />\n");
        // A padded identity, escaped so MSBuild keeps the padding.
        if rng.below(4) == 0 {
            out.push_str("    <J Include=\"%20j3%20\" />\n");
        }
        // A lone `%`, which beside other text can form a new escape.
        if rng.below(6) == 0 {
            out.push_str("    <J Include=\"%\" />\n");
        }
        out.push_str("  </ItemGroup>\n");
    }
    // A `UsingTask` may rebind a built-in task.
    if rng.below(15) == 0 {
        out.push_str(&format!(
            "  <UsingTask TaskName=\"{}\" AssemblyFile=\"missing.dll\" />\n",
            rng.pick(&["Message", "Outer+Message", "Microsoft.Build.Tasks.Message"])
        ));
    }
    // Defaults an item a target creates takes too.
    if rng.below(5) == 0 {
        out.push_str(
            "  <ItemDefinitionGroup>\n    <I><M>d</M><N>n</N></I>\n  </ItemDefinitionGroup>\n",
        );
    }
    for index in 0..TARGETS.len() {
        target(rng, index, &mut out);
    }
    // A later definition of a name replaces the earlier one, and stands
    // where it does.
    if rng.below(4) == 0 {
        let index = rng.below(TARGETS.len());
        target(rng, index, &mut out);
    }
    out.push_str("</Project>\n");
    out
}

fn target(rng: &mut SplitMix64, index: usize, out: &mut String) {
    let name = TARGETS[index];
    {
        let mut attributes = condition(rng);
        if rng.below(4) != 0 {
            let depends = if rng.below(6) == 0 {
                "$(Deps)".to_owned()
            } else {
                others(rng, index, true).join(";")
            };
            attributes.push_str(&format!(" DependsOnTargets=\"{depends}\""));
        }
        for hook in ["BeforeTargets", "AfterTargets"] {
            if rng.below(4) == 0 {
                // `$(Hook)` names T1, an earlier target only for T2 and T3.
                let named = if index > 1 && rng.below(8) == 0 {
                    vec!["$(Hook)"]
                } else {
                    others(rng, index, false)
                };
                if !named.is_empty() {
                    attributes.push_str(&format!(" {hook}=\"{}\"", named.join(";")));
                }
            }
        }
        if rng.below(40) == 0 {
            attributes.push_str(" Inputs=\"a\" Outputs=\"b\"");
        }
        // What a target returns: plain references, which the executor accepts,
        // and a transform or a property function that throws (failing the
        // build once the target has run), which it declines.
        // A condition MSBuild evaluates once the target has run.
        if rng.below(80) == 0 {
            attributes.push_str(" KeepDuplicateOutputs=\"bogus\"");
        }
        if rng.below(20) == 0 {
            attributes.push_str(&format!(
                " Returns=\"{}\"",
                rng.pick(&[
                    "@(I)",
                    "$(A);@(I)",
                    "@(I->'%(M)')",
                    "$([System.IO.File]::ReadAllText('nowhere'))",
                    // An item list run together with text fails the build.
                    "prefix@(I)",
                    "@(I)@(I)",
                    // With `A=@` and `B=(I->DoesNotExist())`, a transform that fails.
                    "$(A)$(B)",
                ])
            ));
        }
        out.push_str(&format!("  <Target Name=\"{name}\"{attributes}>\n"));
        for _ in 0..rng.below(3) {
            match rng.below(13) {
                0..=6 => {
                    out.push_str(&format!("    <PropertyGroup{}>\n", condition(rng)));
                    for _ in 0..1 + rng.below(2) {
                        let property = rng.pick(&PROPERTIES);
                        out.push_str(&format!(
                            "      <{property}{}{}>{}</{property}>\n",
                            condition(rng),
                            label(rng),
                            value(rng)
                        ));
                    }
                    out.push_str("    </PropertyGroup>\n");
                }
                7 | 8 => out.push_str(&format!(
                    "    <ItemGroup>\n      <I Include=\"{};k\" M=\"{}\"{}{} />\n    </ItemGroup>\n",
                    value(rng),
                    value(rng),
                    condition(rng),
                    label(rng)
                )),
                9 | 10 => out.push_str(&format!(
                    "    <Message Text=\"$(A)\" Importance=\"{}\" />\n",
                    rng.pick(&["low", "high", " Normal ", "invalid"])
                )),
                // Batching MSBuild cannot do fails the build whatever the condition.
                12 => out.push_str("    <Error Condition=\"false\" Text=\"%(M)\" />\n"),
                // A task the executor does not run, behind a condition that is
                // false (it does not run in MSBuild either) or true.
                _ => out.push_str(&format!(
                    "    <Error Condition=\"{}\" Text=\"no\" />\n",
                    rng.pick(&["false", "'$(A)' == 'nope'", "true"])
                )),
            }
        }
        out.push_str("  </Target>\n");
    }
}

/// Whether a target in `xml` can bring itself up again through the targets it
/// runs before or after, or a literal `DependsOnTargets`, the last definition
/// of each name counting. MSBuild does not
/// finish such a build (two targets `AfterTargets` each other hang it), so the
/// oracle is not asked; the executor must decline.
fn triggers_cycle(xml: &str) -> bool {
    let document = borzoi_msbuild::document::parse(xml).unwrap();
    // The last definition of each name counts.
    let mut last: BTreeMap<String, roxmltree::Node<'_, '_>> = BTreeMap::new();
    for target in document
        .descendants()
        .filter(|n| borzoi_msbuild::document::element_name(n) == "Target")
    {
        last.insert(attribute(target, "Name").unwrap().into_owned(), target);
    }
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for target in last.into_values() {
        let name = attribute(target, "Name").unwrap().into_owned();
        let list = |which: &str| -> Vec<String> {
            attribute(target, which)
                // Hooks expand against the evaluation; a dependency read from a
                // property is decided when it comes up, and a cycle through it
                // fails the build rather than hanging it.
                .map(|raw| raw.replace("$(Hook)", "T1"))
                .filter(|raw| !raw.contains('$'))
                .map(|raw| {
                    raw.split(';')
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        edges
            .entry(name.clone())
            .or_default()
            .extend(list("DependsOnTargets"));
        for before in list("BeforeTargets") {
            edges.entry(before).or_default().push(name.clone());
        }
        for after in list("AfterTargets") {
            edges.entry(after).or_default().push(name.clone());
        }
    }
    fn reaches(
        from: &str,
        to: &str,
        edges: &BTreeMap<String, Vec<String>>,
        seen: &mut Vec<String>,
    ) -> bool {
        edges.get(from).into_iter().flatten().any(|next| {
            next == to
                || (!seen.contains(next) && {
                    seen.push(next.clone());
                    reaches(next, to, edges, seen)
                })
        })
    }
    TARGETS
        .iter()
        .any(|t| reaches(t, t, &edges, &mut Vec::new()))
}

#[derive(Debug, Default)]
struct Tally {
    cases: usize,
    rejected: usize,
    cycles: usize,
    failed: usize,
    committed: usize,
    committed_with_targets: usize,
}

fn properties_match(ours: &BTreeMap<String, Option<String>>, theirs: &serde_json::Value) -> bool {
    let Some(properties) = theirs.as_object() else {
        return false;
    };
    let requested = BTreeSet::from(PROPERTIES);
    // An unset property has an entry on both sides. None serializes to
    // MSBuild's null and a present empty string stays a string.
    ours.keys().map(String::as_str).collect::<BTreeSet<_>>() == requested
        && properties
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == requested
        && serde_json::json!(ours) == *theirs
}

#[test]
fn property_comparison_requires_every_read_including_empty_and_unset() {
    let expected = BTreeMap::from([
        ("A".to_owned(), Some("ran".to_owned())),
        ("B".to_owned(), Some(String::new())),
        ("C".to_owned(), None),
    ]);
    let oracle = serde_json::json!({"A": "ran", "B": "", "C": null});
    assert!(properties_match(&expected, &oracle));
    assert!(!properties_match(&BTreeMap::new(), &oracle));
    let mut extra = expected.clone();
    extra.insert("D".to_owned(), None);
    assert!(!properties_match(&extra, &serde_json::json!(extra)));
    for name in PROPERTIES {
        let mut changed = expected.clone();
        changed.remove(name);
        assert!(!properties_match(&changed, &serde_json::json!(changed)));
        assert!(
            !properties_match(&changed, &oracle),
            "executor omitted {name}"
        );
        assert!(
            !properties_match(&expected, &serde_json::json!(changed)),
            "oracle omitted {name}"
        );
        for other in expected.values().filter(|v| **v != expected[name]) {
            changed.insert(name.to_owned(), other.clone());
            assert!(
                !properties_match(&changed, &oracle),
                "executor returned {other:?} for {name}"
            );
            assert!(
                !properties_match(&expected, &serde_json::json!(changed)),
                "oracle returned {other:?} for {name}"
            );
        }
    }
}

fn check(oracle: &mut Oracle, xml: &str, tally: &mut Tally) {
    tally.cases += 1;
    let dir = tempfile::tempdir().unwrap();
    let path = host_fs::canonicalize(dir.path()).unwrap().join("p.proj");
    std::fs::write(&path, xml).unwrap();
    let probe = ReadProbe {
        execute: Some(ExecutionProbe {
            targets: vec!["T0".to_owned()],
            properties: PROPERTIES.iter().map(|p| (*p).to_owned()).collect(),
            item_types: vec!["I".to_owned()],
        }),
        ..ReadProbe::default()
    };
    let (_, reads) = parse_fsproj_reads(
        &borzoi_msbuild::ProjectFile::buffer(&path, xml)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &common::oracle_environment(),
        None,
        None,
        None,
        &probe,
    )
    .unwrap();
    if triggers_cycle(xml) {
        tally.cycles += 1;
        assert!(
            matches!(reads.execution, Some(ExecutionRead::Declined(_))),
            "we ran a target graph MSBuild never finishes, in\n{xml}"
        );
        return;
    }
    let Some(theirs) = oracle.run_targets(&path, &["T0"], &PROPERTIES, &["I"]) else {
        tally.rejected += 1;
        return;
    };
    let succeeded = theirs["succeeded"].as_bool() == Some(true);
    tally.failed += usize::from(!succeeded);
    let ExecutionRead::Ran {
        targets,
        properties,
        items,
    } = reads.execution.unwrap()
    else {
        return;
    };
    assert!(
        succeeded,
        "we ran a build MSBuild fails ({}), in\n{xml}",
        theirs["errors"]
    );
    tally.committed += 1;
    tally.committed_with_targets += usize::from(targets.len() > 1);
    let msbuild_targets: Vec<&str> = theirs["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert_eq!(targets, msbuild_targets, "targets run, in\n{xml}");
    assert!(
        properties_match(&properties, &theirs["properties"]),
        "requested {PROPERTIES:?}, executor {properties:?}, MSBuild {}, in\n{xml}",
        theirs["properties"]
    );
    let ours: Vec<(String, BTreeMap<String, String>)> = items["I"]
        .iter()
        .map(|item| (item.identity.clone(), item.metadata.clone()))
        .collect();
    let msbuild: Vec<(String, BTreeMap<String, String>)> = theirs["items"]["I"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["identity"].as_str().unwrap().to_owned(),
                item["metadata"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.to_ascii_lowercase(), v.as_str().unwrap().to_owned()))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(ours, msbuild, "items of I, in\n{xml}");
    // A spelling the executor claims is the one MSBuild holds: it is what a
    // later list expansion, `Output` or batch reads.
    let spellings = theirs["items"]["I"].as_array().unwrap();
    for (item, theirs) in items["I"].iter().zip(spellings) {
        if let Some(spelled) = &item.escaped_identity {
            assert_eq!(
                Some(spelled.as_str()),
                theirs["escaped"].as_str(),
                "the escaped spelling of {}, in\n{xml}",
                item.identity
            );
        }
    }
}

fn sweep(seed: u64, cases: usize) -> Tally {
    let mut rng = SplitMix64(seed);
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for _ in 0..cases {
        let xml = project(&mut rng);
        check(&mut oracle, &xml, &mut tally);
    }
    tally
}

#[test]
fn committed_runs_match_msbuild() {
    sweep(0x3c5e_a1e0, 300);
}

/// A sweep in which every run declined would pass while testing nothing.
#[test]
fn many_runs_are_committed() {
    let tally = sweep(0x0e7e_c0de, 200);
    assert!(
        tally.rejected * 10 < tally.cases,
        "MSBuild rejected {} of {} generated projects",
        tally.rejected,
        tally.cases
    );
    assert!(
        tally.committed * 4 > tally.cases,
        "only {} of {} runs were committed",
        tally.committed,
        tally.cases
    );
    assert!(
        tally.committed_with_targets * 8 > tally.cases,
        "only {} of {} committed runs executed more than one target",
        tally.committed_with_targets,
        tally.cases
    );
}

#[test]
#[ignore = "a fresh-seed soak; BORZOI_MSBUILD_SOAK_SEED / BORZOI_MSBUILD_SOAK_CASES"]
fn soak() {
    let (seed, cases) = common::soak_parameters("fsproj_target_execution_generative_diff", 5000);
    sweep(seed, cases);
}

/// An empty request runs the project's default targets, which the executor
/// does not model.
#[test]
fn an_empty_request_declines() {
    let dir = tempfile::tempdir().unwrap();
    let path = host_fs::canonicalize(dir.path()).unwrap().join("p.proj");
    let xml =
        "<Project><Target Name=\"T0\"><PropertyGroup><A>x</A></PropertyGroup></Target></Project>";
    std::fs::write(&path, xml).unwrap();
    let probe = ReadProbe {
        execute: Some(ExecutionProbe::default()),
        ..ReadProbe::default()
    };
    let (_, reads) = parse_fsproj_reads(
        &borzoi_msbuild::ProjectFile::buffer(&path, xml)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &common::oracle_environment(),
        None,
        None,
        None,
        &probe,
    )
    .unwrap();
    assert!(matches!(reads.execution, Some(ExecutionRead::Declined(_))));
}

/// The `Returns` shapes on which MSBuild fails the build once the target has
/// run, each needing more than one rare draw of the generator: a bogus
/// `KeepDuplicateOutputs` beside `Returns`, a transform properties assemble
/// (including from what the target itself writes), and item lists run
/// together with text. Each run must be declined or be MSBuild's.
#[test]
fn returns_that_fail_the_build_decline() {
    const CASES: [&str; 5] = [
        r#"<Project><Target Name="T0" Returns="x" KeepDuplicateOutputs="bogus" /></Project>"#,
        r#"<Project><PropertyGroup><A>@</A><B>(I->DoesNotExist())</B></PropertyGroup>
           <ItemGroup><I Include="e" /></ItemGroup>
           <Target Name="T0" Returns="$(A)$(B)" /></Project>"#,
        r#"<Project><ItemGroup><I Include="e" /></ItemGroup>
           <Target Name="T0" Returns="$(A)$(B)">
             <PropertyGroup><A>@</A><B>(I->DoesNotExist())</B></PropertyGroup>
           </Target></Project>"#,
        r#"<Project><ItemGroup><I Include="e" /></ItemGroup>
           <Target Name="T0" Returns="prefix@(I)" /></Project>"#,
        r#"<Project><ItemGroup><I Include="e" /></ItemGroup>
           <Target Name="T0" Returns="@(I)@(I)" /></Project>"#,
    ];
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for xml in CASES {
        check(&mut oracle, xml, &mut tally);
    }
    assert_eq!(tally.failed, CASES.len(), "every case fails in MSBuild");
}

/// Item references whose effect the generator rarely shows: a copy takes its
/// type's item-definition defaults beneath the metadata it carries, and a
/// condition reads a list as MSBuild does. Each must run, as MSBuild runs it.
#[test]
fn item_references_keep_definitions_and_escapes() {
    const CASES: [&str; 2] = [
        r#"<Project>
             <ItemDefinitionGroup><I><M>d</M></I></ItemDefinitionGroup>
             <ItemGroup><J Include="j1;j2" N="n" /></ItemGroup>
             <Target Name="T0"><ItemGroup><I Include="@(J)" /></ItemGroup></Target>
           </Project>"#,
        r#"<Project>
             <ItemGroup><J Include="x%3By;z" /></ItemGroup>
             <Target Name="T0" Condition="'@(J)' != ''">
               <PropertyGroup><C>ran</C></PropertyGroup>
             </Target>
           </Project>"#,
    ];
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for xml in CASES {
        check(&mut oracle, xml, &mut tally);
    }
    assert_eq!(tally.committed, CASES.len(), "every case runs");
}

/// Identities whose escaped spelling decoding loses, read through a
/// property: MSBuild keeps padding escaped (`%20j%20`), and a lone `%` run into
/// `41` forms the escape for `A`. A value reads each item's spelling as the
/// table keeps it, so every run but the condition's commits, and must be
/// MSBuild's; the condition, which runs the list into a `%`, may decline.
#[test]
fn identities_decoding_loses_the_spelling_of() {
    const CASES: [&str; 6] = [
        r#"<Project>
             <ItemGroup><J Include="%34%31" /></ItemGroup>
             <Target Name="T0"><PropertyGroup><B>@(J)</B><C>%$(B)</C></PropertyGroup></Target>
           </Project>"#,
        r#"<Project>
             <ItemGroup><J Include="%34%31" /></ItemGroup>
             <Target Name="T0"><PropertyGroup><C>%@(J)</C></PropertyGroup></Target>
           </Project>"#,
        r#"<Project>
             <ItemGroup><J Include="%34%31" /></ItemGroup>
             <Target Name="T0" Condition="'%@(J)' == 'A'">
               <PropertyGroup><C>ran</C></PropertyGroup>
             </Target>
           </Project>"#,
        r#"<Project>
             <ItemGroup><J Include="x%3By;z" /></ItemGroup>
             <Target Name="T0">
               <PropertyGroup><C>@(J)</C></PropertyGroup>
               <ItemGroup><I Include="$(C)" /></ItemGroup>
             </Target>
           </Project>"#,
        r#"<Project>
         <ItemGroup><J Include="%20j%20" /></ItemGroup>
         <Target Name="T0">
           <PropertyGroup><C>@(J)</C></PropertyGroup>
           <ItemGroup><I Include="$(C)" /></ItemGroup>
         </Target>
       </Project>"#,
        r#"<Project>
             <ItemGroup><J Include="%" /></ItemGroup>
             <Target Name="T0">
               <PropertyGroup><C>@(J)41</C></PropertyGroup>
               <ItemGroup><I Include="$(C)" /></ItemGroup>
             </Target>
           </Project>"#,
    ];
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for xml in CASES {
        check(&mut oracle, xml, &mut tally);
    }
    assert_eq!(tally.committed, CASES.len() - 1, "{tally:?}");
}

/// Expressions the XML reader and MSBuild read apart: a line break inside
/// any of MSBuild's quotes (`'`, `"`, `` ` ``), nested ones too, which XML
/// attribute normalisation turns into a space, in a condition and in a
/// target list; a quote spelt as an entity; and an item list inside a
/// property function's quoted argument, past parentheses the quote holds.
/// Each run may decline; if it runs, it must be MSBuild's.
#[test]
fn quoted_expressions_read_as_msbuild_reads_them() {
    const CASES: [&str; 7] = [
        "<Project>
           <PropertyGroup><A>x y</A></PropertyGroup>
           <Target Name=\"T0\"
                   Condition=\"$([System.String]::IsNullOrEmpty('$(A.TrimStart('x\ny'))'))\">
             <PropertyGroup><C>ran</C></PropertyGroup>
           </Target>
         </Project>",
        "<Project>
           <PropertyGroup><A>x y</A></PropertyGroup>
           <Target Name=\"T0\" Condition=\"$(A.Split(`\n`).Length) == 2\">
             <PropertyGroup><C>ran</C></PropertyGroup>
           </Target>
         </Project>",
        "<Project>
           <PropertyGroup><A>x y</A></PropertyGroup>
           <Target Name=\"T0\" DependsOnTargets=\"T$(A.Split('\n').Length)\" />
           <Target Name=\"T1\"><PropertyGroup><C>one</C></PropertyGroup></Target>
           <Target Name=\"T2\"><PropertyGroup><C>two</C></PropertyGroup></Target>
         </Project>",
        "<Project>
           <PropertyGroup><A>x y z</A></PropertyGroup>
           <Target Name=\"T0\" DependsOnTargets=\"T1\" />
           <Target Name=\"T1\"><PropertyGroup><C>one</C></PropertyGroup></Target>
           <Target Name=\"T2\" AfterTargets='T$(A.Split(\"\t\").Length)'>
             <PropertyGroup><C>two</C></PropertyGroup>
           </Target>
         </Project>",
        "<Project>
           <PropertyGroup><A>x y</A></PropertyGroup>
           <Target Name=\"T0\" Condition=\"$(A.Split(&quot;\n&quot;).Length) == 2\">
             <PropertyGroup><C>ran</C></PropertyGroup>
           </Target>
         </Project>",
        "<Project>
           <PropertyGroup><A>x y</A></PropertyGroup>
           <Target Name=\"T0\" Condition=\"$(A.Split(&apos;\n&apos;).Length) == 2\">
             <PropertyGroup><C>ran</C></PropertyGroup>
           </Target>
         </Project>",
        "<Project>
           <PropertyGroup><A>)) j </A></PropertyGroup>
           <ItemGroup><J Include=\"j\" /></ItemGroup>
           <Target Name=\"T0\" Condition=\"'$(A.Contains(`)) @(J) `))' == 'true'\">
             <PropertyGroup><C>ran</C></PropertyGroup>
           </Target>
         </Project>",
    ];
    let mut oracle = Oracle::spawn();
    for xml in CASES {
        check(&mut oracle, xml, &mut Tally::default());
    }
}

/// Element content roxmltree reads apart from MSBuild (#787): a carriage
/// return, which MSBuild keeps where roxmltree folds it, as itself, split by
/// a comment, spelt as a reference and beside an entity, in a property body
/// and in a metadatum's, each read back by a later write and a condition. The
/// executor reads each as MSBuild does, so every run commits, and must be
/// MSBuild's.
#[test]
fn element_content_is_read_with_its_line_ends() {
    const BODIES: [&str; 6] = [
        "a\r\nb",
        "a\rb",
        "\r\n  x\r\n",
        "a\r<!-- c -->\nb",
        "a&#13;&#10;b&amp;",
        "a&lt;b\r",
    ];
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for body in BODIES {
        let xml = format!(
            "<Project>
               <Target Name=\"T0\">
                 <PropertyGroup><A>{body}</A><B>[$(A)]</B></PropertyGroup>
                 <PropertyGroup Condition=\"'$(A)' == 'a&#13;&#10;b'\"><C>crlf</C></PropertyGroup>
                 <ItemGroup><I Include=\"i\"><M>{body}</M></I></ItemGroup>
               </Target>
             </Project>"
        );
        check(&mut oracle, &xml, &mut tally);
    }
    assert_eq!(tally.committed, BODIES.len(), "{tally:?}");
}

/// Spellings an item of `J` may take in a generated list: plain, escapes of
/// characters MSBuild needs no escape for (decoding loses them: `%34%31` is
/// `41`), an escaped `%` and `;`, padding kept escaped, a lone `%` (which
/// beside other text may form an escape), and an escaped `@`.
const LIST_IDENTITIES: [&str; 10] = [
    "j1", "j2", "%34%31", "%25", "%2541", "a%3Bb", "%20j%20", "%", "%40", "x%2Ey",
];

/// An identity holding a backslash, which a list read into a value meets
/// MSBuild's Unix path adjustment with; drawn now and then, as the walk
/// declines every run it reaches.
const BACKSLASH_IDENTITY: &str = "j\\k";

/// Values a target writes that read `J` beside text: escapes it may complete
/// (`%@(J)` with `J` spelt `%34%31` reads `%41`), text on either side, two
/// lists, a list beside another, and a property that holds a list (`%$(B)`).
const LIST_VALUES: [&str; 14] = [
    "@(J)",
    "%@(J)",
    "@(J)%",
    "@(J)41",
    "x@(J)y",
    "@(J)@(J)",
    "@(J);@(I)",
    " @(J) ",
    "%$(B)",
    "$(B)41",
    "[$(B)]",
    "$(B);@(J)",
    "@(J)$(B)",
    "%25@(J)",
];

/// Values with a backslash beside a list, which MSBuild's Unix path
/// adjustment meets only once the list is expanded: drawn now and then, as
/// the walk declines every run they reach.
const BACKSLASH_LIST_VALUES: [&str; 4] = ["@(J)\\", "\\@(J)", "..\\@(J)", "$(B)\\@(J)"];

/// A project whose target writes properties from [`LIST_VALUES`] and includes
/// what they hold, so a list's spelling reaches a property, a later read, and
/// an item.
fn list_project(rng: &mut SplitMix64) -> String {
    let mut out = String::from("<Project>\n  <ItemGroup>\n");
    for _ in 0..1 + rng.below(3) {
        let identity = if rng.below(10) == 0 {
            BACKSLASH_IDENTITY
        } else {
            rng.pick(&LIST_IDENTITIES)
        };
        out.push_str(&format!("    <J Include=\"{identity}\" />\n"));
    }
    if rng.below(2) == 0 {
        out.push_str("    <I Include=\"e\" />\n");
    }
    out.push_str("  </ItemGroup>\n  <Target Name=\"T0\">\n    <PropertyGroup>\n");
    for property in PROPERTIES {
        if rng.below(4) != 0 {
            let value = if rng.below(10) == 0 {
                rng.pick(&BACKSLASH_LIST_VALUES)
            } else {
                rng.pick(&LIST_VALUES)
            };
            out.push_str(&format!("      <{property}>{value}</{property}>\n"));
        }
    }
    out.push_str("    </PropertyGroup>\n");
    if rng.below(2) == 0 {
        let include = rng.pick(&["$(A)", "$(C)", "$(B);$(C)", "@(J)"]);
        out.push_str(&format!(
            "    <ItemGroup>\n      <I Include=\"{include}\" />\n    </ItemGroup>\n"
        ));
    }
    out.push_str("  </Target>\n</Project>\n");
    out
}

fn list_sweep(seed: u64, cases: usize) -> Tally {
    let mut rng = SplitMix64(seed);
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for _ in 0..cases {
        let xml = list_project(&mut rng);
        check(&mut oracle, &xml, &mut tally);
    }
    eprintln!(
        "item lists in values: {} cases, {} committed, {} rejected, {} failed",
        tally.cases, tally.committed, tally.rejected, tally.failed
    );
    tally
}

/// Item lists read into values from escape-bearing spellings, beside text,
/// `%` and properties holding lists, and included again: every committed run
/// must be MSBuild's, and most must commit.
#[test]
fn item_lists_in_values_match_msbuild() {
    let tally = list_sweep(0x1157_5e11, 300);
    assert!(
        tally.committed * 2 > tally.cases,
        "only {} of {} runs were committed",
        tally.committed,
        tally.cases
    );
}

#[test]
#[ignore = "a fresh-seed soak; BORZOI_MSBUILD_SOAK_SEED / BORZOI_MSBUILD_SOAK_CASES"]
fn item_lists_in_values_soak() {
    let (seed, cases) = common::soak_parameters("item_lists_in_values", 3000);
    list_sweep(seed, cases);
}

/// Identities an item list `J` may hold for batching: extensions of either
/// case, none, a trailing dot, a dotfile, a dot in a directory, two dots; a
/// `.` spelt escaped, which decodes to `a.x` but which MSBuild derives no
/// extension from, nor buckets with `a.x`; and identities substitution cannot
/// spell (an escaped `;`, a space, an escaped letter).
const BATCH_IDENTITIES: [&str; 15] = [
    "a.x", "b.y", "c.x", "C.X", "d/e.x", "noext", "dot.", ".rc", "m.n.x", "p.Y", "d.x/f", "a%2Ex",
    "q%3Bx", "s%20p.x", "%61.x",
];
/// Conditions an element batched over `J` may carry: each identity modifier,
/// case-folded comparisons and names, two references in one string, and
/// shapes the executor declines (unqualified, an unmodelled modifier,
/// unquoted, another type).
const BATCH_CONDITIONS: [&str; 12] = [
    "'%(J.Extension)' != '.y'",
    "'%(J.Extension)' == '.X'",
    "'%(J.Filename)' != 'c'",
    "'%(J.Identity)' != 'a.x'",
    "'%(J.Extension)' != '.metaproj' AND '%(J.Extension)' != ''",
    "'%(J.Extension)%(J.Filename)' != '.xa'",
    "'%(j.extension)' == '.x' or '%(J.Filename)' == 'noext'",
    "'%(J.Extension)' != '' and '$(A)' == 'x'",
    "'%(Extension)' != '.y'",
    "'%(J.FullPath)' != ''",
    "%(J.Extension) != ''",
    "'%(K.Extension)' == ''",
];

fn batching_project(rng: &mut SplitMix64) -> String {
    let mut out = String::from("<Project>\n  <PropertyGroup><A>x</A></PropertyGroup>\n");
    if rng.below(4) == 0 {
        out.push_str("  <ItemDefinitionGroup><I><M>d</M></I></ItemDefinitionGroup>\n");
    }
    let mut identities: Vec<&str> = (0..1 + rng.below(5))
        .map(|_| {
            if rng.below(6) == 0 {
                *rng.pick(&BATCH_IDENTITIES)
            } else {
                *rng.pick(&BATCH_IDENTITIES[..11])
            }
        })
        .collect();
    // Now and then the escaped `.`, beside whatever else the list holds.
    if rng.below(6) == 0 {
        let at = rng.below(identities.len() + 1);
        identities.insert(at, "a%2Ex");
    }
    let metadata = if rng.below(3) == 0 { " N=\"n\"" } else { "" };
    out.push_str(&format!(
        "  <ItemGroup><J Include=\"{}\"{metadata} /></ItemGroup>\n",
        identities.join(";")
    ));
    if rng.below(8) == 0 {
        out.push_str("  <ItemGroup><I Include=\"pre\" /></ItemGroup>\n");
    }
    out.push_str("  <Target Name=\"T0\">\n    <ItemGroup>\n");
    for _ in 0..1 + usize::from(rng.below(6) == 0) {
        let condition = if rng.below(5) == 0 {
            *rng.pick(&BATCH_CONDITIONS)
        } else {
            *rng.pick(&BATCH_CONDITIONS[..8])
        };
        let include = match rng.below(12) {
            0 => "@(J);z",
            1 => "@(K)",
            _ => "@(J)",
        };
        let own = if rng.below(4) == 0 { " M=\"own\"" } else { "" };
        // A metadata child, which MSBuild decides per bucket: plain, reading
        // the bucket's list, or reading metadata (which batches even where
        // its condition skips it).
        let child = match rng.below(16) {
            0 => "<M>plain</M>",
            1 => "<M Condition=\"'@(J)' == 'a.x'\">one</M>",
            2 => "<M Condition=\"false\">%(J.Filename)</M>",
            3 => "<M>%(J.Extension)</M>",
            _ => "",
        };
        if child.is_empty() {
            out.push_str(&format!(
                "      <I Include=\"{include}\" Condition=\"{condition}\"{own} />\n"
            ));
        } else {
            out.push_str(&format!(
                "      <I Include=\"{include}\" Condition=\"{condition}\"{own}>{child}</I>\n"
            ));
        }
    }
    out.push_str("    </ItemGroup>\n  </Target>\n</Project>\n");
    out
}

fn batching_sweep(seed: u64, cases: usize) -> Tally {
    let mut rng = SplitMix64(seed);
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for _ in 0..cases {
        check(&mut oracle, &batching_project(&mut rng), &mut tally);
    }
    tally
}

/// An item element whose condition reads `%(J.…)` batches over `J`: its
/// buckets, in first-appearance order, each decided with their own values,
/// copy their items. Every committed run must be MSBuild's. Over half the
/// draws are shapes the executor declines by design (unmodelled references,
/// other includes, a second element of `I`, identities substitution cannot
/// spell or whose spelling is not the identity, metadata reading the list),
/// so the floor, which catches a collapse to declining everything, is three
/// tenths (76 of 200 at this seed).
#[test]
fn batched_item_groups_match_msbuild() {
    let tally = batching_sweep(0xba7c_4ed1, 200);
    eprintln!(
        "batching: {} cases, {} committed, {} rejected, {} failed",
        tally.cases, tally.committed, tally.rejected, tally.failed
    );
    assert!(
        tally.committed * 10 > tally.cases * 3,
        "only {} of {} batched runs committed",
        tally.committed,
        tally.cases
    );
}

#[test]
#[ignore = "a fresh-seed soak; BORZOI_MSBUILD_SOAK_SEED / BORZOI_MSBUILD_SOAK_CASES"]
fn batching_soak() {
    let (seed, cases) = common::soak_parameters("fsproj_target_execution_batching", 3000);
    batching_sweep(seed, cases);
}

/// Identities the input list `J` may hold for `RemoveDuplicates`: repeats in
/// either case, an escaped letter that decodes to another entry, escaped
/// spellings substitution cannot reproduce, and non-ASCII letters in either
/// case, whose folding the executor leaves to .NET.
const DEDUP_IDENTITIES: [&str; 13] = [
    "a.x", "A.X", "b.y", "a.X", "c", "C", "d/e.x", "%61.x", "%2541", "s%20p", "q%3Bx", "\u{e9}",
    "\u{c9}",
];
/// The task's `Inputs`: the list, repeated, beside literals (one repeating an
/// identity of `J`, padded, one spelt escaped), a property, nothing, an empty
/// list, and shapes the executor declines (a transform, a wildcard).
const DEDUP_INPUTS: [&str; 10] = [
    "@(J)",
    "@(J);@(J)",
    "@(J);a.x;B.Y",
    " c ; @(J) ;C",
    "$(A);@(J);X",
    "@(J);%61.X",
    "@(Missing)",
    "",
    "@(J->'%(Filename)')",
    "@(J);*.x",
];
/// The task's `Output`s: each parameter into an item type and a property,
/// the parameter named in another case, under a condition (one reading what
/// an earlier output wrote), and outputs MSBuild rejects (a parameter that
/// is no output, none, both destinations).
const DEDUP_OUTPUTS: [&str; 11] = [
    "<Output TaskParameter=\"Filtered\" ItemName=\"I\" />",
    "<Output TaskParameter=\"filtered\" ItemName=\"I\" />",
    "<Output TaskParameter=\"Filtered\" PropertyName=\"B\" />",
    "<Output TaskParameter=\"HadAnyDuplicates\" PropertyName=\"C\" />",
    "<Output TaskParameter=\"HadAnyDuplicates\" ItemName=\"I\" />",
    "<Output TaskParameter=\"Filtered\" ItemName=\"I\" Condition=\"'$(A)' == 'x'\" />",
    "<Output TaskParameter=\"Filtered\" ItemName=\"I\" Condition=\"'$(B)' != ''\" />",
    "<Output TaskParameter=\"Filtered\" PropertyName=\"A\" Condition=\"'$(C)' == 'True'\" />",
    "<Output TaskParameter=\"Inputs\" ItemName=\"I\" />",
    "<Output ItemName=\"I\" />",
    "<Output TaskParameter=\"Filtered\" ItemName=\"I\" PropertyName=\"B\" />",
];

fn dedup_project(rng: &mut SplitMix64) -> String {
    let mut out = String::from("<Project>\n  <PropertyGroup><A>x</A></PropertyGroup>\n");
    let mut definitions = String::new();
    if rng.below(4) == 0 {
        definitions.push_str("<I><M>d</M></I>");
    }
    if rng.below(4) == 0 {
        definitions.push_str("<J><M>j</M><N>j</N></J>");
    }
    if !definitions.is_empty() {
        out.push_str(&format!(
            "  <ItemDefinitionGroup>{definitions}</ItemDefinitionGroup>\n"
        ));
    }
    if rng.below(10) != 0 {
        let identities: Vec<&str> = (0..1 + rng.below(5))
            .map(|_| {
                if rng.below(6) == 0 {
                    *rng.pick(&DEDUP_IDENTITIES)
                } else {
                    *rng.pick(&DEDUP_IDENTITIES[..10])
                }
            })
            .collect();
        let metadata = if rng.below(3) == 0 { " N=\"n\"" } else { "" };
        out.push_str(&format!(
            "  <ItemGroup><J Include=\"{}\"{metadata} /></ItemGroup>\n",
            identities.join(";")
        ));
    }
    if rng.below(8) == 0 {
        out.push_str("  <ItemGroup><I Include=\"pre\" /></ItemGroup>\n");
    }
    out.push_str("  <Target Name=\"T0\">\n");
    let inputs = if rng.below(5) == 0 {
        *rng.pick(&DEDUP_INPUTS)
    } else {
        *rng.pick(&DEDUP_INPUTS[..6])
    };
    let inputs = if inputs.is_empty() && rng.below(2) == 0 {
        String::new()
    } else {
        format!(" Inputs=\"{inputs}\"")
    };
    let condition = match rng.below(8) {
        0 => " Condition=\"false\"",
        1 => " Condition=\"'$(A)' == 'x'\"",
        _ => "",
    };
    out.push_str(&format!("    <RemoveDuplicates{inputs}{condition}>\n"));
    for _ in 0..1 + rng.below(3) {
        let output = if rng.below(6) == 0 {
            *rng.pick(&DEDUP_OUTPUTS)
        } else {
            *rng.pick(&DEDUP_OUTPUTS[..8])
        };
        out.push_str(&format!("      {output}\n"));
    }
    out.push_str("    </RemoveDuplicates>\n");
    // What the outputs wrote, read by what follows.
    if rng.below(3) == 0 {
        out.push_str(
            "    <PropertyGroup><A Condition=\"'$(C)' == 'True' or '@(I)' == 'a.x'\">read</A></PropertyGroup>\n",
        );
    }
    out.push_str("  </Target>\n</Project>\n");
    out
}

fn dedup_sweep(seed: u64, cases: usize) -> Tally {
    let mut rng = SplitMix64(seed);
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for _ in 0..cases {
        check(&mut oracle, &dedup_project(&mut rng), &mut tally);
    }
    tally
}

/// `RemoveDuplicates` keeps each identity the first time it appears,
/// compared ignoring case, and its `Output`s gather what it returns into item
/// types and properties. Every committed run must be MSBuild's, escaped
/// spellings included. A quarter of the draws are shapes it declines (an
/// input expression it does not model, an output MSBuild rejects, letters
/// beyond ASCII), so the floor, which catches a collapse to declining
/// everything, is half (155 of 200 at this seed).
#[test]
fn remove_duplicates_matches_msbuild() {
    let tally = dedup_sweep(0xdedf_0001, 200);
    eprintln!(
        "dedup: {} cases, {} committed, {} rejected, {} failed",
        tally.cases, tally.committed, tally.rejected, tally.failed
    );
    assert!(
        tally.committed * 2 > tally.cases,
        "only {} of {} RemoveDuplicates runs committed",
        tally.committed,
        tally.cases
    );
}

#[test]
#[ignore = "a fresh-seed soak; BORZOI_MSBUILD_SOAK_SEED / BORZOI_MSBUILD_SOAK_CASES"]
fn remove_duplicates_soak() {
    let (seed, cases) = common::soak_parameters("fsproj_target_execution_dedup", 3000);
    dedup_sweep(seed, cases);
}

/// `RemoveDuplicates` corners the sweep reaches only now and then: letters
/// .NET folds beyond ASCII (which the executor declines), a spelling whose
/// decoding is another escape joined into a property, and an empty `Inputs`
/// gathered into both.
#[test]
fn remove_duplicates_corners() {
    let task = |items: &str, inputs: &str, outputs: &str| {
        format!(
            "<Project>\n  <ItemGroup><J Include=\"{items}\" /></ItemGroup>\n  <Target Name=\"T0\">\n    \
             <RemoveDuplicates Inputs=\"{inputs}\">{outputs}</RemoveDuplicates>\n  </Target>\n</Project>\n"
        )
    };
    let filtered = "<Output TaskParameter=\"Filtered\" ItemName=\"I\" />\
                    <Output TaskParameter=\"Filtered\" PropertyName=\"B\" />\
                    <Output TaskParameter=\"HadAnyDuplicates\" PropertyName=\"C\" />";
    let mut oracle = Oracle::spawn();
    let mut tally = Tally::default();
    for xml in [
        task("\u{e9};\u{c9}", "@(J)", filtered),
        task("%2541;%41", "@(J);%2541", filtered),
        task("a", "", filtered),
        task("a;A;b", "@(J)", filtered),
    ] {
        check(&mut oracle, &xml, &mut tally);
    }
    assert_eq!(tally.committed, 3, "the ASCII corners commit");
}

/// A prefixed child of a target is a task of that name, whatever its local
/// name (#1128): a build that runs one fails, as no task is registered under
/// it, and one whose condition skips it goes on. So a prefixed twin of each
/// child the executor models is run by neither. The prefix is declared on the
/// task itself or on the root; MSBuild refuses a target that declares one, as
/// it does any attribute a target does not take.
#[test]
fn a_prefixed_child_of_a_target_is_a_task() {
    let mut oracle = Oracle::spawn();
    let mut failed = Tally::default();
    let mut skipped = Tally::default();
    for (name, attributes) in [
        ("PropertyGroup", ""),
        ("ItemGroup", ""),
        ("Message", " Text=\"m\""),
        ("RemoveDuplicates", " Inputs=\"a;a\""),
    ] {
        for on_the_task in [false, true] {
            let xmlns = " xmlns:ext=\"urn:x\"";
            let (root, task) = if on_the_task {
                ("", xmlns)
            } else {
                (xmlns, "")
            };
            let project = |condition: &str| {
                format!(
                    "<Project{root}><Target Name=\"T0\"><ext:{name}{task}{attributes}{condition} />\
                     <PropertyGroup><A>ran</A></PropertyGroup></Target></Project>"
                )
            };
            check(&mut oracle, &project(""), &mut failed);
            check(&mut oracle, &project(" Condition=\"false\""), &mut skipped);
        }
    }
    assert_eq!(
        (failed.cases, failed.failed, failed.committed),
        (8, 8, 0),
        "MSBuild fails each build that runs one, and we decline it: {failed:?}"
    );
    assert_eq!(
        (skipped.cases, skipped.rejected, skipped.failed),
        (8, 0, 0),
        "MSBuild runs each build whose condition skips one: {skipped:?}"
    );
    assert!(skipped.committed > 0, "none was committed: {skipped:?}");
}

/// A `UsingTask` that cannot rebind `RemoveDuplicates` leaves it running:
/// MSBuild's own registration of it (which every SDK project imports from
/// `Microsoft.Common.tasks`), and a task named after the file declaring it.
/// One that may rebind it declines.
#[test]
fn registrations_that_cannot_rebind_remove_duplicates() {
    let project = |using_task: &str| {
        format!(
            "<Project>\n  {using_task}\n  <ItemGroup><J Include=\"a;A;b\" /></ItemGroup>\n  \
             <Target Name=\"T0\">\n    <RemoveDuplicates Inputs=\"@(J)\">\
             <Output TaskParameter=\"Filtered\" ItemName=\"I\" /></RemoveDuplicates>\n  \
             </Target>\n</Project>\n"
        )
    };
    let assembly = "Microsoft.Build.Tasks.Core, Version=15.1.0.0, Culture=neutral, \
                    PublicKeyToken=b03f5f7f11d50a3a";
    let mut oracle = Oracle::spawn();
    for (using_task, commits) in [
        (
            format!(
                "<UsingTask TaskName=\"Microsoft.Build.Tasks.RemoveDuplicates\" AssemblyName=\"{assembly}\" />"
            ),
            true,
        ),
        (
            "<UsingTask TaskName=\"$(MSBuildThisFileName).Tasks.CreateNewImage\" \
             AssemblyFile=\"missing.dll\" />"
                .to_owned(),
            true,
        ),
        (
            format!("<UsingTask TaskName=\"RemoveDuplicates\" AssemblyName=\"{assembly}\" />"),
            false,
        ),
        (
            format!(
                "<UsingTask TaskName=\"Microsoft.Build.Tasks.RemoveDuplicates\" AssemblyName=\"{assembly}\" \
                 Runtime=\"NET\" />"
            ),
            false,
        ),
    ] {
        let xml = project(&using_task);
        let mut tally = Tally::default();
        check(&mut oracle, &xml, &mut tally);
        assert_eq!(tally.committed == 1, commits, "commits, in\n{xml}");
    }
}
