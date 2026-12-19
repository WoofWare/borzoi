//! Tests for the `textDocument/documentSymbol` handler.
//!
//! Goes through `handle` directly with a populated `State` rather than over
//! JSON-RPC — that harness lands with Stage 8 and is shared with the other
//! handlers. The state-level tests pin the algorithm; the JSON-RPC tests
//! later just confirm the wire-format round-trip.

use borzoi::handlers::document_symbol;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use lsp_types::{
    ClientCapabilities, DocumentSymbol, DocumentSymbolClientCapabilities, DocumentSymbolParams,
    DocumentSymbolResponse, PartialResultParams, Position, Range, SymbolKind,
    TextDocumentClientCapabilities, TextDocumentIdentifier, Uri, WorkDoneProgressParams,
};

fn params(uri: &Uri) -> DocumentSymbolParams {
    DocumentSymbolParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    }
}

/// Modern client capabilities: advertises hierarchical documentSymbol
/// support, the response shape virtually every real LSP client uses today
/// (VS Code, neovim's lsp clients, Emacs lsp-mode). The spec default
/// without this is the flat `SymbolInformation[]` shape — exercised by
/// `falls_back_to_flat_when_capability_absent` below.
fn hierarchical_caps() -> ClientCapabilities {
    ClientCapabilities {
        text_document: Some(TextDocumentClientCapabilities {
            document_symbol: Some(DocumentSymbolClientCapabilities {
                hierarchical_document_symbol_support: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn state_with_hierarchical() -> State {
    let mut state = crate::common::state();
    state.set_client_capabilities(hierarchical_caps());
    state
}

/// Drive the handler over a single in-memory buffer (no project, no
/// `.fsproj` lookup — the URI deliberately lives outside any directory tree
/// the workspace might find a project in). The state advertises
/// hierarchical-support so we get the `Nested` response shape the rest of
/// these tests pin against.
fn run(text: &str) -> Vec<DocumentSymbol> {
    let mut state = state_with_hierarchical();
    let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
    state.docs.insert(uri.clone(), text.to_string());
    match document_symbol::handle(&mut state, params(&uri)) {
        Some(DocumentSymbolResponse::Nested(syms)) => syms,
        Some(DocumentSymbolResponse::Flat(_)) => panic!("expected nested response"),
        None => panic!("expected a response for an open buffer"),
    }
}

/// The handler's response for `text`, opened at `uri`, under `caps` (or
/// none set at all).
fn respond(caps: Option<ClientCapabilities>, uri: &Uri, text: &str) -> DocumentSymbolResponse {
    let mut state = crate::common::state();
    if let Some(caps) = caps {
        state.set_client_capabilities(caps);
    }
    state.docs.insert(uri.clone(), text.to_string());
    document_symbol::handle(&mut state, params(uri)).expect("a response for an open buffer")
}

#[test]
fn lists_a_single_let_value() {
    let syms = run("let x = 1\n");
    assert_eq!(syms.len(), 1, "{syms:#?}");
    assert_eq!(syms[0].name, "x");
    assert_eq!(syms[0].kind, SymbolKind::VARIABLE);
    // Range pins the `x` identifier at line 0, columns 4..5.
    assert_eq!(
        syms[0].selection_range,
        Range {
            start: Position {
                line: 0,
                character: 4
            },
            end: Position {
                line: 0,
                character: 5
            },
        }
    );
    assert_eq!(syms[0].selection_range, syms[0].range);
}

#[test]
fn does_not_list_active_pattern_case_handles() {
    // An active pattern's per-case cross-file identity handles (Stage 3a) point at
    // the shared recognizer span with kind `ActivePattern`, so listing them would
    // advertise `(|Even|Odd|)` as two duplicate `FUNCTION` symbols named `Even` /
    // `Odd` at one range. They are filtered out of the outline; only the ordinary
    // `let g` value is listed.
    let syms = run("module M\nlet (|Even|Odd|) n = if n % 2 = 0 then Even else Odd\nlet g = 1\n");
    let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["g"],
        "active-pattern case handles must not be listed: {syms:#?}"
    );
}

#[test]
fn function_binding_is_a_function_kind() {
    let syms = run("let f x = x\n");
    assert_eq!(syms.len(), 1, "{syms:#?}");
    assert_eq!(syms[0].name, "f");
    assert_eq!(syms[0].kind, SymbolKind::FUNCTION);
}

#[test]
fn multiple_top_level_bindings_appear_in_source_order() {
    // Out of alphabetical order, so a sorted outline differs.
    let syms = run("let b = 1\nlet c = 2\nlet a = 3\n");
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["b", "c", "a"]);
}

#[test]
fn module_qualified_bindings_appear_under_their_module() {
    // The exports list is flat (Stage 1 doesn't model nested-module
    // hierarchy yet), but a named-module binding still shows up.
    let syms = run("module Shared\nlet foo = 1\n");
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["foo"]);
}

#[test]
fn parameters_are_not_top_level_symbols() {
    // The parameter `x` in `let f x = x` is a binder, but it isn't an export,
    // and `symbol_kind_for` gives a parameter no symbol kind should one reach
    // it.
    let syms = run("let f x = x\n");
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["f"], "{syms:#?}");
    assert_eq!(
        borzoi::handlers::symbol_kind_for(borzoi_sema::DefKind::Parameter),
        None
    );
}

#[test]
fn missing_buffer_returns_none() {
    // No `didOpen` for this URI → no buffer → the handler returns `None`
    // (which the JSON-RPC layer serialises as null, never an error), even
    // with another buffer open.
    let mut state = crate::common::state();
    let open = Uri::parse("inmemory:///Open.fs").unwrap();
    state.docs.insert(open, "let x = 1\n".to_string());
    let uri = Uri::parse("inmemory:///Missing.fs").unwrap();
    let resp = document_symbol::handle(&mut state, params(&uri));
    assert!(resp.is_none(), "{resp:?}");
}

/// A buffer is found by the URI it was opened under, not by its path: a
/// second spelling of an open file's path (`%4F` is `O`) names no buffer.
#[test]
fn another_spelling_of_an_open_path_returns_none() {
    let mut state = crate::common::state();
    let open = Uri::parse("file:///borzoi-absent/Open.fs").unwrap();
    let alias = Uri::parse("file:///borzoi-absent/%4Fpen.fs").unwrap();
    assert_eq!(open.to_file_path().ok(), alias.to_file_path().ok());
    state.docs.insert(open, "let x = 1\n".to_string());
    let resp = document_symbol::handle(&mut state, params(&alias));
    assert!(resp.is_none(), "{resp:?}");
}

#[test]
fn parse_error_still_returns_an_outline() {
    // The CST parser is panic-safe and produces a tree with ERROR tokens.
    // A file that doesn't parse cleanly still has a recognisable
    // `ImplFile`; whichever bindings the parser recovered show up.
    // Concretely: `let x = 1` is fine, then the trailing `let y =` is
    // incomplete; both heads are recovered, so both appear, in order.
    let syms = run("let x = 1\nlet y =\n");
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["x", "y"], "{syms:#?}");
}

#[test]
fn empty_buffer_returns_an_empty_list() {
    // An empty file is a valid (empty) anonymous module: handler returns
    // `Some(Nested(vec![]))`, not `None`. Some clients prefer the empty
    // list to "null" — both are spec-legal but the empty list is more
    // informative.
    let syms = run("");
    assert!(syms.is_empty(), "{syms:#?}");
}

/// LSP spec: when the client never advertised
/// `hierarchicalDocumentSymbolSupport`, the response shape is the
/// deprecated `SymbolInformation[]`, not `DocumentSymbol[]`. Old or minimal
/// clients depend on this; a server that always returns `Nested` would have
/// its responses rejected.
#[test]
fn falls_back_to_flat_when_capability_absent() {
    let mut state = crate::common::state(); // No `set_client_capabilities` call.
    let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
    state.docs.insert(uri.clone(), "let x = 1\n".to_string());

    let resp = document_symbol::handle(&mut state, params(&uri)).expect("a response");
    let flat = match resp {
        DocumentSymbolResponse::Flat(infos) => infos,
        DocumentSymbolResponse::Nested(_) => {
            panic!("client did not advertise hierarchical; expected Flat")
        }
    };
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].name, "x");
    assert_eq!(flat[0].kind, SymbolKind::VARIABLE);
    assert_eq!(flat[0].location.uri, uri);
}

