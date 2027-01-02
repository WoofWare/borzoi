# #2197, second restart: no answer for a renamed property, and nothing else silenced

Branch `claude/renamed-properties-by-type-2197`, one commit on `2142bee41`: `d5033eb24a17ea0b25c29bf21bb5bec3d104bdee`. **It waits for the user after round 5.**

It follows your five points. It is 378 lines of product code and 74 of comments, with 74 of `main`'s lines replaced.

## What it claims

- If a type has a property or event that `[<CompiledName>]` renames, none of its names gets an
  answer on that type, or on a type that may inherit from it. Nor does the path in front of the name. (One case more: finding 1 of round 3.)
- Its names are the F# one, the compiled one, and both with `get_` and `set_`. An event also has both with
  `add_` and `remove_`.
- **Everything else is as on `main`.** No other name of the type changes, and no member is taken
  out of the reader's list. Where no library renames a property, the change does nothing.

**Out of it,** and in the commit message: renamed literals of modules, and a property that a signature file
hides or lists without the attribute (#2510).

**One thing is wider than you wrote:** in `New.Shapes.T.Prop`, the module `Shapes` has no answer either, and
not just `T`. `main` has one way to decline a path, which is the whole of it.

## The finding of round 5

**The signature's word on `static` replaces the accessor's now,** for every name that the signature has. Before, both were
kept. So an instance property that the compiler makes static counted as both, and after `open type` it hid an
older name that F# still finds.

- `[<CompilationRepresentation(Static)>]` isn't the only way to get there. **An instance property of a union with a null case
  (`UseNullAsTrueValue`) is compiled as static too,** and had the same fault.
- Both are in the test of every name, which now also demands F#'s answer after `open type` of an instance form. It failed for
  both before the fix. The representation is in the grid of members as well (`Accessors::AsStatic`).
- F# has 91 types to answer for now, and the list of names is the same five.
- F#'s compiler fails on the reverse (a static property made an instance one: internal error FS0073), on an event made
  static, and on two properties of one compiled name of which only one is made static. So those can't occur.

**Is this the only place where the metadata's word is taken over the signature's for a property?**

- **In this change, one is left: a name that only the accessors give.** The signature doesn't have the property, or has it
  without the attribute (a signature file, #2510). Then the accessor says whether it's static, and the names are refused on its word alone.
  After `open type`, that can lose an older name that F# finds, as here. It can't give a wrong name. The same goes for a library whose signature can't be read.
- **On `main`, staticness is already the signature's:** `settle_compiled_shapes` gives a member the shape that F# declares, or leaves it out. My list
  was made beside that step and didn't have it.
- On `main`, a property's type, its access and its `[<Obsolete>]` come from the metadata. I read that in the code, and haven't
  tested whether any of them can differ from what F# says.

## The findings of round 4

1. **A parent's lookup reads no unrelated type any more.** There were two scans behind it, and not one:
   - *The assembly by name* went over every type. There is one index of the DLLs by name now, made once per environment.
     `unique_assembly_key_for_name`, which `main` uses for abbreviations, and `il_type_definition`, which the LSP uses, go through it as well, so
     there is no second way to ask. A test holds it to the rule for every list of up to three DLLs whose names
     differ in case, repeat or aren't known.
   - *The type by name* went over its whole namespace, which for `System.Object` is all of `System`. `main` has an index by compiled
     name already, so this is a lookup in that.

   **Held by a count:** in tests, `AssemblyEnv::entity` counts its calls. `a_lookup_of_a_renamed_name_reads_no_unrelated_type` takes
   first lookups on heirs of `System.Object`, of a type and of an interface of the same library. Each reads as many
   types with 100 others beside each of these as with 3. Before the fix it was 514 against 29.
2. **Both grids go through one function, `check`,** which asks F#, runs inference, and returns the faults of the program as a whole:
   the binders that borzoi misses, and F#'s errors for no file.

**What it costs on the corpus** (`sema_counts`, release build, each file against the BCL and FSharp.Core, where no property is renamed):

| | allocations per byte of source, `main` → here | instructions, `main` → here |
|---|---|---|
| what it ran on | 290 files, 12.7 MB | FSharp.Core's 35 files, 1.6 MB (callgrind) |
| `resolve_file` | 1.162 → 1.162 | 2,198.1 M → 2,197.1 M |
| `infer_file` | 0.121 → 0.121 | 272.8 M → 271.6 M |
| reading the libraries | | 1,008.4 M → 1,010.0 M (+0.16%): looking for renames |

Each file is checked alone there, so F#'s other sources are missing for most of them. It says what an ordinary lookup
costs, and not one of a renamed name: no library there has any.

**What else is asked per receiver or per lookup?** I went through the change again:

| what | how much it reads |
|---|---|
| is the name renamed anywhere | one set, made once per environment. For any other name, the lookup stops here |
| a type's parents | once per type |
| the levels above the type, and `main`'s chain of them | those levels only, for each lookup of a renamed name |
| **a nested parent** | the types beside it in its enclosing type or module, once per heir. `main`'s `nested` does the same for each path through a module. I left it |
| `open type` | the type's own names |
| the reader | once per DLL |

## Is the list of names closed?

**Yes, for every form that I could think of, by F#'s own answer.** `every_name_that_finds_a_renamed_property_is_refused`
builds a property `O` that compiles to `S`: with a getter, a setter, both, `member val`, the attribute on
the setter alone, an index, and as a `[<CLIEvent>]`. Each is static or not, in a plain and in a generic type, in an
interface (if static), and inherited from both kinds. That was 62 types in round 4, and is 91 now. On each, F# is asked for `O` and `S`, bare and with `get_`, `set_`,
`add_`, `remove_`, `raise_` and `fire_`, by path or on an instance, and after `open type` for a static one. It finds:

| name | on how many of the 91 types |
|---|---|
| `O` | 91 |
| `get_O` | 77 (all but those without a getter) |
| `set_O` | 54 |
| `add_O`, `remove_O` | 9: the events |

- **An event has four names more than your six.** F# finds `x.add_O`, so I refuse those too, for events alone.
- F# finds **no name made from `S`** on any of them. `S` has to be refused, as the metadata has it. `get_S` and `set_S`
  are refused because you asked for all six. They could go, and would give back a right answer where something older has
  such a name.
- Before that I had F# try every name that the metadata has on such types, in a default indexer, a record and a
  union too. It found no other kind of name.

Something older has each name in every case: a type of the same name, the base type, or an opened module. So borzoi would
give a wrong answer if a name were missing from the list.

## The findings of round 3

1. **If the two chains of types differ, there is no answer,** for any member, and not only data. `refuses` goes up by
   the metadata, and then compares those types with the ones that the lookups go through. I left the lookups'
   own lists alone, as they also serve names that nothing renames. It is only asked for a name that some library
   renames. But it can then refuse that name on a type that doesn't inherit from the renaming one, if its two chains differ,
   so that `main`'s answer there came from the wrong type's members, or could have. `System.Object` doesn't count, as an interface has its members without a
   reference to it. The unit test has the case, both ways round.
2. **The names:** above. One function makes them, for the metadata and for the signature.
3. **The type in front** is compared by assembly, by type or module, and by number of type parameters too, and a
   member by its assembly. No wrong answer came of it. F# counts a unit of measure as a type parameter and the
   metadata doesn't have it, so the grid adds one where a path writes `<1>`.
4. **A module** is never asked for its parents.

## Rounds 1 and 2, in short

- No preference for the plain type, across DLLs or in one. A parent counts as read only if it's exactly the one that the reference
  means. Every lookup by name on a type asks `refuses` first, and a test compares them all. An error that F#
  reports for no file fails the grid. The exemption for a changed `static` holds only after an `open type`.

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

- **`every_name_that_finds_a_renamed_property_is_refused`**, new: above.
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
- `a_lookup_of_a_renamed_name_reads_no_unrelated_type` and `an_assembly_name_is_one_dlls_or_nothing`: above.
- A unit test has what a parent's reference can and can't mean, and the lookups on an instance.
- **I undid 19 parts one at a time** in round 1, eight more for the findings of round 1, and then five, seven and seven for the findings of rounds 2, 3 and 4. Each fails a test. For round 5's finding, the test failed before the fix.

## What it costs

- **Nothing in the packages I have,** since none renames a property.
- A plain type loses a name that a generic type of its name renames, in the same namespace or in a newer one
  (`Box.Prop` beside `Box<'a>`), where F# takes the plain one.
- A type that declares such a name itself, and inherits from one that renames it, gets no answer by path.

## Checks

On this commit:

- `cargo fmt --check` and Clippy on the workspace, and strict rustdoc for `assembly` and `sema`: clean.
- All of `borzoi-assembly`, `borzoi-sema`'s library tests, and the four of `renamed_properties_diff`: pass.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

All of `borzoi-sema`, and `borzoi`'s tests of documentation and completion, passed on round 5's commit, `99a86e98d`. This one
only adds the fix above, its tests, and one commit of `main`.

**Left to CI:** `borzoi-sema`'s other tests, `borzoi`, `borzoi-corpus-diff`, the sweeps, and the gate's other steps.

## For the 1981 session

`AssemblyEnv::refuses(type, name)` is the question to ask: whether a name on a type is one of a renamed property. Its
own index of names isn't touched.
