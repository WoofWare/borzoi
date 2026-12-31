//! Tests for the `textDocument/references` handler.
//!
//! Drive `handle` directly with a populated `State` — the JSON-RPC harness
//! lands with Stage 8. These tests pin the algorithm: cursor →
//! `Resolution` → every matching range in every file, with
//! `include_declaration` honoured.

use borzoi::uri::UriExt as _;
use std::fs;
use std::path::Path;

use borzoi::handlers::references;
use borzoi::server::State;
use lsp_types::{
    Location, PartialResultParams, Position, ReferenceContext, ReferenceParams,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use tempfile::TempDir;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn params(uri: &Uri, line: u32, character: u32, include_declaration: bool) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: Position { line, character },
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration,
        },
    }
}

fn run(
    state: &mut State,
    uri: &Uri,
    line: u32,
    character: u32,
    include_declaration: bool,
) -> Vec<Location> {
    references::handle(state, params(uri, line, character, include_declaration))
        .expect("the handler identifies the cursor's symbol")
}

fn orphan_state(text: &str) -> (State, Uri) {
    let mut state = crate::common::state();
    let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
    state.docs.insert(uri.clone(), text.to_string());
    (state, uri)
}

fn assert_argument_label_is_deferred(src: &str, binder: Position, label: Position, rhs: Position) {
    let (state, uri) = orphan_state(src);
    assert_argument_label_is_deferred_in(state, uri, binder, label, rhs);
}

/// [`assert_argument_label_is_deferred`] over a buffer already in `state`.
fn assert_argument_label_is_deferred_in(
    mut state: State,
    uri: Uri,
    binder: Position,
    label: Position,
    rhs: Position,
) {
    let locs = run(&mut state, &uri, binder.line, binder.character, true);
    assert_eq!(locs.len(), 2, "binder plus the argument's RHS: {locs:#?}");
    assert!(
        locs.iter().any(|location| location.range.start == rhs),
        "the RHS value reference is retained: {locs:#?}"
    );
    assert!(
        locs.iter().all(|location| location.range.start != label),
        "the named-argument label is not a lexical value reference: {locs:#?}"
    );

    let from_label =
        references::handle(&mut state, params(&uri, label.line, label.character, true));
    assert!(
        from_label.is_err(),
        "a cursor whose meaning depends on the callee's type is deferred: {from_label:#?}"
    );
}

#[test]
fn local_let_collects_self_and_uses_with_declaration() {
    // `let x = 1 in x + x` — `x` resolves three times: the binder's self-
    // range and two uses. With include_declaration=true we report all three.
    let src = "let x = 1\nlet y = x + x\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor on the binder `x` (line 0 col 4).
    let locs = run(&mut state, &uri, 0, 4, true);
    assert_eq!(locs.len(), 3, "{locs:#?}");
    // All in the same URI.
    assert!(locs.iter().all(|l| l.uri == uri));
}

#[test]
fn local_let_omits_declaration_when_requested() {
    // Same source; include_declaration=false → only the two uses.
    let src = "let x = 1\nlet y = x + x\n";
    let (mut state, uri) = orphan_state(src);

    let locs = run(&mut state, &uri, 0, 4, false);
    assert_eq!(locs.len(), 2, "{locs:#?}");
    // Neither remaining location overlaps the binder at (0, 4..5).
    let decl = lsp_types::Range {
        start: Position {
            line: 0,
            character: 4,
        },
        end: Position {
            line: 0,
            character: 5,
        },
    };
    assert!(
        locs.iter().all(|l| l.range != decl),
        "decl range leaked: {locs:#?}"
    );
}

#[test]
fn shadowing_param_does_not_pollute_outer_let() {
    // Outer `let x` shadowed by an inner parameter `x`. Cursor on the inner
    // parameter use should *not* drag references to the outer `x` in. The
    // shadowing produces distinct `DefId`s, so the `Local` resolutions are
    // unequal under PartialEq.
    let src = "let x = 1\nlet f x = x\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor on the parameter use `x` in `let f x = x`: column 10 on line 1.
    let locs = run(&mut state, &uri, 1, 10, true);
    // 2 references: the parameter binder at (1, 6..7) and its use at (1, 10..11).
    assert_eq!(locs.len(), 2, "{locs:#?}");
    for l in &locs {
        assert_eq!(l.range.start.line, 1);
        // None of them should be the outer `let x` at (0, 4..5).
        assert_ne!(l.range.start.character, 4);
    }
}

