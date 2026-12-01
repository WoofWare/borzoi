//! Generative differential: **certainty implies exactness** for the F#
//! compile order.
//!
//! `fsproj_msbuild_diff` pins a handful of hand-written compile-order fixtures;
//! this harness generates small projects plus a synthetic SDK, evaluates each
//! with our walker, and — whenever we claim `items_uncertain == false` — diffs
//! our ordered Compile list against the order MSBuild hands the compiler. That
//! order is not the evaluated `@(Compile)`: F#'s `FSharpSourceCodeCompileOrder`
//! target re-sorts the evaluated items by their `CompileOrder` metadata into
//! five buckets around the explicit `CompileBefore`/`CompileAfter` lists, and
//! drops an item whose `CompileOrder` names no bucket. So the oracle *runs* the
//! target (the `targetItems` op), in-process and resident, and reads back the
//! Compile list it leaves.
//!
//! The target is the SDK's own: its text is lifted, at test time, out of the
//! `Microsoft.FSharp.Targets` installed beside the MSBuild the oracle runs, and
//! written into the synthetic SDK's `Sdk.targets`. Importing that whole file
//! instead would drag `Microsoft.Common.targets` in after it; the target reads
//! nothing but the three item lists, so the lifted copy runs exactly as it runs
//! in a real build.
//!
//! The synthetic SDK is imported through the `Sdk` attribute on both sides —
//! the oracle's default SDK resolver is pointed at it (`--sdks-path`) — so our
//! walker treats its groups as SDK groups, as it does a real SDK's. Each case
//! gets an SDK of its own name, so no resolution or file can be served from an
//! earlier case.
//!
//! ## The generated space
//!
//! Stages F0–F4 of `docs/completed/compile-item-fidelity-plan.md`:
//!
//! - literal and `$(…)`-valued includes across `Compile`, `CompileBefore` and
//!   `CompileAfter`;
//! - each file in one of several spellings — bare,
//!   `$(MSBuildProjectDirectory)`-rooted, `./`, `sub/../`, `.\`, lower case,
//!   a trailing `/` —
//!   in includes and `Update` targets alike. An `Update` matches the full path
//!   ignoring case, so `Update="a.fs"` moves an item `A.fs`, though on this
//!   host the two spellings name different files;
//! - `CompileOrder` metadata on includes and on metadata-only
//!   `<Compile Update>`s, as an attribute, as conditioned child elements, and
//!   through a property, including a value in another case and a value naming
//!   no bucket;
//! - defined- and undefined-property conditions;
//! - property and item groups interleaved across `Sdk.props`, the project and
//!   `Sdk.targets`;
//! - `Update` specs that name one file twice, under any two spellings, or
//!   carry an escaped fragment (`%41.fs`) after a literal one: stage F3. Those
//!   are where MSBuild's lazy evaluator abandons batching part-way through a
//!   spec and strands the fragments before (`LazyItemEvaluator.ComputeItems`
//!   removes them under their written text, not their key), so they apply
//!   again to items `Include`d after the `Update`. The evaluator declines
//!   them, and the oracle sees the bug wherever it changes the order;
//! - in a sweep of its own (`update_batches_match_msbuild`), runs of
//!   consecutive `Update`s whose fragments repeat across specs, each
//!   `Update` and each group perhaps under a gate MSBuild skips, the walk
//!   cannot decide, or the walk takes on an untrusted or inexact read, in
//!   spellings that are and are not their own key (`:`-bearing ones, which
//!   MSBuild keys as written, among them), under an ASCII and a non-ASCII
//!   project directory: the batch of `Update`s the walk follows across
//!   elements, by its keys and its operations. A commit there is held to the
//!   design-time evaluation's order too, which batches a condition-false
//!   `Update` a build skips.
//!
//! Two of the files carry characters MSBuild escapes (a space and a `;`), so
//! escapes meet every other dimension at once (stage F4). Escape spellings in
//! general (padding, `%25`, splices of escaped values) are the escape
//! generative differential's.
//!
//! Inputs come from a proptest runner with its persisted-failure file, so a
//! divergence shrinks to a small witness and reproduces.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

mod common;

use crate::common::parse_fsproj_with_imports;
use borzoi_msbuild::{ParsedProject, SdkPaths, SdkResolution, SdkResolveError};
use common::Oracle;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};

// ---------------------------------------------------------------------------
// Fixture model. Everything renders from small index pools so shrinking is
// meaningful and the XML stays well-formed by construction.
// ---------------------------------------------------------------------------

/// Source files, as MSBuild text spells them (escaped): the last two name
/// `S p.fs` and `S;q.fs`, so escapes meet the spellings, `Update` matching
/// and batching (stage F4). Distinct under case folding, so no two can collide
/// in MSBuild's case-insensitive batching of `Update` targets.
const FILES: [&str; 7] = ["A.fs", "B.fs", "C.fs", "D.fs", "E.fs", "S p.fs", "S%3bq.fs"];

const PROP_NAMES: [&str; 3] = ["Src", "Pair", "Order"];

/// `CompileOrder` values: the five buckets, two in another case
/// (`WithMetadataValue` compares ignoring case), and one naming no bucket,
/// which the target drops from the compile list altogether.
const ORDERS: [&str; 10] = [
    "CompileFirst",
    "CompileBefore",
    "",
    "CompileAfter",
    "CompileLast",
    "compilelast",
    "COMPILEBEFORE",
    "Middle",
    // The SDK's order target compares the escaped value as written, so
    // neither of these is in any bucket.
    " CompileFirst ",
    "Compile%46irst",
];

/// A property value.
#[derive(Debug, Clone, Copy)]
enum PropValue {
    File(usize),
    /// Two *distinct* files, `;`-separated, so the value is an item list and
    /// an `Update` through it never names one file twice.
    Pair(usize, usize),
    Order(usize),
    /// `$(Name)`: a reference to another property.
    Ref(usize),
}

impl PropValue {
    fn render(self) -> String {
        match self {
            PropValue::File(i) => FILES[i].to_string(),
            PropValue::Pair(a, b) => format!("{};{}", FILES[a], FILES[b]),
            PropValue::Order(i) => ORDERS[i].to_string(),
            PropValue::Ref(i) => format!("$({})", PROP_NAMES[i]),
        }
    }
}

/// A `Condition` attribute. `Switch` is always defined (`true`, first in
/// `Sdk.props`) so the `SwitchEq` variants evaluate cleanly; `NeverSet` is never
/// written, so both `Undef*` variants lean on an undefined property.
#[derive(Debug, Clone, Copy)]
enum Cond {
    None,
    SwitchEq(bool),
    UndefEmpty,
    UndefEqTrue,
    /// A gate the walk cannot decide and MSBuild can: `'É' == 'é'` is true
    /// under MSBuild's ordinal case folding, and the walk models none.
    Undecided(bool),
    /// A gate the walk takes on an untrusted true: `Flip` is `on` unless an
    /// undecided write (true in MSBuild) made it `off` ([`Group::Flip`]).
    Flipped,
    /// A gate on a toolset property MSBuild sets: `'$(MSBuildStartupDirectory)'
    /// == ''` is false there, and a walk that reads the property inexactly
    /// must not take the gate as decided.
    ToolsetEmpty,
}

