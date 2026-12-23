//! A closed, FCS-graded table of **the names inside a signature file**: the
//! constructs [`ROWS`] and [`HEADER_ROWS`] list, crossed with the places in
//! them that name a type or a type parameter, with FCS's answer and ours
//! pinned side by side.
//!
//! One project: an earlier file (`E.fs`, a type of another file), then for
//! each row ([`ROWS`]) its `.fsi` and the `.fs` it describes, and for the
//! rows that hold a union or an enum, a later file using it. The names a
//! row's files probe are marked `‹…›` in its templates: a type of the same
//! signature declared before and after the use, the earlier file's, a
//! referenced one, explicit and implicit type parameters, and a trailing
//! `when`. A row's `.fs` exports items of its own beside the signature's
//! where the plan asks for it.
//!
//! At each probe the manifest (`tests/manifests/signature_use_grid.txt`)
//! pins FCS's record (the label of the probe it names, which names its row,
//! or `ref` and the full name of a referenced entity; `resolved` only when
//! the site is free of errors) beside what the walk commits. A referenced
//! answer is graded from FCS's record and our resolution with
//! [`agrees`]. The FCS test holds the walk to certain-implies-exact and to
//! binder completeness; [`we_commit_only_what_the_manifest_says_fcs_does`]
//! reads the FCS column back without FCS, on the rows that name nothing
//! referenced.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::common::corpus_manifest::{check_manifest, manifest_path, regenerate};
use crate::common::use_grade::{
    Graded, OurVerdict, Site, grade_project_with_refs, our_verdict, resolve_sources,
};
use crate::common::{ensure_fsharp_core_dll, ensure_system_runtime_dll};
use crate::unmodelled_contributor_grid::{agrees, env_of};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, ResolvedProject};

/// The earlier file every row may name.
const EARLIER: &str = "module E\ntype Earlier = X\n";

/// A row: its id, its signature and implementation (after a `module {M}`
/// header, `{M}` the row's module), and an optional later file using it.
/// Probes are `‹…›` in any of the three.
struct RowSpec {
    id: &'static str,
    sig: &'static str,
    imp: &'static str,
    later: Option<&'static str>,
}

