//! Tests for the `textDocument/hover` handler.
//!
//! Pin the body format ("`name` — kind") for each resolution kind. A Deferred /
//! unresolved name now yields an *explanation* of why go-to-definition finds
//! nothing (see [`deferred_resolution_explains_why_definition_is_unavailable`]),
//! not a bare `None`. The referenced-assembly arms (entity / member) are pinned
//! against a real `FSharp.Core.dll` env at the bottom of the file. The JSON-RPC
//! end-to-end test lands with Stage 8.

use borzoi::uri::UriExt as _;
use std::fs;
use std::path::Path;

use crate::common::{ensure_fsharp_core_dll, ensure_system_runtime_dll, runtime_project_state};
use borzoi::handlers::definition::{entity_definition_document, member_definition_document};
use borzoi::handlers::hover;
use borzoi::handlers::hover::{
    assembly_union_case_hover_label, entity_hover_label, member_hover_label,
};
use borzoi::handlers::references;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::SemanticState;
use borzoi::server::State;
use borzoi_assembly::{Ecma335Assembly, EcmaView};
use borzoi_sema::{AssemblyEnv, SemanticClass};
use lsp_types::{
    Hover, HoverContents, HoverParams, MarkupKind, PartialResultParams, Position, ReferenceContext,
    ReferenceParams, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};
use tempfile::TempDir;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn params(uri: &Uri, line: u32, character: u32) -> HoverParams {
    HoverParams {
        text_document_position_params: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: Position { line, character },
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
    }
}

fn run(state: &mut State, uri: &Uri, line: u32, character: u32) -> Option<Hover> {
    hover::handle(state, params(uri, line, character))
}

fn body(hover: &Hover) -> &str {
    match &hover.contents {
        HoverContents::Markup(m) => {
            assert_eq!(m.kind, MarkupKind::Markdown);
            &m.value
        }
        other => panic!("expected markup contents, got {other:?}"),
    }
}

fn orphan_state(text: &str) -> (State, Uri) {
    let mut state = crate::common::state();
    let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
    state.docs.insert(uri.clone(), text.to_string());
    (state, uri)
}

#[test]
fn hovers_a_value_let_binding() {
    let src = "let x = 1\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor on the binder `x` (line 0, column 4). Inference types `x` from its
    // literal RHS, so the hover shows the value's type.
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `x`");
    assert_eq!(body(&hover), "`x : int` — value");
    // Range covers the identifier `x` at (0, 4..5).
    let range = hover.range.expect("hover.range pins the symbol");
    assert_eq!(range.start.character, 4);
    assert_eq!(range.end.character, 5);
}

#[test]
fn hovers_a_value_use_with_its_binders_type() {
    // `let y = x` — the *use* `x` resolves by name; its hover shows `x`'s type.
    let src = "let x = 1\nlet y = x\n";
    let (mut state, uri) = orphan_state(src);

    let x_use_col = "let y = ".len() as u32; // the `x` on line 1
    let hover = run(&mut state, &uri, 1, x_use_col).expect("hover for the use `x`");
    assert_eq!(body(&hover), "`x : int` — value");
}

#[test]
fn hovers_a_tuple_value() {
    // `let p = (1, "hi")`: the binder types as a tuple, shown in F# form (3.2b-2).
    let src = "let p = (1, \"hi\")\n";
    let (mut state, uri) = orphan_state(src);
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `p`");
    assert_eq!(body(&hover), "`p : int * string` — value");
}

#[test]
fn hovers_an_if_bound_value() {
    // `let r = if true then 1 else 2`: the if-expression's type (the then-branch)
    // flows to the binder, surfaced on hover (3.2c-1).
    let src = "let r = if true then 1 else 2\n";
    let (mut state, uri) = orphan_state(src);
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `r`");
    assert_eq!(body(&hover), "`r : int` — value");
}

#[test]
fn tuple_expression_hover_is_not_labelled_literal() {
    // Hovering inside the tuple but off any element (the space after the comma)
    // falls to the inferred-type path with the whole-tuple range — no element
    // range covers it. The tuple is a compound expression, so it shows its type
    // *without* the `literal` descriptor (which would misdescribe it).
    let src = "let p = (1, \"hi\")\n";
    let (mut state, uri) = orphan_state(src);
    let space_col = src.find(',').unwrap() as u32 + 1; // the ` ` between elements
    let hover = run(&mut state, &uri, 0, space_col).expect("hover inside the tuple");
    assert_eq!(body(&hover), "`1, \"hi\"` — `int * string`");
}

/// The inferred-type fallback describes the expression the cursor is *in*,
/// never an enclosing one: an unresolved name inside a typed block is not
/// that block. (WoofWare.Incremental's `NodeToDot.fs`: hover on a deferred
/// `HashSet` described the whole function body as `unit`, its blank lines
/// breaking the code span.)
#[test]
fn hover_on_an_untyped_name_does_not_describe_the_enclosing_block() {
    let src =
        "let f (write : string -> unit) =\n    write \"a\"\n    let seen = Unknown ()\n\n    ()\n";
    let (mut state, uri) = orphan_state(src);
    let col = "    let seen = ".len() as u32;
    if let Some(hover) = run(&mut state, &uri, 2, col) {
        assert!(
            !body(&hover).contains("let seen"),
            "the hover describes an enclosing expression: {:?}",
            body(&hover)
        );
    }
    // The fallback still describes the expression the cursor is in.
    let unit_col = "    ".len() as u32;
    let hover = run(&mut state, &uri, 4, unit_col).expect("hover on the `()` literal");
    assert!(body(&hover).starts_with("`()`"), "{:?}", body(&hover));
}

#[test]
fn hover_shows_binder_type_not_coerced_use_type() {
    // `let o : obj = s` coerces the *expression* `s` to obj, but the *symbol* `s`
    // is still a string — a symbol hover shows the binder's type. (Inference
    // emits no expression-type for the coerced use, but the binder type is
    // unaffected, so the hover is both correct and useful here.)
    let src = "let s = \"hi\"\nlet o : obj = s\n";
    let (mut state, uri) = orphan_state(src);

    let s_use_col = "let o : obj = ".len() as u32; // the `s` on line 1
    let hover = run(&mut state, &uri, 1, s_use_col).expect("hover for the use `s`");
    assert_eq!(body(&hover), "`s : string` — value");

    // The annotated binder `o` shows no type: an orphan file references no
    // assemblies, so `obj` has no binding to type through — primitive-alias
    // semantics come from FSharp.Core's own abbreviation markers (chased by
    // `entity_annotation_ty`), not a hard-coded table, and an orphan env has
    // no FSharp.Core. A project-owned file types this via its real
    // reference closure.
    let o_col = "let ".len() as u32;
    let o_hover = run(&mut state, &uri, 1, o_col).expect("hover for `o`");
    assert_eq!(body(&o_hover), "`o` — value");
}

#[test]
fn hovers_an_annotated_value_binder() {
    // `let x : int64 = 42` in an *orphan* file: no referenced assemblies, so
    // `int64` has nothing to bind to and the binder shows untyped — the
    // primitive aliases type through FSharp.Core's abbreviation markers (see
    // `entity_annotation_ty`), which an orphan env does not carry. The typed
    // rendering for a project-owned file is pinned by the sema differentials
    // (`infer_binder_types_diff.rs` over the real FSharp.Core closure).
    let src = "let x : int64 = 42\n";
    let (mut state, uri) = orphan_state(src);
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `x`");
    assert_eq!(body(&hover), "`x` — value");
}

#[test]
fn hovers_a_return_annotated_function() {
    // `let h x : int = x` in an orphan file: as with the value binder above,
    // `int` has no binding without FSharp.Core, so the function defers rather
    // than typing `int -> int` from a conjured alias.
    let src = "let h x : int = x\n";
    let (mut state, uri) = orphan_state(src);
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `h`");
    assert_eq!(body(&hover), "`h` — function");
}

