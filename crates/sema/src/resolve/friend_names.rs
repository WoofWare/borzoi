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
use std::cell::RefCell;
use std::rc::Rc;

/// Take away each answer of `rf` for a use of a name that
/// [`AssemblyEnv::withholds`] from where it is.
///
/// An answer in a library goes where a friend's non-public name may be open.
/// An answer in the project goes only where an `open` after its declaration
/// may bring one in, as F# then takes that. A definition in the file, and a
/// use of what an expression binds, keep their answers.
pub(super) fn withhold(rf: &mut ResolvedFile, root: &SyntaxNode, assemblies: &AssemblyEnv) {
    if !assemblies.may_have_friend_names() {
        return;
    }
    let scope = Scope::of(root);
    // A definition in the file is what it is, whatever its answer.
    let defined: HashSet<TextRange> = rf.defs().map(|def| def.range).collect();
    // What asks about a use answered `res`: with everything open there for an
    // answer in a library; with the `open`s after the project's declaration
    // for one in the project. Nothing can come between an expression's own
    // binder and its use, nor does a decline have an answer to take away.
    let question = |rf: &ResolvedFile, range: TextRange, res: Resolution| match res {
        _ if defined.contains(&range) => None,
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => {
            Some(None)
        }
        Resolution::Local(id) if id.space() == DefSpace::Local => None,
        // Where this file declares it, or before every `open` here for an
        // earlier file's declaration.
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let end = rf
                .resolved_def(res)
                .map_or(TextSize::from(0), |def| def.range.end());
            Some(Some(end))
        }
        Resolution::Deferred(_) | Resolution::Unresolved => None,
    };
    let site = DeclineSite::pre_walk(DeclineCause::FriendOnlyName);
    for attributes in [false, true] {
        let map = match attributes {
            false => &rf.resolutions,
            true => &rf.attribute_resolutions,
        };
        let withheld: Vec<TextRange> = map
            .iter()
            .filter(|&(&range, &res)| {
                question(rf, range, res)
                    .is_some_and(|past| scope.withholds(root, range, attributes, past, assemblies))
            })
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
    if !assemblies.may_have_friend_names() {
        return;
    }
    let scope = Scope::of(root);
    for (&range, res) in answers.iter_mut() {
        if !matches!(res, Resolution::Deferred(_))
            && scope.withholds(root, range, false, None, assemblies)
        {
            *res = Resolution::Deferred(DeferredReason::IncompleteAssemblies);
        }
    }
}

/// Paths of `open`s, made once and lent to each use they are open at.
type Paths = Rc<[Vec<String>]>;

/// Something open in a namespace or module.
struct Opened {
    /// The range of the namespace or module it counts in.
    within: TextRange,
    /// A path of [`Scope::paths`], and how many of its names.
    path: usize,
    names: usize,
    /// Whether it is an `open type`.
    is_type: bool,
    /// Where an `open` starts; `None` for a beginning of the path of the
    /// namespace or module it is in.
    open_at: Option<TextSize>,
}

