//! The **module-suffix name grid**: every way a symbol of a referenced
//! assembly can sit under an F# module whose compiled name is not its logical
//! one, graded against FCS through the comparator the whole-project gate and
//! `resolve_corpus_diff` share ([`assembly_answer_agrees`]).
//!
//! A module carrying `ModuleSuffix`, written as
//! `[<CompilationRepresentation(ModuleSuffix)>]` or implied by a same-named
//! type beside it, compiles to `<Name>Module`. FCS's rendered full name of a
//! symbol *nested inside* such a module spells that segment by its compiled
//! name (`Microsoft.FSharp.Collections.ArrayModule.Parallel.init`) while ours
//! spells it by its logical one (`…Array.Parallel.init`), so the comparison
//! has to go through the oracle's structural declaring path, which names the
//! same entity in the compiled domain our assembly projection is already in.
//!
//! The cells are every chain of one to three nested modules, each level
//! carrying no suffix, an explicit one or an implied one, and under the
//! innermost: a value, a function, a function with a `[<CompiledName>]`, a
//! class, a class with a `[<CompiledName>]`, a union case, a value beside
//! a nested module of the same name, and a value whose quoted name holds a dot
//! (``` ``Nested.f`` ```) beside a nested module spelling the same path, which
//! also holds a class named as the innermost module's own, and two classes
//! whose `[<CompiledName>]`s (``Nested`0``, ``Nested`1``) carry an arity
//! suffix their parameter count does not, an operator, a module `Ext`
//! holding a function beside two extension members (one of its name, one
//! whose quoted name is the operator's display name, ``` ``(+++)`` ```), and
//! a module `Lit` holding a `[<Literal; CompiledName>]` value (which the
//! projection skips) beside an extension member of its name, and a module
//! `Clash` holding a function whose quoted name (``` ``String.Foo`` ```) is
//! the compiled name of the extension member beside it (and, once, in a
//! checked-in signature-file pair, with that extension member hidden); each
//! used by its fully qualified path, so FCS reports a record for every module on the
//! path as well as for the leaf. A few FSharp.Core uses (`Array.Parallel.init`,
//! the shape that found the gap) ride along.
//!
//! Every graded record names a [`Target`] the generator knows by construction,
//! and both sides are held to it before the comparator is: FCS's structural
//! fields must name the target (a pin on the oracle), and an answer we commit
//! (what a cursor on the record's last byte is served, as the whole-project
//! gate grades it) must name it too (certain-implies-exact against the ground truth, not
//! against the comparator under test). Then, over every answer naming a
//! target, read off the assembly environment rather than taken from the
//! resolver (so the declines and the wrong answers do not thin it out), and
//! every record of the grid, the comparator must accept exactly the pairs that
//! name the same target.
//!
//! Five exceptions are known and pinned rather than failed, each with its
//! issue: we commit the type beside an implied-suffix module where FCS binds
//! the module (#1336); the comparator's *rendered* route accepts a
//! declaration for another of the same name and a different sort in the same
//! place (a type and the module beside it, a value and a nested module), since
//! the two render the same full name (#1337); and it accepts the quoted dotted
//! value for the nested one, since it compares names with the quotes dropped
//! (#1344); and an extension member for the module function of its name
//! beside it (#1367); and an extension member the projection could not
//! attribute, named by its compiled name, for the function of that quoted name
//! beside it (#1406). The structural route must refuse those pairs all the
//! same.
//!
//! What a cursor is served is graded as the LSP serves it: inference's member
//! answer stands in where the resolver defers. Every binder FCS reports in the
//! probe file must be one the resolver's walk knows.
//!
//! Which records we commit at is pinned in an exact manifest
//! (`tests/manifests/module_suffix_name_grid.txt`), with every pair only the
//! rendered route accepts.

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    NormalisedProjectUse, ensure_fsharp_core_dll, ensure_module_suffix_fixture_built,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, temp_fs_file,
    unmodelled_project_binder_failures,
};
use borzoi_assembly::{Augmentation, Ecma335Assembly, Member, Primitive, TypeRef};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::test_support::{
    AssemblyDecl, DeclaringEntity, StructuralName, assembly_answer_agrees,
    assembly_full_name_agrees, assembly_full_name_agrees_for, assembly_resolution_decl,
    logical_full_name,
};
use borzoi_sema::{
    AssemblyEnv, InferredFile, ProjectFile, Resolution, ResolvedFile, SourceFile, SyntaxRecovery,
    infer_project, qualified_names, resolve_project_files,
};

const FIXTURE_ASM: &str = "SemaModuleSuffixFixture";

/// How a module of a chain gets its compiled name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Suffix {
    /// None: compiled under its own name.
    Plain,
    /// `[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]`.
    Explicit,
    /// A same-named type beside it, which implies the suffix.
    Implied,
}

impl Suffix {
    const ALL: [Suffix; 3] = [Suffix::Plain, Suffix::Explicit, Suffix::Implied];

    fn tag(self) -> char {
        match self {
            Suffix::Plain => 'p',
            Suffix::Explicit => 'e',
            Suffix::Implied => 'i',
        }
    }
}

/// What sort of symbol a target is: what FCS reports as its `SymbolKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Sort {
    Module,
    Type,
    Value,
    /// An extension member (`type String with member x.Foo`), declared in a
    /// module beside its values: FCS reports it as a `member`, as it does a
    /// module value.
    Extension,
    Case,
}

