//! The names in the arguments of a pattern whose head the walk **declines**,
//! against FCS.
//!
//! F# reads some arguments of an active pattern as parameters. In `| Near d x`
//! the `d` is an expression, a use of a value that is in scope already, and only
//! `x` is a new name. So where the walk declines the head, `d` is neither to it, and
//! `x` is still a new name.
//!
//! Each of [`GUARDS`] is a project in which something stands between a use and
//! the active patterns it reads, most of them enough for the walk to decline the
//! head. Each defines all of [`RECOGNISERS`], or has those of a library
//! ([`OF_A_LIBRARY`], [`EVERYWHERE`]), and applies every one in each of
//! [`POSITIONS`]. Whatever the walk commits to there must be what FCS reads. A new
//! name must be answered, and so must a parameter in a clause that nothing stands
//! in the way of, but for one pattern: how many parameters it has is not written
//! ([`Recogniser::hides_its_parameters`]). The first property holds too where the
//! walk has not read the library and FCS has.
//!
//! No position is a module's own `let (Near d x) = …`, which exports its names
//! whatever they are (#1847).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::test_support::missing::{Gap, lacking};
use borzoi_sema::{AssemblyEnv, Resolution, resolve_project_files};

use crate::common::{
    ensure_active_pattern_fixture_built, ensure_case_pattern_autoopen_fixture_built,
    ensure_fsharp_core_dll, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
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
    /// Whether the definition is a function's value, whose type alone says how many
    /// parameters it takes, and so whether the last argument is one. It never is to a
    /// pattern that always matches.
    fn hides_its_parameters(&self) -> bool {
        self.name == "Free1"
    }

    /// Whether it always matches, and so reads the last argument as a pattern.
    fn is_total(&self) -> bool {
        !self.ty.contains("|_|")
    }

    /// Whether only the text of its name makes it an active pattern, which the walk
    /// never finds.
    fn is_quoted(&self) -> bool {
        self.definition.contains("``")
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
        "Unit1",
        "let (|Unit1|_|) (d : int) (v : int) = if v > d then Some () else None",
        "(|Unit1|_|) : int -> int -> unit option",
        "Unit1 n",
    ),
    recogniser(
        "Some2",
        "let (|Some2|_|) (d : int) (e : int) (v : int) = if v > d + e then Some v else None",
        "(|Some2|_|) : int -> int -> int -> int option",
        "Some2 n m a",
    ),
    recogniser(
        "Free1",
        "let (|Free1|_|) = fun (d : int) (v : int) -> if v > d then Some v else None",
        "(|Free1|_|) : (int -> int -> int option)",
        "Free1 n a",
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
        "AllFree1",
        "let (|AllFree1|) = fun (d : int) (v : int) -> v + d",
        "(|AllFree1|) : (int -> int -> int)",
        "AllFree1 n a",
    ),
    recogniser(
        "Quoted1",
        "let ``|Quoted1|_|`` (d : int) (v : int) = if v > d then Some () else None",
        "``|Quoted1|_|`` : int -> int -> unit option",
        "Quoted1 n",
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
    recogniser("DivBy", "", "", "DivBy n"),
];

/// Where a pattern goes: `@p` is the pattern, and `@s` an expression of the names in
/// it, both on one line of a function's body, in which `z` is an `int`.
const POSITIONS: &[(&str, &str)] = &[
    ("clause", "match z with\n| @p -> @s\n| _ -> n + m"),
    (
        "nested",
        "match Some z with\n| Some (@p) -> @s\n| _ -> n + m",
    ),
    ("parameter", "let inner (@p) = @s\ninner z + n + m"),
    ("lambda", "(fun (@p) -> @s) z + n + m"),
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
            ("M.fs", "module M\n\n[<Literal>] let @each = 1\n\n@define\n"),
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a value with an attribute above it",
        files: &[
            (
                "M.fs",
                "module M\n\n[<System.ComponentModel.Description \"\">] let @each = 1\n\n@define\n",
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
            (
                "Native.fs",
                "module Native\n\nopen System.Runtime.InteropServices\n\n[<DllImport \"native\">]\nextern int call(int x)\n",
            ),
            ("Use.fs", "module Use\n\nopen M\nopen Native\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: RECOGNISERS,
        what: "a module that abbreviates another, opened after it",
        files: &[
            RECOGNISED,
            (
                "Names.fs",
                "module Names\n\nmodule Short = Microsoft.FSharp.Collections.List\n",
            ),
            ("Use.fs", "module Use\n\nopen M\nopen Names.Short\n\n@use\n"),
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
            (
                "Native.fs",
                "module Native\n\nopen System.Runtime.InteropServices\n\n[<DllImport \"native\">]\nextern int call(int x)\n",
            ),
            (
                "Use.fs",
                "module Use\n\nopen Demo.ApShape.Recognizers\nopen Native\n\n@use\n",
            ),
        ],
    },
    Guard {
        recognisers: OF_A_LIBRARY,
        what: "what may be a union case, opened after a library's",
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
            each(&uses)
        } else {
            vec![text.to_string()]
        };
        for line in filled.iter().flat_map(|text| text.lines()) {
            let _ = writeln!(out, "{}", format!("{indent}{line}").trim_end());
        }
    }
    out
}

/// A function for each of [`POSITIONS`] that applies `recogniser` there, and one use
/// of it as a value, which defines nothing.
fn uses(recogniser: &Recogniser) -> String {
    let arguments = recogniser.applied.split(' ').skip(1);
    let sum = arguments.collect::<Vec<_>>().join(" + ");
    let mut out = String::new();
    for (position, body) in POSITIONS {
        let _ = writeln!(out, "let {position}Of{} (z : int) =", recogniser.name);
        let _ = writeln!(out, "    let n = 1\n    let m = 2");
        let body = body.replace("@p", recogniser.applied).replace("@s", &sum);
        for line in body.lines() {
            let _ = writeln!(out, "    {line}");
        }
    }
    if let Some((value, _)) = recogniser.ty.split_once(" :") {
        let _ = writeln!(out, "let valueOf{} = {value}", recogniser.name);
    }
    out
}

#[test]
fn a_name_under_a_declined_head_is_fcs_answer_or_declined() {
    let libraries = [
        ensure_active_pattern_fixture_built(),
        ensure_case_pattern_autoopen_fixture_built(),
    ];
    let (core, runtime) = (ensure_fsharp_core_dll(), ensure_system_runtime_dll());
    let env = env_of(&[&core, &runtime, libraries[0], libraries[1]]);
    let unread = lacking(&env_of(&[&core, &runtime]), &[Gap::UnreadReference]);
    let mut asked: Vec<(&Guard, &AssemblyEnv)> = GUARDS.iter().map(|g| (g, &env)).collect();
    let of_a_library = GUARDS.iter().filter(|g| g.is_of_a_library());
    asked.extend(of_a_library.map(|g| (g, &unread)));
    let graded = par_map(asked.len(), |i| grade(asked[i].0, &libraries, asked[i].1));
    let (failures, declined): (Vec<Vec<String>>, Vec<usize>) = graded.into_iter().unzip();
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    eprintln!(
        "declined_pattern_heads: {} projects, {} names declined",
        asked.len(),
        declined.iter().sum::<usize>()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// What is wrong in `guard`'s project, and how many names the walk declines there.
fn grade(guard: &Guard, libraries: &[&Path], env: &AssemblyEnv) -> (Vec<String>, usize) {
    let is_read = !env.identities_incomplete();
    let files: Vec<(&str, String)> = guard
        .files
        .iter()
        .map(|&(name, text)| (name, fill(text, guard.recognisers)))
        .collect();
    let tree: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    let (_, written) = fixture_tree("declined_pattern_heads", &tree);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let listed: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json = invoke_fcs_dump_project_with_refs(&listed, libraries);
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = resolve_project_files(&project(&tree), env);
    let mut failures = unmodelled_project_binder_failures(guard.what, &proj, &written, &fcs);
    // The walk knows neither a case that a quoted name defines nor a recogniser that
    // is a parameter (#2136).
    let quoted = guard.recognisers.iter().find(|r| r.is_quoted());
    failures.retain(|f| {
        !guard.has_parameters() && quoted.is_none_or(|r| !f.contains(&format!("{:?}", r.name)))
    });
    let mut declined = 0;
    let last = files.len() - 1;
    let source = &files[last].1;
    for recogniser in guard.recognisers {
        // An only argument is taken for a new name under a head that an unread
        // library may have (#1782).
        if !is_read && recogniser.applied.matches(' ').count() == 1 {
            continue;
        }
        let mut graded = 0;
        let is_found = guard.is_open() && !recogniser.is_quoted();
        let hides_its_parameters =
            recogniser.hides_its_parameters() || guard.has_parameters() && !recogniser.is_total();
        for (at, _) in source.match_indices(recogniser.applied) {
            // Not the end of a longer name.
            if source[..at].ends_with(char::is_alphanumeric) {
                continue;
            }
            let line = source[..at].rfind('\n').map_or(0, |i| i + 1);
            let text = source[line..].lines().next().expect("the use's line");
            let in_a_clause = text.trim_start().starts_with('|');
            let is_word = |i: usize| {
                text.as_bytes()
                    .get(i)
                    .is_some_and(u8::is_ascii_alphanumeric)
            };
            for (offset, name) in text.char_indices() {
                if !"nma".contains(name) || is_word(offset + 1) || offset > 0 && is_word(offset - 1)
                {
                    continue;
                }
                let (start, end) = (line + offset, line + offset + 1);
                let range = TextRange::new((start as u32).into(), (end as u32).into());
                let ours = proj
                    .file(last)
                    .resolution_at(range)
                    .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
                let theirs = fcs[last]
                    .uses
                    .iter()
                    .find(|u| (u.start, u.end) == (start, end));
                let read = if is_read { "" } else { ", which is not read" };
                let place = format!("{}{read}: `{name}` in `{}`", guard.what, text.trim());
                graded += 1;
                match ours {
                    Some(res)
                        if theirs.is_some_and(|u| agrees(env, &proj, &paths, last, res, u)) => {}
                    Some(res) => failures.push(format!(
                        "{place}: we commit {res:?}, FCS reads {}",
                        render_fcs(theirs)
                    )),
                    None if is_read
                        && !hides_its_parameters
                        && (name == 'a' || is_found && in_a_clause) =>
                    {
                        failures.push(format!("{place}: declined"));
                    }
                    None => declined += 1,
                }
            }
        }
        assert!(
            graded >= 2 * POSITIONS.len(),
            "{}: no uses",
            recogniser.name
        );
    }
    (failures, declined)
}
