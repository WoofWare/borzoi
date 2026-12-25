//! The symbols a compile is handed where a project's own targets change what
//! runs before it (`evaluator::target_order`), held to a build (#1250).
//!
//! From SDK 10 on, whose symbols alone are worked out, `AddImplicitDefineConstants`
//! runs after `PrepareForBuild`. A project that compiles sooner hands fsc none of
//! what it adds, and one that runs one of the SDK's targets sooner than the SDK
//! does may change what that is. So each case is a real SDK project with a target
//! of its own, built by its default targets, and the property is the one a reader
//! of the list needs: **where the verdict is `Certain`, the list is the
//! `$(DefineConstants)` that every `CoreCompile` of the project sees**, but for
//! `TRACE`, which the walk does not model yet. A list that is only retained must
//! be part of it. A build of the project under other global properties
//! ([`Means::BuildOther`]) is another project, which the verdict is not about.
//!
//! A case draws:
//!
//! - [`Place`]: what makes the target run;
//! - [`Means`]: how it runs another;
//! - [`Route`]: how it names that other;
//! - the other itself: the compile, or any target the SDK defines;
//! - the name of the first: `Mine`, or that of any target in any file the SDK
//!   ships, which the build may leave to the project or not;
//! - another file of the SDK's, which the project imports after the SDK;
//! - whether its documents are the project's own or a package's ([`PACKAGE`]),
//!   which are held to less (`evaluator::own_files`);
//! - the XML of it all: names in another case or under a prefix, and values
//!   and bodies in every spelling of `hostile::xml`, or parted by comments.
//!
//! The SDK's `Compile` and `ResolveReferences` are replaced by ones that need no
//! restore, `ResolvePackageAssets` is skipped by the SDK's own switch, and `CoreCompile` by one that notes the list it sees and does not
//! depend on `PrepareForBuild`, so that every place can come first.
//!
//! [`witnesses`] are cases whose outcome is known: that each place, means and
//! route does change the list, so none is inert, and that the walk commits to
//! what ordinary packages do, so that declining everything fails.
//! [`spelled_bodies`] has every spelling of a body once.
//! `BORZOI_FRAMEWORK_DEFINES_SDKS` adds SDKs, as for `framework_defines_diff`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use borzoi_msbuild::document::{element_name, msbuild_children};
use borzoi_msbuild::observed::host_fs;
use borzoi_oracle_harness::hostile::{Dimension, coverage, xml};