/// What a file can have open, going by its text: each `open` counts
/// everywhere in the namespace or module that holds it, before it or after,
/// which can only open more. And the facts that [`Reach::at`] asks of a
/// place, where a place may have more open than its `open`s say.
pub(crate) struct Scope {
    /// The path of each `open` and of each namespace or module the file
    /// declares.
    paths: Vec<Vec<String>>,
    /// What is open where: each `open`'s path, and each beginning of a
    /// namespace's or module's path, which F# has open inside it.
    opens: Vec<Opened>,
    /// The `open`s of each set of [`Self::opens`] that a use has in scope, by
    /// their indices, made once for every use with that set.
    made: RefCell<HashMap<Vec<usize>, Paths>>,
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
            let tokens = long.map(|long| ident_tokens(&long)).unwrap_or_default();
            let rest = super::rooting::split_root(&tokens).map_or(&[][..], |(_, r)| r);
            rest.iter().map(|t| id_text(t).to_string()).collect()
        };
        let has_token = |node: &SyntaxNode, kind: SyntaxKind| {
            let tokens = node.children_with_tokens().filter_map(|e| e.into_token());
            tokens
                .take_while(|t| t.kind() != SyntaxKind::EQUALS_TOK)
                .any(|t| t.kind() == kind)
        };
        let mut scope = Scope {
            paths: Vec::new(),
            opens: Vec::new(),
            made: RefCell::default(),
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
                    // An `open type`'s path is in its type; `open global.B`
                    // opens `B`.
                    let long = node
                        .descendants()
                        .find(|c| c.kind() == SyntaxKind::LONG_IDENT);
                    let tokens = ident_tokens(long.as_ref().unwrap_or(&node));
                    let rest = super::rooting::split_root(&tokens).map_or(&[][..], |(_, r)| r);
                    let opened: Vec<String> = rest.iter().map(|t| id_text(t).to_string()).collect();
                    let holder = node.ancestors().find(|n| {
                        matches!(
                            n.kind(),
                            SyntaxKind::MODULE_OR_NAMESPACE | SyntaxKind::NESTED_MODULE_DECL
                        )
                    });
                    let within = holder.unwrap_or_else(|| root.clone()).text_range();
                    scope.opens.push(Opened {
                        within,
                        path: scope.paths.len(),
                        names: opened.len(),
                        is_type: has_token(&node, SyntaxKind::TYPE_TOK),
                        open_at: Some(node.text_range().start()),
                    });
                    scope.paths.push(opened);
                }
                SyntaxKind::MODULE_OR_NAMESPACE | SyntaxKind::NESTED_MODULE_DECL => {
                    let path = path(&node);
                    let within = node.text_range();
                    let at = scope.paths.len();
                    scope.opens.extend((1..=path.len()).map(|names| Opened {
                        within,
                        path: at,
                        names,
                        is_type: false,
                        open_at: None,
                    }));
                    // Only the file's own header says what it is: a nested
                    // module in a file without one doesn't.
                    if !path.is_empty() && node.kind() == SyntaxKind::MODULE_OR_NAMESPACE {
                        scope.named.push(within);
                    }
                    scope.paths.push(path);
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
    /// `range` may be read as, with what is open there; or, for a use that
    /// the project declares something for at `past`, with only the `open`s
    /// after that: F# takes a library's name of an `open` that follows the
    /// project's own.
    fn withholds(
        &self,
        root: &SyntaxNode,
        range: TextRange,
        attribute: bool,
        past: Option<TextSize>,
        assemblies: &AssemblyEnv,
    ) -> bool {
        let name = dotted_name(root, range);
        let counts = |opened: &Opened| {
            opened.within.contains_range(range)
                && past.is_none_or(|past| opened.open_at.is_some_and(|at| at > past))
        };
        let in_scope: Vec<usize> = (0..self.opens.len())
            .filter(|&k| counts(&self.opens[k]))
            .collect();
        if past.is_some() && in_scope.is_empty() {
            return false;
        }
        let opens = self.opens_of(&in_scope);
        let here = |within: &TextRange| within.contains_range(range);
        let place = Place {
            // A rooted path is read from the root, past every `open`.
            opens: if name.rooted { &[] } else { &opens },
            namespace: &[],
            abbreviations: &self.abbreviated,
            has_a_header: self.named.iter().any(here),
            is_in_a_rec_block: self.rec_blocks.iter().any(here),
            is_past_damaged_text: self.errors.iter().any(|&at| at < range.start()),
            is_past_an_open_of_the_root_block: self
                .root_block_opens
                .iter()
                .any(|&end| end <= range.start()),
            is_past_an_open_type: in_scope.iter().any(|&k| self.opens[k].is_type),
        };
        let reach = Reach::at(place);
        let paths = self.paths(&name, attribute);
        let in_a_type = attribute || is_in_a_type(root, range);
        paths
            .iter()
            .any(|path| assemblies.withholds(path, reach.as_ref(), in_a_type))
    }

    /// The paths of the [`Self::opens`] at `indices`, made once for each set.
    fn opens_of(&self, indices: &[usize]) -> Paths {
        let mut made = self.made.borrow_mut();
        let made = made.entry(indices.to_vec()).or_insert_with(|| {
            let path = |opened: &Opened| self.paths[opened.path][..opened.names].to_vec();
            indices.iter().map(|&k| path(&self.opens[k])).collect()
        });
        Rc::clone(made)
    }

    /// The dotted paths that the use written at `range` may be read as: the
    /// whole dotted name that the range is part of, each abbreviation at its
    /// start written out, and for an attribute, with `Attribute` on its last
    /// name too. A later name of a path may be what F# reads an earlier one as
    /// holding, so the whole path counts for each of its names. Nothing after
    /// a part that isn't a name, such as `f().x`: that reaches a member.
    fn paths(&self, name: &DottedName, attribute: bool) -> Vec<Vec<String>> {
        if name.after_a_value {
            return Vec::new();
        }
        let path = &name.names;
        let mut paths = vec![path.clone()];
        // A rooted path starts at the root, past every abbreviation.
        if let Some((first, rest)) = path.split_first().filter(|_| !name.rooted) {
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

/// The identifier tokens of `node`, in order.
fn ident_tokens(node: &SyntaxNode) -> Vec<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .collect()
}

/// A use's dotted name, as [`dotted_name`] reads it.
struct DottedName {
    /// Its names, past any `global.`, an operator by its compiled name.
    names: Vec<String>,
    /// Whether it starts with `global.`, which F# reads from the root alone.
    rooted: bool,
    /// Whether a part that isn't a name, such as `f()` or `(x)`, comes before
    /// it: what follows a value is its members.
    after_a_value: bool,
}

/// The dotted name that the names in `range` are part of, read from its
/// tokens so that space and comments between the names don't count. A name is
/// an identifier, or an operator in parentheses (`Ops.(++)`).
// Only tokens' ranges are read, which FCS reports as they are.
#[allow(clippy::disallowed_methods)]
fn dotted_name(root: &SyntaxNode, range: TextRange) -> DottedName {
    // Space, comments, and a `#if` and what it leaves out.
    let trivia = SyntaxKind::is_trivia;
    let step = |token: &SyntaxToken, back: bool| {
        let next = |t: &SyntaxToken| if back { t.prev_token() } else { t.next_token() };
        let mut at = next(token);
        while let Some(t) = at.as_ref().filter(|t| trivia(t.kind())) {
            at = next(t);
        }
        at
    };
    // The most tokens an operator in parentheses is spelled with.
    const MOST: usize = 8;
    // The name that starts at `token`, going forward, and its first and last
    // tokens.
    let unit_from = |token: &SyntaxToken| -> Option<(String, SyntaxToken, SyntaxToken)> {
        if token.kind() == SyntaxKind::IDENT_TOK {
            return Some((id_text(token).to_string(), token.clone(), token.clone()));
        }
        if !token.text().starts_with('(') {
            return None;
        }
        let mut tokens = vec![token.clone()];
        while tokens.len() < MOST && !tokens.last()?.text().ends_with(')') {
            tokens.push(step(tokens.last()?, false)?);
        }
        let texts: Vec<&str> = tokens.iter().map(SyntaxToken::text).collect();
        let name = super::extension_names::parenthesised_operator(&texts)?;
        Some((name, token.clone(), tokens.last()?.clone()))
    };
    // The name that ends at `token`, going back.
    let unit_to = |token: &SyntaxToken| -> Option<(String, SyntaxToken, SyntaxToken)> {
        if token.kind() == SyntaxKind::IDENT_TOK {
            return unit_from(token);
        }
        let mut open = token.clone();
        for _ in 0..MOST {
            if open.text().starts_with('(') {
                return unit_from(&open).filter(|(_, _, last)| last == token);
            }
            open = step(&open, true)?;
        }
        None
    };
    let first = root.token_at_offset(range.start()).right_biased();
    let mut units = Vec::new();
    let mut at = first.filter(|t| !trivia(t.kind()));
    while let Some(token) = at.take() {
        if token.text_range().start() >= range.end() {
            break;
        }
        let Some(unit) = unit_from(&token) else {
            break;
        };
        let last = unit.2.clone();
        units.push(unit);
        at = step(&last, false).filter(|t| t.kind() == SyntaxKind::DOT_TOK);
        at = at.and_then(|dot| step(&dot, false));
    }
    if units.is_empty() {
        // An operator written bare (`a +! b`), by its compiled name.
        let text = root.text().slice(range).to_string();
        let bare = text
            .trim_matches(|c| c == '(' || c == ')')
            .trim()
            .to_string();
        let compiled = super::extension_names::parenthesised_operator(&["(", &bare, ")"]);
        let names = vec![compiled.unwrap_or(bare)];
        return DottedName {
            names,
            rooted: false,
            after_a_value: false,
        };
    }
    // The names before the range.
    let mut before = Vec::new();
    let mut after_a_value = false;
    let mut at = units[0].1.clone();
    while let Some(dot) = step(&at, true).filter(|t| t.kind() == SyntaxKind::DOT_TOK) {
        match step(&dot, true).and_then(|t| unit_to(&t)) {
            Some(unit) => {
                at = unit.1.clone();
                before.push(unit);
            }
            None => {
                after_a_value = true;
                break;
            }
        }
    }
    before.reverse();
    // And after it.
    let mut after = Vec::new();
    let mut at = units.last().expect("a name").2.clone();
    while let Some(dot) = step(&at, false).filter(|t| t.kind() == SyntaxKind::DOT_TOK) {
        match step(&dot, false).and_then(|t| unit_from(&t)) {
            Some(unit) => {
                at = unit.2.clone();
                after.push(unit);
            }
            None => break,
        }
    }
    let all: Vec<_> = before.into_iter().chain(units).chain(after).collect();
    let firsts: Vec<SyntaxToken> = all.iter().map(|(_, first, _)| first.clone()).collect();
    let (rooted, past) = match super::rooting::split_root(&firsts) {
        Ok((rooting, rest)) => (
            rooting == super::rooting::Rooting::Rooted,
            firsts.len() - rest.len(),
        ),
        // A bare `global` has no reading.
        Err(_) => (true, firsts.len()),
    };
    DottedName {
        names: all
            .into_iter()
            .skip(past)
            .map(|(name, _, _)| name)
            .collect(),
        rooted,
        after_a_value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use borzoi_cst::parser::parse;

    /// [`dotted_name`] of the first `at` in `text`.
    fn read(text: &str, at: &str) -> (Vec<String>, bool, bool) {
        let root = parse(text).root;
        let start = text.find(at).expect("the use is in the text");
        let start = TextSize::try_from(start).expect("a small text");
        let end = start + TextSize::try_from(at.len()).expect("a small text");
        let name = dotted_name(&root, TextRange::new(start, end));
        (name.names, name.rooted, name.after_a_value)
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_use_is_read_as_the_names_f_sharp_looks_up() {
        let text = "module M\nlet a = global.A.B.c\n";
        assert_eq!(read(text, "B"), (names(&["A", "B", "c"]), true, false));
        let text = "module M\nlet a = Ops.(++) 1 2\n";
        assert_eq!(
            read(text, "Ops"),
            (names(&["Ops", "op_PlusPlus"]), false, false)
        );
        let text = "module M\nlet a = 1 +! 2\n";
        assert_eq!(read(text, "+!"), (names(&["op_PlusBang"]), false, false));
        let text = "module M\nlet a = ``A B``.c\n";
        assert_eq!(read(text, "c"), (names(&["A B", "c"]), false, false));
        let text = "module M\nlet a = f().c\n";
        assert_eq!(read(text, "c"), (names(&["c"]), false, true));
    }

    #[test]
    fn a_name_is_read_across_an_if() {
        let text = "module M\nlet a =\n    A.\n#if NEVER\n        Nope\n#else\n        b\n#endif\n";
        assert_eq!(read(text, "b"), (names(&["A", "b"]), false, false));
    }

    #[test]
    fn only_the_file_s_own_header_is_a_header() {
        let headerless = parse("module Inner =\n    let a = 1\n").root;
        assert_eq!(Scope::of(&headerless).named, Vec::new());
        let headed = parse("module M\nmodule Inner =\n    let a = 1\n").root;
        assert_eq!(Scope::of(&headed).named.len(), 1);
    }
}