#[test]
fn generalised_function_hover_shows_scheme() {
    // `let f x = x` generalises to `'a -> 'a` (Stage 3.2c-2c), so its hover shows
    // the scheme via `Ty::render_fsharp` (`'a`, `'b`, …). (Before generalisation
    // this deferred with the bare `— function` form.)
    let src = "let f x = x\n";
    let (mut state, uri) = orphan_state(src);
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `f`");
    assert_eq!(body(&hover), "`f : 'a -> 'a` — function");
}

#[test]
fn hovers_a_monomorphic_function() {
    // `let f c = if c then 1 else 2`: the condition grounds `c : bool` and the
    // body returns int, so the monomorphic function type `bool -> int` is
    // surfaced on hover (3.2c-2b).
    let src = "let f c = if c then 1 else 2\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor on `f`.
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `f`");
    assert_eq!(body(&hover), "`f : bool -> int` — function");

    // The parameter `c` takes its type from its slot in that published function
    // type, never from its own binder variable, which a use the binding does not
    // model could have grounded on ill-typed mid-edit code.
    let c_hover = run(&mut state, &uri, 0, 6).expect("hover for `c`");
    assert_eq!(body(&c_hover), "`c : bool` — parameter");
}

#[test]
fn hovers_a_generic_function_scheme() {
    // A two-parameter generic function `let k a b = a` generalises to
    // `'a -> 'b -> 'a` (Stage 3.2c-2c); hover shows the scheme.
    let src = "let k a b = a\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor on `k`.
    let hover = run(&mut state, &uri, 0, 4).expect("hover for `k`");
    assert_eq!(body(&hover), "`k : 'a -> 'b -> 'a` — function");
}

#[test]
fn hovers_a_parameter_reference() {
    let src = "let f x = x\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor on the use `x` in the body (column 10).
    let hover = run(&mut state, &uri, 0, 10).expect("hover for parameter use");
    assert_eq!(body(&hover), "`x` — parameter");
}

#[test]
fn deferred_resolution_explains_why_definition_is_unavailable() {
    // An unbound name is `Deferred(UnboundName)`: there's no binder to describe,
    // so hover now explains *why* go-to-definition finds nothing rather than
    // staying silent. The orphan buffer is single-file, so the degraded note
    // about missing project context is appended.
    let src = "let _ = nowhere\n";
    let (mut state, uri) = orphan_state(src);
    let hover = run(&mut state, &uri, 0, 8).expect("an explanation for the unbound name");
    let body = body(&hover);
    assert!(body.starts_with("**No definition available**"), "{body}");
    assert!(body.contains("AutoOpen"), "{body}");
    assert!(body.contains("without project context"), "{body}");
    // The tooltip is anchored to the identifier `nowhere` (columns 8..15).
    let range = hover.range.expect("hover.range pins the unresolved name");
    assert_eq!((range.start.character, range.end.character), (8, 15));
}

/// A signature file of an evaluated project is analysed on its own, but the
/// explanation must not blame the project: the `.fsproj` evaluated, and the
/// file is one of its Compile items.
#[test]
fn a_signature_file_in_its_project_is_not_explained_as_an_orphan() {
    let tmp = TempDir::new().unwrap();
    write(
        &tmp.path().join("P.fsproj"),
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fsi" />
            <Compile Include="A.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let sig = "module A\nval f : int -> 'a list\n";
    let sig_path = tmp.path().join("A.fsi");
    write(&sig_path, sig);
    write(&tmp.path().join("A.fs"), "module A\nlet f (x : int) = x\n");
    let mut state = crate::common::state();
    let uri = Uri::from_file_path(&sig_path).unwrap();
    state.docs.insert(uri.clone(), sig.to_string());

    let hover = run(&mut state, &uri, 1, 4).expect("an explanation for `f`");
    let body = body(&hover);
    assert!(body.starts_with("**No definition available**"), "{body}");
    assert!(!body.contains("didn't evaluate"), "{body}");
    assert!(
        !body.contains("isn't one of the project's compile items"),
        "{body}"
    );
    assert!(body.contains("signature file"), "{body}");
}

/// A signature buffer is read under the signature grammar, so a `val`'s name
/// is an identifier the analyzer explains, not the debris of a stray `val`
/// under the implementation grammar. Signature files are not resolved, so the
/// name is untracked, and an orphan carries the without-project-context note.
#[test]
fn an_orphan_signature_file_explains_a_val_name() {
    let mut state = crate::common::state();
    let uri = Uri::parse("inmemory:///Sample.fsi").unwrap();
    let sig = "module A\nval f : int -> 'a list\n";
    state.docs.insert(uri.clone(), sig.to_string());

    let hover = run(&mut state, &uri, 1, 4).expect("an explanation for `f`");
    let body = body(&hover);
    assert!(body.starts_with("**No definition available**"), "{body}");
    assert!(body.contains("without project context"), "{body}");
    let range = hover.range.expect("hover.range pins the name");
    assert_eq!((range.start.character, range.end.character), (4, 5));
}

/// A signature buffer whose names the single-file resolver *can* place (a
/// type abbreviation's target, which parses alike under both grammars) is
/// described, as go-to-definition answers it: hover must not claim there is no
/// definition where navigation finds one.
#[test]
fn a_signature_file_name_the_resolver_places_is_not_explained_away() {
    let mut state = crate::common::state();
    let uri = Uri::parse("inmemory:///Sample.fsi").unwrap();
    let sig = "module A\ntype T = int\ntype U = T\n";
    state.docs.insert(uri.clone(), sig.to_string());

    let hover = run(&mut state, &uri, 2, 9).expect("a hover for `T`");
    let body = body(&hover);
    assert!(!body.starts_with("**No definition available**"), "{body}");
}

#[test]
fn cursor_off_identifier_returns_none() {
    // Cursor on whitespace — no recorded resolution contains it.
    let src = "let x = 1\n";
    let (mut state, uri) = orphan_state(src);
    assert!(run(&mut state, &uri, 0, 3).is_none());
}

#[test]
fn missing_buffer_returns_none() {
    let mut state = crate::common::state();
    let uri = Uri::parse("inmemory:///Missing.fs").unwrap();
    assert!(run(&mut state, &uri, 0, 0).is_none());
}

// ----------------------------------------------------------------------------
// Inferred literal types (Phase 3.1) — the fallback when no name resolves.
// Body format mirrors `format_def`: `` `<literal>` — <fsharp-type> literal ``.
// ----------------------------------------------------------------------------

#[test]
fn hovers_an_int_literal() {
    // `let x = 1`: cursor on the literal `1` (column 8). The binder `x` has a
    // resolution; the literal does not, so this exercises the inferred fallback.
    let (mut state, uri) = orphan_state("let x = 1\n");
    let hover = run(&mut state, &uri, 0, 8).expect("hover for the int literal");
    assert_eq!(body(&hover), "`1` — `int` literal");
    let range = hover.range.expect("hover.range pins the literal");
    assert_eq!((range.start.character, range.end.character), (8, 9));
}

#[test]
fn hovers_a_string_literal() {
    // `let s = "hi"`: cursor inside the string literal (column 9).
    let (mut state, uri) = orphan_state("let s = \"hi\"\n");
    let hover = run(&mut state, &uri, 0, 9).expect("hover for the string literal");
    assert_eq!(body(&hover), "`\"hi\"` — `string` literal");
}

#[test]
fn hovers_a_float_literal() {
    let (mut state, uri) = orphan_state("let f = 1.5\n");
    let hover = run(&mut state, &uri, 0, 9).expect("hover for the float literal");
    assert_eq!(body(&hover), "`1.5` — `float` literal");
}

#[test]
fn hovers_a_byte_string_literal() {
    // Byte strings are `byte[]`, and the F# alias matches the assembly crate's.
    let (mut state, uri) = orphan_state("let b = \"ab\"B\n");
    let hover = run(&mut state, &uri, 0, 9).expect("hover for the byte-string literal");
    assert_eq!(body(&hover), "`\"ab\"B` — `byte[]` literal");
}

#[test]
fn annotated_literal_hover_returns_none() {
    // `let x : int64 = 1`: the annotation can retarget the literal, so inference
    // defers it (D5) — and there's no resolution on `1`, so hover stays silent.
    let (mut state, uri) = orphan_state("let x : int64 = 1\n");
    let one_col = "let x : int64 = 1\n".find('1').unwrap() as u32;
    assert!(run(&mut state, &uri, 0, one_col).is_none());
}

#[test]
fn cross_file_qualified_reference_hovers_target_binder() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&a, "module Shared\nlet foo = 1\n");
    let b_src = "module Other\nlet bar = Shared.foo\n";
    write(&b, b_src);

    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(b_uri.clone(), b_src.to_string());

    // Cursor on `foo` (the use) — cross-file `Item` resolution. We get the
    // same hover body whether the cursor is on the use or on the binder,
    // because both refer to the same `Item`; its type is the one the earlier
    // file published for it.
    let foo_col = b_src.find("foo").unwrap() as u32;
    let hover = run(&mut state, &b_uri, 1, foo_col).expect("cross-file hover");
    assert_eq!(body(&hover), "`foo : int` — value");
}

