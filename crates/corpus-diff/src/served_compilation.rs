//! Compare the project Borzoi loaded with the inputs MSBuild gave the F# compiler.
//!
//! When the corpus runner checks name resolution, it gives F# Compiler Service
//! (FCS) the same inputs as Borzoi. If Borzoi missed a file, both could agree
//! on the wrong answer. To check those inputs separately, construct two
//! [`Compilation`]s.
//!
//! * [`Compilation::served`] describes what the runner gave FCS.
//! * [`Compilation::built`] describes what MSBuild passed to `fsc`. Obtain
//!   [`FscArguments`] from `borzoi_oracle_harness::msbuild_oracle::fsc_args`.
//!
//! Call [`differences`] to compare source files, conditional compilation
//! symbols, the language version and assembly references. Other compiler
//! options are outside this check. Use [`classify`] to check each difference
//! against a list of expected ones.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use borzoi_oracle_harness::fsc_args::FscArguments;

use crate::LoadedProject;

/// The assembly identity in a DLL's manifest. Two files can have the same
/// identity. For example, a build may use a reference assembly under `obj/ref`
/// while Borzoi loads the implementation under `bin`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssemblyIdentity {
    pub name: String,
    /// Major, minor, build, revision.
    pub version: [u16; 4],
    /// Empty for a culture-neutral assembly.
    pub culture: String,
    /// `None` for an unsigned assembly.
    pub public_key_token: Option<[u8; 8]>,
}

/// .NET's display form (`Name, Version=…, Culture=…, PublicKeyToken=…`).
impl fmt::Display for AssemblyIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, build, revision] = self.version;
        let culture = if self.culture.is_empty() {
            "neutral"
        } else {
            &self.culture
        };
        write!(
            f,
            "{}, Version={major}.{minor}.{build}.{revision}, Culture={culture}, PublicKeyToken=",
            self.name
        )?;
        match self.public_key_token {
            Some(token) => token.iter().try_for_each(|b| write!(f, "{b:02x}")),
            None => f.write_str("null"),
        }
    }
}

/// A source path. Files under the project directory use relative paths
/// with `/` separators. Other files use absolute paths.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Source(pub String);

/// The compiler inputs we can compare for a single project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compilation {
    /// Source files in compilation order, including duplicates.
    pub sources: Vec<Source>,
    /// Conditional compilation symbols, excluding blank entries.
    pub defines: BTreeSet<String>,
    /// The requested F# language version, if specified.
    pub lang_version: Option<String>,
    /// Each distinct assembly identity, regardless of file path.
    pub references: BTreeSet<AssemblyIdentity>,
    /// The name the compiler gives the assembly, from its output file.
    /// `None` where the compiler is given no output file.
    pub assembly_name: Option<String>,
}

/// Why we couldn't collect a project's compiler inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormError {
    /// The caller's `identity_of` function failed to read this assembly.
    Unreadable { reference: PathBuf, why: String },
    /// The caller supplied a relative path where an absolute path is required.
    Relative(PathBuf),
    /// Borzoi found no references. In this case FCS can choose its own
    /// framework assemblies, so we don't know which ones to compare.
    NoReferences,
}

impl Compilation {
    /// Collect the inputs the corpus runner passes to FCS for `loaded`.
    /// The project, sources and references must have absolute paths. Pass
    /// a function that reads the assembly identity of each referenced DLL.
    /// Returns [`FormError::NoReferences`] if Borzoi found no references.
    pub fn served(
        loaded: &LoadedProject,
        identity_of: &mut impl FnMut(&Path) -> Result<AssemblyIdentity, String>,
    ) -> Result<Compilation, FormError> {
        let dir = project_dir(&loaded.project)?;
        if loaded.fcs_extra_refs.is_empty() {
            return Err(FormError::NoReferences);
        }
        let sources = loaded.parses.paths().iter();
        if let Some(relative) = sources
            .clone()
            .chain(&loaded.fcs_extra_refs)
            .find(|p| !p.is_absolute())
        {
            return Err(FormError::Relative(relative.clone()));
        }
        Ok(Compilation {
            sources: sources.map(|p| source_path(&dir, p)).collect(),
            defines: defines(&loaded.define_constants),
            lang_version: loaded.lang_version.clone(),
            references: references(&dir, &loaded.fcs_extra_refs, identity_of)?,
            assembly_name: Some(loaded.assembly_name.clone()),
        })
    }

