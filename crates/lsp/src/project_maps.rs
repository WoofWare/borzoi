//! Which projects under the client's folders compile a file, and which reach a
//! project through their references.
//!
//! A project's evaluation says what that project compiles and references. This
//! turns that round for every F# project at once ([`ProjectMaps::build`]), so
//! that one can ask who else has a stake in a file. `docs/cross-project-references-plan.md`
//! says what for.
//!
//! An answer holds for every framework that a project targets, not only for the
//! one that the server shows it as. Where we can't be sure, the project is in
//! [`Related::unsure`], with the reason: a project in neither list has been
//! ruled out.
//!
//! What isn't covered: projects outside the folders, or in one that
//! [`find_projects`] skips; files, references and frameworks that a target adds
//! during the build; and a build with any properties but the server's own, such
//! as another configuration, or what a reference passes on in its
//! `AdditionalProperties`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use borzoi_msbuild::ForeignDefinitions;
use borzoi_verdict::Verdict;

use crate::inbox::{Superseded, Watch};
use crate::observed::Unobserved;
use crate::paths::{PathKey, lexically_normalize, path_dedup_key};
use crate::project_graph::{ProjectKind, classify};
use crate::workspace::Workspace;

/// The files that a project compiles and the projects that it references, over
/// the builds of every framework it targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EveryBuild {
    /// `Unknown` where some build may compile a file that we didn't find.
    pub files: Verdict<Vec<PathBuf>, NotSure>,
    /// `Unknown` where some build may have a reference that we didn't find.
    pub references: Verdict<Vec<PathBuf>, NotSure>,
    pub(crate) facts: BuildFacts,
}

/// What else `crate::other_projects` asks of a project's builds. Each set is of
/// files outside the SDK, packages' among them, whatever the conditions in them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct BuildFacts {
    /// The files with a target that may change what's compiled.
    pub(crate) change_files: BTreeSet<PathBuf>,
    /// The files with an `<AssemblyAttribute>`, which a build turns into source.
    pub(crate) attributes: BTreeSet<PathBuf>,
    /// The files that may bring in a DLL by another way than a project reference or
    /// a package, as a `<Reference>` does ([`BuildFacts::may_reference`]).
    pub(crate) other_references: BTreeSet<PathBuf>,
    /// The names of the DLLs that the builds write, or `None` if we don't know.
    pub(crate) outputs: Option<BTreeSet<String>>,
}

impl BuildFacts {
    pub(crate) fn of(definitions: &ForeignDefinitions, output: Option<String>) -> BuildFacts {
        let compiled = ["Compile", "CompileBefore", "CompileAfter"];
        BuildFacts {
            change_files: compiled
                .into_iter()
                .flat_map(|item| definitions.files_that_change_item_at_build_time(item))
                .map(Path::to_owned)
                .collect(),
            attributes: definitions
                .files_with_item("AssemblyAttribute")
                .map(Path::to_owned)
                .collect(),
            other_references: BuildFacts::may_reference(definitions),
            outputs: output.map(|name| BTreeSet::from([name])),
        }
    }

    /// The files with an item that isn't an [`ORDINARY_ITEMS`] one, with a target
    /// that changes items, or with a property that can name a DLL. The SDK has many
    /// items that it makes the compiler's references from, so this lists those that
    /// it doesn't.
    fn may_reference(definitions: &ForeignDefinitions) -> BTreeSet<PathBuf> {
        let items = definitions.items.iter().filter(|(item, _)| {
            let item = item.trim();
            !ORDINARY_ITEMS.contains(&item)
        });
        let properties = REFERENCING_PROPERTIES
            .iter()
            .filter_map(|property| definitions.properties.get_key_value(*property));
        items
            .chain(&definitions.build_time_items)
            .chain(properties)
            .flat_map(|(_, files)| files.iter().cloned())
            .collect()
    }

    fn and(mut self, other: BuildFacts) -> BuildFacts {
        self.change_files.extend(other.change_files);
        self.attributes.extend(other.attributes);
        self.other_references.extend(other.other_references);
        self.outputs = self.outputs.zip(other.outputs).map(|(mut names, others)| {
            names.extend(others);
            names
        });
        self
    }
}