/// A use of an earlier file's generic function hovers with its generalised
/// type, and a later binder applying it takes the instantiated result — the
/// project's inference fold, not per-file inference, serves the hover.
#[test]
fn a_use_of_an_earlier_files_generic_function_is_typed() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&a, "module Shared\nlet ident x = x\n");
    let b_src = "module Other\nlet bar = Shared.ident true\n";
    write(&b, b_src);

    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(b_uri.clone(), b_src.to_string());

    let line1 = b_src.lines().nth(1).unwrap();
    let ident_col = line1.find("ident").unwrap() as u32;
    let hover = run(&mut state, &b_uri, 1, ident_col).expect("cross-file hover");
    assert!(
        body(&hover).contains("'a -> 'a"),
        "the earlier file's generic type: {}",
        body(&hover)
    );
    let bar_col = line1.find("bar").unwrap() as u32;
    let hover = run(&mut state, &b_uri, 1, bar_col).expect("binder hover");
    assert_eq!(body(&hover), "`bar : bool` — value");
}

/// The project hover folds only the Compile **prefix** up to the cursor's file,
/// not the whole project: a cross-file hover on file 1 of a three-file project
/// resolves against files [0, 1] (the target binder is in file 0) and leaves
/// file 2 unfolded. Pins the resolution-slice wiring
/// (`resolved_prefix_and_env_for` with the file's index, not `usize::MAX`).
#[test]
fn project_hover_folds_only_the_prefix_up_to_the_cursor_file() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    let c = tmp.path().join("C.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
            <Compile Include="C.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&a, "module Shared\nlet foo = 1\n");
    let b_src = "module Other\nlet bar = Shared.foo\n";
    write(&b, b_src);
    write(&c, "module Third\nlet baz = Other.bar\n");

    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(b_uri.clone(), b_src.to_string());

    // Cursor on `foo` in B (file 1) — cross-file `Item` resolving into A (file 0).
    let foo_col = b_src.find("foo").unwrap() as u32;
    let hover = run(&mut state, &b_uri, 1, foo_col).expect("cross-file hover");
    assert_eq!(body(&hover), "`foo : int` — value");

    // The fold covered only the prefix [A, B]; C (file 2) was never folded.
    assert_eq!(
        state.semantic.cached_resolved_len(&proj),
        Some(2),
        "hover on file 1 folds the [0, 1] prefix, not file 2"
    );
}

/// A hover infers no file past its own, however deep the resolved prefix
/// runs: after find-references on file 1 of a three-file project has resolved
/// all three (and inferred none), a hover on file 1 infers the [0, 1] prefix
/// only, and answers as before (#1476).
#[test]
fn project_hover_infers_only_the_prefix_up_to_the_cursor_file() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    let c = tmp.path().join("C.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
            <Compile Include="C.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&a, "module Shared\nlet foo = 1\n");
    let b_src = "module Other\nlet bar = Shared.foo\n";
    write(&b, b_src);
    write(&c, "module Third\nlet baz = Other.bar\n");

    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(b_uri.clone(), b_src.to_string());

    let bar_col = b_src.find("bar").unwrap() as u32;
    references::handle(
        &mut state,
        ReferenceParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: b_uri.clone() },
                position: Position {
                    line: 1,
                    character: bar_col,
                },
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: ReferenceContext {
                include_declaration: true,
            },
        },
    )
    .expect("find-references answers");
    assert_eq!(state.semantic.cached_resolved_len(&proj), Some(3));
    assert_eq!(state.semantic.cached_inferred_len(&proj), None);

    let foo_col = b_src.find("foo").unwrap() as u32;
    let hover = run(&mut state, &b_uri, 1, foo_col).expect("cross-file hover");
    assert_eq!(body(&hover), "`foo : int` — value");
    assert_eq!(state.semantic.cached_resolved_len(&proj), Some(3));
    assert_eq!(
        state.semantic.cached_inferred_len(&proj),
        Some(2),
        "hover on file 1 infers the [0, 1] prefix, not file 2"
    );
}

/// A shallow inference after an edit does not cost the next deep request the
/// unchanged suffix: the deepest fold stays the base that request reuses. In
/// a four-file project inferred whole, an edit to file 0 that changes no
/// type, then a hover on file 1 (which infers files 0 and 1), then one on
/// file 3, which infers file 0 afresh and reuses the other three (#1476).
#[test]
fn a_shallow_inference_keeps_the_deeper_one_as_the_base() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let paths = ["A.fs", "B.fs", "C.fs", "D.fs"].map(|name| tmp.path().join(name));
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
            <Compile Include="C.fs" />
            <Compile Include="D.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let sources = [
        "module Shared\nlet foo = 1\n",
        "module Other\nlet bar = Shared.foo\n",
        "module Third\nlet baz = Other.bar\n",
        "module Fourth\nlet qux = Third.baz\n",
    ];
    let mut state = crate::common::state();
    let uris = [0, 1, 2, 3].map(|i| {
        write(&paths[i], sources[i]);
        let uri = Uri::from_file_path(&paths[i]).unwrap();
        state.docs.insert(uri.clone(), sources[i].to_string());
        uri
    });
    let col = |i: usize, name: &str| sources[i].rfind(name).unwrap() as u32;

    let hover = run(&mut state, &uris[3], 1, col(3, "baz")).expect("deep hover");
    assert_eq!(body(&hover), "`baz : int` — value");
    assert_eq!(state.semantic.cached_inferred_len(&proj), Some(4));

    state
        .docs
        .insert(uris[0].clone(), "module Shared\nlet foo = 2\n".to_string());
    let hover = run(&mut state, &uris[1], 1, col(1, "foo")).expect("shallow hover");
    assert_eq!(body(&hover), "`foo : int` — value");
    assert_eq!(state.semantic.cached_inferred_len(&proj), Some(2));
    assert_eq!(state.semantic.last_inference_reused_files(), 1);

    let hover = run(&mut state, &uris[3], 1, col(3, "baz")).expect("deep hover");
    assert_eq!(body(&hover), "`baz : int` — value");
    assert_eq!(state.semantic.cached_inferred_len(&proj), Some(4));
    assert_eq!(
        state.semantic.last_inference_reused_files(),
        3,
        "only the edited file is inferred again"
    );
}

