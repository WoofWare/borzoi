# Declarations that share a line

Valid F# that our parser or lex filter misreads (`crates/cst`), one branch each:

1. **#2242**, branch `claude/members-on-one-line-2242`, report `2242`: after two members on one line, the next declaration is lost.
2. **#2255**, branch `claude/declarations-mid-line-2255`, report `2255`: a declaration that starts in the middle of a line. The issue says that it may be two faults.

The cause is probably in how our lex filter pushes and pops its contexts, compared with F#'s (`LexFilter.fs`). Compare the two token streams first (`docs/fcs-differential-testing.md`), and fix the filter where it differs, instead of adding a case to the parser. Look at the branches with `2124` and `2275` in their names, and at issue #2124: another session has changes in this area that aren't merged yet. If yours would touch the same rule, say so in the report.
The test: every kind of declaration and member, following another on the same line after each thing that can end one, compared with F# for the verdict, the tree and the token stream.
