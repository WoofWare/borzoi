//! Hostile property values read by item metadata, held to the compile-order
//! oracle.
//!
//! The no-throw grammar of metadata text (`rejection::metadata_cannot_throw`)
//! reads a property only where the walk is certain of a value holding no `@`:
//! MSBuild expands a metadatum's item lists after its properties, in the text
//! they expanded to, so a value may form an item list alone or with the text
//! around its read. This sweep draws every hostile property value
//! (`hostile::value`, census `compile_order_property_values`) into a property
//! a metadatum reads, and grades each project with the compile-order harness
//! (`common/compile_order.rs`): under every installed SDK, the walk either
//! declines or commits to that SDK's MSBuild's compile order, exactly. A
//! project an SDK's MSBuild rejects is out of the domain under that SDK, and
//! nothing the walk answers for it there is graded.

use std::collections::BTreeSet;

use crate::common::compile_order;

use borzoi_msbuild::RejectionCertainty;
use borzoi_oracle_harness::hostile;
use compile_order::{
    Commits, Expect, Verdict, grade, msbuild_rejects, project_fixture, xml_escaped,
};

/// A property's value is expanded into a metadatum before its item lists
/// (`<P>@(Compile->Substring(0,5))</P>` and `M="$(P)"` throw), so the
/// grammar reads a property only where it is certain of a value holding no
/// `@`. On every hostile value (`hostile::value`) of a property `P`, and on
/// the generator's own values that start a property expression (`$`, `$(`),
/// a metadatum reading `$(P)`, alone, before the rest of a throwing
/// transform, before the rest of a throwing property read, and after an `@`,
/// is held to certain-implies-exact against each SDK's MSBuild. On the plain
/// value the first three commit, and the last, whose `@` is outside the
/// grammar, declines. Where design-time MSBuild evaluates a project, the walk
/// claims no certain rejection of it.
#[test]
fn property_values_never_make_the_grammar_throw() {
    let census = hostile::coverage::open(
        "crates/msbuild/tests/all/metadata_property_value_diff.rs",
        "compile_order_property_values",
        &[(
            hostile::Dimension::OverwrittenLater,
            "a metadatum reads a property's final value: an overwritten one reaches it only \
             through another property's final value, which the final writes draw",
        )],
    );
    let plain = hostile::value::Value {
        text: hostile::value::Text::Template("{}"),
        write: hostile::value::Write::Final,
    };
    let own = [
        hostile::value::Value {
            text: hostile::value::Text::Template("$"),
            write: hostile::value::Write::Final,
        },
        hostile::value::Value {
            text: hostile::value::Text::Template("$("),
            write: hostile::value::Write::Final,
        },
    ];
    let values = hostile::value::alphabet().entries();
    let mut failures = Vec::new();
    for (index, (value, why, hostile_dims)) in
        std::iter::once((&plain, "the plain value", BTreeSet::new()))
            .chain(
                own.iter()
                    .map(|v| (v, "the start of a property expression", BTreeSet::new())),
            )
            .chain(
                values
                    .iter()
                    .filter(|e| e.dimension != hostile::Dimension::OverwrittenLater)
                    .map(|e| (&e.value, e.why, BTreeSet::from([e.dimension]))),
            )
            .enumerate()
    {
        let written = xml_escaped(&value.render("v"));
        let writes = match value.write {
            hostile::value::Write::Final => format!("<P>{written}</P>"),
            hostile::value::Write::ThenPlain => format!("<P>{written}</P><P>v</P>"),
        };
        let mut outcomes = Vec::new();
        // Each read, and whether the walk commits it on the plain value: a
        // literal `@` outside the no-throw grammar is no claim that MSBuild
        // throws, so each does (#1779).
        for (read, plain_commits) in [
            ("$(P)", true),
            ("$(P)(Compile->Substring(0,5))", true),
            ("$(P)(P[9])", true),
            ("@$(P)", true),
        ] {
            // `I` is the item the alphabet's item expressions name.
            let fixture = project_fixture(&format!(
                "  </ItemGroup>\n  <PropertyGroup>{writes}</PropertyGroup>\n  <ItemGroup>\n    <I Include=\"i\" />\n    <Other Include=\"C.fs\" Meta=\"{read}\" />"
            ));
            let graded = grade(&fixture);
            // The plain value's pin is the sweep's floor: its first three
            // reads are graded, and exact, under every SDK.
            let expect = match (index, plain_commits) {
                (0, true) => Expect::Commits(Commits::EVERY_SDK),
                (0, false) => Expect::Commits(Commits::NO_SDK),
                _ => Expect::AnyVerdict,
            };
            let mut wrong = graded.failures(expect);
            for (version, code, ours, _) in msbuild_rejects(&fixture) {
                if code.is_none() && ours == Some(RejectionCertainty::Certain) {
                    wrong.push(format!(
                        "SDK {version}: MSBuild accepts it, and the walk claims it rejects it"
                    ));
                }
            }
            if !wrong.is_empty() {
                failures.push(format!("{writes} read as {read:?} ({why}): {wrong:?}"));
            }
            outcomes.push(if graded.0.iter().all(|(_, _, v)| *v == Verdict::Exact) {
                "commits"
            } else if graded.0.iter().any(|(_, _, v)| *v == Verdict::OutOfDomain) {
                "commits-out-of-domain"
            } else {
                "declines"
            });
        }
        census.reached(&hostile_dims, &outcomes.join("+"));
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         metadata_property_value_diff::property_values_never_make_the_grammar_throw",
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
