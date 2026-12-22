//! Generated projects whose conditions and property bodies MSBuild may throw
//! on (#1009), graded against MSBuild through `tools/msbuild-condition-oracle`.
//!
//! MSBuild evaluates a condition left to right, stopping at the operand that
//! decides it, and throws on an operand it reaches that is ill typed, that
//! calls a property function failing on its input (an indexer out of range, a
//! malformed version), or, in an item's condition, that forms an item
//! expression it cannot expand. It throws on the same property functions in a
//! property body, an item's `Include` and metadata. A throw rejects the whole
//! project, which is then out of the domain: MSBuild has no value for anything
//! in it, so nothing the walk publishes about it is graded.
//!
//! The generator puts a generated condition or text in each position MSBuild
//! evaluates one (and some it does not), over certain properties holding
//! hostile values (`borzoi_oracle_harness::hostile`), an uncertain one the
//! walk holds one value of while MSBuild holds another, and one the walk
//! refuses to compute, with operands that throw in every position of
//! `And`/`Or` chains, a write after the site that the item pass reads and the
//! property pass does not, the shapes of content in an arm the walk does not
//! take beside names rewritten after it, and refused writes before clean ones
//! ([`RefusedBefore`]). [`project_sweep`] grades each project against MSBuild's
//! build evaluation (`ProjectInstance`, the oracle's `evaluated` op):
//!
//! - MSBuild rejects it: out of the domain, counted and not graded;
//! - MSBuild evaluates it: every property, Compile item, `ProjectReference`
//!   and target definition the walk publishes as certain is MSBuild's.
//!
//! A certain rejection the walk claims is held to design-time evaluation (the
//! editable `Project`, which rejects every project a build rejects and more):
//! where design-time evaluation evaluates the project, the claim is wrong.
//!
//! [`classified_judgement_sweep`] holds the condition judgement itself
//! (`test_support::judge`) to MSBuild under every assignment of the uncertain
//! names, on the same operands: a claim that MSBuild cannot throw must hold
//! wherever the judgement makes it, unevaluated operands included.

use crate::common;

use std::collections::{BTreeSet, HashMap};

use borzoi_msbuild::test_support::{
    PropertyMap, ReadProbe, Throws, judge, parse_fsproj_reads, property_references,
    published_sites, second_walk_sites,
};
use borzoi_msbuild::{PropertyRead, RejectionCertainty};
use borzoi_oracle_harness::hostile::{self, Dimension, coverage, value};
use common::{Oracle, SplitMix64, parse_fsproj_with_imports, soak_parameters};
use tempfile::TempDir;

/// A gate the walk cannot decide and that MSBuild evaluates, without
/// throwing, to true: an equality whose case folding the walk does not model.
const UNDECIDED_TRUE: &str = "'É' == 'é'";
/// [`UNDECIDED_TRUE`]'s false twin.
const UNDECIDED_FALSE: &str = "'É' == 'Ê'";

/// The plain values a certain property is drawn from, and the plain value a
/// hostile one is rendered around.
const PLAIN: &[&str] = &["", "1", "2.0", "abc", "true", "a;b", "1.2.3", "x;y;z"];

/// The values the uncertain property is graded under at the condition level.
const GRADED: &[Option<&str>] = &[
    None,
    Some(""),
    Some("1"),
    Some("abc"),
    Some("true"),
    Some("a;b;c;d"),
];

/// A property value: plain, or hostile with the dimensions it carries.
fn draw_value(rng: &mut SplitMix64) -> hostile::Drawn<String> {
    let plain = *rng.pick(PLAIN);
    match value::alphabet().sample(rng.next()) {
        Some(entry) => hostile::Drawn::of(entry).map(|v| v.render(plain)),
        None => hostile::Drawn::plain(plain.to_owned()),
    }
}

/// [`draw_value`] for a property's last write: no hostile value a later
/// write would put back, as nothing does.
fn draw_final_value(rng: &mut SplitMix64) -> hostile::Drawn<String> {
    let plain = *rng.pick(PLAIN);
    let finals = value::alphabet().filtered(|entry| entry.value.write == value::Write::Final);
    match hostile::sample(&finals, rng.next()) {
        Some(entry) => hostile::Drawn::of(entry).map(|v| v.render(plain)),
        None => hostile::Drawn::plain(plain.to_owned()),
    }
}

#[test]
fn a_last_write_draws_no_value_a_later_write_puts_back() {
    let mut rng = SplitMix64(0x1092);
    let drawn: Vec<_> = (0..20_000).map(|_| draw_final_value(&mut rng)).collect();
    assert!(drawn.iter().any(|d| !d.hostile.is_empty()));
    assert!(
        drawn
            .iter()
            .all(|d| !d.hostile.contains(&Dimension::OverwrittenLater))
    );
}

/// An operand naming one of `names`: a literal, a reference, or a property
/// function, modelled or not, that may throw on its receiver.
fn operand(rng: &mut SplitMix64, names: &[&str]) -> String {
    let name = *rng.pick(names);
    let other = *rng.pick(names);
    match rng.below(31) {
        0 => format!("'{}'", rng.pick(&["", "1", "2.0", "abc", "true", "x", "É"])),
        1 => format!("'$({name})'"),
        2 => format!("$({name})"),
        3 => format!("'x$({name})'"),
        // Adjacent references, which may form an item expression.
        4 => format!("'$({name})$({other})'"),
        // Indexers, which throw out of range.
        5 => format!("'$({name}.Split(\";\")[{}])'", rng.pick(&["0", "1", "3"])),
        6 => format!("'$({name}[{}])'", rng.pick(&["0", "2", "5"])),
        7 => format!("'$({name}.Length)'"),
        // A malformed version operand throws.
        8 => format!("'$([MSBuild]::VersionGreaterThan(\"$({name})\", \"1.0\"))'"),
        // Functions the walk does not model: one that throws on short input,
        // one that never throws.
        9 => format!("'$({name}.Substring(2))'"),
        10 => format!("'$([System.String]::IsNullOrWhiteSpace(\"$({name})\"))'"),
        11 => format!("'$({name}.Trim())'"),
        12 => "'$(Missing)'".to_owned(),
        // A version function's arguments in each string delimiter.
        13 => format!(
            "'$([MSBuild]::VersionLessThan({q}$({name}){q}, {q}2.0{q}))'",
            q = rng.pick(&["`", "\""])
        ),
        // An unquoted literal argument, and the `null` MSBuild binds to none.
        14 => format!("'$({name}.TrimStart(vV))'"),
        15 => format!(
            "'$({name}.Contains({}))'",
            rng.pick(&["null", "NULL", "ab"])
        ),
        16 => "'$([System.String]::IsNullOrEmpty(null))'".to_owned(),
        // A boolean the walk does not compute (whitespace outside ASCII).
        17 => "'$([System.String]::IsNullOrWhiteSpace(\"\u{a0}\"))'".to_owned(),
        // A literal tab, which MSBuild reads as itself in an attribute.
        18 => format!("'$({name}.Split(\"\t\")[1])'"),
        19 => format!("'$({name}[0])$({other}[9])'"),
        // Arguments in each spelling MSBuild reads: unquoted around an
        // expansion, unquoted and bare, two expansions.
        21 => format!("'$([MSBuild]::VersionLessThan($({name}).0, 2.0))'"),
        22 => format!("'$([MSBuild]::VersionGreaterThan($({name}), 1.0))'"),
        23 => format!("'$([MSBuild]::VersionLessThan($({name}),$({other})))'"),
        // An item list and a metadatum in a function's argument: read as
        // written in a condition or an operation, the metadatum's value in a
        // metadatum.
        24 => "'$([MSBuild]::VersionEquals(\"@(J)\", \"1.0\"))'".to_owned(),
        25 => "'$([System.String]::IsNullOrEmpty(\"%(V)\"))'".to_owned(),
        // A boolean the walk does not compute beside each check that may
        // throw on it: text, a version parse, a reference that may complete
        // an item expression.
        26 => "'x$([System.String]::IsNullOrWhiteSpace(\"\u{a0}\"))'".to_owned(),
        27 => {
            "'$([System.Version]::Parse($([System.String]::IsNullOrWhiteSpace(\"\u{a0}\"))).Build)'"
                .to_owned()
        }
        28 => format!("'$([System.String]::IsNullOrWhiteSpace(\"\u{a0}\"))$({name})$({other})'"),
        // Text before a throw: equality asks whether the operand is empty
        // without expanding it, so a comparison with an empty one never
        // reaches the throw.
        30 => format!("'a$({name}[9])'"),
        // A throw before a later step that reads another name.
        29 => format!("'$({name}.Split(\";\")[9].Contains(\"$({other})\"))'"),
        _ => format!("'$({name}.Split(\";\")[1].Length)'"),
    }
}

/// An [`operand`] for a condition: one without an item list or metadata
/// reference written in it, which puts the whole condition outside the
/// grammar the walk parses, a gap of its own (#1095) the sweep would only
/// pin.
fn condition_operand(rng: &mut SplitMix64, names: &[&str]) -> String {
    loop {
        let op = operand(rng, names);
        if !op.contains("@(") && !op.contains("%(") {
            break op;
        }
    }
}

/// A condition over `names`: comparisons of every form that can throw,
/// coerced scalars, built-ins, nested under `!`, `And` and `Or`.
fn condition(rng: &mut SplitMix64, names: &[&str], depth: u32) -> String {
    if depth == 0 || rng.below(3) == 0 {
        return match rng.below(10) {
            0 => rng.pick(&["true", "false"]).to_string(),
            1 => condition_operand(rng, names),
            2 => format!("HasTrailingSlash({})", condition_operand(rng, names)),
            3 => format!(
                "$([MSBuild]::VersionLessThan({q}$({}){q}, {q}2.0{q}))",
                rng.pick(names),
                q = rng.pick(&["'", "`", "\""])
            ),
            9 => "$([System.String]::IsNullOrWhiteSpace('\u{a0}'))".to_owned(),
            // The version part the condition grammar reads itself, of a
            // boolean the walk does not compute.
            8 => format!(
                "$([System.Version]::Parse($([System.String]::IsNullOrWhiteSpace('\u{a0}'))).Build) {} 1",
                rng.pick(&["==", "<"])
            ),
            4 => format!("Exists({})", condition_operand(rng, names)),
            _ => format!(
                "{} {} {}",
                condition_operand(rng, names),
                rng.pick(&["==", "!=", "<", "<=", ">", ">="]),
                condition_operand(rng, names)
            ),
        };
    }
    match rng.below(3) {
        0 => format!("!({})", condition(rng, names, depth - 1)),
        n => {
            let connective = if n == 1 { " And " } else { " Or " };
            let operands: Vec<String> = (0..2 + rng.below(2))
                .map(|_| condition(rng, names, depth - 1))
                .collect();
            format!("({})", operands.join(connective))
        }
    }
}

