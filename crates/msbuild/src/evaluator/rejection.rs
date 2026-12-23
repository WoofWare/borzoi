//! What makes MSBuild reject the whole project, where the walk claims it
//! does, and the withdrawal that follows: [`crate::ParsedProject::rejection`].
//!
//! MSBuild fails the evaluation when an import it makes names no file it can
//! load, when a file it loads breaks its loader's schema ([`judge_load_time`],
//! #888, #917), or when a condition or property function it evaluates throws,
//! and then has no value for anything. The walk claims a rejection for two
//! causes only, each taking no judgement of a value ([`is_kept`]): a file
//! MSBuild's loader certainly refuses, where MSBuild certainly loads it, and
//! an import the walk certainly makes whose path, named from certain values
//! ([`import_path_is_certain`]), is empty or names no file MSBuild can load
//! ([`import_failure_certainty`]). It records the first such construct as a
//! [`Rejection`] and keeps going, for the read set and the diagnostics;
//! [`State::into_project`] withdraws what it publishes.
//!
//! Anywhere else MSBuild may reject the project, which is out of the crate's
//! domain where it does, and where it does not, the walk's own marks decide
//! each facet: content it did not enter is hidden content, a value it could
//! not compute is unpinned or refused, a gate it could not decide is
//! untrusted (#1779).
//!
//! **Reach.** A construct is reached for certain where the walk hid nothing
//! before it, is in no doubted walk, and every gate and import path on the
//! way to it was decided from certain values ([`reach_is_certain`]).

use std::ops::Range;
use std::path::Path;

use roxmltree::Node;

use crate::diagnostic::ImportFailReason;
use crate::document::attribute;
use crate::imports::normalise;
use crate::{
    DiagnosticKind, Rejection, RejectionCause, RejectionCertainty,
    StructuralCompileItemUncertainty, UnloadableImport,
};

use super::item_pass::{DeferredGroupKind, expand_silent};
use super::observed;
use super::{State, condition, directory_build, loader, properties};

/// Whether a rejection of `certainty` for `cause` is one the walk claims: one
/// that takes no judgement of a value, a file MSBuild's loader certainly
/// refuses, or an import the walk certainly makes whose path is certain and
/// names no file it can load (the only certain [`RejectionCause::Import`]): an
/// empty path, a missing file or directory, a dangling link, or an SDK import
/// whose `Project` ends in a separator. Every other site is no claim: the
/// walk's own marks (hidden content, an unpinned root, a refused write, a
/// stale value) decide each facet there (#1779).
fn is_kept(certainty: RejectionCertainty, cause: &RejectionCause) -> bool {
    certainty == RejectionCertainty::Certain
        && matches!(
            cause,
            RejectionCause::LoadTime(_) | RejectionCause::Import { .. }
        )
}

fn certain_if(certain: bool) -> RejectionCertainty {
    if certain {
        RejectionCertainty::Certain
    } else {
        RejectionCertainty::Possible
    }
}

/// Whether MSBuild reaches the walk's current position for certain (see the
/// module docs): the walk has hidden nothing before it, it is in no doubted
/// walk and behind no import gate or path it did not decide from certain
/// inputs, and every gate around it in its file was so decided.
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

/// How sure the walk is that a failed load of `path`, the import it is taking,
/// for `reason`, makes MSBuild reject the project. Asked as the failure is
/// pushed, before it latches the walk opaque. MSBuild collapses `..` and `.` in
/// an import's path as text before it opens the file, as the walk's own
/// imports do (`walk_external_file`): a failure recorded at a path that does
/// not collapse to itself was not opened as MSBuild opens it, and claims
/// nothing.
pub(super) fn import_failure_certainty(
    state: &State<'_>,
    path: &Path,
    reason: &ImportFailReason,
) -> RejectionCertainty {
    certain_if(
        matches!(reason, ImportFailReason::NotFound)
            && path.is_absolute()
            && normalise(path) == path
            && state.taken_import_path_certain
            && reach_is_certain(state),
    )
}

