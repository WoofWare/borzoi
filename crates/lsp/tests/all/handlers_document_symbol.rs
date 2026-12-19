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

/// A top-level declaration of the grid, and the names it binds with the
/// text before each on its line.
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
    /// `exception En of string`: listed under a `module` header only, since
    /// a headerless file's exception constructor is not exported.
    Exception,
}

const DECLS: &[Decl] = &[
    Decl::Value,
    Decl::Function,
    Decl::Private,
    Decl::Inline,
    Decl::Tuple,
    Decl::Attributed,
    Decl::Exception,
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

/// The exception names, one per value name's position.
const EXCEPTIONS: &[&str] = &[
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

/// What one symbol of the outline must be: its name, kind, line, and the
/// UTF-16 columns its name spans.
type Expected = (String, SymbolKind, u32, u32, u32);

/// The source of `decls`, after a `module M` header or not, with names
/// drawn from [`NAMES`] in turn from `first`, and the outline it must give:
/// every name each declaration binds, in source order, each at its own
/// UTF-16 span.
fn outline_source(decls: &[Decl], header: bool, first: usize) -> (String, Vec<Expected>) {
    let utf16 = |s: &str| u32::try_from(s.encode_utf16().count()).unwrap();
    let mut src = String::new();
    let mut expected = Vec::new();
    let mut line = 0u32;
    if header {
        src.push_str("module M\n");
        line += 1;
    }
    let mut next = first;
    let mut name = || {
        let i = next % NAMES.len();
        next += 1;
        i
    };
    for decl in decls {
        // Each piece of the line, and the symbol kind of a name piece.
        let pieces: Vec<(String, Option<SymbolKind>)> = match decl {
            Decl::Value => vec![
                ("let ".into(), None),
                (NAMES[name()].into(), Some(SymbolKind::VARIABLE)),
                (" = 1".into(), None),
            ],
            Decl::Function => vec![
                ("let ".into(), None),
                (NAMES[name()].into(), Some(SymbolKind::FUNCTION)),
                (" x = x".into(), None),
            ],
            Decl::Private => vec![
                ("let private ".into(), None),
                (NAMES[name()].into(), Some(SymbolKind::VARIABLE)),
                (" = 1".into(), None),
            ],
            Decl::Inline => vec![
                ("let inline ".into(), None),
                (NAMES[name()].into(), Some(SymbolKind::FUNCTION)),
                (" x = x".into(), None),
            ],
            Decl::Tuple => {
                let element = |i: usize| {
                    let kind = (!LEADS_UPPER[i]).then_some(SymbolKind::VARIABLE);
                    (NAMES[i].to_string(), kind)
                };
                vec![
                    ("let (".into(), None),
                    element(name()),
                    (", ".into(), None),
                    element(name()),
                    (") = (1, 2)".into(), None),
                ]
            }
            Decl::Attributed => vec![
                ("[<System.Obsolete(\"𐐀ä\")>] let ".into(), None),
                (NAMES[name()].into(), Some(SymbolKind::VARIABLE)),
                (" = 1".into(), None),
            ],
            Decl::Exception => vec![
                ("exception ".into(), None),
                (
                    EXCEPTIONS[name()].into(),
                    header.then_some(SymbolKind::CLASS),
                ),
                (" of string".into(), None),
            ],
        };
        let mut column = 0;
        for (text, kind) in pieces {
            if let Some(kind) = kind {
                expected.push((text.clone(), kind, line, column, column + utf16(&text)));
            }
            column += utf16(&text);
            src.push_str(&text);
        }
        src.push('\n');
        line += 1;
    }
    (src, expected)
}

/// Every sequence of up to three declarations, after a header and without
/// one, with the names turned through by the sequence's index: the outline
/// is exactly the names bound, in source order, each of its kind and at its
/// name's UTF-16 span; and the flat shape is the same symbols, each located
/// at the request's URI.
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
    for (i, decls) in sequences.iter().enumerate() {
        for header in [true, false] {
            let (src, expected) = outline_source(decls, header, i);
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

    proptest! {
        /// For arbitrary short input the handler answers an open buffer
        /// with the nested shape, every symbol's range inside the text.
        #[test]
        fn handler_never_panics(src in "(?s).{0,80}") {
            // Lines under any of the three line-break spellings.
            let breaks = src
                .replace("\r\n", "\n")
                .chars()
                .filter(|c| matches!(c, '\n' | '\r'))
                .count();
            let lines = u32::try_from(breaks + 1).unwrap();
            for s in run(&src) {
                prop_assert!(s.range.start <= s.range.end, "{s:?}");
                prop_assert!(s.range.end.line < lines, "{s:?}");
            }
        }
    }
}
