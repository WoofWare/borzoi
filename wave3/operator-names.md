# Operator names that we reject

Three small cases of valid F# that our parser rejects (`crates/cst`), one branch each:

1. **#1859** `(mod)`: branch `claude/mod-operator-name-1859`, report `1859`.
2. **#1860** `( .. (* c *) .. )`: branch `claude/comment-in-operator-name-1860`, report `1860`.
3. **#1861** `{| (+) = b |}`: branch `claude/anonymous-field-operators-1861`, report `1861`.

For each, take F#'s rule from `pars.fsy` (`operatorName`, `opName`, `nameop`, and the anonymous record's fields) and check the whole of it, not only the issue's example: every operator name that the grammar has, in every place where F# takes a name in parentheses (a value, a definition, a member, a pattern, a record field, `nameof`, after a dot), with spaces, comments and line breaks inside. If that shows other gaps, put those of the same rule in the same branch, and list the rest.
4. Then **#1404** (`extern … in`), branch `claude/extern-in-1404`, report `1404`, if F#'s tree for it fits our syntax kinds without changing a frozen facade. If not, say what it would need.