impl Cond {
    fn render(self) -> String {
        match self {
            Cond::None => String::new(),
            Cond::SwitchEq(want) => format!(" Condition=\"'$(Switch)' == '{want}'\""),
            Cond::UndefEmpty => " Condition=\"'$(NeverSet)' == ''\"".to_string(),
            Cond::UndefEqTrue => " Condition=\"'$(NeverSet)' == 'true'\"".to_string(),
            Cond::Undecided(true) => " Condition=\"'É' == 'é'\"".to_string(),
            Cond::Undecided(false) => " Condition=\"'É' != 'é'\"".to_string(),
            Cond::Flipped => " Condition=\"'$(Flip)' == 'on'\"".to_string(),
            Cond::ToolsetEmpty => " Condition=\"'$(MSBuildStartupDirectory)' == ''\"".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PropWrite {
    name: usize,
    value: PropValue,
    cond: Cond,
}

#[derive(Debug, Clone, Copy)]
enum ItemType {
    Compile,
    CompileBefore,
    CompileAfter,
}

impl ItemType {
    fn tag(self) -> &'static str {
        match self {
            ItemType::Compile => "Compile",
            ItemType::CompileBefore => "CompileBefore",
            ItemType::CompileAfter => "CompileAfter",
        }
    }
}

/// How a fragment spells one of [`FILES`]. Every spelling but `Lower` names
/// the same item as the bare name; `Lower` names a different file on this
/// host, which an `Update` nonetheless matches, ignoring case.
#[derive(Debug, Clone, Copy)]
enum Spelling {
    Bare,
    /// `$(MSBuildProjectDirectory)/A.fs`.
    Rooted,
    /// `./A.fs`.
    DotSlash,
    /// `sub/../A.fs`, through a directory that need not exist.
    ParentHop,
    /// `.\A.fs`.
    Backslash,
    /// `a.fs`.
    Lower,
    /// `A.fs/`: SDK 10 trims a trailing separator before comparing, SDK 8
    /// keeps it.
    TrailingSlash,
    /// `A.fs\`: the same, the separator a backslash. Not drawn by
    /// [`spelling_strategy`]: [`trailing_separators_decline_an_order_update`]
    /// holds every trailing separator to a decline.
    TrailingBackslash,
    /// `%41.fs`: the first character escaped. MSBuild stops batching an
    /// `Update` spec at an escaped fragment.
    Escaped,
    /// `A.fs:v`: another item, never included, whose `:` SDK 10.0.401's
    /// `NormalizePathForComparisonNoThrow` refuses, so it keys the spelling
    /// as written, where SDK 8.0.428 normalises it. The walk keys none of
    /// the three `Verbatim` spellings, and must decline past them; only
    /// `Update` batches meet them.
    Verbatim,
    /// `$(MSBuildProjectDirectory)/A.fs:v`: keyed as written, which is a
    /// full path, so it is its own key and an `Update` leaving the batch
    /// removes it.
    VerbatimRooted,
    /// `A.fs:v/.`: its file name is `.`, so MSBuild normalises it, to the
    /// key [`Spelling::VerbatimRooted`] is written as.
    VerbatimDotted,
    /// `ÉA.fs`: another item, never included, outside the ASCII domain the
    /// walk keys, so the batch holds a key the walk does not know.
    Unkeyed,
    /// The file name with one printable ASCII byte added at a place
    /// ([`At`]), written into the attribute as XML. The domain grid
    /// ([`the_batch_commits_over_exactly_its_domain`]) puts every printable
    /// byte at every place, so the spellings MSBuild's versions key alike
    /// and those they key apart are tabulated, not listed by hand.
    Hostile(u8, At),
}

/// Where [`Spelling::Hostile`] puts its byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// Before the name: `?A.fs`.
    Prefix,
    /// After the name's first character: `A?.fs`.
    Interior,
    /// After the name: `A.fs?`, a trailing separator among them.
    Suffix,
    /// After the first character of a rooted name:
    /// `$(MSBuildProjectDirectory)/A?.fs`.
    Rooted,
}

/// `byte` as it is written into an attribute: XML's specials as entities.
fn xml_byte(byte: u8) -> String {
    match byte {
        b'&' => "&amp;".to_string(),
        b'<' => "&lt;".to_string(),
        b'>' => "&gt;".to_string(),
        b'"' => "&quot;".to_string(),
        _ => char::from(byte).to_string(),
    }
}

impl Spelling {
    fn of(self, file: usize) -> String {
        let name = FILES[file];
        match self {
            Spelling::Bare => name.to_string(),
            Spelling::Rooted => format!("$(MSBuildProjectDirectory)/{name}"),
            Spelling::DotSlash => format!("./{name}"),
            Spelling::ParentHop => format!("sub/../{name}"),
            Spelling::Backslash => format!(".\\{name}"),
            Spelling::Lower => name.to_ascii_lowercase(),
            Spelling::TrailingSlash => format!("{name}/"),
            Spelling::TrailingBackslash => format!("{name}\\"),
            Spelling::Escaped => format!("%{:02x}{}", name.as_bytes()[0], &name[1..]),
            Spelling::Verbatim => format!("{name}:v"),
            Spelling::VerbatimRooted => format!("$(MSBuildProjectDirectory)/{name}:v"),
            Spelling::VerbatimDotted => format!("{name}:v/."),
            Spelling::Unkeyed => format!("\u{c9}{name}"),
            Spelling::Hostile(byte, at) => {
                let byte = xml_byte(byte);
                let (first, rest) = name.split_at(1);
                match at {
                    At::Prefix => format!("{byte}{name}"),
                    At::Interior => format!("{first}{byte}{rest}"),
                    At::Suffix => format!("{name}{byte}"),
                    At::Rooted => format!("$(MSBuildProjectDirectory)/{first}{byte}{rest}"),
                }
            }
        }
    }
}

/// An `Include` spec.
#[derive(Debug, Clone, Copy)]
enum IncludeSpec {
    File(usize, Spelling),
    /// `a;b` — possibly the same file twice, which makes two items.
    Two(usize, usize),
    Prop(usize),
}

impl IncludeSpec {
    fn render(self) -> String {
        match self {
            IncludeSpec::File(i, spelling) => spelling.of(i),
            IncludeSpec::Two(a, b) => format!("{};{}", FILES[a], FILES[b]),
            IncludeSpec::Prop(i) => format!("$({})", PROP_NAMES[i]),
        }
    }
}

/// An `Update` spec: files, each in some [`Spelling`], or one property. A
/// spec naming a file twice, or an escaped fragment after a literal one, is
/// where MSBuild strands fragments (see the module doc).
#[derive(Debug, Clone)]
enum UpdateSpec {
    Files(Vec<(usize, Spelling)>),
    Prop(usize),
}

impl UpdateSpec {
    fn render(&self) -> String {
        match self {
            // `;`, not an empty attribute, which MSBuild refuses.
            UpdateSpec::Files(files) if files.is_empty() => ";".to_string(),
            UpdateSpec::Files(files) => files
                .iter()
                .map(|&(i, spelling)| spelling.of(i))
                .collect::<Vec<_>>()
                .join(";"),
            UpdateSpec::Prop(i) => format!("$({})", PROP_NAMES[*i]),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum OrderValue {
    Lit(usize),
    Prop(usize),
}

impl OrderValue {
    fn render(self) -> String {
        match self {
            OrderValue::Lit(i) => ORDERS[i].to_string(),
            OrderValue::Prop(i) => format!("$({})", PROP_NAMES[i]),
        }
    }
}

/// `CompileOrder` metadata: an optional attribute, then child elements, each
/// with its own condition. The last write that runs wins.
#[derive(Debug, Clone, Default)]
struct OrderMeta {
    attr: Option<OrderValue>,
    children: Vec<(OrderValue, Cond)>,
}

impl OrderMeta {
    fn attr(&self) -> String {
        self.attr
            .map(|v| format!(" CompileOrder=\"{}\"", v.render()))
            .unwrap_or_default()
    }

    fn is_empty(&self) -> bool {
        self.attr.is_none() && self.children.is_empty()
    }
}

#[derive(Debug, Clone)]
enum ItemDecl {
    Include {
        item_type: ItemType,
        spec: IncludeSpec,
        order: OrderMeta,
        cond: Cond,
    },
    /// `<Compile Update="…">` carrying only `CompileOrder`: the one `Update`
    /// the evaluator models. It moves every *earlier* matching item.
    OrderUpdate {
        spec: UpdateSpec,
        order: OrderMeta,
        cond: Cond,
    },
    /// An operation outside the modelled set, which must decline or be right.
    Boundary(Boundary),
}

/// Rare probes of the edge of the modelled domain: each is something the
/// evaluator either models exactly or must decline, and the property holds it
/// to that like any other case.
#[derive(Debug, Clone)]
enum Boundary {
    /// `<Compile Remove="…">`.
    Remove(UpdateSpec),
    /// `<Compile Update="…" Visible="false">`: an `Update` that writes no
    /// `CompileOrder`, so it cannot move anything.
    OtherMetadataUpdate(UpdateSpec),
    /// [`Boundary::OtherMetadataUpdate`] under a gate: it moves nothing
    /// itself, but takes part in MSBuild's batch of `Update`s, or not.
    GatedMetadataUpdate(UpdateSpec, Cond),
    /// `<Compile Include="a" Exclude="b">`.
    Exclude(IncludeSpec, usize),
    /// `<Compile Include="@(Compile)">`: duplicates every item so far.
    SelfReference,
    /// An item of another type that reads `@(Compile)`, written out verbatim,
    /// between two `Update`s of one run ([`IN_RUN_READS`]).
    Read(&'static str),
}

/// The item-list reads [`batch_runs_strategy`] places inside a run, between
/// its `Update`s: each a single item, in the spellings the reviews found.
const IN_RUN_READS: [&str; 7] = [
    r#"<Other Include="x" Condition="'@(Compile)' != ''" />"#,
    r#"<Other Include="x" Condition="'@( Compile )' != ''" />"#,
    r#"<Other Include="x"><Meta>@<!-- -->(Compile)</Meta></Other>"#,
    r#"<Other Include="x" Meta="&lt;![CDATA[@]]&gt;(Compile)" />"#,
    r#"<Other Include="x"><Meta><Inner />@(Compile)</Meta></Other>"#,
    r#"<Other Include="x"><ItemDefinitionGroup>@<!-- -->(Compile)</ItemDefinitionGroup></Other>"#,
    r#"<Project Include="x"><ItemDefinitionGroup>@<!-- -->(Compile)</ItemDefinitionGroup></Project>"#,
];

impl ItemDecl {
    fn render(&self, out: &mut String) {
        let (open, order, cond) = match self {
            ItemDecl::Boundary(boundary) => {
                let line = match boundary {
                    Boundary::Remove(spec) => format!("<Compile Remove=\"{}\" />", spec.render()),
                    Boundary::OtherMetadataUpdate(spec) => {
                        format!("<Compile Update=\"{}\" Visible=\"false\" />", spec.render())
                    }
                    Boundary::GatedMetadataUpdate(spec, cond) => format!(
                        "<Compile Update=\"{}\" Visible=\"false\"{} />",
                        spec.render(),
                        cond.render()
                    ),
                    Boundary::Exclude(spec, file) => format!(
                        "<Compile Include=\"{}\" Exclude=\"{}\" />",
                        spec.render(),
                        FILES[*file]
                    ),
                    Boundary::SelfReference => "<Compile Include=\"@(Compile)\" />".to_string(),
                    Boundary::Read(read) => (*read).to_string(),
                };
                let _ = writeln!(out, "    {line}");
                return;
            }
            ItemDecl::Include {
                item_type,
                spec,
                order,
                cond,
            } => (
                format!("{} Include=\"{}\"", item_type.tag(), spec.render()),
                order,
                cond,
            ),
            ItemDecl::OrderUpdate { spec, order, cond } => {
                (format!("Compile Update=\"{}\"", spec.render()), order, cond)
            }
        };
        let tag = open.split(' ').next().expect("tag");
        let attrs = format!("{open}{}{}", order.attr(), cond.render());
        if order.children.is_empty() {
            let _ = writeln!(out, "    <{attrs} />");
        } else {
            let _ = writeln!(out, "    <{attrs}>");
            for (value, cond) in &order.children {
                let _ = writeln!(
                    out,
                    "      <CompileOrder{}>{}</CompileOrder>",
                    cond.render(),
                    value.render()
                );
            }
            let _ = writeln!(out, "    </{tag}>");
        }
    }
}

/// Where [`Group::ReadsCompile`] reads `@(Compile)`.
#[derive(Debug, Clone, Copy)]
enum CompileRead {
    ItemCondition,
    GroupCondition,
    Spaced,
    ThroughProperty,
    UntakenChooseArm,
    /// `$(At)(Compile)`, `At` holding `@`: a reference only the expansion
    /// spells.
    SplicedProperty,
    /// Through a property whose body is a CDATA section.
    CdataProperty,
    /// A metadatum body a comment splits.
    CommentSplitMetadatum,
    /// A metadatum attribute MSBuild reads again as XML.
    MetadatumAttributeAsXml,
    /// A metadatum body of mixed content: an element, then the reference.
    MixedContentMetadatum,
    /// `$(AtF)(Compile)`, `AtF` written as a property function spelled with
    /// whitespace after `$(` that returns `@`.
    SpacedFunctionProperty,
    /// A metadatum named `ItemDefinitionGroup`, its body split by a comment.
    MetadatumNamedAsGroup,
}

#[derive(Debug, Clone)]
enum Group {
    Props {
        cond: Cond,
        writes: Vec<PropWrite>,
    },
    Items {
        cond: Cond,
        items: Vec<ItemDecl>,
    },
    /// `<ItemDefinitionGroup>` with a default `CompileOrder` for `Compile`.
    CompileOrderDefault(OrderValue),
    /// An `<ItemGroup>` body written out verbatim: the hand-picked corners.
    Raw(&'static str),
    /// `Flip`, `on` unless an undecided write (true in MSBuild) makes it
    /// `off`: what [`Cond::Flipped`] reads. And `Src`, written `A.fs;A.fs`
    /// under the same gate: unset to the walk.
    Flip,
    /// An element that reads `@(Compile)`, in one of the places a read can
    /// sit ([`CompileRead`]): MSBuild computes the list there, once.
    ReadsCompile(CompileRead),
}

impl Group {
    fn render(&self, out: &mut String) {
        match self {
            Group::Raw(body) => {
                let _ = writeln!(out, "  <ItemGroup>\n{body}\n  </ItemGroup>");
            }
            Group::ReadsCompile(read) => {
                let body = match read {
                    CompileRead::ItemCondition => {
                        r#"  <ItemGroup><Other Include="x" Condition="'@(Compile)' != ''" /></ItemGroup>"#
                    }
                    CompileRead::GroupCondition => {
                        r#"  <ItemGroup Condition="'@(Compile)' != ''"><Other Include="x" /></ItemGroup>"#
                    }
                    CompileRead::Spaced => {
                        r#"  <ItemGroup><Other Include="x" Condition="'@( Compile )' != ''" /></ItemGroup>"#
                    }
                    CompileRead::ThroughProperty => {
                        r#"  <PropertyGroup><Read>@(Compile)</Read></PropertyGroup><ItemGroup><Other Include="x" Condition="'$(Read)' != ''" /></ItemGroup>"#
                    }
                    CompileRead::SplicedProperty => {
                        r#"  <PropertyGroup><At>@</At></PropertyGroup><ItemGroup><Other Include="x" Condition="'$(At)(Compile)' != ''" /></ItemGroup>"#
                    }
                    CompileRead::CdataProperty => {
                        r#"  <PropertyGroup><ReadC><![CDATA[@(Compile)]]></ReadC></PropertyGroup><ItemGroup><Other Include="x" Condition="'$(ReadC)' != ''" /></ItemGroup>"#
                    }
                    CompileRead::CommentSplitMetadatum => {
                        r#"  <ItemGroup><Other Include="x"><Meta>@<!-- -->(Compile)</Meta></Other></ItemGroup>"#
                    }
                    CompileRead::MetadatumAttributeAsXml => {
                        r#"  <ItemGroup><Other Include="x" Meta="&lt;![CDATA[@]]&gt;(Compile)" /></ItemGroup>"#
                    }
                    CompileRead::MixedContentMetadatum => {
                        r#"  <ItemGroup><Other Include="x"><Meta><Inner />@(Compile)</Meta></Other></ItemGroup>"#
                    }
                    CompileRead::SpacedFunctionProperty => {
                        r#"  <PropertyGroup><AtF>$( [MSBuild]::ConvertFromBase64(QA==))</AtF></PropertyGroup><ItemGroup><Other Include="x" Condition="'$(AtF)(Compile)' != ''" /></ItemGroup>"#
                    }
                    CompileRead::MetadatumNamedAsGroup => {
                        r#"  <ItemGroup><Other Include="x"><ItemDefinitionGroup>@<!-- -->(Compile)</ItemDefinitionGroup></Other></ItemGroup>"#
                    }
                    CompileRead::UntakenChooseArm => {
                        r#"  <Choose><When Condition="'É' == 'é'"><ItemGroup><Other Include="x" Condition="'@(Compile)' != ''" /></ItemGroup></When></Choose>"#
                    }
                };
                let _ = writeln!(out, "{body}");
            }
            Group::Flip => {
                let _ = writeln!(
                    out,
                    "  <PropertyGroup>\n    <Flip>on</Flip>\n    <Flip Condition=\"'É' == 'é'\">off</Flip>\n    <Src Condition=\"'É' == 'é'\">A.fs;A.fs</Src>\n  </PropertyGroup>"
                );
            }
            Group::CompileOrderDefault(value) => {
                let _ = writeln!(
                    out,
                    "  <ItemDefinitionGroup>\n    <Compile>\n      <CompileOrder>{}</CompileOrder>\n    </Compile>\n  </ItemDefinitionGroup>",
                    value.render()
                );
            }
            Group::Props { cond, writes } => {
                let _ = writeln!(out, "  <PropertyGroup{}>", cond.render());
                for write in writes {
                    let _ = writeln!(
                        out,
                        "    <{name}{cond}>{value}</{name}>",
                        name = PROP_NAMES[write.name],
                        cond = write.cond.render(),
                        value = write.value.render(),
                    );
                }
                let _ = writeln!(out, "  </PropertyGroup>");
            }
            Group::Items { cond, items } => {
                let _ = writeln!(out, "  <ItemGroup{}>", cond.render());
                for item in items {
                    item.render(out);
                }
                let _ = writeln!(out, "  </ItemGroup>");
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Fixture {
    sdk_props: Vec<Group>,
    project: Vec<Group>,
    sdk_targets: Vec<Group>,
}

impl Fixture {
    fn sdk_props_xml(&self) -> String {
        // `Switch` is pinned first so `SwitchEq` conditions are deterministic
        // in both walkers.
        let mut out = String::from(
            "<Project>\n  <PropertyGroup>\n    <Switch>true</Switch>\n  </PropertyGroup>\n",
        );
        for group in &self.sdk_props {
            group.render(&mut out);
        }
        out.push_str("</Project>\n");
        out
    }

    fn project_xml(&self, sdk: &str) -> String {
        let mut out = format!("<Project Sdk=\"{sdk}\">\n");
        for group in &self.project {
            group.render(&mut out);
        }
        out.push_str("</Project>\n");
        out
    }

    fn sdk_targets_xml(&self, order_target: &str) -> String {
        let mut out = String::from("<Project>\n");
        for group in &self.sdk_targets {
            group.render(&mut out);
        }
        out.push_str("  ");
        out.push_str(order_target);
        out.push_str("\n</Project>\n");
        out
    }

    fn describe(&self) -> String {
        format!(
            "--- Sdk.props ---\n{}--- project ---\n{}--- Sdk.targets (order target elided) ---\n{}",
            self.sdk_props_xml(),
            self.project_xml("Sdk"),
            self.sdk_targets_xml("<!-- FSharpSourceCodeCompileOrder -->"),
        )
    }
}

// ---------------------------------------------------------------------------
// Strategies. Weights keep the undecidable constructs in the pool (the
// boundary is the point) but rare enough that most cases stay certain and
// reach the oracle — `most_generated_cases_are_certain` enforces that.
// ---------------------------------------------------------------------------

fn file() -> impl Strategy<Value = usize> {
    0..FILES.len()
}

fn prop_value_strategy() -> impl Strategy<Value = PropValue> {
    prop_oneof![
        4 => file().prop_map(PropValue::File),
        3 => (file(), 1..FILES.len())
            .prop_map(|(a, step)| PropValue::Pair(a, (a + step) % FILES.len())),
        3 => (0..ORDERS.len()).prop_map(PropValue::Order),
        1 => (0..PROP_NAMES.len()).prop_map(PropValue::Ref),
    ]
}

fn cond_strategy() -> impl Strategy<Value = Cond> {
    // A cleanly-false gate on a certain item is the sharpest probe (an
    // evaluator that over-resolves it stays certain and diverges); the
    // `Undef*` variants mostly push a case into the skipped uncertain bucket.
    prop_oneof![
        8 => Just(Cond::None),
        5 => proptest::bool::ANY.prop_map(Cond::SwitchEq),
        1 => Just(Cond::UndefEmpty),
        1 => Just(Cond::UndefEqTrue),
    ]
}

fn prop_write_strategy() -> impl Strategy<Value = PropWrite> {
    (0..PROP_NAMES.len(), prop_value_strategy(), cond_strategy())
        .prop_map(|(name, value, cond)| PropWrite { name, value, cond })
}

fn include_spec_strategy() -> impl Strategy<Value = IncludeSpec> {
    prop_oneof![
        8 => (file(), spelling_strategy()).prop_map(|(i, s)| IncludeSpec::File(i, s)),
        2 => (file(), file()).prop_map(|(a, b)| IncludeSpec::Two(a, b)),
        2 => (0..PROP_NAMES.len()).prop_map(IncludeSpec::Prop),
    ]
}

fn spelling_strategy() -> impl Strategy<Value = Spelling> {
    prop_oneof![
        6 => Just(Spelling::Bare),
        1 => Just(Spelling::Rooted),
        1 => Just(Spelling::DotSlash),
        1 => Just(Spelling::ParentHop),
        1 => Just(Spelling::Backslash),
        1 => Just(Spelling::Lower),
        1 => Just(Spelling::TrailingSlash),
        1 => Just(Spelling::Escaped),
    ]
}

fn update_spec_strategy() -> impl Strategy<Value = UpdateSpec> {
    prop_oneof![
        5 => proptest::collection::btree_map(file(), spelling_strategy(), 1..3)
            .prop_map(|files| UpdateSpec::Files(files.into_iter().collect())),
        // Possibly one file twice: where MSBuild strands a fragment (F3).
        2 => proptest::collection::vec((file(), spelling_strategy()), 2..4)
            .prop_map(UpdateSpec::Files),
        1 => (0..PROP_NAMES.len()).prop_map(UpdateSpec::Prop),
    ]
}

fn order_value_strategy() -> impl Strategy<Value = OrderValue> {
    prop_oneof![
        // Weighted towards the buckets: the case variants and the bucketless
        // value are single, sharp probes. The spellings the walk declines
        // (padded, escaped) are the batch sweep's ([`batch_runs_strategy`]):
        // here, with a dozen order values a case, they would decline most.
        8 => (0..5usize).prop_map(OrderValue::Lit),
        2 => (5..8usize).prop_map(OrderValue::Lit),
        1 => (0..PROP_NAMES.len()).prop_map(OrderValue::Prop),
    ]
}

fn order_meta_strategy() -> impl Strategy<Value = OrderMeta> {
    (
        proptest::option::weighted(0.7, order_value_strategy()),
        proptest::collection::vec((order_value_strategy(), cond_strategy()), 0..3),
    )
        .prop_map(|(attr, children)| OrderMeta { attr, children })
}

fn item_type_strategy() -> impl Strategy<Value = ItemType> {
    prop_oneof![
        5 => Just(ItemType::Compile),
        1 => Just(ItemType::CompileBefore),
        1 => Just(ItemType::CompileAfter),
    ]
}

fn item_strategy() -> impl Strategy<Value = ItemDecl> {
    prop_oneof![
        6 => (
            item_type_strategy(),
            include_spec_strategy(),
            prop_oneof![1 => Just(OrderMeta::default()), 1 => order_meta_strategy()],
            cond_strategy(),
        )
            .prop_map(|(item_type, spec, order, cond)| ItemDecl::Include {
                item_type,
                spec,
                order,
                cond,
            }),
        3 => (
            update_spec_strategy(),
            order_meta_strategy().prop_filter("an order update writes CompileOrder", |o| {
                !o.is_empty()
            }),
            cond_strategy(),
        )
            .prop_map(|(spec, order, cond)| ItemDecl::OrderUpdate { spec, order, cond }),
        1 => boundary_strategy().prop_map(ItemDecl::Boundary),
    ]
}

fn boundary_strategy() -> impl Strategy<Value = Boundary> {
    prop_oneof![
        update_spec_strategy().prop_map(Boundary::Remove),
        update_spec_strategy().prop_map(Boundary::OtherMetadataUpdate),
        (include_spec_strategy(), file()).prop_map(|(spec, file)| Boundary::Exclude(spec, file)),
        Just(Boundary::SelfReference),
    ]
}

/// `<ItemDefinitionGroup>` giving every later `Compile` a default
/// `CompileOrder`: rare, and a probe like [`Boundary`].
fn item_definition_strategy() -> impl Strategy<Value = Group> {
    order_value_strategy().prop_map(Group::CompileOrderDefault)
}

fn group_strategy() -> impl Strategy<Value = Group> {
    prop_oneof![
        10 => (cond_strategy(), proptest::collection::vec(prop_write_strategy(), 1..3))
            .prop_map(|(cond, writes)| Group::Props { cond, writes }),
        20 => (cond_strategy(), proptest::collection::vec(item_strategy(), 1..4))
            .prop_map(|(cond, items)| Group::Items { cond, items }),
        1 => item_definition_strategy(),
    ]
}

fn fixture_strategy() -> impl Strategy<Value = Fixture> {
    (
        proptest::collection::vec(group_strategy(), 0..3),
        proptest::collection::vec(group_strategy(), 1..4),
        proptest::collection::vec(group_strategy(), 0..3),
    )
        .prop_map(|(sdk_props, project, sdk_targets)| Fixture {
            sdk_props,
            project,
            sdk_targets,
        })
}

// ---------------------------------------------------------------------------
// Both-ways evaluation.
// ---------------------------------------------------------------------------

/// The root the cases and each SDK's synthetic layout lie under, and one oracle
/// per SDK the devshell provides, shared by every test in the binary.
struct Shared {
    root: PathBuf,
    sdks: Vec<SdkOracle>,
}

/// One SDK's resident oracle, running that SDK's MSBuild, the ordering target
/// lifted from that SDK's `Microsoft.FSharp.Targets`, and the `Sdks` directory
/// its cases' synthetic SDKs lie in.
struct SdkOracle {
    /// The SDK's version, its directory's name (`8.0.425`).
    version: String,
    /// The version's major number (`8`).
    major: u32,
    /// `<dotnet root>/sdk/<version>`, as the oracle was pinned to it.
    dir: PathBuf,
    /// `<shared root>/dotnet-<version>/sdk/<version>/Sdks`: the canonical
    /// layout of a .NET SDK, so that our evaluator reads each synthetic SDK as
    /// this SDK's, as it reads an installed one
    /// (`evaluator::dotnet_sdk_version_dir`), and its verdict may depend on the
    /// SDK as MSBuild's does. The oracle's SDK resolver reads it too.
    sdks: PathBuf,
    oracle: Mutex<Oracle>,
    order_target: String,
}

impl SdkOracle {
    fn oracle(&self) -> std::sync::MutexGuard<'_, Oracle> {
        self.oracle.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Every SDK the devshell provides whose MSBuild the oracle can run: those in
/// `DOTNET_ROOT`, the root `dotnet` resolves, and in `BORZOI_DOTNET_ROOT_SDK8`,
/// which adds SDK 8 (`flake.nix`'s `dotnet-sdk-sdk8`), one per version, in
/// version order. A certain order must be every one's: MSBuild's item
/// semantics move between releases (#1175). SDK 11's root is not among them:
/// the oracle, a net10 program, cannot load SDK 11's MSBuild.
fn sdk_dirs() -> Vec<(String, PathBuf)> {
    let mut found = std::collections::BTreeMap::new();
    for var in ["DOTNET_ROOT", "BORZOI_DOTNET_ROOT_SDK8"] {
        let root = std::env::var_os(var).unwrap_or_else(|| {
            panic!("{var} is unset: run the compile-order differentials in the devshell")
        });
        let sdk = Path::new(&root).join("sdk");
        let entries = borzoi_msbuild::observed::host_fs::read_dir(&sdk)
            .unwrap_or_else(|e| panic!("list {} ({var}): {e}", sdk.display()));
        for entry in entries {
            let entry = entry.expect("read an SDK directory entry");
            let version = entry.file_name().to_string_lossy().into_owned();
            if borzoi_msbuild::observed::host_fs::metadata(entry.path().join("MSBuild.dll"))
                .is_ok_and(|metadata| metadata.is_file())
            {
                found
                    .entry(sdk_version_key(&version))
                    .or_insert((version, entry.path()));
            }
        }
    }
    found.into_values().collect()
}

/// `version` (`10.0.112`) as numbers, for ordering SDKs by release.
fn sdk_version_key(version: &str) -> Vec<u64> {
    version
        .split(['.', '-'])
        .map(|part| part.parse().unwrap_or(u64::MAX))
        .collect()
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("compile-order-generative-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("mkdir root");
        let root =
            borzoi_msbuild::observed::host_fs::canonicalize(root).expect("canonicalize root");
        let sdks = sdk_dirs()
            .into_iter()
            .map(|(version, dir)| {
                let sdks = root
                    .join(format!("dotnet-{version}"))
                    .join("sdk")
                    .join(&version)
                    .join("Sdks");
                std::fs::create_dir_all(&sdks).expect("mkdir Sdks");
                let mut oracle = Oracle::spawn_for_sdk_with_sdks_path(&dir, &sdks);
                let order_target = lift_order_target(&mut oracle);
                let major = version
                    .split('.')
                    .next()
                    .and_then(|major| major.parse().ok())
                    .unwrap_or_else(|| panic!("SDK version {version} has no major number"));
                SdkOracle {
                    version,
                    major,
                    dir,
                    sdks,
                    oracle: Mutex::new(oracle),
                    order_target,
                }
            })
            .collect();
        Shared { root, sdks }
    })
}

/// Each SDK's oracle runs that SDK's MSBuild, so a certain order is graded
/// against every one, not against whichever `dotnet` resolves under several
/// names: a pinned oracle that fell back would leave an SDK ungraded and every
/// test green. The identity is read here, without the oracle's help: the
/// directory from the devshell's roots ([`sdk_dirs`]), the version from the
/// `ProductVersion` of that directory's `Microsoft.Build.dll`, which MSBuild's
/// `MSBuildVersion` reports from the assembly it loaded. And the set holds an
/// SDK 8 and an SDK 10, so a devshell that loses one fails here.
#[test]
fn every_sdk_oracle_runs_that_sdks_msbuild() {
    // Every SDK, read here directly: this is the oracles' identity, not a
    // count a check could meet for another SDK ([`per_sdk`]).
    let sdks = &shared().sdks;
    let versions: Vec<&str> = sdks.iter().map(|sdk| sdk.version.as_str()).collect();
    for major in ["8", "10"] {
        assert!(
            versions
                .iter()
                .any(|version| version.split('.').next() == Some(major)),
            "no SDK {major} among {versions:?}: the compile-order differentials grade SDK 8 and SDK 10 at least"
        );
    }
    for sdk in sdks {
        let names = ["MSBuildBinPath".to_string(), "MSBuildVersion".to_string()];
        let mut values = sdk
            .oracle()
            .project("<Project />", &names, None, &[])
            .expect("an empty project evaluates");
        let bin = values.remove("MSBuildBinPath").expect("MSBuildBinPath");
        let canonical = |path: &Path| {
            borzoi_msbuild::observed::host_fs::canonicalize(path)
                .unwrap_or_else(|e| panic!("canonicalize {}: {e}", path.display()))
        };
        assert_eq!(
            canonical(Path::new(&bin)),
            canonical(&sdk.dir),
            "the oracle pinned to SDK {} ran the MSBuild in {bin}",
            sdk.version
        );
        let reported = values.remove("MSBuildVersion").expect("MSBuildVersion");
        let installed = product_version(&sdk.dir.join("Microsoft.Build.dll"));
        // `ProductVersion` is the version and `+` the build's commit.
        let installed_version = installed.split('+').next().unwrap_or_default();
        assert_eq!(
            reported, installed_version,
            "the oracle pinned to SDK {} reports MSBuild {reported}, but its Microsoft.Build.dll is {installed}",
            sdk.version
        );
    }
}

/// Each SDK's layout reaches our evaluator as that SDK's, exactly: the toolset
/// our evaluator seeds from a case's synthetic SDK names that SDK's version
/// directory, `<root>/dotnet-<version>/sdk/<version>`, for every SDK, feature
/// band and all ([`SdkOracle::sdks`]). The oracles' identity is
/// [`every_sdk_oracle_runs_that_sdks_msbuild`]'s; this is our side's.
#[test]
fn every_sdk_layout_reaches_our_evaluator_as_that_sdks() {
    let fixture = Fixture {
        sdk_props: Vec::new(),
        project: vec![Group::Raw(
            "    <Compile Include=\"A.fs\" />\n  </ItemGroup>\n  <PropertyGroup><Bin>$(MSBuildBinPath)</Bin></PropertyGroup>\n  <ItemGroup>",
        )],
        sdk_targets: Vec::new(),
    };
    let mut failures = Vec::new();
    // Every SDK, each held to the same assertion: a per-SDK check outside
    // [`per_sdk`] because it asserts on each, and counts nothing.
    for sdk in &shared().sdks {
        let (_laid, parsed) = write_and_parse(&fixture, sdk);
        let expected = borzoi_msbuild::observed::host_fs::canonicalize(
            sdk.sdks.parent().expect("the version directory"),
        )
        .expect("canonicalize the version directory");
        let seen = parsed.properties.get("Bin").map(PathBuf::from);
        if seen.as_deref() != Some(expected.as_path())
            || expected.file_name().and_then(|name| name.to_str()) != Some(sdk.version.as_str())
        {
            failures.push(format!(
                "SDK {}'s layout: our evaluator's MSBuildBinPath is {seen:?}, not {}",
                sdk.version,
                expected.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The value of the `ProductVersion` string in a PE file's version resource.
///
/// A `StringFileInfo` entry is `{wLength, wValueLength, wType}` (three `u16`s),
/// the key as NUL-terminated UTF-16LE, padding to a 32-bit boundary, then the
/// value as NUL-terminated UTF-16LE. Resource data is 32-bit aligned in the
/// file, so the padding can be computed from the file offset. Panics unless the
/// key occurs exactly once.
fn product_version(dll: &Path) -> String {
    let bytes = borzoi_msbuild::observed::host_fs::read(dll)
        .unwrap_or_else(|e| panic!("read {}: {e}", dll.display()));
    let key: Vec<u8> = "ProductVersion\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let hits: Vec<usize> = bytes
        .windows(key.len())
        .enumerate()
        .filter(|(_, window)| *window == key.as_slice())
        .map(|(offset, _)| offset)
        .collect();
    let [hit] = hits.as_slice() else {
        panic!(
            "expected one ProductVersion entry in {}, found {}",
            dll.display(),
            hits.len()
        );
    };
    let value_start = (hit + key.len()).next_multiple_of(4);
    let value: Vec<u16> = bytes[value_start..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16(&value).expect("ProductVersion is UTF-16")
}

/// Each SDK's result of an anti-vacuity check ([`per_sdk`]), in version order.
type PerSdk<T> = Vec<(&'static SdkOracle, T)>;

/// Run `check` under every SDK the harness grades, and give each SDK's result.
///
/// Every anti-vacuity check (a fixed sample's floor, a sweep's oracle hits) is
/// a function of one SDK run through here and held per SDK
/// ([`assert_floor_per_sdk`]), so no SDK's count can stand in for another's.
/// Nothing else picks an SDK for a check: [`grade`] grades every SDK, and the
/// only other readers of [`Shared::sdks`] are tests that loop over every SDK
/// themselves (the identity tests and the canaries), each saying so.
fn per_sdk<T>(mut check: impl FnMut(&'static SdkOracle) -> T) -> PerSdk<T> {
    shared().sdks.iter().map(|sdk| (sdk, check(sdk))).collect()
}

/// Hold each SDK's count in `counts`, of `total`, to `holds`, printing every
/// SDK's count, and fail naming every SDK below it.
fn assert_floor_per_sdk(
    what: &str,
    counts: &PerSdk<u32>,
    total: u32,
    holds: impl Fn(&SdkOracle, u32) -> bool,
) {
    for (sdk, count) in counts {
        eprintln!("{what}: SDK {}: {count}/{total}", sdk.version);
    }
    let low: Vec<String> = counts
        .iter()
        .filter(|(sdk, count)| !holds(sdk, *count))
        .map(|(sdk, count)| format!("SDK {}: {count}/{total}", sdk.version))
        .collect();
    assert!(low.is_empty(), "{what}, below the floor under {low:?}");
}

/// Counts, per SDK version, the cases each SDK's oracle graded in a sweep.
#[derive(Default)]
struct OracleHits(std::cell::RefCell<HashMap<String, u32>>);

impl OracleHits {
    /// Count every SDK that committed exactly in `graded`.
    fn note(&self, graded: &Graded) {
        let mut hits = self.0.borrow_mut();
        for (version, _, verdict) in &graded.0 {
            if *verdict == Verdict::Exact {
                *hits.entry(version.clone()).or_default() += 1;
            }
        }
    }

    /// Hold every SDK to at least one graded case of `cases` ([`per_sdk`]).
    fn assert_every_sdk_graded(&self, what: &str, cases: u32) {
        let hits = self.0.borrow();
        let counts = per_sdk(|sdk| hits.get(&sdk.version).copied().unwrap_or(0));
        assert_floor_per_sdk(what, &counts, cases, |_, count| count > 0);
    }
}

/// The `FSharpSourceCodeCompileOrder` target's text, verbatim, from the
/// `Microsoft.FSharp.Targets` of the MSBuild the oracle runs.
fn lift_order_target(oracle: &mut Oracle) -> String {
    let names = ["MSBuildBinPath".to_string()];
    let bin = oracle
        .project("<Project />", &names, None, &[])
        .expect("an empty project evaluates")
        .remove("MSBuildBinPath")
        .expect("MSBuildBinPath is reported");
    let path = Path::new(&bin).join("FSharp/Microsoft.FSharp.Targets");
    let text = borzoi_msbuild::observed::host_fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let doc = borzoi_msbuild::document::parse(&text)
        .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let target = doc
        .descendants()
        .find(|n| {
            n.has_tag_name("Target")
                && borzoi_msbuild::document::attribute(*n, "Name").as_deref()
                    == Some("FSharpSourceCodeCompileOrder")
        })
        .unwrap_or_else(|| panic!("{} defines no FSharpSourceCodeCompileOrder", path.display()));
    text[target.range()].to_string()
}

/// One case laid out on disk: `<sdk>/Sdk/Sdk.{props,targets}` in its SDK's
/// `Sdks` directory ([`SdkOracle::sdks`]), and the project in a directory of
/// its own, removed on drop.
struct Laid {
    case_dir: PathBuf,
    sdk_dir: PathBuf,
    proj: PathBuf,
    sdk: String,
}

impl Drop for Laid {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.case_dir);
        let _ = std::fs::remove_dir_all(&self.sdk_dir);
    }
}

/// Where a case's project directory lies: `case<n>/proj`, or `caseÖ<n>/proj`,
/// whose path .NET compares by its own case-folding table, not ASCII's.
#[derive(Debug, Clone, Copy)]
enum CaseDir {
    Ascii,
    NonAscii,
}

/// `fixture` laid out under an ASCII directory with `msbuild`'s ordering
/// target, and our evaluation of it.
fn write_and_parse(fixture: &Fixture, msbuild: &SdkOracle) -> (Laid, ParsedProject) {
    write_and_parse_under(fixture, CaseDir::Ascii, msbuild)
}

/// Whether the walk keys every fragment spelled under `path`, as the
/// fixtures' rooted `$(MSBuildProjectDirectory)/…` fragments are: ASCII
/// letters, digits and `/._-` only, so no character the walk declines to key
/// (a `|`, a `:`, a `%`, …).
fn keyable(path: &Path) -> bool {
    path.to_string_lossy()
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
}

/// Where the cases lie: beside the shared SDKs where that path is keyable
/// ([`keyable`]), and else under a keyable temporary directory, so that
/// [`CaseDir::Ascii`] names a project path the walk keys whatever the
/// checkout's path.
fn case_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let shared = &shared().root;
        // Off Unix the walk computes no batch key, so the shared root serves
        // whatever its path.
        if cfg!(windows) || keyable(shared) {
            return shared.clone();
        }
        // A fresh directory of this run's own, kept for the run, under a
        // keyable parent: the system's temporary directory where that is one,
        // else `/tmp`. Each case's directory is removed with it ([`Laid`]);
        // the empty root outlives the run (#1185).
        static FALLBACK: OnceLock<tempfile::TempDir> = OnceLock::new();
        let fresh = FALLBACK.get_or_init(|| {
            let system = std::env::temp_dir();
            // Judged as it resolves: a keyable link to an unkeyable directory
            // is no keyable parent.
            let resolved = borzoi_msbuild::observed::host_fs::canonicalize(&system)
                .unwrap_or_else(|_| system.clone());
            let parent = if keyable(&resolved) {
                resolved
            } else {
                PathBuf::from("/tmp")
            };
            tempfile::Builder::new()
                .prefix("compile-order-cases-")
                .tempdir_in(parent)
                .expect("a fresh temporary directory")
        });
        let root =
            borzoi_msbuild::observed::host_fs::canonicalize(fresh.path()).expect("canonicalize");
        assert!(
            keyable(&root),
            "neither {} nor {} is keyable",
            shared.display(),
            root.display()
        );
        root
    })
}

/// [`write_and_parse`] with the project laid out under `dir`.
fn write_and_parse_under(
    fixture: &Fixture,
    dir: CaseDir,
    msbuild: &SdkOracle,
) -> (Laid, ParsedProject) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let sdk = format!("Sdk{n}");
    let sdks = &msbuild.sdks;
    let sdk_root = sdks.join(&sdk);
    let sdk_dir = sdk_root.join("Sdk");
    std::fs::create_dir_all(&sdk_dir).expect("mkdir sdk");
    let props = sdk_dir.join("Sdk.props");
    let targets = sdk_dir.join("Sdk.targets");
    std::fs::write(&props, fixture.sdk_props_xml()).expect("write Sdk.props");
    std::fs::write(&targets, fixture.sdk_targets_xml(&msbuild.order_target))
        .expect("write Sdk.targets");
    let case_dir = case_root().join(match dir {
        CaseDir::Ascii => format!("case{n}"),
        CaseDir::NonAscii => format!("case\u{d6}{n}"),
    });
    std::fs::create_dir_all(case_dir.join("proj")).expect("mkdir proj");
    let proj = case_dir.join("proj/Demo.fsproj");
    let project_xml = fixture.project_xml(&sdk);
    std::fs::write(&proj, &project_xml).expect("write project");

    let resolver = {
        let sdk = sdk.clone();
        let sdk_dir = sdk_dir.clone();
        move |name: &str, _: &borzoi_msbuild::observed::Observer| {
            if name == sdk {
                Ok(SdkResolution::Single(SdkPaths {
                    root: sdk_dir.clone(),
                    props: props.clone(),
                    targets: targets.clone(),
                }))
            } else {
                Err(SdkResolveError::NotFound)
            }
        }
    };
    // The oracle sets `MSBuildSDKsPath` in its own environment, which MSBuild
    // folds in as an initial property; our side sees the same snapshot.
    let mut environment = common::oracle_environment();
    environment.insert(
        "MSBuildSDKsPath".to_string(),
        sdks.to_string_lossy().into_owned(),
    );
    let parsed = parse_fsproj_with_imports(
        &borzoi_msbuild::ProjectFile::buffer(&proj, &project_xml)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &environment,
        Some(&resolver),
        None,
    )
    .unwrap_or_else(|e| panic!("our parse: {e}\n{}", fixture.describe()));
    (
        Laid {
            case_dir,
            sdk_dir: sdk_root,
            proj,
            sdk,
        },
        parsed,
    )
}

/// What grading a fixture found under one SDK: our evaluator declined it
/// under that SDK's layout, committed to the order that SDK's MSBuild gives,
/// or committed wrongly (an order MSBuild does not give, or one for a project
/// MSBuild rejects), said how.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Declined,
    Exact,
    Wrong(String),
}

/// What grading a fixture found under every SDK ([`grade`]): each SDK's
/// version and [`Verdict`], in version order.
#[derive(Debug)]
struct Graded(Vec<(String, u32, Verdict)>);

impl Graded {
    /// Whether it holds a verdict of every SDK the harness provides, each
    /// once, in version order, checked apart from what the verdicts are: an
    /// SDK left ungraded must not pass for one that agreed.
    fn missing_sdks(&self) -> Option<String> {
        let graded: Vec<&str> = self
            .0
            .iter()
            .map(|(version, ..)| version.as_str())
            .collect();
        let every: Vec<&str> = shared()
            .sdks
            .iter()
            .map(|sdk| sdk.version.as_str())
            .collect();
        (graded != every).then(|| format!("graded SDKs {graded:?}, not every SDK {every:?}"))
    }

    /// Everything wrong with the verdicts, against `expect`, at once: every
    /// SDK missing from them ([`Self::missing_sdks`]), and otherwise every
    /// wrong commit and every SDK whose verdict departs from the expected
    /// one.
    fn failures(&self, expect: Expect) -> Vec<String> {
        if let Some(missing) = self.missing_sdks() {
            return vec![missing];
        }
        let failures: Vec<String> = self
            .0
            .iter()
            .filter_map(|(version, major, verdict)| match (verdict, expect) {
                (Verdict::Wrong(how), _) => Some(format!("SDK {version}: {how}")),
                (_, Expect::Commits(commits)) => {
                    let expected = if commits.under(*major) {
                        Verdict::Exact
                    } else {
                        Verdict::Declined
                    };
                    (*verdict != expected)
                        .then(|| format!("SDK {version}: {verdict:?}, recorded {expected:?}"))
                }
                (_, Expect::AnyVerdict) => None,
            })
            .collect();
        failures
    }
}

/// What a caller holds a fixture's verdicts to ([`Graded::failures`]): any
/// verdict under each SDK, so long as every SDK's is graded and none commits
/// wrongly, or the SDKs a [`Commits`] names. A fixture's meaning may turn on
/// the SDK without naming one (SDK 10 matches `A.fs/` against `A.fs`, SDK 8
/// does not), so a verdict that is exact under one SDK and declines under
/// another is no failure unless the fixture pins otherwise.
#[derive(Debug, Clone, Copy)]
enum Expect {
    AnyVerdict,
    Commits(Commits),
}

/// The SDKs the order a batch of `Update`s adds may commit under: from SDK
/// 10 (`item_pass::batch_sdk_may_commit`). A fixture whose order rests on the
/// batch commits under these and declines under the rest.
const BATCH_COMMITS: Commits = Commits::from_major(10);

/// Which SDKs a fixture's order commits under, named by major version: every
/// SDK of `from_major` or later, or none.
#[derive(Debug, Clone, Copy)]
struct Commits {
    from_major: Option<u32>,
}

impl Commits {
    /// Under every SDK the harness grades.
    const EVERY_SDK: Commits = Commits {
        from_major: Some(0),
    };
    /// Under none.
    const NO_SDK: Commits = Commits { from_major: None };

    /// Under every SDK of `major` or later, and none before.
    const fn from_major(major: u32) -> Commits {
        Commits {
            from_major: Some(major),
        }
    }

    fn under(self, major: u32) -> bool {
        self.from_major.is_some_and(|from| major >= from)
    }
}

/// The property body: under every SDK ([`sdk_dirs`]), each laid out as that
/// SDK's, our evaluator either declines or commits to that SDK's MSBuild's
/// compile order, exactly. Every SDK is asked, and each one's verdict
/// reported, wrong ones included: the caller holds them to what the fixture
/// expects ([`Graded::failures`], [`check_certain_implies_exact`]), so one
/// SDK's failure hides no other's. The project is laid out under `dir`, and
/// with `design_time`, each SDK's commit is also held to the order that SDK's
/// design-time evaluation gives ([`design_time_compile_order`]).
fn grade(fixture: &Fixture, dir: CaseDir, design_time: bool) -> Graded {
    // Every SDK's layout is evaluated before any is graded.
    let evaluated: Vec<_> = shared()
        .sdks
        .iter()
        .map(|sdk| {
            let (laid, parsed) = write_and_parse_under(fixture, dir, sdk);
            (sdk, laid, parsed)
        })
        .collect();
    let mut graded = Vec::new();
    for (sdk, laid, parsed) in &evaluated {
        if parsed.items_uncertain {
            graded.push((sdk.version.clone(), sdk.major, Verdict::Declined));
            continue;
        }
        // A project MSBuild rejects has no compile order, so a certain one
        // is wrong.
        let Some(theirs) =
            sdk.oracle()
                .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
        else {
            let how = format!(
                "claimed certain, but its MSBuild rejects the project (synthetic SDK {})",
                laid.sdk
            );
            graded.push((sdk.version.clone(), sdk.major, Verdict::Wrong(how)));
            continue;
        };
        let ours: Vec<String> = parsed
            .items
            .iter()
            .map(|item| full_path(&item.include))
            .collect();
        let verdict = if ours != theirs {
            Verdict::Wrong(format!(
                "claimed certain, but the compile order diverges from its MSBuild's ({dir:?} directory):\n  ours:   {ours:?}\n  theirs: {theirs:?}\nour diagnostics: {:#?}",
                parsed.diagnostics
            ))
        } else if design_time
            && let theirs = design_time_compile_order(laid, &fixture.project_xml(&laid.sdk), sdk)
            && ours != theirs
        {
            Verdict::Wrong(format!(
                "claimed certain, but the order diverges from its design-time evaluation's ({dir:?} directory):\n  ours:   {ours:?}\n  theirs: {theirs:?}\nour diagnostics: {:#?}",
                parsed.diagnostics
            ))
        } else {
            Verdict::Exact
        };
        graded.push((sdk.version.clone(), sdk.major, verdict));
    }
    Graded(graded)
}

/// [`grade`], for a fixture that pins no SDK's verdict
/// ([`Expect::AnyVerdict`]), each SDK that committed counted in `hits`.
fn check_certain_implies_exact(fixture: &Fixture, hits: &OracleHits) -> Result<(), TestCaseError> {
    check_certain_implies_exact_under(fixture, CaseDir::Ascii, false, hits)
}

/// [`check_certain_implies_exact`] with the project laid out under `dir`, and
/// with `design_time`, held to each SDK's design-time order too ([`grade`]).
fn check_certain_implies_exact_under(
    fixture: &Fixture,
    dir: CaseDir,
    design_time: bool,
    hits: &OracleHits,
) -> Result<(), TestCaseError> {
    let graded = grade(fixture, dir, design_time);
    let failures = graded.failures(Expect::AnyVerdict);
    if !failures.is_empty() {
        return Err(TestCaseError::fail(format!(
            "{}\n{}",
            failures.join("\n"),
            fixture.describe()
        )));
    }
    hits.note(&graded);
    Ok(())
}

/// MSBuild's unescaping of `escaped`, once: each `%` and two hex digits is
/// the byte they name.
fn unescape_once(escaped: &str) -> String {
    let bytes = escaped.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let pair = bytes.get(i + 1..i + 3);
        match pair.and_then(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()) {
            Some(byte) if bytes[i] == b'%' => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).expect("an unescaped path is UTF-8")
}

/// The order `FSharpSourceCodeCompileOrder` gives the items of the
/// design-time evaluation (`dotnet msbuild -getItem:` with no target): its
/// buckets, each by `WithMetadataValue`, which ignores case. A design-time
/// evaluation batches an `Update` its build skips, so the two can differ.
/// Evaluated by `msbuild`'s MSBuild.
fn design_time_compile_order(laid: &Laid, xml: &str, msbuild: &SdkOracle) -> Vec<String> {
    let mut oracle = msbuild.oracle();
    let mut items = |item_type: &str| {
        oracle
            .items_meta_design_time(xml, &laid.proj, item_type, &["CompileOrder", "FullPath"])
            .unwrap_or_else(|| {
                panic!(
                    "SDK {}'s MSBuild rejected a generated project (synthetic SDK {})",
                    msbuild.version, laid.sdk
                )
            })
    };
    let compile = items("Compile");
    let before = items("CompileBefore");
    let after = items("CompileAfter");
    // Escaped like every metadatum the design-time op returns: a path is
    // unescaped once, as the build's own `FullPath` is.
    let full = |item: &(String, HashMap<String, String>)| unescape_once(&item.1["FullPath"]);
    let bucket = |value: &str| {
        compile
            .iter()
            .filter(|item| item.1["CompileOrder"].eq_ignore_ascii_case(value))
            .map(full)
            .collect::<Vec<_>>()
    };
    let mut order = bucket("CompileFirst");
    order.extend(before.iter().map(full));
    order.extend(bucket("CompileBefore"));
    order.extend(bucket(""));
    order.extend(bucket("CompileAfter"));
    order.extend(after.iter().map(full));
    order.extend(bucket("CompileLast"));
    order
}

/// Driven through a manual [`TestRunner`] (rather than the `proptest!` macro)
/// so the run can prove it exercised the oracle: uncertain cases skip the
/// comparison, and a run where every case skipped would otherwise look like a
/// pass.
#[test]
fn certain_compile_order_matches_msbuild() {
    let mut runner = TestRunner::new(ProptestConfig {
        // 1,000 cases cost about five seconds; set
        // `BORZOI_COMPILE_ORDER_CASES` to sweep deeper.
        cases: std::env::var("BORZOI_COMPILE_ORDER_CASES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1000),
        source_file: Some(file!()),
        ..ProptestConfig::default()
    });
    let cases = runner.config().cases;
    let hits = OracleHits::default();
    runner
        .run(&fixture_strategy(), |fixture| {
            check_certain_implies_exact(&fixture, &hits)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    hits.assert_every_sdk_graded("generated cases reaching the oracle", cases);
}

/// An `Update` spec over three files only, so fragments repeat within a spec
/// and across consecutive specs, in spellings that are and are not their own
/// key (`Rooted` is the full path; the rest are not), with an escaped
/// fragment where the batch is left for certain.
fn batch_update_spec_strategy(dir: CaseDir) -> impl Strategy<Value = UpdateSpec> {
    let (common, rooted) = match dir {
        CaseDir::Ascii => (1, 3),
        CaseDir::NonAscii => (8, 1),
    };
    let spelling = prop_oneof![
        4 * common => Just(Spelling::Bare),
        rooted => Just(Spelling::Rooted),
        common => Just(Spelling::DotSlash),
        common => Just(Spelling::Lower),
        common => Just(Spelling::Escaped),
        common => Just(Spelling::Verbatim),
        1 => Just(Spelling::VerbatimRooted),
        common => Just(Spelling::VerbatimDotted),
        1 => Just(Spelling::Unkeyed),
    ];
    prop_oneof![
        // One fragment, which cannot leave the batch past its first.
        5 => (0..3usize, spelling.clone()).prop_map(|file| UpdateSpec::Files(vec![file])),
        4 => proptest::collection::vec((0..3usize, spelling), 2..5).prop_map(UpdateSpec::Files),
        // `$(Src)`: `A.fs;A.fs` to MSBuild, and unset to the walk
        // ([`Group::Flip`]).
        1 => Just(UpdateSpec::Prop(0)),
        // No fragment: it joins the batch all the same.
        1 => Just(UpdateSpec::Files(Vec::new())),
    ]
}

/// A gate in the batch sweep: mostly none, else one MSBuild certainly skips,
/// one the walk cannot decide either way, or one it takes on an untrusted or
/// inexact read that MSBuild skips.
fn batch_cond_strategy() -> impl Strategy<Value = Cond> {
    prop_oneof![
        12 => Just(Cond::None),
        1 => Just(Cond::SwitchEq(false)),
        1 => Just(Cond::Undecided(true)),
        1 => Just(Cond::Undecided(false)),
        1 => Just(Cond::Flipped),
        1 => Just(Cond::ToolsetEmpty),
    ]
}

/// A run's group gate in the batch sweep: more often gated than an
/// operation, since a skipped or doubted group's `Update`s are what move the
/// batch apart from the walk's.
fn batch_group_cond_strategy() -> impl Strategy<Value = Cond> {
    prop_oneof![
        6 => Just(Cond::None),
        1 => Just(Cond::SwitchEq(false)),
        1 => Just(Cond::Undecided(true)),
        1 => Just(Cond::Flipped),
        1 => Just(Cond::ToolsetEmpty),
    ]
}

/// A run of consecutive `Update`s (each writing `CompileOrder` or only other
/// metadata) between `Include`s: MSBuild's batch of `Update`s, its strands
/// and what removing a fragment by its text leaves, are what this sweeps,
/// with each `Update`, and each run's group, perhaps under a gate
/// ([`batch_cond_strategy`]): an operation that does not run, or may not,
/// takes part in the batch otherwise.
fn batch_fixture_strategy() -> impl Strategy<Value = (Fixture, CaseDir)> {
    prop_oneof![Just(CaseDir::Ascii), Just(CaseDir::NonAscii)]
        .prop_flat_map(|dir| (batch_runs_strategy(dir), Just(dir)))
}

/// [`batch_fixture_strategy`]'s project under `dir`.
fn batch_runs_strategy(dir: CaseDir) -> impl Strategy<Value = Fixture> {
    let update = prop_oneof![
        1 => (
            batch_update_spec_strategy(dir),
            prop_oneof![9 => 0..5usize, 1 => 5..ORDERS.len()],
            batch_cond_strategy(),
        )
            .prop_map(|(spec, order, cond)| ItemDecl::OrderUpdate {
                spec,
                order: OrderMeta {
                    attr: Some(OrderValue::Lit(order)),
                    children: Vec::new(),
                },
                cond,
            }),
        1 => (batch_update_spec_strategy(dir), batch_cond_strategy())
            .prop_map(|(spec, cond)| ItemDecl::Boundary(Boundary::GatedMetadataUpdate(spec, cond))),
    ];
    let include = (0..3usize).prop_map(|file| ItemDecl::Include {
        item_type: ItemType::Compile,
        spec: IncludeSpec::File(file, Spelling::Bare),
        order: OrderMeta::default(),
        cond: Cond::None,
    });
    // Two distinct files after the `Update`s, so every committed case has an
    // order to get wrong.
    let after = (0..3usize, 1..3usize).prop_map(|(first, step)| {
        [first, (first + step) % 3].map(|file| ItemDecl::Include {
            item_type: ItemType::Compile,
            spec: IncludeSpec::File(file, Spelling::Bare),
            order: OrderMeta::default(),
            cond: Cond::None,
        })
    });
    // A read between two `Update`s of the run, where a restart can move the
    // order the run's last `Include`s show.
    let in_run_read = proptest::option::weighted(
        0.25,
        (proptest::sample::select(IN_RUN_READS.to_vec()), 1..5usize),
    );
    let run = (
        proptest::collection::vec(include, 0..2),
        proptest::collection::vec(update, 2..6),
        in_run_read,
        after,
    )
        .prop_map(|(before, mut updates, read, after)| {
            if let Some((read, at)) = read {
                let at = at.min(updates.len() - 1);
                updates.insert(at, ItemDecl::Boundary(Boundary::Read(read)));
            }
            before
                .into_iter()
                .chain(updates)
                .chain(after)
                .collect::<Vec<_>>()
        });
    let read = proptest::option::weighted(
        0.2,
        prop_oneof![
            Just(CompileRead::ItemCondition),
            Just(CompileRead::GroupCondition),
            Just(CompileRead::Spaced),
            Just(CompileRead::ThroughProperty),
            Just(CompileRead::UntakenChooseArm),
            Just(CompileRead::SplicedProperty),
            Just(CompileRead::CdataProperty),
            Just(CompileRead::CommentSplitMetadatum),
            Just(CompileRead::MetadatumAttributeAsXml),
            Just(CompileRead::MixedContentMetadatum),
            Just(CompileRead::SpacedFunctionProperty),
            Just(CompileRead::MetadatumNamedAsGroup),
        ],
    );
    proptest::collection::vec((run, batch_group_cond_strategy(), read), 1..4).prop_map(|runs| {
        let mut project = vec![Group::Flip];
        for (items, cond, read) in runs {
            project.push(Group::Items { cond, items });
            project.extend(read.map(Group::ReadsCompile));
        }
        Fixture {
            sdk_props: Vec::new(),
            project,
            sdk_targets: Vec::new(),
        }
    })
}

/// [`certain_compile_order_matches_msbuild`] over runs of consecutive
/// `Update`s ([`batch_fixture_strategy`]), where the walk models MSBuild's
/// batch of them. How many cases commit is
/// [`batch_cases_often_commit`]'s, on a fixed sample.
#[test]
fn update_batches_match_msbuild() {
    let cases: u32 = std::env::var("BORZOI_COMPILE_ORDER_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        source_file: Some(file!()),
        ..ProptestConfig::default()
    });
    let hits = OracleHits::default();
    runner
        .run(&batch_fixture_strategy(), |(fixture, dir)| {
            check_certain_implies_exact_under(&fixture, dir, true, &hits)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    hits.assert_every_sdk_graded("batch cases reaching the oracle", cases);
}

/// One over the commit rate [`batch_cases_often_commit`] holds its fixed
/// sample to, under each kind of directory: 3 of 202 commit under an ASCII
/// directory and 12 of 198 under the other, which the floor sits at. The
/// spelling `A.fs:v/.` ([`Spelling::VerbatimDotted`]) costs the sample 2 and
/// 3 of those: its `:` lies outside the domain the batch commits over
/// (`item_spec::key_in_invariant_domain`), though its file name `.`
/// normalises alike under every SDK, an over-decline widening the domain
/// would recover (#1237). This floor only guards the sample from rotting;
/// what checks that the batch commits where it should is the grid's
/// per-point must-commit ([`the_batch_commits_over_exactly_its_domain`]),
/// with the corners ([`corners_decline_or_match_msbuild`]).
const FLOOR_DENOMINATOR: u32 = 68;

/// [`update_batches_match_msbuild`] skips the cases the walk declines, so on
/// its own it could rot into grading (almost) nothing. Sample the strategy
/// deterministically, our walk only, and require that one in
/// [`FLOOR_DENOMINATOR`] commit to an order of two or more distinct files, one a wrong batch could get
/// wrong, under each kind of directory (strands, gated operations whose
/// outcomes differ, item-list reads that may restart the batch, keys the walk
/// does not compute and the unset `$(Src)` decline the rest). The sample is
/// fixed, so the count moves only with the walk or the generator. The floor
/// is Unix's: off Unix a multi-fragment `Update` declines
/// (`item_spec::in_domain`).
/// Each SDK's layout is held to the floor on its own ([`per_sdk`]).
#[test]
#[cfg(not(windows))]
fn batch_cases_often_commit() {
    let total = 400;
    let counts = per_sdk(|sdk| {
        let mut runner = TestRunner::deterministic();
        let strategy = batch_fixture_strategy();
        // (seen, committed) under the ASCII directory, then the other.
        let mut observable = [(0u32, 0u32); 2];
        for _ in 0..total {
            let (fixture, dir) = strategy
                .new_tree(&mut runner)
                .expect("generate fixture")
                .current();
            let (_laid, parsed) = write_and_parse_under(&fixture, dir, sdk);
            let distinct: std::collections::HashSet<String> = parsed
                .items
                .iter()
                .map(|item| full_path(&item.include))
                .collect();
            let (seen, committed) = &mut observable[usize::from(matches!(dir, CaseDir::NonAscii))];
            *seen += 1;
            *committed += u32::from(!parsed.items_uncertain && distinct.len() >= 2);
        }
        observable
    });
    for (index, name) in ["ascii", "non-ascii"].into_iter().enumerate() {
        // The sample is the same under every SDK; only the verdicts differ.
        let seen = counts[0].1[index].0;
        assert!(
            seen > 0
                && counts
                    .iter()
                    .all(|(_, observable)| observable[index].0 == seen),
            "the sample laid out no case, or not the same cases, under the {name} directory"
        );
        let committed: PerSdk<u32> = counts
            .iter()
            .map(|(sdk, observable)| (*sdk, observable[index].1))
            .collect();
        assert_floor_per_sdk(
            &format!(
                "batch cases under the {name} directory committed to an order of distinct files"
            ),
            &committed,
            seen,
            // The sample is the batch's: under an SDK it may not commit on
            // ([`BATCH_COMMITS`]) it commits nothing, by design, and that
            // SDK's oracle is held to the batch sweep's hits instead.
            |sdk, committed| {
                !BATCH_COMMITS.under(sdk.major) || committed * FLOOR_DENOMINATOR >= seen
            },
        );
    }
}

/// The property above skips uncertain cases, so on its own it could rot into
/// testing (almost) nothing if the generator, or a regression, made
/// uncertainty the norm. Sample the strategy deterministically — our parser
/// only, no oracle — and require a healthy certain fraction under each SDK's
/// layout ([`per_sdk`]).
#[test]
fn most_generated_cases_are_certain() {
    let total = 200;
    let counts = per_sdk(|sdk| {
        let mut runner = TestRunner::deterministic();
        let strategy = fixture_strategy();
        let mut certain = 0;
        for _ in 0..total {
            let fixture = strategy
                .new_tree(&mut runner)
                .expect("generate fixture")
                .current();
            let (_laid, parsed) = write_and_parse(&fixture, sdk);
            if !parsed.items_uncertain {
                certain += 1;
            }
        }
        certain
    });
    // On Unix, under an SDK the batch commits on ([`BATCH_COMMITS`]), 103 of
    // the 200 are certain: 110 without the declines of a trailing separator
    // on either side of a Compile `Update` (#1195), which cost 6, and of the
    // domain the batch commits over (#1237), which costs 1. Under an earlier
    // SDK, and off Unix, where a multi-fragment `Update` declines
    // (`item_spec::in_domain`), the floor is the one the walk held before it
    // followed the batch: 91 of the 200 are certain under SDK 8. A floor that
    // fails means the differential property is barely exercising that SDK's
    // oracle: rebalance the generator weights or investigate an
    // over-degrading evaluator.
    assert_floor_per_sdk("generated cases certain", &counts, total, |sdk, certain| {
        let floor = if cfg!(windows) || !BATCH_COMMITS.under(sdk.major) {
            9
        } else {
            10
        };
        certain * 20 >= total * floor
    });
}

/// Deterministic end-to-end pin of the harness: a fixture certain by
/// construction whose answer is known, so a rotted plumbing (SDK layout, the
/// lifted target, the oracle op) fails here without depending on generator
/// luck. It crosses every bucket, an explicit `CompileBefore`, a bucketless
/// value (dropped), an `Update` in `Sdk.targets` that moves a project item,
/// and a cleanly-false gate MSBuild must also skip.
#[test]
fn known_certain_fixture_reaches_oracle_and_matches() {
    let order = |i| OrderMeta {
        attr: Some(OrderValue::Lit(i)),
        children: Vec::new(),
    };
    let include = |spec, order| ItemDecl::Include {
        item_type: ItemType::Compile,
        spec,
        order,
        cond: Cond::None,
    };
    let fixture = Fixture {
        sdk_props: vec![Group::Items {
            cond: Cond::None,
            items: vec![ItemDecl::Include {
                item_type: ItemType::CompileBefore,
                spec: IncludeSpec::File(4, Spelling::Bare),
                order: OrderMeta::default(),
                cond: Cond::None,
            }],
        }],
        project: vec![
            Group::Items {
                cond: Cond::SwitchEq(false),
                items: vec![include(
                    IncludeSpec::File(0, Spelling::Bare),
                    OrderMeta::default(),
                )],
            },
            Group::Items {
                cond: Cond::None,
                items: vec![
                    include(IncludeSpec::File(0, Spelling::Bare), order(4)),
                    include(IncludeSpec::File(1, Spelling::Bare), OrderMeta::default()),
                    include(IncludeSpec::File(2, Spelling::Rooted), order(7)),
                    include(IncludeSpec::File(3, Spelling::Bare), order(1)),
                ],
            },
        ],
        sdk_targets: vec![Group::Items {
            cond: Cond::None,
            items: vec![ItemDecl::OrderUpdate {
                spec: UpdateSpec::Files(vec![(1, Spelling::Lower)]),
                order: OrderMeta {
                    attr: Some(OrderValue::Lit(3)),
                    children: vec![(OrderValue::Lit(0), Cond::None)],
                },
                cond: Cond::None,
            }],
        }],
    };
    // Every SDK, each held to the same assertion: a per-SDK check outside
    // [`per_sdk`] because it asserts on each, and counts nothing.
    for sdk in &shared().sdks {
        let (laid, parsed) = write_and_parse(&fixture, sdk);
        let names = |paths: &[String]| -> Vec<String> {
            paths
                .iter()
                .map(|p| {
                    Path::new(p)
                        .strip_prefix(laid.proj.parent().expect("project dir"))
                        .unwrap_or_else(|_| panic!("{p} lies outside the project"))
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        let expected = ["B.fs", "E.fs", "D.fs", "A.fs"];
        let theirs = sdk
            .oracle()
            .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
            .expect("MSBuild evaluates the canary");
        assert_eq!(
            names(&theirs),
            expected,
            "SDK {}'s MSBuild oracle changed",
            sdk.version
        );
        assert!(
            !parsed.items_uncertain,
            "the canary must be certain: {:#?}",
            parsed.diagnostics
        );
        let ours: Vec<String> = parsed
            .items
            .iter()
            .map(|item| full_path(&item.include))
            .collect();
        assert_eq!(names(&ours), expected);
    }
}

/// Our captured identity as MSBuild's `FullPath` spells it: a captured
/// include keeps its authored `.` and `..` segments (`/p/sub/../A.fs`), while
/// `FullPath` resolves them (`/p/A.fs`). Both name the same file; the order is
/// what is compared.
fn full_path(include: &Path) -> String {
    let mut out = PathBuf::new();
    for component in include.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let mut full = out.to_string_lossy().into_owned();
    // `GetFullPath` keeps a trailing separator; `components` drops it.
    if include.to_string_lossy().ends_with('/') && !full.ends_with('/') {
        full.push('/');
    }
    full
}

/// Spellings the generator does not reach, held to the same property: each
/// corner either declines or matches MSBuild exactly. Its [`Commits`] records
/// which SDKs it commits under today, so a corner that starts declining is
/// seen rather than skipped. The project directory is `case<n>/proj`, and the
/// body follows [`Group::Flip`]'s property group.
const CORNERS: &[(&str, Commits)] = &[
    // A batch holding a key the walk does not compute is pending; an
    // `Update` with an expansion character anywhere leaves it, at that
    // fragment or before, and flushes it: the order after is followed.
    (
        r#"    <Compile Update="Ü.fs" Visible="false" />
    <Compile Update="A.fs;*.fs" Visible="false" />
    <Compile Include="C.fs;A.fs;B.fs" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    // A condition-false `Update` with no fragment joins the design-time batch
    // and leaves it pending, so `A.fs` that follows flushes the stranded
    // `A.fs;A.fs`, and `A.fs;B.fs` strands `A.fs` after `B.fs;B.fs`: the
    // walk declines (codex found MSBuild puts `A.fs` first).
    (
        r#"    <Compile Update="A.fs;A.fs" Link="a" Condition="false" />
    <Compile Update=";" Link="x" Condition="false" />
    <Compile Update="A.fs" Link="b" />
    <Compile Update="B.fs;B.fs" Link="c" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />
    <Compile Include="C.fs;A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // An `Update` whose spec holds no fragment joins nothing; the `Include`
    // after it leaves the batch empty, and the next `Update` is followed.
    (
        r#"    <Compile Update=";" Link="x" />
    <Compile Include="C.fs;A.fs;B.fs" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    // An `Update` with no fragment joins the batch all the same, leaving it
    // pending: here the pending `A.fs` batch stays pending through it.
    (
        r#"    <Compile Update="A.fs" Link="a" />
    <Compile Update=";" Link="x" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        BATCH_COMMITS,
    ),
    // The SDK's order target buckets the escaped `CompileOrder` as written:
    // a padded or an escaped `CompileFirst` is in no bucket, and its items
    // are not compiled. The walk declines both.
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
    <Compile Update="A.fs;B.fs" CompileOrder=" CompileFirst " />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
    <Compile Update="A.fs;B.fs" CompileOrder="Compile%46irst" />"#,
        Commits::NO_SDK,
    ),
    // Every case variant of the folded name moves.
    (
        r#"    <Compile Include="a.fs" />
    <Compile Include="B.fs" />
    <Compile Include="A.fs" />
    <Compile Update="A.FS" CompileOrder="CompileLast" />"#,
        Commits::EVERY_SDK,
    ),
    // Up out of the project directory and back in.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
    <Compile Update="../proj/B.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="./B.fs" />
    <Compile Update="$(MSBuildProjectDirectory)/../proj/./b.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    // MSBuild trims a spelling's trailing separators before combining it with
    // the project directory, so `/` names the project directory and `/..`
    // the root: the bucketless `/` stays out of the list. The `Update`
    // follows an `Include` spelling a trailing separator, which MSBuild's
    // versions key differently (#1195), so it declines, though here both
    // agree.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="/" CompileOrder="Middle" />
    <Compile Update="/.." CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // These three match through a trailing separator, which SDK 10.0.401
    // trims and SDK 8.0.425 keeps, so the two compile them in different
    // orders: they decline (#1195). They were certain only while this
    // differential graded one SDK's MSBuild.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="$(MSBuildProjectDirectory)" />
    <Compile Update="//" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="/" />
    <Compile Update="$(MSBuildProjectDirectory)/" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="sub/" />
    <Compile Update="sub" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // Batching (F3). A repeated fragment strands the one before it, which
    // then reaches the `A.fs` included after the `Update`: declined.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="A.fs;a.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#,
        Commits::NO_SDK,
    ),
    // An escape stops batching too: declined after a literal fragment...
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="B.fs;%41.fs" CompileOrder="CompileLast" />
    <Compile Include="B.fs" />
    <Compile Include="C.fs" />"#,
        Commits::NO_SDK,
    ),
    // ...but first in the spec it strands nothing, and the spec applies
    // unbatched, in document order.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="%41.fs;B.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#,
        Commits::EVERY_SDK,
    ),
    // A fragment written as its own full path is removed by that text, so
    // repeating it strands nothing.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Update="$(MSBuildProjectDirectory)/A.fs;$(MSBuildProjectDirectory)/A.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#,
        BATCH_COMMITS,
    ),
    // `..` at the root stays at the root.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
    <Compile Update="/../../$(MSBuildProjectDirectory)/B.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    // .NET folds `é` and `É`, which the evaluator declines to decide; `ı` never
    // matches the ASCII `I`, which it commits to.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="é.fs" />
    <Compile Update="É.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="I.fs" />
    <Compile Update="ı.fs" CompileOrder="CompileFirst" />"#,
        Commits::EVERY_SDK,
    ),
    // Non-ASCII names that differ by an ASCII character need no folding.
    (
        r#"    <Compile Include="é.fs" />
    <Compile Include="é1.fs" />
    <Compile Update="É2.fs" CompileOrder="CompileFirst" />
    <Compile Update="é.fs" CompileOrder="CompileLast" />"#,
        Commits::EVERY_SDK,
    ),
    // `a:b.fs` is compared as written: its rooted spelling is another item to
    // an `Update`, and the evaluator, which keeps only the joined path,
    // declines.
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="a:b.fs" />
    <Compile Update="$(MSBuildProjectDirectory)/a:b.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="A.fs" />
    <Compile Include="a:b.fs" />
    <Compile Update="./a:b.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // MSBuild's batch of `Update`s takes only operations that run. Each of
    // these four skips `Z.fs` (or runs `A.fs;A.fs`), so `A.fs;A.fs` strands
    // `A.fs` with no batch pending and `B.fs;A.fs` strands `B.fs` with its
    // `CompileFirst`: MSBuild compiles `B.fs` first. A condition-false
    // `Update`:
    (
        r#"    <Compile Update="Z.fs" Visible="false" Condition="'$(Switch)' == 'false'" />
    <Compile Update="A.fs;A.fs" Visible="false" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // a group the walk takes on an untrusted read ([`Group::Flip`]):
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'on'"><Compile Update="Z.fs" Visible="false" /></ItemGroup>
  <ItemGroup>
    <Compile Update="A.fs;A.fs" Visible="false" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // a group the walk takes on an inexact read of a toolset property:
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(MSBuildStartupDirectory)' == ''"><Compile Update="Z.fs" Visible="false" /></ItemGroup>
  <ItemGroup>
    <Compile Update="A.fs;A.fs" Visible="false" />
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // a group the walk skips on an untrusted read, which MSBuild runs:
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'off'"><Compile Update="A.fs;A.fs" Visible="false" /></ItemGroup>
  <ItemGroup>
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // An undecided group whose only `Update` is certainly skipped changes
    // nothing, whichever way MSBuild takes it: a build skips `Z.fs`, a
    // design-time evaluation batches it, and `B.fs;A.fs` strands nothing
    // either way.
    (
        r#"  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'off'"><Compile Update="Z.fs" Visible="false" Condition="'$(Switch)' == 'false'" /></ItemGroup>
  <ItemGroup>
    <Compile Update="B.fs;A.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;B.fs" />"#,
        BATCH_COMMITS,
    ),
    // MSBuild removes the rooted `A.fs` from the batch by its spelling, so
    // `A.fs;B.fs;B.fs` joins afresh and strands `B.fs`, and `C.fs;B.fs`
    // collides on it and strands `C.fs`: MSBuild compiles `C.fs` first.
    // Declined.
    (
        r#"    <Compile Update="$(MSBuildProjectDirectory)/A.fs;$(MSBuildProjectDirectory)/A.fs" Visible="false" />
    <Compile Update="A.fs;B.fs;B.fs" Visible="false" />
    <Compile Update="C.fs;B.fs" CompileOrder="CompileFirst" />
    <Compile Include="A.fs;C.fs" />"#,
        Commits::NO_SDK,
    ),
    // No `Update` here can leave the batch past its first fragment, however
    // its gate goes: one fragment each, or an item reference first. Certain.
    (
        r#"    <Compile Include="A.fs;B.fs" />
    <Compile Update="A.fs" CompileOrder="CompileLast" />
    <Compile Update="A.fs" Visible="false" Condition="'$(Flip)' == 'on'" />
    <Compile Update="@(Compile)" Visible="false" />
  </ItemGroup>
  <ItemGroup Condition="'$(Flip)' == 'off'">
    <Compile Update="B.fs" Visible="false" />"#,
        Commits::EVERY_SDK,
    ),
    // A trailing separator on the `Include`, then on the `Update`: SDK 10
    // matches, SDK 8 does not (#1195). Both decline.
    (
        r#"    <Compile Include="C.fs;A.fs/" />
    <Compile Update="A.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Include="C.fs;A.fs" />
    <Compile Update="A.fs/" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // Spellings MSBuild's versions key differently, found by codex on #1157,
    // which every SDK this differential grades holds to a decline. (Those
    // holding a NUL are #1224's acceptance cases.)
    // A `:` in the file name, which SDK 10.0.401 keys as written and SDK
    // 8.0.425 normalises (`PathIsInvalid`).
    (
        r#"    <Compile Include="B.fs;a:b.fs" />
    <Compile Update="./a:b.fs" CompileOrder="CompileFirst" />"#,
        Commits::NO_SDK,
    ),
    // A rooted fragment holding a `(`, which SDK 8 escapes, so removing it by
    // its text strands it there.
    (
        r#"    <Compile Update="/tmp/A(x).fs;/tmp/A(x).fs" Link="a" />
    <Compile Update="B.fs;/tmp/A(x).fs" CompileOrder="CompileFirst" />
    <Compile Include="C.fs;B.fs" />"#,
        Commits::NO_SDK,
    ),
    // A corner our evaluator answers SDKs apart on, which is what shows the
    // synthetic layout reaches it as each SDK's and that a split verdict is
    // graded: `MSBuildAssemblyVersion` is `17.0` under SDK 8 and `18.0` under
    // SDK 10, so only SDK 8 takes the glob, which the harness resolves none
    // of, and declines; SDK 10 commits.
    (
        r#"    <Compile Include="A.fs;B.fs" />
    <Compile Include="*.fs" Condition="'$(MSBuildAssemblyVersion)' == '17.0'" />"#,
        Commits::from_major(10),
    ),
    // An `Include` the walk does not take, whose spec holds a NUL: SDK
    // 8.0.425's design-time evaluation keys it for the multi-fragment
    // `Update` after it and throws, where SDK 10 does not (codex, round 42).
    // The order the batch adds commits from SDK 10 only
    // (`item_pass::batch_sdk_may_commit`; NUL identities are #1224), on each
    // route a NUL takes there: the `Include`'s own gate,
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
    <Compile Include="bad%00.fs" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    // its group's,
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
  </ItemGroup>
  <ItemGroup Condition="false">
    <Compile Include="bad%00.fs" />
  </ItemGroup>
  <ItemGroup>
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    // and a property it expands.
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
  </ItemGroup>
  <PropertyGroup><P>bad%00.fs</P></PropertyGroup>
  <ItemGroup>
    <Compile Include="$(P)" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    // A namespace declaration on an item, which MSBuild reads as a metadatum
    // and so may read an item list, but which `roxmltree` keeps out of the
    // attributes the read scan reads (codex, round 43): here it restarts the
    // batch, and MSBuild puts `A.fs` first. No batch is followed in a
    // document that declares a namespace off its root
    // (`State::namespace_declared_off_root`), unprefixed or prefixed. The
    // prefixed one declines without the guard too, as one MSBuild's loader
    // may reject (`UnrecognizedAttribute`), so only the first exercises it.
    (
        r#"    <Compile Update="A.fs;A.fs" Link="a" Condition="false" />
    <Compile Update="A.fs" Link="b" />
    <Other Include="x" xmlns="@(Compile)" />
    <Compile Update="B.fs;B.fs" Link="c" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />
    <Compile Include="C.fs;A.fs;B.fs" />
    <Forced Include="y" Condition="'@(Other)' != ''" />"#,
        Commits::NO_SDK,
    ),
    (
        r#"    <Compile Update="A.fs;A.fs" Link="a" Condition="false" />
    <Compile Update="A.fs" Link="b" />
    <Other Include="x" xmlns:x="@(Compile)" />
    <Compile Update="B.fs;B.fs" Link="c" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />
    <Compile Include="C.fs;A.fs;B.fs" />
    <Forced Include="y" Condition="'@(Other)' != ''" />"#,
        Commits::NO_SDK,
    ),
    // The same without a NUL, and a NUL in a `<Choose>` arm decided against,
    // which MSBuild does not evaluate, commit from SDK 10 alike.
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
    <Compile Include="bad.fs" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    (
        r#"    <Compile Include="C.fs;A.fs;B.fs" />
  </ItemGroup>
  <Choose><When Condition="false"><ItemGroup><Compile Include="bad%00.fs" /></ItemGroup></When></Choose>
  <ItemGroup>
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />"#,
        BATCH_COMMITS,
    ),
    // A NUL that reaches another item type through a transform of Compile
    // metadata: SDK 8.0.425 throws while the `Update` of `Other` keys its
    // list, so it rejects the project; SDK 10 does not (codex, round 44). No
    // route to a NUL is listed: the order commits from SDK 10 only.
    (
        r#"    <Compile Include="A.fs;B.fs" />
    <Compile Update="A.fs;B.fs" Link="bad%00.fs" />
    <Other Include="@(Compile->'%(Link)')" />
    <Other Update="x" M="x" />"#,
        BATCH_COMMITS,
    ),
];

/// Whether [`Spelling::Hostile`]`(byte, at)` of a bare file name lies in the
/// domain the batch commits over (`item_spec::key_in_invariant_domain`): a
/// letter, a digit, a space, `.`, `_` or `-` anywhere, and `/` anywhere but
/// last. Under [`CaseDir::Ascii`], whose path holds none of the others.
fn in_invariant_domain(byte: u8, at: At) -> bool {
    byte.is_ascii_alphanumeric() || b" ._-".contains(&byte) || (byte == b'/' && at != At::Suffix)
}

/// The bytes [`hostile_grid`] draws: a letter of each case and a digit for
/// their classes, and every other printable byte but `;`, which separates
/// fragments, and so spells no identity.
fn grid_bytes() -> impl Iterator<Item = u8> {
    (0x20u8..=0x7e)
        .filter(|byte| (!byte.is_ascii_alphanumeric() || b"aZ0".contains(byte)) && *byte != b';')
}

/// The three shapes [`hostile_grid`] puts a spelling `h` of `A.fs` in, each
/// an `Update` of two fragments, which only the batch lets the walk commit
/// on: `h` in the `Update` only, in the `Include` and the `Update`, and in the
/// `Include` only. `h` is the `Update`'s second fragment, so that one which
/// leaves the batch (a `%`, say) strands `B.fs` before it rather than leaving
/// at the first fragment, where PR A's rule commits without the batch.
fn grid_shapes(h: &str) -> [String; 3] {
    let a = Spelling::Bare.of(0);
    [(a.as_str(), h), (h, h), (h, a.as_str())].map(|(include, update)| {
        format!(
            "    <Compile Include=\"C.fs;{include};B.fs\" />\n    <Compile Update=\"B.fs;{update}\" CompileOrder=\"CompileFirst\" />"
        )
    })
}

/// Every printable byte ([`grid_bytes`]) at every place ([`At`]) in a
/// fragment and an identity of the batch, each in every shape
/// ([`grid_shapes`]): the fixture, and whether it lies in the domain.
fn hostile_grid() -> Vec<(String, bool)> {
    let mut grid = Vec::new();
    for byte in grid_bytes() {
        for at in [At::Prefix, At::Interior, At::Suffix, At::Rooted] {
            let h = Spelling::Hostile(byte, at).of(0);
            for body in grid_shapes(&h) {
                grid.push((body, in_invariant_domain(byte, at)));
            }
        }
    }
    grid
}

/// The domain the batch commits over is a closed set, and this grid draws
/// all of it and the rest of the printable bytes beside it ([`hostile_grid`]).
/// Every point inside it must commit and be every SDK's order, at build and at
/// design time; every point outside it must decline. A point inside that
/// declines fails here, as does one outside that commits.
#[test]
#[cfg(not(windows))]
fn the_batch_commits_over_exactly_its_domain() {
    let mut failures = Vec::new();
    for (body, inside) in hostile_grid() {
        let fixture = Fixture {
            sdk_props: Vec::new(),
            project: vec![Group::Raw(Box::leak(body.clone().into_boxed_str()))],
            sdk_targets: Vec::new(),
        };
        // Inside the domain the batch commits under every SDK its order may
        // rest on ([`BATCH_COMMITS`]); outside it, under none.
        let commits = if inside {
            BATCH_COMMITS
        } else {
            Commits::NO_SDK
        };
        let departures = grade(&fixture, CaseDir::Ascii, true).failures(Expect::Commits(commits));
        if !departures.is_empty() {
            let side = if inside { "inside" } else { "outside" };
            failures.push(format!("{side} the domain: {departures:?}\n{body}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The spellings a Compile `Update` declines on (`item_spec`'s
/// `key_is_version_dependent`) are a closed set: an identity ending in `/` or
/// `\`. This grid makes each, on each side of the match (the `Include`, the
/// `Update`), against an `Update` writing the order, and holds each to a
/// decline: SDK 10.0.401 trims the separator and SDK 8.0.425 keeps it, so a
/// certain order would be one SDK's (#1195). A decline is the evaluator's
/// alone, whichever MSBuild grades it.
#[test]
fn trailing_separators_decline_an_order_update() {
    let mut failures = Vec::new();
    for spelling in [Spelling::TrailingSlash, Spelling::TrailingBackslash] {
        let lossy = spelling.of(0);
        let plain = Spelling::Bare.of(0);
        for (include, update) in [(&lossy, &plain), (&plain, &lossy)] {
            let body = format!(
                "    <Compile Include=\"{}\" />\n    <Compile Include=\"{include}\" />\n    <Compile Update=\"{update}\" CompileOrder=\"CompileFirst\" />",
                Spelling::Bare.of(1)
            );
            let fixture = Fixture {
                sdk_props: Vec::new(),
                project: vec![Group::Raw(Box::leak(body.clone().into_boxed_str()))],
                sdk_targets: Vec::new(),
            };
            let departures =
                grade(&fixture, CaseDir::Ascii, false).failures(Expect::Commits(Commits::NO_SDK));
            if !departures.is_empty() {
                failures.push(format!(
                    "{departures:?}, though MSBuild's versions match it differently:\n{body}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Whether a corner holds an `Update` whose spec may have several fragments:
/// a `;`, or a value the walk expands. Only those turn on the batch keys the
/// walk computes on Unix alone.
fn needs_batch_keys(body: &str) -> bool {
    body.split("Update=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .any(|spec| spec.contains(';') || spec.contains("$("))
}

#[test]
fn corners_decline_or_match_msbuild() {
    // Every corner is graded, and every failure reported, before the test
    // fails: one SDK's departure hides no other. Each SDK's verdict is held to
    // the corner's [`Commits`], so one SDK's commit stands for no other's.
    let mut failures = Vec::new();
    for (index, &(body, commits)) in CORNERS.iter().enumerate() {
        let fixture = Fixture {
            sdk_props: Vec::new(),
            project: vec![Group::Flip, Group::Raw(body)],
            sdk_targets: Vec::new(),
        };
        // Held to design-time evaluation too: its batch takes in a
        // condition-false `Update`, where a build skips it. Off Unix a
        // multi-fragment `Update` declines (`item_spec::in_domain`), so a
        // corner holding one is held there only to commit nothing wrongly.
        let expect = if cfg!(windows) && needs_batch_keys(body) {
            Expect::AnyVerdict
        } else {
            Expect::Commits(commits)
        };
        let departures = grade(&fixture, CaseDir::Ascii, true).failures(expect);
        if !departures.is_empty() {
            failures.push(format!("corner {index}: {departures:?}\n{body}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The domain check reads the identities of the `Include`s the walk takes
/// (`item_pass::note_included_key`), and no other: an `Include` under a gate
/// false from certain inputs, its own or its group's, adds no item under
/// any SDK, at design time as at build time (where a condition-false
/// `Update` is batched at design time all the same). Pinned per SDK, so
/// that an MSBuild that starts adding one is seen here.
#[test]
fn a_condition_false_include_adds_no_item() {
    let body = r#"    <Compile Include="C.fs;A.fs" />
    <Compile Include="Z(x).fs" Condition="false" />
  </ItemGroup>
  <ItemGroup Condition="false">
    <Compile Include="Y(x).fs" />"#;
    let fixture = Fixture {
        sdk_props: Vec::new(),
        project: vec![Group::Raw(body)],
        sdk_targets: Vec::new(),
    };
    let mut failures = Vec::new();
    for sdk in &shared().sdks {
        let (laid, _parsed) = write_and_parse(&fixture, sdk);
        let name = |path: &String| {
            Path::new(path)
                .file_name()
                .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned())
        };
        let build: Vec<String> = sdk
            .oracle()
            .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
            .expect("MSBuild evaluates the project")
            .iter()
            .map(name)
            .collect();
        let design: Vec<String> =
            design_time_compile_order(&laid, &fixture.project_xml(&laid.sdk), sdk)
                .iter()
                .map(name)
                .collect();
        for (mode, order) in [("build", build), ("design-time", design)] {
            if order != ["C.fs", "A.fs"] {
                failures.push(format!("SDK {}'s {mode} order: {order:?}", sdk.version));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// An item-list read between two `Update`s, in each spelling the batch sweep
/// places there ([`IN_RUN_READS`]), restarts the batch in design-time
/// evaluation under every SDK (all but one), and then `A.fs;B.fs` strands
/// `A.fs` with `CompileFirst`. A
/// read in another item's metadata happens only when that item's list is
/// computed, so a later item reads both lists to force it. Design-time
/// MSBuild's order is pinned per spelling, apart from the walk, which must
/// decline every one.
#[test]
fn an_item_list_read_between_updates_restarts_the_batch() {
    let mut failures = Vec::new();
    for read in IN_RUN_READS {
        let body: &'static str = Box::leak(
            format!(
                r#"    <Compile Update="A.fs;A.fs" Link="a" Condition="false" />
    <Compile Update="A.fs" Link="b" />
    {read}
    <Compile Update="B.fs;B.fs" Link="c" Condition="false" />
    <Compile Update="A.fs;B.fs" CompileOrder="CompileFirst" />
    <Compile Include="C.fs;A.fs;B.fs" />
    <Forced Include="y" Condition="'@(Other);@(Project)' != ''" />"#
            )
            .into_boxed_str(),
        );
        let fixture = Fixture {
            sdk_props: Vec::new(),
            project: vec![Group::Flip, Group::Raw(body)],
            sdk_targets: Vec::new(),
        };
        // MSBuild does not restart the batch through a metadatum of an item
        // named `Project` here; the walk declines it all the same.
        let restarts = !read.starts_with("<Project ");
        let expected = if restarts {
            ["A.fs", "C.fs", "B.fs"]
        } else {
            ["C.fs", "A.fs", "B.fs"]
        };
        for sdk in &shared().sdks {
            let (laid, parsed) = write_and_parse(&fixture, sdk);
            let theirs: Vec<String> =
                design_time_compile_order(&laid, &fixture.project_xml(&laid.sdk), sdk)
                    .iter()
                    .map(|path| {
                        Path::new(path).file_name().map_or_else(
                            || path.clone(),
                            |name| name.to_string_lossy().into_owned(),
                        )
                    })
                    .collect();
            if theirs != expected {
                failures.push(format!(
                    "SDK {}'s MSBuild, read {read}: {theirs:?}, pinned {expected:?}",
                    sdk.version
                ));
            }
            if !parsed.items_uncertain {
                failures.push(format!("read {read} committed:\n{body}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// MSBuild's stranded-prefix bug, pinned so that an upstream fix is seen: an
/// `Update` spec that names `A.fs` twice abandons batching at the second
/// fragment, strands the first (removed under `A.fs`, stored under its full
/// path), and the stranded fragment applies again at the end of the
/// evaluation — to the `A.fs` `Include`d *after* the `Update` too. In document
/// order only the first `A.fs` moves last (`A.fs B.fs A.fs`, the second `A.fs`
/// first); MSBuild moves both (`B.fs A.fs A.fs`). The evaluator declines.
///
/// If this starts failing on the MSBuild side, upstream has fixed the bug and
/// the decline (`DiagnosticKind::StrandedUpdatePrefix`) can be reconsidered.
#[test]
fn stranded_update_prefix_reaches_a_later_include() {
    let body = r#"    <Compile Include="A.fs" />
    <Compile Update="A.fs;./A.fs" CompileOrder="CompileLast" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />"#;
    let fixture = Fixture {
        sdk_props: Vec::new(),
        project: vec![Group::Raw(body)],
        sdk_targets: Vec::new(),
    };
    // Every SDK, each held to the same assertion: a per-SDK check outside
    // [`per_sdk`] because it asserts on each, and counts nothing.
    for sdk in &shared().sdks {
        let (laid, parsed) = write_and_parse(&fixture, sdk);
        let theirs = sdk
            .oracle()
            .target_items(&laid.proj, "FSharpSourceCodeCompileOrder", "Compile")
            .expect("MSBuild evaluates the canary");
        let dir = laid
            .proj
            .parent()
            .expect("project dir")
            .to_string_lossy()
            .into_owned();
        let names: Vec<&str> = theirs
            .iter()
            .map(|p| p.strip_prefix(&dir).expect("inside the project"))
            .collect();
        assert_eq!(
            names,
            ["/B.fs", "/A.fs", "/A.fs"],
            "SDK {}'s MSBuild no longer strands the prefix: reconsider StrandedUpdatePrefix",
            sdk.version
        );
        assert!(parsed.items_uncertain, "{:#?}", parsed.diagnostics);
        assert!(
            parsed.diagnostics.iter().any(|d| matches!(
                d.kind,
                borzoi_msbuild::DiagnosticKind::StrandedUpdatePrefix { .. }
            )),
            "{:#?}",
            parsed.diagnostics
        );
    }
}
