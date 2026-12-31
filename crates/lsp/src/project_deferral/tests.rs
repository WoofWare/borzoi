//! Tests for [`super`].
//!
//! The load-bearing ones are the two properties in [`properties`]: *no silent
//! deferral* (anything that declines a capability produces a message) and *no
//! false alarm* (anything that declines nothing produces none). Everything else
//! checks that individual causes render usefully — that they name the thing the
//! user has to go and fix, rather than restating that something went wrong.

use super::*;
use crate::workspace::ServedBuild;
use borzoi_msbuild::ProjectReferencesUnknown;
use borzoi_msbuild::{
    CompileConditionReason, CompileConditionUncertainty, CompileItemUncertaintyCause,
    CompileItemUncertaintyCauseKind, DefineConstantsUncertaintyCause,
    DefineConstantsUncertaintyCauseKind, DiagnosticKind, DiagnosticOrigin, ImplicitImportKind,
    ImportFailReason, ParsedProject, StructuralCompileItemUncertainty,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A `ParsedProject` with every axis certain, produced by the real evaluator
/// rather than a struct literal — so it stays valid as fields are added, and so
/// the "nothing deferred" baseline is one the evaluator actually emits.
fn certain_project() -> ParsedProject {
    let parsed = borzoi_msbuild::parse_fsproj(
        &borzoi_msbuild::ProjectFile::buffer(
            Path::new("/w/Demo.fsproj"),
            r#"<Project><ItemGroup><Compile Include="A.fs" /></ItemGroup></Project>"#,
        )
        .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &HashMap::new(),
    )
    .expect("the baseline project parses");
    assert!(
        deferrals(evaluated(&parsed), FoldOutcome::Unknown).is_empty(),
        "the baseline must defer nothing, or every test below is measuring the baseline"
    );
    parsed
}

/// The evaluated arm as the workspace builds it for an ordinary (inner-build)
/// project whose defines and references are certain. `not_an_inner_build` gets
/// its own tests below.
fn evaluated(parsed: &ParsedProject) -> ProjectEvaluation<'_> {
    evaluated_as(parsed, Served::default())
}

/// What a test sets of the served build's verdicts, which the workspace forms
/// apart from the evaluation (`workspace::EvaluatedProject`): the define
/// causes when the evaluator doubts the defines, the evaluator's reference
/// verdict, and which build the evaluation is served as.
#[derive(Debug, Clone, Copy, Default)]
struct Served<'a> {
    defines: Option<&'a [DefineConstantsUncertaintyCause]>,
    /// The evaluator's reference verdict, when the test states one.
    references: Option<Verdict<&'a [ResolvedItem], ProjectReferencesUnknown<'a>>>,
    /// The document may overwrite its `TargetFramework`, so its pass 1 is
    /// served in place of an inner build (which `inner_build_discarded` then
    /// need not say).
    not_an_inner_build: bool,
    /// Pass 1 is served in place of an inner build.
    inner_build_discarded: bool,
}

/// The evaluator's verdict on a reference list it doubts.
const UNCERTAIN: Option<Verdict<&'static [ResolvedItem], ProjectReferencesUnknown<'static>>> =
    Some(Verdict::Unknown(ProjectReferencesUnknown::Uncertain));

/// The evaluator's verdict on the baseline's empty reference list, where an
/// `Include` it dropped may run.
const INCOMPLETE: Option<Verdict<&'static [ResolvedItem], ProjectReferencesUnknown<'static>>> =
    Some(Verdict::Unknown(ProjectReferencesUnknown::Incomplete {
        retained: &[],
    }));

/// The evaluator's verdict on a reference list it commits to.
fn certain(
    items: &[ResolvedItem],
) -> Option<Verdict<&[ResolvedItem], ProjectReferencesUnknown<'_>>> {
    Some(Verdict::Certain(items))
}

/// The evaluated arm as production forms it
/// (`workspace::served_evaluation_for_tests`).
fn evaluated_as<'a>(parsed: &'a ParsedProject, served: Served<'a>) -> ProjectEvaluation<'a> {
    let build = if served.not_an_inner_build || served.inner_build_discarded {
        ServedBuild::Discarded {
            not_an_inner_build: served.not_an_inner_build,
            tfm_unknown: false,
        }
    } else {
        ServedBuild::Inner { chosen_tfm: None }
    };
    crate::workspace::served_evaluation_for_tests(parsed, served.defines, served.references, &build)
}

fn compile_cause(kind: CompileItemUncertaintyCauseKind) -> CompileItemUncertaintyCause {
    CompileItemUncertaintyCause {
        kind,
        span: 0..1,
        origin: DiagnosticOrigin::Buffer,
    }
}

fn message_for(parsed: &ParsedProject) -> Option<String> {
    message_for_as(parsed, Served::default())
}

fn message_for_as(parsed: &ParsedProject, served: Served<'_>) -> Option<String> {
    deferral_message(
        Path::new("/w/Demo.fsproj"),
        &deferrals(evaluated_as(parsed, served), FoldOutcome::Unknown),
    )
}

// ---------------------------------------------------------------------------
// The properties
// ---------------------------------------------------------------------------

mod properties {
    use super::*;
    use proptest::prelude::*;

    /// The cause vocabulary, as values. One per variant of each cause enum,
    /// with payloads chosen to be recognisable in rendered text.
    ///
    /// A missing variant here costs *coverage*, not soundness: the renderers
    /// are wildcard-free, so a new `borzoi-msbuild` variant is already a
    /// compile error in `super`. `every_diagnostic_kind_has_a_sample` pins the
    /// count so the omission is at least noticed at the same time.
    fn diagnostic_kinds() -> Vec<DiagnosticKind> {
        vec![
            DiagnosticKind::UnresolvedImport {
                path: "$(Nope)/a.props".to_string(),
            },
            DiagnosticKind::ImportFailed {
                path: PathBuf::from("/w/missing.props"),
                reason: ImportFailReason::NotFound,
            },
            DiagnosticKind::ImportFailed {
                path: PathBuf::from("/w/deep.props"),
                reason: ImportFailReason::DepthLimit { depth: 64 },
            },
            DiagnosticKind::ImportFailed {
                path: PathBuf::from("/w/bad.props"),
                reason: ImportFailReason::MalformedXml {
                    message: "unexpected token".to_string(),
                },
            },
            DiagnosticKind::ImportFailed {
                path: PathBuf::from("/w/locked.props"),
                reason: ImportFailReason::Io {
                    message: "permission denied".to_string(),
                },
            },
            DiagnosticKind::UnsupportedConstruct {
                element: "UsingTask".to_string(),
            },
            DiagnosticKind::UnsupportedGlob {
                pattern: "src/**/*.fs".to_string(),
            },
            DiagnosticKind::UndefinedProperty {
                name: "TargetFramework".to_string(),
            },
            DiagnosticKind::UnsupportedPropertyExpression {
                expression: "$([System.IO.Path]::Combine(a, b))".to_string(),
            },
            DiagnosticKind::UnresolvedItemReference {
                reference: "@(Compile)".to_string(),
            },
            DiagnosticKind::UnresolvedMetadataReference {
                reference: "%(Identity)".to_string(),
            },
            DiagnosticKind::UnsupportedCondition {
                condition: "Exists($([MSBuild]::GetPathOfFileAbove('x')))".to_string(),
            },
            DiagnosticKind::UnsupportedItemOperation {
                operation: "Remove".to_string(),
            },
            DiagnosticKind::SdkNotFound {
                name: "Microsoft.Build.NoTargets/1.0.80".to_string(),
            },
            DiagnosticKind::SdkVersionNotSatisfied {
                name: "Microsoft.NET.Sdk".to_string(),
                spec: borzoi_msbuild::VersionSpec::with_version(
                    borzoi_msbuild::SdkVersion::parse("10.0.100").expect("a parseable version"),
                    borzoi_msbuild::RollForward::Disable,
                    false,
                ),
                available: vec![
                    borzoi_msbuild::SdkVersion::parse("9.0.100").expect("a parseable version"),
                ],
            },
            DiagnosticKind::SdkResolutionUnsupported {
                name: "Microsoft.NET.Sdk.WorkloadAutoImportPropsLocator".to_string(),
                reason: "workload set installed".to_string(),
            },
            DiagnosticKind::SdkResolverAbsent {
                name: "Microsoft.NET.Sdk".to_string(),
            },
            DiagnosticKind::ImplicitImportPresent {
                path: PathBuf::from("/w/Directory.Packages.props"),
                kind: ImplicitImportKind::DirectoryPackagesProps,
            },
        ]
    }

    fn structural_causes() -> Vec<StructuralCompileItemUncertainty> {
        vec![
            StructuralCompileItemUncertainty::ProjectSdkUnsupported {
                sdk: "Microsoft.NET.Sdk".to_string(),
            },
            StructuralCompileItemUncertainty::ExplicitSdkUnsupported {
                sdk: "My.Sdk".to_string(),
            },
            StructuralCompileItemUncertainty::SdkImportProjectUnresolved {
                sdk: "My.Sdk".to_string(),
                project: "$(Nope).props".to_string(),
            },
            StructuralCompileItemUncertainty::ImportProjectUnresolved {
                project: "$(Nope)/a.props".to_string(),
            },
            StructuralCompileItemUncertainty::UnsupportedChoose,
        ]
    }

    /// Every cause the evaluator can hand us, as the flat list the strategies
    /// index into.
    fn all_compile_causes() -> Vec<CompileItemUncertaintyCauseKind> {
        diagnostic_kinds()
            .into_iter()
            .map(CompileItemUncertaintyCauseKind::Diagnostic)
            .chain(
                structural_causes()
                    .into_iter()
                    .map(CompileItemUncertaintyCauseKind::Structural),
            )
            .collect()
    }

    /// A `ParsedProject` built by mutating the certain baseline: an arbitrary
    /// combination of the three flags the LSP reads and arbitrary cause
    /// vectors drawn from the real vocabulary.
    ///
    /// Mutating a real evaluator output rather than synthesising a literal
    /// keeps every *other* field consistent, and means the generator does not
    /// silently stop covering a field the evaluator later starts setting.
    /// An evaluation, with the evaluator's define causes (when it doubts the
    /// defines), its reference verdict, and which build it is served as:
    /// every verdict the evaluator publishes, crossed with every served-build
    /// state [`crate::workspace::ServedBuild`] can represent.
    type Arb = (
        ParsedProject,
        Option<Vec<DefineConstantsUncertaintyCause>>,
        Option<Verdict<&'static [ResolvedItem], ProjectReferencesUnknown<'static>>>,
        ArbBuild,
    );

