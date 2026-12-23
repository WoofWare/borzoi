# The print tests' oracle and references answer what they now skip or hang on

Stack `print-oracle`. Branch: `claude/night/print-oracle`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** None of these changes the printer or the lowering, and each needs FCS from its first test, so one session with the .NET SDK can do them all. The first and last edit neighbouring parts of `check-currencies` in tools/fcs-dump. The other two are separate test gaps in the same test group. 1571 is last because another session may reach it too.

**Watch out for:**

- Base: 6d7b573a1e242352b922351eeded59db2f11048c, the merge queue's head, as for print-lowering. origin/main (e9e1c718b) lacks PR 1789, which changed the print tests and both corpus manifests, so don't start from main or rebase onto it tonight.
- The source-generation session works down issue 1742's list, where 1571 follows 1560, 1567 and 1570. Whoever starts these sessions should tell it that tonight's stacks hold 1570 (print-lowering) and 1571 and that it should go on past them. If it can't be told, drop both tickets. The check of origin's branches in 1571's note is only a second line of defence.
- Tooling tickets 1704, 1594 and 1609 edit the same part of tools/fcs-dump/Program.fs. 1704 also edits check_refusal.rs, where it replaces the `types` evidence that 1713's new unused cells rely on. If one stack holds those three, move 1713 and 1571 to its end and leave 1697 and 1688 here. If they stay apart, the notes above keep the functions separate, and 1704 should land after 1713.
- Foundation 1780 (stack print-checker-refusals), stage T2, makes `check_level::check` return a value for a refused text, and edits the check-level half of corpus.rs and the last block of the test in check_refusal.rs. These tickets leave all three alone. T2 recognises only today's refusal text, so 1713's new wording would still panic there, which is right: no corpus file the lowering keeps whole declares a member.
- Foundation 1780, stage T3, rewrites the draws in typed.rs but not `binds_at`. The branch for 1560 also adds a production to typed.rs. Expect small textual conflicts with 1688.
- Stack print-lowering changes `corpus::lower_parse`, adds rows to check_level.rs::PAIRS and moves both corpus manifests. The lines 1697 adds are counted with the lowering this stack started from, so regenerate print_roundtrip_corpus.txt when the second of the two lands.

## 1. `check-currencies` refuses a static member compiled as an instance method instead of hanging

