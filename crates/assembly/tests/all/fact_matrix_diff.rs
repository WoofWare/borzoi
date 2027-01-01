//! Compare the declarations Borzoi and `fcs-dump entities` read from
//! compiled fixtures. Each test builds one file covering all combinations
//! of the options under test.
//!
//! * For unions, vary accessibility, struct representation, qualified access,
//!   compiled case names and whether the union is inside a module.
//! * For functions, methods and extensions, vary how the caller supplies
//!   arguments. Include curried, tupled and mixed groups.
//! * For literals, check the possible constant types, including enums,
//!   and what happens with `decimal`, which has no CLI literal encoding.
//! * For properties, vary getter and setter accessibility independently.
//!   Exercise static and instance properties in both C# and F#.
//! * For assembly-level `AutoOpen`, check both constructors and an unrelated
//!   attribute with the same name. The unrelated attribute also tests how
//!   the reader handles missing definitions in an F# signature.
//! * For `[<AutoOpen>]` and `[<RequireQualifiedAccess>]`, write each in the
//!   signature file, the source file, both or neither, on every kind of
//!   declaration that takes it. F# goes by the signature.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use borzoi_assembly::test_support::{
    NormalisedAssembly, NormalisedEntity, NormalisedMember, normalise_view, parse_fcs_dump,
};
use borzoi_assembly::{Ecma335Assembly, EcmaView, ResourceKind, unpickle_signature};

use crate::common::{
    ArgGroupObligation, Lang, assert_dll_projections_agree, compile_generated,
    compile_generated_with_signature, ensure_minilib_fs_built, invoke_fcs_dump,
};

const ACCESS: [&str; 3] = ["", "internal ", "private "];

fn union_matrix(out: &mut String) {
    let mut i = 0;
    for repr_access in ACCESS {
        for is_struct in [false, true] {
            for rqa in [false, true] {
                for renamed in [false, true] {
                    for nested in [false, true] {
                        let indent = if nested { "    " } else { "" };
                        if nested {
                            let _ = writeln!(out, "module UnionHost{i} =");
                        }
                        if is_struct {
                            let _ = writeln!(out, "{indent}[<Struct>]");
                        }
                        if rqa {
                            let _ = writeln!(out, "{indent}[<RequireQualifiedAccess>]");
                        }
                        let _ = writeln!(out, "{indent}type U{i} =");
                        if !repr_access.is_empty() {
                            let _ = writeln!(out, "{indent}    {}", repr_access.trim_end());
                        }
                        let rename = if renamed {
                            format!("[<CompiledName(\"Renamed{i}\")>] ")
                        } else {
                            String::new()
                        };
                        let _ = writeln!(out, "{indent}    | {rename}A");
                        let _ = writeln!(out, "{indent}    | B of b{i}: int");
                        let _ = writeln!(out, "{indent}    | C");
                        i += 1;
                    }
                }
            }
        }
    }
}

/// Parameter lists over the group shapes a caller can write. Each element is
/// one group; a group of more than one type is tupled.
const GROUP_SHAPES: &[&[&[&str]]] = &[
    &[&[]],
    &[&["int"]],
    &[&["int"], &["int"]],
    &[&["int", "string"]],
    &[&["int"], &["int", "string"]],
    &[&["int", "string"], &["int"], &["bool"]],
];

