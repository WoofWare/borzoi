//! Generate F# source for tests that exercise very deep syntax trees.
//!
//! For example, each argument in `f a a a` adds a level to the tree. The
//! parser can build the chain in a loop, but a recursive traversal might
//! overflow its stack trying to visit the same chain.
//!
//! Use [`SHAPES`] to test the parser. Check that the [`SHORT`] input parses
//! cleanly first. A syntax error at the start of a file could otherwise
//! prevent the test from ever building a deep tree.
//!
//! Use [`cases`] to test code that consumes a parsed tree. The list
//! includes two lengths for each template. Some consumers skip declarations with errors,
//! so they need the longest input the parser accepts without a diagnostic.
//! Others must also handle trees that reach the parser's height limit.

/// Which F# file format to use when parsing a generated input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Impl,
    Sig,
}

/// A template for repeating one F# construct. The template can produce
/// a flat list or a nested expression, depending on the grammar.
///
/// ```
/// use borzoi_oracle_harness::repetition_shapes::{Kind, Shape};
///
/// let calls = Shape {
///     name: "application",
///     kind: Kind::Impl,
///     head: "let result = f",
///     unit: " a",
///     tail: "\n",
///     indent: 0,
/// };
/// assert_eq!(calls.source(3), "let result = f a a a\n");
/// ```
pub struct Shape {
    pub name: &'static str,
    pub kind: Kind,
    /// Text before the first repetition.
    pub head: &'static str,
    /// Text to repeat. Use [`REPEAT_INDEX`] to give each declaration a
    /// different name so that duplicate detection doesn't skip it.
    pub unit: &'static str,
    /// Text after the last repetition.
    pub tail: &'static str,
    /// Extra spaces per level. The first copy has no indentation. With
    /// `indent = 2` the second has two spaces, the third has four, and
    /// so on through the final `tail`.
    pub indent: usize,
}

/// Replaced in a [`Shape`]'s `unit` by the repeat's index (`0`, `1`, …).
pub const REPEAT_INDEX: &str = "{i}";

impl Shape {
    /// Generate the source with `n` copies of [`Self::unit`].
    pub fn source(&self, n: usize) -> String {
        let mut s = String::new();
        s.push_str(self.head);
        for i in 0..n {
            s.extend(std::iter::repeat_n(' ', i * self.indent));
            if self.unit.contains(REPEAT_INDEX) {
                s.push_str(&self.unit.replace(REPEAT_INDEX, &i.to_string()));
            } else {
                s.push_str(self.unit);
            }
        }
        s.extend(std::iter::repeat_n(' ', n * self.indent));
        s.push_str(self.tail);
        s
    }

    /// The number of repetitions for a parser stress test. Use fewer
    /// for indented source because its size grows quadratically.
    pub fn long(&self) -> usize {
        if self.indent == 0 {
            LONG
        } else {
            LONG_INDENTED
        }
    }

    /// Can this source go inside a nested module? We exclude signatures,
    /// whole-file module headers and shapes that already use indentation.
    pub fn nestable(&self) -> bool {
        self.kind == Kind::Impl && self.indent == 0 && !self.head.starts_with("module ")
    }
}

const fn impl_shape(
    name: &'static str,
    head: &'static str,
    unit: &'static str,
    tail: &'static str,
) -> Shape {
    Shape {
        name,
        kind: Kind::Impl,
        head,
        unit,
        tail,
        indent: 0,
    }
}

const fn sig_shape(
    name: &'static str,
    head: &'static str,
    unit: &'static str,
    tail: &'static str,
) -> Shape {
    Shape {
        name,
        kind: Kind::Sig,
        head,
        unit,
        tail,
        indent: 0,
    }
}

const fn indented(shape: Shape, indent: usize) -> Shape {
    Shape { indent, ..shape }
}

