//! FCS-free tests for the cross-file Compile-order fold (`resolve_project`).
//!
//! These exercise the fold mechanics and the soundness rules directly, without
//! the cost of an FCS round-trip: a qualified cross-file reference resolves to
//! the right earlier-file item; a *bare* cross-file reference does **not**
//! (illegal in F# without an `open`); a *forward* reference to a later file does
//! **not**; and a single file routed through the fold resolves identically to a
//! direct `resolve_file`. `resolve_project_diff.rs` separately checks these
//! against FCS.

use borzoi_assembly::{Entity, EntityKind, Member, ModuleValue};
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
/// `open N`, the later open, so the assembly class `Lib.Map` the earlier
/// `open Lib` brings is not committed.
#[test]
fn a_project_module_beside_a_type_of_its_name_still_occupies_it() {
    let env = fsharp_core_class_env(&["Lib"], "Map");
    let src2 = "module Use\nopen Lib\nopen N\nlet f (x : Map<int, int>) = x\n";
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
/// binds over the earlier `open Lib`'s class.
#[test]
fn a_project_module_beside_an_abbreviation_of_its_name_still_occupies_it() {
    let env = fsharp_core_class_env(&["Lib"], "Map");
    let src2 = "module Use\nopen Lib\nopen N\nlet f (x : Map<int, int>) = x\n";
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
    AssemblyEnv::from_entities(vec![fsharp_core_module(namespace, name, value)])
}

/// The one module [`fsharp_core_module_env`] holds.
fn fsharp_core_module(namespace: &[&str], name: &str, value: &str) -> Entity {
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
    module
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

/// A module of the head's name in the enclosing namespace keeps the shadow of
/// an opened project module that lacks the next segment. FCS tries the
/// modules named `Map` newest first: `Demo.Map` from `open Demo` lacks
/// `empty`, then the enclosing namespace's `N.Map` (a project module or an
/// assembly's, directly or in an `[<AutoOpen>]` module) holds it, so
/// FSharp.Core's `Map.empty` is not what FCS binds.
#[test]
fn an_enclosing_namespaces_module_of_the_head_keeps_the_shadow() {
    const COLLECTIONS: &[&str] = &["Microsoft", "FSharp", "Collections"];
    let is_core = |env: &AssemblyEnv, res: Option<Resolution>| {
        matches!(res, Some(Resolution::Member { parent, .. })
            if env.entity(parent).namespace == COLLECTIONS)
    };
    let demo = "namespace Demo\nmodule Map =\n    let mine = 1\n";
    let use_site = "namespace N\nopen Demo\nmodule Use =\n    let v = Map.empty\n";
    // The enclosing namespace's module is a project one.
    let env = fsharp_core_module_env(COLLECTIONS, "Map", "empty");
    let project = "namespace N\nmodule Map =\n    let empty = 1\n";
    let proj = resolve_project(
        &[impl_file(project), impl_file(demo), impl_file(use_site)],
        &env,
    );
    let (s, len) = at(use_site, "Map.empty");
    let got = proj.file(2).resolution_at(span(s, len));
    assert!(!is_core(&env, got), "project N.Map: got {got:?}");
    // The enclosing namespace's module is an assembly's.
    let env = AssemblyEnv::from_entities(vec![
        fsharp_core_module(COLLECTIONS, "Map", "empty"),
        fsharp_core_module(&["N"], "Map", "empty"),
    ]);
    let proj = resolve_project(&[impl_file(demo), impl_file(use_site)], &env);
    let got = proj.file(1).resolution_at(span(s, len));
    assert!(!is_core(&env, got), "assembly N.Map: got {got:?}");
    // A module nested in an `[<AutoOpen>]` module of the enclosing
    // namespace, an assembly's or an earlier file's.
    let mut nested = fsharp_core_module(&[], "Map", "empty");
    nested.namespace = vec![];
    let mut ext = fsharp_core_module(&["N"], "Ext", "unrelated");
    ext.is_auto_open = true;
    ext.members = vec![];
    ext.nested_types = vec![nested];
    let env =
        AssemblyEnv::from_entities(vec![fsharp_core_module(COLLECTIONS, "Map", "empty"), ext]);
    let proj = resolve_project(&[impl_file(demo), impl_file(use_site)], &env);
    let got = proj.file(1).resolution_at(span(s, len));
    assert!(!is_core(&env, got), "assembly N.Ext.Map: got {got:?}");
    let env = fsharp_core_module_env(COLLECTIONS, "Map", "empty");
    let auto = "namespace N\n[<AutoOpen>]\nmodule Ext =\n    module Map =\n        let empty = 1\n";
    let proj = resolve_project(
        &[impl_file(auto), impl_file(demo), impl_file(use_site)],
        &env,
    );
    let got = proj.file(2).resolution_at(span(s, len));
    assert!(!is_core(&env, got), "project N.Ext.Map: got {got:?}");
    // The control: a use outside `N` reads past `Demo.Map` to FSharp.Core's.
    let elsewhere = "namespace P\nopen Demo\nmodule Use =\n    let v = Map.empty\n";
    let env = fsharp_core_module_env(COLLECTIONS, "Map", "empty");
    let proj = resolve_project(
        &[impl_file(project), impl_file(demo), impl_file(elsewhere)],
        &env,
    );
    let (s, len) = at(elsewhere, "Map.empty");
    let got = proj.file(2).resolution_at(span(s, len));
    assert!(is_core(&env, got), "outside N: got {got:?}");
}

/// Each condition of the proof that an earlier file's module lacks the
/// name, with a module that breaks it: the path keeps the module's shadow.
#[test]
fn an_earlier_files_module_that_may_hold_the_name_still_stops_an_expression_path() {
    let use_it = |value: &str| format!("module Use\nopen Demo\nlet v = Map.{value}\n");
    // A union case it declares.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    type T = | Empty\n",
        &use_it("Empty"),
        "Empty",
    ));
    // A case of a `[<RequireQualifiedAccess>]` union, which FCS still
    // binds through the module (reporting an error), and which the value
    // index does not list.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    [<RequireQualifiedAccess>]\n    type T = | Empty\n",
        &use_it("Empty"),
        "Empty",
    ));
    // `type T = Empty` where `Empty` names no type: F# reads a one-case
    // union, which the value index does not list either.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    type T = Empty\n",
        &use_it("Empty"),
        "Empty",
    ));
    // An `[<AutoOpen>]` module inside it.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    [<AutoOpen>]\n    module Inner =\n        let empty = 1\n",
        &use_it("empty"),
        "empty",
    ));
    // An active pattern.
    assert!(!binds_the_assembly_value(
        "namespace Demo\nmodule Map =\n    let (|Empty|_|) (x : int) = None\n",
        &use_it("Empty"),
        "Empty",
    ));
    // An `extern`.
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
/// `empty`) plus a class `Lib.Map` whose static `Zero` is renamed `empty`,
/// and a module `Held.Map` that holds nothing.
fn map_module_and_lib_type_env(assembly_demo_map: bool) -> AssemblyEnv {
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
    let mut held = module.clone();
    held.namespace = vec!["Held".to_string()];
    held.members = vec![];
    let mut entities = vec![module, lib_map, held.clone()];
    if assembly_demo_map {
        let mut demo = held;
        demo.namespace = vec!["Demo".to_string()];
        entities.push(demo);
    }
    AssemblyEnv::from_entities(entities)
}

