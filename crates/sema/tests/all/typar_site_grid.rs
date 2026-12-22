//! A closed, FCS-graded table of **where a type parameter is declared and
//! used**, with FCS's declaration and ours pinned side by side.
//!
//! Each row is one file of one project (so a row's errors stay in its
//! file), and every type-variable occurrence in it (`'a`, `^a`) is a probe.
//! Two families:
//!
//! - [`EXPLICIT_FORMS`] × [`CONSTRAINTS`]: an explicit list on a type, a
//!   module `let`, a local `let`, a member, an abstract slot, and an
//!   intrinsic augmentation that repeats the list or renames its parameter,
//!   each with every constraint form a `when` clause can hold.
//! - [`IMPLICIT_ROWS`]: a type variable with no explicit list, in each
//!   shape of a binding head FCS reads differently: curried, tupled and
//!   typed arguments, a tuple inside a tuple, a typed or doubly
//!   parenthesised tuple, a typed pattern inside a typed pattern, a return
//!   type, a complex pattern before a simple one, an attribute argument
//!   spelling the variable, an unresolved or wrong-arity type name before,
//!   around and after it, a trailing `when`, `let rec` and `and` groups,
//!   `module rec` and `namespace rec`, a class `let`, a member, and a local
//!   `let` reusing an outer name.
//!
//! At each probe the manifest (`tests/manifests/typar_site_grid.txt`) pins
//! FCS's record (the probe of the same row it names, `resolved` only when
//! the site is free of errors) and whether FCS declares a type parameter
//! there, beside what the walk commits and whether it interns or declines
//! a binder there. The FCS test holds the walk to certain-implies-exact
//! and to binder completeness and checks the manifest;
//! [`we_commit_only_what_the_manifest_says_fcs_does`] reads the FCS column
//! back without FCS, so it runs everywhere.

use std::path::PathBuf;

use crate::common::corpus_manifest::{check_manifest, manifest_path, regenerate};
use crate::common::use_grade::{
    FcsVerdict, Graded, OurVerdict, Site, grade_project, is_wrong, our_verdict, resolve_sources,
};
use crate::common::{ensure_fsharp_core_dll, ensure_system_runtime_dll};
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, ResolvedProject};

/// A binding form with an explicit list. `{L}` is the list's text, `{R}` the
/// renamed list of an augmentation, `{V}` the parameter as the list spells
/// it.
const EXPLICIT_FORMS: &[(&str, &str)] = &[
    ("type", "type T<{L}> =\n    { F: {V} }\n"),
    (
        "moduleLet",
        "let inline f<{L}> (x: {V}) : {V} = id<{V}> x\n",
    ),
    (
        "localLet",
        "let outer () =\n    let inline f<{L}> (x: {V}) : {V} = id<{V}> x\n    ()\n",
    ),
    (
        "member",
        "type C() =\n    member inline _.M<{L}> (x: {V}) : {V} = id<{V}> x\n",
    ),
    (
        "abstractSlot",
        "[<AbstractClass>]\ntype C() =\n    abstract M<{L}> : {V} -> {V}\n",
    ),
    (
        "augmentationSame",
        "type T<{L}> =\n    { F: {V} }\ntype T<{L}> with\n    member x.G : {V} = x.F\n",
    ),
    (
        "objectExpressionMember",
        "type J =\n    abstract M<{L}> : {V} -> {V}\nlet o =\n    { new J with\n        member _.M<{L}> (x: {V}) : {V} = x }\n",
    ),
    (
        "interfaceMember",
        "type J =\n    abstract M<{L}> : {V} -> {V}\ntype C() =\n    interface J with\n        member _.M<{L}> (x: {V}) : {V} = x\n",
    ),
    (
        "classLet",
        "type C() =\n    let f<{L}> (x: {V}) : {V} = x\n    member _.P = 1\n",
    ),
    (
        "letRecAnd",
        "let rec inline f<{L}> (x: {V}) : {V} = g x\nand inline g<{L}> (y: {V}) : {V} = y\n",
    ),
    (
        "optionalExtension",
        "type System.Collections.Generic.List<{L}> with\n    member x.M = 1\n",
    ),
    (
        "augmentationRenamed",
        "type T<{L}> =\n    { F: {V} }\ntype T<{R}> with\n    member x.G : {W} = x.F\n",
    ),
];

