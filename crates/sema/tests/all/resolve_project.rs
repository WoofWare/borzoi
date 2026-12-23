//! FCS-free tests for the cross-file Compile-order fold (`resolve_project`).
//!
//! These exercise the fold mechanics and the soundness rules directly, without
//! the cost of an FCS round-trip: a qualified cross-file reference resolves to
//! the right earlier-file item; a *bare* cross-file reference does **not**
//! (illegal in F# without an `open`); a *forward* reference to a later file does
//! **not**; and a single file routed through the fold resolves identically to a
//! direct `resolve_file`. `resolve_project_diff.rs` separately checks these
//! against FCS.

use borzoi_assembly::{EntityKind, Member, ModuleValue};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    AssemblyEnv, EntityHandle, ProjectItems, Resolution, SemanticClass, SyntaxRecovery,
    resolve_file, resolve_project,
};

fn impl_file(src: &str) -> ImplFile {
    let p = parse(src);
    assert!(
        p.errors.is_empty(),
        "parse errors in {src:?}: {:?}",
        p.errors
    );
    ImplFile::cast(p.root).expect("impl file")
}

fn span(start: usize, len: usize) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + len).unwrap().into(),
    )
}

/// The (start, len) of `needle`'s only occurrence in `hay`.
fn at(hay: &str, needle: &str) -> (usize, usize) {
    let s = hay
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in {hay:?}"));
    (s, needle.len())
}

#[test]
fn qualified_cross_file_value_resolves_to_the_earlier_file_binder() {
    let src1 = "module Shared\nlet foo = 1\n";
    let src2 = "module Other\nlet bar = Shared.foo\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());

    // `Shared.foo` (the whole dotted path) resolves to an Item.
    let (s, len) = at(src2, "Shared.foo");
    let res = proj
        .file(1)
        .resolution_at(span(s, len))
        .expect("a resolution at `Shared.foo`");
    assert!(
        matches!(res, Resolution::Item(_)),
        "qualified cross-file value is an Item, got {res:?}"
    );

    // …pointing at `foo`'s binder in file1.
    let (file_idx, def) = proj.item_def(res).expect("the item's def");
    assert_eq!(file_idx, 0, "declared in file1");
    let (fs, flen) = at(src1, "foo");
    assert_eq!(def.range, span(fs, flen), "points at file1's `foo` binder");
}

#[test]
fn qualified_cross_file_function_application_resolves() {
    let src1 = "module M\nlet add a b = a\n";
    let src2 = "module N\nlet z = M.add 1 2\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());

    let (s, len) = at(src2, "M.add");
    let res = proj
        .file(1)
        .resolution_at(span(s, len))
        .expect("a resolution at `M.add`");
    let (file_idx, def) = proj.item_def(res).expect("the item's def");
    assert_eq!(file_idx, 0);
    let (fs, flen) = at(src1, "add");
    assert_eq!(def.range, span(fs, flen), "points at file1's `add` binder");
}

#[test]
fn project_token_classifier_classifies_cross_file_references() {
    // A value and a function defined in file1, used qualified in file2. The
    // classification is compositional: cross-file *resolution* is checked against
    // FCS in `resolve_project_diff`, and `semantic_class` in `classify_diff`;
    // this pins that the project-level classifier wires the two together (and
    // that the single-file one correctly declines a binder it can't see).
    let src1 = "module Shared\nlet foo = 1\nlet add a b = a\n";
    let src2 = "module Other\nlet bar = Shared.foo\nlet baz = Shared.add 1 2\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());

    // No referenced assemblies here, so a default env suffices — cross-file
    // items still classify (via `item_def`); Entity/Member can't occur. The
    // classifier borrows the env, so it must outlive the closure.
    let env = AssemblyEnv::default();
    let project_classify = proj.token_classifier(1, &env);
    let file_classify = proj.file(1).token_classifier();

    for (needle, tail, class) in [
        ("Shared.foo", "foo", SemanticClass::Value),
        ("Shared.add", "add", SemanticClass::Function),
    ] {
        let (base, _) = at(src2, needle);
        let tail_off = base + needle.len() - tail.len();
        let tail_range = span(tail_off, tail.len());
        // The project fold follows the cross-file `Item` to its file1 binder …
        assert_eq!(
            project_classify(tail_range),
            Some(class),
            "cross-file tail {tail:?} classified via the project"
        );
        // … while the single-file classifier declines it (binder lives in file1).
        assert_eq!(
            file_classify(tail_range),
            None,
            "single-file classifier must decline cross-file {tail:?}"
        );
    }
}

