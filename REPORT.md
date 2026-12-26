# 1412 — blocked: the overnight design rejects code FCS accepts

Overnight commit: `e4be63e9a` ("FCS's nine __token_* words are not identifiers").
Branch `claude/token-words-are-not-identifiers-1412`: **not built, not pushed.**

## Why I stopped

The ticket's recovery rule says that valid code gives FCS's verdict and tree.
The overnight commit rejects every use of the nine `__token_*` words on
purpose. Its message says FCS's grammar accepts some uses, "read from
pars.fsy, not run". I ran them through FCS (fcs-dump, the pinned FCS):

| Source | FCS |
|---|---|
| `() __token_OBLOCKSEP 1` | accepted: `[Expr(Const Unit); Expr(Const 1)]` |
| `let f () = () __token_OBLOCKSEP 1` | accepted: `Sequential` |
| `let x = [1 __token_OBLOCKSEP 2]` | accepted: `Sequential` inside the list |
| `let __token_ODO = 1` | FS0010 "Unexpected keyword 'do' in binding" (as the commit says) |

So on today's main the port would turn three sources FCS accepts from
"accepted, another tree" into "rejected". That breaks "valid code gives FCS's
verdict", and also "whatever `main` has right": main accepts all three.
`main`'s tree differs from FCS's, because it reads the word as an identifier
and so as an application. But its verdict is right.

## What would satisfy the rule

FCS's lexer hands these words to the lex-filter as the very tokens the
offside rule inserts (`OBLOCKSEP`, `ODO`, …). Our parser would have to take
them where it takes the virtual tokens. That is a design of its own (in the
lex-filter and the parser), not a port, so I'm asking before building it.
There are three ways I can see:

1. Feed the nine words through the lex-filter as the virtual tokens they
   name, and hold them to FCS with a grid (each word × the contexts the
   grammar takes its token in). This is the only option that fully meets the
   rule. It is also the most work, and the words' spans have no counterpart
   in our virtual tokens today.
2. Narrow the claim: the words lex as their own token (so
   `let __token_ODO = 1` is rejected as FCS rejects it), but the parser
   *declines* rather than reports an error where FCS's grammar could take the
   token. That needs a certain list of those places, from pars.fsy.
3. Leave 1412 as it is on main: it accepts with another tree. That is a
   known divergence, not a wrong verdict.

I recommend 2, if a certain list can be had, else 3. I have not built any of
them.

## What I checked

- The FCS verdicts above, by running FCS on each source.
- Nothing was built or tested for this ticket.

I'm going on with 1335, 1322 and 1321 meanwhile.
