//! The symbols a compile is handed where a project's own targets change what
//! runs before it (`evaluator::target_order`), held to a build (#1250).
//!
//! From SDK 9 on, `AddImplicitDefineConstants` runs after `PrepareForBuild`. A
//! project that compiles sooner hands fsc none of what it adds, and one that
//! runs a target it depends on sooner may change what that is. So each case is
//! a real SDK project with a target of its own, and the property is the one a
//! reader of the list needs: **where the verdict is `Certain`, the list is the
//! `$(DefineConstants)` that every `CoreCompile` sees**, but for `TRACE`, which the
//! walk does not model yet. A list that is only retained must be part of it.
//!
//! A case draws:
//!
//! - [`Place`]: what makes the target run;
//! - [`Means`]: how it runs another;
//! - [`Route`]: how it names that other;
//! - the other itself: the compile, or any target the SDK defines;
//! - the XML of it all: names in another case or under a prefix, and values
//!   and bodies in every spelling of `hostile::xml`, or parted by comments.
//!
//! A [`Reference`] is a means of its own: it fills the define targets' items from
//! another project's output.
//!
//! The SDK's `Compile`, `ResolveReferences` and `ResolvePackageAssets` are
//! replaced by ones that need no restore, and `CoreCompile` by one that notes the list it sees and does not
//! depend on `PrepareForBuild`, so that every place can come first.
//!
//! [`witnesses`] are cases whose outcome is known: that each place, means and
//! route does change the list, so none is inert, and that the walk commits to
//! what ordinary packages do, so that declining everything fails.
//! [`spelled_bodies`] has every spelling of a body once.
//! `BORZOI_FRAMEWORK_DEFINES_SDKS` adds SDKs, as for `framework_defines_diff`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::host_fs;
use borzoi_oracle_harness::hostile::{Dimension, coverage, xml};

use crate::common::{Oracle, SplitMix64, soak_parameters};
use crate::framework_defines_diff::{Ours, graded_sdks, ours};

