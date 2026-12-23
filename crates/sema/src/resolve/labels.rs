//! FCS's record-label table, as far as the file's own records decide it
//! ([`ResolvedFile::field_label_on_unknown_receiver`](super::ResolvedFile::field_label_on_unknown_receiver)).
//!
//! FCS keeps every record label in scope in one table, `eFieldLabels`, a
//! multimap whose head is the latest addition (`AddRecdField`,
//! NameResolution.fs). A record's labels are added wherever its type enters
//! the environment unqualified (`AddStaticPartsOfTyconRefToNameEnv`): its own
//! declaration, an `open` of its module or namespace, the close of an
//! `[<AutoOpen>]` module holding it, the implicit open of a namespace an
//! earlier file declared it in, a referenced assembly. A
//! `[<RequireQualifiedAccess>]` record adds none, even in its own module.
//! When FCS's member lookup on a receiver it knows nothing about finds
//! nothing, it resolves the label to the table's head
//! (`ResolveExprDotLongIdent`).
//!
//! The walk models the additions the file's own record declarations make:
//! each enters its labels into the container it is declared in. A scope
//! sees its own container's entries and its enclosing containers',
//! innermost first, so a nested module's records shadow the outer ones and
//! leave with it. A label whose latest entry in scope is such a record
//! commits; everything else the table may hold declines:
//!
//! - an `open` after the entry, which may add the label from anywhere
//!   ([`OpenScope::latest_open_pos`](super::open_scope::OpenScope::latest_open_pos));
//! - no entry in the file: the winner is an earlier file's or an assembly's
//!   record, or there is none;
//! - an entry from an earlier block of the same namespace, which the block's
//!   implicit open of its own namespace may outrank with another file's
//!   record;
//! - an entry outside the enclosing namespace, which FCS does not open;
//! - a `rec` module or namespace, where FCS adds every record of the block
//!   ahead of the walk;
//! - an entry that may or may not be there: a record whose
//!   `[<RequireQualifiedAccess>]` is uncertain, or a label it declares twice;
//! - a record with a spread (`{ ...T; F: int }`), which copies labels the walk
//!   does not read, and whose later spread may replace an explicit field of
//!   the same name: every entry it makes declines, and one more, which
//!   answers every label, shadows whatever it outranks;
//! - an entry an `[<AutoOpen>]` module's close (or a possible one) adds to
//!   the enclosing container. FCS adds the module's accessible records there,
//!   its own ahead of its `[<AutoOpen>]` submodules', but which records are
//!   accessible from the enclosing scope (a `private` record, a record in a
//!   `private` submodule) and whether an attribute is FSharp.Core's
//!   `AutoOpen` are each a question of its own; so every entry of the module
//!   is copied as one that declines, which shadows what it outranks and
//!   commits nothing;
//! - a use inside a type's member bodies, where FCS puts the enclosing
//!   record's own labels ahead of the table;
//! - recovered syntax anywhere before the use, which the published accessor
//!   checks: the walk reads nothing of the recovery reading.
//!
//! FCS consults the table only once its member lookup on the receiver has
//! found nothing. A type variable's type hierarchy is `obj`, so a label named
//! after one of `System.Object`'s public members ([`OBJECT_MEMBERS`]) is that
//! member, never a field, and declines; an extension member of the label's
//! name, which the lookup finds too, is the published accessor's own gate.

use crate::FcsRange as _;
use crate::hash::{HashMap, HashSet};

use borzoi_cst::syntax::{
    AstNode, Binding, Expr, LetOrUseExpr, MemberLeading, MemberMethod, NestedModuleDecl,
    RecordExpr, RecordExprItem, RecordReprItem, SyntaxKind, SyntaxNode, SyntaxToken, TextRange,
    Type, TypeDefn, TypeDefnRepr, TypedExpr,
};

use super::contributors::RequireQualifiedAccess;
use super::indexes::FieldOwner;
use super::model::{FieldLabel, FieldLabelEntry, OpaqueRegion, Resolution};
use super::state::Resolver;
use crate::def::{DefId, id_text};
use crate::names::PathId;

