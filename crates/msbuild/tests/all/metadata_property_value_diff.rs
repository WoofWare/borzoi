//! Hostile property values read by item metadata, held to the compile-order
//! oracle.
//!
//! MSBuild expands a metadatum's item lists after its properties, in the text
//! they expanded to, so a value may form an item list, or a property expression,
//! alone or with the text around its read, and MSBuild may throw on it. That is
//! no reason to decline the compile order. This sweep draws every hostile
//! property value (`hostile::value`, census `compile_order_property_values`)
//! into a property a metadatum reads, and grades each project with the
//! compile-order harness (`common/compile_order.rs`): under every installed
//! SDK, the walk either declines or commits to that SDK's MSBuild's compile
//! order, exactly.

use std::collections::BTreeSet;

use crate::common::compile_order;

use borzoi_oracle_harness::hostile;
use compile_order::{Commits, Expect, Verdict, grade, project_fixture, xml_escaped};

/// Every hostile value (`hostile::value`) of a property `P`, and the
/// generator's own values that start a property expression (`$`, `$(`), under a
/// metadatum reading `$(P)`: alone, before the rest of a throwing transform,
/// before the rest of a throwing property read, and after an `@`. On the plain
/// value each commits.
#[test]
fn a_metadatums_property_leaves_the_order_msbuild_gives() {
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
        for read in [
            "$(P)",
            "$(P)(Compile->Substring(0,5))",
            "$(P)(P[9])",
            "@$(P)",
        ] {
            // `I` is the item the alphabet's item expressions name.
            let fixture = project_fixture(&format!(
                "  </ItemGroup>\n  <PropertyGroup>{writes}</PropertyGroup>\n  <ItemGroup>\n    <I Include=\"i\" />\n    <Other Include=\"C.fs\" Meta=\"{read}\" />"
            ));
            let graded = grade(&fixture);
            let wrong = graded.failures(if index == 0 {
                Expect::Commits(Commits::EVERY_SDK)
            } else {
                Expect::AnyVerdict
            });
            if !wrong.is_empty() {
                failures.push(format!("{writes} read as {read:?} ({why}): {wrong:?}"));
            }
            let mut verdicts = graded.sdks.iter().map(|(_, _, verdict)| verdict);
            outcomes.push(if verdicts.all(|verdict| *verdict == Verdict::Exact) {
                "commits"
            } else {
                "declines"
            });
        }
        census.reached(&hostile_dims, &outcomes.join("+"));
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         metadata_property_value_diff::a_metadatums_property_leaves_the_order_msbuild_gives",
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
