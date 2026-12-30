//! Choose the F# version that the generated file must support.
//!
//! For example, F# 8 introduced `_.Length` as shorthand for
//! `fun x -> x.Length`. To build this expression, you must supply the
//! [`Available`] value for [`Version::AccessorFunctionShorthand`].
//!
//! ```
//! use borzoi_print::names::{Ident, LongIdent};
//! use borzoi_print::tree::Expr;
//! use borzoi_print::version::{Available, V8_0};
//!
//! let length = Expr::<V8_0>::DotLambda {
//!     gate: Available,
//!     path: LongIdent::single(Ident::new("Length").unwrap()),
//! };
//! ```
//!
//! If you change the version to [`V7_0`], the `gate` field requires
//! [`Unavailable`], a type with no values. Rust rejects the expression.
//!
//! ```compile_fail,E0308
//! use borzoi_print::names::{Ident, LongIdent};
//! use borzoi_print::tree::Expr;
//! use borzoi_print::version::{Available, V7_0};
//!
//! let length = Expr::<V7_0>::DotLambda {
//!     gate: Available,
//!     path: LongIdent::single(Ident::new("Length").unwrap()),
//! };
//! ```
//!
//! If the version comes from a project's `<LangVersion>` setting, match
//! on [`LanguageVersion`] to select the type argument for a function
//! generic over `V: Version`. Inside that function you can use
//! `V::AccessorFunctionShorthand::WITNESS` to decide whether to build the
//! shorthand or fall back to an explicit lambda.

use std::fmt::Debug;
use std::hash::Hash;

pub use borzoi_cst::language_version::{LanguageFeature, LanguageVersion};

/// Supply this value in a `gate` field when the target version supports the feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Available;

/// A feature the selected version lacks. This type has no values, so you
/// can't build a node that requires the feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unavailable {}

mod sealed {
    pub trait Sealed {}
}

/// Indicates whether a language feature is [`Available`] or [`Unavailable`].
pub trait Gate:
    sealed::Sealed + Debug + Clone + Copy + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// `Some(Available)` if you can use this feature, or `None` otherwise.
    const WITNESS: Option<Self>;
}

impl sealed::Sealed for Available {}
impl Gate for Available {
    const WITNESS: Option<Self> = Some(Available);
}

impl sealed::Sealed for Unavailable {}
impl Gate for Unavailable {
    const WITNESS: Option<Self> = None;
}

/// A type that represents one F# language version. Each associated type
/// tells you whether that version supports the corresponding feature.
pub trait Version:
    sealed::Sealed + Debug + Clone + Copy + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// The version this type stands for.
    const LANGUAGE: LanguageVersion;

    /// The features this crate checks and whether this version supports each one.
    const GATES: &'static [(LanguageFeature, bool)];

    /// `_.Member`, a lambda reading a member of its argument (F# 8).
    type AccessorFunctionShorthand: Gate;

    /// Bind several results together with `let! … and! …` (F# 5).
    type AndBang: Gate;

    /// `while!` in a computation expression (F# 8).
    type WhileBang: Gate;

    /// Omit `yield` when a statement contributes an element to a collection (F# 4.7).
    type ImplicitYield: Gate;

    /// Use `try … with` in a list, array or sequence comprehension (F# 8).
    type TryWithInSeqExpression: Gate;

    /// Discard the name of a resource with `use! _ = e` (F# 10).
    type UseBangBindingValueDiscard: Gate;

    /// Put a pattern other than a variable on the right of `as` (F# 6).
    type NonVariablePatternsToRightOfAsPatterns: Gate;

    /// `member _.M`, an instance member that does not name its instance
    /// (F# 4.7).
    type SingleUnderscorePattern: Gate;
}

macro_rules! versions {
    ($(
        $(#[$doc:meta])*
        $name:ident: available [$($available:ident),*] unavailable [$($unavailable:ident),*];
    )*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {}

        impl sealed::Sealed for $name {}

        impl Version for $name {
            const LANGUAGE: LanguageVersion = LanguageVersion::$name;
            const GATES: &'static [(LanguageFeature, bool)] = &[
                $((LanguageFeature::$available, true),)*
                $((LanguageFeature::$unavailable, false),)*
            ];
            $(type $available = Available;)*
            $(type $unavailable = Unavailable;)*
        }
    )*};
}

