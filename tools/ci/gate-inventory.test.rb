# Given a scheduled ci.yml, successful prerequisites and supplied changes
# outputs, check what each consuming job declares. Trigger policy, how the
# detector produces those outputs and upstream jobs are outside this test.
require "yaml"

# Job => crate, direct dependencies, positive filters, timeout in minutes.
SWEEPS = {
  "test-cst"         => ["cst",     %w[changes fcs-dump], %w[cst fcs workspace], 90],
  "test-print"       => ["print",   %w[changes fcs-dump], %w[cst fcs workspace], 90],
  "test-msbuild"     => ["msbuild", %w[changes],          %w[msbuild fcs workspace], nil],
  "test-nuget"       => ["nuget",   %w[changes],          %w[nuget workspace], 45],
  "test-sema-sweeps" => ["sema",    %w[changes fcs-dump], %w[sema cst assembly fcs workspace], 90],
  "test-lsp-sweeps"  => ["lsp",     %w[changes fcs-dump], %w[cst msbuild assembly lsp sema fcs sidecar workspace], 90]
}

def gate_program(crate, inputs)
  tests = inputs.map { |key| %Q{"${{ needs.changes.outputs.#{key} }}" == "true"} }
  condition = tests.join(" || \\\n      ")
  if crate == "cst"
    # A full run takes precedence even when generator also changed.
    return <<~BASH
      if [[ #{condition} ]]; then
        echo "Gate passed — running cst tests."
        echo "full=true" >> "$GITHUB_OUTPUT"
        echo "run=true" >> "$GITHUB_OUTPUT"
      elif [[ "${{ needs.changes.outputs.generator }}" == "true" ]]; then
        echo "Generator change — running the ordinary cst tests and panic sweeps."
        echo "full=false" >> "$GITHUB_OUTPUT"
        echo "run=true" >> "$GITHUB_OUTPUT"
      else
        echo "No relevant changes — skipping cst tests."
        echo "run=false" >> "$GITHUB_OUTPUT"
      fi
    BASH
  end
  label = %w[sema lsp].include?(crate) ? "#{crate} corpus sweeps" : "#{crate} tests"
  <<~BASH
    if [[ #{condition} ]]; then
      echo "Gate passed — running #{label}."
      echo "run=true" >> "$GITHUB_OUTPUT"
    else
      echo "No relevant changes — skipping #{label}."
      echo "run=false" >> "$GITHUB_OUTPUT"
    fi
  BASH
end

MOUNTS = <<~'BASH'
  df -h / /mnt || true
  sudo mkdir -p /mnt/nix /nix
  sudo mount --bind /mnt/nix /nix
  sudo mkdir -p /mnt/cargo-target
  sudo chown "$(id -u):$(id -g)" /mnt/cargo-target
  mkdir -p "$GITHUB_WORKSPACE/target"
  sudo mount --bind /mnt/cargo-target "$GITHUB_WORKSPACE/target"
BASH
REPORT = 'bash tools/ci/slowest-tests.sh | tee -a "$GITHUB_STEP_SUMMARY"'
GUARD = "steps.gate.outputs.run == 'true'"
FULL_GUARD = "steps.gate.outputs.full == 'true'"
PANIC_SWEEPS = %w[panic-fresh-seed layout-perturbation]
DUMP = {"BORZOI_FCS_DUMP" => "${{ runner.temp }}/fcs-dump-bundle/fcs-dump"}
BOTH = DUMP.merge("BORZOI_FCS_DUMP_LEGACY" => "${{ runner.temp }}/fcs-dump-legacy-bundle/fcs-dump-legacy")
WITH_DUMP = %w[parser-corpus recovery decl-sequence-streams ident-class print-roundtrip
               resolve-corpus attr-resolution auto-open-member infer-corpus-diff infer-corpus-dump
               infer-incremental infer-extension-damage lsp-parser-corpus path-equal-buffers xml-doc-source]
# These ask the compiler of the older language versions too.
WITH_BOTH = %w[wire-collisions]

def setup(crate)
  cache = {"cmd-format" => "nix develop -c {0}"}
  if %w[sema lsp].include?(crate)
    cache.merge!("shared-key" => "test-#{crate}", "save-if" => false)
  else
    cache["save-if"] = "${{ github.ref == 'refs/heads/main' }}"
  end
  steps = [
    {"uses" => "actions/checkout"}, {"run" => MOUNTS},
    {"uses" => "DeterminateSystems/nix-installer-action"},
    {"uses" => "Swatinem/rust-cache", "with" => cache}
  ]
  if %w[cst print sema lsp].include?(crate)
    steps << {"uses" => "actions/download-artifact",
              "with" => {"name" => "fcs-dump-bundle", "path" => "${{ runner.temp }}"}}
    unpack = <<~'BASH'
      tar -C "$RUNNER_TEMP" -xpzf "$RUNNER_TEMP/fcs-dump.tgz"
      test -x "$RUNNER_TEMP/fcs-dump-bundle/fcs-dump"
    BASH
    unpack += "test -x \"$RUNNER_TEMP/fcs-dump-legacy-bundle/fcs-dump-legacy\"\n" if %w[cst print].include?(crate)
    steps << {"run" => unpack}
  end
  case crate
  when "cst"
    steps << {"run" => "nix develop --command cargo test -p borzoi-cst --verbose -- --skip print_roundtrip::\n", "env" => BOTH}
    steps << {"run" => "nix develop --command cargo test --profile gate -p borzoi-cst --test all --no-run\n"}
  when "print"
    steps << {"run" => "nix develop --command cargo test -p borzoi-print --verbose\n"}
    steps << {"run" => "nix develop --command cargo test -p borzoi-cst --test all --verbose -- print_roundtrip::\n", "env" => BOTH}
  when "msbuild", "nuget"
    steps << {"run" => "nix develop --command cargo test -p borzoi-#{crate} --verbose\n"}
  end
  steps
end

def sweep_jobs(list)
  rows = list.map { |line| line.split(" ", 2) }
  crates = rows.chunk(&:first).map(&:first)
  abort "unexpected crate order in --list" unless crates == SWEEPS.values.map(&:first)
  check_names(rows.map(&:last))
  SWEEPS.transform_values do |crate, needs, inputs, timeout|
    steps = setup(crate)
    steps.each { |s| s["if"] = GUARD }
    # CI batches the four parser sweeps and the two NuGet sweeps.
    names = rows.select { |owner, _| owner == crate }.map(&:last)
    if crate == "cst" && !(PANIC_SWEEPS - names).empty?
      abort "missing generator panic sweep in --list"
    end
    batch = {"cst" => 4, "nuget" => 2}.fetch(crate, 1)
    until names.empty?
      group = names.shift(batch)
      batch = 1
      guards = group.map do |name|
        crate == "cst" && !PANIC_SWEEPS.include?(name) ? FULL_GUARD : GUARD
      end
      abort "mixed sweep guards in #{group}" unless guards.uniq.size == 1
      step = {"if" => guards.first, "run" => "bash tools/ci/corpus-sweeps.sh #{group.join(' ')}"}
      step["env"] = DUMP if WITH_DUMP.include?(group.first)
      step["env"] = BOTH if WITH_BOTH.include?(group.first)
      steps << step
    end
    steps.unshift({"id" => "gate", "run" => gate_program(crate, inputs)})
    steps << {"if" => "${{ !cancelled() && #{GUARD} }}", "run" => REPORT}
    {"needs" => needs, "runs-on" => "ubuntu-latest", "timeout-minutes" => timeout, "steps" => steps}.compact
  end
end

def check_names(names)
  abort "duplicate steps in --list" unless names == names.uniq
  abort "unexpected step in --list" unless names.all? { |name| /\A[a-z0-9-]+\z/.match?(name) }
end

def project_job(list)
  check_names(list)
  steps = setup(nil)
  steps << {"run" => "bash tools/ci/project-corpus.sh"}
  list.each { |name| steps << {"run" => "bash tools/ci/project-corpus-gate.sh #{name}"} }
  steps << {"if" => "${{ !cancelled() }}", "run" => REPORT}
  {"corpus-diff" => {"runs-on" => "ubuntu-latest", "timeout-minutes" => 75, "steps" => steps}}
end

# These settings are inherited by every consumer. In particular, setting
# BORZOI_UPDATE_MANIFESTS would turn comparisons into writes.
WORKFLOW_ENV = {
  "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER" => "${{ github.workspace }}/tools/ci/timed-test-runner.sh"
}

# Compare whole mappings except display names and action revisions. This
# rejects extra keys (including mixed-case guard or shell overrides) and
# preserves the boundary between a single multiline run and several runs.
def mismatch(workflow, expected, script)
  return "unexpected workflow defaults" if workflow.keys.grep(/\Adefaults\z/i).any?
  unless workflow.keys.grep(/\Aenv\z/i) == ["env"] && workflow["env"] == WORKFLOW_ENV
    return "unexpected inherited environment"
  end
  jobs = workflow.fetch("jobs")
  return "unexpected job list or order" unless (jobs.keys & expected.keys) == expected.keys
  jobs.each do |name, job|
    next if expected.key?(name)
    job.each do |key, steps|
      next unless key.casecmp?("steps")
      steps.each do |step|
        return "#{script} outside its jobs in #{name}" if step.any? { |k, v| k.casecmp?("run") && v.to_s.include?(script) }
      end
    end
  end
  expected.each do |name, target|
    job = jobs.fetch(name).dup
    job.delete("name")
    steps = job.delete("steps")
    job["needs"] = [job["needs"]] if job["needs"].is_a?(String)
    return "#{name}: unexpected settings #{job.inspect}" unless job == target.reject { |k, _| k == "steps" }
    wanted = target.fetch("steps")
    return "#{name}: expected #{wanted.size} steps, got #{steps.size}" unless steps.size == wanted.size
    steps.each_with_index do |step, index|
      actual = step.reject { |k, _| k == "name" }
      if actual.key?("uses")
        action = actual["uses"].match(/\A([^@]+)@[0-9a-f]{40}\z/)
        return "#{name}: expected pinned action" unless action
        actual["uses"] = action[1]
      end
      next if actual == wanted[index]
      return "#{name} step #{index + 1}: expected #{wanted[index].inspect}, got #{actual.inspect}"
    end
  end
  nil
end

# Mutate fresh copies of each consumer, with a positive control on the same
# workflow. Each mutation must fail comparison, not merely fail YAML parsing.
def controls(source, expected, script)
  workflow = YAML.safe_load(source)
  workflow.fetch("env")["BORZOI_UPDATE_MANIFESTS"] = "1"
  abort "missed inherited manifest override" unless mismatch(workflow, expected, script)

  workflow = YAML.safe_load(source)
  workflow.fetch("jobs")["unrelated-control"] = YAML.safe_load("steps:\n  - run: true")
  error = mismatch(workflow, expected, script)
  abort error if error

  expected.each do |name, target|
    reject = lambda do |&change|
      workflow = YAML.safe_load(source)
      job = workflow.fetch("jobs").fetch(name)
      steps = job.fetch("steps")
      step = steps.find { |s| s["run"].to_s.include?(script) }
      change.call(job, steps, step)
      abort "#{name}: missed mutation at #{caller.first}" unless mismatch(workflow, expected, script)
    end
    %w[if If continue-on-error Continue-On-Error].each do |key|
      value = key.downcase != "if"
      reject.call { |job, _, _| job[key] = value }
      reject.call { |_, _, step| step[key] = value }
    end
    reject.call { |_, steps, step| steps << step }
    reject.call { |_, _, step| step["run"] += "\n" + step["run"] }
    reject.call { |_, _, step| step["shell"] = "sh" }
    # Fold a continuation into one decoded scalar, independent of the
    # workflow's comments, indentation and choice of step names.
    reject.call do |_, _, step|
      step["run"] = YAML.safe_load("run: #{step.fetch('run')}\n  || true").fetch("run")
    end
    next unless target.key?("needs")

    reject.call do |_, _, step|
      step["if"] = YAML.safe_load("if: #{step.fetch('if')}\n  && false").fetch("if")
    end

    target["needs"].each do |dependency|
      reject.call { |job, _, _| job["needs"] = target["needs"] - [dependency] }
    end
    reject.call { |_, steps, _| steps.first["run"].sub!(/outputs\.\w+/, "outputs.stats") }
    reject.call { |_, steps, _| steps.first["run"].sub!("run=true", "run=false") }
    next unless name == "test-cst"

    reject.call { |_, steps, _| steps.first["run"].sub!("outputs.generator", "outputs.stats") }
    reject.call { |_, steps, _| steps.first["run"].sub!("full=true", "full=false") }
    reject.call { |_, steps, _| steps.first["run"].sub!("full=false", "full=true") }
    reject.call { |_, steps, _| steps.first["run"].sub!(/run=true(?=.*\nelse)/, "run=false") }
    target["steps"].each_with_index do |step, index|
      next unless step.key?("if")
      from, to = step["if"].include?(GUARD) ? [GUARD, FULL_GUARD] : [FULL_GUARD, GUARD]
      reject.call { |_, steps, _| steps[index]["if"].sub!(from, to) }
    end
  end
end

script, file = ARGV
source = File.read(file)
list = STDIN.readlines.map(&:chomp)
abort "empty --list" if list.empty?
expected = case script
           when "corpus-sweeps.sh" then sweep_jobs(list)
           when "project-corpus-gate.sh" then project_job(list)
           else abort "unknown script #{script}"
           end
error = mismatch(YAML.safe_load(source), expected, script)
abort error if error
controls(source, expected, script)
