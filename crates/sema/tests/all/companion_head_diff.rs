//! Differential sweep: **which same-named entity a dotted head names**, against
//! FCS.
//!
//! A `(namespace, simple name)` in a referenced assembly can hold several
//! entities at once — a type and its companion module, and types at several
//! generic arities — so a path's head names a *candidate set*, and F# picks from
//! it by asking which candidate carries the **tail**. Our reading picked one
//! candidate up front (the first-wins arity-0 slot) and asked only it, which is
//! why `TypeInfo.NominallyEqual` and `MethodBody.Il` on `WoofWare.PawPrint`'s
//! main library bound `System.Reflection.*`: the companion module answered "no
//! such member", the reading became partial, and the higher-priority
//! `open System.Reflection`'s equally-partial reading won by tier.
//!
//! [`crate::common::companion_corpus`] plants one name per cell — holder shape ×
//! type arity × whether a pair's module suffix is written or implied × where
//! the tail lives × what the type contributes it as ×
//! expression/pattern/**terminal**, or a pair below the head (under the
//! namespace or under a module, in expression or type position) × with and
//! without an outranking decoy × whether a static extension or an inherited
//! overload also supplies the leaf — so a cell varies exactly one thing and the
//! fixture cannot drift from the matrix. The terminal position (a head with no
//! tail at all) is the shape where every candidate trivially "supplies" the
//! path and the choice falls entirely to the candidate order.
//!
//! Two sites of every cell are graded, both **certain-implies-exact**: the
//! **head** segment, the candidate-set choice (where the PawPrint divergences
//! were reported), and the **leaf** the chosen candidate supplied — the
//! member or case a value or pattern path names, or the nested type a type
//! path names.
//!
//! What we commit at a site and what FCS reports there are each read into a
//! [`Target`], and they agree only when every field of it does. None of its
//! evidence is optional: a type and its companion module share one full
//! name, so a target carries the symbol's **kind** (`module`, `type`,
//! `member`, `unioncase`) and, for an entity, its **generic arity**, and for a
//! member or case the **entity it is declared in** (its compiled name and
//! arity, from the oracle's structural `declaring_path` and from the entity
//! our member or case belongs to), since a type's `Tail` and its companion
//! module's render alike. A field either side cannot fill agrees with
//! nothing. FCS reports a constructor over the whole of a path that calls a
//! class; the oracle's `is_constructor` says which uses are one, and only
//! those are read as the class they construct. A use FCS reports that cannot
//! be read into a target fails the sweep, and is not dropped.
//!
//! Our side is every record we hold that touches the path, and each site is
//! read at one range: the head at its segment, a value's or a case's leaf over
//! the whole path, a type's at the last segment. Anywhere else a record must
//! be a deferral, or the enclosing module the probe names; and a leaf we commit
//! must be the only record that says what the leaf is, with a record at the
//! head too, so that no answer about the path goes ungraded.
//!
//! Every cell is pinned in `tests/manifests/companion_head_diff.txt`: its key,
//! its verdict (`agree`, `gap`, `wrong`, `silent`, `ill-typed`) and both
//! answers, so a cell that disappears, or an answer of either side that
//! changes under any verdict, moves a line. FCS must answer wherever the path
//! type-checks ([`Plant::path_type_checks`]), apart from a terminal head
//! (a terminal path ends there, and has no leaf site); a
//! cell whose probe does not type-check makes no claim FCS's silence
//! contradicts. On top of the manifest, [`KNOWN_GAPS`] and
//! [`KNOWN_WRONG_TARGETS`] give each cell that is not `agree`, `silent` or
//! `ill-typed` its reason: a deferral where FCS resolves (sound — it claims
//! nothing — so coverage), and a wrong symbol (unsound, and every row names
//! the defect it is a symptom of). Both are two-sided, so a fix lands with
//! its row removed and a regression cannot be absorbed.
//!
//! [`the_oracle_names_a_declaring_entity_structurally`] pins the oracle's
//! declaring fields here, where a real oracle is already running, since
//! the comparison depends on them.

use std::collections::{BTreeMap, BTreeSet};

use crate::common::companion_corpus::{self, Plant, Position};
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    NormalisedUse, ensure_companion_corpus_built, fixture_file, invoke_fcs_dump_with_refs,
    parse_fcs_uses,
};
use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, ProjectItems, Resolution, SyntaxRecovery, resolve_file};

/// Which span of the probe a case is about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Site {
    /// The head segment — the candidate-set choice.
    Head,
    /// The leaf the chosen candidate supplied: the whole path for a value,
    /// the last segment for a type name.
    Leaf,
}

impl Site {
    const ALL: [Site; 2] = [Site::Head, Site::Leaf];

    fn label(self) -> &'static str {
        match self {
            Site::Head => "head",
            Site::Leaf => "leaf",
        }
    }
}

/// A **pattern** head is a lookup in F#'s constructor namespace, and
/// `assembly_case_pattern_records` declines outright at a prefix holding
/// anything of the name that is not a union declaring the case — the decoy class
/// here. F# instead keeps searching outward (a class can never supply a case), so
/// these are the conservative decline that walk documents, not a new error.
const PATTERN_DECOY: &str = "the case-pattern walk declines at a prefix holding a same-named non-union type instead of \
     reading past it";

/// A **qualified** head (`Companion.Enclosing.C.Tail`) where the type and its
/// companion module both hold the leaf. Through a written namespace FCS searches
/// the type first and binds its member; the walk binds a module over its
/// companion type only at an unqualified head, where FCS searches modules first,
/// and defers here rather than choose between two owners.
const QUALIFIED_BOTH: &str = "a written namespace qualifier makes FCS search the type before the module, and the walk \
     defers between the two owners rather than pick the type";

/// A **qualified** head where the module holds the leaf, or an extension on
/// the type does. Through a written namespace FCS searches the type first, its
/// extension members included. The walk doesn't see which extensions are in
/// scope or what they extend, so where any assembly has one of the leaf's name
/// it declines (#2475).
const QUALIFIED_MAY_EXTEND: &str = "a written namespace qualifier makes FCS search the type before the module, and an extension \
     of the leaf's name may be on the type";

/// A segment that could be the module, which lacks the leaf. FCS binds the
/// type, which has it in a way the walk doesn't read, so the walk names
/// neither (#2475).
const MODULE_LACKS_LEAF: &str = "the module lacks the leaf, so the segment isn't the module, and the walk doesn't see that \
     the type has it";

/// Below the head — under a module, or in type position — a segment naming a
/// non-generic type (a record, a union or a class) and its companion module. The
/// descent takes the type without asking which of the two supplies the rest
/// of the path, and FCS, searching types first, binds the module when the
/// type does not supply it (#1336). In type position FCS reports the module
/// at the head even where neither holds the leaf and the path is rejected.
const MODULE_BELOW_HEAD: &str = "below the head the descent takes the companion type without asking whether it supplies \
     the rest; FCS binds the module (#1336)";

