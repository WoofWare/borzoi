//! Generated documents, each held to what MSBuild's own parse of it defines
//! (`ProjectRootElement`), through `tools/msbuild-condition-oracle`'s
//! `definitions` op.
//!
//! [`borzoi_msbuild::ForeignDefinitions`] is what the assembly name's
//! derivation (`borzoi_msbuild::fsc::compiled_assembly_name`) and the LSP's
//! choice of compiler admit a document by: each commits only where every name
//! on the record is one it knows, and the name only where no text expands. A
//! definition, a condition or an expansion MSBuild reads and the record lacks
//! is one they commit over unseen.
//!
//! So the contract is one-sided: **whatever MSBuild's parse holds is on the
//! record**. The record may hold more, which only declines more;
//! `with_imports_tests::foreign_definitions` pins that ordinary items gain
//! nothing.
//!
//! The generator writes each construct MSBuild reads definitions from, and
//! strays from its usual spelling along the dimensions a reading of the XML can
//! differ in: an element named for a construct where a property, an item or a
//! metadatum stands, in any case; prefixes and namespace declarations;
//! attributes that are operations in one place and metadata in another; and
//! texts whose expansion is parted by comments, CDATA sections, processing
//! instructions, whitespace and elements, or written as markup inside an
//! attribute.

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_msbuild::ForeignDefinitions;
use borzoi_msbuild::test_support::document_definitions;
use borzoi_oracle_harness::hostile::{self, Dimension, coverage, name, xml};
use common::{Oracle, OracleDefinitions, SplitMix64, soak_parameters};
use tempfile::TempDir;

/// MSBuild's namespace, which a project's root may declare.
const MSBUILD_NS: &str = "http://schemas.microsoft.com/developer/msbuild/2003";

/// What the census excludes, and why.
const EXCLUDED: &[(Dimension, &str)] = &[(
    Dimension::NonUtf8,
    "an XML document is text: a name that is not UTF-8 cannot be written into one",
)];

/// The names MSBuild gives a meaning in some place, each of which is an
/// ordinary name in others.
const STRUCTURAL: &[&str] = &[
    "Project",
    "ProjectExtensions",
    "PropertyGroup",
    "ItemGroup",
    "ItemDefinitionGroup",
    "ImportGroup",
    "Import",
    "Target",
    "UsingTask",
    "ParameterGroup",
    "Task",
    "Output",
    "OnError",
    "Choose",
    "When",
    "Otherwise",
    "Sdk",
];

/// Names with no meaning of their own.
const ORDINARY: &[&str] = &["Compile", "Link", "Foo", "AssemblyName", "None", "x-y"];

/// The attributes of an item that are not metadata, and names that are.
const ITEM_ATTRIBUTE_NAMES: &[&str] = &[
    "Include",
    "Exclude",
    "Label",
    "Condition",
    "KeepMetadata",
    "RemoveMetadata",
    "KeepDuplicates",
    "MatchOnMetadata",
    "MatchOnMetadataOptions",
    "Link",
    "Foo",
    "Project",
    "Name",
    "TaskName",
];

/// Attributes of XML's own.
const XML_ATTRIBUTES: &[(&str, &str)] = &[
    ("xmlns", MSBUILD_NS),
    ("xmlns", "urn:x"),
    ("xmlns", ""),
    ("xmlns:m", MSBUILD_NS),
    ("xmlns:p", "urn:x"),
    ("m:Link", "b.fs"),
    ("m:Include", "b.fs"),
    ("m:Condition", "true"),
    ("xml:space", "preserve"),
    ("xml:lang", "en"),
];

/// Texts, before their spelling.
const TEXTS: &[&str] = &[
    "a.fs",
    "",
    "true",
    "a;b",
    "a\tb",
    "a\nb",
    "$(P)",
    "@(I)",
    "%(M)",
    "%( M )",
    "%(I.M)",
    "$",
    "(P)",
    "%",
    "sub/*.fs",
    "?.fs",
    "%2A",
    "%24(P)",
    "a<b",
    "a<b/>c",
    "%<!--c-->(M)",
    "$<?p d?>(P)",
    "<![CDATA[$]]>(P)",
    "<b x=\"$(P)\"/>",
];

