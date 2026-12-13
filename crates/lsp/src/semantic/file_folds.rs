//! One Compile item of a project, and the folds a handler reads for it.
//!
//! A request about one file reads that file's parse, the Compile prefix up to
//! it resolved and (for some requests) inferred, and the env each fold ran
//! against. The three stages here carry the file's Compile-order index
//! themselves, so a handler never passes one: a [`LocatedFile`] is made only
//! by locating a path in its owning project's parses, and each fold is made
//! only from a [`LocatedFile`], sized to it, and answers for that file.
//!
//! Each fold keeps the env it ran against beside it. The handles a fold
//! records (`EntityHandle`, `MemberIndex`) index into that env and no other,
//! and the resolver fold's env and the inference fold's env can be different
//! `Arc`s, so [`FileResolution::env`] and [`FileInference::env`] are named
//! apart rather than read by position.
//!
//! The fields are private to this module, so nothing else in
//! [`crate::semantic`] can make a stage with an index of its own choosing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::TextRange;
use borzoi_sema::{
    AssemblyEnv, InferredFile, InferredProject, ProjectFile, ResolvedFile, ResolvedProject,
    SemanticClass,
};

use super::{ProjectParses, SemanticState};
use crate::inbox::{Superseded, Watch};
use crate::vfs::Vfs;
use crate::workspace::Workspace;

/// A Compile item of an evaluated project: the project's parses, the item's
/// Compile-order index in them, and the project that owns it. Made only by
/// [`SemanticState::locate_file_watched`].
#[derive(Debug, Clone)]
pub struct LocatedFile {
    project: PathBuf,
    parses: ProjectParses,
    idx: usize,
}

impl LocatedFile {
    /// The first item of `parses` that names `path`
    /// ([`ProjectParses::index_of`]), or `None` when no item does.
    fn locate(project: PathBuf, parses: &ProjectParses, path: &Path) -> Option<Self> {
        let idx = parses.index_of(path)?;
        Some(LocatedFile {
            project,
            parses: parses.clone(),
            idx,
        })
    }

    /// This item's parse.
    pub fn file(&self) -> &ProjectFile {
        &self.parses.files()[self.idx]
    }

    /// The text this item's parse read.
    pub fn text(&self) -> &Arc<str> {
        &self.parses.texts()[self.idx]
    }

    /// The whole project's parses, for a reader that follows a resolution to
    /// another item (a cross-file definition, a binder's documentation).
    pub fn parses(&self) -> &ProjectParses {
        &self.parses
    }

    /// This item's Compile-order index in [`Self::parses`], for a reader that
    /// needs the whole project's parses and this item's place in them.
    pub fn index(&self) -> usize {
        self.idx
    }
}

/// The Compile prefix up to a [`LocatedFile`], resolved, with the env the
/// resolver fold ran against. Made only by
/// [`SemanticState::file_resolution_watched`] (or as part of a
/// [`FileInference`]).
#[derive(Debug, Clone)]
pub struct FileResolution {
    resolved: Arc<ResolvedProject>,
    env: Arc<AssemblyEnv>,
    idx: usize,
}

impl FileResolution {
    /// The located item's resolution. A prefix fold up to the item covers it
    /// ([`SemanticState::resolved_prefix_and_env_watched`]), and
    /// [`ResolvedProject::file`] panics on a fold that does not.
    pub fn file(&self) -> &ResolvedFile {
        self.resolved.file(self.idx)
    }

    /// The resolved prefix, for a reader that follows a resolution to an
    /// earlier item ([`ResolvedProject::item_def`]).
    pub fn project(&self) -> &ResolvedProject {
        &self.resolved
    }

    /// The env this fold ran against: the only one the handles it recorded
    /// index into.
    pub fn env(&self) -> &Arc<AssemblyEnv> {
        &self.env
    }

    /// The located item's identifier classes
    /// ([`ResolvedProject::token_classifier`]), against this fold's env.
    pub fn token_classifier(&self) -> impl Fn(TextRange) -> Option<SemanticClass> + use<> {
        self.resolved.token_classifier(self.idx, &self.env)
    }
}

