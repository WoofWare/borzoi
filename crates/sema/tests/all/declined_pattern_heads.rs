//! The names in the arguments of a pattern whose head the walk **declines**,
//! against FCS.
//!
//! F# reads each argument of an active pattern but the last as a parameter. In
//! `| Near d x` the `d` is an expression, a use of a value that is in scope already,
//! and `x` is a new name. So where the walk declines the head, `d` is neither to it,
//! and `x` is still a new name.
//!
//! Each of [`GUARDS`] is a project in which something stands between a use and the active
//! patterns it reads, most of them enough for the walk to decline the head. Each defines
//! all of [`RECOGNISERS`], or has those of a library ([`OF_A_LIBRARY`], [`EVERYWHERE`]),
//! and applies every one in each of [`POSITIONS`] and [`DECLARATIONS`]. FCS must accept the
//! project, and read each head as the active pattern, each last argument as a new name and
//! every other as the value above. In [`CONTESTED`] it must read the head as a union case.
//!
//! Every name that the walk answers in the file of the uses must be what FCS reads. And it
//! must answer every value that the file itself binds, in each place and around it, but for
//! a parameter whose head it may decline. Both hold too where the walk has not read the
//! library and FCS has. In each place it must decline some parameter, or nothing here
//! tests that place.
//!
//! Which of the walk's loops binds a pattern's names decides whether they can decline, so
//! [`POSITIONS`] and [`DECLARATIONS`] have a place for each: a module's `let`, a function's
//! or a class's, and one for all other patterns, which a `let!` reaches by a path of its
//! own. Two places are left out: a module's own `let (Near d x) = …`, which exports its
//! names whatever they are (#1847), and an or-pattern in which one name is both a
//! parameter and a new name (#2154).
//!
//! Every active pattern here hands something back, so its last argument is a new name.
//! One that hands back nothing reads that as a parameter too, which the walk doesn't see
//! (#2172). Nor does any parameter here hold a head that is one thing in a pattern and
//! another in an expression (#2168).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::test_support::missing::{Gap, lacking};
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject, resolve_project_files};

use crate::common::{
    NormalisedProjectUse, ensure_active_pattern_fixture_built,
    ensure_case_pattern_autoopen_fixture_built, ensure_fsharp_core_dll, ensure_system_runtime_dll,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
    project_oracle_binders, unmodelled_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};

/// An active pattern: its name, its definition, its type, and a use of it. In a use
/// `n` and `m` are values bound above, and `a` a new name.
struct Recogniser {
    name: &'static str,
    definition: &'static str,
    ty: &'static str,
    applied: &'static str,
}

impl Recogniser {
    /// Whether the walk has no binder for it, and so never finds it: only the text of
    /// its name makes it an active pattern (#2136).
    fn is_unknown(&self) -> bool {
        self.definition.contains("``")
    }

    /// Its name as a definition spells it.
    fn binder(&self) -> &'static str {
        self.ty.split(" : ").next().expect("a name and its type")
    }
}

const fn recogniser(
    name: &'static str,
    definition: &'static str,
    ty: &'static str,
    applied: &'static str,
) -> Recogniser {
    Recogniser {
        name,
        definition,
        ty,
        applied,
    }
}

const RECOGNISERS: &[Recogniser] = &[
    recogniser(
        "Some0",
        "let (|Some0|_|) (v : int) = if v > 2 then Some v else None",
        "(|Some0|_|) : int -> int option",
        "Some0 a",
    ),
    recogniser(
        "Some1",
        "let (|Some1|_|) (d : int) (v : int) = if v > d then Some v else None",
        "(|Some1|_|) : int -> int -> int option",
        "Some1 n a",
    ),
    recogniser(
        "Some2",
        "let (|Some2|_|) (d : int) (e : int) (v : int) = if v > d + e then Some v else None",
        "(|Some2|_|) : int -> int -> int -> int option",
        "Some2 n m a",
    ),
    recogniser(
        "All0",
        "let (|All0|) (v : int) = v + 1",
        "(|All0|) : int -> int",
        "All0 a",
    ),
    recogniser(
        "All1",
        "let (|All1|) (d : int) (v : int) = v + d",
        "(|All1|) : int -> int -> int",
        "All1 n a",
    ),
    recogniser(
        "Quoted1",
        "let ``|Quoted1|_|`` (d : int) (v : int) = if v > d then Some v else None",
        "``|Quoted1|_|`` : int -> int -> int option",
        "Quoted1 n a",
    ),
    recogniser(
        "Big",
        "let (|Big|Small|) (v : int) = if v > 2 then Big v else Small v",
        "(|Big|Small|) : int -> Choice<int, int>",
        "Big a",
    ),
];

