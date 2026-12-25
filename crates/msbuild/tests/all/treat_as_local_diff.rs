//! Which writes of a caller's global a project makes once a root names it in
//! `TreatAsLocalProperty`, held to MSBuild (#1041, #1045).
//!
//! MSBuild expands the attribute of each project it enters, before anything in
//! it, and lets every write from there to the end of the evaluation through,
//! whatever file makes it. The grid is closed and every point of it is run: the
//! root that has the attribute, how it names the global, what decides whether
//! that root is reached, whether the walk passes content it cannot see before
//! it, and which of four places write the global. Every value the walk commits
//! must be MSBuild's. Where the walk entered every file, a global that MSBuild
//! let a document write must be among
//! [`ParsedProject::locally_overridable_properties`], or an entry there must say
//! that it was not read.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;

use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::{ParsedProject, ProjectFile, PropertyRead};

use crate::common::{self, Oracle, parse_fsproj_with_imports};

/// The global, and every name read back.
const GLOBAL: &str = "G";
const READ: [&str; 2] = ["G", "Copy"];
const VALUES: [&str; 2] = ["x", "y"];

/// The root that has the attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Root {
    Entry,
    /// `G.props`, which the entry project imports.
    Import,
    /// `G.props`, which a file that the entry project imports does.
    Nested,
}
const ROOTS: [Root; 3] = [Root::Entry, Root::Import, Root::Nested];

/// The attribute, and whether MSBuild finds `G` in it however the rest of the
/// point is drawn (`None` where that depends on it).
const ATTRIBUTES: [(&str, Option<bool>); 11] = [
    ("G", Some(true)),
    (" Other ;\n g ", Some(true)),
    // A global, and a property of a file of the name `G`.
    ("$(Early)", Some(true)),
    ("$(MSBuildThisFileName)", Some(true)),
    ("$(Undefined)G", Some(true)),
    ("Other;$(List)", Some(true)),
    ("$(Undefined)", Some(false)),
    ("Other", Some(false)),
    ("", Some(false)),
    // One the entry project gives a value, and content before may give another.
    ("$(Late)", None),
    // One whose value the walk doubts.
    ("$(Doubted)", None),
];

/// A gate the walk cannot decide, which MSBuild takes where `G` is `x`.
const UNDECIDABLE: &str = "'$(G)É' == 'Xé'";

/// What decides whether the root is reached.
const GATES: [&str; 4] = ["true", "false", UNDECIDABLE, "'$(Gate)' == 'yes'"];

/// Where the global is written.
const WRITES: [&str; 4] = ["before", "inside", "after", "beside"];

#[derive(Clone, Copy, Debug)]
struct Case {
    root: Root,
    attribute: (&'static str, Option<bool>),
    gate: &'static str,
    hidden: bool,
    /// A bit for each of [`WRITES`].
    writes: usize,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for root in ROOTS {
        for attribute in ATTRIBUTES {
            for gate in GATES {
                for hidden in [false, true] {
                    // The entry project is reached whatever its imports' gates.
                    if root == Root::Entry && gate != "true" {
                        continue;
                    }
                    cases.extend((0..1 << WRITES.len()).map(|writes| Case {
                        root,
                        attribute,
                        gate,
                        hidden,
                        writes,
                    }));
                }
            }
        }
    }
    cases
}

impl Case {
    fn write(&self, at: &str) -> String {
        let bit = WRITES.iter().position(|write| *write == at);
        match self.writes >> bit.expect("one of the places") & 1 {
            1 => format!("<PropertyGroup><G>{at}</G></PropertyGroup>"),
            _ => String::new(),
        }
    }

