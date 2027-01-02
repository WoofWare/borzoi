//! No answer for a name that a friend library may have a non-public
//! declaration of (#2502).
//!
//! A library whose `InternalsVisibleTo` names the project lets F# find its
//! `internal` declarations there too. Name resolution reads only what
//! everyone sees of a library, so where a use may reach one of those, F# may
//! bind it to that and we to something else. [`withhold`] takes the answer
//! away: it changes an answer to none, and nothing else.

use borzoi_cst::syntax::{SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TextSize};

use super::id_text;
use super::model::{DeclineCause, DeclineSite, DeferredReason, Resolution, ResolvedFile};
use crate::assembly_env::AssemblyEnv;
use crate::assembly_env::library_names::{Place, Reach};
use crate::def::DefSpace;
use crate::hash::{HashMap, HashSet};

/// Take away each answer of `rf` for a use of a name that
/// [`AssemblyEnv::withholds`] from where it is.
///
/// Two answers stay: a binder's own occurrence, and a use of something that
/// an expression binds, which is nearer than anything an `open` brings in.
pub(super) fn withhold(rf: &mut ResolvedFile, root: &SyntaxNode, assemblies: &AssemblyEnv) {
    if !assemblies.has_friend_names() {
        return;
    }
    let scope = Scope::of(root);
    let keeps = |rf: &ResolvedFile, range: TextRange, res: Resolution| match res {
        Resolution::Deferred(_) | Resolution::Unresolved => true,
        Resolution::Local(def) => def.space() == DefSpace::Local || rf.def(def).range == range,
        _ => false,
    };
    let site = DeclineSite::pre_walk(DeclineCause::FriendOnlyName);
    for attributes in [false, true] {
        let map = match attributes {
            false => &rf.resolutions,
            true => &rf.attribute_resolutions,
        };
        let withheld: Vec<TextRange> = map
            .iter()
            .filter(|&(&range, &res)| !keeps(rf, range, res))
            .filter(|&(&range, _)| scope.withholds(root, range, attributes, assemblies))
            .map(|(&range, _)| range)
            .collect();
        let map = match attributes {
            false => &mut rf.resolutions,
            true => &mut rf.attribute_resolutions,
        };
        for range in withheld {
            map.insert(
                range,
                Resolution::Deferred(DeferredReason::IncompleteAssemblies),
            );
            rf.decline_sites.entry(range).or_insert(site);
        }
    }
}

/// Take away each of inference's answers for a member, in `answers`, where
/// [`withhold`] would take away the resolver's: where the member is read
/// through a path of names, such as `M.f`, which may be a library's module
/// and its value.
pub(crate) fn withhold_members(
    answers: &mut HashMap<TextRange, Resolution>,
    root: &SyntaxNode,
    assemblies: &AssemblyEnv,
) {
    if !assemblies.has_friend_names() {
        return;
    }
    let scope = Scope::of(root);
    for (&range, res) in answers.iter_mut() {
        if !matches!(res, Resolution::Deferred(_))
            && scope.withholds(root, range, false, assemblies)
        {
            *res = Resolution::Deferred(DeferredReason::IncompleteAssemblies);
        }
    }
}

/// What a file can have open, going by its text: each `open` counts
/// everywhere in the namespace or module that holds it, before it or after,
/// which can only open more. And the facts that [`Reach::at`] asks of a
/// place, where a place may have more open than its `open`s say.
pub(crate) struct Scope {
    /// The path of each `open`, and each namespace or module the file declares
    /// and each of their beginnings, which F# has open inside them; each with
    /// the range of the namespace or module it counts in, and whether it is an
    /// `open type`.
    opens: Vec<(TextRange, Vec<String>, bool)>,
    /// Each module abbreviation's name, and the paths it may stand for.
    abbreviations: HashMap<String, Vec<Vec<String>>>,
    /// The names of [`Self::abbreviations`].
    abbreviated: HashSet<String>,
    /// The range of each namespace or module with a name in its header.
    named: Vec<TextRange>,
    /// The range of each `rec` namespace or module.
    rec_blocks: Vec<TextRange>,
    /// Where the parser recovered from each syntax error.
    errors: Vec<TextSize>,
    /// Where each `namespace global` block with an `open` ends.
    root_block_opens: Vec<TextSize>,
}