use crate::common::{Oracle, SplitMix64, soak_parameters};
use crate::framework_defines_diff::{Ours, graded_sdks, is_all_but_trace, ours};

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
    /// The value `PrepareForBuildDependsOn` has from the evaluation, which the
    /// SDK adds to.
    Listed,
    /// This list, extended by the evaluation after the SDK wrote it.
    ListedLate(&'static str),
    /// Nothing runs `Mine`: such a list names the target `Mine` would run.
    Names(&'static str),
    /// The project's `DefaultTargets`, spelled so.
    Default(&'static str),
    /// The value `PrepareForBuildDependsOn` is given by a target before `BeforeBuild`.
    ListedByTarget,
    /// The same, by a task's output, whose property is spelled this way.
    ListedByTask(&'static str),
    Initial,
    /// `InitialTargets`, by a property that is given another value later.
    InitialSpelled,
    /// Before a `Build` whose condition is false: MSBuild skips the targets it
    /// depends on and still runs its hooks.
    BeforeSkippedBuild(&'static str),
    AfterSkippedBuild(&'static str),
    /// The same, where a target makes the condition false.
    AfterBuildSkippedByTarget,
    /// What the SDK runs where one of its targets fails, as one does before
    /// `PrepareForBuild`: the list its `PostBuildEvent` reads.
    ListedOnFailure,
    /// The same, before one of [`ON_FAILURE`].
    BeforeOnFailure(&'static str),
    AfterOnFailure(&'static str),
    /// Nothing.
    Unhooked,
}

/// The targets that the SDK's `CoreBuild` runs where a target fails.
const ON_FAILURE: [&str; 3] = [
    "_TimeStampAfterCompile",
    "PostBuildEvent",
    "_CleanRecordFileWrites",
];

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

/// The properties the SDK's targets take a list from before the define targets
/// run, or where one before them fails. `GetFrameworkPaths` and
/// `GetReferenceAssemblyPaths` are ones a `netstandard` project replaces.
const LISTS: [&str; 6] = [
    "BuildDependsOn",
    "CoreBuildDependsOn",
    "PrepareForBuildDependsOn",
    "GetFrameworkPathsDependsOn",
    "GetReferenceAssemblyPathsDependsOn",
    "PostBuildEventDependsOn",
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
        Place::Default("Mine"),
        Place::Default(" $(Early) "),
        Place::ListedByTarget,
        Place::ListedByTask("PrepareForBuildDependsOn"),
        Place::ListedByTask("%50repareForBuildDependsOn"),
        Place::Initial,
        Place::InitialSpelled,
        Place::AfterBuildSkippedByTarget,
        Place::ListedOnFailure,
        Place::Unhooked,
    ]);
    places.extend(ON_FAILURE.map(Place::BeforeOnFailure));
    places.extend(ON_FAILURE.map(Place::AfterOnFailure));
    places.extend(LISTS.map(Place::ListedLate));
    places.extend(LISTS.map(Place::Names));
    for truth in ["true", "TRUE", "yes", "On", "!false", "!no", "!Off"] {
        places.push(Place::BeforeSkippedBuild(truth));
        places.push(Place::AfterSkippedBuild(truth));
    }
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
    /// The `MSBuild` task, given a global property that defines the target it
    /// names.
    BuildOther,
    /// The `MSBuild` task, given another project, whose target this one does not
    /// define: `Nerdbank.GitVersioning`'s. The other is not run.
    BuildHelper,
    /// The task that fails, and `OnError`, in a target that a call ignoring the
    /// failure runs.
    OnError,
    /// A target of the SDK's whose `MSBuild` task builds this project again, by
    /// a target the other is hooked before.
    Restore,
}

const MEANS: [Means; 15] = [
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
    Means::BuildOther,
    Means::BuildHelper,
    Means::OnError,
    Means::Restore,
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
    /// The name `Mine` has.
    mine: String,
    /// The project's own document, and whether it is entered by
    /// `InitialTargets` of its own.
    document: String,
    /// A document of its own that follows the SDK's.
    late: String,
    /// Whether the documents are the project's own.
    own: bool,
    hostile: BTreeSet<Dimension>,
}

impl Case {
    fn new(
        place: Place,
        means: Means,
        route: Route,
        named: &str,
        mine: &str,
        rng: Option<(&mut SplitMix64, usize)>,
        forced: Option<Forced>,
    ) -> Self {
        let mut w = Writer {
            rng,
            forced,
            hostile: BTreeSet::new(),
        };
        let document = document(&mut w, &place, means, route, named, mine);
        let late = match &place {
            Place::ListedLate(list) => w.write(list, &format!("{mine};$({list})")),
            Place::Names(list) => w.write(list, &format!("{named};$({list})")),
            Place::ListedOnFailure => w.write("PostBuildEventDependsOn", mine) + &failing(&mut w),
            Place::BeforeOnFailure(_) | Place::AfterOnFailure(_) => failing(&mut w),
            _ => String::new(),
        };
        let late = format!("<Project xmlns:m=\"urn:m\">{late}</Project>");
        Self {
            place,
            means,
            route,
            named: named.to_string(),
            mine: mine.to_string(),
            document,
            late,
            own: false,
            hostile: w.hostile,
        }
    }

    /// The same case, whose documents are the project's own.
    fn owned(self) -> Self {
        Self { own: true, ..self }
    }

    /// A case as written plainly, in a package's documents.
    fn plain(place: Place, means: Means, route: Route, named: &str) -> Self {
        Self::new(place, means, route, named, "Mine", None, None)
    }

    /// The same case, whose project imports `file` of the SDK's too. A build for
    /// several frameworks (`Microsoft.Common.CrossTargeting.targets`) runs
    /// `$(InnerTargets)` of this project for each.
    fn beside(mut self, file: &str) -> Self {
        let import = format!(
            "<PropertyGroup><InnerTargets>Nop</InnerTargets></PropertyGroup><Target Name=\"Nop\" />\
             <Import Project=\"$(MSBuildToolsPath)/{file}\" /></Project>"
        );
        let body = self.late.strip_suffix("</Project>").expect("a document");
        self.late = format!("{body}{import}");
        self
    }

    /// One of `sdk_targets`, which the build defines, and `sdk_names`, which any
    /// file of the SDK's does; `sdk_files` lie beside its `MSBuild`.
    fn drawn(
        rng: &mut SplitMix64,
        sdk_targets: &[String],
        sdk_names: &[String],
        sdk_files: &[String],
    ) -> Self {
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
            0 if rng.below(8) == 0 => RELAY.to_string(),
            0 => rng.pick(sdk_targets).clone(),
            1 => (*rng.pick(&HOOKED)).to_string(),
            _ => "Compile".to_string(),
        };
        let means = *rng.pick(&MEANS);
        let route = match rng.below(2) {
            0 => *rng.pick(&ROUTES),
            _ => *rng.pick(&[Route::Plain, Route::Through, Route::Written]),
        };
        let mine = match rng.below(4) {
            0 => rng.pick(sdk_names).clone(),
            _ => "Mine".to_string(),
        };
        let stray = *rng.pick(&[4, 10, 1_000]);
        let beside = (rng.below(8) == 0).then(|| rng.pick(sdk_files).clone());
        let own = rng.below(4) == 0;
        let case = Self::new(place, means, route, &named, &mine, Some((rng, stray)), None);
        let case = Self { own, ..case };
        match beside {
            Some(file) => case.beside(&file),
            None => case,
        }
    }
}

/// What makes a build fail before `PrepareForBuild` and the SDK then run its
/// `PostBuildEvent`.
fn failing(w: &mut Writer<'_>) -> String {
    w.write("RunPostBuildEvent", "Always")
        + &w.write("PostBuildEvent", "true")
        + &w.target(
            "Failing",
            &[("BeforeTargets", "PrepareForBuild")],
            "<Error Text=\"x\" />",
        )
}

/// The document of a [`Case`].
fn document(
    w: &mut Writer<'_>,
    place: &Place,
    means: Means,
    route: Route,
    named: &str,
    mine: &str,
) -> String {
    let half = named.len() / 2;
    let (first, second) = named.split_at(half);
    let through =
        |w: &mut Writer<'_>, name: &str| w.target(name, &[("DependsOnTargets", named)], "");
    // Runs before what may read the property it writes.
    let writer = |w: &mut Writer<'_>, inside: &str| {
        let before = format!("BeforeBuild;{mine}");
        w.target("W", &[("BeforeTargets", &before)], inside)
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
    let extended = format!("\n {mine};\n $({LIST});\n");
    let mut hook: Vec<(&str, &str)> = Vec::new();
    let mut initial = "";
    let mut default = "";
    let named_default;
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
        Place::Listed => w.write(LIST, mine),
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
            let inside = w.element("CreateProperty", &[("Value", mine)], &output);
            w.target("Extend", &[("BeforeTargets", "BeforeBuild")], &inside)
        }
        Place::Initial => {
            initial = mine;
            String::new()
        }
        Place::InitialSpelled => {
            initial = "$(Early)";
            w.write("Early", "Absent")
        }
        Place::BeforeSkippedBuild(truth) => {
            hook.push(("BeforeTargets", "Build"));
            w.write("_InvalidConfigurationWarning", truth)
        }
        Place::AfterSkippedBuild(truth) => {
            hook.push(("AfterTargets", "Build"));
            w.write("_InvalidConfigurationWarning", truth)
        }
        Place::AfterBuildSkippedByTarget => {
            hook.push(("AfterTargets", "Build"));
            let skip = w.write("_InvalidConfigurationWarning", "true");
            initial = "Skip";
            w.target("Skip", &[], &skip)
        }
        Place::Default(spelt) => {
            named_default = spelt.replace("Mine", mine);
            default = &named_default;
            String::new()
        }
        Place::BeforeOnFailure(target) => {
            hook.push(("BeforeTargets", target));
            String::new()
        }
        Place::AfterOnFailure(target) => {
            hook.push(("AfterTargets", target));
            String::new()
        }
        Place::ListedLate(_) | Place::Names(_) | Place::ListedOnFailure | Place::Unhooked => {
            String::new()
        }
    };

    let project = ("Projects", "$(MSBuildProjectFullPath)");
    let mine = match means {
        Means::DependsOn => {
            hook.push(("DependsOnTargets", &name));
            w.target(mine, &hook, "")
        }
        Means::Call(task) => {
            let call = w.element(task, &[("Targets", &name)], "");
            w.target(mine, &hook, &call)
        }
        Means::Build(task) => {
            let call = w.element(task, &[project, ("Targets", &name)], "");
            w.target(mine, &hook, &call)
        }
        Means::BuildSeparated(separators) => {
            let targets = format!("GetFrameworkPaths|{name}");
            let call = w.element(
                "MSBuild",
                &[project, (separators, "|"), ("Targets", &targets)],
                "",
            );
            w.target(mine, &hook, &call)
        }
        Means::BuildDefault(targets) => {
            default = &name;
            let call = w.element("MSBuild", &[project, ("Targets", targets)], "");
            w.target(mine, &hook, &call)
        }
        Means::BuildHelper => {
            let helper = ("Projects", "Helper.proj");
            let call = w.element("MSBuild", &[helper, ("Targets", "Help")], "");
            w.target(mine, &hook, &call)
        }
        Means::BuildOther => {
            let other = ("Properties", "Second=true");
            let call = w.element("MSBuild", &[project, ("Targets", "Child"), other], "");
            let child = w.target(
                "Child",
                &[
                    ("Condition", "'$(Second)' == 'true'"),
                    ("DependsOnTargets", &name),
                ],
                "",
            );
            w.target(mine, &hook, &call) + &child
        }
        Means::Restore => {
            const FILTER: &str = "_FilterRestoreGraphProjectInputItems";
            hook.push(("DependsOnTargets", FILTER));
            // With no properties of its own, the task builds this same project.
            let clear = w.write("_GenerateRestoreGraphProjectEntryInputProperties", "");
            w.target(mine, &hook, "")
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
        Means::OnError => {
            let on_error = w.element("OnError", &[("ExecuteTargets", &name)], "");
            let fails = w.target("Fails", &[], &format!("<Error Text=\"x\" />{on_error}"));
            w.target(
                mine,
                &hook,
                "<CallTarget Targets=\"Fails\" ContinueOnError=\"true\" />",
            ) + &fails
        }
    };
    // What the content files' target would make an item of the define targets' of.
    let relay = match named == RELAY {
        true => {
            let items = "<ItemGroup><_ContentFilesToPreprocess Include=\"x\" />\
                         <_ProcessedContentItems Include=\"MINE\" \
                         ProcessedItemType=\"_ImplicitDefineConstant\" /></ItemGroup>";
            w.target("Relay", &[("BeforeTargets", "BeforeBuild")], items)
        }
        false => String::new(),
    };
    let mut selected = |attribute: &str, targets: &str| match targets {
        "" => String::new(),
        targets => {
            let value = w.spelt(targets, xml::Place::Attribute);
            format!(" {attribute}=\"{value}\"")
        }
    };
    let initial = selected("InitialTargets", initial) + &selected("DefaultTargets", default);
    format!("<Project xmlns:m=\"urn:m\"{initial}>{besides}{with}{mine}{relay}</Project>")
}

/// A target of the SDK's that makes items of a type its input names.
const RELAY: &str = "RunProduceContentAssets";

/// The directory of a package's files, in the folder that the project names as
/// NuGet's restore does.
pub(crate) const PACKAGE: &str = "packages/mine/1.0.0/build/";

/// The project, which imports the case's documents from `PrepareForBuild.targets`
/// and `Late.targets`. The stubs follow them all, a file of the SDK's that the last
/// imports too, so that no compile goes unseen.
const PROJECT: &str = "<Project><Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />\
    <PropertyGroup><TargetFramework>netstandard2.0</TargetFramework>\
    <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\
    <GenerateTargetFrameworkAttribute>false</GenerateTargetFrameworkAttribute>\
    <EnableSourceControlManagerQueries>false</EnableSourceControlManagerQueries>\
    <NuGetPackageFolders>$(MSBuildProjectDirectory)/packages/</NuGetPackageFolders>\
    <SkipResolvePackageAssets>true</SkipResolvePackageAssets>\
    <Early>{mine}</Early></PropertyGroup><Import Project=\"{at}PrepareForBuild.targets\" />\
    <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />\
    <Import Project=\"{at}Late.targets\" />\
    <Target Name=\"ResolveReferences\" /><Target Name=\"PrepareResources\" />\
    <Target Name=\"Compile\" DependsOnTargets=\"CoreCompile\" />\
    <Target Name=\"CoreCompile\"><WriteLinesToFile File=\"$(MSBuildProjectDirectory)/seen\" \
    Lines=\"$(Second)=$(DefineConstants.Replace(';', ','))\" /></Target></Project>";

impl Case {
    /// The directory of the documents.
    fn at(&self) -> &'static str {
        match self.own {
            true => "",
            false => PACKAGE,
        }
    }

    fn project(&self) -> String {
        PROJECT
            .replace("{mine}", &self.mine)
            .replace("{at}", self.at())
    }

    /// Write the case's tree in `dir`.
    fn write(&self, dir: &Path, version: &str) {
        let file = |name: &str, text: &str| {
            std::fs::write(dir.join(name), text).expect("a fixture file is written");
        };
        std::fs::create_dir_all(dir.join(self.at())).expect("the documents' directory");
        file(
            "global.json",
            &format!("{{\"sdk\": {{\"version\": \"{version}\", \"rollForward\": \"disable\"}}}}"),
        );
        if self.route == Route::FileName {
            file(
                &format!("{}{}.targets", self.at(), self.named),
                "<Project><Target Name=\"U\" DependsOnTargets=\"$(MSBuildThisFileName)\" />\
                 </Project>",
            );
        }
        file(
            &format!("{}PrepareForBuild.targets", self.at()),
            &self.document,
        );
        file(&format!("{}Late.targets", self.at()), &self.late);
        file("Helper.proj", "<Project><Target Name=\"Help\" /></Project>");
        file("Demo.fsproj", &self.project());
    }
}

/// How a case came out.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Graded {
    certain: bool,
    /// The symbols each compile saw: none where MSBuild refuses the project or
    /// stops before it compiles.
    seen: Vec<Vec<String>>,
}

fn grade(oracle: &mut Oracle, sdk: &(String, PathBuf), case: &Case) -> Result<Graded, String> {
    let (version, sdk) = sdk;
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    case.write(&root, version);
    let project = root.join("Demo.fsproj");
    let succeeded = oracle.build_project(&project, &[]);
    let seen = host_fs::read_to_string(root.join("seen")).unwrap_or_default();
    // A document MSBuild refuses need not be one we can load.
    if !succeeded && seen.is_empty() {
        return Ok(Graded {
            certain: false,
            seen: Vec::new(),
        });
    }
    let ours = ours(sdk, version, &project, &case.project(), &HashMap::new());
    let certain = matches!(ours, Ours::Certain(_));
    let seen: Vec<Vec<String>> = seen
        .lines()
        .filter_map(|line| {
            let (other, list) = line.split_once('=').expect("a compile writes one line");
            other.is_empty().then_some(list)
        })
        .map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|symbol| !symbol.is_empty())
                .map(str::to_string)
                .collect()
        })
        .collect();
    let right = seen.iter().all(|seen| match &ours {
        Ours::Certain(list) => is_all_but_trace(list, seen),
        Ours::Incomplete { retained, .. } => retained.iter().all(|symbol| seen.contains(symbol)),
        Ours::Uncertain => true,
    });
    if !right {
        return Err(format!(
            "SDK {version}, own {}, {:?} {:?} {:?} {} by {}: ours {ours:?}, seen {seen:?}\n  {}\n  {}",
            case.own,
            case.place,
            case.means,
            case.route,
            case.named,
            case.mine,
            case.document,
            case.late
        ));
    }
    Ok(Graded { certain, seen })
}