/// The grammar's repetition forms, by syntactic category.
pub const SHAPES: &[Shape] = &[
    // ---- application and postfix chains (left-nested, built in a loop) ----
    impl_shape("app", "let x = f", " a", ""),
    impl_shape("app_offside_args", "let x =\n  f\n", "    a\n", ""),
    impl_shape("high_precedence_paren_app", "let x = f", "(a)", ""),
    impl_shape("high_precedence_brack_index", "let x = a", "[0]", ""),
    impl_shape("dot_index", "let x = a", ".[0]", ""),
    impl_shape("dot_get", "let x = a", ".b", ""),
    impl_shape("method_call", "let x = a", ".M()", ""),
    impl_shape("generic_method_call", "let x = a", ".M<int>()", ""),
    impl_shape("dynamic_get", "let x = a", "?b", ""),
    impl_shape("underscore_dot_lambda", "let x = _", ".b", ""),
    impl_shape("upcast", "let x = a", " :> obj", ""),
    impl_shape("downcast", "let x = a", " :?> obj", ""),
    // ---- infix operators, one per precedence class ----
    impl_shape("op_add", "let x = a", " + a", ""),
    impl_shape("op_sub", "let x = a", " - a", ""),
    impl_shape("op_mul", "let x = a", " * a", ""),
    impl_shape("op_div", "let x = a", " / a", ""),
    impl_shape("op_mod", "let x = a", " % a", ""),
    impl_shape("op_pow", "let x = a", " ** a", ""),
    impl_shape("op_pipe", "let x = a", " |> f", ""),
    impl_shape("op_pipe_offside", "let x =\n  a\n", "  |> f\n", ""),
    impl_shape("op_add_offside", "let x =\n  a\n", "  + a\n", ""),
    impl_shape("op_compose", "let x = f", " >> f", ""),
    impl_shape("op_and", "let x = a", " && a", ""),
    impl_shape("op_or", "let x = a", " || a", ""),
    impl_shape("op_eq", "let x = a", " = a", ""),
    impl_shape("op_lt", "let x = a", " < a", ""),
    impl_shape("op_bitand", "let x = a", " &&& a", ""),
    impl_shape("op_bitor", "let x = a", " ||| a", ""),
    impl_shape("op_shl", "let x = a", " <<< a", ""),
    impl_shape("op_dollar", "let x = a", " $ a", ""),
    impl_shape("op_append", "let x = a", " @ a", ""),
    impl_shape("op_concat", "let x = a", " ^ a", ""),
    impl_shape("op_cons", "let x = a", " :: a", ""),
    impl_shape("op_assign", "let x = a", " := a", ""),
    impl_shape("op_custom", "let x = a", " >>= f", ""),
    // ---- sequences of expressions ----
    impl_shape("seq_inline", "let x = (a", "; a", ")"),
    impl_shape("seq_lines", "let f () =\n", "  a ()\n", "  ()\n"),
    impl_shape("let_chain", "let f () =\n", "  let a = 0\n", "  a\n"),
    impl_shape("use_chain", "let f () =\n", "  use a = b\n", "  a\n"),
    impl_shape("do_chain", "let f () =\n", "  do ()\n", "  ()\n"),
    impl_shape(
        "if_then_stmts",
        "let f () =\n",
        "  if a then ()\n",
        "  ()\n",
    ),
    impl_shape(
        "ce_let_bang",
        "let x =\n  async {\n",
        "    let! a = b\n",
        "    return a\n  }\n",
    ),
    impl_shape("ce_yield", "let x =\n  seq {\n", "    yield 0\n", "  }\n"),
    impl_shape("elif", "let x = if a then 0", " elif a then 0", " else 0"),
    // ---- collections and other flat repeats ----
    impl_shape("tuple", "let x = a", ", a", ""),
    impl_shape("struct_tuple", "let x = struct (a", ", a", ")"),
    impl_shape("list_inline", "let x = [a", "; a", "]"),
    impl_shape("list_lines", "let x =\n  [\n", "    a\n", "  ]\n"),
    impl_shape("array", "let x = [|a", "; a", "|]"),
    impl_shape("record", "let x = { a = 0", "; a = 0", " }"),
    impl_shape("anon_record", "let x = {| a = 0", "; a = 0", " |}"),
    impl_shape("interpolated_fills", "let x = $\"", "{a}", "\""),
    impl_shape(
        "match_arms",
        "let x =\n  match a with\n",
        "  | 0 -> 0\n",
        "",
    ),
    impl_shape("function_arms", "let f =\n  function\n", "  | 0 -> 0\n", ""),
    impl_shape(
        "try_with_arms",
        "let x =\n  try a\n  with\n",
        "  | _ -> 0\n",
        "",
    ),
    impl_shape("lambda_params", "let f = fun", " a", " -> 0"),
    impl_shape("lambda_chain", "let f = ", "fun a -> ", "0"),
    impl_shape("function_params", "let f", " a", " = 0"),
    impl_shape("attributes", "[<A", "; A", ">]\nlet x = 0\n"),
    // ---- patterns ----
    impl_shape(
        "pat_or",
        "let f x =\n  match x with\n  | 0",
        " | 0",
        " -> 0\n",
    ),
    impl_shape("pat_and", "let f (a", " & a", ") = 0"),
    impl_shape("pat_as", "let f (a", " as b", ") = 0"),
    impl_shape("pat_tuple", "let (a", ", a", ") = 0"),
    impl_shape("pat_list", "let f [a", "; a", "] = 0"),
    impl_shape("pat_cons", "let f (a", " :: a", ") = 0"),
    impl_shape("pat_long_ident", "let f (A", ".A", " a) = 0"),
    // ---- types ----
    impl_shape("type_tuple", "type T = int", " * int", ""),
    impl_shape("type_fun", "type T = int", " -> int", ""),
    impl_shape("type_postfix_app", "type T = int", " list", ""),
    impl_shape("type_long_ident", "type T = A", ".A", ""),
    impl_shape("type_generic_args", "type T = D<int", ", int", ">"),
    impl_shape(
        "type_constraints",
        "let f<'a when 'a : equality",
        " and 'a : equality",
        "> (x: 'a) = x",
    ),
    impl_shape("measure_juxtaposed", "let x = 1.0<m", " m", ">"),
    impl_shape("measure_product", "let x = 1.0<m", " * m", ">"),
    // ---- declarations ----
    impl_shape("top_lets", "", "let a = 0\n", ""),
    impl_shape("open_long_ident", "open A", ".A", "\n"),
    impl_shape("module_long_ident", "module A", ".A", "\nlet x = 0\n"),
    impl_shape("union_cases", "type T =\n", "  | A\n", ""),
    impl_shape("members", "type T() =\n", "  member _.M = 0\n", ""),
    indented(
        impl_shape("nested_modules", "", "module M =\n", "let x = 0\n"),
        2,
    ),
    indented(
        sig_shape(
            "sig_nested_modules",
            "module N\n",
            "module M =\n",
            "val x : int\n",
        ),
        2,
    ),
    sig_shape("sig_vals", "module M\n", "val a : int\n", ""),
    sig_shape("sig_type_tuple", "module M\nval a : int", " * int", "\n"),
    sig_shape(
        "sig_type_postfix_app",
        "module M\nval a : int",
        " list",
        "\n",
    ),
];

