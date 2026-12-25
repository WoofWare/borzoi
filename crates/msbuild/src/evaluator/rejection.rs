//! What makes MSBuild reject the whole project, where the walk claims it:
//! [`crate::ParsedProject::rejection`].
//!
//! A project MSBuild rejects has no value for anything, so nothing the walk
//! publishes of one is wrong (#1779), and that MSBuild *may* reject a project is
//! no reason to withdraw anything. The walk claims only a rejection that rests
//! on no judgement of a value, for the error it puts on the `.fsproj`:
//!
//! - a file MSBuild loads breaks its loader's schema ([`judge_load_time`],
//!   #888, #917);
//! - an import MSBuild makes, whose path the walk names from certain values,
//!   names no file ([`import_failure_is_certain`],
//!   [`State::note_import_of_nothing`]).
//!
//! Each needs MSBuild to reach the construct for certain
//! ([`reach_is_certain`]). [`State::into_project`] withdraws what it publishes
//! of such a project.
//!
//! What may stand beside a construct MSBuild might reject is a doubt of its own,
//! marked where it is met: an import whose path the walk cannot compute, or
//! whose gate it cannot decide, may load a file it never saw
//! ([`State::latch_walk_opaque`]).

use std::ops::Range;
use std::path::Path;

use roxmltree::Node;

use crate::diagnostic::ImportFailReason;
use crate::document::attribute;
use crate::imports::normalise;
use crate::{
    DiagnosticKind, Rejection, RejectionCause, StructuralCompileItemUncertainty, UnloadableImport,
};

use super::item_pass::expand_silent;
use super::observed;
use super::{State, directory_build, loader, properties};

impl State<'_> {
    /// Record that MSBuild rejects the project for `cause`, at `span`: the
    /// first such construct is the evaluation's [`Rejection`], and each gets a
    /// [`crate::DiagnosticKind::Rejected`].
    pub(super) fn note_rejection(&mut self, cause: RejectionCause, span: Range<usize>) {
        let rejection = Rejection {
            cause,
            span: self.effective_span(span.clone()),
            origin: self.current_origin(),
        };
        let kind = rejection.diagnostic_kind();
        self.rejection.get_or_insert(rejection);
        self.push(kind, span);
    }

    /// Record that MSBuild rejects the project for the import at `node`, which
    /// the walk took and which names no path, where it names none from certain
    /// values and MSBuild reaches it for certain.
    pub(super) fn note_import_of_nothing(&mut self, node: Node<'_, '_>) {
        if self.taken_import_path_certain && reach_is_certain(self) {
            let project = attribute(node, "Project").unwrap_or_default().into_owned();
            self.note_rejection(
                RejectionCause::Import {
                    project,
                    why: UnloadableImport::NoPath,
                },
                node.range(),
            );
        }
    }
}

/// Whether MSBuild reaches the walk's current position for certain: the walk
/// has hidden nothing before it, it is in no doubted walk and behind no import
/// gate or path it did not decide from certain inputs, and every gate around it
/// in its file was so decided.
pub(super) fn reach_is_certain(state: &State<'_>) -> bool {
    state.walk_opaque.is_none()
        && state.reach_doubted == 0
        && directory_build::reached_for_certain(state)
}

/// Whether every name `text` reads is read now as the build reads it, every
/// trust channel clean, staleness included ([`directory_build::is_certain`]).
pub(super) fn operands_are_certain(state: &State<'_>, text: &str) -> bool {
    properties::property_references(text).all(|name| directory_build::is_certain(state, name))
}

/// Whether the walk names the `Project` of the import at `node` from certain
/// values ([`operands_are_certain`]), with nothing it leaves as text.
pub(super) fn import_path_is_certain(node: Node<'_, '_>, state: &State<'_>) -> bool {
    let project =
        super::import_project_as_expanded(&attribute(node, "Project").unwrap_or_default());
    !expand_silent(&project, state).had_unsupported && operands_are_certain(state, &project)
}

