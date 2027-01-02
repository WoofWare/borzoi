//! The correctness oracle for `borzoi-print`'s reference printer.
//!
//! The property: for a tree `t` targeting F# version `V`, FCS at `V` parses
//! the text `print(t)` with no diagnostic at all, and its parse lowers back to
//! `t` exactly, with the same doc comment on each declaration
//! ([`doc_comments::read`]). A generated tree is checked at `preview` too, as
//! every later version must read it the same way; and each gated construct is
//! checked against the version below its gate, where FCS must reject it
//! ([`gates`]).
//! Trees written over [`check`]'s typed names (the gates, the statement table,
//! [`statements`], and trees drawn for a type, [`typed`]) are type-checked as
//! well: F#'s checker refuses some of what parses, and must accept them all.
//! FCS is the authority on what the text means, read in the normalised currency
//! the parser differential compares in. A printer bug that FCS reads differently from the
//! tree, or rejects, fails here; so does a value the tree's types admit that F#
//! cannot express, which is a hole in the types.
//!
//! Every printed text is also a parser differential for free: our parser must
//! parse it cleanly to the same normalised tree. One refusal of ours is
//! exempt, by design: past `MAX_TREE_HEIGHT` our parser stops rather than risk
//! its stack, and the printer's parentheses roughly double a tree's height,
//! which the corpus's stress tests (`LargeSequential-500.fs`) cross.
//!
//! The trees come from two places: a generator over the tree's whole surface
//! at every version ([`generate`]), and every corpus file, lowered with the
//! declarations the tree does not model dropped ([`lower`]) at the version a
//! project without `<LangVersion>` gets.
//!
//! That property compares parses, and FCS's checker reads some of what a
//! parse of the printing drops (its parentheses). [`check_level`] compares
//! what the checker says of a text and of its printing, which [`corpus`] pins
//! for each file the lowering keeps whole.

mod accessors;
mod binds_once;
mod check;
pub mod check_level;
mod check_refusal;
mod compiled_name;
mod compiled_name_wildcard;
mod constructed;
mod corpus;
mod doc_comments;
mod duplicates;
mod expr_args;
mod extensions;
mod fantomas;
mod gates;
mod generate;
mod global_names;
mod head;
mod index;
mod interfaces;
mod local_docs;
pub mod lower;
mod members;
mod names;
mod nowarn;
mod objects;
mod optional_argument;
mod prefix_operators;
mod reach;
mod record_fields;
mod refusal_rules;
mod sections;
mod slots;
mod statements;
mod symbols;
mod type_app;
mod typed;
mod unit_argument;
mod unit_parameter;
pub mod wire;

use std::collections::HashSet;
use std::io::Write as _;

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_print::tree::{
    Args, Attribute, Binding, BindingHead, Expr, ExprArg, ImplFile, LinearPat, ModuleDecl,
    ModuleDecls, Params, Pat,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::{LanguageVersion, Version};
use borzoi_print::{print_impl_file, print_impl_file_with_every_break};

use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_all_diagnostics, fcs_ast_batch_at, fcs_parse_had_errors};

/// Why [`check_printed`] did not pass.
#[derive(Debug)]
enum CheckFailure {
    /// fcs-dump answered with an error record instead of a parse, so nothing
    /// was graded: its JSON writer cannot serialise a tree deeper than its
    /// depth limit, which the corpus's stress tests reach.
    FcsError(String),
    /// The property does not hold.
    Failed(String),
}

impl std::fmt::Display for CheckFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckFailure::FcsError(e) => write!(f, "fcs-dump failed: {e}"),
            CheckFailure::Failed(why) => f.write_str(why),
        }
    }
}

/// The error field of an `ast-batch` record that has one.
#[derive(serde::Deserialize)]
struct FcsErrorRecord {
    #[serde(rename = "Error")]
    error: Option<String>,
}

fn failed<T>(why: String) -> Result<T, CheckFailure> {
    Err(CheckFailure::Failed(why))
}