#[test]
fn ambiguous_argument_label_is_deferred_from_same_named_value_references() {
    let src = "let x = 42\nf(x = x)\n";
    let (mut state, uri) = orphan_state(src);

    let locs = run(&mut state, &uri, 0, 4, true);
    assert_eq!(
        locs.len(),
        2,
        "binder plus the named argument's RHS: {locs:#?}"
    );
    assert!(
        locs.iter().any(|location| {
            location.range.start
                == Position {
                    line: 1,
                    character: 6,
                }
        }),
        "the RHS value reference is retained: {locs:#?}"
    );
    assert!(
        locs.iter().all(|location| {
            location.range.start
                != Position {
                    line: 1,
                    character: 2,
                }
        }),
        "the named-argument label is not a lexical value reference: {locs:#?}"
    );

    let from_ambiguous_label = references::handle(&mut state, params(&uri, 1, 2, true));
    assert!(
        from_ambiguous_label.is_err(),
        "a cursor whose meaning depends on the callee's type is deferred: {from_ambiguous_label:#?}"
    );
}

/// `M.g (x = true)` in a project file: the resolver proves the module
/// function `M.g` and records `x` as the value, but find-references does not
/// list the left of `x = v` under a dotted head, and says why at a cursor
/// there.
#[test]
fn a_label_the_resolver_records_under_a_dotted_head_is_a_possible_label() {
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
    let src =
        "module A\nmodule M =\n    let g (b: bool) = b\nlet x = true\nlet r = M.g (x = true)\n";
    write(&a, src);
    let uri = Uri::from_file_path(&a).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(uri.clone(), src.to_string());
    let locs = run(&mut state, &uri, 3, 4, true);
    assert_eq!(locs.len(), 1, "the binder alone: {locs:#?}");
    let from_label = references::handle(&mut state, params(&uri, 4, 13, true));
    assert_eq!(
        from_label,
        Err(references::UsesUnknown::PossibleLabel),
        "the label's reason"
    );
}

#[test]
fn explicit_constructor_argument_label_is_deferred() {
    assert_argument_label_is_deferred(
        "let value = 1\nlet result = new C(value = value)\n",
        Position {
            line: 0,
            character: 4,
        },
        Position {
            line: 1,
            character: 19,
        },
        Position {
            line: 1,
            character: 27,
        },
    );
}

#[test]
fn object_expression_constructor_argument_label_is_deferred() {
    assert_argument_label_is_deferred(
        "let value = 1\nlet result = { new C(value = value) with member _.M () = () }\n",
        Position {
            line: 0,
            character: 4,
        },
        Position {
            line: 1,
            character: 21,
        },
        Position {
            line: 1,
            character: 29,
        },
    );
}

#[test]
fn optional_argument_label_is_deferred() {
    assert_argument_label_is_deferred(
        "let opt = 1\nC.M(?opt = opt)\n",
        Position {
            line: 0,
            character: 4,
        },
        Position {
            line: 1,
            character: 5,
        },
        Position {
            line: 1,
            character: 11,
        },
    );
}

#[test]
fn argument_label_with_intervening_comment_is_deferred() {
    assert_argument_label_is_deferred(
        "let x = 1\nC.M(x (* comment *) = x)\n",
        Position {
            line: 0,
            character: 4,
        },
        Position {
            line: 1,
            character: 4,
        },
        Position {
            line: 1,
            character: 22,
        },
    );
}

#[test]
fn equality_inside_an_infix_rhs_is_not_an_argument_label() {
    let src = "let x = 1\nlet y = 2\nlet result = true && (x = y)\n";
    let (mut state, uri) = orphan_state(src);

    let locs = run(&mut state, &uri, 0, 4, true);
    assert_eq!(locs.len(), 2, "binder plus the equality use: {locs:#?}");
    assert!(
        locs.iter().any(|location| {
            location.range.start
                == Position {
                    line: 2,
                    character: 22,
                }
        }),
        "the equality's left operand remains a reference: {locs:#?}"
    );
}

#[test]
fn query_join_equality_is_not_an_argument_label() {
    // A name inside an expression over a builder whose custom operations
    // are unknown declines: an orphan document's env read nothing, so its
    // builders' extensions are unknown, and the project's empty env has no
    // FSharp.Core to say what FSharp.Core's `query` is. So the file is a
    // project's with a complete, empty env, and the builder its own, with
    // no operations.
    let src = "type Q() = member _.Yield(x: int) = x\nlet query = Q()\nlet xs = [1]\nlet a = 1\nlet b = 1\nlet result = query { for x in xs do join y in xs on (a = b); select x }\n";
    let (mut state, uri) = crate::common::complete_empty_project_state(src);

    let locs = run(&mut state, &uri, 3, 4, true);
    assert_eq!(
        locs.len(),
        2,
        "binder plus the join equality use: {locs:#?}"
    );
    assert!(
        locs.iter().any(|location| {
            location.range.start
                == Position {
                    line: 5,
                    character: 53,
                }
        }),
        "the query join's equality operand remains a reference: {locs:#?}"
    );
}

