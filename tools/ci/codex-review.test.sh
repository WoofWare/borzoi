#!/usr/bin/env bash
#
# Tests for codex-review.sh. Each case builds a throwaway world: a bare
# `origin`, a clone of it on a feature branch, an empty home, and a stand-in
# `codex` which writes the session logs and the transcript the real one does
# (a header naming its session, reams of noise, and a review subagent's
# rollout ending in a JSON verdict). `run` is the real script against that
# world; `check` is the real script in a fresh clone of `origin`, which is all
# CI has. And CI runs the gate, with the history it needs.

set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
script="$here/codex-review.sh"
fails=0

assert_eq() { # name expected actual
  if [[ "$2" == "$3" ]]; then
    printf 'ok   - %s\n' "$1"
  else
    printf 'FAIL - %s\n    expected: [%s]\n    actual:   [%s]\n' "$1" "$2" "$3"
    fails=$((fails + 1))
  fi
}

mentions() { # haystack needle
  if grep -qF -- "$2" <<<"$1"; then echo yes; else echo no; fi
}

tmp="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT

BRANCH=feat/one
NOISE="NOISE-MARKER-7f3a"

# The stand-in codex. FAKE_MODE picks what goes wrong; FAKE_VERDICT and
# FAKE_EFFORT pick what the review says.
write_fake_codex() { # path
  cat >"$1" <<'FAKE'
#!/usr/bin/env bash
set -euo pipefail
mode="${FAKE_MODE:-ok}"
usage() {
  echo "fake codex: unexpected arguments: $*" >&2
  exit 64
}
[[ "$1" == review && "$2" == -c && "$3" =~ ^model_reasoning_effort=\"(high|xhigh)\"$ ]] || usage "$@"
# The effort asked for, unless the case says codex ran at another.
effort="${FAKE_EFFORT:-${BASH_REMATCH[1]}}"
[[ "$4" == --base && "$5" =~ ^[0-9a-f]{40}$ ]] || usage "$@"
base="$5"
dir="$CODEX_HOME/sessions/2026/01/01"
mkdir -p "$dir"
n="$(($(cat "$CODEX_HOME/count" 2>/dev/null || echo 0) + 1))"
echo "$n" >"$CODEX_HOME/count"
session="$(printf '%08x-0000-0000' "$n")"
decoy="$(printf '%08x-dec0-0000' "$n")"
root="$(pwd -P)"

verdict() { # correctness
  if [[ "$1" == "patch is correct" ]]; then
    jq -n --arg c "$1" '{findings: [], overall_correctness: $c,
      overall_explanation: "Nothing wrong.", overall_confidence_score: 0.9}'
  else
    jq -n --arg c "$1" --arg root "$root" --arg home "$HOME" '{
      findings: [{
        title: "[P2] Fix the thing",
        body: "See \($root)/crates/x.rs and \($home)/elsewhere.",
        confidence_score: 0.8, priority: 2,
        code_location: {absolute_file_path: "\($root)/crates/x.rs",
                        line_range: {start: 3, end: 4}}
      }],
      overall_correctness: $c,
      overall_explanation: "Broken in \($root)/crates/x.rs.",
      overall_confidence_score: 0.7}'
  fi
}

rollout() { # file parent correctness
  local message
  message="$(verdict "$3")"
  case "$mode" in
    no-verdict) message=null ;;
    not-json) message='"The patch looks fine to me."' ;;
    wrong-shape) message="$(jq -n '{overall_correctness: "maybe", findings: [],
      overall_explanation: "Hard to say."} | tojson')" ;;
    *) message="$(jq -n --argjson v "$message" '$v | tojson')" ;;
  esac
  {
    jq -cn --arg p "$2" '{type: "session_meta", payload: {parent_thread_id: $p,
      source: {subagent: "review"}, cli_version: "0.0.0-fake"}}'
    jq -cn --arg e "$effort" '{type: "turn_context",
      payload: {model: "fake-model", effort: $e}}'
    jq -cn --arg t "$NOISE" '{type: "response_item", payload: {type: "message", text: $t}}'
    jq -cn --argjson m "$message" '{type: "event_msg", payload: {type: "task_complete",
      last_agent_message: $m, duration_ms: 1234}}'
    if [[ "$mode" == two-verdicts ]]; then
      jq -cn --argjson v "$(verdict "patch is correct")" '{type: "event_msg",
        payload: {type: "task_complete", last_agent_message: ($v | tojson), duration_ms: 1}}'
    fi
  } >"$1"
}