/// The public members of `System.Object`, which FCS's member lookup finds on
/// a receiver of unknown type before it consults the label table (its
/// protected `Finalize` and `MemberwiseClone` it does not: the label wins
/// there). `ReferenceEquals` is static, and found all the same: FCS reports
/// it as no instance method.
const OBJECT_MEMBERS: [&str; 5] = [
    "Equals",
    "GetHashCode",
    "GetType",
    "ReferenceEquals",
    "ToString",
];

/// One label in one container's part of the table.
#[derive(Debug, Clone)]
struct LabelEntry {
    /// The label, or `None` for an entry that answers every label: a record
    /// spread's, whose copied labels the walk does not read.
    name: Option<String>,
    label: FieldLabel,
    /// Where the label entered this container's scope.
    pos: u32,
    /// Whether FCS certainly adds the label here.
    certain: bool,
}

/// The file's additions to FCS's record-label table, by the container each
/// was made in, in walk order.
#[derive(Debug, Default)]
pub(super) struct LabelTable {
    by_container: HashMap<PathId, Vec<LabelEntry>>,
    /// Every label any entry carries: a use of any other label has no
    /// answer to look for, unless some entry answers every label
    /// ([`Self::any_label`]).
    names: HashSet<String>,
    /// Whether an entry answers every label (a record spread's).
    any_label: bool,
    /// How many type definitions' member bodies the walk is inside.
    in_type_bodies: usize,
}

impl LabelTable {
    fn push(&mut self, container: PathId, entry: LabelEntry) {
        match &entry.name {
            Some(name) => {
                self.names.insert(name.clone());
            }
            None => self.any_label = true,
        }
        self.by_container.entry(container).or_default().push(entry);
    }
}

impl Resolver<'_> {
    /// Enter the labels of `defn`, a type of the group starting at
    /// `group_pos` whose binder is `record`, into the current container, if
    /// it is a record.
    pub(super) fn define_record_labels(
        &mut self,
        defn: &TypeDefn,
        record: DefId,
        arity: usize,
        group_pos: u32,
    ) {
        let Some(TypeDefnRepr::Record(repr)) = defn.repr() else {
            return;
        };
        let certain = match self.require_qualified_access(defn.attributes()) {
            RequireQualifiedAccess::Certain => return,
            RequireQualifiedAccess::CertainlyNot => true,
            RequireQualifiedAccess::Unknown { .. } => false,
        };
        // A spread (`{ ...T; F: int }`) copies `T`'s fields, which the walk
        // does not read: the record may declare any label, and a later spread
        // may replace an explicit field of the same name. So every entry it
        // makes declines, and one more answers every label.
        let spread = repr.items().find_map(|item| match item {
            RecordReprItem::Spread(s) => Some(s.syntax().text_range()),
            RecordReprItem::Field(_) => None,
        });
        let certain = certain && spread.is_none();
        let fields: Vec<(String, TextRange)> = repr
            .fields()
            .filter_map(|f| f.ident())
            .map(|tok| (id_text(&tok).to_string(), tok.fcs_range()))
            .collect();
        let container = self.lexical.container_path.id();
        for (name, field) in &fields {
            let twice = fields.iter().filter(|(n, _)| n == name).count() > 1;
            self.labels.push(
                container,
                LabelEntry {
                    name: Some(name.clone()),
                    label: FieldLabel {
                        record,
                        arity,
                        field: *field,
                    },
                    pos: group_pos,
                    certain: certain && !twice,
                },
            );
        }
        if let Some(spread) = spread {
            self.labels.push(
                container,
                LabelEntry {
                    name: None,
                    label: FieldLabel {
                        record,
                        arity,
                        field: spread,
                    },
                    pos: group_pos,
                    certain: false,
                },
            );
        }
    }

    /// Before the walk leaves `nm`, whose body's container is `inner`: if it
    /// may be `[<AutoOpen>]`, copy its entries into the enclosing container,
    /// `outer`, as entries that decline (see the [module docs](self)).
    pub(super) fn auto_open_record_labels(
        &mut self,
        nm: &NestedModuleDecl,
        inner: PathId,
        outer: PathId,
    ) {
        if !self.may_auto_open(nm.attributes()) {
            return;
        }
        let pos = u32::from(nm.syntax().text_range().end());
        let copies: Vec<LabelEntry> = self
            .labels
            .by_container
            .get(&inner)
            .into_iter()
            .flatten()
            .map(|e| LabelEntry {
                pos,
                certain: false,
                ..e.clone()
            })
            .collect();
        for entry in copies {
            self.labels.push(outer, entry);
        }
    }

    /// Walk a type definition's member bodies (`walk`), where FCS reads the
    /// enclosing record's labels ahead of the table, so nothing answers.
    pub(super) fn in_type_bodies(&mut self, walk: impl FnOnce(&mut Self)) {
        self.labels.in_type_bodies += 1;
        walk(self);
        self.labels.in_type_bodies -= 1;
    }

    /// Record what the table answers, here, at each of `segments`: labels
    /// after a receiver, whose type the walk does not know.
    pub(super) fn record_field_labels(&mut self, segments: &[SyntaxToken]) {
        for seg in segments {
            let name = id_text(seg);
            if !self.labels.any_label && !self.labels.names.contains(&*name) {
                continue;
            }
            if let Some(label) = self.field_label(&name) {
                self.out.field_labels.insert(
                    seg.fcs_range(),
                    FieldLabelEntry {
                        name: name.to_string(),
                        label,
                    },
                );
            }
        }
    }

    /// The record field the table's head names for `name` here, when the
    /// file's own additions decide it.
    fn field_label(&self, name: &str) -> Option<FieldLabel> {
        if self.scope.recursive_module_active
            || self.labels.in_type_bodies > 0
            || OBJECT_MEMBERS.contains(&name)
        {
            return None;
        }
        let block_start = self.index.block_starts.last().copied().unwrap_or(0);
        for k in (0..=self.lexical.container_path.len()).rev() {
            let Some(entry) = self
                .labels
                .by_container
                .get(&self.lexical.container_path.prefix_id(k))
                .and_then(|entries| {
                    entries
                        .iter()
                        .rev()
                        .find(|e| e.name.as_deref().is_none_or(|n| n == name))
                })
            else {
                continue;
            };
            let decided = entry.certain
                && k >= self.enclosing_namespace().len()
                && entry.pos >= block_start
                && self.scope.latest_open_pos <= entry.pos;
            return decided.then_some(entry.label);
        }
        None
    }
}

