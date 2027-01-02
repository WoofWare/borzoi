//! Resolution and inference cost work linear in the length of every flat
//! repetition form of the grammar.
//!
//! A walk that re-reads what came before at each step — a scope scanned from
//! the top for every name, a dotted path's segments counted again for each
//! segment, a module's declarations searched for its attributes once per
//! declaration — is quadratic in the repeat count, and nothing else notices:
//! the answers are right, the corpus files are short, and a generated file of
//! a few thousand bindings takes seconds on every keystroke.
//!
//! Each shape is resolved and inferred at `n` and [`FACTOR`]` * n` repeats, and
//! each walk's work must grow by at most [`MAX_RATIO`] (linear is 8, quadratic
//! 64). A shape that nests once per repeat stops growing at the parser's
//! height bound, so its ratio falls to about 1.
//!
//! So the tree's *height* is a second dimension, held by its own test: a walk
//! that re-reads the path from the root at each level — a container path
//! hashed once per prefix for every type name, each pattern's subtree walked
//! again for every pattern above it — is quadratic in the height, and a
//! repeat count that crosses the bound cannot see it. Every shape the parser
//! stops at the bound is measured at an eighth of its tallest clean count and
//! at that count; every shape that can sit in nested modules is measured,
//! at a fixed length, under [`MODULE_NEST`]` / `[`FACTOR`] modules and under
//! [`MODULE_NEST`].
//!
//! The shapes are [`SHAPES`], every repetition form of the grammar, and
//! [`FLAT_FORMS`]: repeats that real files make long — bindings that use
//! earlier ones, statements, types, opens — which the grammar's table holds
//! only in a form that binds or uses nothing.
//!
//! The measure is the instructions each walk retires
//! ([`process_instructions`]). The count moves by a few percent between runs,
//! however loaded the machine; a clock, even the thread's CPU clock, reads a
//! walk as however fast a shared core ran it, which load moves by more than
//! the bound's margin. Only the instruction count sees every walk at once: an
//! allocation count misses a scan that allocates nothing, and a counter in
//! the walk misses work outside the operation it counts. The kernel counts
//! instructions per process, so the walks run in a child copy of the test
//! binary ([`COST_CHILD`]), where no other test runs.
//!
//! Only macOS counts them, so on any other platform both tests are ignored:
//! there they hold nothing. Every pre-push gate runs on macOS; CI's Linux
//! runners do not run them (#1220).

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::common::tier_corpus::entity;
use borzoi_assembly::existence::{ExistenceIndex, ExtensionRow, IndexLayer, PickleLayer};
use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity, EntityKind, Member};
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile};
use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::instructions::process_instructions;
use borzoi_oracle_harness::repetition_shapes::{
    Case, Form, Kind, LONG, MODULE_NEST, SHAPES, SHORT, Shape, nestable_shapes,
    nested_in_modules_at, tallest_clean_count, tallest_clean_height,
};
use borzoi_oracle_harness::stack_probe;
use borzoi_sema::{
    AbbreviationVisibility, AssemblyEnv, AssemblyProjectionInput, ExistenceInput, ProjectFile,
    Resolution, SourceFile, SyntaxRecovery, WALK_STACK_BYTES, infer_project, qualified_names,
    resolve_project_files,
};

/// How many times longer the long form is than the short. A walk's fixed cost
/// per repeat is large beside a quadratic term's at any length a test can
/// afford, so the spread must be wide for the quadratic term to show: from
/// `n` to `4n`, a scope scanned once per binding grew a debug build's
/// resolution only 7.7x.
const FACTOR: usize = 8;

/// The most a walk's work may grow from `n` to [`FACTOR`]` * n` repeats: twice
/// linear, and a quarter of quadratic.
const MAX_RATIO: f64 = 16.0;

/// Added to the instructions allowed, so a walk that does almost nothing at
/// either length (a shape the walk declines at once, a nested shape stopped
/// at the bound) does not fail on the instructions the kernel spends in the
/// process meanwhile, which vary from run to run. Well under a thousandth of
/// a typical long walk.
const INSTRUCTION_SLACK: u64 = 1_000_000;

/// The repeat count at the short length. `BORZOI_SCALING_N` overrides it.
const N: usize = 512;

const fn flat(
    name: &'static str,
    head: &'static str,
    unit: &'static str,
    tail: &'static str,
) -> Shape {
    Shape {
        name,
        kind: Kind::Impl,
        head,
        unit,
        tail,
        indent: 0,
    }
}

/// Flat repeats real files make long, with names that resolve to something:
/// [`PRELUDE`](borzoi_oracle_harness::repetition_shapes::PRELUDE) binds `f`
/// and `b`.
const FLAT_FORMS: &[Shape] = &[
    flat("lets_using_earlier", "", "let a = f b\n", ""),
    flat("functions_using_earlier", "", "let a (x: int) = f x\n", ""),
    flat("module_lets", "module M =\n", "  let a = b\n", ""),
    flat(
        "namespace_module_lets",
        "namespace N\nmodule M =\n",
        "  let a = 0\n",
        "",
    ),
    // One `and` group each: a walk that reads the whole declaration for every
    // binding of it is quadratic.
    flat(
        "module_and_group",
        "let rec z (x: int) = x\n",
        "and a{i} (x: int) = x\n",
        "",
    ),
    flat(
        "local_and_group",
        "let f () =\n  let rec z (x: int) = x\n",
        "  and a{i} (x: int) = x\n",
        "  0\n",
    ),
    flat(
        "class_and_group",
        "type C() =\n  let rec z (x: int) = x\n",
        "  and a{i} (x: int) = x\n",
        "  member _.P = 0\n",
    ),
    flat("opens", "", "open System\n", ""),
    flat("records", "", "type R = { X: int }\n", ""),
    // Distinct names: a walk sets duplicate declarations aside, so identical
    // repeats never reach its per-declaration work.
    flat("distinct_unions", "", "type T{i} = C{i} of int\n", ""),
    flat("distinct_records", "", "type R{i} = { X{i}: int }\n", ""),
    flat("distinct_lets", "", "let a{i} = b\n", ""),
    flat(
        "statements",
        "let g () = ()\nlet h () =\n",
        "  g ()\n",
        "  ()\n",
    ),
    flat(
        "member_statements",
        "let h (s: string) =\n",
        "  s.Length |> ignore\n",
        "  ()\n",
    ),
    // Each condition is a decision on its parameter, which asks whether the
    // parameter's class holds a variable older than its binding.
    flat(
        "distinct_conditions",
        "",
        "let c{i} x = if x then 1 else 2\n",
        "",
    ),
    // Each `hash` instantiates a type variable that carries `equality`, one
    // constraint more in the binding, which every later unification that
    // can move it checks.
    flat(
        "constrained_statements",
        "let h (x: int) =\n",
        "  ignore (hash x)\n",
        "  ()\n",
    ),
    // N abbreviations of one name, each with a use.
    flat(
        "abbreviations_of_one_name",
        "module Top\nmodule M =\n  let x = 0\n",
        "module S{i} =\n  module P = M\n  let u = P.x\n",
        "",
    ),
    // [`library`] has a module of each of these names, so every use asks it for
    // its next name.
    flat(
        LONG_NAMES,
        "module Top\n",
        "module N{i}ModuleModuleModule =\n  let x = 0\n\
         module U{i} =\n  let u = N{i}ModuleModuleModule.x\n",
        "",
    ),
    // See [`LIBRARY_TYPES`]. One path through N types, each in the one before.
    flat(
        LIBRARY_TYPES[0],
        "module Top\nlet u =\n  A.H",
        ".N{i}",
        "\n",
    ),
    // N types, and as many extensions of one name.
    flat(
        LIBRARY_TYPES[1],
        "module Top\nopen A\n",
        "let u = H{i}.Leaf\n",
        "",
    ),
    // N extensions, of different names.
    flat(
        LIBRARY_TYPES[2],
        "module Top\nopen A\n",
        "let u = H.Leaf{i}\n",
        "",
    ),
];