/// Once the walk reads past a project module that lacks the name, a reading
/// rooted at a *type* of the head's name does not commit: FCS reads every
/// module named `Map` (FSharp.Core's has `empty`) before any type named
/// `Map`, so `Lib.Map.empty` is not FCS's answer.
#[test]
fn a_type_reading_does_not_commit_past_a_project_module_read_past() {
    let env = map_module_and_lib_type_env(false);
    let cases = [
        (
            "namespace Demo\nmodule Map =\n    let mine = 1\n",
            "module Use\nopen Lib\nopen Demo\nlet v = Map.empty\n",
        ),
        // A newer `open Held`, whose module `Map` lacks `empty`, leaves a
        // partial reading held above the project module: the bar still holds.
        (
            "namespace Demo\nmodule Map =\n    let mine = 1\n",
            "module Use\nopen Lib\nopen Demo\nopen Held\nlet v = Map.empty\n",
        ),
    ];
    // An assembly module `Demo.Map`, also lacking `empty`, beside the
    // project one: the reading at `open Demo` is a partial, and the bar
    // still holds.
    let with_assembly_demo = map_module_and_lib_type_env(true);
    for (env, (earlier, use_site)) in cases
        .iter()
        .map(|c| (&env, *c))
        .chain([(&with_assembly_demo, cases[0])])
    {
        let proj = resolve_project(&[impl_file(earlier), impl_file(use_site)], env);
        let (s, len) = at(use_site, "Map.empty");
        let got = proj.file(1).resolution_at(span(s, len));
        assert!(
            !matches!(got, Some(Resolution::Member { parent, .. }) if env.entity(parent).kind != EntityKind::Module),
            "{use_site:?}: committed Lib.Map's member: {got:?}"
        );
    }
}