/// The record expressions whose value is `expr`'s, which FCS checks against
/// the type it expects of `expr`: through parentheses, a `let`'s body, a
/// sequence's last expression (not `e1 then e2`'s), and each branch of an `if` with an `else` and
/// of a `match`. Any other expression gives its parts types of their own.
fn result_records(expr: &Expr, out: &mut Vec<RecordExpr>) {
    match expr {
        Expr::Record(r) => out.push(r.clone()),
        Expr::Paren(p) => {
            if let Some(inner) = p.inner() {
                result_records(&inner, out);
            }
        }
        Expr::LetOrUse(l) if !l.is_bang() => {
            if let Some(body) = l.body() {
                result_records(&body, out);
            }
        }
        // `e1 then e2` is `e1`'s value, and only a constructor's: declined.
        Expr::Sequential(s)
            if !s
                .syntax()
                .children_with_tokens()
                .any(|el| el.kind() == SyntaxKind::THEN_TOK) =>
        {
            if let Some(last) = s.statements().last() {
                result_records(&last, out);
            }
        }
        Expr::IfThenElse(i) if i.has_else() => {
            for branch in [i.then_branch(), i.else_branch()].into_iter().flatten() {
                result_records(&branch, out);
            }
        }
        Expr::Match(m) => {
            for result in m.clauses().filter_map(|c| c.result()) {
                result_records(&result, out);
            }
        }
        _ => {}
    }
}

/// The in-file type a written type names when it is that type alone and
/// unapplied (`R`, `(R)`), read from what the walk recorded at its name. A
/// type that contains it (`R list`, `R * int`) is not it, and nor is an
/// application `R<T>`: FCS checks the arguments with the head, and one it
/// rejects (a name it cannot resolve, a violated constraint) turns the whole
/// annotation into an error type, under which the label table decides.
fn written_type_name(ty: &Type) -> Option<SyntaxToken> {
    match ty {
        Type::LongIdent(t) => t.long_ident()?.idents().last(),
        Type::Paren(t) => written_type_name(&t.inner()?),
        _ => None,
    }
}

