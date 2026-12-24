//! What the SDK's targets add to the define list for the target framework:
//! `NET`, `NET8_0`, `NETCOREAPP`, `NET8_0_OR_GREATER` and their kin.
//!
//! `AddImplicitDefineConstants` and the targets it depends on
//! (`Microsoft.NET.Sdk.BeforeCommon.targets`) work them out during the build,
//! which the walk does not run. This is that computation as a function of the
//! evaluation, over a closed domain:
//!
//! - The text of those targets is one of the three in `define_targets/`, which
//!   `framework_defines_diff` grades by running them. The comparison is of the
//!   XML's content, comments and layout aside, and not of the SDK's version, so
//!   an SDK that ships the same targets needs no change here. SDK 8 and 9 write
//!   the plain names (`NET8_0`) in their evaluation, and add the `_OR_GREATER`
//!   ones from the targets; SDK 10 and 11 add both from the targets.
//! - No document outside the SDK names, where a build would act on it, a
//!   target, property or item type those targets are, read or write
//!   ([`TOUCHED`]). A property whose *name* is only worked out during the build
//!   is not looked for: `Nerdbank.GitVersioning` sets its own that way, and a
//!   package that set one of these so could make the answer wrong.
//! - Where the targets run just before the compile (SDK 8), what the SDK's other
//!   targets write to an item type whose name they compute is not one of those
//!   either ([`RELAYS`]).
//! - From SDK 9 on, no compile may start before those targets run, and nothing
//!   but the first may start another of them ([`super::target_order`]).
//! - The framework is `.NETCoreApp`, `.NETStandard` or `.NETFramework` at a
//!   plain version, for no platform (`net8.0-windows`), and each value read is
//!   one the walk vouches for.

use std::sync::LazyLock;

use roxmltree::Node;

use super::item_pass::item_list_view;
use super::property_reads::{PropertyRead, PropertyReads};
use super::{State, is_msbuild_true};
use crate::DefineConstantsUncertaintyCauseKind as Doubt;
use crate::document::attribute;
use crate::{ForeignDefinitions, FrameworkDefinesUnknown};

/// The targets that make up the computation, in the order of [`Texts`].
pub(super) const TARGETS: [&str; 6] = [
    "GenerateTargetFrameworkDefineConstants",
    "GenerateTargetPlatformDefineConstants",
    "GenerateNETCompatibleDefineConstants",
    "GeneratePlatformCompatibleDefineConstants",
    "_DisableDiagnosticTracing",
    "AddImplicitDefineConstants",
];

/// Targets whose replacement would keep [`TARGETS`] from running.
const SCHEDULING_TARGETS: [&str; 2] = ["Build", "CoreBuild"];

/// A name [`TARGETS`] read or write, and what a document outside the SDK does
/// by naming it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Touch {
    /// A property, whose write from a target may change the result.
    Property,
    /// An item type, any item of which may.
    Item,
    /// Nothing: read only for a target platform, for which this declines
    /// whatever it holds, or only for Visual Basic.
    Nothing,
}