/// `open Checked` inside `module Checked` leaves out the module being
/// defined, which is not in scope by its own name in its body. A
/// referenced assembly's module at the same path `N.Checked` is opened by
/// FCS, so leaving the candidate out would lose it: the `open` declines
/// instead, and `int` commits neither the module's own `int` nor anything
/// else.
#[test]
fn an_open_of_the_module_being_defined_beside_an_assembly_half_declines() {
    let env = fsharp_core_module_env(&["N"], "Checked", "int");
    let src = "namespace N\nmodule Checked =\n    let int (x : float) = 42\n    open Checked\n    let v = int 3.0\n";
    let proj = resolve_project(&[impl_file(src)], &env);
    let (s, _) = at(src, "int 3.0");
    let got = proj.file(0).resolution_at(span(s, 3));
    assert!(
        matches!(got, Some(Resolution::Deferred(_)) | None),
        "got {got:?}"
    );
}

/// `open Operators.Checked` inside `module Operators` does not read
/// `N.Operators.Checked`: FCS looks the head `Operators` up, and the module
/// being defined is not in scope by its name in its own body, so the `open`
/// names FSharp.Core's `Operators.Checked` only. The project's `int` is not
/// committed.
#[test]
fn an_open_through_the_module_being_defined_leaves_out_its_child() {
    let env = AssemblyEnv::from_entities(vec![]);
    let src = "namespace N\nmodule Operators =\n    module Checked =\n        let int (x : float) = 42\n    module Use =\n        open Operators.Checked\n        let v = int 3.0\n";
    let proj = resolve_project(&[impl_file(src)], &env);
    let (s, _) = at(src, "int 3.0");
    let got = proj.file(0).resolution_at(span(s, 3));
    assert!(
        matches!(got, Some(Resolution::Deferred(_)) | None),
        "got {got:?}"
    );
}