#[test]
fn query_join_direct_rhs_call_still_defers_argument_labels() {
    // The builder is the file's own, with no custom operations, in a
    // project with a complete, empty env
    // (`query_join_equality_is_not_an_argument_label`).
    let (state, uri) = crate::common::complete_empty_project_state(
        "type Q() = member _.Yield(x: int) = x\nlet query = Q()\nlet x = 1\nlet result = query { join y in C.M(?x = x) }\n",
    );
    assert_argument_label_is_deferred_in(
        state,
        uri,
        Position {
            line: 2,
            character: 4,
        },
        Position {
            line: 3,
            character: 36,
        },
        Position {
            line: 3,
            character: 40,
        },
    );
}

#[test]
fn qualified_equality_operand_is_not_an_argument_label() {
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
    let a_src = "module Lib\nlet x = 1\n";
    let b_src = "module Use\nlet y = 2\nlet result = id (Lib.x = y)\n";
    write(&a, a_src);
    write(&b, b_src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src.to_string());
    state.docs.insert(b_uri.clone(), b_src.to_string());

    let locs = run(&mut state, &a_uri, 1, 4, true);
    assert_eq!(
        locs.len(),
        2,
        "definition plus the qualified equality use: {locs:#?}"
    );
    assert!(
        locs.iter().any(|location| {
            location.uri == b_uri
                && location.range.start
                    == Position {
                        line: 2,
                        character: 17,
                    }
        }),
        "the qualified equality operand remains a reference: {locs:#?}"
    );
}

/// A cursor on a name the analyzer did not identify has no list: the
/// handler says why, with the reason hover explains there.
#[test]
fn an_unbound_name_has_a_symbol_reason() {
    let (mut state, uri) = orphan_state("let _ = nowhere\n");
    let resp = references::handle(&mut state, params(&uri, 0, 9, true));
    assert_eq!(
        resp,
        Err(references::UsesUnknown::Symbol(
            borzoi::handlers::definition_availability::DefinitionUnavailable {
                reason: borzoi::handlers::definition_availability::UnavailableReason::UnboundName,
                analysis: borzoi::handlers::definition_availability::Analysis::SingleFile,
            }
        ))
    );
}

#[test]
fn cross_file_item_collects_uses_in_every_file() {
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
    let b_src = "module Other\nlet bar = Shared.foo\nlet baz = Shared.foo\n";
    write(&b, b_src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    let a_src = "module Shared\nlet foo = 1\n";
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src.to_string());
    state.docs.insert(b_uri.clone(), b_src.to_string());

    // Cursor on the `foo` binder in A (line 1, col 4..7). With
    // include_declaration=true we expect 3: the binder + 2 uses in B.
    let locs = run(&mut state, &a_uri, 1, 4, true);
    assert_eq!(locs.len(), 3, "{locs:#?}");
    let on_a = locs.iter().filter(|l| l.uri == a_uri).count();
    let on_b = locs.iter().filter(|l| l.uri == b_uri).count();
    assert_eq!(on_a, 1, "expected 1 ref in A (the binder)");
    assert_eq!(on_b, 2, "expected 2 refs in B");
}

#[test]
fn cross_file_item_omits_declaration() {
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
    let b_src = "module Other\nlet bar = Shared.foo\nlet baz = Shared.foo\n";
    write(&b, b_src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    let a_src = "module Shared\nlet foo = 1\n";
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src.to_string());
    state.docs.insert(b_uri.clone(), b_src.to_string());

    // Cursor on the binder; include_declaration=false → 2 hits, both in B.
    let locs = run(&mut state, &a_uri, 1, 4, false);
    assert_eq!(locs.len(), 2, "{locs:#?}");
    assert!(locs.iter().all(|l| l.uri == b_uri));
}

#[test]
fn cross_file_active_pattern_case_includes_the_recognizer_declaration() {
    // References of a cross-file active-pattern case (Stage 3a) must include its
    // DECLARATION (the recognizer span) when the client asks — the declaration
    // span self-resolves to the recognizer, not the case's `Item`, so it is added
    // explicitly. A's `g` uses `Even`, B's `f` uses it cross-file: with the
    // declaration, three locations (recognizer span in A + A use + B use); without
    // it, the two uses.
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
    let a_src = "module Lib\nlet (|Even|Odd|) n = if n % 2 = 0 then Even else Odd\nlet g x = match x with Even -> 1 | Odd -> 0\n";
    let b_src = "module Other\nopen Lib\nlet f x = match x with Even -> 1 | Odd -> 0\n";
    write(&a, a_src);
    write(&b, b_src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src.to_string());
    state.docs.insert(b_uri.clone(), b_src.to_string());

    // Cursor on A's `g` use of `Even` (line 2, col 23). With the declaration: the
    // recognizer span in A + the A use + the B use.
    let with_decl = run(&mut state, &a_uri, 2, 23, true);
    assert_eq!(with_decl.len(), 3, "{with_decl:#?}");
    let on_a = with_decl.iter().filter(|l| l.uri == a_uri).count();
    let on_b = with_decl.iter().filter(|l| l.uri == b_uri).count();
    assert_eq!(on_a, 2, "recognizer declaration + the A use are in A");
    assert_eq!(on_b, 1, "the B use is in B");
    // The recognizer declaration is at the `|Even|Odd|` span (line 1).
    assert!(
        with_decl
            .iter()
            .any(|l| l.uri == a_uri && l.range.start.line == 1),
        "the recognizer declaration span is included: {with_decl:#?}"
    );

    // Without the declaration: just the two uses.
    let without_decl = run(&mut state, &a_uri, 2, 23, false);
    assert_eq!(without_decl.len(), 2, "{without_decl:#?}");
}