/// What makes the target `Mine` run.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Before(String),
    After(String),
    /// Named by a hook on `PrepareForBuild` that is spelled this way, in a file
    /// of the name `PrepareForBuild.targets`.
    AfterSpelled(&'static str),
    /// After a target that itself runs after `PrepareForBuild`.
    AfterHooked,
    /// The value `PrepareForBuildDependsOn` has from the evaluation.
    Listed,
    /// The value `PrepareForBuildDependsOn` is given by a target before `BeforeBuild`.
    ListedByTarget,
    /// The same, by a task's output, whose property is spelled this way.
    ListedByTask(&'static str),
    Initial,
    /// `InitialTargets`, by a property that is given another value later.
    InitialSpelled,
    /// Before a `Build` whose condition is false: MSBuild skips the targets it
    /// depends on and still runs its hooks.
    BeforeSkippedBuild,
    AfterSkippedBuild,
    /// The same, where a target makes the condition false.
    AfterBuildSkippedByTarget,
    /// Nothing.
    Unhooked,
}

/// The targets whose hooks reach each part of the walk.
const HOOKED: [&str; 9] = [
    "Build",
    "CoreBuild",
    "BeforeBuild",
    "PrepareForBuild",
    "GetFrameworkPaths",
    "GenerateNETCompatibleDefineConstants",
    "AddImplicitDefineConstants",
    "ResolveReferences",
    "CoreCompile",
];

fn places() -> Vec<Place> {
    let mut places = Vec::new();
    for target in HOOKED {
        places.push(Place::Before(target.to_string()));
        places.push(Place::After(target.to_string()));
    }
    places.extend([
        Place::AfterSpelled("prepareFORbuild"),
        Place::AfterSpelled("Prepare%46orBuild"),
        Place::AfterSpelled("Absent ; $(Hook)"),
        Place::AfterSpelled("$(MSBuildThisFileName)"),
        Place::AfterHooked,
        Place::Listed,
        Place::ListedByTarget,
        Place::ListedByTask("PrepareForBuildDependsOn"),
        Place::ListedByTask("%50repareForBuildDependsOn"),
        Place::Initial,
        Place::InitialSpelled,
        Place::BeforeSkippedBuild,
        Place::AfterSkippedBuild,
        Place::AfterBuildSkippedByTarget,
        Place::Unhooked,
    ]);
    places
}

/// How `Mine` runs the target it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Means {
    DependsOn,
    /// A task of this name, given `Targets`.
    Call(&'static str),
    /// A task of this name, given `Projects` and `Targets`.
    Build(&'static str),
    /// The `MSBuild` task, given a separator of its own, by an attribute of
    /// this name.
    BuildSeparated(&'static str),
    /// The `MSBuild` task, given this list of targets, which names none: the
    /// project's `DefaultTargets` name the other.
    BuildDefault(&'static str),
    /// The task that fails, and `OnError`, in a target that a call ignoring the
    /// failure runs.
    OnError,
    /// A target of the SDK's whose `MSBuild` task builds this project again, by
    /// a target the other is hooked before.
    Restore,
    /// `ResolveProjectReferences`, of a reference whose output is one of the
    /// define targets' items. The other is not run.
    Reference(Reference),
}

/// How a project reference says where its output goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reference {
    /// To an item no define target reads.
    Harmless,
    Attribute,
    Element,
    /// By a property.
    Property,
    /// By the default of the item type.
    Definition,
    /// By the item another is made from.
    Copied,
    /// By a target.
    Written,
    /// By a task.
    WrittenByTask,
}

const REFERENCES: [Reference; 8] = [
    Reference::Harmless,
    Reference::Attribute,
    Reference::Element,
    Reference::Property,
    Reference::Definition,
    Reference::Copied,
    Reference::Written,
    Reference::WrittenByTask,
];

const MEANS: [Means; 21] = [
    Means::DependsOn,
    Means::Call("CallTarget"),
    Means::Call("calltarget"),
    Means::Call("Microsoft.Build.Tasks.CallTarget"),
    Means::Call("Tasks.CallTarget"),
    Means::Build("MSBuild"),
    Means::Build("Microsoft.Build.Tasks.MSBuild"),
    Means::BuildSeparated("TargetAndPropertyListSeparators"),
    Means::BuildSeparated("targetandpropertylistseparators"),
    Means::BuildDefault(""),
    Means::BuildDefault(" ; "),
    Means::OnError,
    Means::Restore,
    Means::Reference(REFERENCES[0]),
    Means::Reference(REFERENCES[1]),
    Means::Reference(REFERENCES[2]),
    Means::Reference(REFERENCES[3]),
    Means::Reference(REFERENCES[4]),
    Means::Reference(REFERENCES[5]),
    Means::Reference(REFERENCES[6]),
    Means::Reference(REFERENCES[7]),
];

/// How `Mine` names a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Plain,
    UpperCase,
    Padded,
    Escaped,
    /// By one that depends on it.
    Through,
    /// By one whose own name is escaped.
    ThroughEscaped,
    ThroughNonAscii,
    ThroughSeparator,
    /// By a property the evaluation gives a value.
    Property,
    HalfProperty,
    Function,
    /// By a property a target gives one, in a body.
    Written,
    HalfWritten,
    /// By a property a task gives one.
    WrittenByTask,
    /// By a property a target of the SDK's gives one: `NETSTANDARD`.
    WrittenBySdk,
    /// By the name of the file the text is in.
    FileName,
    /// By whether the task before succeeded.
    LastTaskResult,
    Item,
    Batched,
    /// It names a target that does nothing.
    Inert,
}

const ROUTES: [Route; 20] = [
    Route::Plain,
    Route::UpperCase,
    Route::Padded,
    Route::Escaped,
    Route::Through,
    Route::ThroughEscaped,
    Route::ThroughNonAscii,
    Route::ThroughSeparator,
    Route::Property,
    Route::HalfProperty,
    Route::Function,
    Route::Written,
    Route::HalfWritten,
    Route::WrittenByTask,
    Route::WrittenBySdk,
    Route::FileName,
    Route::LastTaskResult,
    Route::Item,
    Route::Batched,
    Route::Inert,
];

/// What may part a body, as MSBuild reads across it.
const PARTINGS: [&str; 6] = [
    "<!--c-->",
    "<!--a--> <!--b-->",
    "<!--a-->\n  <!--b-->",
    "<?p d?>",
    "<![CDATA[]]>",
    "<b/>",
];

/// The names of properties that stand for a construct or a task elsewhere, where
/// MSBuild reads their case.
const CONSTRUCTS: [&str; 4] = ["output", "itemGroup", "target", "callTarget"];

/// The one thing a [`Writer`] does otherwise, wherever it may.
#[derive(Clone, Copy, Debug)]
enum Forced {
    /// A body, spelled so.
    Spelt(xml::How),
    /// A body, parted by this.
    Parted(&'static str),
    /// The name of a property.
    Property(&'static str),
}

fn part(text: &str, at: usize, parting: &str) -> String {
    let (before, after) = text.split_at(at);
    format!("{before}{parting}{after}")
}

/// A writer of XML that strays from its usual spelling one time in `stray`, or
/// never.
struct Writer<'a> {
    rng: Option<(&'a mut SplitMix64, usize)>,
    forced: Option<Forced>,
    hostile: BTreeSet<Dimension>,
}

impl Writer<'_> {
    /// A random number, where this one strays.
    fn strays(&mut self) -> Option<u64> {
        let (rng, stray) = self.rng.as_mut()?;
        (rng.below(*stray) == 0).then(|| rng.next())
    }

    fn spelt(&mut self, text: &str, place: xml::Place) -> String {
        if let Some((rng, _)) = &mut self.rng
            && let Some(entry) = xml::alphabet().sample(rng.next())
            && let Some(spelt) = xml::spell(text, entry.value, place)
        {
            self.hostile.insert(entry.dimension);
            return spelt.xml;
        }
        xml::escape(text, place).expect("every text is one XML can hold")
    }

    /// `name`, which stands for a construct, a task or a parameter.
    fn name(&mut self, name: &str) -> String {
        match self.strays() {
            Some(n) if n % 3 == 0 => name.to_ascii_lowercase(),
            Some(n) if n % 3 == 1 => name.to_ascii_uppercase(),
            Some(_) => format!("m:{name}"),
            None => name.to_string(),
        }
    }

    /// The name of a property, `usual` or one that stands for a construct
    /// elsewhere.
    fn property(&mut self, usual: &str) -> String {
        if let Some(Forced::Property(name)) = self.forced {
            return name.to_string();
        }
        match self.strays() {
            Some(n) => CONSTRUCTS[n as usize % CONSTRUCTS.len()].to_string(),
            None => usual.to_string(),
        }
    }

    fn element(&mut self, name: &str, attributes: &[(&str, &str)], inside: &str) -> String {
        let name = self.name(name);
        let mut out = format!("<{name}");
        for (attribute, value) in attributes {
            let attribute = self.name(attribute);
            let value = self.spelt(value, xml::Place::Attribute);
            out.push_str(&format!(" {attribute}=\"{value}\""));
        }
        out.push_str(&format!(">{inside}</{name}>"));
        out
    }

    /// The text of a property.
    fn body(&mut self, text: &str) -> String {
        match self.forced {
            Some(Forced::Spelt(how)) => {
                if let Some(spelt) = xml::spell(text, how, xml::Place::Element) {
                    let entries = xml::alphabet().entries();
                    let entry = entries.iter().find(|entry| entry.value == how);
                    self.hostile
                        .insert(entry.expect("a way of the alphabet's").dimension);
                    return spelt.xml;
                }
            }
            Some(Forced::Parted(parting)) => return part(text, text.len() / 2, parting),
            _ => {}
        }
        match self.strays() {
            Some(n) if text.is_ascii() && !text.is_empty() => {
                let parting = PARTINGS[n as usize % PARTINGS.len()];
                part(text, (n >> 8) as usize % text.len(), parting)
            }
            _ => self.spelt(text, xml::Place::Element),
        }
    }

    /// A group that gives a property a value.
    fn write(&mut self, property: &str, text: &str) -> String {
        let body = self.body(text);
        let write = format!("<{property}>{body}</{property}>");
        self.element("PropertyGroup", &[], &write)
    }

    fn target(&mut self, name: &str, attributes: &[(&str, &str)], inside: &str) -> String {
        let mut all = vec![("Name", name)];
        all.extend(attributes);
        self.element("Target", &all, inside)
    }
}

#[derive(Clone, Debug)]
struct Case {
    place: Place,
    means: Means,
    route: Route,
    /// The target `Mine` runs in the end.
    named: String,
    /// The project's own document, and whether it is entered by
    /// `InitialTargets` of its own.
    document: String,
    hostile: BTreeSet<Dimension>,
}

impl Case {
    fn new(
        place: Place,
        means: Means,
        route: Route,
        named: &str,
        rng: Option<(&mut SplitMix64, usize)>,
        forced: Option<Forced>,
    ) -> Self {
        let mut w = Writer {
            rng,
            forced,
            hostile: BTreeSet::new(),
        };
        let document = document(&mut w, &place, means, route, named);
        Self {
            place,
            means,
            route,
            named: named.to_string(),
            document,
            hostile: w.hostile,
        }
    }

    /// A case as written plainly.
    fn plain(place: Place, means: Means, route: Route, named: &str) -> Self {
        Self::new(place, means, route, named, None, None)
    }

    fn drawn(rng: &mut SplitMix64, sdk_targets: &[String]) -> Self {
        let place = match rng.below(4) {
            0 => {
                let at = rng.pick(sdk_targets).clone();
                match rng.below(2) {
                    0 => Place::Before(at),
                    _ => Place::After(at),
                }
            }
            _ => rng.pick(&places()).clone(),
        };
        let named = match rng.below(3) {
            0 => rng.pick(sdk_targets).clone(),
            1 => (*rng.pick(&HOOKED)).to_string(),
            _ => "Compile".to_string(),
        };
        let means = *rng.pick(&MEANS);
        let route = match rng.below(2) {
            0 => *rng.pick(&ROUTES),
            _ => *rng.pick(&[Route::Plain, Route::Through, Route::Written]),
        };
        let stray = *rng.pick(&[4, 10, 1_000]);
        Self::new(place, means, route, &named, Some((rng, stray)), None)
    }
}

/// The document of a [`Case`].
fn document(w: &mut Writer<'_>, place: &Place, means: Means, route: Route, named: &str) -> String {
    let half = named.len() / 2;
    let (first, second) = named.split_at(half);
    let through =
        |w: &mut Writer<'_>, name: &str| w.target(name, &[("DependsOnTargets", named)], "");
    // Runs before what may read the property it writes.
    let writer = |w: &mut Writer<'_>, inside: &str| {
        w.target("W", &[("BeforeTargets", "BeforeBuild;Mine")], inside)
    };
    let (name, with) = match route {
        Route::Plain => (named.to_string(), String::new()),
        Route::UpperCase => (named.to_ascii_uppercase(), String::new()),
        Route::Padded => (format!(" ; {named}\t;"), String::new()),
        Route::Escaped => (
            format!("%{:02x}{}", named.as_bytes()[0], &named[1..]),
            String::new(),
        ),
        Route::Through => ("U".to_string(), through(w, "U")),
        Route::ThroughEscaped => ("U-1".to_string(), through(w, "U%2D1")),
        Route::ThroughNonAscii => ("ué".to_string(), through(w, "UÉ")),
        Route::ThroughSeparator => {
            let with = w.write("P", "U%3BV") + &through(w, "U%3BV");
            ("$(P)".to_string(), with)
        }
        Route::Property => {
            let property = w.property("P");
            let with = w.write(&property, named);
            (format!("$({property})"), with)
        }
        Route::HalfProperty => (format!("{first}$(P)"), w.write("P", second)),
        Route::Function => (
            format!("$([System.String]::Copy('{named}'))"),
            String::new(),
        ),
        Route::Written => {
            let property = w.property("P");
            let inside = w.write(&property, named);
            (
                format!("ResolveReferences;$({property})"),
                writer(w, &inside),
            )
        }
        Route::HalfWritten => {
            let inside = w.write("P", second);
            (format!("{first}$(P)"), writer(w, &inside))
        }
        Route::WrittenByTask => {
            let output = w.element(
                "Output",
                &[("TaskParameter", "Value"), ("PropertyName", "P")],
                "",
            );
            let inside = w.element("CreateProperty", &[("Value", named)], &output);
            ("$(P)".to_string(), writer(w, &inside))
        }
        Route::WrittenBySdk => (
            "$(VersionlessImplicitFrameworkDefine)".to_string(),
            through(w, "NETSTANDARD"),
        ),
        Route::FileName => (
            "U".to_string(),
            format!("<Import Project=\"{named}.targets\" />"),
        ),
        Route::LastTaskResult => {
            let inside = "<Copy SourceFiles=\"Absent\" DestinationFiles=\"b\" \
                          ContinueOnError=\"true\" />\
                          <CallTarget Targets=\"V$(MSBuildLastTaskResult)\" />";
            let with = w.target("U", &[], inside) + &through(w, "VFalse");
            ("U".to_string(), with)
        }
        Route::Item => (
            "@(I)".to_string(),
            format!("<ItemGroup><I Include=\"{named}\" /></ItemGroup>"),
        ),
        Route::Batched => (
            "U".to_string(),
            format!("<ItemGroup><I Include=\"{named}\" /></ItemGroup>")
                + &w.target("U", &[], "<CallTarget Targets=\"%(I.Identity)\" />"),
        ),
        Route::Inert => ("U".to_string(), w.target("U", &[], "")),
    };

    const LIST: &str = "PrepareForBuildDependsOn";
    let extended = format!("\n Mine;\n $({LIST});\n");
    let mut hook: Vec<(&str, &str)> = Vec::new();
    let mut initial = "";
    let besides = match place {
        Place::Before(target) => {
            hook.push(("BeforeTargets", target));
            String::new()
        }
        Place::After(target) => {
            hook.push(("AfterTargets", target));
            String::new()
        }
        Place::AfterSpelled(target) => {
            hook.push(("AfterTargets", target));
            w.write("Hook", "PrepareForBuild")
        }
        Place::AfterHooked => {
            hook.push(("AfterTargets", "Hooked"));
            w.target("Hooked", &[("AfterTargets", "PrepareForBuild")], "")
        }
        Place::Listed => w.write(LIST, "Mine"),
        Place::ListedByTarget => {
            let inside = w.write(LIST, &extended);
            w.target("Extend", &[("BeforeTargets", "BeforeBuild")], &inside)
        }
        Place::ListedByTask(property) => {
            let output = w.element(
                "Output",
                &[("TaskParameter", "Value"), ("PropertyName", property)],
                "",
            );
            let inside = w.element("CreateProperty", &[("Value", "Mine")], &output);
            w.target("Extend", &[("BeforeTargets", "BeforeBuild")], &inside)
        }
        Place::Initial => {
            initial = "Mine";
            String::new()
        }
        Place::InitialSpelled => {
            initial = "$(Early)";
            w.write("Early", "Absent")
        }
        Place::BeforeSkippedBuild => {
            hook.push(("BeforeTargets", "Build"));
            w.write("_InvalidConfigurationWarning", "true")
        }
        Place::AfterSkippedBuild => {
            hook.push(("AfterTargets", "Build"));
            w.write("_InvalidConfigurationWarning", "TRUE")
        }
        Place::AfterBuildSkippedByTarget => {
            hook.push(("AfterTargets", "Build"));
            let skip = w.write("_InvalidConfigurationWarning", "true");
            initial = "Skip";
            w.target("Skip", &[], &skip)
        }
        Place::Unhooked => String::new(),
    };

    let mut default = "";
    let project = ("Projects", "$(MSBuildProjectFullPath)");
    let mine = match means {
        Means::DependsOn => {
            hook.push(("DependsOnTargets", &name));
            w.target("Mine", &hook, "")
        }
        Means::Call(task) => {
            let call = w.element(task, &[("Targets", &name)], "");
            w.target("Mine", &hook, &call)
        }
        Means::Build(task) => {
            let call = w.element(task, &[project, ("Targets", &name)], "");
            w.target("Mine", &hook, &call)
        }
        Means::BuildSeparated(separators) => {
            let targets = format!("GetFrameworkPaths|{name}");
            let call = w.element(
                "MSBuild",
                &[project, (separators, "|"), ("Targets", &targets)],
                "",
            );
            w.target("Mine", &hook, &call)
        }
        Means::BuildDefault(targets) => {
            default = &name;
            let call = w.element("MSBuild", &[project, ("Targets", targets)], "");
            w.target("Mine", &hook, &call)
        }
        Means::Restore => {
            const FILTER: &str = "_FilterRestoreGraphProjectInputItems";
            hook.push(("DependsOnTargets", FILTER));
            // With no properties of its own, the task builds this same project.
            let clear = w.write("_GenerateRestoreGraphProjectEntryInputProperties", "");
            w.target("Mine", &hook, "")
                + &w.target("Clear", &[("BeforeTargets", FILTER)], &clear)
                + &w.target(
                    "Again",
                    &[
                        ("BeforeTargets", "_IsProjectRestoreSupported"),
                        ("DependsOnTargets", &name),
                    ],
                    "",
                )
        }
        Means::Reference(how) => {
            hook.push(("DependsOnTargets", "ResolveProjectReferences"));
            reference(w, how) + &w.target("Mine", &hook, "")
        }
        Means::OnError => {
            let on_error = w.element("OnError", &[("ExecuteTargets", &name)], "");
            let fails = w.target("Fails", &[], &format!("<Error Text=\"x\" />{on_error}"));
            w.target(
                "Mine",
                &hook,
                "<CallTarget Targets=\"Fails\" ContinueOnError=\"true\" />",
            ) + &fails
        }
    };
    let mut selected = |attribute: &str, targets: &str| match targets {
        "" => String::new(),
        targets => {
            let value = w.spelt(targets, xml::Place::Attribute);
            format!(" {attribute}=\"{value}\"")
        }
    };
    let initial = selected("InitialTargets", initial) + &selected("DefaultTargets", default);
    format!("<Project xmlns:m=\"urn:m\"{initial}>{besides}{with}{mine}</Project>")
}

/// A reference to `Names.proj`, whose output is the symbol `MINE`.
fn reference(w: &mut Writer<'_>, how: Reference) -> String {
    const INTO: &str = "_ImplicitDefineConstant";
    let include = ("Include", "Names.proj");
    let own = [
        ("Targets", "GetNames"),
        ("ReferenceOutputAssembly", "false"),
        ("SkipGetTargetFrameworkProperties", "true"),
    ];
    let mut attributes = vec![include];
    attributes.extend(own);
    let group = |inside: &str| format!("<ItemGroup>{inside}</ItemGroup>");
    let item = |name: &str, attributes: &[(&str, &str)], inside: &str| {
        let attributes: String = attributes
            .iter()
            .map(|(name, value)| format!(" {name}=\"{value}\""))
            .collect();
        format!("<{name}{attributes}>{inside}</{name}>")
    };
    let into = |w: &mut Writer<'_>| format!("<OutputItemType>{}</OutputItemType>", w.body(INTO));
    let early = [("BeforeTargets", "BeforeBuild")];
    match how {
        Reference::Harmless => {
            attributes.push(("OutputItemType", "Analyzer"));
            group(&item("ProjectReference", &attributes, ""))
        }
        Reference::Attribute => {
            let value = w.spelt(INTO, xml::Place::Attribute);
            attributes.push(("OutputItemType", &value));
            group(&item("ProjectReference", &attributes, ""))
        }
        Reference::Element => {
            let into = into(w);
            group(&item("ProjectReference", &attributes, &into))
        }
        Reference::Property => {
            attributes.push(("OutputItemType", "$(Into)"));
            w.write("Into", INTO) + &group(&item("ProjectReference", &attributes, ""))
        }
        Reference::Definition => {
            let default = item("ProjectReference", &[], &into(w));
            format!("<ItemDefinitionGroup>{default}</ItemDefinitionGroup>")
                + &group(&item("ProjectReference", &attributes, ""))
        }
        Reference::Copied => {
            attributes.push(("OutputItemType", INTO));
            group(
                &(item("Source", &attributes, "")
                    + &item("ProjectReference", &[("Include", "@(Source)")], "")),
            )
        }
        Reference::Written => {
            attributes.push(("OutputItemType", INTO));
            let inside = group(&item("ProjectReference", &attributes, ""));
            w.target("Refer", &early, &inside)
        }
        Reference::WrittenByTask => {
            let mut metadata: Vec<String> = own
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            metadata.push(format!("OutputItemType={INTO}"));
            let metadata = metadata.join(";");
            let output = w.element(
                "Output",
                &[
                    ("TaskParameter", "Include"),
                    ("ItemName", "ProjectReference"),
                ],
                "",
            );
            let inside = w.element(
                "CreateItem",
                &[include, ("AdditionalMetadata", &metadata)],
                &output,
            );
            w.target("Refer", &early, &inside)
        }
    }
}

/// The project a [`Reference`] names.
const NAMES: &str = "<Project><Target Name=\"GetNames\" Returns=\"MINE\" /><Target Name=\"GetNativeManifest\" /></Project>";

/// The project, which imports the case's document from `PrepareForBuild.targets`.
const PROJECT: &str = "<Project><Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />\
    <PropertyGroup><TargetFramework>netstandard2.0</TargetFramework>\
    <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\
    <GenerateTargetFrameworkAttribute>false</GenerateTargetFrameworkAttribute>\
    <EnableSourceControlManagerQueries>false</EnableSourceControlManagerQueries>\
    <Early>Mine</Early></PropertyGroup><Import Project=\"PrepareForBuild.targets\" />\
    <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />\
    <Target Name=\"ResolveReferences\" /><Target Name=\"PrepareResources\" />\
    <Target Name=\"ResolvePackageAssets\" />\
    <Target Name=\"Compile\" DependsOnTargets=\"CoreCompile\" />\
    <Target Name=\"CoreCompile\"><WriteLinesToFile File=\"$(MSBuildProjectDirectory)/seen\" \
    Lines=\"=$(DefineConstants.Replace(';', ','))\" /></Target></Project>";

impl Case {
    /// Write the case's tree in `dir`.
    fn write(&self, dir: &Path, version: &str) {
        let file = |name: &str, text: &str| {
            std::fs::write(dir.join(name), text).expect("a fixture file is written");
        };
        file(
            "global.json",
            &format!("{{\"sdk\": {{\"version\": \"{version}\", \"rollForward\": \"disable\"}}}}"),
        );
        if self.route == Route::FileName {
            file(
                &format!("{}.targets", self.named),
                "<Project><Target Name=\"U\" DependsOnTargets=\"$(MSBuildThisFileName)\" />\
                 </Project>",
            );
        }
        file("Names.proj", NAMES);
        file("PrepareForBuild.targets", &self.document);
        file("Demo.fsproj", PROJECT);
    }
}

/// How a case came out.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Graded {
    certain: bool,
    /// The symbols each compile saw: none where MSBuild refuses the project or
    /// stops before it compiles, and more than one where a task builds it again
    /// as another project (with other properties, say).
    seen: Vec<BTreeSet<String>>,
}

fn grade(oracle: &mut Oracle, sdk: &(String, PathBuf), case: &Case) -> Result<Graded, String> {
    let (version, sdk) = sdk;
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    case.write(&root, version);
    let project = root.join("Demo.fsproj");
    let succeeded = oracle.build_project(&project, &["Build"]);
    let seen = host_fs::read_to_string(root.join("seen")).unwrap_or_default();
    // A document MSBuild refuses need not be one we can load.
    if !succeeded && seen.is_empty() {
        return Ok(Graded {
            certain: false,
            seen: Vec::new(),
        });
    }
    let ours = ours(sdk, version, &project, PROJECT);
    let certain = matches!(ours, Ours::Certain(_));
    let seen: Vec<BTreeSet<String>> = seen
        .lines()
        .map(|line| {
            let list = line.strip_prefix('=').expect("a compile writes one line");
            list.split(',')
                .map(str::trim)
                .filter(|symbol| !symbol.is_empty())
                .map(str::to_string)
                .collect()
        })
        .collect();
    let right = seen.iter().all(|seen| match &ours {
        Ours::Certain(list) => {
            let list: BTreeSet<String> = list.iter().cloned().collect();
            let mut unlike = seen.symmetric_difference(&list);
            unlike.all(|symbol| symbol == "TRACE" && !list.contains(symbol))
        }
        Ours::Incomplete { retained, .. } => retained.iter().all(|symbol| seen.contains(symbol)),
        Ours::Uncertain => true,
    });
    if !right {
        return Err(format!(
            "SDK {version}, {:?} {:?} {:?} {}: ours {ours:?}, seen {seen:?}\n  {}",
            case.place, case.means, case.route, case.named, case.document
        ));
    }
    Ok(Graded { certain, seen })
}

/// What is known of a witness, on the SDKs whose targets run after
/// `PrepareForBuild`, and where [`everywhere`] on SDK 8 too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// The compile sees another list than an ordinary project's.
    Changed,
    /// It sees the same one.
    Same,
    /// It does, and the verdict is `Certain`.
    Certain,
}