/// Under a module, a segment naming a generic type and its companion module.
/// The descent looks the segment up at arity 0, which finds only the module,
/// and FCS binds the type, which supplies the rest: the head names the module
/// and, where both hold the leaf, the leaf is the module's member, which the
/// leaf comparison tells from the type's by the entity it is declared in.
/// The mirror of #1336 (the type taken for the module), filed under it as the
/// same question: which of a pair below the head the segment names.
const GENERIC_BELOW_HEAD: &str = "below the head the descent looks the segment up at arity 0 and finds the companion \
     module, never the generic type FCS binds (the mirror of #1336)";

/// The leaf below a segment [`MODULE_BELOW_HEAD`] committed to the type: the
/// type lacks it, so the path declines where FCS binds the module's leaf.
const MODULE_LEAF_BELOW_TYPE: &str = "the segment above committed the companion type, which lacks the leaf the module holds \
     (#1336)";

/// The leaf below a segment [`GENERIC_BELOW_HEAD`] committed to the module:
/// the module lacks it, so the path declines where FCS binds the type's.
const TYPE_LEAF_BELOW_MODULE: &str = "the segment above committed the companion module, which lacks the leaf the generic type \
     holds (#1336)";

/// Under a module, a segment naming a generic type with no module beside it:
/// the descent's arity-0 lookup finds nothing, and the path declines.
const GENERIC_ALONE_BELOW_HEAD: &str =
    "below the head the descent looks the segment up at arity 0, which never finds a generic type";

/// A [`companion_corpus::Hazard::Extension`] cell's leaf where the type's own members lack it
/// or the walk declines the pair: the walk reads no static extension member,
/// so a leaf only an extension supplies is not found.
const EXTENSION_UNREAD: &str =
    "the walk reads no static extension member, so a leaf an extension supplies declines";

/// A [`companion_corpus::Hazard::Inherited`] cell where only the base, or the base beside the
/// type's own overload, supplies the leaf, and the walk declines.
const INHERITED_UNREAD: &str =
    "a static method inherited from a base class is not taken as the leaf, and the walk declines";

/// A hazard cell's leaf below a segment that took the companion module where
/// FCS binds the type ([`GENERIC_BELOW_HEAD`], under a module): the
/// walk commits the module's `Tail`, and FCS the overload its resolution picks
/// among the type's own, inherited and extension members.
const MODULE_TAIL_FOR_TYPE: &str = "the segment above took the companion module where FCS binds the type, so the walk commits \
          the module's function where FCS picks among the type's overloads";

/// A hazard cell's leaf below a segment [`GENERIC_BELOW_HEAD`] committed to
/// the module, where neither half of the pair holds the leaf and only the
/// type's base class or an extension of it supplies it: the module lacks it,
/// so the path declines where FCS binds the base's or the extension's.
const HAZARD_LEAF_BELOW_MODULE: &str = "the segment above committed the companion module, which lacks the leaf the type's base \
     class or an extension of it supplies (#1336)";

/// A [`companion_corpus::Hazard::Extension`] cell's leaf: the type declares `Tail (arg : int)`,
/// an extension in scope `Tail (arg : string)`, and the probe passes a
/// string. FCS's overload resolution takes the extension; the walk commits
/// the type's own member without reading the extensions in scope.
const EXTENSION_OVERLOAD: &str = "a static member path commits the type's own member without the static extensions in scope, \
     one of which FCS's overload resolution selects";

/// A [`companion_corpus::Hazard::Inherited`] cell's leaf where the type's
/// own static `Tail (int)` is not the whole overload set: its base declares a
/// method of the name, which FCS's overload resolution may pick, so the walk
/// declines (#2114).
const BASE_OVERLOAD: &str = "the type's own static is not the whole overload set (a base class's method of the name may \
     be picked), so the walk declines (#2114)";

/// A cell whose decoy is a type of the head's name in a namespace opened later.
/// It has no `Tail`, so FCS goes on to the older type. But the library has
/// extension members named `Tail`, and we don't see which types those are of
/// (#2498).
const NEWER_TYPE_MAY_EXTEND: &str =
    "a newer type of the head's name lacks the leaf, but may have it by an extension";