#[test]
fn local_resolution_short_circuits_to_cursor_file() {
    // A `Local` in file 2 of a 4-file project shouldn't even iterate the
    // other files. We can't directly observe the loop, but we can pin the
    // outward behaviour: only file 2's URI appears in the result, and the
    // count matches the in-file uses.
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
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
    write(&tmp.path().join("A.fs"), "let common = 1\n");
    write(&tmp.path().join("B.fs"), "let common = 2\n"); // shadowed; same name.
    let c_src = "let common = 3\nlet x = common\nlet y = common\n";
    write(&tmp.path().join("C.fs"), c_src);

    let c_uri = Uri::from_file_path(tmp.path().join("C.fs")).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(c_uri.clone(), c_src.to_string());

    // Cursor on C's `common` use. The resolution is the *Item* C exports,
    // not a Local — but no other file references it, so the result is just
    // the 3 hits in C (binder + 2 uses), proving the iteration only matches
    // by Resolution identity and ignores same-named items in A/B.
    let locs = run(&mut state, &c_uri, 1, 8, true);
    assert!(locs.iter().all(|l| l.uri == c_uri));
    assert_eq!(locs.len(), 3, "{locs:#?}");
}

#[test]
fn orphan_file_falls_back_to_single_file_references() {
    // Partial project (unresolved Import) → single-file fallback exercised.
    // A local reference still yields multiple matches.
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let f = tmp.path().join("Lib.fs");
    write(
        &proj,
        r#"<Project>
          <Import Project="Missing.props" />
          <ItemGroup><Compile Include="Lib.fs" /></ItemGroup>
        </Project>"#,
    );
    let src = "let x = 1\nlet y = x\nlet z = x\n";
    write(&f, src);

    let uri = Uri::from_file_path(&f).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(uri.clone(), src.to_string());

    let locs = run(&mut state, &uri, 0, 4, true);
    // Binder + 2 uses = 3 references.
    assert_eq!(locs.len(), 3, "{locs:#?}");
}

/// References on an attribute name list the attribute occurrence itself: the
/// attribute-type resolutions live in their own map (EX-3 §2(d)), and both the
/// target lookup and the occurrence collection must chain it — from the
/// attribute use, and from the type's declaration.
#[test]
fn attribute_use_participates_in_references() {
    let src = "type MyAttrAttribute() =\n    inherit System.Attribute()\n\n[<MyAttr>]\nlet x = 1\n";
    let (mut state, uri) = orphan_state(src);

    // Cursor inside the attribute name `MyAttr` (line 3, cols 2..8).
    let locs = run(&mut state, &uri, 3, 4, true);
    // The declaration's self-range plus the attribute occurrence.
    assert_eq!(locs.len(), 2, "{locs:#?}");
    assert!(locs.iter().all(|l| l.uri == uri));
    // Excluding the declaration leaves exactly the attribute occurrence.
    let locs = run(&mut state, &uri, 3, 4, false);
    assert_eq!(locs.len(), 1, "{locs:#?}");
    assert_eq!(
        locs[0].range.start,
        lsp_types::Position {
            line: 3,
            character: 2
        }
    );
}

#[test]
fn or_pattern_alternatives_are_references_to_one_binder() {
    // `A v | B v -> v` binds a single `v`. Every alternative's spelling is a
    // reference to it, so a cursor anywhere among them finds the whole set —
    // and go-to-definition from the *second* alternative lands on the first,
    // not on itself.
    let src =
        "type T = A of int | B of int\nlet f t =\n    match t with\n    | A v\n    | B v -> v\n";
    let (mut state, uri) = orphan_state(src);

    let first = lsp_types::Position {
        line: 3,
        character: 8,
    };
    let second = lsp_types::Position {
        line: 4,
        character: 8,
    };
    let body = lsp_types::Position {
        line: 4,
        character: 13,
    };

    for cursor in [first, second, body] {
        let locs = run(&mut state, &uri, cursor.line, cursor.character, true);
        assert_eq!(
            locs.len(),
            3,
            "the binder and both later occurrences, from {cursor:?}: {locs:#?}"
        );
        let starts: Vec<_> = locs.iter().map(|l| l.range.start).collect();
        for expected in [first, second, body] {
            assert!(
                starts.contains(&expected),
                "missing {expected:?}: {locs:#?}"
            );
        }
    }

    // Only the first alternative is the declaration: excluding it leaves the
    // second alternative and the body use.
    let locs = run(&mut state, &uri, first.line, first.character, false);
    assert_eq!(locs.len(), 2, "{locs:#?}");
    assert!(locs.iter().all(|l| l.range.start != first), "{locs:#?}");
}

