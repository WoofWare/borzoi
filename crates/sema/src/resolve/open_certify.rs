//! Whether the extension-scope gate may enumerate an `open`: the **certified
//! domain** (#794 PR 2a-i).
//!
//! An `open` is enumerated only when its written path (`open A.B` or
//! `open global.A.B`) names exactly what it opens, with no relative or
//! shortened reading and no abbreviation in between, and:
//!
//! - on the **project** side, every interpretation the resolver found is a
//!   namespace reading or a project module at that path whose values the walk
//!   can list (no module abbreviation, no module whose values it hides);
//! - on the **assembly** side, the path names namespaces only: no entity of
//!   any accessibility sits at any split of it. What the assemblies bring is
//!   then exactly the contents of the namespace at the written path, which
//!   the gate asks about directly (the extension query),
//!   whatever the resolver made of the path;
//! - and every **other reading** F# could give the path holds nothing in the
//!   assemblies, of any accessibility. FCS also reads it relative to each
//!   enclosing container and to each container an earlier `open` lent (the
//!   implicit opens included), and through the `[<AutoOpen>]` modules that
//!   any of those or the root holds; or, where the path is `global.`-rooted,
//!   relative to `Microsoft` alone. The resolver lists
//!   those readings through the public view, so a friend assembly's
//!   internal-only namespace or module at one is missing from its
//!   interpretations; [`certify`] asks the [`ExistenceSet`] about each
//!   instead ([`held_readings`]). A module abbreviation at the
//!   path's head is a reading it cannot bound, and declines.
//!
//! Every other `open` is unenumerated and declines every call. The assembly
//! side is read only through an [`ExistenceSet`]: what the assemblies'
//! raw metadata declares at every accessibility, behind a module boundary
//! that holds no reference to the env. Name resolution's view of an assembly
//! is the public one, but a friend assembly's internal extension is in scope
//! all the same (`InternalsVisibleTo`), so [`certify`] cannot be handed
//! anything that answers from that view. `infer_assembly_extension_grid` holds the domain
//! to FCS over every `open` form, and to a visibility perturbation.
//!
//! Name resolution asks a weaker question here, where it reads a library's names
//! past an `open` of a project module ([`Certified::is_read_whole`]).
//! `opened_module_contest_grid` holds that to FCS.

use std::ops::RangeInclusive;

use crate::assembly_env::existence::ExistenceSet;

/// One interpretation of an `open`, as the resolver found it, carrying only
/// the project-side facts the domain reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Interpretation<'a> {
    /// A namespace reading (project and/or assembly) at `path`.
    Namespace { path: &'a [String] },
    /// A project module at `path`; `listable` when it is no abbreviation and
    /// the walk can list its values.
    ProjectModule { path: &'a [String], listable: bool },
    /// An assembly module at `path` (#794 PR 2b enumerates these).
    AssemblyModule { path: &'a [String] },
}

/// What the resolver knows of one `open`.
#[derive(Debug, Clone)]
pub(super) struct OpenFacts<'a> {
    /// The path as written, `global.` stripped.
    pub(super) written: &'a [String],
    pub(super) interpretations: Vec<Interpretation<'a>>,
    /// The walk declined to read the path with certainty (an incomplete
    /// prefix, a dropped type the path names, a module only an auto-open
    /// lends a short name, an unmodelled assembly type).
    pub(super) walk_uncertain: bool,
    /// The path was written `global.`-rooted, so F# reads it at the root
    /// alone.
    pub(super) rooted: bool,
    /// The path's head is a module abbreviation in scope.
    pub(super) head_is_alias: bool,
    /// Every container an earlier `open` in scope lent its contents' short
    /// names from, the implicit opens included.
    pub(super) open_prefixes: Vec<&'a [String]>,
    /// The enclosing containers, outermost first: namespace segments, then
    /// module segments.
    pub(super) container_path: &'a [String],
    /// How many of those are namespace segments. F# has the namespace they name
    /// open, and none of those above it.
    pub(super) namespace_depth: usize,
}

/// What [`certify`] finds of an `open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Certified {
    /// The namespace whose assembly content an enumerated `open` brings, or
    /// `None` when the `open` is outside the certified domain.
    pub(super) namespace: Option<Vec<String>>,
    /// Whether F# opens at most one thing of the assemblies' by the path, and the walk
    /// the same: at no more than one of the path's readings do they hold anything,
    /// whatever its accessibility, it is not both a namespace and a module, and the
    /// walk has an interpretation for it. It has none for what holds nothing public,
    /// which a friend's F# opens all the same, nor for a namespace that holds only
    /// units of measure defined through others.
    pub(super) is_read_whole: bool,
}

