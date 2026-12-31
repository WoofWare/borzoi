//! Differential test (`parser::parse` vs FCS): one definition after another in a
//! module, at every column round it, so with and without a separator between.
//!
//! FCS's `moduleDefns` (`pars.fsy`) lets a definition follow another directly
//! (`moduleDefnOrDirective moduleDefns`), where an expression needs a separator
//! on each side. The lex filter gives one to a line at the block's own column
//! alone, so a definition further right has none:
//!
//! ```text
//! module B =
//!     let y = 1
//!  module C =
//!     let z = 1
//! ```
//!
//! Nothing here hard-codes which cells FCS accepts. These are left out, as they
//! differ for other reasons:
//!
//! - a `let` or an `extern` as the second, and an attributed `let` as either:
//!   FCS rejects most of what may follow a `let` that isn't light, and our lex
//!   filter doesn't report it (WoofWare/borzoi#2118);
//! - a `type` or `module` on the line of another type (WoofWare/borzoi#2124);
//! - a line left of the contents of the file's own module (WoofWare/borzoi#2293).

use crate::common::{assert_parse_verdicts_match, fcs_ast_batch, fcs_parse_had_errors, par_map};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

const FIRST: &[&str] = &[
    "let x = 1",
    "let f a =\n    a",
    "use d = 1",
    "let x = 1 in",
    "[<Measure>] type m",
    "type T = int",
    "type T() =\n    member _.M = 1",
    "type T with\n    member _.M = 1",
    "type T with member _.M = 1; member _.N = 2",
    "type T with\n    member _.M = 1; member _.N = 2",
    "type T() =\n    interface I with member _.M = 1; member _.N = 2",
    "type T = { X: int }",
    "type T =\n    | A\n    | B",
    "type T() = class end",
    "[<A>] type T = int",
    "exception E",
    "exception E with\n    member _.M = 1",
    "open S",
    "module N = P.Q",
    "module N =\n    let y = 1",
    "module N =\n    let y = 1\n    let z = 2",
    "module N = begin let y = 1 end",
    "module N = begin\n    let y = 1\nend",
    "module N =\n    type T = int",
    "module N =\n    open S",
    "[<A>] module N =\n    let y = 1",
    "extern int f(int x)",
    "#nowarn \"1\"",
    "#I \"a\"",
];

const SECOND: &[&str] = &[
    "module C =\n    let v = 2",
    "module C = P.Q",
    "module C = begin let v = 2 end",
    "module rec C =\n    let v = 2",
    "module private C =\n    let v = 2",
    "[<A>] module C =\n    let v = 2",
    "[<A>]\nmodule C =\n    let v = 2",
    "type U = int",
    "type U() =\n    member _.P = 1",
    "[<A>] type U = int",
    "[<A>]\ntype U = int",
    "exception F",
    "[<A>] exception F",
    "exception F of int",
    "open Z",
    "open type Z",
    "#nowarn \"2\"",
    "#I \"b\"",
];

/// What holds the two: the text before, their column, and the text after.
const CONTAINERS: &[(&str, usize, &str)] = &[
    ("", 0, ""),
    ("module M\n", 0, ""),
    ("namespace X\n", 0, ""),
    ("module A =\n", 4, ""),
    ("module A =\n", 4, "let z = 3\n"),
    ("module A = begin\n", 4, "end\nlet z = 3\n"),
    // The `begin` further left than the attributes or the `open` before a `type`.
    ("module A =\n begin\n", 1, " end\nlet z = 3\n"),
    ("module A =\n   begin\n", 5, "   end\nlet z = 3\n"),
    // And the `end` further left than that.
    ("module A =\n   begin\n", 5, " end\nlet z = 3\n"),
    ("module A =\n  module B =\n", 6, "let z = 3\n"),
];

/// The second definition's column, less the first's.
const OFFSETS: &[isize] = &[-2, -1, 0, 1, 2, 4, 5, 8];

fn put(text: &str, column: usize) -> String {
    text.lines()
        .map(|line| format!("{:column$}{line}\n", ""))
        .collect()
}

