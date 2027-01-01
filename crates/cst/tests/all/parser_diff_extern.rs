//! Differential test (`parser::parse` vs FCS): `extern` DllImport declarations
//! (FCS's `cPrototype`, `pars.fsy:3186`). An `extern cRetType opt_access ident
//! ( externArgs )` lowers to a `SynModuleDecl.Let([binding])` whose binding has
//! `SynLeadingKeyword.Extern`, head pattern `LongIdent(name, Pats [Tuple
//! [Typed(Wild|Named, cType) …]])`, the C return type in `returnInfo`, and a
//! synthetic `failwith "…"` RHS. The normaliser compares the leading keyword,
//! the attributes, the name+typed-arg pattern, the return type, and the
//! synthetic RHS.
//!
//! PR 1 covered the core grammar with **plain-path** argument types (`int`,
//! `string`, `System.IntPtr`, a bare `byref` path, …), `void`/typed returns,
//! `opt_access`, and leading + argument attributes. PR 2 adds the C-type
//! modifiers (`T&`, `T*`, `T[]`, `void*`). A grid crosses them, and `| null`,
//! with the places a type stands.

use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
use crate::common::recovery::{fcs_units, our_units};
use crate::common::{assert_asts_match, assert_verdicts_match_on, fcs_ast_batch, par_map};
use std::ops::Range;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse, parse_with_options};
use borzoi_cst::syntax::{AstNode, ExternCTypeBase, ExternCTypeSuffix, ExternDecl};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

fn extern_return_info(src: &str) -> borzoi_cst::syntax::ExternRet {
    parse(src)
        .root
        .descendants()
        .find_map(ExternDecl::cast)
        .expect("fixture must contain an extern declaration")
        .return_info()
        .expect("extern declaration must contain return info")
}

// ---- core forms -----------------------------------------------------------

/// The canonical no-arg `void` extern (`SynLeadingKeyword.Extern`, `unit`
/// return, empty arg tuple).
#[test]
fn diff_ast_extern_void_no_args() {
    assert_asts_match("extern void Meh()\n");
}

#[test]
fn extern_return_is_void_is_bare_void_only() {
    let bare_void = extern_return_info("extern void Meh()\n");
    assert!(bare_void.is_void());
    assert!(bare_void.ty().is_none());
    assert!(
        matches!(bare_void.c_type_base(), Some(ExternCTypeBase::Void(tok)) if tok.text() == "void")
    );
    assert_eq!(bare_void.c_type_suffixes().count(), 0);

    // An error, whose tree still holds the `null`.
    assert!(!extern_return_info("extern void | null Meh()\n").is_void());

    let void_ptr = extern_return_info("extern void* Read()\n");
    assert!(!void_ptr.is_void());
    assert!(void_ptr.ty().is_none());
    assert!(
        matches!(void_ptr.c_type_base(), Some(ExternCTypeBase::Void(tok)) if tok.text() == "void")
    );
    let suffixes: Vec<_> = void_ptr.c_type_suffixes().collect();
    assert!(
        matches!(suffixes.as_slice(), [ExternCTypeSuffix::Pointer(star)] if star.text() == "*")
    );
}

/// A typed return with no args (`extern int a()`).
#[test]
fn diff_ast_extern_typed_return_no_args() {
    assert_asts_match("extern int a()\n");
}

/// A single named path-typed argument (`extern int A(int a)`).
#[test]
fn diff_ast_extern_one_arg() {
    assert_asts_match("extern int A(int a)\n");
}

/// A `string` argument (the `SanityCheck01`/`puts` shape).
#[test]
fn diff_ast_extern_string_arg() {
    assert_asts_match("extern int puts(string c)\n");
}

/// Two path-typed arguments (`extern bool Beep(int frequency, int duration)`).
#[test]
fn diff_ast_extern_two_args() {
    assert_asts_match("extern bool Beep(int frequency, int duration)\n");
}

/// A dotted-path argument type and a bare `byref` *path* (not the `&` modifier)
/// — the `SyntaxTree/Extern/Extern 01.fs` shape (return type `ReturnCode`).
#[test]
fn diff_ast_extern_dotted_and_byref_path() {
    assert_asts_match("extern ReturnCode GetParent(System.IntPtr inRef, byref outParentRef)\n");
}

/// An *unnamed* argument (`externArg = opt_attributes cType` → `Typed(Wild, …)`).
#[test]
fn diff_ast_extern_unnamed_arg() {
    assert_asts_match("extern bool Contains(ExplicitPoint)\n");
}

// ---- opt_access -----------------------------------------------------------

/// `private` between the return type and the name (`extern int private c()`).
#[test]
fn diff_ast_extern_access_private() {
    assert_asts_match("extern int private c()\n");
}