/// What is known of a witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// The compile sees another list than an ordinary project's.
    Changed,
    /// It sees the same one.
    Same,
    /// It does, and the verdict is `Certain`.
    Certain,
    /// It does, and the verdict is not.
    Declined,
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
            // What another project's compile sees is not graded.
            Means::BuildOther => Known::Same,
            Means::BuildHelper => Known::Certain,
            _ => Known::Changed,
        };
        cases.push((
            Case::plain(after.clone(), means, Route::Plain, "Compile"),
            known,
        ));
    }
    for place in places() {
        let known = match &place {
            Place::Before(at) if ["Build", "CoreBuild"].contains(&&at[..]) => Known::Certain,
            Place::After(at) if ["Build", "CoreBuild"].contains(&&at[..]) => Known::Certain,
            // After the define targets, which is not among the known late ones.
            Place::After(at) if at == "AddImplicitDefineConstants" => Known::Same,
            Place::Before(at) if at == "ResolveReferences" => Known::Certain,
            Place::After(at) if ["ResolveReferences", "CoreCompile"].contains(&&at[..]) => {
                Known::Certain
            }
            // `Mine` follows the compile, or its list is another target's.
            Place::ListedLate(
                "BuildDependsOn" | "CoreBuildDependsOn" | "PrepareForBuildDependsOn",
            )
            | Place::Names("BuildDependsOn" | "CoreBuildDependsOn" | "PrepareForBuildDependsOn") => {
                Known::Changed
            }
            Place::ListedLate(_) | Place::Names(_) => Known::Same,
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
    // The SDK's own list, given a target whose input names what it makes.
    cases.push((
        Case::plain(
            Place::Names("PrepareForBuildDependsOn"),
            Means::DependsOn,
            Route::Plain,
            RELAY,
        ),
        Known::Changed,
    ));
    // A name the SDK's list holds, which is left to the project here.
    cases.push((
        Case::new(
            Place::ListedLate("PrepareForBuildDependsOn"),
            Means::DependsOn,
            Route::Plain,
            "Compile",
            "ResolveRazorGenerateInputs",
            None,
            None,
        ),
        Known::Changed,
    ));
    // Another `Build` of the SDK's, which does not lead to the define targets.
    for file in [
        "Microsoft.Common.CrossTargeting.targets",
        "Microsoft.VisualBasic.CrossTargeting.targets",
    ] {
        for place in [Place::Before("Build".into()), Place::After("Build".into())] {
            let case = Case::plain(place, Means::DependsOn, Route::Plain, "Compile");
            cases.push((case.beside(file), Known::Changed));
        }
    }
    // Each list the SDK reads may be extended with a target of the project's.
    for list in LISTS {
        cases.push((
            Case::plain(
                Place::ListedLate(list),
                Means::DependsOn,
                Route::Inert,
                "Compile",
            ),
            Known::Certain,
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
    cases.extend(own_witnesses());
    cases
}

/// Cases of the project's own documents: ones that a review or a hunt for wrong
/// answers found, and what an ordinary project does.
fn own_witnesses() -> Vec<(Case, Known)> {
    let at = |place: Place, means, route| Case::plain(place, means, route, "Compile").owned();
    let before = || Place::Before("PrepareForBuild".to_string());
    let on_failure = "PostBuildEventDependsOn";
    let borrowed = Case::new(
        Place::ListedLate("PrepareForBuildDependsOn"),
        Means::DependsOn,
        Route::Plain,
        "Compile",
        "ResolveRazorGenerateInputs",
        None,
        None,
    );
    let replaced = Case {
        late: "<Project><Target Name=\"Build\" DependsOnTargets=\"CoreCompile\" /></Project>"
            .into(),
        ..Case::plain(Place::Unhooked, Means::DependsOn, Route::Inert, "Compile")
    };
    let documented = |body: &str| Case {
        late: format!("<Project>{body}</Project>"),
        ..Case::plain(Place::Unhooked, Means::DependsOn, Route::Inert, "Compile")
    };
    // What may run early in the project's own: groups, and tasks that say something.
    let inert = documented(
        "<Target Name=\"Early\" BeforeTargets=\"PrepareForBuild\"><PropertyGroup><Its>1</Its>\
         </PropertyGroup><ItemGroup><Theirs Include=\"x\" /></ItemGroup><Message Text=\"m\" />\
         <Warning Text=\"w\" /><Error Text=\"e\" Condition=\"'$(Its)' == '2'\" /></Target>",
    );
    // `VSTest`, and `Clean` in a rebuild, start before the define targets.
    let tested = documented(
        "<Target Name=\"Early\" BeforeTargets=\"VSTest\">\
         <CallTarget Targets=\"BuildProject\" /></Target>",
    );
    let cleaned = documented(
        "<Target Name=\"Early\" AfterTargets=\"Clean\" \
         DependsOnTargets=\"GenerateNETCompatibleDefineConstants\" />",
    );
    // What a rebuild, and packing, run before a build.
    let listed = |list: &str, target: &str| {
        documented(&format!(
            "<PropertyGroup><{list}>{target};$({list})</{list}></PropertyGroup>\
             <Target Name=\"Its\" />"
        ))
    };
    let sdk_s = "GenerateNETCompatibleDefineConstants";
    let twice = "Microsoft.Common.CrossTargeting.targets";
    let late = Place::Before("CoreCompile".to_string());
    vec![
        (borrowed.owned(), Known::Changed),
        (
            at(Place::ListedOnFailure, Means::DependsOn, Route::Plain),
            Known::Changed,
        ),
        (replaced.owned(), Known::Changed),
        (inert.clone(), Known::Certain),
        (inert.owned(), Known::Certain),
        (tested, Known::Certain),
        (cleaned.clone(), Known::Declined),
        (cleaned.owned(), Known::Declined),
        (listed("RebuildDependsOn", sdk_s), Known::Declined),
        (listed("RebuildDependsOn", sdk_s).owned(), Known::Declined),
        (listed("BeforePack", sdk_s), Known::Declined),
        // A package may run its own there, as `Nerdbank.GitVersioning` does; a
        // project may not, but in a list that is read late.
        (listed("CleanDependsOn", "Its"), Known::Certain),
        (listed("CleanDependsOn", "Its").owned(), Known::Declined),
        (
            listed("CoreCompileDependsOn", "Its").owned(),
            Known::Certain,
        ),
        (
            at(
                Place::Before("Build".into()),
                Means::DependsOn,
                Route::Plain,
            )
            .beside(twice),
            Known::Changed,
        ),
        // Each of these leaves the list alone, and is no arrangement that is known.
        (
            at(
                Place::ListedLate(on_failure),
                Means::DependsOn,
                Route::Inert,
            ),
            Known::Declined,
        ),
        (
            at(Place::Initial, Means::DependsOn, Route::Inert),
            Known::Declined,
        ),
        (
            at(before(), Means::BuildHelper, Route::Plain),
            Known::Declined,
        ),
        (
            at(before(), Means::Call("CallTarget"), Route::Inert),
            Known::Declined,
        ),
        // Early, it only runs another of the project's; late, anything.
        (at(before(), Means::DependsOn, Route::Inert), Known::Certain),
        (
            at(Place::Unhooked, Means::DependsOn, Route::Plain),
            Known::Certain,
        ),
        (at(late, Means::BuildHelper, Route::Plain), Known::Certain),
    ]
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
                "Mine",
                None,
                Some(forced),
            ));
        }
    }
    cases
}