fn render_groups(shape: &[&[&str]], start: &mut usize) -> String {
    shape
        .iter()
        .map(|group| {
            if group.is_empty() {
                " ()".to_string()
            } else {
                let inner = group
                    .iter()
                    .map(|ty| {
                        let s = format!("p{}: {ty}", *start);
                        *start += 1;
                        s
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(" ({inner})")
            }
        })
        .collect()
}

fn arg_group_matrix(out: &mut String) {
    let _ = writeln!(out, "module Groups =");
    let _ = writeln!(out, "    let value = 1");
    for (si, shape) in GROUP_SHAPES.iter().enumerate() {
        for (ai, access) in ["", "private "].iter().enumerate() {
            let mut p = 0;
            let params = render_groups(shape, &mut p);
            let _ = writeln!(out, "    let {access}f{si}_{ai}{params} = 0");
            let mut p = 0;
            let params = render_groups(shape, &mut p);
            let _ = writeln!(out, "    let {access}g{si}_{ai}<'T>{params} : 'T list = []");
        }
    }
    let _ = writeln!(out, "    type System.String with");
    for (si, shape) in GROUP_SHAPES.iter().enumerate() {
        let mut p = 0;
        let params = render_groups(shape, &mut p);
        let _ = writeln!(out, "        member x.Ext{si}{params} = 0");
        let mut p = 0;
        let params = render_groups(shape, &mut p);
        let _ = writeln!(out, "        static member SExt{si}{params} = 0");
    }
    let _ = writeln!(out, "type GroupHost() =");
    for (si, shape) in GROUP_SHAPES.iter().enumerate() {
        let mut p = 0;
        let params = render_groups(shape, &mut p);
        let _ = writeln!(out, "    member _.M{si}{params} = 0");
        let mut p = 0;
        let params = render_groups(shape, &mut p);
        let _ = writeln!(out, "    static member S{si}{params} = 0");
    }
}

fn literal_matrix(out: &mut String) {
    let _ = writeln!(out, "type LiteralEnum =");
    let _ = writeln!(out, "    | First = 0");
    let _ = writeln!(out, "    | Second = 1");
    let _ = writeln!(out, "module Literals =");
    let values = [
        "1",
        "\"s\"",
        "true",
        "'c'",
        "1uy",
        "1y",
        "1s",
        "1us",
        "1u",
        "1L",
        "1UL",
        "1.0f",
        "1.0",
        "1.5M",
        "LiteralEnum.Second",
    ];
    for (vi, v) in values.iter().enumerate() {
        for (ai, access) in ACCESS.iter().enumerate() {
            let _ = writeln!(out, "    [<Literal>]");
            let _ = writeln!(out, "    let {access}L{vi}_{ai} = {v}");
        }
    }
}

fn fsharp_property_matrix(out: &mut String) {
    let _ = writeln!(out, "type PropertyHost() =");
    let mut i = 0;
    for is_static in [false, true] {
        let head = if is_static {
            "static member"
        } else {
            "member _."
        };
        let sep = if is_static { " " } else { "" };
        for ga in ACCESS {
            let _ = writeln!(out, "    {head}{sep}G{i} with {ga}get () = 0");
            i += 1;
            for sa in ACCESS {
                let _ = writeln!(
                    out,
                    "    {head}{sep}GS{i} with {ga}get () = 0 and {sa}set (_: int) = ()"
                );
                i += 1;
            }
        }
        for sa in ACCESS {
            let _ = writeln!(out, "    {head}{sep}S{i} with {sa}set (_: int) = ()");
            i += 1;
        }
        let auto_head = if is_static {
            "static member val"
        } else {
            "member val"
        };
        for sa in ACCESS {
            let _ = writeln!(out, "    {auto_head} A{i} = 0 with get, {sa}set");
            i += 1;
        }
    }
}

fn fsharp_matrix_source() -> String {
    let mut out = String::from(
        "// Generated by crates/assembly/tests/all/fact_matrix_diff.rs — do not edit.\n\
         namespace Impostor\n\
         \n\
         [<System.AttributeUsage(System.AttributeTargets.All, AllowMultiple = true)>]\n\
         type AutoOpenAttribute(path: string) =\n    inherit System.Attribute()\n    member _.Path = path\n\
         \n\
         namespace Generated\n\
         \n\
         module AssemblyAttributes =\n\
         \x20   [<assembly: AutoOpen(\"Generated.Opened1\")>]\n\
         \x20   [<assembly: AutoOpen>]\n\
         \x20   [<assembly: Impostor.AutoOpen(\"Generated.Impostor\")>]\n\
         \x20   [<assembly: AutoOpen(\"Generated.Opened0\")>]\n\
         \x20   [<assembly: AutoOpen(\"Generated.Opened1\")>]\n\
         \x20   do ()\n\
         \n\
         module Opened0 =\n    let zero = 0\n\
         module Opened1 =\n    let one = 1\n\n",
    );
    union_matrix(&mut out);
    arg_group_matrix(&mut out);
    literal_matrix(&mut out);
    fsharp_property_matrix(&mut out);
    out
}

/// C# accessibilities, each with the accessor modifiers C# admits under it —
/// an accessor modifier must be strictly more restrictive than the property's.
const CSHARP_ACCESS: [(&str, &[&str]); 5] = [
    (
        "public",
        &[
            "protected internal",
            "protected",
            "internal",
            "private protected",
            "private",
        ],
    ),
    (
        "protected internal",
        &["protected", "internal", "private protected", "private"],
    ),
    ("protected", &["private protected", "private"]),
    ("internal", &["private protected", "private"]),
    ("private protected", &["private"]),
];

fn csharp_matrix_source() -> String {
    let mut out = String::from(
        "// Generated by crates/assembly/tests/all/fact_matrix_diff.rs — do not edit.\n\
         namespace GeneratedCs;\n\
         \n\
         public class PropertyHost\n{\n",
    );
    let mut i = 0;
    for is_static in [false, true] {
        let st = if is_static { "static " } else { "" };
        for (prop, restricted) in CSHARP_ACCESS {
            let _ = writeln!(out, "    {prop} {st}int P{i} {{ get; set; }}");
            i += 1;
            let _ = writeln!(out, "    {prop} {st}int P{i} {{ get => 0; }}");
            i += 1;
            for accessor in restricted {
                let _ = writeln!(out, "    {prop} {st}int P{i} {{ {accessor} get; set; }}");
                i += 1;
                let _ = writeln!(out, "    {prop} {st}int P{i} {{ get; {accessor} set; }}");
                i += 1;
            }
        }
    }
    out.push_str("}\n");
    out
}

/// Every member of every entity in `n`, nested ones included, with its
/// entity's kind.
fn all_members(n: &NormalisedAssembly) -> Vec<(&str, &NormalisedMember)> {
    fn walk<'a>(es: &'a [NormalisedEntity], out: &mut Vec<(&'a str, &'a NormalisedMember)>) {
        for e in es {
            out.extend(e.members.iter().map(|m| (e.kind.as_str(), m)));
            walk(&e.nested_types, out);
        }
    }
    let mut out = Vec::new();
    walk(&n.entities, &mut out);
    out
}

fn all_entities(n: &NormalisedAssembly) -> Vec<&NormalisedEntity> {
    fn walk<'a>(es: &'a [NormalisedEntity], out: &mut Vec<&'a NormalisedEntity>) {
        for e in es {
            out.push(e);
            walk(&e.nested_types, out);
        }
    }
    let mut out = Vec::new();
    walk(&n.entities, &mut out);
    out
}

