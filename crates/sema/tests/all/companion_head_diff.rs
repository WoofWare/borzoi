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
//! overload also supplies the leaf — so a
//! cell varies exactly one thing and the fixture cannot drift from the matrix.
//! The terminal position (a head with no tail at all) is the shape where every
//! candidate trivially "supplies" the path and the choice falls entirely to the
//! candidate order.
//!
//! Three properties ride on the matrix, all **certain-implies-exact**:
//!
//! - the **head**: whenever we commit an entity for the head segment, FCS's
//!   `(assembly, full name)` must agree exactly — *and* so must which entity it
//!   is. A type and its companion module render the same full name, so on the
//!   name alone picking the wrong member of the candidate set reads as agreement
//!   and the matrix cannot see its own subject (codex review); `fcs-dump` emits
//!   `SymbolKind`/`GenericArity` per use so the comparison can carry it. This is
//!   where the PawPrint divergences were reported.
//! - the **leaf**: whenever we commit for the whole path, FCS must agree — with
//!   generic-arity markers stripped from both sides, since FCS renders a member's
//!   enclosing generic type as `Foo<_>.Tail` and our full names carry no marker
//!   (corpus-diff faces the same rendering difference, and — having no separate
//!   head comparison to lean on — resolves it from the oracle's *structural*
//!   declaring-entity fields instead of by reading the rendering). A type's
//!   member and its companion module's render the same stripped name, so the
//!   leaf comparison also carries the **declaring entity** — its compiled
//!   name and generic arity, from the oracle's structural `declaring_path`
//!   and from the entity our member or case belongs to — and a head that
//!   defers cannot launder a leaf taken from the wrong one of the pair.
//! - every **other segment** below the plant's namespace (the module a pair
//!   below the head sits in), compared as the head is: a commit there names
//!   an entity, which must be the one FCS reports.
//!
//! Each site is compared with the one symbol FCS reports there. A site where
//! FCS reports several fails the harness: which of them our one answer has
//! to be is a question this comparison does not answer.
//!
//! [`the_oracle_names_a_declaring_entity_structurally`] pins those fields here,
//! where a real oracle is already running, since that harness depends on them.
//!
//! Both are ratcheted, in **two** tables kept apart because the debts are not
//! alike: [`KNOWN_GAPS`] records a cell where we defer and FCS resolves (sound —
//! it claims nothing — so this is coverage), and [`KNOWN_WRONG_TARGETS`] records
//! a cell where we name the wrong symbol (unsound, and every row must carry the
//! defect it is a symptom of). Each ratchet is two-sided: an unlisted case
//! appearing fails, and a listed one that stopped behaving as recorded fails
//! too, so a fix lands with its row removed and a regression cannot be absorbed.
//! A wrong target's [`Cause`] also says what kind of symbol its rows commit
//! ([`Committed`]: a type's member, a module's function, a carrier class…),
//! and a row that commits anything else is filed under the wrong cause and
//! fails.
//!
//! A cell whose probe does not type-check ([`Plant::path_type_checks`]) makes no
//! claim FCS's silence contradicts: FCS reports no symbol at the leaf of an
//! erroneous path, nor in expression position at its head. Where FCS does
//! report a symbol for one (the head of a type-position path, which it reads
//! before rejecting the rest), a commit there is compared as anywhere else.

use std::collections::{BTreeMap, BTreeSet};

use crate::common::companion_corpus::{self, Plant};
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_companion_corpus_built, fixture_file, invoke_fcs_dump_with_refs, parse_fcs_uses,
};
use borzoi_assembly::Ecma335Assembly;
use borzoi_assembly::EntityKind;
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
    /// Another segment that names an entity: the one at this index of the
    /// path's segments.
    Segment(usize),
    /// The leaf the chosen candidate supplied: the whole path for a value,
    /// the last segment for a type name.
    Leaf,
}

