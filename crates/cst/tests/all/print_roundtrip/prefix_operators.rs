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
//! every version. Three things are pinned of each cell's printing:
//!
//! * **What it is**, at every version ([`Reading`]): FCS's parse of the cell
//!   applies the operator prefix, and its parse of the printing applies the
//!   function value of that operator to that operand. The checker's verdict
//!   alone would not say so: `need (-)` draws the same error as
//!   `need ((-) p)`.
//! * **Whether FCS's checker accepts it**, at every version
//!   ([`Operator::accepted`]). A printing it rejects, of a cell it accepts,
//!   is a different program.
//! * **How its check compares with the cell's**, at the default version
//!   ([`Operator::check_level`], [`super::check_level`]'s comparison): what
//!   each name resolves to, what is defined, and what the typed tree holds
//!   and calls. A printing the checker accepts need not mean what the cell
//!   means (one whose operator resolved to `FSharp.Core`'s, the cell's own
//!   definition printed as something else, draws no error), and this is
//!   what says it does, as far as that comparison sees.
//!
//! `?+` and `?-` are wrong twice over. The tree's operator names hold no `?`,
//! so the lowering reads one that does as a name, which prints in double
//! backticks (#1562): the printing applies a value named `?+`, not the
//! operator's function value.

use std::collections::HashSet;
use std::io::Write as _;

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_print::print_impl_file;
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::check::check_standalone_errors;
use super::check_level::{Check, SourceKind, check, compare};
use super::lower::lower_file_strict;
use crate::common::normalised_ast::{
    NormalisedDecl, NormalisedExpr, NormalisedRoot, normalise_fcs_dump, normalise_parse,
};
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors};

/// FS0001, a type mismatch.
const TYPE_MISMATCH: i64 = 1;

/// Whether FCS's checker reports an error of a cell's printing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accepted {
    /// It reports none.
    Yes,
    /// It reports FS0001, once or more, and nothing else: the printing
    /// applies to one argument what takes two, a function where the cell
    /// needs an `int`.
    TypeMismatch,
}

/// What the lowering writes for the operator of a prefix application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// The operator's function value, `( - )`.
    FunctionValue,
    /// A name in double backticks, as the operator's name holds a `?`
    /// (#1562).
    QuotedName,
}

/// A prefix operator FCS accepts before an operand.
struct Operator {
    /// The operator as it is applied: `-`.
    spelling: &'static str,
    /// The name its prefix form is defined by: `~-`.
    prefix_name: &'static str,
    /// What the lowering writes for it.
    written: Written,
}

/// Every operator FCS's `IsValidPrefixOperatorUse` names that its grammar
/// builds an application for (`&` and `&&` are address-of), and the two
/// families it accepts by their first character, a few of each.
const OPERATORS: &[Operator] = &[
    Operator::renamed("-", "~-", Written::FunctionValue),
    Operator::renamed("+", "~+", Written::FunctionValue),
    Operator::renamed("-.", "~-.", Written::FunctionValue),
    Operator::renamed("+.", "~+.", Written::FunctionValue),
    Operator::renamed("?+", "~?+", Written::QuotedName),
    Operator::renamed("?-", "~?-", Written::QuotedName),
    Operator::renamed("%", "~%", Written::FunctionValue),
    Operator::renamed("%%", "~%%", Written::FunctionValue),
    Operator::prefix_only("!"),
    Operator::prefix_only("!!"),
    Operator::prefix_only("!+"),
    Operator::prefix_only("~~"),
    Operator::prefix_only("~~~"),
];

impl Operator {
    /// An operator the grammar renames in prefix position.
    const fn renamed(
        spelling: &'static str,
        prefix_name: &'static str,
        written: Written,
    ) -> Operator {
        Operator {
            spelling,
            prefix_name,
            written,
        }
    }

    /// An operator that is only ever prefix, and has the one name.
    const fn prefix_only(spelling: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name: spelling,
            written: Written::FunctionValue,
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
            ..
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

    /// How FCS reads the last line of the cell's printing.
    fn printed_reading(&self) -> Reading {
        let spelling = self.spelling.to_string();
        match self.written {
            Written::FunctionValue => Reading::FunctionValue(spelling),
            Written::QuotedName => Reading::QuotedName(spelling),
        }
    }

    /// Whether FCS's checker accepts the cell's printing. It does not, for
    /// an operator the grammar renames: the known wrong answer.
    fn accepted(&self) -> Accepted {
        if self.is_renamed() {
            Accepted::TypeMismatch
        } else {
            Accepted::Yes
        }
    }

    /// How the check of the cell's printing compares with the check of the
    /// cell, as [`super::check_level`] writes a verdict.
    fn check_level(&self) -> &'static str {
        match self.accepted() {
            Accepted::Yes => "same",
            Accepted::TypeMismatch => "printing-errors FS0001",
        }
    }
}

/// How a text's last line applies an operator to `p`, as the argument of
/// `need`.
#[derive(Debug, PartialEq, Eq)]
enum Reading {
    /// `need (-p)`: the operator applied prefix.
    Prefix(String),
    /// `need ((-) p)`: the operator's function value applied.
    FunctionValue(String),
    /// ``need (``?+`` p)``: a value of the operator's spelling applied.
    QuotedName(String),
}

/// `e` out of its parentheses.
fn peel(mut e: &NormalisedExpr) -> &NormalisedExpr {
    while let NormalisedExpr::Paren(inner) = e {
        e = inner;
    }
    e
}