/// The items, in lower case, that are common in a project's own files and that a
/// build makes no reference of, or whose references we know otherwise: of projects,
/// of packages and of frameworks.
const ORDINARY_ITEMS: [&str; 26] = [
    "additionalfiles",
    "analyzer",
    "assemblyattribute",
    "assemblymetadata",
    "compile",
    "compileafter",
    "compilebefore",
    "content",
    "dotnetclitoolreference",
    "editorconfigfiles",
    "embeddedresource",
    "folder",
    "frameworkreference",
    "globalpackagereference",
    "internalsvisibleto",
    "none",
    "packagedownload",
    "packagereference",
    "packageversion",
    "projectreference",
    "runtimehostconfigurationoption",
    // NuGet writes this one into each project's `obj`.
    "sourceroot",
    "trimmerrootassembly",
    "trimmerrootdescriptor",
    "using",
    "watch",
];

/// The properties, in lower case, that can give the compiler a DLL by themselves.
const REFERENCING_PROPERTIES: [&str; 3] = [
    "additionalexplicitassemblyreferences",
    "fscotherflags",
    "otherflags",
];

/// We can't be sure of what a project compiles or references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotSure;

impl EveryBuild {
    /// A project of which we know nothing.
    pub(crate) fn unknown() -> EveryBuild {
        EveryBuild {
            files: Verdict::Unknown(NotSure),
            references: Verdict::Unknown(NotSure),
            facts: BuildFacts::default(),
        }
    }

    /// No build at all.
    pub(crate) fn nothing() -> EveryBuild {
        EveryBuild {
            files: Verdict::Certain(Vec::new()),
            references: Verdict::Certain(Vec::new()),
            facts: BuildFacts {
                outputs: Some(BTreeSet::new()),
                ..BuildFacts::default()
            },
        }
    }

    /// What the two together hold.
    pub(crate) fn and(self, other: EveryBuild) -> EveryBuild {
        let join = |a, b| match (a, b) {
            (Verdict::Certain(mut a), Verdict::Certain(b)) => {
                Vec::extend(&mut a, b);
                Verdict::Certain(a)
            }
            _ => Verdict::Unknown(NotSure),
        };
        EveryBuild {
            files: join(self.files, other.files),
            references: join(self.references, other.references),
            facts: self.facts.and(other.facts),
        }
    }
}

/// Every project file under some folders.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FoundProjects {
    /// The F# projects, each path once, in order. A project has two paths if the
    /// client opens a folder twice, one time through a link.
    pub fsharp: Vec<PathBuf>,
    /// The folders that couldn't be read, which may hold more.
    pub unread: Vec<PathBuf>,
    /// Every source file in the folders, of any project or of none: F#, its
    /// scripts, C#, Visual Basic and Razor.
    pub sources: Vec<PathBuf>,
}

/// The projects with some relation to a file or a project. Any other project
/// that was found is certain not to have it.
#[derive(Debug, PartialEq, Eq)]
pub struct Related<'a> {
    /// The projects that have it.
    pub certain: Vec<&'a Path>,
    /// The projects that may have it, each with the project that we aren't sure
    /// of: itself, or one that it reaches.
    pub unsure: Vec<(&'a Path, &'a Path)>,
}

/// Which projects compile each file, and which reach each project.
#[derive(Debug)]
pub struct ProjectMaps {
    found: FoundProjects,
    /// Every project found and every project that one of those reaches, by its
    /// path as it's spelled ([`spelled`]). A project that's reached through a link
    /// is another one here: MSBuild looks for what it names from where the link is.
    projects: BTreeMap<PathKey, Known>,
    /// The projects in [`Self::projects`] that compile each file, by where the
    /// file really is.
    compiled_by: HashMap<PathKey, HashSet<PathKey>>,
    /// The projects in [`Self::projects`] that reference each one themselves.
    referenced_by: HashMap<PathKey, Vec<PathKey>>,
}

/// One project of the maps.
#[derive(Debug)]
pub(crate) struct Known {
    pub(crate) path: PathBuf,
    /// Where it really is.
    real: PathKey,
    /// Whether it's one of [`FoundProjects::fsharp`].
    found: bool,
    /// What it compiles, or `None` if we can't be sure.
    pub(crate) files: Option<Vec<PathBuf>>,
    sure_of_references: bool,
    pub(crate) facts: BuildFacts,
}

