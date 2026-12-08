#!/usr/bin/env bash
#
# One `codex review` round, recorded where a pull request's gate can find it.
#
# `codex review` prints a transcript of several hundred kilobytes and exits 0
# whatever it found. Its verdict is structured all the same: the review
# subagent's session log (a rollout file under $CODEX_HOME/sessions) ends in a
# `task_complete` event whose message is JSON, a list of findings and an
# overall "patch is correct" or "patch is incorrect". `run` keeps the
# transcript in a local file and takes the verdict from that log, so nothing is
# parsed out of free text and the transcript is never uploaded.
#
# A record is a commit: its one parent is the reviewed commit, its tree is
# that commit's, its message is the record (JSON: the round, the base, the
# model and its reasoning effort, the verdict), and it lives on the remote at
#
#   refs/reviews/<branch>/<round>
#
# (GitHub refuses a tag object outside refs/tags, so the record is not one.)
# Each round is its own ref, created once and never updated, so two writers
# cannot lose one another's record: a ref that already exists refuses the
# push, and the loser takes the next number. Pushing the ref pushes the
# reviewed commit with it, so a round can be recorded before its branch is
# pushed, and the commit outlives a later force-push of the branch.
#
# `check` is the gate. It passes when some recorded round, run at high or
# xhigh reasoning effort, reviewed the change the pull request proposes. A
# round reviewed the change from its base to its commit; it reviewed the pull
# request's when replaying that change onto the pull request's merge base (a
# three-way merge) gives, without conflict, exactly the tree of the pull
# request's head. So a rebase which the reviewed change survives intact keeps
# its review, and any other difference, a byte of whitespace or the same edit
# at another place, needs a new one. The gate reports the round's verdict and
# does not judge it: whether a finding is in the change's domain is the
# author's call.
#
# Records are read from, and written to, the repository itself. A round
# recorded in a fork is not seen, so a fork's pull request passes only when
# the repository holds a round for the same change.
#
# A ref cannot sit beneath another, so a branch whose name is another branch's
# followed by one of its round numbers (`fix/1` after `fix`) cannot record a
# round: the push is refused, and `run` says so.
#
# Usage:
#   codex-review.sh run [--effort high|xhigh] [--log FILE]
#     Review the current branch's commits since its merge base with the
#     remote's `main`, at the given reasoning effort (default: high), and
#     record the round. The working tree must be clean before and after: codex
#     reviews the working tree, and the record names a commit. The transcript
#     goes to FILE (default: a new temporary file); the verdict is printed.
#   codex-review.sh check [BRANCH BASE HEAD]
#     Without arguments: in CI, the pull request's (GITHUB_HEAD_REF,
#     GITHUB_PR_BASE_SHA, GITHUB_PR_HEAD_SHA); otherwise the current branch,
#     the remote's `main` and HEAD.
#
# Environment:
#   BORZOI_CODEX  the codex binary (default: ~/.local/bin/codex)
#   CODEX_HOME    codex's state directory (default: ~/.codex)
#
# Exit status: 0 when the round is recorded (`run`) or the change is reviewed
# (`check`); 1 when `check` finds no round for the change; 2 when the command
# cannot do its job, in which case `run` has recorded nothing.

set -euo pipefail
export LC_ALL=C

remote=origin
ref_root=refs/reviews
# A lost race for a round number takes the next one; this bounds the retries.
max_push_attempts=5

die() {
  echo "codex-review: $*" >&2
  exit 2
}

command -v jq >/dev/null || die "jq is not on PATH"
invoked_from="$PWD"
cd "$(git rev-parse --show-toplevel 2>/dev/null)" || die "not in a git repository"

is_sha() {
  [[ "$1" =~ ^[0-9a-f]{40}$ ]]
}

tree_of() { # commit
  git rev-parse --verify --quiet "$1^{tree}"
}

# The tree which the change from BASE to CHANGED makes of ONTO, as a three-way
# merge; fails when the change does not replay there without conflict. The
# merge reads no attributes, so it is the same merge in every clone: one with
# the manifest merge driver configured (AGENTS.md) replays as CI's does.
replayed_tree() { # base changed onto
  local out no_attributes
  no_attributes="$(git hash-object -t tree /dev/null)"
  out="$(git --attr-source="$no_attributes" merge-tree --write-tree --merge-base="$1" "$3" "$2" 2>/dev/null)" ||
    return 1
  printf '%s\n' "${out%%$'\n'*}"
}

# The tip of the remote's `main`.
remote_main() {
  git fetch --quiet "$remote" refs/heads/main 2>/dev/null ||
    die "cannot fetch main from $remote"
  git rev-parse --verify --quiet 'FETCH_HEAD^{commit}' ||
    die "the fetch of main from $remote left no commit"
}