/// The cells where FCS resolves and we decline to name a target, each with the
/// modelling reason. Keyed `"<plant>/<site>"`.
///
/// A deferral is always sound — it claims nothing — so these are coverage
/// losses, not wrong answers. The ratchet is two-sided so that fixing one fails
/// this test until its row goes.
const KNOWN_GAPS: &[(&str, &str)] = &[
    ("CT1TFMX/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TFMX/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TRMX/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TRMX/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TSMX/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TSMX/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TUMX/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TUMX/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CB0MCMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MCYX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MCZX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MFMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MRMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MSMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MSYX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MSZX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0MUMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMCMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMCYX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMCZX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMFMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMRMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMSMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMSYX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMSZX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0iMUMX/leaf", MODULE_LEAF_BELOW_TYPE),
    ("CB0BFPD/head", PATTERN_DECOY),
    ("CB0BFPD/leaf", PATTERN_DECOY),
    ("CB0BUPD/head", PATTERN_DECOY),
    ("CB0BUPD/leaf", PATTERN_DECOY),
    ("CB0TFPD/head", PATTERN_DECOY),
    ("CB0TFPD/leaf", PATTERN_DECOY),
    ("CB0TUPD/head", PATTERN_DECOY),
    ("CB0TUPD/leaf", PATTERN_DECOY),
    ("CB0iBFPD/head", PATTERN_DECOY),
    ("CB0iBFPD/leaf", PATTERN_DECOY),
    ("CB0iBUPD/head", PATTERN_DECOY),
    ("CB0iBUPD/leaf", PATTERN_DECOY),
    ("CB0iTFPD/head", PATTERN_DECOY),
    ("CB0iTFPD/leaf", PATTERN_DECOY),
    ("CB0iTUPD/head", PATTERN_DECOY),
    ("CB0iTUPD/leaf", PATTERN_DECOY),
    ("CB1BFPD/head", PATTERN_DECOY),
    ("CB1BFPD/leaf", PATTERN_DECOY),
    ("CB1BUPD/head", PATTERN_DECOY),
    ("CB1BUPD/leaf", PATTERN_DECOY),
    ("CB1TFPD/head", PATTERN_DECOY),
    ("CB1TFPD/leaf", PATTERN_DECOY),
    ("CB1TUPD/head", PATTERN_DECOY),
    ("CB1TUPD/leaf", PATTERN_DECOY),
    ("CB1eBFPD/head", PATTERN_DECOY),
    ("CB1eBFPD/leaf", PATTERN_DECOY),
    ("CB1eBUPD/head", PATTERN_DECOY),
    ("CB1eBUPD/leaf", PATTERN_DECOY),
    ("CB1eTFPD/head", PATTERN_DECOY),
    ("CB1eTFPD/leaf", PATTERN_DECOY),
    ("CB1eTUPD/head", PATTERN_DECOY),
    ("CB1eTUPD/leaf", PATTERN_DECOY),
    ("CT0TFPD/head", PATTERN_DECOY),
    ("CT0TFPD/leaf", PATTERN_DECOY),
    ("CT0TUPD/head", PATTERN_DECOY),
    ("CT0TUPD/leaf", PATTERN_DECOY),
    ("CT1TFPD/head", PATTERN_DECOY),
    ("CT1TFPD/leaf", PATTERN_DECOY),
    ("CT1TUPD/head", PATTERN_DECOY),
    ("CT1TUPD/leaf", PATTERN_DECOY),
    ("CB0BFQD/head", QUALIFIED_BOTH),
    ("CB0BFQD/leaf", QUALIFIED_BOTH),
    ("CB0BFQX/head", QUALIFIED_BOTH),
    ("CB0BFQX/leaf", QUALIFIED_BOTH),
    ("CB0BRQD/head", QUALIFIED_BOTH),
    ("CB0BRQD/leaf", QUALIFIED_BOTH),
    ("CB0BRQX/head", QUALIFIED_BOTH),
    ("CB0BRQX/leaf", QUALIFIED_BOTH),
    ("CB0BSQD/head", QUALIFIED_BOTH),
    ("CB0BSQD/leaf", QUALIFIED_BOTH),
    ("CB0BSQX/head", QUALIFIED_BOTH),
    ("CB0BSQX/leaf", QUALIFIED_BOTH),
    ("CB0BUQD/head", QUALIFIED_BOTH),
    ("CB0BUQD/leaf", QUALIFIED_BOTH),
    ("CB0BUQX/head", QUALIFIED_BOTH),
    ("CB0BUQX/leaf", QUALIFIED_BOTH),
    ("CB0iBFQD/head", QUALIFIED_BOTH),
    ("CB0iBFQD/leaf", QUALIFIED_BOTH),
    ("CB0iBFQX/head", QUALIFIED_BOTH),
    ("CB0iBFQX/leaf", QUALIFIED_BOTH),
    ("CB0iBRQD/head", QUALIFIED_BOTH),
    ("CB0iBRQD/leaf", QUALIFIED_BOTH),
    ("CB0iBRQX/head", QUALIFIED_BOTH),
    ("CB0iBRQX/leaf", QUALIFIED_BOTH),
    ("CB0iBSQD/head", QUALIFIED_BOTH),
    ("CB0iBSQD/leaf", QUALIFIED_BOTH),
    ("CB0iBSQX/head", QUALIFIED_BOTH),
    ("CB0iBSQX/leaf", QUALIFIED_BOTH),
    ("CB0iBUQD/head", QUALIFIED_BOTH),
    ("CB0iBUQD/leaf", QUALIFIED_BOTH),
    ("CB0iBUQX/head", QUALIFIED_BOTH),
    ("CB0iBUQX/leaf", QUALIFIED_BOTH),
    ("CB1BFQD/head", QUALIFIED_BOTH),
    ("CB1BFQD/leaf", QUALIFIED_BOTH),
    ("CB1BFQX/head", QUALIFIED_BOTH),
    ("CB1BFQX/leaf", QUALIFIED_BOTH),
    ("CB1BRQD/head", QUALIFIED_BOTH),
    ("CB1BRQD/leaf", QUALIFIED_BOTH),
    ("CB1BRQX/head", QUALIFIED_BOTH),
    ("CB1BRQX/leaf", QUALIFIED_BOTH),
    ("CB1BSQD/head", QUALIFIED_BOTH),
    ("CB1BSQD/leaf", QUALIFIED_BOTH),
    ("CB1BSQX/head", QUALIFIED_BOTH),
    ("CB1BSQX/leaf", QUALIFIED_BOTH),
    ("CB1BUQD/head", QUALIFIED_BOTH),
    ("CB1BUQD/leaf", QUALIFIED_BOTH),
    ("CB1BUQX/head", QUALIFIED_BOTH),
    ("CB1BUQX/leaf", QUALIFIED_BOTH),
    ("CB1eBFQD/head", QUALIFIED_BOTH),
    ("CB1eBFQD/leaf", QUALIFIED_BOTH),
    ("CB1eBFQX/head", QUALIFIED_BOTH),
    ("CB1eBFQX/leaf", QUALIFIED_BOTH),
    ("CB1eBRQD/head", QUALIFIED_BOTH),
    ("CB1eBRQD/leaf", QUALIFIED_BOTH),
    ("CB1eBRQX/head", QUALIFIED_BOTH),
    ("CB1eBRQX/leaf", QUALIFIED_BOTH),
    ("CB1eBSQD/head", QUALIFIED_BOTH),
    ("CB1eBSQD/leaf", QUALIFIED_BOTH),
    ("CB1eBSQX/head", QUALIFIED_BOTH),
    ("CB1eBSQX/leaf", QUALIFIED_BOTH),
    ("CB1eBUQD/head", QUALIFIED_BOTH),
    ("CB1eBUQD/leaf", QUALIFIED_BOTH),
    ("CB1eBUQX/head", QUALIFIED_BOTH),
    ("CB1eBUQX/leaf", QUALIFIED_BOTH),
    ("CB1TFMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1TRMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1TSMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1TUMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTFMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTRMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTSMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTUMX/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB0MCMX_x/leaf", EXTENSION_UNREAD),
    ("CB0MSMX_x/leaf", EXTENSION_UNREAD),
    ("CB0NCEX_x/leaf", EXTENSION_UNREAD),
    ("CB0NCMX_x/leaf", EXTENSION_UNREAD),
    ("CB0NCQX_x/leaf", EXTENSION_UNREAD),
    ("CB0NSEX_x/leaf", EXTENSION_UNREAD),
    ("CB0NSMX_x/leaf", EXTENSION_UNREAD),
    ("CB0NSQX_x/leaf", EXTENSION_UNREAD),
    ("CB0iMCMX_x/leaf", EXTENSION_UNREAD),
    ("CB0iMSMX_x/leaf", EXTENSION_UNREAD),
    ("CB0iNCEX_x/leaf", EXTENSION_UNREAD),
    ("CB0iNCMX_x/leaf", EXTENSION_UNREAD),
    ("CB0iNCQX_x/leaf", EXTENSION_UNREAD),
    ("CB0iNSEX_x/leaf", EXTENSION_UNREAD),
    ("CB0iNSMX_x/leaf", EXTENSION_UNREAD),
    ("CB0iNSQX_x/leaf", EXTENSION_UNREAD),
    ("CB1NCEX_x/leaf", EXTENSION_UNREAD),
    ("CB1NCQX_x/leaf", EXTENSION_UNREAD),
    ("CB1NSEX_x/leaf", EXTENSION_UNREAD),
    ("CB1NSQX_x/leaf", EXTENSION_UNREAD),
    ("CB1eNCEX_x/leaf", EXTENSION_UNREAD),
    ("CB1eNCQX_x/leaf", EXTENSION_UNREAD),
    ("CB1eNSEX_x/leaf", EXTENSION_UNREAD),
    ("CB1eNSQX_x/leaf", EXTENSION_UNREAD),
    ("CT0NCEX_x/leaf", EXTENSION_UNREAD),
    ("CT0NCMX_x/leaf", EXTENSION_UNREAD),
    ("CT0NCQX_x/leaf", EXTENSION_UNREAD),
    ("CT0NSEX_x/leaf", EXTENSION_UNREAD),
    ("CT0NSMX_x/leaf", EXTENSION_UNREAD),
    ("CT0NSQX_x/leaf", EXTENSION_UNREAD),
    ("CT1NCEX_x/leaf", EXTENSION_UNREAD),
    ("CT1NCQX_x/leaf", EXTENSION_UNREAD),
    ("CT1NSEX_x/leaf", EXTENSION_UNREAD),
    ("CT1NSQX_x/leaf", EXTENSION_UNREAD),
    ("CT1NCMX_h/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NCMX_h/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NCMX_x/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NCMX_x/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NSMX_h/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NSMX_h/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NSMX_x/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1NSMX_x/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TSMX_h/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TSMX_h/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TSMX_x/head", GENERIC_ALONE_BELOW_HEAD),
    ("CT1TSMX_x/leaf", GENERIC_ALONE_BELOW_HEAD),
    ("CB0MCMX_h/leaf", INHERITED_UNREAD),
    ("CB0MCQX_h/head", INHERITED_UNREAD),
    ("CB0MCQX_h/leaf", INHERITED_UNREAD),
    ("CB0MSMX_h/leaf", INHERITED_UNREAD),
    ("CB0MSQX_h/head", INHERITED_UNREAD),
    ("CB0MSQX_h/leaf", INHERITED_UNREAD),
    ("CB0NCEX_h/leaf", INHERITED_UNREAD),
    ("CB0NCMX_h/leaf", INHERITED_UNREAD),
    ("CB0NCQX_h/leaf", INHERITED_UNREAD),
    ("CB0NSEX_h/leaf", INHERITED_UNREAD),
    ("CB0NSMX_h/leaf", INHERITED_UNREAD),
    ("CB0NSQX_h/leaf", INHERITED_UNREAD),
    ("CB0iMCMX_h/leaf", INHERITED_UNREAD),
    ("CB0iMCQX_h/head", INHERITED_UNREAD),
    ("CB0iMCQX_h/leaf", INHERITED_UNREAD),
    ("CB0iMSMX_h/leaf", INHERITED_UNREAD),
    ("CB0iMSQX_h/head", INHERITED_UNREAD),
    ("CB0iMSQX_h/leaf", INHERITED_UNREAD),
    ("CB0iNCEX_h/leaf", INHERITED_UNREAD),
    ("CB0iNCMX_h/leaf", INHERITED_UNREAD),
    ("CB0iNCQX_h/leaf", INHERITED_UNREAD),
    ("CB0iNSEX_h/leaf", INHERITED_UNREAD),
    ("CB0iNSMX_h/leaf", INHERITED_UNREAD),
    ("CB0iNSQX_h/leaf", INHERITED_UNREAD),
    ("CB1MCQX_h/head", INHERITED_UNREAD),
    ("CB1MCQX_h/leaf", INHERITED_UNREAD),
    ("CB1MSQX_h/head", INHERITED_UNREAD),
    ("CB1MSQX_h/leaf", INHERITED_UNREAD),
    ("CB1NCEX_h/leaf", INHERITED_UNREAD),
    ("CB1NCQX_h/leaf", INHERITED_UNREAD),
    ("CB1NSEX_h/leaf", INHERITED_UNREAD),
    ("CB1NSQX_h/leaf", INHERITED_UNREAD),
    ("CB1eMCQX_h/head", INHERITED_UNREAD),
    ("CB1eMCQX_h/leaf", INHERITED_UNREAD),
    ("CB1eMSQX_h/head", INHERITED_UNREAD),
    ("CB1eMSQX_h/leaf", INHERITED_UNREAD),
    ("CB1eNCEX_h/leaf", INHERITED_UNREAD),
    ("CB1eNCQX_h/leaf", INHERITED_UNREAD),
    ("CB1eNSEX_h/leaf", INHERITED_UNREAD),
    ("CB1eNSQX_h/leaf", INHERITED_UNREAD),
    ("CT0NCEX_h/leaf", INHERITED_UNREAD),
    ("CT0NCMX_h/leaf", INHERITED_UNREAD),
    ("CT0NCQX_h/leaf", INHERITED_UNREAD),
    ("CT0NSEX_h/leaf", INHERITED_UNREAD),
    ("CT0NSMX_h/leaf", INHERITED_UNREAD),
    ("CT0NSQX_h/leaf", INHERITED_UNREAD),
    ("CT1NCEX_h/leaf", INHERITED_UNREAD),
    ("CT1NCQX_h/leaf", INHERITED_UNREAD),
    ("CT1NSEX_h/leaf", INHERITED_UNREAD),
    ("CT1NSQX_h/leaf", INHERITED_UNREAD),
    ("CB0BSQX_h/head", QUALIFIED_BOTH),
    ("CB0BSQX_h/leaf", QUALIFIED_BOTH),
    ("CB0BSQX_x/head", QUALIFIED_BOTH),
    ("CB0BSQX_x/leaf", QUALIFIED_BOTH),
    ("CB0iBSQX_h/head", QUALIFIED_BOTH),
    ("CB0iBSQX_h/leaf", QUALIFIED_BOTH),
    ("CB0iBSQX_x/head", QUALIFIED_BOTH),
    ("CB0iBSQX_x/leaf", QUALIFIED_BOTH),
    ("CB1BSQX_h/head", QUALIFIED_BOTH),
    ("CB1BSQX_h/leaf", QUALIFIED_BOTH),
    ("CB1BSQX_x/head", QUALIFIED_BOTH),
    ("CB1BSQX_x/leaf", QUALIFIED_BOTH),
    ("CB1eBSQX_h/head", QUALIFIED_BOTH),
    ("CB1eBSQX_h/leaf", QUALIFIED_BOTH),
    ("CB1eBSQX_x/head", QUALIFIED_BOTH),
    ("CB1eBSQX_x/leaf", QUALIFIED_BOTH),
    ("CB1NCMX_h/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1NCMX_x/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1NSMX_h/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1NSMX_x/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1TSMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1TSMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eNCMX_h/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1eNCMX_x/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1eNSMX_h/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1eNSMX_x/leaf", HAZARD_LEAF_BELOW_MODULE),
    ("CB1eTSMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTSMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB0BSMX_h/leaf", BASE_OVERLOAD),
    ("CB0TSEX_h/leaf", BASE_OVERLOAD),
    ("CB0TSMX_h/leaf", BASE_OVERLOAD),
    ("CB0TSQX_h/leaf", BASE_OVERLOAD),
    ("CB0iBSMX_h/leaf", BASE_OVERLOAD),
    ("CB0iTSEX_h/leaf", BASE_OVERLOAD),
    ("CB0iTSMX_h/leaf", BASE_OVERLOAD),
    ("CB0iTSQX_h/leaf", BASE_OVERLOAD),
    ("CB1TSEX_h/leaf", BASE_OVERLOAD),
    ("CB1TSQX_h/leaf", BASE_OVERLOAD),
    ("CB1eTSEX_h/leaf", BASE_OVERLOAD),
    ("CB1eTSQX_h/leaf", BASE_OVERLOAD),
    ("CT0TSEX_h/leaf", BASE_OVERLOAD),
    ("CT0TSMX_h/leaf", BASE_OVERLOAD),
    ("CT0TSQX_h/leaf", BASE_OVERLOAD),
    ("CT1TSEX_h/leaf", BASE_OVERLOAD),
    ("CT1TSQX_h/leaf", BASE_OVERLOAD),
    ("CB0MCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0MCQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MFQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0MFQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MFQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0MFQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MRQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0MRQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MRQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0MRQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MSQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0MSQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MSQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0MSQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0MSQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MUQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0MUQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0MUQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0MUQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0NCEX_x/head", MODULE_LACKS_LEAF),
    ("CB0NCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0NSEX_x/head", MODULE_LACKS_LEAF),
    ("CB0NSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMCQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMFQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMFQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMFQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMFQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMRQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMRQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMRQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMRQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMSQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMSQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMSQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMSQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMSQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMUQD/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMUQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iMUQX/head", QUALIFIED_MAY_EXTEND),
    ("CB0iMUQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB0iNCEX_x/head", MODULE_LACKS_LEAF),
    ("CB0iNCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB0iNSEX_x/head", MODULE_LACKS_LEAF),
    ("CB0iNSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1MCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1MCQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MFQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1MFQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MFQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1MFQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MRQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1MRQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MRQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1MRQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MSQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1MSQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MSQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1MSQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1MSQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MUQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1MUQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1MUQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1MUQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1NCEX_x/head", MODULE_LACKS_LEAF),
    ("CB1NCMX_h/head", MODULE_LACKS_LEAF),
    ("CB1NCMX_x/head", MODULE_LACKS_LEAF),
    ("CB1NCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1NSEX_x/head", MODULE_LACKS_LEAF),
    ("CB1NSMX_h/head", MODULE_LACKS_LEAF),
    ("CB1NSMX_x/head", MODULE_LACKS_LEAF),
    ("CB1NSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1TFMX/head", MODULE_LACKS_LEAF),
    ("CB1TRMX/head", MODULE_LACKS_LEAF),
    ("CB1TSMX/head", MODULE_LACKS_LEAF),
    ("CB1TSMX_h/head", MODULE_LACKS_LEAF),
    ("CB1TSMX_x/head", MODULE_LACKS_LEAF),
    ("CB1TUMX/head", MODULE_LACKS_LEAF),
    ("CB1eMCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMCQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMFQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMFQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMFQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMFQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMRQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMRQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMRQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMRQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMSQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMSQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMSQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMSQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMSQX_x/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMUQD/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMUQD/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eMUQX/head", QUALIFIED_MAY_EXTEND),
    ("CB1eMUQX/leaf", QUALIFIED_MAY_EXTEND),
    ("CB1eNCEX_x/head", MODULE_LACKS_LEAF),
    ("CB1eNCMX_h/head", MODULE_LACKS_LEAF),
    ("CB1eNCMX_x/head", MODULE_LACKS_LEAF),
    ("CB1eNCQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1eNSEX_x/head", MODULE_LACKS_LEAF),
    ("CB1eNSMX_h/head", MODULE_LACKS_LEAF),
    ("CB1eNSMX_x/head", MODULE_LACKS_LEAF),
    ("CB1eNSQX_x/head", QUALIFIED_MAY_EXTEND),
    ("CB1eTFMX/head", MODULE_LACKS_LEAF),
    ("CB1eTRMX/head", MODULE_LACKS_LEAF),
    ("CB1eTSMX/head", MODULE_LACKS_LEAF),
    ("CB1eTSMX_h/head", MODULE_LACKS_LEAF),
    ("CB1eTSMX_x/head", MODULE_LACKS_LEAF),
    ("CB1eTUMX/head", MODULE_LACKS_LEAF),
    ("CB0TFED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0TFED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0TRED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0TRED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0TSED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0TSED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0TUED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0TUED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTFED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTFED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTRED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTRED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTSED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTSED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTUED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB0iTUED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1TFED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1TFED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1TRED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1TRED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1TSED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1TSED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1TUED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1TUED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTFED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTFED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTRED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTRED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTSED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTSED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTUED/head", NEWER_TYPE_MAY_EXTEND),
    ("CB1eTUED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT0TFED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT0TFED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT0TRED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT0TRED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT0TSED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT0TSED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT0TUED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT0TUED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT1TFED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT1TFED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT1TRED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT1TRED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT1TSED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT1TSED/leaf", NEWER_TYPE_MAY_EXTEND),
    ("CT1TUED/head", NEWER_TYPE_MAY_EXTEND),
    ("CT1TUED/leaf", NEWER_TYPE_MAY_EXTEND),
];