/// After an edit that changes what file 0 publishes, hovers on ever later
/// files each infer the one file the last fold stopped short of, and file 0,
/// which the resolver resolves afresh each time from its own deeper base,
/// read before the edit; every file between is reused from the latest fold,
/// though the deepest fold, read before the edit, cannot serve it (#1476).
#[test]
fn deeper_hovers_after_a_type_change_each_infer_one_more_file() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let paths = ["A.fs", "B.fs", "C.fs", "D.fs"].map(|name| tmp.path().join(name));
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
            <Compile Include="C.fs" />
            <Compile Include="D.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let sources = [
        "module Shared\nlet foo = 1\n",
        "module Other\nlet bar = Shared.foo\n",
        "module Third\nlet baz = Other.bar\n",
        "module Fourth\nlet qux = Third.baz\n",
    ];
    let mut state = crate::common::state();
    let uris = [0, 1, 2, 3].map(|i| {
        write(&paths[i], sources[i]);
        let uri = Uri::from_file_path(&paths[i]).unwrap();
        state.docs.insert(uri.clone(), sources[i].to_string());
        uri
    });
    let col = |i: usize, name: &str| sources[i].rfind(name).unwrap() as u32;
    run(&mut state, &uris[3], 1, col(3, "baz")).expect("deep hover");
    assert_eq!(state.semantic.cached_inferred_len(&proj), Some(4));

    state.docs.insert(
        uris[0].clone(),
        "module Shared\nlet foo = \"one\"\n".to_string(),
    );
    // (cursor file, the name hovered, its type, files reused)
    let steps = [
        (1, "foo", "string", 0),
        (2, "bar", "string", 1),
        (3, "baz", "string", 2),
    ];
    for (file, name, ty, reused) in steps {
        let hover = run(&mut state, &uris[file], 1, col(file, name)).expect("a hover");
        assert_eq!(body(&hover), format!("`{name} : {ty}` — value"));
        assert_eq!(state.semantic.cached_inferred_len(&proj), Some(file + 1));
        assert_eq!(
            state.semantic.last_inference_reused_files(),
            reused,
            "hover on file {file}"
        );
    }
}

#[test]
fn project_file_literal_hover_shows_inferred_type() {
    // Exercises the inferred-type fallback through the *project* hover path.
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let a_src = "module Sample\nlet answer = 42\n";
    write(&a, a_src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src.to_string());

    // Cursor on the literal `42` (line 1). `answer` resolves; `42` does not, so
    // the project hover falls back to the inferred literal type.
    let col = a_src.lines().nth(1).unwrap().find("42").unwrap() as u32;
    let hover = run(&mut state, &a_uri, 1, col).expect("project literal hover");
    assert_eq!(body(&hover), "`42` — `int` literal");

    // Cursor on the binder `answer`: the project hover enriches the resolved
    // name with its inferred type.
    let answer_col = a_src.lines().nth(1).unwrap().find("answer").unwrap() as u32;
    let answer_hover = run(&mut state, &a_uri, 1, answer_col).expect("project binder hover");
    assert_eq!(body(&answer_hover), "`answer : int` — value");
}

// ----------------------------------------------------------------------------
// Referenced-assembly entity / member labels, pinned against a real
// `FSharp.Core.dll`. Driving the full `hover::handle` path to a
// `Resolution::Entity`/`Member` needs a restored project (`project.assets.json`
// + an SDK); these exercise the formatting that path delegates to directly,
// against the same `AssemblyEnv` the handler would build.
// ----------------------------------------------------------------------------

fn ns(segments: &[&str]) -> Vec<String> {
    segments.iter().map(|s| s.to_string()).collect()
}

/// A real `AssemblyEnv` over the shipped `FSharp.Core.dll` (built once via the
/// `tools/fcs-dump` helper). Requires the .NET SDK on PATH — the Nix devShell
/// provides it.
fn fsharp_core_env() -> AssemblyEnv {
    let dll = ensure_fsharp_core_dll();
    let bytes = crate::common::host_fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
    let entities = Ecma335Assembly::parse(&bytes)
        .expect("parse FSharp.Core")
        .enumerate_type_defs()
        .expect("enumerate FSharp.Core");
    AssemblyEnv::from_entities(entities)
}

/// As [`fsharp_core_env`], but built with [`AssemblyEnv::from_assemblies`] so the
/// env *records the DLL path* — required for `member_definition_document` /
/// `entity_definition_document` to locate and read the PDB.
fn fsharp_core_env_with_path() -> AssemblyEnv {
    let dll = ensure_fsharp_core_dll();
    let bytes = crate::common::host_fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
    let entities = Ecma335Assembly::parse(&bytes)
        .expect("parse FSharp.Core")
        .enumerate_type_defs()
        .expect("enumerate FSharp.Core");
    AssemblyEnv::from_assemblies(vec![(dll, entities)])
}

#[test]
fn definition_document_reports_where_member_and_entity_live() {
    // The "say where it is" path behind the hover `Defined in …` line: from a
    // real path-bearing env, a member and its module both resolve to their
    // source document + line via the DLL's PDB.
    let env = fsharp_core_env_with_path();
    let module = env
        .lookup_type(
            &ns(&["Microsoft", "FSharp", "Core"]),
            "ExtraTopLevelOperators",
            0,
        )
        .expect("ExtraTopLevelOperators resolves");
    let printfn = env.member(module, "printfn").expect("printfn member");

    // The PDB-image cache (shared with go-to-definition) lives on `SemanticState`.
    let mut semantic = SemanticState::default();
    let workspace = crate::common::workspace(SdkDiscoveryEnv::default());
    let member_doc = member_definition_document(&mut semantic, &workspace, &env, module, printfn)
        .expect("printfn has a location");
    assert!(
        member_doc.document.ends_with("fslib-extra-pervasives.fs"),
        "got {}",
        member_doc.document
    );
    assert!(member_doc.line >= 1);

    let entity_doc = entity_definition_document(&mut semantic, &workspace, &env, module)
        .expect("the module has a location");
    assert!(
        entity_doc.document.ends_with("fslib-extra-pervasives.fs"),
        "got {}",
        entity_doc.document
    );
}

#[test]
fn entity_hover_label_renders_declaration_namespace_and_provenance() {
    let env = fsharp_core_env();
    let module = env
        .lookup_type(
            &ns(&["Microsoft", "FSharp", "Core"]),
            "ExtraTopLevelOperators",
            0,
        )
        .expect("ExtraTopLevelOperators resolves");
    let body = entity_hover_label(&env, module);
    // `ExtraTopLevelOperators` is `[<AutoOpen>] module` in FSharp.Core: the
    // declaration head carries the attribute + `module` keyword, the namespace
    // is the context line (no kind qualifier — `module` carries the kind).
    let mut lines = body.split("\n\n");
    assert_eq!(
        lines.next(),
        Some("`[<AutoOpen>] module ExtraTopLevelOperators`")
    );
    assert!(
        body.contains("\n\nin `Microsoft.FSharp.Core`\n\n"),
        "expected the namespace context line, got:\n{body}"
    );
    assert!(
        body.contains("\n\nfrom FSharp.Core v"),
        "expected an FSharp.Core provenance line, got:\n{body}"
    );
}

#[test]
fn struct_union_entity_renders_struct_attr_and_union_kind() {
    // `ValueOption<'T>` is a `[<Struct>]` DU: the model keeps the F# kind `Union`
    // and sets `is_struct`. The declaration head carries `[<Struct>] type`; the
    // `union` kind (which `type` collapses) rides on the context line. The env
    // keys F# types by their *source* name (`ValueOption`, not the compiled
    // `FSharpValueOption`).
    let env = fsharp_core_env();
    let value_option = env
        .lookup_type(&ns(&["Microsoft", "FSharp", "Core"]), "ValueOption", 1)
        .expect("ValueOption<'T> resolves");
    let body = entity_hover_label(&env, value_option);
    let mut lines = body.split("\n\n");
    assert_eq!(lines.next(), Some("`[<Struct>] type ValueOption<'T>`"));
    assert!(
        body.contains("\n\nunion, in `Microsoft.FSharp.Core`\n\n"),
        "expected the `union` kind + namespace context line, got:\n{body}"
    );
}