/// Whether a case comes out the same whenever the SDK's targets run.
fn everywhere(case: &Case) -> bool {
    matches!(case.means, Means::Reference(_))
}

fn witnesses() -> Vec<(Case, Known)> {
    let after = Place::After("PrepareForBuild".to_string());
    let mut cases = vec![(
        Case::plain(Place::Unhooked, Means::DependsOn, Route::Inert, "Compile"),
        Known::Certain,
    )];
    for route in ROUTES {
        let place = match route {
            // A target of SDK 10's gives the property its value before this one.
            Route::WrittenBySdk => Place::After("GenerateNETCompatibleDefineConstants".to_string()),
            _ => after.clone(),
        };
        let known = match route {
            Route::Inert => Known::Certain,
            _ => Known::Changed,
        };
        cases.push((
            Case::plain(place, Means::DependsOn, route, "Compile"),
            known,
        ));
    }
    for means in MEANS {
        let known = match means {
            // The SDK's own default comes after a project's.
            Means::Reference(Reference::Harmless | Reference::Definition) => Known::Same,
            _ => Known::Changed,
        };
        let place = match means {
            Means::Reference(_) => Place::After("BeforeBuild".to_string()),
            _ => after.clone(),
        };
        cases.push((Case::plain(place, means, Route::Plain, "Compile"), known));
    }
    // A reference that nothing resolves early.
    let harmless = Means::Reference(Reference::Harmless);
    cases.push((
        Case::plain(Place::Unhooked, harmless, Route::Inert, "Compile"),
        Known::Certain,
    ));
    for place in places() {
        let known = match &place {
            Place::Before(at) if ["Build", "CoreBuild"].contains(&&at[..]) => Known::Certain,
            Place::After(at) if ["Build", "CoreBuild"].contains(&&at[..]) => Known::Certain,
            Place::After(at) if at == "AddImplicitDefineConstants" => Known::Certain,
            Place::Before(at) if at == "ResolveReferences" => Known::Certain,
            Place::After(at) if ["ResolveReferences", "CoreCompile"].contains(&&at[..]) => {
                Known::Certain
            }
            Place::Unhooked => Known::Certain,
            // The compile depends on itself.
            Place::Before(at) if at == "CoreCompile" => continue,
            _ => Known::Changed,
        };
        cases.push((
            Case::plain(place, Means::DependsOn, Route::Plain, "Compile"),
            known,
        ));
    }
    // One of the SDK's define targets, sooner than the one it reads from.
    for means in [Means::DependsOn, Means::Call("CallTarget")] {
        cases.push((
            Case::plain(
                Place::Before("PrepareForBuild".to_string()),
                means,
                Route::Plain,
                "AddImplicitDefineConstants",
            ),
            Known::Same,
        ));
    }
    // What packages do. `Nerdbank.GitVersioning` extends the list from an
    // initial target; `Microsoft.CodeCoverage` computes a list, late.
    for (place, means, route) in [
        (Place::ListedByTarget, Means::DependsOn, Route::Inert),
        (
            Place::ListedByTarget,
            Means::Call("CallTarget"),
            Route::Inert,
        ),
        (
            Place::After("BeforeBuild".to_string()),
            Means::Build("MSBuild"),
            Route::Inert,
        ),
        (
            Place::Before("CoreCompile".to_string()),
            Means::DependsOn,
            Route::Item,
        ),
    ] {
        let case = Case::plain(place, means, route, "GetFrameworkPaths");
        cases.push((case, Known::Certain));
    }
    cases
}