impl Sort {
    fn fcs_kind(self) -> &'static str {
        match self {
            Sort::Module => "module",
            Sort::Type => "type",
            Sort::Value | Sort::Extension => "member",
            Sort::Case => "unioncase",
        }
    }
}

/// The declaration a graded record names, in neither side's spelling: the
/// namespace, the **compiled** names of the enclosing entities outermost
/// first, the symbol's own display name, and its sort.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Target {
    assembly: &'static str,
    namespace: Vec<String>,
    enclosing: Vec<String>,
    leaf: String,
    sort: Sort,
}

impl Target {
    /// The target spelled for a manifest key: the namespace and the compiled
    /// enclosing names, then the leaf after `::` (a leaf may hold a dot), then
    /// the sort.
    fn describe(&self) -> String {
        let place: Vec<&str> = self
            .namespace
            .iter()
            .chain(&self.enclosing)
            .map(String::as_str)
            .collect();
        format!("{}::{} ({:?})", place.join("."), self.leaf, self.sort)
    }

    /// The structural fields FCS reports for this target: its declaring
    /// namespace and path, and its kind.
    ///
    /// A top-level entity's declaring entity is its namespace, which the
    /// oracle reports as a one-segment path in the parent namespace.
    fn fcs_structural(&self) -> (Vec<String>, Vec<(String, usize)>, &'static str) {
        let (namespace, path) = if self.enclosing.is_empty() {
            let (last, parent) = self
                .namespace
                .split_last()
                .expect("every target sits in a namespace");
            (parent.to_vec(), vec![(last.clone(), 0)])
        } else {
            (
                self.namespace.clone(),
                self.enclosing.iter().map(|e| (e.clone(), 0)).collect(),
            )
        };
        (namespace, path, self.sort.fcs_kind())
    }
}

/// One probe line: its text, and each graded segment's end offset within it
/// with the segment's text up to there and its target.
struct Line {
    name: String,
    text: String,
    segments: Vec<(usize, String, Target)>,
}

/// Builds a line `let <name> = <before><path><after>`, grading each listed
/// segment of the dotted `path`.
fn line(name: &str, before: &str, path: &[(&str, Option<Target>)], after: &str) -> Line {
    let mut text = format!("let {name}{before}");
    let mut segments = Vec::new();
    let path_start = text.len();
    for (i, (segment, target)) in path.iter().enumerate() {
        if i > 0 {
            text.push('.');
        }
        text.push_str(segment);
        if let Some(target) = target {
            segments.push((text.len(), text[path_start..].to_string(), target.clone()));
        }
    }
    text.push_str(after);
    Line {
        name: name.to_string(),
        text,
        segments,
    }
}

/// A cell: a chain of one to three modules, by the suffix each level carries.
struct Cell {
    index: usize,
    chain: Vec<Suffix>,
}

impl Cell {
    fn all() -> Vec<Cell> {
        let mut chains: Vec<Vec<Suffix>> = vec![vec![]];
        let mut out = Vec::new();
        for _depth in 1..=3 {
            chains = chains
                .iter()
                .flat_map(|c| {
                    Suffix::ALL.iter().map(move |s| {
                        let mut c = c.clone();
                        c.push(*s);
                        c
                    })
                })
                .collect();
            out.extend(chains.iter().cloned());
        }
        out.into_iter()
            .enumerate()
            .map(|(index, chain)| Cell { index, chain })
            .collect()
    }

    fn label(&self) -> String {
        let tags: String = self.chain.iter().map(|s| s.tag()).collect();
        format!("c{:02}{tags}", self.index)
    }

    /// The logical name of the module at `level`.
    fn module_name(&self, level: usize) -> String {
        format!("M{:02}{}", self.index, (b'a' + level as u8) as char)
    }

    /// The compiled name of the module at `level`.
    fn compiled_name(&self, level: usize) -> String {
        match self.chain[level] {
            Suffix::Plain => self.module_name(level),
            Suffix::Explicit | Suffix::Implied => format!("{}Module", self.module_name(level)),
        }
    }

    fn compiled_chain(&self, levels: usize) -> Vec<String> {
        (0..levels).map(|l| self.compiled_name(l)).collect()
    }