/// Whether `locs` lists each file's references in source order. (Which file
/// comes first is the project's Compile order, asserted by the caller.)
fn in_source_order(locs: &[Location]) -> bool {
    locs.windows(2).all(|w| {
        w[0].uri != w[1].uri
            || (w[0].range.start.line, w[0].range.start.character)
                < (w[1].range.start.line, w[1].range.start.character)
    })
}

/// References come back in source order, file by file in Compile order. The
/// resolver records occurrences in a `HashMap`, whose iteration order is
/// randomised per instance, so without an explicit order two folds of the same
/// text — a cache hit and a cold session, or two cold sessions — list the same
/// references differently. With eight occurrences, a random order passes this
/// by chance once in 40,320 runs.
#[test]
fn references_are_listed_in_source_order() {
    let uses: String = ["a", "b", "c", "d", "e", "f", "g"]
        .iter()
        .map(|n| format!("let {n} = x\n"))
        .collect();

    // The single-file path.
    let (mut state, uri) = orphan_state(&format!("let x = 1\n{uses}"));
    let locs = run(&mut state, &uri, 0, 4, true);
    assert_eq!(locs.len(), 8, "{locs:#?}");
    assert!(in_source_order(&locs), "{locs:#?}");

    // The project path, across two files.
    let tmp = TempDir::new().unwrap();
    write(
        &tmp.path().join("P.fsproj"),
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let a_src = format!("module Lib\nlet x = 1\n{uses}");
    let b_src: String = std::iter::once("module Use\n".to_string())
        .chain(
            ["h", "i", "j", "k", "l", "m", "n"]
                .iter()
                .map(|n| format!("let {n} = Lib.x\n")),
        )
        .collect();
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    write(&a, &a_src);
    write(&b, &b_src);
    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src);
    state.docs.insert(b_uri.clone(), b_src);
    let locs = run(&mut state, &a_uri, 1, 4, true);
    assert_eq!(locs.len(), 15, "{locs:#?}");
    let first_b = locs.iter().position(|l| l.uri == b_uri).expect("uses in B");
    assert!(
        locs[..first_b].iter().all(|l| l.uri == a_uri)
            && locs[first_b..].iter().all(|l| l.uri == b_uri),
        "A's references, then B's: {locs:#?}"
    );
    assert!(in_source_order(&locs), "{locs:#?}");
}

/// A file the client has not opened is read from disk, and its positions must
/// be the ones an editor shows and FCS reports, neither of which counts a
/// byte-order mark. The last file of a project needs no module header, so its
/// line 0 can hold uses: the references to `foo` there land on the same columns
/// whether or not the file on disk starts with a mark.
#[test]
fn an_unopened_files_byte_order_mark_moves_no_line_zero_reference() {
    let src = "let bar = Shared.foo + Shared.foo\n";
    let locations = |prefix: &str| {
        let tmp = TempDir::new().unwrap();
        write(
            &tmp.path().join("P.fsproj"),
            r#"<Project>
              <ItemGroup>
                <Compile Include="A.fs" />
                <Compile Include="B.fs" />
              </ItemGroup>
            </Project>"#,
        );
        let a = tmp.path().join("A.fs");
        let b = tmp.path().join("B.fs");
        let a_src = "module Shared\nlet foo = 1\n";
        write(&a, a_src);
        write(&b, &format!("{prefix}{src}"));
        let a_uri = Uri::from_file_path(&a).unwrap();
        let b_uri = Uri::from_file_path(&b).unwrap();
        let mut state = crate::common::state();
        // Only A is open; B is read from disk.
        state.docs.insert(a_uri.clone(), a_src.to_string());
        run(&mut state, &a_uri, 1, 5, false)
            .into_iter()
            .filter(|l| l.uri == b_uri)
            .map(|l| l.range)
            .collect::<Vec<_>>()
    };
    let plain = locations("");
    let foo_ends: Vec<_> = src
        .match_indices("foo")
        .map(|(byte, _)| Position {
            line: 0,
            character: u32::try_from(byte + 3).unwrap(),
        })
        .collect();
    assert_eq!(
        plain.iter().map(|r| r.end).collect::<Vec<_>>(),
        foo_ends,
        "both uses on line 0 are found: {plain:?}"
    );
    assert_eq!(locations("\u{feff}"), plain);
}

