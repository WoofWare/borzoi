# The older faults behind 1323's twins: sizing

These are the faults behind the branch's "worse than `main`" cases: the 184 from
my random search and the three from round 2. Each was run with F#
(`fcs-dump`, via the cst tests' oracle) and with `main` (`7ba24c3`), in its
plain spelling, with the list spaced or with no list at all. For every source
here, our lex-filter stream equals F#'s (`assert_filtered_streams_match`), so
each fault is in the parser.

"Keeps" lists the top-level declarations, by kind and byte offset.

## Summary

| # | fault | smallest plain source | F# | `main` | valid code rejected? | filed | size |
|---|---|---|---|---|---|---|---|
| 1 | an or-pattern with no right side before `;` in a list pattern, in `for`/`match`/`try` | `match v with [x \|;⏎let after = 2` | FS0010 ×2; keeps Expr@0, Let@19 | rejects; keeps Expr@0 only | no | no (neighbour of #2) | a few lines as a special case; properly, FCS's parser tables |
| 2 | a line holding only `;` after an unfinished lambda | `fun x ->⏎;⏎let after = 2` | FS0010 ×2; keeps Expr@0, Let@11 | rejects; keeps Expr@0 only | no | **#2095** (its class exactly) | a day or more |
| 3 | **an indented first declaration** | ` let f = 1⏎let after = 2` | **accepts, no diagnostic**; keeps Let@1, Let@11 | **rejects** ("expected expression after `let` binding" at the end); keeps Expr@1 only | **yes** | not as such (#2124 counts "a `let` on the next line, indented" among the valid sources we reject; #1493 is a neighbour) | **about 8 lines** (sketched below) |
| 4 | a member indented deeper than a class `let` before it | `type T() =⏎    let f = 1⏎      member _.M = 1` | rejects (FS0010, FS3118) | accepts | no (the reverse: invalid code accepted) | no; the neighbouring shapes are #647 | not sized; low value |
| 5 | a member with no `=` | `type T() =⏎    member this.M⏎do ()` | FS3567; keeps Types@0, Expr@29 | rejects; keeps Types@0 only | no | **#2137** | in hand on `claude/member-without-block-2124a` |
| 6 | **a `let` indented under a type** | `type T = int⏎ let after = 2` | **accepts**; keeps Types@0, Let@14 | **rejects** (three "unexpected token"s) | **yes** | **#558** (its first example exactly) | a day |

## Each fault

### 1. `[x |;` in a pattern (round 2's `for Some [x |;` and `try x with E [x |;`)

- **Trigger.** An or-pattern whose right side is missing, directly before a
  `;`, inside a list or array pattern of a `for`, `match`, `function` or
  `try … with`:
  - `[x |;` and `[|;` trigger it;
  - `[x |`, `[x;`, `[x` and `[x | y;` do not. There F# also loses
    `let after` (for example, `for [x;⏎let after = 2` keeps only Expr@0 on both
    sides).
- **F#.** F#'s error comes at the `;`. Its LALR recovery then unwinds to the
  enclosing `for`/`match` rule, and the next line's `let` starts a declaration.
- **Ours.** The list pattern parser (`pat.rs`) reports "expected pattern after
  `|`", carries on with the `;` as a list separator, and takes the next line's
  `let` as the missing element. The declaration is lost.
- **Size.** A local rule ("a missing or-pattern operand at `;` ends the list
  pattern") would be a few lines. But it would copy LALR error recovery in one
  spot, and the neighbouring spellings show how narrow that is. #2124 proposes
  that FCS's parser tables decide such files. I'd leave this to that, and file
  it.
- **Filed?** No. The nearest is #2 (an unclosed delimiter resynced at an
  offside boundary). But F# loses the declaration in most of #2's spellings of
  this, so it isn't the same claim.

### 2. `fun x ->⏎;⏎let after = 2` (round 2's third source)

- **The class.** It is the one #2095 describes ("a line holding only `;` after
  an unfinished expression loses every declaration after it").
  - `fun x [b] ->` and `fun x ->` behave alike.
  - `fun x -> ;` on one line keeps `let after` on both sides.
- **Ours.** We read the `;` line as continuing a sequential expression, so
  `let after = 2` becomes a nested `let` that wants a body. F# reads it as a
  top-level separator after recovery.
- **Size.** #2095 records that a bare `do` before the `;` makes F# nest the
  `let` too, so which expressions count as unfinished is again an error
  recovery question. I'd say a day or more.

### 3. An indented first declaration: **valid code rejected on `main`**

| source | F# | `main` |
|---|---|---|
| ` let f = 1⏎let after = 2` | accepts: Let@1, Let@11 | rejects: Expr@1 |
| `  let f = 1⏎let after = 2` (2 spaces) | accepts | rejects |
| ` let rec f = 1⏎let g = 2` | accepts | rejects |
| ` let f = 1⏎let g = 2⏎let h = 3` | accepts: 3 Lets | rejects: Expr@1 |
| `  let f = 1⏎ let g = 2⏎let h = 3` | accepts: 3 Lets | rejects |
| ` let f = 1⏎ let after = 2` (same column) | accepts | accepts |
| ` let f = 1⏎open System` | accepts | accepts |
| ` let f = 1⏎type T = int` | accepts: Let, Types | rejects |
| ` let f = 1⏎do ()` | accepts: **one** Expr (the `do` is the `let`'s body) | accepts, but reads Let + Expr |
| ` let f = 1⏎f`, `⏎2`, `⏎(f)`, `⏎true`, `⏎+ 2` | accepts: one Expr (the `let`'s body) | same |

- **The stream.** The lex filter gives
  `OLET f = OBLOCKBEGIN 1 OBLOCKEND ODECLEND LET after = 2`. The second `let`
  is the *raw* `LET`, offside of the first declaration's column.
  - F#'s `moduleDefn` takes a raw `LET` as a declaration (`defnBindings`,
    pars.fsy:1311).
  - `decl_let` (pars.fsy:321) has higher precedence than `LET` (315), so after
    `hardwhiteLetBindings` F# reduces the declaration rather than taking the
    `let` as its body.
  - For an identifier, a literal, `(` or `do`, F# takes the body. My first
    guess, that every token below `decl_let` reduces, was wrong: the measured
    rows above show F# shifting for those.
- **Where we go wrong.** In `parse_module_let` (`crates/cst/src/parser/expr_atom.rs`):
  1. `layout_body_idx` takes any expression starter right after the layout
     `DeclEnd` as the `let`'s body, the raw `let` included. That gives
     `let f = 1 in let after = 2 in <missing>`.
  2. A raw `let g = 2` owns no block, so `parse_module_let` returns "needs a
     separator". The third `let` is then refused, although `moduleDefns` needs
     no separator between definitions.
- **The sketch** (in a scratch worktree of `main`, not pushed):
  1. `layout_body_idx` does not take a raw `let`/`use` as a body (one line).
  2. A clean raw `let` that owns no block, followed directly by a raw
     `let`/`use`, needs no separator (6 lines).

  Over the 18 sources above, every row that differed moved to F#'s reading, and
  nothing else moved. The `type` row (a swallowed keyword, another path) and the
  `do` row are not touched by it. I haven't yet run it against the test suites
  and sweeps.
- **Size.** A few lines. This is the one I'll fix first.

### 4. A member indented deeper than a class `let` (one of the 184's classes)

`type T() =⏎    let f = 1⏎      member _.M = 1`: F# rejects (FS0010 at the
member, FS3118); `main` accepts. No declaration is lost: with `do ()` after it,
we keep the `do` and F# keeps only the type.

The neighbouring shape with a member before it,
`type T() =⏎    member _.N = 1⏎      member _.M = 1⏎do ()`, is accepted by
both, but we lose the `do ()`. That is #647's third shape ("an item indented
deeper than an object model's last member"). Not sized. Accepting invalid code
costs less than losing valid code.

### 5. A member with no `=` (one of the 184's classes)

`type T() =⏎    member this.M⏎do ()` (with or without a class `let` before it):
F# reports FS3567 and keeps the `do ()`; we lose it. This is #2137, whose fix
is on `claude/member-without-block-2124a`.

### 6. A `let` indented under a type: **valid code rejected on `main`**

`type T = int⏎ let after = 2`, `type T() = class end⏎ let after = 2`, and the
same after a class body: F# accepts, with the `let` a module-level declaration;
we report "unexpected token" three times.
- **The cause.** After a type definition, the module loop (`decls.rs`) sets
  `needs_sep`, and the raw `let` the lex filter left unpromoted is refused. F#'s
  `moduleDefns` needs no separator between two definitions; only an expression
  needs one.
- **Filed.** This is #558's first example. #2124 says most of the 2,342
  grid sources F# accepts and we reject are this shape: one definition straight
  after another with no separator.
- **Size.** About a day. The loop would have to know whether the item before was
  a definition or an expression. `needs_sep` is set in about 20 places in
  `decls.rs`, and it guards recovery of stray tokens, so I wouldn't call it a
  few lines.

## What happens next

- 3 and 6 come out right on `claude/valid-code-module-decls` (#2124's
  work), so neither is fixed here.
- The ~8-line sketch for 3 was never committed to a branch.
- 1 is now filed, 2 is #2095, 5 is #2137, and 4 stays unfiled.
- I've gone back to 1639.

## The sources, ready to paste

Every source I ran, as a Rust string literal with F#'s and `main`'s (`7ba24c3`) verdict and kept declarations (`Module@0` dropped from ours). Groups: a–g are the first table, l and m are list-pattern variants of 1, n are variants of 3.

```rust
// (source, fcs_rejects, fcs_keeps, main_rejects, main_keeps)
("for Some [x |;\nlet after = 2\n", true, ["Expr@0", "Let@15"], true, ["Expr@0"]), // a1_for_list
("for x |;\nlet after = 2\n", true, ["Expr@0", "Let@9"], true, ["Expr@0", "Let@9"]), // a2_for_plain
("for Some x |;\nlet after = 2\n", true, ["Expr@0", "Let@14"], true, ["Expr@0", "Let@14"]), // a3_for_pat
("for x in |;\nlet after = 2\n", true, [], true, ["Expr@0", "Let@12"]), // a4_for_in
("for x ;\nlet after = 2\n", true, ["Expr@0", "Let@8"], true, ["Expr@0", "Let@8"]), // a5_for_semi
("for\nlet after = 2\n", true, ["Expr@0", "Let@4"], true, ["Expr@0", "Let@4"]), // a6_for_only
("try x with E [x |;\nlet after = 2\n", true, ["Expr@0", "Let@19"], true, ["Expr@0"]), // b1_try_list
("try x with E x |;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0", "Let@18"]), // b2_try_plain
("try x with |;\nlet after = 2\n", true, ["Expr@0", "Let@14"], true, ["Expr@0", "Let@14"]), // b3_try_bar
("try x with ;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0", "Let@13"]), // b4_try_with
("try x with E ;\nlet after = 2\n", true, ["Expr@0", "Let@15"], true, ["Expr@0", "Let@15"]), // b5_try_pat
("fun x [b] ->\n;\nlet after = 2\n", true, ["Expr@0", "Let@15"], true, ["Expr@0"]), // c1_fun_list
("fun x ->\n;\nlet after = 2\n", true, ["Expr@0", "Let@11"], true, ["Expr@0"]), // c2_fun
("fun x -> ;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0", "Let@11"]), // c3_fun_inline
("let g = fun x ->\n;\nlet after = 2\n", true, ["Let@0", "Let@19"], true, ["Let@0", "Let@19"]), // c4_let_fun
("(\n;\nlet after = 2\n", true, ["Expr@0", "Let@4"], true, ["Let@4"]), // c5_paren
("if x then\n;\nlet after = 2\n", true, ["Expr@0", "Let@12"], true, ["Expr@0", "Let@12"]), // c6_if
(" let f [_] = 1\nlet after = 2\n", false, ["Let@1", "Let@15"], true, ["Expr@1"]), // d1_indent_list
(" let f = 1\nlet after = 2\n", false, ["Let@1", "Let@11"], true, ["Expr@1"]), // d2_indent_plain
("  let f = 1\nlet after = 2\n", false, ["Let@12", "Let@2"], true, ["Expr@2"]), // d3_indent_two
(" do ()\nlet after = 2\n", true, ["Expr@1"], true, ["Expr@1"]), // d4_indent_do
(" let f = 1\n", false, ["Let@1"], false, ["Let@1"]), // d5_indent_only
(" let f = 1\n let after = 2\n", false, ["Let@1", "Let@12"], false, ["Let@1", "Let@12"]), // d6_indent_same
("type T() =\n    let f [1] = 1\n      member _.M = 1\ndo ()\n", true, ["Types@0"], false, ["Expr@50", "Types@0"]), // e1_member_off_list
("type T() =\n    let f = 1\n      member _.M = 1\ndo ()\n", true, ["Types@0"], false, ["Expr@46", "Types@0"]), // e2_member_off_plain
("type T() =\n    member _.N = 1\n      member _.M = 1\ndo ()\n", false, ["Expr@51", "Types@0"], false, ["Types@0"]), // e3_member_off_nolet
("type T() =\n    let f = 1\n      member _.M = 1\n", true, ["Types@0"], false, ["Types@0"]), // e4_member_off_noafter
("type T() =\n    let f [b] = 1\n    member this.M\ndo ()\n", true, ["Expr@47", "Types@0"], true, ["Types@0"]), // f1_member_noeq_list
("type T() =\n    let f = 1\n    member this.M\ndo ()\n", true, ["Expr@43", "Types@0"], true, ["Types@0"]), // f2_member_noeq_plain
("type T() =\n    member this.M\ndo ()\n", true, ["Expr@29", "Types@0"], true, ["Types@0"]), // f3_member_noeq_nolet
("type T() =\n    member this.M\nlet after = 2\n", true, ["Let@29", "Types@0"], true, ["Types@0"]), // f4_member_noeq_let
("type T() = class end\n let after = 2\n", false, ["Let@22", "Types@0"], true, ["Types@0"]), // g1_type_indent_let
("type T() =\n    member _.M = 1\n let after = 2\n", false, ["Let@31", "Types@0"], true, ["Types@0"]), // g2_type_indent_let_body
("type T() =\n    let f = 1\n let after = 2\n", false, ["Let@26", "Types@0"], true, ["Types@0"]), // g3_type_indent_let_classlet
("type T() =\n    let f [1] = 1\n let after = 2\n", false, ["Let@30", "Types@0"], true, ["Types@0"]), // g4_type_indent_let_class_list
("type T = int\n let after = 2\n", false, ["Let@14", "Types@0"], true, ["Types@0"]), // g5_type_abbrev
("let [x;\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l1_let_semi
("let [x |;\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l2_let_bar_semi
("let [x\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l3_let_open
("let [;\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l4_let_empty_semi
("match v with [x;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // l5_match_semi
("fun [x;\nlet after = 2\n", true, ["Expr@8"], true, ["Expr@0"]), // l6_fun_semi
("for [x; in\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0", "Let@11"]), // l7_for_semi
("let [x; = 1\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l8_let_eq
("let [|x;\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l9_array
("let (x,\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l10_paren
("let [x;\nlet after = 2\nlet last = 0\n", true, ["Let@0"], true, ["Let@0", "Let@22"]), // l11_let_semi_two
("let v = [x;\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // l12_expr_list
("for [x;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m1_for_list_semi
("for [x |;\nlet after = 2\n", true, ["Expr@0", "Let@10"], true, ["Expr@0"]), // m2_for_list_bar
("for Some [x;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m3_for_some_semi
("for [x |\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m4_for_list_bar_nosemi
("for [x\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m5_for_list_open
("for [|;\nlet after = 2\n", true, ["Expr@0", "Let@8"], true, ["Expr@0"]), // m6_for_bar_only
("try x with [x;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m7_try_list_semi
("try x with [x |;\nlet after = 2\n", true, ["Expr@0", "Let@17"], true, ["Expr@0"]), // m8_try_list_bar
("match v with [x |;\nlet after = 2\n", true, ["Expr@0", "Let@19"], true, ["Expr@0"]), // m9_match_list_bar
("function [x |;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m10_function_bar
("let [x |; = 1\nlet after = 2\n", true, ["Let@0"], true, ["Let@0"]), // m11_let_list_bar
("for [x |] in\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0", "Let@13"]), // m12_for_list_bar_close
("for [x |;] in xs do ()\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0", "Let@23"]), // m13_for_bar_semi
("for [x | y;\nlet after = 2\n", true, ["Expr@0"], true, ["Expr@0"]), // m14_for_list_bar_x
(" let f = 1\nf\n", false, ["Expr@1"], false, ["Expr@1"]), // n1_ident
(" let f = 1\n2\n", false, ["Expr@1"], false, ["Expr@1"]), // n2_int
(" let f = 1\n(f)\n", false, ["Expr@1"], false, ["Expr@1"]), // n3_paren
(" let f = 1\nopen System\n", false, ["Let@1", "Open@11"], false, ["Let@1", "Open@11"]), // n4_open
(" let f = 1\ntype T = int\n", false, ["Let@1", "Types@11"], true, ["Expr@1"]), // n5_type
(" let f = 1\ndo ()\n", false, ["Expr@1"], false, ["Expr@11", "Let@1"]), // n6_do
(" use f = 1\nuse g = 2\n", false, ["Let@1", "Let@11"], false, ["Let@1", "Let@11"]), // n7_use
(" let f = 1\nnew T()\n", false, ["Expr@1"], false, ["Expr@1"]), // n8_new
(" let f = 1\n+ 2\n", false, ["Expr@1"], false, ["Expr@1"]), // n9_plus
(" let rec f = 1\nlet g = 2\n", false, ["Let@1", "Let@15"], true, ["Expr@1"]), // n10_rec
("module M\n let f = 1\nlet g = 2\n", true, ["Let@10"], false, ["Let@10", "Let@20"]), // n11_module
("module M =\n     let f = 1\n    let g = 2\n", false, ["Let@16", "Let@30", "NestedModule@0"], true, ["Let@16", "NestedModule@0"]), // n12_nested
(" let f = 1\n[1]\n", false, ["Expr@1"], false, ["Expr@1"]), // n13_lbrack
(" let f = 1\nlet g = 2\nlet h = 3\n", false, ["Let@1", "Let@11", "Let@21"], true, ["Expr@1"]), // n14_three
(" let f = 1\nif true then ()\n", false, ["Expr@1"], false, ["Expr@1"]), // n15_if
(" let f = 1\n[<A>] let g = 2\n", false, ["Let@1", "Let@11"], false, ["Let@1", "Let@11"]), // n16_attr
("  let f = 1\n let g = 2\nlet h = 3\n", false, ["Let@13", "Let@2", "Let@23"], true, ["Expr@2"]), // n17_two_indent
(" let f = 1\ntrue\n", false, ["Expr@1"], false, ["Expr@1"]), // n18_true
```
