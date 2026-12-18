//! What the lowering makes of a prefix operator's application: the same
//! program, or a decline.
//!
//! The tree has no prefix application. F#'s grammar renames an operator that
//! is also infix when it stands before an operand: `-p` applies `~-`, and
//! `(-) p` applies the subtraction `-` to one argument. So [`super::lower`]
//! reads `-p` as `(~-) p`, the function value of the operator `-p` applies,
//! applied to the same operand, and the printer writes that. An operator
//! that is only ever prefix (one led by `!`, or a run of `~`) has one name,
//! and `!p` is read as `(!) p`. Where the tree has no name for the operator,
//! the lowering declines ([`PREFIX_OPERATOR`]).
//!
//! The parse-level round trip cannot tell `(~-) p` from `(-) p` read out of
//! `-p`, as either printing parses to the tree that was printed. FCS's
//! checker can: each cell here is a file that defines an operator at `int`,
//! in prefix form and, where the infix form is another operator, in that
//! form too, at another arity, and applies it prefix where an `int` is
//! needed. Three things are held of the printing of each cell that lowers:
//!
//! * **What it is** ([`Reading`]): FCS's parse of the cell applies the
//!   operator prefix, and its parse of the printing applies the function
//!   value of the operator's prefix name to that operand.
//! * **That FCS's checker accepts it.**
//! * **That its check is the cell's** ([`super::check_level`]'s comparison,
//!   at the default version, the one it checks at): what each name resolves
//!   to, what is defined, and what the typed tree holds and calls. A
//!   printing the checker accepts need not mean what the cell means (one
//!   whose operator resolved to `FSharp.Core`'s, the cell's own definition
//!   printed as something else, draws no error), and this is what says it
//!   does, as far as that comparison sees.
//!
//! [`OPERATORS`] holds those at every language version, for each operator
//! the grammar renames and some of those it does not. An operator that is
//! only ever prefix is one of an open family, so
//! [`every_short_prefix_only_operator_is_the_same_program_or_declined`] holds
//! them of every such name of at most three characters, at the default
//! version.
//!
//! `%` and `%%` are the quotation splices, and the tree has no quotation, so
//! no printing holds a splice in one. [`SPLICES`] holds what the lowering
//! would write there to the same comparison.

use std::collections::HashSet;
use std::io::Write as _;

use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use borzoi_print::names;
use borzoi_print::print_impl_file;
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::check::check_standalone_errors;
use super::check_level::{Check, SourceKind, check, compare};
use super::lower::{Decline, PREFIX_OPERATOR, lower_file_strict};
use crate::common::normalised_ast::{
    NormalisedDecl, NormalisedExpr, NormalisedRoot, normalise_fcs_dump, normalise_parse,
};
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors, par_map};

/// What the lowering makes of an operator's prefix application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lowered {
    /// The function value of the operator of this name, applied to the
    /// operand.
    FunctionValue(&'static str),
    /// Nothing ([`PREFIX_OPERATOR`]): the tree has no name for the operator,
    /// as its operator names hold no `?` (#1562).
    Declined,
}

/// A prefix operator FCS accepts before an operand.
struct Operator {
    /// The operator as it is applied: `-`.
    spelling: &'static str,
    /// The name its prefix form is defined by: `~-`.
    prefix_name: &'static str,
    /// What the lowering makes of its application.
    lowered: Lowered,
}

/// Every operator FCS's `IsValidPrefixOperatorUse` names that its grammar
/// builds an application for (`&` and `&&` are address-of), and, of the two
/// families it accepts by their first character, each one the corpus applies
/// and one more.
const OPERATORS: &[Operator] = &[
    Operator::renamed("-", "~-"),
    Operator::renamed("+", "~+"),
    Operator::renamed("-.", "~-."),
    Operator::renamed("+.", "~+."),
    Operator::renamed("%", "~%"),
    Operator::renamed("%%", "~%%"),
    Operator::unnamed("?+", "~?+"),
    Operator::unnamed("?-", "~?-"),
    Operator::prefix_only("!"),
    Operator::prefix_only("!!"),
    Operator::prefix_only("!!!"),
    Operator::prefix_only("!>>>"),
    Operator::prefix_only("!~"),
    Operator::prefix_only("!+"),
    Operator::unnamed("!?", "!?"),
    Operator::prefix_only("~~"),
    Operator::prefix_only("~~~"),
];

/// How many of [`OPERATORS`] the lowering declines.
const DECLINED: usize = 3;

