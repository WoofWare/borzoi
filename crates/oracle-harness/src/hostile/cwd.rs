//! Vary a tool's working directory
//! ([`Kind::WorkingDirectory`](super::Kind::WorkingDirectory)).
//!
//! For example, MSBuild may look for `obj` in its working directory even
//! when the project lives elsewhere. To check whether that changes the
//! result, use [`directory`] to run the same project from an empty directory
//! and from a directory containing `obj`.

use std::path::{Path, PathBuf};

use super::Dimension;

/// Where to start the tool for one test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cwd {
    /// The project directory with an `obj/` subdirectory.
    ProjectDirectory,
    /// The project directory without an `obj/` subdirectory.
    ProjectDirectoryUnrestored,
    /// A fresh empty directory.
    UnrelatedEmpty,
    /// A fresh directory containing the first component of each
    /// relative path supplied by the test.
    HoldsProjectSegments,
    /// The root directory.
    RootDirectory,
}

impl Cwd {
    /// Every working directory.
    pub const ALL: &'static [Cwd] = &[
        Cwd::ProjectDirectory,
        Cwd::ProjectDirectoryUnrestored,
        Cwd::UnrelatedEmpty,
        Cwd::HoldsProjectSegments,
        Cwd::RootDirectory,
    ];

    /// The dimension to record for this working directory.
    pub fn dimension(self) -> Dimension {
        match self {
            Cwd::ProjectDirectory => Dimension::ProjectDirectory,
            Cwd::ProjectDirectoryUnrestored => Dimension::ProjectDirectoryUnrestored,
            Cwd::UnrelatedEmpty => Dimension::UnrelatedEmpty,
            Cwd::HoldsProjectSegments => Dimension::HoldsProjectSegments,
            Cwd::RootDirectory => Dimension::RootDirectory,
        }
    }
}

/// Prepares the requested working directory and returns its path.
///
/// [`Cwd::ProjectDirectory`] creates `obj/` in `project_dir` if needed.
/// [`Cwd::ProjectDirectoryUnrestored`] requires `obj/` to be absent and
/// leaves the project alone.
///
/// For a fresh directory, supply a `scratch` directory outside the project.
/// For [`Cwd::HoldsProjectSegments`], also supply the first component of
/// each relative path the project uses. For example, pass `["obj", "src"]`
/// for `obj/output.dll` and `src/Lib.fs`. The caller cleans up `scratch`.
///
/// # Panics
///
/// Panics if the unrestored project already contains `obj/`, a fresh
/// directory would be inside the project, or a supplied segment used to
/// create a directory isn't a single plain path component. Also panics
/// if a required directory can't be resolved or created.
pub fn directory(cwd: Cwd, project_dir: &Path, segments: &[&str], scratch: &Path) -> PathBuf {
    let fresh = || {
        // A symlink can put scratch inside the project even when
        // its path looks unrelated.
        let real = |dir: &Path| {
            dir.canonicalize()
                .unwrap_or_else(|e| panic!("{} is no directory: {e}", dir.display()))
        };
        assert!(
            !real(scratch).starts_with(real(project_dir)),
            "{} is inside the project",
            scratch.display()
        );
        tempfile::Builder::new()
            .prefix("cwd-")
            .tempdir_in(scratch)
            .expect("create a working directory")
            .keep()
    };
    match cwd {
        Cwd::ProjectDirectory => {
            std::fs::create_dir_all(project_dir.join("obj")).expect("create obj/");
            project_dir.to_owned()
        }
        Cwd::ProjectDirectoryUnrestored => {
            assert!(
                !project_dir.join("obj").exists(),
                "{} has an obj/, so it is no unrestored project",
                project_dir.display()
            );
            project_dir.to_owned()
        }
        Cwd::UnrelatedEmpty => fresh(),
        Cwd::HoldsProjectSegments => {
            let dir = fresh();
            for segment in segments {
                assert!(
                    !segment.is_empty()
                        && !segment.contains(['/', '\\', '\0'])
                        && *segment != "."
                        && *segment != "..",
                    "{segment:?} is not one plain path component"
                );
                // Two of the project's paths may share a first segment, or
                // spell one in two cases on a file system that folds them.
                std::fs::create_dir_all(dir.join(segment)).expect("create a segment's directory");
            }
            dir
        }
        Cwd::RootDirectory => PathBuf::from("/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostile::Kind;
    use std::collections::BTreeSet;

    #[test]
    fn every_working_directory_has_its_own_dimension() {
        let dimensions: BTreeSet<_> = Cwd::ALL.iter().map(|c| c.dimension()).collect();
        assert_eq!(dimensions.len(), Cwd::ALL.len());
        assert_eq!(dimensions, Kind::WorkingDirectory.dimensions().collect());
    }

    #[test]
    fn working_directories_have_the_requested_contents() {
        let root = tempfile::tempdir().unwrap();
        let (project, scratch) = (root.path().join("proj"), root.path().join("scratch"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        let segments = ["obj", "bin", "src", "src"];

        let unrestored = directory(
            Cwd::ProjectDirectoryUnrestored,
            &project,
            &segments,
            &scratch,
        );
        assert_eq!(unrestored, project);
        assert!(!project.join("obj").exists());

        let empty = directory(Cwd::UnrelatedEmpty, &project, &segments, &scratch);
        assert!(empty.starts_with(&scratch));
        assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);

        let holding = directory(Cwd::HoldsProjectSegments, &project, &segments, &scratch);
        assert_ne!(holding, empty);
        for segment in segments {
            assert!(holding.join(segment).is_dir());
        }

        assert_eq!(
            directory(Cwd::RootDirectory, &project, &segments, &scratch),
            Path::new("/")
        );

        let restored = directory(Cwd::ProjectDirectory, &project, &segments, &scratch);
        assert_eq!(restored, project);
        assert!(project.join("obj").is_dir());
    }

    #[test]
    #[should_panic(expected = "is no unrestored project")]
    fn an_unrestored_project_with_an_obj_is_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("obj")).unwrap();
        directory(
            Cwd::ProjectDirectoryUnrestored,
            root.path(),
            &[],
            Path::new("/nonexistent"),
        );
    }
}
