# #2473, Codex round 2: one place knows a module's names

Branch `claude/own-modules-that-open-themselves-2473`: one commit, `ee0a33f`, on
`origin/main` `26fa99d`.

## What changed for round 2

1. **Names with a bar (finding 1) and parameters (finding 2).** The names a
   module declares now come from the collectors `decls_contribution` uses. I
   took them out into free functions that both call:
   - `let_decl_names`: binders without parameters, and active patterns' cases
     from `ActivePatName::case_tokens()`;
   - `type_case_names`: union cases, operator-named cases, and the case of
     `type T = Nn`.

   `decls_contribution` and `type_names` now call them too. On top of those,
   the lent modules add the names of types, modules, module abbreviations,
   exceptions, `extern`s and `val`s (with a `val` active pattern's cases).
   The `|` split is gone.
2. **Quadratic error scan (finding 3).** Each file works out once which modules
   hold an error, walking from each error node outwards and stopping at a
   module already marked.
3. **Scaling probes (finding 4).** Both shapes now parse.
   - `lent_modules` repeats `module A{i}` inside one `[<AutoOpen>] module L =`.
   - `dotted_names_through_lent_modules` repeats an `[<AutoOpen>] module L{i}`
     holding `module A{i}`, followed by `let b{i} = A{i}.a` outside it.
   - A new test, `every_shape_parses_without_errors`, holds every shape (old
     and new) to that. It found that the existing `namespace_module_lets`
     didn't parse either: the harness put its `let` prelude before
     `namespace N`. The prelude now stays out of a shape that starts with
     `namespace`, as it did for `module`.
   - A second new test, `the_dotted_names_through_lent_modules_reach_the_check`,
     checks the dotted names decline with `ProjectAutoOpenShadow`.
4. **The property.** For every lent module the grid generates, the names we
   collect (`ResolvedProject::lent_module_names`, test-support) must equal the
   names FCS records definitions of directly in that module, with a union case
   read through its type, unless we say "any name". The lent `Array` now also
   declares ``` ``length|width`` ```, and `Array.length` must still be answered.
   - Undoing the parameter filter: the property fails, listing `f`, `x` and `a`
     that F# doesn't declare.

## How I know

- **`self_opening_module_grid`**: 86 cells, plus the names property, all
  agreeing with FCS.
- **`dotted_head_order_grid`, `tier_order_diff`, `tier_order_replay`,
  `resolve_fsharp_abbrev`**: unchanged from round 1.
- **The harness change:** the tests that build these cases
  (`fcs_record_stack_bound`, `parser_tree_height`, sema's and lsp's
  `walk_stack_bound`) pass.

## Cost on the corpora

None measured, as in round 1:

- `resolve-corpus` 22,894 matches (main's figure today);
- inference 25,404 / 20,275, with main's manifest;
- the pinned project corpus 26,729 answers, with no manifest movement.

## Checks

On the commit before the last rebase (on `2aa34f2`), passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc for sema without features;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,321 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

Failed, then fixed: strict rustdoc with all features. A public test-support
doc linked a private type. I reworded it, and reran rustdoc both ways.

After rebasing onto `26fa99d`, passed:

- fmt and workspace clippy;
- the moved groups (80 passed);
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: the full sema and lsp tests on the final commit, the other
sweeps, and the rest of the project gate.

## What it doesn't claim

As in round 1:

- scope and the order of opens are ignored;
- only the next name is checked;
- the easy certain case isn't done;
- patterns are untouched.

## Note

The shared build folder had grown to 36 GB and the disk was down to 3.6 GB
free, so I ran `cargo clean` on it.
