//! No F# use resolves to an explicit interface implementation of an assembly
//! type.
//!
//! C# emits an explicit interface implementation as a `private` method whose IL
//! name embeds the interface (`System.IConvertible.ToInt32`,
//! `System.Numerics.IAdditionOperators<System.Byte,System.Byte,System.Byte>.op_Addition`).
//! FCS never offers one: a use through the interface names the interface's
//! member. Hover reads XML docs for exactly the member a use resolves to, so
//! whether the docs of these members can ever be wanted — the question issue #96
//! (a lookup retry for their docs-pipeline key spellings) turns on — is whether
//! resolution ever names one.
//!
//! It should not: every lookup that turns a name into an assembly
//! [`Resolution::Member`] keeps only `public` members. This checks that over
//! every explicit implementation in `System.Runtime`, reached the only way F#
//! source can spell one — its IL name in double backticks — both on an instance
//! (`x.``I.M```, `x.``I.M``()`) and on the type (`T.``I.M```). Every member
//! resolution the resolver or inference records, for those uses and any other,
//! must name a public member. Public fields and properties check the
//! resolver and inference routes separately at their exact use sites.

use std::fmt::Write as _;

use borzoi_assembly::{Access, Ecma335Assembly, EcmaView, Entity, EntityKind, Member};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::AstNode;
use borzoi_cst::syntax::{ImplFile, TextRange, TextSize};
use borzoi_sema::{
    AssemblyEnv, ProjectItems, Resolution, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::ensure_system_runtime_dll;

fn access(m: &Member) -> Access {
    match m {
        Member::Method(m) => m.access,
        Member::Field(f) => f.access,
        Member::Property(p) => p.access,
        Member::Event(e) => e.access,
    }
}

fn name(m: &Member) -> &str {
    match m {
        Member::Method(m) => &m.name,
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    }
}

fn is_static(m: &Member) -> bool {
    match m {
        Member::Method(m) => m.is_static,
        Member::Field(f) => f.is_static,
        Member::Property(p) => p.is_static,
        Member::Event(e) => e.is_static,
    }
}

#[test]
fn no_use_resolves_to_an_explicit_interface_implementation() {
    let dll = ensure_system_runtime_dll();
    let bytes = std::fs::read(&dll).expect("read System.Runtime.dll");
    let view = Ecma335Assembly::parse(&bytes).expect("parse System.Runtime.dll");
    let entities: Vec<Entity> = view.enumerate_type_defs().expect("enumerate");
    let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build AssemblyEnv");

    // One binding per use, over every public non-generic top-level class or
    // struct that has explicit implementations.
    let mut src = String::from("module M\n");
    let mut impls = 0;
    let mut controls = Vec::new();
    for e in &entities {
        if e.access != Access::Public
            || !e.generic_parameters.is_empty()
            || !matches!(e.kind, EntityKind::Class | EntityKind::Struct)
            || e.namespace.is_empty()
        {
            continue;
        }
        let ty = format!("{}.{}", e.namespace.join("."), e.name);
        let explicit: Vec<&Member> = e
            .members
            .iter()
            .filter(|m| name(m).contains('.') && !name(m).starts_with('.'))
            .collect();
        if explicit.is_empty() {
            continue;
        }
        for m in explicit {
            assert_ne!(
                access(m),
                Access::Public,
                "{ty}: a public member with an explicit-implementation name, {}",
                name(m)
            );
            let n = name(m);
            if n.contains("``") {
                continue;
            }
            let i = impls;
            if is_static(m) {
                writeln!(src, "let s{i} () = {ty}.``{n}``").unwrap();
            } else {
                writeln!(src, "let p{i} (x : {ty}) = x.``{n}``").unwrap();
                writeln!(src, "let c{i} (x : {ty}) = x.``{n}``()").unwrap();
            }
            impls += 1;
        }
        for on_type in [true, false] {
            let Some(control) = e.members.iter().find(|m| {
                is_static(m) == on_type
                    && access(m) == Access::Public
                    && match (on_type, m) {
                        (true, Member::Field(_)) => true,
                        (false, Member::Property(p)) => {
                            p.parameters.is_empty() && p.getter_access == Some(Access::Public)
                        }
                        _ => false,
                    }
                    && !name(m).contains('.')
            }) else {
                continue;
            };
            let i = controls.len();
            let n = name(control);
            if on_type {
                write!(src, "let k{i} () = {ty}.").unwrap();
            } else {
                write!(src, "let k{i} (x : {ty}) = x.").unwrap();
            }
            // Resolution records the qualified path. Inference records
            // only the property token following the receiver.
            let start = if on_type {
                src.len() - ty.len() - 1
            } else {
                src.len()
            };
            write!(src, "{n}").unwrap();
            let range = TextRange::new(
                TextSize::try_from(start).unwrap(),
                TextSize::try_from(src.len()).unwrap(),
            );
            src.push('\n');
            controls.push((range, ty.clone(), n, on_type));
        }
    }
    assert!(
        impls > 500,
        "only {impls} explicit implementations used — vacuous"
    );

    let parsed = parse(&src);
    assert!(
        parsed.errors.is_empty(),
        "the generated uses do not parse: {:?}",
        parsed.errors.iter().take(5).collect::<Vec<_>>()
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(
        &file,
        &resolved,
        &env,
        &borzoi_sema::PrecedingTypes::default(),
    );

    let mut static_hits = 0;
    let mut instance_hits = 0;
    for (range, ty, n, on_type) in controls {
        let answer = if on_type {
            static_hits += 1;
            resolved.resolution_at(range)
        } else {
            instance_hits += 1;
            inferred.member_resolution_at(range)
        };
        let Some(Resolution::Member { parent, idx }) = answer else {
            panic!("expected {ty}.{n} at {range:?}, got {answer:?}");
        };
        assert_eq!(env.entity_full_name(parent), ty);
        let member = env.member_at(parent, idx);
        assert_eq!(name(member), n, "{ty}");
        assert_eq!(is_static(member), on_type, "{ty}.{n}");
    }
    assert!(static_hits > 0 && instance_hits > 0);
    let mut private = Vec::new();
    for (range, res) in resolved
        .resolutions()
        .iter()
        .chain(inferred.member_resolutions().iter())
    {
        if let Resolution::Member { parent, idx } = *res {
            let member = env.member_at(parent, idx);
            if access(member) != Access::Public {
                private.push(format!(
                    "{}: {}",
                    &src[usize::from(range.start())..usize::from(range.end())],
                    name(member)
                ));
            }
        }
    }
    eprintln!(
        "{impls} explicit implementations, {static_hits} static and {instance_hits} instance controls"
    );
    assert!(
        private.is_empty(),
        "uses resolved to a non-public member:\n{}",
        private.join("\n")
    );
}
