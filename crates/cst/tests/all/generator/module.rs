//! A generator that is a WebAssembly module (`borzoi_generator::Module`).
//!
//! `borzoi-generator-fixture`, which is every generator of a small closed language, is
//! built as a module here, and gives through the host what it gives when it is called
//! natively. The modules that are refused, and those that meet a bound, are written out
//! in WebAssembly's text form.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use borzoi_generator::{
    Input, MAX_FUEL, MAX_INPUT_BYTES, MAX_MEMORY, Module, NotAGenerator, Output, Refusal, Request,
    Stopped, TABLE_ELEMENT_BYTES, Table, VERSION_EXPORT, Value, run,
};
use borzoi_generator_fixture::{Plan, step};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::stack_probe::{self, Limited};
use proptest::prelude::*;

use super::run::{declared, expected, plan};
use super::schema::DOCUMENT;

/// The fixture, as a module.
static FIXTURE: LazyLock<Module> = LazyLock::new(|| built("borzoi-generator-fixture"));

/// The generator that the crate `package` is, built as its author would build it.
pub fn built(package: &str) -> Module {
    Module::load(&bytes_of(package)).expect("a generator")
}

/// The bytes of [`built`].
pub fn bytes_of(package: &str) -> Vec<u8> {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("generator-modules");
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args(["rustc", "--release", "--locked", "-p", package])
        .args(["--lib", "--crate-type", "cdylib"])
        .args(["--target", "wasm32-unknown-unknown", "--target-dir"])
        .arg(&target)
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    BoundedCommand::new(cargo)
        .timeout(Duration::from_secs(900))
        .run_ok("building the generator as a module");
    let name = package.replace('-', "_");
    let module = format!("wasm32-unknown-unknown/release/{name}.wasm");
    std::fs::read(target.join(module)).unwrap()
}

/// The program `name` of the crate `package`, built.
pub fn program(package: &str, name: &str) -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("generator-modules");
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args(["build", "--locked", "-p", package, "--bin", name])
        .arg("--target-dir")
        .arg(&target)
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    BoundedCommand::new(cargo)
        .timeout(Duration::from_secs(900))
        .run_ok("building the program");
    target.join("debug").join(name)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Equivalence. Each call of the module gives the bytes that the same call does
    /// natively, and so the run ends in the same file or the same refusal.
    #[test]
    fn a_module_gives_what_its_generator_gives_natively(plan in plan()) {
        let declared = declared(0);
        let both = |input: &[u8]| {
            let output = FIXTURE.step(input);
            assert_eq!(output, Ok(step(input)));
            output
        };
        let given = run(both, plan.parameters(), &declared);
        prop_assert_eq!(&given, &run(|input| Ok(step(input)), plan.parameters(), &declared));
        prop_assert_eq!(given.ok(), expected(&plan, &declared).ok());
    }
}

/// The host's limits leave room for a file as deep as the print wire takes.
#[test]
fn a_module_gives_a_deep_file() {
    let deep = Plan {
        asks: Vec::new(),
        rounds: vec![1],
        again: false,
        // The declaration is a level, and so is the constant inside the others.
        nested: borzoi_print_wire::MAX_DEPTH - 2,
        rest: Value::Boolean(false),
    };
    let run_it = move || {
        let declared = declared(0);
        let given = run(|input| FIXTURE.step(input), deep.parameters(), &declared);
        assert_eq!(given.ok(), expected(&deep, &declared).ok());
    };
    std::thread::Builder::new()
        .stack_size(borzoi_print_wire::STACK_BYTES)
        .spawn(run_it)
        .unwrap()
        .join()
        .unwrap();
}

/// A module written with the author's library has room for the longest file there may be. All
/// the answers are in its memory at once, so it is stopped if there are too many long ones.
#[test]
fn a_module_has_room_for_the_longest_file() {
    let plan = Plan {
        asks: Vec::new(),
        rounds: vec![1],
        again: false,
        nested: 0,
        rest: Value::Boolean(false),
    };
    // The generator reads its whole input, and does nothing with an answer it didn't ask for.
    let input = |files: usize| {
        let answers = (0..files).map(|i| {
            let input = i.to_string();
            (Request::FileBytes { input }, vec![b'x'; MAX_INPUT_BYTES])
        });
        let input = Input {
            parameters: plan.parameters(),
            answers: answers.collect(),
        };
        input.write()
    };
    let none = FIXTURE.step(&input(0));
    assert!(matches!(
        none.as_deref().map(Output::read),
        Ok(Ok(Output::Done(_)))
    ));
    assert_eq!(FIXTURE.step(&input(1)), none);
    assert_eq!(FIXTURE.step(&input(2)), Err(Stopped::Memory));
}