/// The shape whose names a library has too.
const LONG_NAMES: &str = "long_names_of_a_library";

/// The shapes whose paths go through types of [`library_of_types`], of which there
/// are two per name. So each asks whether an extension may decide between them.
const LIBRARY_TYPES: [&str; 3] = [
    "path_of_nested_library_types",
    "types_of_a_library",
    "extensions_of_a_library",
];

/// How many names each module of [`library`] has. A real library has many more
/// than a file uses, and with few, a walk that reads them all for each use
/// hides behind the rest of the work.
const LIBRARY_NAMES: usize = 32;

/// The referenced assemblies for `src`, a source of `shape`, in the child.
fn library(shape: &Shape, src: &str) -> AssemblyEnv {
    if LIBRARY_TYPES.contains(&shape.name) {
        // An environment is built by recursion on nested types, which isn't what
        // these shapes measure.
        return on_stack_of(8 * WALK_STACK_BYTES, || library_of_types(src, false));
    }
    if shape.name != LONG_NAMES {
        return AssemblyEnv::default();
    }
    let case = stack_probe::requested_case(COST_CASE_VAR).expect("run in the child");
    let (_, core) = case.split_once('\t').expect("the parent names FSharp.Core");
    library_of_long_names(src, std::path::Path::new(core), None)
}

/// A library with a module of the name of each of the modules in `src`, each
/// with [`LIBRARY_NAMES`] values, and with one called `also`. FSharp.Core at
/// `core` lends the shape of a module.
fn library_of_long_names(src: &str, core: &std::path::Path, also: Option<&str>) -> AssemblyEnv {
    let bytes = std::fs::read(core).expect("FSharp.Core");
    let core = Ecma335Assembly::parse(&bytes).expect("FSharp.Core parses");
    let mut module = core
        .enumerate_type_defs()
        .expect("FSharp.Core's types")
        .into_iter()
        .find(|e| e.name == "OptionModule")
        .expect("FSharp.Core has `OptionModule`");
    let value = module.members.iter().find_map(|member| match member {
        Member::Method(method) => Some(method.clone()),
        _ => None,
    });
    let value = value.expect("`OptionModule` has a function");
    module.namespace.clear();
    module.members.clear();
    module.nested_types.clear();
    let names = src.lines().filter_map(|line| {
        line.strip_prefix("module ")
            .and_then(|rest| rest.strip_suffix(" ="))
    });
    let entities = names.map(|name| {
        let mut entity = module.clone();
        entity.name = name.to_string();
        entity.source_name = Some(name.to_string());
        entity.metadata_name = Some(name.to_string());
        entity.members = (0..LIBRARY_NAMES)
            .map(|n| format!("v{n}Of{name}"))
            .chain(also.map(str::to_string))
            .map(|name| {
                let mut value = value.clone();
                value.name = name;
                value.source_name = None;
                Member::Method(value)
            })
            .collect();
        entity
    });
    AssemblyEnv::from_entities(entities.collect())
}

/// A library for `src`, a source of one of [`LIBRARY_TYPES`]. For each type in a path
/// of `src` it has the type, in the namespace `A` or nested as in the path, and a
/// second one of its name in the namespace `B`. For each name that comes next in a
/// path, and each type, it has a static extension of that name: of the second type
/// of the name if `rivals`, and otherwise of one whose name is in no path.
fn library_of_types(src: &str, rivals: bool) -> AssemblyEnv {
    let paths: Vec<Vec<&str>> = src
        .lines()
        .filter_map(|line| line.rsplit(' ').next())
        .map(|path| path.strip_prefix("A.").unwrap_or(path).split('.').collect())
        .filter(|path: &Vec<&str>| path.len() > 1)
        .collect();
    let class = |namespace: Option<&str>, name: &str, nested: Vec<Entity>| {
        let namespace = namespace.iter().map(|n| (*n).to_string()).collect();
        let mut class = entity("Lib", namespace, name, EntityKind::Class, 0);
        class.nested_types = nested;
        class
    };
    let mut types = BTreeSet::new();
    let mut nexts = BTreeSet::new();
    let mut roots = Vec::new();
    for path in &paths {
        nexts.extend(path[1..].iter().copied());
        let (root, rest) = path.split_first().unwrap();
        // Nothing has the last name but the extensions.
        let between = &rest[..rest.len() - 1];
        let nested = between.iter().rev().fold(None, |inner, name| {
            Some(class(None, name, inner.into_iter().collect()))
        });
        if types.insert(*root) {
            roots.push(class(Some("A"), root, nested.into_iter().collect()));
        }
        types.extend(between.iter().copied());
    }
    for name in &types {
        roots.push(class(Some("B"), name, Vec::new()));
        roots.push(class(Some("B"), &format!("Not{name}"), Vec::new()));
    }
    let extensions = nexts.iter().flat_map(|next| {
        // As many as there are types if they have one name, and one of each name
        // if there is one type or if there are many names.
        let of = if nexts.len() == 1 { types.len() } else { 1 };
        types.iter().take(of).map(|name| ExtensionRow {
            layer: IndexLayer::Pickle,
            namespace: vec!["B".to_string()],
            enclosing: vec!["Extensions".to_string()],
            names: vec![(*next).to_string()],
            instance: Some(false),
            extends: Some(vec![
                "B".to_string(),
                format!("{}{name}", if rivals { "" } else { "Not" }),
            ]),
        })
    });
    let index = ExistenceIndex {
        il: Vec::new(),
        pickle: PickleLayer::NotFSharp,
        extensions: extensions.collect(),
        may_have_unlisted_types: false,
    };
    AssemblyEnv::from_assemblies_with_projection_knowability(vec![AssemblyProjectionInput {
        existence: ExistenceInput::Read(index),
        path: PathBuf::from("Lib.dll"),
        manifest_identity: Some(roots[0].assembly.clone()),
        roots,
        abbreviation_visibility: AbbreviationVisibility::Modelled,
        extension_index_unknowable: false,
        signature_non_authoritative: false,
        auto_opens: Vec::new(),
        type_forwarders: Vec::new(),
        doc_id_dialect: None,
        has_assembly_references: None,
        qualified_names: None,
    }])
}

