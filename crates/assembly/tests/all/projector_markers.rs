//! Check the attributes Roslyn uses to mark `params` parameters,
//! `readonly struct` and `ref struct` in `MiniLib.dll`. In particular,
//! a `readonly ref struct` should have both flags, and the reader should
//! report the `RefStructs` compiler requirement.
//!
//! The .NET 10 fixtures reference these attributes in `System.Runtime`.
//! They do not exercise attributes defined in the same assembly.
//!
//! These tests use the .NET 10 SDK from the Nix development shell.

use borzoi_assembly::{
    CompilerFeatureRequired, Ecma335Assembly, EcmaView, Entity, Member, MethodLike, Parameter,
};

use crate::common::ensure_minilib_built;

fn load() -> Vec<Entity> {
    let dll = ensure_minilib_built();
    let bytes = std::fs::read(dll).expect("read MiniLib.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse MiniLib");
    view.enumerate_type_defs().expect("enumerate MiniLib types")
}

fn entity<'a>(entities: &'a [Entity], name: &str) -> &'a Entity {
    entities.iter().find(|e| e.name == name).unwrap_or_else(|| {
        panic!(
            "entity {name:?} not found among {:?}",
            entities.iter().map(|e| &e.name).collect::<Vec<_>>()
        )
    })
}

fn method<'a>(e: &'a Entity, name: &str) -> &'a MethodLike {
    e.members
        .iter()
        .find_map(|m| match m {
            Member::Method(m) if m.name == name => Some(m),
            _ => None,
        })
        .unwrap_or_else(|| panic!("method {name:?} not found on {:?}", e.name))
}

fn param<'a>(m: &'a MethodLike, name: &str) -> &'a Parameter {
    m.signature
        .parameters
        .iter()
        .find(|p| p.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("parameter {name:?} not found on {:?}", m.name))
}

#[test]
fn c_sharp_methods_are_a_single_argument_group() {
    // OV-6.1: MiniLib is a C# assembly (no host F# signature pickle), and C#/VB
    // cannot curry — every method's flattened parameter list *is* its one
    // argument group. So the projector leaves `arg_group_count: Some(1)`, letting
    // the overload engine commit multi-parameter C# calls. `Counter.Sum(params
    // int[])` and any other method alike. See `docs/completed/ov-6.1-curry-detection-plan.md`.
    let entities = load();
    let sum = method(entity(&entities, "Counter"), "Sum");
    assert_eq!(sum.arg_group_count, Some(1));
}

#[test]
fn params_array_parameter_surfaces_is_param_array() {
    // `public int Sum(params int[] values)` → `[ParamArrayAttribute]` on the
    // final parameter. The marker is the sole signal; the IL parameter type is
    // a plain `int[]`.
    let entities = load();
    let sum = method(entity(&entities, "Counter"), "Sum");
    assert!(param(sum, "values").is_param_array);
}

#[test]
fn readonly_struct_surfaces_is_readonly_only() {
    // `public readonly struct ReadOnlyPoint` → `[IsReadOnlyAttribute]`, but no
    // byref-like marker and no RefStructs gate.
    let entities = load();
    let e = entity(&entities, "ReadOnlyPoint");
    assert!(e.is_readonly);
    assert!(!e.is_byref_like);
    assert!(e.compiler_feature_required.is_empty());
}

#[test]
fn ref_struct_surfaces_is_byref_like_and_refstructs_gate() {
    // `public ref struct RefSpan` → `[IsByRefLikeAttribute]` plus the
    // type-level `[CompilerFeatureRequired("RefStructs")]` Roslyn stamps on
    // every ref struct. It is not readonly.
    let entities = load();
    let e = entity(&entities, "RefSpan");
    assert!(e.is_byref_like);
    assert!(!e.is_readonly);
    assert_eq!(
        e.compiler_feature_required,
        vec![CompilerFeatureRequired {
            feature: "RefStructs".into(),
            is_optional: false,
        }],
    );
}

#[test]
fn readonly_ref_struct_surfaces_both_markers() {
    // `public readonly ref struct ReadOnlyRefSpan` carries both struct markers
    // at once, still with the RefStructs gate.
    let entities = load();
    let e = entity(&entities, "ReadOnlyRefSpan");
    assert!(e.is_readonly);
    assert!(e.is_byref_like);
    assert_eq!(
        e.compiler_feature_required,
        vec![CompilerFeatureRequired {
            feature: "RefStructs".into(),
            is_optional: false,
        }],
    );
}

#[test]
fn non_params_parameter_does_not_set_is_param_array() {
    // Negative control: a non-`params` parameter on the same fixture stays
    // false, so the positive pins above can't be a blanket true.
    let entities = load();
    let combine = method(entity(&entities, "Counter"), "Combine");
    assert!(
        combine
            .signature
            .parameters
            .iter()
            .all(|p| !p.is_param_array)
    );
}