#[test]
fn token_classifiers_are_detached_from_their_source() {
    // Both classifiers own their end-offset index and borrow nothing, so a caller
    // may retain one after the resolved file/project it was built from is dropped.
    // The `+ use<>` on the public returns is what makes this a compile error to
    // regress (Rust 2024 would otherwise capture `&self` in the opaque type); the
    // `require_static` boundary pins that bound, and the post-drop calls confirm
    // the closure genuinely owns its data. See `end_index_classifier`.
    fn require_static<F: Fn(TextRange) -> Option<SemanticClass> + 'static>(f: F) -> F {
        f
    }

    let src1 = "module Shared\nlet foo = 1\n";
    let src2 = "module Other\nlet bar = Shared.foo\n";
    let (base, _) = at(src2, "Shared.foo");
    let tail_range = span(base + "Shared.".len(), "foo".len());

    let (project_classify, file_classify) = {
        let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());
        let env = AssemblyEnv::default();
        let project_classify = require_static(proj.token_classifier(1, &env));
        let file_classify = require_static(proj.file(1).token_classifier());
        (project_classify, file_classify)
        // `proj` and `env` are dropped here; the classifiers must outlive them.
    };

    assert_eq!(project_classify(tail_range), Some(SemanticClass::Value));
    assert_eq!(file_classify(tail_range), None);
}

#[test]
fn bare_cross_file_reference_does_not_resolve() {
    // `foo` bare in file2 — F# requires a qualifier or `open`, so this must
    // NOT silently resolve to file1's `foo` (correctness over availability).
    let src1 = "module Shared\nlet foo = 1\n";
    let src2 = "module Other\nlet bar = foo\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());

    let (s, len) = at(src2, "= foo");
    // skip "= " to land on `foo`.
    let res = proj
        .file(1)
        .resolution_at(span(s + 2, len - 2))
        .expect("a resolution at bare `foo`");
    assert!(
        matches!(res, Resolution::Deferred(_)),
        "bare cross-file reference must be Deferred, got {res:?}"
    );
}

#[test]
fn forward_cross_file_reference_does_not_resolve() {
    // file1 (earlier) qualified-references file2's (later) binding — illegal in
    // F#; the fold must not resolve it (file2 is not yet in `preceding`).
    let src1 = "module A\nlet x = B.y\n";
    let src2 = "module B\nlet y = 1\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());

    let (s, len) = at(src1, "B.y");
    // No cross-file Item is recorded at the whole path for a forward reference.
    let res = proj.file(0).resolution_at(span(s, len));
    assert!(
        !matches!(res, Some(Resolution::Item(_))),
        "forward reference must not resolve to an Item, got {res:?}"
    );
    // And nothing in file1 resolves into a later file.
    for r in proj.file(0).resolutions().values() {
        if let Some((idx, _)) = proj.item_def(*r) {
            assert_eq!(idx, 0, "file1 resolved into a later file (idx {idx})");
        }
    }
}

#[test]
fn single_file_through_the_fold_matches_resolve_file() {
    let src = "let foo = 1\nlet bar = foo\n";
    let f = impl_file(src);
    let via_project = resolve_project(std::slice::from_ref(&f), &AssemblyEnv::default());
    // `resolve_project` takes bare trees, so its slot is `Unretained`; the
    // direct call is given the same reading, else the two sides would differ on
    // recovery alone.
    let direct = resolve_file(
        &f,
        &ProjectItems::default(),
        &AssemblyEnv::default(),
        &SyntaxRecovery::Unretained,
    );
    assert_eq!(
        via_project.file(0).resolutions(),
        direct.resolutions(),
        "a single file resolves identically through the fold and directly"
    );
}

#[test]
fn local_head_wins_over_cross_file_qualified_path() {
    // `data` is the parameter of `f`, so `data.x` is member access on a local
    // — it must NOT resolve to file1's `data.x`, even though an earlier file
    // exports that qualified name. (Member access needs inference; defer it.)
    let src1 = "module data\nlet x = 1\n";
    let src2 = "module app\nlet f data = data.x\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());
    let rf2 = proj.file(1);

    let (ws, _) = at(src2, "data.x");
    // The head `data` resolves to the local parameter…
    let head = rf2
        .resolution_at(span(ws, "data".len()))
        .expect("head resolution");
    assert!(
        matches!(head, Resolution::Local(_)),
        "head `data` must resolve to the local parameter, got {head:?}"
    );
    // …and the whole path is not mis-resolved to a cross-file item.
    assert!(
        !matches!(
            rf2.resolution_at(span(ws, "data.x".len())),
            Some(Resolution::Item(_))
        ),
        "member access on a local must not resolve to a cross-file item"
    );
}