/// Those that a library opens in every file (`Cases.Retained.Auto`).
const EVERYWHERE: &[Recogniser] = &[
    recogniser("AutoSome1", "", "", "AutoSome1 n a"),
    recogniser("AutoAll1", "", "", "AutoAll1 n a"),
];

/// Those of the active-pattern fixture's `Demo.ApShape.Recognizers`.
const OF_A_LIBRARY: &[Recogniser] = &[
    recogniser("Scale", "", "", "Scale n a"),
    recogniser("Wrapped", "", "", "Wrapped a"),
];

/// Where a pattern goes in a function's body: `@p` is the pattern, and `@s`, after it, an
/// expression of the names in it. `z` is an `int`.
const POSITIONS: &[(&str, &str)] = &[
    ("clause", "match z with\n| @p -> @s\n| _ -> n + m"),
    (
        "nested",
        "match Some z with\n| Some (@p) -> @s\n| _ -> n + m",
    ),
    ("parameter", "let inner (@p) = @s\ninner z + n + m"),
    ("lambda", "(fun (@p) -> @s) z + n + m"),
    ("ownLet", "let (@p) = z in @s"),
    ("operator", "let (+!) (@p) (w : int) = @s + w in z +! n + m"),
    // A sequence expression's `let!` defines a function here, and a builder's matches a
    // pattern, so the walk looks no head up. Nor does it answer `z` in here everywhere: a
    // builder may have an operation of any name.
    (
        "bang",
        "async { let! @p = async { return 3 } in return @s }",
    ),
    ("loop", "for @p in [z] do ignore (@s)\nn + m"),
    (
        "object",
        "{ new System.IComparable<int> with member _.CompareTo (@p) = @s }",
    ),
];

/// Where a pattern goes in a declaration of a module, marked in the same way, with `@f`
/// for a name of its own. `n` and `m` are values of the module.
const DECLARATIONS: &[(&str, &str)] = &[
    ("function", "let functionOf@f (@p) = @s"),
    ("active pattern", "let (|PatternOf@f|) (@p) = @s"),
    ("member", "type MemberOf@f() =\n    member _.M (@p) = @s"),
    (
        "class function",
        "type FunctionOf@f() =\n    let inner (@p) = @s\n    member _.M (z : int) = inner z",
    ),
    (
        "class let",
        "type LetOf@f() =\n    let (@p) = 4\n    member _.M = @s",
    ),
];

/// A project: its files, the last of which has the uses. In a file's text `@define`
/// stands for the definitions, `@type` for them in a signature, `@params` for them as
/// a function's parameters, `@use` for the uses, and a line with `@each` for one like
/// it for each recogniser's name. A line's own indentation is that of what replaces
/// it.
struct Guard {
    what: &'static str,
    recognisers: &'static [Recogniser],
    files: &'static [(&'static str, &'static str)],
}

const RECOGNISED: (&str, &str) = ("M.fs", "module M\n\n@define\n");

const NATIVE: (&str, &str) = (
    "Native.fs",
    "module Native\n\nopen System.Runtime.InteropServices\n\n[<DllImport \"native\">]\nextern int call(int x)\n",
);

