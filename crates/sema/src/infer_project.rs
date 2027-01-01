//! Infer types in F# compilation order. A later file can use a type established
//! in an earlier file, but that use can't change what was inferred in the
//! earlier file. [`PrecedingGap`] explains why a type might be unavailable.

use std::borrow::Cow;
use std::sync::Arc;

use crate::assembly_env::AssemblyEnv;
use crate::def::{DefId, DefKind};
use crate::hash::{HashMap, HashSet};
#[cfg(feature = "test-support")]
use crate::infer::declared_named_file;
use crate::infer::{InferredFile, ProjectCase, ProjectRecord, ProjectRecords, infer_named_file};
use crate::names::NameTable;
use crate::resolve::{
    ItemId, ProjectFile, ResolvedFile, ResolvedProject, same_tree, signature_partners,
};
use crate::ty::{Ty, TyPath};

/// Why inference couldn't use the type of a value declared in an earlier file.
/// See [`crate::Incomplete::PrecedingValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PrecedingGap {
    /// The declaring file provided no inference result. It may be a signature,
    /// a duplicate implementation, or a file inference hasn't reached yet.
    NotInferred,
    /// Inference skipped the binding, for example in a `let rec` group.
    NotWalked,
    /// Inference examined the binding but couldn't establish a type or a
    /// generalised type scheme.
    Untyped,
    /// The declaring file reached a type size limit. See
    /// [`InferredFile::type_budget_exceeded`].
    TypeBudget,
    /// A signature controls what later files see. For example, a signature can
    /// expose an abstract `type T` even though the implementation says `type T
    /// = int`.
    Signature,
    /// The binding is `inline`.
    Inline,
    /// An attribute on the binding or an enclosing module could make F# reject
    /// this use.
    RejectedUse,
    /// The declaration is a case or active pattern rather than a `let` binding.
    NotAValue,
    /// The file may declare the name, or not ([`crate::ExportedItem::is_opaque`]).
    /// For example, `port` in `let (Q.R port) = 1` may be a parameter of an
    /// active pattern.
    Opaque,
    /// The value's type depends on whether F# checked some code, and we can't
    /// tell whether it did.
    Disputed,
}

/// What one file publishes for a top-level binder, before the export boundary
/// decides what a later file sees ([`FileContribution::of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModuleValue {
    /// The binder's certain type: ground, or a generalised scheme over
    /// [`TyKind::Param`](crate::TyKind::Param)s.
    Typed(Ty),
    /// No certain type, and why.
    Declined(PrecedingGap),
    /// The type that a [trusting](crate::infer::Assumption::Trusting) inference
    /// gives the binder and a cautious one does not. We don't publish it. A
    /// later file's trusting inference still needs it: without it, that
    /// inference would know less than it should.
    Disputed(Ty),
}

/// Types available from earlier files, indexed by [`ItemId`]. Use
/// [`PrecedingTypes::default`] for a single file and [`infer_project`] to
/// handle cross-file uses.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PrecedingTypes {
    items: HashMap<ItemId, ModuleValue>,
    /// The types each earlier file's annotations bridge, keyed by the file's
    /// Compile index and the type's position among those it declares — the
    /// identity a later file's
    /// [`Resolution::EarlierFileType`](crate::Resolution::EarlierFileType)
    /// carries — with the path and arity of the [`TyKind::Project`](crate::TyKind::Project) it denotes.
    types: HashMap<(usize, u32), (TyPath, usize)>,
    /// The cases of each earlier file's unions its inference types, by the
    /// case's item — the handle a later file's use of one resolves to.
    cases: HashMap<ItemId, ProjectCase>,
    /// How many constructor-like declarations of each name the earlier files
    /// make, signatured ones included ([`InferredFile::constructor_names`]).
    constructor_names: HashMap<String, usize>,
    /// The records each earlier file declares whose fields its inference
    /// reads, by the path and arity of their `TyKind::Project`.
    records: ProjectRecords,
}