/// A **field-carrying union case** of a referenced assembly is resolved to the
/// nested class fsc compiled it to (`Choice<'T1,'T2>` → `Choice/Choice1Of2`), so
/// the entity itself says only "class" — the reading FCS contradicts, and the
/// one a user sees on hovering `SynConst.String`. The case-ness lives on the
/// *parent* union and is already indexed (`AssemblyEnv::entity_class`), so hover
/// must ask that rather than the raw `EntityKind`.
///
/// The head carries **no** type-parameter list: a nested type re-declares its
/// enclosing type's parameters, so the carrier's `generic_parameters` are the
/// *union's* (`Choice1Of2` reports two) and rendering them would put `<'T1, 'T2>`
/// on a case name, which F# never writes. They belong to the union, which is
/// where the context line renders them.
#[test]
fn union_case_entity_renders_as_a_case_of_its_union() {
    let env = fsharp_core_env();
    let choice = env
        .lookup_type(&ns(&["Microsoft", "FSharp", "Core"]), "Choice", 2)
        .expect("Choice<'T1,'T2> resolves");
    let case = env
        .nested(choice, "Choice1Of2", 2)
        .expect("the Choice1Of2 carrier");
    let body = entity_hover_label(&env, case);
    let mut lines = body.split("\n\n");
    assert_eq!(lines.next(), Some("`union case Choice1Of2`"));
    assert_eq!(
        lines.next(),
        Some("in `Microsoft.FSharp.Core.Choice<'T1, 'T2>`")
    );
    assert!(
        body.contains("\n\nfrom FSharp.Core v"),
        "expected an FSharp.Core provenance line, got:\n{body}"
    );
}

/// A union case named by its union and position
/// ([`borzoi_sema::Resolution::UnionCase`]) renders exactly as a carrier-backed
/// case does — FSharp.Core's `Option` has no carrier for `Some` at all, since
/// fsc compiles a union with one field-carrying case to a single class, so the
/// case is reachable only this way.
#[test]
fn a_union_case_without_a_carrier_renders_as_a_case_of_its_union() {
    let env = fsharp_core_env();
    let option = env
        .lookup_type(&ns(&["Microsoft", "FSharp", "Core"]), "Option", 1)
        .expect("Option<'T> resolves");
    assert!(
        env.nested(option, "Some", 1).is_none(),
        "the premise: `Some` has no carrier class"
    );
    let some = env
        .union_case_index(option, "Some")
        .expect("Option declares Some");
    let body = assembly_union_case_hover_label(&env, option, some);
    let mut lines = body.split("\n\n");
    assert_eq!(lines.next(), Some("`union case Some`"));
    assert_eq!(lines.next(), Some("in `Microsoft.FSharp.Core.Option<'T>`"));
    assert!(
        body.contains("\n\nfrom FSharp.Core v"),
        "expected an FSharp.Core provenance line, got:\n{body}"
    );
}

/// The invariant the union-case bug broke: hover and semantic-token colouring
/// must not contradict each other about whether an entity is a union case.
/// Both surfaces are ours, so this is a self-consistency sweep rather than a
/// differential — and it is the systematic form of the defect, which was not
/// that one case rendered wrongly but that *two views of the same handle*
/// disagreed with nothing able to see it.
///
/// Swept over every interned entity of a real `FSharp.Core.dll` (hence
/// [`AssemblyEnv::all_handles`]): a lookup-driven sweep would miss exactly the
/// compiler-generated nested types this is about — `Choice1Of2@DebugTypeProxy`
/// sits beside the carriers and must *not* read as a case.
///
/// Scoped to the union-case question rather than asserting blanket agreement
/// between the hover keyword and [`AssemblyEnv::entity_class`]: the two are
/// known to diverge for a `module` whose assembly's F# signature is not
/// authoritative (`entity_class` declines it; the declaration head renders
/// `module` regardless). That is a real second instance of this bug family, but
/// it is a different fix, and FSharp.Core — which has an authoritative pickle —
/// cannot exercise it either way.
#[test]
fn hover_calls_an_entity_a_union_case_exactly_when_classification_does() {
    let env = fsharp_core_env();
    let mut swept = 0usize;
    let mut cases = 0usize;
    for handle in env.all_handles() {
        let classified = env.entity_class(handle) == Some(SemanticClass::UnionCase);
        let head = entity_hover_label(&env, handle)
            .split("\n\n")
            .next()
            .expect("a hover body always has a head line")
            .to_string();
        let rendered = head.starts_with("`union case ");
        assert_eq!(
            rendered,
            classified,
            "hover and classification disagree for {} (hover head {head})",
            env.entity_full_name(handle),
        );
        swept += 1;
        cases += usize::from(classified);
    }
    // A sweep that reached no case would pass vacuously — FSharp.Core's
    // `Choice<'T1,'T2>` is the union whose cases are field-carrying, so the
    // count is at least its two carriers.
    assert!(swept > 1000, "expected a whole FSharp.Core, swept {swept}");
    assert!(cases >= 2, "expected the Choice carriers, found {cases}");
}

/// Every name a hover renders must be spelled as F# could write it: a metadata
/// name that needs double backticks must carry them. This is the invariant
/// behind `format_fsharp_name`, asserted over a real assembly rather than the
/// helper alone — the helper being right is not the risk, a *render site that
/// never calls it* is (each name had its own `format!`), and only a sweep over
/// real names sees that.
///
/// FSharp.Core supplies the awkward names for free: fsc's generated types carry
/// `@` (`Choice1Of2@DebugTypeProxy`), which no bare F# identifier may contain.
#[test]
fn every_rendered_name_is_spelled_as_fsharp_could_write_it() {
    let env = fsharp_core_env();
    let mut quoted = 0usize;
    for handle in env.all_handles() {
        let entity = env.entity(handle);
        let name = entity.source_name.as_deref().unwrap_or(&entity.name);
        quoted += usize::from(check_name_rendering(
            name,
            &entity_hover_label(&env, handle),
        ));
        for member in &entity.members {
            // A constructor renders as `new: … -> Owner`: its metadata name
            // (`.ctor`) is not in the output at all, so there is no spelling to
            // check. This is the one exemption, and it is structural — the
            // `quoted` counter below still proves the sweep saw real work.
            if matches!(member, borzoi_assembly::Member::Method(m) if m.is_constructor) {
                continue;
            }
            let name = member_source_name(member);
            let Some(idx) = env.member(handle, name) else {
                // Name-keyed lookup: an overload set or a name the index does
                // not key resolves elsewhere or not at all. The sweep needs a
                // member it can *address*, not every member.
                continue;
            };
            let body = member_hover_label(&env, handle, idx);
            quoted += usize::from(check_name_rendering(name, &body));
            // The context line names the declaring type by its whole enclosing
            // chain, so *every* segment is a rendered name too — and the segment
            // needing backticks is rarely the last one.
            for segment in env.enclosing_chain(handle) {
                let entity = env.entity(segment);
                let name = entity.source_name.as_deref().unwrap_or(&entity.name);
                quoted += usize::from(check_name_rendering(name, &body));
            }
        }
    }
    assert!(
        quoted > 0,
        "the sweep saw no name needing backticks, so it proved nothing — \
         FSharp.Core's `@`-carrying generated names should have supplied some"
    );
}

/// The name a member renders under — its F# source name where metadata records
/// one (`printfn`, not the compiled `PrintFormatLine`).
fn member_source_name(member: &borzoi_assembly::Member) -> &str {
    use borzoi_assembly::Member;
    match member {
        Member::Method(m) => m.source_name.as_deref().unwrap_or(&m.name),
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    }
}

