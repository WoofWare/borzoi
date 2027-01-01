//! Resolve a file without analysing expressions in every earlier file. Use
//! [`resolve_target`] for one query, or keep [`ProjectSurfaces`] if you need to
//! resolve several files.

use std::sync::Arc;

use super::model::{FileSurface, FoldComparison, ResolvedFile, item_def_in};
use super::{FoldOutput, FoldSlot, FoldState, ProjectFile, fold, signature_partners};
use crate::AssemblyEnv;
use crate::def::Def;

use super::model::Resolution;

/// The information later files can use from the first part of a project. Keep
/// the full list of [`ProjectFile`]s and the [`AssemblyEnv`] alongside it. When
/// you query these results, pass the same inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSurfaces {
    files: Vec<Arc<FileSurface>>,
}

impl ProjectSurfaces {
    /// Number of files covered, including signatures.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the result covers no files.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// What the file at `index` contributes to later files. Returns `None` if
    /// this result doesn't cover that index.
    pub fn surface(&self, index: usize) -> Option<&FileSurface> {
        self.files.get(index).map(|surface| &**surface)
    }

    /// Find the declaration of a project item in the files covered here. See
    /// [`super::ResolvedProject::item_def`].
    pub fn item_def(&self, res: Resolution) -> Option<(usize, &Def)> {
        item_def_in(&self.files, res)
    }

    /// Resolve names in `files[index]` using the declarations from earlier
    /// files. You can resolve a file covered by these results or the file
    /// immediately after them. Pass the original full file list and assembly
    /// environment.
    ///
    /// # Panics
    ///
    /// Panics if `index > self.len()` or `index >= files.len()`.
    pub fn resolve_file(
        &self,
        files: &[ProjectFile],
        index: usize,
        assemblies: &AssemblyEnv,
    ) -> ResolvedFile {
        assert!(
            index <= self.files.len(),
            "file {index} is past the surface fold's horizon ({})",
            self.files.len()
        );
        let partners = signature_partners(files);
        let state = self.entering(files, &partners, index, assemblies);
        walk_at(files, &partners, &self.files, &state, index, assemblies)
    }

    /// The state entering `files[index]`: [`FoldState::advance`] replayed
    /// over the surfaces before it.
    pub(crate) fn entering(
        &self,
        files: &[ProjectFile],
        partners: &[Option<usize>],
        index: usize,
        assemblies: &AssemblyEnv,
    ) -> FoldState {
        let mut state = FoldState::new(assemblies);
        for (i, surface) in self.files[..index].iter().enumerate() {
            let slot = FoldSlot::of(files, partners, &self.files, i);
            state.advance(surface, &slot, assemblies.names());
        }
        state
    }
}

/// The surface walk of each of `files`, as the [`ResolvedFile`] a walk that
/// skips every expression leaves: against the state the surfaces before it
/// leave, completed at its slot as the fold completes it. What a reader that
/// walks no body can know of each file (`docs/resolve-what-a-request-reads-plan.md`,
/// Stage 7a): its declaration defs, its exports, and the resolutions outside
/// its expressions.
#[cfg(feature = "test-support")]
pub(crate) fn surface_walks(files: &[ProjectFile], assemblies: &AssemblyEnv) -> Vec<ResolvedFile> {
    let partners = signature_partners(files);
    let surfaces = resolve_project_surfaces(files, files.len(), assemblies);
    let mut state = FoldState::new(assemblies);
    let mut out = Vec::with_capacity(files.len());
    for (index, pf) in files.iter().enumerate() {
        let mut rf = match &pf.file {
            super::SourceFile::Sig(sig) => {
                super::signature_slot(sig, pf, state.preceding(), assemblies)
            }
            super::SourceFile::Impl(file) => {
                let mut rf = super::walk_file(
                    file,
                    Some(&pf.qnof),
                    state.preceding(),
                    assemblies,
                    &pf.recovery,
                    super::Walk::Surface,
                );
                state.stamp(&mut rf);
                rf
            }
        };
        let slot = FoldSlot::of(files, &partners, &surfaces.files, index);
        slot.complete(&mut rf.surface, assemblies.names());
        state.advance(&surfaces.files[index], &slot, assemblies.names());
        out.push(rf);
    }
    out
}

/// The full walk of `files[index]` against `state`, the state entering it,
/// with `earlier` the surfaces before it: what the full fold publishes there.
fn walk_at(
    files: &[ProjectFile],
    partners: &[Option<usize>],
    earlier: &[Arc<FileSurface>],
    state: &FoldState,
    index: usize,
    assemblies: &AssemblyEnv,
) -> ResolvedFile {
    let mut rf = ResolvedFile::build(&files[index], state, assemblies);
    FoldSlot::of(files, partners, earlier, index).complete(&mut rf.surface, assemblies.names());
    rf
}

/// Collect what later files can see from the first `horizon` files. Pass the
/// whole project in compilation order so a signature can still pair with a
/// later implementation. To include expressions, see
/// [`super::resolve_project_files_prefix`].
///
/// # Panics
///
/// Panics if `horizon > files.len()`.
pub fn resolve_project_surfaces(
    files: &[ProjectFile],
    horizon: usize,
    assemblies: &AssemblyEnv,
) -> ProjectSurfaces {
    ProjectSurfaces {
        files: fold::<FileSurface>(None, files, horizon, assemblies, None).files,
    }
}

/// Update [`resolve_project_surfaces`] after an edit. The second result tells
/// you which entries were reused (`true`) or recomputed (`false`).
///
/// Pass both complete file lists. Use the previous result for `prev_files` and
/// the same `assemblies`. If references changed, call
/// [`resolve_project_surfaces`] again.
///
/// # Panics
///
/// Panics if `horizon > new_files.len()`.
pub fn resolve_project_surfaces_incremental(
    prev_files: &[ProjectFile],
    prev: &ProjectSurfaces,
    new_files: &[ProjectFile],
    horizon: usize,
    assemblies: &AssemblyEnv,
) -> (ProjectSurfaces, Vec<bool>) {
    let folded = fold(
        Some((prev_files, &prev.files, FoldComparison::EveryField)),
        new_files,
        horizon,
        assemblies,
        None,
    );
    (
        ProjectSurfaces {
            files: folded.files,
        },
        folded.reused,
    )
}

/// Name resolution for one file and the declarations it can use from earlier
/// files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetResolution {
    surfaces: ProjectSurfaces,
    target: ResolvedFile,
}

impl TargetResolution {
    /// What the files before the target contribute.
    pub fn surfaces(&self) -> &ProjectSurfaces {
        &self.surfaces
    }

    /// The target file's name resolution, including names in expressions.
    pub fn target(&self) -> &ResolvedFile {
        &self.target
    }
}

/// Resolve names in `files[index]`. For example, to look up a name in the third
/// file, pass the full list in compilation order and set `index` to 2. The
/// resolver reads declarations from the first two files and resolves
/// expressions in the third.
///
/// # Panics
///
/// Panics if `index >= files.len()`.
pub fn resolve_target(
    files: &[ProjectFile],
    index: usize,
    assemblies: &AssemblyEnv,
) -> TargetResolution {
    assert!(
        index < files.len(),
        "target {index} is past the Compile list ({})",
        files.len()
    );
    let folded = fold::<FileSurface>(None, files, index, assemblies, None);
    let partners = signature_partners(files);
    let target = walk_at(
        files,
        &partners,
        &folded.files,
        &folded.state,
        index,
        assemblies,
    );
    TargetResolution {
        surfaces: ProjectSurfaces {
            files: folded.files,
        },
        target,
    }
}
