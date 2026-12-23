# Fix what the review found in `lsp-confirmed-values`

Stack `fix-lsp-confirmed-values`. Branch: `claude/night/fix-lsp-confirmed-values`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-confirmed-values.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-confirmed-values` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-confirmed-values
    git switch -c claude/night/fix-lsp-confirmed-values FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-confirmed-values`, so the coordinator knows you have finished.

## 1. No test fails if either new size guard in `stamped_bytes` is removed

R3: a test checks less than it claims. In `105450865`, at `crates/msbuild/src/observed.rs:1118`.

**What goes wrong.** Take out the early return `if beyond(stamp.len) { return ... }`. `a_binary_file_past_the_bound_is_recorded_unreadable` still passes: it reserves 65 bytes, `take(65)` reads them, and the check after the read returns the same FileTooLarge failure and the same stamp. A real 2 GiB file would then have its whole size reserved and 256 MiB read, which the doc comment ("fails unread") says does not happen.

Take out `.take(limit)` and the check after the read instead, and the same test still passes, because the early return answers first. So the guard for a file that grows after its stamp is untested too.

The `stat`-first tests added to `Read::still_holds` (:453 and the Unreadable arm above it) are also unobserved. Without them the answers are the same, and no msbuild test counts those opens.

**Evidence.** - `stamped_bytes` (observed.rs:1118-1130) has both guards, and both return `too_large()` with the same stamp.
- The only test of the bound is at :1627. It uses a 65-byte file under a 64-byte bound and checks the failure kind, the recorded stamp and that asking again gives the same record.
- The ticket asks that `read_stamped_now` "give the same record without reading it", which the test does not check.
- read_stamped_reservation.rs uses a 64 MiB file, below the 256 MiB bound.

**Suggested fix.** Add a sparse file of BINARY_READ_BOUND + 1 bytes to the child case in read_stamped_reservation.rs, which already measures peak bytes held, and assert that the read holds no more than HELD_BY_A_REFUSED_READ. That catches removal of the early return and checks the production constant. For the growth guard and `still_holds`, say in the commit that they are untested.

**Second reader.** Both mutations survive by reading.

Without the early return, the 65-byte file under a 64-byte bound is read through `take(65)`. The check after the read then returns the same FileTooLarge failure with the same stamp, and `read_stamped_now_within` gives the same record. Without `take` and the check after the read, the early return answers first.

No other test reaches either guard. `read_stamped_reservation` uses 64 MiB, under the 256 MiB bound. The LSP's `content_tests` use a model disk that never calls `stamped_bytes`. A `racy_content_now` on a longer file returns false either way, through the digest.

The `stat`-first checks in `Read::still_holds` do not change the answer, because `same_unreadable` and the digest and id comparison give the same result. No msbuild test counts those opens. The equivalent guards in the LSP's `ReadChecks::holds` are tested.

The doc comment promises "fails unread", and brief.md asks for a mutation check on every new guard.

## 2. The `length_moved_unopened` floor counts cases where the length check decided nothing

R3: a test checks less than it claims. In `105450865`, at `crates/lsp/src/read_checks/content_tests.rs:1129`.

**What goes wrong.** Steps: a settled `Read { path: /w/a, kind: Bytes(Installed) }`, then a `Write` that changes /w/a's length, then a `Hint`, then a generation. `event_since` is true, so the run is counted. But an installed stamp is never put in doubt by an event. Without the new length check, `stamp_holds` would compare the moved stamp with the standing one and fail with no open anyway.

The same goes for a settled Content read with no event since, whose file is rewritten and is racy now (`racy_now`). So the floor of 10 can be met by runs that never reach the case it is named for.

**Evidence.** - The condition is `graded && read_serial == now_serial && (!holder.settled_read || event_since || racy_now)`, with no test of the basis. Its comment says "so that only its length kept it unopened", and the field's doc says "A bytes-stamp in doubt".
- In read_checks.rs `stamp_holds`, a standing stamp is `settled` when it is not racy and either the basis is Installed or no event has come since. It then returns `now == standing.stamp` without opening the file.

**Suggested fix.** Count only `holder.kind == Kind::Bytes(Basis::Content) && event_since`, and drop the `racy_now` and `!settled_read` arms.

**Second reader.** The counter's condition never looks at the basis. For a settled `Bytes(Installed)` read, `Check::stand` records a standing stamp, and `stamp_holds` treats it as settled whatever events have come since. A later `Write` of another length moves the stamp, so without the length check `now == standing.stamp` is false and the check fails with no open. With a `Hint` in between, `event_since` is true and the run is counted. The model allows that write: `shipped_broken` only undoes one that shows an old stamp over new bytes.

The `racy_now` arm has the same fault for a settled Content read with no event since. So the counter contradicts its doc ("A bytes-stamp in doubt") and its comment ("only its length kept it unopened").

The effect is small. The `opens == 0` assertion still runs on every case, and `a_racy_stamp_whose_file_grew_fails_opening_nothing` covers the guard directly. Only the floor against vacuity is weaker than it says. The suggested fix goes slightly too far: a read that was racy when taken (`!settled_read`) really is in doubt until it is confirmed, so that arm need not be dropped entirely.

