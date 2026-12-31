//! Go-to-definition and hover where a project is refused under its
//! evaluation's own symbols only because its files read names the evaluation
//! leaves undecided (#1254, `docs/symbol-sets-plan.md`, step 4).
//!
//! One loop folds the project under each symbol set its refusal says to try
//! ([`SemanticState::locate_file_over_symbol_sets`]) and records each set's
//! definition at the cursor, and its hover where hover asks. The request gives
//! every set the env the first one was given ([`RequestEnv`]). Definition and
//! hover each read their answer off the same record, so they can't tell two
//! stories of one state.

use std::path::Path;

use lsp_types::{Hover, Uri};

use super::definition::{Located, fold_definition};
use super::hover::{FilePrefix, project_hover};
use crate::inbox::{Superseded, Watch};
use crate::semantic::{RequestEnv, SemanticState};
use crate::server::State;

/// What every set said at the cursor, in the order of its sets.
pub(super) struct SetAnswers {
    /// The names the sets give values.
    pub(super) names: Vec<String>,
    /// Each set's definition: `None` where it declined, recorded nothing, or
    /// read the file as a signature item.
    pub(super) definitions: Vec<Option<Located>>,
    /// Each set's hover, where hover asked; `None` where it has none.
    pub(super) hovers: Vec<Option<Hover>>,
}

impl SetAnswers {
    /// The definition every set gives, where they all give the same one.
    pub(super) fn definition(&self) -> Option<&Located> {
        let first = self.definitions.first()?.as_ref()?;
        self.definitions
            .iter()
            .all(|definition| definition.as_ref() == Some(first))
            .then_some(first)
    }

    /// The hover every set gives, where they all give the same one.
    pub(super) fn hover(&self) -> Option<&Hover> {
        let first = self.hovers.first()?.as_ref()?;
        self.hovers
            .iter()
            .all(|hover| hover.as_ref() == Some(first))
            .then_some(first)
    }
}

/// What each symbol set's fold says at `byte` of the file at `path`, or
/// `None` where the project's sets are not tried: its own fold serves it, it
/// is refused for anything but undecided names, or past the limit
/// ([`crate::project_deferral::SymbolSetsVerdict`]). With `hover_text`, the
/// text of the file, each set's hover is asked too.
pub(super) fn over_symbol_sets(
    state: &mut State,
    path: &Path,
    uri: &Uri,
    hover_text: Option<&str>,
    byte: usize,
    watch: &Watch,
) -> Result<Option<SetAnswers>, Superseded> {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(sets) = semantic.locate_file_over_symbol_sets(path, workspace, docs, watch)? else {
        return Ok(None);
    };
    let names = sets
        .first()
        .map(|first| first.symbols().values().keys().cloned().collect())
        .unwrap_or_default();
    let mut shared: RequestEnv = None;
    let mut answers = SetAnswers {
        names,
        definitions: Vec::with_capacity(sets.len()),
        hovers: Vec::with_capacity(sets.len()),
    };
    for located in sets {
        if located.file().file.as_impl().is_none() {
            answers.definitions.push(None);
            answers.hovers.push(None);
            continue;
        }
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = state;
        let resolution =
            semantic.file_resolution_over_sets(&located, workspace, docs, watch, &mut shared)?;
        let definition = match &resolution {
            Some(resolution) => fold_definition(
                state,
                &located,
                resolution,
                uri,
                byte,
                watch,
                Some(&mut shared),
            )?,
            None => None,
        };
        answers.definitions.push(definition);
        let hover = match hover_text {
            Some(text) => hover_of(state, located, text, byte, watch, &mut shared)?,
            None => None,
        };
        answers.hovers.push(hover);
    }
    Ok(Some(answers))
}

/// The hover of one set's fold at `byte` of `text`.
fn hover_of(
    state: &mut State,
    located: crate::semantic::LocatedFile,
    text: &str,
    byte: usize,
    watch: &Watch,
    shared: &mut RequestEnv,
) -> Result<Option<Hover>, Superseded> {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(inference) = SemanticState::file_inference_over_sets(
        semantic, &located, workspace, docs, watch, shared,
    )?
    else {
        return Ok(None);
    };
    Ok(project_hover(
        state,
        &FilePrefix { located, inference },
        text,
        byte,
    ))
}
