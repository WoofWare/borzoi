# Answers from a package folder that has moved

`crates/lsp`, one branch each. Read `docs/incremental-lsp-plan.md` first.

1. **#2289**, branch `claude/moved-package-imports-2289`, report `2289`: a cached project evaluation keeps a NuGet package's imports after the path leads somewhere else.
2. **#1951**, branch `claude/repointed-package-links-1951`, report `1951`: the same for a cached set of DLLs.
3. **#2132**, branch `claude/watch-events-through-links-2132`, report `2132`.

The owner's rules here: nothing stale may be served, not even for a short time; no special treatment for the Nix store; and don't give back the speed that caching won, so measure system calls (`stat`, `open`) and instructions per request before and after, with counts and not timings. If the honest fix costs one more `stat` per package on every request, say what that is for a project with 150 packages and look for a structure that avoids it. Changes to files whose bytes change while every timestamp stays the same are only covered through watch events.