/// Every name in the text of [`TARGETS`]. The tests hold this to the text.
const TOUCHED: [(&str, Touch); 34] = [
    ("BackwardsCompatFrameworkDefine", Touch::Property),
    ("DefineConstants", Touch::Property),
    ("DisableDiagnosticTracing", Touch::Property),
    ("DisableImplicitFrameworkDefines", Touch::Property),
    ("ImplicitFrameworkDefine", Touch::Property),
    ("TargetFrameworkIdentifier", Touch::Property),
    ("TargetFrameworkVersion", Touch::Property),
    ("TargetPlatformIdentifier", Touch::Property),
    ("VersionlessImplicitFrameworkDefine", Touch::Property),
    ("_FrameworkIdentifierForImplicitDefine", Touch::Property),
    ("_FrameworkVersionForImplicitDefine", Touch::Property),
    ("SupportedNETCoreAppTargetFramework", Touch::Item),
    ("SupportedNETFrameworkTargetFramework", Touch::Item),
    ("SupportedNETStandardTargetFramework", Touch::Item),
    ("_CompatibleFrameworkVersions", Touch::Item),
    ("_DefineConstantsWithoutTrace", Touch::Item),
    ("_FormattedCompatibleFrameworkVersions", Touch::Item),
    ("_ImplicitDefineConstant", Touch::Item),
    ("_NETCoreAppVersionsForDefines", Touch::Item),
    ("_SupportedFrameworkVersions", Touch::Item),
    ("EffectiveTargetPlatformVersion", Touch::Nothing),
    ("FinalDefineConstants", Touch::Nothing),
    ("IncludeWindowsSDKRefFrameworkReferences", Touch::Nothing),
    ("Language", Touch::Nothing),
    ("SdkSupportedTargetPlatformVersion", Touch::Nothing),
    ("TargetPlatformVersion", Touch::Nothing),
    ("_PlatformIdentifierForImplicitDefine", Touch::Nothing),
    ("_PlatformVersionForImplicitDefine", Touch::Nothing),
    ("_SupportedPlatformCompatibleVersions", Touch::Nothing),
    ("_TargetPlatformVersionUsesCsWinRT3", Touch::Nothing),
    // The targets' own names, in `DependsOnTargets`, are `TARGETS`; these are
    // what the texts hook on to.
    ("CoreCompile", Touch::Nothing),
    ("PrepareForBuild", Touch::Nothing),
    // The one metadatum read of an item that is not for a platform.
    ("Identity", Touch::Nothing),
    ("NormalizedSupportedTargetPlatformVersion", Touch::Nothing),
];

/// The item types whose metadata say what other items the SDK's targets make of
/// them: `ResolveProjectReferences` gives a reference's output the type its
/// `OutputItemType` names, and `RunProduceContentAssets` a package's content
/// file that of its build action. These are the items those two read, and every
/// one those are made from. NuGet's restore fails on a build action it does not
/// know, so for a content file only a target could name one of [`TOUCHED`]'s.
/// `framework_defines_diff` holds this to each SDK's text.
pub(crate) const RELAYS: [&str; 14] = [
    "AnnotatedProjects",
    "ProjectReference",
    "ProjectReferenceWithConfiguration",
    "ProjectsWithNearestPlatform",
    "UpdatedAnnotatedProjects",
    "_ContentFilesToPreprocess",
    "_MSBuildProjectReference",
    "_MSBuildProjectReferenceExistent",
    "_ProcessedContentItems",
    "_ProjectReferencePlatformPossibilities",
    "_ProjectReferenceTargetFrameworkPossibilities",
    "_ProjectReferenceTargetFrameworkPossibilitiesOriginalItemSpec",
    "_ProjectsWithPlatformAssignment",
    "_TransitiveProjectReferences",
];

/// Each of [`TARGETS`]' content, or `None` where the SDK has no such target.
type Texts = [Option<String>; 6];

/// The content of an element, its layout and comments aside: its name, its
/// attributes in order of name, and its children, or its text where it has no
/// element inside, each value as MSBuild reads it. MSBuild ignores the space
/// around the elements of a group. What no graded text holds, an attribute in a
/// namespace or text that cannot be read, is kept as itself, so it matches none.
fn content(node: Node<'_, '_>) -> String {
    // On a stack of its own: a project's target may nest without bound.
    let mut out = String::new();
    let mut open = vec![Some(node)];
    while let Some(next) = open.pop() {
        let Some(node) = next else {
            out.push_str("</>");
            continue;
        };
        out.push('<');
        out.push_str(node.tag_name().name());
        let mut attributes: Vec<_> = node
            .attributes()
            .map(|a| (a.namespace(), a.name(), attribute(node, a.name())))
            .collect();
        attributes.sort_unstable();
        for (namespace, name, value) in attributes {
            match (namespace, value) {
                (None, Some(value)) => out.push_str(&format!(" {name}={value:?}")),
                (namespace, _) => out.push_str(&format!(" {{{namespace:?}}}{name}")),
            }
        }
        out.push('>');
        let texts: Option<Vec<_>> = node
            .children()
            .filter(|child| child.is_text())
            .map(crate::document::text)
            .collect();
        open.push(None);
        let Some(texts) = texts else {
            out.push_str("<unreadable/>");
            continue;
        };
        let text = texts.concat();
        let has_elements = node.children().any(|child| child.is_element());
        if !(has_elements && text.trim().is_empty()) {
            out.push_str(&format!("{text:?}"));
        }
        open.extend(
            node.children()
                .filter(Node::is_element)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(Some),
        );
    }
    out
}