const ROWS: &[RowSpec] = &[
    RowSpec {
        id: "valExplicit",
        sig: "val id<‹'a›> : ‹'a› -> ‹'a›\n",
        imp: "let id x = x\n",
        later: None,
    },
    RowSpec {
        id: "valImplicit",
        sig: "val f : ‹'a› -> ‹'a› ‹list›\n",
        imp: "let f x = [x]\n",
        later: None,
    },
    RowSpec {
        id: "valImplicitTwoVals",
        sig: "val f : ‹'a› -> ‹'a›\nval g : ‹'a› -> ‹'b›\n",
        imp: "let f x = x\nlet g x = failwith \"\"\n",
        later: None,
    },
    RowSpec {
        id: "valTypes",
        sig: "type Before = B\nval g : ‹Before› -> ‹E.Earlier› -> ‹string› -> ‹int›\n",
        imp: "type Before = B\nlet g (_: Before) (_: E.Earlier) (_: string) = 0\n",
        later: None,
    },
    RowSpec {
        id: "valAfter",
        sig: "val va : ‹After› -> unit\ntype After = A\n",
        imp: "let va (_: After) = ()\ntype After = A\n",
        later: None,
    },
    RowSpec {
        id: "valWhen",
        sig: "val h : ‹'a› -> ‹'a› when ‹'a› : comparison\n",
        imp: "let h x = x\n",
        later: None,
    },
    RowSpec {
        id: "valExplicitWhen",
        sig: "val h<‹'a› when ‹'a› : equality> : ‹'a› -> ‹'a›\n",
        imp: "let h x = x\n",
        later: None,
    },
    RowSpec {
        id: "open",
        sig: "open E\nopen System\nval k : ‹Earlier› -> ‹IDisposable› -> int\n",
        imp: "open E\nopen System\nlet k (_: Earlier) (_: IDisposable) = 0\n",
        later: None,
    },
    RowSpec {
        id: "abstractSlots",
        sig: "type Before = B\n[<AbstractClass>]\ntype C =\n    new : unit -> ‹C›\n    abstract M<‹'b›> : ‹'b› -> ‹Before›\n    abstract N : ‹'c› -> ‹'c›\n    abstract P : ‹'c› -> ‹'d›\n",
        imp: "type Before = B\n[<AbstractClass>]\ntype C() =\n    abstract M<'b> : 'b -> Before\n    abstract N : 'c -> 'c\n    abstract P : 'c -> 'd\n",
        later: None,
    },
    RowSpec {
        id: "members",
        sig: "type Before = B\ntype D =\n    new : unit -> ‹D›\n    member M<‹'b›> : ‹'b› -> ‹Before›\n    member N : x: ‹'c› -> ‹E.Earlier›\n    static member S : ‹Before›\n",
        imp: "type Before = B\ntype D() =\n    member _.M<'b> (x: 'b) : Before = B\n    member _.N (x: 'c) : E.Earlier = E.X\n    static member S = B\n",
        later: None,
    },
    RowSpec {
        id: "typeHeader",
        sig: "type H<‹'t› when ‹'t› : equality> =\n    { F: ‹'t› }\n",
        imp: "type H<'t when 't : equality> =\n    { F: 't }\n",
        later: None,
    },
    RowSpec {
        id: "record",
        sig: "type Before = B\ntype Rec =\n    { A: ‹Before›\n      B: ‹E.Earlier›\n      C: ‹string› }\n",
        imp: "type Before = B\ntype Rec =\n    { A: Before\n      B: E.Earlier\n      C: string }\n",
        later: None,
    },
    RowSpec {
        id: "union",
        sig: "type Before = B\ntype U<‹'t›> =\n    | U1 of ‹'t›\n    | U2 of ‹Before› * ‹E.Earlier›\n",
        imp: "type Before = B\ntype U<'t> =\n    | U1 of 't\n    | U2 of Before * E.Earlier\nlet extra = 1\n",
        later: Some("let a = ‹{M}.U1› 1\nlet b = ‹{M}.extra›\nlet c : ‹{M}.U›<int> = ‹{M}.U1› 2\n"),
    },
    RowSpec {
        id: "enum",
        sig: "type En =\n    | One = 1\n    | Two = 2\n",
        imp: "type En =\n    | One = 1\n    | Two = 2\nlet extra = 1\n",
        later: Some("let a = ‹{M}.‹En›.One›\nlet b = ‹{M}.extra›\n"),
    },
    RowSpec {
        id: "abbreviation",
        sig: "type Before = B\ntype Ab<‹'t›> = ‹Before› * ‹'t› * ‹E.Earlier›\n",
        imp: "type Before = B\ntype Ab<'t> = Before * 't * E.Earlier\n",
        later: None,
    },
    RowSpec {
        id: "classValFields",
        sig: "type Before = B\ntype Cv =\n    new : unit -> ‹Cv›\n    val mutable F : ‹Before›\n    val G : ‹string›\n",
        imp: "type Before = B\ntype Cv =\n    val mutable F : Before\n    val G : string\n    new () = { F = B; G = \"\" }\n",
        later: None,
    },
    RowSpec {
        id: "delegate",
        sig: "type Before = B\ntype Dg<‹'t›> = delegate of ‹'t› * ‹Before› -> ‹E.Earlier›\n",
        imp: "type Before = B\ntype Dg<'t> = delegate of 't * Before -> E.Earlier\n",
        later: None,
    },
    RowSpec {
        id: "exception",
        sig: "type Before = B\nexception Ex of ‹Before› * ‹E.Earlier›\n",
        imp: "type Before = B\nexception Ex of Before * E.Earlier\n",
        later: None,
    },
    RowSpec {
        id: "inheritInterface",
        sig: "type Ih =\n    inherit ‹System.Exception›\n    interface ‹System.IDisposable›\n    new : unit -> ‹Ih›\n",
        imp: "type Ih() =\n    inherit System.Exception()\n    interface System.IDisposable with\n        member _.Dispose() = ()\n",
        later: None,
    },
    RowSpec {
        id: "attribute",
        sig: "type Before = B\n[<‹System.Obsolete›(\"x\")>]\nval old : ‹Before›\n",
        imp: "type Before = B\n[<System.Obsolete(\"x\")>]\nlet old = B\n",
        later: None,
    },
    RowSpec {
        id: "nestedModule",
        sig: "type Before = B\nmodule Inner =\n    type T = T\n    val v : ‹T›\n    val w : ‹Before›\n    val x : ‹'a› -> ‹'a›\n",
        imp: "type Before = B\nmodule Inner =\n    type T = T\n    let v = T\n    let w = B\n    let x y = y\n",
        later: None,
    },
    RowSpec {
        id: "recursiveGroup",
        sig: "type A =\n    | A1 of ‹B›\nand B =\n    | B1 of ‹A› option\n",
        imp: "type A =\n    | A1 of B\nand B =\n    | B1 of A option\n",
        later: None,
    },
    RowSpec {
        id: "unionNamesLater",
        sig: "type U =\n    | U1 of ‹Later›\ntype Later = L\n",
        imp: "type U =\n    | U1 of Later\ntype Later = L\n",
        later: None,
    },
    RowSpec {
        id: "memberWhen",
        sig: "type D =\n    new : unit -> D\n    member M : ‹'c› -> ‹'c› when ‹'c› : comparison\n",
        imp: "type D() =\n    member _.M (x: 'c) = x\n",
        later: None,
    },
    RowSpec {
        id: "attributeShort",
        sig: "open System\n[<‹Obsolete›(\"x\")>]\nval old : int\n",
        imp: "open System\n[<Obsolete(\"x\")>]\nlet old = 0\n",
        later: None,
    },
    RowSpec {
        id: "valSrtp",
        sig: "val inline z<‹^a› when ‹^a› : (static member Zero : ‹^a›)> : unit -> ‹^a›\n",
        imp: "let inline z< ^a when ^a : (static member Zero : ^a)> () : ^a =\n    (^a : (static member Zero : ^a) ())\n",
        later: None,
    },
    RowSpec {
        id: "valNew",
        sig: "val mk<‹'a› when ‹'a› : (new : unit -> ‹'a›)> : unit -> ‹'a›\n",
        imp: "let mk<'a when 'a : (new : unit -> 'a)> () = new 'a ()\n",
        later: None,
    },
    RowSpec {
        id: "memberListCollision",
        sig: "type T<‹'a›> =\n    new : unit -> T<‹'a›>\n    member M<‹'a›> : ‹'a› -> ‹'a›\n",
        imp: "type T<'a>() =\n    member _.M<'a> (x: 'a) = x\n",
        later: None,
    },
    RowSpec {
        id: "augmentation",
        sig: "type T<‹'a›> =\n    { F: ‹'a› }\ntype T<‹'b›> with\n    member G : ‹'b›\n",
        imp: "type T<'a> =\n    { F: 'a }\ntype T<'b> with\n    member x.G : 'b = x.F\n",
        later: None,
    },
    RowSpec {
        id: "nestedModuleExplicit",
        sig: "module Inner =\n    val g<‹'a›> : ‹'a› -> ‹'a›\n    module Deeper =\n        val h<‹'a›> : ‹'a› -> ‹'a›\n",
        imp: "module Inner =\n    let g x = x\n    module Deeper =\n        let h x = x\n",
        later: None,
    },
    RowSpec {
        id: "propertyList",
        sig: "type Pr =\n    new : unit -> Pr\n    member P<‹'a›> : ‹'a›\n",
        imp: "type Pr() =\n    member _.P<'a> : 'a = failwith \"\"\n",
        later: None,
    },
    RowSpec {
        id: "measureList",
        sig: "val g<[<Measure>] ‹'u›> : ‹'u› -> ‹'u›\n",
        imp: "let g x = x\n",
        later: None,
    },
    RowSpec {
        id: "afterMissingType",
        sig: "val f<‹'a›> : Missing -> ‹'a›\n",
        imp: "let f x = x\n",
        later: None,
    },
    RowSpec {
        id: "undeclaredBeside",
        sig: "val f<‹'a›> : ‹'b› -> ‹'a›\n",
        imp: "let f x = x\n",
        later: None,
    },
    RowSpec {
        id: "listOfVariable",
        sig: "val f<‹'a›> : ‹'a› list -> ‹'a›\n",
        imp: "let f (x: 'a list) = List.head x\n",
        later: None,
    },
    RowSpec {
        id: "clauseUndeclared",
        sig: "val f<‹'a› when ‹'b› : equality> : ‹'a› -> ‹'a›\n",
        imp: "let f x = x\n",
        later: None,
    },
    RowSpec {
        id: "clauseConflict",
        sig: "val f<‹'a› when ‹'a› : struct and ‹'a› : not struct> : ‹'a› -> ‹'a›\n",
        imp: "let f x = x\n",
        later: None,
    },
    RowSpec {
        id: "headerDuplicate",
        sig: "type Dup<‹'a›, ‹'a›> =\n    { F: ‹'a› }\n",
        imp: "type Dup<'a, 'a> =\n    { F: 'a }\n",
        later: None,
    },
    RowSpec {
        id: "bodylessType",
        sig: "type Opaque<‹'a›>\nval o : Opaque<int>\n",
        imp: "type Opaque<'a> = O of 'a\nlet o = O 1\n",
        later: None,
    },
    RowSpec {
        id: "augmentationMemberList",
        sig: "type T<‹'a›> =\n    { F: ‹'a› }\ntype T<‹'b›> with\n    member G<‹'a›> : ‹'a› -> ‹'a›\n",
        imp: "type T<'a> =\n    { F: 'a }\ntype T<'b> with\n    member x.G<'a> (y: 'a) : 'a = y\n",
        later: None,
    },
    RowSpec {
        id: "intersectionList",
        sig: "val f<‹'t› & #seq<int>> : ‹'t› -> ‹'t›\n",
        imp: "let f (x: 't) = x\n",
        later: None,
    },
    RowSpec {
        id: "literalValue",
        sig: "[<Literal>]\nval x<‹'a›> : int = sizeof<‹'a›>\n",
        imp: "[<Literal>]\nlet x = 4\n",
        later: None,
    },
];