impl ProjectMaps {
    /// Evaluate every F# project under `folders`, and every project that one of
    /// them reaches. Stop once `watch` sees that the answer isn't wanted.
    pub fn build(
        workspace: &mut Workspace,
        folders: &[PathBuf],
        watch: &Watch,
    ) -> Result<ProjectMaps, Superseded> {
        let found = find_projects(folders, watch)?;
        let mut names = RealNames::default();
        let mut projects = BTreeMap::new();
        let mut compiled_by: HashMap<PathKey, HashSet<PathKey>> = HashMap::new();
        let mut referenced_by: HashMap<PathKey, Vec<PathKey>> = HashMap::new();
        let mut queue: VecDeque<(PathBuf, bool)> =
            found.fsharp.iter().map(|p| (p.clone(), true)).collect();
        while let Some((path, is_found)) = queue.pop_front() {
            watch.check()?;
            let key = spelled(&path);
            if projects.contains_key(&key) {
                continue;
            }
            // We don't read a C# project's references.
            let every = if classify(&path) == ProjectKind::FSharp {
                workspace.every_build(&path)
            } else {
                EveryBuild::unknown()
            };
            let files = match every.files {
                Verdict::Certain(files) => Some(files),
                Verdict::Unknown(NotSure) => None,
            };
            for file in files.iter().flatten() {
                let compilers = compiled_by.entry(names.key(file)).or_default();
                compilers.insert(key.clone());
            }
            projects.insert(
                key.clone(),
                Known {
                    real: names.key(&path),
                    path,
                    found: is_found,
                    files,
                    sure_of_references: matches!(every.references, Verdict::Certain(_)),
                    facts: every.facts,
                },
            );
            if let Verdict::Certain(references) = every.references {
                for target in references {
                    let referrers = referenced_by.entry(spelled(&target)).or_default();
                    referrers.push(key.clone());
                    queue.push_back((target, false));
                }
            }
        }
        Ok(ProjectMaps {
            found,
            projects,
            compiled_by,
            referenced_by,
        })
    }

    /// The projects that the maps are about.
    pub fn found(&self) -> &FoundProjects {
        &self.found
    }

    /// The projects that compile `file`.
    pub fn compile(&self, file: &Path) -> Related<'_> {
        let key = RealNames::default().key(file);
        let compilers = self.compiled_by.get(&key);
        let mut related = Related {
            certain: Vec::new(),
            unsure: Vec::new(),
        };
        for (key, project) in self.projects.iter().filter(|(_, project)| project.found) {
            if compilers.is_some_and(|compilers| compilers.contains(key)) {
                related.certain.push(&project.path);
            } else if project.files.is_none() {
                related.unsure.push((&project.path, &project.path));
            }
        }
        related
    }

    /// The projects that reference `project`, or reference one that does, and
    /// so on. `project` itself isn't listed, even if its references lead back to it.
    pub fn reach(&self, project: &Path) -> Related<'_> {
        let target = RealNames::default().key(project);
        let is_target = |project: &Known| project.real == target;
        let reach = self.lead_to(is_target);
        let may_reach = self.lead_to(|project| !project.sure_of_references);
        let mut related = Related {
            certain: Vec::new(),
            unsure: Vec::new(),
        };
        for (key, from) in &self.projects {
            if !from.found || is_target(from) {
                continue;
            }
            if reach.contains_key(key) {
                related.certain.push(&from.path);
            } else if let Some(why) = may_reach.get(key) {
                related.unsure.push((&from.path, why));
            }
        }
        related
    }

    /// The projects that the maps are about, other than `project` itself.
    pub(crate) fn others(&self, project: Option<&Path>) -> impl Iterator<Item = &Known> {
        let own = project.map(|project| RealNames::default().key(project));
        let projects = self.projects.values();
        projects.filter(move |other| other.found && Some(&other.real) != own.as_ref())
    }

    /// The projects that may have to do with `project` or with a copy of `file`,
    /// by path: each that is `project`, may compile `file`, may have a reference
    /// that we don't know of, or `is_doubtful`, and each that leads to one of
    /// those, with the path of that one.
    pub(crate) fn involved(
        &self,
        project: Option<&Path>,
        file: &Path,
        mut is_doubtful: impl FnMut(&Known) -> bool,
    ) -> HashMap<&Path, &Path> {
        let mut names = RealNames::default();
        let own = project.map(|project| names.key(project));
        let compilers = self.compiled_by.get(&names.key(file));
        let ends: HashSet<&Path> = self
            .projects
            .iter()
            .filter(|(key, project)| {
                Some(&project.real) == own.as_ref()
                    || project.files.is_none()
                    || !project.sure_of_references
                    || compilers.is_some_and(|compilers| compilers.contains(key))
                    || is_doubtful(project)
            })
            .map(|(_, project)| project.path.as_path())
            .collect();
        self.lead_to(|project| ends.contains(project.path.as_path()))
            .into_iter()
            .map(|(key, end)| (self.projects[key].path.as_path(), end))
            .collect()
    }

    /// The projects that `project` is, and that compile `file`.
    pub(crate) fn declaring(&self, project: Option<&Path>, file: &Path) -> Vec<&Known> {
        let mut names = RealNames::default();
        let own = project.map(|project| names.key(project));
        let file = names.key(file);
        let compilers = self.compiled_by.get(&file);
        self.projects
            .iter()
            .filter(|(key, project)| {
                Some(&project.real) == own.as_ref() || compilers.is_some_and(|c| c.contains(key))
            })
            .map(|(_, project)| project)
            .collect()
    }

    /// The projects that are, or whose references lead to, one that `is_end` holds
    /// of, each with the path of such a one that's as near as any.
    fn lead_to(&self, is_end: impl Fn(&Known) -> bool) -> HashMap<&PathKey, &Path> {
        let mut queue: VecDeque<(&PathKey, &Path)> = self
            .projects
            .iter()
            .filter(|(_, project)| is_end(project))
            .map(|(key, project)| (key, project.path.as_path()))
            .collect();
        let mut leading = HashMap::new();
        while let Some((key, end)) = queue.pop_front() {
            if leading.contains_key(key) {
                continue;
            }
            leading.insert(key, end);
            let referrers = self.referenced_by.get(key).into_iter().flatten();
            queue.extend(referrers.map(|referrer| (referrer, end)));
        }
        leading
    }
}