jq -cn --arg s "$session" '{type: "session_meta", payload: {id: $s, source: "exec"}}' \
  >"$dir/rollout-$n-parent.jsonl"
if [[ "$mode" != no-rollout ]]; then
  rollout "$dir/rollout-$n-review.jsonl" "$session" "${FAKE_VERDICT:-patch is incorrect}"
fi
if [[ "$mode" == two-rollouts ]]; then
  rollout "$dir/rollout-$n-review-again.jsonl" "$session" "patch is correct"
fi
# Another review, of something else, finishing at the same time, and saying
# the opposite; the transcript below quotes its session id.
rollout "$dir/rollout-$n-decoy.jsonl" "$decoy" "patch is correct"

if [[ "$mode" == edits-tree ]]; then
  echo scribble >>f.txt
fi
if [[ "$mode" == moves-head ]]; then
  git commit --quiet --allow-empty -m "the reviewer commits"
fi

cat <<OUT
OpenAI Codex v0.0.0-fake
--------
workdir: $root
model: fake-model
reasoning effort: $effort
$([[ "$mode" == headerless ]] || echo "session id: $session")
--------
user
changes against '$base'
exec
$NOISE
session id: $decoy
--------
$NOISE
codex
The summary, twice, as the real one prints it.
OUT
if [[ "$mode" == exits-nonzero ]]; then
  exit 1
fi
FAKE
  chmod +x "$1"
}

commit() { # dir message
  git -C "$1" add -A
  git -C "$1" commit --quiet -m "$2"
}

# A world named NAME: `main` holds a base commit, and the clone is on BRANCH
# with one commit over it.
world() { # name
  local w="$tmp/$1"
  mkdir -p "$w/home" "$w/codex-home/sessions" "$w/bin"
  write_fake_codex "$w/bin/codex"
  git init --quiet --bare -b main "$w/origin.git"
  git clone --quiet "$w/origin.git" "$w/work" 2>/dev/null
  git -C "$w/work" config user.name t
  git -C "$w/work" config user.email t@example.invalid
  git -C "$w/work" config commit.gpgsign false
  git -C "$w/work" checkout --quiet -b main
  printf 'l%s\n' 1 2 3 4 5 6 7 8 9 10 11 12 >"$w/work/f.txt"
  printf 'other\n' >"$w/work/g.txt"
  commit "$w/work" base
  git -C "$w/work" push --quiet origin main
  git -C "$w/work" checkout --quiet -b "$BRANCH"
  printf 'l%s\n' 1 2 3 4 5 6 7 8 9 '    ten' 11 12 >"$w/work/f.txt"
  commit "$w/work" change
  printf '%s\n' "$w"
}

# Run `run` in the world W with the extra environment given; print its output,
# then its exit status on a last line. `review_args` are `run`'s arguments.
review_args=()
review() { # w [VAR=value...]
  local w="$1"
  shift
  (
    cd "$w/work" &&
      env -u GITHUB_EVENT_NAME HOME="$w/home" CODEX_HOME="$w/codex-home" BORZOI_CODEX="$w/bin/codex" \
        NOISE="$NOISE" "$@" bash "$script" run --log "$w/log" "${review_args[@]}" 2>&1
    echo "$?"
  )
}

status_of() { # output-with-status
  sed -n '$p' <<<"$1"
}

