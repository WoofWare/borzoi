# #2197, second restart: no answer for a renamed property, and nothing else silenced

Branch `claude/renamed-properties-by-type-2197`, one commit on `d6fdcd59b`: `43bbbe3532fc4865e7b7ed84e56897f0bec79549`.

It follows your five points. It is 271 lines of product code and 53 of comments.

## What it claims

- If a type has a property or event that `[<CompiledName>]` renames, neither of its two names gets an
  answer on that type, or on a type that may inherit from it. Nor does the path in front of the name.
- **Everything else is as on `main`.** No other name of the type changes, and no member is taken
  out of the reader's list. Where no library renames a property, the change does nothing.

**Out of it,** and in the commit message: renamed literals of modules, and a property that a signature file
hides or lists without the attribute (#2510).

**One thing is wider than you wrote:** in `New.Shapes.T.Prop`, the module `Shapes` has no answer either, and
not just `T`. `main` has one way to decline a path, which is the whole of it.

## The findings of round 2

1. **Every lookup by name on a type asks `refuses` first:** by path, data and methods on an instance, patterns, and
   completion. So the lookups below that no longer ask by themselves, and `has_skipped_member` is as on `main`
   again. A type with members of its own by both names, over a base that renames one to the other, now has
   no answer for them anywhere. No package here has the case.

   **Your property is a test,** `all_lookups_refuse_a_name_or_none_does`: for each type of the two libraries, FSharp.Core and
   the runtime's types, and each of twelve names, either all of these refuse, or each has exactly what it has
   without any renamed property. Patterns aren't in it, as that lookup isn't public. A unit test has those.
2. **An error that F# reports for the project and for no file** fails the grid. **It showed something at once:** three
   FS0193, all from the pairs of types that swap names, which I had put in for the fault in the 1981 index. F#'s own
   compiler builds such a library and then can't find its members. So F# is no judge there, and the pairs are
   out of the grid. The reader's tests have them now: which of the types the names are recorded on.
3. **The exemption** for a changed `static` holds only for a use after an `open type`, and only for an answer that is
   gone. Everything else is compared.

## The findings of round 1

1. **The preference for the plain type is gone,** also within one DLL. No package here has the case. In one DLL it was
   right, and F#'s order there is known, so `Result2.Ok` now has no answer if `Result2<'a>` renames `Ok`. It is a
   path that can mean either type, and borzoi gives none today if both simply have the name. The grid has both
   forms.
2. **A parent counts as read only if it is exactly the one that the reference means:** the assembly, the name, the number
   of type parameters, and forwarders followed. `main` has that lookup (`il_type_definition`), which the
   LSP's documentation uses. Anything short of one sure match refuses. Each type's parents are looked up once.
3. **`get_X`** is used, and older and base types have it. They can't have `X` too, which F# rejects.

**The look through for the same form,** "we found something like it, so we're sure":

| where something is found | what else could match | now |
|---|---|---|
| the plain type beside a generic one | the same name in a later DLL | no preference (1) |
| a parent by name | another assembly, or number of parameters | exact, or refused (2) |
| a parent by its F# name, on the way to an instance's member (`resolve_base`, as on `main`) | a type whose *compiled* name that is. The chain then goes through the wrong type and misses the rename | **a third fault of this form.** Each of those lookups asks the exact question first |
| an abbreviation of a parent's name | nothing: no reference in metadata is to one | they don't count, or `type T = T<int>` would refuse for all heirs |
| `System.Object`, if we don't have it | a library's own `System.Object`, which could rename | only if no library here has the reference's type. If one does, or it can't be told, refused |
| the declaring type, by either name of its path | two types | both refuse |
| a static member after `open type`, of an instance property's name | nothing: if there is none, F# opens none | as it was |
| an accessor without a property | only asked where the signature can't be read | as it was |

## How each of your points came out

1. **Nothing taken out.** For 210 real DLLs, everything that the reader gives is the same as `main`'s, down to
   each member's attributes and places. None of them renames a property.
2. **The table** is a list on each type, `Entity::renamed_properties`: the name, and whether the property
   is static, which `open type` needs (below).
3. **One place.** `refuses(type, name)` is the one question, and each lookup by name on a type asks it first.
   `open type` has a rule of its own, as it only brings the type's own statics.
4. **Finding the type.** In the real libraries the signature refers to a property's type by path each
   time (84,347 of 84,347 members), so this is the part that counts. Each step of the path is looked up by
   the F# name and the compiled one, and all types found refuse the names. **"None" needs no set for
   the library:** what round 5 saw was a compiled name with a dot (`X.Y`). That type's row is known, though
   `main` doesn't trust it for other things. If a type has no row at all, we don't have the type either.
5. **A parent that can't be followed.** I don't follow the chain by `main`'s rules, which stop at a generic or
   nested parent. The reference is looked up exactly (see finding 2). A parent that we can't be sure of refuses each name
   that any type renames.

## What the fresh reviewer found

It had the code, the issue and the claim. It compared about 100,000 places in generated libraries, and 890 by
hand. **No new wrong answer.** But the first version silenced too much, in cases that my grid demanded:

1. **`open type` of a type with a renamed *instance* property** hid the file's own values of both names. F# opens
   only the type's own statics. **Fixed:** only static ones count, and a static member that has the compiled
   name of an instance one, which was the wrong answer of round 5.
2. **A class lost its own members** of a name that an interface of its renames. F# classes don't inherit an
   interface's statics. **Fixed:** only an interface inherits from interfaces.
3. **`Result2.Ok` was lost if `Result2<'a>` renames `Ok`.** I had fixed this, and round 1 has shown that the fix was
   wrong across DLLs. It is lost again (see finding 1).
4. **Two slow cases,** with 300 `open type`s and 30,000 renamed names (20 s), and with very deep inheritance (14 s).
   **Fixed:** both now take as long as without the change.
5. The module in front (above).
6. A library with a `System.Object` of its own that renames a property. **Fixed** as well.

The grid now demands the right answers in 1 and 2. I also ran its 26 generated sets, on round 2's code too: **no
answer differs from `main`'s other than by being withdrawn.** My last report said so of round 1's code, and that
wasn't exact: 19 answers were new there, all F#'s, from the preference that is gone now. Of the right answers on those
sets, 1,477 are withdrawn and 1,473 were in round 1. In the samples that I looked at, each was a path to a type that
refuses the name or to another of its name, or the module in front of it.

## How I know

- **`a_renamed_property_gets_no_answer`**, the old grid: about 31,000 uses over a DLL and its reference assembly. For a
  refused name the only right outcome is none. Any other use has F#'s answer or none, and the
  kinds for which we never have one are pinned. 0 wrong. Without the change, about 7,200 uses fail it.
- **`nothing_reads_a_renamed_property`**, the swap. It resolves the grid's plain types, and sixteen more forms of
  expression over each, and compares everything that is said: what each name is, each type, and the lookups by
  name on every type. Then each renamed property gets another type and attributes, or becomes static,
  a method, or nothing, or there is one of each name. **Nothing changes,** with one exception that the
  test states: after `open type`, a renamed property that becomes static can withdraw an answer.
- The reader's own tests have the dotted name, in a reference assembly where only the signature shows it,
  and what the accessors say where the signature can't be read.
- A unit test has what a parent's reference can and can't mean, and the lookups on an instance.
- **I undid 19 parts one at a time** in round 1, eight more in round 2, and five in this one. Each fails a test.

**A mistake of mine on the way:** I told you that the grid had no wrong answer when it had just failed on
types I'd added. The fault was in the grid, and I had taken it for output of the undo steps.

## What it costs

- **Nothing in the packages I have,** since none renames a property.
- A plain type loses a name that a generic type of its name renames, in the same namespace or in a newer one
  (`Box.Prop` beside `Box<'a>`), where F# takes the plain one.
- A type that declares such a name itself, and inherits from one that renames it, gets no answer by path.

## Checks

On this commit, and only what this round touches, to save quota:

- `cargo fmt --check` and Clippy on the workspace, and strict rustdoc for `assembly` and `sema`: clean.
- The three tests of `renamed_properties_diff`, the five of `projector_row_identity`, `borzoi-sema`'s 383 library
  tests, and 304 others of it: those of libraries and of members on an instance, and four grids that share the
  grading helper, which now has the project's errors.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

All of `borzoi-assembly` and `borzoi-sema`, strict rustdoc for the workspace, and `borzoi`'s tests of documentation and
completion passed on round 2's code. The comparison of the reader over 210 DLLs is round 1's, and the reader
hasn't changed since.

**Left to CI:** all of `borzoi-sema` on this commit, `borzoi`, `borzoi-corpus-diff`, the sweeps, and the gate's other
steps.

## For the 1981 session

`AssemblyEnv::refuses(type, name)` is the question to ask: whether a name on a type is one of the two. Its
own index of names isn't touched.