/// `source` in a temporary `.fs` file and FCS's `ast-batch` record of it at
/// `lang`.
fn fcs_record_at(source: &str, lang: LanguageVersion) -> String {
    // An anonymous module takes its name from the file's, which must be an
    // identifier or FCS warns.
    let mut tmp = tempfile::Builder::new()
        .prefix("Printed")
        .suffix(".fs")
        .tempfile()
        .expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    fcs_ast_batch_at(tmp.path(), &lang.to_string())
}

/// Check `printed`, the printing of `tree`, against the property at the
/// tree's own version.
fn check_printed<V: Version>(printed: &str, tree: &ImplFile<V>) -> Result<(), CheckFailure> {
    check_printed_at(printed, tree, V::LANGUAGE)
}

/// Check `printed`, the printing of `tree`, against the property at `lang`, a
/// version no older than the tree's.
fn check_printed_at<V: Version>(
    printed: &str,
    tree: &ImplFile<V>,
    lang: LanguageVersion,
) -> Result<(), CheckFailure> {
    assert!(
        lang >= V::LANGUAGE,
        "{lang} is older than the tree's version"
    );
    let json = fcs_record_at(printed, lang);
    if let Ok(FcsErrorRecord { error: Some(e) }) = serde_json::from_str(&json) {
        return Err(CheckFailure::FcsError(e));
    }
    let diagnostics = fcs_all_diagnostics(&json, printed);
    if fcs_parse_had_errors(&json) || !diagnostics.is_empty() {
        return failed(format!("FCS diagnostics at {lang}: {diagnostics:?}"));
    }
    let fcs = normalise_fcs_dump(&json);
    // The normalised tree has no doc comments, and not which warnings are turned off,
    // so they are read separately.
    let nowarn = nowarn::of_record(&json, printed);
    let back = lower::lower_file_strict_with::<V>(&fcs, nowarn.clone()).map(|back| {
        match printed.contains("///") {
            true => doc_comments::read(&back, &json, None),
            false => doc_comments::Read::of_none(back),
        }
    });
    match back {
        Err(d) => {
            return failed(format!(
                "FCS's parse at {lang} does not lower: {d:?}\n  parse: {fcs:?}"
            ));
        }
        Ok(back) if back.file != *tree || !back.lost.is_empty() => {
            return failed(format!(
                "FCS's parse at {lang} lowers to a different tree\n  printed: {tree:?}\n  read:    {:?}\n  doc comments lost: {:?}",
                back.file, back.lost
            ));
        }
        Ok(_) => {}
    }
    let parse = parse_with_options(
        printed,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    if let [only] = parse.errors.as_slice()
        && only.message == "nesting is too deep; parsing stopped here"
    {
        return Ok(());
    }
    if !parse.errors.is_empty() {
        return failed(format!(
            "our parser's diagnostics at {lang}: {:?}",
            parse.errors
        ));
    }
    let our_nowarn = nowarn::of_parse(&parse);
    if our_nowarn != nowarn {
        return failed(format!(
            "at {lang} we read {our_nowarn:?} where FCS reads {nowarn:?}"
        ));
    }
    let ours = normalise_parse(&parse);
    if ours != fcs {
        return failed(format!(
            "our parse and FCS's differ at {lang}\n  ours: {ours:?}\n  fcs:  {fcs:?}"
        ));
    }
    Ok(())
}

/// A caught panic's message.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(not a string)")
}

/// Print `tree` and check it at each of `langs`, describing the failure with
/// the printed text.
fn round_trips_at<V: Version>(tree: &ImplFile<V>, langs: &[LanguageVersion]) -> Result<(), String> {
    for printed in [
        print_impl_file(tree),
        print_impl_file_with_every_break(tree),
    ] {
        langs
            .iter()
            .try_for_each(|&lang| check_printed_at(&printed, tree, lang))
            .map_err(|why| format!("{why}\n--- printed ---\n{printed}--- end ---"))?;
    }
    Ok(())
}

/// Print `tree` and check it at its own version.
fn round_trips<V: Version>(tree: &ImplFile<V>) -> Result<(), String> {
    round_trips_at(tree, &[V::LANGUAGE])
}

