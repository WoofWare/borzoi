//! Generated projects whose conditions, property bodies and item texts read
//! hostile values, names the walk is not sure of, and property functions it
//! does not model or that throw, held to MSBuild certain-implies-exact over the
//! facets a consumer reads: the property table, the Compile list, the reference
//! list and the property the define set is made of.
//!
//! Each project holds two properties the walk is sure of (`A`, `B`, each a
//! plain or a hostile value, `borzoi_oracle_harness::hostile`), one it holds one
//! value of and MSBuild perhaps another (`U`), and one it refuses to compute
//! (`X`), with a refused write perhaps before a clean one of the same name. A
//! generated condition or text stands at one of [`SITES`], each a position
//! MSBuild reads one in, some of them in content the walk does not take, and
//! `A` or `B` is perhaps written again after it, which the item pass reads and
//! the property pass does not. A file the walk cannot tell the project imports
//! perhaps comes before it all.
//!
//! Every project is one whose MSBuild answer is a function of the document: no
//! value reads the clock or the process ([`EXCLUDED`]), so each evaluation of
//! one answers alike. Many of them MSBuild rejects, which is out of domain
//! (`crates/msbuild/AGENTS.md`): they are counted, and nothing the walk says of
//! them is graded. What is claimed is that where MSBuild evaluates the project,
//! each value the walk commits is MSBuild's, and the walk does not claim MSBuild
//! rejects it.
//!
//! Not claimed: how often the walk commits a value the generated piece decides
//! (`gate_axis_agreement_grid` has what it must commit); how a certain define
//! list is split, which the crate's unit tests hold, MSBuild handing back a
//! property decoded; an item list MSBuild names a NUL in, which goes ungraded
//! ([`Theirs::compile`]); and an item's metadata (`M`, `V`), which the walk does
//! not publish.

use crate::common;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::LazyLock;

use borzoi_msbuild::PropertyRead;
use borzoi_oracle_harness::hostile::{self, Dimension, coverage, name, value};
use borzoi_verdict::Verdict;
use common::{Oracle, SplitMix64, parse_fsproj_with_imports, soak_parameters};
use tempfile::TempDir;

/// A gate the walk cannot decide and that MSBuild evaluates, without
/// throwing, to true: an equality whose case folding the walk does not model.
const UNDECIDED_TRUE: &str = "'É' == 'é'";
/// [`UNDECIDED_TRUE`]'s false twin.
const UNDECIDED_FALSE: &str = "'É' == 'Ê'";

/// The body of `X`, a write the walk refuses to compute (a function it does
/// not model), so that it holds no value of `X`; MSBuild holds `Debug`.
const REFUSED: &str = "$([System.String]::Copy('Debug'))";

/// The plain values a property is drawn from, and the plain value a hostile
/// one is rendered around.
const PLAIN: &[&str] = &["", "1", "2.0", "abc", "true", "a;b", "1.2.3", "x;y;z"];

/// What a value of the overwritten-later dimension is reset to after the site.
const RESET: &str = "1";

/// The names every project's site may read.
const READ: &[&str] = &["A", "B", "U", "X"];

/// The properties graded.
const GRADED: &[&str] = &[
    "A",
    "B",
    "U",
    "X",
    "R",
    "After",
    "Delta",
    "DefineConstants",
    "Missing",
];

/// What the census excludes, and why.
const EXCLUDED: &[(Dimension, &str)] = &[
    (
        Dimension::ReadsTheBuild,
        "a value of the clock or the process is no function of the document, so no one answer is MSBuild's",
    ),
    (
        Dimension::NonUtf8,
        "a property value is text: no project spells bytes that are not UTF-8 (`name::as_text`)",
    ),
];

/// Which hostile values a write may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writes {
    /// All of them, one that a later write is to put back included.
    Any,
    /// Those of a property's last write.
    Last,
}