impl ModuleValue {
    /// The value with its type's paths translated from `from`'s table to
    /// `to`'s.
    #[cfg(feature = "test-support")]
    pub(crate) fn rekey(&self, from: &AssemblyEnv, to: &AssemblyEnv) -> ModuleValue {
        match self {
            ModuleValue::Typed(ty) => ModuleValue::Typed(ty.rekey(from, to)),
            ModuleValue::Declined(gap) => ModuleValue::Declined(*gap),
            ModuleValue::Disputed(ty) => ModuleValue::Disputed(ty.rekey(from, to)),
        }
    }
}

impl PrecedingTypes {
    /// The table with every type's paths translated from `from`'s table to
    /// `to`'s.
    #[cfg(feature = "test-support")]
    fn rekey_names(&self, from: &AssemblyEnv, to: &AssemblyEnv) -> PrecedingTypes {
        let PrecedingTypes {
            items,
            types,
            cases,
            constructor_names,
            records,
        } = self;
        PrecedingTypes {
            items: items
                .iter()
                .map(|(id, value)| (*id, value.rekey(from, to)))
                .collect(),
            types: types
                .iter()
                .map(|(key, (path, arity))| (*key, (path.rekey(from.names(), to.names()), *arity)))
                .collect(),
            cases: cases
                .iter()
                .map(|(id, case)| (*id, case.rekey(from, to)))
                .collect(),
            constructor_names: constructor_names.clone(),
            records: crate::infer::rekey_records(records, from, to),
        }
    }

    /// Look up the type that a later file can use for `id`. An unknown item
    /// returns [`PrecedingGap::NotInferred`].
    pub fn get(&self, id: ItemId) -> Result<&Ty, PrecedingGap> {
        match self.items.get(&id) {
            Some(ModuleValue::Typed(ty)) => Ok(ty),
            Some(ModuleValue::Declined(gap)) => Err(*gap),
            Some(ModuleValue::Disputed(_)) => Err(PrecedingGap::Disputed),
            None => Err(PrecedingGap::NotInferred),
        }
    }

    /// The type of `id` if it is [disputed](ModuleValue::Disputed).
    pub(crate) fn disputed(&self, id: ItemId) -> Option<Ty> {
        match self.items.get(&id) {
            Some(ModuleValue::Disputed(ty)) => Some(*ty),
            _ => None,
        }
    }

    /// The path and arity of the [`TyKind::Project`](crate::TyKind::Project) an annotation naming the
    /// type at position `index` of the earlier file `file` denotes; `None` for
    /// a type that file's inference would not bridge either.
    pub(crate) fn earlier_type(&self, file: usize, index: u32) -> Option<&(TyPath, usize)> {
        self.types.get(&(file, index))
    }

    /// Whether an earlier file published a type at `path` with `arity`
    /// parameters.
    pub(crate) fn declares_type(&self, path: &TyPath, arity: usize) -> bool {
        self.types.values().any(|(p, a)| *a == arity && p == path)
    }

    /// The case of an earlier file's union that the item `id` is, as that
    /// file's inference typed it; `None` for anything else, and for a case
    /// that file would not type either.
    pub(crate) fn case(&self, id: ItemId) -> Option<&ProjectCase> {
        self.cases.get(&id)
    }

    /// The union of each case and the record of each record the earlier
    /// files published: project types F# seals.
    pub(crate) fn sealed_types(&self) -> impl Iterator<Item = Ty> + '_ {
        self.cases
            .values()
            .map(ProjectCase::union)
            .chain(self.records.values().map(ProjectRecord::record))
    }

    /// How many constructor-like declarations of `name` the earlier files
    /// make.
    pub(crate) fn constructor_name_count(&self, name: &str) -> usize {
        self.constructor_names.get(name).copied().unwrap_or(0)
    }

    /// The record an earlier file declares at `path` with `arity` type
    /// parameters, as that file's inference reads its fields; `None` for
    /// anything else.
    pub(crate) fn record(&self, path: &TyPath, arity: usize) -> Option<&ProjectRecord> {
        self.records.get(&(path.clone(), arity))
    }

    /// Add one file's contribution, in Compile order, after the file is
    /// inferred.
    pub(crate) fn merge(&mut self, contribution: FileContribution<'_>) {
        let FileContribution {
            file,
            constructor_names,
            types,
            cases,
            records,
            items,
        } = contribution;
        for (name, n) in constructor_names {
            *self.constructor_names.entry(name.to_owned()).or_default() += n;
        }
        for (index, ty) in types {
            self.types.insert((file, index), ty.clone());
        }
        self.cases
            .extend(cases.into_iter().map(|(id, case)| (id, case.clone())));
        self.records.extend(
            records
                .into_iter()
                .map(|(key, record)| (key.clone(), record.clone())),
        );
        for (id, verdict) in items {
            let previous = self.items.insert(id, verdict.into_owned());
            debug_assert!(
                previous.is_none(),
                "item {id:?} published twice: the fold must publish each file once"
            );
        }
    }
}