# The round numbers BRANCH has on the remote, one a line. A ref under the
# prefix whose remainder is not a round number belongs to another branch
# (`a/b` beside `a`).
remote_rounds() { # branch
  local prefix="$ref_root/$1/" listing _sha ref
  listing="$(git ls-remote "$remote" "$prefix*")" ||
    die "cannot list $prefix* on $remote"
  while IFS=$'\t' read -r _sha ref; do
    ref="${ref#"$prefix"}"
    if [[ "$ref" =~ ^[1-9][0-9]{0,8}$ ]]; then
      printf '%s\n' "$ref"
    fi
  done <<<"$listing"
}

next_round() { # branch
  local rounds max=0 n
  rounds="$(remote_rounds "$1")" || exit 2
  while read -r n; do
    if [[ -n "$n" ]] && ((n > max)); then
      max="$n"
    fi
  done <<<"$rounds"
  printf '%s\n' "$((max + 1))"
}

# The message of the commit OBJECT: everything after its first blank line.
commit_message() { # object
  git cat-file commit "$1" | awk 'body { print; next } /^$/ { body = 1 }'
}

# --- run ----------------------------------------------------------------------

# The session id `codex review` prints in its header, between the first two
# rules. Only the header is read: the transcript below it quotes files and
# command output, which can hold a line of the same shape.
header_session() { # log
  awk '
    /^--------$/ { rules++; next }
    rules == 1 && /^session id: / { print $3; exit }
    rules >= 2 { exit }
  ' "$1"
}

# Every rollout file under the sessions directory, which codex creates with
# its first session.
rollout_files() { # sessions-dir
  [[ -d "$1" ]] || return 0
  find "$1" -type f -name 'rollout-*.jsonl' | sort
}