/// A constraint form: its tag, the parameter, and the list (`{V}` is the
/// parameter).
const CONSTRAINTS: &[(&str, &str, &str)] = &[
    ("none", "'a", "{V}"),
    ("comparison", "'a", "{V} when {V} : comparison"),
    ("equality", "'a", "{V} when {V} : equality"),
    ("null", "'a", "{V} when {V} : null"),
    ("struct", "'a", "{V} when {V} : struct"),
    ("notStruct", "'a", "{V} when {V} : not struct"),
    ("unmanaged", "'a", "{V} when {V} : unmanaged"),
    ("subtype", "'a", "{V} when {V} :> I"),
    ("subtypeOfOther", "'a", "{V}, 'z when 'z :> seq<{V}>"),
    ("defaultCtor", "'a", "{V} when {V} : (new : unit -> {V})"),
    ("enum", "'a", "{V} when {V} : enum<K>"),
    ("delegate", "'a", "{V} when {V} : delegate<K, unit>"),
    ("member", "^a", "{V} when {V} : (static member Zero : {V})"),
    ("and", "'a", "{V} when {V} : comparison and {V} : null"),
    ("notNull", "'a", "{V} when {V} : not null"),
    ("selfConstraint", "'a", "{V} when G<{V}>"),
    (
        "memberOr",
        "^a",
        "{V}, ^z when ({V} or ^z) : (static member Zero : {V})",
    ),
];