/// Every way a client can leave the hierarchical flag unset or false gets
/// the flat shape; only `Some(true)` gets the nested one.
#[test]
fn only_an_explicit_true_flag_gets_the_nested_shape() {
    let with_text_document = |document_symbol| ClientCapabilities {
        text_document: Some(TextDocumentClientCapabilities {
            document_symbol,
            ..Default::default()
        }),
        ..Default::default()
    };
    let with_flag = |flag| {
        with_text_document(Some(DocumentSymbolClientCapabilities {
            hierarchical_document_symbol_support: flag,
            ..Default::default()
        }))
    };
    let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
    for (caps, nested) in [
        (None, false),
        (Some(ClientCapabilities::default()), false),
        (Some(with_text_document(None)), false),
        (Some(with_flag(None)), false),
        (Some(with_flag(Some(false))), false),
        (Some(with_flag(Some(true))), true),
    ] {
        let resp = respond(caps.clone(), &uri, "let x = 1\n");
        assert_eq!(
            matches!(resp, DocumentSymbolResponse::Nested(_)),
            nested,
            "{caps:?}: {resp:?}"
        );
    }
}

/// A top-level declaration of the grid.
#[derive(Clone, Copy, Debug)]
enum Decl {
    /// `let n = 1`.
    Value,
    /// `let n x = x`.
    Function,
    /// `let private n = 1`.
    Private,
    /// `let inline n x = x`.
    Inline,
    /// `let (n, m) = (1, 2)`.
    Tuple,
    /// `[<System.Obsolete("𐐀ä")>] let n = 1`: text before the name whose
    /// UTF-16 length is not its byte or character count.
    Attributed,
    /// `let rec n x = x`, then `and m x = x` on the next line: a group of
    /// two bindings.
    Rec,
    /// `let (op) x y = x`, with `op` one of [`OPERATORS`].
    Operator,
    /// `exception En of string`: listed under a `module` header only, since
    /// a headerless file's exception constructor is not exported.
    Exception,
    /// `type Tk = Cn | Dn of int`: the cases are listed under a `module`
    /// header only, and the type itself not at all.
    Union,
    /// `type Tk = Cn = 0 | Dn = 1`: as [`Decl::Union`].
    Enum,
    /// `let (`, then `n, m) = (1, 2)` on the next line: a name at the start
    /// of a line.
    SplitTuple,
    /// `let n = "a` and `b"`, split by a lone `\r` inside the string: a line
    /// break to the client that is none to F#.
    StringCr,
    /// `exception En`: a name that ends its line, and the file when the last
    /// line is not ended. Listed as [`Decl::Exception`] is.
    BareException,
}