    /// Collect the compiler inputs from MSBuild's `Fsc` task. Pass the
    /// absolute path to the project file and a function that reads the
    /// identity of each referenced DLL. Relative paths in `args` are
    /// resolved from the project directory.
    pub fn built(
        project: &Path,
        args: &FscArguments,
        identity_of: &mut impl FnMut(&Path) -> Result<AssemblyIdentity, String>,
    ) -> Result<Compilation, FormError> {
        let dir = project_dir(project)?;
        let referenced: Vec<PathBuf> = args.references.iter().map(PathBuf::from).collect();
        Ok(Compilation {
            sources: args
                .sources
                .iter()
                .map(|p| source_path(&dir, Path::new(p)))
                .collect(),
            defines: defines(&args.defines),
            lang_version: args.lang_version.clone(),
            references: references(&dir, &referenced, identity_of)?,
            assembly_name: args.assembly_name(),
        })
    }
}

fn project_dir(project: &Path) -> Result<PathBuf, FormError> {
    if !project.is_absolute() {
        return Err(FormError::Relative(project.to_path_buf()));
    }
    Ok(lexically_normal(project.parent().unwrap_or(project)))
}

/// Express a source path relative to `dir` if it lies under `dir`.
fn source_path(dir: &Path, path: &Path) -> Source {
    let absolute = lexically_normal(&dir.join(path));
    match absolute.strip_prefix(dir) {
        Ok(relative) => Source(
            relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
        ),
        Err(_) => Source(absolute.to_string_lossy().into_owned()),
    }
}

fn defines(defines: &[String]) -> BTreeSet<String> {
    defines
        .iter()
        .filter(|d| !d.trim().is_empty())
        .cloned()
        .collect()
}

fn references(
    dir: &Path,
    paths: &[PathBuf],
    identity_of: &mut impl FnMut(&Path) -> Result<AssemblyIdentity, String>,
) -> Result<BTreeSet<AssemblyIdentity>, FormError> {
    paths
        .iter()
        .map(|p| {
            let path = lexically_normal(&dir.join(p));
            identity_of(&path).map_err(|why| FormError::Unreadable {
                reference: path,
                why,
            })
        })
        .collect()
}

/// Remove `.` and resolve `..` without consulting the file system.
fn lexically_normal(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

/// One difference between the inputs Borzoi loaded and those MSBuild passed to `fsc`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Difference {
    /// One occurrence of a source file that only MSBuild lists.
    SourceOnlyBuilt(Source),
    /// One occurrence of a source file that only Borzoi lists.
    SourceOnlyServed(Source),
    /// Both lists contain these files, but the order or the number of
    /// occurrences differs. Each list shows all the files they share.
    SourceOrder {
        served: Vec<Source>,
        built: Vec<Source>,
    },
    /// Only MSBuild defines this conditional compilation symbol.
    DefineOnlyBuilt(String),
    /// Only Borzoi defines this conditional compilation symbol.
    DefineOnlyServed(String),
    /// Borzoi and MSBuild specify different language versions.
    LangVersion {
        served: Option<String>,
        built: Option<String>,
    },
    /// Only MSBuild references this assembly.
    ReferenceOnlyBuilt(AssemblyIdentity),
    /// Only Borzoi references this assembly.
    ReferenceOnlyServed(AssemblyIdentity),
    /// Borzoi and MSBuild give the assembly different names.
    AssemblyName {
        served: Option<String>,
        built: Option<String>,
    },
}