impl Site {
    fn label(self) -> String {
        match self {
            Site::Head => "head".to_string(),
            Site::Segment(i) => format!("seg{i}"),
            Site::Leaf => "leaf".to_string(),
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

/// Below the head — under a module, or in type position — a segment naming a
/// non-generic type (a record, a union or a class) and its companion module. The
/// descent takes the type without asking which of the two supplies the rest
/// of the path, and FCS, searching types first, binds the module when the
/// type does not supply it (#1336). In type position FCS reports the module
/// at the head even where neither holds the leaf and the path is rejected.
const MODULE_BELOW_HEAD: Cause = Cause {
    why: "below the head the descent takes the companion type without asking whether it supplies \
     the rest; FCS binds the module (#1336)",
    commits: &[Committed::Type, Committed::Union],
};

/// Under a module, a segment naming a generic type and its companion module.
/// The descent looks the segment up at arity 0, which finds only the module,
/// and FCS binds the type, which supplies the rest: the head names the module
/// and, where both hold the leaf, the leaf is the module's member, which the
/// leaf comparison tells from the type's by the entity it is declared in.
/// The mirror of #1336 (the type taken for the module), filed under it as the
/// same question: which of a pair below the head the segment names.
const GENERIC_BELOW_HEAD: Cause = Cause {
    why: "below the head the descent looks the segment up at arity 0 and finds the companion \
     module, never the generic type FCS binds (the mirror of #1336)",
    commits: &[Committed::Module, Committed::ModuleMember],
};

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

/// A [`companion_corpus::Hazard::Extension`] cell's leaf: the type declares `Tail (arg : int)`,
/// an extension in scope `Tail (arg : string)`, and the probe passes a
/// string. FCS's overload resolution takes the extension; the walk commits
/// the type's own member without reading the extensions in scope.
const EXTENSION_OVERLOAD: Cause = Cause {
    why: "a static member path commits the type's own member without the static extensions in scope, \
     one of which FCS's overload resolution selects",
    commits: &[Committed::TypeMember],
};

/// A [`companion_corpus::Hazard::Extension`] cell's head: the extension on the type supplies
/// the leaf the module lacks, so FCS binds the type, and the head's choice
/// between the pair, which does not count the extension, takes the module.
const EXTENSION_HEAD: Cause = Cause {
    why: "the head's choice between a type and its module does not count a static extension on the \
     type as supplying the leaf, and takes the module",
    commits: &[Committed::Module],
};

/// A [`companion_corpus::Hazard::Inherited`] cell's leaf: the type declares `Tail (arg : int)`,
/// its base `Tail (arg : string)`, and the probe passes a string. FCS's
/// overload resolution takes the base's; the walk commits the type's own.
const INHERITED_OVERLOAD: Cause = Cause {
    why: "a static member path commits the type's own method without the overloads it inherits, one \
     of which FCS's overload resolution selects",
    commits: &[Committed::TypeMember],
};

/// A hazard cell's leaf below a segment that took the companion module where
/// FCS binds the type ([`EXTENSION_HEAD`] at an unqualified head, where the
/// extension supplies the leaf; [`GENERIC_BELOW_HEAD`] under a module): the
/// walk commits the module's `Tail`, and FCS the overload its resolution picks
/// among the type's own, inherited and extension members.
const MODULE_TAIL_FOR_TYPE: Cause = Cause {
    why: "the segment above took the companion module where FCS binds the type, so the walk commits \
          the module's function where FCS picks among the type's overloads",
    commits: &[Committed::ModuleMember],
};

/// Why a [`KNOWN_WRONG_TARGETS`] row is wrong, and what such a row commits:
/// a row whose commit is not among [`Self::commits`] is filed under the wrong
/// cause, and fails.
#[derive(Clone, Copy, Debug)]
struct Cause {
    why: &'static str,
    commits: &'static [Committed],
}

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
    ("CB1NCMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1NCMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1NSMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1NSMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1TSMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1TSMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eNCMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eNCMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eNSMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eNSMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTSMX_h/leaf", TYPE_LEAF_BELOW_MODULE),
    ("CB1eTSMX_x/leaf", TYPE_LEAF_BELOW_MODULE),
];

/// The cells where we name the **wrong** target, each with the defect it is a
/// symptom of. Same two-sided ratchet as [`KNOWN_GAPS`], and deliberately a
/// separate table: a wrong answer is a different kind of debt from a deferral,
/// and it must be impossible to add one by relaxing a gap row.
const KNOWN_WRONG_TARGETS: &[(&str, Cause)] = &[
    ("CB1BFMX/head", GENERIC_BELOW_HEAD),
    ("CB1BFMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1BRMX/head", GENERIC_BELOW_HEAD),
    ("CB1BRMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1BSMX/head", GENERIC_BELOW_HEAD),
    ("CB1BSMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1BUMX/head", GENERIC_BELOW_HEAD),
    ("CB1BUMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1TFMX/head", GENERIC_BELOW_HEAD),
    ("CB1TRMX/head", GENERIC_BELOW_HEAD),
    ("CB1TSMX/head", GENERIC_BELOW_HEAD),
    ("CB1TUMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBFMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBFMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBRMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBRMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBSMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBSMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eBUMX/head", GENERIC_BELOW_HEAD),
    ("CB1eBUMX/leaf", GENERIC_BELOW_HEAD),
    ("CB1eTFMX/head", GENERIC_BELOW_HEAD),
    ("CB1eTRMX/head", GENERIC_BELOW_HEAD),
    ("CB1eTSMX/head", GENERIC_BELOW_HEAD),
    ("CB1eTUMX/head", GENERIC_BELOW_HEAD),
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
    ("CB0MCQX_x/head", EXTENSION_HEAD),
    ("CB0MSQX_x/head", EXTENSION_HEAD),
    ("CB0NCEX_x/head", EXTENSION_HEAD),
    ("CB0NCQX_x/head", EXTENSION_HEAD),
    ("CB0NSEX_x/head", EXTENSION_HEAD),
    ("CB0NSQX_x/head", EXTENSION_HEAD),
    ("CB0iMCQX_x/head", EXTENSION_HEAD),
    ("CB0iMSQX_x/head", EXTENSION_HEAD),
    ("CB0iNCEX_x/head", EXTENSION_HEAD),
    ("CB0iNCQX_x/head", EXTENSION_HEAD),
    ("CB0iNSEX_x/head", EXTENSION_HEAD),
    ("CB0iNSQX_x/head", EXTENSION_HEAD),
    ("CB1MCQX_x/head", EXTENSION_HEAD),
    ("CB1MSQX_x/head", EXTENSION_HEAD),
    ("CB1NCEX_x/head", EXTENSION_HEAD),
    ("CB1NCQX_x/head", EXTENSION_HEAD),
    ("CB1NSEX_x/head", EXTENSION_HEAD),
    ("CB1NSQX_x/head", EXTENSION_HEAD),
    ("CB1eMCQX_x/head", EXTENSION_HEAD),
    ("CB1eMSQX_x/head", EXTENSION_HEAD),
    ("CB1eNCEX_x/head", EXTENSION_HEAD),
    ("CB1eNCQX_x/head", EXTENSION_HEAD),
    ("CB1eNSEX_x/head", EXTENSION_HEAD),
    ("CB1eNSQX_x/head", EXTENSION_HEAD),
    ("CB0BSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0MCQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB0MSQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB0TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0TSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iBSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iMCQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB0iMSQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB0iTSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iTSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CB0iTSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1BSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MCMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MCQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MSQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1eBSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMCMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMCQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMSMX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMSQX_x/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eTSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1eTSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CT0TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CT0TSMX_x/leaf", EXTENSION_OVERLOAD),
    ("CT0TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CT1TSEX_x/leaf", EXTENSION_OVERLOAD),
    ("CT1TSQX_x/leaf", EXTENSION_OVERLOAD),
    ("CB1BSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1BSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1MCMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1MCMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1MSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1MSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1NCMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1NCMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1NSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1NSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1TSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1TSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eBSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eBSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eMCMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eMCMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eMSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eMSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eNCMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eNCMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eNSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eNSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB1eTSMX_h/head", GENERIC_BELOW_HEAD),
    ("CB1eTSMX_x/head", GENERIC_BELOW_HEAD),
    ("CB0BSMX_h/leaf", INHERITED_OVERLOAD),
    ("CB0TSEX_h/leaf", INHERITED_OVERLOAD),
    ("CB0TSMX_h/leaf", INHERITED_OVERLOAD),
    ("CB0TSQX_h/leaf", INHERITED_OVERLOAD),
    ("CB0iBSMX_h/leaf", INHERITED_OVERLOAD),
    ("CB0iTSEX_h/leaf", INHERITED_OVERLOAD),
    ("CB0iTSMX_h/leaf", INHERITED_OVERLOAD),
    ("CB0iTSQX_h/leaf", INHERITED_OVERLOAD),
    ("CB1BSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MCMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1MSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1TSEX_h/leaf", INHERITED_OVERLOAD),
    ("CB1TSQX_h/leaf", INHERITED_OVERLOAD),
    ("CB1eBSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMCMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eMSMX_h/leaf", MODULE_TAIL_FOR_TYPE),
    ("CB1eTSEX_h/leaf", INHERITED_OVERLOAD),
    ("CB1eTSQX_h/leaf", INHERITED_OVERLOAD),
    ("CT0TSEX_h/leaf", INHERITED_OVERLOAD),
    ("CT0TSMX_h/leaf", INHERITED_OVERLOAD),
    ("CT0TSQX_h/leaf", INHERITED_OVERLOAD),
    ("CT1TSEX_h/leaf", INHERITED_OVERLOAD),
    ("CT1TSQX_h/leaf", INHERITED_OVERLOAD),
];

/// The currency both oracles report in: the declaring assembly, the symbol's
/// full name, and — at the **head** — *which* same-named entity it is.
///
/// The last field is what makes the matrix able to see its own subject. A type
/// and its companion module share one `(namespace, name)` and render the *same*
/// full name, so on `(assembly, full name)` alone picking the wrong member of
/// the candidate set reads as agreement (codex review). `fcs-dump` therefore
/// emits `SymbolKind`/`GenericArity` per use, and the head comparison carries
/// them: `Some(("module", 0))` versus `Some(("type", 1))` is exactly the choice
/// under test. At the leaf, a type position compares them too, and a value or
/// pattern compares `declaring`, the entity the member or case belongs to
/// ([`agrees`]).
#[derive(Clone, PartialEq, Eq, Debug)]
struct Target {
    assembly: String,
    full_name: String,
    entity: Option<(String, usize)>,
    /// At the leaf, the compiled name (generic arity suffix dropped) and the
    /// arity of the entity a member or case is declared in: what tells a
    /// type's `Tail` from its companion module's, which render alike.
    declaring: Option<(String, usize)>,
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.assembly, self.full_name)?;
        if let Some((kind, arity)) = &self.entity {
            write!(f, " [{kind}`{arity}]")?;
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

/// What kind of symbol we committed, read off our own resolution: what a
/// [`Cause`] says its rows commit, so a row filed under the wrong cause fails.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Committed {
    /// A module.
    Module,
    /// A type that is neither a union nor nested in one.
    Type,
    /// A union.
    Union,
    /// A class nested in a union: what fsc compiles a field-carrying case to.
    CarrierClass,
    /// A union case.
    Case,
    /// A member of a type.
    TypeMember,
    /// A function or value of a module.
    ModuleMember,
}

/// Our verdict at one site.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Ours {
    /// We committed this target. Bound by certain-implies-exact.
    Committed(Target, Committed),
    /// We recorded a deferral, or nothing at all. A dotted path records nothing
    /// on a genuine no-match *and* nothing at some deferrals, so — unlike the
    /// single-segment tier probes — silence here is not a distinguishable claim;
    /// both are "no target named".
    NoClaim,
}

/// One probe, from a [`Plant`]: what both oracles are
/// asked about it.
struct Probe {
    key: String,
    src: String,
    /// The head segment's name, which FCS's head use carries.
    head: String,
    /// The name FCS's leaf use carries.
    leaf: &'static str,
    head_span: (usize, usize),
    leaf_span: (usize, usize),
    /// Whether the leaf names a type, not a value or a case.
    type_leaf: bool,
    /// Every other segment below the plant's namespace: its index in the
    /// path, its name and its span.
    segments: Vec<(usize, String, (usize, usize))>,
    type_checks: bool,
}

impl Probe {
    fn of_plant(plant: &Plant) -> Probe {
        let src = plant.probe_source();
        Probe {
            key: plant.key().to_string(),
            head: plant.name.clone(),
            leaf: companion_corpus::TAIL,
            head_span: plant.head_span(&src),
            leaf_span: plant.leaf_span(&src),
            type_leaf: plant.position.is_type(),
            segments: other_segments(plant, &src),
            type_checks: plant.path_type_checks(),
            src,
        }
    }
}

/// The segments of `plant`'s path other than its namespace, its head and its
/// last segment, with their index among all the path's segments and their
/// spans in `src`.
fn other_segments(plant: &Plant, src: &str) -> Vec<(usize, String, (usize, usize))> {
    let (start, _) = plant.path_span(src);
    let head = plant.head_span(src);
    let path = plant.probe_path();
    let namespace = companion_corpus::PLANT_NS.split('.').count();
    let names: Vec<&str> = path.split('.').collect();
    let mut out = Vec::new();
    let mut at = start;
    for (i, name) in names.iter().enumerate() {
        let segment = (at, at + name.len());
        let skip = (path.starts_with(companion_corpus::PLANT_NS) && i < namespace)
            || segment == head
            || i + 1 == names.len();
        if !skip {
            out.push((i, (*name).to_string(), segment));
        }
        at += name.len() + 1;
    }
    out
}

/// Our verdicts for one cell, by site.
fn our_targets(env: &AssemblyEnv, probe: &Probe) -> BTreeMap<Site, Ours> {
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
    let render = |res: Option<Resolution>| match res {
        Some(Resolution::Entity(h)) => Ours::Committed(
            Target {
                assembly: env.entity(h).assembly.name.clone(),
                full_name: env.entity_full_name(h),
                entity: Some((
                    if env.is_module(h) { "module" } else { "type" }.to_string(),
                    env.entity(h).generic_parameters.len(),
                )),
                declaring: None,
            },
            if env.is_module(h) {
                Committed::Module
            } else if env.entity(h).kind == EntityKind::Union {
                Committed::Union
            } else if env
                .enclosing_chain(h)
                .iter()
                .rev()
                .nth(1)
                .is_some_and(|&p| env.entity(p).kind == EntityKind::Union)
            {
                Committed::CarrierClass
            } else {
                Committed::Type
            },
        ),
        Some(Resolution::Member { parent, idx }) => Ours::Committed(
            Target {
                assembly: env.entity(parent).assembly.name.clone(),
                full_name: format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                ),
                entity: None,
                declaring: Some(declaring(parent)),
            },
            if env.is_module(parent) {
                Committed::ModuleMember
            } else {
                Committed::TypeMember
            },
        ),
        // A union case, like a member, is never the head's entity: at the head
        // it disagrees with any oracle kind, and at the leaf it is compared by
        // its full name, as a member is.
        Some(Resolution::UnionCase { union, case }) => Ours::Committed(
            Target {
                assembly: env.entity(union).assembly.name.clone(),
                full_name: format!(
                    "{}.{}",
                    env.entity_full_name(union),
                    env.union_case_name(union, case)
                ),
                entity: None,
                declaring: Some(declaring(union)),
            },
            Committed::Case,
        ),
        None | Some(Resolution::Deferred(_)) | Some(Resolution::Unresolved) => Ours::NoClaim,
        // The probe declares nothing of the plant's name, folds no preceding
        // file and binds no local, so an in-file verdict here means the walk
        // wrong-targeted a project binder — a distinct bug that must not be
        // laundered into "no claim".
        Some(
            res @ (Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. }),
        ) => panic!(
            "companion probe {}: assembly path resolved to {res:?}",
            probe.key
        ),
    };
    let (hs, he) = probe.head_span;
    let (ps, pe) = probe.leaf_span;
    let mut out = BTreeMap::from([
        (Site::Head, render(rf.resolution_at(span(hs, he)))),
        (Site::Leaf, render(rf.resolution_at(span(ps, pe)))),
    ]);
    for (i, _, (s, e)) in &probe.segments {
        out.insert(Site::Segment(*i), render(rf.resolution_at(span(*s, *e))));
    }
    out
}