/// A buffer analysed alone reads no reference, so a use of the file's own
/// `sqrt` after an `open` that could rebind it is no reference to the
/// file's `sqrt`: FCS binds FSharp.Core's there (#1600). The handler says
/// why it has no list, as hover explains it.
#[test]
fn an_orphans_own_name_after_an_open_has_no_references() {
    let src = "let sqrt = 1\nopen Microsoft.FSharp.Core.Operators\nlet root = sqrt 4.0\n";
    let (mut state, uri) = orphan_state(src);
    assert_eq!(
        references::handle(&mut state, params(&uri, 2, 12, true)),
        Err(references::UsesUnknown::Symbol(
            borzoi::handlers::definition_availability::DefinitionUnavailable {
                reason:
                    borzoi::handlers::definition_availability::UnavailableReason::OpenedOverUnread,
                analysis: borzoi::handlers::definition_availability::Analysis::SingleFile,
            }
        ))
    );
}

/// The near miss: with the `open` before the declaration, the use and the
/// declaration are both references to the file's own `sqrt`.
#[test]
fn an_orphans_own_name_declared_after_the_open_has_its_references() {
    let src = "open Microsoft.FSharp.Core.Operators\nlet sqrt = 1\nlet root = sqrt 4.0\n";
    let (mut state, uri) = orphan_state(src);
    assert_eq!(run(&mut state, &uri, 2, 12, true).len(), 2);
}

/// A one-project world: `project` as the project file, and `files` (name,
/// text) on disk and open, in a fresh state.
fn project_state(project: &str, files: &[(&str, &str)]) -> (TempDir, State, Vec<Uri>) {
    let tmp = TempDir::new().unwrap();
    write(&tmp.path().join("P.fsproj"), project);
    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    let mut uris = Vec::new();
    for (name, text) in files {
        let path = tmp.path().join(name);
        write(&path, text);
        let uri = Uri::from_file_path(&path).unwrap();
        state.docs.insert(uri.clone(), (*text).to_string());
        uris.push(uri);
    }
    (tmp, state, uris)
}

/// A project that evaluates, compiling `items` in order.
fn plain_project(items: &[&str]) -> String {
    let items: String = items
        .iter()
        .map(|item| format!("<Compile Include=\"{item}\" />"))
        .collect();
    format!("<Project><ItemGroup>{items}</ItemGroup></Project>")
}

/// In a project the folds serve, a use the resolver leaves undecided
/// (`limit` in `not (limit = 2)`, where `not` is not known to be a function,
/// so `limit` may be a named argument) keeps the binder's empty list from
/// being given: FCS reads an equality there and reports a use
/// (handlers_references_diff's `viaCallee`). The answer names the line.
#[test]
fn an_undecided_use_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[("Lib.fs", "let limit = 2\nlet r = not (limit = 2)\n")],
    );
    let answer = references::handle(&mut state, params(&uris[0], 0, 4, false));
    let path = uris[0].to_file_path().unwrap();
    assert_eq!(
        answer,
        Err(references::UsesUnknown::NameWrittenElsewhere {
            file: path,
            line: 2
        })
    );
}

/// The line an undecided use is named by is counted as the client counts
/// lines, a carriage return alone ending one too: each line end of the
/// file, spelled every way the server reads one.
#[test]
fn an_undecided_use_is_named_by_the_clients_line() {
    for (end, line) in [("\n", 4), ("\r\n", 4), ("\r", 4)] {
        let text = format!("module Q{end}let limit = 2{end}{end}let r = not (limit = 2){end}");
        let (_tmp, mut state, uris) =
            project_state(&plain_project(&["Lib.fs"]), &[("Lib.fs", &text)]);
        let answer = references::handle(&mut state, params(&uris[0], 1, 4, false));
        let path = uris[0].to_file_path().unwrap();
        assert_eq!(
            answer,
            Err(references::UsesUnknown::NameWrittenElsewhere { file: path, line }),
            "line ends {end:?}"
        );
    }
    // The review's example: a carriage return alone, after a `\r\n`.
    let text = "module Q\nlet limit = 2\r\n\rlet r = not (limit = 2)\n";
    let (_tmp, mut state, uris) = project_state(&plain_project(&["Lib.fs"]), &[("Lib.fs", text)]);
    let answer = references::handle(&mut state, params(&uris[0], 1, 4, false));
    let path = uris[0].to_file_path().unwrap();
    assert_eq!(
        answer,
        Err(references::UsesUnknown::NameWrittenElsewhere {
            file: path,
            line: 4
        })
    );
}

/// Inside a token that spans many lines (the `ERROR` token parser recovery
/// drains the rest of a file into, after 300 nested parentheses on line 3),
/// the undecided use is named by the line the spelling is on, 54, not the
/// line the token starts on.
#[test]
fn an_undecided_use_in_recovered_text_is_named_by_its_own_line() {
    let filler: String = (0..50).map(|i| format!("let f{i} = {i}\n")).collect();
    let later = format!(
        "module B\nopen A\nlet r = {}1{}\n{filler}let a = limit\n",
        "(".repeat(300),
        ")".repeat(300)
    );
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["A.fs", "B.fs"]),
        &[("A.fs", "module A\nlet limit = 2\n"), ("B.fs", &later)],
    );
    let answer = references::handle(&mut state, params(&uris[0], 1, 4, false));
    assert_eq!(
        answer,
        Err(references::UsesUnknown::NameWrittenElsewhere {
            file: uris[1].to_file_path().unwrap(),
            line: 54
        })
    );
}