const DECLS: &[Decl] = &[
    Decl::Value,
    Decl::Function,
    Decl::Private,
    Decl::Inline,
    Decl::Tuple,
    Decl::Attributed,
    Decl::Rec,
    Decl::Operator,
    Decl::Exception,
    Decl::Union,
    Decl::Enum,
    Decl::SplitTuple,
    Decl::StringCr,
    Decl::BareException,
];

/// The value names the grid binds: ASCII, a prime, an underscore, a
/// two-byte and a three-byte letter, a backticked name holding a space, an
/// upper-case one, and a backticked one holding a character outside the
/// BMP (two UTF-16 units).
const NAMES: &[&str] = &["a", "zed", "x'", "_u", "ä", "漢", "``a b``", "Q", "``𐐀``"];

/// Whether each of [`NAMES`] leads with what F# reads as an upper-case
/// letter (`漢` is a letter of neither case, which F# counts as upper). Such
/// a name in a tuple might be a union case's, so the file's exports hold it
/// back and the outline does not list it; as a declaration's head it is
/// listed.
const LEADS_UPPER: &[bool] = &[false, false, false, false, false, true, false, true, false];

/// The exception and case names, one per value name's position.
const UPPER_NAMES: &[&str] = &[
    "Ea",
    "Ez",
    "Ex'",
    "E_u",
    "Eä",
    "E漢",
    "``E b``",
    "EQ",
    "``E𐐀``",
];

