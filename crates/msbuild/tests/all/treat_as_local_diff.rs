//! Which writes of a caller's global a project makes once a root names it in
//! `TreatAsLocalProperty`, held to MSBuild (#1041, #1045).
//!
//! MSBuild expands the attribute of each project it enters, before anything in
//! it, and lets every write from there to the end of the evaluation through,
//! whatever file makes it. The grid is closed and every point of it is run: the
//! root that has the attribute, how it names the global, what decides whether
//! that root is reached, whether the walk passes content it cannot see before
//! it, and which of four places write the global; and which global that is, since
//! the walk answers from some of them beside giving their value ([`GLOBALS`]).
//! Everything the walk commits must be MSBuild's. Where the walk entered every file, a global that MSBuild
//! let a document write must be among
//! [`ParsedProject::locally_overridable_properties`], or an entry there must say
//! that it was not read.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;

use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::{
    HidingConstruct, ParsedProject, ProjectFile, PropertyRead, StructuralCompileItemUncertainty,
};
use borzoi_verdict::Verdict;

use crate::common::{self, Oracle, parse_fsproj_with_imports};

/// Each global, with the two values it is given: one that nothing reads, the
/// define list, and the switch by which a `<PackageVersion>` gives a
/// `<PackageReference>` its version.
const GLOBALS: [(&str, [&str; 2]); 3] = [
    ("G", ["x", "y"]),
    ("DefineConstants", ["x", "y"]),
    ("ManagePackageVersionsCentrally", ["true", "x"]),
];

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

const UNREAD: &str = "$([System.Text.RegularExpressions.Regex]::Replace('*', 'q', ''))";

/// The attribute, `*` standing for the global's name and `_` for that in lower
/// case, and whether MSBuild finds the name in it however the rest of the point is
/// drawn (`None` where that depends on it).
const ATTRIBUTES: [(&str, Option<bool>); 13] = [
    ("*", Some(true)),
    (" Other ;\n _ ", Some(true)),
    // Another global, and a property of a file of the global's name.
    ("$(Early)", Some(true)),
    ("$(MSBuildThisFileName)", Some(true)),
    ("$(Undefined)*", Some(true)),
    ("Other;$(List)", Some(true)),
    ("$(Undefined)", Some(false)),
    ("Other", Some(false)),
    ("", Some(false)),
    // One the entry project gives a value, and content before may give another.
    ("$(Late)", None),
    // One the walk has no model of.
    (UNREAD, Some(true)),
    // One whose value the walk doubts.
    ("$(Doubted)", None),
    ("*;$(Doubted)", Some(true)),
];

/// A gate the walk cannot decide, which MSBuild takes where the global `Take` is
/// `x`, as it is beside the first value of [`GLOBALS`].
const UNDECIDABLE: &str = "'$(Take)É' == 'Xé'";
const TAKES: [&str; 2] = ["x", "y"];

/// What decides whether the root is reached: the condition of the import, or its
/// path, which the walk doubts and which MSBuild has name `beside.props` where the
/// walk's names the root's file; or a first import of it that the walk cannot
/// decide, after which `Late` changes and a second takes it.
const GATES: [&str; 6] = [
    "true",
    "false",
    UNDECIDABLE,
    "'$(Gate)' == 'yes'",
    BY_PATH,
    TWICE,
];
const BY_PATH: &str = "'path' == 'path'";
const TWICE: &str = "'twice' == 'twice'";

/// Where the global is written.
const WRITES: [&str; 4] = ["before", "inside", "after", "beside"];