/// FCS's verdicts for one cell, by site. The head use is the one FCS reports at
/// the head *segment*, and another segment's the one it reports at that
/// segment; the leaf use is the one whose name is the probed leaf. Matching on
/// the reported name rather than on an exact span keeps the pairing robust
/// against FCS's choice of range for each half of a long identifier.
///
/// A site where FCS reports more than one distinct symbol panics: the
/// comparison holds our one answer to FCS's one.
fn fcs_targets(refs: &[&std::path::Path], probe: &Probe) -> BTreeMap<Site, Option<Target>> {
    let src = probe.src.as_str();
    let path = fixture_file("companion_head", src);
    let json = invoke_fcs_dump_with_refs("uses", &path, refs);
    let uses = parse_fcs_uses(&json, src);
    let (hs, he) = probe.head_span;
    let pick = |want: &str, start: usize, end: usize, site: Site| -> Option<Target> {
        let mut out: Vec<Target> = Vec::new();
        let found = uses
            .iter()
            .filter(|u| !u.is_from_definition && u.name == want && u.start <= start && end <= u.end)
            .filter_map(|u| {
                Some(Target {
                    assembly: u.assembly.clone()?,
                    full_name: u.full_name.clone()?,
                    // At the head, only a use FCS classified: an unclassified
                    // one would otherwise read as a kind mismatch against our
                    // always-known one.
                    entity: match site {
                        // A constructor use carries no generic arity of its own;
                        // 0 stands in and [`entity_agrees`] never compares an
                        // arity it did not get from an entity.
                        Site::Head | Site::Segment(_) => {
                            Some((u.kind.clone()?, u.generic_arity.unwrap_or(0)))
                        }
                        Site::Leaf => u
                            .kind
                            .clone()
                            .map(|kind| (kind, u.generic_arity.unwrap_or(0))),
                    },
                    declaring: match site {
                        Site::Head | Site::Segment(_) => None,
                        Site::Leaf => u
                            .declaring_path
                            .as_ref()
                            .and_then(|path| path.last())
                            .map(|(name, arity)| (strip_arity_suffix(name).to_string(), *arity)),
                    },
                })
            });
        for target in found {
            if !out.contains(&target) {
                out.push(target);
            }
        }
        assert!(
            out.len() <= 1,
            "companion probe {}: FCS reports {} symbols at {}: {out:?}",
            probe.key,
            out.len(),
            site.label()
        );
        out.pop()
    };
    let (ps, pe) = probe.leaf_span;
    let mut out = BTreeMap::from([
        (Site::Head, pick(&probe.head, hs, he, Site::Head)),
        (Site::Leaf, pick(probe.leaf, ps, pe, Site::Leaf)),
    ]);
    for (i, name, (s, e)) in &probe.segments {
        out.insert(Site::Segment(*i), pick(name, *s, *e, Site::Segment(*i)));
    }
    out
}

