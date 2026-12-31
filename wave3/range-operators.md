# Operators against `..`, and a parser panic

`crates/cst`, one branch each:

1. **#2254**, branch `claude/operators-against-ranges-2254`, report `2254`: an operator written right against the `..` of a range. Take the rule from `lex.fsl` and `LexFilter.fs`, and cross every run of up to three operator characters after `..` and `.. ..`, in lists, arrays, sequences and slices.
2. **#2231**, branch `claude/backtick-attribute-panic-2231`, report `2231`: a panic with debug assertions. The fix for #2452 (`git log --grep 2452 origin/main`) shows the kind of mistake: the parser decides on the raw tokens and then takes a token while a layout token stands in front of it. After the fix, look for other places that can do the same, and find them by a search (random edits of the tests' own snippets, line breaks before every token), not by reading alone. Fix what the search finds if it's the same mistake.
3. **#1864** (which looks the same as #2250), branch `claude/emoji-in-comment-2250`, report `2250`: a character outside the BMP in quotes, inside a block comment. Another session, on #1346 and #2152, was going to do this one later; I'll tell it that you have it.