/// The names of the targets `sdk` defines in the files that make up a build,
/// but `Run`, which starts what was built.
pub(crate) fn sdk_targets(sdk: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    for file in [
        "Microsoft.Common.CurrentVersion.targets",
        "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.targets",
        "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.BeforeCommon.targets",
    ] {
        let text = host_fs::read_to_string(sdk.join(file)).expect("the SDK's file is read");
        let document = borzoi_msbuild::document::parse(&text).expect("the SDK's file parses");
        for node in msbuild_children(document.root_element()) {
            if element_name(node) == "Target" {
                let name = node.attributes().find(|a| a.name() == "Name");
                names.insert(name.expect("a target has a name").value().to_string());
            }
        }
    }
    names.remove("Run");
    assert!(names.contains("GenerateNETCompatibleDefineConstants"));
    names.into_iter().collect()
}

/// The names of the targets that any file `sdk` ships defines.
pub(crate) fn sdk_names(sdk: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    let mut dirs = vec![sdk.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in host_fs::read_dir(&dir).expect("the SDK's directory is read") {
            let path = entry.expect("an entry of the SDK's").path();
            if host_fs::metadata(&path).expect("it is there").is_dir() {
                dirs.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("targets"))
            {
                let text = host_fs::read_to_string(&path).expect("the SDK's file is read");
                let document =
                    borzoi_msbuild::document::parse(&text).expect("the SDK's file parses");
                let targets = msbuild_children(document.root_element());
                let targets = targets.filter(|node| element_name(node) == "Target");
                names.extend(targets.filter_map(|node| {
                    borzoi_msbuild::document::attribute(node, "Name").map(|name| name.into_owned())
                }));
            }
        }
    }
    assert!(names.contains("ResolveRazorGenerateInputs"));
    names.into_iter().collect()
}