/// The getter-access fact is non-vacuous only where it differs from the
/// property's own (joined) access; count those.
fn properties_with_a_narrower_getter(n: &NormalisedAssembly) -> usize {
    all_members(n)
        .into_iter()
        .filter(|(_, m)| {
            m.kind == "Property" && m.getter_access.as_deref().is_some_and(|g| g != m.access)
        })
        .count()
}

#[test]
fn csharp_getter_access_matrix_agrees() {
    let source = csharp_matrix_source();
    let dll = compile_generated(Lang::CSharp, &source)
        .unwrap_or_else(|e| panic!("compile: {e}\n--- source ---\n{source}"));
    let agreed = assert_dll_projections_agree(&dll, ArgGroupObligation::AllCommit);
    // Each restricted *getter* that survives the visibility filter: under a
    // public property every modifier but `private protected`/`private` keeps
    // the getter distinct-and-visible-or-not, but the fact is compared for
    // every one of them. Pin the count so a matrix that stopped generating the
    // shape cannot pass vacuously.
    assert!(
        properties_with_a_narrower_getter(&agreed.ours) >= 20,
        "the C# matrix must exercise getters narrower than their property; saw {}",
        properties_with_a_narrower_getter(&agreed.ours),
    );
}

#[test]
fn fsharp_fact_matrix_agrees() {
    let source = fsharp_matrix_source();
    let dll = compile_generated(Lang::FSharp, &source)
        .unwrap_or_else(|e| panic!("compile: {e}\n--- source ---\n{source}"));
    let agreed = assert_dll_projections_agree(&dll, ArgGroupObligation::ModulesCommit);
    let ours = &agreed.ours;

    // Absolute pins: agreement shows only that the two readers match, so each
    // fact is also checked to be *present* in the shape the source declares.
    assert_eq!(
        ours.auto_opens,
        [
            "Generated.Opened1",
            "Generated.Opened0",
            "Generated.Opened1"
        ],
        "the string-form assembly AutoOpens, in manifest order, duplicates kept; the \
         no-argument form and the impostor contribute nothing",
    );
    let (tycons, vals) = unlinked_osgn_slots(&dll);
    assert!(
        tycons > 0 && vals > 0,
        "the impostor no longer leaves an unlinked tycon and val slot ({tycons}, {vals}), so \
         the matrix no longer holds the projection of such a signature",
    );
    let unions: Vec<_> = all_entities(ours)
        .into_iter()
        .filter(|e| e.kind.ends_with("Union"))
        .collect();
    assert_eq!(unions.len(), 48, "the union matrix's every point projects");
    let with_cases = |cases: &[&str]| {
        unions
            .iter()
            .filter(|e| {
                e.union_cases
                    .as_ref()
                    .is_some_and(|cs| cs.iter().map(String::as_str).eq(cases.iter().copied()))
            })
            .count()
    };
    assert_eq!(
        with_cases(&["A", "B", "C"]),
        16,
        "a public representation lists its cases"
    );
    assert_eq!(
        with_cases(&[]),
        32,
        "a private or internal representation hides every case"
    );

    let literals = all_members(ours)
        .into_iter()
        .filter(|(_, m)| m.kind == "Field" && m.flags.contains("literal"))
        .count();
    // Public module literals of every non-decimal value (14), and the enum's
    // two cases.
    assert_eq!(
        literals, 16,
        "module literals and enum cases carry the literal flag"
    );

    let curried_module_members = all_members(ours)
        .into_iter()
        .filter(|(kind, m)| kind.ends_with("Module") && m.arg_groups.is_some_and(|g| g >= 2))
        .count();
    assert!(
        curried_module_members >= 8,
        "module functions and extension members commit curried counts; saw {curried_module_members}",
    );
    assert!(
        agreed
            .declines
            .iter()
            .any(|d| d.entity.ends_with("GroupHost") && d.member.starts_with("M2 ")),
        "a curried class member declines (no overlay covers type members), so the \
         obligation is exercised: {:#?}",
        agreed.declines,
    );
    assert!(
        properties_with_a_narrower_getter(ours) >= 4,
        "the F# matrix must exercise getters narrower than their property; saw {}",
        properties_with_a_narrower_getter(ours),
    );
}

