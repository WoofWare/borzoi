# #2289: an evaluation kept a package's imports after its folder moved

**Yes, the count was hiding some:** of the 3,250 generations that `the_runs_reach_each_outcome` counted as
trusted, 518 had asked everything again. 2,732 really trusted the route, and the test needs 1,000. No claim
about the server was wrong, and no route asks again where the plan says that it's trusted.

**Commit:** `6ac6f72` on `claude/moved-package-imports-2289`, one commit on `origin/main` at c453d54.
It replaces `a7cfdb5`, which Codex's rounds 7 and 8 looked at as d07bce6d8. The server does what it did: the
only change outside tests is a counter that tests read.

## Codex's eighth round

1. **What counts as trusted.** `ask_again` now counts itself, and both random tests go by that. In the other
   one, `run_script`, 3 generations in the 512 runs of its test had been miscounted.
2. **Settled cells of `a_moved_version_is_read_again`.** The folders above each are held still, as
   the tests beside it do. A parent of its own wouldn't be enough, since every other test makes folders above
   that. Each settled cell now has to have trusted the version before the move, by a route and with nothing
   asked again, if it was served twice or more. All do. (After one generation nothing is trusted yet, by
   design.) All 880 cells are still right.

If no route is ever trusted, both random tests' counts and this test now fail.

## Codex's sixth round

The gap was real, and **it hid no mistake**: every property still passes.

- **Every call of the model's disk now goes through one function**, `reach` in `read_checks/tests.rs`. It
  counts the call, first makes the moves that are due, and may fail it. Before, each call had its own copy of
  that, and they differed: a file's stamp never failed, and a marker's look and a `readlink` let no
  interleaved change in. `a_change_can_fall_before_any_call` holds each call to it.
- **`read_version` is given only the disk interface**, so it has no way to the model but by a call.
- **The swap for one read alone** is `a_swap_for_the_read_of_one_dll_is_seen`. It also checks that the swap
  really falls on each of three DLL reads alone. `a_move_at_any_call_is_seen` now reads DLLs as well.
- `run`, the other random test, still reads a version as of one moment, on purpose: it makes its changes
  between looks, and `run_script` makes them between reads.

## Codex's fifth round

1. **The separate vector of trusted reads is gone.** It's computed from the two groups that run, so the
   mismatch can't be built any more.
2. **The Linux mount test takes the device from the link itself.** On a real overlay the old test fails as
   Codex said. So did a second line, which `main` already has. Both pass there now.

## Codex's fourth round

Both findings were real, and both are fixed.

1. **Files read for no reason.** A DLL's bytes are read only if an event has come since we last asked about
   it **and** its own mount can miss a change. Whatever else puts the way in doubt costs `stat`s only.
2. **Each read asked twice.** A trusted read now belongs to one route, or to none, and is asked once.

### What a request costs

For `n` DLLs of one version, pinned by `read_checks/tests/routes/cost.rs`. "Reads n" means that it also
reads the n files. "Not settled" means that something keeps making files in a folder above, so that trust
hasn't begun yet.

| Mount | Way | No event | Unrelated event | Event on the way |
|---|---|---|---|---|
| known | settled | 4 | 4 + n | 5 + n |
| known | not settled | 5 + n | 5 + n | 5 + n |
| known | moved, link left behind | 7 + n | 7 + n | 7 + n |
| unknown | settled | 4 | 5 + n, reads n | 5 + n, reads n |
| unknown | not settled | 5 + n | 5 + n, reads n | 5 + n, reads n |
| unknown | moved, link left behind | 7 + n | 7 + n, reads n | 7 + n, reads n |

- The next request without an event costs 4 (5 through the link), and 5 + n until the way has settled.
- The number in front is for the folders on the way, most of which versions share. Once settled, each
  version more adds 1.
- What the event itself asks (one call for each mount) isn't counted.
- Before the fix, 5 of the 9 cells on known mounts, and all 6 with an event on unknown ones, had 2n
  calls and n files read.
- **No cell looks too expensive to me.** `n` is 167 for .NET 10's reference pack. Files are read once for
  each event, and only on mounts like NFS. `main` only `stat`s them there, and misses a silent change.

**What it buys in an ordinary setup** (macOS, a Linux disk, a container): a moved or replaced package
folder, SDK or pack is noticed at the next request, with no event. On those it reads no DLL for it.

## What I found beside that

- **The random tests couldn't judge that rule**, as every DLL was also read as text, which hid it. Now a run
  reads files as one or the other.