/// What may part an expansion's two halves in an element's text.
const PARTINGS: &[&str] = &[
    "<!--c-->",
    "<!---->",
    "<!--a--> <!--b-->",
    "<!--a-->\n  <!--b-->",
    "<?p?>",
    "<?p d?>",
    "<![CDATA[]]>",
    "<![CDATA[ ]]>",
    "<b/>",
    " ",
    "\n",
];

/// Whole nodes holding an expansion that is no text of the element's own.
const HOLDING: &[&str] = &[
    "<!--$(P)-->",
    "<?p $(P)?>",
    "<![CDATA[%(M)]]>",
    "<b>$(P)</b>",
    "<b x=\"%(M)\"/>",
    "<b><!--$(P)--></b>",
    "<b><?p $(P)?></b>",
    "<b/>",
    "<ItemGroup><Foo Include=\"x\"/></ItemGroup>",
];

/// An element's part in a project: what MSBuild reads one there as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    Property,
    Item,
    ItemMetadatum,
    AttributeMetadatum,
    ItemDefinition,
    DefinitionMetadatum,
    Target,
    TargetProperty,
    TargetItem,
    TargetMetadatum,
    Task,
    Output,
    UsingTask,
    Extensions,
}

const SITES: &[Site] = &[
    Site::Property,
    Site::Item,
    Site::ItemMetadatum,
    Site::AttributeMetadatum,
    Site::ItemDefinition,
    Site::DefinitionMetadatum,
    Site::Target,
    Site::TargetProperty,
    Site::TargetItem,
    Site::TargetMetadatum,
    Site::Task,
    Site::Output,
    Site::UsingTask,
    Site::Extensions,
];

/// The case being built: the hostile dimensions and the sites drawn into it.
struct Case<'a> {
    rng: &'a mut SplitMix64,
    texts: &'a [hostile::Entry<String>],
    hostile: BTreeSet<Dimension>,
    sites: BTreeSet<Site>,
    /// One in how many names, attributes and texts strays from the ordinary.
    /// A rare one leaves most documents loadable, so that what does stray is
    /// graded.
    stray: usize,
}