/// The key of a project by its path as it's spelled, whatever links are in it.
fn spelled(project: &Path) -> PathKey {
    path_dedup_key(&lexically_normalize(project))
}

/// Names files by where they really are, so that a file has one name however a
/// project spells it.
#[derive(Default)]
pub(crate) struct RealNames {
    folders: HashMap<PathBuf, PathBuf>,
}

impl RealNames {
    /// The key of the file at `path`, whether or not there's one.
    pub(crate) fn key(&mut self, path: &Path) -> PathKey {
        let path = lexically_normalize(path);
        let path = match (path.parent(), path.file_name()) {
            (Some(folder), Some(name)) => self.folder(folder).join(name),
            _ => path,
        };
        // Few files are links themselves, and it's quicker to ask that.
        let sweep = Unobserved::WorkspaceSweep;
        match sweep.is_link(&path).then(|| sweep.canonicalize(&path)) {
            Some(Ok(real)) => path_dedup_key(&real),
            _ => path_dedup_key(&path),
        }
    }

    /// Where `folder` really is. If there's none, that's where it would be.
    fn folder(&mut self, folder: &Path) -> PathBuf {
        if let Some(real) = self.folders.get(folder) {
            return real.clone();
        }
        let real = Unobserved::WorkspaceSweep
            .canonicalize(folder)
            .unwrap_or_else(|_| match (folder.parent(), folder.file_name()) {
                (Some(parent), Some(name)) => self.folder(parent).join(name),
                _ => folder.to_owned(),
            });
        self.folders.insert(folder.to_owned(), real.clone());
        real
    }
}

/// Every project file under `folders`. Folders that hold no source of the
/// user's (`bin`, `obj`, `.git`, `.direnv`, `node_modules`) are skipped, and so
/// are links, which keeps the search from going round in circles.
pub fn find_projects(folders: &[PathBuf], watch: &Watch) -> Result<FoundProjects, Superseded> {
    let mut found = FoundProjects::default();
    let mut pending: Vec<PathBuf> = folders.iter().map(|f| lexically_normalize(f)).collect();
    let mut visited = HashSet::new();
    while let Some(folder) = pending.pop() {
        watch.check()?;
        if visited.insert(folder.clone()) {
            find_in(&folder, &mut pending, &mut found);
        }
    }
    found.fsharp.sort();
    found.fsharp.dedup();
    found.unread.sort();
    found.sources.sort();
    found.sources.dedup();
    Ok(found)
}

