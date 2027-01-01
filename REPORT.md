# #2197, second restart: no answer for a renamed property, and nothing else silenced

Branch `claude/renamed-properties-by-type-2197`, one commit on `71dcd6d9b`: `65149fc267b3dc0921807ad46a11d2f58877a21f`.

It follows your five points. It is 258 lines of product code and 55 of comments.

## What it claims

- If a type has a property or event that `[<CompiledName>]` renames, neither of its two names gets an
  answer on that type, or on a type that may inherit from it. Nor does the path in front of the name.
- **Everything else is as on `main`.** No other name of the type changes, and no member is taken
  out of the reader's list. Where no library renames a property, the change does nothing.

**Out of it,** and in the commit message: renamed literals of modules, and a property that a signature file
hides or lists without the attribute (#2510).

**One thing is wider than you wrote:** in `New.Shapes.T.Prop`, the module `Shapes` has no answer either, and
not just `T`. `main` has one way to decline a path, which is the whole of it.

## How each of your points came out

1. **Nothing taken out.** For 210 real DLLs, everything that the reader gives is the same as `main`'s, down to
   each member's attributes and places. None of them renames a property.
2. **The table** is a list on each type, `Entity::renamed_properties`: the name, and whether the property
   is static, which `open type` needs (below).
3. **One place.** There nearly is one already. `has_skipped_member` is asked by name at every level of
   a type's chain, by nearly every lookup. It now counts a renamed name as well. Beside it are a check in
   `static_lookup` (so that the path in front declines), one in completion, and `open type`.
4. **Finding the type.** In the real libraries the signature refers to a property's type by path each
   time (84,347 of 84,347 members), so this is the part that counts. Each step of the path is looked up by
   the F# name and the compiled one, and all types found refuse the names. **"None" needs no set for
   the library:** what round 5 saw was a compiled name with a dot (`X.Y`). That type's row is known, though
   `main` doesn't trust it for other things. If a type has no row at all, we don't have the type either.
5. **A parent that can't be followed.** I don't follow the chain by `main`'s rules, which stop at a generic or
   nested parent. A parent's reference has its name, so I go to every type of that name, whichever
   library it is in. Only a parent that we don't have at all refuses each name that any type renames.

## What the fresh reviewer found

It had the code, the issue and the claim. It compared about 100,000 places in generated libraries, and 890 by
hand. **No new wrong answer.** But the first version silenced too much, in cases that my grid demanded:

1. **`open type` of a type with a renamed *instance* property** hid the file's own values of both names. F# opens
   only the type's own statics. **Fixed:** only static ones count, and a static member that has the compiled
   name of an instance one, which was the wrong answer of round 5.
2. **A class lost its own members** of a name that an interface of its renames. F# classes don't inherit an
   interface's statics. **Fixed:** only an interface inherits from interfaces.
3. **`Result2.Ok` was lost if `Result2<'a>` renames `Ok`.** F# takes the type without type parameters first, if
   it has the name. **Fixed,** in the same namespace. If the plain type is in an older one, it is
   still lost (see below).
4. **Two slow cases,** with 300 `open type`s and 30,000 renamed names (20 s), and with very deep inheritance (14 s).
   **Fixed:** both now take as long as without the change.
5. The module in front (above).
6. A library with a `System.Object` of its own that renames a property. **Fixed** as well.

The grid now demands the right answers in 1, 2 and 3. I also ran its 26 generated sets on the
fixed code. No answer differs from `main`'s other than by being withdrawn. On the 14 sets that it reported,
the right answers lost go from 977 to 699 of 50,641 places. I looked at a sample of 14 of those: 13 are a path
to a type that refuses the name, and one the module in front of it. Apart from modules in front, six are
neither: a module of the same name has the member, and F# takes that one.

## How I know

- **`a_renamed_property_gets_no_answer`**, the old grid: 30,694 uses over a DLL and its reference assembly. For a
  refused name the only right outcome is none. Any other use has F#'s answer or none, and the
  kinds for which we never have one are pinned. 0 wrong. Without the change, 7,209 uses fail it. New in it are
  two types that swap names, which the 1981 index had trouble with.
- **`nothing_reads_a_renamed_property`**, the swap. It resolves the grid's plain types, and sixteen more forms of
  expression over each, and compares everything that is said: what each name is, each type, and the lookups by
  name on every type. Then each renamed property gets another type and attributes, or becomes static,
  a method, or nothing, or there is one of each name. **Nothing changes,** with one exception that the
  test states: after `open type`, a renamed property that becomes static can withdraw an answer.
- The reader's own tests have the dotted name, in a reference assembly where only the signature shows it,
  and what the accessors say where the signature can't be read.
- **I undid 19 parts one at a time,** and each fails a test. That includes each of the reviewer's points.

**A mistake of mine on the way:** I told you that the grid had no wrong answer when it had just failed on
types I'd added. The fault was in the grid, and I had taken it for output of the undo steps.

## What it costs

- **Nothing in the packages I have,** since none renames a property.
- A plain type in an *older* namespace loses a name that a newer generic type of its name renames
  (`Old.Box.Prop` beside `New.Box<'a>`), where F# takes the plain one.
- A type that declares such a name itself, and inherits from one that renames it, gets no answer by path.

## Checks

On this commit:

- `cargo fmt --check` and Clippy on the workspace, and strict rustdoc for `assembly` and `sema` without
  features: clean.
- `borzoi-assembly`: all pass (600 library, 506 others, 7 doctests).
- `borzoi-sema`: the 381 library tests, and 219 others: the new ones, the two `own_module` grids, and those of
  the index of names and the assembly reader. No manifest moves.
- The comparison with `main`'s reader over 210 DLLs, and the undo steps in the reader.

On the same change one commit of `main` earlier:

- All of `borzoi-sema` (381 and 1,961) and `borzoi-oracle-harness`, strict rustdoc for the workspace, and Clippy for
  `assembly` and `sema` without features.
- `borzoi`'s tests of documentation, semantics and completion, and `borzoi-corpus-diff`'s library tests.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

**Left to CI:** the rest of the tests of `borzoi` and `borzoi-corpus-diff`, the `sema` and `lsp` sweeps, and the
gate's other steps. **Nobody but me has read the fixes** for the reviewer's findings, though its own cases
and libraries ran on them.

## For the 1981 session

`AssemblyEnv::refuses(type, name)` is the question to ask: whether a name on a type is one of the two. Its
own index of names isn't touched.