impl Scope {
    fn of(root: &SyntaxNode) -> Scope {
        let path = |node: &SyntaxNode| -> Vec<String> {
            let long = node.children().find(|c| c.kind() == SyntaxKind::LONG_IDENT);
            long.map(|long| idents(&long)).unwrap_or_default()
        };
        let has_token = |node: &SyntaxNode, kind: SyntaxKind| {
            let tokens = node.children_with_tokens().filter_map(|e| e.into_token());
            tokens
                .take_while(|t| t.kind() != SyntaxKind::EQUALS_TOK)
                .any(|t| t.kind() == kind)
        };
        let mut scope = Scope {
            opens: Vec::new(),
            abbreviations: HashMap::default(),
            abbreviated: HashSet::default(),
            named: Vec::new(),
            rec_blocks: Vec::new(),
            errors: Vec::new(),
            root_block_opens: Vec::new(),
        };
        for node in root.descendants() {
            match node.kind() {
                SyntaxKind::OPEN_DECL => {
                    // An `open type`'s path is in its type.
                    let long = node
                        .descendants()
                        .find(|c| c.kind() == SyntaxKind::LONG_IDENT);
                    let opened = long.map_or_else(|| idents(&node), |long| idents(&long));
                    let holder = node.ancestors().find(|n| {
                        matches!(
                            n.kind(),
                            SyntaxKind::MODULE_OR_NAMESPACE | SyntaxKind::NESTED_MODULE_DECL
                        )
                    });
                    let within = holder.unwrap_or_else(|| root.clone()).text_range();
                    let is_type = has_token(&node, SyntaxKind::TYPE_TOK);
                    scope.opens.push((within, opened, is_type));
                }
                SyntaxKind::MODULE_OR_NAMESPACE | SyntaxKind::NESTED_MODULE_DECL => {
                    let path = path(&node);
                    let within = node.text_range();
                    let prefixes = (1..=path.len()).map(|n| (within, path[..n].to_vec(), false));
                    scope.opens.extend(prefixes);
                    if !path.is_empty() {
                        scope.named.push(within);
                    }
                    if has_token(&node, SyntaxKind::REC_TOK) {
                        scope.rec_blocks.push(within);
                    }
                    let opens_something = || {
                        node.descendants()
                            .any(|n| n.kind() == SyntaxKind::OPEN_DECL)
                    };
                    if has_token(&node, SyntaxKind::GLOBAL_TOK) && opens_something() {
                        scope.root_block_opens.push(within.end());
                    }
                }
                SyntaxKind::MODULE_ABBREV_DECL => {
                    let name = node
                        .children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .find(|t| t.kind() == SyntaxKind::IDENT_TOK);
                    if let Some(name) = name {
                        let target = path(&node);
                        let name = id_text(&name).to_string();
                        scope.abbreviated.insert(name.clone());
                        scope.abbreviations.entry(name).or_default().push(target);
                    }
                }
                SyntaxKind::ERROR => scope.errors.push(node.text_range().start()),
                _ => {}
            }
        }
        scope
    }

    /// Whether [`AssemblyEnv::withholds`] any path that the use written at
    /// `range` may be read as.
    fn withholds(
        &self,
        root: &SyntaxNode,
        range: TextRange,
        attribute: bool,
        assemblies: &AssemblyEnv,
    ) -> bool {
        let here = |within: &TextRange| within.contains_range(range);
        let in_scope = self.opens.iter().filter(|(within, _, _)| here(within));
        let opens: Vec<Vec<String>> = in_scope.clone().map(|(_, path, _)| path.clone()).collect();
        let place = Place {
            opens: &opens,
            namespace: &[],
            abbreviations: &self.abbreviated,
            has_a_header: self.named.iter().any(here),
            is_in_a_rec_block: self.rec_blocks.iter().any(here),
            is_past_damaged_text: self.errors.iter().any(|&at| at < range.start()),
            is_past_an_open_of_the_root_block: self
                .root_block_opens
                .iter()
                .any(|&end| end <= range.start()),
            is_past_an_open_type: in_scope.clone().any(|(_, _, is_type)| *is_type),
        };
        let reach = Reach::at(place);
        let paths = self.paths(root, range, attribute);
        let in_a_type = attribute || is_in_a_type(root, range);
        paths
            .iter()
            .any(|path| assemblies.withholds(path, reach.as_ref(), in_a_type))
    }