## 3. Before-delivery rows pin `kept`, and three pin `stale`, where the server owes the pull client a refresh

R3: a test checks less than it claims. In `af6f9db7b`, at `crates/lsp/tests/manifests/confirmation_table.txt:384`.

**What goes wrong.** Cell: `fsproj-buffer-diagnostics | moved=installed-dotnet-import | event=source-save:unread-path | before-delivery`, pinned `kept stale value-same`. In the server, a source save sets `wants_diagnostic_refresh`. The refresh is held while the sweep is in flight and goes out once the sweep has replied. The client then pulls again, App.fsproj's buffer is evaluated afresh, and it shows the current diagnostics.

The test's `Session::finish` never looks at that debt, so it records no refresh and a stale client. The same is true of:
- the source-save rows for package-import-same-marker (:444) and package-reextracted-new-marker (:464), also pinned stale;
- the other source-save and structural before-delivery rows that say `kept`, such as `moved=nothing | event=structural:unread-path`.

The next commit's table contradicts these rows: it pins `diagnostic-refreshes=1` for a pull client after a source save and after a structural event for a file nobody read.

**Evidence.** - server.rs:518-521 (Source) and :538 (Structural) set `wants_diagnostic_refresh = true`. `finish_step` ends with `maybe_send_refresh`, which sends it once the sweep is idle.
- confirmation_table.rs `finish` (:717) models only `moved_buffer_diagnostics` and a moved projects generation. For a structural event `deliver_event` (:1075) sets `session.reported`, so nothing is counted.
- The field `responses` (:659) is documented as "or owed a pull client a refresh for them", and the commit message says every generation "ends as the dispatch loop ends a step (`finish_step`)".
- `buffer_diagnostics` (fsproj_diagnostics.rs:93) evaluates the buffer with a new observer on every pull.
- watch_event_responses.txt: `exists-probed-source-saved | pull` and `file-nobody-read | pull` both have diagnostic-refreshes=1.

**Suggested fix.** Narrow the claim. Say in the header and on `finish` that before-delivery rows leave out the refresh the event itself owes (source save and structural), and make those rows `not graded: the event owes a refresh, see watch_event_responses` in place of kept or stale.

**Second reader.** `apply_watched_changes` sets `wants_diagnostic_refresh` for a Source change and for a Structural one. The real `finish_step` ends with `maybe_send_refresh`, which holds the refresh while a sweep is in flight and sends it once the sweep has replied. The pull client then pulls again, and `buffer_diagnostics` evaluates the buffer with a new Observer, so it shows current diagnostics.

The test's `Session::finish` models only `moved_buffer_diagnostics` and a moved projects generation. `deliver_event` sets `session.reported` for structural events, so nothing records the debt. The three source-save rows pinned `kept stale` (lines 384, 444, 464) are therefore not what the client ends up with. Structural rows such as moved=nothing say `kept` where a refresh is owed.

The table is also inconsistent with itself. The matching between-generations structural rows for a push client say `published-again=1`, and other before-delivery rows do follow a refresh with a second pull.

One possible defence fails: the test's client does not advertise refreshSupport, but `respond` assumes a refresh reaches it anyway. The commit says every generation "ends as the dispatch loop ends a step (`finish_step`)" and the field doc says "or owed a pull client a refresh for them". Neither is true for these rows. The rows are still right about whether the server noticed the move itself, so narrowing the claim is enough.

## 4. confirmation_table's manifest was not regenerated, so its test should fail at the head of the branch

R4: tidiness. In `105450865`, at `crates/lsp/tests/manifests/confirmation_table.txt:652`.

**What goes wrong.** Run `cargo test -p borzoi --test all confirmation_table::` at the head. Take the cell `pdb-image | moved=confirmed-dll | event=no-class:unread-path`. Lib.dll is rewritten in place from 24 bytes to 38, then an event naming another path puts every stamp in doubt. The manifest pins opens=2: one open to find that Lib.dll's bytes moved, one to confirm Foo.dll. With this commit Lib.dll fails on the `stat` with no open, so the row computes opens=1. The manifest is exact in both directions, so the test fails.

The same applies to every row where a bytes-stamp in doubt belongs to a DLL whose length moved:
- the 12 pdb-image rows with an event, for confirmed-dll (652-661) and package-dll-same-marker (712-721), go from 2 to 1;
- the env-contents (23-31) and env-resolution (113-121) confirmed-dll rows that pin 4 go to 3, and those that pin 6 go to 5.

I read this from the code and did not run it.

**Evidence.** - read_checks.rs:992 `if now.id() != recorded.id() || now.len != recorded.len { return false; }` now comes before `counts.opens += 1` at :1006. Before this commit only the id was compared there.
- confirmation_table.rs:428 writes `b"Lib.dll, not an assembly"` and :552 rewrites it to `b"Lib.dll rebuilt, still not an assembly"`. Foo.dll goes from `Foo.dll, first` (:511) to `Foo.dll rewritten in place` (:578).
- `opens()` in the test adds `generation.envs.validation.opens`, which `Workspace::confirm_cache` and `confirm_env` fill from the checker's counts.
- The table already shows the effect: the pdb-image rows for package-reextracted-new-marker, where Foo.dll's inode moved and so failed before the open, pin opens=1.
- `git show --stat 105450865` lists no manifest, and the manifest's md5 is the same at HEAD and HEAD~2.