    /// The served-build states `workspace::ServedBuild` can represent: an
    /// inner build, pass 1 kept in place of one, and pass 1 of a document that
    /// may overwrite its `TargetFramework` (only ever a discarded pass).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ArbBuild {
        Inner,
        Discarded,
        NotAnInnerBuild,
    }

    fn served(arb: &Arb) -> Served<'_> {
        Served {
            defines: arb.1.as_deref(),
            references: arb.2,
            not_an_inner_build: arb.3 == ArbBuild::NotAnInnerBuild,
            inner_build_discarded: arb.3 == ArbBuild::Discarded,
        }
    }

    fn arb_project() -> impl Strategy<Value = Arb> {
        let causes = all_compile_causes();
        let n_causes = causes.len();
        (
            any::<bool>(),
            any::<bool>(),
            proptest::collection::vec(0..n_causes, 0..6),
            proptest::collection::vec(0..n_causes, 0..3),
            proptest::collection::vec(any::<bool>(), 0..3),
            any::<bool>(),
            prop_oneof![Just(None), Just(UNCERTAIN), Just(INCOMPLETE)],
            prop_oneof![
                Just(ArbBuild::Inner),
                Just(ArbBuild::Discarded),
                Just(ArbBuild::NotAnInnerBuild),
            ],
        )
            .prop_map(
                move |(
                    items,
                    defines,
                    compile_idx,
                    define_idx,
                    cond_kinds,
                    imported,
                    references,
                    build,
                )| {
                    let mut parsed = certain_project();
                    let origin = if imported {
                        DiagnosticOrigin::Imported
                    } else {
                        DiagnosticOrigin::Buffer
                    };
                    // A discarded pass's Compile items are doubted where it is
                    // discarded (`workspace::discarded_inner_build`).
                    parsed.items_uncertain = items || build != ArbBuild::Inner;
                    parsed.compile_item_uncertainties = compile_idx
                        .into_iter()
                        .map(|i| CompileItemUncertaintyCause {
                            kind: causes[i].clone(),
                            span: 0..1,
                            origin: origin.clone(),
                        })
                        .collect();
                    let define_causes: Vec<DefineConstantsUncertaintyCause> = define_idx
                        .into_iter()
                        .filter_map(|i| {
                            let kind = match &causes[i] {
                                CompileItemUncertaintyCauseKind::Diagnostic(kind) => {
                                    DefineConstantsUncertaintyCauseKind::Diagnostic(kind.clone())
                                }
                                CompileItemUncertaintyCauseKind::Structural(structural) => {
                                    DefineConstantsUncertaintyCauseKind::HiddenContent(
                                        UntrustedCause::Unentered(format!("{structural:?}").into()),
                                    )
                                }
                                // The define axis has no stale arm.
                                CompileItemUncertaintyCauseKind::StaleValue { .. } => return None,
                            };
                            Some(DefineConstantsUncertaintyCause {
                                kind,
                                span: 0..1,
                                origin: origin.clone(),
                            })
                        })
                        .collect();
                    parsed.compile_condition_uncertainties = cond_kinds
                        .into_iter()
                        .map(|undefined| CompileConditionUncertainty {
                            condition: "'$(Foo)' == 'x'".to_string(),
                            reason: if undefined {
                                CompileConditionReason::UndefinedProperties(vec!["Foo".to_string()])
                            } else {
                                CompileConditionReason::Unsupported
                            },
                            span: 0..1,
                            origin: origin.clone(),
                        })
                        .collect();
                    (parsed, defines.then_some(define_causes), references, build)
                },
            )
    }

    proptest! {
        /// **No silent deferral.** If any capability is declined there is a
        /// message, and it is non-trivial: it names the project and says
        /// something about every declined capability. This is the property the
        /// pre-existing code violated on every real project in the census.
        #[test]
        fn a_declined_capability_always_produces_a_message(arb in arb_project()) {
            let ds = deferrals(evaluated_as(&arb.0, served(&arb)), FoldOutcome::Unknown);
            let message = deferral_message(Path::new("/w/Demo.fsproj"), &ds);
            prop_assert_eq!(!ds.is_empty(), message.is_some());
            if let Some(message) = message {
                prop_assert!(message.contains("Demo.fsproj"), "{}", message);
                for d in &ds {
                    prop_assert!(
                        message.contains(d.capability().consequence()),
                        "message omits {:?}: {}",
                        d.capability(),
                        message
                    );
                    // The head cause always survives the cap; an unrecorded
                    // one states its absence rather than saying nothing.
                    match d.causes() {
                        Causes::Recorded(causes) =>
                            prop_assert!(message.contains(&causes[0]), "{}", message),
                        Causes::Unrecorded =>
                            prop_assert!(message.contains("no specific cause"), "{}", message),
                    }
                }
            }
        }

        /// **No cause list is ever empty**, whatever the evaluator recorded —
        /// so "why" is always answerable, even for the axes that record
        /// nothing.
        #[test]
        fn every_deferral_names_at_least_one_cause(arb in arb_project()) {
            for d in deferrals(evaluated_as(&arb.0, served(&arb)), FoldOutcome::Unknown) {
                // Recorded means non-empty, and every phrase says something.
                if let Causes::Recorded(causes) = d.causes() {
                    prop_assert!(!causes.is_empty());
                    prop_assert!(causes.iter().all(|c| !c.trim().is_empty()));
                }
                prop_assert!(!d.causes().render().trim().is_empty());
            }
        }

        /// **The deciding predicate and the reported capability are one fact.**
        /// `semantic::build_parses` calls `evaluation_declines_project_fold`; if
        /// it could disagree with the `ProjectFold` deferral the message would go
        /// back to being decorative.
        #[test]
        fn the_fold_predicate_agrees_with_the_reported_capability(arb in arb_project()) {
            let eval = evaluated_as(&arb.0, served(&arb));
            prop_assert_eq!(
                evaluation_declines_project_fold(eval),
                deferrals(eval, FoldOutcome::Unknown)
                    .iter()
                    .any(|d| d.capability() == DeferredCapability::ProjectFold)
            );
            // …and that predicate is exactly the flags the fold reads before
            // any file: the Compile items and a discarded pass.
            prop_assert_eq!(
                evaluation_declines_project_fold(eval),
                arb.0.items_uncertain || arb.3 != ArbBuild::Inner
            );
        }

        /// **A discard says why** (#1180). Pass 1 kept in place of an inner
        /// build leads each clause it costs with its reason: the
        /// `TreatAsLocalProperty` wording where the document may overwrite
        /// its `TargetFramework`, otherwise the sentence that no inner build
        /// could be served, unless the evaluator's own doubt of both the
        /// defines and the references hides the discard. An inner build
        /// states neither.
        #[test]
        fn a_discard_leads_with_its_reason(arb in arb_project()) {
            const SENTENCE: &str = "no inner build of this project could be served";
            let ds = deferrals(evaluated_as(&arb.0, served(&arb)), FoldOutcome::Unknown);
            let hidden = arb.1.is_some() && arb.2 == UNCERTAIN;
            for d in &ds {
                let causes = d.causes().recorded();
                let head = causes.first().map(String::as_str).unwrap_or("");
                let mentions = |needle: &str| causes.iter().any(|c| c.contains(needle));
                match arb.3 {
                    ArbBuild::NotAnInnerBuild => {
                        prop_assert!(head.contains("TreatAsLocalProperty"), "{:?}", d);
                        prop_assert!(!mentions(SENTENCE), "{:?}", d);
                    }
                    ArbBuild::Discarded if !hidden => {
                        prop_assert!(head.contains(SENTENCE), "{:?}", d);
                        prop_assert_eq!(causes.iter().filter(|c| c.contains(SENTENCE)).count(), 1);
                    }
                    ArbBuild::Discarded | ArbBuild::Inner => {
                        prop_assert!(!mentions(SENTENCE), "{:?}", d);
                        prop_assert!(!mentions("TreatAsLocalProperty"), "{:?}", d);
                    }
                }
            }
            if arb.3 != ArbBuild::Inner {
                prop_assert!(!ds.is_empty());
            }
        }

        /// **No false alarm.** A project with none of the flags set says
        /// nothing, however many causes the evaluator recorded — SDK-tolerated
        /// causes are recorded without declining anything, and toasting them
        /// would make the message noise.
        #[test]
        fn recorded_causes_without_a_raised_flag_stay_quiet(arb in arb_project()) {
            // Certain defines and references carry no causes, so only the
            // Compile axis's recorded causes are left to stay quiet about.
            let mut parsed = arb.0;
            parsed.items_uncertain = false;
            prop_assert!(deferrals(evaluated(&parsed), FoldOutcome::Unknown).is_empty());
            prop_assert!(message_for(&parsed).is_none());
        }
    }

    /// Every cause renders to something that names the construct at fault. A
    /// renderer that dropped its payload would produce a message that is
    /// grammatical, plausible and useless.
    #[test]
    fn every_cause_names_its_payload() {
        let expectations: &[(CompileItemUncertaintyCauseKind, &[&str])] = &[
            (
                CompileItemUncertaintyCauseKind::Diagnostic(DiagnosticKind::UndefinedProperty {
                    name: "TargetFramework".to_string(),
                }),
                &["TargetFramework"],
            ),
            (
                CompileItemUncertaintyCauseKind::Diagnostic(DiagnosticKind::SdkNotFound {
                    name: "Microsoft.Build.NoTargets/1.0.80".to_string(),
                }),
                &["Microsoft.Build.NoTargets/1.0.80"],
            ),
            (
                CompileItemUncertaintyCauseKind::Diagnostic(DiagnosticKind::ImportFailed {
                    path: PathBuf::from("/w/missing.props"),
                    reason: ImportFailReason::NotFound,
                }),
                &["missing.props", "no such file"],
            ),
            (
                CompileItemUncertaintyCauseKind::Structural(
                    StructuralCompileItemUncertainty::ProjectSdkUnsupported {
                        sdk: "Microsoft.NET.Sdk".to_string(),
                    },
                ),
                &["Microsoft.NET.Sdk"],
            ),
            (
                CompileItemUncertaintyCauseKind::Structural(
                    StructuralCompileItemUncertainty::UnsupportedChoose,
                ),
                &["Choose"],
            ),
        ];
        for (kind, needles) in expectations {
            let rendered = super::super::render_compile_cause(&compile_cause(kind.clone()));
            for needle in *needles {
                assert!(
                    rendered.contains(needle),
                    "{kind:?} rendered as {rendered:?}, which omits {needle:?}"
                );
            }
        }
    }

    /// Each sampled cause renders to non-empty text with no leftover format
    /// placeholder — the cheap catch for a renderer that was added but left
    /// stubbed.
    #[test]
    fn every_sampled_cause_renders_non_empty() {
        for kind in all_compile_causes() {
            let rendered = super::super::render_compile_cause(&compile_cause(kind.clone()));
            assert!(!rendered.trim().is_empty(), "{kind:?} rendered as nothing");
            assert!(!rendered.contains("{}"), "{kind:?} → {rendered:?}");
        }
    }

    /// The sample list is coverage, not soundness (the renderers are
    /// wildcard-free), but a silently-shrinking sample list is still a loss.
    /// Bump this deliberately when `DiagnosticKind` grows — the compile error
    /// in `render_diagnostic_kind` is what will send you here.
    #[test]
    fn every_diagnostic_kind_has_a_sample() {
        const DIAGNOSTIC_KIND_VARIANTS: usize = 15;
        let distinct = diagnostic_kinds()
            .iter()
            .map(std::mem::discriminant)
            .collect::<std::collections::HashSet<_>>()
            .len();
        assert_eq!(
            distinct, DIAGNOSTIC_KIND_VARIANTS,
            "the sample list no longer covers every DiagnosticKind variant"
        );
    }
}