/// Rows with no explicit list: `(id, source)`, each after the row's header.
const IMPLICIT_ROWS: &[(&str, &str)] = &[
    ("curried", "let f (x: 'a) (y: 'a) = x\n"),
    ("tupled", "let f (x: 'a, y: 'a) = x\n"),
    (
        "typedArgument",
        "let f (x: 'a list) (y: 'b option) = (x, y)\n",
    ),
    ("tupleInTuple", "let f ((x: 'a, y: K), z: 'a) = z\n"),
    ("typedTuple", "let f ((x, y): 'a * 'a) = x\n"),
    ("doubleParenTuple", "let f ((x: 'a, y: 'a)) = x\n"),
    ("typedInTyped", "let f ((x: 'a) : 'a) = x\n"),
    ("returnType", "let f (x: 'a) : 'a = x\n"),
    ("returnTypeOnly", "let f x : 'a list = [x]\n"),
    ("valueReturnType", "let v : 'a list = []\n"),
    ("bodyUse", "let f (x: 'a) = (Unchecked.defaultof<'a>, x)\n"),
    ("complexBeforeSimple", "let f (Some (x: 'a)) (y: 'a) = y\n"),
    (
        "attributeArgument",
        "let f ([<System.ComponentModel.TypeConverter(typeof<'a list>)>] x: 'a) = x\n",
    ),
    (
        "wrongArityBefore",
        "let f (x: option<K, K>) (y: 'a) (z: 'a) = z\n",
    ),
    ("unresolvedBefore", "let f (x: Nope) (y: 'a) (z: 'a) = z\n"),
    ("unresolvedAround", "let f (x: Nope<'a>) (y: 'a) = y\n"),
    ("unresolvedAfter", "let f (y: 'a) (x: Nope) (z: 'a) = z\n"),
    (
        "unresolvedSameAnnotation",
        "let f (y: 'a * Nope) (z: 'a) = z\n",
    ),
    ("wrongArityAround", "let f (x: option<'a, K>) (y: 'a) = y\n"),
    ("wrongArityAfter", "let f (y: 'a) (x: option) (z: 'a) = z\n"),
    (
        "trailingWhen",
        "let f (x: 'a when 'a : comparison) (y: 'a) = y\n",
    ),
    ("letRec", "let rec f (x: 'a) : 'a = f x\n"),
    ("andGroup", "let rec f (x: 'a) = g x\nand g (y: 'a) = y\n"),
    (
        "class",
        "type C() =\n    let f (x: 'a) : 'a = x\n    member _.M = f 1\n",
    ),
    ("member", "type C() =\n    member _.M (x: 'a) : 'a = x\n"),
    (
        "localReuse",
        "let outer (x: 'a) =\n    let inner (y: 'a) (z: 'b) : 'b = z\n    inner x 1\n",
    ),
    (
        "localFresh",
        "let outer () =\n    let inner (y: 'a) : 'a = y\n    inner 1\n",
    ),
    (
        "explicitThenImplicit",
        "let f<'a> (x: 'a) (y: 'b) = (x, y)\n",
    ),
    ("bodyLambda", "let f (x: 'a) = fun (y: 'a) -> (x, y)\n"),
    (
        "bodyLambdaAgainstReturn",
        "let f (x: 'a) : 'a -> 'a = fun (y: 'a) -> y\n",
    ),
    (
        "bodyLambdaRenamedAgainstReturn",
        "let f (x: 'a) : 'a -> 'a = fun (y: 'b) -> y\n",
    ),
    ("valueLambda", "let id : 'a -> 'a = fun (x: 'a) -> x\n"),
    ("bodyTypedExpr", "let f (x: 'a) = (x : 'a)\n"),
    (
        "bodyMatch",
        "let f (x: 'a option) (d: 'a) =\n    match x with\n    | Some (v: 'a) -> v\n    | None -> d\n",
    ),
    (
        "bodyObjectExpression",
        "type J<'t> =\n    abstract M : 't -> 't\nlet f (x: 'a) =\n    { new J<'a> with\n        member _.M (y: 'a) = y }\n",
    ),
    (
        "bodyNestedExplicit",
        "let f (x: 'a) =\n    let g<'a> (y: 'a) = y\n    g x\n",
    ),
    (
        "bodyNestedWhen",
        "let f (x: 'a) =\n    let g (y: 'a when 'a : equality) = y\n    g x\n",
    ),
    (
        "bodyAttribute",
        "let f (x: 'a) =\n    let g ([<System.ComponentModel.TypeConverter(typeof<'a>)>] y: 'a) = y\n    g x\n",
    ),
    ("hatSigil", "let inline f (x: ^a) (y: ^a) = x\n"),
    ("mixedSigil", "let inline f (x: ^a) (y: 'a) = x\n"),
    ("twoNames", "let f (x: 'a) (y: 'b) : 'b * 'a = (y, x)\n"),
    ("wildcardArgument", "let f (_: 'a) (y: 'a) = y\n"),
    ("parenName", "let f ((x): 'a) (y: 'a) = y\n"),
    ("unitThenTyped", "let f () (x: 'a) : 'a = x\n"),
    ("valueAnnotatedHead", "let (v: 'a list) = []\n"),
    (
        "functionTypedArgument",
        "let f (g: 'a -> 'b) (x: 'a) : 'b = g x\n",
    ),
    ("privateHead", "let private f (x: 'a) : 'a = x\n"),
];

/// Rows that need a header of their own: `(id, whole file)`.
const HEADER_ROWS: &[(&str, &str)] = &[
    (
        "moduleRec",
        "module rec R_moduleRec\ntype K = K\nlet f (x: 'a) : 'a = x\n",
    ),
    (
        "namespaceRec",
        "namespace rec N_namespaceRec\ntype K = K\nmodule M =\n    let f (x: 'a) : 'a = x\n",
    ),
];