    /// The dotted paths that the use written at `range` may be read as: the
    /// whole dotted name that the range is part of, each abbreviation at its
    /// start written out, and for an attribute, with `Attribute` on its last
    /// name too. A later name of a path may be what F# reads an earlier one as
    /// holding, so the whole path counts for each of its names. Nothing after
    /// a part that isn't a name, such as `f().x`: that reaches a member.
    fn paths(&self, root: &SyntaxNode, range: TextRange, attribute: bool) -> Vec<Vec<String>> {
        let (path, after_a_value) = dotted_name(root, range);
        if after_a_value {
            return Vec::new();
        }
        let mut paths = vec![path.clone()];
        if let Some((first, rest)) = path.split_first() {
            for target in self.abbreviations.get(first).into_iter().flatten() {
                paths.push([&target[..], rest].concat());
            }
        }
        if attribute {
            let suffixed = paths.iter().filter_map(|path| {
                let (last, before) = path.split_last()?;
                Some([before, &[format!("{last}Attribute")]].concat())
            });
            paths.extend(suffixed.collect::<Vec<_>>());
        }
        paths
    }
}

/// Whether the name at `range` is written as a type, as in `x: T` or
/// `List<T>`, where only a type can be what its last name means.
fn is_in_a_type(root: &SyntaxNode, range: TextRange) -> bool {
    let token = root.token_at_offset(range.start()).right_biased();
    let mut above = token.iter().flat_map(|t| t.parent_ancestors());
    above
        .find(|node| node.kind() != SyntaxKind::LONG_IDENT)
        .is_some_and(|node| node.kind() == SyntaxKind::LONG_IDENT_TYPE)
}

/// The identifiers of `node`, in order.
fn idents(node: &SyntaxNode) -> Vec<String> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .map(|t| id_text(&t).to_string())
        .collect()
}

/// The dotted name that the identifiers in `range` are part of, read from
/// identifier tokens so that space and comments between the names don't
/// count; and whether a part that isn't a name, such as `f()` or `(x)`, comes
/// before it. A range with no identifier, such as `(*)`, is its text without
/// the parentheses.
// Only identifier tokens' ranges are read, which FCS reports as they are;
// the glued `(*)` is never one.
#[allow(clippy::disallowed_methods)]
fn dotted_name(root: &SyntaxNode, range: TextRange) -> (Vec<String>, bool) {
    let trivia = |kind: SyntaxKind| {
        matches!(
            kind,
            SyntaxKind::WHITESPACE
                | SyntaxKind::NEWLINE
                | SyntaxKind::BLOCK_COMMENT
                | SyntaxKind::LINE_COMMENT
        )
    };
    let ident = |t: &SyntaxToken| t.kind() == SyntaxKind::IDENT_TOK;
    let within: Vec<SyntaxToken> = match root.covering_element(range).into_node() {
        Some(node) => node
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| range.contains_range(t.text_range()) && ident(t))
            .collect(),
        None => root
            .covering_element(range)
            .into_token()
            .filter(ident)
            .into_iter()
            .collect(),
    };
    let (Some(first), Some(last)) = (within.first().cloned(), within.last().cloned()) else {
        let text = root.text().slice(range).to_string();
        let text = text
            .strip_prefix('(')
            .and_then(|t| t.strip_suffix(')'))
            .map_or(text.as_str(), str::trim)
            .to_string();
        return (vec![text], false);
    };
    let step = |token: &SyntaxToken, back: bool| {
        let next = |t: &SyntaxToken| if back { t.prev_token() } else { t.next_token() };
        let mut at = next(token);
        while let Some(t) = at.as_ref().filter(|t| trivia(t.kind())) {
            at = next(t);
        }
        at
    };
    let mut before = Vec::new();
    let mut after_a_value = false;
    let mut at = first;
    while let Some(dot) = step(&at, true).filter(|t| t.kind() == SyntaxKind::DOT_TOK) {
        match step(&dot, true) {
            Some(name) if ident(&name) => {
                before.push(id_text(&name).to_string());
                at = name;
            }
            _ => {
                after_a_value = true;
                break;
            }
        }
    }
    before.reverse();
    let mut parts = before;
    parts.extend(within.iter().map(|t| id_text(t).to_string()));
    let mut at = last;
    while let Some(dot) = step(&at, false).filter(|t| t.kind() == SyntaxKind::DOT_TOK) {
        match step(&dot, false) {
            Some(name) if ident(&name) => {
                parts.push(id_text(&name).to_string());
                at = name;
            }
            _ => break,
        }
    }
    (parts, after_a_value)
}