/// Assert `body` spells `name` the way F# would, and report whether it needed
/// backticks (so the caller can prove the sweep was not vacuous).
fn check_name_rendering(name: &str, body: &str) -> bool {
    let rendered = borzoi_assembly::format_fsharp_name(name);
    if rendered == name {
        return false;
    }
    assert!(
        body.contains(rendered.as_ref()),
        "{name:?} needs backticks but the hover body spells it bare:\n{body}"
    );
    // The F# backticks are *content*, and every line carrying them is Markdown:
    // a two-backtick run inside a one-backtick span (or in a bare paragraph)
    // is consumed as a delimiter, so the quotes vanish from what the user sees.
    // The enclosing span must therefore be fenced longer than the run it holds.
    let line = body
        .lines()
        .find(|line| line.contains(rendered.as_ref()))
        .expect("the body contains it, so some line does");
    assert!(
        line.contains("```"),
        "{name:?} is quoted but its line is not fenced past the quotes, so \
         Markdown will eat them:\n{line}"
    );
    true
}

#[test]
fn member_hover_label_renders_signature_declaring_type_and_provenance() {
    let env = fsharp_core_env();
    let module = env
        .lookup_type(
            &ns(&["Microsoft", "FSharp", "Core"]),
            "ExtraTopLevelOperators",
            0,
        )
        .expect("ExtraTopLevelOperators resolves");
    // `printfn` is the F# source name (the IL method is `PrintFormatLine`); a
    // module-level function renders as `val`, the signature is the head, and the
    // declaring module is the context line. The full signature is version-
    // sensitive, so assert its shape rather than pin the whole type.
    let printfn = env.member(module, "printfn").expect("printfn member");
    let body = member_hover_label(&env, module, printfn);
    let head = body.split("\n\n").next().expect("head line");
    assert!(
        head.starts_with("`val printfn") && head.ends_with('`'),
        "expected a `val printfn` signature head, got: {head}"
    );
    assert!(
        body.contains("\n\nin `Microsoft.FSharp.Core.ExtraTopLevelOperators`\n\n"),
        "expected the declaring-module context line, got:\n{body}"
    );
    assert!(
        body.contains("\n\nfrom FSharp.Core v"),
        "expected an FSharp.Core provenance line, got:\n{body}"
    );
}

/// A member of a **nested** type names the whole enclosing chain, not the bare
/// innermost name. A nested ECMA TypeDef declares no namespace of its own, so
/// building the context line from `Entity::namespace` alone drops everything
/// above it: `Choice`'s carrier reported `in Choice1Of2<'T1, 'T2>`, which names
/// no type a reader could look up.
///
/// The type parameters are the entity's own, which for a nested type are the
/// ones it re-declares from its enclosing type — so they render on the last
/// segment (`Choice.Choice1Of2<'T1, 'T2>`) rather than on the `Choice` that
/// introduced them. That is a rendering nicety; the chain is the fact.
#[test]
fn member_of_a_nested_type_names_its_enclosing_chain() {
    let env = fsharp_core_env();
    let choice = env
        .lookup_type(&ns(&["Microsoft", "FSharp", "Core"]), "Choice", 2)
        .expect("Choice<'T1,'T2> resolves");
    let case = env
        .nested(choice, "Choice1Of2", 2)
        .expect("the Choice1Of2 carrier");
    let item = env
        .member(case, "Item")
        .expect("the carrier's Item property");
    let body = member_hover_label(&env, case, item);
    assert!(
        body.contains("\n\nin `Microsoft.FSharp.Core.Choice.Choice1Of2<'T1, 'T2>`\n\n"),
        "expected the enclosing chain on the context line, got:\n{body}"
    );
}

#[test]
fn rqa_attribute_renders_on_non_module_kinds() {
    // FSharp.Core's `netstandard` builds ship their own
    // `DynamicallyAccessedMemberTypes` enum, a polyfill the `net10.0` build
    // beside fcs-dump leaves out, carrying `[<RequireQualifiedAccess>]`. The
    // attribute is valid well beyond modules/unions, so the declaration head must
    // surface it here — the regression a P2 review flagged when the prefix was
    // gated to `Module`/`Union`.
    let env = {
        let dll = crate::common::ensure_netstandard_fsharp_core_dll();
        let bytes =
            crate::common::host_fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
        let entities = Ecma335Assembly::parse(&bytes)
            .expect("parse FSharp.Core")
            .enumerate_type_defs()
            .expect("enumerate FSharp.Core");
        AssemblyEnv::from_entities(entities)
    };
    let enum_handle = env
        .lookup_type(
            &ns(&["System", "Diagnostics", "CodeAnalysis"]),
            "DynamicallyAccessedMemberTypes",
            0,
        )
        .expect("DynamicallyAccessedMemberTypes resolves");
    let body = entity_hover_label(&env, enum_handle);
    let mut lines = body.split("\n\n");
    assert_eq!(
        lines.next(),
        Some("`[<RequireQualifiedAccess>] type DynamicallyAccessedMemberTypes`")
    );
    assert!(
        body.contains("\n\nenum, in `System.Diagnostics.CodeAnalysis`\n\n"),
        "expected the `enum` kind + namespace context line, got:\n{body}"
    );
}

/// A minimal `project.assets.json` listing the `Microsoft.NETCore.App` framework
/// reference for `net10.0` — enough for `build_assembly_env` to enumerate the
/// stubbed framework pack's DLLs. No package references, but a (dummy)
/// `packageFolders` entry is required — the resolver rejects an assets file with
/// none (`PackageFolderMissing`).
fn minimal_assets_json(package_folder: &Path) -> String {
    serde_json::json!({
        "version": 3,
        "targets": { "net10.0": {} },
        "libraries": {},
        "packageFolders": { package_folder.to_str().unwrap(): {} },
        "project": {
            "frameworks": {
                "net10.0": { "frameworkReferences": { "Microsoft.NETCore.App": {} } }
            }
        }
    })
    .to_string()
}

#[test]
fn member_access_hover_shows_int_via_project_assembly_env() {
    // Stage 3.3a end-to-end through the project hover path: `let n = s.Length`
    // hovers `n : int`, driven by inference resolving `System.String.Length`
    // against the project's `AssemblyEnv`. We stub a self-contained `dotnet_root`
    // whose `Microsoft.NETCore.App.Ref` pack holds a *real* `System.Runtime.dll`
    // (so `System.String` and its `Length` property are present), point the temp
    // project's `obj/project.assets.json` at that framework, and wire the stub as
    // the workspace's `dotnet_root`.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Stubbed dotnet_root with a real System.Runtime.dll in the ref pack.
    let dotnet_root = root.join("dotnet");
    let pack = dotnet_root
        .join("packs")
        .join("Microsoft.NETCore.App.Ref")
        .join("10.0.0")
        .join("ref")
        .join("net10.0");
    fs::create_dir_all(&pack).unwrap();
    let real_runtime = ensure_system_runtime_dll();
    fs::copy(&real_runtime, pack.join("System.Runtime.dll"))
        .unwrap_or_else(|e| panic!("copy System.Runtime.dll: {e}"));

    // A dummy NuGet package folder (no packages, but the assets file must name at
    // least one — the resolver rejects zero package folders).
    let pkgs = root.join("pkgs");
    fs::create_dir_all(&pkgs).unwrap();

    // A temp project that lists the source file and is "restored" (assets present).
    let proj = root.join("P.fsproj");
    let src_path = root.join("Lib.fs");
    let src = "module M\nlet s = \"hi\"\nlet n = s.Length\n";
    write(
        &proj,
        r#"<Project>
          <ItemGroup><Compile Include="Lib.fs" /></ItemGroup>
        </Project>"#,
    );
    write(&src_path, src);
    write(
        &root.join("obj").join("project.assets.json"),
        &minimal_assets_json(&pkgs),
    );

    // Wire the stubbed dotnet_root through SDK discovery so
    // `dotnet_root_for_project` (which falls back to the discovery root) returns it.
    let env = SdkDiscoveryEnv {
        dotnet_root: Some(dotnet_root),
        ..SdkDiscoveryEnv::default()
    };
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(env);
    let uri = Uri::from_file_path(&src_path).unwrap();
    state.docs.insert(uri.clone(), src.to_string());

    // Hover on the binder `n` (line 2, `let n = …`, `n` at column 4).
    let hover = run(&mut state, &uri, 2, 4).expect("hover for `n`");
    assert_eq!(body(&hover), "`n : int` — value");
}

