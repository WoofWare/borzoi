//! Content the walk does not take, which MSBuild may: the arms of a `<Choose>`
//! whose gates it could not decide. The walk evaluates nothing there, but a
//! `<ProjectReference>` it holds may be the build's, so each such item group is
//! handed to the item pass ([`State::defer_untaken_group`]), which doubts the
//! reference list where one reads a name the walk doubts
//! (`item_pass::taint_group_references_on_doubted_reads`).
//!
//! An arm MSBuild cannot take holds no reference the build makes
//! ([`arm_is_dead`]). Whether it can is decided by gates that may read what the
//! content before them writes, whose value there the walk does not hold
//! ([`State::unheld_on_the_path`]).

use std::collections::{HashMap, HashSet};

use roxmltree::Node;

use crate::document::{
    attribute, element_name, every_child, first_msbuild_child, msbuild_children,
    next_msbuild_sibling,
};

use super::item_pass::DeferredGroupKind;
use super::{State, condition, directory_build};

/// The walk of content the walk does not take ([`State::untaken`]).
#[derive(Default)]
pub(super) struct Untaken {
    /// Lower-cased names written on the path, whose value there is unknown.
    unheld: HashSet<String>,
    /// The names [`Self::unheld`] gained, in order, so that a branch can undo
    /// its own on leaving ([`visit_branch`]).
    gained: Vec<String>,
    /// How many of the `<Choose>` arms the walk is in MSBuild cannot take
    /// ([`arm_is_dead`]).
    dead_arms: usize,
}

impl Untaken {
    /// Mark `names` unknown to what follows on the path.
    fn mark_unheld(&mut self, names: impl IntoIterator<Item = String>) {
        for name in names {
            if self.unheld.insert(name.clone()) {
                self.gained.push(name);
            }
        }
    }
}

impl State<'_> {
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

    /// Whether `name` is written on the path of the content the walk visits and
    /// does not take, so that the walk holds no value of it there.
    pub(super) fn unheld_on_the_path(&self, name: &str) -> bool {
        self.untaken
            .as_ref()
            .is_some_and(|untaken| untaken.unheld.contains(&name.to_ascii_lowercase()))
    }

    /// Whether the content the walk visits stands in an arm MSBuild cannot take.
    pub(super) fn in_a_dead_arm(&self) -> bool {
        self.untaken
            .as_ref()
            .is_some_and(|untaken| untaken.dead_arms > 0)
    }
}

/// The way the gate of `node` decides whatever the names the walk is not
/// certain of hold: `Some(true)` with no condition, `None` where MSBuild may
/// take either side. Decided with no file system: MSBuild may not evaluate a
/// gate in content the walk does not take, so asking probes nothing, and an
/// `Exists` decides nothing.
pub(super) fn gate(node: Node<'_, '_>, state: &State<'_>) -> Option<bool> {
    let Some(condition) = attribute(node, "Condition") else {
        return Some(true);
    };
    match condition::decide_without(
        &condition,
        &state.lookup,
        None,
        state.condition_site(),
        &|name| !directory_build::is_certain(state, name),
    ) {
        condition::Decision::Decided(value) => Some(value),
        _ => None,
    }
}

/// Visit `node`, a child of an arm the walk does not take.
fn visit(node: Node<'_, '_>, state: &mut State<'_>) {
    match element_name(node) {
        "PropertyGroup" if gate(node, state) != Some(false) => {
            for child in every_child(node).filter(Node::is_element) {
                let name = element_name(child).to_ascii_lowercase();
                // A global property's write is discarded, and one whose gate is
                // certainly false writes nothing.
                if !state.protected.contains(&name) && gate(child, state) != Some(false) {
                    state
                        .untaken
                        .as_mut()
                        .expect("an arm is being visited")
                        .mark_unheld([name]);
                }
            }
        }
        "Choose" => visit_whens(node, 0, state),
        "ItemGroup" => state.defer_untaken_group(node),
        _ => {}
    }
}

/// Visit the `<When>`s of the `<Choose>` at `node` from the `from`th on, and
/// the `<Otherwise>`, as far as MSBuild may choose one. MSBuild evaluates a
/// `<When>` only while every earlier one was false, and takes the `<Otherwise>`
/// only when all were.
pub(super) fn visit_whens(node: Node<'_, '_>, from: usize, state: &mut State<'_>) {
    // Each branch starts from what the path held before the `<Choose>`; what
    // follows it on the path, from what any of them wrote.
    let mut written = HashSet::new();
    let mut taken = false;
    for when in msbuild_children(node)
        .filter(|c| element_name(*c) == "When")
        .skip(from)
    {
        let decision = gate(when, state);
        if decision != Some(false) {
            written.extend(visit_branch(when, state));
        }
        if decision == Some(true) {
            taken = true;
            break;
        }
    }
    if !taken
        && let Some(otherwise) = msbuild_children(node).find(|c| element_name(*c) == "Otherwise")
    {
        written.extend(visit_branch(otherwise, state));
    }
    if let Some(untaken) = state.untaken.as_mut() {
        untaken.mark_unheld(written);
    }
    state.arm_decisions.remove(&choose_key(node));
}