/// A row: its id, its whole file, and where the part after the shared
/// header starts (the probes are there).
struct Row {
    id: String,
    text: String,
    body_start: usize,
}

fn rows() -> Vec<Row> {
    let mut out = Vec::new();
    for (form, template) in EXPLICIT_FORMS {
        for (tag, var, list) in CONSTRAINTS {
            // An object expression's member cannot be inline, so an SRTP
            // constraint there is an error about the member, not its names.
            if *form == "objectExpressionMember" && var.starts_with('^') {
                continue;
            }
            let renamed_var = if var.starts_with('^') { "^b" } else { "'b" };
            let l = list.replace("{V}", var);
            let r = list.replace("{V}", renamed_var);
            let body = template
                .replace("{L}", &l)
                .replace("{R}", &r)
                .replace("{W}", renamed_var)
                .replace("{V}", var);
            out.push(Row {
                id: format!("explicit/{form}/{tag}"),
                text: body,
                body_start: 0,
            });
        }
    }
    for (id, body) in IMPLICIT_ROWS {
        out.push(Row {
            id: format!("implicit/{id}"),
            text: (*body).to_string(),
            body_start: 0,
        });
    }
    out.into_iter()
        .enumerate()
        .map(|(n, row)| {
            let header = format!(
                "module R{n:03}\ntype K = K\ntype I = interface end\ntype G<'t> = interface end\n"
            );
            Row {
                body_start: header.len(),
                text: header + &row.text,
                id: row.id,
            }
        })
        .chain(HEADER_ROWS.iter().map(|(id, text)| Row {
            id: format!("implicit/{id}"),
            text: (*text).to_string(),
            body_start: 0,
        }))
        .collect()
}

