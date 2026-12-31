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

/// The attributes whose value names what their element defines.
const NAMING: &[&str] = &["Name", "TaskName", "PropertyName", "ItemName"];

/// Names an attribute may give that no element could have.
const ATTRIBUTE_NAMED: &[&str] = &[
    " ",
    "\t",
    " Foo",
    "Foo ",
    "a b",
    "a\nb",
    "%46oo",
    "$(P)",
    "@(I)",
    "Name.Space",
    "ITEMGROUP",
];

/// Attributes of XML's own.
const XML_ATTRIBUTES: &[(&str, &str)] = &[
    ("xmlns", MSBUILD_NS),
    ("xmlns", "urn:x"),
    ("xmlns", ""),
    ("xmlns:m", MSBUILD_NS),
    ("xmlns:p", "urn:x"),
    ("xmlns", "urn:$(P)"),
    ("xmlns:p", "urn:%(M)"),
    ("xmlns:p", "urn:&lt;b/&gt;"),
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

/// The case being built: and the hostile dimensions drawn into it.
struct Case<'a> {
    rng: &'a mut SplitMix64,
    texts: &'a [hostile::Entry<String>],
    hostile: BTreeSet<Dimension>,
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
        self.hostile_or(own)
    }

    /// `own`, or a hostile name about it that XML can hold.
    fn hostile_or(&mut self, own: &str) -> String {
        if let Some(entry) = hostile::sample(self.texts, self.rng.next()) {
            let text = entry.value.replace("Stem", own);
            if text.chars().all(xml::representable) {
                self.hostile.insert(entry.dimension);
                return text;
            }
        }
        own.to_owned()
    }

    /// The name an attribute gives what its element defines.
    fn given_name(&mut self) -> String {
        if !self.strays() {
            return (*self.rng.pick(ORDINARY)).to_owned();
        }
        let own = *self.rng.pick(ATTRIBUTE_NAMED);
        self.hostile_or(own)
    }

    /// `text` written in `place`, plainly or in a hostile spelling.
    fn spell(&mut self, text: &str, place: xml::Place) -> String {
        if let Some(entry) = xml::alphabet().sample(self.rng.next())
            && let Some(spelt) = xml::spell(text, entry.value, place)
        {
            self.hostile.insert(entry.dimension);
            return spelt.xml;
        }
        xml::escape(text, place).expect("every text drawn is one XML can hold")
    }

    /// The value of the attribute `name`.
    fn value(&mut self, name: &str) -> String {
        let text = if NAMING.contains(&name) {
            self.given_name()
        } else {
            self.text()
        };
        self.spell(&text, xml::Place::Attribute)
    }

    /// The attributes `given` names (each written, its value drawn), and any
    /// others that stray in. No name is written twice, which is malformed.
    fn attributes(&mut self, given: &[&str], others: &[&str]) -> String {
        let mut written: Vec<(String, String)> = Vec::new();
        for name in given {
            let value = self.value(name);
            written.push((self.construct(name), value));
        }
        while self.strays() {
            let (name, value) = if others.is_empty() || self.rng.below(3) == 0 {
                let (name, value) = *self.rng.pick(XML_ATTRIBUTES);
                (name.to_owned(), Some(value.to_owned()))
            } else {
                let name = *self.rng.pick(others);
                let name = if self.rng.below(4) == 0 {
                    self.cased(name)
                } else {
                    name.to_owned()
                };
                (name, None)
            };
            // A value is drawn only for an attribute that is written.
            if written.iter().any(|(other, _)| *other == name) {
                continue;
            }
            let value = value.unwrap_or_else(|| self.value(&name));
            let at = self.rng.below(written.len() + 1);
            written.insert(at, (name, value));
        }
        if self.strays() && written.iter().all(|(name, _)| name != "Condition") {
            let condition = *self.rng.pick(&["true", "true", ""]);
            written.push(("Condition".to_owned(), condition.to_owned()));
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

    /// A property or a metadatum.
    fn leaf(&mut self) -> String {
        let name = self.free_name();
        let attributes = self.attributes(&[], &[]);
        let contents = self.contents();
        Self::element(&name, &attributes, &contents)
    }

    fn property_group(&mut self) -> String {
        let name = self.construct("PropertyGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(Self::leaf);
        Self::element(&name, &attributes, &contents)
    }

    fn item_group(&mut self) -> String {
        let name = self.construct("ItemGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(|case| {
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
                case.some(Self::leaf)
            };
            Self::element(&name, &attributes, &metadata)
        });
        Self::element(&name, &attributes, &contents)
    }

    fn definition_group(&mut self) -> String {
        let name = self.construct("ItemDefinitionGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(|case| {
            let name = case.free_name();
            let attributes = case.attributes(&[], ITEM_ATTRIBUTE_NAMES);
            let metadata = if case.rng.below(3) == 0 {
                String::new()
            } else {
                case.some(Self::leaf)
            };
            Self::element(&name, &attributes, &metadata)
        });
        Self::element(&name, &attributes, &contents)
    }

    fn task(&mut self) -> String {
        let name = self.free_name();
        let attributes = self.attributes(&["Text"], &["ContinueOnError", "Include", "Link"]);
        let outputs = if self.rng.below(2) == 0 {
            String::new()
        } else {
            self.some(|case| {
                let name = case.construct("Output");
                let (to, other) = *case
                    .rng
                    .pick(&[("PropertyName", "ItemName"), ("ItemName", "PropertyName")]);
                let mut attributes = case.attributes(&["TaskParameter", to], &[]);
                // MSBuild loads an output naming both where one is blank.
                if case.rng.below(4) == 0 {
                    attributes.push_str(&format!(" {other}=\" \""));
                }
                Self::element(&name, &attributes, "")
            })
        };
        Self::element(&name, &attributes, &outputs)
    }

    fn target(&mut self) -> String {
        let name = self.construct("Target");
        let attributes = self.attributes(
            &["Name"],
            &["Inputs", "DependsOnTargets", "BeforeTargets", "Label"],
        );
        let mut contents = self.some(|case| match case.rng.below(3) {
            0 => case.property_group(),
            1 => case.item_group(),
            _ => case.task(),
        });
        // MSBuild loads one only after everything else in the target.
        if self.rng.below(6) == 0 {
            let name = self.construct("OnError");
            let attributes = self.attributes(&["ExecuteTargets"], &["Label"]);
            contents.push_str(&Self::element(&name, &attributes, ""));
        }
        Self::element(&name, &attributes, &contents)
    }

    fn using_task(&mut self) -> String {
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
        let name = self.construct("ProjectExtensions");
        // MSBuild reads nothing in it, so what is drawn there reaches neither
        // side.
        let reached = self.hostile.clone();
        let contents = match self.rng.below(3) {
            0 => self.contents(),
            1 => self.item_group(),
            _ => self.target(),
        };
        self.hostile = reached;
        Self::element(&name, "", &contents)
    }

    fn import(&mut self) -> String {
        let name = self.construct("Import");
        let attributes = self.attributes(&["Project"], &["Sdk", "Label"]);
        Self::element(&name, &attributes, "")
    }

    fn import_group(&mut self) -> String {
        let name = self.construct("ImportGroup");
        let attributes = self.attributes(&[], &["Label"]);
        let contents = self.some(Self::import);
        Self::element(&name, &attributes, &contents)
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
            0 | 1 => self.property_group(),
            2..=4 => self.item_group(),
            _ => self.choose(depth),
        }
    }

    fn project(&mut self) -> String {
        let namespace = match self.rng.below(3) {
            0 => format!(" xmlns=\"{MSBUILD_NS}\" xmlns:m=\"{MSBUILD_NS}\""),
            1 => format!(" xmlns:m=\"{MSBUILD_NS}\""),
            _ => " xmlns:m=\"urn:m\"".to_owned(),
        };
        let mut selections = String::new();
        for name in ["DefaultTargets", "InitialTargets"] {
            if self.rng.below(8) == 0 {
                let value = self.value(name);
                selections.push_str(&format!(" {name}=\"{value}\""));
            }
        }
        // MSBuild loads a project with one `ProjectExtensions` at the most.
        let mut contents = self.some(|case| match case.rng.below(11) {
            0..=3 => case.group(0),
            4 | 5 => case.definition_group(),
            6 | 7 => case.target(),
            8 => case.import(),
            9 => case.import_group(),
            _ => case.using_task(),
        });
        if self.rng.below(8) == 0 {
            contents.push_str(&self.extensions());
        }
        format!("<Project{namespace}{selections}>{contents}</Project>")
    }
}

