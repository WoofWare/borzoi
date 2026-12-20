//! The file-wide **unknowables** ([`Unknowables`]): the reasons the walk has
//! found, anywhere in the file so far, that some question about the whole
//! file has no enumerable answer.
//!
//! Each reason is raised where the walk meets the construct that makes it so,
//! and a raised reason stays raised for the rest of the file: there is
//! [`Unknowables::raise`] and no way to lower one. A reader asks
//! [`Unknowables::contains`], so a site that defers on a reason cannot read
//! a value that some later code reset.
//!
//! What a pass over the whole file decides before the walk starts is not an
//! unknowable the walk raises; it is a [`Prescan`](super::prescan::Prescan)
//! fact, which the walk borrows and cannot write.

/// One reason a file-wide question has no enumerable answer; see the
/// [module docs](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unknowable {
    /// Some explicit `open` in the file lies outside the certified domain the
    /// resolver enumerates (an assembly module, an `open type`, a relative
    /// reading, a module abbreviation, an opaque, vetoed or dropped-path
    /// open), so the extension gate declines every call. File-global like
    /// [`Output::open_extension_namespaces`](crate::resolve::output::Output::open_extension_namespaces):
    /// an `open` in a nested module counts for the whole file.
    UnenumeratedSurface,
    /// An earlier `namespace global` block of this file held an `open`. FCS
    /// carries what such an open brings into the blocks after it (probed: a
    /// later block's `Alpha.Color.Red` binds the opened module's `Alpha`
    /// over a same-file `namespace Alpha`), which the per-block open state
    /// does not model.
    GlobalBlockOpen,
}

impl Unknowable {
    /// Every reason, each once.
    #[cfg(test)]
    pub(super) const ALL: [Unknowable; 2] =
        [Unknowable::UnenumeratedSurface, Unknowable::GlobalBlockOpen];

    /// The reason's bit in an [`Unknowables`]. Distinct reasons have distinct
    /// discriminants (the compiler rejects a repeated one), so they have
    /// distinct bits.
    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// The set of reasons raised so far in the file; see the
/// [module docs](self).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Unknowables(u8);

impl Unknowables {
    /// Raise `reason` for the rest of the file.
    pub(super) fn raise(&mut self, reason: Unknowable) {
        self.0 |= reason.bit();
    }

    /// Whether `reason` has been raised.
    pub(super) fn contains(self, reason: Unknowable) -> bool {
        self.0 & reason.bit() != 0
    }
}

#[cfg(test)]
mod tests {
    use super::{Unknowable, Unknowables};
    use crate::assembly_env::from_views_tests::module_entity;
    use crate::{AssemblyEnv, ProjectItems, SyntaxRecovery, resolve_file};
    use borzoi_assembly::EntityKind;
    use borzoi_cst::parser::parse;
    use borzoi_cst::syntax::{AstNode, ImplFile};
    use proptest::prelude::*;

    /// What resolving `src` alone against `env` says: the reasons raised,
    /// the public [`opens_unenumerated`](crate::ResolvedFile::opens_unenumerated),
    /// and, when the recovery reading reports the text damaged, whether the
    /// damage spells `open`.
    fn raised(src: &str, env: &AssemblyEnv) -> (Vec<Unknowable>, bool, Option<bool>) {
        let parsed = parse(src);
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("an impl file");
        let rf = resolve_file(&file, &ProjectItems::default(), env, &recovery);
        let reasons = Unknowable::ALL
            .into_iter()
            .filter(|&r| rf.unknowables.contains(r))
            .collect();
        let damage = rf.surface.damage.as_ref().map(|d| d.opens);
        (reasons, rf.opens_unenumerated(), damage)
    }

    /// Which env a row resolves against.
    #[derive(Clone, Copy, Debug)]
    enum Env {
        /// No referenced assembly: every assembly `open` is unenumerable.
        Empty,
        /// One synthetic assembly declaring the class `Lib.T`, so `open Lib`
        /// is an enumerable namespace and `open type Lib.T` names an
        /// assembly type.
        Lib,
    }

    impl Env {
        fn build(self) -> AssemblyEnv {
            match self {
                Env::Empty => AssemblyEnv::default(),
                Env::Lib => AssemblyEnv::from_entities(vec![borzoi_assembly::Entity {
                    kind: EntityKind::Class,
                    ..module_entity("Lib", &["Lib"], "T")
                }]),
            }
        }
    }

    const U: Unknowable = Unknowable::UnenumeratedSurface;
    const G: Unknowable = Unknowable::GlobalBlockOpen;