pub(super) fn certify(facts: &OpenFacts<'_>, assemblies: &ExistenceSet) -> Certified {
    let written = facts.written;
    let held = match written {
        // The root, which an empty path names, is always open.
        [] => Some(Vec::new()),
        _ if facts.walk_uncertain => None,
        _ => held_readings(facts, assemblies),
    };
    let is_read = |as_what: Interpretation<'_>| facts.interpretations.contains(&as_what);
    let is_found = |path: &[String]| match (
        assemblies.may_name_a_namespace(path),
        assemblies.may_name_a_module(path),
    ) {
        (true, true) => false,
        (true, false) => is_read(Interpretation::Namespace { path }),
        (false, true) => is_read(Interpretation::AssemblyModule { path }),
        // A type is there, and an `open` passes over it.
        (false, false) => true,
    };
    let is_certain = |i: &Interpretation<'_>| match *i {
        Interpretation::Namespace { path } => path == written,
        Interpretation::ProjectModule { path, listable } => path == written && listable,
        Interpretation::AssemblyModule { .. } => false,
    };
    let is_certified = !facts.interpretations.is_empty()
        && facts.interpretations.iter().all(is_certain)
        && held.iter().flatten().all(|path| path == written)
        && held.is_some()
        && !written.is_empty()
        && assemblies.names_namespaces_only(written)
        // The namespaces above the block's own bound FCS's reading from above.
        && (facts.rooted
            || containers_hold_nothing(facts, assemblies, 1..=facts.namespace_depth));
    Certified {
        namespace: is_certified.then(|| written.to_vec()),
        is_read_whole: held.is_some_and(|held| match held.as_slice() {
            [] => true,
            [only] => is_found(only),
            _ => false,
        }),
    }
}

/// The paths, each once, that F# may read the written one as and at which the
/// assemblies hold something, of any accessibility: the path as written, and the path
/// under each base that a relative reading starts from (each container an `open` lent,
/// and the block's own namespace). `None` where it may be read as something else: a
/// module abbreviation; what an `[<AutoOpen>]` chain under the root or a base lends
/// under the path's head; or what the assemblies hold at an enclosing *module*, which
/// the walk reads and F# does not.
fn held_readings(facts: &OpenFacts<'_>, assemblies: &ExistenceSet) -> Option<Vec<Vec<String>>> {
    let written = facts.written;
    let head = &written[0];
    let under = |base: &[String]| [base, written].concat();
    let mut held: Vec<Vec<String>> = Vec::new();
    let mut add = |full: Vec<String>| {
        if !assemblies.holds_nothing_at(&full) && !held.contains(&full) {
            held.push(full);
        }
    };
    if facts.rooted {
        add(written.to_vec());
        // F# enters what is directly in FSharp.Core's part of `Microsoft` at the root.
        add(under(&["Microsoft".to_string()]));
        return Some(held);
    }
    if facts.head_is_alias {
        return None;
    }
    let root: &[String] = &[];
    let own_namespace = &facts.container_path[..facts.namespace_depth];
    // Every assembly-level auto-open, opened or contested: the resolver's prefixes
    // leave out a namespace auto-open another assembly also declares.
    let auto_open_bases = match assemblies.auto_open_bases_lead_to(head) {
        true => assemblies.auto_open_bases(),
        false => &[],
    };
    let lent = facts.open_prefixes.iter().copied();
    let lent = lent.chain(auto_open_bases.iter().map(Vec::as_slice));
    for base in lent.chain([root, own_namespace]) {
        if assemblies.lends_a_short_name_under(base, head) {
            return None;
        }
        add(under(base));
    }
    let modules = facts.namespace_depth + 1..=facts.container_path.len();
    containers_hold_nothing(facts, assemblies, modules).then_some(held)
}