/// The hostile values a property is drawn from, but [`EXCLUDED`]'s, each
/// rendered around `plain`: the library's values, and its file names, as the
/// items' paths are made of these properties. A name XML cannot hold is left
/// out.
fn alphabet(plain: &str, writes: Writes) -> Vec<hostile::Entry<String>> {
    let values = value::alphabet()
        .entries()
        .iter()
        .filter(|entry| writes == Writes::Any || entry.value.write == value::Write::Final)
        .map(|entry| hostile::Entry {
            dimension: entry.dimension,
            value: entry.value.render(plain),
            why: entry.why,
        });
    let stem = if plain.is_empty() { "a" } else { plain };
    let in_xml = |c: char| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..);
    values
        .chain(name::as_text(stem, ".fs"))
        .filter(|entry| entry.value.chars().all(in_xml))
        .filter(|entry| {
            EXCLUDED
                .iter()
                .all(|(excluded, _)| entry.dimension != *excluded)
        })
        .collect()
}

/// A property value: plain, or, half the time in a project that mixes hostile
/// values in (`mixes`), a hostile one of a property's last write, with the
/// dimensions it carries.
fn draw_value(rng: &mut SplitMix64, mixes: bool) -> hostile::Drawn<String> {
    // The alphabet around each plain value, rendered once: some of its entries
    // are long.
    static ALPHABETS: LazyLock<Vec<Vec<hostile::Entry<String>>>> = LazyLock::new(|| {
        PLAIN
            .iter()
            .map(|plain| alphabet(plain, Writes::Last))
            .collect()
    });
    let index = rng.below(PLAIN.len());
    let plain = PLAIN[index];
    if mixes && rng.below(2) == 0 {
        // A value a later write puts back is a witness's alone: only there is
        // it sure to be read before its reset.
        hostile::Drawn::of(rng.pick(&ALPHABETS[index]))
    } else {
        hostile::Drawn::plain(plain.to_owned())
    }
}

/// A chain of one to three steps on a name, mixing indexers, `Split`, string
/// members (some the walk models, some not) and their arguments.
fn chain(rng: &mut SplitMix64, names: &[&str]) -> String {
    const STEPS: &[&str] = &[
        ".Split(\";\")",
        ".Split(`;`)",
        "[0]",
        "[1]",
        "[3]",
        "[9]",
        ".Contains({arg})",
        ".IndexOf({arg})",
        ".StartsWith({arg})",
        ".Replace({arg}, `x`)",
        ".Length",
        ".Trim()",
        ".ToUpper()",
        ".Substring(1)",
        ".TrimStart(vV)",
    ];
    const ARGS: &[&str] = &[
        "null", "NULL", "\"ab\"", "`;`", "\"$(A)\"", "\"$(B)\"", "\"%(M)\"",
    ];
    let mut chain = format!("$({}", rng.pick(names));
    for _ in 0..=rng.below(3) {
        chain.push_str(&rng.pick(STEPS).replace("{arg}", rng.pick(ARGS)));
    }
    chain.push(')');
    chain
}

/// An operand naming one of `names`: a literal, a reference, or a property
/// function, modelled or not, that may throw on its receiver.
fn operand(rng: &mut SplitMix64, names: &[&str]) -> String {
    let name = *rng.pick(names);
    let other = *rng.pick(names);
    match rng.below(34) {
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
        31 => format!("'$({name}.Split(\";\")[1].Length)'"),
        32 => format!("'a{}'", chain(rng, names)),
        _ => format!("'{}'", chain(rng, names)),
    }
}

