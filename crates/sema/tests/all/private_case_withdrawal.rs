//! A library's private union cases only take answers away (#2104).
//!
//! FCS brings the cases of `type U = private | A` into scope and reports a use
//! of one as an error. So where a program is right a name never means one, and
//! knowing about them may withdraw an answer but never give another.
//!
//! Every `resolve_file` of this crate's tests checks that by a second walk of
//! the file (`src/resolve/private_case_reference.rs`). The test here gives it
//! programs that the other tests don't have: two libraries that declare random
//! things under a few names at the same paths, in both orders, and random
//! programs that open them, declare the names again and use them. It holds
//! inference to the same.
//!
//! F# isn't asked. `private_case_open_grid` says which answers are right.

use std::path::Path;

use crate::common::{
    ensure_fsharp_core_dll, ensure_private_case_pair_built, ensure_system_runtime_dll,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_sema::test_support::private_cases::{ignoring, inferred_otherwise};
use borzoi_sema::{DeclineCause, infer_project, resolve_project_files};

/// How many namespaces each library has, and how many programs use them.
const SPACES: u32 = 40;
const PROGRAMS: u32 = 120;

/// The names that everything is declared under.
const NAMES: [&str; 3] = ["Alpha", "Beta", "Gamma"];

/// What can take a name, for `$`. `#` is a number of its own.
const DECLARATIONS: &[&str] = &[
    "type U# = private | $",
    "type U# = private | $ of int",
    "type U# = private | $ of int | Rest# of int",
    "type U# = internal | $ of int",
    "type $ = private | $ of int",
    "[<System.Obsolete(\"no\", true)>]\ntype U# = private | $ of int",
    "[<RequireQualifiedAccess>]\ntype U# = private | $ of int",
    "type U# = | $ of int",
    "type U# = | $",
    "exception $ of int",
    "type $(x: int) = class end",
];

/// The same, only in a module.
const MODULE_DECLARATIONS: &[&str] = &[
    "let $ = 1",
    "let $ (x: int) = x",
    "[<Literal>]\nlet $ = 1",
    "let (|$|_|) (x: int) = if x > 0 then Some x else None",
    "let (|$|_|) (p: int) (x: int) = if x = p then Some () else None",
    "let (|$|) (p: int) (x: int) = p + x",
    "module $ =\n    let part = 1",
];

/// A program's own declarations.
const OWN: &[&str] = &[
    "let $ = 1",
    "let $ (x: int) = x",
    "let given = 1",
    "type T# = | $ of int",
    "type T# = | $",
    "let (|$|_|) (p: int) (x: int) = if x = p then Some () else None",
    "type $(x: int) = class end",
];

/// A program's uses.
const USES: &[&str] = &[
    "let v# = $",
    "let v# = $ 1",
    "let v# = ($ 1) + 1",
    "let v# = $ + 1",
    "let v# = let it = $ in it + 1",
    "let v# = $.ToString ()",
    "let v# = $.part",
    "let v# x = match x with $ -> 1 | _ -> 0",
    "let v# x = match x with $ given -> given | _ -> 0",
    "let v# x = match x with $ given rest -> rest | _ -> given",
    "let v# x = match x with $ (% given) -> given | _ -> 0",
    "let v# x = match x with $ <@ let inside = 1 in inside @> -> 1 | _ -> 0",
    "let v# ($ given) = given",
    "let v# = fun ($ (given, other)) -> given + other",
    "let ($ v#) = 1",
    "let v# = let ($ given) = $ 1 in given.ToString ()",
    "let v# = <@ $ 1 @>",
    "let v# = [ $ ] |> List.map (fun % -> %)",
];

/// A small generator of numbers, the same on every machine.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from((self.0 >> 33) % u64::from(n)).expect("below a u32")
    }

    fn of<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(u32::try_from(items.len()).expect("a short list")) as usize]
    }

    /// `text` with names for `$` and `%`, and `number` for `#`.
    fn fill(&mut self, text: &str, number: u32) -> String {
        let (name, other) = (self.of(&NAMES), self.of(&NAMES));
        text.replace('$', name)
            .replace('%', other)
            .replace('#', &number.to_string())
    }
}

/// `text` as lines of a block `depth` deep.
fn indented(text: &str, depth: usize) -> String {
    text.lines()
        .map(|line| format!("{}{line}\n", "    ".repeat(depth)))
        .collect()
}

