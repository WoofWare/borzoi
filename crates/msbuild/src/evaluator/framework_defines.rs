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
//!   an SDK that ships the same targets needs no change here. SDK 10 and 11
//!   share one, and it is their symbols this works out. Of SDK 8's and SDK 9's it
//!   says only that they add to the list, whatever starts them and whenever.
//! - The walk met them, where the project has an SDK. An evaluation that did not is
//!   not of the build that compiles: with `TargetFrameworks` set where the SDK reads
//!   it, and `TargetFramework` not, it is of one that starts a build for each.
//! - No document outside the SDK names, where a build would act on it, a
//!   target, property or item type those targets are, read or write
//!   ([`TOUCHED`]). A property whose *name* is only worked out during the build
//!   is not looked for: `Nerdbank.GitVersioning` sets its own that way, and a
//!   package that set one of these so could make the answer wrong. Nor does one
//!   run the F# compiler's task.
//! - The SDK's targets run in the SDK's own order until those have
//!   ([`super::target_order`]), and the project's own files do no more to it than
//!   [`super::own_files`] lists.
//! - The framework is `.NETCoreApp`, `.NETStandard` or `.NETFramework` at a
//!   plain version, for no platform (`net8.0-windows`), and each value read is
//!   one the walk vouches for.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use roxmltree::Node;

use super::item_pass::item_list_view;
use super::property_reads::PropertyReads;
use super::{State, is_msbuild_true};
use crate::DefineConstantsUncertaintyCauseKind as Doubt;
use crate::document::{attribute, element_name, every_child, msbuild_children};
use crate::{ForeignDefinitions, FrameworkDefinesUnknown};

/// The targets that make up the computation, in the order of [`DefineTargets`].
pub(crate) const TARGETS: [&str; 6] = [
    "GenerateTargetFrameworkDefineConstants",
    "GenerateTargetPlatformDefineConstants",
    "GenerateNETCompatibleDefineConstants",
    "GeneratePlatformCompatibleDefineConstants",
    "_DisableDiagnosticTracing",
    "AddImplicitDefineConstants",
];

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
        out.push_str(element_name(node));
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
        let texts: Option<Vec<_>> = every_child(node)
            .filter(|child| child.is_text())
            .map(crate::document::text)
            .collect();
        open.push(None);
        let Some(texts) = texts else {
            out.push_str("<unreadable/>");
            continue;
        };
        let text = texts.concat();
        let has_elements = every_child(node).any(|child| child.is_element());
        if !(has_elements && text.trim().is_empty()) {
            out.push_str(&format!("{text:?}"));
        }
        open.extend(
            every_child(node)
                .filter(Node::is_element)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(Some),
        );
    }
    out
}

/// What is known of the targets of a graded text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Graded {
    /// That they add to the list ([`symbols`] says what), after
    /// `PrepareForBuild`.
    Modelled,
    /// That they add to the list.
    Adds,
}

/// The graded texts.
static GRADED: LazyLock<[(Graded, DefineTargets); 3]> = LazyLock::new(|| {
    let read = DefineTargets::read;
    [
        (
            Graded::Adds,
            read(include_str!("define_targets/sdk8.targets")),
        ),
        (
            Graded::Adds,
            read(include_str!("define_targets/sdk9.targets")),
        ),
        (
            Graded::Modelled,
            read(include_str!("define_targets/sdk10.targets")),
        ),
    ]
});

/// The definitions of [`TARGETS`] the walk met: the content of the last of each,
/// which is the one MSBuild keeps, or `None` where there is none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DefineTargets {
    last: [Option<String>; 6],
}

impl DefineTargets {
    /// Those of `source`, a graded text.
    fn read(source: &str) -> Self {
        let document = crate::document::parse(source).expect("an embedded text parses");
        let mut read = Self::default();
        for target in msbuild_children(document.root_element()) {
            let name = attribute(target, "Name").expect("a target has a name");
            assert!(TARGETS.contains(&&*name), "`{name}` is one of {TARGETS:?}");
            read.record(&name, target);
        }
        read
    }