/// Every type-variable occurrence in `text`: a `'` or `^` directly followed
/// by an identifier, not itself following an identifier character.
fn typar_ranges(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let sigil = bytes[i] == b'\'' || bytes[i] == b'^';
        let after_ident = i > 0 && (ident(bytes[i - 1]) || bytes[i - 1] == b'\'');
        if sigil && !after_ident && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            let mut j = i + 1;
            while j < bytes.len() && ident(bytes[j]) {
                j += 1;
            }
            out.push((i, j));
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// The project: one file per row, and a site at each type variable,
/// labelled `{row}/{k}` by its index in the row.
fn project() -> (Vec<(String, String)>, Vec<Site>) {
    let mut files = Vec::new();
    let mut sites = Vec::new();
    for (n, row) in rows().into_iter().enumerate() {
        let in_body = typar_ranges(&row.text)
            .into_iter()
            .filter(|(s, _)| *s >= row.body_start);
        for (k, (s, e)) in in_body.enumerate() {
            sites.push(Site {
                file: n,
                range: TextRange::new(
                    u32::try_from(s).unwrap().into(),
                    u32::try_from(e).unwrap().into(),
                ),
                label: format!("{}/{k}", row.id),
            });
        }
        files.push((format!("R{n:03}.fs"), row.text));
    }
    (files, sites)
}

/// A declaration, named by the label of the probe at its range (which names
/// its row, so its file), or by its file and byte range otherwise.
fn target(sites: &[Site], file: usize, range: TextRange) -> String {
    sites
        .iter()
        .find(|s| s.file == file && s.range == range)
        .map_or_else(
            || {
                let row = sites
                    .iter()
                    .find(|s| s.file == file)
                    .and_then(|s| s.label.rsplit_once('/'))
                    .map_or_else(|| format!("file{file}"), |(row, _)| row.to_string());
                format!(
                    "{row}@{}..{}",
                    u32::from(range.start()),
                    u32::from(range.end())
                )
            },
            |s| s.label.clone(),
        )
}

/// What the walk says at a site: the target it commits, and whether it
/// interns or declines a binder there.
fn ours_column(proj: &ResolvedProject, sites: &[Site], site: &Site) -> String {
    let answer = match our_verdict(proj, site).0 {
        OurVerdict::Committed(f, r) => format!("commit {}", target(sites, f, r)),
        OurVerdict::Declined => "decline".to_string(),
    };
    let rf = proj.file(site.file);
    let binder = if rf.defs().any(|d| d.range == site.range) {
        " interns"
    } else if rf.opaque_binders().contains(&site.range) {
        " opaque"
    } else if rf.in_opaque_region(site.range) {
        " region"
    } else {
        ""
    };
    format!("{answer}{binder}")
}

/// What FCS says at a site: its record's target (`resolved` when the site
/// is free of errors), and whether it declares a type parameter there.
fn fcs_column(g: &Graded, sites: &[Site], binds: bool) -> String {
    let record = match (&g.record, g.errors.is_empty()) {
        (Some((f, r)), true) => format!("resolved {}", target(sites, *f, *r)),
        (Some((f, r)), false) => format!("errors {:?} record {}", g.errors, target(sites, *f, *r)),
        (None, true) => "unrecorded".to_string(),
        (None, false) => format!("errors {:?}", g.errors),
    };
    let binder = if binds { " declares" } else { "" };
    format!("{record}{binder}")
}

const NAME: &str = "typar_site_grid";

fn disk(files: &[(String, String)]) -> Vec<PathBuf> {
    files.iter().map(|(n, _)| PathBuf::from(n)).collect()
}

#[test]
fn type_parameter_sites_agree_with_fcs() {
    let (files, sites) = project();
    let borrowed: Vec<(&str, String)> =
        files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let graded = grade_project(
        "typar_sites",
        &borrowed,
        &sites,
        &sites,
        &AssemblyEnv::default(),
    );
    let mut failures: Vec<String> = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    for ((g, b), site) in graded.sites.iter().zip(&graded.binders).zip(&sites) {
        if is_wrong(g) {
            failures.push(format!(
                "[{}] FCS {:?} (errors {:?}) | we gave {:?}",
                g.label, g.fcs, g.errors, g.ours
            ));
        }
        let resolves_to_itself = matches!(
            g.fcs,
            FcsVerdict::Resolved(f, r) | FcsVerdict::FreshBinder(f, r)
                if (f, r) == (site.file, site.range)
        );
        if b.walk_interns && !b.fcs_binds && !resolves_to_itself {
            failures.push(format!(
                "[{}] the walk interns a binder FCS does not declare",
                g.label
            ));
        }
        entries.push(format!(
            "{}\tfcs {} | ours {}",
            g.label,
            fcs_column(g, &sites, b.fcs_binds),
            ours_column(&graded.proj, &sites, site)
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
        &regenerate("typar_site_grid::type_parameter_sites_agree_with_fcs"),
    );
}

/// The manifest's FCS column, read back without FCS: wherever the walk
/// commits, the column must say FCS resolves the site, cleanly, to the
/// same declaration; wherever it interns a binder, FCS must declare one
/// there or resolve the site to itself.
#[test]
fn we_commit_only_what_the_manifest_says_fcs_does() {
    let (files, sites) = project();
    let borrowed: Vec<(&str, String)> =
        files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let proj = resolve_sources(&borrowed, &disk(&files), &AssemblyEnv::default());
    let text = std::fs::read_to_string(manifest_path(NAME)).expect("read the manifest");
    let fcs_of: std::collections::HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (label, rest) = l.split_once('\t')?;
            let fcs = rest.strip_prefix("fcs ")?.split(" | ours ").next()?;
            Some((label, fcs))
        })
        .collect();
    let mut failures = Vec::new();
    for site in &sites {
        let Some(fcs) = fcs_of.get(site.label.as_str()) else {
            failures.push(format!("[{}] has no line in the manifest", site.label));
            continue;
        };
        let ours = ours_column(&proj, &sites, site);
        if let Some(rest) = ours.strip_prefix("commit ") {
            let committed = rest.split(' ').next().expect("target");
            let fcs_target = fcs
                .strip_prefix("resolved ")
                .map(|t| t.split(' ').next().expect("target"));
            if fcs_target != Some(committed) {
                failures.push(format!(
                    "[{}] we commit {committed}; FCS: {fcs}",
                    site.label
                ));
            }
        }
        if ours.ends_with(" interns") {
            let own = target(&sites, site.file, site.range);
            let resolves_to_itself = fcs
                .strip_prefix("resolved ")
                .is_some_and(|t| t.split(' ').next() == Some(own.as_str()));
            if !fcs.ends_with(" declares") && !resolves_to_itself {
                failures.push(format!(
                    "[{}] we intern a binder; FCS declares none: {fcs}",
                    site.label
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Rows with FSharp.Core and the BCL referenced, where an annotation's
/// application head commits to a referenced type: `(id, source)`, each
/// after the row's header.
const REFERENCED_ROWS: &[(&str, &str)] = &[
    ("listAndBare", "let f (x: 'a list) (y: 'a) = y\n"),
    ("listReturn", "let f (x: 'a) : 'a list = [x]\n"),
    (
        "optionBody",
        "let f (x: 'a option) (d: 'a) = defaultArg x (d : 'a)\n",
    ),
    (
        "mapTwo",
        "let f (m: Map<'k, 'v>) (k: 'k) : 'v option = Map.tryFind k m\n",
    ),
    (
        "seqArgument",
        "let f (xs: seq<'a>) : 'a list = List.ofSeq xs\n",
    ),
    (
        "bclGeneric",
        "let f (xs: System.Collections.Generic.List<'a>) (x: 'a) = xs.Add x\n",
    ),
    ("measureAndBare", "let f (x: float<'u>) (y: 'u) = y\n"),
    ("measureOnly", "let f (x: float<'u>) : float<'u> = x\n"),
    ("measureAndList", "let f (x: float<'u>) (y: 'u list) = y\n"),
    ("measureLiteral", "let f (x: float<'u>) = x * 1.0<'u>\n"),
    (
        "floatWithMeasure",
        "let f (x: 'u) = LanguagePrimitives.FloatWithMeasure<'u> 1.0\n",
    ),
    (
        "measureParenthesised",
        "let f (x: 'u) = (1.0 : float<('u)>)\n",
    ),
    ("measureProduct", "let f (x: 'u) = (1.0 : float<'u * 'u>)\n"),
    (
        "floatWithMeasureParenthesised",
        "let f (x: 'u) = LanguagePrimitives.FloatWithMeasure<('u)> 1.0\n",
    ),
    (
        "referencedMeasureTypeArgument",
        "let f (x: Result<'a, Microsoft.FSharp.Data.UnitSystems.SI.UnitSymbols.m>) (y: 'a) = y\n",
    ),
    (
        "obsoleteTypeArgument",
        "let f (x: Result<'a, int ``lazy``>) (y: 'a) = y\n",
    ),
    ("obsoleteHead", "let f (x: 'a ``lazy``) (y: 'a) = y\n"),
    (
        "errorAttributedTypeArgument",
        "let f (x: Result<'a, ByRefKinds.InOut>) (y: 'a) = y\n",
    ),
    (
        "applicationInAMeasure",
        "let f (x: 'u list) = (1.0 : float<'u list>)\n",
    ),
    (
        "referencedMeasureNameTypeArgument",
        "let f (x: Result<'a, Microsoft.FSharp.Data.UnitSystems.SI.UnitNames.metre>) (y: 'a) = y\n",
    ),
    (
        "measureTypeArgument",
        "[<Measure>]\ntype kg\nlet f (x: Result<'a, kg>) (y: 'a) = y\n",
    ),
    (
        "defaultofBody",
        "let f (x: 'a) = (Unchecked.defaultof<'a>, x)\n",
    ),
    (
        "returnOnlyGeneralized",
        "let parse (s: string) : Result<'a, string> =\n    let fail (m: string) : Result<'a, string> = Error m\n    (fail s : Result<'a, string>)\n",
    ),
    (
        "mapMeasureArgument",
        "let f (y: 'u) (m: Map<'a, float<'u>>) (z: 'a) = z\n",
    ),
    (
        "mapFunctionKey",
        "let f (m: Map<(obj -> int), 'a>) (z: 'a) = z\n",
    ),
    (
        "nullableConstraint",
        "let f (p: System.Collections.Generic.KeyValuePair<System.Nullable<string>, 'a>) (z: 'a) = z\n",
    ),
    (
        "resultArgument",
        "let f (r: Result<'a, string>) (z: 'a) = z\n",
    ),
    (
        "listOfFunctions",
        "let f (r: ('a -> int) list) (z: 'a) = z\n",
    ),
    (
        "argumentNotGeneralized",
        "let parse (s: 'a) : Result<'a, string> =\n    let ok (m: 'a) : Result<'a, string> = Ok m\n    (ok s : Result<'a, string>)\n",
    ),
];

const REFERENCED_NAME: &str = "typar_site_grid_referenced";

/// [`REFERENCED_ROWS`] as a project, as [`project`] builds [`IMPLICIT_ROWS`].
fn referenced_project() -> (Vec<(String, String)>, Vec<Site>) {
    let mut files = Vec::new();
    let mut sites = Vec::new();
    for (n, (id, body)) in REFERENCED_ROWS.iter().enumerate() {
        let header = format!("module Q{n:03}\n");
        let text = header.clone() + body;
        for (k, (s, e)) in typar_ranges(&text)
            .into_iter()
            .filter(|(s, _)| *s >= header.len())
            .enumerate()
        {
            sites.push(Site {
                file: n,
                range: TextRange::new(
                    u32::try_from(s).unwrap().into(),
                    u32::try_from(e).unwrap().into(),
                ),
                label: format!("referenced/{id}/{k}"),
            });
        }
        files.push((format!("Q{n:03}.fs"), text));
    }
    (files, sites)
}

/// The type parameters of [`REFERENCED_ROWS`], with FSharp.Core and the BCL
/// read by both sides, held to FCS as [`type_parameter_sites_agree_with_fcs`]
/// holds the closed table, and pinned in their own manifest.
#[test]
fn type_parameters_beside_referenced_types_agree_with_fcs() {
    let (files, sites) = referenced_project();
    let borrowed: Vec<(&str, String)> =
        files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let runtime = ensure_system_runtime_dll();
    let netstandard = runtime.parent().expect("ref dir").join("netstandard.dll");
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[&fsharp_core, &runtime, &netstandard]);
    let graded = grade_project("typar_sites_referenced", &borrowed, &sites, &sites, &env);
    let mut failures: Vec<String> = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    for ((g, b), site) in graded.sites.iter().zip(&graded.binders).zip(&sites) {
        if is_wrong(g) {
            failures.push(format!(
                "[{}] FCS {:?} (errors {:?}) | we gave {:?}",
                g.label, g.fcs, g.errors, g.ours
            ));
        }
        let resolves_to_itself = matches!(
            g.fcs,
            FcsVerdict::Resolved(f, r) | FcsVerdict::FreshBinder(f, r)
                if (f, r) == (site.file, site.range)
        );
        if b.walk_interns && !b.fcs_binds && !resolves_to_itself {
            failures.push(format!(
                "[{}] the walk interns a binder FCS does not declare",
                g.label
            ));
        }
        entries.push(format!(
            "{}\tfcs {} | ours {}",
            g.label,
            fcs_column(g, &sites, b.fcs_binds),
            ours_column(&graded.proj, &sites, site)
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
        REFERENCED_NAME,
        &manifest,
        &regenerate("typar_site_grid::type_parameters_beside_referenced_types_agree_with_fcs"),
    );
}