/// The Compile prefix up to a [`LocatedFile`], resolved and inferred, with
/// the env both ran against. Made only by
/// [`SemanticState::file_inference_watched`].
#[derive(Debug, Clone)]
pub struct FileInference {
    resolution: FileResolution,
    inferred: Arc<InferredProject>,
}

impl FileInference {
    /// The resolution this inference ran over, with the env both ran
    /// against.
    pub fn resolution(&self) -> &FileResolution {
        &self.resolution
    }

    /// The env this fold ran against ([`FileResolution::env`] of
    /// [`Self::resolution`]).
    pub fn env(&self) -> &Arc<AssemblyEnv> {
        self.resolution.env()
    }

    /// The located item's inference, or `None` where inference has none for
    /// it ([`InferredProject::file`]).
    pub fn inferred_file(&self) -> Option<&InferredFile> {
        self.inferred.file(self.resolution.idx)
    }

    /// The inferred prefix, for a reader of what an earlier item published
    /// ([`InferredProject::item_type`]).
    pub fn inferred_project(&self) -> &InferredProject {
        &self.inferred
    }
}

impl SemanticState {
    /// The Compile item `path` names in the project that owns it
    /// ([`Workspace::owning_project_watched`]), with that project's parses
    /// ([`Self::parses_for_project_watched`]). `None` when no evaluated
    /// project owns `path`, its parses are refused, or no item names `path`.
    pub fn locate_file_watched(
        &mut self,
        path: &Path,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<LocatedFile>, Superseded> {
        let Some(project) = workspace.owning_project_watched(path, watch)? else {
            return Ok(None);
        };
        watch.check()?;
        let Some(parses) = self.parses_for_project_watched(&project, workspace, docs, watch)?
        else {
            return Ok(None);
        };
        Ok(LocatedFile::locate(project, parses, path))
    }

    /// The Compile prefix up to `located`, resolved, with its env
    /// ([`Self::resolved_prefix_and_env_watched`]). F# is order-sensitive, so
    /// the item's resolution, and any earlier item's binder it resolves to,
    /// lie in that prefix; the suffix is not folded.
    pub fn file_resolution_watched(
        &mut self,
        located: &LocatedFile,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<FileResolution>, Superseded> {
        let Some((resolved, env)) = self.resolved_prefix_and_env_watched(
            &located.project,
            located.idx,
            workspace,
            docs,
            watch,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(FileResolution {
            resolved,
            env,
            idx: located.idx,
        }))
    }

    /// The Compile prefix up to `located`, resolved and inferred, with the env
    /// both ran against ([`Self::inferred_prefix_watched`]).
    pub fn file_inference_watched(
        &mut self,
        located: &LocatedFile,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<FileInference>, Superseded> {
        let Some((resolved, env, inferred)) =
            self.inferred_prefix_watched(&located.project, located.idx, workspace, docs, watch)?
        else {
            return Ok(None);
        };
        Ok(Some(FileInference {
            resolution: FileResolution {
                resolved,
                env,
                idx: located.idx,
            },
            inferred,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use borzoi_cst::syntax::{AstNode as _, ImplFile};
    use borzoi_sema::{ProjectFile, SourceFile, SyntaxRecovery};
    use proptest::prelude::*;

    use super::LocatedFile;
    use crate::semantic::{ParsedItem, ProjectParses};

    /// A spelling of `/proj/<segments>`, each segment optionally preceded by
    /// a cancelling `noise/..` pair and optionally upper-cased: the spellings
    /// [`ProjectParses::index_of`] identifies with one another.
    fn spelling(segments: &[(String, bool, bool)]) -> PathBuf {
        let mut path = PathBuf::from("/proj");
        for (segment, noisy, upper) in segments {
            if *noisy {
                path.push("noise");
                path.push("..");
            }
            path.push(if *upper {
                segment.to_ascii_uppercase()
            } else {
                segment.clone()
            });
        }
        path
    }

    fn few_segments() -> impl Strategy<Value = Vec<(String, bool, bool)>> {
        prop::collection::vec(("[ab]", any::<bool>(), any::<bool>()), 1..3)
    }

    /// The parses of `paths`, item `i`'s text a comment naming `i`, so every
    /// item's text is its own.
    fn parses_of(paths: &[PathBuf]) -> ProjectParses {
        let texts: Vec<Arc<str>> = (0..paths.len())
            .map(|i| Arc::from(format!("// item {i}\n")))
            .collect();
        let sources: Vec<SourceFile> = texts
            .iter()
            .map(|text| {
                let parse = borzoi_cst::parser::parse(text);
                SourceFile::Impl(ImplFile::cast(parse.root).expect("an implementation file"))
            })
            .collect();
        let qnofs = borzoi_sema::qualified_names(&sources, paths);
        ProjectParses::new(
            sources
                .into_iter()
                .zip(qnofs)
                .zip(paths)
                .zip(texts)
                .map(|(((file, qnof), path), text)| ParsedItem {
                    file: ProjectFile::new(file, qnof, SyntaxRecovery::Unretained),
                    path: path.clone(),
                    text,
                })
                .collect(),
        )
    }

    /// Whether `a` and `b` are the same parse, not merely equal ones.
    fn same_parse(a: &ProjectFile, b: &ProjectFile) -> bool {
        match (&a.file, &b.file) {
            (SourceFile::Impl(a), SourceFile::Impl(b)) => a.syntax() == b.syntax(),
            (SourceFile::Sig(a), SourceFile::Sig(b)) => a.syntax() == b.syntax(),
            _ => false,
        }
    }

    proptest! {
        /// Locating any spelling of a path reads exactly the entry
        /// [`ProjectParses::index_of`] names: its index, parse and text, and
        /// the whole parses unchanged. A spelling no item names
        /// locates nothing. The names are few, so items often repeat a file
        /// and queries often miss.
        #[test]
        fn a_located_file_reads_the_entry_index_of_names(
            items in prop::collection::vec(few_segments(), 1..6),
            query in few_segments(),
        ) {
            let paths: Vec<PathBuf> = items.iter().map(|s| spelling(s)).collect();
            let parses = parses_of(&paths);
            let project = PathBuf::from("/proj/App.fsproj");
            let query = spelling(&query);
            let located = LocatedFile::locate(project.clone(), &parses, &query);
            match parses.index_of(&query) {
                None => prop_assert!(located.is_none(), "{:?} in {:?}", query, paths),
                Some(idx) => {
                    let located = located.expect("index_of names an item");
                    prop_assert_eq!(located.index(), idx);
                    prop_assert_eq!(located.project.as_path(), project.as_path());
                    prop_assert!(same_parse(located.file(), &parses.files()[idx]));
                    prop_assert!(Arc::ptr_eq(located.text(), &parses.texts()[idx]));
                    prop_assert_eq!(located.parses().paths(), parses.paths());
                    prop_assert!(
                        located
                            .parses()
                            .texts()
                            .iter()
                            .zip(parses.texts())
                            .all(|(a, b)| Arc::ptr_eq(a, b))
                    );
                }
            }
        }
    }

    /// Every item of a project locates to itself, by its own path, and a
    /// path outside the project locates nothing.
    #[test]
    fn every_item_locates_to_itself_and_an_outsider_to_nothing() {
        let paths: Vec<PathBuf> = ["A.fs", "B.fs", "C.fs"]
            .iter()
            .map(|name| Path::new("/proj").join(name))
            .collect();
        let parses = parses_of(&paths);
        let project = PathBuf::from("/proj/App.fsproj");
        for (idx, path) in paths.iter().enumerate() {
            let located = LocatedFile::locate(project.clone(), &parses, path)
                .expect("an item of the project");
            assert_eq!(located.index(), idx);
            assert_eq!(located.parses().paths()[located.index()], *path);
            assert_eq!(&**located.text(), format!("// item {idx}\n"));
        }
        assert!(LocatedFile::locate(project, &parses, Path::new("/proj/D.fs")).is_none());
    }
}
