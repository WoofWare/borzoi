//! Why the LSP stopped serving project-wide features for a project, in words.
//!
//! When a `.fsproj` evaluates to something we can't trust, borzoi declines to
//! use it: `semantic::build_parses` refuses the Compile-order fold and
//! every handler degrades to single-file resolution; the project graph drops
//! reference edges. All of that is silent from the editor's side — features
//! simply stop working.
//!
//! This module is the single place that decides *both* halves of that: which
//! capabilities are declined, and what to tell the user about each — for the
//! declines it covers ([`DeferredCapability`] documents the one known coverage
//! limit). The deciding consumers and the message read the same [`deferrals`]
//! call, so they cannot drift apart — which they had, entirely: a census over a 401-project
//! sample of real `.fsproj` files found three that declined the fold and *zero*
//! that produced the message, because the message read one cause channel
//! (`compile_condition_uncertainties`) that none of the three populated. See
//! `docs/fsproj-deferral-message-plan.md`.
//!
//! For that to mean anything the inputs must be wide enough to hold every fact
//! a decline reads: [`ProjectEvaluation`] carries `not_an_inner_build` (which no
//! evaluator flag records, yet which drops reference edges), and
//! [`FoldRefusal`] carries the exits `semantic::build_parses` reaches only after
//! reading the sources. A narrower input is how a decline escapes the explainer.
//!
//! Two shapes carry the rest of the discipline:
//!
//! - A [`Deferral`]'s [`Causes`] distinguish *recorded* from *unrecorded* in
//!   the type, so a flag raised at a site that records nothing renders as an
//!   explicit stated absence rather than a blank explanation — and a caller can
//!   tell the two apart without reading prose.
//! - Every cause renderer is a wildcard-free `match` over the `borzoi-msbuild`
//!   cause vocabulary, so a new variant there is a compile error here rather
//!   than a cause that silently renders as nothing.
//!
//! Everything in this module is pure: the caller does the IO, the dedup and the
//! sending.

use crate::restore_record::RestoreDoubt;
use borzoi_msbuild::{
    Arrangement, CompileConditionReason, CompileConditionUncertainty, CompileItemUncertaintyCause,
    CompileItemUncertaintyCauseKind, DefineConstantsUncertaintyCause,
    DefineConstantsUncertaintyCauseKind, DiagnosticKind, DiagnosticOrigin, FrameworkDefinesUnknown,
    ImplicitImportKind, ImportFailReason, ParsedProject, ProjectArrangement, RejectionCause,
    ResolvedItem, StructuralCompileItemUncertainty, UnloadableImport, UntrustedCause,
};
use borzoi_verdict::Verdict;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::sdk_language::{FeatureSwitchRoute, LangVersionDoubt};

/// How many causes a single capability's explanation renders before summarising
/// the rest. A `window/showMessage` is a one-line toast in most clients, and a
/// project with a broken import chain can accumulate dozens of causes.
///
/// The residual is always *stated* ("…and 7 more") — a silent cap reads as "and
/// that was all of them", which is exactly the kind of quiet incompleteness
/// this module exists to remove. The full list goes to `tracing` at the call
/// site.
const MAX_RENDERED_CAUSES: usize = 3;

/// What the workspace knows about a `.fsproj` — **everything** the LSP's
/// decline decisions read, so that a decline can always be explained from it.
///
/// Three-valued at the edge rather than an `Option<&ParsedProject>` with a
/// comment, because "the project did not evaluate" is itself a reportable
/// deferral and must not be confused with "the project evaluated and is fine".
///
/// The `Evaluated` arm carries more than the `ParsedProject` because more than
/// the `ParsedProject` decides: [`Self::drops_reference_edges`] also turns on
/// `not_an_inner_build`, which nothing in the evaluation flags. A narrower input
/// here is what lets a capability be declined by a fact the explainer cannot
/// see — build the value from
/// [`crate::workspace::Workspace::project_evaluation`], never by hand.
#[derive(Debug, Clone, Copy)]
pub enum ProjectEvaluation<'a> {
    /// The `.fsproj` evaluated.
    Evaluated {
        /// What the evaluator produced. Its defines and reference list are read
        /// through [`Self::Evaluated::defines`] and
        /// [`Self::Evaluated::references`], never off it: those fold in what
        /// the evaluator cannot see.
        parsed: &'a ParsedProject,
        /// The served build's `DefineConstants`, or why the LSP does not take
        /// them for the build's (`workspace::served_defines`).
        defines: Verdict<&'a [String], DefinesUnknown<'a>>,
        /// The served build's `<ProjectReference>` items, or why the LSP does
        /// not take them for the build's (`workspace::served_references`).
        references: Verdict<&'a [ResolvedItem], ReferencesUnknown<'a>>,
        /// We are serving the **outer dispatch** build of a multi-targeted
        /// project, whose `<ProjectReference>` list is not the real build's
        /// under any TFM. Nothing in `parsed` flags this: a multi-targeted
        /// document never writes the singular `TargetFramework`, so it decides
        /// `'$(TargetFramework)' == ''` perfectly cleanly. See
        /// `workspace::EvaluatedProject::not_an_inner_build`.
        not_an_inner_build: bool,
    },
    /// The `.fsproj` did not evaluate at all — malformed XML, an unreadable
    /// file, a rejected project path. The buffer's own diagnostics say which;
    /// here we only know that nothing downstream can run.
    Failed,
}

/// Why the LSP does not take the served evaluation's `DefineConstants` for the
/// build's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefinesUnknown<'a> {
    /// The evaluator does not commit to them, for these causes (never none).
    Evaluation(&'a [DefineConstantsUncertaintyCause]),
    /// The build defines every symbol in `retained`, but the SDK's targets may
    /// add more ([`borzoi_msbuild::DefineConstantsUnknown::Incomplete`]).
    Incomplete {
        /// The symbols the build is known to define.
        retained: &'a [String],
        /// Why the rest are not known.
        cause: &'a FrameworkDefinesUnknown,
    },
    /// The evaluation served is pass 1, kept in place of an inner build the
    /// LSP did not serve (`workspace::ServedBuild::Discarded`): its defines
    /// are not the served build's.
    InnerBuildDiscarded,
    /// The evaluation is of one of the frameworks the project's `TargetFrameworks`
    /// names (`workspace::ServedBuild::Inner`). The build that starts one for each
    /// is not modelled, and may have the compiler handed other symbols.
    SeveralFrameworks,
    /// The project may not be restored as it stands, so a build may have packages
    /// add to it that the evaluation does not see, or not have some it does.
    NotRestored(&'a RestoreDoubt),
}

/// Why the LSP does not take the served evaluation's `<ProjectReference>`
/// items for the build's whole list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferencesUnknown<'a> {
    /// The evaluator does not commit to them
    /// ([`borzoi_msbuild::ProjectReferencesUnknown::Uncertain`]: it records no
    /// cause).
    Evaluation,
    /// Every item in `retained` is the build's, but the build may have more
    /// ([`borzoi_msbuild::ProjectReferencesUnknown::Incomplete`]). The edges
    /// are kept and followed; the env built from them is incomplete.
    Incomplete {
        /// The items the evaluator kept, each the build's.
        retained: &'a [ResolvedItem],
    },
    /// The evaluation served is pass 1, kept in place of an inner build, as
    /// for [`DefinesUnknown::InnerBuildDiscarded`]: its reference list is not
    /// the served build's.
    InnerBuildDiscarded,
}

impl<'a> ProjectEvaluation<'a> {
    /// Whether the inter-project reference edge set is dropped for this project
    /// — the predicate `workspace::references_suppressed` applies, for either
    /// graph walk.
    ///
    /// Shared rather than restated, because a walk that drops edges on a
    /// condition the message doesn't know about is exactly the silence this
    /// module exists to remove.
    pub fn drops_reference_edges(&self) -> bool {
        match self {
            // A failed evaluation has no reference list to drop; its whole-project
            // deferral covers it.
            ProjectEvaluation::Failed => false,
            ProjectEvaluation::Evaluated { .. } => self.kept_references().is_none(),
        }
    }