/// The computation a set of texts makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Graded {
    /// Whether the targets add the plain names (`NET8_0`), which are otherwise
    /// the evaluation's.
    adds_plain_names: bool,
    /// Whether the targets run after `PrepareForBuild`, where a compile may
    /// come first ([`super::target_order`]). Otherwise they run before `CoreCompile`.
    after_prepare_for_build: bool,
    /// The item type that lists the versions of `.NETCoreApp`.
    net_core_app_versions: &'static str,
}

/// The graded texts.
static GRADED: LazyLock<[(Graded, Texts); 3]> = LazyLock::new(|| {
    let texts = |source: &str| {
        let document = crate::document::parse(source).expect("an embedded text parses");
        let mut texts = Texts::default();
        for target in document.root_element().children().filter(Node::is_element) {
            let name = attribute(target, "Name").expect("a target has a name");
            let at = TARGETS
                .iter()
                .position(|known| *known == name)
                .expect("an embedded target is one of TARGETS");
            texts[at] = Some(content(target));
        }
        texts
    };
    [
        (
            Graded {
                adds_plain_names: false,
                after_prepare_for_build: false,
                net_core_app_versions: "SupportedNETCoreAppTargetFramework",
            },
            texts(include_str!("define_targets/sdk8.targets")),
        ),
        (
            Graded {
                adds_plain_names: false,
                after_prepare_for_build: true,
                net_core_app_versions: "SupportedNETCoreAppTargetFramework",
            },
            texts(include_str!("define_targets/sdk9.targets")),
        ),
        (
            Graded {
                adds_plain_names: true,
                after_prepare_for_build: true,
                net_core_app_versions: "_NETCoreAppVersionsForDefines",
            },
            texts(include_str!("define_targets/sdk10.targets")),
        ),
    ]
});

/// The definitions of [`TARGETS`] the walk met.
#[derive(Clone, Debug, Default)]
pub(super) struct DefineTargets {
    /// The content of the last definition of each, which is the one MSBuild
    /// keeps.
    last: Texts,
}

impl DefineTargets {
    /// Record a `<Target>` named `name`.
    pub(super) fn record(&mut self, name: &str, node: Node<'_, '_>) {
        if let Some(at) = TARGETS
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name))
        {
            self.last[at] = Some(content(node));
        }
    }
}

/// What the targets add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FrameworkDefines {
    /// Exactly these symbols.
    Added(Vec<String>),
    /// They only add to the list, but not known what.
    Unknown(FrameworkDefinesUnknown),
    /// Not known what they do to the list.
    Doubted(Doubt),
}

impl State<'_> {
    /// What the SDK's define targets add to the list this evaluation ends with.
    pub(super) fn framework_defines(&self, reads: &PropertyReads) -> FrameworkDefines {
        let outside = [&self.foreign_definitions, &self.workload_definitions];
        let list = |item_type: &str| {
            let items = item_list_view(item_type, self)?;
            Some(items.into_iter().map(|item| item.identity).collect())
        };
        let disturbed = || {
            self.target_order
                .may_disturb("AddImplicitDefineConstants", outside, reads)
        };
        added(&self.define_targets, outside, reads, list, disturbed)
    }
}