/// Return all differences in sorted order.
///
/// For example, if Borzoi lists `A.fs` and `B.fs` and MSBuild lists `A.fs`,
/// `Generated.fs` and `B.fs`, the only difference is [`Difference::SourceOnlyBuilt`].
/// The result records each occurrence of `Generated.fs` but omits its position.
/// For assemblies, only the set of [identities](AssemblyIdentity) matters.
pub fn differences(served: &Compilation, built: &Compilation) -> Vec<Difference> {
    let mut out = Vec::new();
    let served_sources: BTreeSet<&Source> = served.sources.iter().collect();
    let built_sources: BTreeSet<&Source> = built.sources.iter().collect();
    // Every occurrence is kept, here and below, so a source one side lists
    // twice differs from one it lists once.
    out.extend(
        built
            .sources
            .iter()
            .filter(|s| !served_sources.contains(s))
            .map(|s| Difference::SourceOnlyBuilt(s.clone())),
    );
    out.extend(
        served
            .sources
            .iter()
            .filter(|s| !built_sources.contains(s))
            .map(|s| Difference::SourceOnlyServed(s.clone())),
    );
    let common = |sources: &[Source]| -> Vec<Source> {
        sources
            .iter()
            .filter(|s| served_sources.contains(s) && built_sources.contains(s))
            .cloned()
            .collect()
    };
    let (served_order, built_order) = (common(&served.sources), common(&built.sources));
    if served_order != built_order {
        out.push(Difference::SourceOrder {
            served: served_order,
            built: built_order,
        });
    }
    out.extend(
        built
            .defines
            .difference(&served.defines)
            .map(|d| Difference::DefineOnlyBuilt(d.clone())),
    );
    out.extend(
        served
            .defines
            .difference(&built.defines)
            .map(|d| Difference::DefineOnlyServed(d.clone())),
    );
    if served.lang_version != built.lang_version {
        out.push(Difference::LangVersion {
            served: served.lang_version.clone(),
            built: built.lang_version.clone(),
        });
    }
    out.extend(
        built
            .references
            .difference(&served.references)
            .map(|r| Difference::ReferenceOnlyBuilt(r.clone())),
    );
    out.extend(
        served
            .references
            .difference(&built.references)
            .map(|r| Difference::ReferenceOnlyServed(r.clone())),
    );
    if served.assembly_name != built.assembly_name {
        out.push(Difference::AssemblyName {
            served: served.assembly_name.clone(),
            built: built.assembly_name.clone(),
        });
    }
    out.sort();
    out
}

/// Differences that appeared or disappeared since the expected list was written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Classified {
    /// Differences the caller didn't expect.
    pub unclassified: Vec<Difference>,
    /// Expected differences that didn't occur, with the caller's reasons
    /// for expecting them.
    pub absent: Vec<(Difference, &'static str)>,
}

impl Classified {
    /// Did every expected difference occur exactly as many times as listed,
    /// with no other differences?
    pub fn is_exact(&self) -> bool {
        self.unclassified.is_empty() && self.absent.is_empty()
    }
}