#[test]
fn quoted_dotted_binder_does_not_collide_with_a_real_path() {
    // file1 exports `` `B.x` `` (one identifier containing a dot) from module A.
    // A later genuine three-segment path `A.B.x` is a *different* name in F#
    // (the binder is reachable only as ``A.`B.x` ``), so it must not match.
    let src1 = "module A\nlet ``B.x`` = 1\n";
    let src2 = "module C\nlet y = A.B.x\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());
    let rf2 = proj.file(1);

    let (ws, wlen) = at(src2, "A.B.x");
    assert!(
        !matches!(rf2.resolution_at(span(ws, wlen)), Some(Resolution::Item(_))),
        "`A.B.x` must not match the quoted single-identifier export `A.``B.x```"
    );
}

#[test]
fn quoted_dotted_segment_resolves_through_the_correct_path() {
    // The legitimate cross-file reference to `` `B.x` `` is `` A.`B.x` `` — a
    // two-segment path whose second segment is the quoted identifier. It must
    // resolve to file1's binder.
    let src1 = "module A\nlet ``B.x`` = 1\n";
    let src2 = "module C\nlet y = A.``B.x``\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());
    let rf2 = proj.file(1);

    let (ws, wlen) = at(src2, "A.``B.x``");
    let res = rf2
        .resolution_at(span(ws, wlen))
        .expect("resolution at the qualified quoted path");
    let (file_idx, _) = proj.item_def(res).expect("the item's def");
    assert_eq!(file_idx, 0, "resolves into file1's quoted binder");
}

#[test]
fn item_ids_are_unique_across_files() {
    // file1 and file2 each export one value; their item handles must not collide
    // (project-global numbering), so item_def routes each to its own file.
    let src1 = "module A\nlet a = 1\n";
    let src2 = "module B\nlet b = 2\nlet c = B.b\n";
    let proj = resolve_project(&[impl_file(src1), impl_file(src2)], &AssemblyEnv::default());
    // file2's `B.b` resolves to file2's own `b` (same-file qualified ref via the
    // fold is not modelled — it lives in *this* file, not `preceding` — so it
    // stays Deferred; assert we at least never mis-route to file1).
    let (s, len) = at(src2, "B.b");
    if let Some(res @ Resolution::Item(_)) = proj.file(1).resolution_at(span(s, len)) {
        let (idx, _) = proj.item_def(res).expect("def");
        assert_eq!(
            idx, 1,
            "must not mis-route a same-file qualified ref to file1"
        );
    }
}

/// An env whose only type is `<namespace>.<name><'a, 'b>`, an arity-2 class
/// from the sema fixture retargeted there. `namespace` is one FSharp.Core's
/// implicit opens name, so every file reads the type bare.
fn fsharp_core_class_env(namespace: &[&str], name: &str) -> AssemblyEnv {
    let mut class = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.kind == EntityKind::Class && e.generic_parameters.len() == 2)
        .expect("an arity-2 class in the fixture");
    class.namespace = namespace.iter().map(|s| (*s).to_string()).collect();
    class.name = name.to_string();
    class.members = vec![];
    class.nested_types = vec![];
    AssemblyEnv::from_entities(vec![class])
}

/// The entity `fsharp_core_class_env(namespace, name)` holds.
fn the_class(env: &AssemblyEnv, namespace: &[&str], name: &str) -> EntityHandle {
    let namespace: Vec<String> = namespace.iter().map(|s| (*s).to_string()).collect();
    env.lookup_type(&namespace, name, 2)
        .expect("the env's class")
}

/// A project module is not a type, so a bare type name whose reading is
/// exactly that module reads on: `open N` reads `Map` as `N.Map`, the
/// earlier file's module, and FCS binds FSharp.Core's `Map` (the shape
/// `project_corpus.txt` pins at WoofWare.Incremental's Skeleton.fs:174).
#[test]
fn a_project_module_does_not_occupy_a_bare_type_name() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src2 = "module Use\nopen N\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(
        &[
            impl_file("namespace N\nmodule internal Map =\n    let mine = 1\n"),
            impl_file(src2),
        ],
        &env,
    );
    let map = the_class(&env, COLLECTIONS, "Map");
    let (s, len) = at(src2, "Map");
    assert_eq!(
        proj.file(1).resolution_at(span(s, len)),
        Some(Resolution::Entity(map)),
        "decline site: {:?}",
        proj.file(1).decline_site(span(s, len)),
    );
}