/// A construct that nests between an opening and a closing half, such as a pair
/// of parentheses. [`SHAPES`] has the repeats that need no closing half.
struct Delimited {
    /// The text before the closing halves: its `unit` is the opening half.
    opening: Shape,
    closing: &'static str,
    tail: &'static str,
}

const fn delimited(
    name: &'static str,
    head: &'static str,
    open: &'static str,
    middle: &'static str,
    closing: &'static str,
    tail: &'static str,
) -> Delimited {
    Delimited {
        opening: flat(name, head, open, middle),
        closing,
        tail,
    }
}

impl Delimited {
    /// The construct nested `n` deep.
    fn source(&self, n: usize) -> String {
        self.opening.source(n) + &self.closing.repeat(n) + self.tail
    }
}

/// Patterns in parentheses, wherever a pattern can stand, and expressions whose
/// value is that of an expression inside them. A walk asks what is under each of
/// these from outside, and so may look through all of it again at each level.
///
/// None of these has a type that grows with its height. Giving each level such a
/// type costs the type's size each time, whatever the walk does.
const DELIMITED_FORMS: &[Delimited] = &[
    delimited(
        "lambda_param_parens",
        "let f = fun ",
        "(",
        "x",
        ")",
        " -> 1\n",
    ),
    delimited(
        "lambda_unit_parens",
        "let f = fun ",
        "(",
        "()",
        ")",
        " -> 1\n",
    ),
    delimited("function_param_parens", "let f ", "(", "x", ")", " = 1\n"),
    delimited("let_parens", "let ", "(", "x", ")", " = 1\n"),
    delimited("annotated_let_parens", "let ", "(", "x: int", ")", " = 1\n"),
    delimited(
        "local_let_parens",
        "let f () = (let ",
        "(",
        "x",
        ")",
        " = 1 in x)\n",
    ),
    delimited("annotated_parens", "let f (", "(", "x", ")", ": int) = 1\n"),
    delimited(
        "case_parens",
        "let f = fun (Some ",
        "(",
        "x",
        ")",
        ") -> 1\n",
    ),
    delimited(
        "tuple_patterns",
        "let f = fun ",
        "(",
        "x",
        ", _)",
        " -> 1\n",
    ),
    delimited(
        "case_patterns",
        "let f = fun ",
        "(Some ",
        "x",
        ")",
        " -> 1\n",
    ),
    delimited("let_tuple_patterns", "let ", "(", "_", ", _)", " = 1\n"),
    delimited("value_parens", "let f = ", "(", "1", ")", "\n"),
    delimited(
        "value_let_bodies",
        "let f = ",
        "(let a = 1 in ",
        "1",
        ")",
        "\n",
    ),
    delimited(
        "value_let_values",
        "let f = ",
        "(let a = ",
        "1",
        " in a)",
        "\n",
    ),
    delimited("value_lambdas", "let f = ", "(fun a -> ", "1", ")", "\n"),
    delimited(
        "value_let_lambdas",
        "let f = ",
        "(let a = (fun b -> ",
        "1",
        ") 1 in a)",
        "\n",
    ),
    delimited(
        "value_ifs",
        "let f = ",
        "(if true then ",
        "1",
        " else 2)",
        "\n",
    ),
    delimited(
        "value_let_tuples",
        "let f = ",
        "(let (_, a) = (1, ",
        "1",
        ") in a)",
        "\n",
    ),
    delimited("receivers", "let f = ", "(", "\"s\"", ").Trim()", "\n"),
    delimited(
        "let_receivers",
        "let f = ",
        "(let a = 1 in ",
        "\"s\"",
        ").Trim()",
        "\n",
    ),
    delimited("callees", "let f = ", "(", "id", " id)", "\n"),
];

/// A walk of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Walk {
    Resolution,
    Inference,
}

/// The walks known to grow faster than linear in a shape, which are not held
/// to the bound (#525). Each says why. An exempt resolution exempts the
/// shape's inference too, which reads what resolution returns.
const EXEMPT: &[(&str, Walk, &str)] = &[
    (
        "module_long_ident",
        Walk::Resolution,
        "a header of n segments declares its n - 1 enclosing namespaces, \
         each held as its own path: n² segments in all",
    ),
    (
        "distinct_records",
        Walk::Inference,
        "quadratic before the flat syntax table too (59x from 512 to 4096 \
         records on 7b4a7975); the cause is not yet diagnosed",
    ),
];

fn exempt(shape: &Shape, walk: Walk) -> bool {
    EXEMPT
        .iter()
        .any(|&(name, w, _)| name == shape.name && (w == walk || w == Walk::Resolution))
}

fn parse_kind(kind: Kind, src: &str) -> borzoi_cst::parser::Parse {
    match kind {
        Kind::Impl => parse(src),
        Kind::Sig => parse_sig(src),
    }
}

/// Run `f`, and return its result with the instructions the process retired
/// meanwhile. No other thread may run meanwhile: the count is the whole
/// process's.
fn instructions_in<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let count = || process_instructions().expect("the platform counts retired instructions");
    let before = count();
    let value = f();
    (value, count() - before)
}

/// What resolving, then (if `infer`) inferring, `src`, a source of `shape`, as a
/// one-file project
/// cost, in instructions: `[resolution, inference]`.
fn walk_work(shape: &Shape, src: &str, infer: bool) -> [u64; 2] {
    let kind = shape.kind;
    let parsed = parse_kind(kind, src);
    let root = parsed.root.clone();
    let (file, path) = match kind {
        Kind::Impl => (
            SourceFile::Impl(ImplFile::cast(root).expect("an implementation file")),
            "/probe/Probe.fs",
        ),
        Kind::Sig => (
            SourceFile::Sig(SigFile::cast(root).expect("a signature file")),
            "/probe/Probe.fsi",
        ),
    };
    let qnof = qualified_names(std::slice::from_ref(&file), &[PathBuf::from(path)])
        .pop()
        .expect("one name per file");
    let files = vec![ProjectFile::new(file, qnof, SyntaxRecovery::of(&parsed))];
    let env = library(shape, src);
    let (resolved, resolving) = instructions_in(|| resolve_project_files(&files, &env));
    let ((), inferring) = instructions_in(|| {
        if infer {
            drop(infer_project(&files, &resolved, &env));
        }
    });
    drop(resolved);
    [resolving, inferring]
}

