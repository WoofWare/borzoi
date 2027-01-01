//! Build an outline of top-level declarations in the current buffer. The project's
//! preprocessor symbols decide which declarations are active. Nested module and type
//! members aren't listed.

use borzoi_cst::parser::FileKind;
use borzoi_sema::SyntaxRecovery;
use lsp_types::{
    DocumentSymbol, DocumentSymbolParams, DocumentSymbolResponse, SymbolInformation, SymbolKind,
};

use crate::handlers::symbol_information;
use crate::server::State;

/// Return the document's outline in the shape the client supports. Return `None` when
/// the buffer or its parse is unavailable.
pub fn handle(state: &mut State, params: DocumentSymbolParams) -> Option<DocumentSymbolResponse> {
    let uri = params.text_document.uri;
    #[expect(
        clippy::disallowed_methods,
        reason = "the outline is this text's own parse, and reads no fold"
    )]
    let text = state.docs.get(&uri).cloned()?;
    // A parse the defines verdict does not decide declines (#1246).
    let source = state.parse_buffer(&uri, &text, FileKind::Impl)?;
    let exports = source.outline(&SyntaxRecovery::without_inference(source.parse()?))?;

    if state.supports_hierarchical_document_symbols() {
        let outline: Vec<DocumentSymbol> = exports
            .iter()
            .map(|entry| document_symbol(entry.name.clone(), entry.kind, entry.range))
            .collect();
        Some(DocumentSymbolResponse::Nested(outline))
    } else {
        let flat: Vec<SymbolInformation> = exports
            .iter()
            .map(|entry| symbol_information(&uri, entry.name.clone(), entry.kind, entry.range))
            .collect();
        Some(DocumentSymbolResponse::Flat(flat))
    }
}

/// Helper: build a leaf [`DocumentSymbol`] whose whole-range and
/// selection-range both equal `range`. Once nested modules export members,
/// the whole-range will widen to cover the body; until then the binder range
/// is the most accurate thing we have.
fn document_symbol(name: String, kind: SymbolKind, range: lsp_types::Range) -> DocumentSymbol {
    // `deprecated` is `#[deprecated]` on `DocumentSymbol` itself in `lsp-types`
    // 0.95, but the field still exists and serialises; `tags` is the
    // replacement (empty here). The `allow(deprecated)` keeps the struct
    // literal building under `-D warnings` until lsp-types removes the field.
    #[allow(deprecated)]
    DocumentSymbol {
        name,
        detail: None,
        kind,
        tags: None,
        deprecated: None,
        range,
        selection_range: range,
        children: None,
    }
}