    /// The reference items whose edges are kept: the served list when it is
    /// the build's, or the items an incomplete one retains; `None` when the
    /// edges are dropped or the project did not evaluate.
    pub fn kept_references(&self) -> Option<&'a [ResolvedItem]> {
        match self {
            ProjectEvaluation::Failed => None,
            ProjectEvaluation::Evaluated { references, .. } => match *references {
                Verdict::Certain(items)
                | Verdict::Unknown(ReferencesUnknown::Incomplete { retained: items }) => {
                    Some(items)
                }
                Verdict::Unknown(
                    ReferencesUnknown::Evaluation | ReferencesUnknown::InnerBuildDiscarded,
                ) => None,
            },
        }
    }

    /// Whether the inter-project reference edges are kept for this project
    /// but the assemblies they contribute may lack some the build references,
    /// so the assembly env built from them is incomplete: the list may lack
    /// references the build has
    /// ([`ReferencesUnknown::Incomplete`]), or a kept
    /// reference's compile contribution is inexact
    /// (`workspace::CompileContribution::exact`), read for an entry edge or
    /// not as `is_entry` says. The predicate `workspace::references_incomplete`
    /// applies (modulo the same walk-purpose gate). Never together with
    /// [`Self::drops_reference_edges`]: a dropped list says more.
    ///
    /// Shared rather than restated, for the reason
    /// [`Self::drops_reference_edges`] is.
    ///
    /// Not claimed: that a missing reference could contribute to the compile
    /// closure. An omitted `<ProjectReference>` whose own metadata makes it
    /// build-order-only (`ReferenceOutputAssembly="false"`) marks the env
    /// incomplete too (#1184).
    pub fn may_lack_reference_edges(&self, is_entry: bool) -> bool {
        self.list_may_lack_references() || !self.inexact_references(is_entry).is_empty()
    }

    /// Whether the kept list may lack references the build has
    /// ([`ReferencesUnknown::Incomplete`]): never when the edges are dropped,
    /// which the served verdict's other causes say.
    fn list_may_lack_references(&self) -> bool {
        matches!(
            self,
            ProjectEvaluation::Evaluated {
                references: Verdict::Unknown(ReferencesUnknown::Incomplete { .. }),
                ..
            }
        )
    }

    /// The kept references whose compile contribution is inexact, as
    /// [`Self::may_lack_reference_edges`] reads them: none when the edges are
    /// dropped.
    pub fn inexact_references(&self, is_entry: bool) -> Vec<&'a ResolvedItem> {
        self.contributions(is_entry)
            .into_iter()
            .filter(|(_, contribution)| !contribution.exact)
            .map(|(item, _)| item)
            .collect()
    }

    /// Each kept reference ([`Self::kept_references`]) with what it
    /// contributes to the compile closure: `workspace::compile_edge_kind`'s
    /// answer, and on an entry edge that answer under the entry's
    /// [`Self::transitive_policy`] (`workspace::under_transitive_policy`). The
    /// compile walk follows these edges, and [`Self::inexact_references`]
    /// reads their exactness, so the two cannot disagree.
    pub(crate) fn contributions(
        &self,
        is_entry: bool,
    ) -> Vec<(&'a ResolvedItem, crate::workspace::CompileContribution)> {
        use crate::project_graph::{ProjectKind, classify};
        let policy = is_entry.then(|| self.transitive_policy());
        self.kept_references()
            .unwrap_or_default()
            .iter()
            .map(|item| {
                let main = crate::workspace::compile_edge_kind(item, is_entry);
                let contribution = match policy {
                    Some(policy) => crate::workspace::under_transitive_policy(
                        main,
                        policy,
                        classify(&item.include) == ProjectKind::FSharp,
                    ),
                    None => main,
                };
                (item, contribution)
            })
            .collect()
    }

    /// The entry's `DisableTransitiveProjectReferences`, as far as borzoi
    /// takes it: off where it is unset, empty or `false`, on where it is
    /// `true` (either in any case, as the SDK's condition and task parameter
    /// compare them), and unknown for any other value, a read the
    /// walk does not trust, or a target outside the SDK that names the
    /// property. The build reads it when `ResolvePackageAssets` and
    /// `IncludeTransitiveProjectReferences` run, after any target that runs
    /// before them (probed, SDK 10.0.401: a target before
    /// `ResolvePackageAssets` setting it to `true` keeps Deep off).
    ///
    /// Where the property is on, a target that may write it under any name
    /// makes it unknown (`ForeignDefinitions::writes_property_at_build_time`),
    /// a computed or an escaped name included, since it may turn it off.
    /// Where it is off, only a target that spells the name out counts
    /// (`ForeignDefinitions::names_property_at_build_time`): one that turns it
    /// on under a computed or escaped name is not seen, and the answer is then
    /// the transitive closure's, which the build does not reference. The trade
    /// is `sdk_language`'s for `LangVersion` (its module documentation):
    /// packages such as Nerdbank.GitVersioning write properties under
    /// computed names, and doubting every such project would cost it its
    /// reference set for a write that never names the property.
    pub(crate) fn transitive_policy(&self) -> crate::workspace::TransitivePolicy {
        use crate::workspace::TransitivePolicy;
        use borzoi_msbuild::PropertyRead;
        let ProjectEvaluation::Evaluated { parsed, .. } = self else {
            return TransitivePolicy::Unknown;
        };
        let policy = match parsed.property(DISABLE_TRANSITIVE_PROJECT_REFERENCES) {
            PropertyRead::Unset => TransitivePolicy::Off,
            PropertyRead::Value(v) if v.is_empty() || v.eq_ignore_ascii_case("false") => {
                TransitivePolicy::Off
            }
            PropertyRead::Value(v) if v.eq_ignore_ascii_case("true") => TransitivePolicy::On,
            _ => TransitivePolicy::Unknown,
        };
        let written = [&parsed.foreign_definitions, &parsed.workload_definitions]
            .iter()
            .any(|defined| match policy {
                TransitivePolicy::On => {
                    defined.writes_property_at_build_time(DISABLE_TRANSITIVE_PROJECT_REFERENCES)
                }
                TransitivePolicy::Off | TransitivePolicy::Unknown => {
                    defined.names_property_at_build_time(DISABLE_TRANSITIVE_PROJECT_REFERENCES)
                }
            });
        if written {
            TransitivePolicy::Unknown
        } else {
            policy
        }
    }
}

/// The property the entry's transitive policy is read from
/// ([`ProjectEvaluation::transitive_policy`]).
const DISABLE_TRANSITIVE_PROJECT_REFERENCES: &str = "DisableTransitiveProjectReferences";

/// A thing the LSP does for a project, which it is not doing for this one.
///
/// Only capabilities with a *live* consumer that declines appear here. Notably
/// `ParsedProject::package_references_uncertain` does not: nothing in
/// `crates/lsp` reads it, so no capability is lost and there is nothing to
/// explain. Announcing it would be a claim we cannot back.
///
/// # Known coverage limit: graph-level reference suppression
///
/// [`Self::ProjectReferenceEdges`] and [`Self::CompleteReferenceSet`] are
/// reported from the *entry project's own* evaluation. The compile-closure
/// graph walk suppresses edges, or marks a node incomplete, per node, on facts
/// this input does not carry:
///
/// - a **later target framework** of a multi-targeted project (the walk
///   evaluates additional/seeded TFMs; a clean first TFM hides an uncertain
///   second one), and
/// - a **transitive** node — if an open project A references B and *B's*
///   reference list is untrustworthy, A's `AssemblyEnv` loses C while A itself
///   is clean.
///
/// Both are under-reporting, never mis-reporting: nothing false is said, but a
/// user can lose a reference edge without being told. Closing them needs the
/// graph's own per-node verdict, which means running
/// [`crate::workspace::Workspace::project_graph`] — a deliberately *off-cache*
/// multi-project walk (it must not pin the project memo) — as an input to
/// reporting. That is a new axis with a real cost, not a fix to this one, and
/// is tracked in `docs/fsproj-deferral-message-plan.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeferredCapability {
    /// The Compile-order fold. Without it there is no cross-file name
    /// resolution: go-to-definition, find-references, hover and
    /// workspace-symbol all fall back to single-file resolution, and nothing
    /// resolves into referenced assemblies.
    ///
    /// Declined by `semantic::build_parses` when the project failed to
    /// evaluate, when the Compile set may diverge from MSBuild
    /// (`items_uncertain`), or when a file's `#if`s ask about a symbol the
    /// served defines leave undecided: under the wrong symbols we would fold
    /// the wrong branches and export the wrong bindings.
    ProjectFold,
    /// The inter-project reference edges. Without them, types defined in a
    /// referenced project do not resolve, even when this project's own fold
    /// succeeds.
    ///
    /// Declined by [`crate::workspace`]'s `references_suppressed`, which sets
    /// [`crate::project_graph::ProjectNode::references_uncertain`] and drops
    /// the edge from the runtime `AssemblyEnv`.
    ProjectReferenceEdges,
    /// A complete set of referenced assemblies. The project's
    /// `<ProjectReference>` edges are kept and followed, but the list may lack
    /// references the build has, or a kept reference's compile contribution
    /// is inexact (`workspace::CompileContribution::exact`), so the build may
    /// reference assemblies the `AssemblyEnv` lacks,
    /// and the env is marked incomplete: a name it does not find is not proof
    /// the build lacks it.
    ///
    /// Declined by [`crate::workspace`]'s `references_incomplete`, which sets
    /// [`crate::project_graph::ProjectNode::references_incomplete`].
    CompleteReferenceSet,
}

