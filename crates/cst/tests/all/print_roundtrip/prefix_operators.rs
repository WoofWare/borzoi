//! What the lowering makes of a prefix operator's application: the tree's
//! prefix application ([`Expr::Prefix`]), printed as one, or a decline.
//!
//! F#'s grammar renames an operator that is also infix when it stands before
//! an operand: `-p` applies `~-`, and `(-) p` applies the subtraction `-` to
//! one argument. An operator that is only ever prefix (one led by `!`, or a
//! run of `~`) has one name, and `!p` applies `!`. Where the tree has no
//! [`PrefixOperator`] for the operator, the lowering declines
//! ([`PREFIX_OPERATOR`]).
//!
//! The parse-level round trip tells a prefix application from the
//! application of an operator's function value (the normalised AST's
//! `PrefixApp` is neither `(~-) p` nor `(-) p`), but not which operator the
//! prefix application applies. FCS's checker can: each cell here is a file
//! that defines an operator at `int`, in prefix form and, where the infix
//! form is another operator, in that form too, at another arity, and applies
//! it prefix where an `int` is needed. Three things are held of the printing
//! of each cell that lowers:
//!
//! * **What it is** ([`Reading`]): FCS's parse of the cell and of its
//!   printing apply the operator prefix, to that operand.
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
//! How a prefix application reads depends on what is around it: `-1` is a
//! literal and `- 1` an application, `f -p` applies `f` and `f - p`
//! subtracts, `-f p` negates the application, `--p` is one operator and
//! `- -p` two. [`contexts`] holds the printing to FCS's parse in each such
//! context, at every language version.
//!
//! `%` and `%%` are the quotation splices, and the tree has no quotation, so
//! no printing holds a splice in one. [`SPLICES`] holds what the printer
//! would write there to the same comparison.

use std::collections::HashSet;
use std::io::Write as _;

use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse_with_options};
use borzoi_print::names::{Ident, LongIdent, PrefixOperator, PrefixOperatorError, ValueRef};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    Comp, CompItem, Const, Expr, FileContents, Float64, ImplFile, ListBody, ListComp, ModuleDecl,
    Stmt, StmtExpr, Type, TypeAppHead,
};
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::check::check_standalone_errors;
use super::check_level::{Check, SourceKind, check, compare};
use super::lower::{Decline, PREFIX_OPERATOR, lower_file_strict};
use super::{one_list, round_trips_at};
use crate::common::normalised_ast::{
    NormalisedDecl, NormalisedExpr, NormalisedRoot, normalise_fcs_dump, normalise_parse,
};
use crate::common::{fcs_ast_batch_at, fcs_parse_had_errors, par_map};