/// The cells where we name the **wrong** target, each with the defect it is a
/// symptom of. Same two-sided ratchet as [`KNOWN_GAPS`], and deliberately a
/// separate table: a wrong answer is a different kind of debt from a deferral,
/// and it must be impossible to add one by relaxing a gap row.
const KNOWN_WRONG_TARGETS: &[(&str, &str)] = &[
    ("CB1BFMX/head", GENERIC_BELOW_HEAD),
    ("CB1BFMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1BRMX/head", GENERIC_BELOW_HEAD),
    ("CB1BRMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1BSMX/head", GENERIC_BELOW_HEAD),
    ("CB1BSMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1BUMX/head", GENERIC_BELOW_HEAD),
    ("CB1BUMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBFMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBFMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBRMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBRMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBSMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBSMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBUMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBUMX/leaf", GENERIC_BELOW_HEAD),
    ("CB0MCMX/head", MODULE_BELOW_HEAD),
    ("CB0MCYX/head", MODULE_BELOW_HEAD),
    ("CB0MCZX/head", MODULE_BELOW_HEAD),
    ("CB0MFMX/head", MODULE_BELOW_HEAD),
    ("CB0MRMX/head", MODULE_BELOW_HEAD),
    ("CB0MSMX/head", MODULE_BELOW_HEAD),
    ("CB0MSYX/head", MODULE_BELOW_HEAD),
    ("CB0MSZX/head", MODULE_BELOW_HEAD),
    ("CB0MUMX/head", MODULE_BELOW_HEAD),
    ("CB0NCYX/head", MODULE_BELOW_HEAD),
    ("CB0NCZX/head", MODULE_BELOW_HEAD),
    ("CB0NSYX/head", MODULE_BELOW_HEAD),
    ("CB0NSZX/head", MODULE_BELOW_HEAD),
    ("CB0iMCMX/head", MODULE_BELOW_HEAD),
    ("CB0iMCYX/head", MODULE_BELOW_HEAD),
    ("CB0iMCZX/head", MODULE_BELOW_HEAD),
    ("CB0iMFMX/head", MODULE_BELOW_HEAD),
    ("CB0iMRMX/head", MODULE_BELOW_HEAD),
    ("CB0iMSMX/head", MODULE_BELOW_HEAD),
    ("CB0iMSYX/head", MODULE_BELOW_HEAD),
    ("CB0iMSZX/head", MODULE_BELOW_HEAD),
    ("CB0iMUMX/head", MODULE_BELOW_HEAD),
    ("CB0iNCYX/head", MODULE_BELOW_HEAD),
    ("CB0iNCZX/head", MODULE_BELOW_HEAD),
    ("CB0iNSYX/head", MODULE_BELOW_HEAD),
    ("CB0iNSZX/head", MODULE_BELOW_HEAD),
    ("CB1BSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MCMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eBSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMCMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1BSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1BSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1MCMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1MCMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1MSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1MSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eBSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eBSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eMCMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eMCMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eMSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eMSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1BSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MCMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eBSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMCMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB0BSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0TSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iBSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iTSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iTSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iTSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1eTSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1eTSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CT0TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CT0TSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CT0TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CT1TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CT1TSQX_x/leaf", EXTENSION_OVERLOAD),
];