/// How many tycon and val slots of `dll`'s host signature no declaration
/// links.
fn unlinked_osgn_slots(dll: &std::path::Path) -> (usize, usize) {
    let bytes = std::fs::read(dll).unwrap_or_else(|e| panic!("read {}: {e}", dll.display()));
    let view = Ecma335Assembly::parse(&bytes).expect("parse the DLL");
    let resources = view.fsharp_resources().expect("F# resources");
    let payload = |kinds: [ResourceKind; 2]| {
        resources
            .iter()
            .find(|r| kinds.contains(&r.kind))
            .map(|r| r.payload.as_slice())
    };
    let primary = payload([
        ResourceKind::SignatureData,
        ResourceKind::SignatureCompressedData,
    ])
    .expect("a signature");
    let b_stream = payload([
        ResourceKind::SignatureDataB,
        ResourceKind::SignatureCompressedDataB,
    ]);
    let ccu = unpickle_signature(primary, b_stream).expect("the signature decodes");
    let tycons = &ccu.tables.tycons;
    let vals = &ccu.tables.vals;
    (
        (0..tycons.len() as u32)
            .filter(|&i| tycons.get(i).is_err())
            .count(),
        (0..vals.len() as u32)
            .filter(|&i| vals.get(i).is_err())
            .count(),
    )
}

/// Where a library writes an attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Written {
    Neither,
    Signature,
    Source,
    Both,
}

impl Written {
    const ALL: [Written; 4] = [
        Written::Neither,
        Written::Signature,
        Written::Source,
        Written::Both,
    ];

    fn in_signature(self) -> bool {
        matches!(self, Written::Signature | Written::Both)
    }

    fn in_source(self) -> bool {
        matches!(self, Written::Source | Written::Both)
    }
}