# Run `check` for the world's branch as CI would: in a fresh clone of origin,
# against origin's `main` and the pushed branch head. Print the exit status.
# `check_driver`, when set, is a merge driver named `mine` which that clone has
# configured.
check_driver=""
check() { # w
  local w="$1" ci
  ci="$(mktemp -d "$w/ci.XXXXXX")"
  git -C "$w/work" push --quiet --force origin "$BRANCH" 2>/dev/null
  git clone --quiet "$w/origin.git" "$ci" 2>/dev/null
  if [[ -n "$check_driver" ]]; then
    git -C "$ci" config merge.mine.driver "$check_driver"
  fi
  (
    cd "$ci" && git checkout --quiet --detach "origin/$BRANCH" &&
      env -u GITHUB_EVENT_NAME HOME="$w/home" bash "$script" check \
        "$BRANCH" "$(git rev-parse origin/main)" "$(git rev-parse "origin/$BRANCH")" >"$w/check.out" 2>&1
    echo "$?"
  )
}

records() { # w: how many review refs origin holds
  git -C "$1/origin.git" for-each-ref refs/reviews | wc -l | tr -d ' '
}

record() { # w round: the round's record
  git -C "$1/origin.git" cat-file commit "refs/reviews/$BRANCH/$2" | awk 'body { print; next } /^$/ { body = 1 }'
}

# --- run records a round --------------------------------------------------------

w="$(world records)"
head="$(git -C "$w/work" rev-parse HEAD)"
base="$(git -C "$w/work" rev-parse main)"
out="$(review "$w")"
assert_eq "a review is recorded" 0 "$(status_of "$out")"
assert_eq "as one ref" 1 "$(records "$w")"
assert_eq "which is a commit" commit "$(git -C "$w/origin.git" cat-file -t "refs/reviews/$BRANCH/1")"
assert_eq "whose one parent is the reviewed commit" "$head" \
  "$(git -C "$w/origin.git" log -1 --format=%P "refs/reviews/$BRANCH/1")"
assert_eq "and whose tree is that commit's" "$(git -C "$w/work" rev-parse "HEAD^{tree}")" \
  "$(git -C "$w/origin.git" rev-parse "refs/reviews/$BRANCH/1^{tree}")"
r="$(record "$w" 1)"
assert_eq "codex is asked for high effort by default" 0 "$(status_of "$out")"
assert_eq "the caller is reminded to leave the checkout alone" yes \
  "$(mentions "$out" "REMINDER: leave this checkout alone until the review finishes")"
assert_eq "the record names its round, branch, head and base" "1 $BRANCH $head $base" \
  "$(jq -r '"\(.round) \(.branch) \(.head) \(.base)"' <<<"$r")"
assert_eq "and the model, effort and session" "fake-model high 00000001-0000-0000 0.0.0-fake 1234" \
  "$(jq -r '"\(.model) \(.effort) \(.codex.session) \(.codex.cli_version) \(.duration_ms)"' <<<"$r")"
assert_eq "the verdict is the review's own, not the concurrent one's" "patch is incorrect 1" \
  "$(jq -r '"\(.verdict.overall_correctness) \(.verdict.findings | length)"' <<<"$r")"
assert_eq "a finding's path is relative to the checkout" "crates/x.rs 3 4 2" \
  "$(jq -r '.verdict.findings[0] | "\(.path) \(.line_range.start) \(.line_range.end) \(.priority)"' <<<"$r")"
assert_eq "its body does not say where the checkout or the home was" "See crates/x.rs and ~/elsewhere." \
  "$(jq -r '.verdict.findings[0].body' <<<"$r")"
assert_eq "the record holds no path of this machine" no "$(mentions "$r" "$tmp")"
assert_eq "the transcript is kept locally" yes "$(mentions "$(cat "$w/log")" "$NOISE")"
assert_eq "and is not in the record" no "$(mentions "$r" "$NOISE")"
assert_eq "nor printed" no "$(mentions "$out" "$NOISE")"
assert_eq "the verdict is printed" yes "$(mentions "$out" "patch is incorrect, 1 finding(s), fake-model at high effort")"
assert_eq "and where it was recorded" yes \
  "$(mentions "$out" "recorded as round 1 of $BRANCH at refs/reviews/$BRANCH/1")"
assert_eq "with its findings" yes "$(mentions "$out" "- [P2] Fix the thing — crates/x.rs:3-4")"

out="$(review "$w" FAKE_VERDICT="patch is correct")"
assert_eq "a second review is recorded" 0 "$(status_of "$out")"
assert_eq "as round 2" "2 patch is correct" \
  "$(record "$w" 2 | jq -r '"\(.round) \(.verdict.overall_correctness)"')"
