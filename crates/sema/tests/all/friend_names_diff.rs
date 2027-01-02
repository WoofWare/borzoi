//! A library that lets a project see its internals (`InternalsVisibleTo`),
//! held to FCS (#2502).
//!
//! F# finds a friend library's `internal` declarations as it finds public
//! ones, and we read only what everyone sees of a library, so where a use may
//! reach a name the library doesn't make public, the use gets no answer
//! (`AssemblyEnv::withholds`). The fixture library grants `App`, and declares
//! each kind of name that F# looks up by itself or at the start of a path (a
//! module, a type, an exception, an abbreviation, a module's value, a union
//! case, an active pattern's case) as public, internal, private and left out
//! of its signature, each beside a public declaration of that name that an
//! earlier `open` brings in.
//!
//! The properties, for a project named `App` and one named `Other`:
//!
//! 1. **Only answers go.** Each of our answers is what it is with the grants
//!    hidden from us, or none.
//! 2. **What stays is F#'s.** Each answer into a library is the declaration
//!    FCS, told the project's name, binds the use to.
//! 3. **Only a friend loses answers.** For `Other`, whom no grant names,
//!    nothing goes; for `App`, the internal cells do, where the answers
//!    with the grants hidden are wrong.

use std::path::Path;

use crate::common::{
    NormalisedProjectUse, ensure_friend_names_fixture_built, ensure_fsharp_core_dll,
    ensure_system_runtime_dll, fixture_tree, parse_fcs_uses_project,
    try_invoke_fcs_dump_project_named,
};
use borzoi_assembly::{
    AssemblyIdentity, AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity, FSharpResource,
    ImportError, TypeForwarder,
};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::test_support::{
    AssemblyDecl, DeclaringEntity, StructuralName, assembly_answer_agrees, exact_leaf,
    logical_full_name,
};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, SourceFile, SyntaxRecovery, qualified_names,
    resolve_project_files,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Module,
    Type,
    Exception,
    Abbreviation,
    Value,
    UnionCase,
    ActivePattern,
    /// The cell's `N` is a module, the decoy's a type, and the use is a type.
    TypeBesideModule,
    /// The cell's module `N` lacks the value `v` that the decoy's holds.
    ModuleLacking,
    /// An operator, its name [`operator`].
    Operator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Public,
    Internal,
    Private,
    /// Declared in the implementation and left out of the signature.
    Omitted,
}

impl Access {
    fn keyword(self) -> &'static str {
        match self {
            Access::Public | Access::Omitted => "",
            Access::Internal => "internal ",
            Access::Private => "private ",
        }
    }
}

const KINDS: [Kind; 10] = [
    Kind::Module,
    Kind::Type,
    Kind::Exception,
    Kind::Abbreviation,
    Kind::Value,
    Kind::UnionCase,
    Kind::ActivePattern,
    Kind::TypeBesideModule,
    Kind::ModuleLacking,
    Kind::Operator,
];

const ACCESSES: [Access; 4] = [
    Access::Public,
    Access::Internal,
    Access::Private,
    Access::Omitted,
];

fn cells() -> Vec<(Kind, Access)> {
    KINDS
        .iter()
        .flat_map(|&k| ACCESSES.iter().map(move |&a| (k, a)))
        .collect()
}