/// Whether a failed load of `path`, the import the walk is taking, for
/// `reason`, makes MSBuild reject the project for certain. Asked as the failure
/// is pushed, before it latches the walk opaque. MSBuild collapses `..` and `.`
/// in an import's path as text before it opens the file, as the walk's own
/// imports do (`walk_external_file`): a failure recorded at a path that does not
/// collapse to itself was not opened as MSBuild opens it, and claims nothing.
pub(super) fn import_failure_is_certain(
    state: &State<'_>,
    path: &Path,
    reason: &ImportFailReason,
) -> bool {
    matches!(reason, ImportFailReason::NotFound)
        && path.is_absolute()
        && normalise(path) == path
        && state.taken_import_path_certain
        && reach_is_certain(state)
}

/// Judge the file `file`, whose root element is `root` and which the walk is
/// entering, for a rule of MSBuild's loader it breaks (#888, #917;
/// [`loader`]), and say whether the walk enters it.
///
/// Where a parse configuration may apply ([`parse_configuration_may_apply`])
/// and the file holds anything one may skip ([`loader::first_skippable`]), the
/// walk does not enter the file ([`FileEntry::NotEntered`]): SDK 11 loads it
/// and skips what the configuration names, and the walk reads elements and
/// attributes by their local name, so it would evaluate an
/// `<ext:PropertyGroup>`, follow an `<ext:Import>` or gate on an
/// `ext:Condition` that MSBuild skips. The first such construct is reported
/// ([`DiagnosticKind::MaySkipUnderParseConfiguration`]), and the file is a
/// structural skip ([`StructuralCompileItemUncertainty::FileNotEntered`]),
/// which latches the walk opaque and withdraws every item facet and the define
/// set. What it imports may opt any global out, so the file is recorded as
/// leaving every global's opt-out undecided
/// ([`super::leave_opt_outs_undecided`]). It claims no
/// rejection.
///
/// Every other file is entered. MSBuild parses the whole file before it
/// evaluates any of it, so no condition in the file matters, nor whether the
/// walk later reaches the construct: the rejection is certain wherever
/// MSBuild certainly loads the file, which is where the walk reaches the
/// file's own import for certain, and the port is sure of the rule. A rule a
/// parse configuration may relax is claimed only where none can apply, unless
/// the file breaks another rule too.
///
/// A file that breaks no rule costs one pass of the loader and no query of the
/// disk. The file is searched for a skippable construct only where its first
/// violation is one, or one the port is not sure of and MSBuild may read past;
/// a first violation the port is sure of, and no configuration relaxes, is
/// where MSBuild refuses the file whatever a configuration skips.
pub(super) fn judge_load_time(root: Node<'_, '_>, file: &Path, state: &mut State<'_>) -> FileEntry {
    let Some(mut found) = loader::first_violation(root, false) else {
        return FileEntry::Entered;
    };
    if (found.relaxable || !found.sure)
        && let Some(skippable) = loader::first_skippable(root)
        && parse_configuration_may_apply(state)
    {
        state.push(
            DiagnosticKind::MaySkipUnderParseConfiguration {
                construct: skippable.error,
            },
            skippable.span.clone(),
        );
        state.mark_structural_skip(
            StructuralCompileItemUncertainty::FileNotEntered {
                file: file.to_path_buf(),
            },
            skippable.span,
        );
        super::leave_opt_outs_undecided(file, state);
        return FileEntry::NotEntered;
    }
    if found.relaxable && parse_configuration_may_apply(state) {
        match loader::first_violation(root, true) {
            Some(strict) => found = strict,
            None => found.sure = false,
        }
    }
    if found.sure && reach_is_certain(state) {
        state.note_rejection(RejectionCause::LoadTime(found.error), found.span);
    }
    FileEntry::Entered
}

/// Whether the walk enters a file it is loading ([`judge_load_time`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(super) enum FileEntry {
    /// The walk walks the file.
    Entered,
    /// The walk does not: a parse configuration may skip some of the file.
    NotEntered,
}

/// Whether SDK 11's parse configuration (`ParserIgnoreConfiguration`)
/// may apply to this evaluation: `MSBUILD_PARSE_CONFIG` is set, or a
/// `Directory.Parse.config` may stand in the project's directory or one above
/// it, where `dotnet msbuild` looks. The pure walker cannot look, so for it
/// one may.
fn parse_configuration_may_apply(state: &State<'_>) -> bool {
    if state.parse_configuration_named || !state.follow_imports {
        return true;
    }
    state.entry_project_dir.ancestors().any(|dir| {
        !matches!(
            observed::kind(state.observer, &dir.join("Directory.Parse.config")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        )
    })
}