/// The operator heads of [`Decl::Operator`]: the text before the span the
/// outline gives, that span, the name it lists, and the text after. A glued
/// `(*)` is one token, which the span covers whole; otherwise the span is the
/// operator alone.
const OPERATORS: &[(&str, &str, &str, &str)] = &[
    ("let ", "(*)", "*", " x y = x"),
    ("let ( ", "*", "*", " ) x y = x"),
    ("let (", "+.", "+.", ") x y = x"),
    ("let ( ", "+.", "+.", " ) x y = x"),
    ("let (", "|>>", "|>>", ") x y = x"),
];

/// One piece of a declaration's source.
enum Piece {
    /// Text the outline lists nothing for.
    Text(String),
    /// A span the outline lists, under a name, as a kind; or does not list
    /// (`None`).
    Name(String, String, Option<SymbolKind>),
    /// A line break, spelt as the source's others are.
    Break,
    /// A lone `\r`, which ends a line for the client and not for F#.
    LoneCr,
}

/// A span the outline lists under its own text.
fn named(text: &str, kind: Option<SymbolKind>) -> Piece {
    Piece::Name(text.to_string(), text.to_string(), kind)
}

fn text(text: &str) -> Piece {
    Piece::Text(text.to_string())
}

/// What one symbol of the outline must be: its name, kind, line, and the
/// UTF-16 columns its name spans.
type Expected = (String, SymbolKind, u32, u32, u32);