pub mod generated {
    use borzoi_print::version::{
        LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
    };
    use proptest::prelude::*;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    use super::{generate, round_trips_at};
    use crate::common::fcs_record::on_deep_stack;

    /// `default` cases per run, or `BORZOI_PRINT_CASES`. The leaves filter
    /// candidate names through the names' constructors, and a run draws
    /// hundreds per case, so proptest's run-wide cap on filter rejections is
    /// lifted: a rejection costs nothing, and the leaves accept most draws.
    pub(super) fn config(default: u32) -> ProptestConfig {
        ProptestConfig {
            cases: std::env::var("BORZOI_PRINT_CASES")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(default),
            max_local_rejects: u32::MAX,
            ..ProptestConfig::default()
        }
    }

    /// A tree at `V`, checked at `V` and at the newest version, `preview`:
    /// every version from `V` on must read it the same way, and each gate is a
    /// threshold, so the two ends stand for the range. On a deep stack, as a
    /// generated tree's record can be deeper than a test thread reads.
    fn check<V: Version>(file: &borzoi_print::tree::ImplFile<V>) -> Result<(), TestCaseError> {
        on_deep_stack(|| round_trips_at(file, &[V::LANGUAGE, LanguageVersion::MAX]))
            .map_err(TestCaseError::fail)
    }

    /// `n` generated files, printed, each short enough to search near it
    /// (`syntax_wire::collisions`). They are the same files every time.
    pub fn printed_files(n: usize) -> Vec<String> {
        on_deep_stack(|| {
            let mut runner = TestRunner::deterministic();
            let strategy = generate::impl_file::<V11_0>();
            let drawn = std::iter::repeat_with(|| {
                let tree = strategy.new_tree(&mut runner).expect("a file");
                borzoi_print::print_impl_file(&tree.current())
            });
            drawn.filter(|text| text.len() < 350).take(n).collect()
        })
    }

    /// One module per version, each with the normal run and its deep twin.
    macro_rules! per_version {
        ($($module:ident: $version:ty;)*) => {$(
            mod $module {
                use super::*;

                proptest! {
                    #![proptest_config(config(32))]
                    #[test]
                    fn every_generated_file_round_trips(
                        file in generate::impl_file::<$version>()
                    ) {
                        check(&file)?;
                    }
                }

                proptest! {
                    #![proptest_config(config(512))]
                    #[test]
                    #[ignore = "deep twin of every_generated_file_round_trips"]
                    fn deep_every_generated_file_round_trips(
                        file in generate::impl_file::<$version>()
                    ) {
                        check(&file)?;
                    }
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
}

/// A constructor pattern's arguments, in order: those before the last, each
/// in the pattern's syntax it is written in, and the last.
pub fn ctor_args<'a, V: Version>(
    exprs: &'a [ExprArg<V>],
    last: &'a Pat<V>,
) -> impl Iterator<Item = &'a Pat<V>> {
    exprs.iter().map(ExprArg::pat).chain([last])
}

/// Hand-written `decls` as one list, which F# admits.
pub fn one_list<V: Version>(decls: Vec<ModuleDecl<V>>) -> ModuleDecls<V> {
    ModuleDecls::new(decls).expect("a list F# admits")
}

/// `func ()`: `func` given no argument.
pub fn called<V: Version>(func: Expr<V>) -> Expr<V> {
    Expr::MethodApp {
        func: Box::new(func),
        args: Args::Empty,
    }
}

/// A hand-written binding, which F# admits.
pub fn binding<V: Version>(
    attributes: Vec<Attribute<V>>,
    is_inline: bool,
    head: BindingHead<V>,
    body: Expr<V>,
) -> Binding<V> {
    Binding::new(attributes, is_inline, head, body).expect("a binding F# admits")
}

/// A hand-written pattern at a site of one pattern, which the tree admits.
pub fn linear_pat<V: Version>(pat: Pat<V>) -> LinearPat<V> {
    LinearPat::new(pat).expect("a pattern the tree admits")
}

/// Hand-written parameters, which the tree admits together.
pub fn parameters<V: Version>(pats: Vec1<Pat<V>>) -> Params<V> {
    Params::new(pats).expect("parameters the tree admits")
}