    /// The fixture source for this cell.
    fn source(&self) -> String {
        let mut out = String::new();
        for level in 0..self.chain.len() {
            let indent = "    ".repeat(level);
            let name = self.module_name(level);
            match self.chain[level] {
                Suffix::Plain => {}
                Suffix::Explicit => writeln!(
                    out,
                    "{indent}[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]"
                )
                .unwrap(),
                Suffix::Implied => {
                    writeln!(out, "{indent}type {name}() =\n{indent}    member _.Dummy = 0").unwrap()
                }
            }
            writeln!(out, "{indent}module {name} =").unwrap();
        }
        let indent = "    ".repeat(self.chain.len());
        for decl in [
            "let v = 1",
            "let f (x: int) = x",
            "[<CompiledName(\"GCompiled\")>]",
            "let g (x: int) = x",
            "type T() =",
            "    static member S = 1",
            "[<CompiledName(\"T2Compiled\")>]",
            "type T2() =",
            "    static member S = 1",
            "type U = UC of int",
            "let Twin = 1",
            "module Twin =",
            "    type W() = class end",
            "let ``Nested.f`` = 3",
            "module Nested =",
            "    let f = 4",
            "    type T() = class end",
            "let (+++) (a: int) (b: int) = a + b",
            "module Ext =",
            "    let Foo (n: int) = n",
            "    type System.String with",
            "        member x.Foo(n: int) = n",
            "        member x.``(+++)``(n: int) = n",
            "module Clash =",
            "    let ``String.Foo`` (a: int) (b: int) = a + b",
            "    type System.String with",
            "        member x.Foo(n: int) = n",
            "module Lit =",
            "    [<Literal; CompiledName(\"Other\")>]",
            "    let Bar = 1",
            "    type System.String with",
            "        member x.Bar(n: int) = n",
            "[<CompiledName(\"Nested`0\")>]",
            "type NestedZero() =",
            "    static member f = 5",
            "[<CompiledName(\"Nested`1\")>]",
            "type NestedOne() =",
            "    static member f = 6",
        ] {
            writeln!(out, "{indent}{decl}").unwrap();
        }
        out
    }

    fn target(&self, enclosing: Vec<String>, leaf: &str, sort: Sort) -> Target {
        Target {
            assembly: FIXTURE_ASM,
            namespace: vec!["Lib".to_string()],
            enclosing,
            leaf: leaf.to_string(),
            sort,
        }
    }

