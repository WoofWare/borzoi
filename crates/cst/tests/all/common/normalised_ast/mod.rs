//! Shared AST shape for the parser differential harness.
//!
//! Both `fcs-dump ast` output (System.Text.Json `AdjacentTag` encoding of
//! FCS's `ParsedInput`) and our own typed AST (rowan-based) get projected to
//! this shape. The diff is then a plain `assert_eq!`. Per `docs/parser-plan.md`
//! D4: the normaliser elides trivia and ranges by default, so any divergence
//! either way is meaningful.
//!
//! Phase 1 only models what we actually produce: implementation files
//! containing an anonymous module whose decls list may hold zero or more
//! constant-integer expression decls.
//!
//! The projection is split into three submodules over a shared [`model`]:
//! [`from_cst`] walks our rowan AST, [`from_fcs`] walks the FCS JSON dump,
//! and [`decode`] holds the literal/interpolation text decoders both share.

mod decode;
pub mod docs;
mod from_cst;
mod from_fcs;
mod model;

pub(in crate::common) use from_fcs::{fcs_component_info_idents, fcs_record_decl_field};

/// Drop the generated index only in the match that lowers a `fun` parameter.
/// Even there, `p as name` supplies a source identifier for the scrutinee.
pub(super) fn canonicalise_scrutinee(
    scrutinee: model::NormalisedExpr,
    pat: &model::NormalisedPat,
) -> model::NormalisedExpr {
    if let model::NormalisedPat::As { rhs, .. } = pat
        && matches!(rhs.under_access(), model::NormalisedPat::Named(_))
    {
        return scrutinee;
    }
    match scrutinee {
        model::NormalisedExpr::Ident(name) => {
            model::NormalisedExpr::Ident(decode::canonicalise_synth_arg(&name))
        }
        other => other,
    }
}

// Each test binary pulls `common` in via `mod common;` and exercises a
// different subset of this surface, so a re-export unused by one binary is
// expected (mirrors the parent module's `#![allow(dead_code)]`). `dead_code`
// doesn't cover re-exports, hence the `unused_imports` allow here too.
#[allow(unused_imports)]
pub use self::{
    decode::{
        GLOBAL_KEYWORD, collapse_interp_brace_digraphs, collapse_triple_interp_brace_digraphs,
    },
    from_cst::{
        fun_body_scaffold, impl_decl_unit, impl_module_header, normalise_const_lit,
        normalise_parse, sig_decl_unit, sig_module_header,
    },
    from_fcs::{
        fcs_impl_decl_unit, fcs_impl_module_header, fcs_sig_decl_unit, fcs_sig_module_header,
        is_adjacent_list_app, is_setter_first, normalise_fcs_dump,
    },
    model::*,
};