impl DeferredCapability {
    /// What the user has lost, phrased as an effect they can recognise rather
    /// than as the internal flag's name.
    fn consequence(self) -> &'static str {
        match self {
            DeferredCapability::ProjectFold => {
                "falling back to single-file analysis: go-to-definition, find-references and \
                 hover won't see other files in this project or its referenced assemblies"
            }
            DeferredCapability::ProjectReferenceEdges => {
                "ignoring this project's <ProjectReference> edges, so types from referenced \
                 projects won't resolve"
            }
            DeferredCapability::CompleteReferenceSet => {
                "the assemblies this project references may lack some the build has (a \
                 <ProjectReference> may be missing, or what one contributes is not fully known), \
                 so names that could come from a referenced project may not resolve"
            }
        }
    }
}

/// Why a capability was declined.
///
/// The two arms are the distinction this repo keeps getting wrong when it is
/// left implicit: *the evaluator recorded these causes* versus *the evaluator
/// recorded none*, which is not the same as there being none. Neither renders
/// as a blank explanation, and a caller can tell them apart without inspecting
/// prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Causes {
    /// At least one recorded cause, deduped, first-seen order. Non-empty: the
    /// only constructor collapses the empty case to [`Causes::Unrecorded`].
    Recorded(Vec<String>),
    /// The flag was raised at a site that records no cause. Every
    /// `project_references_uncertain` site in `borzoi-msbuild` is one; the
    /// Compile and define axes always record (pinned by
    /// `compile_uncertainty_always_records_a_cause` and
    /// `define_uncertainty_and_its_causes_agree` there).
    Unrecorded,
}

impl Causes {
    /// Deduplicate while preserving first-seen order.
    ///
    /// Set-backed, not a `Vec::contains` scan: this runs inside
    /// [`crate::server`]'s per-dispatch refresh, and a project with hundreds of
    /// conditioned Compile items has hundreds of causes — quadratic string
    /// comparison on every keystroke. [`MAX_RENDERED_CAUSES`] caps only what the
    /// *toast* shows, not the work done to build the list.
    fn from_rendered(causes: impl IntoIterator<Item = String>) -> Self {
        let mut seen: HashSet<String> = HashSet::new();
        let mut deduped: Vec<String> = Vec::new();
        for cause in causes {
            if seen.insert(cause.clone()) {
                deduped.push(cause);
            }
        }
        if deduped.is_empty() {
            Causes::Unrecorded
        } else {
            Causes::Recorded(deduped)
        }
    }

    /// The recorded phrases, or an empty slice when there are none. Reading
    /// this as "there was nothing wrong" is the mistake the enum exists to
    /// prevent — match on the variant instead.
    pub fn recorded(&self) -> &[String] {
        match self {
            Causes::Recorded(causes) => causes,
            Causes::Unrecorded => &[],
        }
    }

    /// The "why" clause, capped at [`MAX_RENDERED_CAUSES`] with the residual
    /// stated. A silent cap reads as "and that was all of them".
    fn render(&self) -> String {
        match self {
            Causes::Unrecorded => "why: no specific cause was recorded".to_string(),
            Causes::Recorded(causes) => {
                let shown = causes.len().min(MAX_RENDERED_CAUSES);
                let mut text = format!("why: {}", causes[..shown].join("; "));
                if causes.len() > shown {
                    text.push_str(&format!(" (and {} more)", causes.len() - shown));
                }
                text
            }
        }
    }
}

/// Which stage of the pipeline decided a decline.
///
/// [`DeferredCapability::ProjectFold`] is reachable from both, and telling them
/// apart is load-bearing for [`reconcile`]: an evaluation-caused decline is
/// re-decidable from the evaluation alone at any moment, while a fold-caused
/// one is only knowable by folding. Carrying the wrong kind forward across an
/// unknown fold leaves a *recovered* project still marked as broken, so
/// reintroducing the same problem is deduped away as "already reported".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclineStage {
    /// Decided by the `.fsproj` evaluation — always knowable.
    Evaluation,
    /// Decided by the Compile-order fold — knowable only once it has run.
    Fold,
}

/// One declined capability together with why, and which stage decided it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deferral {
    capability: DeferredCapability,
    stage: DeclineStage,
    causes: Causes,
}

impl Deferral {
    fn new(
        capability: DeferredCapability,
        stage: DeclineStage,
        causes: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            capability,
            stage,
            causes: Causes::from_rendered(causes),
        }
    }

    pub fn capability(&self) -> DeferredCapability {
        self.capability
    }

    pub fn stage(&self) -> DeclineStage {
        self.stage
    }

    pub fn causes(&self) -> &Causes {
        &self.causes
    }

    /// This deferral's sentence, as it appears in the toast.
    ///
    /// Exposed because dedup is **per capability**: the caller records the
    /// clause the user last saw for each one, which is the only way to decide
    /// independently whether *this* capability's news has changed. A whole
    /// message cannot answer that — two capabilities share it, and one of them
    /// may be unknowable while the other has demonstrably recovered.
    pub fn clause(&self) -> String {
        format!(
            "{} — {}.",
            self.capability.consequence(),
            self.causes.render()
        )
    }
}

/// Why the Compile-order fold refused **after** the `.fsproj` evaluation was
/// accepted — a second decline stage, reached only by reading and parsing the
/// Compile items themselves.
///
/// `semantic::build_parses` returns one of these instead of a bare `None`, so
/// that a refusal it decides cannot be a refusal nobody can explain. The
/// evaluation-caused arm exists so that *every* exit is a value: it carries no
/// detail because [`deferrals`] already has the evaluation and explains it
/// better.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FoldRefusal {
    /// The `.fsproj` evaluation itself is untrustworthy or absent. Explained by
    /// [`deferrals`] from the evaluation; adds nothing here.
    ProjectEvaluation,
    /// A Compile item could not be read from either the editor buffer or disk.
    /// The fold hard-fails on a hole rather than skipping the file: sema's fold
    /// is order-sensitive, so a silent gap can bind a later reference to the
    /// wrong entity — a *wrong* answer, not merely a missing one.
    UnreadableCompileItem { file: PathBuf },
    /// The CST parser panicked on a Compile item.
    ParserPanic { file: PathBuf },
    /// A Compile item parses to a differently *shaped* tree either side of the
    /// F# 8 strict-indentation boundary, and the project's language version is
    /// not one the real build is known to check at, because of `cause`.
    LanguageVersionShape {
        file: PathBuf,
        cause: LangVersionDoubt,
    },
    /// A Compile item's `#if` directives ask about `names`, which the project's
    /// served defines leave undecided, so which branch the build compiles is
    /// not known. [`deferrals`] adds why the defines are not.
    UndecidedSymbols { file: PathBuf, names: Vec<String> },
    /// A Compile item parsed to a root node that is neither an implementation
    /// nor a signature file — an internal invariant break, like a panic.
    UnexpectedParseRoot { file: PathBuf },
}

impl FoldRefusal {
    /// The cause phrase, or `None` for the arm the evaluation already explains.
    fn cause(&self) -> Option<String> {
        match self {
            FoldRefusal::ProjectEvaluation => None,
            FoldRefusal::UnreadableCompileItem { file } => Some(format!(
                "the Compile item {} can't be read from the editor or from disk",
                file.display()
            )),
            FoldRefusal::ParserPanic { file } => Some(format!(
                "parsing the Compile item {} hit a bug in borzoi's parser",
                file.display()
            )),
            FoldRefusal::LanguageVersionShape {
                file,
                cause: cause @ LangVersionDoubt::FeatureSwitch(_),
            } => Some(format!(
                "{}'s tree may depend on which language rules it is read by, and {}",
                file.display(),
                lang_version_doubt_phrase(cause)
            )),
            FoldRefusal::LanguageVersionShape { file, cause } => Some(format!(
                "{} parses differently either side of the F# 8 indentation rule, and {}",
                file.display(),
                lang_version_doubt_phrase(cause)
            )),
            FoldRefusal::UndecidedSymbols { file, names } => Some(format!(
                "{}'s `#if` directives read {}, which the build may define or not",
                file.display(),
                names.join(", ")
            )),
            FoldRefusal::UnexpectedParseRoot { file } => Some(format!(
                "the Compile item {} parsed to something borzoi didn't expect (a bug)",
                file.display()
            )),
        }
    }
}