/// Whether MSBuild may expand something in `text`.
fn expands(text: &str) -> bool {
    ["$(", "@(", "%("]
        .iter()
        .any(|opening| text.contains(opening))
}

/// One of the record's queries, asked of a name.
type Query<'a> = &'a dyn Fn(&str) -> bool;

/// `name` with each `%XX` escape decoded.
fn unescaped(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        let code = rest
            .strip_prefix('%')
            .and_then(|hex| hex.get(..2))
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        let read = match code {
            Some(code) => {
                out.push(char::from(code));
                3
            }
            None => {
                out.push(c);
                c.len_utf8()
            }
        };
        rest = &rest[read..];
    }
    out
}

/// The first text MSBuild may expand something in.
fn expansion(theirs: &OracleDefinitions) -> Option<&String> {
    theirs
        .operations
        .iter()
        .chain(&theirs.metadata_texts)
        .chain(&theirs.texts)
        .find(|text| expands(text))
}

/// What MSBuild's parse holds and the record `ours` does not, each said once.
fn missing(ours: &ForeignDefinitions, theirs: &OracleDefinitions) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut names = |what: &str, table: &BTreeMap<String, BTreeSet<PathBuf>>, read: &[String]| {
        for name in read {
            if !table.contains_key(&name.to_ascii_lowercase()) {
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
        "build-time item",
        &ours.build_time_items,
        &theirs.build_time_items,
    );
    names("altered item", &ours.altered_items, &theirs.altered_items);
    names(
        "item definition",
        &ours.item_definitions,
        &theirs.item_definitions,
    );
    names("metadatum", &ours.item_metadata, &theirs.metadata);
    names("task", &ours.tasks, &theirs.tasks);
    names(
        "target selection",
        &ours.target_selections,
        &theirs.selections,
    );
    // MSBuild decodes the escapes in a target's name; the record holds it as
    // written.
    let targets: BTreeSet<String> = ours
        .targets
        .keys()
        .map(|name| unescaped(name).to_ascii_lowercase())
        .collect();
    for name in &theirs.targets {
        if !targets.contains(&name.to_ascii_lowercase()) {
            out.insert(format!("target {name:?}"));
        }
    }
    // A reader asks by name, so each query answers to what MSBuild holds.
    let queries: [(&str, &[String], Query<'_>); 11] = [
        ("defines_property", &theirs.properties, &|n| {
            ours.defines_property(n)
        }),
        (
            "writes_property_at_build_time",
            &theirs.build_time_properties,
            &|n| ours.writes_property_at_build_time(n),
        ),
        (
            "names_property_at_build_time",
            &theirs.build_time_properties,
            &|n| ours.names_property_at_build_time(n),
        ),
        ("defines_item", &theirs.items, &|n| ours.defines_item(n)),
        (
            "changes_item_at_build_time",
            &theirs.build_time_items,
            &|n| ours.changes_item_at_build_time(n),
        ),
        ("removes_or_updates_item", &theirs.altered_items, &|n| {
            ours.removes_or_updates_item(n)
        }),
        ("defines_item_defaults", &theirs.item_definitions, &|n| {
            ours.defines_item_defaults(n)
        }),
        ("names_item", &theirs.items, &|n| ours.names_item(n)),
        ("defines_metadata", &theirs.metadata, &|n| {
            ours.defines_metadata(n)
        }),
        ("defines_target", &theirs.targets, &|n| {
            ours.defines_target(n)
        }),
        ("defines_task", &theirs.tasks, &|n| ours.defines_task(n)),
    ];
    for (query, held, answers) in queries {
        for name in held.iter().filter(|name| !answers(name)) {
            out.insert(format!("{query}({name:?})"));
        }
    }
    let runs_code =
        !(theirs.targets.is_empty() && theirs.tasks.is_empty() && theirs.selections.is_empty());
    if runs_code && !ours.defines_build_code() {
        out.insert("defines_build_code()".to_owned());
    }
    if theirs.conditioned && ours.conditioned.is_empty() {
        out.insert("a condition".to_owned());
    }
    let expanding = expansion(theirs);
    if let Some(text) = expanding
        && ours.expanding.is_empty()
    {
        out.insert(format!("the expansion in {text:?}"));
    }
    // No condition or expansion the generator writes is one NuGet does: those
    // compare or start from properties of its own.
    if (theirs.conditioned || expanding.is_some()) && ours.unlike_nuget.is_empty() {
        out.insert("that NuGet did not write it".to_owned());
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

/// Whether a document exercises something.
type Reaches = fn(&OracleDefinitions) -> bool;

/// What a graded document may exercise, each read off MSBuild's own answer: a
/// generator can write what MSBuild then refuses, or never reads.
const REACHES: &[(&str, Reaches)] = &[
    ("import", |d| {
        d.constructs.iter().any(|c| c == "ProjectImportElement")
    }),
    ("on error", |d| {
        d.constructs.iter().any(|c| c == "ProjectOnErrorElement")
    }),
    ("property", |d| !d.properties.is_empty()),
    ("build-time property", |d| {
        !d.build_time_properties.is_empty()
    }),
    ("item", |d| !d.items.is_empty()),
    ("build-time item", |d| !d.build_time_items.is_empty()),
    ("altered item", |d| !d.altered_items.is_empty()),
    ("item definition", |d| !d.item_definitions.is_empty()),
    ("metadatum", |d| !d.metadata.is_empty()),
    ("attribute metadatum", |d| !d.attribute_metadata.is_empty()),
    ("target", |d| !d.targets.is_empty()),
    ("output", |d| !d.outputs.is_empty()),
    ("task registration", |d| !d.tasks.is_empty()),
    ("target selection", |d| !d.selections.is_empty()),
    ("condition", |d| d.conditioned),
    ("expanding operation", |d| {
        d.operations.iter().any(|t| expands(t))
    }),
    ("expanding metadatum", |d| {
        d.metadata_texts.iter().any(|t| expands(t))
    }),
    ("expanding output", |d| d.outputs.iter().any(|t| expands(t))),
    ("output to both", |d| {
        d.outputs.len() > 1 && d.outputs.iter().any(|t| t == " ")
    }),
    ("wildcard", |d| {
        d.operations.iter().any(|t| t.contains(['*', '?']))
    }),
    ("blank target name", |d| {
        d.targets.iter().any(|t| t.trim().is_empty())
    }),
    ("prefixed name", |d| {
        d.item_definitions
            .iter()
            .chain(&d.metadata)
            .any(|n| n.contains(':'))
    }),
    ("structural name", |d| {
        [&d.properties, &d.items, &d.item_definitions, &d.metadata]
            .into_iter()
            .flatten()
            .any(|n| STRUCTURAL.iter().any(|s| s.eq_ignore_ascii_case(n)))
    }),
];

#[derive(Debug, Default)]
struct Tally {
    cases: usize,
    /// MSBuild refused to load the document, so nothing is graded.
    msbuild_refused: usize,
    /// borzoi's parser refused a document MSBuild loads, which the walk then
    /// does not read (it hides content, which every reader declines on).
    unread: usize,
    /// Documents graded, by what they reach ([`REACHES`]).
    graded: BTreeMap<&'static str, usize>,
    /// Graded documents the record says nothing expands in.
    literal: usize,
    /// Each document whose record lacks something, and what.
    wrong: Vec<(String, BTreeSet<String>)>,
}

/// A document MSBuild loads for every hostile name, for every text of the
/// generator's in every hostile spelling, and for every name of
/// [`ATTRIBUTE_NAMED`] on each element that takes its name from an attribute,
/// with the hostile dimensions in it: what the census owes is graded whatever
/// the seed draws.
fn enumerated(texts: &[hostile::Entry<String>]) -> Vec<(String, BTreeSet<Dimension>)> {
    let document = |place: xml::Place, source: &str| match place {
        xml::Place::Attribute => {
            format!(
                "<Project><ItemGroup><Foo Include=\"a.fs\" Link=\"{source}\"/></ItemGroup></Project>"
            )
        }
        xml::Place::Element => {
            format!("<Project><PropertyGroup><Foo>{source}</Foo></PropertyGroup></Project>")
        }
    };
    let mut out = Vec::new();
    for name in ATTRIBUTE_NAMED {
        let name = xml::escape(name, xml::Place::Attribute).expect("a name XML can hold");
        for document in [
            format!("<Project><Target Name=\"{name}\"/></Project>"),
            format!("<Project><UsingTask TaskName=\"{name}\" AssemblyFile=\"a\"/></Project>"),
            format!(
                "<Project><Target Name=\"T\"><Foo><Output TaskParameter=\"a\" \
                 PropertyName=\"{name}\"/></Foo></Target></Project>"
            ),
            format!(
                "<Project><Target Name=\"T\"><Foo><Output TaskParameter=\"a\" \
                 ItemName=\"{name}\"/></Foo></Target></Project>"
            ),
        ] {
            out.push((document, BTreeSet::new()));
        }
    }
    for place in [xml::Place::Attribute, xml::Place::Element] {
        for entry in texts {
            let text = entry.value.replace("Stem", "$(P)");
            if let Ok(source) = xml::escape(&text, place) {
                out.push((document(place, &source), BTreeSet::from([entry.dimension])));
            }
        }
        for entry in xml::alphabet().entries() {
            for text in TEXTS {
                if let Some(spelt) = xml::spell(text, entry.value, place) {
                    out.push((
                        document(place, &spelt.xml),
                        BTreeSet::from([entry.dimension]),
                    ));
                }
            }
        }
    }
    out
}

/// Each construct MSBuild reads, `@` where an attribute may be added to it, and
/// a selection of the attributes that may hold an expansion. An attribute the construct has
/// already is one the added one replaces.
const CONSTRUCTS: &[(&str, &str, &[&str])] = &[
    (
        "ProjectRootElement",
        "<Project@></Project>",
        &["DefaultTargets", "InitialTargets", "TreatAsLocalProperty"],
    ),
    (
        "ProjectPropertyGroupElement",
        "<Project><PropertyGroup@/></Project>",
        &["Label"],
    ),
    (
        "ProjectPropertyElement",
        "<Project><PropertyGroup><Foo@>a</Foo></PropertyGroup></Project>",
        &[],
    ),
    (
        "ProjectItemGroupElement",
        "<Project><ItemGroup@/></Project>",
        &["Label"],
    ),
    (
        "ProjectItemElement",
        "<Project><ItemGroup><Foo Include=\"a\"@/></ItemGroup></Project>",
        &["Include", "Exclude", "Label", "Link", "xmlns"],
    ),
    (
        "ProjectItemElement",
        "<Project><ItemGroup><Foo Update=\"a\"@/></ItemGroup></Project>",
        &["Update"],
    ),
    (
        "ProjectItemElement",
        "<Project><ItemGroup><Foo Remove=\"a\"@/></ItemGroup></Project>",
        &["Remove", "MatchOnMetadata", "MatchOnMetadataOptions"],
    ),
    (
        "ProjectMetadataElement",
        "<Project><ItemGroup><Foo Include=\"a\"><Link@>b</Link></Foo></ItemGroup></Project>",
        &[],
    ),
    (
        "ProjectItemDefinitionGroupElement",
        "<Project><ItemDefinitionGroup@/></Project>",
        &["Label"],
    ),
    (
        "ProjectItemDefinitionElement",
        "<Project><ItemDefinitionGroup><Foo@/></ItemDefinitionGroup></Project>",
        &["Link", "xmlns"],
    ),
    (
        "ProjectMetadataElement",
        "<Project><ItemDefinitionGroup><Foo><Link@>b</Link></Foo></ItemDefinitionGroup></Project>",
        &[],
    ),
    (
        "ProjectImportGroupElement",
        "<Project><ImportGroup@/></Project>",
        &["Label"],
    ),
    (
        "ProjectImportElement",
        "<Project><Import Project=\"a\"@/></Project>",
        &["Project", "Sdk", "Version", "MinimumVersion", "Label"],
    ),
    (
        "ProjectImportElement",
        "<Project><ImportGroup><Import Project=\"a\"@/></ImportGroup></Project>",
        &["Project", "Sdk", "Label"],
    ),
    (
        "ProjectSdkElement",
        "<Project><Sdk Name=\"a\"@/></Project>",
        &["Name", "Version", "MinimumVersion"],
    ),
    (
        "ProjectWhenElement",
        "<Project><Choose><When Condition=\"true\"@/></Choose></Project>",
        &["Condition"],
    ),
    (
        "ProjectTargetElement",
        "<Project><Target Name=\"T\"@/></Project>",
        &[
            "Inputs",
            "Outputs",
            "Returns",
            "DependsOnTargets",
            "BeforeTargets",
            "AfterTargets",
            "KeepDuplicateOutputs",
            "Label",
        ],
    ),
    (
        "ProjectOnErrorElement",
        "<Project><Target Name=\"T\"><OnError ExecuteTargets=\"a\"@/></Target></Project>",
        &["ExecuteTargets", "Label"],
    ),
    (
        "ProjectTaskElement",
        "<Project><Target Name=\"T\"><Foo@/></Target></Project>",
        &[
            "Text",
            "ContinueOnError",
            "MSBuildRuntime",
            "MSBuildArchitecture",
        ],
    ),
    (
        "ProjectOutputElement",
        "<Project><Target Name=\"T\"><Foo><Output TaskParameter=\"a\" PropertyName=\"b\"@/></Foo>\
         </Target></Project>",
        &["TaskParameter", "PropertyName"],
    ),
    (
        "ProjectOutputElement",
        "<Project><Target Name=\"T\"><Foo><Output TaskParameter=\"a\" ItemName=\"b\"@/></Foo>\
         </Target></Project>",
        &["ItemName"],
    ),
    (
        "ProjectItemElement",
        "<Project><Target Name=\"T\"><ItemGroup><Foo Include=\"a\"@/></ItemGroup></Target></Project>",
        &["KeepMetadata", "RemoveMetadata", "KeepDuplicates"],
    ),
    (
        "ProjectUsingTaskElement",
        "<Project><UsingTask TaskName=\"T\" AssemblyFile=\"a\"@/></Project>",
        &[
            "TaskName",
            "AssemblyFile",
            "Runtime",
            "Architecture",
            "TaskFactory",
        ],
    ),
    (
        "ProjectUsingTaskElement",
        "<Project><UsingTask TaskName=\"T\" AssemblyName=\"a\"@/></Project>",
        &["AssemblyName"],
    ),
    (
        "ProjectUsingTaskParameterElement",
        "<Project><UsingTask TaskName=\"T\" AssemblyFile=\"a\" TaskFactory=\"b\">\
         <ParameterGroup><P@/></ParameterGroup></UsingTask></Project>",
        &["ParameterType", "Output", "Required"],
    ),
    (
        "ProjectUsingTaskBodyElement",
        "<Project><UsingTask TaskName=\"T\" AssemblyFile=\"a\" TaskFactory=\"b\">\
         <Task@>c</Task></UsingTask></Project>",
        &["Evaluate"],
    ),
];

/// `construct` before its `@` and after it.
fn marked(construct: &str) -> [&str; 2] {
    let (before, after) = construct
        .split_once('@')
        .expect("each construct marks its element");
    [before, after]
}

/// `construct` with `attribute` added at its `@`, in place of the one it has.
fn with_attribute(construct: &str, attribute: &str, value: &str) -> String {
    let [before, after] = marked(construct);
    let tag = before.rfind('<').expect("in a start tag");
    let has = format!(" {attribute}=\"");
    let before = match before[tag..].find(&has) {
        Some(start) => {
            let start = tag + start;
            let value = start + has.len();
            let end = value + before[value..].find('"').expect("a quoted value") + 1;
            format!("{}{}", &before[..start], &before[end..])
        }
        None => before.to_owned(),
    };
    format!("{before} {attribute}=\"{value}\"{after}")
}

/// `construct` with its element's text replaced by `text`, or `None` where it
/// has none.
fn with_text(construct: &str, text: &str) -> Option<String> {
    let [before, after] = marked(construct);
    let (held, rest) = after.strip_prefix('>')?.split_once('<')?;
    (!held.is_empty()).then(|| format!("{before}>{text}<{rest}"))
}

/// One condition, or one expansion, alone in a document, on each construct, each
/// attribute of it and its text: a record that passes over any one of them lacks
/// it. In a larger document another element's would hide that.
#[test]
fn a_lone_condition_or_expansion_is_recorded() {
    let mut oracle = Oracle::spawn();
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("Demo.proj");
    let mut tally = Tally::default();
    let mut unreached = Vec::new();
    let mut texts = Vec::new();
    for (kind, construct, attributes) in CONSTRUCTS {
        // The condition, then an expansion in each attribute and in the text:
        // the document with it, the document without it, and whether it is an
        // expansion. MSBuild reads no condition on the project itself.
        let conditioned = (*kind != "ProjectRootElement").then(|| {
            let source = with_attribute(construct, "Condition", "true");
            ("Condition", source, marked(construct).concat(), false)
        });
        let attributes = attributes.iter().map(|name| {
            let holding = |value| with_attribute(construct, name, value);
            (*name, holding("$(P)"), holding("a"), true)
        });
        let text = with_text(construct, "$(P)").zip(with_text(construct, "a"));
        if text.is_some() {
            texts.push(*kind);
        }
        let text = text.map(|(source, bare)| ("text", source, bare, true));
        let sites = conditioned.into_iter().chain(attributes).chain(text);
        for (site, source, bare, expands) in sites {
            grade(&mut oracle, &source, &path, &mut tally);
            let Some(held) = oracle.definitions(&source, &path) else {
                unreached.push(format!("{kind} {site}"));
                continue;
            };
            // MSBuild holds what was added, and nothing of the kind without it.
            let bare = oracle
                .definitions(&bare, &path)
                .unwrap_or_else(|| panic!("MSBuild refuses {bare}"));
            if expands {
                assert!(expansion(&held).is_some(), "{source}");
                assert!(expansion(&bare).is_none(), "{source}");
            } else {
                // A `<When>` must have one, which the added one replaces.
                assert!(held.conditioned, "{source}");
                assert!(
                    !bare.conditioned || *kind == "ProjectWhenElement",
                    "{source}"
                );
            }
        }
    }
    assert_eq!(tally.unread, 0, "borzoi reads each document");
    assert_recorded(&tally);
    // Every element whose text MSBuild expands, an item's and an item
    // definition's metadata each.
    assert_eq!(
        texts,
        [
            "ProjectPropertyElement",
            "ProjectMetadataElement",
            "ProjectMetadataElement",
            "ProjectUsingTaskBodyElement",
        ]
    );
    // An inline task's parameters and its body take no condition; MSBuild loads
    // every other.
    assert_eq!(
        unreached,
        [
            "ProjectUsingTaskParameterElement Condition",
            "ProjectUsingTaskBodyElement Condition",
        ]
    );
}

/// Grade every [`enumerated`] document, then `cases` generated ones.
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
    for (source, hostile) in enumerated(&texts) {
        if let Some(outcome) = grade(&mut oracle, &source, &path, &mut tally) {
            census.reached(&hostile, outcome);
        }
    }
    for _ in 0..cases {
        let stray = *rng.pick(&[6, 12, 24, 48]);
        let mut case = Case {
            rng,
            texts: &texts,
            hostile: BTreeSet::new(),
            stray,
        };
        let source = case.project();
        let hostile = case.hostile;
        if let Some(outcome) = grade(&mut oracle, &source, &path, &mut tally) {
            census.reached(&hostile, outcome);
        }
    }
    assert_recorded(&tally);
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         definitions_diff::sweep_fixed_seed",
    );
    tally
}

/// Grade `source`, written at `path`: the outcome, for the census, or `None`
/// where a side refuses the document, so that the record is not graded.
fn grade(
    oracle: &mut Oracle,
    source: &str,
    path: &Path,
    tally: &mut Tally,
) -> Option<&'static str> {
    tally.cases += 1;
    let Some(theirs) = oracle.definitions(source, path) else {
        tally.msbuild_refused += 1;
        return None;
    };
    let Some(ours) = document_definitions(source) else {
        tally.unread += 1;
        return None;
    };
    for (what, reaches) in REACHES {
        if reaches(&theirs) {
            *tally.graded.entry(what).or_default() += 1;
        }
    }
    if ours.expanding.is_empty() {
        tally.literal += 1;
    }
    let missing = missing(&ours, &theirs);
    if missing.is_empty() {
        return Some("commit");
    }
    tally.wrong.push((source.to_owned(), missing));
    Some("wrong")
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
/// everything it is for ([`REACHES`]), and that the record is not merely
/// expanding everywhere.
#[test]
fn sweep_fixed_seed() {
    let mut rng = SplitMix64(0xdef1_4171_0125);
    let tally = sweep(&mut rng, 6_000);
    eprintln!("definitions sweep: {tally:?}");
    for (what, _) in REACHES {
        let graded = tally.graded.get(what).copied().unwrap_or(0);
        assert!(graded >= 5, "{what}: {tally:?}");
    }
    assert!(tally.msbuild_refused <= tally.cases / 2, "{tally:?}");
    assert!(tally.literal >= tally.cases / 10, "{tally:?}");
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