/// The source of `decls`, after a `module M` header or not, each line ended
/// by `eol` (the last one too if `final_break`), with names drawn from
/// [`NAMES`] (or [`UPPER_NAMES`], or [`OPERATORS`]) in turn from `first`, and
/// the outline it must give: every name each declaration binds that the file
/// exports, in source order, each at its own UTF-16 span.
fn outline_source(
    decls: &[Decl],
    header: bool,
    eol: &str,
    final_break: bool,
    first: usize,
) -> (String, Vec<Expected>) {
    let utf16 = |s: &str| u32::try_from(s.encode_utf16().count()).unwrap();
    let mut src = String::new();
    let mut expected = Vec::new();
    let mut line = 0u32;
    if header {
        src.push_str("module M");
        src.push_str(eol);
        line += 1;
    }
    let mut next = first;
    let mut name = || {
        next += 1;
        (next - 1) % NAMES.len()
    };
    let cased = header.then_some(SymbolKind::ENUM_MEMBER);
    let element = |i: usize| named(NAMES[i], (!LEADS_UPPER[i]).then_some(SymbolKind::VARIABLE));
    for (k, decl) in decls.iter().enumerate() {
        let last = k + 1 == decls.len();
        let mut pieces: Vec<Piece> = match decl {
            Decl::Value => vec![
                text("let "),
                named(NAMES[name()], Some(SymbolKind::VARIABLE)),
                text(" = 1"),
            ],
            Decl::Function => vec![
                text("let "),
                named(NAMES[name()], Some(SymbolKind::FUNCTION)),
                text(" x = x"),
            ],
            Decl::Private => vec![
                text("let private "),
                named(NAMES[name()], Some(SymbolKind::VARIABLE)),
                text(" = 1"),
            ],
            Decl::Inline => vec![
                text("let inline "),
                named(NAMES[name()], Some(SymbolKind::FUNCTION)),
                text(" x = x"),
            ],
            Decl::Tuple => vec![
                text("let ("),
                element(name()),
                text(", "),
                element(name()),
                text(") = (1, 2)"),
            ],
            Decl::Attributed => vec![
                text("[<System.Obsolete(\"𐐀ä\")>] let "),
                named(NAMES[name()], Some(SymbolKind::VARIABLE)),
                text(" = 1"),
            ],
            Decl::Rec => vec![
                text("let rec "),
                named(NAMES[name()], Some(SymbolKind::FUNCTION)),
                text(" x = x"),
                Piece::Break,
                text("and "),
                named(NAMES[name()], Some(SymbolKind::FUNCTION)),
                text(" x = x"),
            ],
            Decl::Operator => {
                let (before, span, op, after) = OPERATORS[name() % OPERATORS.len()];
                vec![
                    text(before),
                    Piece::Name(span.into(), op.into(), Some(SymbolKind::FUNCTION)),
                    text(after),
                ]
            }
            Decl::Exception => vec![
                text("exception "),
                named(UPPER_NAMES[name()], header.then_some(SymbolKind::CLASS)),
                text(" of string"),
            ],
            Decl::Union => vec![
                text(&format!("type T{k} = ")),
                named(UPPER_NAMES[name()], cased),
                text(" | "),
                named(UPPER_NAMES[name()], cased),
                text(" of int"),
            ],
            Decl::Enum => vec![
                text(&format!("type T{k} = ")),
                named(UPPER_NAMES[name()], cased),
                text(" = 0 | "),
                named(UPPER_NAMES[name()], cased),
                text(" = 1"),
            ],
            Decl::SplitTuple => vec![
                text("let ("),
                Piece::Break,
                element(name()),
                text(", "),
                element(name()),
                text(") = (1, 2)"),
            ],
            Decl::StringCr => vec![
                text("let "),
                named(NAMES[name()], Some(SymbolKind::VARIABLE)),
                text(" = \"a"),
                Piece::LoneCr,
                text("b\""),
            ],
            Decl::BareException => vec![
                text("exception "),
                named(UPPER_NAMES[name()], header.then_some(SymbolKind::CLASS)),
            ],
        };
        if final_break || !last {
            pieces.push(Piece::Break);
        }
        let mut column = 0;
        for piece in pieces {
            match piece {
                Piece::Text(text) => {
                    column += utf16(&text);
                    src.push_str(&text);
                }
                Piece::Name(span, name, kind) => {
                    if let Some(kind) = kind {
                        expected.push((name, kind, line, column, column + utf16(&span)));
                    }
                    column += utf16(&span);
                    src.push_str(&span);
                }
                Piece::Break | Piece::LoneCr => {
                    src.push_str(if matches!(piece, Piece::Break) {
                        eol
                    } else {
                        "\r"
                    });
                    line += 1;
                    column = 0;
                }
            }
        }
    }
    (src, expected)
}