/// Read one folder of [`find_projects`]: its project files go to `found`, and
/// the folders in it to `pending`.
pub(crate) fn find_in(folder: &Path, pending: &mut Vec<PathBuf>, found: &mut FoundProjects) {
    let Ok(entries) = Unobserved::WorkspaceSweep.read_dir(folder) else {
        found.unread.push(folder.to_owned());
        return;
    };
    for entry in entries {
        let Ok((entry, file_type)) = entry.and_then(|entry| {
            let file_type = entry.file_type()?;
            Ok((entry, file_type))
        }) else {
            found.unread.push(folder.to_owned());
            continue;
        };
        let path = entry.path();
        // A link is neither a folder nor a file here.
        if file_type.is_dir() {
            if !path.file_name().is_some_and(is_skipped) {
                pending.push(path);
            }
        } else if file_type.is_file()
            && let Some(extension) = path.extension()
        {
            if extension.eq_ignore_ascii_case("fsproj") {
                found.fsharp.push(path);
            } else if SOURCES.iter().any(|s| extension.eq_ignore_ascii_case(s)) {
                found.sources.push(path);
            }
        }
    }
}

/// The extensions of [`FoundProjects::sources`].
const SOURCES: [&str; 9] = [
    "fs", "fsi", "fsx", "fsscript", "cs", "vb", "cshtml", "vbhtml", "razor",
];

fn is_skipped(folder: &std::ffi::OsStr) -> bool {
    ["bin", "obj", ".git", ".direnv", "node_modules"]
        .iter()
        .any(|skipped| folder == *skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::host_fs;

    fn maps(folders: &[PathBuf]) -> ProjectMaps {
        ProjectMaps::build(&mut Workspace::new(), folders, &Watch::unwatched())
            .expect("nothing stops it")
    }

    /// We say so if a folder can't be read, since it may hold any project.
    #[test]
    fn a_folder_that_cannot_be_read_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        let maps = maps(&[root.path().to_owned(), missing.clone()]);
        assert_eq!(maps.found().unread, [missing]);
        assert_eq!(maps.found().fsharp, [] as [PathBuf; 0]);
    }

    /// A folder that's opened a second time through a link has its projects twice.
    /// Both compile the file, which has one name however we ask for it. It isn't
    /// there yet, and neither is its folder.
    #[cfg(unix)]
    #[test]
    fn a_folder_opened_twice_and_a_file_that_is_not_there_yet() {
        let root = tempfile::tempdir().unwrap();
        let root = host_fs::canonicalize(root.path()).unwrap();
        let (opened, link) = (root.join("a"), root.join("link"));
        std::fs::create_dir(&opened).unwrap();
        std::os::unix::fs::symlink(&opened, &link).unwrap();
        let project =
            "<Project><ItemGroup><Compile Include=\"../link/gen/G.fs\" /></ItemGroup></Project>";
        std::fs::write(opened.join("P.fsproj"), project).unwrap();
        let maps = maps(&[opened.join("../a"), opened.clone(), link.clone()]);
        let both = [opened.join("P.fsproj"), link.join("P.fsproj")];
        assert_eq!(maps.found().fsharp, both);
        for file in [opened.join("gen/G.fs"), link.join("gen/G.fs")] {
            assert_eq!(
                maps.compile(&file),
                Related {
                    certain: both.iter().map(PathBuf::as_path).collect(),
                    unsure: Vec::new(),
                }
            );
        }
    }

    /// A project that doesn't evaluate, that MSBuild rejects, or whose frameworks
    /// we can't tell, may compile any file and reach any project.
    #[test]
    fn a_project_that_we_know_nothing_of_is_never_ruled_out() {
        let root = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = root.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let good = write("Good.fsproj", "<Project />");
        let broken = write("Broken.fsproj", "<Project>");
        let rejected = write("Rejected.fsproj", "<Project><Nonsense /></Project>");
        // Without an SDK, nothing says that a list of frameworks is built.
        let listed = write(
            "Listed.fsproj",
            "<Project><PropertyGroup><TargetFrameworks>net9.0;net10.0</TargetFrameworks></PropertyGroup></Project>",
        );
        let maps = maps(&[root.path().to_owned()]);
        let itself = |path| (path, path);
        let unsure = vec![
            itself(broken.as_path()),
            itself(listed.as_path()),
            itself(rejected.as_path()),
        ];
        assert_eq!(
            maps.compile(&root.path().join("A.fs")),
            Related {
                certain: Vec::new(),
                unsure: unsure.clone(),
            }
        );
        assert_eq!(
            maps.reach(&good),
            Related {
                certain: Vec::new(),
                unsure,
            }
        );
    }
}