    /// The probe lines for this cell.
    fn lines(&self) -> Vec<Line> {
        let depth = self.chain.len();
        let names: Vec<String> = (0..depth).map(|l| self.module_name(l)).collect();
        let modules: Vec<(&str, Option<Target>)> = std::iter::once(("Lib", None))
            .chain((0..depth).map(|l| {
                (
                    names[l].as_str(),
                    Some(self.target(self.compiled_chain(l), &names[l], Sort::Module)),
                )
            }))
            .collect();
        let inner = self.compiled_chain(depth);
        let with = |extra: &[(&'static str, Target)]| {
            let mut path = modules.clone();
            path.extend(extra.iter().map(|(s, t)| (*s, Some(t.clone()))));
            path
        };
        let nested = |ty: &str| {
            let mut e = inner.clone();
            e.push(ty.to_string());
            e
        };
        let label = self.label();
        // The type beside each implied-suffix module, by its path in type
        // position: the same rendered full name as the module's, a different
        // entity.
        let companions = (0..depth)
            .filter(|l| self.chain[*l] == Suffix::Implied)
            .map(|l| {
                let mut path = modules[..=l].to_vec();
                path.push((
                    names[l].as_str(),
                    Some(self.target(self.compiled_chain(l), &names[l], Sort::Type)),
                ));
                line(&format!("{label}_k{l}"), " (x: ", &path, ") = x")
            });
        let mut lines: Vec<Line> = companions.collect();
        lines.extend([
            line(
                &format!("{label}_v"),
                " = ",
                &with(&[("v", self.target(inner.clone(), "v", Sort::Value))]),
                "",
            ),
            line(
                &format!("{label}_f"),
                " = ",
                &with(&[("f", self.target(inner.clone(), "f", Sort::Value))]),
                " 1",
            ),
            line(
                &format!("{label}_g"),
                " = ",
                &with(&[("g", self.target(inner.clone(), "g", Sort::Value))]),
                " 1",
            ),
            line(
                &format!("{label}_s"),
                " = ",
                &with(&[
                    ("T", self.target(inner.clone(), "T", Sort::Type)),
                    ("S", self.target(nested("T"), "S", Sort::Value)),
                ]),
                "",
            ),
            line(
                &format!("{label}_s2"),
                " = ",
                &with(&[
                    ("T2", self.target(inner.clone(), "T2", Sort::Type)),
                    ("S", self.target(nested("T2Compiled"), "S", Sort::Value)),
                ]),
                "",
            ),
            line(
                &format!("{label}_c"),
                " = ",
                &with(&[("UC", self.target(nested("U"), "UC", Sort::Case))]),
                " 1",
            ),
            line(
                &format!("{label}_t"),
                " (x: ",
                &with(&[("T", self.target(inner.clone(), "T", Sort::Type))]),
                ") = x",
            ),
            line(
                &format!("{label}_tv"),
                " = ",
                &with(&[("Twin", self.target(inner.clone(), "Twin", Sort::Value))]),
                "",
            ),
            line(
                // In expression position `Twin` is the value; the module is
                // reached in type position.
                &format!("{label}_tw"),
                " (x: ",
                &with(&[
                    ("Twin", self.target(inner.clone(), "Twin", Sort::Module)),
                    ("W", self.target(nested("Twin"), "W", Sort::Type)),
                ]),
                ") = x",
            ),
            // A value whose one quoted name holds a dot, beside a module and
            // a value whose two names spell the same path.
            line(
                &format!("{label}_qd"),
                " = ",
                &with(&[(
                    "``Nested.f``",
                    self.target(inner.clone(), "Nested.f", Sort::Value),
                )]),
                "",
            ),
            line(
                &format!("{label}_qn"),
                " = ",
                &with(&[
                    ("Nested", self.target(inner.clone(), "Nested", Sort::Module)),
                    ("f", self.target(nested("Nested"), "f", Sort::Value)),
                ]),
                "",
            ),
            // A class of the same name as the innermost module's own `T`, one
            // module further down.
            line(
                &format!("{label}_qt"),
                " (x: ",
                &with(&[
                    ("Nested", self.target(inner.clone(), "Nested", Sort::Module)),
                    ("T", self.target(nested("Nested"), "T", Sort::Type)),
                ]),
                ") = x",
            ),
        ]);
        lines.push(line(
            &format!("{label}_ef"),
            " = ",
            &with(&[
                ("Ext", self.target(inner.clone(), "Ext", Sort::Module)),
                ("Foo", self.target(nested("Ext"), "Foo", Sort::Value)),
            ]),
            " 1",
        ));
        lines.push(line(
            &format!("{label}_op"),
            " = ",
            // FCS's record for the operator ends before its closing paren.
            &with(&[(
                "(+++",
                self.target(inner.clone(), "op_PlusPlusPlus", Sort::Value),
            )]),
            ") 1 2",
        ));
        // A function whose quoted name is the compiled name of the extension
        // member beside it, at the same IL parameter count.
        lines.push(line(
            &format!("{label}_ec"),
            " = ",
            &with(&[
                ("Clash", self.target(inner.clone(), "Clash", Sort::Module)),
                (
                    "``String.Foo``",
                    self.target(nested("Clash"), "String.Foo", Sort::Value),
                ),
            ]),
            " 1 2",
        ));
        lines.push(line(
            &format!("{label}_lit"),
            " = ",
            &with(&[
                ("Lit", self.target(inner.clone(), "Lit", Sort::Module)),
                ("Bar", self.target(nested("Lit"), "Bar", Sort::Value)),
            ]),
            "",
        ));
        // Non-generic classes whose compiled names carry a literal arity
        // suffix: each strips, as a metadata name, to the module `Nested`'s.
        for (tag, ty, compiled) in [
            ("z0", "NestedZero", "Nested`0"),
            ("z1", "NestedOne", "Nested`1"),
        ] {
            lines.push(line(
                &format!("{label}_{tag}"),
                " = ",
                &with(&[
                    (ty, self.target(inner.clone(), ty, Sort::Type)),
                    ("f", self.target(nested(compiled), "f", Sort::Value)),
                ]),
                "",
            ));
        }
        lines
    }
}

fn core(enclosing: &[&str], leaf: &str, sort: Sort) -> Target {
    Target {
        assembly: "FSharp.Core",
        namespace: ["Microsoft", "FSharp", "Collections"]
            .map(str::to_string)
            .to_vec(),
        enclosing: enclosing.iter().map(|e| e.to_string()).collect(),
        leaf: leaf.to_string(),
        sort,
    }
}

/// The checked-in `Hidden.fsi`/`Hidden.fs` pair: a suffixed module exporting a
/// function whose quoted name (``` ``String.Foo`` ```) is the compiled name of
/// an extension member beside it that the signature hides, so no extension
/// inventory lists it.
fn hidden_target(enclosing: &[&str], leaf: &str, sort: Sort) -> Target {
    Target {
        assembly: FIXTURE_ASM,
        namespace: vec!["Lib".to_string()],
        enclosing: enclosing.iter().map(|e| e.to_string()).collect(),
        leaf: leaf.to_string(),
        sort,
    }
}

fn hidden_lines() -> Vec<Line> {
    vec![line(
        "hidden_ec",
        " = ",
        &[
            ("Lib", None),
            ("Hidden", Some(hidden_target(&[], "Hidden", Sort::Module))),
            (
                "``String.Foo``",
                Some(hidden_target(&["HiddenModule"], "String.Foo", Sort::Value)),
            ),
        ],
        " 1 2",
    )]
}

/// FSharp.Core uses of the same shapes, the first of them the one #1002
/// found in the wild.
fn fsharp_core_lines() -> Vec<Line> {
    let array = || Some(core(&[], "Array", Sort::Module));
    let parallel = || Some(core(&["ArrayModule"], "Parallel", Sort::Module));
    vec![
        line(
            "core_parallel_init",
            " = ",
            &[
                ("Array", array()),
                ("Parallel", parallel()),
                (
                    "init",
                    Some(core(&["ArrayModule", "Parallel"], "init", Sort::Value)),
                ),
            ],
            " 3 id",
        ),
        line(
            "core_parallel_map",
            " = ",
            &[
                ("Array", array()),
                ("Parallel", parallel()),
                (
                    "map",
                    Some(core(&["ArrayModule", "Parallel"], "map", Sort::Value)),
                ),
            ],
            " id [| 1 |]",
        ),
        line(
            "core_array_map",
            " = ",
            &[
                ("Array", array()),
                ("map", Some(core(&["ArrayModule"], "map", Sort::Value))),
            ],
            " id [| 1 |]",
        ),
        line(
            "core_list_map",
            " = ",
            &[
                ("List", Some(core(&[], "List", Sort::Module))),
                ("map", Some(core(&["ListModule"], "map", Sort::Value))),
            ],
            " id [ 1 ]",
        ),
    ]
}

/// Our answer `res` as a [`Target`], read off the assembly environment, or
/// `None` for a resolution outside a referenced assembly.
/// The source name the generator gave the declaration compiled as `il`: the
/// generator's own `[<CompiledName>]`s and FSharp.Core's, reversed, and a
/// module's `Module` suffix dropped (no source name of the grid ends in it).
fn source_of_il_name(il: &str) -> String {
    match il {
        "GCompiled" => "g",
        "T2Compiled" => "T2",
        "Nested`0" => "NestedZero",
        "Nested`1" => "NestedOne",
        "Initialize" => "init",
        "Map" => "map",
        _ => il.strip_suffix("Module").unwrap_or(il),
    }
    .to_string()
}

fn our_target(env: &AssemblyEnv, res: Resolution) -> Option<Target> {
    let names = |chain: &[borzoi_sema::EntityHandle]| -> Vec<String> {
        chain
            .iter()
            .map(|h| {
                env.entity(*h)
                    .metadata_name
                    .clone()
                    .expect("every entity of the grid is read from a row")
            })
            .collect()
    };
    let (enclosing_of, leaf, sort) = match res {
        Resolution::Entity(handle) => {
            let entity = env.entity(handle);
            let sort = if env.is_module(handle) {
                Sort::Module
            } else {
                Sort::Type
            };
            let chain = env.enclosing_chain(handle);
            let (_, outer) = chain.split_last()?;
            (
                outer.to_vec(),
                // An entity with no row (an abbreviation marker) is no target.
                source_of_il_name(entity.metadata_name.as_deref()?),
                sort,
            )
        }
        // Labelled by the IL row's own name, through the generator's
        // mapping, never by the projected display name the comparator and the
        // resolver read. Every extension member of the fixture extends
        // `System.String`, and no module function takes a string first, so
        // the IL receiver tells an extension apart where the projection's own
        // flag cannot (a compiled-name collision leaves it clear); fsc
        // compiles one as `String.<name>`.
        Resolution::Member { parent, idx } => {
            let member = env.member_at(parent, idx);
            let il_name = match member {
                Member::Method(m) => &m.name,
                Member::Field(f) => &f.name,
                Member::Property(p) => &p.name,
                Member::Event(e) => &e.name,
            };
            let extension = matches!(
                member,
                Member::Method(m) if m.augmentation != Augmentation::No
                    || m.signature.parameters.first().is_some_and(|p| {
                        matches!(p.ty, TypeRef::Primitive(Primitive::String))
                    })
            );
            if extension {
                let leaf = il_name.strip_prefix("String.").unwrap_or(il_name);
                (
                    env.enclosing_chain(parent),
                    leaf.to_string(),
                    Sort::Extension,
                )
            } else {
                (
                    env.enclosing_chain(parent),
                    source_of_il_name(il_name),
                    Sort::Value,
                )
            }
        }
        Resolution::UnionCase { union, case } => (
            env.enclosing_chain(union),
            env.union_case_name(union, case).to_string(),
            Sort::Case,
        ),
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return None,
    };
    let root = match res {
        Resolution::Entity(handle) => env.enclosing_chain(handle)[0],
        Resolution::Member { parent, .. } => env.enclosing_chain(parent)[0],
        Resolution::UnionCase { union, .. } => env.enclosing_chain(union)[0],
        _ => unreachable!(),
    };
    let assembly = match env.entity(root).assembly.name.as_str() {
        "FSharp.Core" => "FSharp.Core",
        FIXTURE_ASM => FIXTURE_ASM,
        _ => return None,
    };
    Some(Target {
        assembly,
        namespace: env.entity(root).namespace.clone(),
        enclosing: names(&enclosing_of),
        leaf,
        sort,
    })
}

/// The oracle's record in the comparator's currency, built as the
/// whole-project gate builds it.
fn assembly_decl(u: &NormalisedProjectUse) -> Option<AssemblyDecl> {
    let (assembly, full_name) = (u.assembly.as_ref()?, u.full_name.as_ref()?);
    Some(AssemblyDecl {
        assembly: assembly.clone(),
        full_name: logical_full_name(full_name, &u.name, u.logical_name.as_deref()),
        kind: u.kind.clone(),
        structural: u
            .declaring_path
            .clone()
            .filter(|path| !path.is_empty())
            .map(|path| StructuralName {
                declaring: DeclaringEntity {
                    namespace: u
                        .declaring_namespace
                        .iter()
                        .flat_map(|n| n.split('.'))
                        .map(str::to_string)
                        .collect(),
                    path,
                    is_constructor: u.is_constructor,
                },
                leaf: u.name.clone(),
                logical_leaf: u.logical_name.clone(),
                leaf_arity: u.generic_arity,
            }),
    })
}

/// What the LSP serves for a cursor on FCS's record `u`, by the rule of its
/// `served_resolution_with_range`, which the whole-project gate grades: the
/// resolver's answer over the smallest recorded range holding the record's
/// last byte, and where that is a deferral or missing, inference's member
/// answer chosen the same way.
///
/// FCS names a type-position leaf over its whole path (`Lib.M.T`) while the
/// resolver records it over the identifier (`T`), so the answer at FCS's exact
/// range would read every such commit as a decline.
fn served(
    rf: &ResolvedFile,
    inferred: Option<&InferredFile>,
    u: &NormalisedProjectUse,
) -> Option<Resolution> {
    let byte = TextSize::try_from(u.end - 1).expect("offset fits");
    fn smallest<'a>(
        table: impl IntoIterator<Item = (&'a TextRange, &'a Resolution)>,
        byte: TextSize,
    ) -> Option<Resolution> {
        table
            .into_iter()
            .filter(|(range, _)| range.start() <= byte && byte <= range.end())
            .min_by_key(|(range, _)| (range.len(), byte == range.end(), range.start()))
            .map(|(_, res)| *res)
    }
    match smallest(rf.resolutions(), byte) {
        Some(res) if !matches!(res, Resolution::Deferred(_)) => Some(res),
        deferred_or_none => inferred
            .and_then(|i| smallest(i.member_resolutions(), byte))
            .or(deferred_or_none),
    }
}