/// Cell `n`'s declaration of `N{n}` in a module, as the signature (`sig`) or
/// the implementation has it, with access `access`; `None` where the
/// signature leaves it out. The decoy is the same declaration, public, and a
/// different one where the kind has a body.
fn declaration(n: usize, kind: Kind, access: Access, sig: bool, decoy: bool) -> Option<String> {
    if sig && access == Access::Omitted {
        return None;
    }
    let a = access.keyword();
    let value = if decoy { 2 } else { 1 };
    Some(match (kind, sig) {
        (Kind::Module, true) => format!("    module {a}N{n} =\n        val v: int\n"),
        (Kind::Module, false) => format!("    module {a}N{n} =\n        let v = {value}\n"),
        (Kind::Type, _) => format!("    type {a}N{n} = class end\n"),
        (Kind::Exception, _) => format!("    exception {a}N{n}\n"),
        (Kind::Abbreviation, _) => {
            let target = if decoy { "string" } else { "int" };
            format!("    type {a}N{n} = {target}\n")
        }
        (Kind::Value, true) => format!("    val {a}N{n}: int\n"),
        (Kind::Value, false) => format!("    let {a}N{n} = {value}\n"),
        (Kind::UnionCase, _) => {
            // The decoy's union has the cell's name, so that `U.N` may mean
            // either.
            let (t, other) = if decoy { ("U", "P") } else { ("U", "O") };
            format!("    type {t}{n} = {a}N{n} | {other}{n}\n")
        }
        (Kind::ActivePattern, true) => format!("    val {a}(|N{n}|_|): int -> int option\n"),
        (Kind::ActivePattern, false) => {
            format!("    let {a}(|N{n}|_|) (x: int) = if x > {value} then Some x else None\n")
        }
        (Kind::TypeBesideModule, _) if decoy => format!("    type N{n} = class end\n"),
        (Kind::TypeBesideModule, true) => format!("    module {a}N{n} =\n        val v: int\n"),
        (Kind::TypeBesideModule, false) => format!("    module {a}N{n} =\n        let v = 1\n"),
        (Kind::Operator, true) => {
            format!("    val {a}( {op} ): int -> int -> int\n", op = operator(n))
        }
        (Kind::Operator, false) => {
            format!(
                "    let {a}( {op} ) (x: int) (y: int) = x + y + {value}\n",
                op = operator(n)
            )
        }
        (Kind::ModuleLacking, true) => {
            let v = if decoy { "v" } else { "w" };
            format!("    module {a}N{n} =\n        val {v}: int\n")
        }
        (Kind::ModuleLacking, false) => {
            let v = if decoy { "v" } else { "w" };
            format!("    module {a}N{n} =\n        let {v} = {value}\n")
        }
    })
}

/// The fixture's signature and implementation.
fn library() -> Vec<(&'static str, String)> {
    let mut sig = String::from("namespace FriendNames\n\n");
    let mut imp = String::from(
        "namespace FriendNames\n\n\
         [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"App\")>]\n\
         do ()\n\n",
    );
    for (n, (kind, access)) in cells().into_iter().enumerate() {
        for (file, is_sig) in [(&mut sig, true), (&mut imp, false)] {
            file.push_str(&format!("module Pub{n} =\n"));
            let decoy = declaration(n, kind, Access::Public, is_sig, true);
            file.push_str(&decoy.expect("a public decoy"));
            file.push_str(&format!("\nmodule Cell{n} =\n"));
            match declaration(n, kind, access, is_sig, false) {
                Some(cell) => file.push_str(&cell),
                None => file.push_str("    val placeholder: int\n"),
            }
            if !is_sig && access == Access::Omitted {
                file.push_str("    let placeholder = 0\n");
            }
            file.push('\n');
        }
    }
    vec![("Generated.fsi", sig), ("Generated.fs", imp)]
}

/// The use of cell `n`'s name, after an `open` of the decoy's module and
/// then of the cell's; and, where the project can see the cell's value, a use
/// of it through its module.
fn uses(n: usize, kind: Kind, access: Access, friend: bool) -> String {
    let opens = format!("    open FriendNames.Pub{n}\n    open FriendNames.Cell{n}\n");
    let op = operator(n);
    let mut text = format!("module C{n} =\n{opens}");
    let the_use = match kind {
        Kind::Module | Kind::ModuleLacking => format!("    let u = N{n}.v\n"),
        Kind::Type | Kind::Abbreviation | Kind::TypeBesideModule => {
            format!("    let u (x: N{n}) = x\n")
        }
        Kind::Exception | Kind::Value | Kind::UnionCase => format!("    let u = N{n}\n"),
        Kind::ActivePattern => format!("    let u = match 3 with N{n} y -> y | _ -> 0\n"),
        Kind::Operator => format!("    let u = 1 {op} 2\n    let w = ( {op} ) 1 2\n"),
    };
    text.push_str(&the_use);
    let seen = sees(access, friend);
    // The project's own `N`, declared before the `open` that may bring in the
    // library's (which F# then takes) and after it (which F# takes over the
    // library's), and a parameter of that name.
    let declared = match kind {
        Kind::Value => Some((
            "let",
            "0",
            format!("let a = N{n}\n    let j (N{n}: int) = N{n}"),
        )),
        Kind::Type => Some(("type", "class end", format!("let a (x: N{n}) = x"))),
        _ => None,
    };
    if let Some((keyword, body, use_it)) = declared {
        let pub_open = format!("    open FriendNames.Pub{n}\n");
        let cell_open = format!("    open FriendNames.Cell{n}\n");
        let own = format!("    {keyword} N{n} = {body}\n");
        let used = format!("    {use_it}\n");
        text.push_str(&format!("module P{n} =\n{pub_open}{own}{cell_open}{used}"));
        text.push_str(&format!("module L{n} =\n{pub_open}{cell_open}{own}{used}"));
    }
    match kind {
        Kind::Value => {
            // In backticks, and defined again where the library's is in scope:
            // the definition is the file's own, whatever is open.
            text.push_str(&format!("    let b = ``N{n}``\n"));
            text.push_str(&format!(
                "module D{n} =\n{opens}    let private N{n} = 0\n    let d = N{n}\n"
            ));
            if seen {
                // By each length of path, and from the root.
                text.push_str(&format!(
                    "module Q{n} =\n    open FriendNames\n    let q = Cell{n}.N{n}\n    \
                     let r = FriendNames.Cell{n}.N{n}\n    let g = global.FriendNames.Cell{n}.N{n}\n"
                ));
                // A `#if` inside the name.
                text.push_str(&format!(
                    "    let h =\n        Cell{n}.\n#if NEVER\n            Nope\n#else\n            N{n}\n#endif\n"
                ));
            }
        }
        // A case behind its type.
        Kind::UnionCase if seen => {
            text.push_str(&format!("    let t = U{n}.N{n}\n"));
        }
        // An operator through its module.
        Kind::Operator if seen => {
            text.push_str(&format!(
                "module Q{n} =\n    open FriendNames\n    let q = Cell{n}.( {op} ) 1 2\n"
            ));
        }
        _ => {}
    }
    text
}