// ---------------------------------------------------------------------------
// Shape of the rendered message
// ---------------------------------------------------------------------------

#[test]
fn an_unevaluable_project_is_reported_rather_than_ignored() {
    let ds = deferrals(ProjectEvaluation::Failed, FoldOutcome::Unknown);
    let message = deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("failure is reported");
    assert!(message.contains("Demo.fsproj"), "{message}");
    assert!(message.contains("could not be evaluated"), "{message}");
    assert!(evaluation_declines_project_fold(ProjectEvaluation::Failed));
}

#[test]
fn a_fully_certain_project_says_nothing() {
    assert!(message_for(&certain_project()).is_none());
}

/// The census's actual top cause: a `Directory.Build.props` gate written with
/// `GetPathOfFileAbove`, which the evaluator can't reduce. Before this module
/// the project declined the fold and said nothing at all.
#[test]
fn the_census_shape_produces_an_actionable_message() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    parsed.compile_item_uncertainties = vec![compile_cause(
        CompileItemUncertaintyCauseKind::Diagnostic(DiagnosticKind::UnsupportedCondition {
            condition: "Exists($([MSBuild]::GetPathOfFileAbove('Directory.Build.props')))"
                .to_string(),
        }),
    )];
    let message = message_for(&parsed).expect("a declined fold is reported");
    assert!(message.contains("single-file analysis"), "{message}");
    assert!(message.contains("GetPathOfFileAbove"), "{message}");
}

#[test]
fn duplicate_causes_are_reported_once() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    let kind = CompileItemUncertaintyCauseKind::Diagnostic(DiagnosticKind::UndefinedProperty {
        name: "Foo".to_string(),
    });
    parsed.compile_item_uncertainties =
        vec![compile_cause(kind.clone()), compile_cause(kind.clone())];
    let ds = deferrals(evaluated(&parsed), FoldOutcome::Unknown);
    assert_eq!(ds[0].causes().recorded().len(), 1, "{:?}", ds[0].causes());
}

/// A capped list must say that it is capped. A silent truncation reads as a
/// complete list, which is the same failure mode as no message at all.
#[test]
fn the_cause_cap_states_its_residual() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    parsed.compile_item_uncertainties = (0..MAX_RENDERED_CAUSES + 4)
        .map(|i| {
            compile_cause(CompileItemUncertaintyCauseKind::Diagnostic(
                DiagnosticKind::UndefinedProperty {
                    name: format!("Prop{i}"),
                },
            ))
        })
        .collect();
    let message = message_for(&parsed).expect("a declined fold is reported");
    assert!(message.contains("(and 4 more)"), "{message}");
    assert!(message.contains("Prop0"), "{message}");
    assert!(
        !message.contains("Prop6"),
        "the cap should have elided the tail: {message}"
    );
}

#[test]
fn an_imported_cause_says_so() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    parsed.compile_item_uncertainties = vec![CompileItemUncertaintyCause {
        kind: CompileItemUncertaintyCauseKind::Diagnostic(DiagnosticKind::UndefinedProperty {
            name: "Foo".to_string(),
        }),
        span: 0..1,
        origin: DiagnosticOrigin::Imported,
    }];
    let message = message_for(&parsed).expect("a declined fold is reported");
    assert!(message.contains("in an imported file"), "{message}");
}

/// The message for a project whose fold was refused because a file reads `FOO`,
/// which the served defines leave undecided.
fn message_for_undecided_foo(parsed: &ParsedProject, served: Served<'_>) -> String {
    let refusal = FoldRefusal::UndecidedSymbols {
        file: PathBuf::from("/w/A.fs"),
        names: vec!["FOO".to_string()],
        added: None,
        sets: None,
    };
    let ds = deferrals(evaluated_as(parsed, served), FoldOutcome::Refused(&refusal));
    deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("a declined fold is reported")
}

/// Even when we know which symbols the project defines, the build may define
/// others. The message says where those could come from.
#[test]
fn the_message_says_what_else_may_define_a_symbol() {
    let value = |text: &str| borzoi_msbuild::PropertyRead::Value(text.to_string());
    let message = |added| {
        let refusal = FoldRefusal::UndecidedSymbols {
            file: PathBuf::from("/w/A.fs"),
            names: vec!["NET8_0".to_string()],
            added: Some(added),
            sets: None,
        };
        let parsed = certain_project();
        let ds = deferrals(
            evaluated_as(&parsed, Served::default()),
            FoldOutcome::Refused(&refusal),
        );
        deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("a declined fold is reported")
    };
    let of = |framework: &str, platform: &str| {
        borzoi_msbuild::BuildAddedSymbols::of_identifiers(&value(framework), &value(platform))
    };
    for (added, why) in [
        (
            of(".NETCoreApp", ""),
            "the .NET SDK and the F# compiler task add",
        ),
        (of(".NETCoreApp", " Device"), "TargetPlatformIdentifier"),
    ] {
        let message = message(added);
        for part in ["/w/A.fs", "NET8_0", why] {
            assert!(message.contains(part), "{part}: {message}");
        }
    }
}

/// Uncertain `#if` symbols decline nothing until a file reads one, and then
/// the message names the file, the symbol and why it is not known.
#[test]
fn define_uncertainty_declines_and_explains_only_where_a_file_asks() {
    let parsed = certain_project();
    let causes = vec![DefineConstantsUncertaintyCause {
        kind: DefineConstantsUncertaintyCauseKind::Diagnostic(DiagnosticKind::UndefinedProperty {
            name: "TargetFramework".to_string(),
        }),
        span: 0..1,
        origin: DiagnosticOrigin::Imported,
    }];
    let served = Served {
        defines: Some(&causes),
        ..Served::default()
    };
    let eval = evaluated_as(&parsed, served);
    assert!(!evaluation_declines_project_fold(eval));
    assert!(deferrals(eval, FoldOutcome::Succeeded).is_empty());
    let message = message_for_undecided_foo(&parsed, served);
    for part in ["#if", "/w/A.fs", "FOO", "TargetFramework"] {
        assert!(message.contains(part), "{part}: {message}");
    }
}

/// Content the evaluation could not see withdraws the `#if` symbols, and the
/// message names what it could not see.
#[test]
fn hidden_content_explains_a_define_withdrawal() {
    let parsed = certain_project();
    let causes = vec![DefineConstantsUncertaintyCause {
        kind: DefineConstantsUncertaintyCauseKind::HiddenContent(UntrustedCause::Unmodelled(
            "$([System.String]::IsNullOrWhiteSpace(''))".into(),
        )),
        span: 0..1,
        origin: DiagnosticOrigin::Imported,
    }];
    let served = Served {
        defines: Some(&causes),
        ..Served::default()
    };
    let message = message_for_undecided_foo(&parsed, served);
    assert!(message.contains("#if"), "{message}");
    assert!(message.contains("IsNullOrWhiteSpace"), "{message}");
}

/// The reference axis records no causes of its own at most of its sites. It
/// must still be reported — with a stated absence rather than a blank.
#[test]
fn a_causeless_reference_deferral_states_the_absence() {
    let parsed = certain_project();
    let served = Served {
        references: UNCERTAIN,
        ..Served::default()
    };
    let ds = deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 1);
    assert_eq!(
        ds[0].capability(),
        DeferredCapability::ProjectReferenceEdges
    );
    let message = message_for_as(&parsed, served).expect("a dropped edge set is reported");
    assert!(message.contains("<ProjectReference>"), "{message}");
    assert_eq!(ds[0].causes(), &Causes::Unrecorded);
    assert!(
        message.contains("no specific cause was recorded"),
        "{message}"
    );
}

