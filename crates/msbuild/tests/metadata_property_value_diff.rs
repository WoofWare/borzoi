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
//! declines or commits to that SDK's MSBuild's compile order, exactly.

use std::collections::BTreeSet;

mod common;
#[path = "common/compile_order.rs"]
#[allow(dead_code)] // each importer uses a different subset.
mod compile_order;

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
/// grammar, declines.
#[test]
fn property_values_never_make_the_grammar_throw() {
    let census = hostile::coverage::open(
        "crates/msbuild/tests/metadata_property_value_diff.rs",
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
        // Each read, and whether it lies in the grammar on the plain value:
        // a literal `@` does not.
        for (read, plain_commits) in [
            ("$(P)", true),
            ("$(P)(Compile->Substring(0,5))", true),
            ("$(P)(P[9])", true),
            ("@$(P)", false),
        ] {
            // `I` is the item the alphabet's item expressions name.
            let fixture = project_fixture(&format!(
                "  </ItemGroup>\n  <PropertyGroup>{writes}</PropertyGroup>\n  <ItemGroup>\n    <I Include=\"i\" />\n    <Other Include=\"C.fs\" Meta=\"{read}\" />"
            ));
            let graded = grade(&fixture);
            let expect = match (index, plain_commits) {
                (0, true) => Expect::Commits(Commits::EVERY_SDK),
                (0, false) => Expect::Commits(Commits::NO_SDK),
                _ => Expect::AnyVerdict,
            };
            let mut wrong = graded.failures(expect);
            // A decline of the order alone would still publish the rest of a
            // project MSBuild rejects: where it rejects, the walk withdraws
            // the project; where it accepts, it claims no certain rejection.
            for (version, code, ours) in msbuild_rejects(&fixture) {
                let rejects = code.is_some();
                if rejects && ours.is_none() {
                    wrong.push(format!(
                        "SDK {version}: MSBuild rejects it, and the walk does not withdraw the project"
                    ));
                }
                if !rejects && ours == Some(RejectionCertainty::Certain) {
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
            } else {
                "declines"
            });
        }
        census.reached(&hostile_dims, &outcomes.join("+"));
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test \
         metadata_property_value_diff property_values_never_make_the_grammar_throw",
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
