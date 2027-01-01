# 2502, part 2: plan (no code yet; starts once part 1 lands)

Choose, for each referenced library, the friend view
(`EcmaView::enumerate_type_defs_as_friend_with_skips`, part 1) when its
`InternalsVisibleTo` names this project, and the public view otherwise. One
run; the resolver and inference don't change.

## Steps

1. **Read the grants (reader, ~120 lines).** `EcmaView::internals_visible_to()
   -> Vec<Grant>`, from the manifest's `InternalsVisibleToAttribute`s with one
   string argument (`GetInternalsVisibleToAttributes`, CompilerImports.fs):
   `Grant::Named(simple name)` where the argument's text is one F# certainly
   reads (`AssemblyName(arg).Name`: the text before the first comma, of ASCII
   letters, digits, `_ . -`), `Grant::Unread(why)` otherwise. F#'s check
   (`AddNonLocalCcu`, CheckDeclarations.fs:325) compares only that name with
   the project's, ordinally; a `PublicKey=` plays no part. Reuses the grant
   reader of the restarted branch (`friends.rs::declarations`,
   `certain_simple_name`), which had its own tests.
2. **Choose the view per library (lsp, `enumerate_view_catching` /
   `build_env_through`).** With the project's name from
   `Workspace::assembly_name_for_project`:
   - a `Named` grant equal to it: the friend view;
   - no grant, or only `Named` grants of other names: the public view;
   - an `Unread` grant, or the name is `None` (only `analyzers.fsproj`
     NoTargets projects in the corpus): the library counts as unread for
     this project, the existing seal for an unreadable DLL. Count these first
     over the corpus and the friend projects; tell before building if it's an
     ordinary case.
   - the friend view refused because a row can't be placed (a dotted
     `[<CompiledName>]`, whose `Displaced` join makes the signature
     non-authoritative): **the library gets its public view, as today, and
     never counts as unread**. A `CompiledName` may never silence a whole
     library (the user's ruling); #2577 is where reading such a library gets
     better. For this, the reader's refusal says why: `FriendViewUnread`
     grows a cause (a row it can't place; another library's signature
     copied in by `--staticlink`), so the choice isn't made on its message.
   - the friend view refused because another library's signature is copied
     in (`--staticlink`): open question for you/the user, whether that is
     also the public view or counts as unread. My suggestion: the public
     view, for the same reason, as one odd build option mustn't silence a
     library either; it is no worse than today.
   - C# libraries and F# built without a signature give their public view
     from part 1; whether a grant there should seal the library (F# lets a
     friend see even private nested C# types) is the open question of the
     C# issue.
3. **Cache.** The project's assembly name is part of the environment's key
   (`CachedAssemblyEnv`), so a changed `AssemblyName`/`TargetName` builds a
   new one; a test changes it and sees the view change.
4. **A mark on a module declines by name (sema).** Today any
   `skipped_members` entry on a module makes `fold_container_into`
   (assembly_env.rs:4708) set `residue`, which distrusts the module's whole
   `open`. For a friend's-view mark (`friend_view::MARK`, or a new
   `SkippedMember` kind rather than a reason string), contribute a declined
   entry for each marked name (as `lookup.rs` ~7963 already does for an
   opened type's dropped members) instead of `residue`. Census: one such
   module in 442 DLLs (Fantomas.FCS); none in the friend projects' libraries.
5. **Not claimed, in the commit, the PR and `crates/lsp/AGENTS.md`:** a build
   that renames its output after the evaluation (`--out` in `OtherFlags`, a
   `TargetExt`, a target replacing `@(IntermediateAssembly)`, a response
   file).

## Tests

- lsp: a library granting `App` and a project named `App` (and one named
  otherwise) resolving the issue's `C1`, an internal module's value, and a
  public overload beside a marked internal one, each against FCS told the
  assembly name (#2533).
- The grant reader: the hostile-value library's spellings for grant
  arguments (a new row in `boundaries.tsv`: quotes, escapes, commas,
  `PublicKey=`, whitespace), each held to `AssemblyName` via a .NET oracle.
- Cache: changing `AssemblyName` rebuilds the environment.

## Measurement

On WoofWare.PawPrint.Test, WoofWare.Expect.Test and the gate's projects, each
against FCS told the name: wrong answers gone (2 known), right answers lost
(expect 0, as part 1's count found no mark landing on an answered use), and
internal names answered for the first time.
