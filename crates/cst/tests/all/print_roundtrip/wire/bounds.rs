//! The reader's stack and memory are bounded.
//!
//! **Stack.** A wire nests at most [`MAX_DEPTH`] levels, and every walk over a
//! tree that deep (reading, writing, printing, cloning, comparing, dropping it)
//! survives on [`STACK_BYTES`]. The deep wires are every way the grammar has of
//! holding a type inside itself: for each field of the grammar that is on such a
//! way, the shortest one through it, repeated to the bound ([`nests`]). A field
//! the grammar gains is in one of them without being named here.
//!
//! **Memory.** Reading a wire holds at most [`BYTES_PER_BYTE`] bytes for each of
//! the wire's, on wires that are nearly all one list: each list of the grammar,
//! of many of its smallest elements. One long list at a time does not see a
//! constructor whose cost is the product of two (WoofWare/borzoi#1986). And a length is not trusted: lists nested
//! in lists that each claim all of the wire that is left take no more.
//!
//! Each case runs alone in a child copy of this binary, since an overflow aborts
//! the process and the memory counted is the whole process's.

use std::collections::BTreeSet;

use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::stack_probe::{self, Outcome};
use borzoi_print::tree::{Const, Expr, FileContents, ImplFile, ModuleDecl, ModuleDecls};
use borzoi_print::version::DefaultVersion;
use borzoi_print_wire::{
    Constructor, File, MAX_DEPTH, Malformed, Refusal, STACK_BYTES, TooDeep, Why, read, write,
};

use super::schema::{
    Field, SCHEMA, Shape, Step, Ty, Value, around, decode_file, smallest, steps, way,
};
use super::{check_bytes, rewritten};
use crate::common::par_map;

/// The most bytes held at once while reading a wire, for each byte of it: a
/// pattern or an expression takes a byte or two on the wire and about a hundred
/// in memory, in a vector that may be twice as long as it is full.
const BYTES_PER_BYTE: usize = 1024;

/// A type inside itself, by way of one step in particular.
struct Nest {
    /// That step.
    name: String,
    /// The steps from the type back to it, that one first.
    cycle: Vec<Step>,
    /// The steps to the type from the file.
    root: Vec<Step>,
}

impl Nest {
    /// How many levels `steps` go down, counting the values stepped from.
    fn levels(steps: &[Step]) -> usize {
        steps
            .iter()
            .filter(|s| SCHEMA.defs[s.from].is_level)
            .count()
    }

    /// The wire of a file `depth` levels deep, or one short of it by less than a
    /// turn of the cycle.
    fn wire(&self, depth: usize) -> Vec<u8> {
        // The innermost value, `smallest`, may hold levels of its own.
        fn levels_in(value: &Value, ty: &Ty) -> usize {
            match (value, ty) {
                (Value::List(vs), Ty::List(ty, _)) => {
                    vs.iter().map(|v| levels_in(v, ty)).max().unwrap_or(0)
                }
                (_, Ty::Name(name)) => {
                    let Some(def) = SCHEMA.def(name) else {
                        return 0;
                    };
                    let (values, fields) = match (value, &def.shape) {
                        (Value::Record(vs), Shape::Record(fields)) => (vs, fields),
                        (Value::Variant(tag, vs), Shape::Union(all)) => (vs, &all[*tag].fields),
                        _ => unreachable!("a value of its type"),
                    };
                    let inside = values.iter().zip(fields).map(|(v, f)| levels_in(v, &f.ty));
                    usize::from(def.is_level) + inside.max().unwrap_or(0)
                }
                _ => 0,
            }
        }
        let ty = Ty::Name(self.cycle[0].from.to_owned());
        let innermost = smallest(&ty);
        // A level beside the nest is no deeper than two below where it stands.
        let spent = Self::levels(&self.root) + levels_in(&innermost, &ty).max(3);
        let turns = (depth - spent) / Self::levels(&self.cycle);
        let (root_before, root_after) = around(&self.root);
        let (before, after) = around(&self.cycle);
        [
            root_before,
            before.repeat(turns),
            innermost.encoded(),
            after.repeat(turns),
            root_after,
        ]
        .concat()
    }
}

/// Every way the grammar has of holding a type inside itself, one for each step
/// on such a way.
fn nests() -> Vec<Nest> {
    let steps = steps();
    // A list whose body is one expression statement is no comprehension, so the
    // way back is never through one. Nor is it through a binding's attributes,
    // which one in an expression has none of (`LocalBindings`).
    let (expression, _) = SCHEMA.variant("Stmt", "Expr");
    let back = |s: Step| {
        (s.from, s.variant) != ("Stmt", Some(expression)) && s.name() != BINDING_ATTRIBUTES
    };
    steps
        .iter()
        .filter_map(|&step| {
            let mut cycle = vec![step];
            cycle.extend(way(&steps, step.to, step.from, back)?);
            Some(Nest {
                name: step.name(),
                cycle,
                root: way(&steps, "File", step.from, |_| true)?,
            })
        })
        .collect()
}

