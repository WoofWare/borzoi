#!/usr/bin/env bash
#
# Tests for corpus-sweeps.sh: `ci.yml` runs every ignored test through it,
# each step exactly once and from its own crate's job, and each step is a
# command the script knows.
#
# `nix` is replaced by a fake that prints what it was asked to run, so nothing
# here builds or tests anything.
#
# Run `bash tools/ci/corpus-sweeps.test.sh` with Ruby and its standard YAML
# library on PATH. A failed reader adds a mismatch even after partial output.

set -uo pipefail
unset CDPATH

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
ci="$repo/.github/workflows/ci.yml"
script="$here/corpus-sweeps.sh"
fails=0

assert_eq() { # name expected actual
  if [[ "$2" == "$3" ]]; then
    printf 'ok   - %s\n' "$1"
  else
    printf 'FAIL - %s\n    expected: [%s]\n    actual:   [%s]\n' "$1" "$2" "$3"
    fails=$((fails + 1))
  fi
}

# The CI job that runs a crate's sweeps: the one its change filter gates.
job_of() {
  case "$1" in
    cst) echo test-cst ;;
    print) echo test-print ;;
    msbuild) echo test-msbuild ;;
    nuget) echo test-nuget ;;
    sema) echo test-sema-sweeps ;;
    lsp) echo test-lsp-sweeps ;;
    *) echo "no job for crate '$1'" ;;
  esac
}

# Let the YAML reader supplied with Ruby resolve step boundaries and folded
# scalars. Check each whole command together with its own condition, wherever
# the condition stands in the mapping. Keep a separate check of script mentions
# in the source for invocations outside the supported one-line form.
ci_steps() {
  ruby -ryaml -e '
    workflow = YAML.safe_load(STDIN.read)
    workflow.fetch("jobs").each do |name, job|
      job.fetch("steps", []).each do |step|
        command = step.fetch("run", "")
        next unless command.include?("corpus-sweeps.sh")
        unless command.match?(%r{\Abash tools/ci/corpus-sweeps\.sh(?: [a-z0-9-]+)+\z})
          puts "unexpected sweep command on #{name}"
          next
        end
        if workflow.key?("defaults") || (job.keys & %w[if continue-on-error defaults strategy]).any? ||
           (step.keys & %w[continue-on-error shell]).any? || step["if"] != ARGV.fetch(0)
          puts "unexpected guard on #{name}"
          next
        end
        command.split.drop(2).each { |sweep| puts "#{name} #{sweep}" }
      end
    end
  ' "steps.gate.outputs.run == 'true'" || echo "cannot read sweep steps"
}