/// A property body over `names`: text around operands' expressions. A
/// function the walk does not model and MSBuild may throw on (`Substring`) is
/// left out: in a body it is #1094's gap, which the walk does not judge yet.
fn text(rng: &mut SplitMix64, names: &[&str]) -> String {
    let piece = |rng: &mut SplitMix64| loop {
        let op = operand(rng, names);
        if op.contains("Substring") {
            continue;
        }
        // The operand's quotes are a condition's; a body takes the text.
        break op.trim_matches('\'').to_owned();
    };
    match rng.below(3) {
        0 => piece(rng),
        1 => format!("a{}b", piece(rng)),
        _ => format!("{};{}", piece(rng), piece(rng)),
    }
}

/// `xml` with each line cut to a readable length: a long hostile value
/// otherwise buries the site a failure is about. `BORZOI_REJECTION_FULL`
/// set prints it whole, to reproduce a failure from.
fn elide(xml: &str) -> String {
    if std::env::var_os("BORZOI_REJECTION_FULL").is_some() {
        return xml.to_owned();
    }
    xml.lines()
        .map(|line| match line.char_indices().nth(400) {
            Some((at, _)) => format!("{}… ({} bytes)", &line[..at], line.len()),
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_attribute(s: &str) -> String {
    xml_text(s).replace('"', "&quot;")
}

/// Items every generated project declares before its site: `J`, which a
/// function's argument names as an item list (`@(J)`), and `Foo`, which a
/// value of the item-expression dimension completes one over
/// (`@(Foo->…)`).
const ITEMS: &str = "<ItemGroup><J Include=\"1.0\" /><Foo Include=\"f\" /></ItemGroup>";

/// Where a generated piece goes: `{c}` a condition, `{t}` a text.
const SITES: &[&str] = &[
    "<PropertyGroup><R Condition=\"{c}\">x</R></PropertyGroup>",
    "<PropertyGroup Condition=\"{c}\"><R>x</R></PropertyGroup>",
    "<PropertyGroup><R>{t}</R></PropertyGroup>",
    "<PropertyGroup><R Condition=\"UNDECIDED_TRUE\">{t}</R></PropertyGroup>",
    "<PropertyGroup><R Condition=\"UNDECIDED_FALSE\">{t}</R></PropertyGroup>",
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><R>{t}</R></PropertyGroup>",
    "<PropertyGroup Condition=\"false\"><R>{t}</R></PropertyGroup>",
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><R Condition=\"{c}\">x</R></PropertyGroup>",
    "<ItemGroup><I Include=\"x\" Condition=\"{c}\" /></ItemGroup>",
    "<ItemGroup Condition=\"{c}\"><I Include=\"x\" /></ItemGroup>",
    "<ItemGroup><I Include=\"{t}\" /></ItemGroup>",
    "<ItemGroup Condition=\"false\"><I Include=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\"><M>{t}</M></I></ItemGroup>",
    "<ItemGroup><I Include=\"x\"><M Condition=\"{c}\">m</M></I></ItemGroup>",
    "<ItemGroup><I Include=\"x\" Exclude=\"{t}\" /></ItemGroup>",
    "<ItemDefinitionGroup><I><M>{t}</M></I></ItemDefinitionGroup>",
    // Metadata MSBuild substitutes before it calls a function on it.
    "<ItemDefinitionGroup><I><V>1.0</V><M>{t}$([MSBuild]::VersionLessThan('%(V)', '2.0'))</M></I></ItemDefinitionGroup>",
    "<ItemGroup><I Include=\"x\" V=\"1.0\" M=\"{t}$([MSBuild]::VersionLessThan('%(V)', '2.0'))\" /></ItemGroup>",
    // Attributes MSBuild does not expand, and metadata it expands only where
    // an update applies.
    "<ItemGroup><I Include=\"x\" Label=\"{t}\" /></ItemGroup>",
    "<UsingTask TaskName=\"X\" AssemblyFile=\"y.dll\" Label=\"{t}\" />",
    "<UsingTask TaskName=\"X\" AssemblyFile=\"y.dll\" Runtime=\"{t}\" />",
    "<UsingTask TaskName=\"X\" AssemblyFile=\"y.dll\" RequiredRuntime=\"{t}\" />",
    // An inline task's body, which MSBuild expands as it
    // registers the task.
    "<UsingTask TaskName=\"X\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"y.dll\"><Task>{t}</Task></UsingTask>",
    "<ItemGroup><I Update=\"nothere\" M=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" /><I Update=\"x\" M=\"{t}\" /></ItemGroup>",
    // Each operation's attributes, on its own item and on others'.
    "<ItemGroup><I Include=\"x\" /><I Remove=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Update=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" /><I Remove=\"@(J)\" MatchOnMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Remove=\"@(J)\" MatchOnMetadata=\"M\" MatchOnMetadataOptions=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" MatchOnMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Update=\"x\" MatchOnMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" KeepMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" V=\"1.0\"><M>{t}</M></I></ItemGroup>",
    "<Import Project=\"there.props\" Condition=\"{c}\" />",
    "<Choose><When Condition=\"{c}\"><PropertyGroup><R>x</R></PropertyGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_FALSE\" /><When Condition=\"{c}\" /></Choose>",
    // Content the walk does not take: a write then a read on one path, and a
    // write in one branch beside a read in its sibling, items and conditions
    // alike (what the walk judges there it judges with those names unknown).
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><A>1</A><R>{t}</R></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><Choose><When Condition=\"UNDECIDED_FALSE\"><PropertyGroup><A>abcdefghijklmnop</A></PropertyGroup></When><Otherwise><ItemGroup><I Include=\"{t}\" /></ItemGroup></Otherwise></Choose></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><Choose><When Condition=\"UNDECIDED_FALSE\"><PropertyGroup><B>abcdefghijklmnop</B></PropertyGroup></When><Otherwise><ItemGroup Condition=\"{c}\"><I Include=\"x\" /></ItemGroup></Otherwise></Choose></When></Choose>",
    // An arm the walk does not take, whose items MSBuild evaluates in its item
    // pass, against the final table, a write after the `<Choose>` included
    // (#1092).
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><ItemGroup><I Include=\"x\" Condition=\"{c}\" /></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><ItemGroup><I Include=\"x\"><M>{t}</M></I></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_FALSE\" /><Otherwise><ItemGroup><I Include=\"{t}\" /></ItemGroup></Otherwise></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemGroup Condition=\"{c}\"><I Include=\"x\" /></ItemGroup></When></Choose>",
];

/// Sites [`project_sweep`] draws beside [`SITES`], the shapes of content in an
/// arm the walk does not take: after a write of `A` there, a text under a gate
/// MSBuild evaluates first, of a metadatum, an update and a definition. A gate
/// reading a name the arm writes decides whether MSBuild reaches the text at
/// all, in any reading of the name (#1153).
const HISTORY_SITES: &[&str] = &[
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemGroup><I Include=\"x\"><M Condition=\"{c}\">{t}</M></I></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemGroup><I Include=\"x\" /><I Update=\"x\" Condition=\"{c}\"><M>{t}</M></I></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemDefinitionGroup><I Condition=\"{c}\"><M>{t}</M></I></ItemDefinitionGroup></When></Choose>",
    // A write in content the walk does not take of a value a function throws
    // on, beside writes of names a later group rewrites (to their first
    // values), each perhaps after a refused write of its name, and a text
    // there reading them all: which names the walk holds none of moves with
    // the history, and MSBuild's throw rests on the written value whatever
    // they hold (#1164). Read by the item pass, and by the property pass.
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>abc</A><B>abc</B><U>nope</U></PropertyGroup><ItemGroup><I Include=\"{t}\" /></ItemGroup></When></Choose><PropertyGroup>{refused:A}<A>{a}</A>{refused:B}<B>{b}</B></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>abc</A><B>abc</B><U>nope</U></PropertyGroup><ItemGroup><I Include=\"x\" Condition=\"{c}\" /></ItemGroup></When></Choose><PropertyGroup>{refused:A}<A>{a}</A>{refused:B}<B>{b}</B></PropertyGroup>",
    // The same, the text and the condition a version call over the three
    // names, some spliced together, and the rewrites version-shaped
    // ([`history_shape`]): the shape #1164 was found in.
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>abc</A><B>abc</B><U>nope</U></PropertyGroup><ItemGroup><I Include=\"{v}\" /></ItemGroup></When></Choose><PropertyGroup>{refused:A}<A>{va}</A>{refused:B}<B>{vb}</B></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>abc</A><B>abc</B><U>nope</U></PropertyGroup><ItemGroup><I Include=\"x\" Condition=\"{v}\" /></ItemGroup></When></Choose><PropertyGroup>{refused:A}<A>{va}</A>{refused:B}<B>{vb}</B></PropertyGroup>",
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><A>abc</A><U>nope</U><R>{t}</R></PropertyGroup><PropertyGroup>{refused:A}<A>{a}</A></PropertyGroup>",
    // A write gated on a name with a refused history, in content the walk
    // does not take, then a read of the written name: where MSBuild skips
    // the write, the read sees the name's earlier value (#1164's comments).
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><B Condition=\"'$(A)' == 'off'\">abcdefghijkl</B><R>{t}</R></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><B Condition=\"'$(A)' == 'off'\">abcdefghijkl</B></PropertyGroup><ItemGroup><I Include=\"{t}\" /></ItemGroup></When></Choose>",
];

/// The names a [`HISTORY_SITES`] template may rewrite after its arm, each
/// perhaps after a refused write (`{refused:A}` before `<A>{a}</A>`).
const IN_SITE_REWRITES: [&str; 2] = ["A", "B"];

/// What [`history_shape`] draws a rewrite's value from: versions with and
/// without the `v` MSBuild accepts, empty, and words no splice makes one.
const VERSION_SHAPED: &[&str] = &["", "v1.0", "1.0", "1", "2.0.1", "abc", "v"];

/// What [`project_sweep`]'s draws of [`history_shape`] are seeded with,
/// beside the sweep's own seed: a stream of their own, so that the projects
/// without a `{v}` are drawn as they would be without the axis.
const SHAPE_STREAM: u64 = 0x1164_5ba9_e000;

/// A [`HISTORY_SITES`] template's `{v}`, `{va}` and `{vb}`, as
/// (placeholder, text) pairs: a version function of `A`, `B`, `U` and `X`
/// (a write the walk refuses, so holds no value of), each argument one name
/// or two spliced, and version-shaped values of the rewrites of `A` and `B`.
/// Where a splice of two names parses as a version on some of their values
/// and not others, which names MSBuild's throw rests on turns on the values
/// tried for the names the walk holds none of.
fn history_shape(rng: &mut SplitMix64) -> [(&'static str, String); 3] {
    let names = ["A", "B", "U", "X"];
    let argument = |rng: &mut SplitMix64| {
        let first = *rng.pick(&names);
        if rng.below(2) == 0 {
            format!("$({first})")
        } else {
            format!("$({first})$({})", rng.pick(&names))
        }
    };
    let function = *rng.pick(&["VersionLessThan", "VersionGreaterThan", "VersionEquals"]);
    let (left, right) = (argument(rng), argument(rng));
    [
        (
            "{v}",
            format!("$([MSBuild]::{function}('{left}','{right}'))"),
        ),
        ("{va}", (*rng.pick(VERSION_SHAPED)).to_owned()),
        ("{vb}", (*rng.pick(VERSION_SHAPED)).to_owned()),
    ]
}

/// Whether `template` puts its piece where MSBuild reads it after every
/// property write: in an `<ItemGroup>`, an `<ItemDefinitionGroup>` or a
/// `<UsingTask>`, however deep in a `<Choose>`. A condition of a `<When>` or a
/// property is read by the property pass.
fn read_in_item_pass(template: &str) -> bool {
    let at = template
        .find("{c}")
        .or_else(|| template.find("{t}"))
        .expect("a site holds a piece");
    let before = &template[..at];
    ["ItemGroup", "ItemDefinitionGroup", "UsingTask"]
        .iter()
        .any(|tag| {
            before.matches(&format!("<{tag}")).count()
                > before.matches(&format!("</{tag}>")).count()
        })
}

#[test]
fn sites_read_in_the_item_pass_are_the_item_groups_and_tasks() {
    let item_pass: Vec<&str> = SITES
        .iter()
        .copied()
        .filter(|t| read_in_item_pass(t))
        .collect();
    assert!(item_pass.iter().all(|t| !t.starts_with("<PropertyGroup")));
    assert!(read_in_item_pass(
        "<Choose><When Condition=\"UNDECIDED_TRUE\"><ItemGroup><I Include=\"{t}\" /></ItemGroup></When></Choose>"
    ));
    assert!(!read_in_item_pass(
        "<ItemGroup><I Include=\"x\" /></ItemGroup><Choose><When Condition=\"{c}\" /></Choose>"
    ));
    assert!(read_in_item_pass(
        "<UsingTask TaskName=\"X\" AssemblyFile=\"y.dll\" Runtime=\"{t}\" />"
    ));
}

/// The hostile values the project sweep does not draw.
const PROJECT_EXCLUDED: &[(Dimension, &str)] = &[(
    Dimension::ReadsTheBuild,
    "each value calls a property function in a property body, and one the walk does not model \
     there, which MSBuild may throw on, is no rejection site yet (#1094)",
)];

/// The body of `X`, a write the walk refuses to compute (a function it does
/// not model), so that it holds no value of `X`; MSBuild holds `Debug`, and
/// throws on nothing.
const REFUSED: &str = "$([System.String]::Copy('Debug'))";

/// A write of a name with [`REFUSED`] just before one of its clean writes: a
/// write history MSBuild does not see (it computes the refused body, which
/// throws on nothing, and the clean write overwrites it), and the walk keeps
/// a mark of after the clean write (`Trust::refused`), though it holds the
/// clean value as MSBuild does (#1153).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefusedBefore {
    /// No such write.
    Nothing,
    /// Before the first write of `A` or `B`.
    FirstWrite(&'static str),
    /// Before the rewrite after the site, whose value the item pass reads.
    Rewrite,
    /// Before a rewrite of `A` or `B` the site itself makes, after the arm it
    /// writes in ([`HISTORY_SITES`]' `{refused:A}` and `{refused:B}`).
    InSite(&'static str),
}

/// What [`project_sweep`]'s draws of [`RefusedBefore`] are seeded with,
/// beside the sweep's own seed.
const HISTORY_STREAM: u64 = 0x1153_4157_0b1e;

/// The writes after the site: `resets`, then the rewrite of `rewrite`, its
/// body `body` as given, after a refused write of its name where
/// `refused_before_rewrite` says.
fn writes_after_site(
    resets: &str,
    rewrite: Option<&str>,
    refused_before_rewrite: bool,
    body: &str,
) -> String {
    match rewrite {
        Some(name) if refused_before_rewrite => {
            format!("{resets}<{name}>{REFUSED}</{name}><{name}>{body}</{name}>")
        }
        Some(name) => format!("{resets}<{name}>{body}</{name}>"),
        None => resets.to_owned(),
    }
}

/// The project: its first group's `writes`, the items, a definition of
/// [`TARGET`], the `site`, the group after it, holding `later`, and three
/// Compile items and a `ProjectReference` reading the length of a name the
/// site may write (`R`) and of one a write after it may rewrite (`B`), which
/// the item pass reads at their final values. A length, so that no value
/// forms an item list in a spec, which MSBuild rejects, and takes the
/// project out of the domain.
fn document_text(writes: &str, later: &str, site: &str) -> String {
    format!(
        "<Project>\n  <PropertyGroup>{writes}</PropertyGroup>\n  {ITEMS}\n  \
         <Target Name=\"{TARGET}\" />\n  {site}\n  \
         <PropertyGroup><After>ok</After>{later}</PropertyGroup>\n  \
         <ItemGroup><Compile Include=\"c$(R.Length).fs;d.fs\" /><Compile Include=\"e$(B.Length).fs\" />\
         <ProjectReference Include=\"r$(B.Length).fsproj\" /></ItemGroup>\n</Project>\n"
    )
}

/// `drawing` as text, with the refused writes `refused` names.
fn render(drawing: &Drawing, refused: &[RefusedBefore]) -> String {
    let mut site = drawing
        .template
        .replace("{c}", &xml_attribute(&drawing.gate))
        .replace("{t}", &xml_attribute(&drawing.body))
        .replace("UNDECIDED_TRUE", &xml_attribute(UNDECIDED_TRUE))
        .replace("UNDECIDED_FALSE", &xml_attribute(UNDECIDED_FALSE))
        .replace("{a}", &xml_text(&drawing.a.value))
        .replace("{b}", &xml_text(&drawing.b.value));
    for name in IN_SITE_REWRITES {
        let refused_write = if refused.contains(&RefusedBefore::InSite(name)) {
            format!("<{name}>{REFUSED}</{name}>")
        } else {
            String::new()
        };
        site = site.replace(&format!("{{refused:{name}}}"), &refused_write);
    }
    // A value overwritten later has been read by the site in between.
    let mut resets = String::new();
    for (name, drawn) in [("A", &drawing.a), ("B", &drawing.b)] {
        if drawn.hostile.contains(&Dimension::OverwrittenLater) {
            resets.push_str(&format!("<{name}>{RESET}</{name}>"));
        }
    }
    let later = writes_after_site(
        &resets,
        drawing.rewrite,
        refused.contains(&RefusedBefore::Rewrite),
        &xml_text(&drawing.rewritten.value),
    );
    // The first group's writes as given: `U` as the walk holds it, then
    // (`real`) as MSBuild holds it, which the walk cannot know.
    let first_write = |name: &'static str, drawn: &hostile::Drawn<String>| {
        let refused_write = if refused.contains(&RefusedBefore::FirstWrite(name)) {
            format!("<{name}>{REFUSED}</{name}>")
        } else {
            String::new()
        };
        format!("{refused_write}<{name}>{}</{name}>", xml_text(&drawn.value))
    };
    let writes = format!(
        "{}{}<U>{}</U><U Condition=\"{}\">{}</U><X>{REFUSED}</X>",
        first_write("A", &drawing.a),
        first_write("B", &drawing.b),
        xml_text(&drawing.held.value),
        xml_attribute(UNDECIDED_TRUE),
        xml_text(&drawing.real.value),
    );
    document_text(&writes, &later, &site)
}

/// What a value of the overwritten-later dimension is reset to after the
/// site.
const RESET: &str = "1";

/// The value of `name` (`A` or `B`, first written as `drawn`) that a site
/// reads: the property pass reads the first write; the item pass the last,
/// the rewrite, else the reset, else the first.
fn value_read_at_site(
    item_pass: bool,
    name: &str,
    drawn: &hostile::Drawn<String>,
    rewrite: Option<&str>,
    rewritten: &hostile::Drawn<String>,
) -> hostile::Drawn<String> {
    if item_pass && rewrite == Some(name) {
        rewritten.clone()
    } else if item_pass && drawn.hostile.contains(&Dimension::OverwrittenLater) {
        hostile::Drawn::plain(RESET.to_owned())
    } else {
        drawn.clone()
    }
}

#[test]
fn a_site_reads_the_write_its_pass_sees() {
    let reset = value::alphabet()
        .of(Dimension::OverwrittenLater)
        .next()
        .map(|entry| hostile::Drawn::of(entry).map(|v| v.render("abc")))
        .expect("the alphabet has an overwritten-later value");
    let plain = hostile::Drawn::plain("abc".to_owned());
    let rewritten = hostile::Drawn::plain("2.0".to_owned());
    let read = |item_pass, drawn: &hostile::Drawn<String>, rewrite| {
        value_read_at_site(item_pass, "A", drawn, rewrite, &rewritten).value
    };
    assert_eq!(read(false, &reset, Some("A")), reset.value);
    assert_eq!(read(true, &reset, Some("A")), "2.0");
    assert_eq!(read(true, &reset, Some("B")), RESET);
    assert_eq!(read(true, &reset, None), RESET);
    assert_eq!(read(true, &plain, Some("B")), "abc");
    assert_eq!(read(true, &plain, Some("A")), "2.0");
}

/// What one generated project is made of.
struct Drawing {
    /// The certain properties' values.
    a: hostile::Drawn<String>,
    b: hostile::Drawn<String>,
    /// `U` as the walk holds it, and as MSBuild does.
    held: hostile::Drawn<String>,
    real: hostile::Drawn<String>,
    /// A write of `A` or `B` after the site, of a value of its own: a read of
    /// the item pass (and of `UsingTask`'s pass) is of this value, one of the
    /// property pass of the value before it (#1092).
    rewritten: hostile::Drawn<String>,
    rewrite: Option<&'static str>,
    /// Where the piece goes ([`SITES`]), and the pieces: a text and a
    /// condition.
    template: &'static str,
    body: String,
    gate: String,
}

/// A project drawn from `rng`, at one of `sites`, or `None` where a value it
/// drew carries an `excluded` dimension, before it draws the pieces.
fn draw_project(
    rng: &mut SplitMix64,
    excluded: &BTreeSet<Dimension>,
    sites: &[&'static str],
) -> Option<Drawing> {
    let a = draw_value(rng);
    let b = draw_value(rng);
    let held = draw_value(rng);
    let real = draw_value(rng);
    let rewritten = draw_final_value(rng);
    let rewrite: Option<&'static str> = *rng.pick(&[None, None, Some("A"), Some("B")]);
    let carried = [&a, &b, &held, &real]
        .into_iter()
        .chain(rewrite.map(|_| &rewritten))
        .flat_map(|drawn| drawn.hostile.iter());
    if carried.into_iter().any(|d| excluded.contains(d)) {
        return None;
    }
    // `X` is a write the walk refuses to compute: it holds no value of it.
    let operands = ["A", "B", "U", "X"];
    let template = *rng.pick(sites);
    let body = text(rng, &operands);
    let gate = condition(rng, &operands, 3);
    Some(Drawing {
        a,
        b,
        held,
        real,
        rewritten,
        rewrite,
        template,
        body,
        gate,
    })
}

/// The sites whose text MSBuild reads wherever it evaluates the project: a
/// text under no condition and in no `<Choose>`, at a place MSBuild expands
/// as it evaluates (not an attribute it keeps as written, nor an `Update` or
/// `Remove` spec, which it expands only where an operation applies). The
/// census credits a hostile value only where one of these reads it (#1168).
const TEXTS_MSBUILD_READS: &[&str] = &[
    "<PropertyGroup><R>{t}</R></PropertyGroup>",
    "<ItemGroup><I Include=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\"><M>{t}</M></I></ItemGroup>",
    "<ItemGroup><I Include=\"x\" Exclude=\"{t}\" /></ItemGroup>",
    "<ItemDefinitionGroup><I><M>{t}</M></I></ItemDefinitionGroup>",
    "<ItemDefinitionGroup><I><V>1.0</V><M>{t}$([MSBuild]::VersionLessThan('%(V)', '2.0'))</M></I></ItemDefinitionGroup>",
    "<ItemGroup><I Include=\"x\" V=\"1.0\" M=\"{t}$([MSBuild]::VersionLessThan('%(V)', '2.0'))\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" /><I Update=\"x\" M=\"{t}\" /></ItemGroup>",
    "<ItemGroup><I Include=\"x\" V=\"1.0\"><M>{t}</M></I></ItemGroup>",
];

#[test]
fn every_text_msbuild_reads_is_an_ungated_site_the_generator_draws() {
    for template in TEXTS_MSBUILD_READS {
        assert!(SITES.contains(template), "{template}");
        assert!(template.contains("{t}"), "{template}");
        assert!(
            !template.contains("Condition=") && !template.contains("<Choose"),
            "{template}"
        );
    }
}

/// The properties every generated project is graded at.
const GRADED_NAMES: [&str; 7] = ["A", "B", "U", "X", "R", "After", "Delta"];

/// The target every generated project defines before its site, and
/// `there.props` defines again: the definition MSBuild keeps is the last it
/// reached.
const TARGET: &str = "T";

/// What `there.props`, the file a site may import, holds: a property and a
/// definition of [`TARGET`].
const THERE: &str =
    "<Project><PropertyGroup><Delta>d</Delta></PropertyGroup><Target Name=\"T\" /></Project>";

/// The names the walk doubts that a project's site reads: `U`, which it holds
/// one value of while MSBuild may hold another, `X`, which it refuses to
/// compute, and any name a refused write precedes.
fn doubted_names_read(piece: &str, refused: &[RefusedBefore], rewrite: Option<&str>) -> bool {
    property_references(piece).iter().any(|name| {
        *name == "U"
            || *name == "X"
            || refused.iter().any(|r| match r {
                RefusedBefore::Nothing => false,
                RefusedBefore::FirstWrite(n) | RefusedBefore::InSite(n) => n == name,
                RefusedBefore::Rewrite => rewrite == Some(*name),
            })
    })
}

#[derive(Debug, Default)]
struct ProjectCensus {
    cases: usize,
    /// Projects MSBuild's build rejects: out of the domain.
    msbuild_rejects: usize,
    /// Projects MSBuild's build evaluates, each graded.
    graded: usize,
    /// Rejections the walk claims certain, and possible, of any project.
    certain: usize,
    possible: usize,
    /// Values committed of graded projects, each MSBuild's.
    committed: usize,
    /// Graded projects whose `After` the walk commits.
    committed_after: usize,
    /// Of those, the ones whose site reads a name the walk doubts
    /// ([`doubted_names_read`]).
    committed_beside_a_doubt: usize,
    /// Of those, the ones with a refused write before a clean one.
    committed_after_a_refusal: usize,
    /// Graded projects whose Compile list, reference list and target the walk
    /// publishes as certain.
    certain_compile: usize,
    exact_references: usize,
    exact_targets: usize,
}

/// What grading one project against MSBuild found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Graded {
    /// MSBuild's build rejects it: out of the domain, nothing graded.
    OutOfDomain,
    /// MSBuild's build evaluates it, and every answer the walk publishes as
    /// certain is MSBuild's.
    Exact(Published),
}

/// What the walk published as certain of a project MSBuild evaluates, each
/// item of it graded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Published {
    /// Property values, an exact absence included.
    values: usize,
    /// Whether one of them is `After`'s, the value written after the site.
    after: bool,
    compile: bool,
    references: bool,
    target: bool,
}

/// Grades generated projects against MSBuild, in a directory holding
/// `there.props`.
struct Grader {
    oracle: Oracle,
    _tmp: TempDir,
    project_path: std::path::PathBuf,
}

impl Grader {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
        std::fs::write(dir.join("there.props"), THERE).unwrap();
        Grader {
            oracle: Oracle::spawn(),
            project_path: dir.join("Demo.fsproj"),
            _tmp: tmp,
        }
    }

    /// `xml` graded against MSBuild, with the rejection the walk claims of
    /// it. Panics on a wrong answer: a value, Compile list, reference list
    /// or target definition the walk publishes as certain of a project
    /// MSBuild's build evaluates that is not MSBuild's, or a certain
    /// rejection of a project design-time evaluation evaluates.
    fn grade(&mut self, xml: &str) -> (Graded, Option<RejectionCertainty>) {
        let project_path = &self.project_path;
        std::fs::write(project_path, xml).unwrap();
        let probe = ReadProbe {
            targets: vec![TARGET.to_owned()],
            ..ReadProbe::default()
        };
        let project = borzoi_msbuild::ProjectFile::buffer(project_path, xml)
            .expect("a project path spelt as its full path");
        // What the walk publishes: the product's own evaluation, which the
        // shared helper also holds to the one that asks every query afresh.
        let parsed = parse_fsproj_with_imports(
            &project,
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            None,
        )
        .expect("well-formed");
        // Where it puts the target: a probe of the same walk, which reads its
        // end state and changes nothing in it.
        let (probed, reads) = parse_fsproj_reads(
            &project,
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            None,
            None,
            &probe,
        )
        .expect("well-formed");
        assert!(
            probed == parsed,
            "probing the walk changed its result\n{}",
            elide(xml)
        );
        let describe = || format!("--- xml ---\n{}\n{:#?}", elide(xml), parsed.rejection);
        let certainty = parsed.rejection.as_ref().map(|r| r.certainty);
        // A certain rejection is held to design-time evaluation, which
        // rejects every project a build rejects and more.
        if certainty == Some(RejectionCertainty::Certain) {
            let names: Vec<String> = GRADED_NAMES.map(String::from).to_vec();
            assert!(
                self.oracle
                    .project_design_time(xml, &names, Some(project_path), &[])
                    .is_none(),
                "certain-implies-exact violated: the walk claims MSBuild rejects this project, \
                 and design-time evaluation evaluates it\n{}",
                describe()
            );
        }
        let Some(theirs) = self.oracle.try_evaluated(
            project_path,
            &[],
            &GRADED_NAMES,
            &["Compile", "ProjectReference"],
            &[TARGET],
        ) else {
            return (Graded::OutOfDomain, certainty);
        };
        let mut published = Published::default();
        for name in GRADED_NAMES {
            // An exact absence claims MSBuild defines no such property, as
            // a value claims it defines this one.
            let ours = match parsed.property(name) {
                PropertyRead::Value(value) => Some(value),
                PropertyRead::Unset => None,
                _ => continue,
            };
            published.values += 1;
            published.after |= name == "After";
            assert_eq!(
                ours.as_deref(),
                theirs["properties"][name].as_str(),
                "certain-implies-exact violated for {name}\n{}",
                describe()
            );
        }
        let project_dir = project_path.parent().expect("a project has a directory");
        let identities = |item_type: &str| -> Vec<std::path::PathBuf> {
            theirs["items"][item_type]
                .as_array()
                .expect("the items of each type asked for")
                .iter()
                .map(|item| project_dir.join(item["identity"].as_str().expect("an identity")))
                .collect()
        };
        if !parsed.items_uncertain {
            published.compile = true;
            let ours: Vec<std::path::PathBuf> = parsed
                .items
                .iter()
                .filter(|item| item.kind == borzoi_msbuild::ItemKind::Compile)
                .map(|item| item.include.clone())
                .collect();
            assert_eq!(
                ours,
                identities("Compile"),
                "certain-implies-exact violated for the Compile list\n{}",
                describe()
            );
        }
        let (claim, references) = common::reference_claim(&parsed);
        let ours: Vec<std::path::PathBuf> =
            references.iter().map(|item| item.include.clone()).collect();
        if let Err(why) =
            common::check_reference_claim(claim, &ours, &identities("ProjectReference"))
        {
            panic!("certain-implies-exact violated: {why}\n{}", describe());
        }
        published.references = claim == common::ReferenceClaim::Exact;
        match common::check_target(&reads.targets[TARGET], &theirs["targets"][TARGET]) {
            Ok(exact) => published.target = exact,
            Err(why) => panic!(
                "certain-implies-exact violated for the target {TARGET}: {why}\n{}",
                describe()
            ),
        }
        (Graded::Exact(published), certainty)
    }
}

/// A project MSBuild rejects is out of the domain, whatever the walk
/// publishes of it: a version comparison of `A` with the refused `X`, which
/// MSBuild computes to `bad` and throws on (MSB4184, #1201), where the walk
/// commits `After`. Its twin, with `X` computed to `1.0`, MSBuild evaluates,
/// and is graded.
#[test]
fn a_project_msbuild_rejects_is_out_of_the_domain() {
    let document = |x: &str| {
        document_text(
            &format!("<A>v1.0</A><X>$([System.String]::Copy('{x}'))</X>"),
            "",
            "<PropertyGroup><R>$([MSBuild]::VersionLessThan('$(A)','$(X)'))</R></PropertyGroup>",
        )
    };
    let mut grader = Grader::new();
    let rejected = document("bad");
    let parsed = parse_fsproj_with_imports(
        &borzoi_msbuild::ProjectFile::buffer(&grader.project_path, &rejected).unwrap(),
        &HashMap::new(),
        &common::oracle_environment(),
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        parsed.property("After"),
        PropertyRead::Value("ok".to_owned()),
        "{rejected}"
    );
    assert_eq!(grader.grade(&rejected).0, Graded::OutOfDomain);
    match grader.grade(&document("1.0")).0 {
        Graded::Exact(published) => assert!(published.after, "{published:?}"),
        Graded::OutOfDomain => panic!("MSBuild evaluates the twin"),
    }
}

/// Generate `cases` projects from `rng` and grade each against MSBuild,
/// after every hostile value the sweep draws, each read alone by a text
/// MSBuild reads in each pass ([`HOSTILE_READS`]): so that the census reaches
/// each dimension at a read MSBuild makes, whatever the stream draws.
fn project_sweep(rng: &mut SplitMix64, cases: usize) -> ProjectCensus {
    let census = coverage::open(
        "crates/msbuild/tests/all/rejection_generative_diff.rs",
        "rejection_projects",
        PROJECT_EXCLUDED,
    );
    let excluded: BTreeSet<Dimension> = PROJECT_EXCLUDED.iter().map(|(d, _)| *d).collect();
    let mut grader = Grader::new();
    let mut tally = ProjectCensus::default();
    let plain = |value: &str| hostile::Drawn::plain(value.to_owned());
    for entry in value::alphabet().entries() {
        if excluded.contains(&entry.dimension) {
            continue;
        }
        for template in HOSTILE_READS {
            let drawing = Drawing {
                a: hostile::Drawn::of(entry).map(|v| v.render("abc")),
                b: plain("1"),
                held: plain(""),
                real: plain(""),
                rewritten: plain(""),
                rewrite: None,
                template,
                body: "$(A)".to_owned(),
                gate: String::new(),
            };
            let refused = [RefusedBefore::Nothing];
            let xml = render(&drawing, &refused);
            let graded = grade_drawing(
                &mut grader,
                &census,
                &mut tally,
                &drawing,
                &refused,
                &xml,
                &drawing.body,
            );
            // `$(A)` reads a value as data: MSBuild evaluates every one.
            assert_ne!(
                graded,
                Graded::OutOfDomain,
                "MSBuild rejects a hostile value's plain read:\n{xml}"
            );
        }
    }
    let sites: Vec<&'static str> = SITES.iter().chain(HISTORY_SITES).copied().collect();
    let mut histories = SplitMix64(rng.0 ^ HISTORY_STREAM);
    let mut shapes = SplitMix64(rng.0 ^ SHAPE_STREAM);
    while tally.cases < cases {
        let Some(drawing) = draw_project(rng, &excluded, &sites) else {
            continue;
        };
        tally.cases += 1;
        let refused = draw_refused(&mut histories, &drawing);
        // A `{v}` site's call and rewrites.
        let shape = drawing
            .template
            .contains("{v}")
            .then(|| history_shape(&mut shapes));
        let mut xml = render(&drawing, &refused);
        // Every piece the site holds: a condition, a text, and a `{v}`
        // site's call.
        let mut pieces = String::new();
        for (placeholder, piece) in [("{c}", &drawing.gate), ("{t}", &drawing.body)] {
            if drawing.template.contains(placeholder) {
                pieces.push_str(piece);
            }
        }
        for (placeholder, text) in shape.iter().flatten() {
            xml = xml.replace(placeholder, &xml_attribute(text));
            if *placeholder == "{v}" {
                pieces.push_str(text);
            }
        }
        grade_drawing(
            &mut grader,
            &census,
            &mut tally,
            &drawing,
            &refused,
            &xml,
            &pieces,
        );
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         rejection_generative_diff::project_sweep_fixed_seed",
    );
    tally
}

/// The texts [`project_sweep`] reads each hostile value with, one in the
/// property pass and one in the item pass: a value a later write replaces is
/// read only by the first, before the reset.
const HOSTILE_READS: [&str; 2] = [
    "<PropertyGroup><R>{t}</R></PropertyGroup>",
    "<ItemGroup><I Include=\"{t}\" /></ItemGroup>",
];

#[test]
fn the_hostile_reads_are_texts_msbuild_reads_in_each_pass() {
    assert!(
        HOSTILE_READS
            .iter()
            .all(|template| TEXTS_MSBUILD_READS.contains(template))
    );
    assert_eq!(HOSTILE_READS.map(read_in_item_pass), [false, true]);
}

/// Grade `drawing`, rendered as `xml` with the refused writes `refused`, and
/// count what was graded in `tally` and, where MSBuild reads its hostile
/// values, in `census`.
fn grade_drawing(
    grader: &mut Grader,
    census: &hostile::census::Census,
    tally: &mut ProjectCensus,
    drawing: &Drawing,
    refused: &[RefusedBefore],
    xml: &str,
    pieces: &str,
) -> Graded {
    let (graded, certainty) = grader.grade(xml);
    match certainty {
        Some(RejectionCertainty::Certain) => tally.certain += 1,
        Some(RejectionCertainty::Possible) => tally.possible += 1,
        None => {}
    }
    let published = match graded {
        Graded::OutOfDomain => {
            tally.msbuild_rejects += 1;
            return graded;
        }
        Graded::Exact(published) => published,
    };
    tally.graded += 1;
    tally.committed += published.values;
    tally.certain_compile += usize::from(published.compile);
    tally.exact_references += usize::from(published.references);
    tally.exact_targets += usize::from(published.target);
    if published.after {
        tally.committed_after += 1;
        if doubted_names_read(pieces, refused, drawing.rewrite) {
            tally.committed_beside_a_doubt += 1;
        }
        if refused.iter().any(|r| *r != RefusedBefore::Nothing) {
            tally.committed_after_a_refusal += 1;
        }
    }
    // Credited only where MSBuild reads the value: a text it reads wherever
    // it evaluates the project, of a name the text names, at the write the
    // text's pass sees (#1168).
    if TEXTS_MSBUILD_READS.contains(&drawing.template) {
        let item_pass = read_in_item_pass(drawing.template);
        let read = property_references(&drawing.body);
        let mut hostile: BTreeSet<Dimension> = BTreeSet::new();
        for (name, drawn) in [("A", &drawing.a), ("B", &drawing.b)] {
            if read.contains(&name) {
                let at_site =
                    value_read_at_site(item_pass, name, drawn, drawing.rewrite, &drawing.rewritten);
                hostile.extend(at_site.hostile.iter().copied());
            }
        }
        // MSBuild holds `U`'s second write, which the walk cannot decide.
        if read.contains(&"U") {
            hostile.extend(drawing.real.hostile.iter().copied());
        }
        census.reached(
            &hostile,
            if published.after {
                "commit"
            } else {
                "withdraw"
            },
        );
    }
    graded
}

/// The refused writes a project draws, from a stream of their own: none for
/// half the projects, and otherwise a non-empty set of those it admits. A
/// write whose body reads its own name admits none: there the refused write's
/// value is MSBuild's input, not history.
fn draw_refused(histories: &mut SplitMix64, drawing: &Drawing) -> Vec<RefusedBefore> {
    let reads_itself = |name: &str, value: &str| property_references(value).contains(&name);
    let mut eligible = Vec::new();
    for (name, value) in [("A", &drawing.a.value), ("B", &drawing.b.value)] {
        if !reads_itself(name, value) {
            eligible.push(RefusedBefore::FirstWrite(name));
        }
    }
    if let Some(name) = drawing.rewrite
        && !reads_itself(name, &drawing.rewritten.value)
    {
        eligible.push(RefusedBefore::Rewrite);
    }
    for (name, value) in [("A", &drawing.a.value), ("B", &drawing.b.value)] {
        // A `{v}` site rewrites to a version-shaped value of its own.
        if drawing.template.contains(&format!("{{refused:{name}}}"))
            && (drawing.template.contains("{v}") || !reads_itself(name, value))
        {
            eligible.push(RefusedBefore::InSite(name));
        }
    }
    if eligible.is_empty() || histories.below(2) == 0 {
        return vec![RefusedBefore::Nothing];
    }
    let mask = 1 + histories.below((1usize << eligible.len()) - 1);
    eligible
        .into_iter()
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, refused)| refused)
        .collect()
}