/// Whether the assemblies hold nothing at the written path under any of the enclosing
/// containers that have `lens` segments. F# reads nothing of theirs under one but the
/// block's own namespace.
fn containers_hold_nothing(
    facts: &OpenFacts<'_>,
    assemblies: &ExistenceSet,
    lens: RangeInclusive<usize>,
) -> bool {
    let written = facts.written;
    // Nothing at a container means nothing under it.
    lens.map(|k| &facts.container_path[..k])
        .take_while(|base| !assemblies.holds_nothing_at(base))
        .all(|base| {
            assemblies.holds_nothing_at(&[base, written].concat())
                && !assemblies.lends_a_short_name_under(base, &written[0])
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Certified, Interpretation, OpenFacts, certify};
    use crate::assembly_env::existence::{ExistenceInput, ExistenceSet};
    use borzoi_assembly::{
        ExistenceIndex, IlTypeRow, IlVisibility, PickleLayer, PickledEntityKind, PickledEntityRow,
    };
    use proptest::prelude::*;

    fn segs(path: &str) -> Vec<String> {
        if path.is_empty() {
            return Vec::new();
        }
        path.split('.').map(str::to_owned).collect()
    }

    /// One internal `TypeDef` row: `namespace`, then `enclosing`, then
    /// `name`, `[<AutoOpen>]` when `auto_open`. A nested row carries the
    /// nested flavour of internal, as metadata spells it.
    fn row(
        namespace: Vec<String>,
        enclosing: Vec<String>,
        name: &str,
        auto_open: bool,
    ) -> IlTypeRow {
        let visibility = if enclosing.is_empty() {
            IlVisibility::NotPublic
        } else {
            IlVisibility::NestedAssembly
        };
        IlTypeRow {
            namespace,
            enclosing,
            name: name.to_string(),
            visibility,
            auto_open,
            extension: false,
            unreadable_attribute: false,
        }
    }

    /// An internal F# module at `path`.
    fn module(path: &[String]) -> PickledEntityRow {
        let (name, namespace) = path.split_last().expect("a module has a name");
        PickledEntityRow {
            namespace: namespace.to_vec(),
            enclosing: Vec::new(),
            logical_name: name.clone(),
            compiled_name: name.clone(),
            kind: PickledEntityKind::Module,
            public: false,
            auto_open: false,
            extension: false,
            hidden_cases: Vec::new(),
            members: Vec::new(),
            arity: 0,
        }
    }

    /// The set that two assemblies make, one declaring `rows` and the other the F#
    /// modules at `modules`, with each of `auto_open_bases` an assembly-level
    /// `[<AutoOpen>]` path.
    fn existence(
        rows: Vec<IlTypeRow>,
        modules: &[Vec<String>],
        auto_open_bases: &[Vec<String>],
    ) -> ExistenceSet {
        let modules = modules.iter().map(|path| module(path)).collect();
        let mut set = ExistenceSet::default();
        for (il, pickle) in [
            (rows, PickleLayer::NotFSharp),
            (Vec::new(), PickleLayer::Read(modules)),
        ] {
            let index = ExistenceIndex {
                il,
                pickle,
                extensions: Vec::new(),
            };
            set.add(&ExistenceInput::Read(index), &[]);
        }
        for base in auto_open_bases {
            set.add_auto_open_base(base.clone());
        }
        set
    }

    /// A type `T` directly inside the namespace `path`: the assemblies hold
    /// a namespace at every prefix of `path`, and no entity there.
    fn namespace(path: &str) -> IlTypeRow {
        row(segs(path), Vec::new(), "T", false)
    }

    /// An entity at `path`, whose last segment is its name and the rest its
    /// namespace.
    fn entity(path: &str, auto_open: bool) -> IlTypeRow {
        let mut path = segs(path);
        let name = path.pop().expect("an entity has a name");
        row(path, Vec::new(), &name, auto_open)
    }

    #[test]
    fn only_a_written_path_read_at_itself_is_certified() {
        let set = ExistenceSet::default();
        let view = &set;
        let written = segs("A.B");
        let other = segs("N.A.B");
        let facts = |interpretations, walk_uncertain| OpenFacts {
            written: written.as_slice(),
            interpretations,
            walk_uncertain,
            rooted: false,
            head_is_alias: false,
            open_prefixes: Vec::new(),
            container_path: &[],
            namespace_depth: 0,
        };
        let namespace = Interpretation::Namespace { path: &written };
        let module = Interpretation::ProjectModule {
            path: &written,
            listable: true,
        };
        assert_eq!(
            certify(&facts(vec![namespace, module], false), view).namespace,
            Some(written.clone())
        );
        // The namespace query is asked about the written path whichever arm
        // certified it.
        assert_eq!(
            certify(&facts(vec![module], false), view).namespace,
            Some(written.clone())
        );
        for refused in [
            facts(vec![], false),
            facts(vec![namespace], true),
            facts(vec![Interpretation::Namespace { path: &other }], false),
            facts(
                vec![Interpretation::ProjectModule {
                    path: &other,
                    listable: true,
                }],
                false,
            ),
            facts(
                vec![Interpretation::ProjectModule {
                    path: &written,
                    listable: false,
                }],
                false,
            ),
            facts(
                vec![namespace, Interpretation::AssemblyModule { path: &written }],
                false,
            ),
        ] {
            assert_eq!(certify(&refused, view).namespace, None, "{refused:?}");
        }
    }

    /// How one worked example differs from the open `open A.B`, read as the
    /// namespace `A.B` and nothing else, at the top of a file with no
    /// earlier `open`.
    #[derive(Debug)]
    struct Case {
        written: &'static str,
        /// The project module the resolver also found, at `.0`, listable
        /// when `.1`.
        module: Option<(&'static str, bool)>,
        rooted: bool,
        head_is_alias: bool,
        open_prefixes: &'static [&'static str],
        container: &'static str,
        /// How many of the container's segments are modules, not namespaces.
        modules: usize,
        rows: Vec<IlTypeRow>,
        auto_open_bases: &'static [&'static str],
        unknowable: bool,
    }

    impl Default for Case {
        fn default() -> Self {
            Case {
                written: "A.B",
                module: None,
                rooted: false,
                head_is_alias: false,
                open_prefixes: &[],
                container: "",
                modules: 0,
                rows: Vec::new(),
                auto_open_bases: &[],
                unknowable: false,
            }
        }
    }

    impl Case {
        fn certify(&self) -> Option<Vec<String>> {
            let written = segs(self.written);
            let module_path = self.module.map(|(path, _)| segs(path));
            let mut interpretations = vec![Interpretation::Namespace { path: &written }];
            if let (Some(path), Some((_, listable))) = (&module_path, self.module) {
                interpretations.push(Interpretation::ProjectModule { path, listable });
            }
            let prefixes: Vec<Vec<String>> = self.open_prefixes.iter().map(|p| segs(p)).collect();
            let container = segs(self.container);
            let bases: Vec<Vec<String>> = self.auto_open_bases.iter().map(|p| segs(p)).collect();
            let mut set = existence(self.rows.clone(), &[], &bases);
            if self.unknowable {
                set.mark_unknowable();
            }
            let facts = OpenFacts {
                written: &written,
                interpretations,
                walk_uncertain: false,
                rooted: self.rooted,
                head_is_alias: self.head_is_alias,
                open_prefixes: prefixes.iter().map(Vec::as_slice).collect(),
                container_path: &container,
                namespace_depth: container.len() - self.modules,
            };
            certify(&facts, &set).namespace
        }
    }

    /// Each clause of the domain, as a worked example and its near miss:
    /// the assembly side's namespaces-only rule, a project module's path,
    /// and each other reading F# gives an unrooted path (an earlier
    /// `open`'s, an assembly-level auto-open's, each enclosing
    /// container's, and a short name an `[<AutoOpen>]` chain lends there),
    /// which a `global.`-rooted path does not have.
    #[test]
    fn each_clause_of_the_domain_decides_its_worked_example() {
        let certified = Some(segs("A.B"));
        let rows: Vec<(&str, Case, Option<Vec<String>>)> = vec![
            (
                "the plain namespace reading",
                Case::default(),
                certified.clone(),
            ),
            (
                "a listable project module at the written path",
                Case {
                    module: Some(("A.B", true)),
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "a listable project module at another path",
                Case {
                    module: Some(("N.A.B", true)),
                    ..Case::default()
                },
                None,
            ),
            (
                "an empty path, even rooted",
                Case {
                    written: "",
                    rooted: true,
                    ..Case::default()
                },
                None,
            ),
            (
                "the written path is a namespace in the assemblies too",
                Case {
                    rows: vec![namespace("A.B")],
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "an entity at the written path's head",
                Case {
                    rows: vec![entity("A", false)],
                    ..Case::default()
                },
                None,
            ),
            (
                "an entity at the written path itself",
                Case {
                    rows: vec![entity("A.B", false)],
                    ..Case::default()
                },
                None,
            ),
            (
                "an assembly whose declarations are unknown",
                Case {
                    unknowable: true,
                    rooted: true,
                    ..Case::default()
                },
                None,
            ),
            (
                "a head that is a module abbreviation",
                Case {
                    head_is_alias: true,
                    ..Case::default()
                },
                None,
            ),
            (
                "a rooted head that is a module abbreviation",
                Case {
                    head_is_alias: true,
                    rooted: true,
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "an earlier open lends N, which holds N.A.B",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![namespace("N.A.B")],
                    ..Case::default()
                },
                None,
            ),
            (
                "the same open, the path rooted",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![namespace("N.A.B")],
                    rooted: true,
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "an earlier open lends N, which holds N.N and N.B but not N.A.B",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![namespace("N.N"), entity("N.B", false)],
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "the second of two earlier opens holds the reading",
                Case {
                    open_prefixes: &["B", "N"],
                    rows: vec![namespace("N.A.B")],
                    ..Case::default()
                },
                None,
            ),
            (
                "an assembly-level auto-open N, which holds N.A.B",
                Case {
                    auto_open_bases: &["N"],
                    rows: vec![namespace("N.A.B")],
                    ..Case::default()
                },
                None,
            ),
            (
                "an assembly-level auto-open N, which holds only N.Z",
                Case {
                    auto_open_bases: &["N"],
                    rows: vec![namespace("N.Z")],
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "an auto-open module under an earlier open lends the head A",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![entity("N.X", true), row(segs("N"), segs("X"), "A", false)],
                    ..Case::default()
                },
                None,
            ),
            (
                "an auto-open module inside an auto-open module lends the head A",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![
                        entity("N.X", true),
                        row(segs("N"), segs("X"), "Y", true),
                        row(segs("N"), segs("X.Y"), "A", false),
                    ],
                    ..Case::default()
                },
                None,
            ),
            (
                "the same module lends only the last segment B",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![entity("N.X", true), row(segs("N"), segs("X"), "B", false)],
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "the module lending the head is not auto-open",
                Case {
                    open_prefixes: &["N"],
                    rows: vec![entity("N.X", false), row(segs("N"), segs("X"), "A", false)],
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "an auto-open module at the root lends the head A",
                Case {
                    rows: vec![entity("X", true), row(Vec::new(), segs("X"), "A", false)],
                    ..Case::default()
                },
                None,
            ),
            (
                "the same module, the path rooted",
                Case {
                    rows: vec![entity("X", true), row(Vec::new(), segs("X"), "A", false)],
                    rooted: true,
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "Microsoft holds Microsoft.A.B, the path rooted",
                Case {
                    rows: vec![namespace("Microsoft.A.B")],
                    rooted: true,
                    ..Case::default()
                },
                None,
            ),
            (
                "the enclosing namespace N holds N.A.B",
                Case {
                    container: "N",
                    rows: vec![namespace("N.A.B")],
                    ..Case::default()
                },
                None,
            ),
            (
                "the innermost of two enclosing containers holds N.M.A.B",
                Case {
                    container: "N.M",
                    rows: vec![namespace("N.M.A.B")],
                    ..Case::default()
                },
                None,
            ),
            (
                "the enclosing module N holds N.A.B",
                Case {
                    container: "N",
                    modules: 1,
                    rows: vec![entity("N", false), row(Vec::new(), segs("N.A"), "B", false)],
                    ..Case::default()
                },
                None,
            ),
            (
                "the assemblies hold nothing at the enclosing container",
                Case {
                    container: "N.M",
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "the enclosing namespace N holds only N.Z",
                Case {
                    container: "N",
                    rows: vec![namespace("N.Z")],
                    ..Case::default()
                },
                certified.clone(),
            ),
            (
                "an auto-open module in the enclosing namespace lends the head A",
                Case {
                    container: "N",
                    rows: vec![entity("N.X", true), row(segs("N"), segs("X"), "A", false)],
                    ..Case::default()
                },
                None,
            ),
        ];
        for (what, case, expected) in rows {
            assert_eq!(case.certify(), expected, "{what}: {case:?}");
        }
    }

    /// The domain as the module docs state it, and [`Certified::is_read_whole`] as
    /// its own doc has it, asking the set about every reading, with no early stop.
    fn reference(facts: &OpenFacts<'_>, set: &ExistenceSet) -> Certified {
        let written = facts.written;
        if written.is_empty() {
            return Certified {
                namespace: None,
                is_read_whole: true,
            };
        }
        let at = |base: &[String]| -> Vec<String> { base.iter().chain(written).cloned().collect() };
        let (own, modules) = facts.container_path.split_at(facts.namespace_depth);
        let containers =
            |lens: std::ops::RangeInclusive<usize>| lens.map(|k| &facts.container_path[..k]);
        let outer = containers(1..=own.len());
        let inner = containers(own.len() + 1..=own.len() + modules.len());
        // The bases F# reads the path from, and whether each may lend its head.
        let microsoft = segs("Microsoft");
        let bases: Vec<&[String]> = match facts.rooted {
            true => vec![&[], &microsoft],
            false => {
                let lent = facts.open_prefixes.iter().copied();
                let auto_opened = set.auto_open_bases().iter().map(Vec::as_slice);
                [&[], own]
                    .into_iter()
                    .chain(lent)
                    .chain(auto_opened)
                    .collect()
            }
        };
        let lends =
            |base: &[String]| !facts.rooted && set.lends_a_short_name_under(base, &written[0]);
        let holds = |base: &[String]| !set.holds_nothing_at(&at(base));
        let holds_or_lends = |base: &[String]| !facts.rooted && (holds(base) || lends(base));
        let held: BTreeSet<Vec<String>> =
            bases.iter().filter(|b| holds(b)).map(|b| at(b)).collect();
        let is_bounded = !facts.walk_uncertain
            && (facts.rooted || !facts.head_is_alias)
            && !bases.iter().any(|b| lends(b))
            && !inner.into_iter().any(holds_or_lends);
        let is_found = |path: &[String]| {
            let is_a_namespace = set.may_name_a_namespace(path);
            let is_a_module = set.may_name_a_module(path);
            let has = |of: Interpretation<'_>| facts.interpretations.contains(&of);
            !(is_a_namespace && is_a_module)
                && (!is_a_namespace || has(Interpretation::Namespace { path }))
                && (!is_a_module || has(Interpretation::AssemblyModule { path }))
        };
        let at_written = |i: &Interpretation<'_>| match *i {
            Interpretation::Namespace { path } => path == written,
            Interpretation::ProjectModule { path, listable } => path == written && listable,
            Interpretation::AssemblyModule { .. } => false,
        };
        let is_certified = is_bounded
            && held.iter().all(|path| path == written)
            && !outer.into_iter().any(holds_or_lends)
            && !facts.interpretations.is_empty()
            && facts.interpretations.iter().all(at_written)
            && set.names_namespaces_only(written);
        Certified {
            namespace: is_certified.then(|| written.to_vec()),
            is_read_whole: is_bounded && held.len() <= 1 && held.iter().all(|path| is_found(path)),
        }
    }

    /// Where an interpretation's path sits against the written path `w`.
    #[derive(Debug, Clone, Copy)]
    enum At {
        /// `w` itself.
        Written,
        /// `N` followed by `w`: a relative reading.
        Beside,
        /// `w` followed by `A`.
        Longer,
        /// `w` without its last segment.
        Shorter,
    }

    /// One interpretation, before its path is borrowed.
    #[derive(Debug, Clone, Copy)]
    enum Spec {
        Namespace { at: At },
        ProjectModule { at: At, listable: bool },
        AssemblyModule { at: At },
    }

    /// A path over `alphabet`, of a length in `len`.
    fn path(
        alphabet: &'static [&'static str],
        len: std::ops::RangeInclusive<usize>,
    ) -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec(prop::sample::select(alphabet).prop_map(str::to_string), len)
    }

    /// The written path's segments, which are also entity names in the
    /// assemblies: an entity at a split of the path, a namespace at a base
    /// followed by it, and a chain lending its head or its last segment are
    /// all common.
    const WRITTEN: &[&str] = &["A", "B"];
    /// The bases' segments (earlier opens, assembly-level auto-opens,
    /// enclosing containers, and the one a rooted path has).
    const BASES: &[&str] = &["N", "M", "Microsoft"];
    /// The assemblies' entity names: the written path's, and `X`, which no
    /// written path names.
    const NAMES: &[&str] = &["A", "B", "X"];

    fn at() -> impl Strategy<Value = At> {
        prop_oneof![
            12 => Just(At::Written),
            1 => Just(At::Beside),
            1 => Just(At::Longer),
            1 => Just(At::Shorter),
        ]
    }

    fn spec() -> impl Strategy<Value = Spec> {
        prop_oneof![
            3 => at().prop_map(|at| Spec::Namespace { at }),
            3 => (at(), prop::bool::weighted(0.85))
                .prop_map(|(at, listable)| Spec::ProjectModule { at, listable }),
            1 => at().prop_map(|at| Spec::AssemblyModule { at }),
        ]
    }

    /// The root or a base.
    fn under() -> impl Strategy<Value = Vec<String>> {
        prop_oneof![
            1 => Just(Vec::new()),
            4 => path(BASES, 1..=2),
        ]
    }

    /// Rows at the root or under a base: up to two namespace segments, then
    /// an entity (`[<AutoOpen>]` often) inside up to one enclosing entity; a
    /// module `X` directly there, `[<AutoOpen>]` often, holding one entity,
    /// which is the chain that lends a short name to whoever opens its
    /// container; or a module at the base itself.
    fn rows() -> impl Strategy<Value = Vec<IlTypeRow>> {
        let single = (
            under(),
            path(NAMES, 0..=2),
            path(NAMES, 0..=1),
            prop::sample::select(NAMES),
            prop::bool::weighted(0.4),
        )
            .prop_map(|(mut ns, inner, enclosing, name, auto_open)| {
                ns.extend(inner);
                vec![row(ns, enclosing, name, auto_open)]
            });
        let chain = (
            under(),
            prop::sample::select(NAMES),
            prop::bool::weighted(0.8),
        )
            .prop_map(|(ns, name, auto_open)| {
                vec![
                    row(ns.clone(), Vec::new(), "X", auto_open),
                    row(ns, vec!["X".to_string()], name, false),
                ]
            });
        // A module at a base (an enclosing module, or a module an `open`
        // names), holding up to one of the written path's segments and then
        // an entity: the reading under it may hold the written path though
        // no namespace is there.
        let module = (
            path(BASES, 1..=2),
            path(WRITTEN, 0..=1),
            prop::sample::select(NAMES),
        )
            .prop_map(|(mut ns, inner, name)| {
                let module = ns.pop().expect("a base has a segment");
                let enclosing: Vec<String> = std::iter::once(module.clone()).chain(inner).collect();
                vec![
                    row(ns.clone(), Vec::new(), &module, false),
                    row(ns, enclosing, name, false),
                ]
            });
        prop::collection::vec(prop_oneof![3 => single, 1 => chain, 1 => module], 0..5)
            .prop_map(|items| items.into_iter().flatten().collect())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]

        /// `certify` answers as the module docs' domain does, and
        /// `is_read_whole` is as its own doc has it, over generated
        /// assemblies (namespaces, types, modules and one-link `[<AutoOpen>]`
        /// chains at the root and under the bases, assembly-level
        /// auto-opens, an unknowable assembly) and generated facts (empty
        /// and one- and two-segment paths, interpretations at, beside, under
        /// and over the written path, every flag, earlier opens and
        /// enclosing containers). The reference asks the same existence set
        /// what each reading holds and lends, so this holds the
        /// certification's own logic; the set's answers are its module's
        /// tests' to hold.
        #[test]
        fn certify_answers_as_the_documented_domain(
            rows in rows(),
            library_modules in prop::collection::vec((under(), path(WRITTEN, 1..=2)), 0..=2),
            auto_open_bases in prop::collection::vec(path(BASES, 1..=2), 0..=2),
            unknowable in prop::bool::weighted(0.05),
            written in prop_oneof![1 => Just(Vec::new()), 8 => path(WRITTEN, 1..=2)],
            specs in prop::collection::vec(spec(), 0..=2),
            walk_uncertain in prop::bool::weighted(0.05),
            rooted in prop::bool::weighted(0.25),
            head_is_alias in prop::bool::weighted(0.1),
            open_prefixes in prop::collection::vec(path(BASES, 1..=2), 0..=2),
            container in path(BASES, 0..=2),
            modules in 0..=2_usize,
        ) {
            let library_modules: Vec<Vec<String>> = library_modules
                .into_iter()
                .map(|(base, path)| [base, path].concat())
                .collect();
            let mut set = existence(rows, &library_modules, &auto_open_bases);
            if unknowable {
                set.mark_unknowable();
            }
            let beside: Vec<String> = std::iter::once("N".to_string()).chain(written.clone()).collect();
            let longer: Vec<String> = written.iter().cloned().chain(["A".to_string()]).collect();
            let shorter = &written[..written.len().saturating_sub(1)];
            let at = |at: At| match at {
                At::Written => written.as_slice(),
                At::Beside => beside.as_slice(),
                At::Longer => longer.as_slice(),
                At::Shorter => shorter,
            };
            let facts = OpenFacts {
                written: &written,
                interpretations: specs
                    .iter()
                    .map(|spec| match *spec {
                        Spec::Namespace { at: a } => Interpretation::Namespace { path: at(a) },
                        Spec::ProjectModule { at: a, listable } => {
                            Interpretation::ProjectModule { path: at(a), listable }
                        }
                        Spec::AssemblyModule { at: a } => {
                            Interpretation::AssemblyModule { path: at(a) }
                        }
                    })
                    .collect(),
                walk_uncertain,
                rooted,
                head_is_alias,
                open_prefixes: open_prefixes.iter().map(Vec::as_slice).collect(),
                container_path: &container,
                namespace_depth: container.len().saturating_sub(modules),
            };
            prop_assert_eq!(certify(&facts, &set), reference(&facts, &set), "{:#?}\n{:#?}", facts, set);
        }
    }
}