#[test]
fn member_name_hover_shows_the_member_via_inference() {
    // Stage 3.3b: hover on `Length` in `s.Length` shows the *member* rendering an
    // assembly-path member gets — the same `Resolution::Member` path — not just
    // the whole access's `int` type. The resolver records `Length` as
    // `Deferred(QualifiedAccess)`; inference's member-resolution side-table
    // supplies the identity.
    let src = "module M\nlet s = \"hi\"\nlet n = s.Length\n";
    let (mut state, uri) = runtime_project_state(src);
    // `Length` starts at column 10 on line 2 (`let n = s.Length`).
    let hover = run(&mut state, &uri, 2, 12).expect("hover for `Length`");
    let body = body(&hover);
    // The member head: an F# property signature for `System.String.Length`.
    assert!(
        body.starts_with("`member Length:") || body.starts_with("`member Length "),
        "expected a member signature head, got:\n{body}"
    );
    assert!(
        body.contains("System.String"),
        "expected the declaring type `System.String`, got:\n{body}"
    );
}

/// At the byte a static member's path ends and a glued operator the resolver
/// defers starts (`System.GC.KeepAlive(*)` against `System.Runtime.dll`
/// alone, before `(*)`), the name under the cursor is the operator's, as
/// FCS's records say: hover does not show the member there under its last
/// name, which inference records ending at that byte (#1526). Every byte of
/// the path itself shows the member under the whole path.
#[test]
fn a_member_path_is_not_hovered_where_a_glued_deferral_starts() {
    let src = "module M\nlet a = System.GC.KeepAlive(*)\n";
    let (mut state, uri) = runtime_project_state(src);
    // `System` starts at column 8 on line 1, `(*)` at column 27.
    let path = run(&mut state, &uri, 1, 26).expect("hover on the path");
    assert!(body(&path).contains("KeepAlive"), "{}", body(&path));
    assert_eq!(
        path.range.map(|r| (r.start.character, r.end.character)),
        Some((8, 27))
    );
    let at_operator = run(&mut state, &uri, 1, 27);
    assert!(
        at_operator
            .as_ref()
            .is_none_or(|hover| !body(hover).contains("KeepAlive")),
        "{at_operator:?}"
    );
}

#[test]
fn member_name_hover_for_literal_receiver() {
    // The `DotGet` shape (`"hi".Length`) surfaces the member too.
    let src = "module M\nlet n = \"hi\".Length\n";
    let (mut state, uri) = runtime_project_state(src);
    // `Length` in `"hi".Length` — after `let n = "hi".`, at column 13 on line 1.
    let hover = run(&mut state, &uri, 1, 14).expect("hover for `Length`");
    let body = body(&hover);
    assert!(
        body.contains("Length") && body.contains("System.String"),
        "expected the String.Length member, got:\n{body}"
    );
}

#[test]
fn method_call_binder_hover_shows_return_type() {
    // Stage 3.3d: `let a = s.ToLowerInvariant()` hovers `a : string`, driven by
    // inference typing the single-candidate instance method call as its return type.
    let src = "module M\nlet s = \"hi\"\nlet a = s.ToLowerInvariant()\n";
    let (mut state, uri) = runtime_project_state(src);
    // The binder `a` on line 2 (`let a = …`), column 4.
    let hover = run(&mut state, &uri, 2, 4).expect("hover for `a`");
    assert_eq!(body(&hover), "`a : string` — value");
}

#[test]
fn method_name_hover_shows_the_method_via_inference() {
    // Stage 3.3d: hover on a *called* method name shows the member rendering — the
    // method is recorded in the same `member_resolutions` side-table 3.3b uses for
    // fields, so the LSP hover path is unchanged.
    let src = "module M\nlet s = \"hi\"\nlet a = s.ToLowerInvariant()\n";
    let (mut state, uri) = runtime_project_state(src);
    // `ToLowerInvariant` starts at column 10 on line 2 (`let a = s.`); cursor inside.
    let hover = run(&mut state, &uri, 2, 12).expect("hover for `ToLowerInvariant`");
    let body = body(&hover);
    assert!(
        body.contains("ToLowerInvariant") && body.contains("System.String"),
        "expected the String.ToLowerInvariant member, got:\n{body}"
    );
}

#[test]
fn static_call_binder_hover_shows_return_type() {
    // Stage OV-7: `let b = System.String.IsNullOrEmpty "x"` hovers `b : bool`,
    // driven by the overload engine typing the static call as its return type.
    let src = "module M\nlet b = System.String.IsNullOrEmpty \"x\"\n";
    let (mut state, uri) = runtime_project_state(src);
    // The binder `b` on line 1 (`let b = …`), column 4.
    let hover = run(&mut state, &uri, 1, 4).expect("hover for `b`");
    assert_eq!(body(&hover), "`b : bool` — value");
}

#[test]
fn static_method_name_hover_shows_the_overload_via_inference() {
    // Stage OV-7: the resolver leaves an *overloaded* static name
    // (`String.Compare`) as `Deferred(QualifiedAccess)`; a committed overload
    // wake records it in `member_resolutions`, so hover lights up through the
    // same member path.
    let src = "module M\nlet c = System.String.Compare(\"a\", \"b\")\n";
    let (mut state, uri) = runtime_project_state(src);
    // `Compare` starts at column 22 on line 1; cursor inside.
    let hover = run(&mut state, &uri, 1, 24).expect("hover for `Compare`");
    let body = body(&hover);
    assert!(
        body.contains("Compare") && body.contains("System.String"),
        "expected the String.Compare member, got:\n{body}"
    );
}

/// The text of both implementations of [`a_repeated_implementation_is_explained`]'s
/// project: one module, given twice.
const TWIN: &str = "module Twin\n\nlet f x = x\n";