/// A symbol, as both sides report it. Two targets name the same symbol only
/// when they are equal, with the full names' generic-arity markers stripped
/// ([`Target::same`]): FCS renders a member's enclosing generic type as
/// `Foo<_>.Tail`, and our full names carry no marker.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Target {
    assembly: String,
    full_name: String,
    /// `module`, `type`, `member` or `unioncase`: FCS's `SymbolKind`, and
    /// ours read off the resolution.
    kind: String,
    /// An entity's own generic arity; `None` for a member or a case, and for
    /// an entity whose arity a side did not give, which then agrees with
    /// nothing.
    arity: Option<usize>,
    /// The entity a member or case is declared in: its compiled name (generic
    /// arity suffix dropped) and arity. `None` for an entity, and for a member
    /// or case whose declaring entity a side did not give, which then agrees
    /// with nothing.
    declaring: Option<(String, usize)>,
}

impl Target {
    /// Whether the two name the same symbol, every piece of evidence present.
    fn same(&self, other: &Target) -> bool {
        let evidence = match self.kind.as_str() {
            "module" | "type" => self.arity.is_some() && self.declaring.is_none(),
            _ => self.arity.is_none() && self.declaring.is_some(),
        };
        evidence
            && self.assembly == other.assembly
            && strip_arity(&self.full_name) == strip_arity(&other.full_name)
            && self.kind == other.kind
            && self.arity == other.arity
            && self.declaring == other.declaring
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{} {}", self.assembly, self.full_name, self.kind)?;
        if let Some(arity) = self.arity {
            write!(f, "`{arity}")?;
        }
        if let Some((name, arity)) = &self.declaring {
            write!(f, " (in {name}`{arity})")?;
        }
        Ok(())
    }
}