/// Where the reference axis's cause *is* structural, it is the same construct
/// the Compile axis recorded, and saying so beats stating an absence.
#[test]
fn a_structural_reference_deferral_borrows_the_compile_cause() {
    let mut parsed = certain_project();
    parsed.compile_item_uncertainties = vec![
        compile_cause(CompileItemUncertaintyCauseKind::Diagnostic(
            DiagnosticKind::ImportFailed {
                path: PathBuf::from("/w/missing.props"),
                reason: ImportFailReason::NotFound,
            },
        )),
        // Not structural: a bare undefined property hides no import, so it is
        // not evidence about the reference list.
        compile_cause(CompileItemUncertaintyCauseKind::Diagnostic(
            DiagnosticKind::UndefinedProperty {
                name: "Irrelevant".to_string(),
            },
        )),
    ];
    let ds = deferrals(
        evaluated_as(
            &parsed,
            Served {
                references: UNCERTAIN,
                ..Served::default()
            },
        ),
        FoldOutcome::Unknown,
    );
    let refs = ds
        .iter()
        .find(|d| d.capability() == DeferredCapability::ProjectReferenceEdges)
        .expect("the reference axis is reported");
    assert_eq!(refs.causes().recorded().len(), 1, "{:?}", refs.causes());
    assert!(refs.causes().recorded()[0].contains("missing.props"));
}

#[test]
fn both_capabilities_are_reported_together() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    parsed.compile_item_uncertainties =
        vec![compile_cause(CompileItemUncertaintyCauseKind::Structural(
            StructuralCompileItemUncertainty::ImportProjectUnresolved {
                project: "$(Nope)/a.props".to_string(),
            },
        ))];
    let message = message_for_as(
        &parsed,
        Served {
            references: UNCERTAIN,
            ..Served::default()
        },
    )
    .expect("both are reported");
    assert!(message.contains("single-file analysis"), "{message}");
    assert!(message.contains("<ProjectReference>"), "{message}");
}

/// A Compile-only `<Choose>` is **not** evidence about the reference list: the
/// evaluator descends a `<Choose>`'s still-possible branches looking for
/// reference mutations, and deliberately leaves `project_references_uncertain`
/// alone for it. Borrowing it anyway would name an innocent construct as the
/// reason edges were dropped — a confidently wrong explanation, which is worse
/// than the stated absence it displaced.
#[test]
fn a_compile_only_choose_is_not_blamed_for_dropped_edges() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    // Both axes doubted, but by *independent* causes: the `<Choose>` explains
    // the Compile set only, and whatever doubted the references recorded
    // nothing.
    parsed.compile_item_uncertainties =
        vec![compile_cause(CompileItemUncertaintyCauseKind::Structural(
            StructuralCompileItemUncertainty::UnsupportedChoose,
        ))];
    let ds = deferrals(
        evaluated_as(
            &parsed,
            Served {
                references: UNCERTAIN,
                ..Served::default()
            },
        ),
        FoldOutcome::Unknown,
    );
    let refs = ds
        .iter()
        .find(|d| d.capability() == DeferredCapability::ProjectReferenceEdges)
        .expect("the reference axis is reported");
    assert_eq!(
        refs.causes(),
        &Causes::Unrecorded,
        "a Compile-only <Choose> must not be offered as the reason"
    );
    // …while the Compile axis, which it *does* explain, still names it.
    let fold = ds
        .iter()
        .find(|d| d.capability() == DeferredCapability::ProjectFold)
        .expect("the fold is reported");
    assert!(fold.causes().recorded()[0].contains("Choose"));
}

// ---------------------------------------------------------------------------
// The two declines the first cut of this module could not see
// ---------------------------------------------------------------------------

/// `workspace::references_suppressed` drops edges for the outer dispatch build
/// of a multi-targeted project — and *nothing in the evaluation flags it*, so a
/// verdict read off `ParsedProject` alone reports nothing while the assembly env
/// loses its references. Carrying `not_an_inner_build` in the evaluation is what
/// keeps the two in step.
#[test]
fn the_outer_dispatch_build_reports_its_dropped_edges() {
    let parsed = certain_project();
    assert!(
        !evaluated(&parsed).drops_reference_edges(),
        "the point of this case is that the evaluation flags nothing"
    );
    let eval = evaluated_as(
        &parsed,
        Served {
            not_an_inner_build: true,
            ..Served::default()
        },
    );
    assert!(eval.drops_reference_edges());
    // The served defines are withheld for the same reason, so the fold is
    // declined beside the edges.
    let ds = deferrals(eval, FoldOutcome::Unknown);
    let capabilities: Vec<_> = ds.iter().map(Deferral::capability).collect();
    assert_eq!(
        capabilities,
        [
            DeferredCapability::ProjectFold,
            DeferredCapability::ProjectReferenceEdges
        ],
        "{ds:?}"
    );
    let message =
        deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("dropped edges are reported");
    assert!(message.contains("<ProjectReference>"), "{message}");
}

/// …and the graph predicates agree with the reported ones on every
/// combination, because there is only one predicate for each: dropped edges,
/// and a kept list that may lack edges (#1181). The two never both hold: a
/// dropped list says more.
#[test]
fn the_edge_verdict_and_the_reported_capability_are_one_fact() {
    let parsed = certain_project();
    for uncertain in [false, true] {
        for incomplete in [false, true] {
            for outer in [false, true] {
                let references = if uncertain {
                    UNCERTAIN
                } else if incomplete {
                    INCOMPLETE
                } else {
                    None
                };
                let eval = evaluated_as(
                    &parsed,
                    Served {
                        references,
                        not_an_inner_build: outer,
                        ..Served::default()
                    },
                );
                let reported = deferrals(eval, FoldOutcome::Unknown);
                let case = format!("uncertain={uncertain} incomplete={incomplete} outer={outer}");
                assert_eq!(
                    eval.drops_reference_edges(),
                    reported
                        .iter()
                        .any(|d| d.capability() == DeferredCapability::ProjectReferenceEdges),
                    "{case}"
                );
                assert_eq!(
                    eval.may_lack_reference_edges(true),
                    reported
                        .iter()
                        .any(|d| d.capability() == DeferredCapability::CompleteReferenceSet),
                    "{case}"
                );
                assert!(
                    !(eval.drops_reference_edges() && eval.may_lack_reference_edges(true)),
                    "{case}"
                );
                assert_eq!(
                    eval.may_lack_reference_edges(true),
                    incomplete && !uncertain && !outer,
                    "{case}"
                );
            }
        }
    }
}

/// A kept reference list that may lack references the build has costs the
/// assembly env its completeness, not its edges, and the message says that,
/// not that the edges were dropped (#1181).
#[test]
fn an_incomplete_reference_list_is_reported_as_incomplete() {
    let parsed = certain_project();
    let served = Served {
        references: INCOMPLETE,
        ..Served::default()
    };
    let ds = deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert_eq!(ds[0].capability(), DeferredCapability::CompleteReferenceSet);
    let message = message_for_as(&parsed, served).expect("an incomplete list is reported");
    assert!(message.contains("may lack"), "{message}");
    assert!(!message.contains("ignoring"), "{message}");
}

/// The fold has exits of its own, reached only after the evaluation gate passed
/// — a Compile item that isn't on disk, a parser panic, an F# 8 shape straddle.
/// Each declines exactly the capability the evaluation-caused refusal declines,
/// so each must produce the same message with its own reason.
#[test]
fn a_fold_stage_refusal_is_reported_with_its_own_reason() {
    let parsed = certain_project();
    let cases: &[(FoldRefusal, &str)] = &[
        (
            FoldRefusal::UnreadableCompileItem {
                file: PathBuf::from("/w/Gone.fs"),
            },
            "Gone.fs",
        ),
        (
            FoldRefusal::ParserPanic {
                file: PathBuf::from("/w/Boom.fs"),
            },
            "Boom.fs",
        ),
        (
            FoldRefusal::LanguageVersionShape {
                file: PathBuf::from("/w/Straddle.fs"),
                cause: LangVersionDoubt::Provenance(UntrustedCause::SdkPackageInput),
            },
            "Straddle.fs",
        ),
        (
            FoldRefusal::UnexpectedParseRoot {
                file: PathBuf::from("/w/Odd.fs"),
            },
            "Odd.fs",
        ),
    ];
    for (refusal, needle) in cases {
        let ds = deferrals(evaluated(&parsed), FoldOutcome::Refused(refusal));
        assert_eq!(ds.len(), 1, "{refusal:?}: {ds:?}");
        assert_eq!(ds[0].capability(), DeferredCapability::ProjectFold);
        let message =
            deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("a fold refusal is reported");
        assert!(
            message.contains(needle),
            "{refusal:?} must name the file: {message}"
        );
        assert!(message.contains("single-file analysis"), "{message}");
    }
}

/// The evaluation-caused arm adds nothing: it is the same decline
/// `deferrals` already explains from the evaluation, and reporting it twice
/// would bury the actual cause under a restatement.
#[test]
fn the_evaluation_caused_fold_refusal_does_not_double_report() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    parsed.compile_item_uncertainties =
        vec![compile_cause(CompileItemUncertaintyCauseKind::Structural(
            StructuralCompileItemUncertainty::UnsupportedChoose,
        ))];
    let ds = deferrals(
        evaluated(&parsed),
        FoldOutcome::Refused(&FoldRefusal::ProjectEvaluation),
    );
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert_eq!(ds[0].causes().recorded().len(), 1, "{:?}", ds[0].causes());
    assert!(ds[0].causes().recorded()[0].contains("Choose"));
}

/// A fold that did not refuse says nothing extra.
#[test]
fn a_successful_fold_adds_no_deferral() {
    let parsed = certain_project();
    assert!(deferrals(evaluated(&parsed), FoldOutcome::Unknown).is_empty());
}

/// A recorded fold outcome describes the inputs it ran on. When those change,
/// the outcome is [`FoldOutcome::Unknown`] — a third state, not a synonym for
/// success — and a clean evaluation paired with it is *not* a licence to say
/// "nothing is wrong".
///
/// Getting this wrong reads badly in both directions: treating Unknown as
/// success clears a still-valid message and re-sends it the moment anything
/// folds, and treating it as failure re-reports a problem that may already be
/// fixed. [`reconcile`] is what acts on it — per capability, so that an
/// unknowable *fold* never suppresses a known reference-edge loss.
#[test]
fn an_unknown_fold_makes_no_claim_about_a_clean_project() {
    let parsed = certain_project();
    let eval = evaluated(&parsed);
    assert!(deferrals(eval, FoldOutcome::Unknown).is_empty());
    assert!(
        !fold_verdict_known(eval, FoldOutcome::Unknown),
        "an empty deferral list from an unfolded project must not clear a message"
    );
    // A fold that has actually run does speak, either way.
    assert!(fold_verdict_known(eval, FoldOutcome::Succeeded));
    assert!(fold_verdict_known(
        eval,
        FoldOutcome::Refused(&FoldRefusal::ParserPanic {
            file: PathBuf::from("/w/A.fs")
        })
    ));
}