/// `Option.map` beside a module `Option` nested in a project
/// `[<AutoOpen>]` module: FCS binds the project module's `map` when it
/// declares one (we decline, having no target for it) and FSharp.Core's
/// `Option.map` when it does not (which we commit). For this file's
/// auto-open module, which enters after every contributor, and for an
/// earlier file's in the enclosing namespace, which enters after the
/// implicit opens.
#[test]
fn a_module_nested_in_a_project_auto_open_module_ranks_where_it_enters() {
    const CORE: &[&str] = &["Microsoft", "FSharp", "Core"];
    let env = fsharp_core_module_env(CORE, "Option", "map");
    let holds = "        let map (x : int) = x\n";
    let lacks = "        let other = 1\n";
    let commits = |files: &[&str]| {
        let parsed: Vec<_> = files.iter().map(|f| impl_file(f)).collect();
        let proj = resolve_project(&parsed, &env);
        let last = files.len() - 1;
        let (s, len) = at(files[last], "Option.map");
        is_the_module_value(&env, proj.file(last).resolution_at(span(s, len)))
    };
    let this_file = |body: &str| {
        format!(
            "module M\n[<AutoOpen>]\nmodule Auto =\n    module Option =\n{body}\nlet r = Option.map\n"
        )
    };
    assert!(!commits(&[&this_file(holds)]));
    assert!(commits(&[&this_file(lacks)]));
    // The same in a file with no `module` or `namespace` header, where the
    // module is not proved to lack the name, so both decline.
    let headerless = |body: &str| {
        format!("[<AutoOpen>]\nmodule Auto =\n    module Option =\n{body}\nlet r = Option.map\n")
    };
    assert!(!commits(&[&headerless(holds)]));
    assert!(!commits(&[&headerless(lacks)]));
    let earlier = |body: &str| {
        format!("namespace N\n[<AutoOpen>]\nmodule Auto =\n    module Option =\n{body}")
    };
    let use_site = "namespace N\nmodule M =\n    let r = Option.map\n";
    assert!(!commits(&[&earlier(holds), use_site]));
    assert!(commits(&[&earlier(lacks), use_site]));
    // An auto-open module nested in another: FCS opens them recursively.
    let nested = |body: &str| {
        format!(
            "namespace N\n[<AutoOpen>]\nmodule A =\n    [<AutoOpen>]\n    module B =\n        module Option =\n    {body}"
        )
    };
    assert!(!commits(&[&nested(holds), use_site]));
    assert!(commits(&[&nested(lacks), use_site]));
    // A `private` one is in scope throughout its namespace, in any file.
    let private = |body: &str| {
        format!("namespace N\n[<AutoOpen>]\nmodule private Auto =\n    module Option =\n{body}")
    };
    assert!(!commits(&[&private(holds), use_site]));
    // An earlier file's auto-open module at the root, whose contents FCS
    // enters after the implicit opens.
    let root = |body: &str| format!("[<AutoOpen>]\nmodule Helpers\nmodule Option =\n{body}");
    assert!(!commits(&[&root(holds), use_site]));
    assert!(commits(&[&root(lacks), use_site]));
}

/// An opened class lacking the next segment does not outrank a module nested
/// in an earlier file's `[<AutoOpen>]` module in the enclosing namespace:
/// `open System` reads `String.concat` as the class `System.String`, which
/// has no `concat`, and FCS tries every module named `String` before it,
/// newest first, so it binds `N.Extensions.String.concat` rather than
/// FSharp.Core's `String.concat`.
#[test]
fn a_partial_reading_does_not_hide_an_earlier_auto_open_module() {
    const CORE: &[&str] = &["Microsoft", "FSharp", "Core"];
    let module = fsharp_core_module(CORE, "String", "concat");
    let mut class = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    class.namespace = vec!["System".to_string()];
    class.name = "String".to_string();
    class.kind = EntityKind::Class;
    class.members = vec![];
    class.nested_types = vec![];
    let env = AssemblyEnv::from_entities(vec![module, class]);
    let earlier = "namespace N\n[<AutoOpen>]\nmodule Extensions =\n    module String =\n        let concat (x : int) = x\n";
    let use_site = "namespace N\nopen System\nmodule M =\n    let r = String.concat 1\n";
    let proj = resolve_project(&[impl_file(earlier), impl_file(use_site)], &env);
    let (s, len) = at(use_site, "String.concat");
    let got = proj.file(1).resolution_at(span(s, len));
    assert!(
        !matches!(got, Some(Resolution::Member { .. } | Resolution::Entity(_))),
        "got {got:?}"
    );
}

