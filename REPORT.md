# Landing order for #2124, from measurements

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**The order after the filter branches changes, because three of the changes only work together.** Nothing here is ready for
review yet; each branch's own report will say when it is.

## What I measured

Random sources, on top of the five filter branches: 100,000 composed programs and 200,000 edited files for each row.

| change | worse | better | why it can or can't land alone |
|---|---|---|---|
| `type-and-module-lines` | 418 | 1,499 | **It can.** No verdict changes. |
| `only-light-lets` | – | – | It can't: it rejects `begin [<A; B>] let rec x = 1⏎ and x = () end`, which `main` reads. |
| 2124a's correction, with no extra condition | – | – | It can't: the second review's first find. |
| `module-decls` | – | – | It can't: it rejects `type T with member _.M = 1 member _.N = 2`, which `main` reads. |
| `module-decls` + 2124a's correction | 1,546 | 16,269 | It can't: about 970 of the worse ones are broken files newly accepted. |
| those two + `only-light-lets` | 1,319 | 18,812 | It can: no valid file that `main` reads right gets worse, and 2124a needs no condition. |
| those three + `type-and-module-lines` | 1,197 | 21,018 | The same, and the best. |

The rows with a dash were found in smaller runs, of 60,000 composed programs.

The last two rows still have 61 and 32 broken files newly accepted, and one panic. I'm removing those before the branch
goes up. Each also rejects three files that `main` accepts with the wrong tree; all three have an `extern` in a class body, which you decided stays
rejected.

## The order I'm working to

1. `claude/composed-sources-2124` (tests only).
2. The filter branches: 2124g with 2124e on it, 2124d, 2124f, 2124h. All are pushed, and their two hours of search are done.
   Their last checks are running, so please don't review them yet.
3. `claude/blockless-type-body-2124j`, new and small, on 2124g. It reads this, which is valid and which `main` rejects, and
   it stops some wrong accepts of `main`:

   ```fsharp
   [<A>] type T = int
   and U = int
   and V = int
   ```
4. The exception (docs).
5. `type-and-module-lines`.
6. One branch with `module-decls`, `only-light-lets` and 2124a's correction. It gets the grid of indented first
   declarations, and #558's first example.
7. 2124b, 2124c and `inline-il`.

## What I need from you

- **The exception's wording.** It was to name four changes. In this order they are `type-and-module-lines`, the joint
  branch and `inline-il`. I'll write it that way unless you say otherwise.
- **An issue for a panic on `main`.** With debug assertions on, this panics with "Virtual::Let must be backed by a raw
  Token::Let" (`expr_atom.rs`):

  ```text
  type T with
   [<
  `
  let
  ```
