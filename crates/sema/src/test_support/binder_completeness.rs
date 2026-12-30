//! Check whether the resolver noticed every binding the F# compiler service
//! (FCS) reports.
//!
//! Suppose a function parameter hides a module value of the same name. If the
//! resolver misses the parameter, it might send a reference in the function
//! body to the module value. A test that checks only uses would miss the
//! problem when the parameter happens to be unused.
//!
//! [`unmodelled_binders`] finds declarations the resolver missed.
//! [`commits_behind_unmodelled_binders`] checks for incorrect answers at
//! references to those declarations.

use std::fmt;

use borzoi_cst::syntax::{SyntaxKind, SyntaxNode};
use borzoi_cst::syntax::{TextRange, TextSize};

use crate::hash::HashMap;
use crate::{Resolution, ResolvedFile};

/// A kind of declaration that an unqualified name can refer to. Members, record
/// fields and enum cases use a different lookup and aren't included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OracleBinderClass {
    /// A parameter, pattern variable, local or module-level binding, or self
    /// identifier.
    Value,
    /// A union case or exception constructor.
    UnionCase,
    /// A named case in an active pattern.
    ActivePatternCase,
    /// A type parameter.
    TypeParameter,
    /// A type definition.
    Type,
}

impl OracleBinderClass {
    /// Classify an FCS record using its symbol kind and, for a value, its value
    /// kind. A `None` result can mean the record is irrelevant or FCS didn't
    /// classify the value. Use [`is_unclassified_value`] to count the latter
    /// separately.
    pub fn of_symbol_kind(symbol_kind: Option<&str>, value_kind: Option<&str>) -> Option<Self> {
        match symbol_kind? {
            "member" => match value_kind? {
                "local" | "module" => Some(Self::Value),
                _ => None,
            },
            "unioncase" => Some(Self::UnionCase),
            "activepatterncase" => Some(Self::ActivePatternCase),
            "genericparameter" => Some(Self::TypeParameter),
            "type" => Some(Self::Type),
            _ => None,
        }
    }
}

/// Did FCS report a value without saying whether it was local, module-level or
/// a member? Count these records even when
/// [`OracleBinderClass::of_symbol_kind`] returns `None`.
pub fn is_unclassified_value(symbol_kind: Option<&str>, value_kind: Option<&str>) -> bool {
    symbol_kind == Some("member") && !matches!(value_kind, Some("local" | "module" | "member"))
}

/// An occurrence reported by FCS, with the information needed to identify a
/// binding in this file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleBinder {
    /// FCS's display name for the symbol.
    pub name: String,
    /// The defining occurrence's span in the checked file.
    pub range: TextRange,
    /// What kind of declaration this occurrence refers to.
    pub class: OracleBinderClass,
    /// Did the compiler supply the binding, for example a generated `_arg1`?
    /// Such bindings can still hide names.
    pub compiler_generated: bool,
    /// Where the oracle says the symbol is declared, when in the checked file.
    pub decl: Option<TextRange>,
}

impl OracleBinder {
    /// Does this occurrence declare a usable name here? FCS can mark other
    /// occurrences as definitions, for example `Expr` in `type Expr with`, even
    /// though the type is defined elsewhere. The wildcard `_` also introduces
    /// no usable name.
    pub fn introduces_a_name(&self) -> bool {
        self.decl == Some(self.range) && self.name != "_"
    }

    /// Return this record and, when it refers to a different declaration in
    /// this file, a record for that declaration too. This lets a use reveal a
    /// binding that FCS didn't report separately.
    ///
    /// For compiler-generated values, return only the original record. Their
    /// declaration positions can point at unrelated syntax.
    pub fn witnessed(self) -> impl Iterator<Item = OracleBinder> {
        let declared = (!self.compiler_generated)
            .then_some(self.decl)
            .flatten()
            .filter(|d| *d != self.range)
            .map(|d| OracleBinder {
                name: self.name.clone(),
                range: d,
                class: self.class,
                compiler_generated: false,
                decl: Some(d),
            });
        std::iter::once(self).chain(declared)
    }
}

/// A label for grouping bindings by their surrounding syntax. It records the
/// innermost node and up to two enclosing nodes that aren't patterns. Multiple
/// bindings can share a label.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BinderSite(pub String);

