# Independent design review of #1639, 31 December

The reviewer got the issue, the code and the three Codex reviews, but nobody's opinion.

**Verdict: claim less.** Report FS1208 only where `main` already builds F#'s tree and wrongly accepts the file. Start again from `origin/main`.

- None of the five round-3 findings makes us accept a file that F# rejects, or the reverse. They are all differences in code that both reject, except that `f<int>+x` shows an older bug in valid code, which is now an issue of its own.
- Common cause: F# reports FS1208 when a grammar rule completes, and `Finished` tries to predict that by hand. It is right only if every way to fail inside an operand is passed on. The other cause is that `++`, `@` and others now start an expression, which changes recovery.
- Two properties are enough: we report an error whenever F#'s only error is FS1208, and we never report FS1208 in a file that F# accepts.
- The change: in `parse_prefix_op_app`, if the spelling is invalid, report FS1208 over the operand, but only if parsing the operand added no error and the operator wasn't just before a closer that the lex filter took out. Keep the check on names in parentheses. `narrow.patch` beside this file is the reviewer's sketch, on d38521197.
- Measured with the sketch: in all 189,190 cells of the operand grid, the trees and the other errors are the same as `main`'s. All 388 cells that `main` wrongly accepts are now rejected. In 60,000 random token strings, `main` accepts 2,975 invalid ones, the sketch 8, and the full version the same 8; none of them newly rejects a valid one.
- Still different from F#, in code that both reject: `++p`, `.+p`, `@p`, `^^p` have `main`'s error and tree; FS1208 may be missing beside another error, or extra under an outer operator that fails; for `~- ?a` the span starts at the `?`. `a!.!p` is still accepted (#1059).
- Delete: `Finished` and the signatures it changed, `Fs1208At`, `parse_prefix_operand`, `qmark_operand`, `note_qualified`, `at_prefix_op_before_swallowed_closer`, the rule for interpolated strings, `op_text_is_minus_expr_prefix`, `op_text_is_at_hat`, everything that lets more operators start an expression, the swallowed-closer changes to other operators and to `push_missing_operand_error`, the operand grid with both of its manifests, and the unit tests for `++`, `@`, chains and brackets.