/// What one file adds to [`PrecedingTypes`]: a function of its Compile index,
/// its resolution and inference, and whether a signature screens it, and of
/// nothing else.
///
/// Merging equal contributions into equal tables gives equal tables. That is
/// what lets the fold decide that the files after an edited one see what they
/// saw before by comparing one file's contribution with the one the same file
/// made before ([`infer_project_reusing`]), and never whole tables. So a
/// contribution holds everything [`PrecedingTypes::merge`] reads, and the
/// constructor names, cases and records are sorted by key, since the maps they
/// come from iterate in no fixed order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FileContribution<'a> {
    /// The Compile index, which keys [`PrecedingTypes::types`].
    file: usize,
    constructor_names: Vec<(&'a str, usize)>,
    /// Each declared type an annotation bridges, by its position among the
    /// file's types.
    types: Vec<(u32, &'a (TyPath, usize))>,
    cases: Vec<(ItemId, &'a ProjectCase)>,
    records: Vec<(&'a (TyPath, usize), &'a ProjectRecord)>,
    /// A verdict for each export the resolver threads forward, in export
    /// order, so every cross-file use reads a verdict this file decided.
    items: Vec<(ItemId, Cow<'a, ModuleValue>)>,
}

impl<'a> FileContribution<'a> {
    /// Whether the two contributions publish the same declarations: every
    /// part but the value verdicts (`items`).
    #[cfg(feature = "test-support")]
    fn same_declarations(&self, other: &FileContribution<'_>) -> bool {
        self.file == other.file
            && self.constructor_names == other.constructor_names
            && self.types == other.types
            && self.cases == other.cases
            && self.records == other.records
    }

    /// The contribution of the file at Compile index `file`. `inferred` is
    /// `None` for a file that was not inferred (a signature slot, or an
    /// implementation repeating an earlier one's identity); `screened` says
    /// the file has a paired signature ([`signature_partners`]), which is then
    /// what every later file sees, so its declared types, cases and records
    /// are not published: the signature may declare them differently.
    pub(crate) fn of(
        names: &NameTable,
        file: usize,
        resolved: &'a ResolvedFile,
        inferred: Option<&'a InferredFile>,
        screened: bool,
    ) -> Self {
        let mut constructor_names: Vec<(&str, usize)> = inferred
            .into_iter()
            .flat_map(|inferred| inferred.constructor_names())
            .map(|(name, &n)| (name.as_str(), n))
            .collect();
        constructor_names.sort_unstable();
        let declared = inferred.filter(|_| !screened);
        let types = declared
            .map(|inferred| {
                resolved
                    .placed_type_defs()
                    .enumerate()
                    .filter_map(|(index, def)| {
                        let ty = inferred.project_types().get(&def)?;
                        let index =
                            u32::try_from(index).expect("more than u32::MAX types in a file");
                        Some((index, ty))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut cases: Vec<(ItemId, &ProjectCase)> = declared
            .into_iter()
            .flat_map(|inferred| inferred.project_cases())
            .filter(|(_, case)| case.publishable())
            .map(|(&id, case)| (id, case))
            .collect();
        cases.sort_unstable_by_key(|(id, _)| *id);
        let mut records: Vec<(&(TyPath, usize), &ProjectRecord)> = declared
            .into_iter()
            .flat_map(|inferred| inferred.project_records())
            .filter(|(_, record)| record.publishable())
            .collect();
        // By the path's text: ids are handed out in interning order.
        records.sort_by_cached_key(|&((path, arity), _)| (path.segments_in(names), *arity));
        let items = resolved
            .exports()
            .iter()
            .map(|export| {
                let verdict = match (export.case_kind(), export.def()) {
                    (Some(_), _) => Cow::Owned(ModuleValue::Declined(PrecedingGap::NotAValue)),
                    (None, None) if export.is_opaque() => {
                        Cow::Owned(ModuleValue::Declined(PrecedingGap::Opaque))
                    }
                    // A signature-derived export: its def is the `.fsi`'s ident.
                    (None, None) => Cow::Owned(ModuleValue::Declined(PrecedingGap::Signature)),
                    (None, Some(_)) if screened => {
                        Cow::Owned(ModuleValue::Declined(PrecedingGap::Signature))
                    }
                    (None, Some(def)) => Self::own_value(resolved, inferred, def),
                };
                (export.id(), verdict)
            })
            .collect();
        FileContribution {
            file,
            constructor_names,
            types,
            cases,
            records,
            items,
        }
    }

    /// The verdict for an unscreened export bound in the file's own arena.
    fn own_value(
        resolved: &ResolvedFile,
        inferred: Option<&'a InferredFile>,
        def: DefId,
    ) -> Cow<'a, ModuleValue> {
        if !matches!(resolved.def(def).kind, DefKind::Value { .. }) {
            return Cow::Owned(ModuleValue::Declined(PrecedingGap::NotAValue));
        }
        let Some(inferred) = inferred else {
            return Cow::Owned(ModuleValue::Declined(PrecedingGap::NotInferred));
        };
        // A `let`-bound export the walk never met as a module-level binder:
        // not looked at.
        inferred.module_value(def).map_or(
            Cow::Owned(ModuleValue::Declined(PrecedingGap::NotWalked)),
            Cow::Borrowed,
        )
    }
}

/// What a file's inference read, besides the env and what the files before it
/// published: the key under which [`infer_project_reusing`] reuses it.
#[derive(Debug, Clone)]
struct FileInputs {
    /// The resolution, by allocation. The resolver shares one only for a file
    /// whose tree and threaded prefix are unchanged.
    resolved: Arc<ResolvedFile>,
    /// The Compile item: its tree, by identity, and its QNOF, which names a
    /// headerless file's implicit module.
    file: ProjectFile,
    /// Whether a signature screens the file, which decides what it publishes.
    screened: bool,
    /// Whether the file is an implementation with the [`QualifiedNameOfFile`]
    /// of an earlier one: FCS rejects it (FS0239, an implementation of the
    /// file or module already given) and checks nothing in it, so it is not
    /// inferred, and what it exports declines as [`PrecedingGap::NotInferred`].
    ///
    /// [`QualifiedNameOfFile`]: crate::QualifiedNameOfFile
    repeats: bool,
}

impl FileInputs {
    fn same_as(&self, other: &FileInputs) -> bool {
        Arc::ptr_eq(&self.resolved, &other.resolved)
            && same_tree(&self.file, &other.file)
            && self.screened == other.screened
            && self.repeats == other.repeats
    }
}

/// Inferred types for a whole project or its first few files, in compilation
/// order. Use [`Self::file`] to inspect one file and [`Self::item_type`] to
/// follow references across files.
#[derive(Debug, Default)]
pub struct InferredProject {
    files: Vec<Option<Arc<InferredFile>>>,
    /// What each file's inference read ([`infer_project_reusing`],
    /// [`Self::shared_prefix`]).
    inputs: Vec<FileInputs>,
    published: PrecedingTypes,
}

/// Two folds are equal when they inferred the same thing: each file's result,
/// and what the files published. Which inputs a fold read, by allocation and
/// identity, is how it was computed, not what it computed.
impl PartialEq for InferredProject {
    fn eq(&self, other: &Self) -> bool {
        self.files == other.files && self.published == other.published
    }
}

impl Eq for InferredProject {}

impl InferredProject {
    /// This fold with every type's paths translated from `from`'s table to
    /// `to`'s, so it compares with a fold made against `to`. What the fold
    /// read is kept as it was: it is how the fold was computed, which
    /// equality does not compare.
    #[cfg(feature = "test-support")]
    pub(crate) fn rekey_names(&self, from: &AssemblyEnv, to: &AssemblyEnv) -> InferredProject {
        InferredProject {
            files: self
                .files
                .iter()
                .map(|f| f.as_ref().map(|f| Arc::new(f.rekey_names(from, to))))
                .collect(),
            inputs: self.inputs.clone(),
            published: self.published.rekey_names(from, to),
        }
    }

    /// Return the inference result for file `idx`. Returns `None` for a
    /// signature, a duplicate implementation or an index beyond the files
    /// covered so far.
    pub fn file(&self, idx: usize) -> Option<&InferredFile> {
        self.files.get(idx).and_then(Option::as_deref)
    }

    /// Count the consecutive files from the beginning of `resolved` whose
    /// resolution objects are identical to those used for this inference. You
    /// can reuse their inferred types if the assembly environment is also
    /// unchanged.
    pub fn shared_prefix(&self, resolved: &ResolvedProject) -> usize {
        self.inputs
            .iter()
            .zip(resolved.files())
            .take_while(|(a, b)| Arc::ptr_eq(&a.resolved, b))
            .count()
    }

    /// Number of files covered, including signatures.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether there are no files in this result.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Look up the type of a top-level value as seen by later files, or the
    /// reason it isn't available.
    pub fn item_type(&self, id: ItemId) -> Result<&Ty, PrecedingGap> {
        self.published.get(id)
    }
}

/// Infer types for the files in `resolved`, using the same assembly environment
/// and compilation order as name resolution.
///
/// Pass the full list in `files`, even if `resolved` covers only a prefix. A
/// signature in the prefix can be paired with an implementation later in the
/// project.
///
/// # Panics
///
/// Panics if `resolved` covers more files than `files` contains.
pub fn infer_project(
    files: &[ProjectFile],
    resolved: &ResolvedProject,
    env: &AssemblyEnv,
) -> InferredProject {
    infer_project_reusing(files, resolved, env, &InferredProject::default())
}

/// Run [`infer_project`] after an edit, reusing results from `prev` where
/// possible. An edit to a function body that leaves exported names and types
/// unchanged can let you reuse the results for every later file.
///
/// Use the same `env` as before. If references changed, call [`infer_project`]
/// again. As with [`infer_project`], pass the full list in `files` even for a
/// prefix.
///
/// # Panics
///
/// Panics if `resolved` covers more files than `files` contains.
pub fn infer_project_reusing(
    files: &[ProjectFile],
    resolved: &ResolvedProject,
    env: &AssemblyEnv,
    prev: &InferredProject,
) -> InferredProject {
    infer_project_reusing_with_reuse(files, resolved, env, prev).0
}

/// Run [`infer_project_reusing`] and report which results were reused. Each
/// entry in the second result corresponds to one file in `resolved`. Use the
/// same `env` as before and supply the full project in `files`.
///
/// # Panics
///
/// Panics if `resolved` covers more files than `files` contains.
pub fn infer_project_reusing_with_reuse(
    files: &[ProjectFile],
    resolved: &ResolvedProject,
    env: &AssemblyEnv,
    prev: &InferredProject,
) -> (InferredProject, Vec<bool>) {
    assert!(
        resolved.len() <= files.len(),
        "a resolved prefix of {} files cannot come from a Compile list of {}",
        resolved.len(),
        files.len()
    );
    let partners = signature_partners(files);
    let mut published = PrecedingTypes::default();
    let mut out = Vec::with_capacity(resolved.len());
    let mut inputs = Vec::with_capacity(resolved.len());
    let mut reused = Vec::with_capacity(resolved.len());
    // True while `published` equals the table `prev` had entering this file.
    // Monotone true → false: once a file's contribution differs, every later
    // file reads a different table.
    let mut in_sync = true;
    // The QNOFs of the implementations so far ([`FileInputs::repeats`]).
    let mut implementations: HashSet<&str> = HashSet::default();
    for (idx, rf) in resolved.files().iter().enumerate() {
        let is_impl = files[idx].file.as_impl().is_some();
        let input = FileInputs {
            resolved: Arc::clone(rf),
            file: files[idx].clone(),
            // An implementation's partner is the signature screening it; a
            // signature slot exports nothing of its own.
            screened: is_impl && partners[idx].is_some(),
            repeats: is_impl && !implementations.insert(files[idx].qnof.text()),
        };
        let before = prev
            .inputs
            .get(idx)
            .map(|p| (p, prev.files[idx].as_deref()));
        let reuse = in_sync && before.is_some_and(|(p, _)| p.same_as(&input));
        let inferred = if reuse {
            prev.files[idx].clone()
        } else if input.repeats {
            None
        } else {
            files[idx].file.as_impl().map(|impl_file| {
                Arc::new(infer_named_file(
                    impl_file,
                    rf,
                    env,
                    &published,
                    &files[idx].qnof,
                ))
            })
        };
        let contribution =
            FileContribution::of(env.names(), idx, rf, inferred.as_deref(), input.screened);
        // A reused file contributes what it contributed before, by
        // construction; a file inferred afresh is compared.
        if in_sync && !reuse {
            in_sync = before.is_some_and(|(p, inferred)| {
                contribution
                    == FileContribution::of(env.names(), idx, &p.resolved, inferred, p.screened)
            });
        }
        published.merge(contribution);
        out.push(inferred);
        inputs.push(input);
        reused.push(reuse);
    }
    (
        InferredProject {
            files: out,
            inputs,
            published,
        },
        reused,
    )
}

/// Where the whole-prefix facts a file's inference reads stop being a fold
/// over the earlier files' declarations alone: the first file whose
/// contribution, value verdicts aside, differs between [`infer_project`]'s
/// fold (`inferred`, of `files` and `resolved` against `env`) and a fold
/// that builds each file's declared facts from its surface walk, which
/// skips every expression, without inferring it, described;
/// `None` when no file's does (`docs/resolve-what-a-request-reads-plan.md`,
/// Stage 7a).
///
/// The constructor names, the sealed unions and records, and the declared
/// types a later file reads of the whole prefix all come from those parts. So
/// when every file's agree, each file's inference reads the same whole-prefix
/// facts from the declarations-only table as from the full one, and only an
/// earlier value's type ([`PrecedingTypes::get`]) needs the earlier file
/// inferred.
#[cfg(feature = "test-support")]
pub(crate) fn whole_prefix_facts_divergence(
    files: &[ProjectFile],
    resolved: &ResolvedProject,
    env: &AssemblyEnv,
    inferred: &InferredProject,
) -> Option<String> {
    let partners = signature_partners(files);
    // What a reader that walks no body knows of each file.
    let surfaces = crate::resolve::surface_walks(files, env);
    let mut declared = PrecedingTypes::default();
    let mut implementations: HashSet<&str> = HashSet::default();
    for (idx, rf) in resolved.files().iter().enumerate() {
        // Which files are inferred, and which screened, as in
        // `infer_project_reusing_with_reuse`.
        let is_impl = files[idx].file.as_impl().is_some();
        let screened = is_impl && partners[idx].is_some();
        let repeats = is_impl && !implementations.insert(files[idx].qnof.text());
        let declared_file = if repeats {
            None
        } else {
            files[idx].file.as_impl().map(|impl_file| {
                declared_named_file(impl_file, &surfaces[idx], env, &declared, &files[idx].qnof)
            })
        };
        let from_declarations = FileContribution::of(
            env.names(),
            idx,
            &surfaces[idx],
            declared_file.as_ref(),
            screened,
        );
        let from_inference =
            FileContribution::of(env.names(), idx, rf, inferred.file(idx), screened);
        if !from_declarations.same_declarations(&from_inference) {
            return Some(format!(
                "file {idx} ({}) declares differently without its walk:\n\
                 from declarations: {from_declarations:#?}\n\
                 from inference: {from_inference:#?}",
                files[idx].qnof.text()
            ));
        }
        declared.merge(from_declarations);
    }
    None
}