/// Templates suitable for [`nested_in_modules`].
pub fn nestable_shapes() -> impl Iterator<Item = &'static Shape> {
    SHAPES.iter().filter(|shape| shape.nestable())
}

/// Repeat count for parser tests without indentation. A construct
/// that nests once per repetition will exceed the parser's height limit.
pub const LONG: usize = 20_000;

/// Repeat count for indented input. Two spaces per level produce about 10 MB.
pub const LONG_INDENTED: usize = 3_000;

/// Repeat count for checking that a template produces valid F#.
pub const SHORT: usize = 4;

/// Number of modules [`nested_in_modules`] wraps around the input.
/// These add depth even if the parser reaches its height limit inside
/// the innermost module.
pub const MODULE_NEST: usize = 400;

/// Repeat count for parser tests inside nested modules. This keeps the
/// indented body to a few megabytes while still testing the height limit.
pub const NESTED_LONG: usize = 3_000;

/// Wrap `src` in [`MODULE_NEST`] nested `module M =` declarations.
pub fn nested_in_modules(src: &str) -> String {
    nested_in_modules_at(src, MODULE_NEST)
}

/// Wrap `src` in `depth` nested `module M =` declarations.
pub fn nested_in_modules_at(src: &str, depth: usize) -> String {
    // The parser finishes each module node after its body, so these
    // levels aren't counted while it parses the innermost expression.
    let mut s = String::new();
    for i in 0..depth {
        s.extend(std::iter::repeat_n(' ', 2 * i));
        s.push_str("module M =\n");
    }
    for line in src.lines() {
        s.extend(std::iter::repeat_n(' ', 2 * depth));
        s.push_str(line);
        s.push('\n');
    }
    s
}

/// Maximum repeat count for tests that consume a parsed tree. Once a
/// chain reaches the parser's height limit, more repetitions make the
/// input longer without making the tree deeper.
pub const CASE_LONG: usize = 2048;