/// `shape` at `n` repeats, after the prelude where it can stand.
fn source(shape: &'static Shape, n: usize) -> String {
    Case {
        shape,
        nested: false,
        form: Form::Long,
    }
    .source(n)
}

/// One measured pair of sources: the instructions each walk retired on the
/// short source and on the long one, which is [`FACTOR`] times longer or
/// taller.
#[derive(Clone, Debug)]
struct Measured {
    /// What the failure message calls the pair.
    label: String,
    /// The name of the shape both sources repeat, which [`EXEMPT`] lists.
    shape: String,
    /// The two sizes, in words.
    sizes: String,
    /// `[resolution, inference]` on the short source.
    short: [u64; 2],
    /// `[resolution, inference]` on the long source.
    long: [u64; 2],
}

impl Measured {
    /// Walk `short_src` and then `long_src`, inferring each unless `shape`'s
    /// inference is [`exempt`]. Run in [`COST_CHILD`], alone in its process.
    fn measure(
        label: String,
        shape: &'static Shape,
        sizes: String,
        short_src: &str,
        long_src: &str,
    ) -> Measured {
        let infer = !exempt(shape, Walk::Inference);
        let (short, long) = on_case_stack(|| {
            let short = walk_work(shape, short_src, infer);
            let long = walk_work(shape, long_src, infer);
            (short, long)
        });
        Measured {
            label,
            shape: shape.name.to_string(),
            sizes,
            short,
            long,
        }
    }

    /// The walks not [`exempt`] whose instructions grew past the bound,
    /// described.
    fn over(&self) -> Vec<String> {
        let shape = SHAPES
            .iter()
            .chain(FLAT_FORMS)
            .chain(DELIMITED_FORMS.iter().map(|form| &form.opening))
            .find(|shape| shape.name == self.shape)
            .unwrap_or_else(|| panic!("the child measured an unknown shape {}", self.shape));
        [Walk::Resolution, Walk::Inference]
            .into_iter()
            .zip(self.short.into_iter().zip(self.long))
            .filter(|&(walk, (short, long))| {
                !exempt(shape, walk) && long > (short as f64 * MAX_RATIO) as u64 + INSTRUCTION_SLACK
            })
            .map(|(walk, (short, long))| {
                format!(
                    "{}: {walk:?} retired {short} -> {long} instructions ({:.1}x) at {}",
                    self.label,
                    long as f64 / short.max(1) as f64,
                    self.sizes
                )
            })
            .collect()
    }

    /// One `|`-separated entry of a [`cost_probe_child`] report.
    fn spell(&self) -> String {
        let [rs, is] = self.short;
        let [rl, il] = self.long;
        format!(
            "{}|{}|{}|{rs} {is} {rl} {il}",
            self.label, self.shape, self.sizes
        )
    }

    fn parse(entry: &str) -> Measured {
        let mut fields = entry.split('|');
        let (Some(label), Some(shape), Some(sizes), Some(counts), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            panic!("a label, a shape, sizes and counts: {entry:?}");
        };
        let counts: Vec<u64> = counts
            .split(' ')
            .map(|count| count.parse().expect("an instruction count"))
            .collect();
        let [rs, is, rl, il] = counts[..] else {
            panic!("four counts: {entry:?}");
        };
        let (short, long) = ([rs, is], [rl, il]);
        Measured {
            label: label.to_string(),
            shape: shape.to_string(),
            sizes: sizes.to_string(),
            short,
            long,
        }
    }
}

/// The [`cost_probe_child`] entry's path, for
/// [`run_case`](stack_probe::run_case).
const COST_CHILD: &str = "walk_cost_scaling::cost_probe_child";

/// The variable a [`cost_probe_child`] reads its case from: which test's
/// pairs to measure, `flat` or `height`, then a tab and the path of
/// FSharp.Core. The parent finds that, building fcs-dump (whose output holds
/// it) if it must, as a child isn't held by the lock that keeps two builds
/// apart.
const COST_CASE_VAR: &str = "BORZOI_SEMA_WALK_COST_CASE";

/// Child entry: measure every pair of one test, alone in its process so the
/// instructions it counts are its walks' alone, and report them as
/// [`Measured`] entries joined by `;`.
#[test]
#[ignore = "child-process entry for walk_cost_scaling's work probe"]
fn cost_probe_child() {
    let Some(case) = stack_probe::requested_case(COST_CASE_VAR) else {
        return;
    };
    let (pairs, _) = case.split_once('\t').expect("the pairs and FSharp.Core");
    let measured = match pairs {
        "flat" => flat_pairs(),
        "height" => on_case_stack(height_pairs)
            .into_iter()
            .filter(|pair| selected(pair.shape.name))
            .map(|pair| {
                Measured::measure(
                    pair.name,
                    pair.shape,
                    format!("{FACTOR}x the height"),
                    &pair.short,
                    &pair.long,
                )
            })
            .collect(),
        other => panic!("an unknown cost case {other:?}"),
    };
    let facts = measured
        .iter()
        .map(Measured::spell)
        .collect::<Vec<_>>()
        .join(";");
    stack_probe::report(&facts);
}

/// Measure `case`'s pairs in a [`cost_probe_child`], print each, and fail
/// naming every walk whose work grew past the bound.
fn assert_linear(case: &str, what: &str) {
    assert!(
        process_instructions().is_some(),
        "this machine does not count retired instructions (only macOS on hardware with \
         the counters does), so this test cannot run here (#1220)"
    );
    let core = crate::common::ensure_fsharp_core_dll();
    let spelled = format!("{case}\t{}", core.display());
    let facts = match stack_probe::run_case(COST_CHILD, COST_CASE_VAR, &spelled) {
        stack_probe::Outcome::Survived(facts) => facts,
        stack_probe::Outcome::Overflowed => panic!("the {case} cost probe overflowed"),
    };
    let mut failures = Vec::new();
    let mut entries = 0;
    for entry in facts.split(';').filter(|entry| !entry.is_empty()) {
        let measured = Measured::parse(entry);
        println!(
            "{:28} instructions: resolution {} -> {}, inference {} -> {}",
            measured.label,
            measured.short[0],
            measured.long[0],
            measured.short[1],
            measured.long[1],
        );
        failures.extend(measured.over());
        entries += 1;
    }
    // A filter may name only shapes the other test measures; each name it
    // gives must be a shape.
    match std::env::var("BORZOI_SCALING_ONLY") {
        Ok(only) => {
            for name in only.split(',') {
                assert!(
                    SHAPES.iter().chain(FLAT_FORMS).any(|s| s.name == name),
                    "BORZOI_SCALING_ONLY names {name:?}, which is not a shape"
                );
            }
        }
        Err(_) => assert!(entries > 0, "the {case} cost probe measured nothing"),
    }
    assert!(
        failures.is_empty(),
        "walks grew faster than {MAX_RATIO}x over {what}:\n{}",
        failures.join("\n")
    );
}