/// [`project_sweep`] at a fixed seed, floored on what it grades: projects
/// MSBuild evaluates, and commits beside a name the walk doubts and after a
/// refused write. The projects MSBuild rejects are counted, and floored, so
/// that the generator keeps drawing the throws it exists for.
#[test]
fn project_sweep_fixed_seed() {
    let mut rng = SplitMix64(0x1009_0b5e_55ed);
    let tally = project_sweep(&mut rng, 1_500);
    eprintln!("rejection project sweep: {tally:?}");
    // About half of what the seed grades: 957 projects graded, 711 rejected,
    // `After` committed in 756, 331 of them beside a doubted name and 308
    // after a refused write; 615 certain Compile lists of three items, 728
    // exact reference lists, 746 exact targets.
    assert!(tally.graded >= 450, "{tally:?}");
    assert!(tally.msbuild_rejects >= 350, "{tally:?}");
    assert!(tally.committed_after >= 350, "{tally:?}");
    assert!(tally.committed_beside_a_doubt >= 150, "{tally:?}");
    assert!(tally.committed_after_a_refusal >= 150, "{tally:?}");
    assert!(tally.certain_compile >= 300, "{tally:?}");
    assert!(tally.exact_references >= 350, "{tally:?}");
    assert!(tally.exact_targets >= 350, "{tally:?}");
}