/// Why the project's language version may not be the one its build checks at,
/// as the end of a sentence.
fn lang_version_doubt_phrase(doubt: &LangVersionDoubt) -> String {
    match doubt {
        LangVersionDoubt::Provenance(cause) => format!(
            "I can't trust this project's LangVersion: it depends on {}",
            untrusted_cause_phrase(cause)
        ),
        LangVersionDoubt::Refused(refusal) => format!(
            "the build checks it at no language version: {}",
            refusal.message()
        ),
        LangVersionDoubt::FeatureSwitch(route) => format!(
            "the build may switch a language feature on or off apart from LangVersion, through {}",
            feature_switch_route_phrase(route)
        ),
    }
}

/// How the build may pass a feature switch, as the end of a sentence.
fn feature_switch_route_phrase(route: &FeatureSwitchRoute) -> String {
    match route {
        FeatureSwitchRoute::Untrusted { carrier, cause } => format!(
            "`$({carrier})`, which I can't trust: it depends on {}",
            untrusted_cause_phrase(cause)
        ),
        FeatureSwitchRoute::Flags { carrier, value } => format!(
            "`$({carrier})` (`{value}`), which holds more than switches known to leave the \
             language alone"
        ),
        FeatureSwitchRoute::TargetWrite { carrier } => {
            format!("a target that writes `$({carrier})` before the compiler is run")
        }
        FeatureSwitchRoute::Item { item } => format!("`{item}` items, each a feature turned off"),
        FeatureSwitchRoute::Hidden(cause) => untrusted_cause_phrase(cause),
    }
}

/// What an untrusted property's value rests on, as the end of a sentence. The
/// SDK writes `LangVersion` itself after the project body, so a cause can sit
/// on a gate the user never wrote; naming it is what tells them whether
/// pinning `LangVersion` can help.
pub(crate) fn untrusted_cause_phrase(cause: &UntrustedCause) -> String {
    match cause {
        UntrustedCause::UndefinedProperty {
            name,
            hidden_by: None,
        } => format!(
            "`$({name})`, which is undefined when I evaluate the project but may be set in a \
             real build"
        ),
        UntrustedCause::UndefinedProperty {
            name,
            hidden_by: Some(hidden_by),
        } => format!(
            "`$({name})`, which is unset as far as I can see, but an earlier part of the build \
             I couldn't see into may set it; that part depends on {}",
            untrusted_cause_phrase(hidden_by)
        ),
        UntrustedCause::Unmodelled(text) => format!("`{text}`, which I can't evaluate"),
        UntrustedCause::SdkPackageInput => {
            "a value the SDK computes from package inputs I don't model".to_string()
        }
        UntrustedCause::Unentered(what) => format!("content I couldn't read: {what}"),
        UntrustedCause::Refused { name } => {
            format!("`$({name})`, which the project sets to a value I can't compute")
        }
        UntrustedCause::Rejected(rejection) => render_rejection_cause(&rejection.cause),
    }
}

/// What the Compile-order fold has most recently done for a project.
///
/// Three-valued because "no fold has run since the inputs changed" is not
/// "the fold succeeded". Collapsing them either re-reports a stale refusal
/// against a project that has since been fixed, or silently claims a project
/// folds when nothing has tried — the absent-versus-unread confusion this
/// codebase keeps paying for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldOutcome<'a> {
    /// The most recent fold succeeded.
    Succeeded,
    /// The most recent fold refused, for this reason.
    Refused(&'a FoldRefusal),
    /// No fold has run since this project's inputs last changed. Nothing is
    /// claimed either way — see [`deferrals`], which declines to speak rather
    /// than guess.
    Unknown,
}

/// Every capability the LSP declines for this project, with its causes. Empty
/// exactly when the project is fully usable.
///
/// This is the predicate the deciding consumers call, so a project that defers
/// is a project that has something to report, by construction rather than by
/// discipline.
///
/// **Cost.** A project that declines nothing returns without rendering
/// anything: both arms are behind their flag. Only a *declining* project pays,
/// and then proportionally to its recorded causes — which is why the dedup is
/// set-backed rather than a quadratic scan, since [`crate::server`] calls this
/// after every dispatched message.
///
/// `fold` is what the Compile-order fold most recently did. It can only *add* a
/// deferral: the fold never succeeds on an evaluation this function already
/// declines. [`FoldOutcome::Unknown`] adds nothing — see
/// [`fold_verdict_known`] for why the *caller* must also decline to clear a
/// previous message on it.
pub fn deferrals(eval: ProjectEvaluation<'_>, fold: FoldOutcome<'_>) -> Vec<Deferral> {
    let mut out = Vec::new();

    let fold_declined_on_evaluation = evaluation_declines_project_fold(eval);
    let (parsed, defines) = match eval {
        ProjectEvaluation::Failed => {
            return vec![Deferral::new(
                DeferredCapability::ProjectFold,
                DeclineStage::Evaluation,
                [
                    "the project file could not be evaluated at all (see its own diagnostics)"
                        .to_string(),
                ],
            )];
        }
        ProjectEvaluation::Evaluated {
            parsed, defines, ..
        } => (parsed, defines),
    };
    // The evaluator's own define causes; the outer-build cause, which it does
    // not record, is `outer_build_cause`'s, for a discard of any kind.
    //
    // Not claimed: that a discard is explained where the evaluator doubts the
    // defines itself and holds the reference list `Uncertain`. Both served
    // verdicts then carry the evaluator's doubt, not the discard, and the
    // clauses state only the evaluator's causes.
    let define_causes = || -> Vec<String> {
        match defines {
            Verdict::Unknown(DefinesUnknown::Evaluation(causes)) => {
                causes.iter().map(render_define_cause).collect()
            }
            Verdict::Unknown(DefinesUnknown::Incomplete { cause, .. }) => {
                vec![render_framework_defines_unknown(cause)]
            }
            Verdict::Unknown(DefinesUnknown::SeveralFrameworks) => {
                vec![SEVERAL_FRAMEWORKS.to_string()]
            }
            Verdict::Unknown(DefinesUnknown::NotRestored(doubt)) => {
                vec![render_restore_doubt(doubt)]
            }
            Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded) | Verdict::Certain(_) => {
                Vec::new()
            }
        }
    };

    if fold_declined_on_evaluation {
        // The condition uncertainties come first: they name the gated Compile
        // item, which is the most actionable thing we can say. The define
        // causes decline nothing here on their own, but they are why a file's
        // `#if` symbols may be wrong too.
        //
        // The outer-build cause leads when present, because in that case the
        // evaluator records *nothing*: `workspace::discarded_inner_build` raises
        // the flags directly, so without it this clause would say "no specific
        // cause was recorded" about a reason we know exactly.
        let causes = outer_build_cause(eval).into_iter().chain(
            parsed
                .compile_condition_uncertainties
                .iter()
                .map(render_condition_uncertainty)
                .chain(
                    parsed
                        .compile_item_uncertainties
                        .iter()
                        .map(render_compile_cause),
                )
                .chain(define_causes()),
        );
        out.push(Deferral::new(
            DeferredCapability::ProjectFold,
            DeclineStage::Evaluation,
            causes,
        ));
    } else if let Some(cause) = match fold {
        FoldOutcome::Refused(refusal) => refusal.cause(),
        FoldOutcome::Succeeded | FoldOutcome::Unknown => None,
    } {
        // The evaluation was fine but the fold still refused, on a fact only
        // reading the sources could reveal. Same lost capability, so the same
        // deferral — the user does not care which stage declined. A file that
        // asks about an undecided symbol was refused for the defines' causes.
        let why = match fold {
            FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { .. }) => define_causes(),
            _ => Vec::new(),
        };
        out.push(Deferral::new(
            DeferredCapability::ProjectFold,
            DeclineStage::Fold,
            std::iter::once(cause).chain(why),
        ));
    }

    if eval.drops_reference_edges() {
        // This axis has no cause channel of its own in `borzoi-msbuild` — it is
        // raised at a dozen sites, none of which record one, and
        // `not_an_inner_build` is not an evaluator flag at all. The best we can
        // do is borrow the Compile axis's *structural* causes: an import or SDK
        // we couldn't follow is a genuine reason the reference list can't be
        // trusted (it could have carried `<ProjectReference>` mutations), and
        // one of those sites raises both axes together.
        //
        // Sound but possibly incomplete: if the reference axis was additionally
        // raised by an item-pass site of its own (a `Remove`, an unevaluable
        // Include) while a structural Compile cause also exists, we show the
        // structural one and not the item-pass one. Every phrase shown is true;
        // the list may be short. Giving the axis its own cause channel in
        // `borzoi-msbuild`, as the Compile and define axes have, is what would
        // close that — see `docs/fsproj-deferral-message-plan.md`.
        //
        // With no structural cause at all, `Causes::Unrecorded` states the
        // absence rather than inventing one.
        let causes = outer_build_cause(eval).into_iter().chain(
            parsed
                .compile_item_uncertainties
                .iter()
                .filter(|cause| explains_dropped_references(&cause.kind))
                .map(render_compile_cause),
        );
        out.push(Deferral::new(
            DeferredCapability::ProjectReferenceEdges,
            DeclineStage::Evaluation,
            causes,
        ));
    }

    // The report is the entry project's own.
    if eval.may_lack_reference_edges(true) {
        // A dropped `Include` records no cause of its own beyond that one was
        // dropped; an inexact reference names itself and its metadata.
        let dropped = eval
            .list_may_lack_references()
            .then(|| {
                "the evaluator dropped a <ProjectReference> it reached under a gate or value it \
                 could not decide"
                    .to_string()
            })
            .into_iter();
        // A reference in doubt by its own metadata names itself. Beside that,
        // each that the transitive policy cuts to an output borzoi cannot
        // follow alone names itself too, and a policy that is not known is
        // told once, for the project: resolving the metadata would settle
        // neither.
        let inexact = eval.inexact_references(true);
        let main = |item: &ResolvedItem| crate::workspace::compile_edge_kind(item, true);
        let own = inexact.iter().filter(|item| !main(item).exact);
        let by_policy: Vec<_> = inexact
            .iter()
            .filter(|item| main(item).edge == Some(crate::project_graph::EdgeKind::Full))
            .collect();
        let policy: Vec<String> = match eval.transitive_policy() {
            crate::workspace::TransitivePolicy::On => by_policy
                .into_iter()
                .filter_map(|item| {
                    let how_read = read_only_whole(item)?;
                    Some(format!(
                        "the <ProjectReference> to {} is to {OUTPUT_ALONE} (the project sets \
                         DisableTransitiveProjectReferences), where {how_read}",
                        item.include.display(),
                    ))
                })
                .collect(),
            crate::workspace::TransitivePolicy::Off => Vec::new(),
            crate::workspace::TransitivePolicy::Unknown if by_policy.is_empty() => Vec::new(),
            crate::workspace::TransitivePolicy::Unknown => vec![
                "the project's DisableTransitiveProjectReferences, which borzoi cannot tell is \
                 on or off when the build reads it"
                    .to_string(),
            ],
        };
        out.push(Deferral::new(
            DeferredCapability::CompleteReferenceSet,
            DeclineStage::Evaluation,
            dropped
                .chain(own.map(|item| render_inexact_reference(item)))
                .chain(policy),
        ));
    }

    out
}