/// One observed case: the two sides' verdicts at one site, plus what the corpus
/// knows about the cell that the verdicts alone cannot say.
struct Observation {
    site: Site,
    ours: Ours,
    fcs: Option<Target>,
    /// [`Plant::path_type_checks`] — `false` means FCS reports no symbol at
    /// *either* site because the path is an error, so the case constrains only
    /// that we do not claim to own the path.
    type_checks: bool,
    /// [`Probe::type_leaf`].
    type_leaf: bool,
}

/// Every cell's `(key, ours, fcs)`.
fn observe() -> BTreeMap<String, Observation> {
    let fixture = ensure_companion_corpus_built();
    let bytes = std::fs::read(fixture).expect("read companion fixture dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse companion fixture dll");
    let env = AssemblyEnv::from_views(&[view]).expect("build companion AssemblyEnv");
    let refs = vec![fixture];

    let mut out = BTreeMap::new();
    let plants = companion_corpus::corpus();
    for probe in plants.iter().map(Probe::of_plant) {
        let ours = our_targets(&env, &probe);
        let fcs = fcs_targets(&refs, &probe);
        for &site in ours.keys() {
            out.insert(
                format!("{}/{}", probe.key, site.label()),
                Observation {
                    site,
                    ours: ours[&site].clone(),
                    fcs: fcs[&site].clone(),
                    type_checks: probe.type_checks,
                    type_leaf: probe.type_leaf,
                },
            );
        }
    }
    out
}