/// Compare the observed differences with the ones the caller expects.
/// Give a reason for each expected occurrence. Order doesn't matter.
///
/// ```
/// use borzoi_corpus_diff::served_compilation::{Difference, classify};
///
/// let debug = Difference::DefineOnlyBuilt("DEBUG".into());
/// let expected = [(debug.clone(), "The build uses the Debug configuration")];
/// assert!(classify(&[debug], &expected).is_exact());
/// assert_eq!(classify(&[], &expected).absent, expected);
/// ```
pub fn classify(actual: &[Difference], expected: &[(Difference, &'static str)]) -> Classified {
    let mut absent = expected.to_vec();
    let mut unclassified = Vec::new();
    for difference in actual {
        match absent.iter().position(|(d, _)| d == difference) {
            Some(named) => {
                absent.remove(named);
            }
            None => unclassified.push(difference.clone()),
        }
    }
    Classified {
        unclassified,
        absent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(name: &str) -> AssemblyIdentity {
        AssemblyIdentity {
            name: name.to_string(),
            version: [1, 0, 0, 0],
            culture: String::new(),
            public_key_token: None,
        }
    }

    fn compilation(sources: &[&str], defines: &[&str], refs: &[&str]) -> Compilation {
        Compilation {
            sources: sources.iter().map(|s| Source(s.to_string())).collect(),
            defines: defines.iter().map(|d| d.to_string()).collect(),
            lang_version: None,
            references: refs.iter().map(|r| identity(r)).collect(),
            assembly_name: Some("P".to_string()),
        }
    }

    #[test]
    fn equal_compilations_differ_nowhere() {
        let c = compilation(&["A.fs", "B.fs"], &["MINE"], &["System.Runtime"]);
        assert_eq!(differences(&c, &c), Vec::new());
    }

    #[test]
    fn each_dimension_reports_its_own_difference() {
        let served = compilation(&["B.fs", "A.fs", "S.fs"], &["MINE", "OURS"], &["Ours"]);
        let mut built = compilation(&["A.fs", "B.fs", "Gen.fs"], &["MINE", "DEBUG"], &["Theirs"]);
        built.lang_version = Some("8.0".to_string());
        built.assembly_name = Some("Q".to_string());
        let s = |x: &str| Source(x.to_string());
        assert_eq!(
            differences(&served, &built),
            vec![
                Difference::SourceOnlyBuilt(s("Gen.fs")),
                Difference::SourceOnlyServed(s("S.fs")),
                Difference::SourceOrder {
                    served: vec![s("B.fs"), s("A.fs")],
                    built: vec![s("A.fs"), s("B.fs")],
                },
                Difference::DefineOnlyBuilt("DEBUG".to_string()),
                Difference::DefineOnlyServed("OURS".to_string()),
                Difference::LangVersion {
                    served: None,
                    built: Some("8.0".to_string()),
                },
                Difference::ReferenceOnlyBuilt(identity("Theirs")),
                Difference::ReferenceOnlyServed(identity("Ours")),
                Difference::AssemblyName {
                    served: Some("P".to_string()),
                    built: Some("Q".to_string()),
                },
            ]
        );
    }

    #[test]
    fn a_source_listed_twice_differs() {
        let once = compilation(&["A.fs", "B.fs"], &[], &[]);
        let twice = compilation(&["A.fs", "B.fs", "A.fs"], &[], &[]);
        let s = |x: &str| Source(x.to_string());
        assert_eq!(
            differences(&once, &twice),
            vec![Difference::SourceOrder {
                served: vec![s("A.fs"), s("B.fs")],
                built: vec![s("A.fs"), s("B.fs"), s("A.fs")],
            }]
        );
    }

    #[test]
    fn a_classification_is_exact_in_both_directions() {
        let d = |x: &str| Difference::DefineOnlyBuilt(x.to_string());
        let expected = [(d("DEBUG"), "configuration"), (d("TRACE"), "props")];
        assert!(classify(&[d("DEBUG"), d("TRACE")], &expected).is_exact());
        assert_eq!(
            classify(&[d("DEBUG"), d("NET")], &expected),
            Classified {
                unclassified: vec![d("NET")],
                absent: vec![(d("TRACE"), "props")],
            }
        );
    }

    /// If we expect a generated file once and find it twice, the second
    /// occurrence is unexpected.
    #[test]
    fn a_second_occurrence_of_a_one_sided_source_is_unclassified() {
        let g = || Source("Gen.fs".to_string());
        let one = compilation(&["A.fs"], &[], &[]);
        let generated = compilation(&["Gen.fs", "A.fs"], &[], &[]);
        let twice = compilation(&["Gen.fs", "A.fs", "Gen.fs"], &[], &[]);
        for (difference, once, again) in [
            (
                Difference::SourceOnlyBuilt(g()),
                differences(&one, &generated),
                differences(&one, &twice),
            ),
            (
                Difference::SourceOnlyServed(g()),
                differences(&generated, &one),
                differences(&twice, &one),
            ),
        ] {
            let pinned = [(difference.clone(), "generated")];
            assert!(classify(&once, &pinned).is_exact());
            assert_eq!(
                classify(&again, &pinned),
                Classified {
                    unclassified: vec![difference.clone()],
                    absent: Vec::new(),
                }
            );
            let pinned_twice = [
                (difference.clone(), "first"),
                (difference.clone(), "second"),
            ];
            assert!(classify(&again, &pinned_twice).is_exact());
            assert_eq!(
                classify(&once, &pinned_twice),
                Classified {
                    unclassified: Vec::new(),
                    absent: vec![(difference, "second")],
                }
            );
        }
    }

    #[test]
    fn sources_are_spelled_from_the_project_directory() {
        let dir = Path::new("/p/proj");
        assert_eq!(source_path(dir, Path::new("A.fs")), Source("A.fs".into()));
        assert_eq!(
            source_path(dir, Path::new("/p/proj/./obj/../obj/G.fs")),
            Source("obj/G.fs".into())
        );
        assert_eq!(
            source_path(dir, Path::new("../shared/S.fs")),
            Source("/p/shared/S.fs".into())
        );
    }
}