/// What a reference is to, where the build takes less through it than borzoi
/// can.
const OUTPUT_ALONE: &str = "a project that is not F# whose own output alone the build references";

/// Why borzoi cannot follow `item`'s output without what the project
/// references: `None` for an F# project, whose output it can.
fn read_only_whole(item: &ResolvedItem) -> Option<&'static str> {
    match crate::project_graph::classify(&item.include) {
        crate::project_graph::ProjectKind::FSharp => None,
        crate::project_graph::ProjectKind::CSharp => {
            Some("borzoi reads a C# project only with its references")
        }
        crate::project_graph::ProjectKind::Other => Some("borzoi reads no project of its kind"),
    }
}

/// Why a kept reference's compile contribution is not known: the reference,
/// and the metadata it turns on. Derived from the classifier
/// (`workspace::compile_edge_kind`), as the entry project's own report reads
/// it. Every setting that is itself in doubt is named, whether or not the
/// others are too: one that, alone on a plain reference to an F# project,
/// leaves the contribution inexact. So two known settings each enough to make
/// it inexact are both named, and a `PrivateAssets` an entry edge does not
/// read is not. An unknown metadatum is named where resolving it, with the
/// rest as they are, could change what the reference contributes, so one a
/// known filter already decides is not.
fn render_inexact_reference(item: &borzoi_msbuild::ResolvedItem) -> String {
    use borzoi_msbuild::{ItemMetadataValue, ResolvedItem};
    type Field = fn(&mut ResolvedItem) -> &mut ItemMetadataValue;
    let fields: [(&str, Field, &[&str]); 5] = [
        (
            "ReferenceOutputAssembly",
            |item| &mut item.reference_output_assembly,
            &["true", "false"],
        ),
        (
            "IncludeAssets",
            |item| &mut item.include_assets,
            &["compile", "runtime"],
        ),
        (
            "ExcludeAssets",
            |item| &mut item.exclude_assets,
            &["compile", "runtime"],
        ),
        (
            "PrivateAssets",
            |item| &mut item.private_assets,
            &["compile", "runtime"],
        ),
        (
            "OutputItemType",
            |item| &mut item.output_item_type,
            &["Analyzer", "Reference"],
        ),
    ];
    let original = crate::workspace::compile_edge_kind(item, true);
    // Whether the value this reference holds for `field`, alone on a plain
    // reference to an F# project, leaves the contribution inexact.
    let in_doubt = |field: Field| {
        let mut probe = ResolvedItem {
            include: item.include.with_extension("fsproj"),
            reference_output_assembly: ItemMetadataValue::ABSENT,
            exclude_assets: ItemMetadataValue::ABSENT,
            include_assets: ItemMetadataValue::ABSENT,
            private_assets: ItemMetadataValue::ABSENT,
            output_item_type: ItemMetadataValue::ABSENT,
            unmodelled_reference_metadata: false,
            ..item.clone()
        };
        *field(&mut probe) = field(&mut item.clone()).clone();
        !crate::workspace::compile_edge_kind(&probe, true).exact
    };
    let what: Vec<&str> = fields
        .into_iter()
        .filter(|(_, field, values)| {
            let mut probe = item.clone();
            if !matches!(field(&mut probe), ItemMetadataValue::Unknown) {
                return false;
            }
            let verdicts: Vec<_> = std::iter::once(ItemMetadataValue::ABSENT)
                .chain(values.iter().map(|v| ItemMetadataValue::known(*v)))
                .map(|value| {
                    let mut probe = item.clone();
                    *field(&mut probe) = value;
                    crate::workspace::compile_edge_kind(&probe, true)
                })
                .collect();
            // Named where resolving it could change the verdict: its
            // resolutions disagree, or agree on a verdict the unresolved
            // reference does not reach (a blocked C# entry edge is dropped
            // whatever `ReferenceOutputAssembly` holds, but resolving it
            // settles whether the drop is exact).
            verdicts.windows(2).any(|pair| pair[0] != pair[1]) || verdicts[0] != original
        })
        .map(|(name, _, _)| name)
        .collect();
    let mut parts = Vec::new();
    if !what.is_empty() {
        parts.push(format!(
            "metadata the evaluator could not resolve ({})",
            what.join(", ")
        ));
    }
    if item.unmodelled_reference_metadata {
        parts.push("P2P metadata borzoi does not model".to_string());
    }
    // A known metadatum is named where it is itself in doubt.
    let matters = in_doubt;
    if let ItemMetadataValue::Known(Some(v)) = &item.reference_output_assembly
        && matters(|item| &mut item.reference_output_assembly)
    {
        match crate::workspace::nuget_keeps_reference(v) {
            None => parts.push(format!(
                "ReferenceOutputAssembly={v:?}, which borzoi cannot read as NuGet's restore does"
            )),
            Some(kept) if kept != (borzoi_msbuild::msbuild_boolean(v) == Some(true)) => {
                parts.push(format!(
                    "ReferenceOutputAssembly=\"{v}\", which the build and NuGet's restore \
                     read apart"
                ));
            }
            Some(_) => {}
        }
    }
    let unread_lists: Vec<String> = [
        ("IncludeAssets", (|item| &mut item.include_assets) as Field),
        ("ExcludeAssets", |item| &mut item.exclude_assets),
        ("PrivateAssets", |item| &mut item.private_assets),
    ]
    .into_iter()
    .filter_map(|(name, field)| {
        let mut probe = item.clone();
        let ItemMetadataValue::Known(Some(v)) = field(&mut probe) else {
            return None;
        };
        let why = if !v.is_ascii() {
            "a token outside ASCII"
        } else if crate::workspace::holds_escape(v) {
            "an escape NuGet's restore decodes again"
        } else {
            return None;
        };
        matters(field).then(|| format!("{name}: {why}"))
    })
    .collect();
    if !unread_lists.is_empty() {
        parts.push(format!(
            "asset lists borzoi cannot read as NuGet does ({})",
            unread_lists.join("; ")
        ));
    }
    if let ItemMetadataValue::Known(Some(v)) = &item.include_assets
        && v.split(';').all(|token| token.trim().is_empty())
        && matters(|item| &mut item.include_assets)
    {
        parts.push(format!(
            "IncludeAssets=\"{v}\", which names no asset kind: NuGet's restore reads it as its \
             default, every asset, so what flows through the reference may be more than borzoi \
             follows"
        ));
    }
    if let ItemMetadataValue::Known(Some(v)) = &item.output_item_type
        && matters(|item| &mut item.output_item_type)
    {
        parts.push(format!(
            "OutputItemType=\"{v}\", whose items may add its output to the compiler's \
             references"
        ));
    }
    // A C# target is followed only with its whole subtree, and a target of
    // another kind not at all, so where the build references its output
    // alone the env can follow nothing. Said only where that is exactly what the build references
    // through it: the same reference to an F# project, whatever its
    // `OutputItemType` may add to the output, is an exact `OutputOnly`.
    let as_fsharp = ResolvedItem {
        include: item.include.with_extension("fsproj"),
        output_item_type: ItemMetadataValue::ABSENT,
        ..item.clone()
    };
    let as_fsharp = crate::workspace::compile_edge_kind(&as_fsharp, true);
    if let Some(how_read) = read_only_whole(item)
        && as_fsharp.exact
        && as_fsharp.edge == Some(crate::project_graph::EdgeKind::OutputOnly)
    {
        parts.push(format!("{OUTPUT_ALONE}, where {how_read}"));
    }
    if parts.is_empty() {
        parts.push("metadata the evaluator could not resolve".to_string());
    }
    format!(
        "the <ProjectReference> to {} turns on {}",
        item.include.display(),
        parts.join(" and ")
    )
}