/// What the lowering makes of an operator's prefix application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lowered {
    /// The tree's prefix application, of the [`PrefixOperator`] of the
    /// operator's spelling.
    Prefix,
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
    /// An operator the grammar renames in prefix position.
    const fn renamed(spelling: &'static str, prefix_name: &'static str) -> Operator {
        Operator {
            spelling,
            prefix_name,
            lowered: Lowered::Prefix,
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
            lowered: Lowered::Prefix,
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
/// so that the decline is of nothing else in a cell. A spelling F# refuses
/// before an operand is read as the application too, with FS1208 its only
/// error, as FCS's parser reads it.
fn application_declined<V: Version>(spelling: &str) -> Option<Decline> {
    let text = application(spelling);
    let parse = our_parse(&text, V::LANGUAGE);
    assert!(
        parse
            .errors
            .iter()
            .all(|e| e.message == "Invalid prefix operator"),
        "{text:?}: {:?}",
        parse.errors
    );
    let root = normalise_parse(&parse);
    assert_eq!(reading(&root), Reading::Prefix(spelling.to_string()));
    declined::<V>(&root)
}

/// Every cell at `V`: FCS's checker accepts it as written, and FCS and our
/// parser read it as the operator applied prefix. The application of an
/// operator [`Lowered::Declined`] is declined as [`PREFIX_OPERATOR`]. Of any
/// other, the operator is the [`PrefixOperator`] of its spelling, which
/// applies its prefix name; FCS reads the cell's printing as the same
/// operator applied prefix, and its checker accepts that printing.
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

        if operator.lowered == Lowered::Declined {
            assert_eq!(
                application_declined::<V>(operator.spelling),
                Some(PREFIX_OPERATOR),
                "at {lang}:\n{cell}"
            );
            continue;
        }
        let op = PrefixOperator::new(operator.spelling)
            .unwrap_or_else(|why| panic!("`{}`: {why:?}", operator.spelling));
        assert_eq!(op.applies().as_str(), operator.prefix_name);
        let tree = lower_file_strict::<V>(&root)
            .unwrap_or_else(|why| panic!("the cell does not lower at {lang}: {why:?}\n{cell}"));
        let printed = print_impl_file(&tree);
        assert_eq!(
            reading(&fcs_tree(&printed, lang)),
            Reading::Prefix(operator.spelling.to_string()),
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
/// prefix, and the lowering makes a tree of it exactly when `op` is a
/// [`PrefixOperator`], and declines it otherwise, for a name that is no
/// [`borzoi_print::names::Operator`] (one holding a `?`, #1562, or `//`).
/// FCS reads that tree's printing as
/// `op` applied prefix, and its check is the cell's.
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
        // The tree holds no operator FCS refuses before an operand, and
        // wherever our parser reads an application in a text FCS refuses,
        // the lowering makes no tree of it.
        assert!(
            PrefixOperator::new(op).is_err(),
            "FCS refuses the cell of `{op}`, whose operator the tree holds"
        );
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
    if let Err(why) = PrefixOperator::new(op) {
        assert!(
            matches!(why, PrefixOperatorError::NotAnOperator(_)),
            "FCS accepts `{op}` before an operand, which the tree refuses for {why:?}"
        );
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
        Reading::Prefix(op.to_string()),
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

/// Files that apply a prefix operator to braces, which F#'s checker reads as
/// a computation expression whose builder is the operator's value: one the
/// grammar renames, beside the infix operator of its spelling, and one that
/// is only ever prefix; each with the name of the operator it applies.
const BUILDERS: &[(&str, &str)] = &[
    (
        "~-",
        "let (~-) = async\nlet (-) (a: int) (b: int) = a\nlet x = -{ return 1 }\n",
    ),
    ("!!", "let (!!) = async\nlet x = !!{ return 1 }\n"),
    ("~~", "let (~~) = async\nlet x = ~~{ return 1 }\n"),
];

/// A prefix operator applied to braces lowers to a computation expression
/// whose builder is the value the operator applies, and its printing checks
/// as the file does.
#[test]
fn a_prefix_operator_applied_to_braces_prints_as_its_builder() {
    let lang = DefaultVersion::LANGUAGE;
    for (applies, source) in BUILDERS {
        let Check::Clean(original) = check(source, SourceKind::File) else {
            panic!("FCS's checker rejects:\n{source}")
        };
        let root = our_tree(source, lang);
        assert_eq!(root, fcs_tree(source, lang), "{source}");
        let tree = lower_file_strict::<DefaultVersion>(&root)
            .unwrap_or_else(|why| panic!("does not lower: {why:?}\n{source}"));
        let printed = print_impl_file(&tree);
        assert!(
            printed.ends_with(&format!("let x = ((( {applies} )) {{ return (1) }})\n")),
            "{printed}"
        );
        assert_eq!(
            compare(&original, &check(&printed, SourceKind::File)).to_string(),
            "same",
            "{printed}--- of ---\n{source}"
        );
    }
}

/// A splice operator, and the definition of a `q` it splices into a typed
/// quotation.
const SPLICES: &[(&str, &str)] = &[("%", "let q = <@ 1 @>\n"), ("%%", "let q = <@@ 1 @@>\n")];

/// What the printer writes for `op` applied prefix to `q`: an expression on
/// one line, the operator before its parenthesised operand.
fn printed_application(op: &str) -> String {
    let source = format!("let x = {op}q\n");
    let tree = lower_file_strict::<DefaultVersion>(&our_tree(&source, DefaultVersion::LANGUAGE))
        .unwrap_or_else(|why| panic!("{source:?} does not lower: {why:?}"));
    let printed = print_impl_file(&tree);
    let expression = printed
        .strip_prefix("let x = ")
        .and_then(|rest| rest.strip_suffix('\n'))
        .unwrap_or_else(|| panic!("not one binding of `x`: {printed:?}"));
    assert_eq!(expression, format!("({op}(q))"), "{printed:?}");
    expression.to_owned()
}

/// The tree has no quotation, so a declaration holding a splice in one is
/// declined for the quotation. Were it printed, the splice written as the
/// printer writes a prefix application would check as the splice does.
#[test]
fn a_splice_printed_as_a_prefix_application_checks_as_the_splice_does() {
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

fn name<V: Version>(text: &str) -> Expr<V> {
    Expr::Name(ValueRef::single(Ident::new(text).expect("an identifier")))
}

fn prefix<V: Version>(op: &PrefixOperator, arg: Expr<V>) -> Expr<V> {
    Expr::Prefix {
        op: op.clone(),
        arg: Box::new(arg),
    }
}

fn app<V: Version>(func: Expr<V>, arg: Expr<V>) -> Expr<V> {
    Expr::App {
        func: Box::new(func),
        arg: Box::new(arg),
    }
}

/// An expression statement, which the context takes bare.
fn stmt<V: Version, K: borzoi_print::tree::Context>(e: Expr<V>) -> Stmt<V, K> {
    Stmt::Expr(StmtExpr::new(e).expect("a statement the context takes"))
}

/// `op` applied prefix in each context whose source spellings F# reads
/// otherwise than the same text elsewhere, named: by the operand (a literal,
/// which `-1` would be; an application, which `-f p` negates whole; a member
/// access, which `-x.y` negates whole), by where the application stands (an
/// argument, which `f -p` is and `f - p` is not; the function applied; an
/// infix operand; a statement on a line after another, which `-p` there
/// would continue were it infix), and nested in itself (`--p` is one
/// operator).
fn contexts<V: Version>(op: &PrefixOperator) -> Vec<(&'static str, Expr<V>)> {
    let p = || name::<V>("p");
    let minus = || {
        borzoi_print::names::InfixOperator::new(
            borzoi_print::names::Operator::new("-").expect("an operator"),
        )
        .expect("infix")
    };
    let builder_body = Comp {
        init: vec![CompItem::Stmt(stmt(p()))],
        last: stmt(prefix(op, p())),
    };
    let comprehension = ListComp::new(Comp {
        init: vec![CompItem::Stmt(stmt(Expr::Do(Box::new(p()))))],
        last: stmt(prefix(op, p())),
    })
    .expect("a comprehension");
    vec![
        (
            "an integer literal",
            prefix(op, Expr::Const(Const::Int32(1))),
        ),
        (
            "a negative literal",
            prefix(op, Expr::Const(Const::Int32(-1))),
        ),
        (
            "a float literal",
            prefix(op, Expr::Const(Const::Double(Float64::new(1.0)))),
        ),
        ("an application", prefix(op, app(name("f"), p()))),
        (
            "an application to unit",
            prefix(op, app(name("f"), Expr::Const(Const::Unit))),
        ),
        ("a call", prefix(op, super::called(name("f")))),
        (
            "a dotted name",
            prefix(
                op,
                Expr::Name(ValueRef::Plain(LongIdent(
                    borzoi_print::vec::Vec1::from_vec(vec![
                        Ident::new("x").expect("an identifier"),
                        Ident::new("y").expect("an identifier"),
                    ])
                    .expect("two"),
                ))),
            ),
        ),
        (
            "a member access",
            prefix(
                op,
                Expr::FieldGet {
                    expr: Box::new(p()),
                    field: Ident::new("y").expect("an identifier"),
                },
            ),
        ),
        (
            "a type application",
            prefix(
                op,
                Expr::TypeApp {
                    head: TypeAppHead::Name(ValueRef::single(
                        Ident::new("g").expect("an identifier"),
                    )),
                    args: borzoi_print::vec::Vec1::new(Type::Anon, Vec::new()),
                },
            ),
        ),
        (
            "an indexed value",
            prefix(
                op,
                Expr::Index {
                    expr: Box::new(p()),
                    index: Box::new(p()),
                },
            ),
        ),
        (
            "an index",
            Expr::Index {
                expr: Box::new(p()),
                index: Box::new(prefix(op, p())),
            },
        ),
        (
            "a slice's bounds",
            Expr::Slice {
                expr: Box::new(p()),
                from: Some(Box::new(prefix(op, p()))),
                to: Some(Box::new(prefix(op, p()))),
            },
        ),
        ("an argument", app(name("f"), prefix(op, p()))),
        ("the function applied", app(prefix(op, name("f")), p())),
        (
            "an infix operator's right operand",
            Expr::Infix {
                op: minus(),
                lhs: Box::new(p()),
                rhs: Box::new(prefix(op, p())),
            },
        ),
        (
            "an infix operator's left operand",
            Expr::Infix {
                op: minus(),
                lhs: Box::new(prefix(op, p())),
                rhs: Box::new(p()),
            },
        ),
        ("nested in itself", prefix(op, prefix(op, p()))),
        (
            "a builder's statement after another",
            Expr::Computation {
                builder: Box::new(name("b")),
                body: Box::new(builder_body),
            },
        ),
        (
            "a comprehension's statement after another",
            Expr::List(Some(Box::new(ListBody::Comp(comprehension)))),
        ),
    ]
}

/// The prefix operators of [`OPERATORS`] the tree holds.
fn tree_operators() -> Vec<PrefixOperator> {
    OPERATORS
        .iter()
        .filter(|o| o.lowered == Lowered::Prefix)
        .map(|o| PrefixOperator::new(o.spelling).expect("a prefix operator"))
        .collect()
}

/// Each of [`tree_operators`] in each of its [`contexts`], and each nested in
/// each, prints as text FCS and our parser read back as that tree at `V`.
fn contexts_at<V: Version>() {
    let ops = tree_operators();
    let mut files: Vec<(String, ImplFile<V>)> = ops
        .iter()
        .flat_map(|op| {
            contexts::<V>(op).into_iter().map(move |(context, e)| {
                (
                    format!("`{}` in {context}", op.as_str()),
                    ImplFile::from(FileContents::AnonModule(one_list(vec![ModuleDecl::Expr(
                        e,
                    )]))),
                )
            })
        })
        .collect();
    files.push((
        "each operator nested in each".to_owned(),
        ImplFile::from(FileContents::AnonModule(one_list(
            ops.iter()
                .flat_map(|outer| {
                    ops.iter()
                        .map(move |inner| ModuleDecl::Expr(prefix(outer, prefix(inner, name("p")))))
                })
                .collect(),
        ))),
    ));
    let failures: Vec<String> = par_map(files.len(), |i| {
        let (what, file) = &files[i];
        round_trips_at(file, &[V::LANGUAGE])
            .err()
            .map(|why| format!("{what}: {why}"))
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn a_prefix_operators_printing_reads_as_pinned() {
                printings_at::<$version>();
            }

            #[test]
            fn a_prefix_application_round_trips_in_every_context() {
                contexts_at::<$version>();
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
