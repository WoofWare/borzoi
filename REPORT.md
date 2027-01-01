# How F# reads a path of names, copied: report

**Stands on `claude/name-table-projects` (`a0d8606b0`).** Branch `claude/name-table-paths`, one commit, `2ede3dee08b02be62263a0dab08e9afe81976b93`. Tests only: nothing in the product changes. First handed over on 31 December 2026, rebased on 1 January 2027.

**What the rebase changed:** only the imports, for the branch below.

**Checks on this base**, for this branch alone: `cargo fmt --check`, clippy on sema and the harness, and the 18 tests of the oracle, the model and the hostile inputs' table pass. The rest is left to CI: I didn't run sema's full suite again. Figures further down are from before the rebase.

**Known to be wrong here, and fixed further up the stack.** An active pattern that a class binds for itself (`claude/name-table-libraries`); and, in `claude/name-table-programs`, measures among an abbreviation's parameters, operators by their spelling, exceptions that open themselves, and two declarations of one name.

## In short

- Given the model of the tables, `look_up` says what a path means in an expression, a pattern or a type. It's a copy of F#'s functions for each, with the line of F#'s source beside it.
- Each name of the path has its own answer, as you asked: an end that isn't known leaves the names before it known.
- Over 400 random projects (F# accepts 377), about 8,800 names mean what F# recorded, 23,600 lead nowhere on both sides, none is unknown, and none is wrong.
- A tester who hadn't seen my reasoning found five gaps and a large hole in my comparison. All are fixed.

## How an answer is made

F# tries one reading after another and takes the first that leads somewhere. If the model can't know whether one does, it still tries the later ones. What all of them agree on is the answer. So for `M.X.Y`, where a mark hides `Y`, `M` and `X` are known if every reading has the same ones.

"Known" means "this is what it is, if the path leads anywhere". F# may still find that it doesn't.

## How I know

- **Random projects**, with lines that each read a path, mostly the end of something's real path. F#'s record of each name is compared: where it's declared, and what kind of thing it is.
- **The same with forms that the model doesn't follow**: what it still says is right, and there are names known before an end that isn't.
- **19 small programs** for what the random ones reach seldom or never.
- **Faults**: I put 37 into the code one at a time, the tester's among them, and 31 were caught. Three got programs that catch them. The other three changed nothing that can be seen, since all that is in a private module is private too, so I took those checks out.

### What F# doesn't record, and I allow for

Each of these is a rule in the comparison, not a list of cases:

- F# records the modules that it tried on a path that leads nowhere.
- Nothing is recorded for what may not stand in a pattern, or for a type on the way in a type annotation.
- The record of an item goes on over names after it that weren't looked up.
- After a case, F# looks for the next name in the case's union.

## What the tester found

26 changes to the code and about 70 programs in 38 minutes, and 497 more random projects.

1. A member that `type X with …` adds was missing where `X` is reached by a path from outside its module.
2. An exception's fields and members were missing, so an older type's case could win.
3. A type inside a library's type, reached through an abbreviation (`type X = System.Environment`, `X.SpecialFolder`), was "nothing". It's a mark now.
4. The same for members of `obj` on an abbreviation of a function.
5. An exception's type on the way to a member was called the exception itself.

**The hole:** a model that dropped the last name of every path passed all of my tests, since "nothing" was accepted wherever F# had recorded something else. "Nothing" now needs an error from F# and no record but of modules. Kinds are compared too.

## What it doesn't follow

- Type arguments inside a path (`X<int>.Y`), and after a path in an expression.
- Members: a type that has any is marked, and so is each type while an extension is in scope.
- Record labels in `{ X = 1 }` by a path.
- Names like ``` ``X`1`` ``` on a path. The tester thinks that the model may wrongly say "nothing" there, by reading F#'s source. I didn't try it.

## Checks

On this commit alone: `cargo fmt --check`, clippy for sema and oracle-harness with `-D warnings`, strict docs for sema, and all `name_env` and `name_tables` tests pass, in two and a half minutes on this loaded machine.

I didn't run the rest of the sema suite again for this branch: it only adds tests.