    /// Each construct raises its own reason and no other: a raise site
    /// that names the wrong reason, or raises on the wrong side of one of
    /// its guards, moves a row. Each guard is met from both sides:
    ///
    /// - `GlobalBlockOpen`: a `namespace global` block with an `open` of each
    ///   form (an enumerable one, an unenumerable one, an `open type`), one
    ///   without, one whose only `open` is in a module nested in it, and a
    ///   non-global block with an enumerable `open`;
    /// - `open type`: of a type the env declares, and of a path nothing
    ///   declares;
    /// - a plain `open`: an empty path (`open global`), a certified
    ///   assembly namespace and project module, and the uncertified kinds
    ///   (a relative reading, an unknown path, a project module whose values
    ///   cannot be listed).
    ///
    /// The public accessor is pinned per row, apart from the set it reads:
    /// a row whose text the parser recovered from answers `true` with no
    /// reason raised when the damage spells `open`, and `false` when it does
    /// not, and a row with both a raised reason and a damaged `open` answers
    /// `true`.
    #[test]
    fn each_construct_raises_exactly_its_reason() {
        let rows: &[(Env, &str, &[Unknowable], bool)] = &[
            (Env::Empty, "module M\nlet x = 1\n", &[], false),
            (
                Env::Empty,
                "module M\nmodule N =\n    let y = 1\nopen M.N\nlet x = 1\n",
                &[],
                false,
            ),
            // A relative `open` is outside the certified domain.
            (
                Env::Empty,
                "module M\nmodule N =\n    let y = 1\nopen N\nlet x = 1\n",
                &[U],
                true,
            ),
            // A module declaring an active pattern has values the walk does
            // not list, so its `open` is not certified.
            (
                Env::Empty,
                "module M\nmodule N =\n    let (|P|_|) x = Some x\nopen M.N\nlet x = 1\n",
                &[U],
                true,
            ),
            (
                Env::Empty,
                "module M\nopen Nowhere\nlet x = 1\n",
                &[U],
                true,
            ),
            (Env::Lib, "module M\nopen Lib\nlet x = 1\n", &[], false),
            // An anonymous module's container path is empty too, but it is
            // no `namespace global` block.
            (
                Env::Lib,
                "let before = 0\nopen Lib\nlet x = 1\n",
                &[],
                false,
            ),
            // `open global` names the root, which is always in scope.
            (Env::Empty, "module M\nopen global\nlet x = 1\n", &[], false),
            // An `open type` is unenumerated whether or not its target
            // resolves.
            (
                Env::Empty,
                "module M\nopen type Nowhere.T\nlet x = 1\n",
                &[U],
                true,
            ),
            (
                Env::Lib,
                "module M\nopen type Lib.T\nlet x = 1\n",
                &[U],
                true,
            ),
            (
                Env::Empty,
                "namespace global\nopen System\ntype U = int\nnamespace A\ntype V = int\n",
                // In an empty env the `open` is unenumerable too.
                &[U, G],
                true,
            ),
            (
                Env::Lib,
                "namespace global\nopen Lib\ntype U = int\nnamespace A\ntype V = int\n",
                &[G],
                false,
            ),
            (
                Env::Lib,
                "namespace global\nopen type Lib.T\ntype U = int\nnamespace A\ntype V = int\n",
                &[U, G],
                true,
            ),
            // An `open` scoped to a nested module is not the block's own.
            (
                Env::Empty,
                "namespace global\nmodule N =\n    open Nowhere\n    let y = 1\nnamespace A\ntype V = int\n",
                &[U],
                true,
            ),
            (Env::Empty, "namespace global\ntype U = int\n", &[], false),
            (
                Env::Empty,
                "namespace global\ntype U = int\nnamespace A\ntype V = int\n",
                &[],
                false,
            ),
            (
                Env::Lib,
                "namespace A\nopen Lib\ntype U = int\nnamespace global\ntype V = int\n",
                &[],
                false,
            ),
            // The parser recovered from a damaged `open`: no reason is
            // raised, and the accessor still answers that FCS may read one.
            (Env::Empty, "module M\nopen\nlet x = 1\n", &[], true),
            (
                Env::Empty,
                "module M\nopen Nowhere\nopen\nlet x = 1\n",
                &[U],
                true,
            ),
            // Damage that spells no `open` leaves the accessor alone.
            (Env::Empty, "module M\nlet x = (\nlet y = 1\n", &[], false),
            // A raised reason answers `true` whatever the damage spells.
            (
                Env::Empty,
                "module M\nopen Nowhere\nlet a = 1\nlet b = 2\nlet broken = (1 +\n",
                &[U],
                true,
            ),
        ];
        // The rows whose text the recovery reading reports damaged, and
        // whether the damage spells `open`; every other row is clean.
        let damaged: &[(&str, bool)] = &[
            ("module M\nopen\nlet x = 1\n", true),
            ("module M\nopen Nowhere\nopen\nlet x = 1\n", true),
            ("module M\nlet x = (\nlet y = 1\n", false),
            (
                "module M\nopen Nowhere\nlet a = 1\nlet b = 2\nlet broken = (1 +\n",
                false,
            ),
        ];
        for &(env, src, reasons, accessor) in rows {
            let damage = damaged
                .iter()
                .find(|(d, _)| *d == src)
                .map(|&(_, opens)| opens);
            assert_eq!(
                raised(src, &env.build()),
                (reasons.to_vec(), accessor, damage),
                "{src:?} in {env:?}"
            );
        }
    }

    fn reason() -> impl Strategy<Value = Unknowable> {
        proptest::sample::select(Unknowable::ALL.to_vec())
    }

    proptest! {
        /// The set holds exactly the reasons raised into it, before the first
        /// raise and after every one: raising one reason raises no other, and
        /// lowers none.
        #[test]
        fn the_set_holds_exactly_the_reasons_raised(
            raised in prop::collection::vec(reason(), 0..12),
        ) {
            let mut set = Unknowables::default();
            for probe in Unknowable::ALL {
                prop_assert!(!set.contains(probe), "{:?} before any raise", probe);
            }
            for (i, &r) in raised.iter().enumerate() {
                set.raise(r);
                for probe in Unknowable::ALL {
                    prop_assert_eq!(
                        set.contains(probe),
                        raised[..=i].contains(&probe),
                        "after raising {:?}, {:?}",
                        &raised[..=i],
                        probe
                    );
                }
            }
        }
    }
}
