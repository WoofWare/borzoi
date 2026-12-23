# Fix what the review found in `msbuild-nuget-small-answers`

Stack `fix-msbuild-nuget-small-answers`. Branch: `claude/night/fix-msbuild-nuget-small-answers`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/msbuild-nuget-small-answers.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/msbuild-nuget-small-answers` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/msbuild-nuget-small-answers
    git switch -c claude/night/fix-msbuild-nuget-small-answers FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of msbuild-nuget-small-answers`, so the coordinator knows you have finished.

## 1. A home whose `..` follows a symlink is 'proved' case-sensitive from a folder NuGet never probes

R2: wrong on contrived input. In `672b859ef`, at `crates/nuget/src/settings.rs:937`.

**What goes wrong.** Linux. DOTNET_CLI_HOME=/s/X/../home, where /s/X is a symlink to /t/deep. The user config exists at /t/home/.nuget/NuGet/NuGet.Config, and /s/home does not exist. The project folder holds distinct nuget.config and NuGet.Config.

Our code: the user-config check asks the kernel for the unnormalised path, reaches /t/home/.nuget/NuGet/NuGet.Config and passes. proves_case_sensitive then normalises the home by its text, asks for /s/home/.nuget, gets not-found and treats that as proof of 'sensitive'. The walk commits to nuget.config.

NuGet: it takes Path.GetFullPath, finds no /s/home/.nuget, and climbs to the nearest existing ancestor, /s. If /s, the temp folder and the working folder are on case-insensitive volumes, /s and /S both exist. NuGet then believes 'insensitive' and loads NuGet.Config, a different file.

On an ordinary volume the same home is also wrong, because the user config we read (/t/home/...) is not the one NuGet opens (/s/home/.nuget/NuGet/NuGet.Config). That half predates this commit. The commit relies on it, states it as a proof, and adds a test that admits homes containing `..`. The right answer is to decline.

**Evidence.** settings.rs:834 `let user_folder = home.join(".nuget").join("NuGet");` is not normalised and goes to fs.metadata, which the kernel resolves through the symlink.

settings.rs:938 `let nuget = normalise(&home.join(".nuget"));` is lexical.

The doc at settings.rs:925 says 'the model declines without a user config inside `<home>/.nuget`, so wherever the belief matters that folder exists and is the one probed'. The commit message says the same. This fails when the two resolutions differ.

nuget_home_with (settings.rs:682-693) admits any absolute path, `..` included.

NuGet.Client PathUtility.cs, GetFirstParentDirectoryThatExists: `Path.GetFullPath(path)`, then climbs with GetDirectoryName until Directory.Exists. SettingsFile.cs: `ConfigFilePath = Path.GetFullPath(Path.Combine(DirectoryPath, FileName))`. This is from reading the source; nothing was run.

**Suggested fix.** Decline a home that is not lexically normal (`normalise(home) != home`), as `Root` already does for the project folder. The `normalise` call in the probe, its doc paragraph and the test the_probe_resolves_a_parent_segment_of_the_home_by_its_text can then be deleted.

**Second reader.** I found no guard that stops this. nuget_home_with (settings.rs:682-693) accepts any absolute DOTNET_CLI_HOME, and the module's domain says only 'an absolute path'. Only `root` is checked with `normalise(root) != root`.

Our side: config_files passes the raw `home.join(".nuget").join("NuGet")` to fs.metadata, so the kernel follows /s/X and finds /t/home/.nuget/NuGet/NuGet.Config. proves_case_sensitive then probes the lexical /s/home/.nuget, gets NotFound, and returns true. walk_spelling therefore commits to nuget.config.

NuGet's side: I read PathUtility.cs in the local NuGet.Client checkout. GetFirstParentDirectoryThatExists starts from Path.GetFullPath(path) and climbs to the first existing directory, here /s. It then tests Directory.Exists on the lower-case and upper-case spellings of that ancestor, not of <home>/.nuget. So a missing /s/home/.nuget proves nothing. If /s and /S both exist, and the temporary and working folders also pass, NuGet believes 'insensitive' and OrderedSettingsFileNames is NuGet.Config alone.

This contradicts the commit's claim that a not-found spelling 'alone makes NuGet's probe answer sensitive', and its statement that 'that folder exists wherever we commit'. The user config we read is also not the one NuGet opens, because SettingsFile takes GetFullPath too; that half predates the commit.

The on-demand restore would catch the mismatch by comparing configFilePaths (loads_the_modelled_config_files). sdk_discovery.rs:650 uses the folder with no such check. The input is contrived, so R2 is right. I read the code and ran nothing.