assert_eq "beside round 1" 2 "$(records "$w")"

# --- run records nothing it cannot stand behind --------------------------------

refuses() { # name [VAR=value...]: `run` exits 2 and leaves no record
  local name="$1" w out
  shift
  nworld=$((nworld + 1))
  w="$(world "refuses$nworld")"
  out="$(review "$w" "$@")"
  assert_eq "$name: an error" 2 "$(status_of "$out")"
  assert_eq "$name: no record" 0 "$(records "$w")"
}
nworld=0
refuses "codex exits non-zero" FAKE_MODE=exits-nonzero
refuses "the review ends without a verdict" FAKE_MODE=no-verdict
refuses "the verdict is prose" FAKE_MODE=not-json
refuses "the verdict has another shape" FAKE_MODE=wrong-shape
refuses "the review left no rollout" FAKE_MODE=no-rollout
refuses "the review left two rollouts" FAKE_MODE=two-rollouts
refuses "the rollout holds two verdicts" FAKE_MODE=two-verdicts
# The only session id in the transcript is one its body quotes, and that
# session's review said "patch is correct".
refuses "the header names no session" FAKE_MODE=headerless
refuses "the review moves HEAD" FAKE_MODE=moves-head
refuses "the checkout is edited during the review" FAKE_MODE=edits-tree

# A round which cannot be recorded still cost a review, so its verdict is
# printed, with what changed.
w="$(world scribbles)"
out="$(review "$w" FAKE_MODE=edits-tree)"
assert_eq "an unrecorded round's verdict is printed" yes "$(mentions "$out" "- [P2] Fix the thing — crates/x.rs:3-4")"
assert_eq "with the change that unmade it" yes "$(mentions "$out" " M f.txt")"

# codex creates its sessions directory with its first session.
w="$(world freshhome)"
rmdir "$w/codex-home/sessions"
assert_eq "the first review in a new codex home is recorded" "0 1" "$(status_of "$(review "$w")") $(records "$w")"

w="$(world effort)"
review_args=(--effort xhigh)
review "$w" >/dev/null
review_args=(--effort medium)
out="$(review "$w")"
review_args=()
assert_eq "--effort xhigh reviews at xhigh" xhigh "$(record "$w" 1 | jq -r .effort)"
assert_eq "an effort the gate does not count is refused before codex runs" "2 1" \
  "$(status_of "$out") $(cat "$w/codex-home/count")"

w="$(world dirty)"
echo uncommitted >>"$w/work/g.txt"
out="$(review "$w")"
assert_eq "a dirty working tree is an error" 2 "$(status_of "$out")"
assert_eq "and codex is not run" no "$([[ -e "$w/codex-home/count" ]] && echo yes || echo no)"

# A transcript written into the checkout would be part of what codex reviews.
w="$(world loginside)"
review_args=(--log "$w/work/review.log")
out="$(review "$w")"
assert_eq "a transcript file the checkout would see is refused before codex runs" "2 no" \
  "$(status_of "$out") $([[ -e "$w/codex-home/count" ]] && echo yes || echo no)"
assert_eq "and the refusal leaves the checkout clean" "" "$(git -C "$w/work" status --porcelain)"
review_args=(--log "$w/work/g.txt")
out="$(review "$w")"
review_args=()
assert_eq "so is a tracked one, which is left as it was" "2 other" "$(status_of "$out") $(cat "$w/work/g.txt")"

w="$(world onmain)"
git -C "$w/work" checkout --quiet main
assert_eq "main is not reviewed" 2 "$(status_of "$(review "$w")")"

w="$(world detached)"
git -C "$w/work" checkout --quiet --detach
assert_eq "a detached HEAD is not reviewed" 2 "$(status_of "$(review "$w")")"

w="$(world nodiff)"
git -C "$w/work" checkout --quiet -b empty main
assert_eq "a branch with no change is not reviewed" 2 "$(status_of "$(review "$w")")"
assert_eq "and codex is not run for it" no "$([[ -e "$w/codex-home/count" ]] && echo yes || echo no)"