/// …but an evaluation-level decline is knowable without folding, so it is
/// always reported. Only the *silence* is untrustworthy.
#[test]
fn an_unknown_fold_still_reports_what_the_evaluation_declines() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    parsed.compile_item_uncertainties =
        vec![compile_cause(CompileItemUncertaintyCauseKind::Structural(
            StructuralCompileItemUncertainty::UnsupportedChoose,
        ))];
    let eval = evaluated(&parsed);
    assert!(
        fold_verdict_known(eval, FoldOutcome::Unknown),
        "an evaluation-level decline needs no fold to be certain of"
    );
    assert!(!deferrals(eval, FoldOutcome::Unknown).is_empty());
}

/// An unknowable fold must not suppress what the evaluation *does* know. A
/// dropped `<ProjectReference>` edge set is a fact about the evaluation alone,
/// so it publishes immediately rather than waiting for some unrelated request
/// to happen to fold the project.
#[test]
fn an_unknown_fold_still_publishes_a_known_reference_loss() {
    let parsed = certain_project();
    // Only the references doubted: the defines are certain, so the fold's
    // verdict really is unknowable, and reconciliation must not take the
    // early return a known fold verdict takes.
    let eval = evaluated_as(
        &parsed,
        Served {
            references: UNCERTAIN,
            ..Served::default()
        },
    );
    assert!(!fold_verdict_known(eval, FoldOutcome::Unknown));
    let fresh = deferrals(eval, FoldOutcome::Unknown);
    assert_eq!(fresh.len(), 1);
    assert_eq!(
        fresh[0].capability(),
        DeferredCapability::ProjectReferenceEdges
    );
    let reconciled = reconcile(fresh.clone(), &[], eval, FoldOutcome::Unknown);
    assert_eq!(
        reconciled.stated(),
        fresh,
        "the known loss must survive reconciliation"
    );
}

/// …and an unknowable fold carries the *previous* fold verdict forward, so a
/// still-declined project keeps saying so rather than flickering to silence and
/// re-toasting the moment anything folds.
#[test]
fn an_unknown_fold_carries_the_previous_verdict_forward() {
    let parsed = certain_project();
    let eval = evaluated(&parsed);
    let previously = deferrals(
        eval,
        FoldOutcome::Refused(&FoldRefusal::UnreadableCompileItem {
            file: PathBuf::from("/w/Gone.fs"),
        }),
    );
    assert_eq!(previously.len(), 1);

    let reconciled = reconcile(
        deferrals(eval, FoldOutcome::Unknown),
        &previously,
        eval,
        FoldOutcome::Unknown,
    );
    assert_eq!(
        reconciled.record(),
        previously,
        "the verdict is retained for comparison"
    );
    assert!(
        reconciled.stated().is_empty(),
        "…but not restated: it describes inputs that have since changed"
    );

    // A fold that *has* run overrides it in both directions.
    assert!(
        reconcile(
            deferrals(eval, FoldOutcome::Succeeded),
            &previously,
            eval,
            FoldOutcome::Succeeded
        )
        .record()
        .is_empty(),
        "a successful fold clears the carried-forward verdict"
    );
}

/// An **evaluation-level** recovery is known without folding, so it clears its
/// own record even while the fold verdict stays unknown. Otherwise
/// reintroducing the same project problem would be deduped away as "already
/// reported".
#[test]
fn an_evaluation_recovery_clears_its_record_under_an_unknown_fold() {
    let mut broken = certain_project();
    broken.items_uncertain = true;
    broken.compile_item_uncertainties =
        vec![compile_cause(CompileItemUncertaintyCauseKind::Structural(
            StructuralCompileItemUncertainty::UnsupportedChoose,
        ))];
    let previously = deferrals(evaluated(&broken), FoldOutcome::Unknown);
    assert_eq!(previously.len(), 1);

    // The project is fixed; nothing has folded the fixed version yet.
    let fixed = certain_project();
    let reconciled = reconcile(
        deferrals(evaluated(&fixed), FoldOutcome::Unknown),
        &previously,
        evaluated(&fixed),
        FoldOutcome::Unknown,
    );
    assert!(
        reconciled.record().is_empty(),
        "an evaluation-level recovery needs no fold to be certain of: {reconciled:?}"
    );
}

/// The outer-dispatch-build reason is *known* — it is the very fact
/// `ProjectEvaluation` carries — so it must be stated rather than reported as an
/// absence. Nothing in the evaluator records a cause for it (a multi-targeted
/// document decides `'$(TargetFramework)' == ''` perfectly cleanly), which is
/// exactly why it would otherwise fall through to `Causes::Unrecorded`.
#[test]
fn the_outer_dispatch_build_states_its_reason() {
    let parsed = certain_project();
    let ds = deferrals(
        evaluated_as(
            &parsed,
            Served {
                not_an_inner_build: true,
                ..Served::default()
            },
        ),
        FoldOutcome::Unknown,
    );
    // Both capabilities, each stating the one known reason.
    assert_eq!(ds.len(), 2, "{ds:?}");
    for deferral in &ds {
        let causes = deferral.causes().recorded();
        assert_eq!(causes.len(), 1, "{causes:?}");
        assert!(causes[0].contains("TreatAsLocalProperty"), "{}", causes[0]);
        // Phrased around the unhonoured TFM selection, because the trigger is
        // not multi-targeting: a single-target project opting
        // `TargetFramework` out sets the same flag, and "this project
        // multi-targets" would be a confidently wrong explanation there.
        assert!(!causes[0].contains("multi-target"), "{}", causes[0]);
    }
}

/// `evaluation_declines_project_fold` is the gate `semantic::build_parses`
/// calls on every uncached fold, so it must not render anything. It stays the
/// single source of truth by being what `deferrals` itself consults — checked
/// here over the generated project space, not by inspection.
#[test]
fn the_fold_gate_agrees_with_the_deferral_it_gates() {
    let mut parsed = certain_project();
    for items in [false, true] {
        for defines in [false, true] {
            parsed.items_uncertain = items;
            let eval = evaluated_as(
                &parsed,
                Served {
                    defines: defines.then_some(&[]),
                    ..Served::default()
                },
            );
            assert_eq!(
                evaluation_declines_project_fold(eval),
                deferrals(eval, FoldOutcome::Unknown)
                    .iter()
                    .any(|d| d.capability() == DeferredCapability::ProjectFold),
                "items={items} defines={defines}"
            );
        }
    }
    assert!(evaluation_declines_project_fold(ProjectEvaluation::Failed));
}

/// `workspace::discarded_inner_build` raises the fold's flags with *no*
/// evaluator cause, so without the outer-build reason the fold clause would say
/// "no specific cause was recorded" about a reason we know exactly — while the
/// reference clause, from the same evaluation, stated it.
#[test]
fn a_discarded_inner_build_explains_its_fold_decline_too() {
    // Exactly what `discarded_inner_build` serves for a pass-2 override: the
    // Compile axis's flag up with no cause, and the defines and references
    // withheld by the served-build facts, with no evaluator cause.
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    assert!(parsed.compile_item_uncertainties.is_empty());

    let served = Served {
        not_an_inner_build: true,
        ..Served::default()
    };
    let ds = deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 2, "{ds:?}");
    for deferral in &ds {
        let causes = deferral.causes().recorded();
        assert_eq!(
            causes.len(),
            1,
            "{:?} should state the one known reason: {causes:?}",
            deferral.capability()
        );
        assert!(causes[0].contains("TreatAsLocalProperty"), "{}", causes[0]);
    }
}

/// A pass discarded for any reason but `TreatAsLocalProperty` (TFMs that
/// cannot be read, a seeded pass that failed to parse) states that no inner
/// build could be served, for each capability it loses, names the properties
/// to look at, and does not blame `TreatAsLocalProperty` (#1180).
#[test]
fn a_discarded_inner_build_says_why_without_treat_as_local_property() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    let served = Served {
        inner_build_discarded: true,
        ..Served::default()
    };
    let ds = deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 2, "{ds:?}");
    for deferral in &ds {
        let causes = deferral.causes().recorded();
        assert_eq!(
            causes.len(),
            1,
            "{:?} should state the one known reason: {causes:?}",
            deferral.capability()
        );
        assert!(!causes[0].contains("TreatAsLocalProperty"), "{}", causes[0]);
        assert!(causes[0].contains("inner build"), "{}", causes[0]);
        assert!(causes[0].contains("`TargetFrameworks`"), "{}", causes[0]);
    }
}

/// Where the evaluator doubts both the defines and the references itself, the
/// served verdicts carry its doubt, not the discard's, and the discard is not
/// stated.
#[test]
fn a_discard_hidden_by_the_evaluator_s_own_doubt_is_not_stated() {
    let mut parsed = certain_project();
    parsed.items_uncertain = true;
    let served = Served {
        defines: Some(&[]),
        references: UNCERTAIN,
        inner_build_discarded: true,
        ..Served::default()
    };
    let ds = deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 2, "{ds:?}");
    for deferral in &ds {
        assert!(deferral.causes().recorded().is_empty(), "{deferral:?}");
    }
}