# The rollout file of the review subagent the session SESSION started: the one
# file, among those the review created, whose first record says so.
find_rollout() { # session before after
  local f found=()
  while IFS= read -r f; do
    if [[ -n "$f" ]] && head -n 1 "$f" | jq -e --arg session "$1" '
        .type == "session_meta"
        and .payload.source == {subagent: "review"}
        and .payload.parent_thread_id == $session
      ' >/dev/null 2>&1; then
      found+=("$f")
    fi
  done < <(comm -13 "$2" "$3")
  ((${#found[@]} == 1)) ||
    die "expected one review rollout for session $1, found ${#found[@]}"
  printf '%s\n' "${found[0]}"
}

# The record of one round, from the review's rollout file. A rollout that does
# not hold exactly one verdict of the expected shape is an error, never a
# record. Paths inside the checkout are made relative to it, and the home
# directory is abbreviated, so a record does not publish where the checkout
# was.
read -r -d '' record_program <<'JQ' || true
def text($what): if type == "string" then . else error("\($what) is not a string") end;
def scrub: split($root + "/") | join("") | split($home + "/") | join("~/");
reduce inputs as $r (
  {meta: null, contexts: [], completes: []};
  if $r.type == "session_meta" then .meta = $r.payload
  elif $r.type == "turn_context" then
    .contexts += [{model: $r.payload.model, effort: $r.payload.effort}]
  elif $r.type == "event_msg" and $r.payload.type == "task_complete" then
    .completes += [$r.payload]
  else . end
)
| (.contexts | unique) as $contexts
| if ($contexts | length) != 1 then
    error("expected one model and effort, found \($contexts | length)")
  else . end
| if (.completes | length) != 1 then
    error("expected one task_complete event, found \(.completes | length)")
  else . end
| .completes[0] as $done
| ($done.last_agent_message
   | if type == "string" then . else error("the review ended without a verdict") end
   | try fromjson catch error("the verdict is not JSON")) as $v
| if ($v | type) != "object" then error("the verdict is not an object") else . end
| if ($v.overall_correctness | IN("patch is correct", "patch is incorrect") | not) then
    error("the verdict has no overall_correctness")
  else . end
| if ($v.findings | type) != "array" then error("the verdict has no findings list") else . end
| {
    schema: 1,
    branch: $branch,
    round: null,
    head: $head,
    base: $base,
    model: ($contexts[0].model | text("the model")),
    effort: ($contexts[0].effort | text("the reasoning effort")),
    codex: {cli_version: .meta.cli_version, session: $session},
    duration_ms: $done.duration_ms,
    verdict: {
      overall_correctness: $v.overall_correctness,
      overall_explanation: ($v.overall_explanation | text("the explanation") | scrub),
      overall_confidence_score: $v.overall_confidence_score,
      findings: [
        $v.findings[]
        | {
            title: (.title | text("a finding's title") | scrub),
            body: (.body | text("a finding's body") | scrub),
            priority,
            confidence_score,
            path: (.code_location.absolute_file_path | text("a finding's path") | scrub),
            line_range: .code_location.line_range
          }
      ]
    }
  }
JQ

read -r -d '' summary_program <<'JQ' || true
"\(.verdict.overall_correctness), \(.verdict.findings | length) finding(s), "
  + "\(.model) at \(.effort) effort",
"",
.verdict.overall_explanation,
(.verdict.findings[]
 | "",
   "- \(.title) — \(.path):\(.line_range.start)-\(.line_range.end)",
   "  \(.body)")
JQ

cmd_run() {
  local log="" effort=high
  while (($# > 0)); do
    case "$1" in
      --effort)
        (($# >= 2)) || die "--effort needs a value"
        [[ "$2" == high || "$2" == xhigh ]] || die "--effort is high or xhigh: the gate counts no other"
        effort="$2"
        shift 2
        ;;
      --log)
        (($# >= 2)) || die "--log needs a file"
        log="$2"
        shift 2
        ;;
      *) die "run: unexpected argument $1" ;;
    esac
  done

  local codex="${BORZOI_CODEX:-$HOME/.local/bin/codex}"
  local sessions="${CODEX_HOME:-$HOME/.codex}/sessions"
  [[ -x "$codex" ]] || die "no codex at $codex"

  # The transcript is written while codex reads the working tree, so its file
  # must be one the checkout does not see.
  if [[ -z "$log" ]]; then
    log="$(mktemp "${TMPDIR:-/tmp}/codex-review.XXXXXX")"
  elif [[ "$log" != /* ]]; then
    log="$invoked_from/$log"
  fi
  local new_log=no
  [[ -e "$log" ]] || new_log=yes
  : >>"$log" || die "cannot write the transcript to $log"
  if git ls-files --error-unmatch -- "$log" >/dev/null 2>&1 ||
    [[ -n "$(git status --porcelain -- "$log" 2>/dev/null)" ]]; then
    if [[ "$new_log" == yes ]]; then
      rm -f -- "$log"
    fi
    die "the transcript's file, $log, is in the checkout and not ignored: codex would review it"
  fi

  local branch head root
  branch="$(git branch --show-current)"
  [[ -n "$branch" ]] || die "HEAD is detached: a round is recorded against a branch"
  [[ "$branch" != main ]] || die "on main: review a branch"
  # codex reviews the working tree, and the record names a commit.
  [[ -z "$(git status --porcelain)" ]] || die "the working tree is not clean: commit first"
  head="$(git rev-parse HEAD)"
  root="$(pwd -P)"

  local main_tip base
  main_tip="$(remote_main)" || exit 2
  base="$(git merge-base "$head" "$main_tip")" || die "no merge base of HEAD and $remote's main"
  [[ "$(tree_of "$base")" != "$(tree_of "$head")" ]] ||
    die "HEAD does not differ from its merge base with main: nothing to review"

  local work
  work="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$work'" EXIT

  rollout_files "$sessions" >"$work/before"
  echo "codex-review: reviewing $branch ($head) against $base; transcript in $log" >&2
  echo "codex-review: REMINDER: leave this checkout alone until the review finishes (several minutes)." \
    "Do not edit, stash, commit or switch branches here: codex reads the working tree," \
    "and a round during which it changed is printed but not recorded." >&2
  "$codex" review -c "model_reasoning_effort=\"$effort\"" --base "$base" >"$log" 2>&1 ||
    die "codex review failed; its transcript is $log"
  rollout_files "$sessions" >"$work/after"

  local session rollout
  session="$(header_session "$log")"
  [[ "$session" =~ ^[0-9a-f-]+$ ]] || die "no session id in the header of $log"
  rollout="$(find_rollout "$session" "$work/before" "$work/after")" || exit 2
  jq -n \
    --arg branch "$branch" --arg head "$head" --arg base "$base" \
    --arg session "$session" --arg root "$root" --arg home "$HOME" \
    "$record_program" "$rollout" >"$work/verdict.json" ||
    die "cannot read a verdict from $rollout"
  # The review is paid for by now: print it before anything else can fail.
  jq -r "$summary_program" "$work/verdict.json"
  echo

  # Whatever changed the checkout meanwhile, the reviewer's own experiments or
  # an edit made beside it, codex may have read it as part of the change.
  local left
  left="$(git status --porcelain)"
  [[ "$(git rev-parse HEAD)" == "$head" && -z "$left" ]] || {
    printf '%s\n' "$left" >&2
    die "the checkout changed during the review, so the round reviewed no one commit and is not recorded"
  }

  local attempt round commit ref
  for ((attempt = 1; attempt <= max_push_attempts; attempt++)); do
    round="$(next_round "$branch")" || exit 2
    ref="$ref_root/$branch/$round"
    jq --argjson round "$round" '.round = $round' "$work/verdict.json" >"$work/record.json"
    commit="$(git commit-tree "$head^{tree}" -p "$head" -F "$work/record.json")" ||
      die "cannot write the record's commit"
    # The empty expected value makes the push create-only.
    if git push --quiet "$remote" "--force-with-lease=$ref:" "$commit:$ref" 2>"$work/push.err"; then
      echo "recorded as round $round of $branch at $ref on $remote; transcript in $log"
      return 0
    fi
    # Refused because another writer took this number: try the next. Anything
    # else is a failure to report.
    remote_rounds "$branch" | grep -qx "$round" || {
      cat "$work/push.err" >&2
      die "cannot push $ref to $remote"
    }
  done
  die "lost the race for a round number $max_push_attempts times"
}

# --- check --------------------------------------------------------------------

cmd_check() {
  local branch base head
  if (($# == 3)); then
    branch="$1" base="$2" head="$3"
  elif (($# != 0)); then
    die "check takes BRANCH BASE HEAD, or nothing"
  else
    case "${GITHUB_EVENT_NAME:-}" in
      pull_request)
        branch="${GITHUB_HEAD_REF:-}" base="${GITHUB_PR_BASE_SHA:-}" head="${GITHUB_PR_HEAD_SHA:-}"
        [[ -n "$branch" && -n "$base" && -n "$head" ]] ||
          die "a pull_request event without GITHUB_HEAD_REF, GITHUB_PR_BASE_SHA and GITHUB_PR_HEAD_SHA"
        ;;
      "")
        branch="$(git branch --show-current)"
        [[ -n "$branch" ]] || die "HEAD is detached; pass BRANCH BASE HEAD"
        base="$(remote_main)" || exit 2
        head="$(git rev-parse HEAD)"
        ;;
      *) die "no pull request in a ${GITHUB_EVENT_NAME} event; pass BRANCH BASE HEAD" ;;
    esac
  fi
  git check-ref-format "refs/heads/$branch" || die "not a branch name: $branch"
  git cat-file -e "$base^{commit}" 2>/dev/null ||
    die "the base $base is not a commit in this clone (a shallow checkout needs fetch-depth: 0)"
  git cat-file -e "$head^{commit}" 2>/dev/null || die "the head $head is not a commit in this clone"

  local merge_base want
  merge_base="$(git merge-base "$base" "$head")" || die "no merge base of $base and $head"
  want="$(tree_of "$head")"
  [[ "$want" != "$(tree_of "$merge_base")" ]] || die "$head does not differ from its merge base with $base"

  local prefix="$ref_root/$branch/"
  git fetch --quiet --prune "$remote" "+$prefix*:$prefix*" || die "cannot fetch $prefix* from $remote"

  # TARGET is the record's parent, the reviewed commit; a commit with another
  # number of parents leaves it something other than one sha.
  local ref type object target round record rbase effort seen=0
  while read -r ref type object target; do
    round="${ref#"$prefix"}"
    [[ "$round" =~ ^[1-9][0-9]{0,8}$ ]] || continue
    seen=$((seen + 1))
    record=""
    if [[ "$type" == commit ]]; then
      record="$(commit_message "$object" | jq -c 'select(type == "object" and .schema == 1)' 2>/dev/null)" ||
        record=""
    fi
    rbase="$(jq -r '.base | strings' <<<"$record" 2>/dev/null)" || rbase=""
    effort="$(jq -r '.effort | strings' <<<"$record" 2>/dev/null)" || effort=""
    if [[ -z "$record" ]] || ! is_sha "$rbase" || ! is_sha "$target" ||
      ! git cat-file -e "$rbase^{commit}" 2>/dev/null; then
      echo "round $round: not a readable record"
      continue
    fi
    if [[ "$(replayed_tree "$rbase" "$target" "$merge_base")" != "$want" ]]; then
      echo "round $round: reviewed $target, a different change"
      continue
    fi
    if [[ "$effort" != high && "$effort" != xhigh ]]; then
      echo "round $round: reviewed this change, but at $effort reasoning effort"
      continue
    fi
    echo "round $round reviewed this change at $effort reasoning effort:"
    jq -r '"  \(.verdict.overall_correctness), \(.verdict.findings | length) finding(s)",
      (.verdict.findings[] | "  - \(.title)")' <<<"$record"
    return 0
  done < <(git for-each-ref --sort=version:refname \
    --format='%(refname) %(objecttype) %(objectname) %(parent)' "$prefix")

  echo "codex-review: none of the $seen recorded round(s) of $branch reviewed the change from $merge_base to $head." >&2
  echo "Run \`bash tools/ci/codex-review.sh run\` on the branch's head, then rerun this check." >&2
  return 1
}

case "${1:-}" in
  run)
    shift
    cmd_run "$@"
    ;;
  check)
    shift
    cmd_check "$@"
    ;;
  *) die "usage: codex-review.sh run [--log FILE] | check [BRANCH BASE HEAD]" ;;
esac