/// The one step on no way that a tree takes: only a binding in an expression
/// could lead back to it, and that has no attributes (`LocalBindings`), so its
/// wire is refused at the innermost binding.
const BINDING_ATTRIBUTES: &str = "Binding.attributes";

const CHILD: &str = "print_roundtrip::wire::bounds::probe_child";
const CASE_VAR: &str = "BORZOI_PRINT_WIRE_CASE";

/// Run every walk over the wire of `nest`, on this thread.
fn walk(nest: &Nest) {
    let bytes = nest.wire(MAX_DEPTH);
    let file = match read(&bytes) {
        Ok(file) => file,
        Err(error) => {
            let refused = Why::Refused(Refusal::Unexplained(Constructor::LocalBindings));
            assert!(
                error.why == refused && nest.name == BINDING_ATTRIBUTES,
                "{} is refused: {:?}",
                nest.name,
                error.why
            );
            return;
        }
    };
    assert!(nest.name != BINDING_ATTRIBUTES, "{} is taken", nest.name);
    assert_eq!(rewritten(&file).as_deref(), Ok(bytes.as_slice()));
    assert!(file.print().len() > MAX_DEPTH / 4);
    let copy = file.clone();
    assert!(copy == file);
    drop(copy);
    // As deep again is past the bound, whatever a turn of the cycle takes.
    let error = read(&nest.wire(2 * MAX_DEPTH)).expect_err("a wire too deep");
    assert_eq!(
        error.why,
        Why::Malformed(Malformed::TooDeep),
        "{}",
        nest.name
    );
}

/// `n` of a list's smallest elements, as the list's bytes; of a list of lists,
/// that inside the one element of the outer as well.
fn long_lists(ty: &Ty, n: usize) -> Vec<Vec<u8>> {
    let Ty::List(inner, _) = ty else {
        return Vec::new();
    };
    let of =
        |n: usize, element: &[u8]| [Value::Uint(n as u64).encoded(), element.repeat(n)].concat();
    let mut out = vec![of(n, &smallest(inner).encoded())];
    out.extend(long_lists(inner, n).iter().map(|long| of(1, long)));
    out
}

/// How much reading a file held for each byte, for a file that is nearly all the
/// list `step` leads to: the most of [`long_lists`].
fn bytes_held_per_byte(step: Step, n: usize) -> usize {
    let root = way(&steps(), "File", step.from, |_| true).expect("a way from the file");
    let (mut before, mut after) = around(&root);
    if let Some(tag) = step.variant {
        Value::Uint(tag as u64).encode(&mut before);
    }
    let fields = step.fields();
    let beside = |fields: &[Field]| -> Vec<u8> {
        fields
            .iter()
            .flat_map(|f| smallest(&f.ty).encoded())
            .collect()
    };
    before.extend(beside(&fields[..step.field]));
    after = [beside(&fields[step.field + 1..]), after].concat();
    long_lists(&fields[step.field].ty, n)
        .iter()
        .map(|list| held_per_byte(&[&before, list.as_slice(), &after].concat(), &step.name()))
        .max()
        .expect("a step to a list")
}

/// The bytes held at once while reading `bytes`, for each of them. They are a
/// file of the grammar, so that they are read to the end: a list of one name many
/// times may be refused then, and what reading it took still counts.
fn held_per_byte(bytes: &[u8], what: &str) -> usize {
    assert!(
        decode_file(bytes).is_some(),
        "{what} is no file of the grammar"
    );
    held_for(bytes)
}

fn held_for(bytes: &[u8]) -> usize {
    alloc_limit::reset_peak();
    let before = alloc_limit::live_bytes();
    let answer = read(bytes);
    let held = alloc_limit::peak_bytes() - before;
    drop(answer);
    held / bytes.len()
}

/// Lists in lists, each claiming every byte that is left, and none of them there.
fn lying_lengths() -> Vec<u8> {
    const FILLER: usize = 1 << 20;
    let (tuple, _) = SCHEMA.variant("Expr", "Tuple");
    let way = way(&steps(), "File", "Expr", |_| true).expect("a way to an expression");
    let (mut bytes, _) = around(&way);
    for _ in 0..MAX_DEPTH / 2 {
        Value::Uint(tuple as u64).encode(&mut bytes);
        Value::Uint(FILLER as u64).encode(&mut bytes);
    }
    // The last of them holds what is no expression.
    bytes.extend(std::iter::repeat_n(0x7f, FILLER));
    bytes
}

/// The lists of the grammar a wire can be nearly all of.
fn lists() -> Vec<Step> {
    steps()
        .into_iter()
        .filter(|s| matches!(s.fields()[s.field].ty, Ty::List(..)))
        .collect()
}