## 2. For a non-UTF-8 path that also holds a backslash, the warning names a file MSBuild would not load

R2: wrong on contrived input. In `4d6a8e935`, at `crates/msbuild/src/project_file.rs:199`.

**What goes wrong.** On Unix, open the buffer /w/a\<0xFF>.fsproj (one file name holding a backslash and an invalid byte). full_path returns NotUtf8. The LSP warns that MSBuild 'decodes it with U+FFFD in place of each invalid sequence, so it would load the file of that spelling, or none'. That spelling is /w/a\<U+FFFD>.fsproj.

MSBuild also reads the backslash as a separator, so it loads /w/a/<U+FFFD>.fsproj. If both files exist, the message points at the wrong one.

The Backslash variant's text ('MSBuild reads as a separator on this host, so it would load another file, or none') is true of this path.

The same branch breaks two stated claims for /w/a\<0xFF>/ (trailing separator). It returns NotUtf8 and a WARNING. The commit message says a trailing separator keeps NamesNoFile and its ERROR 'encoding or not', and the variant's doc says NotUtf8 'is not one that names no file whatever its encoding'. No test covers that path.

**Evidence.** project_file.rs:199-203: `if cfg!(unix) && spelt.contains(&b'\\') { return Err(match path.to_str() { Some(_) => Backslash, None => not_utf8() }) }`. This runs before the trailing-separator check at line 213.

The Display text at lines 95-100 mentions only the U+FFFD respelling. The Backslash doc in the same file says MSBuild loads a project 'from its path with every backslash read as a separator'.

The unit test at line 258 pins `/w/a\\\xff.fsproj` as NotUtf8.

The ticket left the order open: 'Decide the order against `Backslash` for a path with both, and pin it.'

**Suggested fix.** Return Backslash for any path holding a backslash, whatever its encoding, and drop the inner match. Move the `/w/a\\\xff.fsproj` row to expect Backslash, and change the variant doc from 'Checked before Backslash' to 'after'.

**Second reader.** The code does what the report says. In full_path the Unix backslash branch runs before the trailing-separator check and returns NotUtf8 whenever to_str() is None. For /w/a\<FF>.fsproj the message says MSBuild 'would load the file of that spelling, or none', where the spelling only replaces the invalid byte with U+FFFD. The same file's Backslash doc says MSBuild reads every backslash as a separator, so the file loaded would be /w/a/<U+FFFD>.fsproj. The text and the NotUtf8 doc are therefore false for this path, and the Backslash text would be true.

The ticket doesn't settle it: it left the order against Backslash open ('Decide the order ... and pin it'). The unit test pins the variant, not the truth of the message.

The second half also holds. /w/a\<FF>/ returns NotUtf8, which the LSP shows as a WARNING. The commit says a trailing separator keeps NamesNoFile and its ERROR 'encoding or not', and the variant doc says NotUtf8 is never a path that names no file whatever its encoding. Before the commit this path was NamesNoFile. The commit's own order sentence implies the new result, so the message contradicts itself, and no test covers the path.

The impact is small: only the diagnostic's text and severity are wrong, on a contrived path, and the project is still never evaluated. R2 is right.

## 3. The dgspec plan still says parse_dgspec declines multi-version downloads

R4: tidiness. In `23b677429`, at `docs/nuget-dgspec-boundary-plan.md:1487`.

**What goes wrong.** A reader checks what write_restore_graph and parse_dgspec do not cover. The plan says a download listing two exact versions declines. After this commit parse_dgspec reads `[8.0.31, 8.0.31];[9.0.0, 9.0.0]` as two downloads, and write_restore_graph, which reads its own output through parse_dgspec, commits for such lists.

**Evidence.** docs/nuget-dgspec-boundary-plan.md:1486-1489, under 'What it does not cover': '**Multi-version downloads.** The writer joins two exact versions of one download with `;`, and `parse_dgspec` declines that spelling, so such lists decline.'

The commit touches only dgspec.rs, dgspec/resolve.rs, dgspec_diff.rs and dgspec_resolve_diff.rs. No commit on the branch touches docs/. The new download_ranges in crates/nuget/src/dgspec.rs splits on `;`.

**Suggested fix.** Delete that bullet.

**Second reader.** docs/nuget-dgspec-boundary-plan.md:1486-1489 at the branch head still lists multi-version downloads under 'What it does not cover', saying `parse_dgspec` declines the `;` spelling 'so such lists decline'. Commit 23b677429 makes that false: download_ranges splits on `;` and returns one range per non-empty piece. write_restore_graph reads its own output back through parse_dgspec, so it no longer declines for that reason.