/// A bare type name inside the namespace of an earlier file's same-named
/// module commits the assembly's type. WoofWare.PawPrint's Result.fs declares
/// `namespace N / module internal Result`, and its later files in `N` write
/// `Result<_, _>`, which FCS binds to FSharp.Core's.
#[test]
fn a_project_module_in_the_enclosing_namespace_does_not_occupy_a_bare_type_name() {
    const CORE: &[&str] = &["Microsoft", "FSharp", "Core"];
    let env = fsharp_core_class_env(CORE, "Result");
    let src2 = "namespace N\nmodule M =\n    let f (x : Result<int, string>) = x\n";
    let proj = resolve_project(
        &[
            impl_file("namespace N\nmodule internal Result =\n    let mine = 1\n"),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Result");
    assert_eq!(
        proj.file(1).resolution_at(span(s, len)),
        Some(Resolution::Entity(the_class(&env, CORE, "Result"))),
        "decline site: {:?}",
        proj.file(1).decline_site(span(s, len)),
    );
}

/// An earlier file declaring the namespace `N`, so that an `open N` in a
/// later file's `module N.X` header compiles.
const DECLARES_N: &str = "namespace N\nmodule Other =\n    let mine = 1\n";

/// A module's own name, used inside it through an `open` of its namespace,
/// is the module and not a type, so it reads on as well (FCS binds
/// FSharp.Core's `Map`; checked with `fcs-dump uses-project`).
#[test]
fn a_modules_own_name_does_not_occupy_a_bare_type_name_inside_it() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src = "module N.Map\nopen N\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(&[impl_file(DECLARES_N), impl_file(src)], &env);
    let (s, len) = at(src, "Map<");
    let range = span(s, len - 1);
    assert_eq!(
        proj.file(1).resolution_at(range),
        Some(Resolution::Entity(the_class(&env, COLLECTIONS, "Map"))),
        "decline site: {:?}",
        proj.file(1).decline_site(range),
    );
}

/// The module reading stops the walk when some project file declares a type
/// of the name: FCS binds the module's companion type `N.Map` through
/// `open N`, a project type, so no assembly entity may be committed.
#[test]
fn a_project_module_beside_a_type_of_its_name_still_occupies_it() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src2 = "module Use\nopen N\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(
        &[
            impl_file(
                "namespace N\ntype Map<'a, 'b> = | Pair of 'a * 'b\nmodule Map =\n    let mine = 1\n",
            ),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Map");
    let got = proj.file(1).resolution_at(span(s, len));
    assert!(
        !matches!(got, Some(Resolution::Entity(_))),
        "an assembly entity: {got:?}"
    );
}

/// The same with an abbreviation in place of the companion type, which FCS
/// binds.
#[test]
fn a_project_module_beside_an_abbreviation_of_its_name_still_occupies_it() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src2 = "module Use\nopen N\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(
        &[
            impl_file(
                "namespace N\ntype Map<'a, 'b> = ('a * 'b) list\nmodule Map =\n    let mine = 1\n",
            ),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Map");
    let got = proj.file(1).resolution_at(span(s, len));
    assert!(
        !matches!(got, Some(Resolution::Entity(_))),
        "an assembly entity: {got:?}"
    );
}

/// A module abbreviation is not a real project module, and its shadow stays.
#[test]
fn a_project_module_abbreviation_still_occupies_a_bare_type_name() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src2 = "module Use\nopen N\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(
        &[
            impl_file("namespace N\nmodule Real =\n    let mine = 1\nmodule Map = Real\n"),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Map");
    assert!(
        matches!(
            proj.file(1).resolution_at(span(s, len)),
            Some(Resolution::Deferred(_))
        ),
        "decline site: {:?}",
        proj.file(1).decline_site(span(s, len)),
    );
}

/// A reading under an earlier file's top-level module declines: `open
/// N.Outer` reads `Map` as `N.Outer.Map`, a module nested in the top-level
/// `module N.Outer`.
#[test]
fn a_bare_type_reading_below_a_top_level_project_module_still_declines() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src2 = "module Use\nopen N.Outer\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(
        &[
            impl_file("module N.Outer\nmodule Map =\n    let mine = 1\n"),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Map<");
    let range = span(s, len - 1);
    assert!(
        matches!(
            proj.file(1).resolution_at(range),
            Some(Resolution::Deferred(_))
        ),
        "decline site: {:?}",
        proj.file(1).decline_site(range),
    );
}

/// A reading below a project module declines: `open N.Outer` would read
/// `Map` as `N.Outer.Map`, under the module `N.Outer`. Opening a project
/// module whose contents are not enumerated already declines every type
/// name ahead of the walk, which is the guard that speaks here.
#[test]
fn a_bare_type_reading_below_a_project_module_still_declines() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_class_env(COLLECTIONS, "Map");
    let src2 = "module Use\nopen N.Outer\nlet f (x : Map<int, int>) = x\n";
    let proj = resolve_project(
        &[
            impl_file("namespace N\nmodule Outer =\n    module Map =\n        let mine = 1\n"),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Map<");
    let range = span(s, len - 1);
    assert!(
        matches!(
            proj.file(1).resolution_at(range),
            Some(Resolution::Deferred(_))
        ),
        "decline site: {:?}",
        proj.file(1).decline_site(range),
    );
}

/// An env whose only entity is the module `<namespace>.<name>` holding one
/// value `value`: the sema fixture's `Demo.Calc` retargeted, with one of its
/// methods as the value. `namespace` is one FSharp.Core's implicit opens
/// name, so every file reads the module bare.
fn fsharp_core_module_env(namespace: &[&str], name: &str, value: &str) -> AssemblyEnv {
    let calc = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    let mut val = calc
        .members
        .iter()
        .find_map(|m| match m {
            Member::Method(mm) => Some(mm.clone()),
            _ => None,
        })
        .expect("a method in Demo.Calc");
    val.name = value.to_string();
    val.source_name = Some(value.to_string());
    val.module_value = Some(ModuleValue { is_mutable: false });
    let mut module = calc;
    module.namespace = namespace.iter().map(|s| (*s).to_string()).collect();
    module.name = name.to_string();
    module.kind = EntityKind::Module;
    module.members = vec![Member::Method(val)];
    module.nested_types = vec![];
    AssemblyEnv::from_entities(vec![module])
}

/// Whether `res` is the env's one module's value.
fn is_the_module_value(env: &AssemblyEnv, res: Option<Resolution>) -> bool {
    matches!(res, Some(Resolution::Member { parent, .. }) if env.entity(parent).kind == EntityKind::Module)
}

/// A project module that provably lacks the name does not stop an expression
/// path: `open Demo` reads `Map.empty` as `Demo.Map.empty`, where the earlier
/// file's `module Map` declares only `mine`, so the walk reads on and binds
/// FSharp.Core's `Map.empty`, as FCS does (project_corpus.txt pins the shape
/// at WoofWare.Incremental's Skeleton.fs:112).
#[test]
fn an_earlier_files_module_lacking_the_name_does_not_stop_an_expression_path() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_module_env(COLLECTIONS, "Map", "empty");
    let src2 = "module Use\nopen Demo\nlet v = Map.empty\n";
    let proj = resolve_project(
        &[
            impl_file("namespace Demo\nmodule internal Map =\n    let mine = 1\n"),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "Map.empty");
    let range = span(s, len);
    assert!(
        is_the_module_value(&env, proj.file(1).resolution_at(range)),
        "got {:?}, decline site {:?}",
        proj.file(1).resolution_at(range),
        proj.file(1).decline_site(range),
    );
}

/// `Map.<value>` in `src2`, after an earlier file `earlier`, with an env
/// whose `Microsoft.FSharp.Collections.Map` module holds `value`: whether it
/// binds that assembly value.
fn binds_the_assembly_value(earlier: &str, src2: &str, value: &str) -> bool {
    let env = fsharp_core_module_env(&["Microsoft", "FSharp", "Collections"], "Map", value);
    let proj = resolve_project(&[impl_file(earlier), impl_file(src2)], &env);
    let path = format!("Map.{value}");
    let (s, len) = at(src2, &path);
    is_the_module_value(&env, proj.file(1).resolution_at(span(s, len)))
}

/// Each condition of the proof that an earlier file's module lacks the
/// name, with a module that breaks it: the path keeps the module's shadow.
#[test]
fn an_earlier_files_module_that_may_hold_the_name_still_stops_an_expression_path() {
    let use_it = |value: &str| format!("module Use\nopen Demo\nlet v = Map.{value}\n");
    // A union case it declares, which the earlier files' value index does
    // not list.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    type T = | Empty\n",
        &use_it("Empty"),
        "Empty",
    ));
    // An `[<AutoOpen>]` module inside it.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    [<AutoOpen>]\n    module Inner =\n        let empty = 1\n",
        &use_it("empty"),
        "empty",
    ));
    // An active pattern, which the value index does not list either.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    let (|Empty|_|) (x : int) = None\n",
        &use_it("Empty"),
        "Empty",
    ));
    // An `extern`, which no index lists.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    [<System.Runtime.InteropServices.DllImport(\"x\")>]\n    extern int empty()\n",
        &use_it("empty"),
        "empty",
    ));
    // A type of the name.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    type empty () = class end\n",
        &use_it("empty"),
        "empty",
    ));
    // A value of the name.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    let empty = 1\n",
        &use_it("empty"),
        "empty",
    ));
    // A `rec` block at the use.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    let mine = 1\n",
        "module rec Use\nopen Demo\nlet v = Map.empty\n",
        "empty",
    ));
    // The control: the same module without any of these.
    assert!(binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    let mine = 1\n",
        &use_it("empty"),
        "empty",
    ));
}