# --- two writers ---------------------------------------------------------------

# Another writer takes round 1 between this writer's listing and its push: the
# pre-push hook is that moment.
w="$(world race)"
cat >"$w/work/.git/hooks/pre-push" <<HOOK
#!/bin/sh
if [ ! -e "$w/raced" ]; then
  : >"$w/raced"
  git --git-dir="$w/origin.git" update-ref "refs/reviews/$BRANCH/1" "\$(git --git-dir="$w/origin.git" rev-parse main)"
fi
HOOK
chmod +x "$w/work/.git/hooks/pre-push"
other="$(git -C "$w/origin.git" rev-parse main)"
out="$(review "$w")"
assert_eq "a lost race still records" 0 "$(status_of "$out")"
assert_eq "the other writer's round 1 is untouched" "$other" \
  "$(git -C "$w/origin.git" rev-parse "refs/reviews/$BRANCH/1")"
assert_eq "and this one is round 2" 2 "$(record "$w" 2 | jq -r .round)"
assert_eq "a round that is no record does not stop the gate" 0 "$(check "$w")"
assert_eq "which says so" yes "$(mentions "$(cat "$w/check.out")" "round 1: not a readable record")"

# A push that fails for another reason is an error, and the review it cost is
# still printed.
w="$(world pushfails)"
printf '#!/bin/sh\nexit 1\n' >"$w/work/.git/hooks/pre-push"
chmod +x "$w/work/.git/hooks/pre-push"
out="$(review "$w")"
assert_eq "a refused push is an error, with no record" "2 0" "$(status_of "$out") $(records "$w")"
assert_eq "and the verdict is printed all the same" yes "$(mentions "$out" "- [P2] Fix the thing — crates/x.rs:3-4")"

# --- check ---------------------------------------------------------------------

w="$(world gate)"
assert_eq "an unreviewed branch fails the gate" 1 "$(check "$w")"
review "$w" >/dev/null
assert_eq "a reviewed branch passes" 0 "$(check "$w")"
assert_eq "and the gate reports the verdict without judging it" yes \
  "$(mentions "$(cat "$w/check.out")" "patch is incorrect, 1 finding(s)")"

echo more >>"$w/work/g.txt"
commit "$w/work" "a change after the review"
assert_eq "a commit after the review fails the gate" 1 "$(check "$w")"
assert_eq "which names the round that reviewed something else" yes \
  "$(mentions "$(cat "$w/check.out")" "round 1: reviewed")"
review "$w" >/dev/null
assert_eq "until it is reviewed too" 0 "$(check "$w")"

w="$(world whitespace)"
review "$w" >/dev/null
printf 'l%s\n' 1 2 3 4 5 6 7 8 9 '  ten' 11 12 >"$w/work/f.txt"
git -C "$w/work" commit --quiet --amend -a -m change
assert_eq "a whitespace-only change to the patch fails the gate" 1 "$(check "$w")"

w="$(world binary)"
printf '\000\001\002' >"$w/work/b.bin"
commit "$w/work" "a binary file"
review "$w" >/dev/null
assert_eq "a reviewed binary file passes" 0 "$(check "$w")"
printf '\000\001\003' >"$w/work/b.bin"
git -C "$w/work" commit --quiet --amend -a -m "a binary file"
assert_eq "a change to its bytes fails the gate" 1 "$(check "$w")"