/// Visit what the `<When>` or `<Otherwise>` at `branch` holds, from what the
/// path held before it. The names it writes, which it leaves the path as it
/// found it without.
pub(super) fn visit_branch(branch: Node<'_, '_>, state: &mut State<'_>) -> HashSet<String> {
    // The outermost arm is visited for the references in it alone.
    let outermost = state.untaken.is_none();
    if outermost && !holds_a_reference(branch) {
        return HashSet::new();
    }
    // Decided on the path as it stands at the `<Choose>`.
    let dead = arm_is_dead(branch, state);
    let untaken = state.untaken.get_or_insert_default();
    untaken.dead_arms += usize::from(dead);
    let mark = untaken.gained.len();
    for child in msbuild_children(branch) {
        visit(child, state);
    }
    let untaken = state.untaken.as_mut().expect("an arm is being visited");
    untaken.dead_arms -= usize::from(dead);
    let mut written = HashSet::new();
    for name in untaken.gained.drain(mark..) {
        untaken.unheld.remove(&name);
        written.insert(name);
    }
    if outermost {
        state.untaken = None;
    }
    written
}

/// Whether `branch` holds a `<ProjectReference>`, in any case, that may add a
/// reference.
///
/// Only through what MSBuild reads ([`msbuild_children`]): what a prefixed
/// element holds is skipped with it, and a prefixed item or metadatum is
/// refused, so there is none where MSBuild loads the file.
fn holds_a_reference(branch: Node<'_, '_>) -> bool {
    let mut below: Vec<Node<'_, '_>> = msbuild_children(branch).collect();
    while let Some(node) = below.pop() {
        if element_name(node).eq_ignore_ascii_case("ProjectReference")
            && node.has_attribute("Include")
        {
            return true;
        }
        below.extend(msbuild_children(node));
    }
    false
}

/// Whether MSBuild cannot take the `<When>` or `<Otherwise>` at `branch`, by
/// the gates of its `<Choose>`, which MSBuild evaluates on the state before
/// the `<Choose>`: an earlier `<When>`'s true, or its own false, each decided
/// whatever the names the walk doubts hold, those the path writes
/// included ([`State::reference_gate_decision`]). A refusal a clean write
/// overwrote does not keep such a gate open, as it keeps an import point's
/// ([`directory_build::decision_from_certain_inputs`]): [`super::item_pass`]'s
/// reference check does not count what is deferred from there.
///
/// Only an arm holding a `<ProjectReference>` is asked about, as only such an
/// arm defers a group the check reads, so an arm with none probes nothing.
/// The arms' fates are taken in one forward pass over the `<Choose>` per pass
/// over its arms (`State::arm_decisions`, which [`visit_whens`] and
/// `handle_choose` clear when the pass ends), as far as the arm asked about
/// and no further, and a gate after one that holds whatever the doubted names
/// hold is not evaluated, as MSBuild does not evaluate it: so a chain of `n`
/// arms costs at most `n` decisions, and the read set gains no probe MSBuild
/// does not make.
fn arm_is_dead(branch: Node<'_, '_>, state: &mut State<'_>) -> bool {
    if !holds_a_reference(branch) {
        return false;
    }
    // Once the walk has hidden content no arm is ruled out (a gate reading a
    // doubted name settles nothing then, `State::reference_gate_decision`),
    // and a gate decided on held values alone may itself rest on a value the
    // hidden content rewrote, so none is probed: an arm counts as live, which
    // costs at most a decline.
    if state.walk_opaque.is_some() {
        return false;
    }
    let Some(choose) = branch.parent_element() else {
        return false;
    };
    let mut fates = state
        .arm_decisions
        .remove(&choose_key(choose))
        .unwrap_or_default();
    // From the arm after the last one taken, which is found at once.
    // Each arm is one MSBuild reads ([`msbuild_children`]): a prefixed one is
    // not there.
    let mut next = match fates.last {
        Some(last) => choose
            .document()
            .get_node(last)
            .and_then(next_msbuild_sibling),
        None => first_msbuild_child(choose),
    };
    while !fates.dead.contains_key(&branch.range().start)
        && let Some(arm) = next
    {
        next = next_msbuild_sibling(arm);
        let gate = attribute(arm, "Condition").filter(|_| element_name(arm) == "When");
        let dead = fates.taken
            || match gate {
                Some(condition) => {
                    crate::cost::count(|costs| costs.arm_gate_decisions += 1);
                    match state.reference_gate_decision(&condition, None) {
                        Some(true) => {
                            fates.taken = true;
                            false
                        }
                        Some(false) => true,
                        None => false,
                    }
                }
                None => false,
            };
        fates.dead.insert(arm.range().start, dead);
        fates.last = Some(arm.id());
    }
    let dead = fates
        .dead
        .get(&branch.range().start)
        .copied()
        .unwrap_or(false);
    state.arm_decisions.insert(choose_key(choose), fates);
    dead
}

/// The arms of one `<Choose>` whose fates [`arm_is_dead`] has taken so far,
/// in order.
#[derive(Default)]
pub(super) struct ArmFates {
    /// Each arm's fate, by the offset of its `<When>` or `<Otherwise>`.
    dead: HashMap<usize, bool>,
    /// Whether an arm taken so far holds whatever the doubted names hold, so
    /// that every later one is dead.
    taken: bool,
    /// The last arm taken so far.
    last: Option<roxmltree::NodeId>,
}

/// The key of the `<Choose>` at `choose` in `State::arm_decisions`.
pub(super) fn choose_key(choose: Node<'_, '_>) -> (usize, usize) {
    (
        std::ptr::from_ref(choose.document()) as usize,
        choose.range().start,
    )
}