/// Whether the Compile-order fold's verdict is knowable from current state.
///
/// `false` exactly when the evaluation is clean and the fold outcome is
/// [`FoldOutcome::Unknown`]: nothing has folded since the inputs changed, so we
/// can say neither that the fold is declined nor that it is fine.
///
/// The asymmetry is deliberate. An evaluation-level decline is knowable without
/// folding, so it settles the question on its own; only the *silence* is
/// uninformative.
pub fn fold_verdict_known(eval: ProjectEvaluation<'_>, fold: FoldOutcome<'_>) -> bool {
    !matches!(fold, FoldOutcome::Unknown) || evaluation_declines_project_fold(eval)
}

/// A refresh's account of a project: what may be *said*, and what is *known*.
///
/// The two differ exactly when a fold verdict is carried forward. Carrying it
/// is what stops a still-declined project flickering to silence and re-toasting
/// the moment anything folds — but a carried verdict describes inputs that have
/// since changed, so it must never be *stated* as though it were current. A
/// structural edit that fixes an unreadable Compile item while introducing an
/// uncertain `<ProjectReference>` would otherwise send a fresh toast still
/// naming the file it just removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciled {
    stated: Vec<Deferral>,
    record: Vec<Deferral>,
}

impl Reconciled {
    /// What the current state actually knows — the only thing fit to render.
    pub fn stated(&self) -> &[Deferral] {
        &self.stated
    }

    /// What we know *including* claims we cannot presently re-derive. Compare
    /// this against the previous refresh's record to decide whether anything
    /// changed; it is deliberately not shown to anyone.
    pub fn record(&self) -> &[Deferral] {
        &self.record
    }

    /// The record, for storing as the next refresh's `previous`.
    pub fn into_record(self) -> Vec<Deferral> {
        self.record
    }
}

/// Reconcile this refresh's freshly-computed deferrals against what was last
/// known, keeping any claim the current state cannot make.
///
/// Only [`DeferredCapability::ProjectFold`] is ever unknowable — every other
/// capability is decided by the evaluation alone, which is always in hand. So a
/// project that has not folded still *publishes* its known losses (a dropped
/// `<ProjectReference>` edge set is a fact about the evaluation), while its
/// previously-reported fold verdict is retained for comparison only.
///
/// Handling this per capability rather than per project is what stops two
/// independent facts being conflated: skipping the whole report on an unknown
/// fold hid known reference-edge losses until an unrelated request happened to
/// fold the project, and let an evaluation-level *recovery* go unrecorded, so
/// reintroducing the same problem was deduped away as "already reported".
pub fn reconcile(
    fresh: Vec<Deferral>,
    previous: &[Deferral],
    eval: ProjectEvaluation<'_>,
    fold: FoldOutcome<'_>,
) -> Reconciled {
    if fold_verdict_known(eval, fold) {
        return Reconciled {
            record: fresh.clone(),
            stated: fresh,
        };
    }
    debug_assert!(
        !fresh
            .iter()
            .any(|d| d.capability() == DeferredCapability::ProjectFold),
        "an unknowable fold cannot have produced a ProjectFold deferral"
    );
    let mut record = fresh.clone();
    if let Some(prev) = previous.iter().find(|d| {
        // Only a *fold-stage* verdict is unknowable and therefore carried. An
        // evaluation-caused one was just recomputed from the same evaluation
        // that is in hand — its absence now is a recovery, and dropping it is
        // the point.
        d.capability() == DeferredCapability::ProjectFold && d.stage() == DeclineStage::Fold
    }) {
        // Fold deferrals lead, as they do in `deferrals`: the lost capability is
        // the broader one.
        record.insert(0, prev.clone());
    }
    Reconciled {
        stated: fresh,
        record,
    }
}

/// Whether a reconciled pair still carries an unknowable fold verdict — i.e.
/// whether `record` holds a `ProjectFold` claim that `stated` could not make.
///
/// The caller-side companion to [`fold_verdict_known`], for a caller holding the
/// reconciliation output rather than the inputs.
pub fn fold_verdict_known_for(record: &[Deferral], stated: &[Deferral]) -> bool {
    let carried = record
        .iter()
        .any(|d| d.capability() == DeferredCapability::ProjectFold)
        && !stated
            .iter()
            .any(|d| d.capability() == DeferredCapability::ProjectFold);
    !carried
}

/// Whether the *evaluation* alone declines the Compile-order fold — the gate
/// `semantic::build_parses` applies before it reads any source. Defined in terms
/// of [`deferrals`] so that a project which declines here always has a message,
/// and vice versa.
///
/// Defines the evaluator doubts do not decline here: they cost only a project
/// with a file that asks about an undecided symbol, which the fold finds
/// ([`FoldRefusal::UndecidedSymbols`]). A discarded inner build does decline,
/// since its Compile list is no build's either.
///
/// A `false` here is not "the fold will succeed": the fold has later exits of
/// its own, which it reports as a [`FoldRefusal`] and which [`deferrals`] folds
/// into the same capability.
pub fn evaluation_declines_project_fold(eval: ProjectEvaluation<'_>) -> bool {
    match eval {
        ProjectEvaluation::Failed => true,
        ProjectEvaluation::Evaluated {
            parsed, defines, ..
        } => {
            parsed.items_uncertain
                || matches!(
                    defines,
                    Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded)
                )
        }
    }
}

/// The editor message for a project's deferrals, or `None` when there are none.
///
/// Pure: the caller owns the dedup-per-session and the sending.
pub fn deferral_message(project: &Path, deferrals: &[Deferral]) -> Option<String> {
    if deferrals.is_empty() {
        return None;
    }
    let name = project
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| project.display().to_string());

    let body = deferrals
        .iter()
        .map(Deferral::clause)
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!("{name}: {body}"))
}

