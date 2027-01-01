//! Differential test against FCS: an operator written after the type of a cast
//! or a type test.
//!
//! F#'s grammar (`pars.fsy`) reads two kinds of operator as a part of the type,
//! and refuses most of them there:
//!
//! * `@`, `^` and those that start the same way (`INFIX_AT_HAT_OP`). One starts an
//!   exponent (`m^2`) or, after the whole type, a type variable (`int[] ^a`), and it
//!   has to be `^` or `^-`. So `x :> int @ y` is an error, and so is `x :> int[] @ y`.
//!   After `| null` neither can stand, and the operator ends the type:
//!   `x :> string | null @ y` is `(x :> string | null) @ y`.
//! * `mod`, `*`, `/` and those that start the same way
//!   (`INFIX_STAR_DIV_MOD_OP`), after any part of a tuple type. All but `*` and `/`
//!   are errors. `%` and `%%` are another token.
//!
//! Every other operator ends the type, and takes the cast as its left operand.
//!
//! Each file has one of [`CASTS`], one of [`TYPES`], and an operator: every run of
//! one or two operator characters but `.`, and each of [`WORDS`]. [`VALID`] has files
//! that F# accepts where the operator comes after the type and isn't in it. We must
//! accept what F# accepts, with its tree, and reject what it rejects.

use std::io::Write as _;

use crate::common::{fcs_ast_batch, fcs_parse_had_errors, normalised_ast, par_map};

const CASTS: &[&str] = &[":>", ":?>", ":?"];

const TYPES: &[&str] = &[
    // Atomic types, and types that end in one.
    "int",
    "A.B",
    "'a",
    "^a",
    "_",
    "(int)",
    "#seq",
    "#seq<int>",
    "list<int>",
    "float<m^2>",
    "{| A : int |}",
    "struct (int * int)",
    "int list",
    "int[] list",
    "int * int",
    "int[] * int",
    "int -> int",
    "'a & #b",
    "'a :> b",
    // Types that end in something else.
    "int[]",
    "int list[,]",
    "int * int[]",
    "int -> int[]",
    "string | null",
    "(string | null)",
    "int -> string | null",
    // With an exponent.
    "m^2",
    "m^-2",
    "m^(1/2)",
    "'a^2",
    "(m)^2",
    "list<int>^2",
    "m^2^3",
    "int m^2",
    "int * m^2",
];

/// The operators that are words, and some of three characters.
const WORDS: &[&str] = &[
    "mod", "land", "lor", "lxor", "lsl", "lsr", "asr", "or", "***", ".**", "..*", ".@@", "$.*",
    "?.^", "<*>", ">>=", "|||", "&&&", "^^^", "@>@",
];

/// Where the cast is written, `@` standing for it.
const CONTEXTS: &[&str] = &[
    "let y = [@]\n",
    "let y = (@)\n",
    "let y = @\n",
    "let y = f (@) z\n",
    "let y =\n    if b then @ else z\n",
    "let y = { A = @ }\n",
    "match @ with _ -> ()\n",
    "let y =\n    @\n",
];

/// Files that F# accepts.
const VALID: &[&str] = &[
    "let y = (x :> int list) @ rest\n",
    "let y = (x :?> int) mod 2\n",
    "let y = f (x :> int) *+ 2\n",
    "let y = [x :> int] @ rest\n",
    "let y = seq { x :> int } @@ rest\n",
    "let y = { A = x :> int } ^^ rest\n",
    "let y = (x :> string | null) @ rest\n",
    "let y = x :> string | null @ rest\n",
    "let y = x :> list<int> |> f\n",
    "let y = x :> float<m^2>\n",
    "let y = x :> float<m^2/s>\n",
    "let y = if b then x :> int list else z @ rest\n",
    "let y = (x :> int list), z @ rest\n",
    "let y =\n    let z = x :> int\n    z mod 2\n",
    "let y = match x with :? int as z when z mod 2 = 0 -> z | _ -> 0\n",
    "let f (x : int list) = x @ rest\n",
    "let f x : int list = x @ rest\n",
    "let f : int -> int = fun x -> x mod 2\n",
    "let y = typeof<int> @ rest\n",
    "let y = f<int> mod rest\n",
];

/// Every run of `len` operator characters (F#'s `op_char`, `lex.fsl`).
fn runs(len: usize) -> Vec<String> {
    let mut runs = vec![String::new()];
    for _ in 0..len {
        runs = runs
            .iter()
            .flat_map(|run| {
                "!$%&*+-./<=>?@^|~:"
                    .chars()
                    .map(move |c| format!("{run}{c}"))
            })
            .collect();
    }
    runs
}

fn sources() -> Vec<String> {
    // `x :> int . rest` has no operator in it.
    let mut operators = runs(1);
    operators.retain(|run| run != ".");
    operators.extend(runs(2));
    operators.extend(WORDS.iter().map(|word| word.to_string()));
    let mut sources = Vec::new();
    for (c, cast) in CASTS.iter().enumerate() {
        for (t, ty) in TYPES.iter().enumerate() {
            for (o, operator) in operators.iter().enumerate() {
                let context = CONTEXTS[(c + t + o) % CONTEXTS.len()];
                // The operator on a new line in two of four files: further in than
                // the cast, and where a line of its block would start.
                let space = [" ", " ", "\n             ", "\n    "][(t + o) % 4];
                let cast = format!("x {cast} {ty}{space}{operator} rest");
                sources.push(context.replace('@', &cast));
            }
        }
    }
    sources
}

/// What is wrong with our parse of `source`, if anything, and whether F#
/// accepts it.
fn grade(source: &str) -> (bool, Option<&'static str>) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let wrong = match (fcs_accepts, parse.errors.is_empty()) {
        (true, false) => Some("F# accepts it, and we don't"),
        (false, true) => Some("we accept it, and F# doesn't"),
        (true, true) => (normalised_ast::normalise_parse(&parse)
            != normalised_ast::normalise_fcs_dump(&json))
        .then_some("the trees differ"),
        (false, false) => None,
    };
    (fcs_accepts, wrong)
}

#[test]
fn an_operator_after_the_type_of_a_cast_matches_fcs() {
    let sources = sources();
    let graded = par_map(sources.len(), |i| grade(&sources[i]));
    let wrong: Vec<String> = sources
        .iter()
        .zip(&graded)
        .filter_map(|(source, (_, wrong))| Some(format!("{source:?}: {}", (*wrong)?)))
        .collect();
    let accepted = graded.iter().filter(|(accepts, _)| *accepts).count();
    eprintln!("F# accepts {accepted} of {} files", sources.len());
    assert!(
        accepted > sources.len() / 10,
        "F# accepts only {accepted} files"
    );
    assert!(
        wrong.is_empty(),
        "{} of {} files are wrong:\n{}",
        wrong.len(),
        sources.len(),
        wrong.join("\n")
    );
}

#[test]
fn an_operator_after_a_finished_type_is_no_part_of_it() {
    for source in VALID {
        let (fcs_accepts, wrong) = grade(source);
        assert!(fcs_accepts, "F# rejects {source:?}");
        assert_eq!(wrong, None, "{source:?}");
    }
}