/// Rows that need a header of their own: `(id, signature, implementation)`,
/// whole files with probes marked.
const HEADER_ROWS: &[(&str, &str, &str)] = &[
    (
        "namespaceHeader",
        "namespace ‹Ns›.‹Deep›\ntype X = X\nmodule M =\n    val x : ‹X›\n",
        "namespace Ns.Deep\ntype X = X\nmodule M =\n    let x = X\n",
    ),
    (
        "valInNamespace",
        "namespace NsVal\nval f<‹'a›> : ‹'a› -> ‹'a›\n",
        "namespace NsVal\n",
    ),
    (
        "moduleHeader",
        "module ‹Mh›.‹Inner›\nval x : ‹int›\n",
        "module Mh.Inner\nlet x = 0\n",
    ),
];

/// One file of the project, its text with the probe marks removed, and its
/// probes as byte ranges.
struct Written {
    name: String,
    text: String,
    probes: Vec<(usize, usize)>,
}

/// Remove the `‹…›` marks from `marked`, returning the text and the range
/// of each marked span, in order of their starts. Marks nest: FCS records a
/// qualified name over its whole path, and each qualifier naming an entity
/// over its own segment.
fn unmark(marked: &str) -> (String, Vec<(usize, usize)>) {
    let mut text = String::new();
    let mut probes = Vec::new();
    let mut open = Vec::new();
    for c in marked.chars() {
        match c {
            '‹' => open.push(text.len()),
            '›' => probes.push((open.pop().expect("balanced marks"), text.len())),
            c => text.push(c),
        }
    }
    assert!(open.is_empty(), "balanced marks in {marked:?}");
    probes.sort_unstable();
    (text, probes)
}