/// Child entry: `stack <n>` walks the `n`th nest, `stack all` every one, and
/// `memory` reads the wires that are nearly all one list.
#[test]
#[ignore = "child-process entry for the wire's bounds"]
fn probe_child() {
    let Some(case) = stack_probe::requested_case(CASE_VAR) else {
        return;
    };
    let facts = match case.split_once(' ') {
        Some(("stack", which)) => {
            let which: Option<usize> = which.parse().ok();
            stack_probe::on_stack(STACK_BYTES, move || {
                let nests = nests();
                let chosen = |i: &usize| which.is_none_or(|w| w == *i);
                let walked: Vec<usize> = (0..nests.len()).filter(chosen).collect();
                walked.iter().for_each(|&i| walk(&nests[i]));
                walked.len().to_string()
            })
        }
        _ => stack_probe::on_stack(STACK_BYTES, || {
            alloc_limit::count_from_now();
            let mut worst = (held_for(&lying_lengths()), "lying lengths".to_owned());
            for step in lists() {
                worst = worst.max((bytes_held_per_byte(step, 20_000), step.name()));
            }
            format!("{} {}", worst.0, worst.1)
        }),
    };
    stack_probe::report(&facts);
}

/// The nests are every step of the grammar that can be repeated, and hold the
/// ones a reader would name first.
#[test]
fn the_nests_are_every_type_inside_itself() {
    let names: BTreeSet<String> = nests().into_iter().map(|n| n.name).collect();
    for wanted in [
        "Expr.App.func",
        "Expr.Sequential.second",
        "Pat.Or.left",
        "Type.Fun.ret",
        "ModuleBody.Rec.decls",
        "Stmt.IfThenElse.else_branch",
        "Expr.Lambda.body",
    ] {
        assert!(names.contains(wanted), "{wanted} is not among {names:?}");
    }
    // Nothing nests without passing a level, or the bound would not bound it.
    for nest in nests() {
        assert!(
            Nest::levels(&nest.cycle) > 0,
            "{} passes no level",
            nest.name
        );
    }
}

#[test]
fn every_walk_over_the_deepest_tree_survives_the_stated_stack() {
    let run = |which: &str| stack_probe::run_case(CHILD, CASE_VAR, &format!("stack {which}"));
    let nests = nests();
    match run("all") {
        Outcome::Survived(walked) => assert_eq!(walked, nests.len().to_string()),
        // One of them overflowed: find which.
        Outcome::Overflowed => {
            let outcomes = par_map(nests.len(), |i| run(&i.to_string()));
            let over: Vec<&str> = nests
                .iter()
                .zip(outcomes)
                .filter(|(_, outcome)| *outcome == Outcome::Overflowed)
                .map(|(nest, _)| nest.name.as_str())
                .collect();
            panic!("{MAX_DEPTH} levels of {over:?} overflow {STACK_BYTES} bytes");
        }
    }
}

#[test]
fn reading_holds_memory_in_proportion_to_the_wire() {
    let Outcome::Survived(facts) = stack_probe::run_case(CHILD, CASE_VAR, "memory") else {
        panic!("reading a long list overflowed")
    };
    let (held, which) = facts.split_once(' ').expect("a count and a name");
    let held: usize = held.parse().expect("a count");
    assert!(
        held <= BYTES_PER_BYTE,
        "{which} held {held} bytes for each of the wire's"
    );
    // The counting allocator is this binary's, or nothing was counted.
    assert!(held > 0, "nothing was counted");
}

/// The rest of this binary is not slowed by the memory probe: counting is every
/// thread's writing one counter, so it is on in the probe's own process alone.
#[test]
fn only_the_memory_probe_counts_allocations() {
    drop(std::hint::black_box(vec![0u8; 64]));
    assert_eq!(alloc_limit::allocations(), 0);
}

/// The writer, the reader and the document's decoder take a tree of the most
/// levels, and none of them takes one level more.
#[test]
fn the_bound_is_the_writers_the_readers_and_the_documents() {
    // The declaration, the innermost constant and `lazy`s around it.
    let file = |depth: usize| -> ImplFile<DefaultVersion> {
        let e = (0..depth - 2).fold(Expr::Const(Const::Unit), |e, _| Expr::Lazy(Box::new(e)));
        ImplFile::from(FileContents::AnonModule(
            ModuleDecls::new(vec![ModuleDecl::Expr(e)]).expect("one expression"),
        ))
    };
    crate::common::fcs_record::on_deep_stack(|| {
        let deepest = write(&file(MAX_DEPTH)).expect("a tree of the most levels");
        assert_eq!(check_bytes(&deepest), Ok(Ok(File::V11_0(file(MAX_DEPTH)))));
        assert_eq!(write(&file(MAX_DEPTH + 1)), Err(TooDeep));
        // The same wire with one more `lazy` around the outermost.
        let (lazy, _) = SCHEMA.variant("Expr", "Lazy");
        let way = way(&steps(), "File", "Expr", |s| s.from != "Expr").expect("a way");
        let outermost = around(&way).0.len();
        let lazy = Value::Uint(lazy as u64).encoded();
        assert_eq!(deepest[outermost..][..lazy.len()], lazy);
        let deeper = [&deepest[..outermost], &lazy, &deepest[outermost..]].concat();
        let answer = check_bytes(&deeper).expect("the document's answer");
        let error = answer.expect_err("a level too many");
        assert_eq!(error.why, Why::Malformed(Malformed::TooDeep));
    });
}