/// An implementation repeating an earlier one's module name is one FCS
/// rejects whole (FS0239), so hover on a name in it describes nothing and
/// explains why, naming the earlier file; the first implementation, of the
/// same text, is described (#1598).
#[test]
fn a_repeated_implementation_is_explained() {
    let tmp = TempDir::new().unwrap();
    write(
        &tmp.path().join("P.fsproj"),
        r#"<Project>
          <ItemGroup>
            <Compile Include="First.fs" />
            <Compile Include="Second.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let mut state = crate::common::state();
    let [first, second] = ["First.fs", "Second.fs"].map(|name| {
        let path = tmp.path().join(name);
        write(&path, TWIN);
        let uri = Uri::from_file_path(&path).unwrap();
        state.docs.insert(uri.clone(), TWIN.to_string());
        uri
    });
    let byte = TWIN.rfind('x').unwrap();
    let character = u32::try_from(byte - TWIN[..byte].rfind('\n').unwrap() - 1).unwrap();
    let described = run(&mut state, &first, 2, character).expect("the first file's parameter");
    assert!(body(&described).starts_with("`x"), "{}", body(&described));
    let explained = run(&mut state, &second, 2, character).expect("an explanation");
    let text = body(&explained);
    assert!(text.starts_with("**No definition available**"), "{text}");
    assert!(text.contains("`First.fs`"), "{text}");
}

// ---- the paragraph for each reason a member's types are withheld ----------

/// Builders for hand-made entities, after `display_member.rs` in
/// `borzoi-assembly`'s tests: every field defaulted, a test overrides the
/// few the hover reads.
mod withheld {
    use borzoi_assembly::{
        Access, ArgGroups, AssemblyIdentity, Augmentation, Entity, EntityKind, FSharpConstraints,
        Member, MemberMeasures, MethodLike, MethodSignature, Nullability, ParamDefault, Parameter,
        Primitive, TypeParameter, TypeRef, UnionCases, ValFacts, Variance, Version,
    };

    fn assembly_id() -> AssemblyIdentity {
        AssemblyIdentity {
            name: "Asm".to_string(),
            version: Version {
                major: 1,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token: None,
        }
    }

    pub(super) fn typar(name: &str) -> TypeParameter {
        TypeParameter {
            name: name.to_string(),
            variance: Variance::Invariant,
            reference_type_constraint: false,
            value_type_constraint: false,
            default_constructor_constraint: false,
            is_unmanaged: false,
            allows_ref_struct: false,
            nullability: Nullability::Oblivious,
            type_constraints: vec![],
            fsharp_constraints: FSharpConstraints::Unknowable,
        }
    }

    /// The entity `Fixture.<name>` of `kind`, whose members are `members`
    /// and whose measure fact is `measures`.
    pub(super) fn entity(
        name: &str,
        kind: EntityKind,
        measures: MemberMeasures,
        members: Vec<MethodLike>,
    ) -> Entity {
        Entity {
            extension_member_names: Vec::new(),
            union_cases: UnionCases::Unknowable,
            union_case_makers: Vec::new(),
            static_extension_member_names: Vec::new(),
            is_extension_container: false,
            assembly: assembly_id(),
            namespace: vec!["Fixture".to_string()],
            name: name.to_string(),
            kind,
            access: Access::Public,
            generic_parameters: vec![],
            base_type: None,
            interfaces: vec![],
            members: members
                .into_iter()
                .map(|m| Member::Method(Box::new(m)))
                .collect(),
            skipped_members: vec![],
            method_def_tokens: vec![],
            is_sealed: false,
            nested_types: vec![],
            is_readonly: false,
            is_byref_like: false,
            is_struct: false,
            is_auto_open: false,
            is_require_qualified_access: false,
            metadata_name: Some(name.to_string()),
            marker_compiled_name: None,
            is_no_equality: false,
            is_no_comparison: false,
            is_structural_equality: false,
            is_structural_comparison: false,
            is_allow_null_literal: false,
            is_no_pia_local: false,
            obsolete: None,
            compiler_message: None,
            experimental: None,
            default_member: None,
            compiler_feature_required: vec![],
            source_name: None,
            custom_attrs: vec![],
            abbreviation_target: None,
            definition_range: None,
            member_measures: measures,
        }
    }

    pub(super) fn int() -> TypeRef {
        TypeRef::Primitive(Primitive::I4)
    }

    pub(super) fn method_var(index: u16) -> TypeRef {
        TypeRef::Var {
            index,
            is_method: true,
        }
    }

    pub(super) fn fsharp_func(from: TypeRef, to: TypeRef) -> TypeRef {
        TypeRef::Named {
            assembly: None,
            namespace: vec![
                "Microsoft".to_string(),
                "FSharp".to_string(),
                "Core".to_string(),
            ],
            name: "FSharpFunc".to_string(),
            type_args: vec![
                borzoi_assembly::NullableType::oblivious(from),
                borzoi_assembly::NullableType::oblivious(to),
            ],
            segment_arities: vec![2],
        }
    }

    pub(super) fn param(name: &str, ty: TypeRef) -> Parameter {
        Parameter {
            name: Some(name.to_string()),
            ty,
            is_byref: false,
            is_out: false,
            is_readonly_ref: false,
            default: ParamDefault::None,
            is_param_array: false,
            nullability: Nullability::Oblivious,
        }
    }

    pub(super) fn method(name: &str, parameters: Vec<Parameter>, ret: TypeRef) -> MethodLike {
        MethodLike {
            val_facts: ValFacts::NotFSharp,
            definition_range: None,
            name: name.to_string(),
            access: Access::Public,
            signature: MethodSignature {
                parameters,
                return_type: ret,
                return_nullability: Nullability::Oblivious,
            },
            arg_group_count: Some(1),
            arg_groups: ArgGroups::NotFSharp,
            is_static: false,
            is_virtual: false,
            is_abstract: false,
            is_constructor: false,
            module_value: None,
            is_module_value_binding: false,
            is_extension_method: false,
            augmentation: Augmentation::No,
            is_final: false,
            is_newslot: false,
            is_hide_by_sig: false,
            generic_parameters: vec![],
            obsolete: None,
            experimental: None,
            sets_required_members: false,
            compiler_feature_required: vec![],
            source_name: None,
            custom_attrs: vec![],
            metadata_token: 0,
            implements: Vec::new(),
            unclassified_impls: Vec::new(),
            xml_doc_sig: None,
            drops_optional_modifier: false,
            custom_operation: None,
            has_other_method_impl: false,
        }
    }
}

/// Each reason a member hover withholds the member's types writes the
/// paragraph that names it and neither of the others, and shows no type in
/// the head: a measure the compiled signature may have dropped, argument
/// groups the pickle did not record, and an augmentation whose own type
/// parameters cannot be told from its target's. The phrases are the hover's
/// text, written out, so a swap of the paragraphs fails here (#1633).
#[test]
fn each_reason_for_withholding_a_members_types_writes_its_own_paragraph() {
    use borzoi_assembly::{ArgGroups, Augmentation, EntityKind, MemberMeasures};
    use withheld::{entity, fsharp_func, int, method, method_var, param, typar};

    // A method whose measures are unknowable: one parameter, so its groups
    // are no question.
    let measured = entity(
        "Measured",
        EntityKind::Class,
        MemberMeasures::Unknowable,
        vec![method("M", vec![param("a", int())], int())],
    );
    // A non-F# measure fact, and two parameters whose grouping is unknown.
    let mut grouped = method("M", vec![param("a", int()), param("b", int())], int());
    grouped.arg_groups = ArgGroups::Unknowable;
    let grouped = entity(
        "Grouped",
        EntityKind::Class,
        MemberMeasures::NotFSharp,
        vec![grouped],
    );
    // A module's static extension method over a generic target, whose target
    // type parameters were not read.
    let mut mapx = method(
        "G`1.MapX",
        vec![
            param("x", method_var(0)),
            param("f", fsharp_func(method_var(0), method_var(1))),
        ],
        method_var(1),
    );
    mapx.source_name = Some("MapX".to_string());
    mapx.is_static = true;
    mapx.is_extension_method = true;
    mapx.generic_parameters = vec![typar("t"), typar("u")];
    mapx.augmentation = Augmentation::Certain {
        target_typars: None,
    };
    let augmented = entity(
        "Augmented",
        EntityKind::Module,
        MemberMeasures::NotFSharp,
        vec![mapx],
    );
    let env = AssemblyEnv::from_entities(vec![measured, grouped, augmented]);

    const PHRASES: [&str; 3] = [
        "drops units of measure",
        "group into curried arguments",
        "type parameters are its own",
    ];
    for (name, member, phrase) in [
        ("Measured", "M", PHRASES[0]),
        ("Grouped", "M", PHRASES[1]),
        ("Augmented", "MapX", PHRASES[2]),
    ] {
        let owner = env
            .lookup_type(&ns(&["Fixture"]), name, 0)
            .unwrap_or_else(|| panic!("{name} resolves"));
        let idx = env
            .member(owner, member)
            .unwrap_or_else(|| panic!("{name}.{member} resolves"));
        let body = member_hover_label(&env, owner, idx);
        assert_eq!(
            body.matches("Types not shown:").count(),
            1,
            "{name}: {body}"
        );
        for other in PHRASES {
            assert_eq!(
                body.contains(other),
                other == phrase,
                "{name}: {other}: {body}"
            );
        }
        let head = body.split("\n\n").next().expect("a head");
        assert!(
            !head.contains(':'),
            "{name}: the head shows no type: {head}"
        );
    }
}