/// Every file of the project, in Compile order, each with the row it
/// belongs to (`None` for the earlier file).
fn files() -> Vec<(Option<&'static str>, Written)> {
    let mut out = vec![(
        None,
        Written {
            name: "E.fs".into(),
            text: EARLIER.into(),
            probes: Vec::new(),
        },
    )];
    let mut push = |row: &'static str, name: String, marked: &str| {
        let (text, probes) = unmark(marked);
        out.push((Some(row), Written { name, text, probes }));
    };
    for (n, row) in ROWS.iter().enumerate() {
        let m = format!("S{n:02}");
        push(
            row.id,
            format!("{m}.fsi"),
            &format!("module {m}\n{}", row.sig),
        );
        push(
            row.id,
            format!("{m}.fs"),
            &format!("module {m}\n{}", row.imp),
        );
        if let Some(later) = row.later {
            push(
                row.id,
                format!("{m}Use.fs"),
                &format!("module {m}Use\n{}", later.replace("{M}", &m)),
            );
        }
    }
    for (n, (id, sig, imp)) in HEADER_ROWS.iter().enumerate() {
        push(id, format!("H{n:02}.fsi"), sig);
        push(id, format!("H{n:02}.fs"), imp);
    }
    out
}

/// The project's sources and probe sites, labelled `{row}/{k}` by their
/// order in the row.
fn project() -> (Vec<(String, String)>, Vec<Site>) {
    let mut sources = Vec::new();
    let mut sites = Vec::new();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (i, (row, w)) in files().into_iter().enumerate() {
        // FCS's every error in the file, pinned whether or not it touches
        // a probe: a site over the whole file.
        sites.push(Site {
            file: i,
            range: TextRange::new(0.into(), u32::try_from(w.text.len()).unwrap().into()),
            label: format!("file/{}", w.name),
        });
        if let Some(row) = row {
            for (s, e) in &w.probes {
                let k = counts.entry(row).or_default();
                sites.push(Site {
                    file: i,
                    range: TextRange::new(
                        u32::try_from(*s).unwrap().into(),
                        u32::try_from(*e).unwrap().into(),
                    ),
                    label: format!("{row}/{k}"),
                });
                *k += 1;
            }
        }
        sources.push((w.name, w.text));
    }
    (sources, sites)
}