/// One library's source, and in each namespace the types that a program can
/// open.
fn library(random: &mut Random) -> (String, Vec<Vec<String>>) {
    let mut source = String::new();
    let mut types = Vec::new();
    let mut number = 0;
    for space in 0..SPACES {
        source.push_str(&format!("namespace Space{space}\n"));
        source.push_str("type Marker = class end\n");
        let mut here = Vec::new();
        for (container, header) in [
            ("", ""),
            ("Plain.", "module Plain =\n    let marker = 1\n"),
            ("Auto.", "[<AutoOpen>]\nmodule Auto =\n    let marker = 1\n"),
        ] {
            source.push_str(header);
            // A name has one declaration in each container, as F# has it.
            for name in NAMES {
                number += 1;
                let value = !container.is_empty() && random.below(2) == 0;
                let text = match value {
                    true => random.of(MODULE_DECLARATIONS),
                    false => random.of(DECLARATIONS),
                };
                if random.below(4) == 0 {
                    continue;
                }
                let text = text.replace('$', name).replace('#', &number.to_string());
                if text.contains(&format!("type U{number} ")) {
                    here.push(format!("Space{space}.{container}U{number}"));
                }
                source.push_str(&indented(&text, usize::from(!container.is_empty())));
            }
        }
        types.push(here);
    }
    (source, types)
}

/// A program: modules in modules, each with `open`s, declarations and uses in
/// any order.
fn program(random: &mut Random, index: u32, types: &[Vec<String>]) -> String {
    let mut source = format!("module App{index}\n");
    let mut number = 0;
    let spaces = [random.below(SPACES), random.below(SPACES)];
    for outer in 0..3 {
        let mut depth = 0;
        for _ in 0..random.below(3) {
            number += 1;
            source.push_str(&indented(
                &format!("module Block{outer}In{number} ="),
                depth,
            ));
            depth += 1;
        }
        // Each name is there before any `open`, as something with a type.
        for name in NAMES {
            let own = random.of(&["let $ = 1", "let $ (x: int) = x", "let $ = \"text\""]);
            source.push_str(&indented(&own.replace('$', name), depth));
        }
        for _ in 0..16 {
            number += 1;
            let space = random.of(&spaces);
            let line = match random.below(8) {
                0 => format!("open Space{space}"),
                1 => format!("open Space{space}.Plain"),
                2 => match types[space as usize].as_slice() {
                    [] => format!("open Space{space}.Auto"),
                    here => {
                        let at = random.below(u32::try_from(here.len()).expect("a short list"));
                        format!("open type {}", here[at as usize])
                    }
                },
                3 => {
                    let own = random.of(OWN);
                    random.fill(own, number)
                }
                _ => {
                    let use_ = random.of(USES);
                    random.fill(use_, number)
                }
            };
            source.push_str(&indented(&line, depth));
        }
    }
    source
}

#[test]
fn private_cases_only_withdraw_answers() {
    let mut random = Random(2104);
    let (first, mut types) = library(&mut random);
    let (second, more) = library(&mut random);
    for (here, more) in types.iter_mut().zip(more) {
        here.extend(more);
    }
    let (first, second) = ensure_private_case_pair_built(&first, &second);
    // Without .NET's own library, inference has no type for a literal.
    let (core, runtime) = (ensure_fsharp_core_dll(), ensure_system_runtime_dll());
    let [core, runtime]: [&Path; 2] = [&core, &runtime];
    let envs = [
        env_of(&[core, runtime, first, second]),
        env_of(&[core, runtime, second, first]),
    ];

    let (mut withdrawn, mut fewer_types) = (0, 0);
    for index in 0..PROGRAMS {
        let source = program(&mut random, index, &types);
        let files = project(&[("App.fs", &source)]);
        for env in &envs {
            // This compares the two walks of the file.
            let with = resolve_project_files(&files, env);
            let without = ignoring(|| resolve_project_files(&files, env));
            let file = with.file(0);
            withdrawn += file
                .resolutions()
                .keys()
                .filter_map(|&range| file.decline_site(range))
                .filter(|site| site.cause == DeclineCause::BehindPrivateCase)
                .count();
            let (with, without) = (
                infer_project(&files, &with, env),
                infer_project(&files, &without, env),
            );
            let (Some(with), Some(without)) = (with.file(0), without.file(0)) else {
                panic!("a file that isn't inferred");
            };
            let otherwise = inferred_otherwise(with, without);
            assert!(otherwise.is_empty(), "{}\n{source}", otherwise.join("\n"));
            fewer_types += inferred_otherwise(without, with).len();
        }
    }
    eprintln!("{withdrawn} answers withdrawn, and {fewer_types} inferred ones with them");
    assert!(withdrawn > 300, "only {withdrawn} answers withdrawn");
    assert!(fewer_types > 100, "only {fewer_types} fewer types inferred");
}