# detect-changes.test.sh checks which paths set which GITHUB_OUTPUT entries.
# Trace each input through the changes job to that detector invocation.
# Only direct dependencies supply needs outputs. Check the first step of
# each sweep job against the complete shell program for a positive disjunction
# of those outputs, ignoring only the literal progress messages.
gate_filters() {
  # Match the literal Actions expressions and shell variables in ci.yml.
  # shellcheck disable=SC2016
  ruby -ryaml -e '
    jobs = YAML.safe_load(STDIN.read).fetch("jobs")
    changes = jobs.fetch("changes", {})
    filters = changes.fetch("steps", []).select { |s| s["id"] == "filter" }
    detector = {
      "id" => "filter",
      "run" => "bash tools/ci/detect-changes.sh",
      "env" => {
        "GITHUB_EVENT_NAME" => "${{ github.event_name }}",
        "GITHUB_PR_BASE_SHA" => "${{ github.event.pull_request.base.sha }}",
        "GITHUB_MERGE_GROUP_BASE_SHA" => "${{ github.event.merge_group.base_sha }}"
      }
    }
    valid_detector = (changes.keys & %w[if continue-on-error defaults needs strategy]).empty? &&
                     filters.length == 1 && filters.first.reject { |k, _| k == "name" } == detector
    exports = changes.fetch("outputs", {})
    jobs.each do |name, job|
      next unless name.match?(/\Atest-(cst|print|msbuild|nuget|sema-sweeps|lsp-sweeps)\z/)
      unless Array(job["needs"]).include?("changes")
        puts "missing changes dependency on #{name}"
        next
      end
      unless valid_detector
        puts "unexpected change detector"
        break
      end
      gate = job.fetch("steps").fetch(0)
      unless gate["id"] == "gate" && (gate.keys - %w[name id run]).empty?
        puts "unexpected gate on #{name}"
        next
      end
      body = gate.fetch("run").lines.reject { |line| line.match?(/^  echo "[^"$`\\]*"$/) }.join.chomp
      inputs = body.scan(/needs\.changes\.outputs\.([a-z0-9_-]+)/).flatten
      inputs.each do |key|
        unless exports[key] == %Q{${{ steps.filter.outputs.#{key} }}}
          puts "unexpected change export for #{key}"
          exit
        end
      end
      tests = inputs.map { |key| %Q{"${{ needs.changes.outputs.#{key} }}" == "true"} }
      expected = [
        "if [[ #{tests.join(" || \\\n      ")} ]]; then",
        %q{  echo "run=true" >> "$GITHUB_OUTPUT"},
        "else",
        %q{  echo "run=false" >> "$GITHUB_OUTPUT"},
        "fi"
      ]
      if !inputs.empty? && body == expected.join("\n")
        puts ([name] + inputs).join(" ")
      else
        puts "unexpected filter on #{name}"
      end
    end
  ' || echo "cannot read sweep filters"
}

# `ci.yml`'s lines outside YAML comments, numbered.
code_lines() { grep -n -v '^ *#' "$ci"; }

stray_mentions() {
  code_lines | grep 'corpus-sweeps\.sh' |
    grep -Ev '^[0-9]+: +run: bash tools/ci/corpus-sweeps\.sh( [a-z0-9-]+)+$|^[0-9]+: +run: bash tools/ci/corpus-sweeps\.test\.sh$'
}

expected=""
while read -r crate step; do
  expected+="$(job_of "$crate") $step"$'\n'
done < <(bash "$script" --list)
expected="${expected%$'\n'}"

# Exact and in order: a step CI runs twice, from the wrong job (so under
# another crate's change filter), or never, is drift between the local list
# and the gate.
assert_eq "ci.yml runs every step once, from its crate's job, in list order" \
  "$expected" "$(ci_steps < "$ci")"

assert_eq "each job selects its change filters" \
  'test-cst cst fcs workspace
test-print cst fcs workspace
test-msbuild msbuild fcs workspace
test-nuget nuget workspace
test-sema-sweeps sema cst assembly fcs workspace
test-lsp-sweeps cst msbuild assembly lsp sema fcs sidecar workspace' \
  "$(gate_filters < "$ci")"

assert_eq "a missing change export is rejected" \
  'unexpected change export for cst' \
  "$(sed '/steps\.filter\.outputs\.cst/d' "$ci" | gate_filters)"

assert_eq "a change export cannot substitute a different detector output" \
  'unexpected change export for cst' \
  "$(sed 's/steps\.filter\.outputs\.cst/steps.filter.outputs.stats/' "$ci" | gate_filters)"

# The classify subcommand only prints its results to stdout.
assert_eq "the filter step must write the detector results to GITHUB_OUTPUT" \
  'unexpected change detector' \
  "$(sed 's|run: bash tools/ci/detect-changes\.sh|& classify|' "$ci" | gate_filters)"

assert_eq "a disabled sweep is rejected even with its condition after run" \
  'unexpected guard on test-cst' \
  "$(ci_steps <<'YAML'
jobs:
  test-cst:
    steps:
      - name: Recovery
        run: bash tools/ci/corpus-sweeps.sh recovery
        if: false
YAML
)"

assert_eq "the whole sweep condition must match" \
  'unexpected guard on test-cst' \
  "$(ci_steps <<'YAML'
jobs:
  test-cst:
    steps:
      - name: Recovery
        if: steps.gate.outputs.run == 'true'
          && github.event_name == 'schedule'
        run: bash tools/ci/corpus-sweeps.sh recovery
YAML
)"

assert_eq "a differently indented repeat is counted" \
  $'test-cst recovery\ntest-cst recovery' \
  "$(ci_steps <<'YAML'
jobs:
  test-cst:
    steps:
      - name: Recovery
        if: steps.gate.outputs.run == 'true'
        run: bash tools/ci/corpus-sweeps.sh recovery
      -   name: Repeat
          if: steps.gate.outputs.run == 'true'
          run: bash tools/ci/corpus-sweeps.sh recovery
YAML
)"

assert_eq "a filter cannot read an undeclared dependency" \
  'missing changes dependency on test-nuget' \
  "$(gate_filters <<'YAML'
jobs:
  test-nuget:
    steps:
      - name: Check gate
        id: gate
        run: |
          if [[ "${{ needs.changes.outputs.nuget }}" == "true" ]]; then
            echo "run=true" >> "$GITHUB_OUTPUT"
          else
            echo "run=false" >> "$GITHUB_OUTPUT"
          fi
YAML
)"

assert_eq "ci.yml uses corpus-sweeps.sh only as a whole one-line run" "" \
  "$(stray_mentions)"

# Libtest runs ignored tests under either flag.
assert_eq "ci.yml runs no ignored test except through corpus-sweeps.sh" "" \
  "$(code_lines | grep -E -- '--ignored|--include-ignored')"

for crate in cst print msbuild nuget sema lsp; do
  listed="$(bash "$script" --list "$crate")"
  assert_eq "crate $crate has steps" yes "$([[ -n "$listed" ]] && echo yes)"
done

assert_eq "--list refuses an unknown crate" 2 \
  "$(bash "$script" --list no-such-crate >/dev/null 2>&1; echo $?)"

fake="$(mktemp -d)"
printf '#!/usr/bin/env bash\necho ran\n' >"$fake/nix"
chmod +x "$fake/nix"
assert_eq "an unknown step is refused before any step runs" "2 " \
  "$(out="$(PATH="$fake:$PATH" bash "$script" parser-corpus no-such-step 2>/dev/null)"
    echo "$? $out")"
# A step name is matched literally, not as a pattern.
assert_eq "a step name with a regex metacharacter is refused before any step runs" "2 " \
  "$(out="$(PATH="$fake:$PATH" bash "$script" parser-corpus parser.corpus 2>/dev/null)"
    echo "$? $out")"

# Every listed step has a command, and it is an ignored cargo test of the
# package that holds its crate's sweeps: one of another package would match no
# test there and pass. The printer's are in `borzoi-cst`'s test binary.
package_of() {
  case "$1" in
    cst | print) echo borzoi-cst ;;
    msbuild) echo borzoi-msbuild ;;
    nuget) echo borzoi-nuget ;;
    sema) echo borzoi-sema ;;
    lsp) echo borzoi ;;
  esac
}
cat >"$fake/nix" <<'EOF'
#!/usr/bin/env bash
[ "$1 $2" = "develop --command" ] || { echo "fake nix: unexpected $*" >&2; exit 99; }
shift 2
echo "$*"
EOF
chmod +x "$fake/nix"
while read -r crate step; do
  out="$(PATH="$fake:$PATH" bash "$script" "$step" 2>&1)"
  status=$?
  assert_eq "step $step runs an ignored cargo test" "0 yes" \
    "$status $([[ "$out" == "cargo test "*"-- --ignored --nocapture"* ]] && echo yes)"
  packages="$(grep -oE -- '(^| )(-p|--package)( |=)[^ ]+' <<<"$out" | sed 's/^ //' | paste -sd' ' -)"
  assert_eq "step $step tests the package of $crate's sweeps, and only it" \
    "-p $(package_of "$crate")" "$packages"
done < <(bash "$script" --list)

# A crate argument selects exactly that crate's steps; more than one step keeps
# going past a failure and names it.
cat >"$fake/nix" <<'EOF'
#!/usr/bin/env bash
shift 2
echo "$*"
[[ "$*" != *parser_corpus_diff::* ]]
EOF
out="$(PATH="$fake:$PATH" bash "$script" cst 2>&1)"
status=$?
assert_eq "a failing step fails a multi-step run" 1 "$status"
assert_eq "every cst step ran despite the failure" \
  "$(bash "$script" --list cst | wc -l | tr -d ' ')" \
  "$(grep -c '^cargo test ' <<<"$out")"
assert_eq "the failed step is named" 1 \
  "$(grep -c 'failed steps: parser-corpus-diff$' <<<"$out")"
rm -rf "$fake"

if [[ $fails -gt 0 ]]; then
  printf '\n%d test(s) failed\n' "$fails"
  exit 1
fi
printf '\nall tests passed\n'