/// `public` accessibility (`extern int public b()`).
#[test]
fn diff_ast_extern_access_public() {
    assert_asts_match("extern int public b()\n");
}

// ---- attributes -----------------------------------------------------------

/// The headline use: a leading `[<DllImport(...)>]` attribute attaches to the
/// binding (FCS's `SynBinding.attributes`).
#[test]
fn diff_ast_extern_dllimport_attr() {
    assert_asts_match("[<DllImport(\"msvcrt.dll\")>]\nextern int puts(string c)\n");
}

/// An attribute on an argument (`extern int A([<myAttrib>] int a)` — the
/// `InExternDecl.fs` regression shape).
#[test]
fn diff_ast_extern_arg_attr() {
    assert_asts_match("extern int A([<myAttrib>] int a)\n");
}

// ---- C type modifiers -----------------------------------------------------

/// A postfix managed-byref argument (`T&`) with no argument name.
#[test]
fn diff_ast_extern_postfix_byref_unnamed_arg() {
    assert_asts_match("extern bool PointInRect(ExplicitRect&, ExplicitPoint)\n");
}

/// A postfix managed-byref argument (`T&`) with an argument name.
#[test]
fn diff_ast_extern_postfix_byref_named_arg() {
    assert_asts_match("extern bool PointInRect(ExplicitRect& rect, ExplicitPoint pt)\n");
}

/// FCS accepts whitespace before the postfix `&`.
#[test]
fn diff_ast_extern_postfix_byref_spaced_named_arg() {
    assert_asts_match("extern bool CopyFile(char [] src, char [] dst, bool & overwrite)\n");
}

/// Array suffixes are part of the C type in extern prototypes.
#[test]
fn diff_ast_extern_array_args() {
    assert_asts_match("extern bool CopyFile(char[] src, char [] dst)\n");
}

/// Native-pointer suffixes are part of the C type in extern prototypes.
#[test]
fn diff_ast_extern_pointer_arg() {
    assert_asts_match("extern int Read(byte* buffer)\n");
}

/// C-type suffixes recurse: `byte*[]` is an array of native pointers.
#[test]
fn diff_ast_extern_pointer_array_arg() {
    assert_asts_match("extern int Read(byte*[] buffer)\n");
}

/// C-type suffixes recurse: `byte* *` is a native pointer to native pointer.
#[test]
fn diff_ast_extern_pointer_pointer_arg() {
    assert_asts_match("extern int Read(byte* * buffer)\n");
}

/// Argument attributes compose with the C-type modifier forms.
#[test]
fn diff_ast_extern_arg_attr_with_byref() {
    assert_asts_match(
        "extern bool CopyFile([<SomeAttrib>] char [] src, [<SomeAttrib()>] bool & overwrite)\n",
    );
}

/// The C `void*` spelling is a native pointer over void, not the return-only
/// `void` special case.
#[test]
fn diff_ast_extern_void_pointer_arg() {
    assert_asts_match("extern int Read(void* buffer)\n");
}

/// `void*` is also legal as an extern return `cType`.
#[test]
fn diff_ast_extern_void_pointer_return() {
    assert_asts_match("extern void* Read()\n");
}

/// The special extern return `void` case is bare only; `void*` comes through
/// `cType`, but non-pointer void suffixes remain parse errors.
#[test]
fn extern_void_return_rejects_non_pointer_suffixes() {
    use borzoi_cst::parser::parse;

    for src in ["extern void& F()\n", "extern void[] F()\n"] {
        let p = parse(src);
        assert!(
            !p.errors.is_empty(),
            "extern void return suffix must error like FCS does: {src:?}",
        );
        assert_eq!(p.root.text().to_string(), src, "lossless: {src:?}");
    }
}

/// An extern array suffix is only valid when the closing `]` is present.
#[test]
fn extern_array_suffix_requires_closing_bracket() {
    use borzoi_cst::parser::parse;

    for src in ["extern int F(char[ x)\n", "extern int F(char[)\n"] {
        let p = parse(src);
        assert!(
            !p.errors.is_empty(),
            "unterminated extern array suffix must error like FCS does: {src:?}",
        );
        assert_eq!(p.root.text().to_string(), src, "lossless: {src:?}");
    }
}

// ---- placement / separators ----------------------------------------------

/// An extern inside a module body, followed by a sibling `let`.
#[test]
fn diff_ast_extern_in_module_then_let() {
    assert_asts_match("module M\nextern void Meh()\nlet y = 1\n");
}

/// A trailing `;` top-level separator (the `SanityCheck01` shape).
#[test]
fn diff_ast_extern_trailing_semicolon() {
    assert_asts_match("extern int puts(string c);\n");
}

// ---- name grammar: `ident`, not a path ------------------------------------