/// Why the evaluation served is pass 1 in place of an inner build, when it is
/// and a served verdict says so.
///
/// `workspace::discarded_inner_build` raises the uncertainty flags directly and
/// records no evaluator cause — a document that opts `TargetFramework` out of
/// the globals decides every `'$(TargetFramework)' == …` gate perfectly cleanly,
/// so there is nothing to diagnose. The reason is nonetheless known, and it
/// explains *both* capabilities this evaluation loses.
///
/// Where `not_an_inner_build` is set it is known exactly, and phrased around
/// the **unhonoured TFM selection**, not around multi-targeting: the trigger is
/// `<Project TreatAsLocalProperty="TargetFramework">` overwriting the TFM we
/// seed, which a *single*-target project can do just as well. Saying "this
/// project multi-targets" there would be a confidently wrong explanation,
/// which is worse than the stated absence it replaced.
///
/// Otherwise the pass was discarded because the project's target frameworks
/// could not be read, or the seeded pass failed to parse, and the sentence
/// names both, as nothing here says which; pass 1 then *may* be the outer
/// build (where the TFMs could not be read, there may be one build only),
/// so the sentence says no more. It is read from the served verdicts, so it
/// is stated only where one of them is `InnerBuildDiscarded`: where the
/// evaluator doubts the defines itself and holds the reference list
/// `Uncertain`, its doubt is what they carry, and the discard is not stated.
fn outer_build_cause(eval: ProjectEvaluation<'_>) -> Option<String> {
    match eval {
        ProjectEvaluation::Evaluated {
            not_an_inner_build: true,
            ..
        } => Some(
            "this project opts `TargetFramework` out of the build globals \
             (`TreatAsLocalProperty`), so it overwrites the target framework I select and \
             no evaluation of it is the build that actually runs"
                .to_string(),
        ),
        ProjectEvaluation::Evaluated {
            defines,
            references,
            ..
        } if matches!(
            defines,
            Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded)
        ) || matches!(
            references,
            Verdict::Unknown(ReferencesUnknown::InnerBuildDiscarded)
        ) =>
        {
            Some(
                "no inner build of this project could be served (I could not read which \
                 target framework its build runs under from its `TargetFramework` and \
                 `TargetFrameworks` properties, or its evaluation under the one I chose \
                 failed), so the evaluation I have may be its outer build rather than the \
                 build that compiles it"
                    .to_string(),
            )
        }
        _ => None,
    }
}

/// Whether a Compile cause is *also* evidence about the `<ProjectReference>`
/// list — a construct whose content never entered the walk, and which could
/// therefore have carried reference mutations we never saw. Used to borrow the
/// Compile axis's causes for the reference axis, which records none of its own.
///
/// Both halves delegate to `borzoi-msbuild`'s own definitions
/// ([`borzoi_msbuild::DiagnosticKind::hides_unseen_content`],
/// [`borzoi_msbuild::StructuralCompileItemUncertainty::hides_project_references`])
/// rather than restating them. Restating is not merely fragile here, it is
/// wrong: a local "every structural cause counts" would include
/// `UnsupportedChoose`, which the evaluator deliberately exempts because it
/// scans a `<Choose>`'s branches for reference mutations itself. A Compile-only
/// `<Choose>` alongside an unrelated `<ProjectReference Remove>` would then be
/// named as the reason for a drop it did not cause — a confidently wrong
/// explanation, which is worse than the stated absence it displaced.
fn explains_dropped_references(kind: &CompileItemUncertaintyCauseKind) -> bool {
    match kind {
        CompileItemUncertaintyCauseKind::Structural(structural) => {
            structural.hides_project_references()
        }
        CompileItemUncertaintyCauseKind::Diagnostic(kind) => kind.hides_unseen_content(),
        // A stale value read by a Compile item decides that item, not the
        // reference list.
        CompileItemUncertaintyCauseKind::StaleValue { .. } => false,
    }
}

/// Append the origin to a cause phrase. `Buffer` reads naturally without it —
/// the message already names the project — while `Imported` is worth saying,
/// because the user will not find the construct in the file they opened.
fn with_origin(text: String, origin: &DiagnosticOrigin) -> String {
    match origin {
        DiagnosticOrigin::Buffer => text,
        DiagnosticOrigin::Imported => format!("{text}, in an imported file"),
    }
}