    /// Each file's name and text, the entry project's first.
    fn files(&self) -> [(&'static str, String); 5] {
        let attribute = |root: Root| match self.root == root {
            true => format!(" TreatAsLocalProperty=\"{}\"", self.attribute.0),
            false => String::new(),
        };
        let hidden = match self.hidden {
            true => format!("<Import Project=\"hidden.props\" Condition=\"{UNDECIDABLE}\" />"),
            false => String::new(),
        };
        let import = match self.root {
            Root::Nested => "nested.props",
            Root::Entry | Root::Import => "G.props",
        };
        let entry = format!(
            "<Project{}><PropertyGroup><Late>G</Late><Gate>no</Gate><Doubted>Other</Doubted>\
             <Doubted Condition=\"{UNDECIDABLE}\">G</Doubted></PropertyGroup>\n{}{hidden}\n\
             <Import Project=\"{import}\" Condition=\"{}\" />\n{}<Import Project=\"beside.props\" />\
             <PropertyGroup><Copy>$(G)</Copy></PropertyGroup></Project>",
            attribute(Root::Entry),
            self.write("before"),
            self.gate,
            self.write("after"),
        );
        let inside = |root: Root| {
            format!(
                "<Project{}>{}</Project>",
                attribute(root),
                self.write("inside")
            )
        };
        [
            ("G.fsproj", entry),
            (
                "G.props",
                inside(if self.root == Root::Nested {
                    Root::Nested
                } else {
                    Root::Import
                }),
            ),
            (
                "nested.props",
                "<Project><Import Project=\"G.props\" /></Project>".to_string(),
            ),
            (
                "beside.props",
                format!("<Project>{}</Project>", self.write("beside")),
            ),
            (
                "hidden.props",
                "<Project><PropertyGroup><Gate>yes</Gate><Late>Other</Late></PropertyGroup>\
                 </Project>"
                    .to_string(),
            ),
        ]
    }
}

/// What the walk commits for `name`, if anything.
fn committed(parsed: &ParsedProject, name: &str) -> Option<Option<String>> {
    match parsed.property(name) {
        PropertyRead::Value(value) => Some(Some(value)),
        PropertyRead::Unset => Some(None),
        PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => None,
    }
}

/// How many points of the grid came out each way.
#[derive(Clone, Copy, Debug, Default)]
struct Count {
    points: usize,
    /// MSBuild let a document write the global, and the walk commits the value.
    written: usize,
    /// It did not, and the walk commits the caller's.
    kept: usize,
    declined: usize,
}

fn grade(oracle: &mut Oracle, cases: &[Case]) -> (BTreeMap<String, Count>, Vec<String>) {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let path = dir.join("G.fsproj");
    let mut counts: BTreeMap<String, Count> = BTreeMap::new();
    let mut wrong = Vec::new();
    for case in cases {
        for (name, text) in case.files() {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let project = ProjectFile::read(&path, &Observer::new()).expect("the project reads back");
        for value in VALUES {
            let globals = [(GLOBAL, value), ("Early", GLOBAL), ("List", "A;G")];
            let theirs = oracle
                .try_evaluated(
                    &path,
                    &globals.map(|(name, value)| (name, OsString::from(value))),
                    &READ,
                    &[],
                    &[],
                )
                .unwrap_or_else(|| panic!("MSBuild rejects {case:?}"));
            let ours = parse_fsproj_with_imports(
                &project,
                &HashMap::from(globals.map(|(name, value)| (name.into(), value.into()))),
                &common::oracle_environment(),
                None,
                None,
            )
            .expect("well-formed");
            let real = |name: &str| theirs["properties"][name].as_str().map(str::to_owned);
            for name in READ {
                let committed = committed(&ours, name);
                if committed.as_ref().is_some_and(|ours| *ours != real(name)) {
                    wrong.push(format!(
                        "{case:?} under G={value}: we commit {name}={committed:?}, MSBuild has {:?}",
                        real(name)
                    ));
                }
            }
            let is_written = real(GLOBAL).as_deref() != Some(value);
            let read = &ours.locally_overridable_properties;
            // A file the walk did not enter may name more.
            let saw_all = ours.hidden_content.is_none();
            if is_written
                && saw_all
                && !read.contains("g")
                && !read.iter().any(|name| name.contains("$("))
            {
                wrong.push(format!(
                    "{case:?} under G={value}: MSBuild let G be written, and we say only \
                     {read:?} may be"
                ));
            }
            if case.attribute.1 == Some(false) || case.writes == 0 {
                assert!(!is_written, "{case:?} under G={value} names no global");
            }
            let count = counts
                .entry(format!("{:?} {:?}", case.root, case.attribute.0))
                .or_default();
            count.points += 1;
            match (committed(&ours, GLOBAL), is_written) {
                (None, _) => count.declined += 1,
                (Some(_), true) => count.written += 1,
                (Some(_), false) => count.kept += 1,
            }
        }
    }
    (counts, wrong)
}

#[test]
fn a_global_is_written_where_msbuild_writes_it() {
    const WORKERS: usize = 4;
    let cases = cases();
    let results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = cases
            .chunks(cases.len().div_ceil(WORKERS))
            .map(|cases| scope.spawn(move || grade(&mut Oracle::spawn(), cases)))
            .collect();
        workers
            .into_iter()
            .map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let mut counts: BTreeMap<String, Count> = BTreeMap::new();
    let mut wrong = Vec::new();
    for (some, more) in results {
        for (key, count) in some {
            let all = counts.entry(key).or_default();
            all.points += count.points;
            all.written += count.written;
            all.kept += count.kept;
            all.declined += count.declined;
        }
        wrong.extend(more);
    }
    for (key, count) in &counts {
        eprintln!("{key}: {count:?}");
    }
    wrong.sort_by_key(|why| why.len());
    let shown = wrong.iter().take(12).cloned().collect::<Vec<_>>();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        shown.join("\n")
    );
    // Each root and each attribute that names the global has the walk commit to a
    // write, and each point that does not has it keep the caller's value.
    for root in ROOTS {
        for (attribute, names) in ATTRIBUTES {
            let count = counts[&format!("{root:?} {attribute:?}")];
            assert!(count.kept > 0, "{root:?} {attribute:?}: {count:?}");
            if names == Some(true) {
                assert!(count.written > 0, "{root:?} {attribute:?}: {count:?}");
            }
        }
    }
}
