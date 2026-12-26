use std::fmt;
use std::path::PathBuf;

#[derive(Debug)]
pub enum ProjectAssetsError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    MultipleOrNoTargets {
        found: Vec<String>,
    },
    TargetForTfmMissing {
        tfm: String,
        found: Vec<String>,
    },
    PackageFolderMissing,
    LibraryEntryMissing {
        name_version: String,
    },
    ProjectRefMissingPath {
        name_version: String,
    },
    MissingTransitiveAssets {
        project_path: PathBuf,
    },
    FrameworkPackNotFound {
        name: String,
        searched: PathBuf,
    },
    FrameworkRefForTfmMissing {
        name: String,
        tfm: String,
    },
    /// A `type: "project"` target entry had no `framework` field, so the
    /// producer's TFM is unknown. Real NuGet always emits this for
    /// project references; absence means the assets file was hand-edited,
    /// was written by a tool we don't model, or was restored against an
    /// older NuGet version. The resolver refuses to guess.
    ProjectRefUnresolved {
        name_version: String,
    },
    /// A `type: "project"` target entry's `framework` is a long form that
    /// does not convert to a short one as NuGet converts it
    /// ([`super::tfm::short_framework_name`]): it does not parse, names no
    /// specific framework, carries a profile, has no short folder name, or
    /// has a short name NuGet parses back to another framework.
    /// The resolver refuses to guess the producer's TFM.
    ProjectRefFrameworkUnconverted {
        name_version: String,
        framework: String,
    },
    /// The closure walk was asked for a build of its top project that the
    /// top's assets file records under no `project.frameworks` entry, so
    /// the framework it really targets is not known.
    ConsumerFrameworkMissing {
        tfm: String,
    },
}

impl fmt::Display for ProjectAssetsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectAssetsError::Io { path, source } => {
                write!(f, "I/O error reading {}: {source}", path.display())
            }
            ProjectAssetsError::Json { path, source } => {
                write!(f, "JSON parse error in {}: {source}", path.display())
            }
            ProjectAssetsError::MultipleOrNoTargets { found } => {
                if found.is_empty() {
                    write!(f, "project.assets.json has no targets")
                } else {
                    write!(
                        f,
                        "project.assets.json has multiple targets ({}); caller must select one",
                        found.join(", ")
                    )
                }
            }
            ProjectAssetsError::TargetForTfmMissing { tfm, found } => {
                write!(
                    f,
                    "project lists TFM {tfm} but targets has only [{}]",
                    found.join(", ")
                )
            }
            ProjectAssetsError::PackageFolderMissing => {
                write!(
                    f,
                    "project.assets.json has no packageFolders entries (NuGet cache unresolved)"
                )
            }
            ProjectAssetsError::LibraryEntryMissing { name_version } => {
                write!(
                    f,
                    "target entry {name_version} has no matching libraries entry"
                )
            }
            ProjectAssetsError::ProjectRefMissingPath { name_version } => {
                write!(
                    f,
                    "project reference {name_version} has no `path` field in its target entry"
                )
            }
            ProjectAssetsError::MissingTransitiveAssets { project_path } => {
                write!(
                    f,
                    "transitive project reference {} has no obj/project.assets.json (was it restored?)",
                    project_path.display()
                )
            }
            ProjectAssetsError::FrameworkPackNotFound { name, searched } => {
                write!(
                    f,
                    "framework reference pack {name} not found under {}",
                    searched.display()
                )
            }
            ProjectAssetsError::FrameworkRefForTfmMissing { name, tfm } => {
                write!(
                    f,
                    "no installed version of framework pack {name} contains ref/{tfm}"
                )
            }
            ProjectAssetsError::ProjectRefFrameworkUnconverted {
                name_version,
                framework,
            } => {
                write!(
                    f,
                    "project reference {name_version} records framework `{framework}`, which \
                     borzoi does not convert to a short name as NuGet does"
                )
            }
            ProjectAssetsError::ProjectRefUnresolved { name_version } => {
                write!(
                    f,
                    "project reference {name_version} has no `framework` field in its target entry (was it restored?)"
                )
            }
            ProjectAssetsError::ConsumerFrameworkMissing { tfm } => {
                write!(
                    f,
                    "the assets file records no framework entry for the build `{tfm}`"
                )
            }
        }
    }
}

impl std::error::Error for ProjectAssetsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ProjectAssetsError::Io { source, .. } => Some(source),
            ProjectAssetsError::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}