fn render_condition_uncertainty(u: &CompileConditionUncertainty) -> String {
    let text = match &u.reason {
        CompileConditionReason::UndefinedProperties(names) => format!(
            "a Compile item gated on `{}`, which reads undefined propert{} {}",
            u.condition,
            if names.len() == 1 { "y" } else { "ies" },
            names
                .iter()
                .map(|n| format!("$({n})"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CompileConditionReason::Unsupported => format!(
            "a Compile item gated on a condition I can't evaluate: `{}`",
            u.condition
        ),
    };
    with_origin(text, &u.origin)
}

fn render_compile_cause(cause: &CompileItemUncertaintyCause) -> String {
    let text = match &cause.kind {
        CompileItemUncertaintyCauseKind::Diagnostic(kind) => render_diagnostic_kind(kind),
        CompileItemUncertaintyCauseKind::Structural(structural) => render_structural(structural),
        CompileItemUncertaintyCauseKind::StaleValue {
            reference,
            hidden_by,
        } => format!(
            "a Compile item reading `{reference}`, a value set before a part of the build I \
             couldn't see into, which may rewrite it; that part depends on {}",
            untrusted_cause_phrase(hidden_by)
        ),
    };
    with_origin(text, &cause.origin)
}

fn render_framework_defines_unknown(cause: &FrameworkDefinesUnknown) -> String {
    let why = match cause {
        FrameworkDefinesUnknown::TargetPlatform => {
            "the project targets a platform, and I don't model the symbols the SDK adds for one"
                .to_string()
        }
        FrameworkDefinesUnknown::OlderSdk => {
            "I only work out the framework symbols that SDK 10 and later add".to_string()
        }
        FrameworkDefinesUnknown::CompileOrder => {
            "the project may compile, or run another of the SDK's build steps, before the SDK \
             adds its framework symbols"
                .to_string()
        }
        FrameworkDefinesUnknown::Arrangement(arrangement) => render_arrangement(arrangement),
        FrameworkDefinesUnknown::Input { name } => format!(
            "the SDK works its framework symbols out from `{name}`, whose value I can't be sure of"
        ),
    };
    format!("some `#if` symbols may be missing: {why}")
}

fn render_arrangement(arrangement: &ProjectArrangement) -> String {
    let does = match &arrangement.what {
        Arrangement::ImportsOfSdk => "imports the SDK's files in an order of its own".to_string(),
        Arrangement::InitialTargets => "names `InitialTargets`".to_string(),
        Arrangement::OrderProperty { name } => {
            format!("may set `{name}`, by which the SDK orders its build steps")
        }
        Arrangement::ReplacesTarget { name } => {
            format!("replaces the SDK's build step `{name}`")
        }
        Arrangement::EarlyTarget { name } => format!(
            "has a build step, `{name}`, that may run before the SDK adds its framework symbols \
             and does more than set properties and items"
        ),
    };
    let file = arrangement.file.display();
    format!("`{file}` {does}, so I can't be sure of the order of the build")
}

fn render_restore_doubt(doubt: &RestoreDoubt) -> String {
    let ending = "; `dotnet restore` may put that right";
    let (why, ending) = match doubt {
        RestoreDoubt::Missing { of, file } if of == file => {
            (format!("`{}` is not restored", of.display()), ending)
        }
        RestoreDoubt::Missing { of, file } => (
            format!(
                "`{}` is not restored: there is no `{}`",
                of.display(),
                file.display()
            ),
            ending,
        ),
        RestoreDoubt::Failed { of } => (
            format!("the last restore of `{}` failed", of.display()),
            ending,
        ),
        RestoreDoubt::Elsewhere { of } => (
            format!(
                "the last restore beside `{}` was of another project",
                of.display()
            ),
            ending,
        ),
        RestoreDoubt::Framework { of } => (
            format!(
                "`{}` was last restored for other target frameworks",
                of.display()
            ),
            ending,
        ),
        RestoreDoubt::Package { of, id } => (
            format!(
                "`{}` was last restored with another version of the package `{id}`, with other \
                 assets of it, or without it",
                of.display()
            ),
            ending,
        ),
        RestoreDoubt::Reference { of, to } => (
            format!(
                "`{}` was last restored without its present reference to `{}`, or with one it no \
                 longer has",
                of.display(),
                to.display()
            ),
            ending,
        ),
        RestoreDoubt::PackageFile { of, file } => (
            format!(
                "`{}` has a package whose `{}` is missing",
                of.display(),
                file.display()
            ),
            ending,
        ),
        RestoreDoubt::Unreadable { of, file } => (
            format!(
                "I can't tell from `{}` whether `{}` is restored",
                file.display(),
                of.display()
            ),
            "",
        ),
        RestoreDoubt::Unknown { of } => (
            format!(
                "I'm not sure what packages and projects `{}` references, so can't tell whether \
                 it is restored",
                of.display()
            ),
            "",
        ),
    };
    format!("a package may add or take away `#if` symbols: {why}{ending}")
}

const SEVERAL_FRAMEWORKS: &str = "I don't work out the `#if` symbols of a project that sets \
     `TargetFrameworks`";

fn render_define_cause(cause: &DefineConstantsUncertaintyCause) -> String {
    use DefineConstantsUncertaintyCauseKind as Kind;
    // These name their file themselves.
    let origin = match &cause.kind {
        Kind::DefineInputInTarget { .. } | Kind::CompilerRunOutsideSdk { .. } => {
            &DiagnosticOrigin::Buffer
        }
        _ => &cause.origin,
    };
    let why = match &cause.kind {
        DefineConstantsUncertaintyCauseKind::Diagnostic(kind) => render_diagnostic_kind(kind),
        DefineConstantsUncertaintyCauseKind::HiddenContent(hidden) => format!(
            "part of the build I couldn't see into may set them; that part depends on {}",
            untrusted_cause_phrase(hidden)
        ),
        DefineConstantsUncertaintyCauseKind::DiagnosticTracingDisabled => {
            "`DisableDiagnosticTracing` is or may be on, and the SDK then rewrites \
             `DefineConstants` in a build step I don't run"
                .to_string()
        }
        DefineConstantsUncertaintyCauseKind::DefineTargetsUnread => {
            "I don't know what this SDK's build adds to `DefineConstants` for the target framework"
                .to_string()
        }
        DefineConstantsUncertaintyCauseKind::DefineTargetsMissing => {
            "I don't find the build steps by which the SDK adds to `DefineConstants` (does the \
             project set `TargetFrameworks`?)"
                .to_string()
        }
        DefineConstantsUncertaintyCauseKind::DefineInputInTarget { name, file } => format!(
            "a build step in `{}` may change `{name}`, which the SDK's own \
             `DefineConstants` steps use",
            file.display()
        ),
        DefineConstantsUncertaintyCauseKind::CompilerRunOutsideSdk { file } => format!(
            "a build step in `{}` runs the F# compiler itself, with symbols of its own",
            file.display()
        ),
        DefineConstantsUncertaintyCauseKind::ResponseFile { path } => format!(
            "`dotnet build` takes more options from `{}`, which I don't read",
            path.display()
        ),
    };
    with_origin(format!("the `#if` symbols may be wrong: {why}"), origin)
}

pub(crate) fn render_structural(structural: &StructuralCompileItemUncertainty) -> String {
    match structural {
        StructuralCompileItemUncertainty::ProjectSdkUnsupported { sdk } => format!(
            "the project's SDK `{sdk}` couldn't be resolved, so its default items are unknown"
        ),
        StructuralCompileItemUncertainty::ExplicitSdkUnsupported { sdk } => {
            format!("an `<Import Sdk=\"{sdk}\">` whose SDK couldn't be resolved")
        }
        StructuralCompileItemUncertainty::SdkImportProjectUnresolved { sdk, project } => format!(
            "an `<Import Sdk=\"{sdk}\" Project=\"{project}\">` whose Project path didn't resolve"
        ),
        StructuralCompileItemUncertainty::ImportProjectUnresolved { project } => {
            format!("an `<Import Project=\"{project}\">` I couldn't resolve to one definite file")
        }
        StructuralCompileItemUncertainty::UnsupportedChoose => {
            "a `<Choose>` block I couldn't evaluate, which may add Compile items".to_string()
        }
        StructuralCompileItemUncertainty::DirectoryBuildImportUndecided { project, .. } => {
            format!("an import of `{project}` I couldn't decide, so I can't tell what it adds")
        }
        StructuralCompileItemUncertainty::GlobalOptOutUndecided { attribute } => format!(
            "a `TreatAsLocalProperty=\"{attribute}\"` I couldn't decide, which may let the \
             project change a property I evaluate it under"
        ),
    }
}

/// Render one evaluator diagnostic as a cause phrase.
///
/// Wildcard-free on purpose: a new [`DiagnosticKind`] in `borzoi-msbuild` must
/// fail to compile here rather than reach a user as an unexplained silence.
fn render_diagnostic_kind(kind: &DiagnosticKind) -> String {
    match kind {
        DiagnosticKind::UnresolvedImport { path } => {
            format!("an `<Import Project=\"{path}\">` that was never followed")
        }
        DiagnosticKind::ImportFailed { path, reason } => format!(
            "an `<Import>` of {} that couldn't be read ({})",
            path.display(),
            render_import_fail(reason)
        ),
        DiagnosticKind::UnsupportedConstruct { element } => {
            format!("a `<{element}>` element I don't evaluate")
        }
        DiagnosticKind::UnsupportedGlob { pattern } => {
            format!("a wildcard include `{pattern}` I don't expand")
        }
        DiagnosticKind::GlobDeclined { include, reason } => {
            format!(
                "a wildcard include `{include}` whose MSBuild expansion I can't reproduce: {reason}"
            )
        }
        DiagnosticKind::UndefinedProperty { name } => {
            format!("`$({name})` isn't defined anywhere I can see")
        }
        DiagnosticKind::UnsupportedPropertyExpression { expression } => {
            format!("a property expression I can't evaluate: `{expression}`")
        }
        DiagnosticKind::PathAdjustmentUndecided { value } => {
            format!(
                "a value, `{value}`, whose backslashes MSBuild may rewrite as slashes depending on \
                 which directories exist where it runs"
            )
        }
        DiagnosticKind::UnresolvedItemReference { reference } => {
            format!("an item reference I can't expand: `{reference}`")
        }
        DiagnosticKind::UnresolvedMetadataReference { reference } => {
            format!("an item-metadata reference I can't expand: `{reference}`")
        }
        DiagnosticKind::UnsupportedCondition { condition } => {
            format!("a condition I can't evaluate: `{condition}`")
        }
        DiagnosticKind::UnsupportedItemOperation { operation } => {
            format!("an item operation I don't apply: `{operation}`")
        }
        DiagnosticKind::StrandedUpdatePrefix { update, fragment } => format!(
            "a `<Compile Update=\"{update}\">` that MSBuild applies out of order (it stops \
             batching at `{fragment}`)"
        ),
        DiagnosticKind::UnmodelledUpdateBatch { update } => format!(
            "a `<Compile Update=\"{update}\">` that MSBuild may apply out of order (I don't \
             follow how it batches `Update`s)"
        ),
        DiagnosticKind::SdkNotFound { name } => {
            format!("the SDK `{name}` isn't installed where I can find it")
        }
        DiagnosticKind::SdkVersionNotSatisfied {
            name,
            spec: _,
            available,
        } => format!(
            "no installed `{name}` satisfies the version constraint in scope (found: {})",
            if available.is_empty() {
                "none".to_string()
            } else {
                available
                    .iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
        DiagnosticKind::SdkResolutionUnsupported { name, reason } => {
            format!("the SDK `{name}` resolves in a way I can't reproduce exactly ({reason})")
        }
        DiagnosticKind::SdkResolverAbsent { name } => {
            format!("the SDK `{name}`, which I couldn't resolve because SDK discovery failed")
        }
        DiagnosticKind::ImplicitImportPresent { path, kind } => format!(
            "a {} at {} that I don't follow",
            match kind {
                ImplicitImportKind::DirectoryBuildProps => "Directory.Build.props",
                ImplicitImportKind::DirectoryBuildTargets => "Directory.Build.targets",
                ImplicitImportKind::DirectoryPackagesProps => "Directory.Packages.props",
            },
            path.display()
        ),
        DiagnosticKind::Rejected { cause } => render_rejection_cause(cause),
    }
}

/// Wildcard-free for the same reason as [`render_diagnostic_kind`].
fn render_rejection_cause(cause: &RejectionCause) -> String {
    match cause {
        RejectionCause::Import { project, why } => {
            let why = match why {
                UnloadableImport::NoPath => "no path".to_string(),
                UnloadableImport::Failed(reason) => render_import_fail(reason),
            };
            format!(
                "an `<Import>` of `{project}` that loads nothing ({why}), so MSBuild rejects \
                 the whole project"
            )
        }
        RejectionCause::LoadTime(error) => format!(
            "{}, which MSBuild refuses when it loads the file, so MSBuild rejects the whole \
             project",
            crate::fsproj_diagnostics::load_time_error_text(error)
        ),
    }
}

/// Wildcard-free for the same reason as [`render_diagnostic_kind`].
fn render_import_fail(reason: &ImportFailReason) -> String {
    match reason {
        ImportFailReason::NotFound => "no such file".to_string(),
        ImportFailReason::DepthLimit { depth } => {
            format!("imports nested more than {depth} deep")
        }
        ImportFailReason::MalformedXml { message } => format!("malformed XML: {message}"),
        ImportFailReason::Io { message } => message.clone(),
    }
}

#[cfg(test)]
mod tests;