impl Resolver<'_> {
    /// Name each single-segment label in a record expression whose type is
    /// written, as FCS's `ResolveFieldPrim` looks a label up in the type it
    /// expects first: the field of that name the type declares
    /// ([`Indexes::type_fields`](crate::resolve::indexes::Indexes::type_fields)).
    ///
    /// The type is written by the return annotation of a `let` or a member
    /// over the binding's [result records](result_records), by `(e : R)` over
    /// `e`'s, or, for a class, by being the braces of its own explicit
    /// constructor `new (…) = { … }`. A record's type is read from the
    /// resolution the walk recorded at the annotation's name, so only a name
    /// the walk resolved to an in-file record or class counts: an
    /// abbreviation, an earlier file's type or an assembly's declines. The
    /// braces decline whole for `inherit`, a spread (`{ ...e; … }`), a
    /// dotted label, or a label the type does not declare.
    ///
    /// Run once the walk is done, over the whole file, so every annotation's
    /// resolution is recorded; braces in a part of the file the walk does not
    /// walk ([`OpaqueRegion`]) name nothing.
    pub(super) fn record_written_type_labels(&mut self, root: &SyntaxNode) {
        let mut found: Vec<(RecordExpr, SyntaxToken, FieldOwner)> = Vec::new();
        for node in root.descendants() {
            let (annotation, body, owner) = if let Some(b) = Binding::cast(node.clone()) {
                // A `let!` annotates the value the computation yields, not
                // the expression bound.
                if node
                    .parent()
                    .and_then(LetOrUseExpr::cast)
                    .is_some_and(|l| l.is_bang())
                {
                    continue;
                }
                let Some(name) = b.return_type().as_ref().and_then(written_type_name) else {
                    continue;
                };
                (name, b.expr(), FieldOwner::Record)
            } else if let Some(t) = TypedExpr::cast(node.clone()) {
                let Some(name) = t.ty().as_ref().and_then(written_type_name) else {
                    continue;
                };
                (name, t.expr(), FieldOwner::Record)
            } else if let Some(m) = MemberMethod::cast(node.clone())
                && m.leading_keyword() == MemberLeading::New
            {
                let Some(name) = node
                    .ancestors()
                    .find_map(TypeDefn::cast)
                    .and_then(|d| d.long_id())
                    .and_then(|li| li.idents().last())
                else {
                    continue;
                };
                // The braces themselves, through parentheses.
                let mut body = m.binding().and_then(|b| b.expr());
                while let Some(Expr::Paren(p)) = &body {
                    body = p.inner();
                }
                if !matches!(body, Some(Expr::Record(_))) {
                    continue;
                }
                (name, body, FieldOwner::Class)
            } else {
                continue;
            };
            let mut records = Vec::new();
            if let Some(body) = &body {
                result_records(body, &mut records);
            }
            found.extend(records.into_iter().map(|r| (r, annotation.clone(), owner)));
        }
        for (record, name, owner) in found {
            // A part of the file the walk does not walk (a declaration FCS
            // drops) is one where FCS answers nothing.
            let span = record.syntax().text_range();
            let opaque = self.out.opaque_regions.iter().any(|region| match region {
                OpaqueRegion::WholeFile => true,
                OpaqueRegion::Range(r) => r.contains_range(span),
            });
            if opaque {
                continue;
            }
            let Some(Resolution::Local(ty)) = self.out.resolutions.get(&name.fcs_range()).copied()
            else {
                continue;
            };
            let Some(fields) = self.index.type_fields.get(&ty).filter(|f| f.of == owner) else {
                continue;
            };
            if record.inherit().is_some() {
                continue;
            }
            let mut labels = Vec::new();
            for item in record.items() {
                let RecordExprItem::Field(field) = item else {
                    labels.clear();
                    break;
                };
                let idents: Vec<SyntaxToken> = field
                    .field_name()
                    .map(|li| li.idents().collect())
                    .unwrap_or_default();
                let [label] = idents.as_slice() else {
                    labels.clear();
                    break;
                };
                labels.push(label.clone());
            }
            // Braces holding a label the type does not declare are ill-typed,
            // and decline whole.
            let resolved: Option<Vec<(TextRange, DefId)>> = labels
                .iter()
                .map(|label| {
                    fields
                        .by_name
                        .get(&*id_text(label))
                        .map(|&field| (label.fcs_range(), field))
                })
                .collect();
            let resolved = resolved.unwrap_or_default();
            for (range, field) in resolved {
                self.record(range, Resolution::Local(field));
            }
        }
    }
}