/// With an `open type` in scope the root reading is compared with the higher
/// ones, and a module nested in an earlier file's `[<AutoOpen>]` module in the
/// enclosing namespace is still asked: FCS binds `N.Auto.Lib.Calc.zero`, so
/// the assembly's `Lib.Calc.zero` is not committed.
#[test]
fn an_open_type_does_not_hide_an_earlier_auto_open_module() {
    let module = fsharp_core_module(&["Lib"], "Calc", "zero");
    let mut math = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    math.namespace = vec!["System".to_string()];
    math.name = "Math".to_string();
    math.kind = EntityKind::Class;
    math.members = vec![];
    math.nested_types = vec![];
    let env = AssemblyEnv::from_entities(vec![module, math]);
    let earlier = "namespace N\n[<AutoOpen>]\nmodule Auto =\n    module Lib =\n        module Calc =\n            let zero = 1\n";
    let lacks =
        "namespace N\n[<AutoOpen>]\nmodule Auto =\n    module Other =\n        let zero = 1\n";
    let use_site = "namespace N\nopen type System.Math\nmodule M =\n    let v = Lib.Calc.zero\n";
    let commits = |earlier: &str| {
        let proj = resolve_project(&[impl_file(earlier), impl_file(use_site)], &env);
        let (s, len) = at(use_site, "Lib.Calc.zero");
        is_the_module_value(&env, proj.file(1).resolution_at(span(s, len)))
    };
    assert!(!commits(earlier));
    assert!(commits(lacks));
}

/// A module nested in an earlier file's `[<AutoOpen>]` module holds the name
/// when it declares a union case of it that the value index does not list: a
/// `[<RequireQualifiedAccess>]` case, or `type T = Empty` where `Empty` names
/// no type (a one-case union). FCS binds the case through the module, so
/// FSharp.Core's `Option.Empty` is not committed.
#[test]
fn a_case_in_a_nested_auto_open_module_stops_an_expression_path() {
    const CORE: &[&str] = &["Microsoft", "FSharp", "Core"];
    let env = fsharp_core_module_env(CORE, "Option", "Empty");
    let use_site = "namespace N\nmodule M =\n    let r = Option.Empty\n";
    for body in [
        "        [<RequireQualifiedAccess>]\n        type T = | Empty\n",
        "        type T = Empty\n",
    ] {
        let earlier =
            format!("namespace N\n[<AutoOpen>]\nmodule Auto =\n    module Option =\n{body}");
        let proj = resolve_project(&[impl_file(&earlier), impl_file(use_site)], &env);
        let (s, len) = at(use_site, "Option.Empty");
        assert!(
            !is_the_module_value(&env, proj.file(1).resolution_at(span(s, len))),
            "{body}"
        );
    }
}

/// The type-position twin: `System.String` beside a `module System` holding
/// `type String`, nested in an auto-open module nested in this file's
/// auto-open module, declines rather than commit the referenced
/// `System.String`.
#[test]
fn a_nested_auto_open_module_stops_a_dotted_type_head() {
    let mut string = crate::resolve_assembly::fixture_entities()
        .into_iter()
        .find(|e| e.namespace == ["Demo"] && e.name == "Calc")
        .expect("Demo.Calc in the fixture");
    string.namespace = vec!["System".to_string()];
    string.name = "String".to_string();
    string.members = vec![];
    string.nested_types = vec![];
    let env = AssemblyEnv::from_entities(vec![string]);
    let src = "namespace N\n[<AutoOpen>]\nmodule A =\n    [<AutoOpen>]\n    module B =\n        module System =\n            type String = int\nmodule M =\n    let f (x : System.String) = x\n";
    let proj = resolve_project(&[impl_file(src)], &env);
    let (s, len) = at(src, "System.String) = x");
    let got = proj.file(0).resolution_at(span(s + 7, len - 12));
    assert!(
        !matches!(got, Some(Resolution::Entity(_))),
        "committed {got:?}"
    );
}