impl Operator {
    /// An operator the grammar renames in prefix position, lowered to the
    /// function value of its prefix name.
    const fn renamed(spelling: &'static str, prefix_name: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name,
            lowered: Lowered::FunctionValue(prefix_name),
        }
    }

    /// An operator whose prefix name the tree cannot hold.
    const fn unnamed(spelling: &'static str, prefix_name: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name,
            lowered: Lowered::Declined,
        }
    }

    /// An operator that is only ever prefix, and has the one name.
    const fn prefix_only(spelling: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name: spelling,
            lowered: Lowered::FunctionValue(spelling),
        }
    }

    /// The operator's [`cell`].
    fn cell(&self) -> String {
        cell(self.spelling, self.prefix_name)
    }
}

/// The operator `spelling`, whose prefix form `prefix_name` defines, defined
/// at `int` and applied prefix where an `int` is needed. Where the infix
/// operator of that spelling is another operator, it is defined too, at
/// another arity.
fn cell(spelling: &str, prefix_name: &str) -> String {
    let infix = if spelling == prefix_name {
        String::new()
    } else {
        format!("let ({spelling}) (a: int) (b: int) = a\n")
    };
    format!(
        "let ({prefix_name}) (a: int) = a\n\
         {infix}\
         let need (a: int) = a\n\
         let p = 1\n\
         {}",
        application(spelling)
    )
}

/// A cell's last line: `spelling` applied prefix to `p`, as the argument of
/// `need`.
fn application(spelling: &str) -> String {
    format!("let x = need ({spelling}p)\n")
}

/// How a text's last line applies an operator to `p`, as the argument of
/// `need`.
#[derive(Debug, PartialEq, Eq)]
enum Reading {
    /// `need (-p)`: the operator applied prefix.
    Prefix(String),
    /// `need ((~-) p)`: the function value of the operator of this name
    /// applied.
    FunctionValue(String),
}

/// `e` out of its parentheses.
fn peel(mut e: &NormalisedExpr) -> &NormalisedExpr {
    while let NormalisedExpr::Paren(inner) = e {
        e = inner;
    }
    e
}

/// The [`Reading`] of `root`, whose last declaration is `let x = need <arg>`
/// with `<arg>` one operator applied to `p`, parentheses aside. Anything else
/// is refused.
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
            _ => refuse(),
        },
        _ => refuse(),
    }
}

/// FCS's parse of `source` at `lang`, as fcs-dump writes it.
fn fcs_parse(source: &str, lang: LanguageVersion) -> String {
    let mut tmp = tempfile::Builder::new()
        .prefix("Prefix")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    fcs_ast_batch_at(tmp.path(), &lang.to_string())
}

/// FCS's normalised tree of `source` at `lang`, which its parser accepts.
fn fcs_tree(source: &str, lang: LanguageVersion) -> NormalisedRoot {
    let json = fcs_parse(source, lang);
    assert!(
        !fcs_parse_had_errors(&json),
        "FCS's parser rejects at {lang}:\n{source}"
    );
    normalise_fcs_dump(&json)
}

/// Our parse of `text` at `lang`.
fn our_parse(text: &str, lang: LanguageVersion) -> Parse {
    parse_with_options(
        text,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    )
}

/// `text` as our parser reads it at `lang`, without error.
fn our_tree(text: &str, lang: LanguageVersion) -> NormalisedRoot {
    let parse = our_parse(text, lang);
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    normalise_parse(&parse)
}

/// Why `root` does not lower at `V`, if it does not.
fn declined<V: Version>(root: &NormalisedRoot) -> Option<Decline> {
    lower_file_strict::<V>(root).err()
}

/// Why the application of `spelling` to `p` does not lower at `V`, if it does
/// not: [`application`] alone, which our parser reads as that application,
/// so that the decline is of nothing else in a cell.
fn application_declined<V: Version>(spelling: &str) -> Option<Decline> {
    let root = our_tree(&application(spelling), V::LANGUAGE);
    assert_eq!(reading(&root), Reading::Prefix(spelling.to_string()));
    declined::<V>(&root)
}