/// Projects that F# accepts, and in which it reads each head as the recogniser.
const GUARDS: &[Guard] = &[
    Guard {
        recognisers: RECOGNISERS,
        what: "nothing",
        files: &[RECOGNISED, ("Use.fs", "module Use\n\nopen M\n\n@use\n")],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a literal above it",
        files: &[
            ("M.fs", "module M\n\nlet [<Literal>] @each = 1\n\n@define\n"),
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a value with an attribute above it",
        files: &[
            (
                "M.fs",
                "module M\n\nlet [<System.ComponentModel.Description \"\">] @each = 1\n\n@define\n",
            ),
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "what may be a union case beside it",
        files: &[
            ("M.fs", "module M\n\n@define\n\ntype Of@each = @each\n"),
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a module with an `extern`, opened after it",
        files: &[
            RECOGNISED,
            NATIVE,
            ("Use.fs", "module Use\n\nopen M\nopen Native\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a module's abbreviation, opened after it",
        files: &[
            RECOGNISED,
            (
                "Use.fs",
                "module Use\n\nopen M\n\nmodule Short = Microsoft.FSharp.Core.Operators\n\nopen Short\n\n@use\n",
            ),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a type, opened after it",
        files: &[
            RECOGNISED,
            (
                "Use.fs",
                "module Use\n\nopen M\nopen type System.Math\n\n@use\n",
            ),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "an `[<AutoOpen>]` module of the namespace, above",
        files: &[(
            "Use.fs",
            "namespace N\n\n[<AutoOpen>]\nmodule A =\n    @define\n\nmodule Use =\n    @use\n",
        )],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "an `[<AutoOpen>]` module of the namespace, in an earlier file",
        files: &[
            (
                "A.fs",
                "namespace N\n\n[<AutoOpen>]\nmodule A =\n    @define\n",
            ),
            ("Use.fs", "namespace N\n\nmodule Use =\n    @use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a file that is an `[<AutoOpen>]` module",
        files: &[
            ("A.fs", "[<AutoOpen>]\nmodule A\n\n@define\n"),
            ("Use.fs", "module Use\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "an abbreviation of `[<AutoOpen>]`",
        files: &[
            (
                "M.fs",
                "module M\n\ntype Auto = AutoOpenAttribute\n\n[<Auto>]\nmodule Inner =\n    @define\n",
            ),
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a recursive module, below the uses",
        files: &[("Use.fs", "module rec Use\n\n@use\n\n@define\n")],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a function whose parameters they are",
        files: &[(
            "Use.fs",
            "module Use\n\nlet hold @params () =\n    @use\n    ()\n",
        )],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a signature",
        files: &[
            ("M.fsi", "module M\n\nval @type\n"),
            RECOGNISED,
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: EVERYWHERE,
        what: "a library's `[<assembly: AutoOpen>]`",
        files: &[("Use.fs", "module Use\n\n@use\n")],
    },
    Guard {
        recognisers: OF_A_LIBRARY,
        what: "nothing, from a library",
        files: &[(
            "Use.fs",
            "module Use\n\nopen Demo.ApShape.Recognizers\n\n@use\n",
        )],
    },
    Guard {
        recognisers: OF_A_LIBRARY,
        what: "a module with an `extern`, opened after a library's",
        files: &[
            NATIVE,
            (
                "Use.fs",
                "module Use\n\nopen Demo.ApShape.Recognizers\nopen Native\n\n@use\n",
            ),
        ],
    },
];

/// Projects with a union case of each recogniser's name, declared or opened after it. F#
/// reads each head as the case and each name in its arguments as a new one, though a case
/// without a field takes none (FS0725).
const CONTESTED: &[Guard] = &[
    Guard {
        recognisers: RECOGNISERS,
        what: "a union case, declared after its `open`",
        files: &[
            RECOGNISED,
            (
                "Use.fs",
                "module Use\n\nopen M\n\ntype Of@each = @each\n\n@use\n",
            ),
        ],
    },
    Guard {
        recognisers: OF_A_LIBRARY,
        what: "a union case, opened after a library's",
        files: &[
            ("M.fs", "module M\n\ntype Of@each = @each\n"),
            (
                "Use.fs",
                "module Use\n\nopen Demo.ApShape.Recognizers\nopen M\n\n@use\n",
            ),
        ],
    },
];

impl Guard {
    /// Whether a library has the recognisers.
    fn is_of_a_library(&self) -> bool {
        self.recognisers.iter().all(|r| r.definition.is_empty())
    }

    /// Whether the recognisers are a function's parameters, of which only the type
    /// says how many parameters they take.
    fn has_parameters(&self) -> bool {
        self.files.iter().any(|(_, text)| text.contains("@params"))
    }

    /// Whether the walk finds every recogniser it can.
    fn is_open(&self) -> bool {
        self.what.starts_with("nothing")
    }
}

/// `template` with its marks filled in from `recognisers`.
fn fill(template: &str, recognisers: &[Recogniser]) -> String {
    let mut out = String::new();
    for line in template.lines() {
        let text = line.trim_start();
        let indent = &line[..line.len() - text.len()];
        let each = |f: &dyn Fn(&Recogniser) -> String| recognisers.iter().map(f).collect();
        let filled: Vec<String> = if text == "@define" {
            each(&|r| r.definition.to_string())
        } else if text.contains("@params") {
            let params: Vec<String> = each(&|r| format!("({})", r.ty));
            vec![text.replace("@params", &params.join(" "))]
        } else if text.contains("@type") {
            each(&|r| text.replace("@type", r.ty))
        } else if text.contains("@each") {
            each(&|r| text.replace("@each", r.name))
        } else if text == "@use" {
            let mut filled = vec!["let n = 1\nlet m = 2".to_string()];
            // A type can't be declared among a function's own values.
            let in_a_function = template.contains("@params");
            filled.extend(recognisers.iter().map(|r| uses(r, !in_a_function)));
            filled
        } else {
            vec![text.to_string()]
        };
        for line in filled.iter().flat_map(|text| text.lines()) {
            let _ = writeln!(out, "{}", format!("{indent}{line}").trim_end());
        }
    }
    out
}

/// Set around each `@p` and each `@s` in a filled text, until [`unmark`] takes them out.
const MARKS: [char; 2] = ['\u{2}', '\u{3}'];

/// `marked` without its [`MARKS`], and where what is between each two of them is.
fn unmark(marked: &str) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut parts = Vec::new();
    for (i, part) in marked.split(MARKS).enumerate() {
        let start = text.len();
        text.push_str(part);
        if i % 2 == 1 {
            parts.push(start..text.len());
        }
    }
    (text, parts)
}

/// A function for each of [`POSITIONS`] that applies `recogniser` there, and each of
/// [`DECLARATIONS`] that does, those with a type only where there may be `types`.
fn uses(recogniser: &Recogniser, types: bool) -> String {
    let arguments: Vec<&str> = recogniser.applied.split(' ').skip(1).collect();
    let mark = |part: &str| format!("{}{part}{}", MARKS[0], MARKS[1]);
    let (pattern, sum) = (mark(recogniser.applied), mark(&arguments.join(" + ")));
    let apply = |template: &str| template.replace("@p", &pattern).replace("@s", &sum);
    let mut out = String::new();
    for (_, declaration) in declarations(types) {
        let _ = writeln!(
            out,
            "{}",
            apply(&declaration.replace("@f", recogniser.name))
        );
    }
    for (position, body) in POSITIONS {
        let _ = writeln!(out, "let {position}Of{} (z : int) =", recogniser.name);
        let _ = writeln!(out, "    let n = 1\n    let m = 2");
        for line in apply(body).lines() {
            let _ = writeln!(out, "    {line}");
        }
    }
    out
}

/// The places in which the walk answers a parameter in the pattern itself, where it finds the
/// active pattern. In the others, which bind a function's parameters or a value, it answers
/// only its uses.
const ANSWERED_IN_THE_PATTERN: [&str; 3] = ["clause", "nested", "loop"];

/// The names of the places where [`uses`] applies a recogniser, in its order.
fn places(types: bool) -> impl Iterator<Item = &'static str> {
    let positions = POSITIONS.iter().map(|&(position, _)| position);
    declarations(types).map(|(place, _)| place).chain(positions)
}

/// The names in `part` of `source`, a recogniser's use or a sum: every word of a letter.
fn names(source: &str, part: &Range<usize>) -> Vec<(char, Range<usize>)> {
    let mut at = part.start;
    let mut names = Vec::new();
    for word in source[part.clone()].split(' ') {
        if let [name @ b'a'..=b'z'] = word.as_bytes() {
            names.push((char::from(*name), at..at + 1));
        }
        at += word.len() + 1;
    }
    names
}

/// Those of [`DECLARATIONS`] that go where there may be `types`, or may not.
fn declarations(types: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    let all = DECLARATIONS.iter().copied();
    all.filter(move |(_, text)| types || !text.starts_with("type "))
}

/// The libraries that every project here refers to.
fn libraries() -> [&'static Path; 2] {
    [
        ensure_active_pattern_fixture_built(),
        ensure_case_pattern_autoopen_fixture_built(),
    ]
}

/// The env of a project that refers to `libraries`.
fn read(libraries: &[&Path]) -> AssemblyEnv {
    let (core, runtime) = (ensure_fsharp_core_dll(), ensure_system_runtime_dll());
    let mut dlls: Vec<&Path> = vec![&core, &runtime];
    dlls.extend(libraries);
    env_of(&dlls)
}

/// What F# reads the head of every pattern in a project as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Head {
    /// The recogniser that the pattern was generated for ([`GUARDS`]).
    Recogniser,
    /// A union case of its name ([`CONTESTED`]).
    Case,
}

#[test]
fn a_name_under_a_declined_head_is_fcs_answer_or_declined() {
    let libraries = libraries();
    let env = read(&libraries);
    let unread = lacking(&read(&[]), &[Gap::UnreadReference]);
    let guards = GUARDS.iter().map(|g| (g, Head::Recogniser));
    let all: Vec<_> = guards
        .chain(CONTESTED.iter().map(|g| (g, Head::Case)))
        .collect();
    let of_a_library = all.iter().filter(|(g, _)| g.is_of_a_library());
    let mut asked: Vec<_> = all.iter().map(|&(g, head)| (g, head, &env)).collect();
    asked.extend(of_a_library.map(|&(g, head)| (g, head, &unread)));
    let graded = par_map(asked.len(), |i| {
        let (guard, head, env) = asked[i];
        grade(guard, head, &libraries, env)
    });
    let failures: Vec<String> = graded.iter().flat_map(|g| g.failures.clone()).collect();
    let declined = |place: &str| -> usize {
        let parameters = graded.iter().flat_map(|g| &g.declined);
        parameters.filter(|declined| **declined == place).count()
    };
    let all: Vec<(&str, usize)> = places(true).map(|p| (p, declined(p))).collect();
    eprintln!(
        "declined_pattern_heads: {} projects, parameters declined: {all:?}",
        asked.len()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(all.iter().all(|&(_, count)| count > 0), "{all:?}");
}

/// What [`grade`] finds in a project.
struct Graded {
    /// What is wrong there.
    failures: Vec<String>,
    /// The place of each use of a parameter that the walk declines, where F# reads the
    /// recogniser.
    declined: Vec<&'static str>,
}

/// Grades the names of the file of the uses in `guard`'s project, where F# reads the head of
/// every pattern as `head`.
fn grade(guard: &Guard, head: Head, libraries: &[&Path], env: &AssemblyEnv) -> Graded {
    let is_read = !env.identities_incomplete();
    let what = format!("{}{}", guard.what, if is_read { "" } else { ", not read" });
    let mut parts = Vec::new();
    let files: Vec<(&str, String)> = guard
        .files
        .iter()
        .map(|&(name, template)| {
            let text;
            (text, parts) = unmark(&fill(template, guard.recognisers));
            (name, text)
        })
        .collect();
    let tree: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    let (last, source) = (tree.len() - 1, tree[tree.len() - 1].1);
    let (_, written) = fixture_tree("declined_pattern_heads", &tree);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let listed: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json = invoke_fcs_dump_project_with_refs(&listed, libraries);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors: Vec<_> = fcs.iter().flat_map(|file| &file.errors).collect();
    assert_eq!(
        errors.is_empty(),
        head == Head::Recogniser,
        "{what}: {errors:?}"
    );
    let proj = resolve_project_files(&project(&tree), env);
    let mut graded = Graded {
        failures: Vec::new(),
        declined: Vec::new(),
    };

    // Where each recogniser is defined that the walk has no binder for: one that a quoted
    // name defines, or that is a parameter (#2136).
    let unknown = |text: &str| -> Vec<Range<usize>> {
        let all = guard.recognisers.iter();
        all.filter(|r| guard.has_parameters() || r.is_unknown())
            .flat_map(|r| text.match_indices(r.binder()))
            .map(|(at, binder)| at..at + binder.len())
            .collect()
    };
    let is_in = |ranges: &[Range<usize>], at: &Range<usize>| {
        let mut ranges = ranges.iter();
        ranges.any(|r| r.start <= at.start && at.end <= r.end)
    };
    for (i, (_, text)) in tree.iter().enumerate() {
        let unknown = unknown(text);
        let mut binders = project_oracle_binders(&fcs[i]);
        binders.retain(|b| !is_in(&unknown, &b.range.into()));
        let unmodelled = unmodelled_binder_failures(&what, text, proj.file(i), &binders);
        graded.failures.extend(unmodelled);
    }

    // Where each parameter is that the walk may decline: its place, and whether it is in the
    // sum.
    let mut may_decline: HashMap<Range<usize>, (&str, bool)> = HashMap::new();
    let places: Vec<&str> = places(!guard.has_parameters()).collect();
    assert_eq!(parts.len(), 2 * places.len() * guard.recognisers.len());
    for (i, parts) in parts.chunks(2).enumerate() {
        let place = places[i % places.len()];
        let recogniser = &guard.recognisers[i / places.len()];
        let what = format!("{what}: {place}: `{}`", recogniser.applied);
        let names = read_by_fcs(&what, source, parts, recogniser, head, &fcs[last].uses);
        let is_found = is_read && guard.is_open() && !recogniser.is_unknown();
        for [at, used] in names {
            if !(is_found && ANSWERED_IN_THE_PATTERN.contains(&place)) {
                may_decline.insert(at, (place, false));
            }
            if !(is_found && place != "bang") {
                may_decline.insert(used, (place, true));
            }
        }
    }

    let what = |at: &Range<usize>| {
        let line = source[..at.start].rfind('\n').map_or(0, |i| i + 1);
        let line = source[line..].lines().next().expect("the name's line");
        format!("{what}: `{}` in `{}`", &source[at.clone()], line.trim())
    };
    for (&range, &res) in proj.file(last).resolutions() {
        let at: Range<usize> = range.into();
        let is_an_answer = !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved);
        // FCS calls an operator `(+)`, and our name for it is the compiled one.
        if !is_an_answer || !source[at.clone()].starts_with(char::is_alphabetic) {
            continue;
        }
        // FCS records a qualified name over its whole path.
        let theirs = fcs[last].uses.iter();
        let theirs: Vec<_> = theirs
            .filter(|u| u.start <= at.start && u.end == at.end)
            .collect();
        if !theirs
            .iter()
            .any(|u| agrees(env, &proj, &paths, last, res, u))
        {
            graded.failures.push(format!(
                "{}: we commit {res:?}, FCS reads {}",
                what(&at),
                render_fcs(theirs.first().copied())
            ));
        }
    }
    let unknown = unknown(source);
    for u in &fcs[last].uses {
        let at = u.start..u.end;
        let is_of_the_file = u.decl.as_ref().is_some_and(|decl| decl.file == paths[last]);
        let is_a_value = matches!(u.value_kind.as_deref(), Some("local" | "module"));
        let is_nameless = u.is_compiler_generated || u.name == "_";
        if !is_of_the_file || !is_a_value || is_nameless || is_in(&unknown, &at) {
            continue;
        }
        let range = TextRange::new((u.start as u32).into(), (u.end as u32).into());
        if is_committed(&proj, last, range).is_some() {
            continue;
        }
        match may_decline.get(&at) {
            Some((place, true)) if head == Head::Recogniser => graded.declined.push(place),
            Some(_) => {}
            None => graded.failures.push(format!("{}: declined", what(&at))),
        }
    }
    graded
}

/// Where each parameter is in the pattern and the sum at `parts` of `source`: every name but
/// the last. Fails unless FCS reads the pattern's head as `head`, and the names as that
/// makes them.
fn read_by_fcs(
    what: &str,
    source: &str,
    parts: &[Range<usize>],
    recogniser: &Recogniser,
    head: Head,
    fcs: &[NormalisedProjectUse],
) -> Vec<[Range<usize>; 2]> {
    let record = |at: Range<usize>| {
        let records: Vec<_> = fcs.iter().filter(|u| (u.start..u.end) == at).collect();
        let [record] = records[..] else {
            panic!("{what}: FCS has {records:?} at {at:?}");
        };
        record
    };
    let start = parts[0].start;
    let named = record(start..start + recogniser.name.len());
    let kind = match head {
        Head::Recogniser => "activepatterncase",
        Head::Case => "unioncase",
    };
    assert_eq!(named.name, recogniser.name, "{what}");
    assert_eq!(named.kind.as_deref(), Some(kind), "{what}");
    let mut parameters = Vec::new();
    let [pattern, sum] = [0, 1].map(|i| names(source, &parts[i]));
    for ((name, at), (used, again)) in pattern.into_iter().zip(sum) {
        assert_eq!(name, used, "{what}");
        let read = [record(at.clone()), record(again.clone())];
        let [binder, same] = read.map(|u| u.decl.as_ref().expect("a name of the file"));
        let is_new = name == 'a' || head == Head::Case;
        let is_right = if is_new {
            binder.start == at.start
        } else {
            binder.end < start
        };
        assert!(
            is_right && same == binder,
            "{what}: `{name}`: FCS reads {read:?}"
        );
        if name != 'a' {
            parameters.push([at, again]);
        }
    }
    parameters
}

/// What the walk commits the name at `range` of the file at `index` to, if anything.
fn is_committed(proj: &ResolvedProject, index: usize, range: TextRange) -> Option<Resolution> {
    proj.file(index)
        .resolution_at(range)
        .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved))
}

/// What the walk commits `name` to in the last file of `tree`, at its first place from
/// `clause` on.
fn committed_in(tree: &[(&str, &str)], clause: &str, name: &str) -> Option<Resolution> {
    let proj = resolve_project_files(&project(tree), &read(&[]));
    let last = tree.len() - 1;
    let source = tree[last].1;
    let start = source.find(clause).expect("the clause");
    let at = start + source[start..].find(name).expect("a name in the clause");
    let range = TextRange::at((at as u32).into(), (name.len() as u32).into());
    is_committed(&proj, last, range)
}

/// FCS abandons a pattern under a case with an error-level attribute, so with one of a
/// head's name in the project, a new name under the head declines. That holds of a library's
/// active pattern too, whose arguments the walk splits.
#[test]
fn a_rejected_case_withholds_the_new_name_of_a_librarys_pattern() {
    let source = "module Use\n\nopen Microsoft.FSharp.Quotations\nopen Microsoft.FSharp.Quotations.DerivedPatterns\n\nlet template = <@@ 1 + 1 @@>\n\nlet f (z : Expr) =\n    match z with\n    | SpecificCall template (_, types, _) -> types\n    | _ -> []\n";
    for (attribute, is_answered) in [("[<System.Obsolete(\"\", true)>]", false), ("", true)] {
        let case = format!("module M\n\ntype U = | {attribute} SpecificCall of int\n");
        let tree = [("M.fs", case.as_str()), ("Use.fs", source)];
        let committed = committed_in(&tree, "| SpecificCall", "types");
        assert_eq!(committed.is_some(), is_answered, "{case}: {committed:?}");
    }
}

/// A union case takes one argument. FCS rejects its fields written as several (FS0727),
/// and binds each all the same. So where the walk finds the case, each is a new name.
#[test]
fn a_case_that_the_walk_finds_binds_each_of_its_arguments() {
    let tree = [(
        "Use.fs",
        "module Use\n\ntype Shape = Box of int * int | Dot\n\nlet area shape =\n    match shape with\n    | Box width height -> width * height\n    | Dot -> 0\n",
    )];
    for name in ["width", "height"] {
        let committed = committed_in(&tree, "| Box", name);
        let is_new = matches!(committed, Some(Resolution::Local(_)));
        assert!(is_new, "`{name}`: {committed:?}");
    }
}
