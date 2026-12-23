//! The compilation the LSP serves, compared with what a real build hands fsc.
//!
//! The whole-project differential hands FCS the sources, defines, language
//! version and references borzoi derived ([`crate::LoadedProject`],
//! [`crate::UsesProjectOracle::uses_project`]), so an input both sides share
//! cannot show as a disagreement there. This compares those four dimensions
//! with the arguments of a real build's `Fsc` invocation
//! ([`FscArguments`], read by `borzoi_oracle_harness::msbuild_oracle::fsc_args`)
//! and returns every difference as a value: a caller names each one it
//! expects, with its reason, and any other fails.
//!
//! The comparison is a pure function of two [`Compilation`]s. Each side is
//! formed from its own value, its references read into manifest identities
//! by a reader the caller passes, since the two sides name different files
//! for one assembly (fsc a project reference's reference assembly under
//! `obj/ref`, the LSP its output under `bin`).
//!
//! Sources are compared as sequences, but where a source only one side
//! compiles falls among the others is not seen. References are compared as a
//! set of identities: which file carries an identity, and a second file of
//! one identity, are not seen. Compiler
//! switches outside the four dimensions are not compared.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use borzoi_oracle_harness::fsc_args::FscArguments;

use crate::LoadedProject;

/// An assembly's manifest identity: the fields of its `Assembly` row a binder
/// compares, the currency references are compared in.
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

/// A source file, spelled relative to the project's directory where it lies
/// under it (with `/` between segments), else as its absolute path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Source(pub String);

/// One compilation, in the four dimensions compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compilation {
    /// In the order the compiler reads them.
    pub sources: Vec<Source>,
    /// The conditional-compilation symbols, blank ones left out.
    pub defines: BTreeSet<String>,
    pub lang_version: Option<String>,
    pub references: BTreeSet<AssemblyIdentity>,
}

/// Why a [`Compilation`] cannot be formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormError {
    /// A reference whose manifest identity the reader could not read.
    Unreadable { reference: PathBuf, why: String },
    /// A path that is not absolute, where one must be.
    Relative(PathBuf),
    /// A served project with no references: the differential then hands FCS
    /// none and lets it resolve its own SDK's framework, which is no
    /// reference set this can describe.
    NoReferences,
}

impl Compilation {
    /// The compilation the LSP serves for `loaded`: what the whole-project
    /// differential hands FCS. Its paths are handed over as they are, so a
    /// relative one is refused: FCS would not read it from the project's
    /// directory.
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
            sources: sources.map(|p| source(&dir, p)).collect(),
            defines: defines(&loaded.define_constants),
            lang_version: loaded.lang_version.clone(),
            references: references(&dir, &loaded.fcs_extra_refs, identity_of)?,
        })
    }

    /// The compilation a build hands fsc in `args`, for the project file
    /// `project`: relative paths are read from its directory, where the
    /// `Fsc` task runs.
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
                .map(|p| source(&dir, Path::new(p)))
                .collect(),
            defines: defines(&args.defines),
            lang_version: args.lang_version.clone(),
            references: references(&dir, &referenced, identity_of)?,
        })
    }
}

fn project_dir(project: &Path) -> Result<PathBuf, FormError> {
    if !project.is_absolute() {
        return Err(FormError::Relative(project.to_path_buf()));
    }
    Ok(lexically_normal(project.parent().unwrap_or(project)))
}

/// `path`, made absolute from `dir` and without `.` or `..`, spelled from
/// `dir` where it lies under it.
fn source(dir: &Path, path: &Path) -> Source {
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

/// `path` with `.` dropped and each `..` taking off the segment before it,
/// as a build spells a path it combines.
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

/// One way the served compilation differs from the built one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Difference {
    /// One occurrence of a source fsc compiles that the LSP does not serve.
    SourceOnlyBuilt(Source),
    /// One occurrence of a source the LSP serves that fsc does not compile.
    SourceOnlyServed(Source),
    /// The sources both compile, in another order or another number of
    /// times: each side's sequence of them.
    SourceOrder {
        served: Vec<Source>,
        built: Vec<Source>,
    },
    /// A symbol fsc is handed that the LSP does not fold under.
    DefineOnlyBuilt(String),
    /// A symbol the LSP folds under that fsc is not handed.
    DefineOnlyServed(String),
    /// Another language version.
    LangVersion {
        served: Option<String>,
        built: Option<String>,
    },
    /// An assembly fsc references that the LSP does not.
    ReferenceOnlyBuilt(AssemblyIdentity),
    /// An assembly the LSP references that fsc does not.
    ReferenceOnlyServed(AssemblyIdentity),
}

/// Every way `served` differs from `built`, sorted.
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
    out.sort();
    out
}

/// How `actual` differences stand against the `expected` ones a caller names
/// with their reasons.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Classified {
    /// Differences no expected entry names: each a failure.
    pub unclassified: Vec<Difference>,
    /// Expected entries that did not occur, with their reasons: each a
    /// failure too, since the pin is exact (a fixed input must remove its
    /// entry).
    pub absent: Vec<(Difference, &'static str)>,
}

impl Classified {
    pub fn is_exact(&self) -> bool {
        self.unclassified.is_empty() && self.absent.is_empty()
    }
}

/// Hold `actual` to exactly the `expected` differences, each expected entry
/// naming one occurrence.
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

    /// An expected difference names one occurrence: a source one side alone
    /// compiles, listed twice where the pin names it once, is unclassified.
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
        assert_eq!(source(dir, Path::new("A.fs")), Source("A.fs".into()));
        assert_eq!(
            source(dir, Path::new("/p/proj/./obj/../obj/G.fs")),
            Source("obj/G.fs".into())
        );
        assert_eq!(
            source(dir, Path::new("../shared/S.fs")),
            Source("/p/shared/S.fs".into())
        );
    }
}