/// The control: alone in the same project, `limit` has no use, and every
/// name spelled like it was answered, so the empty list is given.
#[test]
fn an_unused_value_in_a_served_project_answers_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[("Lib.fs", "let limit = 2\n")],
    );
    assert_eq!(
        references::handle(&mut state, params(&uris[0], 0, 4, false)),
        Ok(Vec::new())
    );
}

/// A file analysed alone never gives an empty list: in a project that does
/// not evaluate (a missing import), a later file could use `limit`.
#[test]
fn a_file_analysed_alone_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        "<Project><Import Project=\"missing.props\" /><ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup></Project>",
        &[("Lib.fs", "let limit = 2\n")],
    );
    assert_eq!(
        references::handle(&mut state, params(&uris[0], 0, 4, false)),
        Err(references::UsesUnknown::OneFileSearched)
    );
}

/// Nor does a project's signature file, which is analysed alone.
#[test]
fn a_signature_file_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Sig.fsi", "Sig.fs"]),
        &[
            ("Sig.fsi", "module Sig\ntype Inner = int\n"),
            ("Sig.fs", "module Sig\ntype Inner = int\n"),
        ],
    );
    assert_eq!(
        references::handle(&mut state, params(&uris[0], 1, 5, false)),
        Err(references::UsesUnknown::OneFileSearched)
    );
}

/// A name no cursor is served at its use (`π` between two `+`) keeps the
/// binder's empty list from being given.
#[test]
fn a_use_no_cursor_is_served_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[("Lib.fs", "let π = 10\nlet c = 1+π+1\n")],
    );
    let answer = references::handle(&mut state, params(&uris[0], 0, 4, false));
    assert!(
        matches!(
            &answer,
            Err(references::UsesUnknown::NameWrittenElsewhere { line: 2, .. })
        ),
        "{answer:?}"
    );
}

/// A numeric literal with a suffix calls its module's `FromOne` (`1N` is
/// `NumericLiteralN.FromOne ()`) without writing the name, and FCS reports
/// no use there, so those members are not searched by name.
#[test]
fn a_numeric_literals_member_is_not_searched_by_name() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[(
            "Lib.fs",
            "module Lib\nmodule NumericLiteralN =\n    let FromZero () = 0\n    \
             let FromOne () = 1\n    let FromInt32 (n: int) = n\nlet x = 1N\n",
        )],
    );
    let answer = references::handle(&mut state, params(&uris[0], 3, 8, false));
    assert_eq!(answer, Err(references::UsesUnknown::UnsearchableName));
}

/// A declaration written in backticks may hold what no plain name can, so it
/// is not searched by name.
#[test]
fn a_backticked_declaration_is_not_searched_by_name() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[("Lib.fs", "module Lib\nlet ``limit`` = 1\n")],
    );
    let answer = references::handle(&mut state, params(&uris[0], 1, 6, false));
    assert_eq!(answer, Err(references::UsesUnknown::UnsearchableName));
}

/// A type whose name ends in `Attribute` is used without that ending too, so
/// a type is not searched by its name: `FooAttribute`'s empty list is not
/// given.
#[test]
fn an_attribute_type_is_not_searched_by_name() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[(
            "Lib.fs",
            "type FooAttribute() = class end\nlet y = Foo.Bar\n",
        )],
    );
    let answer = references::handle(&mut state, params(&uris[0], 0, 5, false));
    assert_eq!(answer, Err(references::UsesUnknown::UnsearchableName));
}

/// A use is compared without its backticks: an unrecorded ``` ``limit`` ```
/// keeps `limit`'s empty list from being given.
#[test]
fn a_backticked_use_is_looked_for() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[("Lib.fs", "let limit = 2\nlet r = not (``limit`` = 2)\n")],
    );
    let answer = references::handle(&mut state, params(&uris[0], 0, 4, false));
    assert!(
        matches!(
            &answer,
            Err(references::UsesUnknown::NameWrittenElsewhere { line: 2, .. })
        ),
        "{answer:?}"
    );
}

/// An operator is used by other spellings than its declaration's, so its
/// empty list is never given.
#[test]
fn an_operator_is_not_searched_by_spelling() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[("Lib.fs", "let (~-.) (x: float) = x\nlet r = 1\n")],
    );
    let answer = references::handle(&mut state, params(&uris[0], 0, 6, false));
    assert_eq!(answer, Err(references::UsesUnknown::UnsearchableName));
}