#[derive(Clone, Copy, Debug)]
struct Case {
    global: (&'static str, [&'static str; 2]),
    root: Root,
    attribute: (&'static str, Option<bool>),
    gate: &'static str,
    hidden: bool,
    /// A bit for each of [`WRITES`].
    writes: usize,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (global, root) in GLOBALS
        .into_iter()
        .flat_map(|global| ROOTS.map(|root| (global, root)))
    {
        for attribute in ATTRIBUTES {
            for gate in GATES {
                for hidden in [false, true] {
                    // The entry project is reached whatever its imports' gates.
                    if root == Root::Entry && gate != "true" {
                        continue;
                    }
                    cases.extend((0..1 << WRITES.len()).map(|writes| Case {
                        global,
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
            1 => format!(
                "<PropertyGroup><{0}>{at}</{0}></PropertyGroup>",
                self.global.0
            ),
            _ => String::new(),
        }
    }

    /// The entry project, whose name is the global's.
    fn entry(&self) -> String {
        format!("{}.fsproj", self.global.0)
    }

    /// Each file's name and text.
    fn files(&self) -> [(String, String); 5] {
        let name = self.global.0;
        let attribute = |root: Root| match self.root == root {
            true => {
                let text = self.attribute.0.replace('*', name);
                let text = text.replace('_', &name.to_ascii_lowercase());
                format!(" TreatAsLocalProperty=\"{text}\"")
            }
            false => String::new(),
        };
        let hidden = match self.hidden {
            true => format!("<Import Project=\"hidden.props\" Condition=\"{UNDECIDABLE}\" />"),
            false => String::new(),
        };
        let own = format!("{name}.props");
        let file = match self.root {
            Root::Nested => "nested",
            Root::Entry | Root::Import => name,
        };
        let import = match self.gate {
            BY_PATH => "$(File).props".to_string(),
            _ => format!("{file}.props"),
        };
        let first = match self.gate {
            TWICE => format!(
                "<Import Project=\"{import}\" Condition=\"{UNDECIDABLE}\" />\
                 <PropertyGroup><Late>Other</Late></PropertyGroup>"
            ),
            _ => String::new(),
        };
        // Only where the point reads them, so that each doubt is seen alone.
        let doubt = |is_read: bool, property: &str, known: &str, other: &str| match is_read {
            true => format!(
                "<{property}>{known}</{property}>\
                 <{property} Condition=\"{UNDECIDABLE}\">{other}</{property}>"
            ),
            false => String::new(),
        };
        let doubted = doubt(
            self.attribute.0.contains("Doubted"),
            "Doubted",
            "Other",
            name,
        ) + &doubt(self.gate == BY_PATH, "File", file, "beside");
        let entry = format!(
            "<Project{}><PropertyGroup><Late>{name}</Late><Gate>no</Gate>{doubted}</PropertyGroup>\n{}{hidden}{first}\n\
             <Import Project=\"{import}\" Condition=\"{}\" />\n{}<Import Project=\"beside.props\" />\
             <PropertyGroup><Copy>$({name})</Copy>\
             <CentralPackageVersionsFileImported>true</CentralPackageVersionsFileImported>\
             </PropertyGroup><ItemGroup><PackageVersion Include=\"P\" Version=\"1.0\" />\
             <PackageReference Include=\"P\" /></ItemGroup></Project>",
            attribute(Root::Entry),
            self.write("before"),
            self.gate,
            self.write("after"),
        );
        let root = match self.root {
            Root::Nested => Root::Nested,
            Root::Entry | Root::Import => Root::Import,
        };
        let inside = format!(
            "<Project{}>{}</Project>",
            attribute(root),
            self.write("inside")
        );
        [
            (self.entry(), entry),
            (own.clone(), inside),
            (
                "nested.props".to_string(),
                format!("<Project><Import Project=\"{own}\" /></Project>"),
            ),
            (
                "beside.props".to_string(),
                format!("<Project>{}</Project>", self.write("beside")),
            ),
            (
                "hidden.props".to_string(),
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

/// Grade `cases` on `oracle`, whose environment holds `env` besides
/// [`common::oracle_environment`].
fn grade(
    oracle: &mut Oracle,
    cases: &[Case],
    env: &[(String, String)],
) -> (BTreeMap<String, Count>, Vec<String>) {
    let mut environment = common::oracle_environment();
    environment.extend(env.iter().cloned());
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let mut counts: BTreeMap<String, Count> = BTreeMap::new();
    let mut wrong = Vec::new();
    for case in cases {
        for (name, text) in case.files() {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let (global, values) = case.global;
        let path = dir.join(case.entry());
        let project = ProjectFile::read(&path, &Observer::new()).expect("the project reads back");
        for (value, take) in values.into_iter().zip(TAKES) {
            let list = format!("A;{global}");
            let globals = [
                (global, value),
                ("Take", take),
                ("Early", global),
                ("List", &list),
            ];
            let theirs = oracle
                .try_evaluated(
                    &path,
                    &globals.map(|(name, value)| (name, OsString::from(value))),
                    &[global, "Copy", "ManagePackageVersionsCentrally"],
                    &[],
                    &[],
                )
                .unwrap_or_else(|| panic!("MSBuild rejects {case:?}"));
            let ours = parse_fsproj_with_imports(
                &project,
                &HashMap::from(globals.map(|(name, value)| (name.into(), value.into()))),
                &environment,
                None,
                None,
            )
            .expect("well-formed");
            let real = |name: &str| theirs["properties"][name].as_str().map(str::to_owned);
            for name in [global, "Copy"] {
                let committed = committed(&ours, name);
                if committed.as_ref().is_some_and(|ours| *ours != real(name)) {
                    wrong.push(format!(
                        "{case:?} under {value}: we commit {name}={committed:?}, MSBuild has {:?}",
                        real(name)
                    ));
                }
            }
            // What the walk makes of the global's value.
            if global == "DefineConstants"
                && let Verdict::Certain(list) = ours.define_constants()
                && Some(list.join(";")) != real(global)
            {
                wrong.push(format!(
                    "{case:?} under {value}: we commit the list {list:?}, MSBuild has {:?}",
                    real(global)
                ));
            }
            let managed = real("ManagePackageVersionsCentrally").as_deref() == Some("true");
            let version = ours
                .package_references
                .iter()
                .find_map(|p| p.version.as_ref());
            if !ours.package_references_uncertain && version.is_some() != managed {
                wrong.push(format!(
                    "{case:?} under {value}: we commit the version {version:?}, MSBuild has \
                     central versions: {managed}"
                ));
            }
            let is_written = real(global).as_deref() != Some(value);
            let read = &ours.locally_overridable_properties;
            // A file the walk did not enter may name more: one that it did not is
            // hidden, and leaves nothing here.
            let hidden = ours.hidden_content.as_ref().is_some_and(|hidden| {
                !matches!(
                    hidden.construct,
                    HidingConstruct::Skipped(
                        StructuralCompileItemUncertainty::GlobalOptOutUndecided { .. }
                    )
                )
            });
            let saw_all = case.root == Root::Entry || !hidden || !read.is_empty();
            if is_written
                && saw_all
                && !read.contains(&global.to_ascii_lowercase())
                && !read.iter().any(|name| name.contains("$("))
            {
                wrong.push(format!(
                    "{case:?} under {value}: MSBuild let it be written, and we say only \
                     {read:?} may be"
                ));
            }
            if case.attribute.1 == Some(false) || case.writes == 0 {
                assert!(!is_written, "{case:?} under {value} names no global");
            }
            let count = counts
                .entry(format!("{:?} {:?}", case.root, case.attribute.0))
                .or_default();
            count.points += 1;
            match (committed(&ours, global), is_written) {
                (None, _) => count.declined += 1,
                (Some(_), true) => count.written += 1,
                (Some(_), false) => count.kept += 1,
            }
        }
    }
    (counts, wrong)
}

/// Where this variable is in its environment, with a value or none, MSBuild takes
/// no name out of the attribute.
#[test]
fn the_switch_that_ignores_the_attribute_is_read_as_msbuild_reads_it() {
    const SWITCH: &str = "MSBUILDIGNORETREATASLOCALPROPERTY";
    let mut cases = cases();
    cases.retain(|case| {
        ["*", "$(Early)"].contains(&case.attribute.0) && case.gate == "true" && !case.hidden
    });
    let written = std::thread::scope(|scope| {
        let settings = [
            (SWITCH.to_string(), "1"),
            (SWITCH.to_string(), "0"),
            (SWITCH.to_string(), ""),
            (SWITCH.to_ascii_lowercase(), "1"),
        ];
        let workers = settings.map(|(name, value)| {
            let cases = &cases;
            scope.spawn(move || {
                let startup = tempfile::TempDir::new().unwrap();
                let env = [(name.clone(), value.to_string())];
                let mut oracle = Oracle::spawn_in_dir_with_env(startup.path(), &env);
                let (counts, wrong) = grade(&mut oracle, cases, &env);
                assert!(wrong.is_empty(), "{name}={value}: {}", wrong.join("\n"));
                counts.values().map(|count| count.written).sum::<usize>() > 0
            })
        });
        workers.map(|worker| {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    });
    // A name is compared as the host compares it, which is by case on Unix.
    assert_eq!(written, [false, false, false, cfg!(unix)]);
}

#[test]
fn a_global_is_written_where_msbuild_writes_it() {
    const WORKERS: usize = 4;
    let cases = cases();
    let results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = cases
            .chunks(cases.len().div_ceil(WORKERS))
            .map(|cases| scope.spawn(move || grade(&mut Oracle::spawn(), cases, &[])))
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
            // The entry project's attribute is always reached.
            if root == Root::Entry && attribute == UNREAD {
                assert_eq!(count.declined, count.points, "{count:?}");
                continue;
            }
            assert!(count.kept > 0, "{root:?} {attribute:?}: {count:?}");
            // The walk declines the whole of one it cannot expand.
            if names == Some(true) && attribute != UNREAD && !attribute.contains("Doubted") {
                assert!(count.written > 0, "{root:?} {attribute:?}: {count:?}");
            }
        }
    }
}