/// Every cell at `V`: FCS's checker accepts it as written, and FCS and our
/// parser read it as the operator applied prefix. The application of an
/// operator [`Lowered::Declined`] is declined as [`PREFIX_OPERATOR`]. Of any
/// other, FCS reads the cell's printing as the application of the function
/// value [`Operator::lowered`] names, and its checker accepts that printing.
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

        let function = match operator.lowered {
            Lowered::Declined => {
                assert_eq!(
                    application_declined::<V>(operator.spelling),
                    Some(PREFIX_OPERATOR),
                    "at {lang}:\n{cell}"
                );
                continue;
            }
            Lowered::FunctionValue(function) => function,
        };
        let tree = lower_file_strict::<V>(&root)
            .unwrap_or_else(|why| panic!("the cell does not lower at {lang}: {why:?}\n{cell}"));
        let printed = print_impl_file(&tree);
        assert_eq!(
            reading(&fcs_tree(&printed, lang)),
            Reading::FunctionValue(function.to_string()),
            "the printing at {lang}:\n{printed}--- of ---\n{cell}"
        );
        assert_eq!(
            check_standalone_errors(&printed, lang),
            Vec::new(),
            "FCS's checker rejects the printing at {lang}:\n{printed}--- of ---\n{cell}"
        );
    }
}

/// The printing of every cell that lowers, against the cell, compares `same`
/// in every currency of [`super::check_level`]'s comparison, at the version
/// that comparison checks at.
#[test]
fn a_prefix_operators_printing_checks_as_its_cell_does() {
    let lang = DefaultVersion::LANGUAGE;
    let mut compared = 0;
    for operator in OPERATORS {
        if operator.lowered == Lowered::Declined {
            continue;
        }
        let cell = operator.cell();
        let Check::Clean(original) = check(&cell, SourceKind::File) else {
            panic!("FCS's checker rejects the cell as written:\n{cell}")
        };
        let tree = lower_file_strict::<DefaultVersion>(&our_tree(&cell, lang))
            .unwrap_or_else(|why| panic!("the cell does not lower: {why:?}\n{cell}"));
        let printed = print_impl_file(&tree);
        assert_eq!(
            compare(&original, &check(&printed, SourceKind::File)).to_string(),
            "same",
            "the printing of `{}p`:\n{printed}--- of ---\n{cell}",
            operator.spelling,
        );
        compared += 1;
    }
    assert_eq!(compared, OPERATORS.len() - DECLINED);
}

/// The characters of an operator's name: `op_char` and `ignored_op_char` of
/// FCS's lexer.
const OPERATOR_CHARS: &str = "!$%&*+-./<=>?@^|~:";

/// Every name of at most three characters led by `!`, and every run of `~`
/// of at most five: the short names of the operators that are only ever
/// prefix (the ones FCS's lexer makes a `PREFIX_OP` of and its
/// `IsValidPrefixOperatorUse` accepts by their characters), and the names
/// beside them that are no operator (`!=`, `~`).
fn short_prefix_only_names() -> Vec<String> {
    let mut names = vec!["!".to_owned()];
    for second in OPERATOR_CHARS.chars() {
        names.push(format!("!{second}"));
        for third in OPERATOR_CHARS.chars() {
            names.push(format!("!{second}{third}"));
        }
    }
    names.extend((1..=5).map(|n| "~".repeat(n)));
    names
}

/// What becomes of a name's cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// FCS accepts the cell, and the printing checks as the cell does.
    Same,
    /// FCS accepts the cell, and the lowering declines the application.
    Declined,
    /// FCS refuses the cell.
    NotAnOperator,
}

/// The [`Fate`] of the cell of `op`, a name with no other in infix position,
/// at the default version; everything the fate says is asserted on the way.
///
/// Where FCS accepts the cell, FCS and our parser read it as `op` applied
/// prefix, and the lowering makes a tree of it exactly when the tree's
/// operator names hold `op`. FCS reads that tree's printing as the function
/// value of `op` applied, and its check is the cell's.
fn fate(op: &str) -> Fate {
    let lang = DefaultVersion::LANGUAGE;
    let cell = cell(op, op);
    let json = fcs_parse(&cell, lang);
    let accepted = if fcs_parse_had_errors(&json) {
        None
    } else {
        match check(&cell, SourceKind::File) {
            Check::Clean(original) => Some(original),
            Check::Rejected(_) => None,
        }
    };
    let Some(original) = accepted else {
        // Nothing is owed of a text FCS refuses, but wherever our parser
        // reads an application in one, the lowering makes no tree of it.
        let parse = our_parse(&application(op), lang);
        assert!(
            !parse.errors.is_empty()
                || declined::<DefaultVersion>(&normalise_parse(&parse)) == Some(PREFIX_OPERATOR),
            "FCS refuses the cell of `{op}`, whose application lowers"
        );
        return Fate::NotAnOperator;
    };

    let root = our_tree(&cell, lang);
    assert_eq!(root, normalise_fcs_dump(&json), "{cell}");
    assert_eq!(reading(&root), Reading::Prefix(op.to_string()), "{cell}");
    if names::Operator::new(op).is_err() {
        assert_eq!(
            application_declined::<DefaultVersion>(op),
            Some(PREFIX_OPERATOR),
            "{cell}"
        );
        return Fate::Declined;
    }
    let tree = lower_file_strict::<DefaultVersion>(&root)
        .unwrap_or_else(|why| panic!("the cell does not lower: {why:?}\n{cell}"));
    let printed = print_impl_file(&tree);
    assert_eq!(
        reading(&fcs_tree(&printed, lang)),
        Reading::FunctionValue(op.to_string()),
        "{printed}--- of ---\n{cell}"
    );
    assert_eq!(
        compare(&original, &check(&printed, SourceKind::File)).to_string(),
        "same",
        "{printed}--- of ---\n{cell}"
    );
    Fate::Same
}