/// The declarations that take the attributes: a label, the signature's lines
/// and the source's, with `@` for the declaration's name. A type whose
/// signature hides what it is isn't here, because `fcs-dump entities` can't
/// name its kind; `borzoi-sema`'s `assembly_entities_diff` has one.
const ATTRIBUTED: [(&str, &[&str], &[&str]); 8] = [
    (
        "Module",
        &["module @ =", "    val v: int"],
        &["module @ =", "    let v = 1"],
    ),
    (
        "Suffixed",
        &["module @ =", "    val v: int"],
        &["module @ =", "    let v = 1"],
    ),
    (
        "Union",
        &["type @ =", "    | A", "    | B"],
        &["type @ =", "    | A", "    | B"],
    ),
    ("Record", &["type @ = { X: int }"], &["type @ = { X: int }"]),
    (
        "Class",
        &["type @ =", "    new: unit -> @", "    static member S: int"],
        &["type @() =", "    static member S = 1"],
    ),
    (
        "Exception",
        &["exception @ of string"],
        &["exception @ of string"],
    ),
    ("Abbreviation", &["type @ = string"], &["type @ = string"]),
    (
        "ExceptionAlias",
        &["exception @ = System.Exception"],
        &["exception @ = System.Exception"],
    ),
];

/// Every declaration of [`ATTRIBUTED`], at the top of a namespace and inside a
/// module, crossed with where each of the two attributes is written: the
/// signature file, the source file, and for each declaration its path and
/// whether the signature writes `[<AutoOpen>]` and
/// `[<RequireQualifiedAccess>]`.
fn attributed_matrix() -> (String, String, Vec<(String, bool, bool)>) {
    let mut signature = String::from("namespace Attributed\n");
    let mut source = signature.clone();
    let mut expected = Vec::new();
    for nested in [false, true] {
        let indent = if nested { "    " } else { "" };
        if nested {
            signature.push_str("module Host =\n");
            source.push_str("module Host =\n");
        }
        for (label, in_signature, in_source) in ATTRIBUTED {
            for auto_open in Written::ALL {
                for rqa in Written::ALL {
                    let name = format!("{label}{}{auto_open:?}{rqa:?}", u8::from(nested));
                    for (text, lines, auto_open, rqa) in [
                        (
                            &mut signature,
                            in_signature,
                            auto_open.in_signature(),
                            rqa.in_signature(),
                        ),
                        (
                            &mut source,
                            in_source,
                            auto_open.in_source(),
                            rqa.in_source(),
                        ),
                    ] {
                        if label == "Suffixed" {
                            let _ = writeln!(text, "{indent}type {name} = class end");
                        }
                        if auto_open {
                            let _ = writeln!(text, "{indent}[<AutoOpen>]");
                        }
                        if rqa {
                            let _ = writeln!(text, "{indent}[<RequireQualifiedAccess>]");
                        }
                        for line in lines {
                            let _ = writeln!(text, "{indent}{}", line.replace('@', &name));
                        }
                    }
                    let host = if nested { "Host/" } else { "" };
                    let module = match label {
                        "Module" | "Suffixed" => "module ",
                        _ => "",
                    };
                    expected.push((
                        format!("{module}Attributed.{host}{name}"),
                        auto_open.in_signature(),
                        rqa.in_signature(),
                    ));
                }
            }
        }
    }
    (signature, source, expected)
}

/// Every declaration of `n` in [`attributed_matrix`]'s namespace, by its path,
/// with its kind and attributes. A module can share its name with a type, so
/// its path starts with `module`.
fn kinds_by_path(n: &NormalisedAssembly) -> BTreeMap<String, String> {
    fn walk(prefix: &str, es: &[NormalisedEntity], out: &mut BTreeMap<String, String>) {
        for e in es {
            let path = format!("{prefix}{}", e.fqn);
            walk(&format!("{path}/"), &e.nested_types, out);
            let path = match e.kind.ends_with("Module") {
                true => format!("module {path}"),
                false => path,
            };
            assert_eq!(out.insert(path.clone(), e.kind.clone()), None, "{path}");
        }
    }
    let mut out = BTreeMap::new();
    let attributed = |e: &&NormalisedEntity| e.fqn.starts_with("Attributed.");
    let entities: Vec<_> = n.entities.iter().filter(attributed).cloned().collect();
    walk("", &entities, &mut out);
    out
}