impl Case<'_> {
    fn strays(&mut self) -> bool {
        let stray = self.stray;
        self.rng.below(stray) == 0
    }

    /// `name` in some case.
    fn cased(&mut self, name: &str) -> String {
        match self.rng.below(4) {
            0 => name.to_ascii_lowercase(),
            1 => name.to_ascii_uppercase(),
            2 => {
                let mut chars = name.chars();
                chars.next().map_or_else(String::new, |first| {
                    let first = first.to_ascii_lowercase();
                    format!("{first}{}", chars.as_str())
                })
            }
            _ => name.to_owned(),
        }
    }

    /// The name of a property, an item or a metadatum.
    fn free_name(&mut self) -> String {
        if !self.strays() {
            return (*self.rng.pick(ORDINARY)).to_owned();
        }
        let name = *self.rng.pick(STRUCTURAL);
        let name = self.cased(name);
        self.prefixed(name)
    }

    /// The name of a construct, which MSBuild knows by its exact spelling.
    ///
    /// Another spelling is seldom one it loads, so it strays the more rarely.
    fn construct(&mut self, name: &str) -> String {
        if !self.strays() || self.rng.below(4) != 0 {
            return name.to_owned();
        }
        let name = self.cased(name);
        self.prefixed(name)
    }

    fn prefixed(&mut self, name: String) -> String {
        if self.rng.below(5) == 0 {
            format!("m:{name}")
        } else {
            name
        }
    }

    /// A text: one of the generator's, or a hostile name.
    fn text(&mut self) -> String {
        if !self.strays() {
            return "a.fs".to_owned();
        }
        let own = *self.rng.pick(TEXTS);
        match hostile::sample(self.texts, self.rng.next()) {
            Some(entry) => {
                self.hostile.insert(entry.dimension);
                entry.value.replace("Stem", own)
            }
            None => own.to_owned(),
        }
    }

    /// `text` written in `place`, plainly or in a hostile spelling.
    fn spell(&mut self, text: &str, place: xml::Place) -> String {
        if let Some(entry) = xml::alphabet().sample(self.rng.next())
            && let Some(spelt) = xml::spell(text, entry.value, place)
        {
            self.hostile.insert(entry.dimension);
            return spelt.xml;
        }
        // A character XML cannot hold is left out: the document would be
        // malformed, and nothing graded.
        let text: String = text.chars().filter(|c| xml::representable(*c)).collect();
        xml::escape(&text, place).expect("representable")
    }

    fn value(&mut self) -> String {
        let text = self.text();
        self.spell(&text, xml::Place::Attribute)
    }

    /// The attributes `given` names (each written, its value drawn), and any
    /// others that stray in. No name is written twice, which is malformed.
    fn attributes(&mut self, given: &[&str], others: &[&str]) -> String {
        let mut written: Vec<(String, String)> = Vec::new();
        for name in given {
            let name = self.construct(name);
            let value = self.value();
            written.push((name, value));
        }
        while self.strays() {
            let (name, value) = if others.is_empty() || self.rng.below(3) == 0 {
                let (name, value) = *self.rng.pick(XML_ATTRIBUTES);
                (name.to_owned(), value.to_owned())
            } else {
                let name = *self.rng.pick(others);
                let name = if self.rng.below(4) == 0 {
                    self.cased(name)
                } else {
                    name.to_owned()
                };
                (name, self.value())
            };
            let at = self.rng.below(written.len() + 1);
            if written.iter().all(|(other, _)| *other != name) {
                written.insert(at, (name, value));
            }
        }
        if self.strays() && written.iter().all(|(name, _)| name != "Condition") {
            written.push(("Condition".to_owned(), "true".to_owned()));
        }
        written
            .into_iter()
            .map(|(name, value)| format!(" {name}=\"{value}\""))
            .collect()
    }

    /// The contents of an element MSBuild reads the text of.
    fn contents(&mut self) -> String {
        if !self.strays() {
            return "b.fs".to_owned();
        }
        match self.rng.below(4) {
            0 => {
                let text = self.text();
                self.spell(&text, xml::Place::Element)
            }
            1 => {
                let opening = *self.rng.pick(&["$", "%", "@"]);
                let parting = *self.rng.pick(PARTINGS);
                format!("a{opening}{parting}(P)")
            }
            2 => {
                let node = *self.rng.pick(HOLDING);
                if self.rng.below(2) == 0 {
                    format!("a{node}")
                } else {
                    node.to_owned()
                }
            }
            _ => {
                let mut out = String::new();
                for _ in 0..self.rng.below(4) {
                    out.push_str(&match self.rng.below(3) {
                        0 => {
                            let text = self.text();
                            self.spell(&text, xml::Place::Element)
                        }
                        1 => (*self.rng.pick(PARTINGS)).to_owned(),
                        _ => (*self.rng.pick(HOLDING)).to_owned(),
                    });
                }
                out
            }
        }
    }

    /// Between one and three of what `child` writes.
    fn some(&mut self, mut child: impl FnMut(&mut Self) -> String) -> String {
        (0..=self.rng.below(3)).map(|_| child(self)).collect()
    }

    fn element(name: &str, attributes: &str, contents: &str) -> String {
        if contents.is_empty() {
            format!("<{name}{attributes}/>")
        } else {
            format!("<{name}{attributes}>{contents}</{name}>")
        }
    }

    fn leaf(&mut self, site: Site) -> String {
        self.sites.insert(site);
        let name = self.free_name();
        let attributes = self.attributes(&[], &[]);
        let contents = self.contents();
        Self::element(&name, &attributes, &contents)
    }

    fn property_group(&mut self, in_target: bool) -> String {
        let site = if in_target {
            Site::TargetProperty
        } else {
            Site::Property
        };
        let name = self.construct("PropertyGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(|case| case.leaf(site));
        Self::element(&name, &attributes, &contents)
    }

    fn item_group(&mut self, in_target: bool) -> String {
        let (item, metadatum) = if in_target {
            (Site::TargetItem, Site::TargetMetadatum)
        } else {
            (Site::Item, Site::ItemMetadatum)
        };
        let name = self.construct("ItemGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(|case| {
            case.sites.insert(item);
            let name = case.free_name();
            let operation = *case
                .rng
                .pick(&["Include", "Include", "Include", "Update", "Remove"]);
            let given: &[&str] = if operation != "Remove" && case.rng.below(4) == 0 {
                &[operation, "Link"]
            } else {
                &[operation]
            };
            let attributes = case.attributes(given, ITEM_ATTRIBUTE_NAMES);
            let metadata = if operation == "Remove" || case.rng.below(2) == 0 {
                String::new()
            } else {
                case.some(|case| case.leaf(metadatum))
            };
            if attributes.contains(" Link=") {
                case.sites.insert(Site::AttributeMetadatum);
            }
            Self::element(&name, &attributes, &metadata)
        });
        Self::element(&name, &attributes, &contents)
    }

    fn definition_group(&mut self) -> String {
        let name = self.construct("ItemDefinitionGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(|case| {
            case.sites.insert(Site::ItemDefinition);
            let name = case.free_name();
            let attributes = case.attributes(&[], ITEM_ATTRIBUTE_NAMES);
            let metadata = if case.rng.below(3) == 0 {
                String::new()
            } else {
                case.some(|case| case.leaf(Site::DefinitionMetadatum))
            };
            Self::element(&name, &attributes, &metadata)
        });
        Self::element(&name, &attributes, &contents)
    }

    fn task(&mut self) -> String {
        self.sites.insert(Site::Task);
        let name = self.free_name();
        let attributes = self.attributes(&["Text"], &["ContinueOnError", "Include", "Link"]);
        let outputs = if self.rng.below(2) == 0 {
            String::new()
        } else {
            self.some(|case| {
                case.sites.insert(Site::Output);
                let name = case.construct("Output");
                let to = *case.rng.pick(&["PropertyName", "ItemName"]);
                let attributes = case.attributes(&["TaskParameter", to], &[]);
                Self::element(&name, &attributes, "")
            })
        };
        Self::element(&name, &attributes, &outputs)
    }

    fn target(&mut self) -> String {
        self.sites.insert(Site::Target);
        let name = self.construct("Target");
        let attributes = self.attributes(
            &["Name"],
            &["Inputs", "DependsOnTargets", "BeforeTargets", "Label"],
        );
        let contents = self.some(|case| match case.rng.below(3) {
            0 => case.property_group(true),
            1 => case.item_group(true),
            _ => case.task(),
        });
        Self::element(&name, &attributes, &contents)
    }

    fn using_task(&mut self) -> String {
        self.sites.insert(Site::UsingTask);
        let name = self.construct("UsingTask");
        let attributes =
            self.attributes(&["TaskName", "AssemblyFile", "TaskFactory"], &["Runtime"]);
        let mut contents = String::new();
        if self.rng.below(2) == 0 {
            let parameter = self.free_name();
            contents.push_str(&format!("<ParameterGroup><{parameter}/></ParameterGroup>"));
        }
        if self.rng.below(2) == 0 {
            let name = self.construct("Task");
            let body = self.contents();
            contents.push_str(&Self::element(&name, "", &body));
        }
        Self::element(&name, &attributes, &contents)
    }

    fn extensions(&mut self) -> String {
        self.sites.insert(Site::Extensions);
        let name = self.construct("ProjectExtensions");
        let contents = match self.rng.below(3) {
            0 => self.contents(),
            1 => self.item_group(false),
            _ => self.target(),
        };
        Self::element(&name, "", &contents)
    }

    fn choose(&mut self, depth: usize) -> String {
        let name = self.construct("Choose");
        let when = self.construct("When");
        let taken = self.group(depth + 1);
        let mut contents = format!("<{when} Condition=\"true\">{taken}</{when}>");
        if self.rng.below(2) == 0 {
            let otherwise = self.construct("Otherwise");
            let left = self.group(depth + 1);
            contents.push_str(&format!("<{otherwise}>{left}</{otherwise}>"));
        }
        Self::element(&name, "", &contents)
    }

    /// A group a project or a `<When>` may hold.
    fn group(&mut self, depth: usize) -> String {
        match self.rng.below(if depth < 2 { 6 } else { 5 }) {
            0 | 1 => self.property_group(false),
            2..=4 => self.item_group(false),
            _ => self.choose(depth),
        }
    }

    fn project(&mut self) -> String {
        let namespace = match self.rng.below(3) {
            0 => format!(" xmlns=\"{MSBUILD_NS}\" xmlns:m=\"{MSBUILD_NS}\""),
            1 => format!(" xmlns:m=\"{MSBUILD_NS}\""),
            _ => " xmlns:m=\"urn:m\"".to_owned(),
        };
        let selections = if self.strays() {
            self.attributes(&["DefaultTargets", "InitialTargets"], &[])
                .replace(" xmlns", " other")
        } else {
            String::new()
        };
        let contents = self.some(|case| match case.rng.below(9) {
            0..=3 => case.group(0),
            4 | 5 => case.definition_group(),
            6 => case.target(),
            7 => case.using_task(),
            _ => case.extensions(),
        });
        format!("<Project{namespace}{selections}>{contents}</Project>")
    }
}