fn span(start: usize, end: usize) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(end).unwrap().into(),
    )
}

/// Strip generic-arity markers (`Foo<_>.Tail` → `Foo.Tail`) so the leaf
/// comparison is about the *symbol*, not about how each side renders its
/// enclosing type's arity.
fn strip_arity(full: &str) -> String {
    let mut out = String::with_capacity(full.len());
    let mut depth = 0usize;
    for ch in full.chars() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// A compiled name without its ECMA-335 generic arity suffix (``Foo`1`` →
/// `Foo`), the spelling our projection keeps.
fn strip_arity_suffix(name: &str) -> &str {
    match name.rsplit_once('`') {
        Some((head, tail)) if tail.parse::<usize>().is_ok() => head,
        _ => name,
    }
}

/// One probe: what both oracles are asked about a [`Plant`].
struct Probe {
    key: String,
    src: String,
    /// The head segment's name, which FCS's head use carries.
    head: String,
    head_span: (usize, usize),
    leaf_span: (usize, usize),
    path_span: (usize, usize),
    /// The enclosing module a path under one writes: its span and full name.
    outer: Option<((usize, usize), String)>,
    type_checks: bool,
    terminal: bool,
}

impl Probe {
    fn of_plant(plant: &Plant) -> Probe {
        let src = plant.probe_source();
        Probe {
            key: plant.key().to_string(),
            head: plant.name.clone(),
            head_span: plant.head_span(&src),
            leaf_span: plant.leaf_span(&src),
            path_span: plant.path_span(&src),
            outer: plant.outer_span(&src).map(|at| {
                (
                    at,
                    format!("{}.{}", companion_corpus::PLANT_NS, plant.outer_module()),
                )
            }),
            type_checks: plant.path_type_checks(),
            terminal: plant.position == Position::Terminal,
            src,
        }
    }
}

/// Our answers for one cell, by site: `None` where we record nothing, or a
/// deferral, which names no target. Every record that touches the path is read
/// here: one that no site grades, or that another hides, fails the sweep.
fn our_targets(env: &AssemblyEnv, probe: &Probe) -> BTreeMap<Site, Option<Target>> {
    let src = probe.src.as_str();
    let parsed = parse(src);
    assert!(
        parsed.errors.is_empty(),
        "companion probe {} does not parse: {:?}",
        probe.key,
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("probe is an impl file");
    let rf = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let declaring = |h| {
        let e = env.entity(h);
        (e.name.clone(), e.generic_parameters.len())
    };
    let render = |res: Resolution| match res {
        Resolution::Entity(h) => Some(Target {
            assembly: env.entity(h).assembly.name.clone(),
            full_name: env.entity_full_name(h),
            kind: if env.is_module(h) { "module" } else { "type" }.to_string(),
            arity: Some(env.entity(h).generic_parameters.len()),
            declaring: None,
        }),
        Resolution::Member { parent, idx } => Some(Target {
            assembly: env.entity(parent).assembly.name.clone(),
            full_name: format!(
                "{}.{}",
                env.entity_full_name(parent),
                env.member_display_name(parent, idx)
            ),
            kind: "member".to_string(),
            arity: None,
            declaring: Some(declaring(parent)),
        }),
        Resolution::UnionCase { union, case } => Some(Target {
            assembly: env.entity(union).assembly.name.clone(),
            full_name: format!(
                "{}.{}",
                env.entity_full_name(union),
                env.union_case_name(union, case)
            ),
            kind: "unioncase".to_string(),
            arity: None,
            declaring: Some(declaring(union)),
        }),
        Resolution::Deferred(_) | Resolution::Unresolved => None,
        // The probe declares nothing of the plant's name, folds no preceding
        // file and binds no local, so an in-file verdict here means the walk
        // wrong-targeted a project binder — a distinct bug that must not be
        // laundered into "no claim".
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. } => panic!(
            "companion probe {}: assembly path resolved to {res:?}",
            probe.key
        ),
    };
    let (path, head, leaf) = (
        span(probe.path_span.0, probe.path_span.1),
        span(probe.head_span.0, probe.head_span.1),
        span(probe.leaf_span.0, probe.leaf_span.1),
    );
    let on_path: BTreeMap<(u32, u32), Resolution> = rf
        .resolutions()
        .iter()
        .filter(|(range, _)| range.start() < path.end() && path.start() < range.end())
        .map(|(range, res)| ((range.start().into(), range.end().into()), *res))
        .collect();
    let mut by_site = BTreeMap::from([(Site::Head, None), (Site::Leaf, None)]);
    for (&(start, end), &res) in &on_path {
        let range = TextRange::new(start.into(), end.into());
        let target = render(res);
        // A claim that nothing is bound there is an answer that no line of the
        // manifest can hold.
        assert!(
            !matches!(res, Resolution::Unresolved),
            "companion probe {}: we claim `{}` is unbound",
            probe.key,
            &src[range]
        );
        if range == head {
            by_site.insert(Site::Head, target);
        } else if range == leaf && !probe.terminal {
            by_site.insert(Site::Leaf, target);
        } else if let Some(target) = target {
            let outer = probe.outer.as_ref().is_some_and(|((s, e), name)| {
                range == span(*s, *e) && target.kind == "module" && target.full_name == *name
            });
            assert!(
                outer,
                "companion probe {}: we commit {target} at `{}`, which no site grades",
                probe.key, &src[range]
            );
        }
    }
    if by_site[&Site::Leaf].is_some() {
        // A record at the last segment is smaller than one over the whole path,
        // and a head without one is inside it: the server would show the first
        // in place of the leaf, and the leaf in place of the second.
        let hiding = on_path
            .keys()
            .find(|&&(start, end)| end == u32::from(leaf.end()) && start > u32::from(leaf.start()));
        assert!(
            hiding.is_none(),
            "companion probe {}: the leaf's record is hidden by a smaller one, {hiding:?}",
            probe.key
        );
        assert!(
            on_path.contains_key(&(head.start().into(), head.end().into())),
            "companion probe {}: we commit the leaf, and record nothing at the head",
            probe.key
        );
    }
    by_site
}

/// One FCS use read into a [`Target`], or a panic naming what could not be
/// read: a use the sweep cannot read is not evidence of anything, and
/// dropping it would turn it into silence.
fn fcs_target(key: &str, u: &NormalisedUse) -> Target {
    let unreadable = |what: &str| -> ! {
        panic!(
            "companion probe {key}: FCS's use of `{}` has no {what}: {u:?}",
            u.name
        )
    };
    let assembly = u.assembly.clone().unwrap_or_else(|| unreadable("assembly"));
    let full_name = u
        .full_name
        .clone()
        .unwrap_or_else(|| unreadable("full name"));
    let kind = u.kind.clone().unwrap_or_else(|| unreadable("kind"));
    let declaring = u
        .declaring_path
        .as_ref()
        .and_then(|path| path.last())
        .map(|(name, arity)| (strip_arity_suffix(name).to_string(), *arity));
    if u.is_constructor {
        // A constructor names the class it constructs: read it as that class,
        // whose arity is the arity of the entity the constructor is declared
        // in.
        let (_, arity) = declaring.unwrap_or_else(|| unreadable("declaring entity"));
        return Target {
            assembly,
            full_name,
            kind: "type".to_string(),
            arity: Some(arity),
            declaring: None,
        };
    }
    match kind.as_str() {
        "module" | "type" => Target {
            assembly,
            full_name,
            arity: u.generic_arity,
            kind,
            declaring: None,
        },
        _ => Target {
            assembly,
            full_name,
            kind,
            arity: None,
            declaring,
        },
    }
}

/// FCS's answer for one cell, by site. The head use is the one FCS reports
/// at the head *segment*; the leaf use is the one whose name is the probed
/// leaf. Matching on the reported name rather than on an exact span keeps the
/// pairing robust against FCS's choice of range for each half of a long
/// identifier. A site where FCS reports more than one distinct symbol fails
/// the sweep: the comparison holds our one answer to FCS's one.
fn fcs_targets(refs: &[&std::path::Path], probe: &Probe) -> BTreeMap<Site, Option<Target>> {
    let src = probe.src.as_str();
    let path = fixture_file("companion_head", src);
    let json = invoke_fcs_dump_with_refs("uses", &path, refs);
    let uses = parse_fcs_uses(&json, src);
    let pick = |want: &str, (start, end): (usize, usize), site: Site| -> Option<Target> {
        let mut out: Vec<Target> = Vec::new();
        for u in uses
            .iter()
            .filter(|u| !u.is_from_definition && u.name == want && u.start <= start && end <= u.end)
        {
            let target = fcs_target(&probe.key, u);
            if !out.contains(&target) {
                out.push(target);
            }
        }
        assert!(
            out.len() <= 1,
            "companion probe {}: FCS reports {} symbols at its {}: {out:?}",
            probe.key,
            out.len(),
            site.label()
        );
        out.pop()
    };
    BTreeMap::from([
        (Site::Head, pick(&probe.head, probe.head_span, Site::Head)),
        (
            Site::Leaf,
            pick(companion_corpus::TAIL, probe.leaf_span, Site::Leaf),
        ),
    ])
}

/// One observed case: the two sides' answers at one site, plus what the
/// corpus knows about the cell that the answers alone cannot say.
struct Observation {
    ours: Option<Target>,
    fcs: Option<Target>,
    /// [`Plant::path_type_checks`].
    type_checks: bool,
    /// The cell's path is terminal: its head, which FCS may leave silent on a
    /// path that type-checks, is all it has, and it has no leaf site.
    terminal: bool,
}

impl Observation {
    /// The cell's verdict, as the manifest spells it.
    fn verdict(&self) -> &'static str {
        match (&self.ours, &self.fcs) {
            (None, None) => "silent",
            (None, Some(_)) => "gap",
            (Some(o), Some(f)) if o.same(f) => "agree",
            (Some(_), Some(_)) => "wrong",
            // FCS reports no symbol for a path that does not type-check, so a
            // commit there contradicts nothing.
            (Some(_), None) if !self.type_checks => "ill-typed",
            (Some(_), None) => "wrong",
        }
    }
}