fn cells() -> Vec<String> {
    let mut out = Vec::new();
    for &(before, column, after) in CONTAINERS {
        for first in FIRST {
            for second in SECOND {
                for &offset in OFFSETS {
                    if let Some(at) = column.checked_add_signed(offset) {
                        let (first, second) = (put(first, column), put(second, at));
                        out.push(format!("{before}{first}{second}{after}"));
                    }
                }
                // The first right of column 0, with no header above it.
                if before.is_empty() {
                    for at in [1, 3] {
                        out.push(format!("{}{}", put(first, at), put(second, 0)));
                    }
                }
                let named = ["type", "module", "[<A>] type", "[<A>] module"];
                if !second.contains('\n') && !named.iter().any(|n| second.starts_with(n)) {
                    let first = put(first, column);
                    out.push(format!("{before}{} {second}\n{after}", first.trim_end()));
                }
            }
        }
    }
    out
}

#[test]
fn a_definition_after_another() {
    let cells = cells();
    let accepted = check(&cells);
    assert!(
        accepted > 0 && accepted < cells.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        cells.len(),
    );
}

/// An abbreviation is one whatever separators end its body, and what follows the
/// module may have none before it.
#[test]
fn separators_after_an_abbreviation() {
    let mut out = Vec::new();
    for path in ["P", "P.Q", "global.P"] {
        for separators in [
            " ;",
            ";",
            " ; ;",
            "\n    ;",
            "\n    ;\n    ;",
            ";\n    ;",
            "\n  ;",
            "\n;",
            " ;;",
        ] {
            for body in [
                format!("module N = {path}"),
                format!("module N =\n    {path}"),
            ] {
                for next in ["", "module O = R\n", " module O = R\n", "  type U = int\n"] {
                    out.push(format!("{body}{separators}\n{next}"));
                }
            }
        }
    }
    assert_eq!(check(&out), out.len(), "FCS accepts them all");
}

/// The end of a module doesn't end an attributed `let` that its body ends in, so
/// FCS rejects a definition further right than the module. It takes an `open`
/// there, and we don't (WoofWare/borzoi#2118).
#[test]
fn a_definition_after_a_module_that_ends_in_an_attributed_let() {
    let mut out = Vec::new();
    for second in [
        "type T = int",
        "module C = P",
        "exception E",
        "[<A>] type T = int",
    ] {
        for column in 1..4 {
            out.push(put("module N =\n    [<A>] let y = 1", 0) + &put(second, column));
        }
    }
    let accepted = check(&out);
    assert_eq!(accepted, 0, "FCS rejects them all");
}

/// `;;` ends an attributed `let`, whatever comes after it on the line: an `in`
/// there is another `let`'s, and doesn't make this one an expression.
#[test]
fn a_let_after_an_attributed_let() {
    let mut out = Vec::new();
    for attribute in ["[<A>] ", "[<A>]\n", "[<A>]\n[<B>] "] {
        for second in ["let g x = 1", "let y = 1 in f y", "type U = int", "f 1"] {
            for third in ["", "type T = int\n", "module N = M\n", "open System\n"] {
                out.push(format!("{attribute}let f x = 1;; {second}\n{third}"));
            }
        }
    }
    let accepted = check(&out);
    assert!(accepted > 0, "FCS accepts none of them");
}

/// FCS accepts an `in` between an attributed `let` and a definition, and we don't.
/// The definition's name isn't that `let`'s body, so we reject the source rather than
/// take the attribute off and accept it.
#[test]
fn an_attributed_let_with_an_in_before_a_definition_is_rejected() {
    for next in ["type T = int", "module N = M"] {
        let source = format!("[<A>]\nlet f x = 1 in {next}\n");
        let file = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::fs::write(file.path(), &source).expect("write source");
        assert!(
            !fcs_parse_had_errors(&fcs_ast_batch(file.path())),
            "FCS rejects {source:?}",
        );
        assert!(
            !borzoi_cst::parser::parse(&source).errors.is_empty(),
            "{source:?} is accepted: hold it to FCS's tree instead",
        );
    }
}

/// Hold every cell to FCS, and count those it accepts.
fn check(cells: &[String]) -> usize {
    let results = par_map(cells.len(), |i| {
        catch_unwind_silent(|| assert_parse_verdicts_match(&cells[i])).map_err(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            message.lines().next().unwrap_or_default().to_owned()
        })
    });
    let accepted = results.iter().filter(|r| matches!(r, Ok(true))).count();
    let failures: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    accepted
}