/// The version-shape refusal is the one a user is most tempted to answer by
/// pinning `LangVersion` — which cannot help when what the version rests on is
/// a later write's gate. So the message names what it rests on, in the words of
/// each kind of cause (WoofWare/borzoi#499).
#[test]
fn a_language_version_refusal_names_what_the_version_rests_on() {
    let parsed = certain_project();
    let cases: &[(UntrustedCause, &[&str])] = &[
        (
            UntrustedCause::Unmodelled("'@(NoSuchItem)' == ''".into()),
            &["`'@(NoSuchItem)' == ''`", "can't evaluate"],
        ),
        (
            UntrustedCause::UndefinedProperty {
                name: "TargetFramework".into(),
                hidden_by: None,
            },
            &["`$(TargetFramework)`", "undefined"],
        ),
        (
            UntrustedCause::UndefinedProperty {
                name: "EnablePreviewFeatures".into(),
                hidden_by: Some(Box::new(UntrustedCause::Unmodelled(
                    "'@(NoSuchItem)' == ''".into(),
                ))),
            },
            &[
                "`$(EnablePreviewFeatures)`",
                "couldn't see into",
                "`'@(NoSuchItem)' == ''`",
            ],
        ),
        (
            UntrustedCause::Unentered("ImportProjectUnresolved".into()),
            &["couldn't read", "ImportProjectUnresolved"],
        ),
        (UntrustedCause::SdkPackageInput, &["package"]),
    ];
    for (cause, needles) in cases {
        let refusal = FoldRefusal::LanguageVersionShape {
            file: PathBuf::from("/w/Straddle.fs"),
            cause: LangVersionDoubt::Provenance(cause.clone()),
        };
        let ds = deferrals(evaluated(&parsed), FoldOutcome::Refused(&refusal));
        let message =
            deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("a fold refusal is reported");
        for needle in *needles {
            assert!(
                message.contains(needle),
                "{cause:?}: the message must say {needle:?}: {message}"
            );
        }
    }
}

/// A version-shape refusal under a version the project's compiler refuses
/// names the refusal: pinning a supported `LangVersion` is the fix there.
#[test]
fn a_refused_language_version_names_the_compiler_refusal() {
    use crate::sdk_language::{LangVersionRefusal, RefusalKind};
    let parsed = certain_project();
    let refusal = FoldRefusal::LanguageVersionShape {
        file: PathBuf::from("/w/Straddle.fs"),
        cause: LangVersionDoubt::Refused(LangVersionRefusal {
            sdk: borzoi_msbuild::SdkVersion::parse("10.0.401").unwrap(),
            text: "7.0".to_string(),
            kind: RefusalKind::OutOfSupport {
                floor: borzoi_cst::language_version::LanguageVersion::V8_0,
            },
        }),
    };
    let ds = deferrals(evaluated(&parsed), FoldOutcome::Refused(&refusal));
    let message =
        deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("a fold refusal is reported");
    for needle in ["Straddle.fs", "FS3880", "'7.0'", "10.0.401", "8.0"] {
        assert!(
            message.contains(needle),
            "the message must say {needle:?}: {message}"
        );
    }
}

/// A version-shape refusal under a feature switch names the route the switch
/// may take: removing it is the fix there, and pinning `LangVersion` is not.
#[test]
fn a_feature_switch_refusal_names_its_route() {
    use crate::sdk_language::FeatureSwitchRoute;
    let parsed = certain_project();
    for (route, needles) in [
        (
            FeatureSwitchRoute::Flags {
                carrier: "OtherFlags",
                value: "--strict-indentation-".to_string(),
            },
            &["`$(OtherFlags)`", "--strict-indentation-"][..],
        ),
        (
            FeatureSwitchRoute::Untrusted {
                carrier: "OtherFlags",
                cause: UntrustedCause::SdkPackageInput,
            },
            &["`$(OtherFlags)`", "package"][..],
        ),
        (
            FeatureSwitchRoute::TargetWrite {
                carrier: "OtherFlags",
            },
            &["target", "`$(OtherFlags)`"][..],
        ),
        (
            FeatureSwitchRoute::Item {
                item: "DisabledLanguageFeatures",
            },
            &["`DisabledLanguageFeatures`"][..],
        ),
    ] {
        let refusal = FoldRefusal::LanguageVersionShape {
            file: PathBuf::from("/w/Straddle.fs"),
            cause: LangVersionDoubt::FeatureSwitch(route.clone()),
        };
        let ds = deferrals(evaluated(&parsed), FoldOutcome::Refused(&refusal));
        let message =
            deferral_message(Path::new("/w/Demo.fsproj"), &ds).expect("a fold refusal is reported");
        for needle in ["Straddle.fs", "language feature"].iter().chain(needles) {
            assert!(
                message.contains(needle),
                "{route:?}: the message must say {needle:?}: {message}"
            );
        }
    }
}

/// A `<ProjectReference>` with the given resolutions, otherwise plain.
fn reference(
    reference_output_assembly: borzoi_msbuild::ItemMetadataValue,
    unmodelled: bool,
) -> borzoi_msbuild::ResolvedItem {
    borzoi_msbuild::ResolvedItem {
        kind: borzoi_msbuild::ItemKind::ProjectReference,
        include: PathBuf::from("/w/Lib/Lib.fsproj"),
        reference_output_assembly,
        exclude_assets: borzoi_msbuild::ItemMetadataValue::ABSENT,
        include_assets: borzoi_msbuild::ItemMetadataValue::ABSENT,
        private_assets: borzoi_msbuild::ItemMetadataValue::ABSENT,
        output_item_type: borzoi_msbuild::ItemMetadataValue::ABSENT,
        unmodelled_reference_metadata: unmodelled,
        span: 0..0,
    }
}

/// A reference that we leave out because the project may get another build of
/// it says so. If the project's own settings do that, the setting is named
/// once. If another reference to the same project does, that's what each
/// plain one says.
#[test]
fn a_reference_to_another_build_says_why() {
    let causes = |properties: &str, items: &[ResolvedItem]| -> Vec<String> {
        let text = format!("<Project><PropertyGroup>{properties}</PropertyGroup></Project>");
        let file = borzoi_msbuild::ProjectFile::buffer(Path::new("/w/Demo.fsproj"), &text)
            .expect("a project path spelt as its full path");
        let parsed = borzoi_msbuild::parse_fsproj(&file, &HashMap::new(), &HashMap::new())
            .expect("the project parses");
        let served = Served {
            references: certain(items),
            ..Served::default()
        };
        deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown)
            .iter()
            .filter(|d| d.capability() == DeferredCapability::CompleteReferenceSet)
            .flat_map(|d| d.causes().recorded().to_vec())
            .collect()
    };
    let to = |path: &str, unmodelled: bool| ResolvedItem {
        include: PathBuf::from(path),
        ..reference(borzoi_msbuild::ItemMetadataValue::ABSENT, unmodelled)
    };
    let plain = [to("/w/F/F.fsproj", false), to("/w/G/G.fsproj", false)];
    assert_eq!(causes("", &plain), Vec::<String>::new());

    let set = causes(
        "<EnableDynamicPlatformResolution>true</EnableDynamicPlatformResolution>",
        &plain,
    );
    assert_eq!(set.len(), 1, "{set:?}");
    assert!(
        set[0].contains("EnableDynamicPlatformResolution"),
        "{set:?}"
    );

    // The same with no references at all, since a target may add the first.
    let none = causes(
        "</PropertyGroup><Target Name=\"T\"><ItemGroup><ProjectReference Include=\"a\" /></ItemGroup></Target><PropertyGroup>",
        &[],
    );
    assert_eq!(none.len(), 1, "{none:?}");
    assert!(none[0].contains("a target that changes"), "{none:?}");
    assert_eq!(causes("", &[]), Vec::<String>::new());

    // Two references to F that differ, in either order and however F is spelt.
    // It doesn't matter which one restore goes by.
    let known = borzoi_msbuild::ItemMetadataValue::known;
    let plain_f = to("/w/Fé/F.fsproj", false);
    let mut different = vec![to("/w/Fé/F.fsproj", true); 6];
    different[0].unmodelled_reference_metadata = true;
    for (at, item) in different.iter_mut().enumerate().skip(1) {
        item.unmodelled_reference_metadata = false;
        let metadatum = match at {
            1 => &mut item.exclude_assets,
            2 => &mut item.include_assets,
            3 => &mut item.private_assets,
            4 => &mut item.reference_output_assembly,
            _ => &mut item.output_item_type,
        };
        *metadatum = known("compile");
    }
    for other in &different {
        for path in ["/w/Fé/F.fsproj", "/w/G/../Fé/F.fsproj", "/W/FÉ/f.FSPROJ"] {
            let other = ResolvedItem {
                include: PathBuf::from(path),
                ..other.clone()
            };
            let g = to("/w/G/G.fsproj", false);
            for twice in [
                [plain_f.clone(), other.clone(), g.clone()],
                [other.clone(), g, plain_f.clone()],
            ] {
                let causes = causes("", &twice);
                assert!(
                    causes
                        .iter()
                        .any(|cause| cause.contains("another <ProjectReference>")),
                    "{twice:?}: {causes:?}"
                );
            }
        }
        let same = [other.clone(), other.clone()];
        let causes = causes("", &same);
        assert!(
            !causes
                .iter()
                .any(|cause| cause.contains("another <ProjectReference>")),
            "{same:?}: {causes:?}"
        );
    }

    let shared = [
        to("/w/F/F.fsproj", false),
        to("/w/F/F.fsproj", true),
        to("/w/G/G.fsproj", false),
    ];
    // An unknown transitive policy adds its own cause, for G alone.
    for (policy, count) in [("", 2), ("perhaps", 3)] {
        let both = causes(
            &format!(
                "<DisableTransitiveProjectReferences>{policy}</DisableTransitiveProjectReferences>"
            ),
            &shared,
        );
        assert_eq!(both.len(), count, "{both:?}");
        assert!(
            both[0].contains("another <ProjectReference> to /w/F/F.fsproj"),
            "{both:?}"
        );
        assert!(
            both[1].contains("metadata borzoi does not model"),
            "{both:?}"
        );
    }
}