# `main` moves, away from the patch, and the branch is rebased onto it: the
# same patch, so the same review.
w="$(world rebase)"
review "$w" >/dev/null
git -C "$w/work" checkout --quiet main
printf 'l%s\n' ONE 2 3 4 5 6 7 8 9 10 11 12 >"$w/work/f.txt"
printf 'other, moved\n' >"$w/work/g.txt"
commit "$w/work" "main moves"
git -C "$w/work" push --quiet origin main
git -C "$w/work" checkout --quiet "$BRANCH"
git -C "$w/work" rebase --quiet main
assert_eq "a rebase which keeps the change keeps the review" 0 "$(check "$w")"
# `main` moves again, two lines from the change: it still replays cleanly.
git -C "$w/work" checkout --quiet main
printf 'l%s\n' ONE 2 3 4 5 6 SEVEN 8 9 10 11 12 >"$w/work/f.txt"
commit "$w/work" "main moves nearby"
git -C "$w/work" push --quiet origin main
git -C "$w/work" checkout --quiet "$BRANCH"
git -C "$w/work" rebase --quiet main
assert_eq "so does a rebase over a nearby change" 0 "$(check "$w")"
# And onto the changed line itself: the rebase conflicts, and its resolution
# is no replay of what was reviewed.
git -C "$w/work" checkout --quiet main
printf 'l%s\n' ONE 2 3 4 5 6 SEVEN 8 9 TEN 11 12 >"$w/work/f.txt"
commit "$w/work" "main changes the same line"
git -C "$w/work" push --quiet origin main
git -C "$w/work" checkout --quiet "$BRANCH"
git -C "$w/work" rebase --quiet main >/dev/null 2>&1
printf 'l%s\n' ONE 2 3 4 5 6 SEVEN 8 9 '    ten' 11 12 >"$w/work/f.txt"
git -C "$w/work" add f.txt
GIT_EDITOR=true git -C "$w/work" rebase --continue >/dev/null 2>&1
assert_eq "a rebase which conflicted needs a new review" 1 "$(check "$w")"

# A clone with a merge driver configured replays as one without: the driver
# here would resolve the conflict in the reviewed change's favour.
w="$(world driver)"
git -C "$w/work" checkout --quiet main
echo 'f.txt merge=mine' >"$w/work/.gitattributes"
commit "$w/work" "a merge driver for f.txt"
git -C "$w/work" push --quiet origin main
git -C "$w/work" rebase --quiet main "$BRANCH"
review "$w" >/dev/null
git -C "$w/work" checkout --quiet main
printf 'l%s\n' 1 2 3 4 5 6 7 8 9 TEN 11 12 >"$w/work/f.txt"
commit "$w/work" "main changes the same line"
git -C "$w/work" push --quiet origin main
git -C "$w/work" checkout --quiet "$BRANCH"
git -C "$w/work" rebase --quiet main >/dev/null 2>&1
printf 'l%s\n' 1 2 3 4 5 6 7 8 9 '    ten' 11 12 >"$w/work/f.txt"
git -C "$w/work" add f.txt
GIT_EDITOR=true git -C "$w/work" rebase --continue >/dev/null 2>&1
without="$(check "$w")"
check_driver='cp %B %A'
with="$(check "$w")"
check_driver=""
assert_eq "a clone's merge driver does not change the gate's answer" "1 1" "$without $with"

# A round deleted from origin is gone from a clone which had fetched it.
w="$(world pruned)"
review "$w" >/dev/null
git -C "$w/work" push --quiet origin "$BRANCH"
local_check() { (cd "$w/work" && env -u GITHUB_EVENT_NAME HOME="$w/home" bash "$script" check >/dev/null 2>&1; echo "$?"); }
before="$(local_check)"
git -C "$w/origin.git" update-ref -d "refs/reviews/$BRANCH/1"
assert_eq "a round removed from origin no longer passes a clone which had it" "0 1" "$before $(local_check)"

# The same edit, moved to another place where the same lines surround it, is
# another change.
w="$(world moved)"
git -C "$w/work" checkout --quiet main
block() { printf '%s\n' a b c "$1" d e f; }
{ block old; echo middle; block old; } >"$w/work/dup.txt"
commit "$w/work" "two alike blocks"
git -C "$w/work" push --quiet origin main
git -C "$w/work" checkout --quiet -B "$BRANCH" main
{ block new; echo middle; block old; } >"$w/work/dup.txt"
commit "$w/work" "change the first"
review "$w" >/dev/null
assert_eq "an edit to the first of two alike blocks is reviewed" 0 "$(check "$w")"
{ block old; echo middle; block new; } >"$w/work/dup.txt"
git -C "$w/work" commit --quiet --amend -a -m "change the second"
assert_eq "the same edit to the second is not" 1 "$(check "$w")"

