//! The **name contributors** a dotted path or type name is read under, as one
//! list.
//!
//! A contributor is a prefix a written path may be read below: a reading of an
//! `open` (explicit or implicit), the enclosing namespace, or the root. Each
//! says where it entered the name environment ([`Entered`]): at import time
//! (an implicit open, with the reference whose manifest named it, or the
//! root), as the block's enclosing namespace, or at an explicit `open`'s
//! source position.
//!
//! Every walk over [`OpenScope::imports`] reads this list, in one of two
//! ways:
//!
//! - **in order** ([`Resolver::contributors_in_order`]): the ladder the
//!   precedence walks commit by — explicit opens latest first, the implicit
//!   opens latest first, the enclosing namespace, then the root, and within
//!   one `open` its readings as [`OpenGroup`] orders them;
//! - **order-blind** ([`Resolver::every_contributor`]): a scan that asks
//!   whether *some* contributor (or every one) has a property, and so cannot
//!   depend on the order.
//!
//! The list is never materialised: it is a lazy walk over the open scope's
//! groups, so each contributor is asked by name through the env's existing
//! tries, and nothing is built once per enclosing module.

use crate::assembly_env::AssemblyId;

use super::model::ContributorKind;
#[cfg(doc)]
use super::open_scope::OpenScope;
use super::open_scope::PrefixRef;
use super::state::{OpenGroup, Resolver};

/// Where a contributor entered the name environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entered {
    /// An implicit open, entered when its reference was imported: a
    /// namespace-shaped `[<assembly: AutoOpen>]` (FSharp.Core's own
    /// included), or one of the namespaces FCS opens for FSharp.Core
    /// whatever its manifest says. `assembly` is the reference whose
    /// manifest named it, `None` for such a hardcoded namespace no manifest
    /// named.
    ImplicitOpen { assembly: Option<AssemblyId> },
    /// The root, which every reference fills at import time.
    Root,
    /// The block's enclosing namespace, opened before any of its
    /// declarations.
    EnclosingNamespace,
    /// An explicit `open`, at the source position of its path.
    Open { pos: u32 },
}

impl Entered {
    /// The census kind of a contributor that entered here.
    pub(super) fn kind(self) -> ContributorKind {
        match self {
            Entered::ImplicitOpen { .. } => ContributorKind::ImplicitOpen,
            Entered::Root => ContributorKind::Root,
            Entered::EnclosingNamespace => ContributorKind::EnclosingNamespace,
            Entered::Open { .. } => ContributorKind::ExplicitOpen,
        }
    }
}

/// One entry of the contributor list: a prefix and where it entered.
#[derive(Clone, Copy, Debug)]
pub(super) struct Contributor<'a> {
    pub(super) entered: Entered,
    pub(super) prefix: PrefixRef<'a>,
}

impl Contributor<'_> {
    /// [`Entered::kind`].
    pub(super) fn kind(&self) -> ContributorKind {
        self.entered.kind()
    }

    /// Whether this is a reading of an `open`, explicit or implicit.
    pub(super) fn is_open(&self) -> bool {
        matches!(
            self.entered,
            Entered::Open { .. } | Entered::ImplicitOpen { .. }
        )
    }
}

/// The contributor list in walk order, from the open scope's groups, the
/// enclosing namespace and the root: every explicit open latest first, the
/// enclosing namespace, the implicit opens latest first, then the root.
/// Within one `open`, its readings in group order. FCS enters the enclosing
/// namespace after every imported assembly and its implicit opens, and this
/// file's opens after that, so each is newer than the one below it.
///
/// `imports` holds the implicit opens' groups before every explicit one, as
/// [`OpenScope::imports`] does (it is seeded with the implicit opens, and
/// only an explicit `open` appends). An empty enclosing namespace is the
/// root itself and is not listed twice.
pub(super) fn in_order<'a>(
    imports: &'a [OpenGroup],
    enclosing: PrefixRef<'a>,
    root: PrefixRef<'a>,
) -> impl Iterator<Item = Contributor<'a>> + 'a {
    let first_explicit =
        imports.partition_point(|g| matches!(g.entered, Entered::ImplicitOpen { .. }));
    let (implicit, explicit) = imports.split_at(first_explicit);
    let readings = |groups: &'a [OpenGroup]| {
        groups.iter().rev().flat_map(|group| {
            group.readings.iter().map(|r| Contributor {
                entered: group.entered,
                prefix: r.as_ref(),
            })
        })
    };
    readings(explicit)
        .chain((!enclosing.path.is_empty()).then_some(Contributor {
            entered: Entered::EnclosingNamespace,
            prefix: enclosing,
        }))
        .chain(readings(implicit))
        .chain(std::iter::once(Contributor {
            entered: Entered::Root,
            prefix: root,
        }))
}

/// Every contributor, with no order to read: the view for a scan that asks
/// whether some contributor (or every one) has a property. It offers only
/// order-free questions, so a caller cannot come to depend on the order.
pub(super) struct EveryContributor<I>(I);

impl<'a, I: Iterator<Item = Contributor<'a>>> EveryContributor<I> {
    /// Only the contributors `keep` accepts.
    pub(super) fn only(
        self,
        mut keep: impl FnMut(&Contributor<'a>) -> bool,
    ) -> EveryContributor<impl Iterator<Item = Contributor<'a>>> {
        EveryContributor(self.0.filter(move |c| keep(c)))
    }