/// A module's own name, read through an `open` of its namespace inside it,
/// is a self-qualifier: the reading goes on to the assembly half and the
/// lower contributors, and binds FSharp.Core's `List.rev` (checked with
/// `fcs-dump uses-project`).
#[test]
fn a_relative_self_qualifier_reads_on() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let env = fsharp_core_module_env(COLLECTIONS, "List", "rev");
    let src = "module N.List\nopen N\nlet v = List.rev\n";
    let proj = resolve_project(&[impl_file(DECLARES_N), impl_file(src)], &env);
    let (s, len) = at(src, "List.rev");
    let range = span(s, len);
    assert!(
        is_the_module_value(&env, proj.file(1).resolution_at(range)),
        "got {:?}, decline site {:?}",
        proj.file(1).resolution_at(range),
        proj.file(1).decline_site(range),
    );
}

/// The env of [`fsharp_core_module_env`] (FSharp.Core's `Map` module with
/// `empty`) plus a class `Lib.Map` whose static `Zero` is renamed `empty`.
fn map_module_and_lib_type_env() -> AssemblyEnv {
    let calc = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    let zero = calc
        .members
        .iter()
        .find_map(|m| match m {
            Member::Method(mm) if mm.name == "Zero" => Some(mm.clone()),
            _ => None,
        })
        .expect("Demo.Calc.Zero");
    let mut empty = zero.clone();
    empty.name = "empty".to_string();
    empty.source_name = Some("empty".to_string());
    let mut lib_map = calc.clone();
    lib_map.namespace = vec!["Lib".to_string()];
    lib_map.name = "Map".to_string();
    lib_map.members = vec![Member::Method(empty.clone())];
    lib_map.nested_types = vec![];
    let mut val = zero;
    val.name = "empty".to_string();
    val.source_name = Some("empty".to_string());
    val.module_value = Some(ModuleValue { is_mutable: false });
    let mut module = calc;
    module.namespace = ["Microsoft", "FSharp", "Collections"]
        .map(str::to_string)
        .to_vec();
    module.name = "Map".to_string();
    module.kind = EntityKind::Module;
    module.members = vec![Member::Method(val)];
    module.nested_types = vec![];
    AssemblyEnv::from_entities(vec![module, lib_map])
}