/// Every sequence of up to two declarations after a header and without one,
/// under each line break (`\n` or `\r\n`), with its last line ended and not;
/// and every sequence of three under one of those choices by its index; with
/// the names turned through by the index: the outline is exactly the names the
/// file exports, in source order, each of its kind and at its name's UTF-16
/// span; and the flat shape is the same symbols, each located at the
/// request's URI.
#[test]
fn the_outline_is_every_binding_in_source_order_at_its_utf16_span() {
    let mut sequences: Vec<Vec<Decl>> = vec![Vec::new()];
    let mut last: Vec<Vec<Decl>> = vec![Vec::new()];
    for _ in 0..3 {
        last = last
            .iter()
            .flat_map(|s| {
                DECLS.iter().map(move |d| {
                    let mut s = s.clone();
                    s.push(*d);
                    s
                })
            })
            .collect();
        sequences.extend(last.iter().cloned());
    }
    let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
    // Each length's (header, line break, last line ended) combinations, read
    // off the generated source.
    let mut seen = std::collections::BTreeSet::new();
    for (i, decls) in sequences.iter().enumerate() {
        let mut choices = Vec::new();
        for header in [true, false] {
            for eol in ["\n", "\r\n"] {
                for final_break in [true, false] {
                    choices.push((header, eol, final_break));
                }
            }
        }
        if decls.len() == 3 {
            // One choice, by the index's bits and its remainder by 3.
            let eol = ["\n", "\r\n"][(i / 2) % 2];
            choices = vec![(i % 2 == 0, eol, i % 3 != 0)];
        }
        for (header, eol, final_break) in choices {
            let (src, expected) = outline_source(decls, header, eol, final_break, i);
            let spelling = if src.contains("\r\n") {
                "\r\n"
            } else if src.contains('\n') {
                "\n"
            } else {
                ""
            };
            seen.insert((decls.len(), header, spelling, src.ends_with('\n')));
            let nested = match respond(Some(hierarchical_caps()), &uri, &src) {
                DocumentSymbolResponse::Nested(syms) => syms,
                other => panic!("expected nested: {other:?}"),
            };
            let got: Vec<Expected> = nested
                .iter()
                .map(|s| {
                    assert_eq!(s.selection_range, s.range, "{src:?}");
                    assert!(s.children.is_none(), "{src:?}");
                    assert_eq!(s.range.start.line, s.range.end.line, "{src:?}");
                    (
                        s.name.clone(),
                        s.kind,
                        s.range.start.line,
                        s.range.start.character,
                        s.range.end.character,
                    )
                })
                .collect();
            assert_eq!(got, expected, "{src:?}");
            let flat = match respond(None, &uri, &src) {
                DocumentSymbolResponse::Flat(infos) => infos,
                other => panic!("expected flat: {other:?}"),
            };
            let projected: Vec<_> = flat
                .iter()
                .map(|s| {
                    assert_eq!(s.location.uri, uri, "{src:?}");
                    (s.name.clone(), s.kind, s.location.range)
                })
                .collect();
            let nested: Vec<_> = nested
                .into_iter()
                .map(|s| (s.name, s.kind, s.range))
                .collect();
            assert_eq!(projected, nested, "{src:?}");
        }
    }
    // Every length of at least one declaration meets every combination, each
    // seen in a source holding that line break.
    for len in 1..=3 {
        for header in [true, false] {
            for spelling in ["\n", "\r\n"] {
                for ended in [true, false] {
                    assert!(
                        seen.contains(&(len, header, spelling, ended)),
                        "length {len}, header {header}, {spelling:?}, ended {ended}"
                    );
                }
            }
        }
    }
}

/// The UTF-16 length of each line of `src`, under any of the three
/// line-break spellings (`\n`, `\r\n`, a lone `\r`), the empty line after a
/// final break included.
fn line_lengths(src: &str) -> Vec<u32> {
    src.replace("\r\n", "\n")
        .split(['\n', '\r'])
        .map(|line| u32::try_from(line.encode_utf16().count()).unwrap())
        .collect()
}

#[test]
fn line_lengths_count_every_break_spelling_and_utf16_units() {
    assert_eq!(line_lengths(""), [0]);
    assert_eq!(line_lengths("a\n"), [1, 0]);
    assert_eq!(line_lengths("a\r"), [1, 0]);
    assert_eq!(line_lengths("a\r\n"), [1, 0]);
    assert_eq!(line_lengths("ä\r\n𐐀\rb\n\nc"), [1, 2, 1, 0, 1]);
}

