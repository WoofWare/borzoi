//! Go-to-definition and hover where a project is refused under its
//! evaluation's own symbols only because its files read names the evaluation
//! leaves undecided (#1254, `docs/symbol-sets-plan.md`, step 4).
//!
//! One loop folds the project under each symbol set its refusal says to try
//! ([`SemanticState::locate_file_over_symbol_sets`]) and records each set's
//! definition at the cursor, and its hover where hover asks, where the
//! cursor is in code every set reads. The request gives
//! every set the env the first one was given ([`RequestEnv`]). Definition and
//! hover each read their answer off the same record, so they can't tell two
//! stories of one state.

use std::path::Path;

use lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind, Uri};

use super::definition::{Located, fold_definition};
use super::hover::{DEPENDS_ON_SYMBOLS, FilePrefix, project_hover};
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

    /// What hover answers, decided from the definition first
    /// (`hover::hover_over_symbol_sets`).
    pub(super) fn hover_decision(&self) -> Option<Hover> {
        let defined = self.definition().is_some();
        // A hover every set gives says one thing of one declaration, or of a
        // name with none, such as a literal; where the sets find different
        // declarations, it would say otherwise than go-to-definition does.
        let undefined = self.definitions.iter().all(Option::is_none);
        if let Some(hover) = self.hover()
            && (defined || undefined)
        {
            return Some(hover.clone());
        }
        // That what hover shows depends on the symbols is said only where two
        // sets' hovers do differ: where none has one, there is nothing to say.
        if !defined || self.hovers.iter().all(Option::is_none) {
            return None;
        }
        // The range of a set's hover, where one has a hover at the cursor.
        let range = self.hovers.iter().flatten().find_map(|hover| hover.range);
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: format!(
                    "{DEPENDS_ON_SYMBOLS}\n\nThis name is the same declaration whichever of {} \
                     the build defines, but what hover shows of it, such as its type, depends \
                     on which it does. Go to definition still finds it.",
                    self.names
                        .iter()
                        .map(|name| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            }),
            range,
        })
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
        // A cursor in code some set skips is answered by no set: what a set
        // that reads the code around it would say is of other code.
        if !active_at(&located, byte) {
            return Ok(None);
        }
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

/// Whether `byte` of the located file is in code its set's parse reads: not
/// in a region an `#if` skips under that set.
fn active_at(located: &crate::semantic::LocatedFile, byte: usize) -> bool {
    let Ok(offset) = borzoi_cst::syntax::TextSize::try_from(byte) else {
        return false;
    };
    let root = located.file().file.syntax();
    if offset > root.text_range().end() {
        return false;
    }
    !root
        .token_at_offset(offset)
        .any(|token| token.kind() == borzoi_cst::syntax::SyntaxKind::INACTIVECODE)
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

#[cfg(test)]
mod tests {
    use lsp_types::{Location, Position, Range};

    use super::*;

    fn located(line: u32) -> Option<Located> {
        Some(Located::Ready(Location {
            uri: "file:///w/A.fs".parse().unwrap(),
            range: Range::new(Position::new(line, 4), Position::new(line, 5)),
        }))
    }

    fn hover(text: &str) -> Option<Hover> {
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: text.to_string(),
            }),
            range: Some(Range::new(Position::new(3, 4), Position::new(3, 5))),
        })
    }

    fn answers(definitions: Vec<Option<Located>>, hovers: Vec<Option<Hover>>) -> SetAnswers {
        SetAnswers {
            names: vec!["NET8_0".to_string()],
            definitions,
            hovers,
        }
    }

    fn depends(decided: &Option<Hover>) -> bool {
        decided.as_ref().is_some_and(|hover| {
            matches!(&hover.contents, HoverContents::Markup(markup) if markup.value.starts_with(DEPENDS_ON_SYMBOLS))
        })
    }

    /// Hover over the sets, case by case: the sets' common hover where they
    /// agree on the definition or none has one; "depends" only where they
    /// agree on the definition and two hovers differ; nothing where none has
    /// a hover, or the definitions differ.
    #[test]
    fn hover_is_decided_from_the_definition() {
        let same = answers(vec![located(2), located(2)], vec![hover("a"), hover("a")]);
        assert_eq!(same.hover_decision(), hover("a"));
        let literal = answers(vec![None, None], vec![hover("1"), hover("1")]);
        assert_eq!(literal.hover_decision(), hover("1"));
        let differ = answers(vec![located(2), located(2)], vec![hover("a"), hover("b")]);
        assert!(depends(&differ.hover_decision()));
        let one_has_none = answers(vec![located(2), located(2)], vec![hover("a"), None]);
        assert!(depends(&one_has_none.hover_decision()));
        let none_has_one = answers(vec![located(2), located(2)], vec![None, None]);
        assert_eq!(none_has_one.hover_decision(), None);
        let two_declarations = answers(vec![located(2), located(4)], vec![hover("a"), hover("a")]);
        assert_eq!(two_declarations.hover_decision(), None);
        let one_declines = answers(vec![located(2), None], vec![hover("a"), hover("b")]);
        assert_eq!(one_declines.hover_decision(), None);
    }
}