/// The files beside `sdk`'s `MSBuild` that define targets.
pub(crate) fn sdk_files(sdk: &Path) -> Vec<String> {
    let files = host_fs::read_dir(sdk).expect("the SDK's directory is read");
    let names = files.map(|entry| entry.expect("an entry of the SDK's").file_name());
    let names = names.filter_map(|name| name.into_string().ok());
    let files: BTreeSet<String> = names.filter(|name| name.ends_with(".targets")).collect();
    assert!(files.contains("Microsoft.Common.CrossTargeting.targets"));
    files.into_iter().collect()
}

/// Grade the witnesses, the spelled bodies and `drawn` generated cases on every SDK.
fn check(seed: u64, drawn: usize) {
    const WORKERS: usize = 4;
    // The symbols of an older SDK are never certain.
    let mut sdks = graded_sdks();
    sdks.retain(|(version, _)| !["8.", "9."].iter().any(|old| version.starts_with(old)));
    assert!(!sdks.is_empty(), "an SDK whose symbols are worked out");
    let witnesses = witnesses();
    let mut all: Vec<Vec<(Case, Option<Known>)>> = Vec::new();
    for (_, sdk) in &sdks {
        let mut rng = SplitMix64(seed);
        let targets = sdk_targets(sdk);
        let names = sdk_names(sdk);
        let files = sdk_files(sdk);
        let mut cases: Vec<_> = witnesses
            .iter()
            .map(|(case, known)| (case.clone(), Some(*known)))
            .collect();
        cases.extend(spelled_bodies().into_iter().map(|case| (case, None)));
        cases.extend((0..drawn).map(|_| (Case::drawn(&mut rng, &targets, &names, &files), None)));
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
                (Some(Known::Declined), Ok(g)) => same && !g.certain,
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
    let compiled = outcomes.len() - count[0][2] - count[1][2] - failures.len();
    assert!(
        compiled * 4 > outcomes.len(),
        "a case that never compiles grades nothing, and only {compiled} did"
    );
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