/// Whether MSBuild may expand something in `text`.
fn expands(text: &str) -> bool {
    ["$(", "@(", "%("]
        .iter()
        .any(|opening| text.contains(opening))
}

/// What MSBuild's parse holds and the record `ours` does not, each said once.
fn missing(ours: &ForeignDefinitions, theirs: &OracleDefinitions) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut names = |what: &str, table: &BTreeMap<String, BTreeSet<PathBuf>>, read: &[String]| {
        for name in read {
            let name = name.trim().to_ascii_lowercase();
            // MSBuild decodes an escape in a target's name, and the record
            // holds it as written, which stands for any name.
            let escaped = || table.keys().any(|key| key.contains('%'));
            if !name.is_empty() && !table.contains_key(&name) && !escaped() {
                out.insert(format!("{what} {name:?}"));
            }
        }
    };
    names("property", &ours.properties, &theirs.properties);
    names(
        "build-time property",
        &ours.build_time_properties,
        &theirs.build_time_properties,
    );
    names("item", &ours.items, &theirs.items);
    names(
        "item definition",
        &ours.item_definitions,
        &theirs.item_definitions,
    );
    names("metadatum", &ours.item_metadata, &theirs.metadata);
    names("target", &ours.targets, &theirs.targets);
    names("task", &ours.tasks, &theirs.tasks);
    names(
        "target selection",
        &ours.target_selections,
        &theirs.selections,
    );
    if theirs.conditioned && ours.conditioned.is_empty() {
        out.insert("a condition".to_owned());
    }
    let expanding = theirs
        .operations
        .iter()
        .chain(&theirs.metadata_texts)
        .chain(&theirs.texts)
        .find(|text| expands(text));
    if let Some(text) = expanding
        && ours.expanding.is_empty()
    {
        out.insert(format!("the expansion in {text:?}"));
    }
    // NuGet writes literal metadata alone, so an expansion in one is not its.
    if let Some(text) = theirs.metadata_texts.iter().find(|text| expands(text))
        && ours.unlike_nuget.is_empty()
    {
        out.insert(format!("the expansion NuGet does not write in {text:?}"));
    }
    if let Some(text) = theirs
        .operations
        .iter()
        .find(|text| text.contains(['*', '?']))
        && ours.globbing.is_empty()
    {
        out.insert(format!("the wildcard in {text:?}"));
    }
    out
}