/// Cell `n`'s operator, a name of its own.
fn operator(n: usize) -> String {
    format!("+{}", "!".repeat(n + 1))
}

/// A view that hides the assembly's `InternalsVisibleTo`: the env as if no
/// library granted anything.
struct NoGrants<'a>(&'a Ecma335Assembly);

impl EcmaView for NoGrants<'_> {
    fn existence_index(&self) -> Result<borzoi_assembly::ExistenceIndex, ImportError> {
        self.0.existence_index()
    }

    fn identity(&self) -> &AssemblyIdentity {
        self.0.identity()
    }

    fn assembly_refs(&self) -> Vec<AssemblyIdentity> {
        self.0.assembly_refs()
    }

    fn enumerate_type_defs_with_skips(
        &self,
    ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError> {
        self.0.enumerate_type_defs_with_skips()
    }

    fn assembly_auto_opens(&self) -> Result<Vec<String>, ImportError> {
        self.0.assembly_auto_opens()
    }

    fn type_forwarders(&self) -> Result<Vec<TypeForwarder>, ImportError> {
        self.0.type_forwarders()
    }

    fn qualified_names(&self) -> Option<Vec<String>> {
        self.0.qualified_names()
    }

    fn fsharp_resources(&self) -> Result<Vec<FSharpResource>, ImportError> {
        self.0.fsharp_resources()
    }

    fn doc_id_dialect(&self) -> Result<borzoi_assembly::doc_id::DocIdDialect, ImportError> {
        self.0.doc_id_dialect()
    }
}

/// The env of the core references and the fixture, for the project `name`;
/// with the grants hidden unless `grants`.
fn env_of(fixture: &Path, name: &str, grants: bool) -> AssemblyEnv {
    let sysrt_path = ensure_system_runtime_dll();
    let netstd_path = sysrt_path
        .parent()
        .expect("ref dir")
        .join("netstandard.dll");
    let read = |path: &Path| {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
        Ecma335Assembly::parse(&bytes).unwrap_or_else(|e| panic!("parse {path:?}: {e:?}"))
    };
    let assemblies = [
        read(&ensure_fsharp_core_dll()),
        read(&sysrt_path),
        read(&netstd_path),
        read(fixture),
    ];
    let mut env = if grants {
        AssemblyEnv::from_views(&assemblies)
    } else {
        let views: Vec<NoGrants> = assemblies.iter().map(NoGrants).collect();
        AssemblyEnv::from_views(&views)
    }
    .expect("build the env");
    env.set_project_assembly_name(Some(name.to_string()));
    env
}

