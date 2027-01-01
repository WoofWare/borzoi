//! Look up a file in a project, resolve its names and infer types.
//!
//! A [`LocatedFile`] belongs to one set of project parses. If those parses change
//! between requests, locate the file again before looking up a result by index.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::TextRange;
use borzoi_sema::{
    AssemblyEnv, InferredFile, ProjectFile, ResolvedFile, ResolvedProject, SemanticClass,
};

use super::symbol_sets::every_set;
use super::{
    InferredPrefix, PrefixInference, ProjectParses, ReferenceShortfall, ResolvedPrefix,
    SemanticState,
};
use crate::inbox::{Superseded, Watch};
use crate::project_deferral::FoldOutcome;
use crate::vfs::Vfs;
use crate::workspace::{SymbolSet, Workspace};

/// Whether the first Compile item of `project` that names `path`, the one a
/// fold locates it at ([`ProjectParses::index_of`]), is an implementation
/// file: not a signature file, and not a file the project doesn't compile.
fn compiles_as_implementation(project: &Path, path: &Path, workspace: &mut Workspace) -> bool {
    // The Compile items are the evaluation's, whatever the symbols.
    let Ok(inputs) = super::ParseInputs::of(project, &SymbolSet::served(), workspace) else {
        return false;
    };
    super::first_item_named(&inputs.items, path)
        .is_some_and(|idx| !super::is_signature_file(&inputs.items[idx]))
}

/// A source file's position in a particular set of project parses.
#[derive(Debug, Clone)]
pub struct LocatedFile {
    project: PathBuf,
    /// The symbol set the project's files were parsed under.
    symbols: SymbolSet,
    parses: ProjectParses,
    idx: usize,
}

impl LocatedFile {
    /// The first item of `parses` that names `path`
    /// ([`ProjectParses::index_of`]), or `None` when no item does.
    pub(crate) fn locate(
        project: PathBuf,
        symbols: &SymbolSet,
        parses: &ProjectParses,
        path: &Path,
    ) -> Option<Self> {
        let idx = parses.index_of(path)?;
        Some(LocatedFile {
            project,
            symbols: symbols.clone(),
            parses: parses.clone(),
            idx,
        })
    }