    /// Record a `<Target>` named `name`.
    pub(super) fn record(&mut self, name: &str, node: Node<'_, '_>) {
        let known = |known: &&str| known.eq_ignore_ascii_case(name);
        if let Some(at) = TARGETS.iter().position(known) {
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
        let entry = &self.entry_project_path;
        let in_order = || {
            let own = self.outside_files.own(entry, reads);
            if let Some(found) = own.arrangement(&self.target_order, outside[0]) {
                return Err(FrameworkDefinesUnknown::Arrangement(found));
            }
            let started = self.target_order.started_early(outside, reads);
            let started = started.ok_or(FrameworkDefinesUnknown::CompileOrder)?;
            match own.early_target(&self.target_order, outside, &started) {
                Some(found) => Err(FrameworkDefinesUnknown::Arrangement(found)),
                None => Ok(()),
            }
        };
        let builds = if self.sdk_tolerance_roots.is_empty() {
            Builds::NoSdk
        } else if self.target_order.builds_here() {
            Builds::Here
        } else {
            Builds::Elsewhere
        };
        let targets = &self.define_targets;
        added(targets, builds, outside, entry, reads, list, in_order)
    }
}

/// Whether the build of an evaluation is one that comes to the SDK's define targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Builds {
    /// There is no SDK to have any.
    NoSdk,
    /// Its `Build` leads there ([`super::target_order::TargetOrder::builds_here`]).
    Here,
    /// It does not.
    Elsewhere,
}

fn added(
    targets: &DefineTargets,
    builds: Builds,
    outside: [&ForeignDefinitions; 2],
    entry: &Path,
    reads: &PropertyReads,
    list: impl Fn(&str) -> Option<Vec<String>>,
    in_order: impl Fn() -> Result<(), FrameworkDefinesUnknown>,
) -> FrameworkDefines {
    // With or without the SDK's targets, one outside it may compile, or write the
    // list.
    if let Some(file) = first_file(outside.iter().flat_map(|of| &of.compiles), entry) {
        return FrameworkDefines::Doubted(Doubt::CompilerRunOutsideSdk { file });
    }
    if let Some((name, file)) = touched_outside(outside, entry) {
        return FrameworkDefines::Doubted(Doubt::DefineInputInTarget { name, file });
    }
    let has_targets = targets.last.iter().any(Option::is_some);
    match (builds, has_targets) {
        (Builds::Here, true) => {}
        // Nothing adds a symbol to a project of no SDK.
        (Builds::NoSdk, false) => return FrameworkDefines::Added(Vec::new()),
        // This build compiles nothing, or is not one the walk saw whole: the list may
        // then not be the one a compile is handed at all.
        _ => return FrameworkDefines::Doubted(Doubt::DefineTargetsMissing),
    }
    let Some(graded) = GRADED
        .iter()
        .find(|(_, known)| known == targets)
        .map(|(graded, _)| *graded)
    else {
        return FrameworkDefines::Doubted(Doubt::DefineTargetsUnread);
    };
    if graded == Graded::Adds {
        return FrameworkDefines::Unknown(FrameworkDefinesUnknown::OlderSdk);
    }
    match in_order().and_then(|()| symbols(reads, list)) {
        Ok(symbols) => FrameworkDefines::Added(symbols),
        Err(why) => FrameworkDefines::Unknown(why),
    }
}

/// The file of `files` to name to a user: the `entry` project where it is one.
fn first_file<'a>(files: impl Iterator<Item = &'a PathBuf>, entry: &Path) -> Option<PathBuf> {
    files.min_by_key(|file| **file != entry).cloned()
}