/// Once the walk reads past a project module that lacks the name, a reading
/// rooted at a *type* of the head's name does not commit: FCS reads every
/// module named `Map` (FSharp.Core's has `empty`) before any type named
/// `Map`, so `Lib.Map.empty` is not FCS's answer.
#[test]
fn a_type_reading_does_not_commit_past_a_project_module_read_past() {
    let env = map_module_and_lib_type_env();
    let cases = [(
        "namespace Demo\nmodule Map =\n    let mine = 1\n",
        "module Use\nopen Lib\nopen Demo\nlet v = Map.empty\n",
    )];
    for (earlier, use_site) in cases {
        let proj = resolve_project(&[impl_file(earlier), impl_file(use_site)], &env);
        let (s, len) = at(use_site, "Map.empty");
        let got = proj.file(1).resolution_at(span(s, len));
        assert!(
            !matches!(got, Some(Resolution::Member { parent, .. }) if env.entity(parent).kind != EntityKind::Module),
            "{use_site:?}: committed Lib.Map's member: {got:?}"
        );
    }
}

/// An env whose only type is `Microsoft.FSharp.Collections.H`, a class
/// holding the nested class `Leaf`, so every file reads `H.Leaf` through an
/// implicit open.
fn implicit_h_leaf_env() -> AssemblyEnv {
    let calc = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    let mut leaf = calc.clone();
    leaf.namespace = vec![];
    leaf.name = "Leaf".to_string();
    leaf.members = vec![];
    leaf.nested_types = vec![];
    let mut h = calc;
    h.namespace = ["Microsoft", "FSharp", "Collections"]
        .map(str::to_string)
        .to_vec();
    h.name = "H".to_string();
    h.members = vec![];
    h.nested_types = vec![leaf];
    AssemblyEnv::from_entities(vec![h])
}

/// Whether `x : H.Leaf`, in a file of namespace `N` after an earlier file
/// `earlier` (also in `N`), commits the env's `H.Leaf`.
fn h_leaf_commits(earlier: &str, use_site: &str) -> bool {
    let env = implicit_h_leaf_env();
    let proj = resolve_project(&[impl_file(earlier), impl_file(use_site)], &env);
    let (s, len) = at(use_site, "H.Leaf");
    let leaf = proj.file(1).resolution_at(span(s + 2, len - 2));
    matches!(leaf, Some(Resolution::Entity(h)) if env.entity(h).name == "Leaf")
}