/// Whether `BORZOI_SCALING_ONLY`, when set, selects the shape named `name`.
fn selected(name: &str) -> bool {
    std::env::var("BORZOI_SCALING_ONLY")
        .ok()
        .is_none_or(|only| only.split(',').any(|o| o == name))
}

/// Run `f` on a thread with [`WALK_STACK_BYTES`] of stack: a nesting shape
/// reaches the parser's tallest tree at these lengths.
fn on_case_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    on_stack_of(WALK_STACK_BYTES, f)
}

/// Run `f` on a thread with `bytes` of stack.
fn on_stack_of<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(bytes)
            .spawn_scoped(scope, f)
            .expect("spawn a case thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The short repeat count for a layout-nested shape, given the flat shapes'
/// `n`: a quarter of it, since the source is quadratic in the count, and low
/// enough that [`FACTOR`] times it still parses cleanly.
///
/// Past the parser's height bound the parse stops, and the rest of the
/// source, indentation included, becomes one `ERROR` token: a non-trivia
/// token whose length is quadratic in the count. A walk that reads each
/// token's text once (a signature's name screen splits it into pieces) is
/// linear in the file, yet grows 64x from `n` to [`FACTOR`]` * n` repeats
/// there, so a long form past the bound measures that token, not the walk.
fn indented_count(shape: &'static Shape, n: usize) -> usize {
    let case = Case {
        shape,
        nested: false,
        form: Form::TallestClean,
    };
    let tallest = tallest_clean_count(&case, |src| parse_kind(shape.kind, src).errors.is_empty());
    (n / 4).min(tallest / FACTOR)
}

/// Every flat repetition form's pair, at `n` and [`FACTOR`]` * n` repeats
/// (`BORZOI_SCALING_N` overrides `n`), measured. Run in [`COST_CHILD`].
fn flat_pairs() -> Vec<Measured> {
    let n = std::env::var("BORZOI_SCALING_N")
        .ok()
        .map_or(N, |s| s.parse().expect("BORZOI_SCALING_N is a count"));
    let mut measured = Vec::new();
    for shape in SHAPES.iter().chain(FLAT_FORMS) {
        if !selected(shape.name) {
            continue;
        }
        let n = if shape.indent > 0 {
            let n = on_case_stack(|| indented_count(shape, n));
            for count in [n, FACTOR * n] {
                assert!(
                    on_case_stack(|| parse_kind(shape.kind, &source(shape, count))
                        .errors
                        .is_empty()),
                    "{}: a measured source must parse cleanly at {count} repeats",
                    shape.name
                );
            }
            n
        } else {
            n
        };
        measured.push(Measured::measure(
            shape.name.to_string(),
            shape,
            format!("{n} -> {} repeats", FACTOR * n),
            &source(shape, n),
            &source(shape, FACTOR * n),
        ));
    }
    measured
}

/// In the shape of [`LONG_NAMES`], each use asks whether the library has it: it
/// has an answer, and none as soon as the library has a value of its name too.
/// Otherwise the shape would measure something else. So would the shape of many
/// abbreviations if its uses had no answer.
#[test]
fn the_shapes_about_a_librarys_modules_ask_about_them() {
    let core = crate::common::ensure_fsharp_core_dll();
    let answers = |src: &str, env: &AssemblyEnv, path: &str| -> usize {
        let parsed = parse(src);
        let file = SourceFile::Impl(ImplFile::cast(parsed.root.clone()).expect("a file"));
        let name = qualified_names(std::slice::from_ref(&file), &[PathBuf::from("/p/Probe.fs")])
            .pop()
            .expect("one name per file");
        let file = ProjectFile::new(file, name, SyntaxRecovery::of(&parsed));
        let resolved = resolve_project_files(&[file], env);
        let records = resolved.file(0).resolutions();
        records
            .iter()
            .filter(|(at, res)| src[**at].ends_with(path) && matches!(res, Resolution::Item(_)))
            .count()
    };
    let shape = |name: &str| {
        let shape = FLAT_FORMS.iter().find(|shape| shape.name == name);
        source(shape.expect("a shape"), SHORT)
    };
    let long = shape(LONG_NAMES);
    let other = library_of_long_names(&long, &core, None);
    let same = library_of_long_names(&long, &core, Some("x"));
    assert_eq!(answers(&long, &other, "Module.x"), SHORT);
    assert_eq!(answers(&long, &same, "Module.x"), 0);
    // Each type is named there as long as the extensions are of others, and no
    // longer if they may be of the type in `B`.
    for name in LIBRARY_TYPES {
        let src = shape(name);
        let types = |rivals: bool| -> usize {
            let env = library_of_types(&src, rivals);
            let parsed = parse(&src);
            let file = SourceFile::Impl(ImplFile::cast(parsed.root.clone()).expect("a file"));
            let name = qualified_names(std::slice::from_ref(&file), &[PathBuf::from("/p/P.fs")])
                .pop()
                .expect("one name per file");
            let file = ProjectFile::new(file, name, SyntaxRecovery::of(&parsed));
            let resolved = resolve_project_files(&[file], &env);
            let records = resolved.file(0).resolutions();
            records
                .iter()
                .filter(|(_, res)| matches!(res, Resolution::Entity(_)))
                .count()
        };
        let alone = types(false);
        assert!(alone >= SHORT, "{name}: {alone}");
        assert_eq!(types(true), 0, "{name}");
    }
    let many = shape("abbreviations_of_one_name");
    assert_eq!(answers(&many, &AssemblyEnv::default(), "P.x"), SHORT);
}

/// Each measured form parses without an error, whether or not this platform can
/// measure it: inference gives up on a file that doesn't, so its work would say
/// nothing.
#[test]
fn every_flat_repetition_parses_cleanly() {
    let mut failures = Vec::new();
    for shape in SHAPES.iter().chain(FLAT_FORMS) {
        for count in [1, SHORT] {
            let source = source(shape, count);
            let errors = on_case_stack(|| parse_kind(shape.kind, &source).errors);
            if !errors.is_empty() {
                failures.push(format!("{} at {count}: {errors:?}", shape.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "only macOS counts retired instructions"
)]
fn every_flat_repetition_walks_in_linear_work() {
    for (name, _, _) in EXEMPT {
        assert!(
            SHAPES.iter().chain(FLAT_FORMS).any(|s| s.name == *name),
            "exempt shape {name} is not a shape"
        );
    }
    assert_linear("flat", &format!("{FACTOR}x the repeats"));
}

/// The most repeats of a shape's body under nested modules: long enough that
/// its names, not the modules, are most of what the walks look up.
const NESTED_BODY: usize = 64;

/// A nestable shape's body: [`NESTED_BODY`] repeats, or, for a body that nests
/// once per repeat and so can reach the bound under the modules, half as many
/// as often as it takes to parse cleanly under [`MODULE_NEST`] of them.
fn nested_body(shape: &'static Shape) -> String {
    let mut repeats = NESTED_BODY;
    while repeats > SHORT
        && !parse_kind(
            shape.kind,
            &nested_source(shape, &shape.source(repeats), MODULE_NEST),
        )
        .errors
        .is_empty()
    {
        repeats /= 2;
    }
    shape.source(repeats)
}

/// `body` under `depth` nested modules, after the prelude where `shape` can
/// stand.
fn nested_source(shape: &'static Shape, body: &str, depth: usize) -> String {
    let case = Case {
        shape,
        nested: true,
        form: Form::Long,
    };
    format!("{}{}", case.prelude(), nested_in_modules_at(body, depth))
}

/// A tall input at two heights: the short one and one [`FACTOR`] times taller.
struct HeightPair {
    name: String,
    shape: &'static Shape,
    short: String,
    long: String,
}

/// Every shape the parser stops at the height bound, and every one of
/// [`DELIMITED_FORMS`], at an eighth of its
/// tallest clean count and at that count; then every nestable shape at up to
/// [`NESTED_BODY`] repeats under [`MODULE_NEST`]` / `[`FACTOR`] and under
/// [`MODULE_NEST`] modules. Each source parses cleanly, so no walk declines
/// a recovered declaration and passes vacuously.
fn height_pairs() -> Vec<HeightPair> {
    let clean = |kind: Kind, src: &str| parse_kind(kind, src).errors.is_empty();
    let mut pairs = Vec::new();
    for shape in SHAPES.iter().filter(|shape| shape.indent == 0) {
        let case = Case {
            shape,
            nested: false,
            form: Form::TallestClean,
        };
        let tallest = tallest_clean_count(&case, |src| clean(shape.kind, src));
        if tallest == case.long() {
            // Flat: as long as a case builds it, it is not near the bound.
            continue;
        }
        pairs.push(HeightPair {
            name: shape.name.to_string(),
            shape,
            short: case.source(tallest / FACTOR),
            long: case.source(tallest),
        });
    }
    for form in DELIMITED_FORMS {
        let shape = &form.opening;
        let tallest = tallest_clean_height(LONG, |n| clean(shape.kind, &form.source(n)))
            .unwrap_or_else(|| panic!("{}: nesting must reach the bound", shape.name));
        pairs.push(HeightPair {
            name: shape.name.to_string(),
            shape,
            short: form.source(tallest / FACTOR),
            long: form.source(tallest),
        });
    }
    for shape in nestable_shapes() {
        let body = nested_body(shape);
        pairs.push(HeightPair {
            name: format!("{} (nested)", shape.name),
            shape,
            short: nested_source(shape, &body, MODULE_NEST / FACTOR),
            long: nested_source(shape, &body, MODULE_NEST),
        });
    }
    for pair in &pairs {
        for src in [&pair.short, &pair.long] {
            assert!(
                clean(pair.shape.kind, src),
                "{}: a measured source must parse cleanly",
                pair.name
            );
        }
    }
    pairs
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "only macOS counts retired instructions"
)]
fn every_nesting_walks_in_linear_work_in_its_height() {
    assert_linear("height", &format!("{FACTOR}x the tree height"));
}

/// The most the memory a resolution holds may grow from a layout-nested
/// shape's depth `d` to [`FACTOR`]` * d`. The bytes a walk holds are the same
/// on every run and every machine, so the bound sits nearer linear (8) than
/// [`MAX_RATIO`] does, and far below quadratic (64).
const MAX_MEMORY_RATIO: f64 = 12.0;

/// `nested_modules` under a `module` header: an anonymous root's modules
/// export nothing, so only a named root reaches the walk's export path.
static NAMED_NESTED_MODULES: Shape = Shape {
    name: "named_nested_modules",
    kind: Kind::Impl,
    head: "module N\n",
    unit: "module M =\n",
    tail: "let x = 0\n",
    indent: 2,
};

/// The shapes whose working memory is known to grow faster than linear, each
/// with why. Memory is deterministic, so an entry is held exactly: a shape
/// listed here that comes back within [`MAX_MEMORY_RATIO`] fails until its
/// entry is removed.
const MEMORY_EXEMPT: &[(&str, &str)] = &[];

/// The shapes [`nested_modules_resolve_in_linear_memory_in_their_depth`]
/// measures: every layout-nested shape, and [`NAMED_NESTED_MODULES`].
fn memory_shapes() -> impl Iterator<Item = &'static Shape> {
    SHAPES
        .iter()
        .filter(|shape| shape.indent > 0)
        .chain([&NAMED_NESTED_MODULES])
}

/// The [`memory_probe_child`] entry's path, for
/// [`run_case`](stack_probe::run_case).
const MEMORY_CHILD: &str = "walk_cost_scaling::memory_probe_child";

/// The variable a [`memory_probe_child`] reads its case from: a shape's name
/// and a repeat count.
const MEMORY_CASE_VAR: &str = "BORZOI_SEMA_WALK_MEMORY_CASE";

/// What resolving a source holds, in bytes beyond what was held before it
/// began.
#[derive(Clone, Copy, Debug)]
struct ResolutionBytes {
    /// The most held at once.
    peak: usize,
    /// What the result holds once the walk has returned.
    result: usize,
}

impl ResolutionBytes {
    /// What the walk held at its peak beyond its result: its working state.
    fn working(self) -> usize {
        self.peak.saturating_sub(self.result)
    }

    fn spell(self) -> String {
        format!("{} {}", self.peak, self.result)
    }

    fn parse(facts: &str) -> ResolutionBytes {
        let (peak, result) = facts.split_once(' ').expect("a peak and a result");
        ResolutionBytes {
            peak: peak.parse().expect("a byte count"),
            result: result.parse().expect("a byte count"),
        }
    }
}

/// What resolving `src` as a one-file project holds.
fn resolution_bytes(kind: Kind, src: &str) -> ResolutionBytes {
    let parsed = parse_kind(kind, src);
    let root = parsed.root.clone();
    let (file, path) = match kind {
        Kind::Impl => (
            SourceFile::Impl(ImplFile::cast(root).expect("an implementation file")),
            "/probe/Probe.fs",
        ),
        Kind::Sig => (
            SourceFile::Sig(SigFile::cast(root).expect("a signature file")),
            "/probe/Probe.fsi",
        ),
    };
    let qnof = qualified_names(std::slice::from_ref(&file), &[PathBuf::from(path)])
        .pop()
        .expect("one name per file");
    let files = vec![ProjectFile::new(file, qnof, SyntaxRecovery::of(&parsed))];
    let env = AssemblyEnv::default();
    let base = alloc_limit::live_bytes();
    alloc_limit::reset_peak();
    let resolved = resolve_project_files(&files, &env);
    let bytes = ResolutionBytes {
        peak: alloc_limit::peak_bytes().saturating_sub(base),
        result: alloc_limit::live_bytes().saturating_sub(base),
    };
    drop(resolved);
    bytes
}

/// Child entry: resolve one shape at one repeat count, alone in its process
/// so no other test's allocations reach the counter, and report its
/// [`ResolutionBytes`].
#[test]
#[ignore = "child-process entry for walk_cost_scaling's memory probe"]
fn memory_probe_child() {
    let Some(case) = stack_probe::requested_case(MEMORY_CASE_VAR) else {
        return;
    };
    let (name, count) = case.split_once(' ').expect("a shape and a count");
    let count: usize = count.parse().expect("a count");
    let shape = memory_shapes()
        .find(|shape| shape.name == name)
        .expect("a shape's name");
    let bytes = stack_probe::on_stack(WALK_STACK_BYTES, move || {
        resolution_bytes(shape.kind, &source(shape, count))
    });
    stack_probe::report(&bytes.spell());
}

/// A walk that copies the enclosing container's path at every nested module
/// holds `d` paths of up to `d` segments at a depth of `d`: quadratic in the
/// nesting, and invisible to the work tests at any depth the parser accepts,
/// where the copies are cheap beside the rest of the walk. The bytes
/// the walk holds see it exactly. Each layout-nested shape is resolved at an
/// eighth of its tallest clean count and at that count, both parsing cleanly,
/// so neither depth measures a recovered tail.
///
/// What is held to the bound is the most the walk holds at once, the result
/// it returns included: each nested module's export declaration is held by
/// its interned id, so the result is linear in the nesting too. Under a named
/// root ([`NAMED_NESTED_MODULES`]) the fold also derives the next file's
/// indices from those declarations, so that working state is bounded as
/// well. The peak beyond the result is printed, not bounded on its own: the
/// peak can come before the whole result is built, so the difference
/// undercounts by up to the result's size, which a shallow nesting's few
/// bytes feel most.
#[test]
fn nested_modules_resolve_in_linear_memory_in_their_depth() {
    for (name, _) in MEMORY_EXEMPT {
        assert!(
            memory_shapes().any(|shape| shape.name == *name),
            "memory-exempt shape {name} is not measured"
        );
    }
    let mut failures = Vec::new();
    for shape in memory_shapes() {
        let case = Case {
            shape,
            nested: false,
            form: Form::TallestClean,
        };
        let tallest = on_case_stack(|| {
            tallest_clean_count(&case, |src| parse_kind(shape.kind, src).errors.is_empty())
        });
        let short = tallest / FACTOR;
        let long = FACTOR * short;
        let bytes = |count: usize| -> ResolutionBytes {
            match stack_probe::run_case(
                MEMORY_CHILD,
                MEMORY_CASE_VAR,
                &format!("{} {count}", shape.name),
            ) {
                stack_probe::Outcome::Survived(facts) => ResolutionBytes::parse(&facts),
                stack_probe::Outcome::Overflowed => {
                    panic!("{}: resolving {count} repeats overflowed", shape.name)
                }
            }
        };
        let (at_short, at_long) = (bytes(short), bytes(long));
        let ratio = at_long.peak as f64 / at_short.peak.max(1) as f64;
        println!(
            "{:28} peak {} B at {short} repeats -> {} B at {long} ({ratio:.1}x); \
             working {} B -> {} B; result {} B -> {} B",
            shape.name,
            at_short.peak,
            at_long.peak,
            at_short.working(),
            at_long.working(),
            at_short.result,
            at_long.result,
        );
        let exempt = MEMORY_EXEMPT.iter().any(|&(name, _)| name == shape.name);
        if exempt && ratio <= MAX_MEMORY_RATIO {
            failures.push(format!(
                "{}: exempt, yet its memory grew only {ratio:.1}x: remove its \
                 MEMORY_EXEMPT entry",
                shape.name
            ));
        } else if !exempt && ratio > MAX_MEMORY_RATIO {
            failures.push(format!(
                "{}: peak {} B at {short} repeats and {} B at {long} ({ratio:.1}x)",
                shape.name, at_short.peak, at_long.peak,
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "resolution's memory grew faster than {MAX_MEMORY_RATIO}x over {FACTOR}x the \
         nesting:\n{}",
        failures.join("\n")
    );
}

/// The most the allocations a nested shape's body costs resolution may grow
/// from [`MODULE_NEST`]` / `[`FACTOR`] enclosing modules to [`MODULE_NEST`].
/// Like the bytes a walk holds, how many allocations it makes is the same on
/// every run, so the bound sits as near linear as [`MAX_MEMORY_RATIO`].
const MAX_ALLOCATION_RATIO: f64 = 12.0;

/// What each nestable shape's body is measured against: the same modules
/// around one value that uses nothing.
const INERT_BODY: &str = "let x = 0\n";

/// The nestable shapes whose bodies' allocations are known to grow faster
/// than linear in the nesting, each with why. Allocation counts are
/// deterministic, so an entry is held exactly: a shape listed here that comes
/// back within [`MAX_ALLOCATION_RATIO`] fails until its entry is removed.
const ALLOCATION_EXEMPT: &[(&str, &str)] = &[];

/// The [`allocation_probe_child`] entry's path, for
/// [`run_case`](stack_probe::run_case).
const ALLOCATION_CHILD: &str = "walk_cost_scaling::allocation_probe_child";

/// The variable whose presence asks a child to run
/// [`allocation_probe_child`].
const ALLOCATION_CASE_VAR: &str = "BORZOI_SEMA_WALK_ALLOCATION_CASE";

/// How many allocations resolving `src` as a one-file implementation project
/// makes.
fn resolution_allocations(src: &str) -> usize {
    let parsed = parse(src);
    let file =
        SourceFile::Impl(ImplFile::cast(parsed.root.clone()).expect("an implementation file"));
    let qnof = qualified_names(
        std::slice::from_ref(&file),
        &[PathBuf::from("/probe/Probe.fs")],
    )
    .pop()
    .expect("one name per file");
    let files = vec![ProjectFile::new(file, qnof, SyntaxRecovery::of(&parsed))];
    let env = AssemblyEnv::default();
    let before = alloc_limit::allocations();
    let resolved = resolve_project_files(&files, &env);
    let made = alloc_limit::allocations() - before;
    drop(resolved);
    made
}

/// Child entry: for every nestable shape, the allocations its body costs
/// resolution beyond [`INERT_BODY`]'s under [`MODULE_NEST`]` / `[`FACTOR`]
/// and under [`MODULE_NEST`] modules, alone in its process so no other
/// test's allocations reach the counter. Reported as `name short long`
/// entries joined by `;`.
#[test]
#[ignore = "child-process entry for walk_cost_scaling's allocation probe"]
fn allocation_probe_child() {
    if stack_probe::requested_case(ALLOCATION_CASE_VAR).is_none() {
        return;
    }
    let facts = stack_probe::on_stack(WALK_STACK_BYTES, || {
        nestable_shapes()
            .map(|shape| {
                let body = nested_body(shape);
                let [short, long] = [MODULE_NEST / FACTOR, MODULE_NEST].map(|depth| {
                    resolution_allocations(&nested_source(shape, &body, depth)).saturating_sub(
                        resolution_allocations(&nested_source(shape, INERT_BODY, depth)),
                    )
                });
                format!("{} {short} {long}", shape.name)
            })
            .collect::<Vec<_>>()
            .join(";")
    });
    stack_probe::report(&facts);
}

/// A walk that does work per enclosing container for each use, and work per
/// segment of that container's path at each, costs one use time quadratic in
/// the nesting: a dotted head asking whether a module of its name contests
/// it at every enclosing container's path, copying and hashing that path
/// each time. The copies are freed at once, so the bytes the walk holds
/// ([`nested_modules_resolve_in_linear_memory_in_their_depth`]) do not see
/// them, and at a few dozen uses they are too small a share of the walk for
/// the work tests' bound to see; the allocation count under the same modules
/// with and without the body sees them exactly.
///
/// The nested modules cost allocations quadratic in their depth themselves:
/// the result names each one's export by its full qualified path. So what is
/// held to the bound is what each nestable shape's body costs beyond
/// [`INERT_BODY`]'s under the same modules, at [`MODULE_NEST`]` / `[`FACTOR`]
/// modules and at [`MODULE_NEST`]. A use that looks up through every
/// enclosing container, one probe per level, grows that by [`FACTOR`].
#[test]
fn nested_bodies_resolve_in_linear_allocations_in_their_height() {
    for (name, _) in ALLOCATION_EXEMPT {
        assert!(
            nestable_shapes().any(|shape| shape.name == *name),
            "allocation-exempt shape {name} is not measured"
        );
    }
    let facts = match stack_probe::run_case(ALLOCATION_CHILD, ALLOCATION_CASE_VAR, "all") {
        stack_probe::Outcome::Survived(facts) => facts,
        stack_probe::Outcome::Overflowed => panic!("the allocation probe overflowed"),
    };
    let mut failures = Vec::new();
    let mut measured = 0;
    for entry in facts.split(';') {
        let mut words = entry.split(' ');
        let (Some(name), Some(short), Some(long), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            panic!("a shape and two counts: {entry:?}");
        };
        let short: usize = short.parse().expect("an allocation count");
        let long: usize = long.parse().expect("an allocation count");
        measured += 1;
        let ratio = long as f64 / short.max(1) as f64;
        println!(
            "{name:28} {short} allocations under {} modules -> {long} under {MODULE_NEST} \
             ({ratio:.1}x)",
            MODULE_NEST / FACTOR
        );
        let exempt = ALLOCATION_EXEMPT.iter().any(|&(n, _)| n == name);
        if exempt && ratio <= MAX_ALLOCATION_RATIO {
            failures.push(format!(
                "{name}: exempt, yet its allocations grew only {ratio:.1}x: remove its \
                 ALLOCATION_EXEMPT entry"
            ));
        } else if !exempt && ratio > MAX_ALLOCATION_RATIO {
            failures.push(format!(
                "{name}: {short} allocations under {} modules and {long} under {MODULE_NEST} \
                 ({ratio:.1}x)",
                MODULE_NEST / FACTOR
            ));
        }
    }
    assert_eq!(
        measured,
        nestable_shapes().count(),
        "the child reports every nestable shape"
    );
    assert!(
        failures.is_empty(),
        "a nested body's resolution allocations grew faster than {MAX_ALLOCATION_RATIO}x over \
         {FACTOR}x the nesting:\n{}",
        failures.join("\n")
    );
}

/// How many allocations resolving `src` as a one-file implementation project
/// makes on the calling thread.
fn resolution_thread_allocations(src: &str) -> usize {
    let parsed = parse(src);
    let file =
        SourceFile::Impl(ImplFile::cast(parsed.root.clone()).expect("an implementation file"));
    let qnof = qualified_names(
        std::slice::from_ref(&file),
        &[PathBuf::from("/probe/Probe.fs")],
    )
    .pop()
    .expect("one name per file");
    let files = vec![ProjectFile::new(file, qnof, SyntaxRecovery::of(&parsed))];
    let env = AssemblyEnv::default();
    let before = alloc_limit::thread_allocations();
    let resolved = resolve_project_files(&files, &env);
    let made = alloc_limit::thread_allocations() - before;
    drop(resolved);
    made
}

/// The allocations a damaged file may cost beyond twice its clean twin's.
const DAMAGE_ALLOCATION_SLACK: usize = 2_000;

/// A broken declaration that spells no member keyword declares no extension
/// member, so the damage pass builds no name for it (#1221): resolving
/// `let x = a` followed by 200 index steps costs at most twice as many
/// allocations with a stray ` )` at its end as without, plus
/// [`DAMAGE_ALLOCATION_SLACK`]. Spelling each of the damaged declaration's
/// 800 tokens into the name sets costs about a hundred allocations a token.
#[test]
fn a_damaged_declaration_with_no_member_keyword_builds_no_name() {
    let clean = format!("let x = a{}\n", ".[0]".repeat(200));
    let damaged = format!("let x = a{} )\n", ".[0]".repeat(200));
    assert!(parse(&clean).errors.is_empty(), "the clean twin parses");
    assert!(
        !parse(&damaged).errors.is_empty(),
        "the damaged twin is recovered"
    );
    let [clean_count, damaged_count] = stack_probe::on_stack(WALK_STACK_BYTES, move || {
        [clean, damaged].map(|src| resolution_thread_allocations(&src))
    });
    println!("clean {clean_count} allocations, damaged {damaged_count}");
    assert!(
        damaged_count <= 2 * clean_count + DAMAGE_ALLOCATION_SLACK,
        "the damaged file made {damaged_count} allocations; its clean twin {clean_count}"
    );
}