/// A reference in doubt only by `DisableTransitiveProjectReferences` is
/// reported by what is behind it. With the setting on, what the build
/// references is known, and each C# reference names itself and borzoi's own
/// limit; with a setting borzoi cannot read, the project's setting is told
/// once, whatever the references are.
#[test]
fn a_reference_in_doubt_by_the_transitive_policy_says_why() {
    let project = |value: &str| {
        let text = format!(
            "<Project><PropertyGroup><DisableTransitiveProjectReferences>{value}\
             </DisableTransitiveProjectReferences></PropertyGroup></Project>"
        );
        let file = borzoi_msbuild::ProjectFile::buffer(Path::new("/w/Demo.fsproj"), &text)
            .expect("a project path spelt as its full path");
        borzoi_msbuild::parse_fsproj(&file, &HashMap::new(), &HashMap::new())
            .expect("the project parses")
    };
    let to = |path: &str| ResolvedItem {
        include: PathBuf::from(path),
        ..reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false)
    };
    let items = [
        to("/w/F/F.fsproj"),
        to("/w/A/A.csproj"),
        to("/w/B/B.csproj"),
    ];
    let causes_of = |value: &str, items: &[ResolvedItem]| -> Vec<String> {
        let parsed = project(value);
        let served = Served {
            references: certain(items),
            ..Served::default()
        };
        deferrals(evaluated_as(&parsed, served), FoldOutcome::Unknown)
            .iter()
            .filter(|d| d.capability() == DeferredCapability::CompleteReferenceSet)
            .flat_map(|d| d.causes().recorded().to_vec())
            .collect()
    };
    let causes = |value: &str| causes_of(value, &items);
    assert_eq!(causes("false"), Vec::<String>::new());
    let on = causes("true");
    assert_eq!(on.len(), 2, "{on:?}");
    for (cause, path) in on.iter().zip(["/w/A/A.csproj", "/w/B/B.csproj"]) {
        for part in [
            path,
            OUTPUT_ALONE,
            "DisableTransitiveProjectReferences",
            "reads a C# project only with its references",
        ] {
            assert!(cause.contains(part), "{part}: {cause}");
        }
    }
    // A reference in doubt by its own metadata as well has both causes.
    let doubted = [ResolvedItem {
        output_item_type: borzoi_msbuild::ItemMetadataValue::known("Custom"),
        ..to("/w/A/A.csproj")
    }];
    let both = causes_of("true", &doubted);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both[0].contains("OutputItemType"), "{both:?}");
    assert!(
        both[1].contains(OUTPUT_ALONE) && both[1].contains("DisableTransitiveProjectReferences"),
        "{both:?}"
    );
    assert_eq!(causes_of("perhaps", &doubted).len(), 2);
    assert_eq!(causes_of("false", &doubted).len(), 1);
    let unread = causes("perhaps");
    assert_eq!(unread.len(), 1, "{unread:?}");
    assert!(
        unread[0].contains("DisableTransitiveProjectReferences") && unread[0].contains("on or off"),
        "{unread:?}"
    );
}

/// A kept reference whose compile contribution turns on metadata the
/// evaluator could not resolve leaves the env incomplete, and the user is
/// told which reference and which metadatum, not that its edges were
/// dropped. A reference whose metadata is known says nothing.
#[test]
fn an_inexact_reference_is_reported_with_its_metadatum() {
    let parsed = certain_project();
    fn served(items: &[ResolvedItem]) -> Served<'_> {
        Served {
            references: certain(items),
            ..Served::default()
        }
    }
    let items = vec![reference(borzoi_msbuild::ItemMetadataValue::Unknown, false)];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert_eq!(ds[0].capability(), DeferredCapability::CompleteReferenceSet);
    let causes = ds[0].causes().recorded();
    assert_eq!(causes.len(), 1, "{causes:?}");
    assert!(causes[0].contains("/w/Lib/Lib.fsproj"), "{causes:?}");
    assert!(causes[0].contains("ReferenceOutputAssembly"), "{causes:?}");
    let message =
        message_for_as(&parsed, served(&items)).expect("an inexact reference is reported");
    assert!(!message.contains("ignoring"), "{message}");

    let items = vec![reference(borzoi_msbuild::ItemMetadataValue::ABSENT, true)];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(
        ds[0].causes().recorded()[0].contains("does not model"),
        "{:?}",
        ds[0].causes()
    );

    // An entry edge does not read `PrivateAssets`, so an unknown one beside
    // an unknown `ReferenceOutputAssembly` is not named.
    let mut both = reference(borzoi_msbuild::ItemMetadataValue::Unknown, false);
    both.private_assets = borzoi_msbuild::ItemMetadataValue::Unknown;
    let items = vec![both];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    let causes = ds[0].causes().recorded();
    assert!(causes[0].contains("ReferenceOutputAssembly"), "{causes:?}");
    assert!(!causes[0].contains("PrivateAssets"), "{causes:?}");

    // A known `ExcludeAssets="compile"` already blocks what flows through the
    // entry edge, so an unknown `IncludeAssets` beside an unknown
    // `ReferenceOutputAssembly` moves nothing and is not named: only what the
    // classifier's verdict turns on is.
    let mut blocked = reference(borzoi_msbuild::ItemMetadataValue::Unknown, false);
    blocked.exclude_assets = borzoi_msbuild::ItemMetadataValue::known("compile");
    blocked.include_assets = borzoi_msbuild::ItemMetadataValue::Unknown;
    let items = vec![blocked];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    let causes = ds[0].causes().recorded();
    assert!(causes[0].contains("ReferenceOutputAssembly"), "{causes:?}");
    assert!(!causes[0].contains("IncludeAssets"), "{causes:?}");

    // A C# entry edge a known `ExcludeAssets="compile"` blocks is dropped
    // whatever `ReferenceOutputAssembly` holds, so every resolution of the
    // unknown one gives one verdict; resolving it still settles the
    // uncertainty, so it is named, and the cause is never left empty.
    let mut csharp = reference(borzoi_msbuild::ItemMetadataValue::Unknown, false);
    csharp.include = PathBuf::from("/w/Lib/Lib.csproj");
    csharp.exclude_assets = borzoi_msbuild::ItemMetadataValue::known("compile");
    let items = vec![csharp];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    let causes = ds[0].causes().recorded();
    assert!(causes[0].contains("ReferenceOutputAssembly"), "{causes:?}");

    // Known metadata the edges cannot express exactly names itself: a
    // spelling the build and NuGet's restore read apart, an `OutputItemType`
    // that may add the output, and an edge to a project that is not F#
    // whose output alone the build references.
    let padded = reference(borzoi_msbuild::ItemMetadataValue::known(" true "), false);
    let mut output_item_type = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    output_item_type.output_item_type = borzoi_msbuild::ItemMetadataValue::known("Reference");
    let mut csharp_blocked = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    csharp_blocked.include = PathBuf::from("/w/Lib/Lib.csproj");
    csharp_blocked.exclude_assets = borzoi_msbuild::ItemMetadataValue::known("compile");
    let mut csharp_on = reference(borzoi_msbuild::ItemMetadataValue::known("on"), false);
    csharp_on.include = PathBuf::from("/w/Lib/Lib.csproj");
    let mut other_blocked = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    other_blocked.include = PathBuf::from("/w/Vb/Vb.vbproj");
    other_blocked.exclude_assets = borzoi_msbuild::ItemMetadataValue::known("compile");
    // An `OutputItemType` can add only the output, so beside a blocked edge
    // the output alone is still what the build references.
    let mut other_blocked_content = other_blocked.clone();
    other_blocked_content.output_item_type = borzoi_msbuild::ItemMetadataValue::known("Custom");
    for (item, phrase) in [
        (other_blocked_content, "borzoi reads no project of its kind"),
        (padded, "ReferenceOutputAssembly=\" true \""),
        (output_item_type, "OutputItemType=\"Reference\""),
        (
            csharp_blocked,
            "borzoi reads a C# project only with its references",
        ),
        (csharp_on, "ReferenceOutputAssembly=\"on\""),
        (other_blocked, "borzoi reads no project of its kind"),
    ] {
        let items = vec![item];
        let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
        assert_eq!(ds.len(), 1, "{ds:?}");
        let causes = ds[0].causes().recorded();
        assert!(causes[0].contains(phrase), "{phrase}: {causes:?}");
        assert!(!causes[0].contains("could not resolve"), "{causes:?}");
        assert!(!causes[0].contains("asset"), "{causes:?}");
        if phrase.starts_with("borzoi reads") {
            assert!(causes[0].contains(OUTPUT_ALONE), "{causes:?}");
        }
    }

    // The output alone is not named for an F# target, whose edge can hold
    // it, nor where the same reference to an F# project is not the output
    // alone.
    let mut fsharp_blocked_content = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    fsharp_blocked_content.exclude_assets = borzoi_msbuild::ItemMetadataValue::known("compile");
    fsharp_blocked_content.output_item_type = borzoi_msbuild::ItemMetadataValue::known("Custom");
    let mut csharp_output_item_type = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    csharp_output_item_type.include = PathBuf::from("/w/Lib/Lib.csproj");
    csharp_output_item_type.output_item_type =
        borzoi_msbuild::ItemMetadataValue::known("Reference");
    for item in [fsharp_blocked_content, csharp_output_item_type] {
        let items = vec![item];
        let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
        assert_eq!(ds.len(), 1, "{ds:?}");
        let causes = ds[0].causes().recorded();
        assert!(!causes[0].contains(OUTPUT_ALONE), "{causes:?}");
        assert!(causes[0].contains("OutputItemType"), "{causes:?}");
    }

    // The output alone is named only where every world the metadata leaves
    // open references exactly the output: an unknown `IncludeAssets` leaves
    // open the output with everything that flows through it.
    let mut csharp_unknown_include = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    csharp_unknown_include.include = PathBuf::from("/w/Lib/Lib.csproj");
    csharp_unknown_include.include_assets = borzoi_msbuild::ItemMetadataValue::Unknown;
    let items = vec![csharp_unknown_include];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    let causes = ds[0].causes().recorded();
    assert!(causes[0].contains("IncludeAssets"), "{causes:?}");
    assert!(!causes[0].contains(OUTPUT_ALONE), "{causes:?}");

    // A known metadatum is named only where it is why the reference is
    // inexact: an `OutputItemType` makes this one so, and neither its
    // `ReferenceOutputAssembly` nor an entry edge's unread `PrivateAssets`
    // is the cause.
    let mut only_output_item_type =
        reference(borzoi_msbuild::ItemMetadataValue::known("true"), false);
    only_output_item_type.output_item_type = borzoi_msbuild::ItemMetadataValue::known("Custom");
    only_output_item_type.private_assets = borzoi_msbuild::ItemMetadataValue::known("\u{0130}");
    let items = vec![only_output_item_type];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    let causes = ds[0].causes().recorded();
    assert!(
        causes[0].contains("OutputItemType=\"Custom\""),
        "{causes:?}"
    );
    assert!(!causes[0].contains("PrivateAssets"), "{causes:?}");
    assert!(!causes[0].contains("ReferenceOutputAssembly"), "{causes:?}");

    for known in ["true", "false"] {
        let items = vec![reference(
            borzoi_msbuild::ItemMetadataValue::known(known),
            false,
        )];
        assert!(
            deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown).is_empty(),
            "ReferenceOutputAssembly={known} is known"
        );
    }
}