/// The [`Reading`] of `root`, whose last declaration is `let x = need <arg>`
/// with `<arg>` one operator, or one name, applied to `p`, parentheses aside.
/// Anything else is refused.
fn reading(root: &NormalisedRoot) -> Reading {
    use NormalisedExpr as N;
    let refuse = || -> ! { panic!("not an operator applied to `p` under `need`: {root:?}") };
    let NormalisedRoot::Impl(file) = root else {
        refuse()
    };
    let [module] = file.modules.as_slice() else {
        refuse()
    };
    let Some(NormalisedDecl::Let { bindings, .. }) = module.decls.last() else {
        refuse()
    };
    let [binding] = bindings.as_slice() else {
        refuse()
    };
    let N::App {
        is_infix: false,
        bracket_indexer: false,
        func,
        arg,
        ..
    } = peel(&binding.expr)
    else {
        refuse()
    };
    if *peel(func) != N::Ident("need".to_string()) {
        refuse()
    }
    let p = N::Ident("p".to_string());
    match peel(arg) {
        N::PrefixApp { op, arg } if *peel(arg) == p => Reading::Prefix(op.clone()),
        N::App {
            is_infix: false,
            bracket_indexer: false,
            func,
            arg,
            ..
        } if *peel(arg) == p => match peel(func) {
            N::LongIdent(path) => match path.as_slice() {
                [op] => Reading::FunctionValue(op.clone()),
                _ => refuse(),
            },
            N::Ident(name) => Reading::QuotedName(name.clone()),
            _ => refuse(),
        },
        _ => refuse(),
    }
}

/// FCS's normalised tree of `source` at `lang`, which its parser accepts.
fn fcs_tree(source: &str, lang: LanguageVersion) -> NormalisedRoot {
    let mut tmp = tempfile::Builder::new()
        .prefix("Prefix")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch_at(tmp.path(), &lang.to_string());
    assert!(
        !fcs_parse_had_errors(&json),
        "FCS's parser rejects at {lang}:\n{source}"
    );
    normalise_fcs_dump(&json)
}

/// `cell` as our parser reads it at `lang`, without error.
fn our_tree(cell: &str, lang: LanguageVersion) -> NormalisedRoot {
    let parse = parse_with_options(
        cell,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    assert!(parse.errors.is_empty(), "{cell:?}: {:?}", parse.errors);
    normalise_parse(&parse)
}

/// Every cell at `V`: FCS's checker accepts it as written, FCS and our
/// parser read it as the operator applied prefix, it lowers, FCS reads its
/// printing as [`Operator::printed_reading`] pins, and FCS's checker accepts
/// that printing or not as [`Operator::accepted`] pins.
fn printings_at<V: Version>() {
    let lang = V::LANGUAGE;
    for operator in OPERATORS {
        let cell = operator.cell();
        assert_eq!(
            check_standalone_errors(&cell, lang),
            Vec::new(),
            "FCS's checker rejects the cell as written at {lang}:\n{cell}"
        );
        let root = our_tree(&cell, lang);
        assert_eq!(root, fcs_tree(&cell, lang), "at {lang}:\n{cell}");
        assert_eq!(
            reading(&root),
            Reading::Prefix(operator.spelling.to_string()),
            "the cell at {lang}:\n{cell}"
        );

        let tree = lower_file_strict::<V>(&root)
            .unwrap_or_else(|why| panic!("the cell does not lower at {lang}: {why:?}\n{cell}"));
        let printed = print_impl_file(&tree);
        assert_eq!(
            reading(&fcs_tree(&printed, lang)),
            operator.printed_reading(),
            "the printing at {lang}:\n{printed}--- of ---\n{cell}"
        );
        let codes: Vec<i64> = check_standalone_errors(&printed, lang)
            .into_iter()
            .map(|(_, code, _)| code)
            .collect();
        let accepted = match codes.as_slice() {
            [] => Accepted::Yes,
            mismatches if mismatches.iter().all(|&code| code == TYPE_MISMATCH) => {
                Accepted::TypeMismatch
            }
            other => panic!(
                "FCS's checker reports {other:?} of the printing at {lang}:\n{printed}--- of ---\n{cell}"
            ),
        };
        assert_eq!(
            accepted,
            operator.accepted(),
            "the printing of `{}p` at {lang}:\n{printed}--- of ---\n{cell}",
            operator.spelling,
        );
    }
}

/// Every cell's printing against the cell, in every currency of
/// [`super::check_level`]'s comparison, at the version that comparison
/// checks at: `same` for an operator with one name, and an error for one the
/// grammar renames.
#[test]
fn a_prefix_operators_printing_compares_as_pinned() {
    let lang = DefaultVersion::LANGUAGE;
    for operator in OPERATORS {
        let cell = operator.cell();
        let Check::Clean(original) = check(&cell, SourceKind::File) else {
            panic!("FCS's checker rejects the cell as written:\n{cell}")
        };
        let tree = lower_file_strict::<DefaultVersion>(&our_tree(&cell, lang))
            .unwrap_or_else(|why| panic!("the cell does not lower: {why:?}\n{cell}"));
        let printed = print_impl_file(&tree);
        assert_eq!(
            compare(&original, &check(&printed, SourceKind::File)).to_string(),
            operator.check_level(),
            "the printing of `{}p`:\n{printed}--- of ---\n{cell}",
            operator.spelling,
        );
    }
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn a_prefix_operators_printing_reads_as_pinned() {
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