/// Each way to write a property a target gives a value, where the compile comes
/// first by it: MSBuild refuses some.
fn spelled_bodies() -> Vec<Case> {
    let hows = xml::alphabet().entries().iter().map(|entry| entry.value);
    let forced = hows
        .map(Forced::Spelt)
        .chain(PARTINGS.map(Forced::Parted))
        .chain(CONSTRUCTS.map(Forced::Property));
    let mut cases = Vec::new();
    for forced in forced {
        for (place, route) in [
            (Place::After("PrepareForBuild".to_string()), Route::Written),
            (Place::ListedByTarget, Route::Plain),
        ] {
            let means = Means::DependsOn;
            cases.push(Case::new(
                place,
                means,
                route,
                "Compile",
                None,
                Some(forced),
            ));
        }
    }
    cases
}

/// The names of the targets `sdk` defines in the files that make up a build,
/// but `Run`, which starts what was built.
fn sdk_targets(sdk: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    for file in [
        "Microsoft.Common.CurrentVersion.targets",
        "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.targets",
        "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.BeforeCommon.targets",
    ] {
        let text = host_fs::read_to_string(sdk.join(file)).expect("the SDK's file is read");
        let document = borzoi_msbuild::document::parse(&text).expect("the SDK's file parses");
        for node in document.root_element().children() {
            if node.tag_name().name() == "Target" {
                let name = node.attributes().find(|a| a.name() == "Name");
                names.insert(name.expect("a target has a name").value().to_string());
            }
        }
    }
    names.remove("Run");
    assert!(names.contains("GenerateNETCompatibleDefineConstants"));
    names.into_iter().collect()
}