/// Judge the file `file`, whose root element is `root` and which the walk is
/// entering, for a rule of MSBuild's loader it breaks (#888, #917;
/// [`loader`]), and say whether the walk enters it.
///
/// MSBuild parses the whole file before it evaluates any of it, so no
/// condition in the file matters, nor whether the walk later reaches the
/// construct: the rejection is certain wherever MSBuild certainly loads the
/// file, which is where the walk reaches the file's own import for certain,
/// and the port is sure of the rule. A rule a newer MSBuild's parse
/// configuration may relax is claimed only where none can apply
/// ([`parse_configuration_may_apply`]), unless the file breaks another rule
/// too.
///
/// A file whose first violation the port is not sure of, after that check,
/// is content the walk does not enter ([`FileEntry::NotEntered`]): MSBuild may
/// refuse it, or load it and skip what the port reads (the walk reads
/// elements by their local name, so it would evaluate an `<ext:PropertyGroup>`
/// or follow an `<ext:Import>` that MSBuild skips, and a root that keeps
/// whitespace keeps it in every body). Such a file is an unsupported
/// construct, named at its first violation, and a structural skip
/// ([`StructuralCompileItemUncertainty::FileNotEntered`]), which latches the
/// walk opaque and withdraws every item facet and the define set. It claims
/// no rejection.
pub(super) fn judge_load_time(root: Node<'_, '_>, file: &Path, state: &mut State<'_>) -> FileEntry {
    let Some(mut found) = loader::first_violation(root, false) else {
        return FileEntry::Entered;
    };
    if found.relaxable && parse_configuration_may_apply(state) {
        match loader::first_violation(root, true) {
            Some(strict) => found = strict,
            None => found.sure = false,
        }
    }
    if !found.sure {
        let element = root
            .descendants()
            .rfind(|node| node.is_element() && node.range().contains(&found.span.start))
            .unwrap_or(root);
        state.push(
            DiagnosticKind::UnsupportedConstruct {
                element: loader::qname(element).to_owned(),
            },
            found.span.clone(),
        );
        state.mark_structural_skip(
            StructuralCompileItemUncertainty::FileNotEntered {
                file: file.to_path_buf(),
            },
            found.span,
        );
        return FileEntry::NotEntered;
    }
    state.note_rejection(
        certain_if(reach_is_certain(state)),
        RejectionCause::LoadTime(found.error),
        found.span,
    );
    FileEntry::Entered
}

/// Whether the walk enters a file it is loading ([`judge_load_time`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(super) enum FileEntry {
    /// The walk walks the file.
    Entered,
    /// The walk does not: the port is not sure MSBuild accepts the file.
    NotEntered,
}

/// Whether a newer MSBuild's parse configuration (`ParserIgnoreConfiguration`)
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

impl State<'_> {
    /// Record that MSBuild rejects the project (`certainty`), for `cause`, at
    /// `span`, where [`is_kept`] holds: the first such site is the
    /// evaluation's [`Rejection`], and each gets a
    /// [`crate::DiagnosticKind::Rejected`]. Any other site records nothing.
    pub(super) fn note_rejection(
        &mut self,
        certainty: RejectionCertainty,
        cause: RejectionCause,
        span: Range<usize>,
    ) {
        // Before anything is recorded or pushed: a site's diagnostic itself
        // moves what the walk counts as a gate's doubt.
        if !is_kept(certainty, &cause) {
            return;
        }
        let rejection = Rejection {
            certainty,
            cause,
            span: self.effective_span(span.clone()),
            origin: self.current_origin(),
        };
        let kind = rejection.diagnostic_kind();
        if self.rejection.is_none() {
            self.rejection = Some(rejection);
        }
        self.push(kind, span);
    }

    /// [`Self::note_rejection`] of a [`RejectionCertainty::Possible`] site.
    pub(super) fn note_possible_rejection(&mut self, cause: RejectionCause, span: Range<usize>) {
        self.note_rejection(RejectionCertainty::Possible, cause, span);
    }

    /// [`Self::note_rejection`] for an import at `node` the walk took and
    /// cannot load: certain for an import with no path, named from certain
    /// values ([`State::taken_import_path_certain`]) where MSBuild reaches it
    /// for certain.
    pub(super) fn note_unloadable_import(&mut self, node: Node<'_, '_>, why: UnloadableImport) {
        let project = attribute(node, "Project").unwrap_or_default().into_owned();
        let certainty = certain_if(
            why == UnloadableImport::NoPath
                && self.taken_import_path_certain
                && reach_is_certain(self),
        );
        self.note_rejection(
            certainty,
            RejectionCause::Import {
                project,
                gate_undecided: false,
                why,
            },
            node.range(),
        );
    }

    /// Where the conditions the walk evaluates now are MSBuild's: the
    /// property pass's, an item definition group's, or another of the item
    /// pass's ([`condition::Site`]).
    pub(super) fn condition_site(&self) -> condition::Site {
        match self.item_pass {
            None => condition::Site::PropertyPass,
            Some(DeferredGroupKind::ItemDefinitionGroup) => condition::Site::ItemDefinition,
            Some(DeferredGroupKind::ItemGroup) => condition::Site::ItemPass,
        }
    }
}
