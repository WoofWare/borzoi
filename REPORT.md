# #2483: give no references list for a type whose name is left unresolved somewhere it can be used

**Commit:** `ffb474ad4` on `claude/explicit-constructor-references-2483`, one commit on `origin/main` (`066dfe007`).

**In short:** I took the issue's second option, giving no answer, because the fix the first needs is in the resolver and is large. The check is wider than the issue: the bug isn't limited to types with only an explicit `new`, and type lists miss uses in other ways too. On the pinned corpus, 319 places give no references list where they gave one; nothing else moves.

## What's wrong, more widely than the issue says

At `T 3`, the analyzer resolves nothing: hover and go-to-definition say "unbound name". That's true whether `T` has a primary constructor or only an explicit `new`. F# counts the call as a use of `T` (`EntityUse` covers `Item.CtorGroup`, and `ItemsAreEffectivelyEqual` compares by the type). So a type's list leaves out every constructor call, and is empty when those are its only uses.

`new T(4)` is resolved and listed.

## The fix I chose

Teaching the resolver F#'s expression lookup for constructors (values, then union cases, then constructors, with abbreviations and generics) is a change to `sema`, held to FCS, and large. So I took the issue's second option, giving no answer, and made it as narrow as I could while staying sound.

Before a type's list goes out, the handler looks at every identifier in the implementation files that can see the type (its own file and every later one, or the one file analysed alone) that is written as the type's name, or as its name without `Attribute`. If the analyzer recorded nothing there, or only a deferred answer, the request gives no list and says where:

> Find-references can't list every use of this type. Its name is written at `<file>:<line>`, where the analyzer couldn't tell what it means, and it may call the type's constructor there (F# counts `T 3` as a use of `T`).

It isn't counted when:
- it's in a comment, a string or inactive code (those aren't identifiers);
- it declares something else: a module or namespace (in its header or an abbreviation), a field, a union or enum case;
- it's beside a dot whose other side the analyzer resolved to a value: after a value (`t.Status`) it's a member or a field, and before a module's value it's that module.

## It refuses more than constructor calls, and that's right

Measured on WoofWare.Incremental, the unresolved places the check stops at include:
- **constructor calls**: `SetNextEval next` (the issue's case), `RemoveChildEval (parent, childIndex)`, `IncrementalImpl state`;
- **a union case qualified by its type in another file**: `Kind.At (…)`, `BeforeOrAfter.After`;
- **annotations the analyzer leaves unresolved**: `(i : InternalObserver<'a>)`, `abstract Eval<'a> : 'a Node -> …`;
- **an object expression's type**: `{ new InternalObserverEval<_> with …`;
- **a unit of measure**: `-1<stab>`.

F# counts each as a use of the type, and the old list left each out. So these lists were wrong before, and giving none is right.

**Where it refuses more than it must:** some module qualifiers whose module shares the type's name, where the analyzer recorded nothing for either side (`NodeId.invariant`, `RecomputeHeap.increaseHeight`). Those aren't uses of the type. Telling them apart needs the resolver too.

So the 319 places on the corpus are mostly lists that were missing uses, plus some refused only because the analyzer can't tell a module from a type there. I haven't separated the two by count.

If you'd rather refuse less, the narrower option is to look only at constructor-call positions. That leaves wrong lists for annotations and qualifiers in place, which is why I didn't take it.

## The issue's checklist

- **Classes and structs, one or several `new`s, a primary constructor, a generic type, a call from a later file, and a type with a signature file:** `handlers_references::a_type_whose_constructor_is_called_gives_no_list`, which checks the place named in each refusal.
- **A type the analyzer resolves everywhere** (an annotation, `new t(3)`, and a parameter of the same name) keeps its list: `a_type_resolved_everywhere_keeps_its_list`.
- **Rename:** borzoi has no rename handler, so there's nothing to check.

## Tests that moved, and why

- **`references_served_target_exhaustive`:**
  - its three fixtures' types (`Body` twice, `Shape`) are now refused. A later file writes them in annotations (`(b: Body)`, `(x: Shape)`) that the analyzer leaves unresolved, and their old lists left those out;
  - the test now admits that refusal for a type, and only that one, and still requires every fixture's type to be reached;
  - the test of answers recorded earlier pins the number of cursors that had a list and now get this refusal: 96, all on those types, in both modes.
- **`references_refusals`:** it learns the new reason's name. Its manifest doesn't move.

## Mutations, each restored

- Never counting an unresolved place fails `a_type_whose_constructor_is_called_gives_no_list`.
- Counting a declaration's own name too isn't caught: I haven't found a declaration of the type's name that the analyzer leaves unrecorded (a type's own name and a parameter's both have a resolution). Dropping that exception can only refuse more, so I kept it.

## The subagent's search

A fresh subagent got the code and the issue, but not my reasoning, on a frozen copy with its own build directory. It ran about 280 cases, graded against both the repo's `uses-project` oracle and a small FCS program that calls `GetUsesOfSymbol`, F#'s own find-references.

**No constructor-related gap.** These all either refused or gave FCS's exact list:
- constructor forms: `T 3`, `T(3).N`, `List.map T`, `3 |> T`, inside computation expressions, quotations and interpolated strings, generics, structs, delegates, `inherit T(3)`, object expressions, backticked and contextual-keyword names;
- type positions: `typeof`, `:?`, constraints, annotations everywhere, attributes, units of measure;
- precedence and shadowing;
- the dot exception and `declares_another_name`;
- lexer edge cases and defines.

**One older miss it found, which this change doesn't fix.** Uses written in signature files aren't in a type's list: the signature's own declaration of `T`, and `val f : Q.T -> int` in another file's signature. The check only looks at implementation files, and no constructor call can stand in a signature. This is the references-through-signature bug of #2208, which 2208a is for, so I left it there.

**A false alarm worth knowing for any future oracle.** A call through an abbreviation (`type A = T`, then `A 3`) looks like a missed use to an oracle that groups by declaration site, but F#'s find-references doesn't count it.

## Checks

On `b1ffb2160` (the same change on `7ffdad020`), all pass:
- `cargo fmt --check`;
- workspace clippy;
- `cargo doc -D warnings -p borzoi`;
- the lint step;
- `cargo test -p borzoi-corpus-diff --features surface-reference -- --include-ignored …`: 106 + 74;
- `cargo test -p borzoi`: 1,263 + 825;
- `tools/ci/corpus-sweeps.sh lsp`: 11;
- the exact corpus gate with the regenerated manifest: 0 divergences.

`main` then gained #2484 (`cst`'s fsyacc test machinery only). After rebasing onto it as `ffb474ad4`, fmt, workspace clippy and every references group with ignored tests included (50) pass again.

This change used its own build directory throughout.

I didn't run codex.