/// A condition over `names`: comparisons of every form that can throw,
/// coerced scalars, built-ins, nested under `!`, `And` and `Or`.
fn condition(rng: &mut SplitMix64, names: &[&str], depth: u32) -> String {
    if depth == 0 || rng.below(3) == 0 {
        return match rng.below(10) {
            0 => rng.pick(&["true", "false"]).to_string(),
            1 => operand(rng, names),
            2 => format!("HasTrailingSlash({})", operand(rng, names)),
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
            4 => format!("Exists({})", operand(rng, names)),
            _ => format!(
                "{} {} {}",
                operand(rng, names),
                rng.pick(&["==", "!=", "<", "<=", ">", ">="]),
                operand(rng, names)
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

/// A property body or item text over `names`: text around operands'
/// expressions.
fn text(rng: &mut SplitMix64, names: &[&str]) -> String {
    // The operand's quotes are a condition's; a body takes the text.
    let piece = |rng: &mut SplitMix64| operand(rng, names).trim_matches('\'').to_owned();
    match rng.below(3) {
        0 => piece(rng),
        1 => format!("a{}b", piece(rng)),
        _ => format!("{};{}", piece(rng), piece(rng)),
    }
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        // Written raw, a reader makes a line feed of it.
        .replace('\r', "&#13;")
}

fn xml_attribute(s: &str) -> String {
    xml_text(s).replace('"', "&quot;")
}

/// Items every generated project declares before its site: `J`, which a
/// function's argument names as an item list (`@(J)`), and `I`, which the
/// values of the item-expression dimension name (`@(I)`, `@(I->…)`).
const ITEMS: &str = "<ItemGroup><J Include=\"1.0\" /><I Include=\"i\" /></ItemGroup>";

/// The item types a site's `{I}` is: the two whose lists are graded.
const ITEM_TYPES: &[&str] = &["Compile", "ProjectReference"];

/// Where a generated piece goes: `{c}` a condition, `{t}` a text, `{I}` an item
/// type.
const SITES: &[&str] = &[
    "<PropertyGroup><R Condition=\"{c}\">x</R></PropertyGroup>",
    "<PropertyGroup Condition=\"{c}\"><R>x</R></PropertyGroup>",
    "<PropertyGroup><R>{t}</R></PropertyGroup>",
    "<PropertyGroup><R Condition=\"UNDECIDED_TRUE\">{t}</R></PropertyGroup>",
    "<PropertyGroup><R Condition=\"UNDECIDED_FALSE\">{t}</R></PropertyGroup>",
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><R>{t}</R></PropertyGroup>",
    "<PropertyGroup Condition=\"false\"><R>{t}</R></PropertyGroup>",
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><R Condition=\"{c}\">x</R></PropertyGroup>",
    "<ItemGroup><{I} Include=\"x\" Condition=\"{c}\" /></ItemGroup>",
    "<ItemGroup Condition=\"{c}\"><{I} Include=\"x\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"{t}\" /></ItemGroup>",
    "<ItemGroup Condition=\"false\"><{I} Include=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\"><M>{t}</M></{I}></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\"><M Condition=\"{c}\">m</M></{I}></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\" Exclude=\"{t}\" /></ItemGroup>",
    "<ItemDefinitionGroup><{I}><M>{t}</M></{I}></ItemDefinitionGroup>",
    // Metadata MSBuild substitutes before it calls a function on it.
    "<ItemDefinitionGroup><{I}><V>1.0</V><M>{t}$([MSBuild]::VersionLessThan('%(V)', '2.0'))</M></{I}></ItemDefinitionGroup>",
    "<ItemGroup><{I} Include=\"x\" V=\"1.0\" M=\"{t}$([MSBuild]::VersionLessThan('%(V)', '2.0'))\" /></ItemGroup>",
    // Metadata MSBuild expands only where an update applies.
    "<ItemGroup><{I} Update=\"nothere\" M=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\" /><{I} Update=\"x\" M=\"{t}\" /></ItemGroup>",
    // Each operation's attributes, on its own item and on others'.
    "<ItemGroup><{I} Include=\"x\" /><{I} Remove=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Update=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\" /><{I} Remove=\"@(J)\" MatchOnMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Remove=\"@(J)\" MatchOnMetadata=\"M\" MatchOnMetadataOptions=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\" MatchOnMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Update=\"x\" MatchOnMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\" KeepMetadata=\"{t}\" /></ItemGroup>",
    "<ItemGroup><{I} Include=\"x\" V=\"1.0\"><M>{t}</M></{I}></ItemGroup>",
    "<Import Project=\"there.props\" Condition=\"{c}\" />",
    "<Choose><When Condition=\"{c}\"><PropertyGroup><R>x</R></PropertyGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_FALSE\" /><When Condition=\"{c}\" /></Choose>",
    // Content the walk does not take: a write then a read on one path, and a
    // write in one branch beside a read in its sibling, items and conditions
    // alike (what the walk judges there it judges with those names unknown).
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><A>1</A><R>{t}</R></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><Choose><When Condition=\"UNDECIDED_FALSE\"><PropertyGroup><A>abcdefghijklmnop</A></PropertyGroup></When><Otherwise><ItemGroup><{I} Include=\"{t}\" /></ItemGroup></Otherwise></Choose></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><Choose><When Condition=\"UNDECIDED_FALSE\"><PropertyGroup><B>abcdefghijklmnop</B></PropertyGroup></When><Otherwise><ItemGroup Condition=\"{c}\"><{I} Include=\"x\" /></ItemGroup></Otherwise></Choose></When></Choose>",
    // An arm the walk does not take, whose items MSBuild evaluates in its item
    // pass, against the final table, a write after the `<Choose>` included
    // (#1092).
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><ItemGroup><{I} Include=\"x\" Condition=\"{c}\" /></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><ItemGroup><{I} Include=\"x\"><M>{t}</M></{I}></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_FALSE\" /><Otherwise><ItemGroup><{I} Include=\"{t}\" /></ItemGroup></Otherwise></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemGroup Condition=\"{c}\"><{I} Include=\"x\" /></ItemGroup></When></Choose>",
    // Writes and reads of the define set.
    "<PropertyGroup><DefineConstants Condition=\"{c}\">$(DefineConstants);D</DefineConstants></PropertyGroup>",
    "<PropertyGroup><DefineConstants>$(DefineConstants);{t}</DefineConstants></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemGroup><{I} Include=\"x\"><M Condition=\"{c}\">{t}</M></{I}></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemGroup><{I} Include=\"x\" /><{I} Update=\"x\" Condition=\"{c}\"><M>{t}</M></{I}></ItemGroup></When></Choose>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>1</A></PropertyGroup><ItemDefinitionGroup><{I} Condition=\"{c}\"><M>{t}</M></{I}></ItemDefinitionGroup></When></Choose>",
    // A write in content the walk does not take of a value a function throws
    // on, beside writes of names a later group rewrites (to their first
    // values), each perhaps after a refused write of its name, and a text
    // there reading them all: which names the walk holds none of moves with
    // the history, and MSBuild's throw rests on the written value whatever
    // they hold (#1164). Read by the item pass, and by the property pass.
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>abc</A><B>abc</B><U>nope</U></PropertyGroup><ItemGroup><{I} Include=\"{t}\" /></ItemGroup></When></Choose><PropertyGroup><A>{a}</A><B>{b}</B></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><A>abc</A><B>abc</B><U>nope</U></PropertyGroup><ItemGroup><{I} Include=\"x\" Condition=\"{c}\" /></ItemGroup></When></Choose><PropertyGroup><A>{a}</A><B>{b}</B></PropertyGroup>",
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><A>abc</A><U>nope</U><R>{t}</R></PropertyGroup><PropertyGroup><A>{a}</A></PropertyGroup>",
    // A write gated on a name with a refused history, in content the walk
    // does not take, then a read of the written name: where MSBuild skips
    // the write, the read sees the name's earlier value (#1164's comments).
    "<PropertyGroup Condition=\"UNDECIDED_TRUE\"><B Condition=\"'$(A)' == 'off'\">abcdefghijkl</B><R>{t}</R></PropertyGroup>",
    "<Choose><When Condition=\"UNDECIDED_TRUE\"><PropertyGroup><B Condition=\"'$(A)' == 'off'\">abcdefghijkl</B></PropertyGroup><ItemGroup><{I} Include=\"{t}\" /></ItemGroup></When></Choose>",
];

/// A file the walk cannot tell the project imports ([`HIDDEN_IMPORT`]), and
/// MSBuild does: a write of a name the walk has seen, one of a name it has not,
/// and an item of each graded list.
const HIDDEN: &str = "<Project><PropertyGroup><A>hidden</A><Missing>1</Missing></PropertyGroup>\
<ItemGroup><Compile Include=\"hidden.fs\" /><ProjectReference Include=\"hidden.fsproj\" /></ItemGroup></Project>";

/// The import of [`HIDDEN`], before the site in some projects: what the walk
/// holds after it may be stale, and a name it holds unset may be set.
const HIDDEN_IMPORT: &str = "<Import Project=\"hidden.props\" Condition=\"UNDECIDED_TRUE\" />";

/// One generated project.
struct Drawn {
    xml: String,
    hostile: BTreeSet<Dimension>,
}

/// `name` written as `drawn`, perhaps after a refused write of it: a history
/// MSBuild does not see, and the walk keeps a mark of.
fn write(rng: &mut SplitMix64, name: &str, drawn: &hostile::Drawn<String>) -> String {
    let refused = if rng.below(4) == 0 {
        format!("<{name}>{REFUSED}</{name}>")
    } else {
        String::new()
    };
    format!("{refused}<{name}>{}</{name}>", xml_text(&drawn.value))
}

/// A condition for a site: half the time a plain comparison of one name with a
/// value names are drawn from, which the value of that name alone decides, and
/// perhaps a connective whose other side may decide it first.
fn gate(rng: &mut SplitMix64) -> String {
    if rng.below(2) == 0 {
        return condition(rng, READ, 3);
    }
    let compare = |rng: &mut SplitMix64| {
        format!(
            "'$({})' {} '{}'",
            rng.pick(READ),
            rng.pick(&["==", "!="]),
            rng.pick(PLAIN)
        )
    };
    let first = compare(rng);
    match rng.below(4) {
        0 => format!("{first} And {}", compare(rng)),
        1 => format!("{first} Or {}", compare(rng)),
        _ => first,
    }
}

/// The project of `before`, the first writes of its properties, the generated
/// `site`, perhaps after `hidden`, and `after`, the writes that follow it.
fn project(before: &str, hidden: &str, site: &str, after: &str) -> String {
    format!(
        "<Project>\n  <PropertyGroup>{before}</PropertyGroup>\n  {ITEMS}\n  \
         <ItemGroup><Compile Include=\"first.fs\" /><ProjectReference Include=\"first.fsproj\" /></ItemGroup>\n  {hidden}\n  \
         {site}\n  <ItemGroup><Compile Include=\"last.fs\" /></ItemGroup>\n  \
         <PropertyGroup><After>ok</After>{after}</PropertyGroup>\n</Project>\n"
    )
}

/// One project for each entry of the hostile alphabet, and a plain one, so that
/// what the census owes is reached whatever the random projects draw. `A` holds
/// the value; `R` reads it in the property pass, and only then is a value that
/// is to be put back reset; and the item lists are made of what it holds last.
fn witnesses() -> Vec<Drawn> {
    let entries = alphabet("abc", Writes::Any);
    std::iter::once(hostile::Drawn::plain("abc".to_owned()))
        .chain(entries.iter().map(hostile::Drawn::of))
        .map(|drawn| {
            let after = if drawn.hostile.contains(&Dimension::OverwrittenLater) {
                format!("<A>{RESET}</A>")
            } else {
                String::new()
            };
            Drawn {
                xml: project(
                    &format!("<A>{}</A>", xml_text(&drawn.value)),
                    "",
                    "<PropertyGroup><R>$(A)</R></PropertyGroup><ItemGroup>\
                     <Compile Include=\"$(A)\" /><ProjectReference Include=\"$(A)\" /></ItemGroup>",
                    &after,
                ),
                hostile: drawn.hostile.into_iter().collect(),
            }
        })
        .collect()
}

/// A text for a site: half the time one or two plain reads, whose values alone
/// decide it.
fn body(rng: &mut SplitMix64) -> String {
    if rng.below(2) == 0 {
        return text(rng, READ);
    }
    let read = |rng: &mut SplitMix64| {
        format!("{}$({})", rng.pick(&["", "a", "d/", "../"]), rng.pick(READ))
    };
    let first = read(rng);
    match rng.below(3) {
        0 => format!("{first};{}", read(rng)),
        _ => first,
    }
}

fn draw(rng: &mut SplitMix64) -> Drawn {
    let mixes = hostile::mixes(rng.next());
    let (a, b) = (draw_value(rng, mixes), draw_value(rng, mixes));
    let (held, real) = (draw_value(rng, mixes), draw_value(rng, mixes));
    let rewritten = draw_value(rng, mixes);
    let rewrite = *rng.pick(&[None, None, Some("A"), Some("B")]);
    let (body, gate) = (body(rng), gate(rng));
    // A site that writes `R` writes the define set instead, half the time.
    let written = *rng.pick(&["R", "DefineConstants"]);
    let site = rng
        .pick(SITES)
        .replace("<R>", &format!("<{written}>"))
        .replace("<R ", &format!("<{written} "))
        .replace("</R>", &format!("</{written}>"))
        .replace("{I}", rng.pick(ITEM_TYPES))
        .replace("{a}", &xml_text(&a.value))
        .replace("{b}", &xml_text(&b.value))
        .replace("UNDECIDED_TRUE", &xml_attribute(UNDECIDED_TRUE))
        .replace("UNDECIDED_FALSE", &xml_attribute(UNDECIDED_FALSE));
    let hidden = if rng.below(5) == 0 {
        HIDDEN_IMPORT.replace("UNDECIDED_TRUE", &xml_attribute(UNDECIDED_TRUE))
    } else {
        String::new()
    };
    let mut hostile = BTreeSet::new();
    for drawn in [&a, &b, &held, &real] {
        hostile.extend(drawn.hostile.iter().copied());
    }
    let before = format!(
        "{}{}{}<U Condition=\"{}\">{}</U><X>{REFUSED}</X>",
        write(rng, "A", &a),
        write(rng, "B", &b),
        write(rng, "U", &held),
        xml_attribute(UNDECIDED_TRUE),
        xml_text(&real.value),
    );
    let mut after = String::new();
    if let Some(name) = rewrite {
        after.push_str(&write(rng, name, &rewritten));
        hostile.extend(rewritten.hostile.iter().copied());
    }
    let site = site
        .replace("{c}", &xml_attribute(&gate))
        .replace("{t}", &xml_attribute(&body));
    Drawn {
        xml: project(&before, &hidden, &site, &after),
        hostile,
    }
}

/// What the sweep saw: the projects, those MSBuild evaluates, and how many of
/// those the walk commits each facet of.
#[derive(Debug, Default)]
struct Tally {
    cases: usize,
    evaluated: usize,
    after: usize,
    compile: usize,
    references: usize,
    defines: usize,
}

/// MSBuild's evaluation of one project.
struct Theirs {
    /// [`GRADED`]'s values: `None` where MSBuild holds no such property, which
    /// is not `Some("")`.
    properties: HashMap<&'static str, Option<String>>,
    /// The `FullPath`s of each graded list, as MSBuild spells them, or `None`
    /// where an item of it names a NUL: MSBuild keeps such an item and throws
    /// making its `FullPath`, so there is no path to grade.
    compile: Option<Vec<String>>,
    references: Option<Vec<String>>,
}

/// MSBuild's evaluation of `xml` as the file at `path`, or `None` where it
/// rejects the project.
fn evaluate(oracle: &mut Oracle, path: &Path, xml: &str) -> Option<Theirs> {
    std::fs::write(path, xml).unwrap();
    let evaluated =
        oracle.try_evaluated(path, &[], GRADED, &["Compile", "ProjectReference"], &[])?;
    let mut full_paths = |item_type: &str| {
        let named_nul = evaluated["items"][item_type]
            .as_array()
            .expect("the oracle answers for every requested item type")
            .iter()
            .any(|item| {
                item["identity"]
                    .as_str()
                    .expect("an identity")
                    .contains('\0')
            });
        (!named_nul).then(|| {
            oracle
                .items(xml, path, item_type, &[])
                .expect("MSBuild evaluates this project")
        })
    };
    Some(Theirs {
        compile: full_paths("Compile"),
        references: full_paths("ProjectReference"),
        properties: GRADED
            .iter()
            .map(|name| {
                let value = evaluated["properties"][*name].as_str().map(str::to_owned);
                (*name, value)
            })
            .collect(),
    })
}

/// The [`witnesses`], then `cases` random projects, each graded.
fn sweep(seed: u64, cases: usize) -> Tally {
    let census = coverage::open(
        "crates/msbuild/tests/all/fsproj_hostile_text_generative_diff.rs",
        "hostile_texts",
        EXCLUDED,
    );
    let mut rng = SplitMix64(seed);
    let mut oracle = Oracle::spawn();
    let tmp = TempDir::new().unwrap();
    // In a directory of its own, so that a wildcard under `..` lists nothing
    // another test makes.
    let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path())
        .unwrap()
        .join("project");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("there.props"),
        "<Project><PropertyGroup><Delta>d</Delta></PropertyGroup></Project>",
    )
    .unwrap();
    std::fs::write(dir.join("hidden.props"), HIDDEN).unwrap();
    let path = dir.join("Demo.fsproj");
    let mut tally = Tally::default();
    let mut failures: Vec<String> = Vec::new();
    let drawn = witnesses()
        .into_iter()
        .chain(std::iter::from_fn(|| Some(draw(&mut rng))).take(cases));
    for Drawn { xml, hostile } in drawn {
        tally.cases += 1;
        let Some(theirs) = evaluate(&mut oracle, &path, &xml) else {
            continue;
        };
        tally.evaluated += 1;
        let parsed = parse_fsproj_with_imports(
            &borzoi_msbuild::ProjectFile::buffer(&path, &xml).expect("a full path"),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            // The resolver the LSP passes: without it every list with an
            // `Exclude` or a wildcard declines.
            Some(&borzoi_msbuild::glob_resolver::resolve),
        )
        .expect("well-formed");
        let mut wrong = Vec::new();
        if let Some(rejection) = &parsed.rejection {
            wrong.push(format!("we claim MSBuild rejects it: {rejection:?}"));
        }
        for name in GRADED {
            let ours = match parsed.property(name) {
                PropertyRead::Value(value) => Some(value),
                PropertyRead::Unset => None,
                PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => continue,
            };
            let theirs = &theirs.properties[name];
            if ours != *theirs {
                wrong.push(format!("$({name}): ours {ours:?}, MSBuild's {theirs:?}"));
            }
        }
        let after = parsed.property("After").value().is_some();
        tally.after += usize::from(after);
        let spelt = |item: &borzoi_msbuild::ResolvedItem| {
            let path = item.include.to_str().expect("a UTF-8 path");
            path.to_owned()
        };
        if let (false, Some(compile)) = (parsed.items_uncertain, &theirs.compile) {
            tally.compile += 1;
            let ours: Vec<String> = parsed
                .items
                .iter()
                .filter(|item| item.kind == borzoi_msbuild::ItemKind::Compile)
                .map(spelt)
                .collect();
            if ours != *compile {
                wrong.push(format!("@(Compile): ours {ours:?}, MSBuild's {compile:?}"));
            }
        }
        if let Some(references) = &theirs.references {
            let (claim, ours) = common::reference_claim(&parsed);
            tally.references += usize::from(claim == common::ReferenceClaim::Exact);
            let ours: Vec<String> = ours.iter().map(spelt).collect();
            if let Err(how) = common::check_reference_claim(claim, &ours, references) {
                wrong.push(how);
            }
        }
        // The property the list is made of: a certain list claims the walk's own
        // value of it is MSBuild's.
        if let Verdict::Certain(_) = parsed.define_constants() {
            tally.defines += 1;
            let ours = parsed.properties.get("DefineConstants");
            let theirs = theirs.properties["DefineConstants"].as_ref();
            if ours != theirs {
                wrong.push(format!(
                    "a certain define list is made of {ours:?}, MSBuild's $(DefineConstants) \
                     is {theirs:?}"
                ));
            }
        }
        census.reached(&hostile, if after { "commit" } else { "withdraw" });
        if !wrong.is_empty() {
            failures.push(format!("{}\n{xml}", wrong.join("\n")));
        }
    }
    eprintln!("hostile texts: {tally:?}");
    assert!(
        failures.is_empty(),
        "{} of {} projects MSBuild evaluates are answered wrongly:\n{}",
        failures.len(),
        tally.evaluated,
        failures[..failures.len().min(12)].join("\n=====\n")
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         fsproj_hostile_text_generative_diff::hostile_texts_commit_only_msbuilds_values",
    );
    tally
}

#[test]
fn hostile_texts_commit_only_msbuilds_values() {
    let tally = sweep(0x1779_c0de, 3000);
    // A sweep that graded a facet nowhere would hold it to nothing.
    assert!(tally.evaluated >= 1500, "{tally:?}");
    for committed in [tally.after, tally.compile, tally.references, tally.defines] {
        assert!(committed >= 500, "{tally:?}");
    }
}

/// Fresh-seed twin of [`hostile_texts_commit_only_msbuilds_values`];
/// `BORZOI_MSBUILD_SOAK_SEED` reproduces a run.
#[test]
#[ignore = "soak: run with --ignored; BORZOI_MSBUILD_SOAK_SEED reproduces"]
fn soak_hostile_texts() {
    let (seed, cases) = soak_parameters("fsproj_hostile_text_generative_diff", 3000);
    sweep(seed, cases);
}