/// A declaration in the project, named by the label of the probe at its
/// range, or by its file name and byte range otherwise.
fn target(sources: &[(String, String)], sites: &[Site], file: usize, range: TextRange) -> String {
    sites
        .iter()
        .find(|s| s.file == file && s.range == range)
        .map_or_else(
            || {
                format!(
                    "{}@{}..{}",
                    sources[file].0,
                    u32::from(range.start()),
                    u32::from(range.end())
                )
            },
            |s| s.label.clone(),
        )
}

/// What the walk commits at `site`, read without FCS: an in-project target,
/// a referenced answer, or a decline.
fn ours_in_project(
    proj: &ResolvedProject,
    sources: &[(String, String)],
    sites: &[Site],
    site: &Site,
) -> String {
    match our_verdict(proj, site) {
        (OurVerdict::Committed(f, r), _) => format!("commit {}", target(sources, sites, f, r)),
        (OurVerdict::Declined, Some(res)) if is_referenced(res) => "commit ref".into(),
        (OurVerdict::Declined, _) => "decline".into(),
    }
}

fn is_referenced(res: borzoi_sema::Resolution) -> bool {
    use borzoi_sema::Resolution;
    matches!(
        res,
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
    )
}

/// What FCS says at a site: its record's target, `ref` and a full name for a
/// referenced one; `resolved` when the site is free of errors.
fn fcs_column(g: &Graded, sources: &[(String, String)], sites: &[Site]) -> String {
    let record = match (&g.record, &g.record_use) {
        (Some((f, r)), _) => target(sources, sites, *f, *r),
        (None, Some(u)) => format!("ref {}", u.full_name.as_deref().unwrap_or("?")),
        (None, None) => String::new(),
    };
    match (record.is_empty(), g.errors.is_empty()) {
        (false, true) => format!("resolved {record}"),
        (false, false) => format!("errors {:?} record {record}", g.errors),
        (true, true) => "unrecorded".into(),
        (true, false) => format!("errors {:?}", g.errors),
    }
}