/// Whether the two sides picked the same **entity** at a head, given that they
/// do not always name it the same way: a *terminal* head that binds a class is
/// reported by FCS as that class's **constructor** (`member`), while we record
/// the type entity. That correspondence is exact — a constructor names its type
/// and nothing else — and it is precisely what must not be laundered into
/// "module is fine too": the whole point of carrying the kind is that binding
/// the companion module there is the wrong answer.
fn entity_agrees(ours: &(String, usize), fcs: &(String, usize)) -> bool {
    match (ours.0.as_str(), fcs.0.as_str()) {
        // A constructor carries no arity of its own, so there is nothing to
        // compare beyond "it is the type, not the module".
        ("type", "member") => true,
        (a, b) => a == b && ours.1 == fcs.1,
    }
}

/// Whether the two sides name the same symbol at `site`. A leaf needs evidence
/// beyond its name, which a type's member, its companion module's and a union
/// case's compiled class can share: in type position (`type_leaf`) both sides
/// name an entity of one kind and arity, and elsewhere both name the same
/// declaring entity. A side that lacks its evidence does not agree.
fn agrees(site: Site, type_leaf: bool, ours: &Target, fcs: &Target) -> bool {
    match site {
        Site::Head | Site::Segment(_) => {
            ours.assembly == fcs.assembly
                && ours.full_name == fcs.full_name
                && match (&ours.entity, &fcs.entity) {
                    (Some(o), Some(f)) => entity_agrees(o, f),
                    (o, f) => o == f,
                }
        }
        Site::Leaf => {
            ours.assembly == fcs.assembly
                && strip_arity(&ours.full_name) == strip_arity(&fcs.full_name)
                && if type_leaf {
                    matches!((&ours.entity, &fcs.entity), (Some(o), Some(f)) if entity_agrees(o, f))
                } else {
                    ours.declaring.is_some() && ours.declaring == fcs.declaring
                }
        }
    }
}