/// Fresh-seed twin of [`project_sweep_fixed_seed`].
#[test]
#[ignore = "fresh-seed soak; run it when touching the rejection judgement"]
fn project_sweep_soak() {
    let (seed, cases) = soak_parameters("rejection project", 10_000);
    let mut rng = SplitMix64(seed);
    let tally = project_sweep(&mut rng, cases);
    eprintln!("rejection project soak: {tally:?}");
}

/// A condition's operand the walk does not model, on a name it holds no value
/// of, graded against MSBuild (#1352): where MSBuild evaluates the project,
/// every value the walk commits is MSBuild's, and a project MSBuild rejects
/// is out of the domain. `B` is refused two ways: an item metadata reference
/// in a property body, and a function the walk does not model. Each cell
/// pins whether MSBuild's build rejects it, so that the grid's claim about
/// MSBuild is MSBuild's, and whether the walk commits `After` there, so that
/// the grid shows the walk still committing where MSBuild evaluates.
#[test]
fn an_unmodelled_operand_on_a_refused_name_is_graded() {
    /// A pinned verdict: whether MSBuild rejects the project, and whether the
    /// walk commits `After`.
    type Pin = (bool, bool);
    const REJECTED: Pin = (true, false);
    /// A condition, pinned in the property pass and in the item pass.
    const CONDITIONS: &[(&str, Pin, Pin)] = &[
        // `String.Contains` throws on a null argument, whatever its receiver.
        ("'$(B.Contains(null))'", REJECTED, REJECTED),
        // Beside a modelled throw on `B`, which a long `B` avoids.
        ("'$(B[9])$(B.Contains(null))'", REJECTED, REJECTED),
        // After a modelled throw on `B` in the same chain, which a `B` with
        // a second field gets past.
        (
            "'$(B.Split(`;`)[1].Contains(null))' == ''",
            REJECTED,
            REJECTED,
        ),
        ("'$(B.Contains(NULL))' <= '1'", REJECTED, REJECTED),
        ("'$(B.Contains(null))' == ''", REJECTED, REJECTED),
        ("!(true And '$(B.Contains(null))')", REJECTED, REJECTED),
        ("'$(B.Contains(null))' == '' Or true", REJECTED, REJECTED),
        // `U` is empty as the walk holds it, `yes` as MSBuild does, and then
        // MSBuild expands both sides.
        ("'$(U)' == 'a$(B.Contains(null))'", REJECTED, REJECTED),
        // A modelled function that never throws: the walk commits.
        ("'$(B.Contains(`ab`))' == 'x'", (false, true), (false, true)),
        // One the walk does not model, which throws only on a short `B`:
        // the walk declines.
        ("'$(B.Substring(2))' == 'x'", (false, false), (false, false)),
    ];
    const WRITES: &[&str] = &["%(M)", "$([System.String]::Copy('abc'))"];
    /// Each site, and whether the item pass evaluates its condition.
    const GRID_SITES: &[(&str, bool)] = &[
        (
            "<PropertyGroup><R Condition=\"{c}\">x</R></PropertyGroup>",
            false,
        ),
        (
            "<PropertyGroup Condition=\"{c}\"><R>x</R></PropertyGroup>",
            false,
        ),
        (
            "<ItemGroup><I Include=\"x\" Condition=\"{c}\" /></ItemGroup>",
            true,
        ),
    ];
    let mut grader = RefusedGrader::new();
    let mut failures = Vec::new();
    for (condition, property_pass, item_pass) in CONDITIONS {
        for write in WRITES {
            for (template, in_item_pass) in GRID_SITES {
                let (rejects, commits) = if *in_item_pass {
                    item_pass
                } else {
                    property_pass
                };
                let site = template.replace("{c}", &xml_attribute(condition));
                let cell = grader.grade_document(refused_document("1", write, &site));
                let mut wrong = cell.wrong();
                if cell.theirs.is_none() != *rejects {
                    wrong.push(format!(
                        "MSBuild rejects it: {}, pinned {rejects}",
                        cell.theirs.is_none()
                    ));
                }
                if cell.committed() != *commits {
                    wrong.push(format!(
                        "the walk commits: {}, pinned {commits}",
                        cell.committed()
                    ));
                }
                if !wrong.is_empty() {
                    failures.push(cell.describe(&wrong));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The look past a throw on a refused `B` reads every other name as the walk
/// holds it, an intrinsic's implicit read among them: the one-argument
/// `GetPathOfFileAbove` reads `MSBuildThisFileDirectory`, which the chain does
/// not name. With `B` some value tried (`x`), the chain returns, so the throw
/// on the held `""` is left to the values `B` may hold, and the walk commits
/// the project MSBuild evaluates.
#[test]
fn the_look_past_a_throw_keeps_an_intrinsics_implicit_read() {
    let mut grader = RefusedGrader::new();
    std::fs::write(grader.project_path.with_file_name("markerx"), "").unwrap();
    let site = format!(
        "<PropertyGroup><R Condition=\"{}\">x</R></PropertyGroup>",
        xml_attribute("'$([MSBuild]::GetPathOfFileAbove(`markerx`).Split(`#$(B)`)[1])' == ''")
    );
    let cell = grader.grade_document(refused_document(
        "1",
        "$([System.String]::Copy('x'))",
        &site,
    ));
    assert!(cell.theirs.is_some(), "{}", cell.describe(&[]));
    assert!(cell.committed(), "{}", cell.describe(&[]));
    assert!(cell.wrong().is_empty(), "{}", cell.describe(&cell.wrong()));
}

/// The project [`RefusedGrader`] grades: `A` certain, holding `a`; `B`
/// written as `b`; `U` empty, then `yes` under a gate the walk cannot decide;
/// the items, then `site`.
fn refused_document(a: &str, b: &str, site: &str) -> String {
    format!(
        "<Project>\n  <PropertyGroup><A>{}</A><B>{b}</B><U></U><U Condition=\"{}\">yes</U>\
         </PropertyGroup>\n  {ITEMS}\n  {site}\n  \
         <PropertyGroup><After>ok</After></PropertyGroup>\n</Project>\n",
        xml_text(a),
        xml_attribute(UNDECIDED_TRUE),
    )
}

/// Grades a project whose site reads a refused `B` against MSBuild.
struct RefusedGrader {
    oracle: Oracle,
    _tmp: TempDir,
    project_path: std::path::PathBuf,
}

/// One graded project.
struct RefusedCell {
    xml: String,
    rejection: Option<borzoi_msbuild::Rejection>,
    ours: Vec<(String, String)>,
    /// MSBuild's build evaluation, `None` where it rejects the project.
    theirs: Option<HashMap<String, String>>,
    /// Whether design-time evaluation evaluates it, which a certain rejection
    /// is held to.
    design_time_evaluates: bool,
}

const REFUSED_NAMES: [&str; 5] = ["A", "B", "U", "R", "After"];

impl RefusedGrader {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
        RefusedGrader {
            oracle: Oracle::spawn(),
            project_path: dir.join("Demo.fsproj"),
            _tmp: tmp,
        }
    }

    fn grade_document(&mut self, xml: String) -> RefusedCell {
        std::fs::write(&self.project_path, &xml).unwrap();
        let parsed = parse_fsproj_with_imports(
            &borzoi_msbuild::ProjectFile::buffer(&self.project_path, &xml).unwrap(),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            None,
        )
        .expect("well-formed");
        let ours = REFUSED_NAMES
            .iter()
            .filter_map(|name| match parsed.property(name) {
                PropertyRead::Unset => Some(((*name).to_owned(), String::new())),
                read => read.value().map(|v| ((*name).to_owned(), v.to_owned())),
            })
            .collect();
        let names = REFUSED_NAMES.map(String::from);
        let both = self
            .oracle
            .project_both(&xml, &names, Some(&self.project_path), &[]);
        RefusedCell {
            xml,
            rejection: parsed.rejection,
            ours,
            theirs: both.build,
            design_time_evaluates: both.design_time.is_some(),
        }
    }
}

impl RefusedCell {
    fn committed(&self) -> bool {
        self.ours.iter().any(|(name, _)| name == "After")
    }

    /// What certain-implies-exact finds wrong in a project MSBuild evaluates:
    /// a value committed that is not MSBuild's, or a certain rejection of a
    /// project design-time evaluation evaluates.
    fn wrong(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        if self.design_time_evaluates
            && self.rejection.as_ref().map(|r| r.certainty) == Some(RejectionCertainty::Certain)
        {
            wrong.push("the walk claims MSBuild rejects it, and MSBuild evaluates it".to_owned());
        }
        if let Some(theirs) = &self.theirs {
            for (name, value) in &self.ours {
                if theirs.get(name) != Some(value) {
                    wrong.push(format!(
                        "the walk committed {name} = {value:?}, MSBuild {:?}",
                        theirs.get(name)
                    ));
                }
            }
        }
        wrong
    }

    fn describe(&self, wrong: &[String]) -> String {
        format!("{}\n{}\n{:#?}", wrong.join("\n"), self.xml, self.rejection)
    }
}

/// That the evaluation `sites` describe ([`published_sites`]) noted no
/// construct's cause twice: one construct noted by both walks and adopted as
/// if new, or noted twice by the second. A document none of whose files two
/// import points both walk has no other way to note a construct twice.
fn assert_no_site_twice(sites: &[Vec<String>], describe: &dyn Fn() -> String) {
    let [sites] = sites else {
        panic!("one evaluation published: {sites:?}");
    };
    let mut seen = BTreeSet::new();
    let twice: Vec<&String> = sites.iter().filter(|site| !seen.insert(*site)).collect();
    assert!(
        twice.is_empty(),
        "a construct's cause noted twice: {twice:?}\n{}",
        describe()
    );
}

/// #1164's review: in content the walk does not take, no value is tried for
/// a name the walk holds no value of (`X`, a refused write MSBuild computes to
/// `Debug`). Beside one the content may write (`B`, under a gate on `A`),
/// held at its value from before the content, what a value tried for `X` does
/// proves nothing of the build. So a condition there is judged on the values
/// held, and a throw there on the value held of `X` is a site though
/// MSBuild's value does not throw (`'$(X[0])' == 'D'`, `Debug`'s `D`): MSBuild
/// evaluates the project, and the walk declines it, whether or not a refused
/// write precedes `A`'s (#1200).
#[test]
fn untaken_content_tries_no_value_for_a_name() {
    let mut oracle = Oracle::spawn();
    let tmp = TempDir::new().unwrap();
    let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let project_path = dir.join("Demo.fsproj");
    let names = vec!["After".to_owned()];
    let document = |refused: bool| {
        let refused = if refused {
            format!("<A>{REFUSED}</A>")
        } else {
            String::new()
        };
        format!(
            "<Project>\n  <PropertyGroup><B></B><X>{REFUSED}</X>{refused}<A>z</A></PropertyGroup>\n  \
             <PropertyGroup Condition=\"{}\"><B Condition=\"{}\">bad</B>\
             <R Condition=\"{}\">r</R></PropertyGroup>\n  \
             <PropertyGroup><After>ok</After></PropertyGroup>\n</Project>\n",
            xml_attribute(UNDECIDED_TRUE),
            xml_attribute("'$(A)' == 'off'"),
            xml_attribute("'$(X[0])' == 'D'"),
        )
    };
    for refused in [false, true] {
        let declined = document(refused);
        assert!(
            oracle
                .project_design_time(&declined, &names, Some(&project_path), &[])
                .is_some(),
            "MSBuild evaluates the row:\n{declined}"
        );
        let parsed = parse_fsproj_with_imports(
            &borzoi_msbuild::ProjectFile::buffer(&project_path, &declined).unwrap(),
            &HashMap::new(),
            &HashMap::new(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            parsed.rejection.as_ref().map(|r| r.certainty),
            Some(RejectionCertainty::Possible),
            "{declined}"
        );
        assert!(!parsed.property("After").is_exact(), "{declined}");
    }
}

/// The table the oracle's `eval` evaluates against, which writes each value
/// as a property's text: text of whitespace alone is no text to MSBuild
/// (`'$(B)' == ''` is true for `B` written as a space; probed,
/// msbuild-condition-oracle, SDK 10.0.401).
fn property_map<'a>(pairs: impl IntoIterator<Item = &'a (String, String)>) -> PropertyMap {
    let mut map = PropertyMap::new();
    for (name, value) in pairs {
        let blank = value.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
        map.insert(name.as_str(), if blank { "" } else { value.as_str() });
    }
    map
}

#[derive(Debug, Default)]
struct JudgeCensus {
    cases: usize,
    /// Conditions judged unable to throw where an operand reached on certain
    /// values had no boolean: MSBuild evaluated them without throwing.
    never_though_unevaluated: usize,
    /// Conditions judged to throw perhaps, past an operand the walk does not
    /// model on certain values, where MSBuild threw on those values.
    maybe_on_certain_values_threw: usize,
    /// Conditions judged to throw whatever the uncertain values hold.
    certainly: usize,
}

/// The hostile values the condition-level sweep cannot carry: an
/// `expression`-bearing value is one only a property write expands, and the
/// sweep hands the evaluator values, not writes.
const JUDGE_EXCLUDED: &[(Dimension, &str)] = &[
    (
        Dimension::SelfSetProperty,
        "a reference in a value is expanded only by a property write; the project sweep reaches it",
    ),
    (
        Dimension::ReadsTheBuild,
        "a property function in a value is expanded only by a property write; the project sweep \
         reaches it",
    ),
    (
        Dimension::OverwrittenLater,
        "a condition is evaluated against one table, with no later write; the project sweep \
         reaches it",
    ),
];

/// `judge` held to MSBuild under every assignment of the uncertain names from
/// [`GRADED`], certain names holding hostile values: its value is MSBuild's
/// wherever MSBuild gives one; [`Throws::Never`] means MSBuild throws under no
/// assignment, whatever operand had no boolean on certain values; and
/// [`Throws::Certainly`] means it throws under every one.
fn classified_judgement_sweep(rng: &mut SplitMix64, cases: usize) -> JudgeCensus {
    let census = coverage::open(
        "crates/msbuild/tests/all/rejection_generative_diff.rs",
        "judge_operands",
        JUDGE_EXCLUDED,
    );
    let excluded: BTreeSet<Dimension> = JUDGE_EXCLUDED.iter().map(|(d, _)| *d).collect();
    let mut oracle = Oracle::spawn();
    let mut tally = JudgeCensus::default();
    let uncertain = |name: &str| ["U", "V"].iter().any(|u| u.eq_ignore_ascii_case(name));
    while tally.cases < cases {
        let a = draw_value(rng);
        let b = draw_value(rng);
        if a.hostile
            .iter()
            .chain(&b.hostile)
            .any(|d| excluded.contains(d))
        {
            continue;
        }
        let condition = condition(rng, &["A", "B", "U", "V"], 3);
        // Credited only for the names the condition reads: a value it never
        // reads reaches nothing.
        let reads = property_references(&condition);
        let hostile: BTreeSet<Dimension> = [("A", &a), ("B", &b)]
            .into_iter()
            .filter(|(name, _)| reads.iter().any(|read| read == name))
            .flat_map(|(_, drawn)| drawn.hostile.iter().copied())
            .collect();
        let certain = vec![("A".to_owned(), a.value), ("B".to_owned(), b.value)];
        // The values the walk holds for the uncertain names, which a sound
        // judgement never reads.
        let held: Vec<(String, String)> = ["U", "V"]
            .iter()
            .filter_map(|name| rng.pick(GRADED).map(|v| (name.to_string(), v.to_string())))
            .collect();
        let judged = judge(
            &condition,
            &property_map(certain.iter().chain(&held)),
            &uncertain,
        );
        // On certain values alone, the uncertain names as held: whether an
        // operand the walk does not model was reached.
        let on_held = judge(
            &condition,
            &property_map(certain.iter().chain(&held)),
            &|_| false,
        );
        tally.cases += 1;
        let held_of = |name: &str| {
            held.iter()
                .find(|(held_name, _)| held_name == name)
                .map(|(_, value)| value.as_str())
        };
        let (mut threw_on_held, mut held_value) = (false, false);
        for u in GRADED {
            for v in GRADED {
                let mut props = certain.clone();
                props.extend(u.map(|u| ("U".to_string(), u.to_string())));
                props.extend(v.map(|v| ("V".to_string(), v.to_string())));
                let is_held = *u == held_of("U") && *v == held_of("V");
                let evaluated = oracle.eval(&condition, &props);
                threw_on_held |= is_held && evaluated.is_none();
                match evaluated {
                    Some(value) => {
                        held_value = true;
                        assert!(
                            judged.value.is_none_or(|judged| judged == value),
                            "{condition}: judged {judged:?}, MSBuild gives {value} under {props:?}"
                        );
                        assert_ne!(
                            judged.throws,
                            Throws::Certainly,
                            "{condition}: MSBuild gives {value} under {props:?}"
                        );
                    }
                    None => {
                        assert_ne!(
                            judged.throws,
                            Throws::Never,
                            "{condition}: judged {judged:?}, and MSBuild throws under {props:?}"
                        );
                    }
                }
            }
        }
        tally.never_though_unevaluated +=
            usize::from(judged.throws == Throws::Never && judged.unevaluated && held_value);
        // On the held values `on_held` judged, MSBuild threw: under that one
        // assignment, not any.
        tally.maybe_on_certain_values_threw +=
            usize::from(on_held.throws == Throws::Maybe && on_held.unevaluated && threw_on_held);
        tally.certainly += usize::from(judged.throws == Throws::Certainly);
        let verdict = match judged.throws {
            Throws::Never => "never",
            Throws::Maybe => "maybe",
            Throws::Certainly => "certainly",
        };
        census.reached(&hostile, verdict);
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         rejection_generative_diff::classified_judgement_sweep_fixed_seed",
    );
    tally
}

/// [`classified_judgement_sweep`] at a fixed seed.
#[test]
fn classified_judgement_sweep_fixed_seed() {
    let mut rng = SplitMix64(0x1009_c1a5_51f1);
    let tally = classified_judgement_sweep(&mut rng, 600);
    eprintln!("classified judgement sweep: {tally:?}");
    assert!(tally.never_though_unevaluated >= 5, "{tally:?}");
    assert!(tally.maybe_on_certain_values_threw >= 20, "{tally:?}");
    assert!(tally.certainly >= 20, "{tally:?}");
}

/// Fresh-seed twin of [`classified_judgement_sweep_fixed_seed`].
#[test]
#[ignore = "fresh-seed soak; run it when touching condition.rs"]
fn classified_judgement_sweep_soak() {
    let (seed, cases) = soak_parameters("classified judgement", 5_000);
    let mut rng = SplitMix64(seed);
    let tally = classified_judgement_sweep(&mut rng, cases);
    eprintln!("classified judgement soak: {tally:?}");
}

/// What an entry of a guarded import's list names on disk.
#[derive(Clone, Copy, Debug)]
enum GuardedEntry {
    /// A file that loads.
    Loads,
    /// A file MSBuild cannot load (malformed XML).
    Malformed,
    /// Nothing.
    Missing,
    /// A directory, which `Exists` sees and no import loads.
    Directory,
    /// A file that loads, spelled with a trailing slash, which names a
    /// directory to `Exists` and to the import.
    Slashed,
    /// A file that loads, spelled after an escaped `\` (`%5c`), which decodes
    /// after MSBuild has asked whether the path is rooted.
    Escaped,
}

impl GuardedEntry {
    const ALL: [GuardedEntry; 6] = [
        GuardedEntry::Loads,
        GuardedEntry::Malformed,
        GuardedEntry::Missing,
        GuardedEntry::Directory,
        GuardedEntry::Slashed,
        GuardedEntry::Escaped,
    ];
}

/// Every guarded import over a list of one or two entries of each kind
/// ([`GuardedEntry`]), its `Exists` guard spelled as the import or with each
/// `\` respelled, behind a conjunct the walk cannot decide that MSBuild takes
/// true or false, before the guard or after it, on the import or on an
/// `<ImportGroup>` around it: each held certain-implies-exact
/// against MSBuild. Where MSBuild evaluates the project, the walk claims no
/// certain rejection and commits MSBuild's value; a project it rejects is out
/// of the domain. And it
/// must commit where the import loads every entry, or where a guard spelled
/// as the import is false (an entry missing, or a file spelled as a
/// directory): wherever MSBuild takes the undecided conjunct, the project
/// evaluates.
#[test]
fn guarded_import_lists_are_judged_as_msbuild_judges_them() {
    let mut oracle = Oracle::spawn();
    let tmp = TempDir::new().unwrap();
    let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
    // Each list's entries in a directory of their own, one file per position.
    let spell = |kind: GuardedEntry, list: usize, at: usize| -> String {
        std::fs::create_dir_all(dir.join(format!("d{list}"))).unwrap();
        let name = format!("d{list}/e{at}.props");
        let path = dir.join(&name);
        match kind {
            GuardedEntry::Loads | GuardedEntry::Slashed | GuardedEntry::Escaped => {
                std::fs::write(&path, "<Project />").unwrap();
            }
            GuardedEntry::Malformed => std::fs::write(&path, "<Project>").unwrap(),
            GuardedEntry::Missing => {}
            GuardedEntry::Directory => std::fs::create_dir(&path).unwrap(),
        }
        match kind {
            GuardedEntry::Slashed => format!("{name}/"),
            GuardedEntry::Escaped => format!("%5c{name}"),
            _ => name,
        }
    };
    let mut lists: Vec<Vec<GuardedEntry>> = GuardedEntry::ALL.iter().map(|k| vec![*k]).collect();
    for a in GuardedEntry::ALL {
        for b in GuardedEntry::ALL {
            lists.push(vec![a, b]);
        }
    }
    let project_path = dir.join("Demo.fsproj");
    let names = vec!["After".to_owned()];
    let (mut graded, mut rejected, mut committed) = (0usize, 0usize, 0usize);
    for (index, kinds) in lists.iter().enumerate() {
        let entries: Vec<String> = kinds
            .iter()
            .enumerate()
            .map(|(at, kind)| spell(*kind, index, at))
            .collect();
        let list = entries.join(";");
        let loads = kinds.iter().all(|kind| matches!(kind, GuardedEntry::Loads));
        let exists = kinds.iter().all(|kind| {
            matches!(
                kind,
                GuardedEntry::Loads
                    | GuardedEntry::Malformed
                    | GuardedEntry::Directory
                    | GuardedEntry::Escaped
            )
        });
        for guard in [list.clone(), list.replace('/', "\\")] {
            // Where the walk must commit, whatever MSBuild makes of the
            // conjunct it cannot decide.
            // An escaped `\` leaves the guard undecided, which the walk
            // declines whatever the other entries say.
            let escaped = kinds
                .iter()
                .any(|kind| matches!(kind, GuardedEntry::Escaped));
            let own_guard_false = guard == list && !exists && !escaped;
            for (gate, grouped) in [
                format!("'É' == 'é' And Exists('{guard}')"),
                format!("Exists('{guard}') And 'É' == 'é'"),
                format!("'É' == 'Ê' And Exists('{guard}')"),
            ]
            .into_iter()
            .flat_map(|gate| [(gate.clone(), false), (gate, true)])
            {
                // On the import, or on an `<ImportGroup>` around it, which
                // MSBuild evaluates before the group's imports run.
                let import = if grouped {
                    format!(
                        "  <ImportGroup Condition=\"{gate}\">\n    <Import Project=\"{list}\" />\n  \
                         </ImportGroup>\n"
                    )
                } else {
                    format!("  <Import Project=\"{list}\" Condition=\"{gate}\" />\n")
                };
                let xml = format!(
                    "<Project>\n{import}  <PropertyGroup><After>ok</After></PropertyGroup>\n\
                     </Project>\n"
                );
                let theirs = oracle.project(&xml, &names, Some(&project_path), &[]);
                let parsed = parse_fsproj_with_imports(
                    &borzoi_msbuild::ProjectFile::buffer(&project_path, &xml).unwrap(),
                    &HashMap::new(),
                    &HashMap::new(),
                    None,
                    None,
                )
                .unwrap();
                let ours = parsed.property("After");
                // The lists are literal, so a group's guard asks of the
                // import's path what its own would.
                let must_commit = loads || own_guard_false;
                let context = format!("{kinds:?}, guard {guard:?}\n{xml}");
                graded += 1;
                assert!(
                    !must_commit || matches!(ours, PropertyRead::Value(_)),
                    "the project evaluates wherever MSBuild takes the gate, but we decline \
                     {ours:?}: {context}"
                );
                match theirs {
                    None => rejected += 1,
                    Some(values) => {
                        assert!(
                            parsed
                                .rejection
                                .as_ref()
                                .is_none_or(|r| r.certainty != RejectionCertainty::Certain),
                            "MSBuild evaluates the project, but we reject it: {context}"
                        );
                        if let PropertyRead::Value(value) = &ours {
                            committed += 1;
                            assert_eq!(
                                Some(value),
                                values.get("After"),
                                "certain-implies-exact: {context}"
                            );
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "guarded import lists: {graded} graded, {rejected} MSBuild rejects, {committed} we commit"
    );
    // Both outcomes are drawn, and commits are graded: a walk that withdrew
    // every project, or a fixture MSBuild rejected wholesale, would pass the
    // contract.
    assert!(
        rejected > 0 && committed > 0,
        "{rejected} rejected, {committed} committed"
    );
}

/// The blocks [`second_walk_site_sweep`] composes documents from: the
/// refused-then-rebound history of `P` and clean writes, sites only the first
/// walk finds, only the second, and both, a `<Choose>` whose course the two
/// walks take apart, a group only the first walk defers, a file
/// (`other.props`, holding a site) the two walks load through different
/// imports, two files (`x.props`, `y.props`) failing one import at one span,
/// a file failing an import that the walks reach through two spellings of
/// its directory (`sub/z.props`, `SUB/z.props`, one file where the file
/// system folds case), one cause in two texts of an element, and texts
/// reached for certain whose throws the two walks name apart (`$(P[9])` in
/// the second, holding the refused `P` at its final value, the certain
/// `$(S[9])` in the first), which is where a second walk adopts a site once
/// both walks judge an arm's names on the values they hold (#1164).
const SITE_BLOCKS: &[&str] = &[
    "<PropertyGroup><P>@(J)</P><P>z</P></PropertyGroup>",
    "<PropertyGroup><P>@(J)</P><P></P></PropertyGroup>",
    "<PropertyGroup><P>abc</P></PropertyGroup>",
    "<Choose><When Condition=\"'$(P)' == 'off' And '$(S[9])' != ''\"><PropertyGroup><W>1</W></PropertyGroup></When><Otherwise><PropertyGroup><W>2</W></PropertyGroup></Otherwise></Choose>",
    "<Choose><When Condition=\"'É' == 'é'\"><PropertyGroup><P>abcdefghijkl</P></PropertyGroup><ItemGroup><I Include=\"$(P[9])\" /></ItemGroup></When></Choose>",
    "<ItemGroup><K Include=\"$(S[9])\" /></ItemGroup>",
    "<ItemGroup><K Include=\"$(P[9])\" /></ItemGroup>",
    "<PropertyGroup><T>$(S[9])</T></PropertyGroup>",
    "<Choose><When Condition=\"'É' == 'é'\"><Choose><When Condition=\"'$(P)' == 'off'\"><ItemGroup><I Include=\"x\" /></ItemGroup></When></Choose></When></Choose>",
    "<Choose><When Condition=\"'É' == 'é'\"><PropertyGroup><Q>nope</Q></PropertyGroup><ItemGroup><I Include=\"$([MSBuild]::VersionLessThan('$(P)v1.0','$(Q)'))\" /></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"'É' == 'é'\"><PropertyGroup><P>abcdefghijkl</P></PropertyGroup><ItemGroup><I Include=\"$(P[9])$(S[9])\" Exclude=\"$(S[9])\" /></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"'$(P)' == 'off' And '$(S[9])' != ''\"><PropertyGroup><W>1</W></PropertyGroup></When><Otherwise><PropertyGroup><F>other.props</F></PropertyGroup></Otherwise></Choose><Import Project=\"$(F)\" Condition=\"'$(F)' != ''\" /><Import Project=\"other.props\" />",
    "<Choose><When Condition=\"'$(P)' == 'off' And '$(S[9])' != ''\"><PropertyGroup><W>1</W></PropertyGroup></When><Otherwise><PropertyGroup><G>x.props</G></PropertyGroup></Otherwise></Choose><Import Project=\"$(G)\" Condition=\"'$(G)' != ''\" /><Import Project=\"y.props\" />",
    "<Choose><When Condition=\"'$(P)' == 'off' And '$(S[9])' != ''\"><PropertyGroup><W>1</W></PropertyGroup></When><Otherwise><PropertyGroup><H>SUB/z.props</H></PropertyGroup></Otherwise></Choose><Import Project=\"$(H)\" Condition=\"'$(H)' != ''\" /><Import Project=\"sub/z.props\" />",
    "<Choose><When Condition=\"'É' == 'é'\"><PropertyGroup><P>abcdefghijkl</P><Q>nope</Q></PropertyGroup><ItemGroup><I Include=\"$([MSBuild]::VersionLessThan('$(P)v1.0','$(Q)'))$([MSBuild]::VersionLessThan('nope','$(Q)'))\" Exclude=\"$([MSBuild]::VersionLessThan('nope','$(Q)'))\" /></ItemGroup></When></Choose>",
    "<PropertyGroup><P>@(J)</P><P>z</P></PropertyGroup><ItemGroup><K Include=\"$(P[9])$(S[9])\" Exclude=\"$(P[9])\" /></ItemGroup>",
    "<PropertyGroup><P>@(J)</P><P>z</P><T>$(P[9])$(S[9])</T></PropertyGroup>",
];

/// What [`second_walk_site_sweep`] compared.
#[derive(Debug, Default)]
struct SiteSweepCensus {
    cases: usize,
    /// Cases whose evaluation adopted a site from its second walk.
    adopted: usize,
    /// Rejection diagnostics compared, over the entry forms.
    sites: usize,
}

/// A site is one construct, however the two walks' courses part and
/// wherever the construct's file stands (#1153). Each case composes two to
/// six [`SITE_BLOCKS`] and evaluates them in the entry project and, behind an
/// `<Import>`, in an imported file, whose constructs share one published span.
/// Per case:
///
/// - neither form notes a construct's cause twice
///   ([`assert_no_site_twice`]): one construct noted by both walks and
///   adopted as if new;
/// - the imported form notes the same causes as the entry form, as many
///   times each: a construct of an imported file matched to another by their
///   shared published span would be lost there.
///
/// No oracle is asked.
fn second_walk_site_sweep(rng: &mut SplitMix64, cases: usize) -> SiteSweepCensus {
    let tmp = TempDir::new().unwrap();
    let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let project_path = dir.join("Demo.fsproj");
    std::fs::write(
        dir.join("other.props"),
        "<Project><ItemGroup><K Include=\"$(S[9])\" /></ItemGroup></Project>",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    // `SUB/` reaches `sub/` on every host: a case-folding file system folds
    // it, and elsewhere a link spells it.
    #[cfg(unix)]
    if borzoi_msbuild::observed::host_fs::symlink_metadata(dir.join("SUB")).is_err() {
        std::os::unix::fs::symlink(dir.join("sub"), dir.join("SUB")).unwrap();
    }
    for parent in ["x.props", "y.props", "sub/z.props"] {
        std::fs::write(
            dir.join(parent),
            "<Project><Import Project=\"missing.props\" /></Project>",
        )
        .unwrap();
    }
    let environment = HashMap::new();
    let walk = |xml: &str| {
        parse_fsproj_with_imports(
            &borzoi_msbuild::ProjectFile::buffer(&project_path, xml)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &environment,
            None,
            None,
        )
        .expect("well-formed")
    };
    let causes = |parsed: &borzoi_msbuild::ParsedProject| -> Vec<String> {
        let mut causes: Vec<String> = parsed
            .diagnostics
            .iter()
            .filter_map(|d| match &d.kind {
                borzoi_msbuild::DiagnosticKind::Rejected { cause }
                | borzoi_msbuild::DiagnosticKind::MayBeRejected { cause } => {
                    Some(format!("{cause:?}"))
                }
                _ => None,
            })
            .collect();
        causes.sort();
        causes
    };
    let prefix = "<PropertyGroup><S>a</S><Q>bad</Q></PropertyGroup><ItemGroup><J Include=\"1.0\" /></ItemGroup>";
    let mut census = SiteSweepCensus::default();
    for _ in 0..cases {
        let count = 2 + rng.below(5);
        let blocks: String = (0..count).map(|_| *rng.pick(SITE_BLOCKS)).collect();
        let entry_xml = format!("<Project>{prefix}{blocks}</Project>");
        std::fs::write(
            dir.join("inner.props"),
            format!("<Project>{blocks}</Project>"),
        )
        .unwrap();
        let imported_xml = format!("<Project>{prefix}<Import Project=\"inner.props\" /></Project>");
        let ((entry, adopted), entry_published) =
            published_sites(|| second_walk_sites(|| walk(&entry_xml)));
        let (imported, imported_published) = published_sites(|| walk(&imported_xml));
        census.cases += 1;
        census.adopted += usize::from(!adopted.is_empty());
        census.sites += causes(&entry).len();
        assert_no_site_twice(&entry_published, &|| entry_xml.clone());
        assert_no_site_twice(&imported_published, &|| imported_xml.clone());
        assert_eq!(
            causes(&entry),
            causes(&imported),
            "the entry project and the imported file note different sites\n{entry_xml}\n\
             entry: {:#?}\nimported: {:#?}",
            entry.diagnostics,
            imported.diagnostics
        );
    }
    census
}

/// [`second_walk_site_sweep`] at a fixed seed.
#[test]
fn second_walk_site_sweep_fixed_seed() {
    let mut rng = SplitMix64(0x1153_517e);
    let census = second_walk_site_sweep(&mut rng, 1_500);
    eprintln!("second walk site sweep: {census:?}");
    assert!(census.adopted > 100, "{census:?}");
}

/// Fresh-seed twin of [`second_walk_site_sweep_fixed_seed`].
#[test]
#[ignore = "fresh-seed soak; run it when touching the rejection judgement"]
fn second_walk_site_sweep_soak() {
    let (seed, cases) = soak_parameters("second walk sites", 20_000);
    let mut rng = SplitMix64(seed);
    let census = second_walk_site_sweep(&mut rng, cases);
    eprintln!("second walk site soak: {census:?}");
}