const NAME: &str = "signature_use_grid";

fn env() -> AssemblyEnv {
    let runtime = ensure_system_runtime_dll();
    let netstandard = runtime.parent().expect("ref dir").join("netstandard.dll");
    let fsharp_core = ensure_fsharp_core_dll();
    env_of(&[&fsharp_core, &runtime, &netstandard])
}

#[test]
fn signature_names_agree_with_fcs() {
    let (sources, sites) = project();
    let borrowed: Vec<(&str, String)> = sources
        .iter()
        .map(|(n, s)| (n.as_str(), s.clone()))
        .collect();
    let env = env();
    let graded = grade_project_with_refs("sig_uses", &borrowed, &sites, &[], &env, &[]);
    let mut failures: Vec<String> = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    for (g, site) in graded.sites.iter().zip(&sites) {
        let ours = match (&g.ours, g.resolution) {
            (OurVerdict::Committed(f, r), _) => {
                let t = target(&sources, &sites, *f, *r);
                if g.record != Some((*f, *r)) || !g.errors.is_empty() {
                    failures.push(format!(
                        "[{}] we commit {t}; FCS {:?} (errors {:?})",
                        g.label, g.record, g.errors
                    ));
                }
                format!("commit {t}")
            }
            (OurVerdict::Declined, Some(res)) if is_referenced(res) => {
                let good = g.errors.is_empty()
                    && g.record_use.as_ref().is_some_and(|u| {
                        agrees(&env, &graded.proj, &graded.paths, site.file, res, u)
                    });
                if !good {
                    failures.push(format!(
                        "[{}] we commit {res:?}; FCS {:?} (errors {:?})",
                        g.label,
                        g.record_use.as_ref().and_then(|u| u.full_name.clone()),
                        g.errors
                    ));
                }
                "commit ref".into()
            }
            (OurVerdict::Declined, _) => "decline".into(),
        };
        entries.push(format!(
            "{}\tfcs {} | ours {ours}",
            g.label,
            fcs_column(g, &sources, &sites)
        ));
    }
    failures.extend(graded.completeness_failures.iter().cloned());
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        NAME,
        &manifest,
        &regenerate("signature_use_grid::signature_names_agree_with_fcs"),
    );
}

/// The manifest's FCS column, read back without FCS, on every site FCS does
/// not answer into a referenced assembly: wherever the walk commits, the
/// column must say FCS resolves the site, cleanly, to the same declaration.
#[test]
fn we_commit_only_what_the_manifest_says_fcs_does() {
    let (sources, sites) = project();
    let borrowed: Vec<(&str, String)> = sources
        .iter()
        .map(|(n, s)| (n.as_str(), s.clone()))
        .collect();
    let disk: Vec<PathBuf> = sources.iter().map(|(n, _)| PathBuf::from(n)).collect();
    let proj = resolve_sources(&borrowed, &disk, &AssemblyEnv::default());
    let text = std::fs::read_to_string(manifest_path(NAME)).expect("read the manifest");
    let fcs_of: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (label, rest) = l.split_once('\t')?;
            let fcs = rest.strip_prefix("fcs ")?.split(" | ours ").next()?;
            Some((label, fcs))
        })
        .collect();
    let mut failures = Vec::new();
    let mut graded = 0;
    for site in &sites {
        let Some(fcs) = fcs_of.get(site.label.as_str()) else {
            failures.push(format!("[{}] has no line in the manifest", site.label));
            continue;
        };
        // A site FCS answers into a referenced assembly, which this test
        // reads none of; a whole-file site names nothing.
        if fcs.contains("ref ") {
            continue;
        }
        if site.label.starts_with("file/") {
            continue;
        }
        graded += 1;
        let ours = ours_in_project(&proj, &sources, &sites, site);
        if let Some(committed) = ours.strip_prefix("commit ")
            && fcs.strip_prefix("resolved ") != Some(committed)
        {
            failures.push(format!("[{}] we {ours}; FCS: {fcs}", site.label));
        }
    }
    assert!(graded > 0, "every site names something referenced");
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}
