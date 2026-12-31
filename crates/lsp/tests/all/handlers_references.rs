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

/// What the handler answers at `line`, `character` of `file`, in a project of
/// `files` that compiles them in order.
fn answer_in(
    files: &[(&str, &str)],
    file: usize,
    line: u32,
    character: u32,
    include_declaration: bool,
) -> Result<Vec<Location>, references::UsesUnknown> {
    let tmp = TempDir::new().unwrap();
    let items: String = files
        .iter()
        .map(|(name, _)| format!("<Compile Include=\"{name}\" />"))
        .collect();
    write(
        &tmp.path().join("P.fsproj"),
        &format!("<Project><ItemGroup>{items}</ItemGroup></Project>"),
    );
    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    let mut uris = Vec::new();
    for (name, text) in files {
        let path = tmp.path().join(name);
        write(&path, text);
        let uri = Uri::from_file_path(&path).unwrap();
        state.docs.insert(uri.clone(), (*text).to_string());
        uris.push(uri);
    }
    references::handle(
        &mut state,
        params(&uris[file], line, character, include_declaration),
    )
}

/// A later file names a value that a signature file declares through the
/// signature, and the search doesn't follow those uses, so the list from the
/// implementation's declaration left them out: here it was empty, though
/// `U.fs` uses `height`. Asked at the declaration in `Q.fs` or at the use,
/// there is no list, and the refusal names the signature; asked in `Q.fsi`
/// there is none either. With no signature the list holds the use, and a
/// local of the file with a signature keeps its list.
#[test]
fn a_value_a_signature_declares_gives_no_list() {
    let sig = "module Q\nval height : int -> int\n";
    let imp = "module Q\nlet height (x: int) =\n    let y = x + 1\n    y\n";
    let user = "module U\nlet h = Q.height 3\n";
    let files = [("Q.fsi", sig), ("Q.fs", imp), ("U.fs", user)];
    // The analyzer doesn't track a signature's names, so it refuses there
    // for that.
    let in_signature = answer_in(&files, 0, 1, 5, false);
    assert!(in_signature.is_err(), "{in_signature:?}");
    for (file, line, character) in [(1, 1, 5), (2, 1, 11)] {
        match answer_in(&files, file, line, character, false) {
            Err(references::UsesUnknown::ThroughSignature { signature }) => {
                assert!(signature.ends_with("Q.fsi"), "{signature:?}");
            }
            other => panic!("at file {file}: {other:?}"),
        }
    }
    let local = answer_in(&files, 1, 2, 8, true).expect("a local's list");
    assert_eq!(local.len(), 2, "{local:?}");
    let alone = answer_in(&[("Q.fs", imp), ("U.fs", user)], 0, 1, 5, false).expect("a list");
    let starts: Vec<(bool, u32, u32)> = alone
        .iter()
        .map(|l| {
            (
                l.uri.as_str().ends_with("U.fs"),
                l.range.start.line,
                l.range.start.character,
            )
        })
        .collect();
    assert_eq!(starts, vec![(true, 1, 8)]);
}

