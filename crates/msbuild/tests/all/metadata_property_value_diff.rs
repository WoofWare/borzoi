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
/// grammar, declines.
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
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         metadata_property_value_diff::property_values_never_make_the_grammar_throw",
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A definition's metadatum that reads a property, whatever it holds and
/// however certain the walk is of it, or names its item, makes MSBuild throw
/// only where something reads it: an item of its type, or another definition of
/// the type. With none, a project holding one evaluates under every SDK
/// wherever one with a literal in its place does, and the walk withdraws
/// neither: over every hostile value of the property, and those that start an
/// expression or an item list.
///
/// With a reader (each of [`READERS`]), the walk withdraws the project, and so
/// wherever MSBuild rejects it.
#[test]
fn a_definition_nothing_reads_never_throws() {
    /// The definition's metadatum, over `P`.
    const TEXTS: &[&str] = &[
        "$(P)",
        "$(P)(I->Substring(0,5))",
        "$(P)(P[9])",
        "$(P)\\%(Filename).ilc.rsp",
        "$%(Extension)(P[9])",
        "%(Identity)$(P)",
    ];
    /// Groups that may read `Other`'s definition, and whether MSBuild rejects
    /// the project where the metadatum is `$%(Extension)(P[9])`: with `P=v`, an
    /// item with no extension completes `$(P[9])`, which a condition that reads
    /// it throws on.
    const READERS: &[(&str, bool)] = &[
        (
            "<ItemGroup><Other Include=\"C\"><R Condition=\"'%(Meta)' == 'x'\">r</R></Other></ItemGroup>",
            true,
        ),
        (
            "<ItemGroup><other Include=\"C\"><R Condition=\"'%(meta)' == 'x'\">r</R></other></ItemGroup>",
            true,
        ),
        ("<ItemGroup><Other Include=\"C\" /></ItemGroup>", false),
        (
            "<ItemGroup><Other Update=\"C\" M=\"v\" /></ItemGroup>",
            false,
        ),
        (
            "<ItemGroup Condition=\"false\"><Other Include=\"C\" /></ItemGroup>",
            false,
        ),
        (
            "<Choose><When Condition=\"'É' == 'é'\"><ItemGroup><Other Include=\"C\" /></ItemGroup></When></Choose>",
            false,
        ),
        (
            "<ItemDefinitionGroup><Other><R Condition=\"'%(Meta)' == 'x'\">r</R></Other></ItemDefinitionGroup>",
            false,
        ),
    ];
    let project = |write: &str, text: &str, reader: &str| {
        project_fixture(&format!(
            "  </ItemGroup>\n  <PropertyGroup>{write}</PropertyGroup>\n  <ItemDefinitionGroup><Other><Meta>{text}</Meta></Other></ItemDefinitionGroup>\n  {reader}\n  <ItemGroup>\n    <I Include=\"i\" />"
        ))
    };
    let mut failures = Vec::new();

    let mut values: Vec<String> = hostile::value::alphabet()
        .entries()
        .iter()
        .map(|entry| entry.value.render("v"))
        .collect();
    values.extend(
        [
            "v",
            "$",
            "$(",
            "@",
            "@(",
            "@(I)",
            "@(I->Substring(0,5))",
            "@(I->Nope())",
            "%(",
            "%(FullPath)",
        ]
        .map(str::to_owned),
    );
    values.sort();
    values.dedup();
    // How many cases each write of the property reached: certain, and under a
    // condition the walk cannot decide, which rejects nothing by itself.
    let mut evaluated = [0; 2];
    for value in &values {
        let written = xml_escaped(value);
        for (index, write) in [
            format!("<P>{written}</P>"),
            format!("<P Condition=\"'É' == 'é'\">{written}</P>"),
        ]
        .into_iter()
        .enumerate()
        {
            let literal = msbuild_rejects(&project(&write, "literal", ""));
            for text in TEXTS {
                for ((version, without, plain), (_, with, ours)) in literal
                    .iter()
                    .zip(msbuild_rejects(&project(&write, text, "")))
                {
                    // A value MSBuild or the walk stops on by itself says
                    // nothing of the metadatum.
                    if without.is_some() || plain.is_some() {
                        continue;
                    }
                    evaluated[index] += 1;
                    if with.is_some() || ours.is_some() {
                        failures.push(format!(
                            "SDK {version}, {text:?} with {write}: MSBuild {with:?}, the walk {ours:?}"
                        ));
                    }
                }
            }
        }
    }

    for (reader, throws) in READERS {
        let read = |text: &str| msbuild_rejects(&project("<P>v</P>", text, reader));
        for ((version, without, plain), (_, code, ours)) in
            read("literal").into_iter().zip(read("$%(Extension)(P[9])"))
        {
            // The reader rejects nothing by itself, so a withdrawal is the
            // default's; and it claims a certain rejection of none.
            if without.is_some()
                || plain.is_some()
                || ours != Some(RejectionCertainty::Possible)
                || code.is_some() != *throws
            {
                failures.push(format!(
                    "SDK {version}, read by {reader}: with a literal MSBuild {without:?}, the walk \
                     {plain:?}; else MSBuild {code:?}, the walk {ours:?}"
                ));
            }
        }
    }
    // Definitions out of the plain shape the grammar takes: with a condition, on
    // the group, the definition or the metadatum, that names the item, which
    // MSBuild refuses whatever the metadatum holds (MSB4190); and with the
    // metadatum as an attribute, or holding markup, which it takes. The walk
    // withdraws each, as it would with an item's metadatum.
    let named = "Condition=\"'%(Filename)' != ''\"";
    for (definitions, refused) in [
        (
            format!("<ItemDefinitionGroup {named}><Other><Meta>%(Filename)</Meta></Other></ItemDefinitionGroup>"),
            true,
        ),
        (
            format!("<ItemDefinitionGroup><Other {named}><Meta>%(Filename)</Meta></Other></ItemDefinitionGroup>"),
            true,
        ),
        (
            format!("<ItemDefinitionGroup><Other><Meta {named}>%(Filename)</Meta></Other></ItemDefinitionGroup>"),
            true,
        ),
        (
            "<ItemDefinitionGroup><Other Meta=\"%(Filename)\" /></ItemDefinitionGroup>".to_owned(),
            false,
        ),
        (
            "<ItemDefinitionGroup><Other><Meta><x xmlns=\"%(Filename)\"/>%(Filename)</Meta></Other></ItemDefinitionGroup>".to_owned(),
            false,
        ),
    ] {
        let fixture = project_fixture(&format!(
            "  </ItemGroup>\n  <PropertyGroup><P>v</P></PropertyGroup>\n  {definitions}\n  <ItemGroup>\n    <I Include=\"i\" />"
        ));
        for (version, code, ours) in msbuild_rejects(&fixture) {
            if code.is_some() != refused || ours.is_none() {
                failures.push(format!(
                    "SDK {version}, {definitions}: MSBuild {code:?}, the walk {ours:?}"
                ));
            }
        }
    }
    // And a reader in a file the walk does not see into, imported under a
    // condition it cannot decide and MSBuild takes.
    let hidden = tempfile::TempDir::new().unwrap();
    let reader = hidden.path().join("reader.props");
    std::fs::write(
        &reader,
        "<Project><ItemGroup><Other Include=\"C\"><R Condition=\"'%(Meta)' == 'x'\">r</R></Other></ItemGroup></Project>",
    )
    .unwrap();
    let import = format!(
        "<Import Project=\"{}\" Condition=\"'É' == 'é'\" />",
        reader.display()
    );
    for (version, code, ours) in
        msbuild_rejects(&project("<P>v</P>", "$%(Extension)(P[9])", &import))
    {
        if code.is_none() || ours.is_none() {
            failures.push(format!(
                "SDK {version}, a reader the walk cannot see: MSBuild {code:?}, the walk {ours:?}"
            ));
        }
    }
    eprintln!(
        "definitions nothing reads: {evaluated:?} evaluated, {} values",
        values.len()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures[..failures.len().min(20)].join("\n")
    );
    assert!(
        evaluated.iter().all(|count| *count >= 500),
        "too few values evaluate: {evaluated:?}"
    );
}