/// What FCS binds `u` to, in the currency [`assembly_answer_agrees`] reads.
fn expected(u: &NormalisedProjectUse) -> Option<AssemblyDecl> {
    let (Some(assembly), Some(full_name), None) = (&u.assembly, &u.full_name, &u.decl) else {
        return None;
    };
    // FCS names an operator by its display name (`M.(+!)`), and we by its
    // compiled one (`M.op_PlusBang`).
    let spelling = u.name.strip_prefix('(').and_then(|n| n.strip_suffix(')'));
    let logical = spelling.map_or(u.name.clone(), |op| {
        borzoi_assembly::op_name::compile_op_name(op.trim()).into_owned()
    });
    let full_name = logical_full_name(full_name, &u.name, Some(&logical));
    Some(AssemblyDecl {
        assembly: assembly.clone(),
        full_name,
        leaf: exact_leaf(u.kind.as_deref(), &u.name, Some(&logical)),
        kind: u.kind.clone(),
        is_constructor: u.is_constructor,
        structural: u
            .declaring_path
            .as_ref()
            .filter(|path| !path.is_empty())
            .map(|path| StructuralName {
                declaring: DeclaringEntity {
                    namespace: u
                        .declaring_namespace
                        .iter()
                        .flat_map(|ns| ns.split('.'))
                        .map(str::to_string)
                        .collect(),
                    path: path.clone(),
                    is_constructor: u.is_constructor,
                },
                leaf: u.name.clone(),
                leaf_arity: u.generic_arity,
            }),
    })
}

fn is_assembly(res: Resolution) -> bool {
    matches!(
        res,
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
    )
}

/// What one project's run found.
#[derive(Default)]
struct Run {
    failures: Vec<String>,
    /// Uses that had an answer with the grants hidden and have none now.
    withheld: Vec<String>,
    /// Answers, with the grants hidden, that FCS disagrees with.
    wrong_without: Vec<String>,
    graded: usize,
}

/// Whether a project sees a declaration of `access`: a friend sees an
/// internal one.
fn sees(access: Access, friend: bool) -> bool {
    match access {
        Access::Public => true,
        Access::Internal => friend,
        Access::Private | Access::Omitted => false,
    }
}

