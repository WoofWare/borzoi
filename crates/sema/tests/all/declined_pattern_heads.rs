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
//! [`POSITIONS`]. Whatever the walk commits to there must be what FCS reads. The
//! first property holds too where the walk has not read the library and FCS has.
//!
//! A new name must be answered where the walk can know that it is one: under a head
//! that it finds, a pattern that always matches, or a library's, whose type it has.
//! Under any other partial pattern the last argument may be one more parameter, and
//! only its type says ([`Recogniser::writes_too_few`]). A parameter must be answered in
//! a clause that nothing stands in the way of.
//!
//! [`PROGRAMS`] are whole programs, in whose uses every name that the walk answers is
//! held to FCS.
//!
//! No position is a module's own `let (Near d x) = …`, which exports its names
//! whatever they are (#1847), or an or-pattern in which one name is both a parameter
//! and a new name (#2154).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::test_support::missing::{Gap, lacking};
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject, resolve_project_files};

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
    /// Whether the definition writes no parameters, which leaves the walk without a
    /// count of them even where it finds the pattern.
    fn writes_none(&self) -> bool {
        self.name == "Free1"
    }

    /// Whether the definition writes fewer parameters than its type has: its body is a
    /// function. Under a head that the walk finds, it goes by those that are written
    /// (#2156).
    fn writes_too_few(&self) -> bool {
        matches!(self.name, "Eta1" | "Body1" | "Body2")
    }

    /// Whether it always matches, and so reads the last argument as a pattern.
    fn is_total(&self) -> bool {
        !self.ty.contains("|_|")
    }

    /// Whether the walk has no binder for it, and so never finds it: only the text of
    /// its name makes it an active pattern, or its name is a part of a larger pattern
    /// (#2136).
    fn is_unknown(&self) -> bool {
        self.definition.contains("``") || self.definition.starts_with("let ((")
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

/// Those whose definition does not show what they are: it writes fewer parameters than
/// they take, or their name is a part of a larger pattern.
const HIDING: &[Recogniser] = &[
    recogniser(
        "Eta1",
        "let makeEta1 (d : int) = fun (v : int) -> if v > d then Some () else None\nlet (|Eta1|_|) d = makeEta1 d",
        "(|Eta1|_|) : int -> (int -> unit option)",
        "Eta1 n",
    ),
    recogniser(
        "Body1",
        "let (|Body1|_|) (d : int) = function v when v > d -> Some () | _ -> None",
        "(|Body1|_|) : int -> int -> unit option",
        "Body1 n",
    ),
    recogniser(
        "Body2",
        "let (|Body2|_|) (d : int) = fun (e : int) (v : int) -> v > d + e",
        "(|Body2|_|) : int -> int -> int -> bool",
        "Body2 n m",
    ),
    recogniser(
        "Paren1",
        "let ((|Paren1|_|)) = fun (d : int) (v : int) -> if v > d then Some () else None",
        "(|Paren1|_|) : (int -> int -> unit option)",
        "Paren1 n",
    ),
    recogniser(
        "As1",
        "let ((|As1|_|) as takenAs1) = fun (d : int) (v : int) -> if v > d then Some () else None",
        "(|As1|_|) : (int -> int -> unit option)",
        "As1 n",
    ),
    recogniser(
        "Tuple1",
        "let ((|Tuple1|_|), besideTuple1) = (fun (d : int) (v : int) -> if v > d then Some () else None), 1",
        "(|Tuple1|_|) : (int -> int -> unit option)",
        "Tuple1 n",
    ),
    recogniser(
        "QuotedAll1",
        "let ``|QuotedAll1|`` (d : int) (v : int) = v + d",
        "``|QuotedAll1|`` : int -> int -> int",
        "QuotedAll1 n a",
    ),
];

/// Those that a library opens in every file (`Cases.Retained.Auto`).
const EVERYWHERE: &[Recogniser] = &[
    recogniser("AutoSome1", "", "", "AutoSome1 n a"),
    recogniser("AutoAll1", "", "", "AutoAll1 n a"),
    recogniser("AutoEta1", "", "", "AutoEta1 n"),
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

const NATIVE: (&str, &str) = (
    "Native.fs",
    "module Native\n\nopen System.Runtime.InteropServices\n\n[<DllImport \"native\">]\nextern int call(int x)\n",
);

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
            NATIVE,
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
        recognisers: RECOGNISERS,
        what: "a signature whose implementation does not define them yet",
        files: &[
            ("M.fsi", "module M\n\nval @type\n"),
            ("M.fs", "module M\n\nlet other = 1\n"),
            ("Use.fs", "module Use\n\nopen M\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: HIDING,
        what: "a module with an `extern`, opened after definitions that hide them",
        files: &[
            RECOGNISED,
            NATIVE,
            ("Use.fs", "module Use\n\nopen M\nopen Native\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: HIDING,
        what: "an `[<AutoOpen>]` module of the namespace, above, that hides them",
        files: &[(
            "Use.fs",
            "namespace N\n\n[<AutoOpen>]\nmodule A =\n    @define\n\nmodule Use =\n    @use\n",
        )],
    },
    Guard {
        recognisers: HIDING,
        what: "a file that is an `[<AutoOpen>]` module that hides them",
        files: &[
            ("A.fs", "[<AutoOpen>]\nmodule A\n\n@define\n"),
            ("Use.fs", "module Use\n\n@use\n"),
        ],
    },
    Guard {
        recognisers: HIDING,
        what: "a signature of definitions that hide them",
        files: &[
            ("M.fsi", "module M\n\nval @type\n"),
            RECOGNISED,
            NATIVE,
            ("Use.fs", "module Use\n\nopen M\nopen Native\n\n@use\n"),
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

/// A function for each of [`POSITIONS`] that applies `recogniser` there. None spells
/// the active pattern's own name, `(|Near|_|)`: the walk would then know of it from
/// the file of the uses, whatever it kept of the others.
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
    out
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

#[test]
fn a_name_under_a_declined_head_is_fcs_answer_or_declined() {
    let libraries = libraries();
    let env = read(&libraries);
    let unread = lacking(&read(&[]), &[Gap::UnreadReference]);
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
    // The walk has no binder for a recogniser that a quoted name defines, or one that is
    // a parameter or a part of a larger pattern (#2136).
    failures.retain(|f| {
        !guard.recognisers.iter().any(|r| {
            (guard.has_parameters() || r.is_unknown())
                && (f.contains(&format!("{:?}", r.name)) || f.contains(&format!("(|{}|", r.name)))
        })
    });
    let mut declined = 0;
    let last = files.len() - 1;
    let source = &files[last].1;
    for recogniser in guard.recognisers {
        // An only argument is taken for a new name under a head that an unread
        // library may have (#2157).
        if !is_read && recogniser.applied.matches(' ').count() == 1 {
            continue;
        }
        let mut graded = 0;
        let is_found = guard.is_open() && !recogniser.is_unknown();
        for (at, _) in source.match_indices(recogniser.applied) {
            // Not the end of a longer name.
            if source[..at].ends_with(char::is_alphanumeric) {
                continue;
            }
            let head = TextRange::at((at as u32).into(), (recogniser.name.len() as u32).into());
            // The walk splits by the written count where it finds the head.
            if recogniser.writes_too_few() && is_committed(&proj, last, head).is_some() {
                graded += 2;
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
                let ours = is_committed(&proj, last, range);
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
                        && !recogniser.writes_none()
                        && (name == 'a'
                            && (is_found || recogniser.is_total() || guard.is_of_a_library())
                            || is_found && in_a_clause) =>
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

/// What the walk commits the name at `range` of the file at `index` to, if anything.
fn is_committed(proj: &ResolvedProject, index: usize, range: TextRange) -> Option<Resolution> {
    proj.file(index)
        .resolution_at(range)
        .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved))
}

/// A whole program, whose last file has the uses.
struct Program {
    what: &'static str,
    files: &'static [(&'static str, &'static str)],
    /// What the walk must answer in the uses, at its first place there.
    answered: &'static [&'static str],
}

const PROGRAMS: &[Program] = &[
    Program {
        what: "a union case in a parameter, that a function of its name shadows as a value",
        files: &[(
            "Use.fs",
            "namespace N\n\ntype U = Case of int\n\n[<AutoOpen>]\nmodule A =\n    let (|Near|_|) (d : int) (v : int) = if v > d then Some v else None\n\nmodule Use =\n    let Case x = x + 1\n    let f z =\n        match z with\n        | Near (Case 1) x -> x\n        | _ -> 0\n",
        )],
        answered: &[],
    },
    Program {
        what: "the same, of a library's pattern that the walk knows but can't place",
        files: &[(
            "Use.fs",
            "module Use\n\nopen Demo.ApResidue.Contested\n\ntype U = Case of int\nlet Case x = x + 1\n\nlet f z =\n    match z with\n    | Scale (Case 1) x -> x\n",
        )],
        answered: &[],
    },
    Program {
        what: "a qualified case in a parameter, that a value's field shadows",
        files: &[(
            "Use.fs",
            "namespace N\n\ntype Color = Red | Green\ntype R = { Red : int }\n\n[<AutoOpen>]\nmodule A =\n    let (|Near|_|) (d : int) (v : int) = if v > d then Some v else None\n\nmodule Use =\n    let f z =\n        let Color = { Red = 3 }\n        match z with\n        | Near Color.Red x -> x\n        | _ -> 0\n",
        )],
        answered: &[],
    },
    Program {
        what: "a type in a parameter",
        files: &[(
            "Use.fs",
            "namespace N\n\ntype Whole = int\n\n[<AutoOpen>]\nmodule A =\n    let (|Near|_|) (d : int) (v : int) = if v > d then Some v else None\n\nmodule Use =\n    let f z =\n        let n = 1\n        match z with\n        | Near (n : Whole) x -> x\n        | _ -> 0\n",
        )],
        answered: &["Whole"],
    },
    Program {
        what: "a library's pattern that returns a function, where the walk finds it",
        files: &[(
            "Use.fs",
            "module Use\n\nopen Microsoft.FSharp.Quotations\nopen Microsoft.FSharp.Quotations.DerivedPatterns\n\nlet f (z : Expr) =\n    match z with\n    | SpecificCall <@ (+) @> (_, types, _) -> types\n    | _ -> []\n",
        )],
        answered: &["types"],
    },
    Program {
        what: "two active patterns of a name, that take different numbers of parameters",
        files: &[
            (
                "M1.fs",
                "module M1\n\nlet (|Near|_|) (v : int) = if v > 1 then Some () else None\n",
            ),
            (
                "M2.fs",
                "module M2\n\nlet (|Near|_|) (d : int) (v : int) = if v > d then Some () else None\n",
            ),
            NATIVE,
            (
                "Use.fs",
                "module Use\n\nopen M1\nopen M2\nopen Native\n\nlet f z =\n    let n = 1\n    match z with\n    | Near n -> n\n    | _ -> 0\n",
            ),
        ],
        answered: &[],
    },
    Program {
        what: "a union case, whose name is an active pattern's only inside a function",
        files: &[
            (
                "M.fs",
                "module M\n\ntype Shape = Circle of radius : int * centre : int\n\nlet local (v : int) =\n    let (|Circle|_|) (d : int) (v : int) = if v > d then Some v else None\n    let ``|Circle|`` (v : int) = v\n    v\n",
            ),
            NATIVE,
            (
                "Use.fs",
                "module Use\n\nopen M\nopen Native\n\nlet f z =\n    match z with\n    | Circle (radius = 1; centre = named) -> named\n    | Circle (radius = first; centre = _) when first > 1 -> first\n    | Circle (left, right) -> left + right\n",
            ),
        ],
        answered: &["named", "first", "left", "right"],
    },
    Program {
        what: "a named-field group under a library's active pattern (FS3210)",
        files: &[
            NATIVE,
            (
                "Use.fs",
                "module Use\n\nopen Native\n\nlet f z =\n    let n = 1\n    match z with\n    | KeyValue (key = n; value = a) -> n + a\n",
            ),
        ],
        answered: &[],
    },
    Program {
        what: "named-field groups under active patterns (FS3210)",
        files: &[
            (
                "M.fs",
                "module M\n\nlet (|Near|_|) (d : int) (v : int) = if v > d then Some v else None\nlet (|All|) (d : int) (v : int) = v + d\n",
            ),
            NATIVE,
            (
                "Use.fs",
                "module Use\n\nopen M\nopen Native\n\nlet f z =\n    let n = 1\n    match z with\n    | Near (d = n; v = a) -> n + a\n    | All (d = n; v = a) -> n + a\n",
            ),
        ],
        answered: &[],
    },
];

#[test]
fn a_name_in_a_parameter_is_fcs_answer_or_declined() {
    let libraries = libraries();
    let env = read(&libraries);
    let failures: Vec<String> = par_map(PROGRAMS.len(), |i| {
        let Program {
            what,
            files: tree,
            answered,
        } = PROGRAMS[i];
        let (_, written) = fixture_tree("declined_pattern_heads_programs", tree);
        let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
        let listed: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let json = invoke_fcs_dump_project_with_refs(&listed, &libraries);
        let fcs = parse_fcs_uses_project(&json, &written);
        let proj = resolve_project_files(&project(tree), &env);
        let last = tree.len() - 1;
        let source = tree[last].1;
        let heads = source.find("match z").expect("the uses");
        let mut failures = Vec::new();
        for name in answered {
            let at = heads + source[heads..].find(name).expect("a name in the uses");
            let range = TextRange::at((at as u32).into(), (name.len() as u32).into());
            if is_committed(&proj, last, range).is_none() {
                failures.push(format!("{what}: `{name}`: declined"));
            }
        }
        for range in proj.file(last).resolutions().keys() {
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            let text = &source[start..end];
            let Some(ours) = is_committed(&proj, last, *range) else {
                continue;
            };
            if start < heads || !text.starts_with(char::is_alphabetic) {
                continue;
            }
            let theirs: Vec<_> = fcs[last]
                .uses
                .iter()
                .filter(|u| (u.start, u.end) == (start, end))
                .collect();
            if !theirs
                .iter()
                .any(|u| agrees(&env, &proj, &paths, last, ours, u))
            {
                failures.push(format!(
                    "{what}: `{text}`: we commit {ours:?}, FCS reads {}",
                    render_fcs(theirs.first().copied())
                ));
            }
        }
        failures
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