/// A method's parameter is used by a named argument in another file, where
/// no record names it: FCS reports `used = 2` in B.fs as a use of the
/// parameter, so the parameter's empty list is not given.
#[test]
fn a_parameter_set_by_name_in_another_file_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["A.fs", "B.fs"]),
        &[
            (
                "A.fs",
                "module A\ntype C =\n    static member M(used: int) = 1\n",
            ),
            ("B.fs", "module B\nlet r = A.C.M(used = 2)\n"),
        ],
    );
    let answer = references::handle(&mut state, params(&uris[0], 2, 20, false));
    assert_eq!(
        answer,
        Err(references::UsesUnknown::NameWrittenElsewhere {
            file: uris[1].to_file_path().unwrap(),
            line: 2
        })
    );
}

/// So is a primary constructor's parameter set by name from another file.
#[test]
fn a_constructor_parameter_set_by_name_in_another_file_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["A.fs", "B.fs"]),
        &[
            (
                "A.fs",
                "module A\ntype C(timeout: int) =\n    member _.X = 1\n",
            ),
            ("B.fs", "module B\nlet c = A.C(timeout = 3)\n"),
        ],
    );
    let answer = references::handle(&mut state, params(&uris[0], 1, 7, false));
    assert_eq!(
        answer,
        Err(references::UsesUnknown::NameWrittenElsewhere {
            file: uris[1].to_file_path().unwrap(),
            line: 2
        })
    );
}

/// A headerless script's types and cases are named from a later file through
/// its implicit module (`Helpers.Colour`, `Helpers.Red`); a type and a case
/// are not searched by name, so their empty lists are not given.
#[test]
fn a_headerless_scripts_type_used_from_a_later_file_refuses_the_empty_list() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Helpers.fsx", "Main.fs"]),
        &[
            ("Helpers.fsx", "type Colour = Red | Green\n"),
            (
                "Main.fs",
                "module Main\nlet c : Helpers.Colour = Helpers.Red\n",
            ),
        ],
    );
    for (character, what) in [(6, "Colour"), (15, "Red")] {
        let answer = references::handle(&mut state, params(&uris[0], 0, character, false));
        assert_eq!(
            answer,
            Err(references::UsesUnknown::UnsearchableName),
            "{what}"
        );
    }
}

/// `(?)` is used as `?`, a token of another kind, so it is not searched by
/// spelling: the empty list is not given.
#[test]
fn the_dynamic_operator_is_not_searched_by_spelling() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[(
            "Lib.fs",
            "module Ops\nlet (?) (m: Map<string, int>) (key: string) = m.[key]\nlet v = (Map.ofList [ \"a\", 1 ])?a\n",
        )],
    );
    let answer = references::handle(&mut state, params(&uris[0], 1, 5, false));
    assert_eq!(answer, Err(references::UsesUnknown::UnsearchableName));
}

/// An active pattern's case at its definition and at its uses are separate
/// symbols, so a case's empty list is not given even where every token
/// spelled like it is answered (the body here never spells `Big`).
#[test]
fn an_active_pattern_case_is_not_searched_by_spelling() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[(
            "Lib.fs",
            "module Lib\nlet (|Big|_|) n = if n > 10 then Some () else None\n",
        )],
    );
    let answer = references::handle(&mut state, params(&uris[0], 1, 7, false));
    assert_eq!(answer, Err(references::UsesUnknown::UnsearchableName));
}

/// In a dot-lambda's method call (`_.Substring(startIndex = …)`) the left of
/// the `=` may be the method's parameter, as FCS reads it: it is no use of the
/// module value `startIndex`, so the binder's list is not given as one.
#[test]
fn a_dot_lambda_methods_named_argument_is_not_a_use() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[(
            "Lib.fs",
            "module M\nlet startIndex = 1\nlet f (xs: string list) = xs |> List.map _.Substring(startIndex = startIndex)\n",
        )],
    );
    let answer = references::handle(&mut state, params(&uris[0], 1, 6, false));
    // The value side, after the `=`, is the one use.
    let starts: Vec<Position> = answer
        .expect("the value side is listed")
        .iter()
        .map(|l| l.range.start)
        .collect();
    assert_eq!(
        starts,
        vec![Position {
            line: 2,
            character: 66
        }]
    );
}

/// `Circle(radius = 2.0)` over a case with no field `radius`, and a field
/// type neither `bool` nor a type variable: FCS rejects it and records no use
/// of the module value `radius`, so it is not listed as one.
#[test]
fn a_mistyped_case_field_label_is_not_a_use() {
    let (_tmp, mut state, uris) = project_state(
        &plain_project(&["Lib.fs"]),
        &[(
            "Lib.fs",
            "module M\ntype Shape = Circle of r: float\nlet radius = 1.0\nlet c = Circle(radius = 2.0)\n",
        )],
    );
    let answer = references::handle(&mut state, params(&uris[0], 2, 6, false));
    assert_eq!(
        answer,
        Err(references::UsesUnknown::NameWrittenElsewhere {
            file: uris[0].to_file_path().unwrap(),
            line: 4
        })
    );
}