/// The predicate the graph walk reads and the reported capability are one
/// fact, and never together with dropped edges, which say more.
#[test]
fn the_incomplete_verdict_and_the_reported_capability_are_one_fact() {
    let parsed = certain_project();
    for uncertain in [false, true] {
        for unknown in [false, true] {
            for outer in [false, true] {
                let items = vec![reference(
                    if unknown {
                        borzoi_msbuild::ItemMetadataValue::Unknown
                    } else {
                        borzoi_msbuild::ItemMetadataValue::ABSENT
                    },
                    false,
                )];
                let eval = evaluated_as(
                    &parsed,
                    Served {
                        references: if uncertain {
                            UNCERTAIN
                        } else {
                            certain(&items)
                        },
                        not_an_inner_build: outer,
                        ..Served::default()
                    },
                );
                let case = format!("uncertain={uncertain} unknown={unknown} outer={outer}");
                let reported = deferrals(eval, FoldOutcome::Unknown);
                assert_eq!(
                    eval.may_lack_reference_edges(true),
                    reported
                        .iter()
                        .any(|d| d.capability() == DeferredCapability::CompleteReferenceSet),
                    "{case}"
                );
                assert_eq!(
                    eval.may_lack_reference_edges(true),
                    unknown && !uncertain && !outer,
                    "{case}"
                );
            }
        }
    }
}

/// The served verdicts are a pure function of a closed input: the evaluator's
/// defines verdict (certain, or doubted with causes), its reference verdict
/// (certain, incomplete, or uncertain), and the served-build state
/// (`workspace::ServedBuild`: an inner build, a discarded pass, or a discarded
/// pass of a document that may overwrite its `TargetFramework`). Over every
/// point of it, each decision read from the verdicts is the one the raw flags
/// gave before the verdicts existed, where a discarded pass raised both
/// `*_uncertain` flags and the Compile items' (`discarded_inner_build`), and
/// `not_an_inner_build` dropped the reference edges.
#[test]
fn served_verdicts_decide_as_the_flags_did() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Refs {
        Certain,
        Incomplete,
        Uncertain,
    }
    let parsed = certain_project();
    let mut discarded_parsed = certain_project();
    discarded_parsed.items_uncertain = true;
    let items = vec![reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false)];
    let cause = [DefineConstantsUncertaintyCause {
        kind: DefineConstantsUncertaintyCauseKind::Diagnostic(
            DiagnosticKind::UnsupportedCondition {
                condition: "x".to_string(),
            },
        ),
        span: 0..1,
        origin: DiagnosticOrigin::Buffer,
    }];
    let mut points = 0;
    for defines_doubted in [false, true] {
        for refs in [Refs::Certain, Refs::Incomplete, Refs::Uncertain] {
            for (discarded, not_an_inner_build) in [(false, false), (true, false), (true, true)] {
                points += 1;
                let parsed = if discarded {
                    &discarded_parsed
                } else {
                    &parsed
                };
                let references = match refs {
                    Refs::Certain => certain(&items),
                    Refs::Incomplete => {
                        Some(Verdict::Unknown(ProjectReferencesUnknown::Incomplete {
                            retained: &items,
                        }))
                    }
                    Refs::Uncertain => UNCERTAIN,
                };
                let eval = evaluated_as(
                    parsed,
                    Served {
                        defines: defines_doubted.then_some(&cause[..]),
                        references,
                        not_an_inner_build,
                        inner_build_discarded: discarded,
                    },
                );
                let case = format!(
                    "defines doubted {defines_doubted}, references {refs:?}, discarded \
                     {discarded}, not an inner build {not_an_inner_build}"
                );
                // The flags as they stood: a discarded pass raised both.
                let references_uncertain = refs == Refs::Uncertain || discarded;
                let defines_uncertain = defines_doubted || discarded;
                let drops = references_uncertain || not_an_inner_build;
                let list_may_lack = !drops && refs == Refs::Incomplete;
                assert_eq!(eval.drops_reference_edges(), drops, "{case}");
                assert_eq!(eval.may_lack_reference_edges(true), list_may_lack, "{case}");
                assert_eq!(
                    eval.kept_references(),
                    (!drops).then_some(&items[..]),
                    "{case}"
                );
                assert_eq!(
                    evaluation_declines_project_fold(eval),
                    parsed.items_uncertain || discarded,
                    "{case}"
                );
                let ProjectEvaluation::Evaluated { defines, .. } = eval else {
                    unreachable!("served as `Evaluated`")
                };
                assert_eq!(
                    matches!(defines, Verdict::Unknown(_)),
                    defines_uncertain,
                    "{case}"
                );
            }
        }
    }
    assert_eq!(points, 2 * 3 * 3, "every point of the closed input");
}

/// An asset list holding an escape NuGet's restore decodes again is named,
/// with the metadatum and why borzoi cannot read it as NuGet does.
#[test]
fn an_escaped_asset_list_is_reported() {
    fn served(items: &[ResolvedItem]) -> Served<'_> {
        Served {
            references: certain(items),
            ..Served::default()
        }
    }
    let parsed = certain_project();
    let mut escaped = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
    escaped.exclude_assets = borzoi_msbuild::ItemMetadataValue::known("co%6dpile");
    let items = vec![escaped];
    let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
    let reported: Vec<_> = ds
        .iter()
        .flat_map(|d| d.causes().recorded().to_vec())
        .collect();
    assert!(
        reported.len() == 1
            && reported[0].contains("ExcludeAssets: an escape NuGet's restore decodes again"),
        "{reported:?}"
    );
}

/// An `IncludeAssets` that names no asset kind is NuGet's default, so more
/// may flow than the walk follows; the reference says which metadatum and
/// what NuGet makes of it, not that something went unresolved.
#[test]
fn an_include_assets_naming_nothing_is_reported_as_itself() {
    fn served(items: &[ResolvedItem]) -> Served<'_> {
        Served {
            references: certain(items),
            ..Served::default()
        }
    }
    let parsed = certain_project();
    for value in [";", " ; ;"] {
        let mut item = reference(borzoi_msbuild::ItemMetadataValue::ABSENT, false);
        item.include_assets = borzoi_msbuild::ItemMetadataValue::known(value);
        let items = vec![item];
        let ds = deferrals(evaluated_as(&parsed, served(&items)), FoldOutcome::Unknown);
        let causes: Vec<_> = ds
            .iter()
            .flat_map(|d| d.causes().recorded().to_vec())
            .collect();
        assert!(
            causes.len() == 1
                && causes[0].contains(&format!("IncludeAssets=\"{value}\""))
                && causes[0].contains("NuGet's restore reads it as its default"),
            "{value:?}: {causes:?}"
        );
        assert!(!causes[0].contains("could not resolve"), "{causes:?}");
    }
}

/// An inexact reference whose metadata are all known is told why by those
/// metadata, never as "metadata the evaluator could not resolve": over every
/// `ReferenceOutputAssembly`, asset list and `OutputItemType` spelling the
/// classifier reads apart, cuts, declines or keeps, on an F# project, a C#
/// one and one of another kind, with and without unmodelled metadata. Two
/// settings each enough to make the reference inexact are both named
/// (`ReferenceOutputAssembly="on"` and `IncludeAssets=";"`).
#[test]
fn an_inexact_reference_of_known_metadata_names_its_settings() {
    use borzoi_msbuild::ItemMetadataValue;
    let roas = [
        ItemMetadataValue::ABSENT,
        ItemMetadataValue::known("true"),
        ItemMetadataValue::known("false"),
        ItemMetadataValue::known("on"),
        ItemMetadataValue::known(" true "),
        ItemMetadataValue::known(" "),
        ItemMetadataValue::known("%74rue"),
        ItemMetadataValue::known("tru\u{0130}"),
    ];
    let lists = [
        ItemMetadataValue::ABSENT,
        ItemMetadataValue::known("compile"),
        ItemMetadataValue::known("runtime"),
        ItemMetadataValue::known("none"),
        ItemMetadataValue::known(";"),
        ItemMetadataValue::known("co%6dpile"),
        ItemMetadataValue::known("comp\u{0130}le"),
    ];
    let item_types = [
        ItemMetadataValue::ABSENT,
        ItemMetadataValue::known("Analyzer"),
        ItemMetadataValue::known("Content"),
        ItemMetadataValue::known("Reference"),
        ItemMetadataValue::known("Custom"),
    ];
    let mut failures = Vec::new();
    let mut inexact = 0;
    for target in [
        "/w/Lib/Lib.fsproj",
        "/w/Lib/Lib.csproj",
        "/w/Lib/Lib.vbproj",
    ] {
        for unmodelled in [false, true] {
            for roa in &roas {
                for include in &lists {
                    for exclude in &lists {
                        for private in &lists {
                            for item_type in &item_types {
                                let mut item = reference(roa.clone(), unmodelled);
                                item.include = PathBuf::from(target);
                                item.include_assets = include.clone();
                                item.exclude_assets = exclude.clone();
                                item.private_assets = private.clone();
                                item.output_item_type = item_type.clone();
                                if crate::workspace::compile_edge_kind(&item, true).exact {
                                    continue;
                                }
                                inexact += 1;
                                let said = render_inexact_reference(&item);
                                if said.contains("could not resolve") {
                                    failures.push(said);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(inexact > 0);
    assert!(
        failures.is_empty(),
        "{} of {inexact}:\n{}",
        failures.len(),
        failures[..failures.len().min(20)].join("\n")
    );

    let mut both = reference(ItemMetadataValue::known("on"), false);
    both.include_assets = ItemMetadataValue::known(";");
    let said = render_inexact_reference(&both);
    assert!(
        said.contains("ReferenceOutputAssembly=\"on\"") && said.contains("IncludeAssets=\";\""),
        "{said}"
    );
}