**Suggested fix.** Regenerate confirmation_table.txt in this commit with BORZOI_UPDATE_MANIFESTS=1. Check that only the `opens=` of those rows falls, by one each, and name the moved rows in the commit message.

**Second reader.** I could not refute this; only the label changes.

Trace: `pdb_image` confirms its reads through `Workspace::confirm_cache` on Basis::Content, so an event puts both DLLs' stamps in doubt. The `now.len != recorded.len` return in `stamp_holds` comes before `counts.opens += 1`. Lib.dll goes from 24 to 38 bytes and Foo.dll also changes length, so the moved DLL now fails with no open. The recomputation's own opens are not counted: the event=none rows pin computed-again=1 with opens=0. So the pinned 2 was one failed confirmation plus one good one, and it becomes 1 in the 12 pdb-image rows.

The env rows agree. `confirm_env` checks non-exempt contents (Lib.dll) first, and that open is the +1 between event=none (3) and an unread-path event (4). The confirmed-dll rows that pin 4 go to 3 and those that pin 6 go to 5. The assembly-input:moved-path rows stay at 3.

The manifest is byte-identical at all three commits (same md5), and `compare_described` is exact, so the test should fail at the head. Running `confirmation_table::` would confirm it.

Label: no answer borzoi gives is wrong. This is a generated file that was not regenerated, so it is R4 by the definitions. It still has to be fixed before the commit lands, because the crate's own suite fails without it.

## 5. The commit message is a work-in-progress placeholder

R4: tidiness. In `105450865`, at `commit 105450865, message body`.

**What goes wrong.** The commit would land with a body that says it is unfinished. It gives no claim, no before and after, nothing left out and no test results. It also says the suites had not finished, which matters because the confirmation_table manifest is out of date at this commit.

The title says "every whole-file binary read" and the body says the commit settles #1259. The code bounds only reads through `stamped_bytes` that pass a bound. One reader #1259 lists, a NuGet settings file that is not UTF-8, is still read whole with no bound by the text read that runs first.

**Evidence.** - Body: "Work in progress: the suites are still running; this message is completed when they finish."
- brief.md, "The commit", asks for the claim and its inputs, the answers before and after, what is left out, and which test groups ran with their results.
- sdk_discovery.rs `ObservedSettings::read` calls `observed::read_to_string` first and `read_stamped` only on InvalidData. `read_text` calls `stamped_bytes(path, None)`.

**Suggested fix.** Write the message. Narrow the claim to binary reads through `observed::read_stamped*` and their confirmations. Say that text reads, including the first read of a non-UTF-8 settings file, stay unbounded. Give the suite results.

**Second reader.** The commit body does say "Work in progress: the suites are still running; this message is completed when they finish." It has no claim, no before and after, no exclusions and no test results. brief.md, "The commit", requires all of these.

The point about scope is also right. `ObservedSettings::read` calls `observed::read_to_string` first, which goes through `read_text` to `stamped_bytes(path, None)`, so a non-UTF-8 settings file is read whole with no bound before the bounded `read_stamped` runs. #1259 names that reader. The ticket deliberately leaves text reads unbounded, so the code is within its claim, but the message has to say so before it says it settles #1259.

## 6. The manifest header says a fresh session shows one diagnostic where FLAG is defined, but every such row pins two

R4: tidiness. In `783f721eb`, at `crates/lsp/tests/all/watch_event_responses.rs:469`.

**What goes wrong.** Someone reading the table uses the header to tie a stale row to its cause. It says the count is one where FLAG is defined. The rows where FLAG ends up defined (`defs.xml-import-moved`, `defs.props-import-moved`, `B.inc-created-under-inc-glob`, `directory-with-nearer-project-renamed-in`) all say `fresh-diagnostics=2`.

**Evidence.** - HEADER: "how many diagnostics a fresh session shows (one where FLAG is defined: the `#if FLAG` branch's parse error)", copied to lines 6-7 of watch_event_responses.txt.
- All eight rows with FLAG defined pin `fresh-diagnostics=2`, and the commit message also says `fresh-diagnostics=2`.

**Suggested fix.** Change the header to "none unless FLAG is defined, when the `#if FLAG` branch's parse errors show", and regenerate the manifest's header.

**Second reader.** HEADER in watch_event_responses.rs, copied into the manifest, says "one where FLAG is defined: the `#if FLAG` branch's parse error". The rows where FLAG ends up defined are defs.xml moved, defs.props moved, B.inc created and the renamed directory, each for push and pull. All eight pin `fresh-diagnostics=2`, and every other row pins 0. The commit message says 2 as well. The header is wrong; the pinned values are not.