impl fmt::Display for BinderSite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A binding reported by FCS that the resolver neither recorded nor marked as
/// uncertain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmodelledBinder {
    /// The display name from FCS.
    pub name: String,
    /// Where the binding was introduced.
    pub range: TextRange,
    /// What kind of declaration FCS found.
    pub class: OracleBinderClass,
    /// Whether the compiler generated the binding.
    pub compiler_generated: bool,
    /// The surrounding syntax, for grouping failures.
    pub site: BinderSite,
}

/// How the resolver accounts for a binding reported by FCS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinderVerdict {
    /// The resolver recorded a definition at this exact range.
    Interned,
    /// The resolver withholds answers for references that this binding could
    /// capture.
    Opaque,
    /// The resolver has no record of the binding or of a reason to withhold
    /// answers here.
    Unmodelled,
}

/// Check how the resolver accounts for this binding.
pub fn binder_verdict(rf: &ResolvedFile, binder: &OracleBinder) -> BinderVerdict {
    if rf.defs().any(|d| d.range == binder.range) {
        BinderVerdict::Interned
    } else if rf.opaque_binders().contains(&binder.range)
        || rf.in_opaque_region(binder.range)
        || ResolvedFile::declines_everywhere(&binder.name)
    {
        BinderVerdict::Opaque
    } else {
        BinderVerdict::Unmodelled
    }
}

/// The node directly holding the token the binder at `range` starts with.
fn binder_leaf(root: &SyntaxNode, range: TextRange) -> Option<SyntaxNode> {
    root.token_at_offset(range.start().min(root.text_range().end()))
        .right_biased()?
        .parent()
}

/// List the bindings FCS reported that the resolver missed, in source order.
pub fn unmodelled_binders(
    rf: &ResolvedFile,
    root: &SyntaxNode,
    oracle: &[OracleBinder],
) -> Vec<UnmodelledBinder> {
    let mut out: Vec<UnmodelledBinder> = oracle
        .iter()
        .filter(|b| b.introduces_a_name())
        .filter(|b| binder_verdict(rf, b) == BinderVerdict::Unmodelled)
        .map(|b| UnmodelledBinder {
            name: b.name.clone(),
            range: b.range,
            class: b.class,
            compiler_generated: b.compiler_generated,
            site: binder_site(root, b.range),
        })
        .collect();
    out.sort_by_key(|b| (b.range.start(), b.range.end()));
    out.dedup_by_key(|b| b.range);
    out
}

/// A reference reported by FCS and the location of its declaration, if it's in
/// this file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OracleUse {
    /// Where FCS found the reference.
    pub range: TextRange,
    /// `None` for a declaration outside the checked file.
    pub decl: Option<TextRange>,
}

/// A reference the resolver answered even though it missed the declaration FCS
/// selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitBehindUnmodelled {
    /// The missing declaration.
    pub binder: UnmodelledBinder,
    /// Where the reference occurred.
    pub use_range: TextRange,
    /// The resolver's answer at that reference.
    pub committed: Resolution,
}

/// Find references to missing declarations where the resolver chose a different
/// target. FCS supplies the link from each reference to its declaration, so the
/// check respects shadowing inside nested scopes.
pub fn commits_behind_unmodelled_binders(
    rf: &ResolvedFile,
    unmodelled: &[UnmodelledBinder],
    uses: &[OracleUse],
) -> Vec<CommitBehindUnmodelled> {
    let by_range: HashMap<TextRange, &UnmodelledBinder> =
        unmodelled.iter().map(|b| (b.range, b)).collect();
    let mut out = Vec::new();
    for u in uses {
        let Some(binder) = u.decl.and_then(|d| by_range.get(&d)) else {
            continue;
        };
        if u.range == binder.range {
            continue;
        }
        if let Some(
            res @ (Resolution::Local(_)
            | Resolution::Item(_)
            | Resolution::Entity(_)
            | Resolution::Member { .. }),
        ) = rf.resolution_at(u.range)
        {
            out.push(CommitBehindUnmodelled {
                binder: (*binder).clone(),
                use_range: u.range,
                committed: res,
            });
        }
    }
    out
}