/// F# counts a call of a type's constructor (`T 3`) as a use of the type
/// (#2483), and the analyzer doesn't resolve one, so a type whose name is
/// written there gets no list: a struct and a class with only an explicit
/// `new`, one with two, one with a primary constructor, a generic one, and a
/// call from a later file. The refusal names the place. One in a file with
/// a signature gets no list either, as it may be named through the
/// signature.
#[test]
fn a_type_whose_constructor_is_called_gives_no_list() {
    let refused = |files: &[(&str, &str)], at_file: &str, line: usize| {
        // Asked at the declaration in the implementation file.
        let file = files
            .iter()
            .position(|(name, _)| *name == "Lib.fs")
            .unwrap();
        let decl_line = files[file]
            .1
            .lines()
            .position(|l| l.contains("type T"))
            .unwrap() as u32;
        let character = files[file]
            .1
            .lines()
            .nth(decl_line as usize)
            .unwrap()
            .find('T')
            .unwrap() as u32;
        for include_declaration in [false, true] {
            let answer = answer_in(files, file, decl_line, character, include_declaration);
            match answer {
                Err(references::UsesUnknown::UnresolvedSpelling { document, line: l }) => {
                    assert!(
                        document.ends_with(at_file) && l == line,
                        "{files:?}: {document}:{l}"
                    );
                }
                other => panic!("{files:?}: {other:?}"),
            }
        }
    };
    refused(
        &[(
            "Lib.fs",
            "module Q\n[<Struct>]\ntype T =\n    val Next : int\n    new (next) = { Next = next }\nlet e = T 3\n",
        )],
        "Lib.fs",
        6,
    );
    refused(
        &[(
            "Lib.fs",
            "module Q\ntype T =\n    val Next : int\n    new (next) = { Next = next }\n    new () = { Next = 0 }\nlet e = T ()\n",
        )],
        "Lib.fs",
        6,
    );
    refused(
        &[(
            "Lib.fs",
            "module Q\ntype T(n: int) =\n    member _.N = n\nlet e = T 3\n",
        )],
        "Lib.fs",
        4,
    );
    refused(
        &[(
            "Lib.fs",
            "module Q\ntype T<'a>(x: 'a) =\n    member _.X = x\nlet e = T<int> 3\n",
        )],
        "Lib.fs",
        4,
    );
    refused(
        &[
            ("Lib.fs", "module Q\ntype T(n: int) =\n    member _.N = n\n"),
            ("Use.fs", "module U\nlet e = Q.T 3\n"),
        ],
        "Use.fs",
        2,
    );
    // In a file with a signature the type may be named through it too, and
    // that refusal comes first.
    let with_signature = [
        (
            "Lib.fsi",
            "module Q\n[<Struct>]\ntype T =\n    val Next : int\n    new : int -> T\n",
        ),
        (
            "Lib.fs",
            "module Q\n[<Struct>]\ntype T =\n    val Next : int\n    new (next) = { Next = next }\nlet e = T 3\n",
        ),
    ];
    for include_declaration in [false, true] {
        match answer_in(&with_signature, 1, 2, 5, include_declaration) {
            Err(references::UsesUnknown::ThroughSignature { signature }) => {
                assert!(signature.ends_with("Lib.fsi"), "{signature:?}");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// A type whose name the analyzer resolves everywhere still gets its list:
/// used in an annotation and through `new`, beside a parameter of the same
/// name, which is a declaration, not an unresolved name. (Spelled in lower
/// case: an upper-case name in a pattern may be a constructor, and the
/// resolver leaves its uses deferred.)
#[test]
fn a_type_resolved_everywhere_keeps_its_list() {
    let text = "module Q\ntype t(n: int) =\n    member _.N = n\nlet e : t = new t(3)\nlet f (t: int) = t + 1\n";
    let answer = answer_in(&[("Lib.fs", text)], 0, 1, 5, false).expect("a list");
    let starts: Vec<(u32, u32)> = answer
        .iter()
        .map(|l| (l.range.start.line, l.range.start.character))
        .collect();
    assert_eq!(starts, vec![(3, 8), (3, 16)]);
}

/// A buffer with no file, analysed alone, is named in the refusal by its
/// URI, with the line.
#[test]
fn a_buffer_with_no_file_is_named_by_its_uri() {
    let text = "module Q\ntype T(n: int) =\n    member _.N = n\nlet e = T 3\n";
    let uri: Uri = "untitled:Untitled-1".parse().unwrap();
    let mut state = crate::common::state();
    state.docs.insert(uri.clone(), text.to_string());
    assert_eq!(
        references::handle(&mut state, params(&uri, 1, 5, false)),
        Err(references::UsesUnknown::UnresolvedSpelling {
            document: "untitled:Untitled-1".to_string(),
            line: 4
        })
    );
}

/// The `^` of an index from the end (`xs.[^T(1).N]`) is no type parameter's,
/// so the constructor call after it stops the list.
#[test]
fn a_constructor_call_in_an_index_from_the_end_gives_no_list() {
    let text = "module Q\ntype T(n: int) =\n    member _.N = n\nlet e : T = new T(3)\nlet f (xs: int[]) = xs.[^T(1).N]\n";
    match answer_in(&[("Lib.fs", text)], 0, 1, 5, false) {
        Err(references::UsesUnknown::UnresolvedSpelling { document, line }) => {
            assert!(document.ends_with("Lib.fs"), "{document}");
            assert_eq!(line, 5);
        }
        other => panic!("{other:?}"),
    }
}

/// Every identifier with the type's name counts, whatever it names: a type
/// parameter, a member, a module or a value's member where the analyzer
/// records nothing refuses the list, though none of them is a use of the
/// type. That is accepted (#2483): telling them apart by position is a list
/// of rules whose gaps hide uses. Each refusal names the place.
#[test]
fn a_name_like_the_types_that_is_left_unresolved_refuses_the_list() {
    let lib = "namespace Q\ntype T(n: int) =\n    member _.N = n\nmodule Uses =\n    let e : T = new T(3)\n";
    // What a case shows, its files, and the file and line the refusal names.
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, usize);
    let cases: &[Case] = &[
        (
            "a type parameter",
            &[
                ("Lib.fs", lib),
                ("Use.fs", "module Q.Use\nlet h<'T> (x: 'T) : 'T = x\n"),
            ],
            "Use.fs",
            2,
        ),
        (
            "a statically resolved type parameter",
            &[
                ("Lib.fs", lib),
                (
                    "Use.fs",
                    "module Q.Use\nlet inline z< ^T when ^T: (static member Zero: ^T)> () = (^T: (static member Zero: ^T) ())\n",
                ),
            ],
            "Use.fs",
            2,
        ),
        (
            "a member's name",
            &[
                ("Lib.fs", lib),
                ("Use.fs", "module Q.Use\ntype U() =\n    member _.T = 1\n"),
            ],
            "Use.fs",
            3,
        ),
        (
            "a module's header",
            &[
                ("Lib.fs", lib),
                (
                    "Use.fs",
                    "namespace Q\n[<RequireQualifiedAccess>]\nmodule T =\n    let invariant (x: int) = x\n",
                ),
            ],
            "Use.fs",
            3,
        ),
    ];
    for (what, files, at_file, line) in cases {
        match answer_in(files, 0, 1, 5, false) {
            Err(references::UsesUnknown::UnresolvedSpelling { document, line: l }) => {
                assert!(
                    document.ends_with(at_file) && l == *line,
                    "{what}: {document}:{l}"
                );
            }
            other => panic!("{what}: {other:?}"),
        }
    }
}

/// F# counts a call through an abbreviation (`type Alias = T`, then
/// `Alias 1`) as a use of the type's constructor, and an abbreviation's uses
/// aren't followed, so a type written on the right side of an abbreviation
/// gets no list, whether or not the abbreviation is used and whether or not
/// it's another name for the type (`type Pair = T * T` isn't); the refusal
/// names the type, the abbreviation and its place. A measure abbreviation
/// counts the same.
#[test]
fn a_type_an_abbreviation_names_gives_no_list() {
    for (what, text, abbreviation, line) in [
        (
            "an unused abbreviation",
            "module Q\ntype T(n: int) =\n    member _.N = n\nlet e : T = new T(3)\ntype Alias = T\n",
            "Alias",
            5,
        ),
        (
            "an abbreviation that isn't another name",
            "module Q\ntype T(n: int) =\n    member _.N = n\nlet e : T = new T(3)\ntype Pair = T * T\n",
            "Pair",
            5,
        ),
        (
            "a measure abbreviation",
            "module Q\n[<Measure>]\ntype T\ntype Length = int<T>\nlet l : int<T> = 1<T>\n",
            "Length",
            4,
        ),
    ] {
        let decl = text.lines().position(|l| l.starts_with("type T")).unwrap() as u32;
        match answer_in(&[("Lib.fs", text)], 0, decl, 5, false) {
            Err(references::UsesUnknown::Abbreviated {
                type_name,
                abbreviation: a,
                document,
                line: l,
            }) => {
                assert!(
                    type_name == "T"
                        && a == abbreviation
                        && document.ends_with("Lib.fs")
                        && l == line,
                    "{what}: {type_name} {a} {document}:{l}"
                );
            }
            other => panic!("{what}: {other:?}"),
        }
    }
}

/// Where the parser gives up on the rest of a file (here, 1,100 additions
/// in a row reach its depth limit), that rest is one `ERROR` token, whose
/// names the resolver never saw: one holding the type's name as a word is
/// a place left unresolved, and the refusal names its line.
#[test]
fn a_types_name_in_text_the_parser_gave_up_on_gives_no_list() {
    let lib = "module Q\ntype T(n: int) =\n    member _.N = n\nlet e : T = new T(3)\n";
    let sum = vec!["1"; 1100].join(" + ");
    let broken = format!("module U\nlet x = {sum}\nlet y = Q.T 3\n");
    // On the stack the server's dispatch loop runs on, as such a file needs.
    let answer = std::thread::Builder::new()
        .stack_size(borzoi::server::SERVER_STACK_BYTES)
        .spawn(move || answer_in(&[("Lib.fs", lib), ("Use.fs", &broken)], 0, 1, 5, false))
        .expect("spawn")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    match answer {
        Err(references::UsesUnknown::UnresolvedSpelling { document, line }) => {
            assert!(
                document.ends_with("Use.fs") && line == 3,
                "{document}:{line}"
            );
        }
        other => panic!("{other:?}"),
    }
}