w="$(world medium)"
review "$w" FAKE_EFFORT=medium >/dev/null
assert_eq "a review at medium effort does not pass the gate" 1 "$(check "$w")"
assert_eq "which says why" yes "$(mentions "$(cat "$w/check.out")" "at medium reasoning effort")"
review_args=(--effort xhigh)
review "$w" >/dev/null
review_args=()
assert_eq "one at xhigh does" 0 "$(check "$w")"

# A record of another branch, whose name extends this one's, is not this
# branch's; nor is a commit whose message is not a record.
w="$(world strays)"
review "$w" >/dev/null
reviewed="$(git -C "$w/origin.git" rev-parse "refs/reviews/$BRANCH/1")"
git -C "$w/origin.git" update-ref "refs/reviews/$BRANCH/x/1" "$reviewed"
git -C "$w/origin.git" update-ref -d "refs/reviews/$BRANCH/1"
reviewed_head="$(git -C "$w/work" rev-parse HEAD)"
junk="$(jq -n --arg head "$reviewed_head" '{schema: 1, head: $head, base: "--output=/dev/null", effort: "high"}' |
  git -C "$w/work" commit-tree "$reviewed_head^{tree}" -p "$reviewed_head")"
git -C "$w/work" push --quiet origin "$junk:refs/reviews/$BRANCH/junk"
git -C "$w/origin.git" update-ref "refs/reviews/$BRANCH/1" "$junk"
assert_eq "a stray ref and a malformed record review nothing" 1 "$(check "$w")"
assert_eq "the malformed one is reported" yes "$(mentions "$(cat "$w/check.out")" "round 1: not a readable record")"

# The pull_request event names the branch, base and head.
w="$(world event)"
review "$w" >/dev/null
git -C "$w/work" push --quiet origin "$BRANCH"
git clone --quiet "$w/origin.git" "$w/ci" 2>/dev/null
event_check() { # [VAR=value...]
  (
    cd "$w/ci" && env HOME="$w/home" GITHUB_EVENT_NAME=pull_request GITHUB_HEAD_REF="$BRANCH" \
      GITHUB_PR_BASE_SHA="$(git rev-parse origin/main)" \
      GITHUB_PR_HEAD_SHA="$(git rev-parse "origin/$BRANCH")" "$@" bash "$script" check >/dev/null 2>&1
    echo "$?"
  )
}
assert_eq "a pull_request event's branch, base and head are checked" 0 "$(event_check)"
assert_eq "a pull_request event without its head is an error" 2 "$(event_check GITHUB_PR_HEAD_SHA=)"
assert_eq "an unknown base is an error" 2 \
  "$(event_check GITHUB_PR_BASE_SHA=0123456789012345678901234567890123456789)"
assert_eq "another event has no pull request" 2 "$(event_check GITHUB_EVENT_NAME=merge_group)"

# --- CI runs it -----------------------------------------------------------------

ci="$repo/.github/workflows/ci.yml"
job="$(awk '
  /^  codex-review:$/ { on = 1; print; next }
  on && /^  [A-Za-z0-9_-]+:$/ { exit }
  on { print }
' "$ci")"
assert_eq "ci.yml has a codex-review job running the gate" yes \
  "$(mentions "$job" "run: bash tools/ci/codex-review.sh check")"
assert_eq "the job fetches the history the diff needs" yes "$(mentions "$job" "fetch-depth: 0")"
assert_eq "the job checks out, and runs the gate, on pull requests only" 2 \
  "$(grep -cF "if: github.event_name == 'pull_request'" <<<"$job")"
# shellcheck disable=SC2016
assert_eq "the job passes the pull request's head" yes \
  "$(mentions "$job" 'GITHUB_PR_HEAD_SHA: ${{ github.event.pull_request.head.sha }}')"
assert_eq "the job is required" yes \
  "$(awk '/^  all-required-checks-complete:$/ { on = 1 } on' "$ci" |
    grep -qx '      - codex-review' && echo yes || echo no)"
assert_eq "the lint job runs this test" yes \
  "$(mentions "$(cat "$ci")" "run: bash tools/ci/codex-review.test.sh")"

if ((fails > 0)); then
  printf '\n%d failure(s)\n' "$fails"
  exit 1
fi
printf '\nall passed\n'