versions! {
    /// F# 4.6, the oldest version `borzoi-cst` parses.
    V4_6:
        available []
        unavailable [AccessorFunctionShorthand, AndBang, WhileBang, ImplicitYield, TryWithInSeqExpression, UseBangBindingValueDiscard, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern];
    /// F# 4.7.
    V4_7:
        available [ImplicitYield, SingleUnderscorePattern]
        unavailable [AccessorFunctionShorthand, AndBang, WhileBang, TryWithInSeqExpression, UseBangBindingValueDiscard, NonVariablePatternsToRightOfAsPatterns];
    /// F# 5.0.
    V5_0:
        available [AndBang, ImplicitYield, SingleUnderscorePattern]
        unavailable [AccessorFunctionShorthand, WhileBang, TryWithInSeqExpression, UseBangBindingValueDiscard, NonVariablePatternsToRightOfAsPatterns];
    /// F# 6.0.
    V6_0:
        available [AndBang, ImplicitYield, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [AccessorFunctionShorthand, WhileBang, TryWithInSeqExpression, UseBangBindingValueDiscard];
    /// F# 7.0.
    V7_0:
        available [AndBang, ImplicitYield, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [AccessorFunctionShorthand, WhileBang, TryWithInSeqExpression, UseBangBindingValueDiscard];
    /// F# 8.0.
    V8_0:
        available [AccessorFunctionShorthand, AndBang, WhileBang, ImplicitYield, TryWithInSeqExpression, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [UseBangBindingValueDiscard];
    /// F# 9.0.
    V9_0:
        available [AccessorFunctionShorthand, AndBang, WhileBang, ImplicitYield, TryWithInSeqExpression, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [UseBangBindingValueDiscard];
    /// F# 10.0.
    V10_0:
        available [AccessorFunctionShorthand, AndBang, WhileBang, ImplicitYield, TryWithInSeqExpression, UseBangBindingValueDiscard, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [];
    /// F# 11.0, what a project without `<LangVersion>` gets
    /// ([`LanguageVersion::DEFAULT`]).
    V11_0:
        available [AccessorFunctionShorthand, AndBang, WhileBang, ImplicitYield, TryWithInSeqExpression, UseBangBindingValueDiscard, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [];
    /// `<LangVersion>preview</LangVersion>`.
    Preview:
        available [AccessorFunctionShorthand, AndBang, WhileBang, ImplicitYield, TryWithInSeqExpression, UseBangBindingValueDiscard, NonVariablePatternsToRightOfAsPatterns, SingleUnderscorePattern]
        unavailable [];
}

/// The version Borzoi uses when a project omits `<LangVersion>`.
pub type DefaultVersion = V11_0;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    /// Lists the features and their availability according to the associated types.
    fn witnesses<V: Version>() -> [(LanguageFeature, bool); 8] {
        [
            (
                LanguageFeature::AccessorFunctionShorthand,
                V::AccessorFunctionShorthand::WITNESS.is_some(),
            ),
            (LanguageFeature::AndBang, V::AndBang::WITNESS.is_some()),
            (LanguageFeature::WhileBang, V::WhileBang::WITNESS.is_some()),
            (
                LanguageFeature::ImplicitYield,
                V::ImplicitYield::WITNESS.is_some(),
            ),
            (
                LanguageFeature::TryWithInSeqExpression,
                V::TryWithInSeqExpression::WITNESS.is_some(),
            ),
            (
                LanguageFeature::UseBangBindingValueDiscard,
                V::UseBangBindingValueDiscard::WITNESS.is_some(),
            ),
            (
                LanguageFeature::NonVariablePatternsToRightOfAsPatterns,
                V::NonVariablePatternsToRightOfAsPatterns::WITNESS.is_some(),
            ),
            (
                LanguageFeature::SingleUnderscorePattern,
                V::SingleUnderscorePattern::WITNESS.is_some(),
            ),
        ]
    }

    /// Checks that each feature appears once and agrees with the parser's table.
    fn gates_match_the_feature_table<V: Version>() {
        let at = V::LANGUAGE;
        let witnesses = witnesses::<V>();
        let by_feature: HashMap<LanguageFeature, bool> = witnesses.into_iter().collect();
        assert_eq!(
            by_feature.len(),
            witnesses.len(),
            "the witness list repeats a feature"
        );
        for (feature, available) in witnesses {
            assert_eq!(
                available,
                at.supports(feature),
                "availability of {feature:?} in {at:?}"
            );
        }
        let listed: HashSet<LanguageFeature> = V::GATES.iter().map(|&(f, _)| f).collect();
        assert_eq!(
            listed.len(),
            V::GATES.len(),
            "duplicate feature in {at:?}::GATES: {:?}",
            V::GATES
        );
        assert_eq!(
            listed.len(),
            witnesses.len(),
            "{at:?}::GATES lists {} features but Version declares {}: {:?}",
            listed.len(),
            witnesses.len(),
            V::GATES
        );
        for &(feature, available) in V::GATES {
            assert_eq!(
                Some(&available),
                by_feature.get(&feature),
                "availability of {feature:?} in {at:?}::GATES"
            );
        }
    }

    #[test]
    fn gates_match_the_feature_table_for_every_version() {
        gates_match_the_feature_table::<V4_6>();
        gates_match_the_feature_table::<V4_7>();
        gates_match_the_feature_table::<V5_0>();
        gates_match_the_feature_table::<V6_0>();
        gates_match_the_feature_table::<V7_0>();
        gates_match_the_feature_table::<V8_0>();
        gates_match_the_feature_table::<V9_0>();
        gates_match_the_feature_table::<V10_0>();
        gates_match_the_feature_table::<V11_0>();
        gates_match_the_feature_table::<Preview>();
    }

    #[test]
    fn every_version_has_a_marker() {
        let markers = [
            V4_6::LANGUAGE,
            V4_7::LANGUAGE,
            V5_0::LANGUAGE,
            V6_0::LANGUAGE,
            V7_0::LANGUAGE,
            V8_0::LANGUAGE,
            V9_0::LANGUAGE,
            V10_0::LANGUAGE,
            V11_0::LANGUAGE,
        ];
        assert_eq!(markers, LanguageVersion::NUMBERED);
        assert_eq!(Preview::LANGUAGE, LanguageVersion::Preview);
        assert_eq!(DefaultVersion::LANGUAGE, LanguageVersion::DEFAULT);
    }

    #[test]
    fn shorthand_becomes_available_in_fsharp_8() {
        assert_eq!(
            <V8_0 as Version>::AccessorFunctionShorthand::WITNESS,
            Some(Available)
        );
        assert_eq!(<V7_0 as Version>::AccessorFunctionShorthand::WITNESS, None);
    }

    #[test]
    fn an_unavailable_gate_has_no_values() {
        fn impossible(gate: Unavailable) -> std::convert::Infallible {
            // This match compiles only if there are no possible values.
            match gate {}
        }
        let below_its_version: fn(
            <V7_0 as Version>::AccessorFunctionShorthand,
        ) -> std::convert::Infallible = impossible;
        let _ = below_its_version;
    }
}
