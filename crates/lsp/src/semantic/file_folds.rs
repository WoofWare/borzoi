//! One Compile item of a project, and the folds a handler reads for it.
//!
//! A request about one file reads that file's parse, the Compile prefix up to
//! it resolved and (for some requests) inferred, and the env each fold ran
//! against. The three stages here carry the file's Compile-order index
//! themselves, so a handler never passes one: a [`LocatedFile`] is made only
//! by locating a path in its owning project's parses, and each fold is made
//! only from a [`LocatedFile`] and sized to its index.
//!
//! Not claimed: that the fold ran over the parses the index was found in.
//! The fold entry points confirm the project's cached parses again
//! (`SemanticState::validate_cached_fold`) and rebuild them if they moved, so
//! a Compile list that changed between locating and folding leaves the index
//! naming another item, or none (#1513). The handlers locate and fold within
//! one request; nothing here detects such a change.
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

use super::{InferredPrefix, ProjectParses, SemanticState};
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
        let Some(prefix) = self.resolved_prefix_and_env_watched(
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
            resolved: prefix.resolved,
            env: prefix.env,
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
        let Some(InferredPrefix { prefix, inferred }) =
            self.inferred_prefix_watched(&located.project, located.idx, workspace, docs, watch)?
        else {
            return Ok(None);
        };
        Ok(Some(FileInference {
            resolution: FileResolution {
                resolved: prefix.resolved,
                env: prefix.env,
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

    use super::LocatedFile;
    use crate::semantic::{ParsedItem, ProjectParses};

    /// Spellings of three files: `a.fs` four ways (case, a cancelling
    /// `noise/..`, a redundant `.`), `b.fs` two ways, and `c.fs`, which only
    /// [`QUERIES`] uses. [`ProjectParses::index_of`] decides which spellings
    /// name one file on this platform.
    const SPELLINGS: [&str; 6] = [
        "/proj/a.fs",
        "/proj/A.fs",
        "/proj/noise/../a.fs",
        "/proj/./a.fs",
        "/proj/b.fs",
        "/proj/B.fs",
    ];

    /// What a request may ask for: any item spelling, and a file no item
    /// names.
    const QUERIES: [&str; 7] = [
        "/proj/a.fs",
        "/proj/A.fs",
        "/proj/noise/../a.fs",
        "/proj/./a.fs",
        "/proj/b.fs",
        "/proj/B.fs",
        "/proj/c.fs",
    ];

    /// Every Compile list of one to four items drawn from [`SPELLINGS`].
    fn every_compile_list() -> Vec<Vec<PathBuf>> {
        let mut lists: Vec<Vec<PathBuf>> = vec![Vec::new()];
        let mut all = Vec::new();
        for _ in 0..4 {
            lists = lists
                .iter()
                .flat_map(|list| {
                    SPELLINGS.iter().map(move |spelling| {
                        let mut longer = list.clone();
                        longer.push(PathBuf::from(spelling));
                        longer
                    })
                })
                .collect();
            all.extend(lists.iter().cloned());
        }
        all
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

    /// Locating any spelling of a path reads exactly the entry
    /// [`ProjectParses::index_of`] names: its index, parse and text, and the
    /// whole parses unchanged; a spelling no item names locates nothing.
    /// Exhaustive over every Compile list of up to four items from
    /// [`SPELLINGS`] and every query in [`QUERIES`], so items repeat a file
    /// (the first must win) and queries miss.
    #[test]
    fn a_located_file_reads_the_entry_index_of_names() {
        let project = PathBuf::from("/proj/App.fsproj");
        let mut found = 0;
        let mut missed = 0;
        for paths in every_compile_list() {
            let parses = parses_of(&paths);
            for query in QUERIES.map(Path::new) {
                let located = LocatedFile::locate(project.clone(), &parses, query);
                let Some(idx) = parses.index_of(query) else {
                    assert!(located.is_none(), "{query:?} in {paths:?}");
                    missed += 1;
                    continue;
                };
                found += 1;
                let located = located.expect("index_of names an item");
                assert_eq!(located.index(), idx, "{query:?} in {paths:?}");
                assert_eq!(located.project, project);
                assert!(same_parse(located.file(), &parses.files()[idx]));
                assert!(Arc::ptr_eq(located.text(), &parses.texts()[idx]));
                assert_eq!(located.parses().paths(), parses.paths());
                assert!(
                    located
                        .parses()
                        .texts()
                        .iter()
                        .zip(parses.texts())
                        .all(|(a, b)| Arc::ptr_eq(a, b))
                );
            }
        }
        // Both arms are reached, whatever the platform's case rule.
        assert!(found > 0 && missed > 0, "found {found}, missed {missed}");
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