/// Every cell's observations, keyed `"<plant>/<site>"`.
fn observe() -> BTreeMap<String, Observation> {
    let fixture = ensure_companion_corpus_built();
    let bytes = std::fs::read(fixture).expect("read companion fixture dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse companion fixture dll");
    let env = AssemblyEnv::from_views(&[view]).expect("build companion AssemblyEnv");
    let refs = vec![fixture];

    let mut out = BTreeMap::new();
    for probe in companion_corpus::corpus().iter().map(Probe::of_plant) {
        let mut ours = our_targets(&env, &probe);
        let mut fcs = fcs_targets(&refs, &probe);
        // A terminal path ends at its head: it has no leaf to grade.
        let sites: &[Site] = if probe.terminal {
            &[Site::Head]
        } else {
            &Site::ALL
        };
        for &site in sites {
            out.insert(
                format!("{}/{}", probe.key, site.label()),
                Observation {
                    ours: ours.remove(&site).flatten(),
                    fcs: fcs.remove(&site).flatten(),
                    type_checks: probe.type_checks,
                    terminal: probe.terminal,
                },
            );
        }
    }
    out
}

/// One answer, for the manifest and the messages.
fn show(target: &Option<Target>) -> String {
    target.as_ref().map_or("-".to_string(), Target::to_string)
}

