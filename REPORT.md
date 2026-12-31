# #1254: only the SDK's own `_OR_GREATER` names

Branch: `claude/only-the-sdks-own-names-1254`, one commit (8c0745a0) on origin/main 7ffdad02.

## What it does

`BuildAddedSymbols::may_add` treated any name ending in `_OR_GREATER` as one
the SDK might add, so a project testing `TEST_NET6_0_OR_GREATER` never had that
name decided. The SDK only writes two forms of `_OR_GREATER` name: a framework
name (`NET6_0_OR_GREATER`, `NETCOREAPP3_1_OR_GREATER`, ...), and the target
platform's identifier, upper-cased with dots turned into underscores
(`WINDOWS10_0_17763_0_OR_GREATER`). Now only those forms count. A platform
letter may come out non-ASCII, because the build upper-cases in its own
culture (Turkish `i` becomes `İ`), so that case is still allowed.

This changes answers: names like `TEST_NET6_0_OR_GREATER` and
`NET_FOO_OR_GREATER` are now decided as absent where the project
doesn't define them.

## What the adversarial subagent found

It found one real gap. On SDK 8, `_FrameworkIdentifierForImplicitDefine` is set
during evaluation, before Directory.Build.targets, so a user who sets it there
(or in the project, with a target that runs earlier on SDK 10) makes the build
define `FOO8_0_OR_GREATER`, which the new rule ruled out. The fix adds that
property to the foreign writes `any_name_added` checks, so a project that writes
it gets `Form::Any`. A new row in the `fsc_defines_grid` (SDK 8, the prefix set in
Directory.Build.targets) holds this against a real build. Its other probes
(semicolons, spaces, odd characters, cultures, other SDK files, workloads)
found nothing.

## Checks

Passed (on b9b1b739, which had the same content on 39acbb98; the commits
main gained since touch none of these files):

- `cargo fmt --check`
- `cargo clippy --workspace --all-targets --all-features -D warnings`
- featureless clippy and rustdoc for `borzoi-msbuild`, and rustdoc with all features
- `cargo test -p borzoi-msbuild` (1684 unit, 463 integration, including the
  grid on SDK 10 and 8)
- `cargo test -p borzoi` (1262 unit, 823 integration)
- `cargo test -p borzoi-corpus-diff`

Undo checks:

- Without the new rule, two unit tests fail (the names it now rejects).
- Without the prefix property in the written list, the new grid row fails as
  "wrong lacks[FOO5_0_OR_GREATER … FOO8_0_OR_GREATER]".

Left to CI:

- `tools/ci/corpus-sweeps.sh msbuild lsp`: still running here when I pushed.
  If it finds something, I'll push the fix and say so here.
- `tools/ci/project-corpus-gate.sh`: not run, because this session can't reach
  the corpus repositories.

## Docs

`docs/completed/sdk-implicit-defines-plan.md` now describes the narrower rule.