/// Definitions for the names and operators the templates use. For
/// example, type inference may skip both operands of an unknown
/// operator. Defining the operator locally lets the test exercise the
/// entire chain without loading another assembly.
pub const PRELUDE: &str = "\
let a = 0
let b = 0
let f (x: int) = x
let (+) (x: int) (y: int) = x
let (-) (x: int) (y: int) = x
let ( * ) (x: int) (y: int) = x
let (/) (x: int) (y: int) = x
let (%) (x: int) (y: int) = x
let ( ** ) (x: int) (y: int) = x
let (|>) (x: int) (y: int -> int) = y x
let (>>) (x: int -> int) (y: int -> int) = fun (z: int) -> y (x z)
let (&&) (x: int) (y: int) = x
let (||) (x: int) (y: int) = x
let (=) (x: int) (y: int) = x
let (<) (x: int) (y: int) = x
let (&&&) (x: int) (y: int) = x
let (|||) (x: int) (y: int) = x
let (<<<) (x: int) (y: int) = x
let ($) (x: int) (y: int) = x
let (@) (x: int) (y: int) = x
let (^) (x: int) (y: int) = x
let (:=) (x: int) (y: int) = x
let (>>=) (x: int) (y: int -> int) = y x
let (?) (x: int) (y: string) = x
";

/// How to choose a repeat count for a [`Case`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Use [`Case::long`] even if the input triggers a diagnostic about
    /// the height of the tree.
    Long,
    /// Use [`tallest_clean_count`] for consumers that skip declarations
    /// with parse errors.
    TallestClean,
}

/// A template, a choice of whether to wrap it in modules, and a rule
/// for choosing its length.
#[derive(Clone, Copy)]
pub struct Case {
    pub shape: &'static Shape,
    pub nested: bool,
    pub form: Form,
}

impl Case {
    /// The case's name, for a failure message.
    pub fn name(&self) -> String {
        let nested = if self.nested { " (nested)" } else { "" };
        format!("{}{nested} {:?}", self.shape.name, self.form)
    }

    /// Generate the source for `n` repetitions, including any prelude
    /// and enclosing modules. The caller chooses `n` from [`Self::form`].
    pub fn source(&self, n: usize) -> String {
        let body = self.shape.source(n);
        let body = if self.nested {
            nested_in_modules(&body)
        } else {
            body
        };
        format!("{}{body}", self.prelude())
    }

    /// Return [`PRELUDE`] for implementation files unless a `module` or
    /// `namespace` header must come first. Return an empty string for all other
    /// inputs.
    pub fn prelude(&self) -> &'static str {
        let header = ["module ", "namespace "]
            .iter()
            .any(|header| self.shape.head.starts_with(header));
        if self.shape.kind == Kind::Impl && !header {
            PRELUDE
        } else {
            ""
        }
    }

    /// The repeat count of [`Form::Long`].
    pub fn long(&self) -> usize {
        self.shape.long().min(CASE_LONG)
    }
}

/// Return both lengths of every template, with extra cases inside
/// modules wherever possible. The order is fixed so a parent and child
/// process can identify each case by its index.
pub fn cases() -> Vec<Case> {
    SHAPES
        .iter()
        .map(|shape| (shape, false))
        .chain(nestable_shapes().map(|shape| (shape, true)))
        .flat_map(|(shape, nested)| {
            [Form::Long, Form::TallestClean].map(|form| Case {
                shape,
                nested,
                form,
            })
        })
        .collect()
}

/// Find the largest repeat count in `SHORT..=case.long()` for which
/// `parses_cleanly` accepts the generated source. Once a count fails,
/// all larger counts must fail too.
///
/// # Panics
///
/// Panics if the [`SHORT`] version fails to parse.
pub fn tallest_clean_count(case: &Case, mut parses_cleanly: impl FnMut(&str) -> bool) -> usize {
    assert!(
        parses_cleanly(&case.source(SHORT)),
        "{}: the short form must parse cleanly",
        case.name()
    );
    tallest_clean_height(case.long(), |n| parses_cleanly(&case.source(n))).unwrap_or(case.long())
}

/// The most repeats, up to `long`, for which `parses_cleanly` holds, or `None` if
/// it still does at `long`. It must hold at [`SHORT`].
pub fn tallest_clean_height(
    long: usize,
    mut parses_cleanly: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let mut clean = SHORT;
    // Double the length up to the first failure, then bisect. Starting
    // halfway to the limit can waste megabytes on nested source.
    let mut stopped = loop {
        let next = (clean * 2).min(long);
        if !parses_cleanly(next) {
            break next;
        }
        if next == long {
            return None;
        }
        clean = next;
    };
    while stopped - clean > 1 {
        let mid = clean + (stopped - clean) / 2;
        if parses_cleanly(mid) {
            clean = mid;
        } else {
            stopped = mid;
        }
    }
    Some(clean)
}
