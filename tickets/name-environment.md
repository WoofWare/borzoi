# Name environment, step 1: does replaying F#'s own environment work on real projects?

A study of 27 December 2026 (`studies/name-environment/` on this branch: `report.md`, then `verification.md`) recommends replacing the way `borzoi-sema` decides what a name means. Today it ranks the places where a name may come from, with a guard for each pair. F# keeps one environment, adds to it in a fixed order, and has a handful of readers. A 420-line Python copy of that (`v2/`) agreed with F# on every name of thousands of random projects.

**The user has agreed to the first step only.** It changes no answer that borzoi gives. It must tell us three things that nobody knows, and it's allowed to show that the idea is wrong:

1. **How many names in real projects lie under a mark**, that is, in how many lookups something unknown (an unread reference, a type provider, a dropped type, an abbreviation that we can't follow, …) could have added the name.
2. **How many of today's right answers would be lost,** and how many wrong or missing ones would come right.
3. **What it costs** in time, instructions and memory.

This is a new task, not a port. The rules in `BRIEF.md` hold (how to run tests, one commit for each branch, reports, what not to do), but its steps about cherry-picking don't.

## Phase A: the numbers, from a spike

Branch `claude/name-environment-spike`. **It will never be merged,** so it needs no polish, no review and no manifests. It must be right about what it measures.

- Write the environment in Rust: the tree of what each file declares (from the syntax), the tree of each library (from `AssemblyEnv`), the log of additions, the readers, and the marks. Start with what the Python copy has. Take F#'s functions one at a time and cite the line for each (`NameResolution.fs`, `CheckDeclarations.fs`, the version that `flake.nix` pins).
- **A mark must be impossible to pass by accident.** The study's own prototype did so twice. Every accessor returns `borzoi-verdict`'s `Lookup`, never an `Option` or a list.
- Give the references in F#'s order of import (`System.Runtime`, `FSharp.Core`, the rest of the framework, then the others), and check that order against F#, as the study only saw the framework's.
- **Hold it to F# in two ways before you trust a number:** the study's random projects (its generator and oracle are there), and the tables themselves at uses in real projects, read out of FCS by reflection (`oracle/Program.fs` does that in about 60 lines).
- **Show that each comparison can fail.** Put faults in, one at a time (modules before types in a pattern, types not sorted by their number of parameters, a value at the head of a path not first, `open` of only the newest module), and see each one caught. An empty side, a crashed oracle or a project with errors is a failure and never an agreement. In this week's work a comparison counted two empty lists as agreement, and its number was worthless.

Then measure, on the six projects of the whole-project gate (`tools/ci/project-corpus-gate.sh`) and on this repository's own F# projects:

- For every use of a name that F# records: right, wrong, or declined, for the replay and for `main`, side by side, by position (expression, pattern, type, `open`, attribute) and by the number of names in the path.
- For each decline of the replay: which mark, and what caused it.
- Every wrong answer of the replay, each traced to its cause.
- Instructions (callgrind) and allocations (dhat) for building the environment and for the lookups, beside today's walk over the same files.
- What the study didn't test and real code uses: extension members, C# types with their accessibility and nesting, friends' internals, units of measure, computation expressions, record labels, members and local scopes. Say for each whether it's needed for names, and what the spike does there. Declining is fine.

**The measures that prove it wrong** (proposed by the study): a table differs for a reason that's neither a mark nor a line of F# that wasn't copied; with every reference read, more than 0.5% of today's right answers are lost; it costs more than 10% more instructions than today's walk.

**If the numbers turn bad early, stop and report.** Don't tune the marks until they look good. A mark may only be made narrower with a reason from F#'s source.

Report on `claude/cloud-report/name-environment`: the tables, the faults that you put in and what caught them, what you'd now change in the study's design, and your own view on whether to go on. Send a first short version as soon as you have question 1 for even one real project, and update it as you go.

## Phase B: only after I say so

What would land, each as a change of its own and tests only: the operation in `fcs-dump` that prints F#'s tables (issue 1113 asks for it), the module in `sema`, and the two comparisons. Don't start on it.

## What to know

- Issues 1778 and 1113 are the central older ones. `studies/name-environment/issues.md` sorts 117 open issues about names. Meanwhile nobody fixes the 76 in its class (a), apart from 1996.
- `crates/sema/AGENTS.md`, and the skills in `.claude/skills/` about F# differentials and member resolution, before you begin.
- Existing measures of the order: `crates/sema/tests/all/tier_order_diff.rs`, and the manifests `name_env_grid` and `dotted_head_order_grid`.
- The study's runs in parallel share `tmp/` and break each other: set `NR_TMP` for each. Its `env.sh` has paths from another machine, shown as `<repo>` and `<study>`.
- Use subagents where they help, for instance to look for a counterexample without having seen your reasoning.