/// The prototype name is FCS's `ident` — a *single* identifier. A dotted name
/// (`extern int A.B()`) or `global` (`extern int global()`) is an FCS parse
/// error, so we must reject them too rather than claiming a `LONG_IDENT` path and
/// producing a valid-looking prototype. Pins that both forms error and stay
/// lossless.
#[test]
fn extern_non_ident_name_rejects() {
    use borzoi_cst::parser::parse;
    for src in ["extern int A.B()\n", "extern int global()\n"] {
        let p = parse(src);
        assert!(
            !p.errors.is_empty(),
            "extern with a non-ident name must error (FCS does): {src:?}"
        );
        assert_eq!(p.root.text().to_string(), src, "lossless: {src:?}");
    }
}

/// Every `cType` of FCS's grammar with up to three suffixes, `| null` among
/// them, each `*`, `&` and `[]` after a space or not, wherever an `extern` has a type, and near misses. FCS decides each.
#[test]
fn an_externs_type_takes_every_run_of_suffixes() {
    const BASES: &[&str] = &["int", "System.String", "void", "global.N.T", "T<int>", "'a"];
    // A space before a suffix matters: FCS's lex filter takes the `&` of
    // `null &x` for a prefix operator, and that of `null&x` and `null & x` not.
    const SUFFIXES: &[&str] = &[
        "*", " *", "&", " &", "[]", " []", " | null", " |null", " | T", "|",
    ];
    const PLACES: &[&str] = &[
        "extern int f(TYPE)\n",
        "extern int f(TYPE value)\n",
        "extern int f(TYPEvalue)\n",
        "extern int f([<A>] TYPE value, TYPE)\n",
        "extern TYPE f(int value)\n",
        "extern TYPEf(int value)\n",
        "extern TYPE private f()\n",
        "extern int f(\n    TYPE\n    value)\n",
        "[<DllImport(\"x\")>] extern int f(int a, TYPE b)\n",
    ];
    let mut runs = vec![String::new()];
    let mut last = runs.clone();
    for _ in 0..3 {
        last = last
            .iter()
            .flat_map(|run| SUFFIXES.iter().map(move |s| format!("{run}{s}")))
            .collect();
        runs.extend(last.iter().cloned());
    }
    let mut cells = Vec::new();
    for place in PLACES {
        for base in BASES {
            for run in &runs {
                let prototype = place.replace("TYPE", &format!("{base}{run}"));
                cells.push(format!("module M\n{prototype}let after = 1\n"));
            }
        }
    }
    let graded = par_map(cells.len(), |i| {
        let source = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = parse(source);
        let accepted = catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse))
            .map_err(|_| {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                message.lines().next().unwrap_or_default().to_owned()
            })?;
        let within = "module M\n".len()..source.rfind("let after").expect("a last line");
        match left_over(source, within, &json, &parse).as_slice() {
            [] => Ok(accepted),
            wrong => Err(wrong.join("\n")),
        }
    });
    let failures: Vec<&str> = graded
        .iter()
        .filter_map(|g| g.as_ref().err())
        .map(String::as_str)
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells differ from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    // All-accept or all-reject would pass every cell while testing nothing
    // about the other verdict.
    let accepted = graded.iter().filter(|g| matches!(g, Ok(true))).count();
    assert!(
        accepted > 0 && accepted < cells.len(),
        "FCS accepts {accepted} of {} cells",
        cells.len(),
    );
}

/// What may stand where it shouldn't in a prototype.
const STRAYS: &[&str] = &[
    "&",
    "&&",
    "*",
    "**",
    "*&",
    "%",
    "%%",
    "+",
    "-",
    "/",
    "=",
    "|",
    "||",
    "null",
    "|null",
    "int",
    "System.String",
    "'a",
    "^a",
    "_",
    "1",
    "\"s\"",
    "()",
    "(f)",
    "(int)",
    "[",
    "]",
    "[]",
    "[|]",
    "[<A>]",
    "<int>",
    "<",
    ">",
    ">>",
    "{",
    "}",
    "{||}",
    ";",
    ";;",
    ":",
    "::",
    ":>",
    ",",
    ".",
    "..",
    "->",
    "<-",
    "?",
    "!",
    "~~",
    "@",
    "^",
    "#",
    "#if",
    "$",
    "private",
    "public",
    "internal",
    "void",
    "extern",
    "let",
    "in",
    "do",
    "if",
    "then",
    "type",
    "module",
    "open",
    "and",
    "with",
    "of",
    "new",
    "member",
    "static",
    "val",
    "mutable",
    "inline",
    "global",
    "base",
    "fun",
    "match",
    "when",
    "struct",
    "begin",
    "end",
    "const",
    "abstract",
    "exception",
    "rec",
    "not",
];

