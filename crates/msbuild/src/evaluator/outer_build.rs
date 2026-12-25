//! Whether a build for several frameworks builds the project for each as the SDK
//! has it: `Build`, with no global property but `TargetFramework` besides its own.
//!
//! Such a build (the outer one) compiles nothing. The SDK's `Build` of
//! `Microsoft.Common.CrossTargeting.targets` starts a build of the same project
//! for each framework (an inner one), and what an evaluation of an inner build
//! says of its compile ([`super::framework_defines`], [`super::target_order`]) is
//! of one started so. The outer build's documents are not all the inner one's: a
//! package has files for it alone (`buildMultiTargeting`), and a project may
//! import one only where `TargetFramework` is empty. So this asks its evaluation:
//!
//! - The last definition of each of [`TARGETS`] is the SDK's
//!   (`outer_build.targets`, one text in every SDK from 8 to 11).
//! - `$(InnerTargets)`, by which they name what an inner build runs, is `Build` or
//!   empty.
//! - No document outside the SDK names, where a build would act on it, a property
//!   they read ([`PROPERTIES`]) or the items they build ([`PROJECTS`]), or runs the
//!   F# compiler's task.
//! - None of the SDK's targets hooks on to those that `Build` depends on, as one
//!   does in a project for the Web (`Microsoft.NET.Sdk.Web`): it changes the items.
//! - By the time the inner builds are done, nothing outside the SDK has started a
//!   target of the SDK's ([`super::target_order`]), or a target of this project
//!   by the `MSBuild` task. The task names a project we do not read, so any of
//!   its targets that the inner build defines counts.
//! - The project's own files do no more than [`super::own_files`] lists.
//!
//! `sdk_running_order` (in the tests) holds each SDK's text to starting no other
//! target of its own by then, and `outer_build_diff` this answer to real
//! builds.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use super::State;
use super::framework_defines::{Definitions, first_file};
use super::property_reads::{PropertyRead, PropertyReads};
use super::target_order::literal_list;
use crate::OuterBuildUnknown as Unknown;

/// The targets that build each framework.
pub(crate) const TARGETS: [&str; 4] = [
    "Build",
    "DispatchToInnerBuilds",
    "_ComputeTargetFrameworkItems",
    "_SetBuildInnerTarget",
];

/// The property that names the targets of an inner build.
pub(super) const INNER_TARGETS: &str = "InnerTargets";

/// The properties [`TARGETS`] read that say what is built, and for which
/// framework. (`BuildInParallel` says neither.)
const PROPERTIES: [&str; 2] = [INNER_TARGETS, "TargetFrameworks"];

/// The items they build, whose metadata may give an inner build other targets or
/// global properties. Of an item that names a framework they read the identity
/// alone, so another one only adds a build.
const PROJECTS: &str = "_InnerBuildProjects";

static KNOWN: LazyLock<Definitions<4>> =
    LazyLock::new(|| Definitions::read(&TARGETS, include_str!("outer_build.targets")));

impl State<'_> {
    /// The names of the targets, lowercase, that a build of this evaluation may ask
    /// an inner build for besides `Build`, or why it is not known to be the SDK's
    /// outer build.
    pub(super) fn outer_build(&self, reads: &PropertyReads) -> Result<BTreeSet<String>, Unknown> {
        let outside = [&self.foreign_definitions, &self.workload_definitions];
        let entry: &Path = &self.entry_project_path;
        let input = |name: &str, file| Unknown::Input {
            name: name.to_string(),
            file,
        };

        // Not known, too, where the walk has passed content it did not see, or
        // MSBuild rejects the project.
        let is_ordinary = match reads.read(INNER_TARGETS) {
            PropertyRead::Unset => true,
            PropertyRead::Value(value) => {
                value.is_empty() || literal_list(&value).is_some_and(|names| names == ["build"])
            }
            _ => false,
        };
        if !is_ordinary {
            let files = outside
                .iter()
                .flat_map(|of| of.property_files(INNER_TARGETS));
            return Err(input(INNER_TARGETS, first_file(files, entry)));
        }
        if let Some(file) = first_file(outside.iter().flat_map(|of| &of.compiles), entry) {
            return Err(Unknown::CompilerRunOutsideSdk { file });
        }
        for name in TARGETS {
            let files = outside.iter().flat_map(|of| of.target_files(name));
            if let Some(file) = first_file(files, entry) {
                return Err(input(name, Some(file)));
            }
        }
        // Nothing builds a project that no document gives a target.
        if self.target_order.is_empty() {
            return Ok(BTreeSet::new());
        }
        for name in PROPERTIES {
            let files = outside
                .iter()
                .flat_map(|of| of.build_time_property_files(name));
            if let Some(file) = first_file(files, entry) {
                return Err(input(name, Some(file)));
            }
        }
        let files = outside
            .iter()
            .flat_map(|of| of.item_or_definition_files(PROJECTS));
        if let Some(file) = first_file(files, entry) {
            return Err(input(PROJECTS, Some(file)));
        }
        for of in outside {
            // An escaped name may be any of them.
            if let Some((name, files)) = of.escaped_build_time_property() {
                return Err(input(&name, first_file(files.iter(), entry)));
            }
        }
        if self.dispatch_targets != *KNOWN {
            return Err(Unknown::Targets);
        }
        let own = self.outside_files.own(entry, reads);
        if let Some(found) = own.arrangement(&self.target_order, outside[0]) {
            return Err(Unknown::Arrangement(found));
        }
        let (started, asked) = self
            .target_order
            .asked_of_other_projects(&TARGETS, reads)
            .ok_or(Unknown::Targets)?;
        match own.early_target(&self.target_order, outside, &started) {
            Some(found) => Err(Unknown::Arrangement(found)),
            None => Ok(asked),
        }
    }
}
