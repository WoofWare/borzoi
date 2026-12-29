#!/usr/bin/env bash
#
# Tests for corpus-sweeps.sh and its wiring in `ci.yml`. Each sweep must be
# listed exactly once in its crate's job, behind the expected change gate,
# and name a command the script knows.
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
    # Actions ignores keyword case. Check only the workflow, job and step
    # mappings, leaving identifiers, action inputs and environment names alone.
    jobs = workflow.fetch("jobs").values
    sections = [workflow, *jobs, *jobs.flat_map { |job| job.fetch("steps", []) }]
    mixed = sections.flat_map(&:keys).grep(String).find { |key| key != key.downcase }
    if mixed
      puts "noncanonical workflow keyword #{mixed}"
      exit
    end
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

# Check the declared wiring in valid ci.yml, assuming prior steps succeed.
# detect-changes.test.sh covers which paths set which GITHUB_OUTPUT entries.
# The changes job must check out the event revision and run that detector.
# A skipped prerequisite can suppress a job before its own gate is reached.
gate_filters() {
  ruby -ryaml - "$ci" <<'RUBY' || echo "cannot verify sweep filters"
# Job => [complete direct dependencies, positive change filters]
GATES = {
  "fcs-dump"         => [%w[changes],          %w[cst msbuild assembly lsp sema fcs sidecar workspace]],
  "test-cst"         => [%w[changes fcs-dump], %w[cst fcs workspace]],
  "test-print"       => [%w[changes fcs-dump], %w[cst fcs workspace]],
  "test-msbuild"     => [%w[changes],          %w[msbuild fcs workspace]],
  "test-nuget"       => [%w[changes],          %w[nuget workspace]],
  "test-sema-sweeps" => [%w[changes fcs-dump], %w[sema cst assembly fcs workspace]],
  "test-lsp-sweeps"  => [%w[changes fcs-dump], %w[cst msbuild assembly lsp sema fcs sidecar workspace]]
}
DETECTOR = {
  "id" => "filter",
  "run" => "bash tools/ci/detect-changes.sh",
  "env" => {
    "GITHUB_EVENT_NAME" => "${{ github.event_name }}",
    "GITHUB_PR_BASE_SHA" => "${{ github.event.pull_request.base.sha }}",
    "GITHUB_MERGE_GROUP_BASE_SHA" => "${{ github.event.merge_group.base_sha }}"
  }
}

def gate_program(inputs)
  tests = inputs.map { |key| %Q{"${{ needs.changes.outputs.#{key} }}" == "true"} }
  [
    "if [[ #{tests.join(" || \\\n      ")} ]]; then",
    '  echo "run=true" >> "$GITHUB_OUTPUT"',
    "else",
    '  echo "run=false" >> "$GITHUB_OUTPUT"',
    "fi"
  ].join("\n")
end

def wiring_error(jobs)
  settings = %w[if continue-on-error defaults strategy]
  changes = jobs.fetch("changes")
  return "unexpected settings on changes" if (changes.keys & (settings + ["needs"])).any?
  steps = changes.fetch("steps").map { |step| step.reject { |key, _| key == "name" } }
  checkout, detector = steps
  # The default ref is the event revision. No ref, repository or path overrides.
  unless steps.size == 2 && checkout.keys.sort == %w[uses with] &&
         checkout["uses"].match?(%r{\Aactions/checkout@[0-9a-f]{40}\z}) &&
         checkout["with"] == {"fetch-depth" => 0}
    return "unexpected detector checkout"
  end
  return "unexpected change detector" unless detector == DETECTOR
  exports = changes.fetch("outputs", {})
  GATES.each do |name, (needs, inputs)|
    job = jobs.fetch(name)
    return "unexpected settings on #{name}" if (job.keys & settings).any?
    return "unexpected dependencies on #{name}" unless Array(job["needs"]).sort == needs
    inputs.each do |key|
      return "unexpected change export for #{key}" unless exports[key] == "${{ steps.filter.outputs.#{key} }}"
    end
    gate = job.fetch("steps").fetch(0)
    return "unexpected gate on #{name}" unless gate["id"] == "gate" && (gate.keys - %w[name id run]).empty?
    # Ignore only literal progress messages in the gate program.
    body = gate.fetch("run").lines.reject { |line| line.match?(/^  echo "[^"$\\]*"$/) }.join.chomp
    return "unexpected filter on #{name}" unless body == gate_program(inputs)
  end
  nil
end

source = File.read(ARGV.fetch(0))
error = wiring_error(YAML.safe_load(source).fetch("jobs"))
abort error if error

# Change a fresh copy of the workflow for each control.
def reject(source, expected)
  jobs = YAML.safe_load(source).fetch("jobs")
  yield jobs
  actual = wiring_error(jobs)
  abort "expected #{expected}, got #{actual.inspect}" unless actual == expected
end

reject(source, "unexpected detector checkout") do |jobs|
  jobs["changes"]["steps"][0]["with"]["ref"] = "${{ github.event.pull_request.base.sha }}"
end
reject(source, "unexpected detector checkout") { |jobs| jobs["changes"]["steps"][0]["with"]["fetch-depth"] = 1 }
reject(source, "unexpected detector checkout") { |jobs| jobs["changes"]["steps"].reverse! }
reject(source, "unexpected detector checkout") do |jobs|
  jobs["changes"]["steps"].insert(1, {"run" => "git checkout main"})
end
# The classify subcommand prints to stdout and leaves GITHUB_OUTPUT empty.
reject(source, "unexpected change detector") { |jobs| jobs["changes"]["steps"][1]["run"] += " classify" }
reject(source, "unexpected change detector") { |jobs| jobs["changes"]["steps"][1]["if"] = false }
reject(source, "unexpected change detector") do |jobs|
  jobs["changes"]["steps"][1]["env"]["GITHUB_PR_BASE_SHA"] = "${{ github.sha }}"
end
reject(source, "unexpected change export for cst") { |jobs| jobs["changes"]["outputs"].delete("cst") }
reject(source, "unexpected change export for cst") do |jobs|
  jobs["changes"]["outputs"]["cst"] = "${{ steps.filter.outputs.stats }}"
end
reject(source, "unexpected settings on changes") { |jobs| jobs["changes"]["if"] = false }
GATES.each do |name, (needs, _)|
  reject(source, "unexpected settings on #{name}") { |jobs| jobs[name]["if"] = "needs.changes.outputs.fcs == 'true'" }
  reject(source, "unexpected settings on #{name}") { |jobs| jobs[name]["continue-on-error"] = true }
  reject(source, "unexpected settings on #{name}") { |jobs| jobs[name]["strategy"] = {"matrix" => {"x" => [1, 2]}} }
  needs.each do |prerequisite|
    reject(source, "unexpected dependencies on #{name}") { |jobs| jobs[name]["needs"] = needs - [prerequisite] }
  end
  reject(source, "unexpected dependencies on #{name}") { |jobs| jobs[name]["needs"] = needs + ["lint"] }
  reject(source, "unexpected filter on #{name}") do |jobs|
    jobs[name]["steps"][0]["run"].sub!(/needs\.changes\.outputs\.\w+/, "needs.changes.outputs.stats")
  end
end
puts "ok"
RUBY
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

assert_eq "sweep jobs have the expected prerequisites and change filters" ok "$(gate_filters)"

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

assert_eq "mixed-case workflow defaults are rejected" \
  'noncanonical workflow keyword Defaults' \
  "$(ci_steps <<< '{Defaults: {run: {shell: sh}}, jobs: {test-cst: {steps: []}}}')"
assert_eq "a mixed-case setting cannot make a sweep optional" \
  'noncanonical workflow keyword Continue-On-Error' \
  "$(ci_steps <<'YAML'
jobs:
  test-cst:
    steps:
      - run: bash tools/ci/corpus-sweeps.sh recovery
        if: steps.gate.outputs.run == 'true'
        Continue-On-Error: true
YAML
)"

assert_eq "a mixed-case condition cannot disable the sweep prerequisite" \
  'noncanonical workflow keyword If' \
  "$(ci_steps <<'YAML'
jobs:
  changes:
    If: false
    steps:
      - run: bash tools/ci/detect-changes.sh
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