/// A dotted type head reads past what earlier files declare at the enclosing
/// namespace's `N.H` when that cannot hold a type `Leaf`: an F# type (which
/// holds no nested types) or a module whose contents lack it. FCS binds the
/// implicit open's `H.Leaf` in both (`dotted_head_order_grid`'s HTIm1Tc0 and
/// HTIm1Fe0 cells). Anything that may hold it, or that the proof cannot
/// see through, keeps the shadow.
#[test]
fn a_dotted_type_head_reads_past_earlier_declarations_that_lack_the_tail() {
    let use_site = "namespace N\nmodule M =\n    let f (x : H.Leaf) = x\n";
    // Read past.
    assert!(h_leaf_commits(
        "namespace N\ntype H () = class end\n",
        use_site
    ));
    assert!(h_leaf_commits(
        "namespace N\nmodule H =\n    let mine = 1\n",
        use_site
    ));
    // An abbreviation, whose target may hold the tail.
    assert!(!h_leaf_commits(
        "namespace N\ntype H = int list\n",
        use_site
    ));
    // A module abbreviation.
    assert!(!h_leaf_commits(
        "namespace N\nmodule Other =\n    let mine = 1\nmodule H = Other\n",
        use_site,
    ));
    // A module holding the tail.
    assert!(!h_leaf_commits(
        "namespace N\nmodule H =\n    type Leaf () = class end\n",
        use_site,
    ));
    // A module with an `[<AutoOpen>]` module in it.
    assert!(!h_leaf_commits(
        "namespace N\nmodule H =\n    [<AutoOpen>]\n    module Inner =\n        let mine = 1\n",
        use_site,
    ));
    // This file's own module of the name.
    assert!(!h_leaf_commits(
        "namespace N\nmodule Other =\n    let mine = 1\n",
        "namespace N\nmodule H =\n    let mine = 1\nmodule M =\n    let f (x : H.Leaf) = x\n",
    ));
    // A `rec` block at the use.
    assert!(!h_leaf_commits(
        "namespace N\nmodule H =\n    let mine = 1\n",
        "namespace N\nmodule rec M =\n    let f (x : H.Leaf) = x\n",
    ));
}

/// Case (3) of the expression walk: an earlier file's type at the head is
/// read past to a module of the head's name, which FCS reads first, and if
/// none supplies the path the walk declines rather than report no match (FCS
/// would bind the type's own member).
#[test]
fn an_earlier_files_type_at_the_head_yields_to_a_module_of_its_name() {
    const CONTROL: &[&str] = &["Microsoft", "FSharp", "Control"];
    let env = fsharp_core_module_env(CONTROL, "Event", "map");
    let earlier = "namespace N\ntype Event () =\n    static member Foo = 1\n";
    let resolve_at = |use_site: &str, path: &str| {
        let proj = resolve_project(&[impl_file(earlier), impl_file(use_site)], &env);
        let (s, len) = at(use_site, path);
        let range = span(s, len);
        (
            proj.file(1).resolution_at(range),
            proj.file(1).decline_site(range),
        )
    };
    let (got, site) = resolve_at(
        "namespace N\nmodule M =\n    let v = Event.map\n",
        "Event.map",
    );
    assert!(
        is_the_module_value(&env, got),
        "Event.map: got {got:?}, site {site:?}"
    );
    let (got, site) = resolve_at(
        "namespace N\nmodule M =\n    let v = Event.Foo\n",
        "Event.Foo",
    );
    assert!(
        site.is_some() && !matches!(got, Some(Resolution::Member { .. })),
        "Event.Foo: got {got:?}, site {site:?}"
    );
    let (got, site) = resolve_at(
        "namespace N\nmodule rec M =\n    let v = Event.map\n",
        "Event.map",
    );
    assert!(
        !is_the_module_value(&env, got),
        "rec: got {got:?}, site {site:?}"
    );
    // A module beside the type, which may hold the name (here an `extern`,
    // which FCS binds), keeps the shadow.
    let proj = resolve_project(
        &[
            impl_file(
                "namespace N\ntype Event () = class end\nmodule Event =\n    [<System.Runtime.InteropServices.DllImport(\"x\")>]\n    extern int map()\n",
            ),
            impl_file("namespace N\nmodule M =\n    let v = Event.map\n"),
        ],
        &env,
    );
    let use_site = "namespace N\nmodule M =\n    let v = Event.map\n";
    let (s, len) = at(use_site, "Event.map");
    let got = proj.file(1).resolution_at(span(s, len));
    assert!(
        !is_the_module_value(&env, got),
        "companion module: got {got:?}"
    );
}