/// Every short name of an operator that is only ever prefix has the [`fate`]
/// its cell earns, and each fate is that of as many names as FCS and the
/// tree's operator names make it.
#[test]
fn every_short_prefix_only_operator_is_the_same_program_or_declined() {
    let names = short_prefix_only_names();
    let fates = par_map(names.len(), |i| fate(&names[i]));
    let count = |fate: Fate| fates.iter().filter(|&&f| f == fate).count();
    assert_eq!(
        (
            count(Fate::Same),
            count(Fate::Declined),
            count(Fate::NotAnOperator)
        ),
        (226, 34, 88),
        "of {} names",
        names.len()
    );
}

/// Operators F# refuses before an operand (FS1208) and our parser takes
/// there: the prefix names of the renamed operators and of `&` and `&&`,
/// which are written without their `~` before an operand, and spellings no
/// prefix operator has.
const REFUSED_BY_FSHARP: &[&str] = &[
    "~-", "~+", "~-.", "~+.", "~%", "~%%", "~&", "~&&", "~!", "~~-", ".!", "?!", ".~",
];

/// An application of an operator F# refuses before an operand has no tree:
/// `~-p` is not read as the `(~-) p` it would be an accepted spelling of.
#[test]
fn an_operator_fsharp_refuses_before_an_operand_is_declined() {
    for op in REFUSED_BY_FSHARP {
        assert_eq!(
            application_declined::<DefaultVersion>(op),
            Some(PREFIX_OPERATOR),
            "`{op}p`"
        );
    }
}

/// A splice operator, and the definition of a `q` it splices into a typed
/// quotation.
const SPLICES: &[(&str, &str)] = &[("%", "let q = <@ 1 @>\n"), ("%%", "let q = <@@ 1 @@>\n")];

/// What the printer writes for `op` applied prefix to `q`, as the lowering
/// reads it: an expression on one line.
fn printed_application(op: &str) -> String {
    let source = format!("let x = {op}q\n");
    let tree = lower_file_strict::<DefaultVersion>(&our_tree(&source, DefaultVersion::LANGUAGE))
        .unwrap_or_else(|why| panic!("{source:?} does not lower: {why:?}"));
    let printed = print_impl_file(&tree);
    let expression = printed
        .strip_prefix("let x = ")
        .and_then(|rest| rest.strip_suffix('\n'))
        .unwrap_or_else(|| panic!("not one binding of `x`: {printed:?}"));
    assert!(!expression.contains('\n'), "{printed:?}");
    expression.to_owned()
}

/// The tree has no quotation, so a declaration holding a splice in one is
/// declined for the quotation. Were it printed, the splice written as the
/// printer writes the lowering's reading of a prefix application would
/// check as the splice does.
#[test]
fn a_splice_read_as_its_function_value_checks_as_the_splice_does() {
    for (op, definition) in SPLICES {
        // The declaration alone, so that the decline is not that of the
        // quotation `q` is defined by.
        let declaration = format!("let x = <@ 1 + {op}q @>\n");
        let root = our_tree(&declaration, DefaultVersion::LANGUAGE);
        assert_eq!(
            declined::<DefaultVersion>(&root),
            Some(Decline("expr: quotation")),
            "{declaration}"
        );
        let spliced = format!("{definition}{declaration}");
        let Check::Clean(original) = check(&spliced, SourceKind::File) else {
            panic!("FCS's checker rejects:\n{spliced}")
        };
        let as_lowered = format!(
            "{definition}let x = <@ 1 + ({}) @>\n",
            printed_application(op)
        );
        assert_eq!(
            compare(&original, &check(&as_lowered, SourceKind::File)).to_string(),
            "same",
            "{as_lowered}--- against ---\n{spliced}"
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