/// The [`BinderSite`] of the binder spanning `range`.
pub fn binder_site(root: &SyntaxNode, range: TextRange) -> BinderSite {
    let Some(leaf) = binder_leaf(root, range) else {
        return BinderSite("<no token>".to_string());
    };
    let mut label = format!("{:?}", leaf.kind());
    let mut outer = leaf
        .ancestors()
        .skip(1)
        .filter(|n| !is_pattern_glue(n.kind()));
    for _ in 0..2 {
        match outer.next() {
            Some(n) => {
                label.push('<');
                label.push_str(&format!("{:?}", n.kind()));
            }
            None => break,
        }
    }
    BinderSite(label)
}

/// The nodes a binder's site label looks through: pattern structure and the
/// identifier paths inside it, which say how a binder is spelled, not which
/// construct binds it.
fn is_pattern_glue(kind: SyntaxKind) -> bool {
    use SyntaxKind::*;
    matches!(
        kind,
        NAMED_PAT
            | LONG_IDENT_PAT
            | ACTIVE_PAT_NAME
            | NAME_PAT_PAIRS
            | NAME_PAT_PAIR
            | WILDCARD_PAT
            | PAREN_PAT
            | CONST_PAT
            | NULL_PAT
            | TYPED_PAT
            | TUPLE_PAT
            | AS_PAT
            | ARRAY_OR_LIST_PAT
            | RECORD_PAT
            | RECORD_PAT_FIELD
            | IS_INST_PAT
            | LIST_CONS_PAT
            | ANDS_PAT
            | OR_PAT
            | ATTRIB_PAT
            | OPTIONAL_VAL_PAT
            | QUOTE_PAT
            | LONG_IDENT
            | TYPAR_DECL
            | TYPAR_DECLS
    )
}

/// Format `offset` as `line:col` with lines starting at 1 and columns at 0.
pub fn line_col(src: &str, offset: TextSize) -> (usize, usize) {
    let offset = usize::from(offset).min(src.len());
    let before = &src[..offset];
    let line = before.matches('\n').count() + 1;
    let col = before.rfind('\n').map_or(offset, |nl| offset - nl - 1);
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(start: u32, end: u32) -> TextRange {
        TextRange::new(start.into(), end.into())
    }

    fn record(name: &str, at: TextRange, decl: Option<TextRange>, generated: bool) -> OracleBinder {
        OracleBinder {
            name: name.to_string(),
            range: at,
            class: OracleBinderClass::Value,
            compiler_generated: generated,
            decl,
        }
    }

    #[test]
    fn only_a_record_declaring_itself_introduces_a_name() {
        assert!(record("x", range(1, 2), Some(range(1, 2)), false).introduces_a_name());
        // A re-naming of a symbol declared elsewhere: a case built in its own
        // recognizer's body, an augmentation's head.
        assert!(!record("A", range(9, 10), Some(range(1, 2)), false).introduces_a_name());
        assert!(!record("T", range(9, 10), None, false).introduces_a_name());
        // No use can name `_`.
        assert!(!record("_", range(1, 2), Some(range(1, 2)), false).introduces_a_name());
    }

    #[test]
    fn a_use_witnesses_the_binder_it_names_unless_the_compiler_made_it() {
        let declared: Vec<TextRange> = record("x", range(9, 10), Some(range(1, 2)), false)
            .witnessed()
            .filter(OracleBinder::introduces_a_name)
            .map(|b| b.range)
            .collect();
        assert_eq!(declared, vec![range(1, 2)]);
        let generated = record("X", range(9, 10), Some(range(12, 13)), true)
            .witnessed()
            .filter(OracleBinder::introduces_a_name)
            .count();
        assert_eq!(generated, 0);
    }

    #[test]
    fn bare_lookup_classes() {
        let class = OracleBinderClass::of_symbol_kind;
        assert_eq!(
            class(Some("member"), Some("local")),
            Some(OracleBinderClass::Value)
        );
        assert_eq!(
            class(Some("member"), Some("module")),
            Some(OracleBinderClass::Value)
        );
        assert_eq!(class(Some("member"), Some("member")), None);
        assert_eq!(class(Some("field"), None), None);
        assert_eq!(class(Some("module"), None), None);
        assert!(is_unclassified_value(Some("member"), None));
        assert!(!is_unclassified_value(Some("member"), Some("member")));
    }
}
