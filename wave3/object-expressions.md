# Object expressions with more than one interface

Valid F# that our parser rejects or misreads (`crates/cst`), one branch each:

1. **#2019**, branch `claude/interface-right-of-new-2019`, report `2019`.
2. **#1858**, branch `claude/interface-after-binding-1858`, report `1858`.
3. **#1862**, branch `claude/second-interface-1862`, report `1862`.

They may have one cause. Before you fix the first, write a test that crosses the layout of an object expression: where `new`, `with`, the members or bindings, each `interface` and the closing brace stand (columns and lines), what kind the last member is, how many interfaces there are, and what follows the brace. Compare it with F# for the verdict and the tree, and compare the lex filter's tokens with F#'s. If one rule fixes all three, make it one branch and say so.