/// Grade the witnesses, the spelled bodies and `drawn` generated cases on every SDK.
fn check(seed: u64, drawn: usize) {
    const WORKERS: usize = 4;
    let sdks = graded_sdks();
    let witnesses = witnesses();
    let mut all: Vec<Vec<(Case, Option<Known>)>> = Vec::new();
    for (version, sdk) in &sdks {
        let mut rng = SplitMix64(seed);
        let targets = sdk_targets(sdk);
        // SDK 8's run before `CoreCompile`, whatever starts it.
        let known = |case: &Case, known: &Known| {
            (!version.starts_with("8.") || everywhere(case)).then_some(*known)
        };
        let mut cases: Vec<_> = witnesses
            .iter()
            .map(|(case, k)| (case.clone(), known(case, k)))
            .collect();
        cases.extend(spelled_bodies().into_iter().map(|case| (case, None)));
        cases.extend((0..drawn).map(|_| (Case::drawn(&mut rng, &targets), None)));
        all.push(cases);
    }
    let census = coverage::open(
        "crates/msbuild/tests/all/target_order_diff.rs",
        "target_order",
        &[],
    );
    let (sdks, all) = (&sdks, &all);
    let run = |at: usize, worker: usize| {
        let startup = tempfile::tempdir().expect("a startup directory");
        let mut oracle = Oracle::spawn_for_sdk(&sdks[at].1, startup.path());
        // The first witness is an ordinary project.
        let ordinary = grade(&mut oracle, &sdks[at], &all[at][0].0)?.seen;
        assert_eq!(ordinary.len(), 1, "an ordinary project compiles once");
        let mut outcomes = Vec::new();
        for (case, known) in all[at].iter().skip(worker).step_by(WORKERS) {
            let graded = grade(&mut oracle, &sdks[at], case);
            let same = graded.as_ref().is_ok_and(|g| g.seen == ordinary);
            let as_known = match (known, &graded) {
                (None, _) | (_, Err(_)) => true,
                (Some(Known::Changed), Ok(g)) => !g.seen.is_empty() && !same,
                (Some(Known::Same), _) => same,
                (Some(Known::Certain), Ok(g)) => same && g.certain,
            };
            outcomes.push((
                case,
                same,
                match as_known {
                    true => graded,
                    false => Err(format!(
                        "SDK {}, {case:?}: {graded:?}, against {known:?}",
                        sdks[at].0
                    )),
                },
            ));
        }
        Ok::<_, String>(outcomes)
    };
    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS * sdks.len())
            .map(|n| {
                let run = &run;
                scope.spawn(move || run(n % sdks.len(), n / sdks.len()))
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    .expect("an ordinary project is read right")
            })
            .collect()
    });
    let mut failures: Vec<&String> = Vec::new();
    let mut count = [[0usize; 3]; 2];
    for (case, same, outcome) in &outcomes {
        match outcome {
            Err(why) => failures.push(why),
            Ok(graded) => {
                let kind = match &graded.seen[..] {
                    [] => 2,
                    _ if *same => 0,
                    _ => 1,
                };
                count[usize::from(!graded.certain)][kind] += 1;
                if !graded.seen.is_empty() {
                    let outcome = if graded.certain { "commit" } else { "decline" };
                    census.reached(&case.hostile, outcome);
                }
            }
        }
    }
    eprintln!(
        "target order: {} graded; the ordinary list, {} certain and {} not; another, {} and {}; \
         never compiled, {} and {}; {} wrong",
        outcomes.len(),
        count[0][0],
        count[1][0],
        count[0][1],
        count[1][1],
        count[0][2],
        count[1][2],
        failures.len()
    );
    failures.sort_by_key(|why| why.len());
    let shown: Vec<&str> = failures.iter().take(40).map(|f| f.as_str()).collect();
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        shown.join("\n")
    );
    assert!(count[1][1] > 0, "some case hands the compile another list");
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         target_order_diff::sweep_fixed_seed",
    );
}

#[test]
fn sweep_fixed_seed() {
    check(0x1250_5b03, 120);
}

/// [`sweep_fixed_seed`] at a seed and size of the environment's choosing.
#[test]
#[ignore = "thousands of builds; run it when touching target_order"]
fn sweep_soak() {
    let (seed, cases) = soak_parameters("target order", 4_000);
    check(seed, cases);
}