/// The handler must answer arbitrary short input rather than unwind through
/// the request loop and terminate the server. Mirrors
/// `diagnostics::tests::parse_diagnostics_never_panics_and_in_bounds`. This
/// holds the whole handler to not panicking on what it is given; it does not
/// exercise `cst_panic_safe`'s recovery from a parser panic, since no input
/// is known to panic the parser.
mod panic_safe {
    use super::*;
    use proptest::prelude::*;

    /// Every symbol's range runs forwards and both its ends lie inside the
    /// text: on one of its lines, at most that line's UTF-16 length in.
    fn assert_in_bounds(src: &str, syms: &[DocumentSymbol]) -> Result<(), TestCaseError> {
        let lengths = line_lengths(src);
        for s in syms {
            prop_assert!(s.range.start <= s.range.end, "{s:?}");
            for end in [s.range.start, s.range.end] {
                let length = lengths.get(end.line as usize);
                prop_assert!(length.is_some_and(|&l| end.character <= l), "{s:?}");
            }
        }
        Ok(())
    }

    fn atom() -> impl Strategy<Value = &'static str> {
        prop::sample::select(
            &[
                "x",
                "q",
                "ä",
                "漢",
                "0",
                "12",
                "\"𐐀\r\"",
                "\"a\r\nb\"",
                "\"\n\"",
            ][..],
        )
    }

    fn operator() -> impl Strategy<Value = &'static str> {
        prop::sample::select(&[" + ", " = ", ", "][..])
    }

    /// Nothing, or a line break of either spelling and an indentation.
    fn line_break() -> impl Strategy<Value = &'static str> {
        prop::sample::select(&["", "\n ", "\r\n    "][..])
    }

    proptest! {
        /// For arbitrary short input the handler answers an open buffer
        /// with the nested shape, and any symbol it lists lies inside the
        /// text. Such input seldom binds a name, so the bounds are checked
        /// on symbols that are there by the properties below.
        #[test]
        fn handler_never_panics(src in "(?s).{0,80}") {
            assert_in_bounds(&src, &run(&src))?;
        }

        /// A binding after a generated expression spread over lines: names
        /// of one, two and three bytes, numbers, and strings holding a
        /// four-byte character and each line-break spelling, a lone `\r`
        /// included (a line break to the client and none to F#), joined by
        /// operators after which the expression may go on, indented, on the
        /// next line under either break. The binding is listed last, on the
        /// line every break before it counts to, at its span.
        #[test]
        fn a_binding_after_a_generated_expression_is_listed_at_its_span(
            first in atom(),
            rest in proptest::collection::vec((operator(), line_break(), atom()), 0..8)
        ) {
            let mut junk = first.to_string();
            for (operator, line_break, atom) in rest {
                junk.push_str(operator);
                junk.push_str(line_break);
                junk.push_str(atom);
            }
            let src = format!("let x = 1\nlet y = {junk}\nlet z = 2\n");
            let syms = run(&src);
            let line = u32::try_from(line_lengths(&src).len() - 2).unwrap();
            prop_assert_eq!(syms.last().map(|s| s.name.as_str()), Some("z"), "{:?}", src);
            prop_assert_eq!(
                syms.last().unwrap().range,
                Range {
                    start: Position { line, character: 4 },
                    end: Position { line, character: 5 },
                }
            );
            assert_in_bounds(&src, &syms)?;
        }

        /// Arbitrary text as the body of a binding after a complete one:
        /// the complete binding is still listed first, at its span, and every
        /// symbol lies inside the text.
        #[test]
        fn a_complete_binding_survives_any_text_after_it(junk in "(?s).{0,80}") {
            let src = format!("let x = 1\nlet y = {junk}");
            let syms = run(&src);
            prop_assert!(!syms.is_empty(), "{src:?}");
            prop_assert_eq!(&syms[0].name, "x");
            prop_assert_eq!(
                syms[0].range,
                Range {
                    start: Position { line: 0, character: 4 },
                    end: Position { line: 0, character: 5 },
                }
            );
            assert_in_bounds(&src, &syms)?;
        }
    }
}