#[derive(Debug, Default)]
struct Tally {
    cases: usize,
    /// MSBuild refused to load the document, so nothing is graded.
    msbuild_refused: usize,
    /// borzoi's parser refused a document MSBuild loads, which the walk then
    /// does not read (it hides content, which every reader declines on).
    unread: usize,
    /// Documents graded, by the sites in them.
    graded: BTreeMap<Site, usize>,
    /// Graded documents whose texts expand, and whose texts do not: the record
    /// is silent on the second kind in the ordinary case.
    expanding: usize,
    literal: usize,
    /// Each document whose record lacks something, and what.
    wrong: Vec<(String, BTreeSet<String>)>,
}

fn sweep(rng: &mut SplitMix64, cases: usize) -> Tally {
    let census = coverage::open(
        "crates/msbuild/tests/all/definitions_diff.rs",
        "definitions",
        EXCLUDED,
    );
    let texts = name::as_text("Stem", "");
    let mut oracle = Oracle::spawn();
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("Demo.proj");
    let mut tally = Tally::default();
    for _ in 0..cases {
        let stray = *rng.pick(&[6, 12, 24, 48]);
        let mut case = Case {
            rng,
            texts: &texts,
            hostile: BTreeSet::new(),
            sites: BTreeSet::new(),
            stray,
        };
        let source = case.project();
        let (hostile, sites) = (case.hostile, case.sites);
        let outcome = grade(&mut oracle, &source, &sites, &path, &mut tally);
        census.reached(&hostile, outcome);
    }
    assert_recorded(&tally);
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         definitions_diff::sweep_fixed_seed",
    );
    tally
}