fn run(fixture: &Path, name: &str) -> Run {
    let friend = name == "App";
    let cells = cells();
    let mut text = String::from("module Uses\n\n");
    // Where each cell's uses begin, and whether FCS binds a use to a union
    // case the project can't see (and reports an error) where we answer
    // the public one: a wrong answer as on main, whoever the project is,
    // which this change doesn't claim.
    let mut starts = Vec::new();
    for (n, &(kind, access)) in cells.iter().enumerate() {
        // A union left out of the signature isn't there for F# at all.
        let hidden = access != Access::Omitted && !sees(access, friend);
        let unseen_case = kind == Kind::UnionCase && hidden;
        starts.push((text.len(), unseen_case));
        text.push_str(&uses(n, kind, access, friend));
    }
    let unseen_case_at = |offset: usize| {
        let cell = starts.partition_point(|&(start, _)| start <= offset);
        cell > 0 && starts[cell - 1].1
    };
    // A file without a header, last as F# requires, whose module `Inner…` is
    // no header of the file.
    let mut loose = String::new();
    for (n, &(kind, _)) in cells.iter().enumerate() {
        if kind == Kind::Value {
            loose.push_str(&format!(
                "module Inner{n} =\n    open FriendNames.Pub{n}\n    open FriendNames.Cell{n}\n    \
                 let u = N{n}\n"
            ));
        }
    }
    let files = [("Uses.fs", text.as_str()), ("Loose.fs", loose.as_str())];
    let (_, written) = fixture_tree(&format!("friend_names_{name}"), &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = try_invoke_fcs_dump_project_named(&paths, &[fixture], Some(name))
        .unwrap_or_else(|e| panic!("fcs-dump refused {name}: {e}"));
    let fcs = parse_fcs_uses_project(&json, &written);
    // F# binds a use to a union case it can't reach, and says so, where it
    // would bind one of any other kind to the public one. Any other error is
    // a fixture that doesn't check.
    let unexpected: Vec<_> = fcs
        .iter()
        .flat_map(|file| &file.errors)
        .filter(|e| !e.contains("union cases or fields of the type"))
        .collect();
    assert!(
        unexpected.is_empty(),
        "{name}: FCS reports errors: {unexpected:?}"
    );

    let parsed: Vec<(SourceFile, SyntaxRecovery)> = files
        .iter()
        .map(|(_, text)| {
            let p = parse(text);
            assert!(p.errors.is_empty(), "{:?}", p.errors);
            let recovery = SyntaxRecovery::of(&p);
            (
                SourceFile::Impl(ImplFile::cast(p.root).expect("impl file")),
                recovery,
            )
        })
        .collect();
    let disk: Vec<_> = written.iter().map(|(p, _)| p.clone()).collect();
    let sources: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
    let qnofs = qualified_names(&sources, &disk);
    let project: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qnofs)
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect();

    let with = env_of(fixture, name, true);
    let without = env_of(fixture, name, false);
    let ours = resolve_project_files(&project, &with);
    let theirs = resolve_project_files(&project, &without);

    let mut out = Run::default();
    for (at, file) in fcs.iter().enumerate() {
        let text = files[at].1;
        for u in &file.uses {
            let range = TextRange::new(
                u32::try_from(u.start).expect("offset").into(),
                u32::try_from(u.end).expect("offset").into(),
            );
            let site = format!(
                "{name} {} {:?} {range:?}",
                files[at].0,
                &text[u.start..u.end]
            );
            let on = ours.file(at).resolution_at(range);
            let off = theirs.file(at).resolution_at(range);
            let answered =
                |r: Option<Resolution>| r.is_some_and(|r| !matches!(r, Resolution::Deferred(_)));
            out.graded += 1;
            // A definition is the file's own, whatever a library has.
            if u.is_from_definition {
                if answered(off) && on != off {
                    out.failures
                        .push(format!("{site}: a definition's answer went"));
                }
                continue;
            }
            if answered(on) && on != off {
                out.failures
                    .push(format!("{site}: a new answer {on:?}, was {off:?}"));
            }
            let in_uses = at == 0;
            if answered(off) && !answered(on) {
                out.withheld.push(site.clone());
                let cell = starts.partition_point(|&(start, _)| start <= u.start);
                let kind = cells[cell.saturating_sub(1)].0;
                // F# can't read the library's module as a type, nor find in it
                // a name it lacks, so those uses keep main's answers.
                if in_uses && matches!(kind, Kind::TypeBesideModule | Kind::ModuleLacking) {
                    out.failures
                        .push(format!("{site}: withheld in a {kind:?} cell"));
                }
                // The project's own `N`, declared after the `open`, is what F#
                // takes over the library's.
                let module = text[..u.start].rfind("module ").map(|m| &text[m + 7..]);
                if module.is_some_and(|m| m.starts_with('L')) {
                    out.failures
                        .push(format!("{site}: the project's own name went"));
                }
            }
            // An answer is wrong if it isn't the declaration F# binds: in a
            // library, or, for one in the project, where F# binds a library's.
            let wrong = |res: Option<Resolution>, env: &AssemblyEnv| match res {
                Some(r) if is_assembly(r) => {
                    !expected(u).is_some_and(|decl| assembly_answer_agrees(env, r, &decl))
                }
                Some(Resolution::Local(_) | Resolution::Item(_)) => u.decl.is_none(),
                _ => false,
            };
            if in_uses && unseen_case_at(u.start) {
                continue;
            }
            if wrong(on, &with) {
                out.failures
                    .push(format!("{site}: {on:?} isn't FCS's {:?}", u.full_name));
            }
            if wrong(off, &without) {
                out.wrong_without.push(site);
            }
        }
    }
    out
}

#[test]
fn a_friend_gets_no_answer_where_a_library_may_have_a_non_public_name() {
    let fixture = ensure_friend_names_fixture_built(library);
    let app = run(fixture, "App");
    let other = run(fixture, "Other");
    let mut failures: Vec<String> = app
        .failures
        .iter()
        .chain(&other.failures)
        .cloned()
        .collect();
    if !other.withheld.is_empty() {
        failures.push(format!(
            "a project no grant names lost answers: {:?}",
            other.withheld
        ));
    }
    if !other.wrong_without.is_empty() {
        failures.push(format!(
            "wrong for a project no grant names: {:?}",
            other.wrong_without
        ));
    }
    // The grid must bite: without the grants, the friend's internal cells
    // get wrong answers, and each of them goes.
    if app.wrong_without.is_empty() {
        failures.push("no answer is wrong for the friend with the grants hidden".into());
    }
    for wrong in &app.wrong_without {
        if !app.withheld.contains(wrong) {
            failures.push(format!("{wrong}: wrong with the grants hidden, and kept"));
        }
    }
    assert!(app.graded > 0 && other.graded > 0, "nothing graded");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