/// F# reads a declaration's attributes from the library's signature. The IL
/// also has those that only the source file writes.
///
/// The test compares only kinds and attributes. With a signature file the
/// readers disagree on two unrelated things: F# doesn't list a record's or a
/// union's `IEquatable`, and it gives an exception abbreviation a base type.
#[test]
fn a_signature_decides_auto_open_and_qualified_access() {
    let (signature, source, expected) = attributed_matrix();
    let dll = compile_generated_with_signature(&signature, &source, "")
        .unwrap_or_else(|e| panic!("compile: {e}\n--- signature ---\n{signature}"));
    let ours = projected_kinds(&dll);
    let fcs = kinds_by_path(&parse_fcs_dump(&invoke_fcs_dump("entities", &dll)));
    assert_kinds_agree(&ours, &fcs);
    // Two readers that both miss an attribute agree, so check them against
    // what the signature says too.
    assert_attributes_are(&ours, &expected);
}

/// An assembly built with `--staticlink` holds another library's types beside
/// its own, and both signatures. The reader uses only the assembly's own, and
/// its own declarations still go by that.
#[test]
fn a_signature_decides_them_beside_a_statically_linked_library() {
    let (mut signature, mut source, expected) = attributed_matrix();
    // The compiler links in only a library that the source uses.
    signature.push_str("module Linked =\n    val point: MiniLibFs.Point -> MiniLibFs.Point\n");
    source.push_str("module Linked =\n    let point (p: MiniLibFs.Point) = p\n");
    let flags = format!(
        "-r:{} --staticlink:MiniLibFs",
        ensure_minilib_fs_built().display()
    );
    let dll = compile_generated_with_signature(&signature, &source, &flags)
        .unwrap_or_else(|e| panic!("compile: {e}\n--- signature ---\n{signature}"));
    let bytes = std::fs::read(&dll).expect("read the DLL");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the DLL");
    let signatures = view
        .fsharp_resources()
        .expect("F# resources")
        .iter()
        .filter(|r| r.kind == ResourceKind::SignatureCompressedData)
        .count();
    assert_eq!(signatures, 2, "the library is linked in");
    // In such an assembly the reader doesn't know the F# name of a module
    // that shares its name with a type, only its compiled one.
    let ours = projected_kinds(&dll)
        .into_iter()
        .map(|(path, kind)| match path.strip_suffix("Module") {
            Some(name) => (name.to_string(), kind),
            None => (path, kind),
        })
        .collect();
    let fcs = kinds_by_path(&parse_fcs_dump(&invoke_fcs_dump("entities", &dll)));
    assert_kinds_agree(&ours, &fcs);
    assert_attributes_are(&ours, &expected);
}

/// Hold our reader's [`kinds_by_path`] to F#'s.
fn assert_kinds_agree(ours: &BTreeMap<String, String>, fcs: &BTreeMap<String, String>) {
    assert_eq!(
        ours.keys().collect::<Vec<_>>(),
        fcs.keys().collect::<Vec<_>>()
    );
    let wrong: Vec<String> = ours
        .iter()
        .filter(|(path, kind)| fcs[*path] != **kind)
        .map(|(path, kind)| format!("{path}: F# {:?}, ours {kind:?}", fcs[path]))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} wrong:\n{}",
        wrong.len(),
        ours.len(),
        wrong.join("\n")
    );
}

/// [`kinds_by_path`] of what our reader finds in `dll`.
fn projected_kinds(dll: &std::path::Path) -> BTreeMap<String, String> {
    let bytes = std::fs::read(dll).expect("read the DLL");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the DLL");
    let (ours, _) = normalise_view(&view).expect("project the DLL");
    kinds_by_path(&ours)
}

/// Check each `(path, [<AutoOpen>], [<RequireQualifiedAccess>])` of `expected`.
fn assert_attributes_are(kinds: &BTreeMap<String, String>, expected: &[(String, bool, bool)]) {
    for (path, auto_open, rqa) in expected {
        let kind = &kinds[path];
        let has = |flag: &str| kind.split(' ').any(|word| word == flag);
        assert_eq!(
            (has("auto_open"), has("require_qualified_access")),
            (*auto_open, *rqa),
            "{path}: {kind}"
        );
    }
}