fn added(
    targets: &DefineTargets,
    outside: [&ForeignDefinitions; 2],
    reads: &PropertyReads,
    list: impl Fn(&str) -> Option<Vec<String>>,
    disturbed: impl Fn() -> bool,
) -> FrameworkDefines {
    if targets.last.iter().all(Option::is_none) {
        return FrameworkDefines::Added(Vec::new());
    }
    let Some(graded) = GRADED
        .iter()
        .find(|(_, texts)| *texts == targets.last)
        .map(|(graded, _)| *graded)
    else {
        return FrameworkDefines::Doubted(Doubt::DefineTargetsUnread);
    };
    if let Some(name) = touched_outside(outside) {
        return FrameworkDefines::Doubted(Doubt::DefineInputInTarget { name });
    }
    // Those that run after `PrepareForBuild` come before the SDK's targets that
    // use a relay, or `disturbed`.
    match graded.after_prepare_for_build {
        true if disturbed() => {
            return FrameworkDefines::Unknown(FrameworkDefinesUnknown::CompileOrder);
        }
        true => {}
        false => {
            if let Some(name) = relayed(outside) {
                return FrameworkDefines::Doubted(Doubt::DefineInputInTarget { name });
            }
        }
    }
    match symbols(graded, reads, list) {
        Ok(symbols) => FrameworkDefines::Added(symbols),
        Err(why) => FrameworkDefines::Unknown(why),
    }
}

/// A name of the computation's that a document outside the SDK names where a
/// build would act on it.
fn touched_outside(outside: [&ForeignDefinitions; 2]) -> Option<String> {
    let any = |named: &dyn Fn(&ForeignDefinitions) -> bool| outside.iter().any(|of| named(of));
    TARGETS
        .into_iter()
        .chain(SCHEDULING_TARGETS)
        .find(|name| any(&|of| of.defines_target(name)))
        .or_else(|| {
            TOUCHED
                .into_iter()
                .find(|(name, touch)| match touch {
                    Touch::Property => any(&|of| of.names_property_at_build_time(name)),
                    Touch::Item => any(&|of| of.defines_item(name)),
                    Touch::Nothing => false,
                })
                .map(|(name, _)| name)
        })
        .map(str::to_string)
        // An escaped name may be any of them.
        .or_else(|| {
            outside
                .iter()
                .find_map(|of| of.escaped_build_time_property())
        })
}