/// Each place of a prototype, `~` marking the stray token.
const STRAY_PLACES: &[&str] = &[
    "extern int ~ f(int x)",
    "extern int ~f(int x)",
    "extern int~ f(int x)",
    "extern int* ~ f(int x)",
    "extern int | null ~ f(int x)",
    "extern void ~ f()",
    "extern int private ~ f(int x)",
    "extern int f ~ (int x)",
    "extern int f(int ~ x)",
    "extern int f(int ~x, int y)",
    "extern int f(int ~)",
    "extern int f(int a, int ~ b, int c)",
    "extern int f(int x ~)",
    "extern int f(~ int x)",
    "extern int f([<A>] int ~ x)",
    "[<A>] extern int ~ f(int x)",
];

/// What is wrong with the declarations of a `source` whose prototype is at
/// `within`: each that FCS keeps and we lose (but for the prototype's attributes,
/// which FCS keeps without it, and we with it), and each that we make of a part of
/// the prototype and FCS doesn't.
fn left_over(source: &str, within: Range<usize>, json: &str, parse: &Parse) -> Vec<String> {
    let keyword = source[within.clone()].find("extern").expect("a prototype");
    let own = [within.start, within.start + keyword];
    let (ours, theirs) = (our_units(parse), fcs_units(json, source));
    let lost = theirs
        .iter()
        .filter(|u| !u.key.scope.is_empty() && !ours.iter().any(|o| o.key == u.key))
        .filter(|u| u.key.kind != "Attributes" || u.key.start != within.start)
        .map(|u| format!("{source:?} | loses {}", u.key));
    let made = ours
        .iter()
        .filter(|u| within.contains(&u.key.start) && !own.contains(&u.key.start))
        .filter(|u| !theirs.iter().any(|t| t.key == u.key))
        .map(|u| format!("{source:?} | makes {} of the prototype", u.key));
    lost.chain(made).collect()
}

/// A prototype with one stray token stays one declaration. FCS keeps nothing
/// from a broken prototype on, where we keep the prototype and what comes
/// after it, but what is left of a prototype is never a declaration of its own.
/// Each cell where it is, and each declaration FCS keeps and we lose, is pinned
/// in `tests/manifests/extern_strays.txt`, and must be so for `main`'s parser
/// too (`extern_strays.base.txt`, from `tools/cst-grid-base.sh`).
#[test]
fn a_prototype_with_a_stray_token_is_one_declaration() {
    let mut cells = Vec::new();
    for place in STRAY_PLACES {
        for stray in STRAYS {
            let before = "module M\nlet before = 0\n";
            let prototype = place.replace('~', stray);
            let within = before.len()..before.len() + prototype.len();
            cells.push((format!("{before}{prototype}\nlet after = 1\n"), within));
        }
    }
    let entries: Vec<String> = par_map(cells.len(), |i| {
        let (source, within) = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = parse(source);
        // The same verdict, and the same tree where FCS accepts it.
        let differs = catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse));
        let mut entries = Vec::new();
        if differs.is_err() {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            assert!(
                message.contains("parse-verdict divergence for")
                    || message.contains("AST divergence for source"),
                "{source:?} panicked outside the differential: {message}"
            );
            entries.push(format!("{source:?} | differs from FCS"));
        }
        entries.extend(left_over(source, within.clone(), &json, &parse));
        entries
    })
    .into_iter()
    .flatten()
    .collect();
    // First, so that a run over `main`'s parser records its base.
    // `fun` and `module` open a layout block of their own, which ends the
    // prototype. `main` gives up before them, at the `|`.
    check_no_worse_than_base(
        "extern_strays",
        &entries,
        &[
            r#""module M\nlet before = 0\nextern int | null fun f(int x)\nlet after = 1\n" | makes module[0]/Expr@47 of the prototype"#,
            r#""module M\nlet before = 0\nextern int | null module f(int x)\nlet after = 1\n" | makes module[0]/Expr@50 of the prototype"#,
        ],
    );
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "extern_strays",
        &actual,
        &regenerate("parser_diff_extern::"),
    );
}

/// Below F# 9 a `| null` is an error, reported over the type as it is
/// elsewhere (`nullness_gate`).
#[test]
fn an_externs_null_is_gated_on_nullness_checking() {
    let source = "extern string | null f([<A>] byte[] | null value, int)\n";
    for (lang, spans) in [
        (
            LanguageVersion::V8_0,
            &["string | null", "byte[] | null"][..],
        ),
        (LanguageVersion::V9_0, &[]),
    ] {
        let symbols = std::collections::HashSet::new();
        let parse = parse_with_options(
            source,
            ParseOptions {
                file_kind: FileKind::Impl,
                symbols: &symbols,
                lang,
            },
        );
        let found: Vec<&str> = parse
            .errors
            .iter()
            .map(|e| &source[e.span.clone()])
            .collect();
        assert_eq!(found, spans, "{lang}: {:?}", parse.errors);
    }
}