    /// Whether no `#if` skips the code at `byte` in this item's parse. A
    /// conditional directive's line, which reads the symbols rather than
    /// code, is asked about once for a request, before its sets
    /// ([`on_a_directive_line`](super::symbol_sets::on_a_directive_line)).
    pub(crate) fn reads(&self, byte: usize) -> bool {
        let root = self.file().file.syntax();
        borzoi_cst::syntax::TextSize::try_from(byte).is_ok_and(|offset| {
            offset <= root.text_range().end()
                && !root
                    .token_at_offset(offset)
                    .any(|token| token.kind() == borzoi_cst::syntax::SyntaxKind::INACTIVECODE)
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

/// The names visible to a file and the assembly index used to resolve them.
#[derive(Debug, Clone)]
pub struct FileResolution {
    resolved: Arc<ResolvedProject>,
    env: Arc<AssemblyEnv>,
    /// Why `env`'s identity set is incomplete, where it is.
    shortfall: Option<ReferenceShortfall>,
    retryable: bool,
    idx: usize,
}

impl FileResolution {
    /// Whether a transient failure left the env incomplete, so the next
    /// request builds it again.
    pub(crate) fn retryable(&self) -> bool {
        self.retryable
    }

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

    /// The assembly index to use when looking up resolved names.
    pub fn env(&self) -> &Arc<AssemblyEnv> {
        &self.env
    }

    /// Why [`Self::env`]'s identity set is incomplete, or `None` where it is
    /// complete.
    pub fn reference_shortfall(&self) -> Option<ReferenceShortfall> {
        self.shortfall
    }

    /// The located item's identifier classes
    /// ([`ResolvedProject::token_classifier`]), against this fold's env.
    pub fn token_classifier(&self) -> impl Fn(TextRange) -> Option<SemanticClass> + use<> {
        self.resolved.token_classifier(self.idx, &self.env)
    }
}

/// The types inferred through this file, together with the name resolution they came
/// from.
#[derive(Debug, Clone)]
pub struct FileInference {
    resolution: FileResolution,
    inference: PrefixInference,
}

impl FileInference {
    /// The resolution this inference ran over, with the env both ran
    /// against.
    pub fn resolution(&self) -> &FileResolution {
        &self.resolution
    }

    /// The assembly index shared by name resolution and type inference.
    pub fn env(&self) -> &Arc<AssemblyEnv> {
        self.resolution.env()
    }

    /// The located item's inference, or `None` where inference has none for
    /// it ([`PrefixInference::file`]).
    pub fn inferred_file(&self) -> Option<&InferredFile> {
        self.inference.file(self.resolution.idx)
    }

    /// The inferred prefix, for a reader of what an earlier item published
    /// ([`PrefixInference::item_type`]).
    pub fn inference(&self) -> &PrefixInference {
        &self.inference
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
        Ok(LocatedFile::locate(
            project,
            &SymbolSet::served(),
            parses,
            path,
        ))
    }

    /// The names whose every set of values is tried for `project`, as its own
    /// fold, which the caller has just asked, recorded with its refusal.
    fn names_tried(&self, project: &Path, workspace: &Workspace) -> Option<&[String]> {
        let id = super::ProjectId::new(project);
        match self.fold_outcome(&id, workspace.evaluation_id(&id)) {
            FoldOutcome::Refused(refusal) => refusal.names_tried(),
            _ => None,
        }
    }

    /// Whether go-to-definition tries symbol sets for the file at `path`
    /// ([`Self::symbol_sets_for`]): its project's refusal says
    /// to, and the first Compile item that names `path` is an implementation
    /// file, as definition locates it, not a signature file or a file the
    /// project doesn't compile.
    pub(crate) fn tries_symbol_sets(
        &self,
        path: &Path,
        workspace: &mut Workspace,
        watch: &Watch,
    ) -> Result<bool, Superseded> {
        let Some(project) = workspace.owning_project_watched(path, watch)? else {
            return Ok(false);
        };
        Ok(self.names_tried(&project, workspace).is_some()
            && compiles_as_implementation(&project, path, workspace))
    }

    /// The project of the file at `path` and the symbol sets its files may
    /// be read under, in the order go-to-definition tries them, where the
    /// project is refused under its evaluation's own symbols only because its
    /// files read names the evaluation leaves undecided, and the first Compile
    /// item naming `path` is an implementation file. `None` where it is
    /// refused for anything else, the names can't all be tried, or the file
    /// is a signature file or one the project doesn't compile. Nothing is
    /// parsed: which sets those are is the refusal's own record
    /// (`FoldRefusal::names_tried`), which the project's own fold, asked first
    /// in the same request ([`Self::locate_file_watched`]), recorded.
    pub(crate) fn symbol_sets_for(
        &mut self,
        path: &Path,
        workspace: &mut Workspace,
        watch: &Watch,
    ) -> Result<Option<(PathBuf, Vec<SymbolSet>)>, Superseded> {
        let Some(project) = workspace.owning_project_watched(path, watch)? else {
            return Ok(None);
        };
        let Some(sets) = self.names_tried(&project, workspace).map(every_set) else {
            return Ok(None);
        };
        if !compiles_as_implementation(&project, path, workspace) {
            return Ok(None);
        }
        Ok(Some((project, sets)))
    }

    /// The Compile item `path` names in `project`, located in the project's
    /// parses under `set` (which parses its files under it, where they aren't
    /// yet): `None` where those can't be had or name no item.
    pub(crate) fn locate_under(
        &mut self,
        project: &Path,
        set: &SymbolSet,
        path: &Path,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<LocatedFile>, Superseded> {
        watch.check()?;
        let Some(parses) = self.parses_in(project, set, workspace, docs, watch)? else {
            return Ok(None);
        };
        Ok(LocatedFile::locate(
            project.to_path_buf(),
            set,
            parses,
            path,
        ))
    }

    /// Resolve names through `located` in compilation order. Return `None` if
    /// resolution fails or the project has been parsed again since the file was
    /// located. A newer notification can interrupt this request.
    pub fn file_resolution_watched(
        &mut self,
        located: &LocatedFile,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<FileResolution>, Superseded> {
        Ok(self
            .resolved_prefix_in(
                &located.project,
                &located.symbols,
                located.idx,
                workspace,
                docs,
                watch,
            )?
            .and_then(|prefix| FileResolution::of(located, prefix)))
    }

    /// `located`'s resolution, where it is located under one of its project's
    /// symbol sets, folded over the env `given` (the resolution of the same
    /// file under the request's first set, `first`) was folded against: the
    /// set's cached fold where it ran over the same parses and env, else a
    /// fold over that env ([`SemanticState::fold_over`](super::SemanticState)),
    /// incremental from the set's own previous fold against it or else from
    /// `first`'s. It finds no SDK and no env, so every set of a request is
    /// folded against the one env, whatever the caches kept. It looks at
    /// `watch` before the fold, as the first set's entry does
    /// ([`Self::file_resolution_watched`]), so no set begins a fold after a
    /// notification has come.
    pub(crate) fn file_resolution_over(
        &mut self,
        located: &LocatedFile,
        given: &FileResolution,
        first: &LocatedFile,
        watch: &Watch,
    ) -> Result<Option<FileResolution>, Superseded> {
        let prefix = self.fold_set_over(
            &super::FoldKey::new(&located.project, &located.symbols),
            &located.parses,
            (located.idx + 1).min(located.parses.files().len()),
            super::FoldEnvGiven {
                env: Arc::clone(&given.env),
                shortfall: given.shortfall,
                retryable: given.retryable,
            },
            &super::FoldKey::new(&first.project, &first.symbols),
            watch,
        )?;
        Ok(FileResolution::of(located, prefix))
    }

    /// The first `want_len` files of `parses`, `key`'s parses, folded over
    /// `given`: `key`'s cached fold where it ran over the same parses and
    /// env, else a fold over that env ([`SemanticState::fold_over`]), after a
    /// look at `watch`, incremental from `key`'s own previous fold against it
    /// or else from `first`'s. Every set after a request's first is folded
    /// here.
    fn fold_set_over(
        &mut self,
        key: &super::FoldKey,
        parses: &ProjectParses,
        want_len: usize,
        given: super::FoldEnvGiven,
        first: &super::FoldKey,
        watch: &Watch,
    ) -> Result<ResolvedPrefix, Superseded> {
        if let Some(prefix) = self.resolved_projects.get(key)
            && Arc::ptr_eq(&prefix.env, &given.env)
            && prefix.parses.same(parses)
            && prefix.resolved.len() >= want_len
        {
            return Ok(prefix.clone());
        }
        watch.check()?;
        let own = self
            .prev_resolved
            .get(key)
            .is_some_and(|prev| Arc::ptr_eq(&prev.env, &given.env));
        let base = if own { key } else { first };
        let base = base.clone();
        Ok(self.fold_over(key, parses.clone(), want_len, given, &base))
    }

    /// The whole of `project` folded under `set`, through the project's
    /// ordinary entry, which finds the SDK and the env: the first set of a
    /// request over a project's symbol sets.
    pub(crate) fn project_resolution_under(
        &mut self,
        project: &Path,
        set: &SymbolSet,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<ResolvedPrefix>, Superseded> {
        self.resolved_prefix_in(project, set, usize::MAX, workspace, docs, watch)
    }

    /// The whole of `project` folded under `set` over the env `given` (the
    /// fold of the request's first set, `first`) was folded against
    /// ([`Self::fold_set_over`]); `None` where the parses under `set` can't be
    /// had.
    pub(crate) fn project_resolution_over(
        &mut self,
        project: &Path,
        set: &SymbolSet,
        (first, given): (&SymbolSet, &ResolvedPrefix),
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<ResolvedPrefix>, Superseded> {
        let Some(parses) = self.parses_in(project, set, workspace, docs, watch)? else {
            return Ok(None);
        };
        let parses = parses.clone();
        let want_len = parses.files().len();
        self.fold_set_over(
            &super::FoldKey::new(project, set),
            &parses,
            want_len,
            super::FoldEnvGiven {
                env: Arc::clone(&given.env),
                shortfall: given.shortfall,
                retryable: given.retryable,
            },
            &super::FoldKey::new(project, first),
            watch,
        )
        .map(Some)
    }

    /// The whole inference of `project` under `set` over `prefix`, its
    /// resolution under that set, which a request already holds
    /// ([`SemanticState::infer_over`](super::SemanticState)).
    pub(crate) fn project_inference_over(
        &mut self,
        project: &Path,
        set: &SymbolSet,
        prefix: ResolvedPrefix,
        watch: &Watch,
    ) -> Result<InferredPrefix, Superseded> {
        self.infer_over(
            &super::FoldKey::new(project, set),
            prefix,
            usize::MAX,
            watch,
        )
    }

    /// The inference through `located` over `resolution`, its resolution
    /// under its symbol set, which a request already holds
    /// ([`SemanticState::infer_over`](super::SemanticState)): it folds and
    /// looks up nothing, so it infers against `resolution`'s env.
    pub(crate) fn file_inference_over(
        &mut self,
        located: &LocatedFile,
        resolution: &FileResolution,
        watch: &Watch,
    ) -> Result<Option<FileInference>, Superseded> {
        let prefix = ResolvedPrefix {
            resolved: Arc::clone(&resolution.resolved),
            env: Arc::clone(&resolution.env),
            shortfall: resolution.shortfall,
            retryable: resolution.retryable,
            parses: located.parses.clone(),
        };
        let InferredPrefix { prefix, inference } = self.infer_over(
            &super::FoldKey::new(&located.project, &located.symbols),
            prefix,
            located.idx,
            watch,
        )?;
        Ok(
            FileResolution::of(located, prefix).map(|resolution| FileInference {
                resolution,
                inference,
            }),
        )
    }

    /// Resolve names and infer types through `located`. This can stop for the same
    /// reasons as [`Self::file_resolution_watched`].
    pub fn file_inference_watched(
        &mut self,
        located: &LocatedFile,
        workspace: &mut Workspace,
        docs: &Vfs,
        watch: &Watch,
    ) -> Result<Option<FileInference>, Superseded> {
        let Some(InferredPrefix { prefix, inference }) = self.inferred_prefix_in(
            &located.project,
            &located.symbols,
            located.idx,
            workspace,
            docs,
            watch,
        )?
        else {
            return Ok(None);
        };
        Ok(
            FileResolution::of(located, prefix).map(|resolution| FileInference {
                resolution,
                inference,
            }),
        )
    }
}

impl FileResolution {
    /// `located`'s resolution in `prefix`, or `None` when `prefix` was folded
    /// over parses other than those `located` was found in: its index there
    /// may name another item, or none.
    fn of(located: &LocatedFile, prefix: ResolvedPrefix) -> Option<Self> {
        if !prefix.parses.is_same_build(&located.parses) {
            tracing::debug!(
                project = %located.project.display(),
                "the project's parses were rebuilt between locating an item and folding for it; \
                 answering nothing"
            );
            return None;
        }
        // A fold covers at least the prefix it was asked for, up to the
        // parses' length, and the index is one of these parses' items.
        assert!(
            prefix.resolved.len() > located.idx,
            "a fold of {} files for item {}",
            prefix.resolved.len(),
            located.idx
        );
        Some(FileResolution {
            resolved: prefix.resolved,
            env: prefix.env,
            shortfall: prefix.shortfall,
            retryable: prefix.retryable,
            idx: located.idx,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use borzoi_cst::language_version::LanguageVersion;
    use borzoi_cst::parser::FileKind;
    use borzoi_cst::syntax::{AstNode as _, ImplFile};
    use borzoi_sema::{ProjectFile, SourceFile, SyntaxRecovery};

    use crate::parses::SourceParse;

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
        let parsed: Vec<Arc<SourceParse>> = texts
            .iter()
            .map(|text| {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "a test's parse of its own fixture"
                )]
                let source = SourceParse::new(
                    Arc::clone(text),
                    FileKind::Impl,
                    &HashSet::new(),
                    LanguageVersion::Preview,
                );
                Arc::new(source)
            })
            .collect();
        let sources: Vec<SourceFile> = parsed
            .iter()
            .map(|source| {
                let root = source.parse().expect("parses").root.clone();
                SourceFile::Impl(ImplFile::cast(root).expect("an implementation file"))
            })
            .collect();
        let qnofs = borzoi_sema::qualified_names(&sources, paths);
        ProjectParses::new(
            sources
                .into_iter()
                .zip(qnofs)
                .zip(paths)
                .zip(texts)
                .zip(parsed)
                .map(|((((file, qnof), path), text), source)| ParsedItem {
                    file: ProjectFile::new(file, qnof, SyntaxRecovery::Unretained),
                    path: path.clone(),
                    text,
                    source,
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
                let located = LocatedFile::locate(
                    project.clone(),
                    &crate::workspace::SymbolSet::served(),
                    &parses,
                    query,
                );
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
            let located = LocatedFile::locate(
                project.clone(),
                &crate::workspace::SymbolSet::served(),
                &parses,
                path,
            )
            .expect("an item of the project");
            assert_eq!(located.index(), idx);
            assert_eq!(located.parses().paths()[located.index()], *path);
            assert_eq!(&**located.text(), format!("// item {idx}\n"));
        }
        assert!(
            LocatedFile::locate(
                project,
                &crate::workspace::SymbolSet::served(),
                &parses,
                Path::new("/proj/D.fs")
            )
            .is_none()
        );
    }

    /// The files [`a_fold_answers_at_the_index_of_the_parses_it_ran_over`]
    /// draws Compile lists from. Each reads the ones before it, so where an
    /// item resolves to depends on what precedes it, and no two items
    /// resolve alike.
    const RACE_FILES: [(&str, &str); 3] = [
        ("A.fs", "module A\nlet a = 1\n"),
        ("B.fs", "module B\nlet b = A.a\n"),
        ("C.fs", "module C\nlet c = B.b\nlet d = A.a\nlet e = c\n"),
    ];

    /// Every list of distinct items of [`RACE_FILES`], the empty one
    /// included, in every order.
    fn every_distinct_list() -> Vec<Vec<&'static str>> {
        fn extend(list: Vec<&'static str>, out: &mut Vec<Vec<&'static str>>) {
            out.push(list.clone());
            for (name, _) in RACE_FILES {
                if !list.contains(&name) {
                    let mut longer = list.clone();
                    longer.push(name);
                    extend(longer, out);
                }
            }
        }
        let mut out = Vec::new();
        extend(Vec::new(), &mut out);
        out
    }

    /// An SDK-less project compiling `items` in order.
    fn race_fsproj(items: &[&str]) -> String {
        let items: String = items
            .iter()
            .map(|item| format!("<Compile Include=\"{item}\" />"))
            .collect();
        format!("<Project><ItemGroup>{items}</ItemGroup></Project>")
    }

    /// The handle of every item `resolved`'s files export.
    fn exports_of(resolved: &borzoi_sema::ResolvedProject) -> Vec<borzoi_sema::ItemId> {
        resolved
            .files()
            .iter()
            .flat_map(|file| file.exports().iter().map(borzoi_sema::ExportedItem::id))
            .collect()
    }

    /// What moves between locating an item and folding for it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Move {
        /// The project's evaluation is run again and gives this Compile
        /// list, which may be the one it gave.
        Compile(Vec<&'static str>),
        /// The located item's text is rewritten.
        Text,
    }

    /// Which fold a handler asks for.
    #[derive(Debug, Clone, Copy)]
    enum Fold {
        Resolution,
        Inference,
    }

    /// A handler locates its file, then asks for a fold
    /// ([`SemanticState::file_resolution_watched`],
    /// [`SemanticState::file_inference_watched`]); between the two the
    /// project's parses may be rebuilt (#1513). Whatever moved in between,
    /// an answer is the located item's, read from a fold over the very parses
    /// it was located in: the fold covers its index, and the item's resolution
    /// and inference there are those of a fold of the located parses. Every
    /// move rebuilds the parses, a fold over the rebuilt ones answers nothing,
    /// whatever it would have resolved, and an unmoved project answers.
    ///
    /// Exhaustive over every Compile list of distinct items of
    /// [`RACE_FILES`], every item of it located, every list the evaluation
    /// may give next (shorter, longer, reordered, other items, the same) or
    /// the item's text rewritten, and both folds.
    #[test]
    fn a_fold_answers_at_the_index_of_the_parses_it_ran_over() {
        use crate::inbox::Watch;
        use crate::semantic::SemanticState;
        use crate::vfs::Vfs;
        use crate::workspace::Workspace;
        use std::collections::BTreeMap;

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let proj = root.join("P.fsproj");
        let write = |path: &Path, text: &str| std::fs::write(path, text).unwrap();
        for (name, text) in RACE_FILES {
            write(&root.join(name), text);
        }
        let watch = Watch::unwatched();
        let lists = every_distinct_list();
        let mut answered = 0;
        let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for before in lists.iter().filter(|list| !list.is_empty()) {
            let moves = lists.iter().cloned().map(Move::Compile).chain([Move::Text]);
            for change in moves {
                for (at, located_name) in before.iter().enumerate() {
                    for fold in [Fold::Resolution, Fold::Inference] {
                        let case = format!("{before:?} -> {change:?}, {located_name}, {fold:?}");
                        let located_path = root.join(located_name);
                        write(&proj, &race_fsproj(before));
                        let mut workspace = Workspace::default();
                        let mut sema = SemanticState::new();
                        let docs = Vfs::new();
                        let located = sema
                            .locate_file_watched(&located_path, &mut workspace, &docs, &watch)
                            .expect("unwatched")
                            .expect("an item of the project");
                        assert_eq!(located.index(), at, "{case}");
                        match &change {
                            Move::Compile(after) => {
                                write(&proj, &race_fsproj(after));
                                workspace.drop_every_evaluation();
                            }
                            Move::Text => write(&located_path, "module Z\nlet z = 0\n"),
                        }
                        let unchanged = change == Move::Compile(before.clone());
                        let idx = located.index();
                        let oracle = |env: &borzoi_sema::AssemblyEnv| {
                            borzoi_sema::resolve_project_files_prefix(
                                located.parses().files(),
                                idx + 1,
                                env,
                            )
                        };
                        let mut some = false;
                        let failure = match fold {
                            Fold::Resolution => match sema
                                .file_resolution_watched(&located, &mut workspace, &docs, &watch)
                                .expect("unwatched")
                            {
                                None => unchanged.then_some("unchanged, and withheld"),
                                Some(answer) if answer.project().len() <= idx => {
                                    Some("the fold does not cover the index")
                                }
                                Some(answer) => {
                                    some = true;
                                    answered += 1;
                                    (*answer.file() != *oracle(answer.env()).file(idx))
                                        .then_some("another item's resolution")
                                }
                            },
                            Fold::Inference => match sema
                                .file_inference_watched(&located, &mut workspace, &docs, &watch)
                                .expect("unwatched")
                            {
                                None => unchanged.then_some("unchanged, and withheld"),
                                Some(answer) if answer.resolution().project().len() <= idx => {
                                    Some("the fold does not cover the index")
                                }
                                Some(answer) => {
                                    some = true;
                                    answered += 1;
                                    let resolved = oracle(answer.env());
                                    let inferred = borzoi_sema::infer_project(
                                        located.parses().files(),
                                        &resolved,
                                        answer.env(),
                                    );
                                    if *answer.resolution().file() != *resolved.file(idx) {
                                        Some("another item's resolution")
                                    } else if answer.inferred_file() != inferred.file(idx) {
                                        Some("another item's inference")
                                    } else {
                                        None
                                    }
                                }
                            },
                        };
                        // The fold left the parses it ran over cached: whether
                        // they are the located build is what the answer
                        // turns on, whatever the two builds resolve to.
                        let rebuilt = !sema
                            .project_parses
                            .get(&crate::semantic::FoldKey::served(
                                &crate::semantic::ProjectId::new(&proj),
                            ))
                            .is_some_and(|cached| cached.parses.is_same_build(located.parses()));
                        let failure = failure.or(match (unchanged, rebuilt, some) {
                            (true, true, _) => Some("unchanged, and the parses rebuilt"),
                            (false, false, _) => Some("moved, and the parses kept"),
                            (false, true, true) => Some("a fold over rebuilt parses answered"),
                            _ => None,
                        });
                        if let Some(failure) = failure {
                            failures.entry(failure.to_owned()).or_default().push(case);
                        }
                        if change == Move::Text {
                            write(
                                &located_path,
                                RACE_FILES
                                    .iter()
                                    .find(|(name, _)| name == located_name)
                                    .unwrap()
                                    .1,
                            );
                        }
                    }
                }
            }
        }
        assert!(answered > 0, "no case answered");
        let summary: Vec<String> = failures
            .iter()
            .map(|(failure, cases)| format!("{failure}: {} cases, e.g. {}", cases.len(), cases[0]))
            .collect();
        assert!(failures.is_empty(), "{}", summary.join("\n"));
    }

    /// A fold's prefix is the fold of the parses it carries
    /// ([`crate::semantic::ResolvedPrefix::parses`]), which is what lets a
    /// reader find an item's index there (find-references does): after a
    /// fold of one Compile list, whatever list the evaluation gives next or
    /// whichever item's text is rewritten, each later fold, cached or not,
    /// covers what was asked of it and equals a fold of its own parses, and
    /// each later inference, asked at a depth of its own, covers that depth,
    /// and every item and value type it hands out is the inference of its
    /// resolved prefix over those parses
    /// ([`crate::semantic::PrefixInference`]): an item past what it covers
    /// is not read, and a value no covered item declares is not inferred,
    /// even where the cached fold holds another build's. Exhaustive over the
    /// moves of [`a_fold_answers_at_the_index_of_the_parses_it_ran_over`],
    /// every depth asked before and after, and every value either fold
    /// declares.
    #[test]
    fn a_prefix_is_the_fold_of_the_parses_it_carries() {
        use crate::inbox::Watch;
        use crate::semantic::SemanticState;
        use crate::vfs::Vfs;
        use crate::workspace::Workspace;

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let proj = root.join("P.fsproj");
        let write = |path: &Path, text: &str| std::fs::write(path, text).unwrap();
        let restore = || {
            for (name, text) in RACE_FILES {
                write(&root.join(name), text);
            }
        };
        let watch = Watch::unwatched();
        let lists = every_distinct_list();
        // The depth of the first fold, of the second, and of the inference
        // after it.
        // Every index of a three-item project, and the whole project.
        let depths = [0, 1, 2, usize::MAX];
        let depth_triples: Vec<(usize, usize, usize)> = depths
            .into_iter()
            .flat_map(|first| depths.into_iter().map(move |second| (first, second)))
            .flat_map(|(first, second)| depths.into_iter().map(move |third| (first, second, third)))
            .collect();
        let mut checked = 0;
        let (mut deeper, mut shorter, mut typed) = (0, 0, 0);
        let mut failures = Vec::new();
        for before in lists.iter().filter(|list| !list.is_empty()) {
            let moves = lists
                .iter()
                .cloned()
                .map(|after| (Some(after), None))
                .chain(before.iter().map(|name| (None, Some(*name))));
            for (after, rewritten) in moves {
                for &(first, second, third) in &depth_triples {
                    let case = format!(
                        "{before:?} -> {after:?} / {rewritten:?} rewritten, depths {first} then {second}, inferred at {third}"
                    );
                    restore();
                    write(&proj, &race_fsproj(before));
                    let mut workspace = Workspace::default();
                    let mut sema = SemanticState::new();
                    let docs = Vfs::new();
                    let first_ids = exports_of(
                        sema.inferred_prefix_watched(&proj, first, &mut workspace, &docs, &watch)
                            .expect("unwatched")
                            .expect("a first fold")
                            .prefix()
                            .resolved(),
                    );
                    if let Some(after) = &after {
                        write(&proj, &race_fsproj(after));
                        workspace.drop_every_evaluation();
                    }
                    if let Some(name) = rewritten {
                        write(&root.join(name), "module Z\nlet z = 0\n");
                    }
                    let resolved = sema
                        .resolved_prefix_and_env_watched(
                            &proj,
                            second,
                            &mut workspace,
                            &docs,
                            &watch,
                        )
                        .expect("unwatched")
                        .expect("a second fold");
                    let inferred = sema
                        .inferred_prefix_watched(&proj, third, &mut workspace, &docs, &watch)
                        .expect("unwatched")
                        .expect("a second inference");
                    for (prefix, depth) in [(&resolved, second), (inferred.prefix(), third)] {
                        let files = prefix.parses().files();
                        let len = prefix.resolved().len();
                        assert!(
                            len <= files.len() && len >= depth.saturating_add(1).min(files.len()),
                            "{case}: {len} of {} files",
                            files.len()
                        );
                        let oracle =
                            borzoi_sema::resolve_project_files_prefix(files, len, prefix.env());
                        assert_eq!(**prefix.resolved(), oracle, "{case}");
                    }
                    let prefix = inferred.prefix();
                    let oracle = borzoi_sema::infer_project(
                        prefix.parses().files(),
                        prefix.resolved(),
                        prefix.env(),
                    );
                    let asked = third.saturating_add(1).min(prefix.parses().len());
                    let inference = inferred.inference();
                    let covered = inference.covered();
                    if covered < asked || covered > prefix.resolved().len() {
                        failures.push(format!(
                            "{case}: covers {covered} items, asked {asked} of {}",
                            prefix.resolved().len()
                        ));
                    }
                    for idx in 0..covered {
                        if inference.file(idx) != oracle.file(idx) {
                            failures.push(format!("{case}: item {idx}"));
                        }
                    }
                    // Past what it covers, an item is refused, not read as
                    // having no inference.
                    let past = covered..inference.inferred.len().max(prefix.resolved().len());
                    for idx in past {
                        let read =
                            borzoi_oracle_harness::panic_silence::catch_unwind_silent(|| {
                                inference.file(idx).is_some()
                            });
                        if read.is_ok() {
                            failures.push(format!("{case}: item {idx}, past {covered}, read"));
                        }
                    }
                    // Every value either fold declares, the first's included,
                    // whose handles may name another build's items.
                    for id in first_ids
                        .iter()
                        .chain(&exports_of(prefix.resolved()))
                        .copied()
                    {
                        let owner = prefix
                            .resolved()
                            .files()
                            .iter()
                            .position(|f| f.owns_item(id));
                        let expected = match owner {
                            Some(owner) if owner < covered => oracle.item_type(id),
                            _ => Err(borzoi_sema::PrecedingGap::NotInferred),
                        };
                        typed += usize::from(expected.is_ok());
                        if inference.item_type(id) != expected {
                            failures.push(format!("{case}: the type of {id:?}"));
                        }
                    }
                    // The fold read holds items past what is read of it, or
                    // stops short of the resolved prefix.
                    deeper += usize::from(inference.inferred.len() > covered);
                    shorter += usize::from(covered < prefix.resolved().len());
                    checked += 1;
                }
            }
        }
        restore();
        assert!(checked > 0);
        // Both hazards are reached, and some value is typed.
        assert!(
            deeper > 0 && shorter > 0 && typed > 0,
            "deeper {deeper}, shorter {shorter}, typed {typed}"
        );
        assert!(
            failures.is_empty(),
            "{} failures, e.g.\n{}",
            failures.len(),
            failures[..failures.len().min(10)].join("\n")
        );
    }
}