#[test]
fn companion_head_choice_is_sound_against_fcs() {
    let observations = observe();

    // FCS answers wherever the path type-checks, a terminal head apart: a
    // silent oracle there is a probe or reader fault, not a gap.
    let unanswered: Vec<&str> = observations
        .iter()
        .filter(|(_, obs)| obs.type_checks && !obs.terminal && obs.fcs.is_none())
        .map(|(key, _)| key.as_str())
        .collect();
    assert!(
        unanswered.is_empty(),
        "FCS reports nothing at {} sites of paths that type-check: {unanswered:?}",
        unanswered.len()
    );

    let mut by_verdict: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (key, obs) in &observations {
        by_verdict
            .entry(obs.verdict())
            .or_default()
            .insert(key.as_str());
    }
    let count = |verdict: &str| by_verdict.get(verdict).map_or(0, BTreeSet::len);
    // Non-vacuity: a fixture that stopped building, or a probe template that
    // stopped resolving, must not pass by committing nothing anywhere.
    assert!(
        count("agree") > 0,
        "no cell agreed at all — fixture or probe template broken?"
    );

    // Each ratchet is two-sided: an unlisted case appearing fails, and a
    // listed one that stopped behaving as recorded fails too, so a fix cannot
    // land without its row.
    let two_sided = |verdict: &str, table: &[(&str, &str)]| -> (Vec<String>, Vec<String>) {
        let observed = by_verdict.get(verdict).cloned().unwrap_or_default();
        let listed: BTreeMap<&str, &str> = table.iter().copied().collect();
        let unexpected = observed
            .iter()
            .filter(|k| !listed.contains_key(**k))
            .map(|k| {
                let obs = &observations[*k];
                format!("  {k}: we name {}, FCS {}", show(&obs.ours), show(&obs.fcs))
            })
            .collect();
        let stale = listed
            .iter()
            .filter(|(k, _)| !observed.contains(**k))
            .map(|(k, why)| format!("  {k}: recorded ({why}), but it no longer behaves that way"))
            .collect();
        (unexpected, stale)
    };
    let (new_wrong, stale_wrong) = two_sided("wrong", KNOWN_WRONG_TARGETS);
    let (new_gaps, stale_gaps) = two_sided("gap", KNOWN_GAPS);
    let stale: Vec<String> = stale_gaps.into_iter().chain(stale_wrong).collect();
    let list = |items: &[String]| {
        if items.is_empty() {
            "  (none)".to_string()
        } else {
            items.join("\n")
        }
    };
    assert!(
        new_wrong.is_empty() && new_gaps.is_empty() && stale.is_empty(),
        "companion-head choice diverges from FCS.\n\
         WRONG TARGETS (fix these, or — only with a named cause — record in \
         KNOWN_WRONG_TARGETS):\n{}\n\
         NEW GAPS (a deferral where FCS resolves — fix, or record in KNOWN_GAPS with a \
         reason):\n{}\n\
         STALE entries (remove them; both ratchets are two-sided):\n{}\n\
         ({} agree, {} gap, {} wrong, {} silent, {} ill-typed; {} cases)",
        list(&new_wrong),
        list(&new_gaps),
        list(&stale),
        count("agree"),
        count("gap"),
        count("wrong"),
        count("silent"),
        count("ill-typed"),
        observations.len(),
    );

    // Every cell, both answers: a cell that disappears, or an answer of
    // either side that changes under any verdict, moves a line.
    let manifest = Manifest::from_entries(observations.iter().map(|(key, obs)| {
        format!(
            "{key}\t{}\tours {}\tfcs {}",
            obs.verdict(),
            show(&obs.ours),
            show(&obs.fcs)
        )
    }))
    .expect("one line per cell");
    check_manifest(
        "companion_head_diff",
        &manifest,
        &regenerate("companion_head_diff::companion_head_choice_is_sound_against_fcs"),
    );
}

/// The structural facts corpus-diff certifies an oracle declaration against:
/// FCS names the entity a member is declared in as a *path* of compiled names
/// with their generic-parameter counts, rather than rendering it.
///
/// The rendered `FullName` cannot stand in for it — it prints the enclosing type
/// through `NicePrint`, so its arguments carry commas that are not separators
/// (`ImmutableArray<Probe.A,B>` is one argument, of the type ``A,B``) and `>`s
/// that close nothing (`Holder<(int -> string)>`), all measured. Nor could a
/// dotted structural *string*: `[<CompiledName "Clr.Holder">]` puts a dot inside
/// one identifier.
///
/// What is asserted here is what the corpus **planted**, never what the oracle
/// happened to report: the leaf of a cell whose tail sits on the type is
/// declared in that type, at that type's arity. A regression that reported the
/// wrong entity, or arity 0 for everything, has to fail this.
#[test]
fn the_oracle_names_a_declaring_entity_structurally() {
    let mut checked = 0usize;
    for plant in companion_corpus::corpus() {
        // Only the cells whose leaf is on the *type* have a planted expectation
        // that does not depend on the oracle: the module half's compiled name
        // depends on whether fsc needed the `Module` suffix, which is the
        // fixture's business rather than this assertion's.
        // A hazard's `Tail` may be declared elsewhere, which is the hazard's
        // question, not this one's.
        if plant.tail != companion_corpus::Tail::Type
            || !plant.path_type_checks()
            || plant.hazard != companion_corpus::Hazard::Plain
        {
            continue;
        }
        let src = plant.probe_source();
        let path = fixture_file("companion_declaring", &src);
        let json = invoke_fcs_dump_with_refs("uses", &path, &[ensure_companion_corpus_built()]);
        let (ps, pe) = plant.path_span(&src);
        for u in parse_fcs_uses(&json, &src) {
            if u.is_from_definition
                || u.name != companion_corpus::TAIL
                || u.start > ps
                || pe > u.end
            {
                continue;
            }
            let Some(declaring) = u.declaring_path.as_deref() else {
                continue;
            };
            let (name, arity) = declaring.last().expect("a path has a last segment");
            // ECMA-335 mangles the arity into the name; the projection strips it
            // and keeps the count, which is the domain corpus-diff compares in.
            let spelling = name.rsplit_once('`').map_or(name.as_str(), |(head, tail)| {
                if tail.parse::<usize>().is_ok() {
                    head
                } else {
                    name
                }
            });
            assert_eq!(
                (spelling, *arity),
                (plant.name.as_str(), plant.arity.count()),
                "{}: the leaf is declared in {declaring:?}",
                plant.key()
            );
            checked += 1;
        }
    }
    // Non-vacuity: a corpus that stopped planting type-side leaves, or an oracle
    // that stopped reporting declaring entities, would satisfy the loop.
    assert!(
        checked > 0,
        "no type-side leaf reported a declaring entity — corpus or oracle changed?"
    );
}

/// The measurement behind the sweep, printed rather than asserted: which
/// candidate FCS picks for every cell. Run it when a candidate-set question
/// comes up instead of reasoning about the walk from its comments.
#[test]
#[ignore = "report generator; run explicitly with --ignored --nocapture"]
fn report_companion_head_choice() {
    for (key, obs) in observe() {
        println!(
            "{key:<24} {:<10} fcs={:<70} ours={}",
            obs.verdict(),
            show(&obs.fcs),
            show(&obs.ours)
        );
    }
}