fn load(text: &str) -> Result<Module, NotAGenerator> {
    Module::load(&wat::parse_str(text).unwrap_or_else(|error| panic!("{error}")))
}

const MEMORY: &str = r#"(memory (export "memory") 1)"#;
const ALLOCATE: &str = r#"(func (export "allocate") (param i32) (result i32) i32.const 8)"#;
const STEP: &str = r#"(func (export "step") (param i32 i32) (result i64) i64.const 0)"#;

/// A module of version 1 with these fields, one of them a function.
fn module_of(fields: &[&str]) -> String {
    module_naming(&["1"], fields)
}

/// The same, naming each of `versions` in an export.
fn module_naming(versions: &[&str], fields: &[&str]) -> String {
    let export = |version| format!(r#"(export "{VERSION_EXPORT}{version}" (func 0))"#);
    let exports: Vec<String> = versions.iter().map(export).collect();
    format!("(module {} {})", fields.join(" "), exports.join(" "))
}

/// The module whose `step` has this body, with `fields` before it.
fn stepping_wasm(fields: &str, body: &str) -> Vec<u8> {
    let step = format!(r#"(func (export "step") (param i32 i32) (result i64) {body})"#);
    wat::parse_str(module_of(&[fields, ALLOCATE, &step])).unwrap_or_else(|error| panic!("{error}"))
}

fn stepping(fields: &str, body: &str) -> Module {
    Module::load(&stepping_wasm(fields, body)).unwrap_or_else(|error| panic!("{error}"))
}

/// An import of any kind, though nothing uses it.
#[test]
fn a_module_that_imports_is_refused_naming_the_import() {
    for kind in ["(func)", "(memory 1)", "(global i32)", "(table 1 funcref)"] {
        let import = format!(r#"(import "wasi_snapshot_preview1" "clock \"get" {kind})"#);
        let memory = match kind {
            "(memory 1)" => r#"(export "memory" (memory 0))"#,
            _ => MEMORY,
        };
        let refused = load(&module_of(&[&import, memory, ALLOCATE, STEP]));
        let refused = refused.expect_err("a refusal");
        let wanted = NotAGenerator::Import {
            module: "wasi_snapshot_preview1".to_owned(),
            name: "clock \"get".to_owned(),
        };
        assert_eq!(refused, wanted, "{kind}");
        assert_eq!(
            refused.to_string(),
            r#"the module imports "clock \"get" from "wasi_snapshot_preview1", and a generator imports nothing"#
        );
    }
}

/// The host knows a module's version before it calls it. One that says none, or says several, is
/// refused, and so is one of a version that the host doesn't know, whatever else is in it.
#[test]
fn a_module_is_of_one_version_that_the_host_knows() {
    let whole = [MEMORY, ALLOCATE, STEP];
    for named in [
        &["1"][..],
        &[
            "1",
            "",
            "0",
            "01",
            "+1",
            "1a",
            "one",
            "18446744073709551616",
        ],
    ] {
        let module = load(&module_naming(named, &whole));
        assert!(module.is_ok(), "{named:?}: {module:?}");
    }
    let import = r#"(import "wasi" "clock" (func))"#;
    for fields in [&whole[..], &[ALLOCATE], &[import, MEMORY]] {
        let refused = |named: &[&str]| load(&module_naming(named, fields)).expect_err("a refusal");
        for none in [&[][..], &["0"], &["02"]] {
            let why = refused(none);
            assert_eq!(why, NotAGenerator::NoVersion);
            let says = why.to_string();
            assert!(says.contains("\"doggerel_protocol_1\""), "{says}");
            assert!(says.contains("build it again"), "{says}");
        }
        for newer in [2, 10, u64::from(u32::MAX) + 2, u64::MAX] {
            let why = refused(&[&newer.to_string()]);
            assert_eq!(why, NotAGenerator::TooNew(newer));
            let says = why.to_string();
            assert!(says.contains(&format!("version {newer} of")), "{says}");
            assert!(says.contains("Upgrade Doggerel"), "{says}");
        }
        let several = NotAGenerator::SeveralVersions(vec![1, 2]);
        assert_eq!(refused(&["1", "2"]), several);
    }
}

/// Each export left out, and each there as something else.
#[test]
fn a_module_without_a_generators_exports_is_refused() {
    assert!(load(&module_of(&[MEMORY, ALLOCATE, STEP])).is_ok());
    let says = |fields: &[&str]| load(&module_of(fields)).expect_err("a refusal").to_string();
    for (fields, name) in [
        ([ALLOCATE, STEP], "memory"),
        ([MEMORY, STEP], "allocate"),
        ([MEMORY, ALLOCATE], "step"),
    ] {
        assert_eq!(
            says(&fields),
            format!("the module does not export {name:?}")
        );
    }
    let step = |ty: &str| format!(r#"(func (export "step") {ty} unreachable)"#);
    let allocate = |ty: &str| format!(r#"(func (export "allocate") {ty} unreachable)"#);
    let wrong_steps = [
        ("(param i32 i32) (result i32)", "(i32, i32) -> (i32)"),
        ("(param i32 i32)", "(i32, i32) -> ()"),
        ("(param i32) (result i64)", "(i32) -> (i64)"),
        ("(param i64 i32) (result i64)", "(i64, i32) -> (i64)"),
        (
            "(param i32 i32) (result i64 i32)",
            "(i32, i32) -> (i64, i32)",
        ),
    ];
    for (ty, is) in wrong_steps {
        assert_eq!(
            says(&[MEMORY, ALLOCATE, &step(ty)]),
            format!(
                "the module's export \"step\" is a function {is}, not a function (i32, i32) -> (i64)"
            )
        );
    }
    let wrong_allocates = [
        ("(result i32)", "() -> (i32)"),
        ("(param i32)", "(i32) -> ()"),
    ];
    for (ty, is) in wrong_allocates {
        assert_eq!(
            says(&[MEMORY, &allocate(ty), STEP]),
            format!(
                "the module's export \"allocate\" is a function {is}, not a function (i32) -> (i32)"
            )
        );
    }
    let table = r#"(table (export "memory") 1 funcref)"#;
    assert_eq!(
        says(&[table, ALLOCATE, STEP]),
        "the module's export \"memory\" is a table, not a memory"
    );
    let global = r#"(global (export "step") i64 (i64.const 0))"#;
    assert_eq!(
        says(&[MEMORY, ALLOCATE, global]),
        "the module's export \"step\" is a global, not a function (i32, i32) -> (i64)"
    );
}

#[test]
fn bytes_that_are_no_module_are_refused() {
    let good = wat::parse_str(module_of(&[MEMORY, ALLOCATE, STEP])).unwrap();
    assert!(Module::load(&good).is_ok());
    // Half of a component's header, and a memory of 64 bits, which this host lacks.
    let component = b"\0asm\x0d\0\x01\0".to_vec();
    let wide = wat::parse_str(module_of(&["(memory i64 1)", MEMORY, ALLOCATE, STEP])).unwrap();
    let ill_typed = module_of(&[MEMORY, ALLOCATE, STEP, "(func (result i32) i64.const 0)"]);
    let cuts = (0..good.len()).map(|len| good[..len].to_vec());
    let texts = [b"module A\n".to_vec(), ill_typed.as_bytes().to_vec()];
    let ill_typed = wat::parse_str(ill_typed).unwrap();
    for bytes in cuts.chain(texts).chain([component, wide, ill_typed]) {
        match Module::load(&bytes) {
            Err(NotAGenerator::NoModule(why)) => assert!(!why.is_empty()),
            // A cut between two sections is a module, of fewer.
            Err(NotAGenerator::NoVersion) if good.starts_with(&bytes) => {}
            other => panic!("{bytes:?}: {other:?}"),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// Any bytes near a module's are answered, whatever they are, and a call is answered
    /// the same each time.
    #[test]
    fn a_disturbed_module_is_answered(at in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let body = "local.get 0 local.get 1 i32.load8_u i32.add
            i32.const 1 call_indirect (type $t) i64.extend_i32_u";
        let step = format!(r#"(func (export "step") (param i32 i32) (result i64) {body})"#);
        let fields = "(type $t (func (param i32) (result i32))) (table 3 4 funcref)
            (global $g (mut i32) (i32.const 1)) (elem (i32.const 1) func 0 0)
            (data (i32.const 65530) \"abcdef\") (start $start)
            (func $start global.get $g ref.null func i32.const 1 table.grow 0
              i32.add memory.size memory.grow i32.div_u global.set $g)";
        let module = module_of(&[MEMORY, ALLOCATE, &step, fields]);
        let mut bytes = wat::parse_str(module).unwrap();
        prop_assert!(Module::load(&bytes).unwrap().step(b"input").is_ok());
        let at = at.index(bytes.len());
        bytes[at] = byte;
        if let Ok(module) = Module::load(&bytes) {
            let given = || module.step_within(1_000_000, b"input");
            prop_assert_eq!(given(), given());
            // Whatever stops it has a name.
            prop_assert_ne!(given(), Err(Stopped::Trap("the interpreter could not run it")));
        }
    }
}

const PAGE: usize = 1 << 16;

/// Memory. What a module has at the start, what it takes as it goes and its tables all
/// count, and one byte over the bound ends the call, though the module would go on.
#[test]
fn a_module_that_needs_too_much_memory_is_stopped() {
    assert!(DOCUMENT.contains(&format!("more than {} MiB of memory", MAX_MEMORY >> 20)));
    let most = MAX_MEMORY / PAGE;
    let memory = |pages: usize| format!(r#"(memory (export "memory") {pages})"#);
    let grow =
        |pages: usize| format!("i32.const {pages} memory.grow i64.extend_i32_s drop i64.const 0");
    let nothing = "i64.const 0";
    let elements = PAGE / TABLE_ELEMENT_BYTES;
    let table = |elements: usize| format!("(table {elements} funcref)");
    let small = |rest: &str| format!("{} {rest}", memory(most - 1));
    let grow_table =
        |by: usize| format!("ref.null func i32.const {by} table.grow 0 drop i64.const 0");
    for (fields, body, fits) in [
        (memory(most), nothing.to_owned(), true),
        (memory(most + 1), nothing.to_owned(), false),
        (memory(1), grow(most - 1), true),
        (memory(1), grow(most), false),
        (small(&table(elements)), nothing.to_owned(), true),
        (small(&table(elements + 1)), nothing.to_owned(), false),
        (small(&table(1)), grow_table(elements - 1), true),
        (small(&table(1)), grow_table(elements), false),
        (small("(memory 1)"), nothing.to_owned(), true),
        (small("(memory 2)"), nothing.to_owned(), false),
    ] {
        let given = stepping(&fields, &body).step(b"");
        let wanted = if fits {
            Ok(Vec::new())
        } else {
            Err(Stopped::Memory)
        };
        assert_eq!(given, wanted, "{fields} {body}");
    }

    // What a module says itself is the most it takes is not the host's bound: it is told
    // that it has no more, and goes on.
    let own = r#"(memory (export "memory") 1 1)"#;
    let told = "i32.const 0 i32.const 1 memory.grow i32.store i64.const 4";
    assert_eq!(stepping(own, told).step(b""), Ok(vec![0xff; 4]));
}

/// Execution: a loop that never ends.
#[test]
fn a_module_that_never_finishes_is_stopped() {
    assert!(DOCUMENT.contains(&format!("{MAX_FUEL} units")));
    // Not to `MAX_FUEL`, which is some seconds.
    let given = stepping(MEMORY, "(loop br 0) unreachable").step_within(MAX_FUEL / 1000, b"");
    assert_eq!(given, Err(Stopped::Fuel));
}

const PUBLIC_FUEL_CASE: &str = "BORZOI_GENERATOR_PUBLIC_FUEL";

#[test]
fn public_step_enforces_the_documented_fuel_limit() {
    let outcome = stack_probe::run_case_limited(
        "generator::module::public_fuel_child",
        PUBLIC_FUEL_CASE,
        "step",
        Duration::from_secs(120),
    );
    assert_eq!(outcome, Limited::Survived("checked".to_owned()));
}

/// Measure the entire empty-input call in wasmi, independently of the
/// fuel the host gives its store. Both host entry points share that code.
fn measured_fuel(wasm: &[u8]) -> u64 {
    let mut config = wasmi::Config::default();
    config
        .consume_fuel(true)
        .compilation_mode(wasmi::CompilationMode::Eager);
    let engine = wasmi::Engine::new(&config);
    let module = wasmi::Module::new(&engine, wasm).unwrap();
    let mut store = wasmi::Store::new(&engine, ());
    let budget = MAX_FUEL + 1;
    store.set_fuel(budget).unwrap();
    let instance = wasmi::Instance::new(&mut store, &module, &[]).unwrap();
    let allocate = instance
        .get_typed_func::<u32, u32>(&store, "allocate")
        .unwrap();
    let step = instance
        .get_typed_func::<(u32, u32), u64>(&store, "step")
        .unwrap();
    let at = allocate.call(&mut store, 0).unwrap();
    assert_eq!(step.call(&mut store, (at, 0)).unwrap(), 0);
    budget - store.get_fuel().unwrap()
}

/// Each self-copy costs one fuel unit per 64 bytes. Measure the loop
/// overhead on short runs, then use a final copy to spend the remainder.
#[test]
#[ignore = "bounded child of public_step_enforces_the_documented_fuel_limit"]
fn public_fuel_child() {
    if stack_probe::requested_case(PUBLIC_FUEL_CASE).is_none() {
        return;
    }
    let bytes = 1 << 20;
    let workload = |rounds: u64, remainder: u64| {
        // One page beyond the 1 MiB copy leaves room for the cost of
        // the loop instructions in the final copy.
        let last = remainder * 64;
        stepping_wasm(
            r#"(memory (export "memory") 17)"#,
            &format!(
                "(local $i i32)
                 (loop $again
                   i32.const 0 i32.const 0 i32.const {bytes} memory.copy
                   local.get $i i32.const 1 i32.add local.tee $i
                   i32.const {rounds} i32.lt_u br_if $again)
                 i32.const 0 i32.const 0 i32.const {last} memory.copy
                 i64.const 0"
            ),
        )
    };
    let first = measured_fuel(&workload(1, 0));
    let per_round = measured_fuel(&workload(2, 0)) - first;
    for (need, expected) in [
        (MAX_FUEL, Ok(Vec::new())),
        (MAX_FUEL + 1, Err(Stopped::Fuel)),
    ] {
        let remaining = need - first;
        let wasm = workload(1 + remaining / per_round, remaining % per_round);
        assert_eq!(measured_fuel(&wasm), need);
        let module = Module::load(&wasm).unwrap();
        assert_eq!(module.step_within(need - 1, b""), Err(Stopped::Fuel));
        assert_eq!(module.step_within(need, b""), Ok(Vec::new()));
        assert_eq!(module.step(b""), expected, "workload requiring {need}");
    }
    stack_probe::report("checked");
}

/// Whatever a call spends its fuel on, there is an amount that it needs: with any less it
/// is stopped for its fuel and for nothing else, and with that it gives its output. The
/// amount is the call's own, whatever the module was called for before.
#[test]
fn a_call_is_stopped_for_its_fuel_exactly_where_it_has_too_little() {
    let counting = "(loop $on local.get 0 i32.const 1 i32.add local.tee 0
         i32.const 40 i32.lt_u br_if $on)";
    let called = format!("(func $f (param i32) {counting})");
    let started = "(func $start (local i32) (loop $on local.get 0 i32.const 1 i32.add
         local.tee 0 i32.const 40 i32.lt_u br_if $on)) (start $start)";
    for (fields, body) in [
        ("", counting),
        (called.as_str(), "local.get 0 call $f"),
        (started, ""),
        ("", "i32.const 1 memory.grow drop"),
        ("", "i32.const 0 i32.const 0 i32.const 4096 memory.fill"),
        ("", "i32.const 0 i32.const 64 i32.const 4096 memory.copy"),
        (
            "(table 1 funcref)",
            "ref.null func i32.const 2000 table.grow 0 drop",
        ),
        (
            "(table 2000 funcref)",
            "i32.const 0 ref.null func i32.const 2000 table.fill 0",
        ),
    ] {
        let module = || {
            stepping(
                &format!("{MEMORY} {fields}"),
                &format!("{body} i64.const 1"),
            )
        };
        let finishes = |module: &Module, fuel| match module.step_within(fuel, b"") {
            Ok(output) => {
                assert_eq!(output, [0]);
                true
            }
            Err(why) => {
                assert_eq!(why, Stopped::Fuel, "{fields} {body}: {fuel}");
                false
            }
        };
        let called_before = module();
        let needs = (0..10_000)
            .find(|fuel| finishes(&called_before, *fuel))
            .unwrap_or_else(|| panic!("{fields} {body} needs more"));
        // Most of it is what the body does, and not the calls to it.
        assert!(needs > 50, "{fields} {body}: {needs}");
        assert!((needs..needs + 100).all(|fuel| finishes(&called_before, fuel)));
        // Its first call is the only one of each of these.
        assert!(!finishes(&module(), needs - 1));
        assert!(finishes(&module(), needs), "{fields} {body}: {needs}");
    }
}

#[test]
fn a_module_that_traps_is_stopped_with_the_trap() {
    let recursive = r#"(func $f (param i64) (result i64) local.get 0 call $f i64.const 1 i64.add)"#;
    let outside = r#"(data (i32.const 65536) "x")"#;
    let elements = "(table 1 funcref) (elem (i32.const 1) func 0)";
    for (fields, body, why) in [
        ("", "unreachable", "unreachable"),
        ("", "i64.const 1 i64.const 0 i64.div_u", "zero"),
        ("", "i32.const -1 i64.load", "out of bounds"),
        (recursive, "i64.const 0 call $f", "stack"),
        // Before `step` is called at all.
        (outside, "i64.const 0", "out of bounds memory"),
        (elements, "i64.const 0", "out of bounds table"),
    ] {
        let module = stepping(&format!("{MEMORY} {fields}"), body);
        let given = module.step(b"");
        assert_eq!(given, module.step(b""));
        let Err(Stopped::Trap(trap)) = given else {
            panic!("{fields} {body}: {given:?}");
        };
        assert!(trap.contains(why), "{fields} {body}: {trap}");
    }

    // The loop's refusal is of the generator, and says the trap.
    let module = stepping(MEMORY, "unreachable");
    let refusal = run(|input| module.step(input), Table::new(), &declared(0)).unwrap_err();
    assert!(matches!(refusal, Refusal::Stopped(Stopped::Trap(_))));
    assert!(refusal.to_string().contains("unreachable"), "{refusal}");
}

/// The depth of calls that the document gives, to the call, and the size of their locals.
#[test]
fn a_module_that_calls_too_deep_is_stopped() {
    let doc = DOCUMENT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(doc.contains("calls may be 65536 deep, and have 16 MiB of locals between them"));
    // `step` calls `$down` with `calls`, which calls itself with one less, to 1.
    let given = |calls: u32, locals: usize| {
        let down = format!(
            "(func $down (param i32) (local {})
               local.get 0 i32.const 1 i32.gt_u
               if local.get 0 i32.const 1 i32.sub call $down end)",
            "i64 ".repeat(locals)
        );
        let body = format!("i32.const {calls} call $down i64.const 0");
        stepping(&format!("{MEMORY} {down}"), &body).step(b"")
    };
    let stopped = |given| matches!(given, Err(Stopped::Trap(why)) if why.contains("stack"));
    assert_eq!(given(65535, 0), Ok(Vec::new()));
    assert!(stopped(given(65536, 0)));
    // A KiB and a few cells of locals to a call.
    assert_eq!(given((16 << 10) - 1000, 128), Ok(Vec::new()));
    assert!(stopped(given(16 << 10, 128)));
}

/// Bytes that are not in the module's memory: where it says to put its input, and where it
/// says that its output is.
#[test]
fn bytes_outside_a_modules_memory_are_refused() {
    let allocating = |at: usize| {
        let allocate =
            format!(r#"(func (export "allocate") (param i32) (result i32) i32.const {at})"#);
        load(&module_of(&[MEMORY, &allocate, STEP])).unwrap()
    };
    assert_eq!(allocating(PAGE - 3).step(b"abc"), Ok(Vec::new()));
    let outside = |function, at: usize, len| {
        let at = u32::try_from(at).unwrap();
        Err(Stopped::Outside { function, at, len })
    };
    assert_eq!(
        allocating(PAGE - 2).step(b"abc"),
        outside("allocate", PAGE - 2, 3)
    );

    let giving = |at: usize, len: u32| {
        let output = (at as u64) << 32 | u64::from(len);
        stepping(MEMORY, &format!("i64.const {output}")).step(b"")
    };
    assert_eq!(giving(PAGE - 3, 3), Ok(vec![0; 3]));
    assert_eq!(giving(PAGE, 0), Ok(Vec::new()));
    assert_eq!(giving(PAGE - 2, 3), outside("step", PAGE - 2, 3));
    assert_eq!(
        giving(u32::MAX as usize, u32::MAX),
        outside("step", u32::MAX as usize, u32::MAX)
    );
}

/// A module that counts its calls counts one each time: nothing is kept.
#[test]
fn a_call_leaves_nothing_for_the_next() {
    let counting = stepping(
        &format!("{MEMORY} (global $calls (mut i32) (i32.const 0))"),
        "global.get $calls i32.const 1 i32.add global.set $calls
         i32.const 0 i32.const 0 i32.load global.get $calls i32.add i32.store
         i32.const 4 global.get $calls i32.store
         i64.const 8",
    );
    for _ in 0..3 {
        assert_eq!(counting.step(b""), Ok(vec![1, 0, 0, 0, 1, 0, 0, 0]));
    }
}

/// The same bytes on every machine, of what WebAssembly leaves to the machine: which NaN
/// it is that an operation makes. x86's own has another sign than Arm's.
#[test]
fn a_nan_is_the_same_on_every_machine() {
    let f64s = [
        "(f64.div (f64.const 0) (f64.const 0))",
        "(f64.sqrt (f64.const -1))",
        "(f64.sub (f64.const inf) (f64.const inf))",
        "(f64.add (f64.const -nan:0x8000000000123) (f64.const 1))",
        "(f64.min (f64.const nan:0x8000000000123) (f64.const 1))",
        "(f64.promote_f32 (f32.const -nan:0x400123))",
    ];
    let f32s = [
        "(f32.mul (f32.const 0) (f32.const inf))",
        "(f32.demote_f64 (f64.const -nan:0x8000000000123))",
        "(f32.nearest (f32.const -nan:0x400123))",
    ];
    let mut body = String::new();
    let mut wanted = Vec::new();
    for value in f64s {
        body += &format!("(f64.store (i32.const {}) {value}) ", wanted.len());
        wanted.extend(0x7ff8_0000_0000_0000_u64.to_le_bytes());
    }
    for value in f32s {
        body += &format!("(f32.store (i32.const {}) {value}) ", wanted.len());
        wanted.extend(0x7fc0_0000_u32.to_le_bytes());
    }
    body += &format!("i64.const {}", wanted.len());
    assert_eq!(stepping(MEMORY, &body).step(b""), Ok(wanted));
}

/// A run of a module that gives no output of the protocol ends as any generator's does.
#[test]
fn what_a_module_gives_is_read_as_any_generators_is() {
    let module = stepping(MEMORY, "i64.const 1");
    let refusal = run(|input| module.step(input), Table::new(), &declared(0)).unwrap_err();
    assert!(matches!(refusal, Refusal::Malformed(_)), "{refusal}");

    let output = Output::Refuse("no record".to_owned()).write();
    let data: String = output.iter().map(|byte| format!("\\{byte:02x}")).collect();
    let fields = format!(r#"{MEMORY} (data (i32.const 64) "{data}")"#);
    let module = stepping(
        &fields,
        &format!("i64.const {}", (64_u64 << 32) | output.len() as u64),
    );
    let refusal = run(|input| module.step(input), Table::new(), &declared(0)).unwrap_err();
    assert_eq!(refusal, Refusal::Generator("no record".to_owned()));
}