/// Two entities named `H` that both supply `H.Leaf`: a class in the
/// implicitly opened `Microsoft.FSharp.Collections` (with a nested class, or
/// a static member, `Leaf`), and a module in the enclosing namespace `N`'s
/// referenced half (with a nested class, or a value, `Leaf`).
fn class_and_module_env(nested: bool) -> AssemblyEnv {
    let calc = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    let zero = calc
        .members
        .iter()
        .find_map(|m| match m {
            Member::Method(mm) if mm.name == "Zero" => Some(mm.clone()),
            _ => None,
        })
        .expect("Demo.Calc.Zero");
    let mut leaf_type = calc.clone();
    leaf_type.namespace = vec![];
    leaf_type.name = "Leaf".to_string();
    leaf_type.members = vec![];
    leaf_type.nested_types = vec![];
    let mut leaf_member = zero.clone();
    leaf_member.name = "Leaf".to_string();
    leaf_member.source_name = Some("Leaf".to_string());
    let mut class = calc.clone();
    class.namespace = ["Microsoft", "FSharp", "Collections"]
        .map(str::to_string)
        .to_vec();
    class.name = "H".to_string();
    let mut module = calc;
    module.namespace = vec!["N".to_string()];
    module.name = "H".to_string();
    module.kind = EntityKind::Module;
    if nested {
        class.members = vec![];
        class.nested_types = vec![leaf_type.clone()];
        module.members = vec![];
        module.nested_types = vec![leaf_type];
    } else {
        class.members = vec![Member::Method(leaf_member.clone())];
        class.nested_types = vec![];
        let mut value = leaf_member;
        value.module_value = Some(ModuleValue { is_mutable: false });
        module.members = vec![Member::Method(value)];
        module.nested_types = vec![];
    }
    AssemblyEnv::from_entities(vec![class, module])
}

/// FCS looks a dotted type path's head up among every type of the name
/// before any module of it, and an expression path's head among every
/// module before any type, whichever scope is newer. So in `namespace N`,
/// `x : H.Leaf` may not commit the enclosing namespace's module `N.H`'s
/// `Leaf` over the implicitly opened class's, and `H.Leaf` in an
/// expression may not commit the class's static member over the module's
/// value.
#[test]
fn a_head_is_looked_up_by_kind_before_scope() {
    let env = class_and_module_env(true);
    let src = "namespace N\nmodule M =\n    let f (x : H.Leaf) = x\n";
    let rf = resolve_project(&[impl_file(src)], &env);
    let (s, len) = at(src, "H.Leaf");
    let got = rf.file(0).resolution_at(span(s + 2, len - 2));
    let module = env
        .lookup_type(&["N".to_string()], "H", 0)
        .expect("the module N.H");
    let module_leaf = env.children(module)[0];
    assert_ne!(
        got,
        Some(Resolution::Entity(module_leaf)),
        "type path: got the module's Leaf"
    );
    let env = class_and_module_env(false);
    let src = "namespace N\nmodule M =\n    let v = H.Leaf\n";
    let rf = resolve_project(&[impl_file(src)], &env);
    let (s, len) = at(src, "H.Leaf");
    let got = rf.file(0).resolution_at(span(s, len));
    assert!(
        !matches!(got, Some(Resolution::Member { parent, .. }) if env.entity(parent).kind != EntityKind::Module),
        "expression path: got the class's member {got:?}"
    );
}

/// Past an earlier file's type `H` (which holds `Leaf`), a module `N.H`
/// that lacks `Leaf` is not a reading to commit even partly: FCS's module
/// search fails on it, and its type search binds the project type's
/// `Leaf`, so the path declines rather than record the head as the module.
#[test]
fn a_module_lacking_the_tail_does_not_commit_past_a_project_type() {
    let env = fsharp_core_module_env(&["N"], "H", "Other");
    let src2 = "namespace N\nmodule M =\n    let v = H.Leaf\n";
    let proj = resolve_project(
        &[
            impl_file("namespace N\ntype H () =\n    static member Leaf = 1\n"),
            impl_file(src2),
        ],
        &env,
    );
    let (s, len) = at(src2, "H.Leaf");
    let head = proj.file(1).resolution_at(span(s, 1));
    assert!(
        !matches!(head, Some(Resolution::Entity(_))),
        "the head committed to {head:?}"
    );
    assert!(proj.file(1).decline_site(span(s, len)).is_some());
}
