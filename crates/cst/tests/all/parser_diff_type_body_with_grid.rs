//! Differential test (`parser::parse` and `parse_sig` vs FCS): a `with`, a member,
//! a declaration of any kind or nothing after each kind of type body, at every column
//! round it.
//!
//! FCS's `tyconDefnRhsBlock` is `OBLOCKBEGIN tyconDefnRhs opt_OBLOCKSEP
//! classDefnMembers opt_classDefn oblockend opt_classDefn` (`pars.fsy`). The lex
//! filter gives the separator to a line at the body's own column, and a `with`
//! there closes the block as well, so the separator can have no member after it:
//!
//! ```text
//! type R = {
//!     Q : int }
//!     with member x.P = 1
//! ```
//!
//! Another definition there closes the block too, and then has no separator of its own.
//! We take the body's only before a `with`, and leave the rest as it was
//! (WoofWare/borzoi#2118, WoofWare/borzoi#2124).
//!
//! Nothing here hard-codes which cells FCS accepts. Those that differ from it are in two
//! manifests. In an implementation file, [`check_sources_no_worse_than_on_main`] also
//! refuses one that the parser at the base file's revision reads as FCS does, whether FCS
//! accepts it or not. `BORZOI_TYPE_BODY_EXPLAIN=<n>` prints source `n`.

use crate::common::corpus_manifest::check_manifest;
use crate::common::recovery::{
    Compared, assert_recovered_trees_agree, check_sources_no_worse_than_on_main,
};
use crate::common::{assert_verdicts_and_trees_match_in, par_map};
use borzoi_cst::parser::parse_sig;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Where a type stands, and its column.
const HEADERS: &[(&str, usize)] = &[("", 0), ("module M =\n", 2)];

/// Bodies after `type T =`. `⏎` is a line break and the type's own column.
const BODIES: &[&str] = &[
    " {⏎    Q : int }",
    " {⏎      Q : int }",
    " { P : int⏎    Q : int }",
    " { P : int⏎           Q : int }",
    " private {⏎    Q : int }",
    " {⏎    Q : int⏎}",
    " {⏎    Q : int⏎    }",
    " {⏎    Q : int⏎        }",
    "⏎    { Q : int }",
    "⏎    {⏎        Q : int⏎    }",
    " A",
    " A of int",
    "⏎    A",
    "⏎    A of int",
    " | A",
    "⏎    | A⏎    | B",
    "⏎    A⏎    | B",
    " A = 1",
    "⏎    | A = 1⏎    | B = 2",
    "⏎    _",
    "⏎    1",
    "⏎    -1",
    " int list",
    "⏎    int list",
    " int -> int",
    " (int⏎    * int)",
    " List<⏎    int>",
    "⏎    (⏎    int⏎    )",
    " {| X: int |}",
    " {|⏎    X: int |}",
    " class end",
    "⏎    class⏎    end",
    "⏎    struct⏎    val X: int⏎    end",
];

/// What follows the body. `⏎` is a line break and the follower's own column.
const FOLLOWERS: &[&str] = &[
    "",
    "with member x.P = 1",
    "with⏎    member x.P = 1",
    "with member x.P = 1 end",
    "with end",
    "member x.P = 1",
    "and U = int",
    "let y = 1",
    "use y = 1",
    "do ()",
    "f x",
    "type U = int",
    "module N = P",
    "module N =⏎    let y = 1",
    "open S",
    "open type S",
    "exception F",
    "extern void Foo()",
    "#r \"a\"",
    "[<A>] type U = int",
    "[<A>] module N = P",
    "[<A>] exception F",
    "[<A>] extern void Foo()",
    "[<A>] let y = 1",
    "[<A>]⏎type U = int",
    "[<assembly: A>] do ()",
];

/// [`FOLLOWERS`] for a signature file.
const SIGNATURE_FOLLOWERS: &[&str] = &[
    "",
    "with member P : int",
    "with⏎    member P : int",
    "with member P : int end",
    "with end",
    "member P : int",
    "and U = int",
    "val y : int",
    "type U = int",
    "module N = P",
    "module N =⏎    val y : int",
    "open S",
    "exception F",
    "#r \"a\"",
    "[<A>] type U = int",
    "[<A>] module N = P",
    "[<A>] exception F",
    "[<A>] val y : int",
];

const UPDATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
                      parser_diff_type_body_with_grid::";

const COLUMNS: &[usize] = &[0, 2, 3, 4, 5, 6, 8, 10, 12];

fn cells(followers: &[&str], after: &str) -> Vec<String> {
    let at = |text: &str, column: usize| text.replace('⏎', &format!("\n{:column$}", ""));
    let mut out = Vec::new();
    for &(header, column) in HEADERS {
        for body in BODIES {
            for follower in followers {
                for past in COLUMNS {
                    for after in ["", after] {
                        let mut source =
                            format!("{header}{:column$}type T ={}\n", "", at(body, column));
                        if !follower.is_empty() {
                            let past = column + past;
                            source += &format!("{:past$}{}\n", "", at(follower, past));
                        } else if *past > 0 {
                            continue;
                        }
                        if !after.is_empty() {
                            source += &format!("{:column$}{after}\n", "");
                        }
                        out.push(source);
                    }
                }
            }
        }
    }
    out
}

/// How we differ from FCS on `source`, a signature file, or `None` if we agree.
fn signature_difference(source: &str) -> Option<&'static str> {
    catch_unwind_silent(|| assert_verdicts_and_trees_match_in(source, ".fsi")).err()?;
    let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
    Some(match message.lines().next().unwrap_or_default() {
        line if line.ends_with("we reject, FCS accepts") => "FCS accepts, we reject",
        line if line.ends_with("we accept, FCS rejects") => "FCS rejects, we accept",
        line if line.starts_with("AST divergence") => "both accept, with different trees",
        _ => panic!("{source:?}: {message}"),
    })
}

#[test]
fn what_follows_a_types_body() {
    let cases: Vec<_> = cells(FOLLOWERS, "let z = 3")
        .into_iter()
        .enumerate()
        .map(|(n, source)| (n.to_string(), source))
        .collect();
    check_sources_no_worse_than_on_main(
        "type_body",
        Compared::Verdicts,
        UPDATE,
        &cases,
        &[],
        std::env::var("BORZOI_TYPE_BODY_EXPLAIN").ok().as_deref(),
    );
}

#[test]
fn what_follows_a_types_body_in_a_signature() {
    let sources = cells(SIGNATURE_FOLLOWERS, "val z : int");
    let found = par_map(sources.len(), |i| signature_difference(&sources[i]));
    let lines = sources.iter().zip(&found).filter_map(|(source, found)| {
        let key = source.trim_end().replace('\n', "⏎");
        found.map(|what| (key, what.to_owned()))
    });
    let actual = Manifest::from_keyed(lines).expect("one line per cell");
    check_manifest("type_body_signature", &actual, UPDATE);
}

/// A definition on the line that closes a body with a separator has none of its own, so
/// the body must leave that one to it.
#[test]
fn a_definition_that_closes_a_body() {
    for follower in ["extern void Foo()", "[<A>] extern void Foo()", "#r \"a\""] {
        let source = format!("type T = (int\n    * int)\n    {follower}\n");
        assert!(
            assert_verdicts_and_trees_match_in(&source, ".fs"),
            "FCS rejects {source:?}",
        );
    }
}

/// The error for a member that can't follow the body is on the member's keyword.
#[test]
fn a_member_under_a_lone_name_in_a_signature_is_reported_at_its_keyword() {
    for member in [
        "member P : int",
        "val P : int",
        "static member P : int",
        "inherit C",
    ] {
        let body = format!("type T =\n    A\n    {member}\n");
        let keyword = member.split(' ').next().expect("a keyword");
        let errors = parse_sig(&body).errors;
        let spans: Vec<_> = errors.iter().map(|e| &body[e.span.clone()]).collect();
        assert_eq!(spans, [keyword], "{body:?}: {errors:?}");
    }
}

/// A stray closer under the body gets the same separator. FCS keeps the definition
/// after it.
#[test]
fn a_stray_closer_under_a_body_loses_no_definition() {
    for body in ["{ X : int }", "| A", "int list"] {
        for closer in [")", "}"] {
            for next in ["type V = int", "module N =\n    let y = 1"] {
                let source = format!("type T =\n    {body}\n    {closer}\n{next}\nlet z = 3\n");
                assert_recovered_trees_agree(&source, 2);
            }
        }
    }
}