- **A DLL on an unknown mount that holds only part of a version** was trusted even after an event, which
  the plan said would show it. Now it does.
- **`admissible` has a fifth reason:** on a known mount, another file with the same inode, size and both
  times. D1 rules that out. Of the 1,024 runs, 21 are cut short (19, 1 and 1), and the numbers are pinned.

## What a fresh subagent found

It worked on `17c4feb`, a draft for the fourth round, and hasn't seen anything since. In 60,000 cases of its own it
found nothing stale that the plan doesn't list. It did find:

- **On an overlay whose layers are on different disks, every unrelated event had DLLs read.** An event asked
  about the layer by a link, and took its mount for unknown. Now it looks at the link itself
  (`observed/mounts.rs`). On a real overlay, its test read 3 DLLs after each event before, and none now.
- **Package DLLs that an env holds by their directory's stamp** were asked by stamp alone on an unknown
  mount, and so could stay stale after an event. Now they go by the same rule as the others.
- **Parts that no test caught when undone**, such as trusting a package that's still being extracted. Each
  has a test now.
- **Costs that the plan left out.** A DLL dated in the future is read each time it's asked, as everywhere.
  A version that is a link costs a call for each step of where it leads. The plan says both now.

## What it claims

We trust what we read inside an installed version only while its path leads to the same directory,
by the same way. That holds for packages, SDKs, packs and workload manifests, and for evaluations,
open `.fsproj` buffers and envs.

- If the path leads to another directory, or to the same one another way, or an event puts the way in
  doubt, we ask those reads again. If any answer changed, the evaluation or env is made again.
- On a mount whose timestamps can miss a change, any event has those files read again, by bytes.
- A folder swapped while an evaluation runs is noticed in the next generation. So **#1819 looks
  fixed too**, and so does **#1800** (an env's search for its DLLs).

The issue says that a moved SDK was always served right. In my fixture it was stale on `main` as
well, and so was a pack. Both are fixed.

## What it doesn't claim

- A file system mounted on the version's own directory, or anywhere on the way during an evaluation.
- A file rewritten silently on an unknown mount that holds only a part of a version: an env sees it after
  any event, and an evaluation after one about something created, deleted or renamed.
- An env's package DLLs by a longer way (#1951). You told me to leave that.
- A DLL that changed silently before the session, until the session's first event.
- Changes inside a version, as D3 says there are none.
- On macOS and Windows, a folder renamed only by case.

## Other costs, on WoofWare.Incremental

| `stat`s | `main` | now |
|---|---:|---:|
| confirming the evaluation, each request | 81 | 81 |
| confirming the env, each request that reads it | 18 | 18 |
| more, once, when evaluating | | 67 |
| more, once, when building the env | | 35 |

Opens, listings and real paths asked for are the same as on `main`. There are
no instruction counts: `edit_counts` only has them on macOS.

**One cost for you to weigh**, as before: trust can't begin while something keeps writing files straight into
a folder above the packages, such as the home directory. Until then each request is in the "not settled" row.

## How we know

- `a_moved_version_is_read_again`: 880 cells, each held to a fresh workspace. **On `main`, 456 were wrong.
  Now none are.**
- The random tests move, fail, relink, mount and silently rewrite things between any two calls. Each passed
  400,000 cases on `a7cfdb5`, and 800,000 before that. Two failures on the way there were the
  missing fifth reason above.
- Undoing each of 49 parts makes a test fail: 38 of the change itself, and 11 of the tests' model.
- `package_swap_tests`: 378 cells pinned as wrong are right now, and none became wrong.

## Checks

On `6ac6f72`: fmt, workspace clippy, strict rustdoc, and the library tests of the files that this round touches
(86 passed, 2 ignored). As you asked, I ran nothing else on it.

On `a7cfdb5`, nine commits of `main` earlier, with nothing failing:

- `borzoi`: 1,322 library tests and 854 integration tests.
- `borzoi-oracle-harness`, with the hostile-input coverage test.
- `corpus-sweeps.sh lsp`, with no manifest moved, and `project-corpus-gate.sh`.

The `stat`s on WoofWare.Incremental are from `1aec60b`, whose product code asks the same of the disk.
Nothing was run on macOS or Windows. The subagent's test on a real overlay isn't in the commit, as it needs a
mount; the one that is uses the model.

## Worth knowing

- `package_swap_tests::an_env_served_later…` failed once here, earlier, when the machine was overloaded. It's
  on your list already.
- My drafts of #1951 and #2132 were never tested, and are only in this container, not pushed.