    /// Only the readings of `open`s, explicit or implicit.
    pub(super) fn opens(self) -> EveryContributor<impl Iterator<Item = Contributor<'a>>> {
        self.only(Contributor::is_open)
    }

    /// Only the readings of explicit `open`s.
    pub(super) fn explicit_opens(self) -> EveryContributor<impl Iterator<Item = Contributor<'a>>> {
        self.only(|c| c.kind() == ContributorKind::ExplicitOpen)
    }

    /// Whether some contributor's prefix satisfies `f`.
    pub(super) fn any(mut self, mut f: impl FnMut(PrefixRef<'a>) -> bool) -> bool {
        self.0.any(|c| f(c.prefix))
    }

    /// Whether every contributor's prefix satisfies `f`.
    pub(super) fn all(mut self, mut f: impl FnMut(PrefixRef<'a>) -> bool) -> bool {
        self.0.all(|c| f(c.prefix))
    }
}

impl Resolver<'_> {
    /// The contributor list in walk order ([`in_order`]).
    pub(super) fn contributors_in_order(&self) -> impl Iterator<Item = Contributor<'_>> {
        in_order(
            &self.scope.imports,
            self.enclosing_namespace_prefix(),
            PrefixRef {
                id: self.assemblies.names().root(),
                path: &[],
            },
        )
    }

    /// The contributor list, for a scan that does not read its order.
    pub(super) fn every_contributor(
        &self,
    ) -> EveryContributor<impl Iterator<Item = Contributor<'_>>> {
        EveryContributor(self.contributors_in_order())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{Entered, in_order};
    use crate::names::NameTable;
    use crate::resolve::model::ContributorKind;
    use crate::resolve::open_scope::{InternedPrefix, PrefixRef};
    use crate::resolve::state::OpenGroup;

    const SEGMENTS: [&str; 4] = ["A", "B", "N", "Sub"];

    fn path() -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec(
            (0..SEGMENTS.len()).prop_map(|i| SEGMENTS[i].to_string()),
            1..3,
        )
    }

    /// The ladder written out: every `open` group latest first, its
    /// readings in group order, each tagged implicit when its index is below
    /// the implicit count; the enclosing namespace, when it is not the root,
    /// just below the last explicit open; then the root.
    fn written_out_ladder(
        imports: &[OpenGroup],
        implicit_count: usize,
        enclosing: &[String],
    ) -> Vec<(ContributorKind, Vec<String>)> {
        let mut out = Vec::new();
        for i in (0..imports.len()).rev() {
            if i + 1 == implicit_count && !enclosing.is_empty() {
                out.push((ContributorKind::EnclosingNamespace, enclosing.to_vec()));
            }
            let tier = if i < implicit_count {
                ContributorKind::ImplicitOpen
            } else {
                ContributorKind::ExplicitOpen
            };
            for r in &imports[i].readings {
                out.push((tier, r.path.clone()));
            }
        }
        if implicit_count == 0 && !enclosing.is_empty() {
            out.push((ContributorKind::EnclosingNamespace, enclosing.to_vec()));
        }
        out.push((ContributorKind::Root, Vec::new()));
        out
    }

    proptest! {
        /// For any implicit opens, explicit opens and enclosing namespace,
        /// the list's kinds and prefixes are the written-out ladder.
        #[test]
        fn the_list_is_the_ladder(
            implicit in prop::collection::vec(path(), 0..4),
            explicit in prop::collection::vec(
                prop::collection::vec(path(), 1..3), 0..4),
            enclosing in prop::collection::vec(
                (0..SEGMENTS.len()).prop_map(|i| SEGMENTS[i].to_string()), 0..3),
        ) {
            let names = NameTable::default();
            let mut imports: Vec<OpenGroup> = implicit
                .iter()
                .map(|p| OpenGroup {
                    entered: Entered::ImplicitOpen { assembly: None },
                    readings: vec![InternedPrefix::new(&names, p.clone())],
                })
                .collect();
            for (i, readings) in explicit.iter().enumerate() {
                imports.push(OpenGroup {
                    entered: Entered::Open { pos: u32::try_from(i).unwrap() * 10 },
                    readings: readings
                        .iter()
                        .map(|p| InternedPrefix::new(&names, p.clone()))
                        .collect(),
                });
            }
            let enclosing_prefix = InternedPrefix::new(&names, enclosing.clone());
            let root = PrefixRef { id: names.root(), path: &[] };
            let got: Vec<(ContributorKind, Vec<String>)> =
                in_order(&imports, enclosing_prefix.as_ref(), root)
                    .map(|c| (c.kind(), c.prefix.path.to_vec()))
                    .collect();
            prop_assert_eq!(got, written_out_ladder(&imports, implicit.len(), &enclosing));
        }
    }

    /// `namespace N; open A; open B` reads B, A, the implicit opens latest
    /// first, N, then the root.
    #[test]
    fn namespace_with_two_opens() {
        let names = NameTable::default();
        let group = |entered, p: &[&str]| OpenGroup {
            entered,
            readings: vec![InternedPrefix::new(
                &names,
                p.iter().map(|s| (*s).to_string()).collect(),
            )],
        };
        let imports = vec![
            group(
                Entered::ImplicitOpen { assembly: None },
                &["Microsoft", "FSharp", "Core"],
            ),
            group(
                Entered::ImplicitOpen { assembly: None },
                &["Microsoft", "FSharp", "Collections"],
            ),
            group(Entered::Open { pos: 12 }, &["A"]),
            group(Entered::Open { pos: 19 }, &["B"]),
        ];
        let enclosing = InternedPrefix::new(&names, vec!["N".to_string()]);
        let root = PrefixRef {
            id: names.root(),
            path: &[],
        };
        let got: Vec<String> = in_order(&imports, enclosing.as_ref(), root)
            .map(|c| c.prefix.path.join("."))
            .collect();
        assert_eq!(
            got,
            [
                "B",
                "A",
                "N",
                "Microsoft.FSharp.Collections",
                "Microsoft.FSharp.Core",
                ""
            ]
        );
    }
}