/// A name of the computation's that a document outside the SDK names where a
/// build would act on it, and that document.
fn touched_outside(outside: [&ForeignDefinitions; 2], entry: &Path) -> Option<(String, PathBuf)> {
    let targets = TARGETS.into_iter().map(|name| {
        let files = outside.iter().flat_map(|of| of.target_files(name));
        (name, first_file(files, entry))
    });
    let touched = TOUCHED.into_iter().map(|(name, touch)| {
        let file = match touch {
            Touch::Property => first_file(
                outside
                    .iter()
                    .flat_map(|of| of.build_time_property_files(name)),
                entry,
            ),
            Touch::Item => first_file(outside.iter().flat_map(|of| of.item_files(name)), entry),
            Touch::Nothing => None,
        };
        (name, file)
    });
    targets
        .chain(touched)
        .find_map(|(name, file)| Some((name.to_string(), file?)))
        // An escaped name may be any of them.
        .or_else(|| {
            let mut documents = outside.into_iter();
            let (name, files) = documents.find_map(|of| of.escaped_build_time_property())?;
            Some((name, first_file(files.iter(), entry)?))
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
    reads: &PropertyReads,
    list: impl Fn(&str) -> Option<Vec<String>>,
) -> Result<Vec<String>, FrameworkDefinesUnknown> {
    let undecided = |name: &str| FrameworkDefinesUnknown::Input {
        name: name.to_string(),
    };
    let input = |name: &str| reads.in_a_target(name).ok_or_else(|| undecided(name));
    if is_msbuild_true(&input("DisableImplicitFrameworkDefines")?) {
        return Ok(Vec::new());
    }
    let (family, list_type) = match input("TargetFrameworkIdentifier")?.as_str() {
        "" => return Ok(Vec::new()),
        ".NETCoreApp" => (Family::Core, "_NETCoreAppVersionsForDefines"),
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
    let mut symbols = vec![
        match family {
            Family::Framework => "NETFRAMEWORK".to_string(),
            _ => prefix.to_string(),
        },
        format!("{prefix}{}", formatted(&target.0)),
    ];
    if net_5_up {
        symbols.push("NETCOREAPP".to_string());
    } else {
        // The target leaves what the evaluation gave it.
        let given = "BackwardsCompatFrameworkDefine";
        if !input(given)?.is_empty() {
            return Err(undecided(given));
        }
    }
    let moniker = match family {
        Family::Core => ".NETCoreApp,Version=v",
        Family::Standard => ".NETStandard,Version=v",
        Family::Framework => ".NETFramework,Version=v",
    };
    // The SDK adds .NET Core's own after the rest.
    let mut older = Vec::new();
    let mut seen = BTreeSet::new();
    for identity in list(list_type).ok_or_else(|| undecided(list_type))? {
        // MSBuild groups items of one identity, which none is in the SDK's list.
        if !seen.insert(identity.clone()) {
            return Err(undecided(list_type));
        }
        let (text, supported) = identity
            .strip_prefix(moniker)
            .and_then(|text| Some((text, version(text)?)))
            .ok_or_else(|| undecided(list_type))?;
        if supported > target.1 {
            continue;
        }
        let (prefix, symbols) = match family {
            Family::Core if supported < FIVE => ("NETCOREAPP", &mut older),
            _ => (prefix, &mut symbols),
        };
        symbols.push(format!("{prefix}{}_OR_GREATER", formatted(text)));
    }
    symbols.append(&mut older);
    Ok(symbols)
}

/// The properties and item types whose write may change the result.
#[cfg(feature = "test-support")]
pub(crate) fn inputs() -> impl Iterator<Item = &'static str> {
    let acts = |(name, touch): (&'static str, Touch)| (touch != Touch::Nothing).then_some(name);
    TOUCHED.into_iter().filter_map(acts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::every_descendant;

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
            for node in every_descendant(document.root_element()).filter(Node::is_element) {
                for attribute in node.attributes() {
                    take(attribute.value());
                    if ["DependsOnTargets", "BeforeTargets", "AfterTargets"]
                        .contains(&attribute.name())
                    {
                        elements.extend(attribute.value().split(';').map(str::to_string));
                    }
                }
                for text in every_child(node).filter_map(crate::document::text) {
                    take(&text);
                }
                if node
                    .parent_element()
                    .is_some_and(|p| ["PropertyGroup", "ItemGroup"].contains(&element_name(p)))
                {
                    elements.insert(element_name(node).to_string());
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