No commit on the branch touches docs/. The file is a live plan, not under docs/completed, and crates/nuget/AGENTS.md tells readers to read it first. It is a stale statement in documentation with no wrong answer behind it, so R4 is right.

## 4. The stated reason for declining whitespace in TargetFrameworks is not what MSBuild does

R4: tidiness. In `d4e28c445`, at `crates/msbuild/src/fsc.rs:2031`.

**What goes wrong.** Input: a project with `<TargetFrameworks>net10.0;%20net8.0</TargetFrameworks>`. The doc comment on `inner_builds` says the SDK trims each entry 'as its include spells it, where an escaped space or line break is not yet one', so the inner build would get something other than `net8.0`. By MSBuild's source, `Trim()` runs on the unescaped text, so the item is `net8.0`. The MSBuild task's property parser then trims the unescaped value again. The dispatched global is `TargetFramework=net8.0`, the value the walk's own split gives. The code only declines here, so no answer is wrong. The false statement about MSBuild is in the public doc comment, in the doc of `whitespace_in_the_frameworks_lists_no_inner_builds`, and in the commit message ('narrowed from the ticket's claim'). It is also the only reason given for declining the ordinary `net10.0; net8.0`. The test checks only that we decline; nothing grades the statement against a build. I read this from source and did not run it.

**Evidence.** crates/msbuild/src/fsc.rs:2031-2033: 'holding no whitespace (the SDK trims each entry as its include spells it, where an escaped space or line break is not yet one, and the walk holds the value unescaped)'. The same reason is at crates/msbuild/tests/all/fsproj_assembly_name_perturbation_diff.rs:2873-2874.

MSBuild source is the local dotnet checkout at v10.0.203 (MSBuild 18.3.3). The graded SDK is 10.0.401; its installed Microsoft.Common.CrossTargeting.targets has the same `@(_TargetFramework->Trim()->Distinct())` line.
- src/Build/Evaluation/Expander.cs: `Trim` is not an intrinsic item function, so it goes to `ExecuteStringFunction`, which calls `function.Execute(item.Key, ...)`.
- Expander.cs:3977-3982, in `Execute`: 'we want to operate on the unescaped string in the function', then `objectInstance = EscapingUtilities.UnescapeAll(objectInstanceString);`. The result is re-escaped at line 4129.
- src/Shared/PropertyParser.cs, `GetTableWithEscaping`, which parses `AdditionalProperties`: `EscapingUtilities.Escape(propertyNameValueString.AsSpan(indexOfEqualsSign + 1).Trim().ToString())`, applied to the unescaped `GetMetadata` value.

The repo's docs/completed/msbuild-escaped-value-plan.md (E3) records the same rule for property functions: a .NET method 'unescapes receiver + args once and re-escapes its string result'.

**Suggested fix.** Delete the parenthetical in the `inner_builds` doc and the clause after the colon in the test's doc. Say only that a value holding whitespace is not graded, so it declines. Drop the same sentence from the commit message. No code change is needed.

**Second reader.** I could not refute this; the stated reason is false, though the behaviour is only a decline. The doc at crates/msbuild/src/fsc.rs:2030-2033, the test doc on whitespace_in_the_frameworks_lists_no_inner_builds and the commit message all say the SDK trims each entry as its include spells it, where an escaped space is not yet whitespace.

Trace of `net10.0;%20net8.0`:
1. The SDK runs `@(_TargetFramework->Trim()->Distinct())`. I checked this line in an installed 10.0.401 copy of Microsoft.Common.CrossTargeting.targets.
2. In the MSBuild source at v10.0.203, IntrinsicItemFunctions.ExecuteStringFunction builds a Function and calls function.Execute(item.Key, ...).
3. Function.Execute (Expander.cs:3977-3982) runs UnescapeAll on the string receiver before invoking the method, and escapes the result only afterwards (line 4129). So Trim sees ` net8.0` and returns `net8.0`.
4. The MSBuild task also reads AdditionalProperties through GetMetadata and trims the value in PropertyParser.GetTableWithEscaping before setting the global. Even without step 3 the global would be `TargetFramework=net8.0`.

No guard or ruling makes the sentence true. The test asserts only that we decline, so nothing grades the statement. The commit's further remark that literal whitespace declines because the walk cannot tell it from escaped whitespace rests on the same false distinction.

Impact is limited to the documentation and commit message: no wrong answer is produced, and the decline itself is allowed. I found no written definition of the R labels in the files I searched, so I kept R4 as given. This is from reading source, not a run. An fsc_args build of `net10.0;%20net8.0` on SDK 10.0.401, showing invocations under the globals net10.0 and net8.0, would confirm it.