fn env_of(dlls: &[&std::path::Path]) -> AssemblyEnv {
    let bytes: Vec<Vec<u8>> = dlls
        .iter()
        .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("read {p:?}: {e}")))
        .collect();
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(|b| Ecma335Assembly::parse(b).expect("parse assembly"))
        .collect();
    AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
}

/// What we answer at a graded record.
#[derive(Clone, Copy, Debug)]
enum Ours {
    /// A commit to exactly the record's target.
    Commit(Resolution),
    /// No commit.
    Decline,
    /// A commit to the type beside an implied-suffix module where FCS binds
    /// the module: a known wrong answer on main (#1336), pinned here so that
    /// it cannot spread or vanish unnoticed.
    CompanionTypeForModule,
}

/// One graded record.
struct Graded {
    key: String,
    target: Target,
    decl: AssemblyDecl,
    ours: Ours,
}

#[test]
fn every_module_suffix_name_agrees_exactly_with_fcs() {
    let cells = Cell::all();
    let mut fixture = String::from("namespace Lib\n\n");
    for cell in &cells {
        writeln!(fixture, "// {}", cell.label()).unwrap();
        fixture.push_str(&cell.source());
        fixture.push('\n');
    }
    let fixture_dll = ensure_module_suffix_fixture_built(&fixture);
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture_dll]);

    let lines: Vec<Line> = cells
        .iter()
        .flat_map(Cell::lines)
        .chain(fsharp_core_lines())
        .chain(hidden_lines())
        .collect();
    let mut src = String::from("module Probe\n\n");
    let mut graded_at: Vec<(usize, String, Target)> = Vec::new();
    for l in &lines {
        let start = src.len();
        src.push_str(&l.text);
        src.push('\n');
        for (end, text, target) in &l.segments {
            graded_at.push((start + end, format!("{} {text}", l.name), target.clone()));
        }
    }
    let path = temp_fs_file("module_suffix_grid", &src);
    let json = invoke_fcs_dump_project_with_refs(&[path.as_path()], &[fixture_dll]);
    let fcs = parse_fcs_uses_project(&json, &[(path.clone(), src.clone())]);
    let _ = std::fs::remove_file(&path);
    let uses = &fcs
        .iter()
        .find(|f| f.path.file_name() == path.file_name())
        .expect("FCS uses for the probe file")
        .uses;
    assert!(
        fcs.iter().all(|f| f.errors.is_empty()),
        "FCS reports errors on the probe file: {:?}",
        fcs.iter().map(|f| &f.errors).collect::<Vec<_>>()
    );

    let parsed = parse(&src);
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let tree = SourceFile::Impl(ImplFile::cast(parsed.root).expect("impl file"));
    let qnof = qualified_names(std::slice::from_ref(&tree), std::slice::from_ref(&path))
        .pop()
        .expect("one file's names");
    let files = [ProjectFile::new(tree, qnof, recovery)];
    let proj = resolve_project_files(&files, &env);
    let inferred = infer_project(&files, &proj, &env);
    let rf = proj.file(0);

    let mut failures: Vec<String> = unmodelled_project_binder_failures(
        "module_suffix_name_grid",
        &proj,
        &[(path.clone(), src.clone())],
        &fcs,
    );
    let mut graded: Vec<Graded> = Vec::new();
    for (end, key, target) in graded_at {
        let at: Vec<&NormalisedProjectUse> = uses
            .iter()
            .filter(|u| !u.is_from_definition && u.end == end)
            .collect();
        let Some(u) = at.first().copied() else {
            failures.push(format!("  {key} [NO FCS RECORD]"));
            continue;
        };
        let identity = |o: &NormalisedProjectUse| {
            (
                o.start,
                o.assembly.clone(),
                o.full_name.clone(),
                o.kind.clone(),
                o.name.clone(),
                o.declaring_namespace.clone(),
                o.declaring_path.clone(),
                o.is_constructor,
                o.generic_arity,
                o.logical_name.clone(),
            )
        };
        if at.iter().any(|o| identity(o) != identity(u)) {
            failures.push(format!("  {key} [AMBIGUOUS FCS RECORDS] {at:?}"));
            continue;
        }
        // The oracle pin: FCS's structural fields name the target.
        let (namespace, path, kind) = target.fcs_structural();
        let reported = (
            u.assembly.as_deref(),
            u.declaring_namespace
                .as_deref()
                .map(|n| n.split('.').map(str::to_string).collect::<Vec<_>>())
                .unwrap_or_default(),
            u.declaring_path.clone().unwrap_or_default(),
            u.kind.as_deref(),
            // A value's leaf is its logical name (`op_PlusPlusPlus`), the
            // domain our members are named in; FCS quotes a display name that
            // is not an identifier.
            match (target.sort, u.logical_name.as_deref()) {
                (Sort::Value, Some(logical)) => logical,
                _ => u
                    .name
                    .strip_prefix("``")
                    .and_then(|n| n.strip_suffix("``"))
                    .unwrap_or(&u.name),
            },
        );
        let expected = (
            Some(target.assembly),
            namespace,
            path,
            Some(kind),
            target.leaf.as_str(),
        );
        if reported != expected {
            failures.push(format!(
                "  {key} [FCS PIN]\n    expected {expected:?}\n    FCS      {reported:?}"
            ));
            continue;
        }
        let Some(decl) = assembly_decl(u) else {
            failures.push(format!("  {key} [FCS NAMES NO ASSEMBLY DECL] {u:?}"));
            continue;
        };
        let ours = served(rf, inferred.file(0), u)
            .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
        let ours = match ours {
            None => Ours::Decline,
            Some(res) => {
                let named = our_target(&env, res);
                let companion_type_for_module = target.sort == Sort::Module
                    && named.as_ref().is_some_and(|n| {
                        n.sort == Sort::Type
                            && Target {
                                sort: Sort::Module,
                                ..n.clone()
                            } == target
                    });
                if named.as_ref() == Some(&target) {
                    Ours::Commit(res)
                } else if companion_type_for_module {
                    Ours::CompanionTypeForModule
                } else {
                    failures.push(format!(
                        "  {key} [WRONG ANSWER]\n    target {target:?}\n    ours   {named:?} ({res:?})"
                    ));
                    continue;
                }
            }
        };
        graded.push(Graded {
            key,
            target,
            decl,
            ours,
        });
    }

    // Every answer naming a graded target, read off the environment rather
    // than taken from the resolver, so that the comparator is graded on the
    // answers the resolver declines or gets wrong as well.
    let targets: HashSet<&Target> = graded.iter().map(|g| &g.target).collect();
    let mut answers: Vec<(Target, Resolution)> = Vec::new();
    for handle in env.all_handles() {
        let candidates = std::iter::once(Resolution::Entity(handle))
            .chain(env.member_indices(handle).map(|idx| Resolution::Member {
                parent: handle,
                idx,
            }))
            .chain(
                env.union_case_index(handle, "UC")
                    .map(|case| Resolution::UnionCase {
                        union: handle,
                        case,
                    }),
            );
        for res in candidates {
            // An extension member is never a record's target here, and is an
            // answer against every record.
            let graded_or_twin = |t: &Target| targets.contains(t) || t.sort == Sort::Extension;
            if let Some(target) = our_target(&env, res).filter(graded_or_twin) {
                answers.push((target, res));
            }
        }
    }
    // A target with no answer is one the projection does not hold: pinned,
    // since a lost answer is a lost check (the skipped literal `Lit.Bar`).
    let mut unanswered: Vec<String> = targets
        .iter()
        .filter(|target| !answers.iter().any(|(t, _)| t == **target))
        .map(|target| {
            format!(
                "~ no answer in the environment: {}\tthe projection holds none",
                target.describe()
            )
        })
        .collect();
    unanswered.sort();
    // Every extension member the fixture declares is an answer, or the pairs
    // meant to tell it from the value of its name are never graded.
    for cell in &cells {
        let inner = cell.compiled_chain(cell.chain.len());
        for (module, leaf) in [
            ("Ext", "Foo"),
            ("Ext", "(+++)"),
            ("Clash", "Foo"),
            ("Lit", "Bar"),
        ] {
            let mut enclosing = inner.clone();
            enclosing.push(module.to_string());
            let expected = cell.target(enclosing, leaf, Sort::Extension);
            if !answers.iter().any(|(t, _)| *t == expected) {
                failures.push(format!(
                    "  {} [EXTENSION MEMBER NOT AN ANSWER]",
                    expected.describe()
                ));
            }
        }
    }

    let hidden_extension = hidden_target(&["HiddenModule"], "Foo", Sort::Extension);
    if !answers.iter().any(|(t, _)| *t == hidden_extension) {
        failures.push(format!(
            "  {} [EXTENSION MEMBER NOT AN ANSWER]",
            hidden_extension.describe()
        ));
    }

    // The comparator accepts a pairing exactly when the answer and the record
    // name the same target.
    //
    // These exceptions are known, all outside the structural route, where the
    // rendered full names of two distinct declarations agree:
    //
    // - two declarations of one name and different sorts in one place (a type
    //   and the module beside it, a value and a nested module), since the
    //   comparator compares no sort on the rendered route (#1337);
    // - a value whose one quoted name holds a dot (``` ``Nested.f`` ```) and a
    //   value of the plain name in a nested module (`Nested.f`), since the
    //   rendered comparison drops the quotes (#1344);
    // - an extension member and the module function of its name beside it,
    //   which agree in place, name and FCS's kind (#1367);
    // - an extension member the projection names by its compiled name
    //   (`String.Foo`) and the function of that quoted name beside it (#1406).
    //
    // Each such pair the comparator accepts is pinned by its answer and its
    // record, and the structural route alone must still refuse it.
    let mut rendered_only_pairs: Vec<String> = Vec::new();
    for (target, res) in &answers {
        let ours_name = assembly_resolution_decl(&env, *res).full_name;
        for record in &graded {
            let same = *target == record.target;
            let agrees = assembly_answer_agrees(&env, *res, &record.decl);
            let rendered_alike =
                !same && assembly_full_name_agrees(&ours_name, &record.decl.full_name);
            let twin = rendered_alike
                && Target {
                    sort: record.target.sort,
                    ..target.clone()
                } == record.target;
            let unquoted = rendered_alike
                && target.sort == record.target.sort
                && (target.leaf.contains('.') || record.target.leaf.contains('.'));
            // An extension member the projection could not attribute, named
            // by its compiled name (`String.Foo`), against the function of
            // that quoted name beside it (#1406).
            let compiled = rendered_alike
                && target.sort == Sort::Extension
                && record.target.sort == Sort::Value
                && target.enclosing == record.target.enclosing
                && target.namespace == record.target.namespace;
            if twin || unquoted || compiled {
                if agrees {
                    rendered_only_pairs.push(format!(
                        "~ only the rendered route accepts {} against {}\t{}",
                        target.describe(),
                        record.key,
                        match (twin, target.sort, record.target.sort) {
                            (true, Sort::Extension, _) | (true, _, Sort::Extension) => "#1367",
                            (true, _, _) => "#1337",
                            (false, _, _) if compiled => "#1406",
                            (false, _, _) => "#1344",
                        }
                    ));
                }
                // The record with its rendering withheld, so that only the
                // structural route can accept it.
                let unrendered = AssemblyDecl {
                    full_name: String::new(),
                    ..record.decl.clone()
                };
                if assembly_full_name_agrees_for(&env, *res, &ours_name, &unrendered) {
                    failures.push(format!(
                        "  {ours_name} ({:?}) against {} [STRUCTURAL ROUTE CERTIFIES A TWIN]",
                        target.sort, record.key
                    ));
                }
                continue;
            }
            // The structural route certifies no member of a module holding an
            // extension member, so the module function beside one is refused
            // where its rendering is not ours: a known decline, pinned (#1367).
            let beside_an_extension = || {
                answers.iter().any(|(other, _)| {
                    other.sort == Sort::Extension
                        && other.enclosing == target.enclosing
                        && other.namespace == target.namespace
                })
            };
            if same && !agrees && target.sort == Sort::Value && beside_an_extension() {
                rendered_only_pairs.push(format!(
                    "~ declined, its module holds an extension member: {} against {}\t#1367",
                    target.describe(),
                    record.key
                ));
                continue;
            }
            if agrees != same {
                failures.push(format!(
                    "  {ours_name} ({:?}) against {} [COMPARATOR {}]\n    FCS {:?}",
                    target.sort,
                    record.key,
                    if same {
                        "REJECTS THE RIGHT ANSWER"
                    } else {
                        "ACCEPTS A WRONG ANSWER"
                    },
                    record.decl,
                ));
            }
        }
    }

    // Non-vacuity: the resolver's own commits reach the records whose rendered
    // name the rendered comparison does not accept for ours, which are the
    // ones the structural route exists for.
    let needed_structure = graded
        .iter()
        .filter(|g| match g.ours {
            Ours::Commit(res) => !assembly_full_name_agrees(
                &assembly_resolution_decl(&env, res).full_name,
                &g.decl.full_name,
            ),
            Ours::Decline | Ours::CompanionTypeForModule => false,
        })
        .count();

    // Must-commit: the shape #1002 found.
    for g in graded
        .iter()
        .filter(|g| g.key.starts_with("core_parallel_init "))
    {
        if !matches!(g.ours, Ours::Commit(_)) {
            failures.push(format!("  {} [MUST COMMIT]", g.key));
        }
    }

    let mut by_class: std::collections::BTreeMap<String, Vec<&String>> = Default::default();
    for f in &failures {
        let class = f
            .split_once('[')
            .and_then(|(_, rest)| rest.split_once(']'))
            .map_or("?", |(class, _)| class);
        by_class.entry(class.to_string()).or_default().push(f);
    }
    let mut report = String::new();
    for (class, items) in &by_class {
        writeln!(report, "{class}: {}", items.len()).unwrap();
        for item in items.iter().take(12) {
            writeln!(report, "{item}").unwrap();
        }
    }
    assert!(
        failures.is_empty(),
        "module-suffix grid: {} failures, by class (12 shown per class):\n{report}",
        failures.len()
    );
    assert!(
        needed_structure > 0,
        "no committed answer needed the structural name: the grid no longer reaches its subject"
    );

    let entries = graded
        .iter()
        .map(|g| {
            format!(
                "{}\t{}\t{}",
                g.key,
                g.decl.full_name,
                match g.ours {
                    Ours::Commit(_) => "commit",
                    Ours::Decline => "decline",
                    Ours::CompanionTypeForModule => "wrong: the companion type (#1336)",
                }
            )
        })
        .chain(rendered_only_pairs)
        .chain(unanswered);
    check_manifest(
        "module_suffix_name_grid",
        &Manifest::from_entries(entries).expect("manifest entries"),
        &regenerate("module_suffix_name_grid::"),
    );
}