#[test]
fn companion_head_choice_is_sound_against_fcs() {
    let observations = observe();
    let known: BTreeMap<&str, &str> = KNOWN_GAPS.iter().copied().collect();

    let mut diverged: BTreeMap<String, String> = BTreeMap::new();
    let mut gaps: BTreeSet<String> = BTreeSet::new();
    let mut agreed = 0usize;
    let mut both_silent = 0usize;
    let mut ill_typed = 0usize;
    for (key, obs) in &observations {
        match (&obs.ours, &obs.fcs) {
            (Ours::NoClaim, None) => both_silent += 1,
            (Ours::NoClaim, Some(_)) => {
                gaps.insert(key.clone());
            }
            (Ours::Committed(o, _), Some(f)) if agrees(obs.site, obs.type_leaf, o, f) => {
                agreed += 1
            }
            (Ours::Committed(o, committed), Some(f)) => {
                diverged.insert(
                    key.clone(),
                    format!("we bound {o} ({committed:?}) but FCS binds {f}"),
                );
            }
            // FCS reports no symbol for a path that does not type-check, so a
            // commit there contradicts nothing.
            (Ours::Committed(..), None) if !obs.type_checks => ill_typed += 1,
            (Ours::Committed(o, _), None) => {
                diverged.insert(
                    key.clone(),
                    format!("we bound {o} but FCS resolves the span to nothing at all"),
                );
            }
        }
    }

    // Non-vacuity: a fixture that stopped building, or a probe template that
    // stopped resolving, must not pass by committing nothing anywhere.
    assert!(
        agreed > 0,
        "no cell agreed at all — fixture or probe template broken?"
    );

    let known_wrong: BTreeMap<&str, &str> = KNOWN_WRONG_TARGETS
        .iter()
        .map(|(key, cause)| (*key, cause.why))
        .collect();
    // A wrong target's cause names what such a row commits: a row whose
    // commit is something else is filed under the wrong cause.
    let mislabelled: Vec<String> = KNOWN_WRONG_TARGETS
        .iter()
        .filter_map(|(key, cause)| match &observations.get(*key)?.ours {
            Ours::Committed(_, committed) if !cause.commits.contains(committed) => Some(format!(
                "  {key}: commits {committed:?}, but its cause ({}) commits {:?}",
                cause.why, cause.commits
            )),
            _ => None,
        })
        .collect();
    // Each ratchet is two-sided: an unlisted case appearing fails, and a listed
    // one that stopped behaving as recorded fails too, so a fix cannot land
    // without its row.
    let two_sided = |observed: BTreeSet<&str>, expected: &BTreeMap<&str, &str>| {
        let listed: BTreeSet<&str> = expected.keys().copied().collect();
        let unexpected: Vec<String> = observed.difference(&listed).map(|k| (*k).into()).collect();
        let stale: Vec<String> = listed
            .difference(&observed)
            .map(|k| {
                format!(
                    "  {k}: recorded ({}), but it no longer behaves that way",
                    expected[*k]
                )
            })
            .collect();
        (unexpected, stale)
    };
    // Both sides of every wrong target, exactly: a row that stays wrong while
    // what we commit or what FCS reports there changes moves a line.
    let wrong = Manifest::from_entries(
        diverged
            .iter()
            .map(|(key, verdict)| format!("{key}\t{verdict}")),
    )
    .expect("one line per wrong target");
    check_manifest(
        "companion_wrong_targets",
        &wrong,
        &regenerate("companion_head_diff::companion_head_choice_is_sound_against_fcs"),
    );
    let (new_gaps, stale_gaps) = two_sided(gaps.iter().map(String::as_str).collect(), &known);
    let (new_wrong, stale_wrong) =
        two_sided(diverged.keys().map(String::as_str).collect(), &known_wrong);
    let stale: Vec<String> = stale_gaps.into_iter().chain(stale_wrong).collect();

    assert!(
        mislabelled.is_empty(),
        "KNOWN_WRONG_TARGETS rows filed under a cause that does not commit what they do:\n{}",
        mislabelled.join("\n")
    );
    assert!(
        new_wrong.is_empty() && new_gaps.is_empty() && stale.is_empty(),
        "companion-head choice diverges from FCS.\n\
         WRONG TARGETS (fix these, or — only with a named cause — record in \
         KNOWN_WRONG_TARGETS):\n{}\n\
         NEW GAPS (a deferral where FCS resolves — fix, or record in KNOWN_GAPS with a \
         reason):\n{}\n\
         STALE entries (remove them; both ratchets are two-sided):\n{}\n\
         ({agreed} agreed, {} gaps, {both_silent} silent on both sides, {ill_typed} ill-typed, \
         {} cases)",
        if new_wrong.is_empty() {
            "  (none)".to_string()
        } else {
            new_wrong
                .iter()
                .map(|key| format!("  {key}: {}", diverged[key.as_str()]))
                .collect::<Vec<_>>()
                .join("\n")
        },
        if new_gaps.is_empty() {
            "  (none)".to_string()
        } else {
            new_gaps
                .iter()
                .map(|key| format!("  {key}: FCS resolves it and we name nothing"))
                .collect::<Vec<_>>()
                .join("\n")
        },
        if stale.is_empty() {
            "  (none)".to_string()
        } else {
            stale.join("\n")
        },
        gaps.len(),
        observations.len(),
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
        let show_ours = match &obs.ours {
            Ours::Committed(t, committed) => format!("{t} ({committed:?})"),
            Ours::NoClaim => "(no claim)".to_string(),
        };
        let fcs = obs.fcs.as_ref().map_or("-".to_string(), Target::to_string);
        println!("{key:<24} fcs={fcs:<70} ours={show_ours}");
    }
}