/// Grade `source`, written at `path`: the outcome, for the census.
fn grade(
    oracle: &mut Oracle,
    source: &str,
    sites: &BTreeSet<Site>,
    path: &Path,
    tally: &mut Tally,
) -> &'static str {
    tally.cases += 1;
    let Some(theirs) = oracle.definitions(source, path) else {
        tally.msbuild_refused += 1;
        return "msbuild-refuses";
    };
    let Some(ours) = document_definitions(source) else {
        tally.unread += 1;
        return "decline";
    };
    for site in sites {
        *tally.graded.entry(*site).or_default() += 1;
    }
    if ours.expanding.is_empty() {
        tally.literal += 1;
    } else {
        tally.expanding += 1;
    }
    let missing = missing(&ours, &theirs);
    if missing.is_empty() {
        "commit"
    } else {
        tally.wrong.push((source.to_owned(), missing));
        "wrong"
    }
}

/// Fail, showing the shortest few, if a record lacks what MSBuild reads.
fn assert_recorded(tally: &Tally) {
    let mut wrong: Vec<&(String, BTreeSet<String>)> = tally.wrong.iter().collect();
    wrong.sort_by_key(|(source, _)| source.len());
    let shown: Vec<String> = wrong
        .iter()
        .take(12)
        .map(|(source, missing)| format!("{source}\n  lacks {missing:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "MSBuild reads what the record lacks in {} of {} documents:\n\n{}",
        wrong.len(),
        tally.cases,
        shown.join("\n\n")
    );
}

/// The generated documents at a fixed seed. The floors say the sweep grades
/// every site, over documents that expand and documents that do not.
#[test]
fn sweep_fixed_seed() {
    let mut rng = SplitMix64(0xdef1_4171_0125);
    let tally = sweep(&mut rng, 4_000);
    eprintln!("definitions sweep: {tally:?}");
    for site in SITES {
        let graded = tally.graded.get(site).copied().unwrap_or(0);
        assert!(graded >= tally.cases / 100, "{site:?}: {tally:?}");
    }
    assert!(tally.msbuild_refused <= tally.cases * 3 / 5, "{tally:?}");
    assert!(tally.expanding >= tally.cases / 20, "{tally:?}");
    assert!(tally.literal >= tally.cases / 20, "{tally:?}");
    assert!(tally.unread <= tally.cases / 100, "{tally:?}");
}

/// [`sweep_fixed_seed`] at a seed and size of the environment's choosing.
#[test]
#[ignore]
fn sweep_soak() {
    let (seed, cases) = soak_parameters("definitions", 40_000);
    let mut rng = SplitMix64(seed);
    let tally = sweep(&mut rng, cases);
    eprintln!("definitions soak: {tally:?}");
}