Issue: [1713](https://github.com/WoofWare/borzoi/issues/1713). Size M. Value: test gap.

**Claim.** check-currencies refuses at once, naming the members, every error-free text that declares a static member (not an extension, not a constructor, not a dispatch slot or a slot's implementation) whose CompilationRepresentation flags include Instance. It still answers the same static members with no form stated or with Static, and constructors given either form. Members used from another assembly (1703) and the other walking kinds (1704) stay outside the claim.

**First test.** In crates/cst/tests/all/print_roundtrip/check_refusal.rs, let `member_cells` give the static member every `Form`. The smallest failing cell is host `a union`, form Instance, `static member M(x: int, y: int) = x + y`, used as `let r = T.M(1, 2)`. Today check-currencies gives no answer and the cell panics with `gave no answer within` when its bound passes. Expected: a BatchError naming M:Checked.T.M(System.Int32,System.Int32). The issue measured that FCS reports no diagnostic for this text and never finishes converting it; that was not rerun.

**Files.** `tools/fcs-dump/Program.fs`, `crates/cst/tests/all/print_roundtrip/check_refusal.rs`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst

**Note.** The predicate the issue proposes can't work: FCS defines IsInstanceMemberInCompiledCode as `x.IsInstanceMember && ...`, so it is false for every static member. Read the attribute: m.IsMember, not IsInstanceMember, not IsExtensionMember, not IsConstructor, not IsDispatchSlot, not IsOverrideOrExplicitInterfaceImplementation, and a CompilationRepresentationAttribute whose flags have bit 2 set (Instance wins if Static is set too). IsMember matters because the issue measured a module function stated Instance as answered. Check with a cell that a property's attribute shows on its accessors, and how ConstructorArguments boxes the enum.

Put the predicate and its walk in new functions beside `membersCompiledStaticWithAGroupOfTwo`, which 1704 reuses, with a refusal text of its own so that the present cells don't move. Unused Instance cells become refused though FCS converts them, so `CONVERTIBLE_AND_REFUSED` rises from 24 and the `types` check shows they convert. Leave alone the last block of the table's test function, which foundation 1780's stage T2 rewrites.

Add cells for a property, a setter, an operator, no parameter, curried groups, a self-call, an intrinsic augmentation, a class and a struct record host, constructors in both forms, and an extension member stated Instance (answered). `ask` panics at the first hang, so the red run shows one cell.

**What the first reader found on 1713.** check-currencies refuses only instance members compiled static with a group of two or more. A static member marked CompilationRepresentation(Instance) and used in a body passes that check, enters the walk and never returns, and the oracle's own doc comment says so. The fault is still there, the class is closed, and it can be refused from what the text declares. Root cause: tools/fcs-dump/Program.fs::compilesStaticWithAGroupOfTwo (used by membersCompiledStaticWithAGroupOfTwo and checkCurrencies) recognises only one of the two ways a member's F# form and compiled form disagree. For a static member compiled as an instance method, FCS's ConvModuleValueOrMemberUseLinear takes the first argument group for the object, finds too few arguments, rewrites the use and starts again for ever. The issue's proposed predicate cannot work. It asks for `not IsInstanceMember` with `IsInstanceMemberInCompiledCode` true, but FCS defines the second as `x.IsInstanceMember && ...`, so it is always false for a static member. Read the attribute instead: m.IsMember, not m.IsInstanceMember, not IsExtensionMember, not IsConstructor, not IsDispatchSlot, not IsOverrideOrExplicitInterfaceImplementation, and a CompilationRepresentationAttribute in m.Attributes whose flags argument has bit 2 set (Instance = 0x02 in FCS; Instance wins if Static is set too). IsMember matters because the issue measured a module function stated Instance as answered. Check with a cell that a property's attribute shows on its accessors and how FSharpAttribute.ConstructorArguments boxes the enum.

Give the new class its own wording, so the present refusal text and its cells do not move. Unused Instance cells become refused though convertible (the #1702 kind), so CONVERTIBLE_AND_REFUSED rises from 24; the existing `types` check can show they convert, since nothing uses the member. Add cells for: a property, a setter, an operator, no parameter, curried groups, a self-call, an intrinsic augmentation, a class and a struct record host, constructors in both forms, and an extension member stated Instance (answered). `ask` panics at the first wedge, so the red run shows one cell, not all.

No harness text reaches this today. #1745 adds static members with attributes to the print tree and could make it reachable. #1702, #1703 and #1704 touch the same functions, so keep them on one branch or in sequence.
- tools/fcs-dump/Program.fs:9274 compilesStaticWithAGroupOfTwo starts with `m.IsInstanceMember`, so no static member matches
- tools/fcs-dump/Program.fs:9381 `...which FCS cannot convert a use of either, is not refused, and gets no answer at all (#1713)`
- crates/cst/tests/all/print_roundtrip/check_refusal.rs member_cells: `if !member.is_instance && form != Form::Unstated { continue; }`
- fsharp src/Compiler/Symbols/Symbols.fs:2390-2392 (same at v15.2.101) IsInstanceMemberInCompiledCode = `x.IsInstanceMember && ...`
- fsharp src/Compiler/TypedTree/TypedTreeOps.Attributes.fs:1366-1390 MemberIsCompiledAsInstance: `explicitInstance || (...)`
- fsharp src/Compiler/Symbols/Exprs.fs ConvModuleValueOrMemberUseLinear: `takesInstanceArg` strips the first argument, then `curriedArgs.Length < curriedArgInfos.Length` retries

## 2. The corpus round trip also grades the branch FCS's check reads

Issue: [1697](https://github.com/WoofWare/borzoi/issues/1697). Size S. Value: test gap.

**Claim.** `every_corpus_tree_round_trips` grades every UTF-8 `.fs` and `.fsx` corpus file that holds an `#if` on two readings, each with its own manifest line: no symbol defined, and the symbols FCS's check defines (`read_as_checked`). A file with no directive keeps its single line.

**First test.** In `print_roundtrip::corpus`, beside `a_file_with_a_conditional_directive_has_a_check_level_verdict`: write a temporary `Conditional.fs` holding `#if INTERACTIVE\nlet x = 1\n#endif\n` and call the sweep's per-file function. Today there is one outcome, kept=0 dropped=0. It must give two: kept=0 dropped=0 under no symbol, and kept=1 dropped=0 under the oracle's symbols. FCS's check defines INTERACTIVE for `.fs` and `.fsx` alike (pinned by `ORACLE_DEFINED`), and must parse the printing with no diagnostic.

**Files.** `crates/cst/tests/all/print_roundtrip/corpus.rs`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst

**Note.** Give the second line a key of its own (the path plus a suffix naming the reading), unique and in the sweep's order, and leave the first line's key unchanged so that no existing line moves. About 359 files gain a line. Where no symbol the file reads is defined, the two readings are one parse, so reuse its outcome instead of asking FCS again. Only about 18 files read INTERACTIVE, so few new branches are graded; write the counts in print/AGENTS.md.

The sweep asserts that no tree fails to round-trip: if a new reading fails, that is a printer or lowering defect, so park the ticket and report the file, and don't exempt it. Don't widen this to every assignment of the symbols. Edit `sweep_file`, `lower_source` and the sweep, and leave `lower_parse` alone: the print-lowering stack changes it.

**What the first reader found on 1697.** The round-trip sweep still lowers each corpus file from one parse with no symbol defined, although `symbols::read_as_checked` now exists and the check-level sweep uses it. No branch that needs a defined symbol is ever printed and parsed back by the round trip. Root cause: `print_roundtrip::corpus::sweep_file` takes its tree only from `lower_source`, which calls `parse(src)` with no symbols, and returns one `Outcome` per file. Give the second line a key of its own (for example the path plus a suffix naming the reading), so that keys stay unique and in the sweep's order. Keep the first line's key unchanged so existing lines do not move. INTERACTIVE is the only corpus symbol FCS defines, and only 18 `.fs`/`.fsx` files under src, tests and vsintegration have a directive that reads it (my grep of the local fsharp checkout, which may not be the pinned corpus). So this claim meets the issue's 'at least' wording but adds few new branches. Grading each assignment of a file's queried symbols, up to a small bound such as three symbols, covers far more; the assignments need no FCS answer, only a round-trip parse each. If that is chosen, state the bound and what happens above it. The full sweep needs FCS and the pinned corpus, and new failures it finds are printer or lowering defects to file separately. The in-flight branches for #1560 and #1567, and #1562, move the same manifest.
- crates/cst/tests/all/print_roundtrip/corpus.rs:71: `lower_parse(&parse(src))`
- crates/cst/tests/all/print_roundtrip/corpus.rs:120: `match lower_source(&src)` in sweep_file, the only reading graded
- crates/cst/tests/all/print_roundtrip/symbols.rs:172: `pub fn read_as_checked(src: &str, kind: SourceKind) -> Reading`
- crates/cst/tests/manifests/print_roundtrip_corpus.txt:4764: load-script/FlagCheck.fs kept=0 dropped=0
- crates/cst/tests/manifests/print_check_level_corpus.txt:688: load-script/FlagCheck.fs same

## 3. The typed generator's reference reads a type off a constant, `null`, a type test and an annotation

Issue: [1688](https://github.com/WoofWare/borzoi/issues/1688). Size M. Value: test gap.

**Claim.** `binds_at` returns `Err` for a constant, `null`, a type test or an annotation at a type where F# refuses it, and still reads it where F# accepts it. The closed set is the four kinds of constant the generator draws (int, bool, unit, string), `null`, the type tests it draws (`int`, `string`, `R`, `System.ArgumentException`) and `(_ : T)`, each crossed with the 15 subject types `the_reference_reads_each_active_pattern_as_fcs_does` already uses, at all ten versions. Any other constant or tested type is an `Err`.

**First test.** In `print_roundtrip::typed`, replace `the_reference_reads_no_type_off_a_leaf` with a table test, say `the_reference_reads_each_leaf_as_fcs_does`: for each leaf and subject type, `binds_at` must be `Ok` exactly when `check_errors(match_of(subject, leaf))` is empty. The smallest failing row is `match (failwith "" : string) with 3 -> () | _ -> ()`: `binds_at` returns `Ok({})` today, and FCS refuses it at every version, as the existing test pins. Keep the six current rows, including the nested `DivBy 3 (_ : int)` and `Keep true 3`, among the refused ones.

**Files.** `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst

**Note.** Test-only. The six failing rows are already pinned against FCS, so the edit to `binds_at` can be tried first without .NET by running `every_drawn_or_pattern_has_sides_binding_alike` and `a_parameter_whose_argument_names_its_binder_is_refused`. Don't require error code 1 of refused rows: `null` and type tests report other codes. Let FCS decide which types take `null`. Compare an annotation with `type_of(ty)`, as `is_arg` does.

The issue's last condition is a mutation: make the generator draw, as an active pattern's last argument, a constant of another type, see `every_drawn_or_pattern_has_sides_binding_alike` fail, and record that in the commit. Remove the sentences citing 1688 from the doc of `binds_at` and from print/AGENTS.md. Don't touch the generator's draws or `args_clear_of_binders`: foundation 1780 rewrites the rules the draws follow.

**What the first reader found on 1688.** `binds_at` still returns an empty binding map for a constant, `null` or a type test at any type, and looks through an annotation without comparing it. A test pins that gap on six rows FCS refuses. No foundation touches this. Root cause: print_roundtrip::typed::binds_at: the leaf arm ignores `ty`, and the `Pat::Typed` arm drops the annotation instead of comparing it with `type_of(ty)`. Test-only; no product code changes. The six failing rows are already confirmed against FCS, so the `binds_at` edit can be checked first without .NET by running `every_drawn_or_pattern_has_sides_binding_alike` and `a_parameter_whose_argument_names_its_binder_is_refused`, which don't call FCS. Only the table needs it.

Don't require error code 1 for refused rows: `null` and type tests report other codes. Let FCS decide which types take `null`. I expect the .NET reference types and arrays to accept it and F# lists, records, options, tuples and functions to refuse it, but I haven't checked. For annotations, compare with `type_of(ty)`, as `is_arg` already does.

The issue's last done-when item is a hand mutation: make the generator draw an active pattern's last argument as a constant of another type, and see `every_drawn_or_pattern_has_sides_binding_alike` fail. Record that in the pull request. Remove the #1688 sentences from the `binds_at` doc comment and from crates/print/AGENTS.md. Expect small textual conflicts in typed.rs with 1780, 1680 and the 1560 branch.
- crates/cst/tests/all/print_roundtrip/typed.rs:4410 "(Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_), _) => Ok(BTreeMap::new())"
- crates/cst/tests/all/print_roundtrip/typed.rs:4454 "(Pat::Typed { pat, .. }, _) => binds_at(pat, ty, sc, used)"
- crates/cst/tests/all/print_roundtrip/typed.rs:4828 fn the_reference_reads_no_type_off_a_leaf
- crates/print/AGENTS.md:58 "whose types the checker alone grades (#1688)"

## 4. A postfix type declaration compares `same`, and the other two differences are written down as accepted

Issue: [1571](https://github.com/WoofWare/borzoi/issues/1571). Size S. Value: cleanup.

**Claim.** A type declared `type 'a node` and the same type declared `type node<'a>` compare `same` in the check-level differential. `crates/print/AGENTS.md` names the other two differences, a dropped misplaced `///` (FS3520) and a quoted reserved identifier (FS0046), as accepted for good.

**First test.** In `print_roundtrip::check_level::PAIRS`, change the verdict of the existing row `a type's postfix parameter declared in angle brackets` from `differ exprs` to `same`. Its texts are `type 'a node = INT of int | ALPHA of 'a` and `type node<'a> = INT of int | ALPHA of 'a`. Today the comparison says `differ exprs`; the two declare the same type. The other two rows need documentation only.

**Files.** `tools/fcs-dump/Program.fs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/print/AGENTS.md`

**Suites.** borzoi-cst

**Note.** Before you start, run `git ls-remote origin 'claude/print*'`. If a branch names 1571, the source-generation session has started it: skip the ticket.

First compare the two texts' `check-currencies` answers and find which `Exprs` records differ. The first reader's unconfirmed guess is a node whose type is a `forall`, for which the canonical renderer falls back to FCS's display format. Fix it in `addExprCurrencies` only. Don't change `renderTypeCanonical`: borzoi-sema's inference differentials share it, and 1594 plans a separate renderer for the other records. If a fix confined to `addExprCurrencies` isn't small, accept this row in AGENTS.md too and make the change documentation only; the ruling that the printer writes correct code and not pretty code covers it. tests/fsharp/core/tlr/test.fsx also differs in `uses` because of 1568, so expect its line to become `differ uses` at best.

**What the first reader found on 1571.** All three differences are still pinned, and in none of them does the printed program mean something else. The ruling that the printer writes correct code and not pretty code settles the choice the issue left open: accept them and say so in AGENTS.md. The third is a display style leaking into the oracle's records, which the oracle can stop recording. Root cause: `tools/fcs-dump/Program.fs::renderTypeCanonical` falls back to `renderExprType`, which is `FSharpType.Format`, for a type shape it does not model. That format follows how the type was declared, so an `Exprs` record holds `'a node` for one text and `node<'a>` for the other. Which node's type takes the fallback is not established. First dump both texts' `check-currencies` answers and find the `Exprs` records that differ. My guess, unconfirmed, is a node whose type is a `forall`: FCS's `HasTypeDefinition` is false for one, so the renderer falls through to `Format`. Prefer a fix confined to `addExprCurrencies`, because `renderTypeCanonical` is shared with borzoi-sema's inference differentials; if the renderer itself must change, add borzoi-sema to the suites and check that its manifests do not move. tlr/test.fsx also differs in `uses` for issue 1568, so expect its line to become `differ uses` at best. If the fix turns out not to be small, accept the third row in AGENTS.md as well: the ruling covers it equally, and the change is then documentation only.
- crates/cst/tests/manifests/print_check_level_corpus.txt `.../warn/warn_level0.fs differ warnings(-FS3520)`, and the same for the two vsintegration Constants files
- crates/cst/tests/manifests/print_check_level_corpus.txt `.../E_ReservedIdentKeywords.fs differ warnings(-FS0046)`
- crates/cst/tests/manifests/print_check_level_corpus.txt:700 `tests/fsharp/core/tlr/test.fsx differ uses exprs`: the file is graded again, so the issue's comment that no line shows the third row is out of date
- crates/cst/tests/all/print_roundtrip/check_level.rs `The three that follow change nothing a program computes, and FCS's checks differ all the same`, then the pair `a type's postfix parameter declared in angle brackets`, verdict `differ exprs`
- tools/fcs-dump/Program.fs:5684 `try renderType t with _ -> renderExprType t`: the canonical renderer's fallback is FCS's display format
- crates/print/AGENTS.md:126 `It pins the differences that stand`, which names none of the three rows
