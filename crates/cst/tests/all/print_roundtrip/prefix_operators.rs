//! What the lowering makes of a prefix operator's application, pinned as the
//! wrong answer it is (#1561).
//!
//! The tree has no prefix application, so [`super::lower`] reads `-p` as
//! `(-) p`, the application of the operator's function value, and the printer
//! writes that. F#'s grammar renames some operators in prefix position: `-p`
//! applies `~-`, and `(-) p` applies the infix `-` to one argument. For those
//! the printing is a different program. An operator that is only ever prefix
//! (one led by `!`, or a run of `~`) has one name, and `(!) p` is `!p`.
//!
//! The parse-level round trip cannot see the difference, as the printing
//! parses to the tree that was printed. FCS's checker can: each cell here is
//! a file that defines an operator at `int`, in prefix form and, where the
//! infix form is another operator, in that form too, and applies it prefix
//! where an `int` is needed. The checker accepts every cell as written, at
//! every version. What it reports of each cell's printing is pinned by
//! [`Operator::printing`].

use borzoi_print::print_impl_file;
use borzoi_print::version::{
    Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_standalone_errors;
use super::lower::lower_file_strict;
use crate::common::normalised_ast::{
    NormalisedDecl, NormalisedExpr, NormalisedRoot, normalise_parse,
};

/// FS0001, a type mismatch.
const TYPE_MISMATCH: i64 = 1;

/// What FCS's checker makes of a cell's printing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Printing {
    /// It accepts the printing, which applies the operator the cell applies.
    SameProgram,
    /// It reports FS0001, once or more, and nothing else: the printing
    /// applies the infix operator to one argument, a function where the cell
    /// needs an `int`.
    PartialInfixApplication,
}

/// A prefix operator FCS accepts before an operand.
struct Operator {
    /// The operator as it is applied: `-`.
    spelling: &'static str,
    /// The name its prefix form is defined by: `~-`.
    prefix_name: &'static str,
}

/// Every operator FCS's `IsValidPrefixOperatorUse` names that its grammar
/// builds an application for (`&` and `&&` are address-of), and the two
/// families it accepts by their first character, a few of each.
const OPERATORS: &[Operator] = &[
    Operator::renamed("-", "~-"),
    Operator::renamed("+", "~+"),
    Operator::renamed("-.", "~-."),
    Operator::renamed("+.", "~+."),
    Operator::renamed("?+", "~?+"),
    Operator::renamed("?-", "~?-"),
    Operator::renamed("%", "~%"),
    Operator::renamed("%%", "~%%"),
    Operator::prefix_only("!"),
    Operator::prefix_only("!!"),
    Operator::prefix_only("!+"),
    Operator::prefix_only("~~"),
    Operator::prefix_only("~~~"),
];

impl Operator {
    /// An operator the grammar renames in prefix position.
    const fn renamed(spelling: &'static str, prefix_name: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name,
        }
    }

    /// An operator that is only ever prefix, and has the one name.
    const fn prefix_only(spelling: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name: spelling,
        }
    }

    /// Whether the infix operator of this spelling is another operator.
    fn is_renamed(&self) -> bool {
        self.spelling != self.prefix_name
    }

    /// The cell: the operator defined at `int`, and applied prefix where an
    /// `int` is needed.
    fn cell(&self) -> String {
        let Operator {
            spelling,
            prefix_name,
        } = self;
        let infix = if self.is_renamed() {
            format!("let ({spelling}) (a: int) (b: int) = a\n")
        } else {
            String::new()
        };
        format!(
            "let ({prefix_name}) (a: int) = a\n\
             {infix}\
             let need (a: int) = a\n\
             let p = 1\n\
             let x = need ({spelling}p)\n"
        )
    }

    /// What FCS's checker makes of the cell's printing: the known wrong
    /// answer, for an operator the grammar renames.
    fn printing(&self) -> Printing {
        if self.is_renamed() {
            Printing::PartialInfixApplication
        } else {
            Printing::SameProgram
        }
    }
}

/// The right-hand side of `root`'s last declaration, a `let` of one binding.
fn last_right_hand_side(root: &NormalisedRoot) -> &NormalisedExpr {
    let NormalisedRoot::Impl(file) = root else {
        panic!("not an implementation file: {root:?}");
    };
    let [module] = file.modules.as_slice() else {
        panic!("not one module: {root:?}");
    };
    let Some(NormalisedDecl::Let { bindings, .. }) = module.decls.last() else {
        panic!("the last declaration is not a let: {root:?}");
    };
    let [binding] = bindings.as_slice() else {
        panic!("not one binding: {root:?}");
    };
    &binding.expr
}

/// Every cell at `V`: it checks as written, it lowers, and FCS's checker
/// makes of its printing what [`Operator::printing`] pins.
fn printings_at<V: Version>() {
    let lang = V::LANGUAGE;
    for operator in OPERATORS {
        let cell = operator.cell();
        assert_eq!(
            check_standalone_errors(&cell, lang),
            Vec::new(),
            "FCS's checker rejects the cell as written at {lang}:\n{cell}"
        );
        let parse = borzoi_cst::parser::parse(&cell);
        assert!(parse.errors.is_empty(), "{cell:?}: {:?}", parse.errors);
        let root = normalise_parse(&parse);
        // The cell reaches the lowering's reading of a prefix application.
        assert_eq!(
            last_right_hand_side(&root),
            &NormalisedExpr::App {
                is_atomic: false,
                is_infix: false,
                bracket_indexer: false,
                func: Box::new(NormalisedExpr::Ident("need".to_string())),
                arg: Box::new(NormalisedExpr::Paren(Box::new(NormalisedExpr::PrefixApp {
                    op: operator.spelling.to_string(),
                    arg: Box::new(NormalisedExpr::Ident("p".to_string())),
                }))),
            },
            "{cell}"
        );
        let tree = lower_file_strict::<V>(&root)
            .unwrap_or_else(|why| panic!("the cell does not lower at {lang}: {why:?}\n{cell}"));
        let printed = print_impl_file(&tree);
        let codes: Vec<i64> = check_standalone_errors(&printed, lang)
            .into_iter()
            .map(|(_, code, _)| code)
            .collect();
        let made = match codes.as_slice() {
            [] => Printing::SameProgram,
            mismatches if mismatches.iter().all(|&code| code == TYPE_MISMATCH) => {
                Printing::PartialInfixApplication
            }
            other => panic!(
                "FCS's checker reports {other:?} of the printing at {lang}:\n{printed}--- of ---\n{cell}"
            ),
        };
        assert_eq!(
            made,
            operator.printing(),
            "the printing of `{}p` at {lang}:\n{printed}--- of ---\n{cell}",
            operator.spelling,
        );
    }
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn a_renamed_prefix_operator_prints_as_its_infix_operator() {
                printings_at::<$version>();
            }
        }
    )*};
}

per_version! {
    v4_6: V4_6;
    v4_7: V4_7;
    v5_0: V5_0;
    v6_0: V6_0;
    v7_0: V7_0;
    v8_0: V8_0;
    v9_0: V9_0;
    v10_0: V10_0;
    v11_0: V11_0;
    preview: Preview;
}