/// The item type by which a document outside the SDK may have the SDK's targets
/// write an item of [`TOUCHED`]'s.
fn relayed(outside: [&ForeignDefinitions; 2]) -> Option<String> {
    let touched = |item_type: &str| {
        TOUCHED
            .iter()
            .any(|(name, touch)| *touch == Touch::Item && name.eq_ignore_ascii_case(item_type))
    };
    outside
        .iter()
        .flat_map(|of| of.output_item_types())
        .find(|item_type| item_type.is_none_or(touched))
        .map(|item_type| item_type.unwrap_or("OutputItemType").to_string())
        .or_else(|| {
            RELAYS
                .into_iter()
                .find(|name| outside.iter().any(|of| of.writes_item_at_build_time(name)))
                .map(str::to_string)
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// `.NETCoreApp`, .NET 5 and later included.
    Core,
    /// `.NETStandard`.
    Standard,
    /// `.NETFramework`.
    Framework,
}

/// A version as `[MSBuild]::VersionLessThanOrEquals` compares it, a component
/// left out being zero.
type Version = [u32; 4];

/// `text` as a version of two to four components, each short enough that
/// MSBuild reads it too, and written without a leading zero.
fn version(text: &str) -> Option<Version> {
    let mut version = Version::default();
    let components: Vec<&str> = text.split('.').collect();
    if !(2..=4).contains(&components.len()) {
        return None;
    }
    for (slot, component) in version.iter_mut().zip(components) {
        let plain = (1..=6).contains(&component.len())
            && component.bytes().all(|b| b.is_ascii_digit())
            && (component.len() == 1 || !component.starts_with('0'));
        *slot = plain.then(|| component.parse().ok()).flatten()?;
    }
    Some(version)
}

/// The computation, for the framework of `reads`.
fn symbols(
    graded: Graded,
    reads: &PropertyReads,
    list: impl Fn(&str) -> Option<Vec<String>>,
) -> Result<Vec<String>, FrameworkDefinesUnknown> {
    let undecided = |name: &str| FrameworkDefinesUnknown::Input {
        name: name.to_string(),
    };
    let input = |name: &str| match reads.read(name) {
        PropertyRead::Unset => Ok(String::new()),
        PropertyRead::Value(value) => Ok(value),
        _ => Err(undecided(name)),
    };
    if is_msbuild_true(&input("DisableImplicitFrameworkDefines")?) {
        return Ok(Vec::new());
    }
    let (family, list_type) = match input("TargetFrameworkIdentifier")?.as_str() {
        "" => return Ok(Vec::new()),
        ".NETCoreApp" => (Family::Core, graded.net_core_app_versions),
        ".NETStandard" => (Family::Standard, "SupportedNETStandardTargetFramework"),
        ".NETFramework" => (Family::Framework, "SupportedNETFrameworkTargetFramework"),
        _ => return Err(undecided("TargetFrameworkIdentifier")),
    };
    let target = input("TargetFrameworkVersion")?;
    let target = target
        .strip_prefix('v')
        .and_then(|text| Some((text.to_string(), version(text)?)))
        .ok_or_else(|| undecided("TargetFrameworkVersion"))?;
    const FIVE: Version = [5, 0, 0, 0];
    let net_5_up = family == Family::Core && target.1 >= FIVE;
    if net_5_up && !input("TargetPlatformIdentifier")?.is_empty() {
        return Err(FrameworkDefinesUnknown::TargetPlatform);
    }

    // `_FrameworkIdentifierForImplicitDefine`, as the last write leaves it.
    let prefix = match family {
        Family::Core if net_5_up => "NET",
        Family::Core => "NETCOREAPP",
        Family::Standard => "NETSTANDARD",
        Family::Framework => "NET",
    };
    let formatted = |version: &str| match family {
        Family::Framework => version.replace('.', ""),
        Family::Core | Family::Standard => version.replace('.', "_"),
    };
    let mut symbols = Vec::new();
    match graded.adds_plain_names {
        true => {
            symbols.push(match family {
                Family::Framework => "NETFRAMEWORK".to_string(),
                _ => prefix.to_string(),
            });
            symbols.push(format!("{prefix}{}", formatted(&target.0)));
            if net_5_up {
                symbols.push("NETCOREAPP".to_string());
            } else {
                // The target leaves what the evaluation gave it.
                let given = "BackwardsCompatFrameworkDefine";
                if !input(given)?.is_empty() {
                    return Err(undecided(given));
                }
            }
        }
        // The evaluation wrote those names, and this one, which a later write
        // may have changed.
        false => {
            let given = "_FrameworkIdentifierForImplicitDefine";
            if input(given)? != prefix {
                return Err(undecided(given));
            }
        }
    }
    let moniker = match family {
        Family::Core => ".NETCoreApp,Version=v",
        Family::Standard => ".NETStandard,Version=v",
        Family::Framework => ".NETFramework,Version=v",
    };
    for identity in list(list_type).ok_or_else(|| undecided(list_type))? {
        let (text, supported) = identity
            .strip_prefix(moniker)
            .and_then(|text| Some((text, version(text)?)))
            .ok_or_else(|| undecided(list_type))?;
        if supported > target.1 {
            continue;
        }
        let prefix = match family {
            Family::Core if supported < FIVE => "NETCOREAPP",
            _ => prefix,
        };
        symbols.push(format!("{prefix}{}_OR_GREATER", formatted(text)));
    }
    Ok(symbols)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Every name the graded texts hold is in [`TOUCHED`] or [`TARGETS`], and
    /// [`TOUCHED`] holds no other: a text added with a name not judged fails.
    #[test]
    fn every_name_in_the_graded_texts_is_judged() {
        let mut named = BTreeSet::new();
        let mut take = |text: &str| {
            for (at, _) in text.match_indices(['$', '@', '%']) {
                let rest = &text[at + 1..];
                let Some(rest) = rest.strip_prefix('(') else {
                    continue;
                };
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                named.insert(rest[..end].to_string());
                // `%(Item.Metadatum)`.
                if text.as_bytes()[at] == b'%'
                    && let Some(metadatum) = rest[end..].strip_prefix('.')
                {
                    let end = metadatum.find(')').expect("a closed reference");
                    named.insert(metadatum[..end].to_string());
                }
            }
        };
        let mut elements = BTreeSet::new();
        for source in [
            include_str!("define_targets/sdk8.targets"),
            include_str!("define_targets/sdk9.targets"),
            include_str!("define_targets/sdk10.targets"),
        ] {
            let document = crate::document::parse(source).unwrap();
            for node in document.descendants().filter(Node::is_element) {
                for attribute in node.attributes() {
                    take(attribute.value());
                    if ["DependsOnTargets", "BeforeTargets", "AfterTargets"]
                        .contains(&attribute.name())
                    {
                        elements.extend(attribute.value().split(';').map(str::to_string));
                    }
                }
                for text in node.children().filter_map(crate::document::text) {
                    take(&text);
                }
                if node
                    .parent_element()
                    .is_some_and(|p| ["PropertyGroup", "ItemGroup"].contains(&p.tag_name().name()))
                {
                    elements.insert(node.tag_name().name().to_string());
                }
            }
        }
        named.append(&mut elements);
        // `$([MSBuild]::…)`.
        named.remove("");
        for target in TARGETS {
            named.remove(target);
        }
        let judged: BTreeSet<String> = TOUCHED.iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!(judged.len(), TOUCHED.len(), "a name is judged once");
        assert_eq!(named, judged);
    }

    #[test]
    fn a_version_is_read_only_where_msbuild_reads_the_same() {
        assert_eq!(version("8.0"), Some([8, 0, 0, 0]));
        assert_eq!(version("4.7.2"), Some([4, 7, 2, 0]));
        for text in [
            "",
            "8",
            "8.",
            ".0",
            "08.0",
            "8.0.0.0.0",
            "8.0-rc",
            "8. 0",
            "1234567.0",
        ] {
            assert_eq!(version(text), None, "{text:?}");
        }
    }

    /// The comparison sees content: not layout, comments or the order of
    /// attributes, but every value, name, and nesting.
    #[test]
    fn content_is_compared_layout_aside() {
        let read = |source: &str| {
            let document = crate::document::parse(source).unwrap();
            content(document.root_element())
        };
        let text = "<T A='1' B='2'><G><P C=' x '>v</P></G></T>";
        for same in [
            "<T B='2' A='1'><G><P C=' x '>v</P></G></T>",
            "<T A='1'\r\n   B='2'>\n <!-- note -->\n <G>\r\n<P C=' x '>v</P>\n</G></T>",
        ] {
            assert_eq!(read(same), read(text), "{same}");
        }
        for other in [
            "<T A='1' B='2'><G><P C='x'>v</P></G></T>",
            "<T A='1' B='2'><G><P C=' x '>v </P></G></T>",
            "<T A='1' B='2'><G/><P C=' x '>v</P></T>",
            "<T A='1' B='2'><G><P C=' x '>v</P>w</G></T>",
            "<T A='1'><G><P C=' x '>v</P></G></T>",
            // MSBuild does not normalise a value's line break to a space.
            "<T A='1' B='2'><G><P C='\nx '>v</P></G></T>",
            "<T A='1' B='2'><G><P C=' x '>v\n</P></G></T>",
            "<T A='1' B='2'><G><P C=' x '><![CDATA[v]]></P></G></T>",
            "<T xmlns:n='n' A='1' n:B='2' B='2'><G><P C=' x '>v</P></G></T>",
        ] {
            assert_ne!(read(other), read(text), "{other}");
        }
    }
}
